use crate::{Result, bad, lz, take, u32in};
use std::ops::Range;
fn u16at(s: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(s.get(i..i + 2)?.try_into().ok()?))
}
fn u32at(s: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(s.get(i..i + 4)?.try_into().ok()?))
}
pub(crate) fn code(s: &[u8]) -> Option<Range<usize>> {
    if !s.starts_with(b"MZ") {
        return None;
    }
    let at = u32at(s, 60)? as usize;
    let coff = s.get(at..)?;
    if !coff.starts_with(b"PE\0\0") || !matches!(u16at(coff, 4)?, 0x14c | 0x8664) {
        return None;
    }
    let n = usize::from(u16at(coff, 6)?);
    let start = 24 + usize::from(u16at(coff, 20)?);
    if !(1..=96).contains(&n) {
        return None;
    }
    let mut best = 0..0;
    for h in coff.get(start..start + n * 40)?.chunks_exact(40) {
        if u32at(h, 36)? & 0x20000020 != 0x20000020 {
            continue;
        }
        let off = u32at(h, 20)? as usize;
        let len = u32at(h, 16)? as usize;
        let end = off.checked_add(len)?;
        s.get(off..end)?;
        if len > best.len() {
            best = off..end;
        }
    }
    (best.len() >= 128 << 10).then_some(best)
}
fn branches<const ENCODE: bool>(s: &mut [u8], base: u32) {
    let n = s.len();
    let ptr = s.as_mut_ptr();
    let mut i = 0usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let m_fe = vdupq_n_u8(0xfe);
        let m_e8 = vdupq_n_u8(0xe8);
        while i + 36 <= n {
            let v0 = vld1q_u8(ptr.add(i));
            let v1 = vld1q_u8(ptr.add(i + 16));
            let h0 = vceqq_u8(vandq_u8(v0, m_fe), m_e8);
            let h1 = vceqq_u8(vandq_u8(v1, m_fe), m_e8);
            if vmaxvq_u8(vorrq_u8(h0, h1)) == 0 {
                i += 32;
                continue;
            }
            let mut bits0 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(h0),
            ))) & 0x1111111111111111;
            let mut next_i = i + 32;
            let mut skip_into_hi = 0usize;
            while bits0 != 0 {
                let k = (bits0.trailing_zeros() / 4) as usize;
                let pos = i + k;
                let b4 = *ptr.add(pos + 4);
                if b4 == 0 || b4 == 255 {
                    let d = ptr.add(pos + 1).cast::<u32>().read_unaligned().to_le();
                    let pc = base.wrapping_add(pos as u32 + 5);
                    let x = if ENCODE {
                        d.wrapping_add(pc)
                    } else {
                        d.wrapping_sub(pc)
                    };
                    let x = ((x << 7) as i32 >> 7) as u32;
                    ptr.add(pos + 1).cast::<u32>().write_unaligned(x.to_le());
                }
                let nxt = k + 5;
                if nxt < 16 {
                    bits0 &= !0u64 << (nxt * 4);
                } else {
                    skip_into_hi = nxt - 16;
                    break;
                }
            }
            let mut bits1 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(h1),
            ))) & 0x1111111111111111;
            if skip_into_hi != 0 {
                bits1 &= !0u64 << (skip_into_hi * 4);
            }
            while bits1 != 0 {
                let k = (bits1.trailing_zeros() / 4) as usize;
                let pos = i + 16 + k;
                let b4 = *ptr.add(pos + 4);
                if b4 == 0 || b4 == 255 {
                    let d = ptr.add(pos + 1).cast::<u32>().read_unaligned().to_le();
                    let pc = base.wrapping_add(pos as u32 + 5);
                    let x = if ENCODE {
                        d.wrapping_add(pc)
                    } else {
                        d.wrapping_sub(pc)
                    };
                    let x = ((x << 7) as i32 >> 7) as u32;
                    ptr.add(pos + 1).cast::<u32>().write_unaligned(x.to_le());
                }
                let nxt = k + 5;
                if nxt < 16 {
                    bits1 &= !0u64 << (nxt * 4);
                } else {
                    next_i = i + 16 + nxt;
                    break;
                }
            }
            i = next_i;
        }
        while i + 20 <= n {
            let v = vld1q_u8(ptr.add(i));
            let hit = vceqq_u8(vandq_u8(v, m_fe), m_e8);
            let mut bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(hit),
            ))) & 0x1111111111111111;
            if bits == 0 {
                i += 16;
                continue;
            }
            let base_i = i;
            let mut next_i = base_i + 16;
            while bits != 0 {
                let k = (bits.trailing_zeros() / 4) as usize;
                let pos = base_i + k;
                let b4 = *ptr.add(pos + 4);
                if b4 == 0 || b4 == 255 {
                    let d = ptr.add(pos + 1).cast::<u32>().read_unaligned().to_le();
                    let pc = base.wrapping_add(pos as u32 + 5);
                    let x = if ENCODE {
                        d.wrapping_add(pc)
                    } else {
                        d.wrapping_sub(pc)
                    };
                    let x = ((x << 7) as i32 >> 7) as u32;
                    ptr.add(pos + 1).cast::<u32>().write_unaligned(x.to_le());
                }
                let nxt = k + 5;
                if nxt < 16 {
                    bits &= !0u64 << (nxt * 4);
                } else {
                    next_i = base_i + nxt;
                    break;
                }
            }
            i = next_i;
        }
    }
    while i + 5 <= n {
        #[cfg(not(target_arch = "aarch64"))]
        if i + 8 <= n {
            let w = u64::from_le_bytes(s[i..i + 8].try_into().unwrap());
            let x = (w & 0xfefefefefefefefe) ^ 0xe8e8e8e8e8e8e8e8;
            let mask = x.wrapping_sub(0x0101010101010101) & !x & 0x8080808080808080;
            if mask == 0 {
                i += 8;
                continue;
            }
            i += mask.trailing_zeros() as usize / 8;
            if i + 5 > n {
                break;
            }
        }
        unsafe {
            if *ptr.add(i) & 254 != 232 {
                i += 1;
                continue;
            }
            let b4 = *ptr.add(i + 4);
            if b4 != 0 && b4 != 255 {
                // Skip the operand even when unchanged, so a later conversion cannot change this decision.
                i += 5;
                continue;
            }
            let d = ptr.add(i + 1).cast::<u32>().read_unaligned().to_le();
            let pc = base.wrapping_add(i as u32 + 5);
            let x = if ENCODE {
                d.wrapping_add(pc)
            } else {
                d.wrapping_sub(pc)
            };
            // Sign extension keeps the 25-bit operand recognizable in both directions.
            let x = ((x << 7) as i32 >> 7) as u32;
            ptr.add(i + 1).cast::<u32>().write_unaligned(x.to_le());
        }
        i += 5;
    }
}
pub(crate) fn pack(src: &[u8], range: Range<usize>, base: usize, level: u8) -> Vec<u8> {
    static X86_TMP: crate::Pool<Vec<u8>> = crate::Pool::new();
    X86_TMP.with(Vec::new, |tmp| {
        tmp.clear();
        tmp.extend_from_slice(src);
        let origin = base.wrapping_add(range.start) as u32;
        branches::<true>(&mut tmp[range.clone()], origin);
        let mut inner = if level <= 2 {
            lz::lite::encode_l1(tmp)
        } else if level <= 5 {
            lz::lite::encode_l3_fast::<15, 15, 21>(tmp)
        } else {
            lz::bucket_lazy_fast(tmp, level.min(12))
        };
        let mut out = Vec::with_capacity(13 + inner.len());
        out.push(70);
        out.extend_from_slice(&(range.start as u32).to_le_bytes());
        out.extend_from_slice(&(range.end as u32).to_le_bytes());
        out.extend_from_slice(&origin.to_le_bytes());
        out.append(&mut inner);
        if out.len() > src.len() {
            out.clear();
            out.push(0);
            out.extend_from_slice(src);
        }
        out
    })
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let a = u32in(&mut p)?;
    let b = u32in(&mut p)?;
    let base = u32::from_le_bytes(take(&mut p, 4)?.try_into().unwrap());
    if a > b || b > dst.len() || !matches!(p.first(), Some(1 | 13 | 16 | 17 | 41 | 42 | 44 | 74)) {
        return Err(bad());
    }
    crate::decode(p, dst)?;
    branches::<false>(&mut dst[a..b], base);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrapping_targets_and_false_opcodes() {
        let mut s = vec![];
        for i in 0..1031u32 {
            let pos = s.len() as u32;
            s.push(if i % 2 == 0 { 0xe8 } else { 0xe9 });
            s.extend_from_slice(&((i % 32 * 13).wrapping_sub(pos + 5)).to_le_bytes());
            s.extend_from_slice(&[0xe9, 0xe8, 0, 0, 0x31]);
        }
        s.extend_from_slice(&[0xe8, 0xe9, 0, 0, 1, 0, 0xe8, 0, 0, 0, 0]);
        for base in [0, 0x00ffff66, 0xff773333] {
            let mut f = s.clone();
            branches::<true>(&mut f, base);
            assert_ne!(f, s);
            branches::<false>(&mut f, base);
            assert_eq!(f, s);
        }
        let f = pack(&s, 5..s.len() - 7, 70, 3);
        let mut d = vec![0; s.len()];
        unpack(&f[1..], &mut d).unwrap();
        assert_eq!(d, s);
    }
}
