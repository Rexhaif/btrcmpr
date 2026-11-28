// Compact quarter-power-of-two true-LRU offset stream (Mode 44).
// Replaces the byte-granular (offs, low, mid, far) streams with 116 offset codes
// (0..=2 true-LRU repeats, 3..=19 rep0 +- 8, 20..=27 direct 1..=8, 28..=115
// quarter-log2 with 1..=22 exact extra bits) plus one raw bitbuffer, then feeds
// the same NEON prep16 + restore_ready pipeline as Mode 1/13/16/17.
// When `min_byte & 0x80 != 0`, escaped lengths also use a 72-code half-log2
// alphabet (0..=31 direct, 32..=71 with 4..=23 extra bits in a compact `lbits` tail).
use super::{
    BATCH, BOOK_BIT, Fields, Ready, Streams, lenin, prep16, prep16_prefix, restore_ready,
    restore_ready_prefix,
};
use crate::{Result, ans, bad, take, u32in};

pub(crate) const MAX_CODE: u8 = 115;
pub(crate) const NUM_CODES: usize = 116;

pub(crate) const MAX_LEN_CODE: u8 = 71;
pub(crate) const NUM_LEN_CODES: usize = 72;

pub(crate) const EXTRA_BITS: [u8; NUM_CODES] = {
    let mut t = [0u8; NUM_CODES];
    let mut c = 28usize;
    while c < NUM_CODES {
        t[c] = (((c - 28) >> 2) + 1) as u8;
        c += 1;
    }
    t
};

/// Single 64-bit packed table (1 KiB, L1d-hot):
/// low 32 bits = BASE_PLUS19[c], high 32 bits = EXTRA_MASK[c].
pub(crate) const OFF_LUT: [u64; 128] = {
    let mut t = [0u64; 128];
    let mut c = 0usize;
    while c < 28 {
        t[c] = c as u64;
        c += 1;
    }
    while c < NUM_CODES {
        let k = c - 28;
        let b = (k >> 2) + 1;
        let sub = k & 3;
        let base = ((4 | sub) << b) + 1;
        let base19 = (base + 19) as u64;
        let mask = ((1u64 << b) - 1) << 32;
        t[c] = base19 | mask;
        c += 1;
    }
    t
};

/// Single-load 64-bit packed LUT for the fused zero-buffer decoder:
/// bits 0..32 = exact offset base (NO +19 bias!), bits 32..56 = mask (<= 22 bits), bits 56..64 = extra_bits.
const OFF_LUT_FUSED: [u64; 128] = {
    let mut t = [0u64; 128];
    let mut c = 20usize;
    while c < 28 {
        t[c] = (c - 19) as u64;
        c += 1;
    }
    while c < NUM_CODES {
        let k = c - 28;
        let b = (k >> 2) + 1;
        let sub = k & 3;
        let base = ((4 | sub) << b) + 1;
        let mask = ((1u64 << b) - 1) << 32;
        let eb = (b as u64) << 56;
        t[c] = (base as u64) | mask | eb;
        c += 1;
    }
    t
};

/// Pre-validate all offset codes (`<= MAX_CODE`) and exact bit-stream consumption in ~0.3 cycles/token.
#[inline(always)]
fn validate_offs_bits(offs: &[u8], bits_len: usize) -> Result<()> {
    let mut total_bits = 0usize;
    let mut i = 0usize;
    let n = offs.len();
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let ptr = offs.as_ptr();
        let c24 = vdupq_n_u8(24);
        let mut vmax = vdupq_n_u8(0);
        while i + 16 <= n {
            let mut acc = vdupq_n_u16(0);
            let limit = (i + 4096).min(n & !15);
            while i < limit {
                let v = vld1q_u8(ptr.add(i));
                vmax = vmaxq_u8(vmax, v);
                let eb = vshrq_n_u8::<2>(vqsubq_u8(v, c24));
                acc = vpadalq_u8(acc, eb);
                i += 16;
            }
            total_bits += vaddlvq_u16(acc) as usize;
        }
        if vmaxvq_u8(vmax) > MAX_CODE {
            return Err(bad());
        }
    }
    while i < n {
        let c = unsafe { *offs.get_unchecked(i) };
        if c > MAX_CODE {
            return Err(bad());
        }
        total_bits += EXTRA_BITS[c as usize] as usize;
        i += 1;
    }
    if total_bits.div_ceil(8) + 8 != bits_len {
        return Err(bad());
    }
    Ok(())
}

/// Fused zero-intermediate-buffer Mode 44 decoder (`!SIGNAL`):
/// eliminates `abs[256]`, `Fields[5*256]`, `prep16`, and `restore_ready` memory round-trips completely!
#[allow(clippy::too_many_arguments)]
fn decode_fused<const MIN: usize, const PAGED: bool, const PREFIXED: bool, const LOG_LEN: bool>(
    tags: &[u8],
    offs: &[u8],
    mut lens: &[u8],
    lits: &[u8],
    lits_padded32: bool,
    bits: &[u8],
    lbits: &[u8],
    prefix: &[u8],
    dst: &mut [u8],
    cursor: &mut super::pages::Cursor,
) -> Result<()> {
    validate_offs_bits(offs, bits.len())?;

    let n = dst.len();
    let plen = prefix.len();
    let tlen = tags.len();
    let tp = tags.as_ptr();
    let op = offs.as_ptr();
    let bptr = bits.as_ptr();
    let lbptr = lbits.as_ptr();
    let lpayload_bits = if LOG_LEN { (lbits.len() - 8) * 8 } else { 0 };
    let mut bit = 0usize;
    let mut lbit = 0usize;

    let init_rep = if PAGED { cursor.rep } else { [1usize, 4, 8] };
    let mut r0 = init_rep[0] as u32;
    let mut r1 = init_rep[1] as u32;
    let mut r2 = init_rep[2] as u32;

    let dst_base = dst.as_mut_ptr();
    let dst_end = unsafe { dst_base.add(n) };
    let lit_base = lits.as_ptr();
    let lit_end = unsafe { lit_base.add(lits.len()) };
    let pre_base = prefix.as_ptr();

    let mut out_p = unsafe { dst_base.add(if PAGED { cursor.at } else { 0 }) };
    let mut lit_p = lit_base;
    let mut ti = 0usize;

    macro_rules! read_one_len {
        () => {{
            if LOG_LEN {
                let (&c8, rest) = lens.split_first().ok_or_else(bad)?;
                lens = rest;
                if c8 < 32 {
                    c8 as usize
                } else if c8 <= MAX_LEN_CODE {
                    let c = c8 as usize;
                    let b = unsafe { *LEN_BITS.get_unchecked(c) } as usize;
                    if lbit + b > lpayload_bits {
                        return Err(bad());
                    }
                    let raw =
                        unsafe { lbptr.add(lbit >> 3).cast::<u64>().read_unaligned().to_le() }
                            >> (lbit & 7);
                    lbit += b;
                    (unsafe {
                        *LEN_BASE.get_unchecked(c) + ((raw as u32) & *LEN_MASK.get_unchecked(c))
                    }) as usize
                } else {
                    return Err(bad());
                }
            } else {
                lenin(&mut lens)?
            }
        }};
    }

    macro_rules! next_off {
        ($c8:expr) => {{
            let c8: u8 = $c8;
            let lut = unsafe { *OFF_LUT_FUSED.get_unchecked(c8 as usize) };
            let eb = (lut >> 56) as usize;
            let raw = (unsafe { bptr.add(bit >> 3).cast::<u64>().read_unaligned().to_le() }
                >> (bit & 7)) as u32;
            bit += eb;
            let mask = ((lut >> 32) & 0x00ff_ffff) as u32;
            let v = (lut as u32) + (raw & mask);
            let c32 = c8 as u32;
            let sp01 = if c32 == 0 { r0 } else { r1 };
            let sp2d = if c32 == 2 {
                r2
            } else {
                r0.wrapping_add(c32.wrapping_sub(11))
            };
            let sp = if c32 <= 1 { sp01 } else { sp2d };
            let off = if c32 >= 20 { v } else { sp };
            let nr2 = if c32 <= 1 { r2 } else { r1 };
            let nr1 = if c32 == 0 { r1 } else { r0 };
            r0 = off;
            r1 = nr1;
            r2 = nr2;
            off as usize
        }};
    }

    macro_rules! safe_copy_token {
        ($ll:expr, $ml:expr, $off:expr) => {{
            let ll: usize = $ll;
            let ml: usize = $ml;
            let off: usize = $off;
            let rem_lit = (lit_end as usize) - (lit_p as usize);
            let rem_out = (dst_end as usize) - (out_p as usize);
            let tot = ll.checked_add(ml).ok_or_else(bad)?;
            if ll > rem_lit || tot > rem_out {
                return Err(bad());
            }
            unsafe {
                if ll != 0 {
                    std::ptr::copy_nonoverlapping(lit_p, out_p, ll);
                }
                let d = out_p.add(ll);
                let cur_pos = (d as usize) - (dst_base as usize);
                if PREFIXED {
                    if off == 0 || off > cur_pos + plen {
                        return Err(bad());
                    }
                    if off > cur_pos {
                        let ppos = cur_pos + plen - off;
                        let first = ml.min(plen - ppos);
                        std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, first);
                        let rem = ml - first;
                        if rem != 0 {
                            let md = d.add(first);
                            let moff = cur_pos + first;
                            let mut k = 0usize;
                            while k < rem {
                                let step = moff.min(rem - k);
                                std::ptr::copy_nonoverlapping(dst_base.add(k), md.add(k), step);
                                k += step;
                            }
                        }
                    } else {
                        let s = d.sub(off);
                        let first = off.min(ml);
                        std::ptr::copy_nonoverlapping(s, d, first);
                        let mut k = first;
                        while k < ml {
                            let step = k.min(ml - k);
                            std::ptr::copy_nonoverlapping(d, d.add(k), step);
                            k += step;
                        }
                    }
                } else {
                    if off.wrapping_sub(1) >= cur_pos {
                        return Err(bad());
                    }
                    let s = d.sub(off);
                    let first = off.min(ml);
                    std::ptr::copy_nonoverlapping(s, d, first);
                    let mut k = first;
                    while k < ml {
                        let step = k.min(ml - k);
                        std::ptr::copy_nonoverlapping(d, d.add(k), step);
                        k += step;
                    }
                }
                out_p = d.add(ml);
                lit_p = lit_p.add(ll);
            }
        }};
    }

    if n >= 64 && (lits_padded32 || lits.len() >= 32) {
        let o_fast_end = unsafe { dst_end.sub(64) };
        // When `lits` has 32-byte guard padding past `lit_end`, ANY `lit_p <= lit_end` has 32 safe
        // readable bytes — so pure-match tails (`ll == 0`) NEVER exit the SIMD fast loop!
        let l_fast_end = if lits_padded32 {
            lit_end
        } else {
            unsafe { lit_end.sub(32) }
        };
        while ti < tlen && out_p <= o_fast_end && lit_p <= l_fast_end {
            let t = unsafe { *tp.add(ti) };
            let c8 = unsafe { *op.add(ti) };
            ti += 1;

            let off = next_off!(c8);
            let mut ll = (t >> 4) as usize;
            let mut ml = (t & 15) as usize + MIN;
            let big = (t >= 0xf0) | ((t & 0x0f) == 0x0f);

            if !big {
                unsafe {
                    let d = out_p.add(ll);
                    let cur_pos = (d as usize) - (dst_base as usize);
                    if !PREFIXED || off <= cur_pos {
                        if off.wrapping_sub(1) >= cur_pos {
                            return Err(bad());
                        }
                        let source = d.sub(off);
                        let tot = ll + ml;
                        #[cfg(target_arch = "aarch64")]
                        if tot <= 16 && off >= tot {
                            use std::arch::aarch64::*;
                            let a = vld1q_u8(lit_p);
                            let b = vld1q_u8(source);
                            let ix = vld1q_u8(super::SHUF.as_ptr().add(ll).cast());
                            vst1q_u8(out_p, vqtbl2q_u8(uint8x16x2_t(a, b), ix));
                            out_p = d.add(ml);
                            lit_p = lit_p.add(ll);
                            continue;
                        }
                        if ll != 0 {
                            super::copy16(lit_p, out_p);
                        }
                        if ml <= 16 && off >= ml {
                            super::copy16(source, d);
                        } else if off >= 16 {
                            super::copy16(source, d);
                            super::copy16(source.add(16), d.add(16));
                        } else if off == 1 {
                            #[cfg(target_arch = "aarch64")]
                            {
                                use std::arch::aarch64::*;
                                let v = vdupq_n_u8(*source);
                                vst1q_u8(d, v);
                                if ml > 16 {
                                    vst1q_u8(d.add(16), v);
                                }
                            }
                            #[cfg(not(target_arch = "aarch64"))]
                            super::long_match(d, off, ml);
                        } else {
                            super::long_match(d, off, ml);
                        }
                        out_p = d.add(ml);
                        lit_p = lit_p.add(ll);
                        continue;
                    } else {
                        // PREFIXED match reaching into prefix buffer.
                        if off > cur_pos + plen {
                            return Err(bad());
                        }
                        let ppos = cur_pos + plen - off;
                        #[cfg(target_arch = "aarch64")]
                        if ll + ml <= 16 && ppos + 16 <= plen {
                            use std::arch::aarch64::*;
                            let a = vld1q_u8(lit_p);
                            let b = vld1q_u8(pre_base.add(ppos));
                            let ix = vld1q_u8(super::SHUF.as_ptr().add(ll).cast());
                            vst1q_u8(out_p, vqtbl2q_u8(uint8x16x2_t(a, b), ix));
                            out_p = d.add(ml);
                            lit_p = lit_p.add(ll);
                            continue;
                        }
                        if ll != 0 {
                            super::copy16(lit_p, out_p);
                        }
                        if ppos + ml <= plen {
                            if ml <= 16 && ppos + 16 <= plen {
                                super::copy16(pre_base.add(ppos), d);
                            } else {
                                std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, ml);
                            }
                        } else {
                            let first = plen - ppos;
                            std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, first);
                            super::long_match(d.add(first), cur_pos + first, ml - first);
                        }
                        out_p = d.add(ml);
                        lit_p = lit_p.add(ll);
                        continue;
                    }
                }
            }

            // Cold `big` token (`ll == 15 || ml == 15 + MIN`).
            if ll == 15 {
                let e = read_one_len!();
                if e > n {
                    return Err(bad());
                }
                ll += e;
            }
            if ml == 15 + MIN {
                let e = read_one_len!();
                if e > n {
                    return Err(bad());
                }
                ml += e;
            }
            if lit_p > lit_end {
                return Err(bad());
            }
            let rem_lit = (lit_end as usize) - (lit_p as usize);
            let rem_out = (dst_end as usize) - (out_p as usize);
            let tot = ll.checked_add(ml).ok_or_else(bad)?;
            if ll > rem_lit || tot > rem_out {
                return Err(bad());
            }
            if tot + 64 <= rem_out && (lits_padded32 || ll + 32 <= rem_lit) {
                unsafe {
                    let d = out_p.add(ll);
                    let cur_pos = (d as usize) - (dst_base as usize);
                    if !PREFIXED || off <= cur_pos {
                        if off.wrapping_sub(1) >= cur_pos {
                            return Err(bad());
                        }
                        let source = d.sub(off);
                        if ll != 0 {
                            super::copy16(lit_p, out_p);
                            if ll > 16 {
                                super::long_literals(lit_p.add(16), out_p.add(16), ll - 16);
                            }
                        }
                        if ml <= 16 && off >= ml {
                            super::copy16(source, d);
                        } else if ml <= 32 && off >= 16 {
                            super::copy16(source, d);
                            super::copy16(source.add(16), d.add(16));
                        } else if ml <= 64 && off >= 16 {
                            super::copy16(source, d);
                            super::copy16(source.add(16), d.add(16));
                            super::copy16(source.add(32), d.add(32));
                            if ml > 48 {
                                super::copy16(source.add(48), d.add(48));
                            }
                        } else if off == 1 && ml <= 32 {
                            #[cfg(target_arch = "aarch64")]
                            {
                                use std::arch::aarch64::*;
                                let v = vdupq_n_u8(*source);
                                vst1q_u8(d, v);
                                if ml > 16 {
                                    vst1q_u8(d.add(16), v);
                                }
                            }
                            #[cfg(not(target_arch = "aarch64"))]
                            super::long_match(d, off, ml);
                        } else {
                            super::long_match(d, off, ml);
                        }
                    } else {
                        if off > cur_pos + plen {
                            return Err(bad());
                        }
                        let ppos = cur_pos + plen - off;
                        if ll != 0 {
                            super::copy16(lit_p, out_p);
                            if ll > 16 {
                                super::long_literals(lit_p.add(16), out_p.add(16), ll - 16);
                            }
                        }
                        if ppos + ml <= plen {
                            std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, ml);
                        } else {
                            let first = plen - ppos;
                            std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, first);
                            super::long_match(d.add(first), cur_pos + first, ml - first);
                        }
                    }
                    out_p = d.add(ml);
                    lit_p = lit_p.add(ll);
                }
            } else {
                safe_copy_token!(ll, ml, off);
                break;
            }
        }
        if lit_p > lit_end {
            return Err(bad());
        }
    }

    // Safe byte-exact tail for the final <= 64 bytes of output.
    while ti < tlen {
        let t = unsafe { *tp.add(ti) };
        let c8 = unsafe { *op.add(ti) };
        ti += 1;
        let off = next_off!(c8);
        let mut ll = (t >> 4) as usize;
        let mut ml = (t & 15) as usize + MIN;
        if ll == 15 {
            let e = read_one_len!();
            if e > n {
                return Err(bad());
            }
            ll += e;
        }
        if ml == 15 + MIN {
            let e = read_one_len!();
            if e > n {
                return Err(bad());
            }
            ml += e;
        }
        safe_copy_token!(ll, ml, off);
    }

    let at = (out_p as usize) - (dst_base as usize);
    let lit = (lit_p as usize) - (lit_base as usize);
    if !lens.is_empty()
        || (LOG_LEN && lbit.div_ceil(8) + 8 != lbits.len())
        || lits.len() - lit != n - at
    {
        return Err(bad());
    }
    if PAGED {
        cursor.at = n;
        cursor.rep = [r0 as usize, r1 as usize, r2 as usize];
    }
    dst[at..].copy_from_slice(&lits[lit..]);
    Ok(())
}

pub(crate) const LEN_BITS: [u8; NUM_LEN_CODES] = {
    let mut t = [0u8; NUM_LEN_CODES];
    let mut c = 32usize;
    while c < NUM_LEN_CODES {
        t[c] = (((c - 32) >> 1) + 4) as u8;
        c += 1;
    }
    t
};

pub(crate) const LEN_BASE: [u32; NUM_LEN_CODES] = {
    let mut t = [0u32; NUM_LEN_CODES];
    let mut c = 0usize;
    while c < 32 {
        t[c] = c as u32;
        c += 1;
    }
    while c < NUM_LEN_CODES {
        let k = c - 32;
        let b = (k >> 1) + 4;
        let sub = k & 1;
        t[c] = ((2 | sub) << b) as u32;
        c += 1;
    }
    t
};

pub(crate) const LEN_MASK: [u32; NUM_LEN_CODES] = {
    let mut t = [0u32; NUM_LEN_CODES];
    let mut c = 32usize;
    while c < NUM_LEN_CODES {
        let b = ((c - 32) >> 1) + 4;
        t[c] = (1u32 << b) - 1;
        c += 1;
    }
    t
};

#[inline(always)]
pub(crate) fn encode_off(off: usize) -> (u8, u32, u32) {
    debug_assert!(off >= 1 && off <= crate::MAX_WIDE_BLOCK);
    if off <= 8 {
        ((19 + off) as u8, 0, 0)
    } else {
        let v = (off - 1) as u32;
        let top = 31 - v.leading_zeros();
        let b = top - 2;
        let sub = (v >> b) & 3;
        let code = (28 + ((b - 1) << 2) + sub) as u8;
        let extra = v & ((1u32 << b) - 1);
        (code, b, extra)
    }
}

#[inline(always)]
pub(crate) fn encode_len(rem: u32) -> (u8, u32, u32) {
    debug_assert!(rem < (1 << 25));
    if rem < 32 {
        (rem as u8, 0, 0)
    } else {
        let top = 31 - rem.leading_zeros();
        let b = top - 1;
        let sub = (rem >> b) & 1;
        let code = (32 + ((b - 4) << 1) + sub) as u8;
        let extra = rem & ((1u32 << b) - 1);
        (code, b, extra)
    }
}

/// Convert raw varint `lens` slice into 72-code half-log2 `lcodes` + `lbits` (8 trailing zero guard bytes).
pub(crate) fn convert_lens(mut raw: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut codes = Vec::with_capacity(raw.len());
    let mut bits = Vec::<u8>::with_capacity(raw.len() + 16);
    let mut bptr = bits.as_mut_ptr();
    let mut acc = 0u64;
    let mut used = 0u32;
    while !raw.is_empty() {
        let v = lenin(&mut raw).expect("encoder length") as u32;
        let (code, b, extra) = encode_len(v);
        codes.push(code);
        if b != 0 {
            if bits.capacity() - ((bptr as usize) - (bits.as_ptr() as usize)) < 16 {
                let len = (bptr as usize) - (bits.as_ptr() as usize);
                unsafe { bits.set_len(len) };
                bits.reserve(len + 64);
                bptr = unsafe { bits.as_mut_ptr().add(len) };
            }
            acc |= u64::from(extra) << used;
            used += b;
            unsafe {
                bptr.cast::<u64>().write_unaligned(acc.to_le());
                let adv = (used >> 3) as usize;
                bptr = bptr.add(adv);
                acc >>= adv << 3;
                used &= 7;
            }
        }
    }
    unsafe {
        if bits.capacity() - ((bptr as usize) - (bits.as_ptr() as usize)) < 16 {
            let len = (bptr as usize) - (bits.as_ptr() as usize);
            bits.set_len(len);
            bits.reserve(16);
            bptr = bits.as_mut_ptr().add(len);
        }
        if used != 0 {
            *bptr = acc as u8;
            bptr = bptr.add(1);
        }
        bptr.write_bytes(0, 8);
        bptr = bptr.add(8);
        bits.set_len((bptr as usize) - (bits.as_ptr() as usize));
    }
    (codes, bits)
}

/// Convert `Streams`'s `(offs, low, mid, far)` into compact quarter-log2 `codes` + raw `bits`.
pub(crate) fn convert_offsets(st: &Streams) -> (Vec<u8>, Vec<u8>) {
    debug_assert!(st.lru, "Mode 44 requires true-LRU repeat codes in Streams");
    convert_slices(&st.offs, &st.low, &st.mid, &st.far)
}

fn convert_slices(offs: &[u8], low: &[u8], mid: &[u8], far: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let n = offs.len();
    let mut codes = Vec::with_capacity(n);
    let mut bits = Vec::<u8>::with_capacity(n * 3 + 16);
    let mut bptr = bits.as_mut_ptr();
    let mut acc = 0u64;
    let mut used = 0u32;
    let (mut l, mut m, mut old_far) = (0usize, 0usize, far);
    let mut total_bits = 0usize;

    for &t in offs {
        if t < 20 {
            codes.push(t);
            continue;
        }
        let z = if t < 84 {
            usize::from(t)
        } else {
            let lv = usize::from(low[l]);
            l += 1;
            if t < 212 {
                lv | (usize::from(t - 84) << 8)
            } else {
                let mv = usize::from(mid[m]);
                m += 1;
                let top = usize::from(t - 212)
                    + if t == 255 {
                        lenin(&mut old_far).expect("encoder distance")
                    } else {
                        0
                    };
                lv | (mv << 8) | (top << 16)
            }
        };
        let off = z - 19;
        let (code, b, extra) = encode_off(off);
        codes.push(code);
        if b != 0 {
            acc |= u64::from(extra) << used;
            used += b;
            total_bits += b as usize;
            unsafe {
                bptr.cast::<u64>().write_unaligned(acc.to_le());
                let adv = (used >> 3) as usize;
                bptr = bptr.add(adv);
                acc >>= adv << 3;
                used &= 7;
            }
        }
    }
    debug_assert!(l == low.len() && m == mid.len() && old_far.is_empty());
    unsafe {
        if used != 0 {
            *bptr = acc as u8;
            bptr = bptr.add(1);
        }
        bptr.write_bytes(0, 8);
        bptr = bptr.add(8);
        let len = (bptr as usize) - (bits.as_ptr() as usize);
        debug_assert_eq!(len, total_bits.div_ceil(8) + 8);
        bits.set_len(len);
    }
    (codes, bits)
}

/// Zero-copy direct Mode 44 emission appending straight into `out` (with pre-counted `tags`/`codes`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn put_direct_into_counts(
    minimum: usize,
    tags: &[u8],
    codes: &[u8],
    lens: &[u8],
    lits: &[u8],
    bits: &[u8],
    tag_ct: &[u32; 256],
    code_ct: &[u32; 256],
    out: &mut Vec<u8>,
) {
    let use_log_len = lens.len() >= 512;
    out.push(44);
    out.push(minimum as u8 | if use_log_len { 0x80 } else { 0 });
    ans::put_fast_cmd_counts(tags, tag_ct, out);
    ans::put_fast_cmd_counts(codes, code_ct, out);
    let lbits_opt = if use_log_len {
        let (lcodes, lbits) = convert_lens(lens);
        ans::put_fast_cmd(&lcodes, out);
        Some(lbits)
    } else {
        ans::put_fast_cmd(lens, out);
        None
    };
    ans::put_fast_huff(lits, out);
    out.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    out.extend_from_slice(bits);
    if let Some(lbits) = lbits_opt {
        out.extend_from_slice(&(lbits.len() as u32).to_le_bytes());
        out.extend_from_slice(&lbits);
    }
}

/// Zero-copy direct Mode 44 emission appending straight into `out` (used by streaming L01 pages!).
pub(crate) fn put_direct_into(
    minimum: usize,
    tags: &[u8],
    codes: &[u8],
    lens: &[u8],
    lits: &[u8],
    bits: &[u8],
    out: &mut Vec<u8>,
) {
    let use_log_len = lens.len() >= 512;
    out.push(44);
    out.push(minimum as u8 | if use_log_len { 0x80 } else { 0 });
    ans::put_fast_cmd(tags, out);
    ans::put_fast_cmd(codes, out);
    let lbits_opt = if use_log_len {
        let (lcodes, lbits) = convert_lens(lens);
        ans::put_fast_cmd(&lcodes, out);
        Some(lbits)
    } else {
        ans::put_fast_cmd(lens, out);
        None
    };
    ans::put_fast_huff(lits, out);
    out.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    out.extend_from_slice(bits);
    if let Some(lbits) = lbits_opt {
        out.extend_from_slice(&(lbits.len() as u32).to_le_bytes());
        out.extend_from_slice(&lbits);
    }
}

/// Direct Mode 44 emission (for 1-pass L1/L3 encoders with pre-built quarter-log2 `codes` & `bits`).
pub(crate) fn put_direct(
    minimum: usize,
    tags: &[u8],
    codes: &[u8],
    lens: &[u8],
    lits: &[u8],
    bits: &[u8],
    entropy: (usize, usize),
) -> Vec<u8> {
    let use_log_len = lens.len() >= 512;
    let mut out = Vec::with_capacity(lits.len() + codes.len() + bits.len() + 128);
    let fast = if entropy == (0, 0) { (0, 2) } else { entropy };
    if fast == (0, 2) {
        put_direct_into(minimum, tags, codes, lens, lits, bits, &mut out);
        return out;
    }
    out.push(44);
    out.push(minimum as u8 | if use_log_len { 0x80 } else { 0 });
    let pick_cmd = |v: &[u8]| if v.len() >= 24_576 { fast } else { (0, 2) };
    let pick_lit = |v: &[u8]| if v.len() >= 65_536 { fast } else { (0, 2) };
    ans::put_config(tags, &mut out, 0.985, 0, pick_cmd(tags));
    ans::put_config(codes, &mut out, 0.985, 0, pick_cmd(codes));
    let lbits_opt = if use_log_len {
        let (lcodes, lbits) = convert_lens(lens);
        ans::put_config(&lcodes, &mut out, 0.985, 0, (0, 2));
        Some(lbits)
    } else {
        ans::put_config(lens, &mut out, 0.985, 0, (0, 2));
        None
    };
    ans::put_config(lits, &mut out, 0.985, 0, pick_lit(lits));
    out.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    out.extend_from_slice(bits);
    if let Some(lbits) = lbits_opt {
        out.extend_from_slice(&(lbits.len() as u32).to_le_bytes());
        out.extend_from_slice(&lbits);
    }
    out
}

/// Encode `Streams` as Mode 44 (`mode`: 0 = fast, 1 = tight, 2 = optimal).
pub(crate) fn put(
    st: &Streams,
    mode: u8,
    custom_lits: Option<&[u8]>,
    custom_offs: Option<&[u8]>,
    precomputed: Option<(&[u8], &[u8])>,
) -> Vec<u8> {
    put_with_tags(st, mode, None, custom_lits, custom_offs, precomputed)
}

pub(crate) fn put_with_tags(
    st: &Streams,
    mode: u8,
    custom_tags: Option<&[u8]>,
    custom_lits: Option<&[u8]>,
    custom_offs: Option<&[u8]>,
    precomputed: Option<(&[u8], &[u8])>,
) -> Vec<u8> {
    let owned;
    let (codes, bits): (&[u8], &[u8]) = if let Some(pair) = precomputed {
        pair
    } else {
        owned = convert_offsets(st);
        (&owned.0, &owned.1)
    };
    let use_log_len = st.lens.len() >= 32;
    let mut out = Vec::with_capacity(st.lits.len() + codes.len() + bits.len() + 128);
    out.push(44);
    out.push(st.minimum as u8 | if use_log_len { 0x80 } else { 0 });
    let emit = |v: &[u8], dst: &mut Vec<u8>| match mode {
        0 => ans::put_config(v, dst, 0.985, 0, st.entropy),
        1 => ans::put_tight(v, dst),
        3 => ans::put_tight_fast(v, dst),
        _ => ans::put_optimal(v, dst),
    };
    if let Some(ct) = custom_tags {
        out.extend_from_slice(ct);
    } else {
        emit(&st.tag, &mut out);
    }
    if let Some(co) = custom_offs {
        out.extend_from_slice(co);
    } else {
        emit(codes, &mut out);
    }
    let lbits_opt = if use_log_len {
        let (lcodes, lbits) = convert_lens(&st.lens);
        emit(&lcodes, &mut out);
        Some(lbits)
    } else {
        emit(&st.lens, &mut out);
        None
    };
    if let Some(cl) = custom_lits {
        out.extend_from_slice(cl);
    } else {
        emit(&st.lits, &mut out);
    }
    out.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    out.extend_from_slice(bits);
    if let Some(lbits) = lbits_opt {
        out.extend_from_slice(&(lbits.len() as u32).to_le_bytes());
        out.extend_from_slice(&lbits);
    }
    out
}

pub(crate) fn read(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let min = take(&mut p, 1)?[0];
    let mut cursor = super::pages::Cursor::default();
    let no_pre = || Ok((std::ptr::null(), 0));
    match min {
        3 => decode_core::<3, false, false, false, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, &mut cursor),
        4 => decode_core::<4, false, false, false, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, &mut cursor),
        131 => decode_core::<3, false, false, true, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, &mut cursor),
        132 => decode_core::<4, false, false, true, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, &mut cursor),
        _ => Err(bad()),
    }
}

pub(crate) fn read_and_signal_prefix(
    mut p: &[u8],
    signal_at: usize,
    on_prefix: impl FnOnce(&[u8]),
    dst: &mut [u8],
) -> Result<()> {
    let min = take(&mut p, 1)?[0];
    let mut cursor = super::pages::Cursor::default();
    let no_pre = || Ok((std::ptr::null(), 0));
    match min {
        3 => decode_core::<3, false, false, false, true>(p, no_pre, signal_at, Some(on_prefix), dst, &mut cursor),
        4 => decode_core::<4, false, false, false, true>(p, no_pre, signal_at, Some(on_prefix), dst, &mut cursor),
        131 => decode_core::<3, false, false, true, true>(p, no_pre, signal_at, Some(on_prefix), dst, &mut cursor),
        132 => decode_core::<4, false, false, true, true>(p, no_pre, signal_at, Some(on_prefix), dst, &mut cursor),
        _ => Err(bad()),
    }
}

pub(crate) fn read_with_prefix(p: &[u8], prefix: &[u8], dst: &mut [u8]) -> Result<()> {
    read_with_prefix_wait(p, || Ok((prefix.as_ptr(), prefix.len())), dst)
}

pub(crate) fn read_with_prefix_wait(
    mut p: &[u8],
    wait_prefix: impl FnOnce() -> Result<(*const u8, usize)>,
    dst: &mut [u8],
) -> Result<()> {
    let min = take(&mut p, 1)?[0];
    let mut cursor = super::pages::Cursor::default();
    match min {
        3 => decode_core::<3, false, true, false, false>(p, wait_prefix, 0, None::<fn(&[u8])>, dst, &mut cursor),
        4 => decode_core::<4, false, true, false, false>(p, wait_prefix, 0, None::<fn(&[u8])>, dst, &mut cursor),
        131 => decode_core::<3, false, true, true, false>(p, wait_prefix, 0, None::<fn(&[u8])>, dst, &mut cursor),
        132 => decode_core::<4, false, true, true, false>(p, wait_prefix, 0, None::<fn(&[u8])>, dst, &mut cursor),
        _ => Err(bad()),
    }
}

pub(crate) fn read_paged(
    mut p: &[u8],
    dst: &mut [u8],
    cursor: &mut super::pages::Cursor,
) -> Result<()> {
    let min = take(&mut p, 1)?[0];
    let no_pre = || Ok((std::ptr::null(), 0));
    match min {
        3 => decode_core::<3, true, false, false, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, cursor),
        4 => decode_core::<4, true, false, false, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, cursor),
        131 => decode_core::<3, true, false, true, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, cursor),
        132 => decode_core::<4, true, false, true, false>(p, no_pre, 0, None::<fn(&[u8])>, dst, cursor),
        _ => Err(bad()),
    }
}

pub(crate) fn read_paged_with_prefix(
    mut p: &[u8],
    prefix: &[u8],
    dst: &mut [u8],
    cursor: &mut super::pages::Cursor,
) -> Result<()> {
    let min = take(&mut p, 1)?[0];
    let pre = || Ok((prefix.as_ptr(), prefix.len()));
    match min {
        3 => decode_core::<3, true, true, false, false>(p, pre, 0, None::<fn(&[u8])>, dst, cursor),
        4 => decode_core::<4, true, true, false, false>(p, pre, 0, None::<fn(&[u8])>, dst, cursor),
        131 => decode_core::<3, true, true, true, false>(p, pre, 0, None::<fn(&[u8])>, dst, cursor),
        132 => decode_core::<4, true, true, true, false>(p, pre, 0, None::<fn(&[u8])>, dst, cursor),
        _ => Err(bad()),
    }
}

/// Encode slices of an already-parsed page directly as Mode 44 (used by `pages` v2).
#[allow(clippy::too_many_arguments)]
pub(crate) fn put_page(
    minimum: usize,
    tags: &[u8],
    offs: &[u8],
    lens: &[u8],
    lits: &[u8],
    low: &[u8],
    mid: &[u8],
    far: &[u8],
    mode: u8,
    custom_lits: Option<&[u8]>,
    try_ctx_cmds: bool,
    page_raw: usize,
) -> Vec<u8> {
    let (codes, bits) = convert_slices(offs, low, mid, far);
    let use_log_len = lens.len() >= 32;
    let mut out = Vec::with_capacity(lits.len() + codes.len() + bits.len() + 128);
    out.push(44);
    out.push(minimum as u8 | if use_log_len { 0x80 } else { 0 });
    let emit = |v: &[u8], dst: &mut Vec<u8>| match mode {
        0 => ans::put_config(v, dst, 0.985, 0, (0, 0)),
        1 => ans::put_tight(v, dst),
        3 => ans::put_tight_fast(v, dst),
        _ => ans::put_optimal(v, dst),
    };
    if try_ctx_cmds && tags.len() >= 4_096 && tags.len() * 5 <= page_raw {
        let mut plain = Vec::new();
        emit(tags, &mut plain);
        let limit = plain.len().saturating_sub(plain.len() / 128 + 32);
        if let Some(ctx) = crate::context::candidate_compact(tags, None, limit) {
            out.extend_from_slice(&ctx);
        } else {
            out.extend_from_slice(&plain);
        }
    } else {
        emit(tags, &mut out);
    }
    if try_ctx_cmds && codes.len() >= 4_096 && codes.len() * 5 <= page_raw {
        let mut plain = Vec::new();
        emit(&codes, &mut plain);
        let mut limit = plain.len().saturating_sub(plain.len() / 128 + 32);
        let mut best: Option<Vec<u8>> = None;
        if let Some(c) = crate::context::candidate_compact(&codes, Some(tags), limit) {
            limit = c.len();
            best = Some(c);
        }
        if let Some(c) = crate::context::candidate_compact(&codes, None, limit) {
            best = Some(c);
        }
        if let Some(c) = best {
            out.extend_from_slice(&c);
        } else {
            out.extend_from_slice(&plain);
        }
    } else {
        emit(&codes, &mut out);
    }
    let lbits_opt = if use_log_len {
        let (lcodes, lbits) = convert_lens(lens);
        emit(&lcodes, &mut out);
        Some(lbits)
    } else {
        emit(lens, &mut out);
        None
    };
    if let Some(cl) = custom_lits {
        out.extend_from_slice(cl);
    } else {
        emit(lits, &mut out);
    }
    out.extend_from_slice(&(bits.len() as u32).to_le_bytes());
    out.extend_from_slice(&bits);
    if let Some(lbits) = lbits_opt {
        out.extend_from_slice(&(lbits.len() as u32).to_le_bytes());
        out.extend_from_slice(&lbits);
    }
    out
}

#[inline(always)]
fn resolve_lru_special_branchless(c: u32, nr0: u32, nr1: u32, nr2: u32) -> (u32, [u32; 3]) {
    let delta = nr0.wrapping_add(c).wrapping_sub(11);
    let val = if c == 0 {
        nr0
    } else if c == 1 {
        nr1
    } else if c == 2 {
        nr2
    } else {
        delta
    };
    let ur2 = if c <= 1 { nr2 } else { nr1 };
    let ur1 = if c == 0 { nr1 } else { nr0 };
    (val, [val, ur1, ur2])
}

struct LogoffDecScratch {
    tags: Vec<u8>,
    offs: Vec<u8>,
    lens: Vec<u8>,
    lits: Vec<u8>,
}
static DEC_SCRATCH: crate::Pool<LogoffDecScratch> = crate::Pool::new();

fn decode_core<
    const MIN: usize,
    const PAGED: bool,
    const PREFIXED: bool,
    const LOG_LEN: bool,
    const SIGNAL: bool,
>(
    mut p: &[u8],
    wait_prefix: impl FnOnce() -> Result<(*const u8, usize)>,
    signal_at: usize,
    mut on_prefix: Option<impl FnOnce(&[u8])>,
    dst: &mut [u8],
    cursor: &mut super::pages::Cursor,
) -> Result<()> {
    DEC_SCRATCH.with(
        || LogoffDecScratch {
            tags: Vec::new(),
            offs: Vec::new(),
            lens: Vec::new(),
            lits: Vec::new(),
        },
        |sc| {
    let n = dst.len();
    let size = if PAGED {
        n.checked_sub(cursor.at).ok_or_else(bad)?
    } else {
        n
    };
    let tags = ans::get_into(&mut p, size / MIN, &mut sc.tags)?;
    let offs = ans::get_context_into(&mut p, tags.len(), Some(&tags), &mut sc.offs)?;
    if offs.len() != tags.len() {
        return Err(bad());
    }
    let lens_owned = ans::get_into(&mut p, size, &mut sc.lens)?;
    let mut lens = &lens_owned[..];
    let (borrowed_lits, scratch_len): (Option<&[u8]>, usize) =
        match ans::get_into(&mut p, size, &mut sc.lits)? {
            ans::DecBuf::Borrowed(sl) => (Some(sl), 0),
            ans::DecBuf::Scratch(sl) => (None, sl.len()),
        };
    let (lits, lits_padded32): (&[u8], bool) = if let Some(sl) = borrowed_lits {
        (sl, false)
    } else {
        sc.lits.reserve(32);
        unsafe {
            sc.lits.as_mut_ptr().add(scratch_len).write_bytes(0, 32);
        }
        (&sc.lits[..scratch_len], true)
    };
    let blen = u32in(&mut p)?;
    if blen < 8 || blen > tags.len() * 3 + 16 {
        return Err(bad());
    }
    let bits = take(&mut p, blen)?;
    let lbits: &[u8] = if LOG_LEN {
        let lblen = u32in(&mut p)?;
        if lblen < 8 || lblen > lens.len() * 3 + 16 {
            return Err(bad());
        }
        take(&mut p, lblen)?
    } else {
        &[]
    };
    if !p.is_empty() {
        return Err(bad());
    }
    // Pipelined prefix synchronization: entropy decoding above ran in parallel with prefix decode!
    let prefix: &[u8] = if PREFIXED {
        let (pp, pl) = wait_prefix()?;
        unsafe { std::slice::from_raw_parts(pp, pl) }
    } else {
        &[]
    };

    if !SIGNAL {
        return decode_fused::<MIN, PAGED, PREFIXED, LOG_LEN>(
            &tags,
            &offs,
            lens,
            lits,
            lits_padded32,
            bits,
            lbits,
            prefix,
            dst,
            cursor,
        );
    }
    let prefetch = n > crate::MAX_BLOCK;

    let payload_bits = (bits.len() - 8) * 8;
    let bptr = bits.as_ptr();
    let mut bit = 0usize;
    let lpayload_bits = if LOG_LEN { (lbits.len() - 8) * 8 } else { 0 };
    let lbptr = lbits.as_ptr();
    let mut lbit = 0usize;

    let init_rep = if PAGED { cursor.rep } else { [1usize, 4, 8] };
    let mut r = [
        init_rep[0] as u32 + 19,
        init_rep[1] as u32 + 19,
        init_rep[2] as u32 + 19,
    ];
    let mut at = if PAGED { cursor.at } else { 0usize };
    let mut lit = 0usize;
    let mut f_uninit = std::mem::MaybeUninit::<Fields>::uninit();
    let f = unsafe { f_uninit.assume_init_mut() };
    let early = n > (4 << 20);
    let batch = if early { 32 } else { BATCH };
    let mut abs_uninit = std::mem::MaybeUninit::<[u32; BATCH + 3]>::uninit();
    let abs: &mut [u32; BATCH + 3] = unsafe { abs_uninit.assume_init_mut() };
    abs[0] = 0;
    abs[1] = 0;
    abs[2] = 0;

    for (ts, os) in tags.chunks(batch).zip(offs.chunks(batch)) {
        let start = at;
        let lstart = lit;
        let ap = abs.as_mut_ptr();
        let op = os.as_ptr();

        let mut j = 0usize;
        #[cfg(target_arch = "aarch64")]
        while j + 16 <= ts.len() {
            unsafe {
                use std::arch::aarch64::*;
                // 1. Single NEON load + validate all 16 codes <= MAX_CODE (115).
                let o0 = vld1q_u8(op.add(j));
                if vmaxvq_u8(o0) > MAX_CODE {
                    return Err(bad());
                }
                // 2. Exact EXTRA_BITS for all 16 codes in 2 NEON ops + 8-lane prefix sums (<= 176).
                let eb = vshrq_n_u8::<2>(vqsubq_u8(o0, vdupq_n_u8(24)));
                let z8 = vdup_n_u8(0);
                let lo = vget_low_u8(eb);
                let lo = vadd_u8(lo, vext_u8::<7>(z8, lo));
                let lo = vadd_u8(lo, vext_u8::<6>(z8, lo));
                let inc_lo = vadd_u8(lo, vext_u8::<4>(z8, lo));
                let sum_lo = vget_lane_u8::<7>(inc_lo) as usize;
                let pos_lo = vget_lane_u64::<0>(vreinterpret_u64_u8(vext_u8::<7>(z8, inc_lo)));

                let hi = vget_high_u8(eb);
                let hi = vadd_u8(hi, vext_u8::<7>(z8, hi));
                let hi = vadd_u8(hi, vext_u8::<6>(z8, hi));
                let inc_hi = vadd_u8(hi, vext_u8::<4>(z8, hi));
                let sum_hi = vget_lane_u8::<7>(inc_hi) as usize;
                let pos_hi = vget_lane_u64::<0>(vreinterpret_u64_u8(vext_u8::<7>(z8, inc_hi)));

                if bit + sum_lo + sum_hi > payload_bits {
                    return Err(bad());
                }

                // 3. Fully independent out-of-order bit extractions using single 64-bit OFF_LUT.
                macro_rules! extract8 {
                    ($base_bit:expr, $pos_word:expr, $off_idx:expr) => {{
                        let bb = $base_bit;
                        let pw = $pos_word;
                        let oi = $off_idx;
                        let dst = ap.add(oi + 3);
                        let src = op.add(oi);
                        macro_rules! lane {
                            ($k:expr) => {{
                                let c = *src.add($k) as usize;
                                let lut = *OFF_LUT.get_unchecked(c);
                                let bk = bb + (((pw >> ($k * 8)) & 0xff) as usize);
                                let raw = bptr.add(bk >> 3).cast::<u64>().read_unaligned().to_le()
                                    >> (bk & 7);
                                *dst.add($k) = (lut as u32) + ((raw as u32) & ((lut >> 32) as u32));
                            }};
                        }
                        lane!(0);
                        lane!(1);
                        lane!(2);
                        lane!(3);
                        lane!(4);
                        lane!(5);
                        lane!(6);
                        lane!(7);
                    }};
                }
                if sum_lo == 0 {
                    let w16 = vmovl_u8(vget_low_u8(o0));
                    vst1q_u32(ap.add(j + 3), vmovl_u16(vget_low_u16(w16)));
                    vst1q_u32(ap.add(j + 7), vmovl_high_u16(w16));
                } else {
                    extract8!(bit, pos_lo, j);
                }
                if sum_hi == 0 {
                    let w16 = vmovl_high_u8(o0);
                    vst1q_u32(ap.add(j + 11), vmovl_u16(vget_low_u16(w16)));
                    vst1q_u32(ap.add(j + 15), vmovl_high_u16(w16));
                } else {
                    extract8!(bit + sum_lo, pos_hi, j + 8);
                }
                bit += sum_lo + sum_hi;

                // 4. Branchless true-LRU resolution for special codes (< 20).
                // On dense-repeat streams (>= 4 specials in 16, e.g. URLs/XML), track `r` directly
                // in registers to avoid 5-cycle store-to-load forwarding stalls on `abs[idx-1..3]`!
                let special = vcltq_u8(o0, vdupq_n_u8(20));
                let mut m = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(special),
                ))) & 0x1111111111111111;
                if m == 0 {
                    r = [*ap.add(j + 18), *ap.add(j + 17), *ap.add(j + 16)];
                } else if m.count_ones() >= 4 {
                    let mut r0 = r[0];
                    let mut r1 = r[1];
                    let mut r2 = r[2];
                    let p_abs = ap.add(j + 3);
                    for k in 0..16usize {
                        let v = *p_abs.add(k);
                        if v >= 20 {
                            r2 = r1;
                            r1 = r0;
                            r0 = v;
                        } else {
                            let (val, nr) = resolve_lru_special_branchless(v, r0, r1, r2);
                            *p_abs.add(k) = val;
                            r0 = nr[0];
                            r1 = nr[1];
                            r2 = nr[2];
                        }
                    }
                    r = [r0, r1, r2];
                } else {
                    let mut prev = j + 2;
                    while m != 0 {
                        let idx = j + 3 + (m.trailing_zeros() / 4) as usize;
                        m &= m - 1;
                        let gap = idx - (prev + 1);
                        let a1 = *ap.add(idx - 1);
                        let a2 = *ap.add(idx - 2);
                        let a3 = *ap.add(idx - 3);
                        let nr2 = if gap >= 3 {
                            a3
                        } else if gap == 2 {
                            r[0]
                        } else if gap == 1 {
                            r[1]
                        } else {
                            r[2]
                        };
                        let nr1 = if gap >= 2 {
                            a2
                        } else if gap == 1 {
                            r[0]
                        } else {
                            r[1]
                        };
                        let nr0 = if gap >= 1 { a1 } else { r[0] };
                        let (val, nr) = resolve_lru_special_branchless(*ap.add(idx), nr0, nr1, nr2);
                        *ap.add(idx) = val;
                        r = nr;
                        prev = idx;
                    }
                    let end_gap = (j + 19) - (prev + 1);
                    let e1 = *ap.add(j + 18);
                    let e2 = *ap.add(j + 17);
                    let e3 = *ap.add(j + 16);
                    let nr2 = if end_gap >= 3 {
                        e3
                    } else if end_gap == 2 {
                        r[0]
                    } else if end_gap == 1 {
                        r[1]
                    } else {
                        r[2]
                    };
                    let nr1 = if end_gap >= 2 {
                        e2
                    } else if end_gap == 1 {
                        r[0]
                    } else {
                        r[1]
                    };
                    let nr0 = if end_gap >= 1 { e1 } else { r[0] };
                    r = [nr0, nr1, nr2];
                }

                // 5. NEON tag/length prefix sum & source bounds validation.
                let mut read_len = || -> Result<usize> {
                    if LOG_LEN {
                        let (&c8, rest) = lens.split_first().ok_or_else(bad)?;
                        lens = rest;
                        if c8 < 32 {
                            Ok(c8 as usize)
                        } else if c8 <= MAX_LEN_CODE {
                            let c = c8 as usize;
                            let b = *LEN_BITS.get_unchecked(c) as usize;
                            if lbit + b > lpayload_bits {
                                return Err(bad());
                            }
                            let raw = lbptr.add(lbit >> 3).cast::<u64>().read_unaligned().to_le()
                                >> (lbit & 7);
                            lbit += b;
                            Ok((*LEN_BASE.get_unchecked(c)
                                + ((raw as u32) & *LEN_MASK.get_unchecked(c)))
                                as usize)
                        } else {
                            Err(bad())
                        }
                    } else {
                        lenin(&mut lens)
                    }
                };
                if PREFIXED {
                    prep16_prefix::<MIN, false>(
                        f,
                        j,
                        ts.as_ptr().add(j),
                        op.add(j),
                        abs,
                        &mut read_len,
                        &mut at,
                        &mut lit,
                        n,
                        prefix.len() as u32,
                    )?
                } else {
                    prep16::<MIN, false, false>(
                        f,
                        j,
                        ts.as_ptr().add(j),
                        op.add(j),
                        abs,
                        &mut read_len,
                        &mut at,
                        &mut lit,
                        n,
                        0,
                        0,
                    )?
                }
            }
            if early {
                for h in j..j + 16 {
                    if (!PREFIXED || f.src[h] < BOOK_BIT) && f.dst[h] - f.src[h] >= 32768 {
                        let p = dst.as_ptr().wrapping_add(f.src[h] as usize);
                        unsafe {
                            core::arch::asm!(
                                "prfm pldl1keep, [{p}]",
                                p = in(reg) p,
                                options(readonly, nostack, preserves_flags)
                            );
                        }
                    }
                }
            }
            j += 16;
        }
        for j in j..ts.len() {
            let t = ts[j];
            let c8 = os[j];
            if c8 > MAX_CODE {
                return Err(bad());
            }
            let c = c8 as usize;
            let b = EXTRA_BITS[c] as usize;
            if bit + b > payload_bits {
                return Err(bad());
            }
            let lut = OFF_LUT[c];
            let raw =
                unsafe { bptr.add(bit >> 3).cast::<u64>().read_unaligned().to_le() } >> (bit & 7);
            let raw_val = (lut as u32) + ((raw as u32) & ((lut >> 32) as u32));
            bit += b;
            let code = if raw_val >= 20 {
                r = [raw_val, r[0], r[1]];
                raw_val
            } else {
                let (val, nr) = resolve_lru_special_branchless(raw_val, r[0], r[1], r[2]);
                r = nr;
                val
            };
            abs[j + 3] = code;
            let mut ll = (t >> 4) as usize;
            let mut ml = (t & 15) as usize + MIN;
            let mut read_one_len = || -> Result<usize> {
                if LOG_LEN {
                    let (&c8, rest) = lens.split_first().ok_or_else(bad)?;
                    lens = rest;
                    if c8 < 32 {
                        Ok(c8 as usize)
                    } else if c8 <= MAX_LEN_CODE {
                        let c = c8 as usize;
                        let b = LEN_BITS[c] as usize;
                        if lbit + b > lpayload_bits {
                            return Err(bad());
                        }
                        let raw =
                            unsafe { lbptr.add(lbit >> 3).cast::<u64>().read_unaligned().to_le() }
                                >> (lbit & 7);
                        lbit += b;
                        Ok((LEN_BASE[c] + ((raw as u32) & LEN_MASK[c])) as usize)
                    } else {
                        Err(bad())
                    }
                } else {
                    lenin(&mut lens)
                }
            };
            if ll == 15 {
                let e = read_one_len()?;
                if e > n {
                    return Err(bad());
                }
                ll += e;
            }
            if ml == 15 + MIN {
                let e = read_one_len()?;
                if e > n {
                    return Err(bad());
                }
                ml += e;
            }
            let off = code.wrapping_sub(19) as usize;
            let d = at + ll;
            let source = if PREFIXED {
                if off == 0 || off > d + prefix.len() {
                    return Err(bad());
                }
                if off <= d {
                    (d - off) as u32
                } else {
                    BOOK_BIT | ((d + prefix.len() - off) as u32)
                }
            } else {
                if off == 0 || off > d {
                    return Err(bad());
                }
                (d - off) as u32
            };
            f.ll[j] = ll as u32;
            f.ml[j] = ml as u32;
            f.src[j] = source;
            f.dst[j] = d as u32;
            f.lit[j] = lit as u32;
            lit += ll;
            at += ll + ml;
        }
        if at > n || lit > lits.len() {
            return Err(bad());
        }
        let run = Ready {
            start,
            lstart,
            at,
            lit,
            count: ts.len(),
        };
        if PREFIXED {
            restore_ready_prefix(dst, &lits, prefix, f, run, early, prefetch);
        } else {
            restore_ready::<false>(dst, &lits, &[], f, run, early, prefetch);
        }
        if SIGNAL && at >= signal_at {
            if let Some(cb) = on_prefix.take() {
                cb(&dst[..signal_at]);
            }
        }
    }

    if !lens.is_empty()
        || bit.div_ceil(8) + 8 != bits.len()
        || (LOG_LEN && lbit.div_ceil(8) + 8 != lbits.len())
        || lits.len() - lit != n - at
    {
        return Err(bad());
    }
    if PAGED {
        cursor.at = n;
        cursor.rep = [
            r[0].wrapping_sub(19) as usize,
            r[1].wrapping_sub(19) as usize,
            r[2].wrapping_sub(19) as usize,
        ];
    }
    dst[at..].copy_from_slice(&lits[lit..]);
    if SIGNAL {
        if let Some(cb) = on_prefix.take() {
            cb(&dst[..signal_at]);
        }
    }
    Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_all_offset_classes_and_corrupt_rejection() {
        const BASE: usize = 2 << 20;
        let mut raw: Vec<u8> = (0..BASE + 8192)
            .map(|v| ((v.wrapping_mul(7919) ^ (v >> 7)) % 251) as u8)
            .collect();
        for min in [3usize, 4] {
            let mut st = Streams::new();
            st.minimum = min;
            st.lru = true;
            let mut anchor = 0;
            let dists = [
                1usize, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 15, 16, 17, 63, 64, 65, 255, 256, 4096,
                32748, 32749, 65535, 65536, 200_000, 1_500_000, 1_500_000, 1_500_000, 200_000,
                65536, 1_500_000, 1_500_003, 1_499_998, 200_000, 200_000, 1_499_998,
            ];
            let mut at = BASE;
            for (j, &d) in dists.iter().enumerate() {
                // Mix short, medium (18..49), and long (50..300) matches to exercise LOG_LEN!
                let ml = match j % 4 {
                    0 => 9,
                    1 => 24,
                    2 => 53,
                    _ => 180,
                };
                for k in 0..ml {
                    raw[at + k] = raw[at - d + k];
                }
                st.emit(&raw, anchor, at, ml, d);
                anchor = at + ml;
                at = anchor + (j % 25) + 1;
            }
            st.lits.extend_from_slice(&raw[anchor..]);
            let wire = put(&st, 2, None, None, None);
            assert_eq!(wire[1], min as u8 | 0x80);
            let mut dst = vec![0xa5; raw.len() + 32];
            crate::decode(&wire, &mut dst[16..16 + raw.len()]).unwrap();
            assert_eq!(dst[16..16 + raw.len()], raw);
            assert!(
                dst[..16]
                    .iter()
                    .chain(&dst[16 + raw.len()..])
                    .all(|&b| b == 0xa5)
            );
            assert!(crate::decode(&wire[..wire.len() - 1], &mut dst[16..16 + raw.len()]).is_err());
        }
    }
}
