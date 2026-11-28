use crate::{Result, bad, take, u32in};

#[inline]
fn key(s: &[u8], i: usize, shift: u32) -> usize {
    (u32::from_le_bytes(s[i..i + 4].try_into().unwrap()).wrapping_mul(0x9e3779b1) >> shift) as usize
}
fn length(out: &mut Vec<u8>, mut value: usize) {
    while value >= 255 {
        out.push(255);
        value -= 255;
    }
    out.push(value as u8);
}

pub(crate) fn put(s: &[u8], out: &mut Vec<u8>) {
    put_search_cap::<1, 14, false>(s, out);
}
pub(crate) fn put_fast(s: &[u8], out: &mut Vec<u8>) {
    put_search_cap::<1, 13, true>(s, out);
}
pub(crate) fn put_search<const DEPTH: usize>(s: &[u8], out: &mut Vec<u8>) {
    put_search_cap::<DEPTH, 16, false>(s, out);
}
fn put_search_cap<const DEPTH: usize, const MAX_BITS: u32, const FAST_SKIP: bool>(
    s: &[u8],
    out: &mut Vec<u8>,
) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    let mark = out.len();
    out.extend([0; 4]);
    let mut at = 0;
    if s.len() >= 16 {
        let n = s.len().next_power_of_two().clamp(256, 1usize << MAX_BITS);
        static FB_TAB1: crate::Pool<(Vec<u32>, u32)> = crate::Pool::new();
        let mut owned_tab = if DEPTH <= 2 {
            Vec::new()
        } else {
            vec![[0u32; DEPTH]; n]
        };
        let shift = 32 - n.ilog2();
        let mut i = 1;
        let mut misses = 0usize;
        if DEPTH == 1 {
            FB_TAB1.with(|| (Vec::new(), 1), |(tab, gen_id)| {
                if tab.len() < n {
                    tab.resize(n, 0);
                }
                let use_gen = s.len() < (1 << 20);
                let gen_hi: u32 = if use_gen {
                    *gen_id = (*gen_id + 1) & 0xfff;
                    if *gen_id == 0 {
                        tab.fill(0);
                        *gen_id = 1;
                    }
                    *gen_id << 20
                } else {
                    tab[..n].fill(0);
                    0
                };
                let t = &mut tab[..n];
                let sp = s.as_ptr();
                let slen = s.len();
                if FAST_SKIP {
                    out.reserve(slen + slen / 16 + 64);
                }
                let k0 = (unsafe { sp.cast::<u32>().read_unaligned().to_le() }
                    .wrapping_mul(0x9e3779b1)
                    >> shift) as usize;
                unsafe { *t.get_unchecked_mut(k0) = gen_hi };
                while i + 8 <= slen {
                    let w = unsafe { sp.add(i).cast::<u32>().read_unaligned().to_le() };
                    let k = (w.wrapping_mul(0x9e3779b1) >> shift) as usize;
                    let entry = unsafe { *t.get_unchecked(k) };
                    unsafe { *t.get_unchecked_mut(k) = gen_hi | (i as u32) };
                    let (valid, q) = if use_gen {
                        ((entry & 0xfff0_0000) == gen_hi, (entry & 0x000f_ffff) as usize)
                    } else {
                        (true, entry as usize)
                    };
                    if !valid
                        || q >= i
                        || i - q > 65535
                        || unsafe { sp.add(q).cast::<u32>().read_unaligned().to_le() } != w
                    {
                        i += if FAST_SKIP {
                            1 + (misses >> 4).min(31)
                        } else {
                            1 + (misses >> 5).min(7)
                        };
                        misses += 1;
                        continue;
                    }
                    let mut l = 4 + crate::lz::common(s, q + 4, i + 4);
                    let mut j = q;
                    misses = 0;
                    let dist = i - j;
                    while i > at && j > 0 && unsafe { *sp.add(i - 1) == *sp.add(j - 1) } {
                        i -= 1;
                        j -= 1;
                        l += 1;
                    }
                    let lit = i - at;
                    let m = l - 4;
                    out.push(((lit.min(15) << 4) | m.min(15)) as u8);
                    if lit >= 15 {
                        length(out, lit - 15);
                    }
                    out.extend_from_slice(&s[at..i]);
                    out.extend_from_slice(&(dist as u16).to_le_bytes());
                    if m >= 15 {
                        length(out, m - 15);
                    }
                    i += l;
                    at = i;
                    if i + 4 <= slen {
                        let k2 = (unsafe { sp.add(i - 2).cast::<u32>().read_unaligned().to_le() }
                            .wrapping_mul(0x9e3779b1)
                            >> shift) as usize;
                        unsafe { *t.get_unchecked_mut(k2) = gen_hi | ((i - 2) as u32) };
                    }
                }
            });
        } else if DEPTH == 2 {
            // Fast 2-slot L2-hot salted thread-local table (1 << 14 = 128 KiB, zero memset!).
            static FB_TAB2: crate::Pool<(Vec<u64>, u32)> = crate::Pool::new();
            let n2 = if FAST_SKIP {
                n.min(1 << 13)
            } else {
                n.min(1 << 15)
            };
            let sh2 = 32 - n2.ilog2();
            FB_TAB2.with(|| (Vec::new(), 1), |(tab, gen_id)| {
                if tab.len() < n2 {
                    tab.resize(n2, 0);
                }
                let use_gen = s.len() < (1 << 20);
                let gen_hi: u32 = if use_gen {
                    *gen_id = (*gen_id + 1) & 0xfff;
                    if *gen_id == 0 {
                        tab.fill(0);
                        *gen_id = 1;
                    }
                    *gen_id << 20
                } else {
                    tab[..n2].fill(0);
                    0
                };
                let t = &mut tab[..n2];
                let sp = s.as_ptr();
                let slen = s.len();
                if FAST_SKIP {
                    out.reserve(slen + slen / 16 + 64);
                }
                let k0 = (unsafe { sp.cast::<u32>().read_unaligned().to_le() }
                    .wrapping_mul(0x9e3779b1)
                    >> sh2) as usize;
                unsafe { *t.get_unchecked_mut(k0) = u64::from(gen_hi) };
                while i + 8 <= slen {
                    let w64 = unsafe { sp.add(i).cast::<u64>().read_unaligned().to_le() };
                    let w = w64 as u32;
                    let k = (w.wrapping_mul(0x9e3779b1) >> sh2) as usize;
                    let old = unsafe { *t.get_unchecked(k) };
                    let cur = gen_hi | (i as u32);
                    unsafe { *t.get_unchecked_mut(k) = (old << 32) | u64::from(cur) };
                    let e0 = old as u32;
                    let e1 = (old >> 32) as u32;
                    let mut best_l = 0usize;
                    let mut best_j = 0usize;
                    let stop_len = if FAST_SKIP { 7usize } else { 64usize };
                    for entry in [e0, e1] {
                        let (valid, q) = if use_gen {
                            ((entry & 0xfff0_0000) == gen_hi, (entry & 0x000f_ffff) as usize)
                        } else {
                            (true, entry as usize)
                        };
                        if valid && q < i && i - q <= 65535 {
                            let rw64 = unsafe { sp.add(q).cast::<u64>().read_unaligned().to_le() };
                            let diff = w64 ^ rw64;
                            if (diff as u32) == 0 {
                                let len = if diff != 0 {
                                    (diff.trailing_zeros() / 8) as usize
                                } else {
                                    8 + crate::lz::common(s, q + 8, i + 8)
                                };
                                if len > best_l {
                                    best_l = len;
                                    best_j = q;
                                    if best_l >= stop_len {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    if best_l == 0 {
                        i += if FAST_SKIP {
                            1 + (misses >> 4).min(15)
                        } else {
                            1
                        };
                        misses += 1;
                        continue;
                    }
                    misses = 0;
                    let mut l = best_l;
                    let mut j = best_j;
                    let dist = i - j;
                    while i > at && j > 0 && unsafe { *sp.add(i - 1) == *sp.add(j - 1) } {
                        i -= 1;
                        j -= 1;
                        l += 1;
                    }
                    let lit = i - at;
                    let m = l - 4;
                    if FAST_SKIP {
                        let need = 1 + lit + 2 + lit / 255 + m / 255 + 16;
                        if out.capacity() - out.len() < need {
                            out.reserve(need.max(s.len() / 2));
                        }
                        unsafe {
                            let mut op = out.as_mut_ptr().add(out.len());
                            *op = ((lit.min(15) << 4) | m.min(15)) as u8;
                            op = op.add(1);
                            if lit >= 15 {
                                let mut rem = lit - 15;
                                while rem >= 255 {
                                    *op = 255;
                                    op = op.add(1);
                                    rem -= 255;
                                }
                                *op = rem as u8;
                                op = op.add(1);
                            }
                            if lit <= 16 && at + 16 <= slen {
                                crate::lz::copy16(sp.add(at), op);
                            } else {
                                std::ptr::copy_nonoverlapping(sp.add(at), op, lit);
                            }
                            op = op.add(lit);
                            op.cast::<u16>().write_unaligned((dist as u16).to_le());
                            op = op.add(2);
                            if m >= 15 {
                                let mut rem = m - 15;
                                while rem >= 255 {
                                    *op = 255;
                                    op = op.add(1);
                                    rem -= 255;
                                }
                                *op = rem as u8;
                                op = op.add(1);
                            }
                            out.set_len((op as usize) - (out.as_ptr() as usize));
                        }
                    } else {
                        out.push(((lit.min(15) << 4) | m.min(15)) as u8);
                        if lit >= 15 {
                            length(out, lit - 15);
                        }
                        out.extend_from_slice(&s[at..i]);
                        out.extend_from_slice(&(dist as u16).to_le_bytes());
                        if m >= 15 {
                            length(out, m - 15);
                        }
                    }
                    let end = i + l;
                    if !FAST_SKIP && i + 5 <= slen {
                        let p1 = i + 1;
                        let k1 = (unsafe { sp.add(p1).cast::<u32>().read_unaligned().to_le() }
                            .wrapping_mul(0x9e3779b1)
                            >> sh2) as usize;
                        let o1 = unsafe { *t.get_unchecked(k1) };
                        unsafe {
                            *t.get_unchecked_mut(k1) = (o1 << 32) | u64::from(gen_hi | (p1 as u32));
                        }
                    }
                    i = end;
                    at = i;
                    if !FAST_SKIP && i + 4 <= slen {
                        let p2 = i - 2;
                        let k2 = (unsafe { sp.add(p2).cast::<u32>().read_unaligned().to_le() }
                            .wrapping_mul(0x9e3779b1)
                            >> sh2) as usize;
                        let o2 = unsafe { *t.get_unchecked(k2) };
                        unsafe {
                            *t.get_unchecked_mut(k2) = (o2 << 32) | u64::from(gen_hi | (p2 as u32));
                        }
                    }
                }
            });
        } else {
            let table = &mut owned_tab;
            while i + 8 <= s.len() {
                let k = key(s, i, shift);
                let bucket = &mut table[k];
                let old = *bucket;
                bucket.copy_within(..DEPTH - 1, 1);
                bucket[0] = i as u32;
                let mut j = 0;
                let mut l = 0;
                for pos in old {
                    let q = pos as usize;
                    if i - q > 65535 || s[q..q + 4] != s[i..i + 4] {
                        continue;
                    }
                    let len = 4 + crate::lz::common(s, q + 4, i + 4);
                    if len > l {
                        l = len;
                        j = q;
                    }
                    if l >= 96 {
                        break;
                    }
                }
                if l == 0 {
                    i += 1;
                    misses += 1;
                    continue;
                }
                let _ = misses;
                misses = 0;
                let dist = i - j;
                while i > at && j > 0 && s[i - 1] == s[j - 1] {
                    i -= 1;
                    j -= 1;
                    l += 1;
                }
                let lit = i - at;
                let m = l - 4;
                out.push(((lit.min(15) << 4) | m.min(15)) as u8);
                if lit >= 15 {
                    length(out, lit - 15);
                }
                out.extend_from_slice(&s[at..i]);
                out.extend_from_slice(&(dist as u16).to_le_bytes());
                if m >= 15 {
                    length(out, m - 15);
                }
                let end = i + l;
                for t in i + 1..end.min(i + 10) {
                    if t + 4 <= s.len() {
                        let b = &mut table[key(s, t, shift)];
                        b.copy_within(..DEPTH - 1, 1);
                        b[0] = t as u32;
                    }
                }
                i = end;
                at = i;
                if i + 4 <= s.len() {
                    let b = &mut table[key(s, i - 2, shift)];
                    b.copy_within(..DEPTH - 1, 1);
                    b[0] = (i - 2) as u32;
                }
            }
        }
    }
    if at < s.len() {
        let n = s.len() - at;
        out.push((n.min(15) << 4) as u8);
        if n >= 15 {
            length(out, n - 15);
        }
        out.extend_from_slice(&s[at..]);
    }
    let packed = out.len() - mark - 4;
    if packed >= s.len() {
        out.truncate(mark + 4);
        out.extend_from_slice(s);
    } else {
        out[mark..mark + 4].copy_from_slice(&(packed as u32).to_le_bytes());
    }
}
#[inline]
fn read_len(p: &mut &[u8], mut n: usize) -> Result<usize> {
    if n == 15 {
        loop {
            let b = usize::from(take(p, 1)?[0]);
            n = n.checked_add(b).ok_or_else(bad)?;
            if b != 255 {
                break;
            }
        }
    }
    Ok(n)
}
pub(crate) fn get<'a>(p: &mut &'a [u8], limit: usize) -> Result<std::borrow::Cow<'a, [u8]>> {
    use std::borrow::Cow;
    let n = u32in(p)?;
    let k = u32in(p)?;
    if n > limit || k > n {
        return Err(bad());
    }
    if k == 0 {
        return Ok(Cow::Borrowed(take(p, n)?));
    }
    let mut out = Vec::with_capacity(n);
    unsafe { out.set_len(n) };
    expand(take(p, k)?, &mut out)?;
    Ok(Cow::Owned(out))
}
pub(crate) fn get_into(p: &mut &[u8], out: &mut [u8]) -> Result<()> {
    let n = u32in(p)?;
    let k = u32in(p)?;
    if n != out.len() || k > n {
        return Err(bad());
    }
    if k == 0 {
        out.copy_from_slice(take(p, n)?);
        Ok(())
    } else {
        expand(take(p, k)?, out)
    }
}
fn expand(mut src: &[u8], out: &mut [u8]) -> Result<()> {
    let n = out.len();
    let mut at;
    unsafe {
        let mut sp = src.as_ptr();
        let s_end = sp.add(src.len());
        let d_base = out.as_mut_ptr();
        let mut dp = d_base;
        let d_end = d_base.add(n);
        // Fast pointer loop while >= 32 input bytes and >= 64 output bytes remain.
        while (s_end as usize - sp as usize) >= 32 && (d_end as usize - dp as usize) >= 64 {
            let tag = *sp;
            sp = sp.add(1);
            let mut lit = usize::from(tag >> 4);
            if lit == 15 {
                let mut rem_s = std::slice::from_raw_parts(sp, s_end as usize - sp as usize);
                lit = read_len(&mut rem_s, 15)?;
                sp = rem_s.as_ptr();
                if lit > (s_end as usize - sp as usize) || lit > (d_end as usize - dp as usize) {
                    return Err(bad());
                }
                std::ptr::copy_nonoverlapping(sp, dp, lit);
                sp = sp.add(lit);
                dp = dp.add(lit);
            } else {
                crate::lz::copy16(sp, dp);
                sp = sp.add(lit);
                dp = dp.add(lit);
            }
            if sp == s_end {
                if tag & 15 != 0 {
                    return Err(bad());
                }
                break;
            }
            if (s_end as usize - sp as usize) < 2 {
                return Err(bad());
            }
            let d = usize::from(u16::from_le(sp.cast::<u16>().read_unaligned()));
            sp = sp.add(2);
            let mut m = usize::from(tag & 15) + 4;
            let produced = dp as usize - d_base as usize;
            if m == 19 {
                let mut rem_s = std::slice::from_raw_parts(sp, s_end as usize - sp as usize);
                m = read_len(&mut rem_s, 15)?.checked_add(4).ok_or_else(bad)?;
                sp = rem_s.as_ptr();
            }
            if d == 0 || d > produced || m > (d_end as usize - dp as usize) {
                return Err(bad());
            }
            let d_rem = d_end as usize - (dp as usize + m);
            if d >= 16 && m <= 32 && d_rem >= 16 {
                let ms = dp.sub(d);
                crate::lz::copy16(ms, dp);
                if m > 16 {
                    crate::lz::copy16(ms.add(16), dp.add(16));
                }
            } else if d_rem >= 16 {
                crate::lz::long_match(dp, d, m);
            } else if d == 1 {
                std::ptr::write_bytes(dp, *dp.sub(1), m);
            } else {
                let mut cur = dp as usize - d_base as usize;
                let end = cur + m;
                let mut span = d;
                while cur < end {
                    let count = span.min(end - cur);
                    std::ptr::copy(d_base.add(cur - span), d_base.add(cur), count);
                    cur += count;
                    span += count;
                }
            }
            dp = dp.add(m);
        }
        src = std::slice::from_raw_parts(sp, s_end as usize - sp as usize);
        at = dp as usize - d_base as usize;
    }
    while !src.is_empty() {
        let tag = take(&mut src, 1)?[0];
        let lit = read_len(&mut src, usize::from(tag >> 4))?;
        if lit > n - at || lit > src.len() {
            return Err(bad());
        }
        if lit <= 16 && src.len() >= 16 && n - at >= 16 {
            unsafe { crate::lz::copy16(src.as_ptr(), out.as_mut_ptr().add(at)) };
            src = &src[lit..];
        } else {
            out[at..at + lit].copy_from_slice(&src[..lit]);
            src = &src[lit..];
        }
        at += lit;
        if src.is_empty() {
            if tag & 15 != 0 {
                return Err(bad());
            }
            break;
        }
        let d = usize::from(u16::from_le_bytes(take(&mut src, 2)?.try_into().unwrap()));
        let m = read_len(&mut src, usize::from(tag & 15))?
            .checked_add(4)
            .ok_or_else(bad)?;
        if d == 0 || d > at || m > n - at {
            return Err(bad());
        }
        let end = at + m;
        if n - end >= 16 {
            // The padded destination also covers the speculative source load for short offsets.
            unsafe {
                let dest = out.as_mut_ptr().add(at);
                if d >= 16 && m <= 16 {
                    crate::lz::copy16(dest.sub(d), dest);
                } else {
                    crate::lz::long_match(dest, d, m);
                }
            }
        } else if d == 1 {
            let x = out[at - 1];
            out[at..end].fill(x);
        } else {
            let mut span = d;
            while at < end {
                let count = span.min(end - at);
                out.copy_within(at - span..at - span + count, at);
                at += count;
                span += count;
            }
        }
        at = end;
    }
    if at != n {
        return Err(bad());
    }
    Ok(())
}
pub(crate) fn dense(s: &[u8]) -> bool {
    if !(32 << 10..=384 << 10).contains(&s.len()) {
        return false;
    }
    if (0..64)
        .filter(|&i| {
            let x = s[(s.len() - 1) * i / 63];
            !(32..127).contains(&x) && !matches!(x, 9 | 10 | 13)
        })
        .count()
        < 16
    {
        return false;
    }
    let mut trial = Vec::with_capacity(2100);
    for off in [0, s.len() / 2] {
        trial.clear();
        put_fast(&s[off..off + 2048], &mut trial);
        if trial.len() > 922 {
            return false;
        }
    }
    true
}
pub(crate) fn block(s: &[u8], level: u8) -> Vec<u8> {
    let mut out = vec![74];
    if level <= 1 {
        put(s, &mut out);
    } else if level <= 3 {
        put_search_cap::<2, 14, true>(s, &mut out);
    } else {
        put_search::<4>(s, &mut out);
    }
    out
}
pub(crate) fn unblock(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    get_into(&mut p, dst)?;
    if !p.is_empty() {
        return Err(bad());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets_lengths_and_truncation() {
        for n in [0, 1, 14, 15, 16, 31, 255, 271, 1900, 75000] {
            for d in [1, 2, 7, 16, 31, 401] {
                let src: Vec<_> = (0..n).map(|i| ((i % d) * 87) as u8).collect();
                let mut w = vec![];
                put(&src, &mut w);
                assert_eq!(&*get(&mut w.as_slice(), n).unwrap(), src);
                assert!(get(&mut &w[..w.len() - 1], n).is_err());
            }
        }
    }
}
