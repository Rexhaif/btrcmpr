pub(crate) mod short;
// Length-limited prefix codes and a multi-symbol decode table.
use crate::{Result, bad, take, u32in};
const K: usize = 11;
const SIZE: usize = 1 << K;
fn lengths(counts: &[u32; 256]) -> [u8; 256] {
    let mut sorted = [0usize; 256];
    let mut ns = 0usize;
    for i in 0..256 {
        if counts[i] != 0 {
            sorted[ns] = i;
            ns += 1;
        }
    }
    let sorted = &mut sorted[..ns];
    sorted.sort_unstable_by_key(|&i| (counts[i], i));
    let mut weights = [0u32; 512];
    weights[..256].copy_from_slice(counts);
    let mut parents = [0u16; 512];
    let (mut leaf, mut branch) = (0, 256);
    let mut next = 256;
    // Leaves and merged nodes are each in increasing weight order.
    for _ in 1..sorted.len() {
        let mut pop = || {
            if leaf < sorted.len() && (branch == next || weights[sorted[leaf]] <= weights[branch]) {
                leaf += 1;
                sorted[leaf - 1]
            } else {
                branch += 1;
                branch - 1
            }
        };
        let (x, y) = (pop(), pop());
        weights[next] = weights[x] + weights[y];
        parents[x] = next as u16;
        parents[y] = next as u16;
        next += 1;
    }
    let mut depths = [0usize; 512];
    let mut buckets = [0; K + 1];
    let mut units = 0;
    for i in (0..next - 1).rev() {
        depths[i] = depths[parents[i] as usize] + 1;
        if i < 256 && counts[i] != 0 {
            let l = depths[i].min(K);
            buckets[l] += 1;
            units += 1 << (K - l)
        }
    }
    while units > SIZE {
        let j = (1..K).rev().find(|&j| buckets[j] > 0).unwrap();
        buckets[j] -= 1;
        buckets[j + 1] += 2;
        buckets[K] -= 1;
        units -= 1
    }
    sorted.reverse();
    let mut lens = [0u8; 256];
    let mut at = 0;
    for (l, &n) in buckets.iter().enumerate().skip(1) {
        for &i in &sorted[at..at + n] {
            lens[i] = l as u8
        }
        at += n
    }
    lens
}
fn codes(lens: &[u8; 256]) -> Result<[u16; 256]> {
    let mut count = [0u32; K + 1];
    for &l in lens {
        if l as usize > K {
            return Err(bad());
        }
        count[l as usize] += 1
    }
    count[0] = 0;
    let mut next = [0u32; K + 1];
    for i in 1..=K {
        next[i] = (next[i - 1] + count[i - 1]) * 2
    }
    if next[K] + count[K] != SIZE as u32 {
        return Err(bad());
    }
    let mut table = [0; 256];
    for i in 0..256 {
        let l = lens[i] as usize;
        if l != 0 {
            let val = next[l];
            next[l] += 1;
            table[i] = (val.reverse_bits() >> (32 - l)) as u16
        }
    }
    Ok(table)
}
#[inline]
fn put_var_u32(out: &mut Vec<u8>, mut v: u32) {
    while v >= 128 {
        out.push((v as u8) | 128);
        v >>= 7;
    }
    out.push(v as u8);
}
#[inline]
fn get_var_u32(p: &mut &[u8]) -> Result<usize> {
    let mut v = 0u32;
    let mut sh = 0u32;
    for _ in 0..5 {
        let b = take(p, 1)?[0];
        if sh == 28 && b >= 16 {
            return Err(bad());
        }
        v |= u32::from(b & 127) << sh;
        if b < 128 {
            return Ok(v as usize);
        }
        sh += 7;
    }
    Err(bad())
}

pub fn put_fast(data: &[u8], counts: &[u32; 256], out: &mut Vec<u8>) -> bool {
    put_core(data, counts, out, None)
}

pub fn put(
    data: &[u8],
    counts: &[u32; 256],
    out: &mut Vec<u8>,
    ideal: f64,
    tol: f64,
) -> bool {
    put_core(data, counts, out, Some(ideal * tol + 1200.))
}

fn put_core(
    data: &[u8],
    counts: &[u32; 256],
    out: &mut Vec<u8>,
    max_bits: Option<f64>,
) -> bool {
    let lens = lengths(counts);
    let nbits: usize = lens
        .iter()
        .zip(counts)
        .map(|(&l, &c)| l as usize * c as usize)
        .sum();
    let mut present = [0u8; 32];
    let mut n_active = 0usize;
    let mut last_byte = 0usize;
    for i in 0..256 {
        if lens[i] != 0 {
            present[i >> 3] |= 1 << (i & 7);
            n_active += 1;
            last_byte = i >> 3;
        }
    }
    let use_bitmap = 1 + (last_byte + 1) + n_active.div_ceil(2) < 129;
    let hdr_bytes = if use_bitmap {
        2 + (last_byte + 1) + n_active.div_ceil(2)
    } else {
        130
    };
    if let Some(lim) = max_bits {
        if nbits as f64 > lim || nbits / 8 + hdr_bytes + 12 >= data.len() {
            return false;
        }
    } else if nbits / 8 + hdr_bytes + 12 >= (data.len() * 985) / 1000 {
        return false;
    }
    let tab = codes(&lens).unwrap();
    let mut enc = [0u32; 256];
    for i in 0..256 {
        enc[i] = u32::from(tab[i]) | (u32::from(lens[i]) << 16);
    }
    out.reserve(hdr_bytes + nbits / 8 + 32);
    // Mode 10: compact 4-lane Huffman (bitmap+active nibbles, varint lane nb, zero trailing guards).
    out.push(10);
    if use_bitmap {
        out.push(last_byte as u8);
        out.extend_from_slice(&present[..=last_byte]);
        let mut odd = false;
        let mut pack = 0u8;
        for &l in &lens {
            if l != 0 {
                if !odd {
                    pack = l;
                    odd = true;
                } else {
                    out.push(pack | (l << 4));
                    odd = false;
                }
            }
        }
        if odd {
            out.push(pack);
        }
    } else {
        out.push(0x80);
        for a in lens.chunks_exact(2) {
            out.push(a[0] | (a[1] << 4));
        }
    }
    let step = data.len().div_ceil(4);
    thread_local! {
        static HUFF_LANE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    HUFF_LANE.with_borrow_mut(|buf| {
        let mut lanes: [&[u8]; 4] = [&[]; 4];
        let mut nl = 0usize;
        for lane in data.chunks(step) {
            lanes[nl] = lane;
            nl += 1;
        }
        let max_need = (step * K) / 8 + 32;
        if buf.capacity() < max_need * 2 {
            buf.reserve(max_need * 2 - buf.len());
        }
        let buf_base = buf.as_mut_ptr();

        #[inline(always)]
        unsafe fn enc_tail(
            rem: &[u8],
            enc: &[u32; 256],
            mut dst: *mut u8,
            mut bits: u64,
            mut k: u32,
            mut nb: u32,
            base: *mut u8,
        ) -> (u32, usize) {
            for &c in rem {
                let e = unsafe { *enc.get_unchecked(c as usize) };
                let len = e >> 16;
                bits |= u64::from(e & 0xffff) << k;
                k += len;
                nb += len;
                unsafe {
                    dst.cast::<u32>().write_unaligned((bits as u32).to_le());
                    let adv = (k >> 3) as usize;
                    dst = dst.add(adv);
                    bits >>= adv << 3;
                    k &= 7;
                }
            }
            if k != 0 {
                unsafe {
                    *dst = bits as u8;
                    dst = dst.add(1);
                }
            }
            let written = (dst as usize) - (base as usize);
            debug_assert_eq!(written, (nb as usize).div_ceil(8));
            (nb, written)
        }

        // Tree-reduced dual-lane simultaneous Huffman encoding:
        // packs 4 symbols (`c0123`, `l0123`) completely off the `k`/`bits` critical path,
        // and interleaves 2 lanes in lockstep to saturate Cortex-A76's 4-wide pipeline!
        let mut li = 0usize;
        while li < nl {
            if li + 1 < nl {
                let l_a = lanes[li];
                let l_b = lanes[li + 1];
                let base_a = buf_base;
                let base_b = unsafe { buf_base.add(max_need) };
                let mut dst_a = base_a;
                let mut dst_b = base_b;
                let (mut bits_a, mut k_a, mut nb_a) = (0u64, 0u32, 0u32);
                let (mut bits_b, mut k_b, mut nb_b) = (0u64, 0u32, 0u32);
                let pairs = l_a.len().min(l_b.len()) / 4;
                let mut pa = l_a.as_ptr();
                let mut pb = l_b.as_ptr();
                for _ in 0..pairs {
                    unsafe {
                        let wa = pa.cast::<u32>().read_unaligned().to_le();
                        let wb = pb.cast::<u32>().read_unaligned().to_le();
                        pa = pa.add(4);
                        pb = pb.add(4);

                        let ea0 = *enc.get_unchecked((wa & 0xff) as usize);
                        let ea1 = *enc.get_unchecked(((wa >> 8) & 0xff) as usize);
                        let ea2 = *enc.get_unchecked(((wa >> 16) & 0xff) as usize);
                        let ea3 = *enc.get_unchecked((wa >> 24) as usize);
                        let eb0 = *enc.get_unchecked((wb & 0xff) as usize);
                        let eb1 = *enc.get_unchecked(((wb >> 8) & 0xff) as usize);
                        let eb2 = *enc.get_unchecked(((wb >> 16) & 0xff) as usize);
                        let eb3 = *enc.get_unchecked((wb >> 24) as usize);

                        let la0 = ea0 >> 16;
                        let la1 = ea1 >> 16;
                        let la2 = ea2 >> 16;
                        let la3 = ea3 >> 16;
                        let lb0 = eb0 >> 16;
                        let lb1 = eb1 >> 16;
                        let lb2 = eb2 >> 16;
                        let lb3 = eb3 >> 16;

                        let ca01 = u64::from(ea0 & 0xffff) | (u64::from(ea1 & 0xffff) << la0);
                        let ca23 = u64::from(ea2 & 0xffff) | (u64::from(ea3 & 0xffff) << la2);
                        let cb01 = u64::from(eb0 & 0xffff) | (u64::from(eb1 & 0xffff) << lb0);
                        let cb23 = u64::from(eb2 & 0xffff) | (u64::from(eb3 & 0xffff) << lb2);

                        let la01 = la0 + la1;
                        let la23 = la2 + la3;
                        let lb01 = lb0 + lb1;
                        let lb23 = lb2 + lb3;

                        let ca = ca01 | (ca23 << la01);
                        let la = la01 + la23;
                        let cb = cb01 | (cb23 << lb01);
                        let lb = lb01 + lb23;

                        bits_a |= ca << k_a;
                        let ka4 = k_a + la;
                        nb_a += la;
                        dst_a.cast::<u64>().write_unaligned(bits_a.to_le());
                        let adv_a = (ka4 >> 3) as usize;
                        dst_a = dst_a.add(adv_a);
                        bits_a >>= adv_a << 3;
                        k_a = ka4 & 7;

                        bits_b |= cb << k_b;
                        let kb4 = k_b + lb;
                        nb_b += lb;
                        dst_b.cast::<u64>().write_unaligned(bits_b.to_le());
                        let adv_b = (kb4 >> 3) as usize;
                        dst_b = dst_b.add(adv_b);
                        bits_b >>= adv_b << 3;
                        k_b = kb4 & 7;
                    }
                }
                let mut ra = &l_a[pairs * 4..];
                while ra.len() >= 4 {
                    unsafe {
                        let wa = ra.as_ptr().cast::<u32>().read_unaligned().to_le();
                        ra = &ra[4..];
                        let ea0 = *enc.get_unchecked((wa & 0xff) as usize);
                        let ea1 = *enc.get_unchecked(((wa >> 8) & 0xff) as usize);
                        let ea2 = *enc.get_unchecked(((wa >> 16) & 0xff) as usize);
                        let ea3 = *enc.get_unchecked((wa >> 24) as usize);
                        let la0 = ea0 >> 16;
                        let la1 = ea1 >> 16;
                        let la2 = ea2 >> 16;
                        let la3 = ea3 >> 16;
                        let ca01 = u64::from(ea0 & 0xffff) | (u64::from(ea1 & 0xffff) << la0);
                        let ca23 = u64::from(ea2 & 0xffff) | (u64::from(ea3 & 0xffff) << la2);
                        let la01 = la0 + la1;
                        let ca = ca01 | (ca23 << la01);
                        let la = la01 + la2 + la3;
                        bits_a |= ca << k_a;
                        let ka4 = k_a + la;
                        nb_a += la;
                        dst_a.cast::<u64>().write_unaligned(bits_a.to_le());
                        let adv_a = (ka4 >> 3) as usize;
                        dst_a = dst_a.add(adv_a);
                        bits_a >>= adv_a << 3;
                        k_a = ka4 & 7;
                    }
                }
                let (nb_a, w_a) = unsafe { enc_tail(ra, &enc, dst_a, bits_a, k_a, nb_a, base_a) };
                let (nb_b, w_b) =
                    unsafe { enc_tail(&l_b[pairs * 4..], &enc, dst_b, bits_b, k_b, nb_b, base_b) };
                put_var_u32(out, nb_a);
                out.extend_from_slice(unsafe { std::slice::from_raw_parts(base_a, w_a) });
                put_var_u32(out, nb_b);
                out.extend_from_slice(unsafe { std::slice::from_raw_parts(base_b, w_b) });
                li += 2;
            } else {
                let lane = lanes[li];
                let base = buf_base;
                let mut dst = base;
                let (mut bits, mut k, mut nb) = (0u64, 0u32, 0u32);
                let mut rem = lane;
                while rem.len() >= 4 {
                    unsafe {
                        let w = rem.as_ptr().cast::<u32>().read_unaligned().to_le();
                        rem = &rem[4..];
                        let e0 = *enc.get_unchecked((w & 0xff) as usize);
                        let e1 = *enc.get_unchecked(((w >> 8) & 0xff) as usize);
                        let e2 = *enc.get_unchecked(((w >> 16) & 0xff) as usize);
                        let e3 = *enc.get_unchecked((w >> 24) as usize);
                        let l0 = e0 >> 16;
                        let l1 = e1 >> 16;
                        let l2 = e2 >> 16;
                        let l3 = e3 >> 16;
                        let c01 = u64::from(e0 & 0xffff) | (u64::from(e1 & 0xffff) << l0);
                        let c23 = u64::from(e2 & 0xffff) | (u64::from(e3 & 0xffff) << l2);
                        let l01 = l0 + l1;
                        let c = c01 | (c23 << l01);
                        let l = l01 + l2 + l3;
                        bits |= c << k;
                        let k4 = k + l;
                        nb += l;
                        dst.cast::<u64>().write_unaligned(bits.to_le());
                        let adv = (k4 >> 3) as usize;
                        dst = dst.add(adv);
                        bits >>= adv << 3;
                        k = k4 & 7;
                    }
                }
                let (nb, written) = unsafe { enc_tail(rem, &enc, dst, bits, k, nb, base) };
                put_var_u32(out, nb);
                out.extend_from_slice(unsafe { std::slice::from_raw_parts(base, written) });
                li += 1;
            }
        }
    });
    true
}

#[derive(Clone, Copy, Default)]
#[repr(C, align(8))]
struct E {
    word: u32,
    bits: u8,
    n: u8,
    _pad: u16,
}
#[derive(Clone, Copy)]
struct Lane<'a> {
    src: &'a [u8],
    end: usize,
    nb: usize,
    pos: usize,
    bit: usize,
}
pub fn get(p: &mut &[u8], n: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    get_into_mode::<false>(p, n, &mut out)?;
    Ok(out)
}
pub fn get_compact(p: &mut &[u8], n: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    get_into_mode::<true>(p, n, &mut out)?;
    Ok(out)
}
pub fn get_into(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    get_into_mode::<false>(p, n, out)
}
pub fn get_compact_into(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    get_into_mode::<true>(p, n, out)
}
fn get_into_mode<const COMPACT: bool>(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    if n < 16 {
        return Err(bad());
    }
    let mut lens = [0u8; 256];
    if COMPACT {
        let flags = take(p, 1)?[0];
        if flags & 0x80 != 0 {
            for (c, &b) in lens.chunks_exact_mut(2).zip(take(p, 128)?) {
                c[0] = b & 15;
                c[1] = b >> 4;
            }
        } else {
            let last_byte = usize::from(flags);
            if last_byte >= 32 {
                return Err(bad());
            }
            let present = take(p, last_byte + 1)?;
            let mut active = [0u8; 256];
            let mut na = 0usize;
            for (bi, &mask) in present.iter().enumerate() {
                let mut m = mask;
                while m != 0 {
                    let bit = m.trailing_zeros() as usize;
                    m &= m - 1;
                    active[na] = (bi * 8 + bit) as u8;
                    na += 1;
                }
            }
            let packed = take(p, na.div_ceil(2))?;
            let mut idx = 0usize;
            for &b in packed {
                lens[active[idx] as usize] = b & 15;
                idx += 1;
                if idx < na {
                    lens[active[idx] as usize] = b >> 4;
                    idx += 1;
                }
            }
        }
    } else {
        for (c, &b) in lens.chunks_exact_mut(2).zip(take(p, 128)?) {
            c[0] = b & 15;
            c[1] = b >> 4;
        }
    }
    let codes = codes(&lens)?;
    let mut active_syms = [0u8; 256];
    let mut n_active = 0usize;
    let mut max_len = 1usize;
    let mut min_len = K;
    for c in 0..256 {
        let l = lens[c] as usize;
        if l != 0 {
            if l > max_len {
                max_len = l;
            }
            if l < min_len {
                min_len = l;
            }
            active_syms[n_active] = c as u8;
            n_active += 1;
        }
    }
    let tsize = 1usize << max_len;
    let mask = tsize - 1;
    let mut single_uninit = [std::mem::MaybeUninit::<u16>::uninit(); SIZE];
    let sp = single_uninit.as_mut_ptr().cast::<u16>();
    for &cb in &active_syms[..n_active] {
        let c = cb as usize;
        let l = lens[c];
        // Pack sym in high byte, bit-length (1..=11) in low byte so AArch64 `lsr bb, bb, e` needs no shift!
        let entry = ((c as u16) << 8) | (l as u16);
        let step = 1usize << l;
        let mut x = codes[c] as usize;
        let step4 = step << 2;
        unsafe {
            while x + step4 <= tsize {
                *sp.add(x) = entry;
                *sp.add(x + step) = entry;
                *sp.add(x + (step << 1)) = entry;
                *sp.add(x + step * 3) = entry;
                x += step4;
            }
            while x < tsize {
                *sp.add(x) = entry;
                x += step;
            }
        }
    }
    let single: &[u16] =
        unsafe { &*(&single_uninit[..tsize] as *const [std::mem::MaybeUninit<u16>] as *const [u16]) };

    let mut lanes = [Lane {
        src: &[],
        end: 0,
        nb: 0,
        pos: 0,
        bit: 0,
    }; 4];
    let step = n.div_ceil(4);
    let mut total_bits = 0usize;
    for (j, l) in lanes.iter_mut().enumerate() {
        let (nb, src) = if COMPACT {
            let nb = get_var_u32(p)?;
            let src = take(p, nb.div_ceil(8))?;
            (nb, src)
        } else {
            let nb = u32in(p)?;
            let src = take(p, nb.div_ceil(8) + 4)?;
            (nb, src)
        };
        total_bits += nb;
        *l = Lane {
            src,
            end: ((j + 1) * step).min(n),
            nb,
            pos: (j * step).min(n),
            bit: 0,
        }
    }
    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();

    // Adaptive AArch64 Huffman decode dispatch:
    // 1. Ultra-skewed large streams (<= 3.2 bits/sym): 16 KiB 4-symbol table.
    // 2. General streams (>= 4 KiB, <= 7.0 bits/sym): 8 KiB 2-symbol `tab2` + 5-step zero-`ubfx` ASM!
    // 3. Tiny (< 4 KiB) or near-random (> 7.0 bits/sym): 4 KiB 1-symbol `single` ASM loop.
    #[cfg(target_arch = "aarch64")]
    let use_quad = n >= 49_152 && total_bits * 5 <= n * 16;
    #[cfg(target_arch = "aarch64")]
    let use_pair = !use_quad && n >= 24_576 && min_len * 2 <= K && total_bits <= n * 7;

    #[cfg(target_arch = "aarch64")]
    if !use_quad && !use_pair {
        let mut p0 = lanes[0].src.as_ptr();
        let mut p1 = lanes[1].src.as_ptr();
        let mut p2 = lanes[2].src.as_ptr();
        let mut p3 = lanes[3].src.as_ptr();
        let ends = [
            unsafe { lanes[0].src.as_ptr().add(lanes[0].src.len()) },
            unsafe { lanes[1].src.as_ptr().add(lanes[1].src.len()) },
            unsafe { lanes[2].src.as_ptr().add(lanes[2].src.len()) },
            unsafe { lanes[3].src.as_ptr().add(lanes[3].src.len()) },
        ];
        let mut o0 = unsafe { out_ptr.add(lanes[0].pos) };
        let mut o1 = unsafe { out_ptr.add(lanes[1].pos) };
        let mut o2 = unsafe { out_ptr.add(lanes[2].pos) };
        let mut o3 = unsafe { out_ptr.add(lanes[3].pos) };
        let mut d0 = 0usize;
        let mut d1 = 0usize;
        let mut d2 = 0usize;
        let mut d3 = 0usize;
        let mut rem_g = (0..4)
            .map(|j| lanes[j].end.saturating_sub(lanes[j].pos) / 4)
            .min()
            .unwrap_or(0);
        let stab = single.as_ptr();
        loop {
            if rem_g == 0 {
                break;
            }
            // Each 4-symbol step consumes <= 7 + 44 = 51 bits => p advances <= 6B; 8B ldr needs r >= 6*(k-1)+8 => (r-2)/6.
            let r0 = (ends[0] as usize).saturating_sub(p0 as usize);
            let r1 = (ends[1] as usize).saturating_sub(p1 as usize);
            let r2 = (ends[2] as usize).saturating_sub(p2 as usize);
            let r3 = (ends[3] as usize).saturating_sub(p3 as usize);
            let k = (r0.min(r1).min(r2).min(r3).saturating_sub(2) / 6).min(rem_g);
            if k == 0 {
                break;
            }
            rem_g -= k;
            for l in &mut lanes {
                l.pos += k * 4;
            }
            unsafe {
                let it = k;
                core::arch::asm!(
                    "2:",
                    "ldr {bb0}, [{p0}]",
                    "ldr {bb1}, [{p1}]",
                    "ldr {bb2}, [{p2}]",
                    "ldr {bb3}, [{p3}]",
                    "lsr {bb0}, {bb0}, {d0}",
                    "lsr {bb1}, {bb1}, {d1}",
                    "lsr {bb2}, {bb2}, {d2}",
                    "lsr {bb3}, {bb3}, {d3}",
                    // Step 0: single[x] = (sym << 8) | len (1..=11); AArch64 LSRV uses low 6 bits == len!
                    "and {e0}, {bb0}, {mask}",
                    "and {e1}, {bb1}, {mask}",
                    "and {e2}, {bb2}, {mask}",
                    "and {e3}, {bb3}, {mask}",
                    "ldrh {e0:w}, [{tab}, {e0}, lsl #1]",
                    "ldrh {e1:w}, [{tab}, {e1}, lsl #1]",
                    "ldrh {e2:w}, [{tab}, {e2}, lsl #1]",
                    "ldrh {e3:w}, [{tab}, {e3}, lsl #1]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "lsr {w2:w}, {e2:w}, #8",
                    "lsr {w3:w}, {e3:w}, #8",
                    // Step 1
                    "and {e0}, {bb0}, {mask}",
                    "and {e1}, {bb1}, {mask}",
                    "and {e2}, {bb2}, {mask}",
                    "and {e3}, {bb3}, {mask}",
                    "ldrh {e0:w}, [{tab}, {e0}, lsl #1]",
                    "ldrh {e1:w}, [{tab}, {e1}, lsl #1]",
                    "ldrh {e2:w}, [{tab}, {e2}, lsl #1]",
                    "ldrh {e3:w}, [{tab}, {e3}, lsl #1]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "and {e0:w}, {e0:w}, #0xff00",
                    "and {e1:w}, {e1:w}, #0xff00",
                    "and {e2:w}, {e2:w}, #0xff00",
                    "and {e3:w}, {e3:w}, #0xff00",
                    "orr {w0:w}, {w0:w}, {e0:w}",
                    "orr {w1:w}, {w1:w}, {e1:w}",
                    "orr {w2:w}, {w2:w}, {e2:w}",
                    "orr {w3:w}, {w3:w}, {e3:w}",
                    // Step 2
                    "and {e0}, {bb0}, {mask}",
                    "and {e1}, {bb1}, {mask}",
                    "and {e2}, {bb2}, {mask}",
                    "and {e3}, {bb3}, {mask}",
                    "ldrh {e0:w}, [{tab}, {e0}, lsl #1]",
                    "ldrh {e1:w}, [{tab}, {e1}, lsl #1]",
                    "ldrh {e2:w}, [{tab}, {e2}, lsl #1]",
                    "ldrh {e3:w}, [{tab}, {e3}, lsl #1]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "and {e0:w}, {e0:w}, #0xff00",
                    "and {e1:w}, {e1:w}, #0xff00",
                    "and {e2:w}, {e2:w}, #0xff00",
                    "and {e3:w}, {e3:w}, #0xff00",
                    "orr {w0:w}, {w0:w}, {e0:w}, lsl #8",
                    "orr {w1:w}, {w1:w}, {e1:w}, lsl #8",
                    "orr {w2:w}, {w2:w}, {e2:w}, lsl #8",
                    "orr {w3:w}, {w3:w}, {e3:w}, lsl #8",
                    // Step 3
                    "and {e0}, {bb0}, {mask}",
                    "and {e1}, {bb1}, {mask}",
                    "and {e2}, {bb2}, {mask}",
                    "and {e3}, {bb3}, {mask}",
                    "ldrh {e0:w}, [{tab}, {e0}, lsl #1]",
                    "ldrh {e1:w}, [{tab}, {e1}, lsl #1]",
                    "ldrh {e2:w}, [{tab}, {e2}, lsl #1]",
                    "ldrh {e3:w}, [{tab}, {e3}, lsl #1]",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "and {e0:w}, {e0:w}, #0xff00",
                    "and {e1:w}, {e1:w}, #0xff00",
                    "and {e2:w}, {e2:w}, #0xff00",
                    "and {e3:w}, {e3:w}, #0xff00",
                    "orr {w0:w}, {w0:w}, {e0:w}, lsl #16",
                    "orr {w1:w}, {w1:w}, {e1:w}, lsl #16",
                    "orr {w2:w}, {w2:w}, {e2:w}, lsl #16",
                    "orr {w3:w}, {w3:w}, {e3:w}, lsl #16",
                    "str {w0:w}, [{o0}], #4",
                    "str {w1:w}, [{o1}], #4",
                    "str {w2:w}, [{o2}], #4",
                    "str {w3:w}, [{o3}], #4",
                    "and {d0}, {d0}, #0xff",
                    "and {d1}, {d1}, #0xff",
                    "and {d2}, {d2}, #0xff",
                    "and {d3}, {d3}, #0xff",
                    "add {p0}, {p0}, {d0}, lsr #3",
                    "add {p1}, {p1}, {d1}, lsr #3",
                    "add {p2}, {p2}, {d2}, lsr #3",
                    "add {p3}, {p3}, {d3}, lsr #3",
                    "and {d0}, {d0}, #7",
                    "and {d1}, {d1}, #7",
                    "and {d2}, {d2}, #7",
                    "and {d3}, {d3}, #7",
                    "subs {it}, {it}, #1",
                    "b.ne 2b",
                    tab = in(reg) stab,
                    mask = in(reg) mask,
                    it = inout(reg) it => _,
                    p0 = inout(reg) p0,
                    p1 = inout(reg) p1,
                    p2 = inout(reg) p2,
                    p3 = inout(reg) p3,
                    o0 = inout(reg) o0,
                    o1 = inout(reg) o1,
                    o2 = inout(reg) o2,
                    o3 = inout(reg) o3,
                    d0 = inout(reg) d0,
                    d1 = inout(reg) d1,
                    d2 = inout(reg) d2,
                    d3 = inout(reg) d3,
                    bb0 = out(reg) _,
                    bb1 = out(reg) _,
                    bb2 = out(reg) _,
                    bb3 = out(reg) _,
                    e0 = out(reg) _,
                    e1 = out(reg) _,
                    e2 = out(reg) _,
                    e3 = out(reg) _,
                    w0 = out(reg) _,
                    w1 = out(reg) _,
                    w2 = out(reg) _,
                    w3 = out(reg) _,
                    options(nostack),
                );
            }
        }
        lanes[0].bit = ((p0 as usize) - (lanes[0].src.as_ptr() as usize)) * 8 + d0;
        lanes[1].bit = ((p1 as usize) - (lanes[1].src.as_ptr() as usize)) * 8 + d1;
        lanes[2].bit = ((p2 as usize) - (lanes[2].src.as_ptr() as usize)) * 8 + d2;
        lanes[3].bit = ((p3 as usize) - (lanes[3].src.as_ptr() as usize)) * 8 + d3;
        let _ = (o0, o1, o2, o3);
    } else if use_pair {
        // 8 KiB L1d-hot 2-symbol table (`(cnt << 24) | (sym1 << 16) | (sym0 << 8) | total_bits`):
        // zero `ubfx`, 5 steps/reload (~36-40 syms/iter), ~1,200-cycle build!
        let mut tab2_uninit = [std::mem::MaybeUninit::<u32>::uninit(); SIZE];
        let tp2 = tab2_uninit.as_mut_ptr().cast::<u32>();
        let stop2 = (K - min_len) as u32;
        for x in 0..SIZE {
            unsafe {
                let v0 = *single.get_unchecked(x & mask);
                let b0 = (v0 & 255) as u32;
                let s0 = (v0 >> 8) as u32;
                let e = if b0 <= stop2 {
                    let v1 = *single.get_unchecked((x >> b0) & mask);
                    let b1 = (v1 & 255) as u32;
                    if b0 + b1 <= K as u32 {
                        (2u32 << 24) | (((v1 >> 8) as u32) << 16) | (s0 << 8) | (b0 + b1)
                    } else {
                        (1u32 << 24) | (s0 << 8) | b0
                    }
                } else {
                    (1u32 << 24) | (s0 << 8) | b0
                };
                *tp2.add(x) = e;
            }
        }
        let tab2: &[u32] = unsafe {
            &*(&tab2_uninit[..SIZE] as *const [std::mem::MaybeUninit<u32>] as *const [u32])
        };
        let mut p0 = lanes[0].src.as_ptr();
        let mut p1 = lanes[1].src.as_ptr();
        let mut p2 = lanes[2].src.as_ptr();
        let mut p3 = lanes[3].src.as_ptr();
        let ends = [
            unsafe { lanes[0].src.as_ptr().add(lanes[0].src.len()) },
            unsafe { lanes[1].src.as_ptr().add(lanes[1].src.len()) },
            unsafe { lanes[2].src.as_ptr().add(lanes[2].src.len()) },
            unsafe { lanes[3].src.as_ptr().add(lanes[3].src.len()) },
        ];
        let mut o0 = unsafe { out_ptr.add(lanes[0].pos) };
        let mut o1 = unsafe { out_ptr.add(lanes[1].pos) };
        let mut o2 = unsafe { out_ptr.add(lanes[2].pos) };
        let mut o3 = unsafe { out_ptr.add(lanes[3].pos) };
        let o_ends = [
            unsafe { out_ptr.add(lanes[0].end) },
            unsafe { out_ptr.add(lanes[1].end) },
            unsafe { out_ptr.add(lanes[2].end) },
            unsafe { out_ptr.add(lanes[3].end) },
        ];
        let mut d0 = 0usize;
        let mut d1 = 0usize;
        let mut d2 = 0usize;
        let mut d3 = 0usize;
        let t2p = tab2.as_ptr();
        loop {
            // 5 steps consume <= 7 + 55 = 62 bits (p advances <= 7B; 8B ldr needs 7*(k-1)+8 = 7k+1).
            // 5 steps emit <= 10 bytes + 1B strh overhang => needs 10k+1 output bytes.
            let r0 = (ends[0] as usize).saturating_sub(p0 as usize);
            let r1 = (ends[1] as usize).saturating_sub(p1 as usize);
            let r2 = (ends[2] as usize).saturating_sub(p2 as usize);
            let r3 = (ends[3] as usize).saturating_sub(p3 as usize);
            let k_in = r0.min(r1).min(r2).min(r3).saturating_sub(1) / 7;
            let u0 = (o_ends[0] as usize).saturating_sub(o0 as usize);
            let u1 = (o_ends[1] as usize).saturating_sub(o1 as usize);
            let u2 = (o_ends[2] as usize).saturating_sub(o2 as usize);
            let u3 = (o_ends[3] as usize).saturating_sub(o3 as usize);
            let k_out = u0.min(u1).min(u2).min(u3).saturating_sub(1) / 10;
            let k = k_in.min(k_out);
            if k == 0 {
                break;
            }
            unsafe {
                let it = k;
                core::arch::asm!(
                    "2:",
                    "ldr {bb0}, [{p0}]",
                    "ldr {bb1}, [{p1}]",
                    "ldr {bb2}, [{p2}]",
                    "ldr {bb3}, [{p3}]",
                    "lsr {bb0}, {bb0}, {d0}",
                    "lsr {bb1}, {bb1}, {d1}",
                    "lsr {bb2}, {bb2}, {d2}",
                    "lsr {bb3}, {bb3}, {d3}",
                    // Step 0
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                    "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                    "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                    "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "strh {w0:w}, [{o0}]",
                    "strh {w1:w}, [{o1}]",
                    "add {o0}, {o0}, {e0}, lsr #24",
                    "add {o1}, {o1}, {e1}, lsr #24",
                    "lsr {w0:w}, {e2:w}, #8",
                    "lsr {w1:w}, {e3:w}, #8",
                    "strh {w0:w}, [{o2}]",
                    "strh {w1:w}, [{o3}]",
                    "add {o2}, {o2}, {e2}, lsr #24",
                    "add {o3}, {o3}, {e3}, lsr #24",
                    // Step 1
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                    "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                    "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                    "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "strh {w0:w}, [{o0}]",
                    "strh {w1:w}, [{o1}]",
                    "add {o0}, {o0}, {e0}, lsr #24",
                    "add {o1}, {o1}, {e1}, lsr #24",
                    "lsr {w0:w}, {e2:w}, #8",
                    "lsr {w1:w}, {e3:w}, #8",
                    "strh {w0:w}, [{o2}]",
                    "strh {w1:w}, [{o3}]",
                    "add {o2}, {o2}, {e2}, lsr #24",
                    "add {o3}, {o3}, {e3}, lsr #24",
                    // Step 2
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                    "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                    "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                    "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "strh {w0:w}, [{o0}]",
                    "strh {w1:w}, [{o1}]",
                    "add {o0}, {o0}, {e0}, lsr #24",
                    "add {o1}, {o1}, {e1}, lsr #24",
                    "lsr {w0:w}, {e2:w}, #8",
                    "lsr {w1:w}, {e3:w}, #8",
                    "strh {w0:w}, [{o2}]",
                    "strh {w1:w}, [{o3}]",
                    "add {o2}, {o2}, {e2}, lsr #24",
                    "add {o3}, {o3}, {e3}, lsr #24",
                    // Step 3
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                    "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                    "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                    "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                    "lsr {bb0}, {bb0}, {e0}",
                    "lsr {bb1}, {bb1}, {e1}",
                    "lsr {bb2}, {bb2}, {e2}",
                    "lsr {bb3}, {bb3}, {e3}",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "strh {w0:w}, [{o0}]",
                    "strh {w1:w}, [{o1}]",
                    "add {o0}, {o0}, {e0}, lsr #24",
                    "add {o1}, {o1}, {e1}, lsr #24",
                    "lsr {w0:w}, {e2:w}, #8",
                    "lsr {w1:w}, {e3:w}, #8",
                    "strh {w0:w}, [{o2}]",
                    "strh {w1:w}, [{o3}]",
                    "add {o2}, {o2}, {e2}, lsr #24",
                    "add {o3}, {o3}, {e3}, lsr #24",
                    // Step 4 (final step of reload: no lsr bb needed!)
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                    "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                    "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                    "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                    "add {d0}, {d0}, {e0}",
                    "add {d1}, {d1}, {e1}",
                    "add {d2}, {d2}, {e2}",
                    "add {d3}, {d3}, {e3}",
                    "lsr {w0:w}, {e0:w}, #8",
                    "lsr {w1:w}, {e1:w}, #8",
                    "strh {w0:w}, [{o0}]",
                    "strh {w1:w}, [{o1}]",
                    "add {o0}, {o0}, {e0}, lsr #24",
                    "add {o1}, {o1}, {e1}, lsr #24",
                    "lsr {w0:w}, {e2:w}, #8",
                    "lsr {w1:w}, {e3:w}, #8",
                    "strh {w0:w}, [{o2}]",
                    "strh {w1:w}, [{o3}]",
                    "add {o2}, {o2}, {e2}, lsr #24",
                    "add {o3}, {o3}, {e3}, lsr #24",
                    "and {d0}, {d0}, #0xff",
                    "and {d1}, {d1}, #0xff",
                    "and {d2}, {d2}, #0xff",
                    "and {d3}, {d3}, #0xff",
                    "add {p0}, {p0}, {d0}, lsr #3",
                    "add {p1}, {p1}, {d1}, lsr #3",
                    "add {p2}, {p2}, {d2}, lsr #3",
                    "add {p3}, {p3}, {d3}, lsr #3",
                    "and {d0}, {d0}, #7",
                    "and {d1}, {d1}, #7",
                    "and {d2}, {d2}, #7",
                    "and {d3}, {d3}, #7",
                    "subs {it}, {it}, #1",
                    "b.ne 2b",
                    tab = in(reg) t2p,
                    it = inout(reg) it => _,
                    p0 = inout(reg) p0,
                    p1 = inout(reg) p1,
                    p2 = inout(reg) p2,
                    p3 = inout(reg) p3,
                    o0 = inout(reg) o0,
                    o1 = inout(reg) o1,
                    o2 = inout(reg) o2,
                    o3 = inout(reg) o3,
                    d0 = inout(reg) d0,
                    d1 = inout(reg) d1,
                    d2 = inout(reg) d2,
                    d3 = inout(reg) d3,
                    bb0 = out(reg) _,
                    bb1 = out(reg) _,
                    bb2 = out(reg) _,
                    bb3 = out(reg) _,
                    e0 = out(reg) _,
                    e1 = out(reg) _,
                    e2 = out(reg) _,
                    e3 = out(reg) _,
                    w0 = out(reg) _,
                    w1 = out(reg) _,
                    options(nostack),
                );
            }
        }
        lanes[0].pos = (o0 as usize) - (out_ptr as usize);
        lanes[1].pos = (o1 as usize) - (out_ptr as usize);
        lanes[2].pos = (o2 as usize) - (out_ptr as usize);
        lanes[3].pos = (o3 as usize) - (out_ptr as usize);
        lanes[0].bit = ((p0 as usize) - (lanes[0].src.as_ptr() as usize)) * 8 + d0;
        lanes[1].bit = ((p1 as usize) - (lanes[1].src.as_ptr() as usize)) * 8 + d1;
        lanes[2].bit = ((p2 as usize) - (lanes[2].src.as_ptr() as usize)) * 8 + d2;
        lanes[3].bit = ((p3 as usize) - (lanes[3].src.as_ptr() as usize)) * 8 + d3;
    } else {
        let mut tab_uninit = [std::mem::MaybeUninit::<E>::uninit(); SIZE];
        let tp = tab_uninit.as_mut_ptr().cast::<E>();
        let stop_bits = (K - min_len) as u32;
        for x in 0..SIZE {
            unsafe {
                let v0 = *single.get_unchecked(x & mask);
                let mut bits = (v0 & 255) as u32;
                let mut word = (v0 >> 8) as u32;
                let mut cnt = 1u32;
                if bits <= stop_bits {
                    let mut key = x >> bits;
                    let v1 = *single.get_unchecked(key & mask);
                    let b1 = (v1 & 255) as u32;
                    if bits + b1 <= K as u32 {
                        word |= ((v1 >> 8) as u32) << 8;
                        bits += b1;
                        cnt = 2;
                        if bits <= stop_bits {
                            key >>= b1;
                            let v2 = *single.get_unchecked(key & mask);
                            let b2 = (v2 & 255) as u32;
                            if bits + b2 <= K as u32 {
                                word |= ((v2 >> 8) as u32) << 16;
                                bits += b2;
                                cnt = 3;
                                if bits <= stop_bits {
                                    key >>= b2;
                                    let v3 = *single.get_unchecked(key & mask);
                                    let b3 = (v3 & 255) as u32;
                                    if bits + b3 <= K as u32 {
                                        word |= ((v3 >> 8) as u32) << 24;
                                        bits += b3;
                                        cnt = 4;
                                    }
                                }
                            }
                        }
                    }
                }
                *tp.add(x) = E {
                    word,
                    bits: bits as u8,
                    n: cnt as u8,
                    _pad: 0,
                };
            }
        }
        let tab: &[E] = unsafe {
            &*(&tab_uninit[..SIZE] as *const [std::mem::MaybeUninit<E>] as *const [E])
        };
        let mut p0 = lanes[0].src.as_ptr();
        let mut p1 = lanes[1].src.as_ptr();
        let mut p2 = lanes[2].src.as_ptr();
        let mut p3 = lanes[3].src.as_ptr();
        let ends = [
            unsafe { lanes[0].src.as_ptr().add(lanes[0].src.len()) },
            unsafe { lanes[1].src.as_ptr().add(lanes[1].src.len()) },
            unsafe { lanes[2].src.as_ptr().add(lanes[2].src.len()) },
            unsafe { lanes[3].src.as_ptr().add(lanes[3].src.len()) },
        ];
        let mut o0 = unsafe { out_ptr.add(lanes[0].pos) };
        let mut o1 = unsafe { out_ptr.add(lanes[1].pos) };
        let mut o2 = unsafe { out_ptr.add(lanes[2].pos) };
        let mut o3 = unsafe { out_ptr.add(lanes[3].pos) };
        let o_ends = [
            unsafe { out_ptr.add(lanes[0].end) },
            unsafe { out_ptr.add(lanes[1].end) },
            unsafe { out_ptr.add(lanes[2].end) },
            unsafe { out_ptr.add(lanes[3].end) },
        ];
        let mut d0 = 0usize;
        let mut d1 = 0usize;
        let mut d2 = 0usize;
        let mut d3 = 0usize;
        let mtab = tab.as_ptr();
        loop {
            let r0 = (ends[0] as usize).saturating_sub(p0 as usize);
            let r1 = (ends[1] as usize).saturating_sub(p1 as usize);
            let r2 = (ends[2] as usize).saturating_sub(p2 as usize);
            let r3 = (ends[3] as usize).saturating_sub(p3 as usize);
            let k_in = r0.min(r1).min(r2).min(r3).saturating_sub(2) / 6;
            let u0 = (o_ends[0] as usize).saturating_sub(o0 as usize);
            let u1 = (o_ends[1] as usize).saturating_sub(o1 as usize);
            let u2 = (o_ends[2] as usize).saturating_sub(o2 as usize);
            let u3 = (o_ends[3] as usize).saturating_sub(o3 as usize);
            let k_out = u0.min(u1).min(u2).min(u3) / 16;
            let k = k_in.min(k_out);
            if k == 0 {
                break;
            }
            unsafe {
                let it = k;
                core::arch::asm!(
                    "2:",
                    "ldr {bb0}, [{p0}]",
                    "ldr {bb1}, [{p1}]",
                    "ldr {bb2}, [{p2}]",
                    "ldr {bb3}, [{p3}]",
                    "lsr {bb0}, {bb0}, {d0}",
                    "lsr {bb1}, {bb1}, {d1}",
                    "lsr {bb2}, {bb2}, {d2}",
                    "lsr {bb3}, {bb3}, {d3}",
                    // Multi-symbol Step 0
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0}, [{tab}, {e0}, lsl #3]",
                    "ldr {e1}, [{tab}, {e1}, lsl #3]",
                    "ldr {e2}, [{tab}, {e2}, lsl #3]",
                    "ldr {e3}, [{tab}, {e3}, lsl #3]",
                    "str {e0:w}, [{o0}]",
                    "str {e1:w}, [{o1}]",
                    "str {e2:w}, [{o2}]",
                    "str {e3:w}, [{o3}]",
                    "ubfx {t}, {e0}, #32, #8",
                    "lsr {bb0}, {bb0}, {t}",
                    "add {d0}, {d0}, {t}",
                    "ubfx {e0}, {e0}, #40, #8",
                    "add {o0}, {o0}, {e0}",
                    "ubfx {t}, {e1}, #32, #8",
                    "lsr {bb1}, {bb1}, {t}",
                    "add {d1}, {d1}, {t}",
                    "ubfx {e1}, {e1}, #40, #8",
                    "add {o1}, {o1}, {e1}",
                    "ubfx {t}, {e2}, #32, #8",
                    "lsr {bb2}, {bb2}, {t}",
                    "add {d2}, {d2}, {t}",
                    "ubfx {e2}, {e2}, #40, #8",
                    "add {o2}, {o2}, {e2}",
                    "ubfx {t}, {e3}, #32, #8",
                    "lsr {bb3}, {bb3}, {t}",
                    "add {d3}, {d3}, {t}",
                    "ubfx {e3}, {e3}, #40, #8",
                    "add {o3}, {o3}, {e3}",
                    // Multi-symbol Step 1
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0}, [{tab}, {e0}, lsl #3]",
                    "ldr {e1}, [{tab}, {e1}, lsl #3]",
                    "ldr {e2}, [{tab}, {e2}, lsl #3]",
                    "ldr {e3}, [{tab}, {e3}, lsl #3]",
                    "str {e0:w}, [{o0}]",
                    "str {e1:w}, [{o1}]",
                    "str {e2:w}, [{o2}]",
                    "str {e3:w}, [{o3}]",
                    "ubfx {t}, {e0}, #32, #8",
                    "lsr {bb0}, {bb0}, {t}",
                    "add {d0}, {d0}, {t}",
                    "ubfx {e0}, {e0}, #40, #8",
                    "add {o0}, {o0}, {e0}",
                    "ubfx {t}, {e1}, #32, #8",
                    "lsr {bb1}, {bb1}, {t}",
                    "add {d1}, {d1}, {t}",
                    "ubfx {e1}, {e1}, #40, #8",
                    "add {o1}, {o1}, {e1}",
                    "ubfx {t}, {e2}, #32, #8",
                    "lsr {bb2}, {bb2}, {t}",
                    "add {d2}, {d2}, {t}",
                    "ubfx {e2}, {e2}, #40, #8",
                    "add {o2}, {o2}, {e2}",
                    "ubfx {t}, {e3}, #32, #8",
                    "lsr {bb3}, {bb3}, {t}",
                    "add {d3}, {d3}, {t}",
                    "ubfx {e3}, {e3}, #40, #8",
                    "add {o3}, {o3}, {e3}",
                    // Multi-symbol Step 2
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0}, [{tab}, {e0}, lsl #3]",
                    "ldr {e1}, [{tab}, {e1}, lsl #3]",
                    "ldr {e2}, [{tab}, {e2}, lsl #3]",
                    "ldr {e3}, [{tab}, {e3}, lsl #3]",
                    "str {e0:w}, [{o0}]",
                    "str {e1:w}, [{o1}]",
                    "str {e2:w}, [{o2}]",
                    "str {e3:w}, [{o3}]",
                    "ubfx {t}, {e0}, #32, #8",
                    "lsr {bb0}, {bb0}, {t}",
                    "add {d0}, {d0}, {t}",
                    "ubfx {e0}, {e0}, #40, #8",
                    "add {o0}, {o0}, {e0}",
                    "ubfx {t}, {e1}, #32, #8",
                    "lsr {bb1}, {bb1}, {t}",
                    "add {d1}, {d1}, {t}",
                    "ubfx {e1}, {e1}, #40, #8",
                    "add {o1}, {o1}, {e1}",
                    "ubfx {t}, {e2}, #32, #8",
                    "lsr {bb2}, {bb2}, {t}",
                    "add {d2}, {d2}, {t}",
                    "ubfx {e2}, {e2}, #40, #8",
                    "add {o2}, {o2}, {e2}",
                    "ubfx {t}, {e3}, #32, #8",
                    "lsr {bb3}, {bb3}, {t}",
                    "add {d3}, {d3}, {t}",
                    "ubfx {e3}, {e3}, #40, #8",
                    "add {o3}, {o3}, {e3}",
                    // Multi-symbol Step 3
                    "and {e0}, {bb0}, #0x7ff",
                    "and {e1}, {bb1}, #0x7ff",
                    "and {e2}, {bb2}, #0x7ff",
                    "and {e3}, {bb3}, #0x7ff",
                    "ldr {e0}, [{tab}, {e0}, lsl #3]",
                    "ldr {e1}, [{tab}, {e1}, lsl #3]",
                    "ldr {e2}, [{tab}, {e2}, lsl #3]",
                    "ldr {e3}, [{tab}, {e3}, lsl #3]",
                    "str {e0:w}, [{o0}]",
                    "str {e1:w}, [{o1}]",
                    "str {e2:w}, [{o2}]",
                    "str {e3:w}, [{o3}]",
                    "ubfx {t}, {e0}, #32, #8",
                    "add {d0}, {d0}, {t}",
                    "ubfx {e0}, {e0}, #40, #8",
                    "add {o0}, {o0}, {e0}",
                    "ubfx {t}, {e1}, #32, #8",
                    "add {d1}, {d1}, {t}",
                    "ubfx {e1}, {e1}, #40, #8",
                    "add {o1}, {o1}, {e1}",
                    "ubfx {t}, {e2}, #32, #8",
                    "add {d2}, {d2}, {t}",
                    "ubfx {e2}, {e2}, #40, #8",
                    "add {o2}, {o2}, {e2}",
                    "ubfx {t}, {e3}, #32, #8",
                    "add {d3}, {d3}, {t}",
                    "ubfx {e3}, {e3}, #40, #8",
                    "add {o3}, {o3}, {e3}",
                    "add {p0}, {p0}, {d0}, lsr #3",
                    "add {p1}, {p1}, {d1}, lsr #3",
                    "add {p2}, {p2}, {d2}, lsr #3",
                    "add {p3}, {p3}, {d3}, lsr #3",
                    "and {d0}, {d0}, #7",
                    "and {d1}, {d1}, #7",
                    "and {d2}, {d2}, #7",
                    "and {d3}, {d3}, #7",
                    "subs {it}, {it}, #1",
                    "b.ne 2b",
                    tab = in(reg) mtab,
                    it = inout(reg) it => _,
                    t = out(reg) _,
                    p0 = inout(reg) p0,
                    p1 = inout(reg) p1,
                    p2 = inout(reg) p2,
                    p3 = inout(reg) p3,
                    o0 = inout(reg) o0,
                    o1 = inout(reg) o1,
                    o2 = inout(reg) o2,
                    o3 = inout(reg) o3,
                    d0 = inout(reg) d0,
                    d1 = inout(reg) d1,
                    d2 = inout(reg) d2,
                    d3 = inout(reg) d3,
                    bb0 = out(reg) _,
                    bb1 = out(reg) _,
                    bb2 = out(reg) _,
                    bb3 = out(reg) _,
                    e0 = out(reg) _,
                    e1 = out(reg) _,
                    e2 = out(reg) _,
                    e3 = out(reg) _,
                    options(nostack),
                );
            }
        }
        lanes[0].pos = (o0 as usize) - (out_ptr as usize);
        lanes[1].pos = (o1 as usize) - (out_ptr as usize);
        lanes[2].pos = (o2 as usize) - (out_ptr as usize);
        lanes[3].pos = (o3 as usize) - (out_ptr as usize);
        lanes[0].bit = ((p0 as usize) - (lanes[0].src.as_ptr() as usize)) * 8 + d0;
        lanes[1].bit = ((p1 as usize) - (lanes[1].src.as_ptr() as usize)) * 8 + d1;
        lanes[2].bit = ((p2 as usize) - (lanes[2].src.as_ptr() as usize)) * 8 + d2;
        lanes[3].bit = ((p3 as usize) - (lanes[3].src.as_ptr() as usize)) * 8 + d3;
    }

    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = total_bits;
        let mut tab = [E::default(); SIZE];
        for (x, e) in tab.iter_mut().enumerate() {
            let mut key = x;
            while e.n < 4 {
                let v = single[key & mask];
                let b = (v & 255) as u8;
                if e.bits + b > K as u8 {
                    break;
                }
                e.word |= ((v >> 8) as u32) << (e.n * 8);
                e.bits += b;
                e.n += 1;
                key >>= b
            }
        }
        while lanes
            .iter()
            .all(|l| l.pos + 32 <= l.end && l.bit + 8 * K <= l.nb && (l.bit + 8 * K) / 8 + 4 <= l.src.len())
        {
            for _ in 0..8 {
                for l in &mut lanes {
                    unsafe {
                        let w =
                            std::ptr::read_unaligned(l.src.as_ptr().add(l.bit / 8).cast::<u32>())
                                .to_le();
                        let e = tab[((w >> (l.bit & 7)) as usize) & (SIZE - 1)];
                        std::ptr::write_unaligned(
                            out_ptr.add(l.pos).cast::<u32>(),
                            e.word.to_le(),
                        );
                        l.bit += e.bits as usize;
                        l.pos += e.n as usize
                    }
                }
            }
        }
    }

    for l in &mut lanes {
        let src_ptr = l.src.as_ptr();
        let slen = l.src.len();
        while l.pos < l.end {
            if l.bit >= l.nb {
                return Err(bad());
            }
            let bp = l.bit >> 3;
            let w = if bp + 4 <= slen {
                unsafe { src_ptr.add(bp).cast::<u32>().read_unaligned() }.to_le()
            } else {
                let mut tmp = [0u8; 4];
                let rem = slen - bp;
                tmp[..rem].copy_from_slice(&l.src[bp..]);
                u32::from_le_bytes(tmp)
            };
            let v = unsafe { *single.get_unchecked(((w >> (l.bit & 7)) as usize) & mask) };
            unsafe { *out_ptr.add(l.pos) = (v >> 8) as u8 };
            l.pos += 1;
            l.bit += (v & 255) as usize;
        }
        if l.bit != l.nb {
            return Err(bad());
        }
    }
    // Every position 0..n was covered exactly once by the 4 disjoint lanes.
    unsafe { out.set_len(n) };
    Ok(())
}
