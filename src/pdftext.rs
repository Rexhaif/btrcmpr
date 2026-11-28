use crate::{Result, ans, bad, lz, take, u32in};
const GAP: u8 = 128;
const LITERAL: u8 = 255;

fn spacing(s: &[u8]) -> Option<(i32, usize)> {
    if s.first() != Some(&b')') {
        return None;
    }
    let negative = s.get(1) == Some(&b'-');
    let begin = 1 + usize::from(negative);
    let mut i = begin;
    let mut value = 0;
    while i < begin + 5 && s.get(i).is_some_and(u8::is_ascii_digit) {
        value = value * 10 + i32::from(s[i] - b'0');
        i += 1;
    }
    if i == begin || s.get(i) != Some(&b'(') || s[begin] == b'0' && (i != begin + 1 || negative) {
        return None;
    }
    Some((if negative { -value } else { value }, i + 1))
}
pub(crate) fn detect(s: &[u8]) -> bool {
    if !s.starts_with(b"%PDF-") || s.len() < 64 << 10 {
        return false;
    }
    let mut count = 0;
    for k in 0..8 {
        let a = (s.len() - 1024) * k / 7;
        let sample = &s[a..a + 1024];
        count += sample
            .iter()
            .enumerate()
            .filter(|&(j, &c)| c == b')' && spacing(&sample[j..]).is_some())
            .count();
    }
    count >= 96
}
#[inline(always)]
unsafe fn spacing_ptr(p: *const u8, end: *const u8) -> Option<(i32, usize)> {
    let rem = (end as usize) - (p as usize);
    if rem < 3 {
        return None;
    }
    let b1 = unsafe { *p.add(1) };
    let negative = b1 == b'-';
    let begin = 1 + usize::from(negative);
    if rem >= 7 {
        let d0 = unsafe { *p.add(begin) }.wrapping_sub(b'0');
        if d0 >= 10 {
            return None;
        }
        let c1 = unsafe { *p.add(begin + 1) };
        if c1 == b'(' {
            if d0 == 0 && negative {
                return None;
            }
            let v = i32::from(d0);
            return Some((if negative { -v } else { v }, begin + 2));
        }
        if d0 == 0 {
            return None;
        }
        let d1 = c1.wrapping_sub(b'0');
        if d1 >= 10 {
            return None;
        }
        let mut value = i32::from(d0) * 10 + i32::from(d1);
        let c2 = unsafe { *p.add(begin + 2) };
        if c2 == b'(' {
            return Some((if negative { -value } else { value }, begin + 3));
        }
        let d2 = c2.wrapping_sub(b'0');
        if d2 >= 10 {
            return None;
        }
        value = value * 10 + i32::from(d2);
        let c3 = unsafe { *p.add(begin + 3) };
        if c3 == b'(' {
            return Some((if negative { -value } else { value }, begin + 4));
        }
        let d3 = c3.wrapping_sub(b'0');
        if d3 >= 10 {
            return None;
        }
        value = value * 10 + i32::from(d3);
        let c4 = unsafe { *p.add(begin + 4) };
        if c4 == b'(' {
            return Some((if negative { -value } else { value }, begin + 5));
        }
        if rem >= begin + 6 {
            let d4 = c4.wrapping_sub(b'0');
            if d4 < 10 && unsafe { *p.add(begin + 5) } == b'(' {
                value = value * 10 + i32::from(d4);
                return Some((if negative { -value } else { value }, begin + 6));
            }
        }
        return None;
    }
    let max_end = (begin + 5).min(rem);
    let mut i = begin;
    let mut value = 0i32;
    while i < max_end {
        let d = unsafe { *p.add(i) }.wrapping_sub(b'0');
        if d >= 10 {
            break;
        }
        value = value * 10 + i32::from(d);
        i += 1;
    }
    if i == begin
        || i >= rem
        || unsafe { *p.add(i) } != b'('
        || (unsafe { *p.add(begin) } == b'0' && (i != begin + 1 || negative))
    {
        return None;
    }
    Some((if negative { -value } else { value }, i + 1))
}
#[derive(Copy, Clone)]
#[repr(C, align(8))]
struct Spelling {
    word: u64,
    n: usize,
}
const fn spell(x: i32) -> Spelling {
    let mut v = [0u8; 8];
    let mut at = 0;
    v[at] = b')';
    at += 1;
    if x < 0 {
        v[at] = b'-';
        at += 1;
    }
    let mut m = x.unsigned_abs();
    let mut d = 1;
    while m / d >= 10 {
        d *= 10;
    }
    while d > 0 {
        v[at] = b'0' + (m / d) as u8;
        at += 1;
        m %= d;
        d /= 10;
    }
    v[at] = b'(';
    Spelling {
        word: u64::from_le_bytes(v),
        n: at + 1,
    }
}
// Packed spelling for lengths <= 7 (`-1000..=155`): bytes 0..n are ASCII, byte 7 is length `n`.
const fn spell_packed(x: i32) -> u64 {
    let s = spell(x);
    let mut b = s.word.to_le_bytes();
    b[7] = s.n as u8;
    u64::from_le_bytes(b)
}
static GAPS: [u64; 900] = {
    let mut a = [0u64; 900];
    let mut i = 0;
    while i < a.len() {
        a[i] = spell_packed(-(i as i32) - 101);
        i += 1;
    }
    a
};
fn var(out: &mut Vec<u8>, mut v: u32) {
    while v >= 128 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}
fn number(p: &mut &[u8]) -> Result<u32> {
    let mut n = 0;
    for sh in [0, 7, 14] {
        let c = take(p, 1)?[0];
        n |= u32::from(c & 127) << sh;
        if c < 128 {
            return Ok(n);
        }
    }
    Err(bad())
}
#[inline(always)]
fn plain(s: &[u8], closing: bool) -> usize {
    let n = s.len();
    let ptr = s.as_ptr();
    let mut i = 0usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let close = vdupq_n_u8(b')');
        let z = vdupq_n_s8(0);
        while i + 16 <= n {
            let v = vld1q_u8(ptr.add(i));
            let hi = vcltq_s8(vreinterpretq_s8_u8(v), z);
            let hit = if closing {
                vorrq_u8(hi, vceqq_u8(v, close))
            } else {
                hi
            };
            let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(hit),
            )));
            if bits != 0 {
                return i + (bits.trailing_zeros() / 4) as usize;
            }
            i += 16;
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        const HI: u64 = 0x8080808080808080;
        while i + 8 <= n {
            let a = u64::from_le_bytes(s[i..i + 8].try_into().unwrap());
            let x = a ^ 0x2929292929292929;
            let mask = if closing {
                (x.wrapping_sub(0x0101010101010101) & !x) | a
            } else {
                a
            };
            if mask & HI != 0 {
                return i + (mask & HI).trailing_zeros() as usize / 8;
            }
            i += 8;
        }
    }
    while i < n {
        let c = unsafe { *ptr.add(i) };
        if c >= 128 || (closing && c == b')') {
            return i;
        }
        i += 1;
    }
    n
}
pub(crate) fn pack(s: &[u8], level: u8) -> Result<Vec<u8>> {
    let mut freq = [0u32; 256];
    let samp_len = if level <= 1 { 2048 } else { 8192 };
    for a in [0, s.len() / 2] {
        let mut p = &s[a..(a + samp_len).min(s.len())];
        while !p.is_empty() {
            let n = plain(p, true);
            p = &p[n..];
            if p.is_empty() {
                break;
            }
            if p[0] == b')'
                && let Some((v, k)) = unsafe { spacing_ptr(p.as_ptr(), p.as_ptr().add(p.len())) }
            {
                if (-100..=155).contains(&v) {
                    freq[(v + 100) as usize] += 1;
                }
                p = &p[k..];
                continue;
            }
            p = &p[1..];
        }
    }
    let mut ids: Vec<_> = (0..256).filter(|&i| freq[i] >= 2).collect();
    ids.sort_unstable_by_key(|&i| std::cmp::Reverse(freq[i]));
    ids.truncate(126);
    let mut code = [0u8; 256];
    for (i, &j) in ids.iter().enumerate() {
        code[j] = 129 + i as u8;
    }
    let mut out = Vec::with_capacity(s.len() / 2 + 256);
    out.push(72);
    out.push(ids.len() as u8);
    out.extend(ids.iter().map(|&j| j as u8));
    static PDFTXT_ENC: crate::Pool<(Vec<u8>, Vec<u8>)> = crate::Pool::new();
    PDFTXT_ENC.with(|| (Vec::new(), Vec::new()), |(txt, side)| {
        txt.clear();
        side.clear();
        txt.reserve(s.len() * 2 + 32);
        side.reserve(s.len() / 2 + 32);
        let mut tptr = txt.as_mut_ptr();
        let mut side_p = side.as_mut_ptr();
        let mut last = 0i32;
        let mut sp = s.as_ptr();
        let s_end = unsafe { sp.add(s.len()) };

        #[cfg(target_arch = "aarch64")]
        unsafe {
            use std::arch::aarch64::*;
            let close = vdupq_n_u8(b')');
            let z = vdupq_n_s8(0);
            while (s_end as usize - sp as usize) >= 32 {
                let v = vld1q_u8(sp);
                let hit = vorrq_u8(vcltq_s8(vreinterpretq_s8_u8(v), z), vceqq_u8(v, close));
                let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(hit),
                ))) & 0x1111111111111111;
                if bits == 0 {
                    vst1q_u8(tptr, v);
                    sp = sp.add(16);
                    tptr = tptr.add(16);
                    continue;
                }
                let mut cur = 0usize;
                let mut aborted = false;
                while bits != 0 {
                    let k = (bits.trailing_zeros() / 4) as usize;
                    let plain_len = k - cur;
                    if plain_len != 0 {
                        if plain_len <= 8 {
                            tptr.cast::<u64>()
                                .write_unaligned(sp.add(cur).cast::<u64>().read_unaligned());
                        } else {
                            vst1q_u8(tptr, vld1q_u8(sp.add(cur)));
                        }
                        tptr = tptr.add(plain_len);
                    }
                    let c = *sp.add(k);
                    if c == b')'
                        && let Some((val, span)) = spacing_ptr(sp.add(k), s_end)
                    {
                        let token = if val < -100 {
                            let diff = val - last;
                            last = val;
                            let mut zz = ((diff << 1) ^ (diff >> 31)) as u32;
                            if zz < 128 {
                                *side_p = zz as u8;
                                side_p = side_p.add(1);
                            } else {
                                while zz >= 128 {
                                    *side_p = (zz as u8) | 128;
                                    side_p = side_p.add(1);
                                    zz >>= 7;
                                }
                                *side_p = zz as u8;
                                side_p = side_p.add(1);
                            }
                            GAP
                        } else if val <= 155 {
                            *code.get_unchecked((val + 100) as usize)
                        } else {
                            0
                        };
                        if token != 0 {
                            *tptr = token;
                            tptr = tptr.add(1);
                            let nxt = k + span;
                            if nxt < 16 {
                                cur = nxt;
                                bits &= !0u64 << (nxt * 4);
                                continue;
                            } else {
                                sp = sp.add(nxt);
                                aborted = true;
                                break;
                            }
                        }
                    }
                    if c >= 128 {
                        *tptr = LITERAL;
                        tptr = tptr.add(1);
                    }
                    *tptr = c;
                    tptr = tptr.add(1);
                    cur = k + 1;
                    bits &= bits - 1;
                }
                if !aborted {
                    let rem = 16 - cur;
                    if rem != 0 {
                        if rem <= 8 {
                            tptr.cast::<u64>()
                                .write_unaligned(sp.add(cur).cast::<u64>().read_unaligned());
                        } else {
                            vst1q_u8(tptr, vld1q_u8(sp.add(cur)));
                        }
                        tptr = tptr.add(rem);
                    }
                    sp = sp.add(16);
                }
            }
        }
        unsafe { side.set_len((side_p as usize) - (side.as_ptr() as usize)) };
        let mut p = unsafe { std::slice::from_raw_parts(sp, (s_end as usize) - (sp as usize)) };
        while !p.is_empty() {
            let n = plain(p, true);
            if n != 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(p.as_ptr(), tptr, n);
                    tptr = tptr.add(n);
                }
                p = &p[n..];
                if p.is_empty() {
                    break;
                }
            }
            let c = p[0];
            if c == b')'
                && let Some((v, k)) = spacing(p)
            {
                let token = if v < -100 {
                    let diff = v - last;
                    last = v;
                    var(side, ((diff << 1) ^ (diff >> 31)) as u32);
                    GAP
                } else if v <= 155 {
                    code[(v + 100) as usize]
                } else {
                    0
                };
                if token != 0 {
                    unsafe {
                        *tptr = token;
                        tptr = tptr.add(1);
                    }
                    p = &p[k..];
                    continue;
                }
            }
            unsafe {
                if c >= 128 {
                    *tptr = LITERAL;
                    tptr = tptr.add(1);
                }
                *tptr = c;
                tptr = tptr.add(1);
            }
            p = &p[1..];
        }
        unsafe { txt.set_len((tptr as usize) - (txt.as_ptr() as usize)) };
        if txt.len() > s.len() - s.len() / 10 {
            return crate::encode_preset(s, crate::Preset::new(level)?);
        }
        if (2..=14).contains(&level) {
            out.extend_from_slice(&(side.len() as u32).to_le_bytes());
            out.push(0);
            out.extend_from_slice(side);
        } else {
            ans::put_config(side, &mut out, 0.995, 0, (0, 2));
        }
        out.extend_from_slice(&(txt.len() as u32).to_le_bytes());
        let packed = if level == 1 {
            crate::fastbytes::block(txt, 2)
        } else if level <= 9 {
            lz::lite::encode_l1(txt)
        } else if level <= 14 {
            lz::bucket_lazy_fast(txt, 8)
        } else {
            lz::bucket_lazy_fast(txt, level.min(12))
        };
        out.extend(packed);
        if out.len() > s.len() {
            out.clear();
            out.push(0);
            out.extend(s);
        }
        Ok(out)
    })
}
#[inline(always)]
fn expand(
    c: u8,
    src: &mut &[u8],
    side: &mut &[u8],
    last: &mut i32,
    dict: &[u64; 128],
) -> Result<Spelling> {
    if (129..=254).contains(&c) {
        let packed = unsafe { *dict.get_unchecked((c - 129) as usize) };
        if packed != 0 {
            return Ok(Spelling {
                word: packed,
                n: (packed >> 56) as usize,
            });
        }
        return Err(bad());
    }
    match c {
        GAP => {
            let z = if let Some((&b0, rest)) = side.split_first() {
                if b0 < 128 {
                    *side = rest;
                    u32::from(b0)
                } else {
                    number(side)?
                }
            } else {
                return Err(bad());
            };
            *last = last
                .checked_add(((z >> 1) as i32) ^ -((z & 1) as i32))
                .ok_or_else(bad)?;
            let idx = (-*last - 101) as usize;
            if idx < 900 {
                let packed = unsafe { *GAPS.get_unchecked(idx) };
                return Ok(Spelling {
                    word: packed,
                    n: (packed >> 56) as usize,
                });
            }
            if !(-99999..=-101).contains(last) {
                return Err(bad());
            }
            Ok(spell(*last))
        }
        LITERAL => Ok(Spelling {
            word: u64::from(take(src, 1)?[0]),
            n: 1,
        }),
        _ => Err(bad()),
    }
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let n = usize::from(take(&mut p, 1)?[0]);
    if n > 126 {
        return Err(bad());
    }
    let mut dict = [0u64; 128];
    for (slot, &x) in dict[..n].iter_mut().zip(take(&mut p, n)?) {
        *slot = spell_packed(i32::from(x) - 100);
    }
    static PDFTXT_DEC: crate::Pool<(Vec<u8>, Vec<u8>)> = crate::Pool::new();
    PDFTXT_DEC.with(|| (Vec::new(), Vec::new()), |(side_buf, txt)| {
        let side_cow = ans::get_into(&mut p, dst.len(), side_buf)?;
        let mut side = &*side_cow;
        let txtlen = u32in(&mut p)?;
        if txtlen > dst.len() || !matches!(p.first(), Some(1 | 13 | 16 | 17 | 41 | 44 | 74)) {
            return Err(bad());
        }
        let mut dst = dst;
        txt.clear();
        txt.reserve(txtlen);
        unsafe { txt.set_len(txtlen) };
        crate::decode(p, txt)?;
        let mut src = &txt[..];
        let mut last = 0i32;

        #[cfg(target_arch = "aarch64")]
        unsafe {
            use std::arch::aarch64::*;
            let z = vdupq_n_s8(0);
            let mut sp = src.as_ptr();
            let s_end = sp.add(src.len());
            let mut dp = dst.as_mut_ptr();
            let d_end = dp.add(dst.len());
            let mut side_p = side.as_ptr();
            let side_end = side_p.add(side.len());
            // >= 32 source bytes and >= 144 dst bytes guarantee every 16-byte wildcopy stays strictly in-bounds.
            while (s_end as usize - sp as usize) >= 32 && (d_end as usize - dp as usize) >= 144 {
                let v = vld1q_u8(sp);
                let neg = vcltq_s8(vreinterpretq_s8_u8(v), z);
                let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(neg),
                ))) & 0x1111111111111111;
                if bits == 0 {
                    vst1q_u8(dp, v);
                    sp = sp.add(16);
                    dp = dp.add(16);
                    continue;
                }
                let mut cur = 0usize;
                let mut aborted = false;
                while bits != 0 {
                    let k = (bits.trailing_zeros() / 4) as usize;
                    bits &= bits - 1;
                    let plain_len = k - cur;
                    if plain_len != 0 {
                        vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                        dp = dp.add(plain_len);
                    }
                    let c = *sp.add(k);
                    if (129..=254).contains(&c) {
                        let packed = *dict.get_unchecked((c - 129) as usize);
                        if packed == 0 {
                            return Err(bad());
                        }
                        dp.cast::<u64>().write_unaligned(packed.to_le());
                        dp = dp.add((packed >> 56) as usize);
                        cur = k + 1;
                    } else if c == GAP {
                        if side_p >= side_end {
                            return Err(bad());
                        }
                        let b0 = *side_p;
                        let zz = if b0 < 128 {
                            side_p = side_p.add(1);
                            u32::from(b0)
                        } else {
                            let mut s_slice = std::slice::from_raw_parts(
                                side_p,
                                (side_end as usize) - (side_p as usize),
                            );
                            let before = s_slice.len();
                            let zv = number(&mut s_slice)?;
                            side_p = side_p.add(before - s_slice.len());
                            zv
                        };
                        last = last
                            .checked_add(((zz >> 1) as i32) ^ -((zz & 1) as i32))
                            .ok_or_else(bad)?;
                        let idx = (-last - 101) as usize;
                        if idx < 900 {
                            let packed = *GAPS.get_unchecked(idx);
                            dp.cast::<u64>().write_unaligned(packed.to_le());
                            dp = dp.add((packed >> 56) as usize);
                        } else if (-99999..=-101).contains(&last) {
                            let exp = spell(last);
                            dp.cast::<u64>().write_unaligned(exp.word.to_le());
                            dp = dp.add(exp.n);
                        } else {
                            return Err(bad());
                        }
                        cur = k + 1;
                    } else if c == LITERAL {
                        if k + 1 < 16 {
                            *dp = *sp.add(k + 1);
                            dp = dp.add(1);
                            cur = k + 2;
                            bits &= !(1u64 << ((k + 1) * 4));
                        } else {
                            sp = sp.add(15);
                            aborted = true;
                            break;
                        }
                    } else {
                        return Err(bad());
                    }
                }
                if !aborted {
                    let rem = 16 - cur;
                    if rem != 0 {
                        vst1q_u8(dp, vld1q_u8(sp.add(cur)));
                        dp = dp.add(rem);
                    }
                    sp = sp.add(16);
                }
            }
            src = std::slice::from_raw_parts(sp, (s_end as usize) - (sp as usize));
            side = std::slice::from_raw_parts(side_p, (side_end as usize) - (side_p as usize));
            let done = (dp as usize) - (dst.as_ptr() as usize);
            dst = &mut dst[done..];
        }

        #[cfg(not(target_arch = "aarch64"))]
        while src.len() >= 8 && dst.len() >= 16 {
            let word: [u8; 8] = src[..8].try_into().unwrap();
            dst[..8].copy_from_slice(&word);
            let markers = u64::from_le_bytes(word) & 0x8080808080808080;
            if markers == 0 {
                src = &src[8..];
                dst = &mut dst[8..];
                continue;
            }
            let n = markers.trailing_zeros() as usize / 8;
            let c = word[n];
            src = &src[n + 1..];
            let v = expand(c, &mut src, &mut side, &mut last, &dict)?;
            dst[n..n + 8].copy_from_slice(&v.word.to_le_bytes());
            dst = &mut dst[n + v.n..];
        }

        while !src.is_empty() {
            let n = plain(src, false);
            let (chunk, rest) = dst.split_at_mut_checked(n).ok_or_else(bad)?;
            chunk.copy_from_slice(&src[..n]);
            src = &src[n..];
            dst = rest;
            if src.is_empty() {
                break;
            }
            let c = take(&mut src, 1)?[0];
            let v = expand(c, &mut src, &mut side, &mut last, &dict)?;
            let (chunk, rest) = dst.split_at_mut_checked(v.n).ok_or_else(bad)?;
            chunk.copy_from_slice(&v.word.to_le_bytes()[..v.n]);
            dst = rest;
        }
        if dst.is_empty() && side.is_empty() {
            Ok(())
        } else {
            Err(bad())
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spacing_preserves_spelling_and_binary() {
        let mut s = vec![];
        for i in 0..2000 {
            s.extend_from_slice(b"abc)1(def)-333(ghi)-1001(j");
            s.push((i % 256) as u8);
            s.extend_from_slice(b")-00()001()999999()127(x)-99999(");
        }
        let f = pack(&s, 3).unwrap();
        assert_eq!(f[0], 72);
        let mut d = vec![0; s.len()];
        unpack(&f[1..], &mut d).unwrap();
        assert_eq!(s, d);
        assert!(unpack(&f[1..f.len() - 1], &mut d).is_err());
    }
}
