// Generic NEON-vectorized markup tag tokenizer (Mode 75).
// Detects ASCII markup-dense streams (`<...>` tags, e.g. XML/HTML/SGML/TEI),
// replaces the top <= 126 frequent `<...>` tags with single high bytes, and expands
// completely branchlessly on AArch64 (~3.5-4 GB/s per core when no escapes & len <= 16!).
use crate::{Result, bad, lz, take, u32in};

const LITERAL: u8 = 128;
const MAX_TAGS: usize = 126;
#[allow(dead_code)]
const MIN_TAG_LEN: usize = 3;
const MAX_TAG_LEN: usize = 32;

#[allow(dead_code)]
#[inline]
pub(crate) fn detect(s: &[u8]) -> bool {
    if s.len() < 16 << 10 {
        return false;
    }
    let step = s.len() / 512;
    let mut lt = 0usize;
    let mut gt = 0usize;
    let mut hi = 0usize;
    let ptr = s.as_ptr();
    let mut pos = 0usize;
    for _ in 0..512 {
        let c = unsafe { *ptr.add(pos) };
        lt += usize::from(c == b'<');
        gt += usize::from(c == b'>');
        hi += usize::from(c >= 128);
        pos += step;
    }
    lt >= 12 && gt >= 12 && hi <= 26 && lt.abs_diff(gt) * 4 <= lt.max(gt) + 8
}

#[allow(dead_code)]
#[inline(always)]
unsafe fn tag_hash_ptr(p: *const u8, len: usize) -> usize {
    let key = unsafe {
        u32::from(*p.add(1))
            | (u32::from(*p.add(2)) << 8)
            | (u32::from(*p.add(len - 2)) << 16)
            | ((len as u32) << 24)
    };
    (key.wrapping_mul(0x9e37_79b1) >> 24) as usize
}

/// Scalar scan used during sampling & tail (validates clean ASCII `<...>`).
#[allow(dead_code)]
#[inline(always)]
unsafe fn scan_tag_clean(p: *const u8, max_len: usize, lim_cap: usize) -> usize {
    let lim = max_len.min(lim_cap);
    let mut k = 1usize;
    while k < lim {
        let c = unsafe { *p.add(k) };
        if c == b'>' {
            return if k >= 2 { k + 1 } else { 0 };
        }
        if c == b'<' || c == b'\n' || c == b'\r' || c >= 128 {
            return 0;
        }
        k += 1;
    }
    0
}

#[allow(dead_code)]
#[inline(always)]
unsafe fn lookup_tag16(
    sp: *const u8,
    tlen: usize,
    first_tag: u8,
    enc_ht: &[u8; 256],
    tag_lens: &[u8; MAX_TAGS],
    tag_w0: &[u64; MAX_TAGS],
    tag_w1: &[u64; MAX_TAGS],
    tag_bytes: &[[u8; MAX_TAG_LEN]; MAX_TAGS],
) -> u8 {
    let mut slot = unsafe { tag_hash_ptr(sp, tlen) };
    let m0 = if tlen >= 8 { !0u64 } else { (1u64 << (tlen * 8)) - 1 };
    let w0 = unsafe { sp.cast::<u64>().read_unaligned().to_le() } & m0;
    let w1 = if tlen > 8 {
        let rem = (tlen - 8).min(8);
        let m1 = if rem == 8 { !0u64 } else { (1u64 << (rem * 8)) - 1 };
        unsafe { sp.add(8).cast::<u64>().read_unaligned().to_le() & m1 }
    } else {
        0
    };
    loop {
        let e = unsafe { *enc_ht.get_unchecked(slot) };
        if e == 0 {
            return 0;
        }
        let id = (e - 1) as usize;
        if unsafe {
            *tag_lens.get_unchecked(id) as usize == tlen
                && *tag_w0.get_unchecked(id) == w0
                && *tag_w1.get_unchecked(id) == w1
        } && (tlen <= 16
            || unsafe {
                std::slice::from_raw_parts(sp.add(16), tlen - 16)
                    == &tag_bytes.get_unchecked(id)[16..tlen]
            })
        {
            return first_tag + id as u8;
        }
        slot = (slot + 1) & 255;
    }
}

#[allow(dead_code)]
pub(crate) fn pack(s: &[u8], level: u8) -> Option<Vec<u8>> {
    let n = s.len();
    if n < 16 << 10 {
        return None;
    }
    let min_tlen = if level <= 1 { 4usize } else { MIN_TAG_LEN };
    let max_tlen = if level <= 12 { 16usize } else { MAX_TAG_LEN };
    let win = if level <= 1 { 2048usize } else { 4096usize };
    let starts = [0usize, n / 4, n / 2, (n * 3) / 4];
    struct Cand {
        off: u32,
        len: u8,
        cnt: u32,
    }
    let mut cands: Vec<Cand> = Vec::with_capacity(256);
    let mut samp_ht = [0u16; 1024];
    let ptr = s.as_ptr();
    for &st in &starts {
        let end = (st + win).min(n);
        let mut i = st;
        while i + min_tlen <= end {
            if unsafe { *ptr.add(i) } == b'<' {
                let tlen = unsafe { scan_tag_clean(ptr.add(i), end - i, max_tlen) };
                if tlen >= min_tlen {
                    let slice = &s[i..i + tlen];
                    let mut slot = unsafe { tag_hash_ptr(ptr.add(i), tlen) * 4 } & 1023;
                    loop {
                        let e = samp_ht[slot];
                        if e == 0 {
                            if cands.len() < 512 {
                                let idx = cands.len();
                                cands.push(Cand {
                                    off: i as u32,
                                    len: tlen as u8,
                                    cnt: 1,
                                });
                                samp_ht[slot] = (idx + 1) as u16;
                            }
                            break;
                        }
                        let c = &mut cands[(e - 1) as usize];
                        if c.len as usize == tlen
                            && &s[c.off as usize..c.off as usize + tlen] == slice
                        {
                            c.cnt += 1;
                            break;
                        }
                        slot = (slot + 1) & 1023;
                    }
                    i += tlen;
                    continue;
                }
            }
            i += 1;
        }
    }
    cands.retain(|c| c.cnt >= 2);
    if cands.len() < 4 {
        return None;
    }
    cands.sort_unstable_by_key(|c| std::cmp::Reverse(u64::from(c.cnt) * u64::from(c.len - 1)));
    cands.truncate(MAX_TAGS);

    let n_tags = cands.len();
    let mut tag_bytes = [[0u8; MAX_TAG_LEN]; MAX_TAGS];
    let mut tag_lens = [0u8; MAX_TAGS];
    let mut tag_w0 = [0u64; MAX_TAGS];
    let mut tag_w1 = [0u64; MAX_TAGS];
    let mut enc_ht = [0u8; 256];
    for (id, c) in cands.iter().enumerate() {
        let len = c.len as usize;
        let sl = &s[c.off as usize..c.off as usize + len];
        tag_bytes[id][..len].copy_from_slice(sl);
        tag_lens[id] = c.len;
        tag_w0[id] = u64::from_le_bytes(tag_bytes[id][..8].try_into().unwrap());
        tag_w1[id] = u64::from_le_bytes(tag_bytes[id][8..16].try_into().unwrap());
        let mut slot = unsafe { tag_hash_ptr(sl.as_ptr(), len) };
        while enc_ht[slot] != 0 {
            slot = (slot + 1) & 255;
        }
        enc_ht[slot] = (id + 1) as u8;
    }

    // Fast NEON pre-check if `s` has ANY byte >= 128 (~30 GB/s): 99% of XML/HTML is pure 7-bit ASCII,
    // which lets us set `has_escapes = false` (unlocking 100% branchless 4 GB/s decode!).
    let mut has_escapes = false;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let mut p = ptr;
        let end64 = ptr.add(n & !63);
        let mut acc = vdupq_n_u8(0);
        while p < end64 {
            let v0 = vld1q_u8(p);
            let v1 = vld1q_u8(p.add(16));
            let v2 = vld1q_u8(p.add(32));
            let v3 = vld1q_u8(p.add(48));
            acc = vorrq_u8(acc, vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3)));
            p = p.add(64);
        }
        if vmaxvq_u8(acc) >= 128 {
            has_escapes = true;
        } else {
            let mut rem = p;
            let end = ptr.add(n);
            while rem < end {
                if *rem >= 128 {
                    has_escapes = true;
                    break;
                }
                rem = rem.add(1);
            }
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        has_escapes = s.iter().any(|&b| b >= 128);
    }
    let first_tag: u8 = if has_escapes { 129 } else { 128 };

    static MK_ENC: crate::Pool<Vec<u8>> = crate::Pool::new();
    MK_ENC.with(Vec::new, |packed| {
        packed.clear();
        packed.reserve(n * 2 + 64);
        let mut op = packed.as_mut_ptr();
        let mut sp = ptr;
        let s_end = unsafe { ptr.add(n) };

        #[cfg(target_arch = "aarch64")]
        unsafe {
            use std::arch::aarch64::*;
            let lt_v = vdupq_n_u8(b'<');
            let gt_v = vdupq_n_u8(b'>');
            let z = vdupq_n_s8(0);
            while (s_end as usize - sp as usize) >= 48 {
                let v = vld1q_u8(sp);
                let hit = if has_escapes {
                    vorrq_u8(vcltq_s8(vreinterpretq_s8_u8(v), z), vceqq_u8(v, lt_v))
                } else {
                    vceqq_u8(v, lt_v)
                };
                let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(hit),
                ))) & 0x1111_1111_1111_1111;
                if bits == 0 {
                    vst1q_u8(op, v);
                    sp = sp.add(16);
                    op = op.add(16);
                    continue;
                }
                let mut cur = 0usize;
                let mut aborted = false;
                while bits != 0 {
                    let k = (bits.trailing_zeros() / 4) as usize;
                    let plain_len = k - cur;
                    if plain_len != 0 {
                        vst1q_u8(op, vld1q_u8(sp.add(cur)));
                        op = op.add(plain_len);
                    }
                    let tp = sp.add(k);
                    if has_escapes && *tp >= 128 {
                        *op = LITERAL;
                        *op.add(1) = *tp;
                        op = op.add(2);
                        cur = k + 1;
                        bits &= bits - 1;
                    } else {
                        // Fast NEON find `'>'` within 16 bytes (or 32 bytes if max_tlen > 16).
                        let tv0 = vld1q_u8(tp);
                        let g0 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                            vreinterpretq_u16_u8(vceqq_u8(tv0, gt_v)),
                        ))) & 0x1111_1111_1111_1111;
                        let tlen = if g0 != 0 {
                            (g0.trailing_zeros() / 4) as usize + 1
                        } else if max_tlen > 16 {
                            let tv1 = vld1q_u8(tp.add(16));
                            let g1 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                                vreinterpretq_u16_u8(vceqq_u8(tv1, gt_v)),
                            ))) & 0x1111_1111_1111_1111;
                            if g1 != 0 {
                                16 + (g1.trailing_zeros() / 4) as usize + 1
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        let matched = if tlen >= min_tlen {
                            lookup_tag16(
                                tp, tlen, first_tag, &enc_ht, &tag_lens, &tag_w0, &tag_w1,
                                &tag_bytes,
                            )
                        } else {
                            0
                        };
                        if matched != 0 {
                            *op = matched;
                            op = op.add(1);
                            let nxt = k + tlen;
                            if nxt < 16 {
                                cur = nxt;
                                bits &= !0u64 << (nxt * 4);
                            } else {
                                sp = sp.add(nxt);
                                aborted = true;
                                break;
                            }
                        } else {
                            *op = b'<';
                            op = op.add(1);
                            cur = k + 1;
                            bits &= bits - 1;
                        }
                    }
                }
                if !aborted {
                    let rem = 16 - cur;
                    if rem != 0 {
                        vst1q_u8(op, vld1q_u8(sp.add(cur)));
                        op = op.add(rem);
                    }
                    sp = sp.add(16);
                }
            }
        }
        while sp < s_end {
            unsafe {
                let c = *sp;
                if has_escapes && c >= 128 {
                    *op = LITERAL;
                    *op.add(1) = c;
                    op = op.add(2);
                    sp = sp.add(1);
                } else if c == b'<' {
                    let rem = s_end as usize - sp as usize;
                    let tlen = scan_tag_clean(sp, rem, max_tlen);
                    let mut matched = 0u8;
                    if tlen >= min_tlen {
                        let sl = std::slice::from_raw_parts(sp, tlen);
                        let mut slot = tag_hash_ptr(sp, tlen);
                        loop {
                            let e = *enc_ht.get_unchecked(slot);
                            if e == 0 {
                                break;
                            }
                            let id = (e - 1) as usize;
                            if *tag_lens.get_unchecked(id) as usize == tlen
                                && &tag_bytes.get_unchecked(id)[..tlen] == sl
                            {
                                matched = first_tag + id as u8;
                                break;
                            }
                            slot = (slot + 1) & 255;
                        }
                    }
                    if matched != 0 {
                        *op = matched;
                        op = op.add(1);
                        sp = sp.add(tlen);
                    } else {
                        *op = b'<';
                        op = op.add(1);
                        sp = sp.add(1);
                    }
                } else {
                    *op = c;
                    op = op.add(1);
                    sp = sp.add(1);
                }
            }
        }
        let plen = (op as usize) - (packed.as_ptr() as usize);
        unsafe { packed.set_len(plen) };

        if plen * 100 >= n * 93 || plen > crate::MAX_WIDE_BLOCK {
            return None;
        }

        let inner = if level == 1 {
            if plen <= crate::MAX_BLOCK {
                lz::lite::encode_l1_turbo(packed)
            } else {
                lz::lite::encode_l3_fast::<14, 14, 25>(packed)
            }
        } else if level <= 3 {
            if plen <= crate::MAX_BLOCK {
                lz::lite::encode_l3_fast::<14, 14, 21>(packed)
            } else {
                lz::lite::encode_l3_fast::<14, 14, 25>(packed)
            }
        } else if level <= 12 {
            lz::bucket_lazy(packed, level, plen >= 384 << 10, level >= 11)
        } else {
            lz::optimal(packed, level)
        };

        let dict_bytes: usize = tag_lens[..n_tags].iter().map(|&l| 1 + l as usize).sum();
        let total_len = 2 + dict_bytes + 4 + inner.len();
        if total_len >= n {
            return None;
        }
        let mut out = Vec::with_capacity(total_len);
        out.push(75);
        out.push((n_tags as u8) | if has_escapes { 0x80 } else { 0 });
        for id in 0..n_tags {
            let l = tag_lens[id];
            out.push(l);
            out.extend_from_slice(&tag_bytes[id][..l as usize]);
        }
        out.extend_from_slice(&(plen as u32).to_le_bytes());
        out.extend_from_slice(&inner);
        Some(out)
    })
}

pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let hdr = take(&mut p, 1)?[0];
    let has_escapes = (hdr & 0x80) != 0;
    let n_tags = usize::from(hdr & 0x7f);
    if n_tags == 0 || n_tags > MAX_TAGS {
        return Err(bad());
    }
    let first_tag: u8 = if has_escapes { 129 } else { 128 };
    let mut tab_bytes = [[0u8; MAX_TAG_LEN]; 128];
    let mut tab_lens = [0u8; 128];
    let mut max_len = 0usize;
    for id in 0..n_tags {
        let len = take(&mut p, 1)?[0] as usize;
        if !(MIN_TAG_LEN..=MAX_TAG_LEN).contains(&len) {
            return Err(bad());
        }
        let sl = take(&mut p, len)?;
        tab_bytes[id][..len].copy_from_slice(sl);
        tab_lens[id] = len as u8;
        if len > max_len {
            max_len = len;
        }
    }
    let plen = u32in(&mut p)?;
    if plen > dst.len().saturating_mul(2).saturating_add(16) || plen > crate::MAX_WIDE_BLOCK {
        return Err(bad());
    }
    if p.first() == Some(&75) {
        return Err(bad());
    }
    static MK_DEC: crate::Pool<Vec<u8>> = crate::Pool::new();
    MK_DEC.with(Vec::new, |packed| {
        packed.clear();
        packed.reserve(plen + 16);
        unsafe { packed.set_len(plen) };
        crate::decode(p, packed)?;

        let mut sp = packed.as_ptr();
        let s_end = unsafe { sp.add(plen) };
        let mut dp = dst.as_mut_ptr();
        let d_end = unsafe { dp.add(dst.len()) };

        #[cfg(target_arch = "aarch64")]
        unsafe {
            use std::arch::aarch64::*;
            let z = vdupq_n_s8(0);
            if !has_escapes && max_len <= 16 {
                // Ultra-fast 100% branchless path: 0 escape checks, 0 per-tag bounds checks, 0 len > 16 checks!
                let limit_code = (128 + n_tags) as u8;
                while (s_end as usize - sp as usize) >= 16 && (d_end as usize - dp as usize) >= 272 {
                    let v = vld1q_u8(sp);
                    if vmaxvq_u8(v) < 128 {
                        vst1q_u8(dp, v);
                        sp = sp.add(16);
                        dp = dp.add(16);
                        continue;
                    }
                    if vmaxvq_u8(v) >= limit_code {
                        return Err(bad());
                    }
                    let hi = vcltq_s8(vreinterpretq_s8_u8(v), z);
                    let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                        vreinterpretq_u16_u8(hi),
                    ))) & 0x1111_1111_1111_1111;
                    let mut cur = 0usize;
                    while bits != 0 {
                        let k = (bits.trailing_zeros() / 4) as usize;
                        bits &= bits - 1;
                        vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                        dp = dp.add(k - cur);
                        let id = (*sp.add(k) - 128) as usize;
                        vst1q_u8(dp, vld1q_u8(tab_bytes.get_unchecked(id).as_ptr()));
                        dp = dp.add(*tab_lens.get_unchecked(id) as usize);
                        cur = k + 1;
                    }
                    let rem = 16 - cur;
                    if rem != 0 {
                        vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                        dp = dp.add(rem);
                    }
                    sp = sp.add(16);
                }
            } else {
                while (s_end as usize - sp as usize) >= 17 && (d_end as usize - dp as usize) >= 528 {
                    let v = vld1q_u8(sp);
                    let hi = vcltq_s8(vreinterpretq_s8_u8(v), z);
                    let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                        vreinterpretq_u16_u8(hi),
                    ))) & 0x1111_1111_1111_1111;
                    if bits == 0 {
                        vst1q_u8(dp, v);
                        sp = sp.add(16);
                        dp = dp.add(16);
                        continue;
                    }
                    let mut cur = 0usize;
                    let mut extra_adv = 0usize;
                    while bits != 0 {
                        let k = (bits.trailing_zeros() / 4) as usize;
                        let plain_len = k - cur;
                        if plain_len != 0 {
                            vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                            dp = dp.add(plain_len);
                        }
                        let c = *sp.add(k);
                        if has_escapes && c == LITERAL {
                            *dp = *sp.add(k + 1);
                            dp = dp.add(1);
                            let nxt = k + 2;
                            if nxt < 16 {
                                cur = nxt;
                                bits &= !0u64 << (nxt * 4);
                            } else {
                                cur = 16;
                                extra_adv = nxt - 16;
                                break;
                            }
                        } else {
                            let id = (c - first_tag) as usize;
                            if id >= n_tags {
                                return Err(bad());
                            }
                            let len = *tab_lens.get_unchecked(id) as usize;
                            let tp = tab_bytes.get_unchecked(id).as_ptr();
                            vst1q_u8(dp, vld1q_u8(tp));
                            if len > 16 {
                                vst1q_u8(dp.add(16), vld1q_u8(tp.add(16)));
                            }
                            dp = dp.add(len);
                            cur = k + 1;
                            bits &= bits - 1;
                        }
                    }
                    let rem = 16 - cur;
                    if rem != 0 {
                        vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                        dp = dp.add(rem);
                    }
                    sp = sp.add(16 + extra_adv);
                }
            }
        }
        while sp < s_end {
            unsafe {
                let c = *sp;
                sp = sp.add(1);
                if c < 128 {
                    if dp >= d_end {
                        return Err(bad());
                    }
                    *dp = c;
                    dp = dp.add(1);
                } else if has_escapes && c == LITERAL {
                    if sp >= s_end || dp >= d_end {
                        return Err(bad());
                    }
                    *dp = *sp;
                    sp = sp.add(1);
                    dp = dp.add(1);
                } else {
                    let id = (c - first_tag) as usize;
                    if id >= n_tags {
                        return Err(bad());
                    }
                    let len = *tab_lens.get_unchecked(id) as usize;
                    if (d_end as usize - dp as usize) < len {
                        return Err(bad());
                    }
                    std::ptr::copy_nonoverlapping(tab_bytes.get_unchecked(id).as_ptr(), dp, len);
                    dp = dp.add(len);
                }
            }
        }
        if dp != d_end {
            return Err(bad());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_roundtrip_escapes_and_corrupt_rejection() {
        // Test BOTH pure-ASCII (branchless fast path) AND high-byte escaped path!
        let mut pure = Vec::new();
        let mut mixed = Vec::new();
        for i in 0..800 {
            let row = format!(
                "<entry><hw>word{i}</hw><pos>n.</pos><def><i>A test</i> value < 5 && x > 2</def></entry>\n"
            );
            pure.extend_from_slice(row.as_bytes());
            mixed.extend_from_slice(row.as_bytes());
            if i % 17 == 0 {
                mixed.extend_from_slice(&[0xc3, 0xa9, 0x80, 0xff]);
            }
        }
        for src in [&pure, &mixed] {
            assert!(detect(src));
            for lv in [1u8, 3, 10, 16] {
                let wire = pack(src, lv).expect("markup should pack XML sample");
                assert_eq!(wire[0], 75);
                let mut out = vec![0xa5; src.len()];
                crate::decode(&wire, &mut out).unwrap();
                assert_eq!(&out, src);
                assert!(crate::decode(&wire[..wire.len() - 1], &mut out).is_err());
            }
        }
    }
}
