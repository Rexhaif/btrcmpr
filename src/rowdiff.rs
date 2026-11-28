use crate::{Result, bad, fastbytes, take};

#[inline(always)]
fn subtract(a: u128, b: u128) -> u128 {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let va = vld1q_u8(&a.to_le_bytes()[0]);
        let vb = vld1q_u8(&b.to_le_bytes()[0]);
        let vr = vsubq_u8(va, vb);
        let mut out = [0u8; 16];
        vst1q_u8(out.as_mut_ptr(), vr);
        u128::from_le_bytes(out)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        const HIGH: u128 = 0x80808080808080808080808080808080;
        ((a | HIGH) - (b & !HIGH)) ^ ((a ^ !b) & HIGH)
    }
}
#[cfg(not(target_arch = "aarch64"))]
#[inline(always)]
fn add(a: u128, b: u128) -> u128 {
    const HIGH: u128 = 0x80808080808080808080808080808080;
    ((a & !HIGH) + (b & !HIGH)) ^ ((a ^ b) & HIGH)
}
#[inline(always)]
fn load(s: &[u8], i: usize, w: usize) -> u128 {
    if i + 16 <= s.len() {
        return unsafe { s.as_ptr().add(i).cast::<u128>().read_unaligned() }.to_le();
    }
    let mut b = [0; 16];
    b[..w].copy_from_slice(&s[i..i + w]);
    u128::from_le_bytes(b)
}
#[inline(always)]
fn hash(v: u128) -> u64 {
    let x = (v as u64).wrapping_mul(0x9e3779b185ebca87) ^ (v >> 64) as u64;
    (x ^ (x >> 29)).wrapping_mul(0xc2b2ae3d27d4eb4f)
}
pub(crate) fn pack(s: &[u8], w: usize, level: u8) -> Vec<u8> {
    let rows = s.len() / w;
    let step = if rows < 512 || level >= 16 {
        1
    } else if level >= 5 {
        3
    } else if level == 1 {
        16
    } else {
        8
    };
    let cap = (rows.div_ceil(step).max(1) * 2).next_power_of_two();
    static RD_ENC: crate::Pool<(Vec<u32>, Vec<(u128, u32)>, Vec<u8>)> = crate::Pool::new();
    RD_ENC.with(
        || (Vec::new(), Vec::new(), Vec::new()),
        |(table, pool, data)| {
        table.clear();
        table.resize(cap, 0);
        pool.clear();
        data.clear();
        let mask = u128::MAX >> (8 * (16 - w));
        let shift = 64 - cap.ilog2();
        let tmask = cap - 1;
        let mut rng = 35791u32;
        for base in (0..rows).step_by(step) {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = base + ((u64::from(rng) * (rows - base).min(step) as u64) >> 32) as usize;
            let a = load(s, i * w, w) & mask;
            let prev = if i == 0 {
                0
            } else {
                load(s, (i - 1) * w, w) & mask
            };
            let delta = subtract(a, prev);
            let mut slot = (hash(delta) >> shift) as usize;
            loop {
                let id = unsafe { *table.get_unchecked(slot) } as usize;
                if id == 0 {
                    unsafe { *table.get_unchecked_mut(slot) = (pool.len() + 1) as u32 };
                    pool.push((delta, 1));
                    break;
                }
                if unsafe { pool.get_unchecked(id - 1).0 } == delta {
                    unsafe { pool.get_unchecked_mut(id - 1).1 += 1 };
                    break;
                }
                slot = (slot + 1) & tmask;
            }
        }
        let count = pool.len().min(254);
        let key = |v: &(u128, u32)| (std::cmp::Reverse(v.1), v.0);
        if pool.len() > count {
            pool.select_nth_unstable_by_key(count, key);
            pool.truncate(count);
        }
        pool.sort_unstable_by_key(key);
        let mut codes = [255u8; 1024];
        let mut keys = [0u128; 1024];
        data.reserve(rows * 2 + 4096);
        for (j, &(v, _)) in pool.iter().enumerate() {
            data.extend_from_slice(&v.to_le_bytes()[..w]);
            let mut i = (hash(v) >> 54) as usize;
            while codes[i] != 255 {
                i = (i + 1) & 1023;
            }
            codes[i] = j as u8;
            keys[i] = v;
        }
        let head = data.len();
        data.resize(head + rows, 0);
        let (mut prev, mut last, mut rank) = (0u128, u128::MAX, 255u8);
        let safe_rows = s.len().saturating_sub(16) / w;
        let sp = s.as_ptr();
        for i in 0..rows {
            let x = if i < safe_rows {
                unsafe { sp.add(i * w).cast::<u128>().read_unaligned() }.to_le() & mask
            } else {
                load(s, i * w, w) & mask
            };
            let d = subtract(x, prev);
            prev = x;
            if d != last || i == 0 {
                let mut k = (hash(d) >> 54) as usize;
                while unsafe { *codes.get_unchecked(k) != 255 && *keys.get_unchecked(k) != d } {
                    k = (k + 1) & 1023;
                }
                rank = unsafe { *codes.get_unchecked(k) };
                last = d;
            }
            unsafe { *data.get_unchecked_mut(head + i) = rank };
            if rank == 255 {
                data.extend_from_slice(&d.to_le_bytes()[..w]);
            }
        }
        let mut out = vec![67, w as u8, count as u8];
        fastbytes::put(data, &mut out);
        out.extend_from_slice(&s[rows * w..]);
        out
    })
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let h = take(&mut p, 2)?;
    let (w, ct) = (h[0] as usize, h[1] as usize);
    if !(2..=16).contains(&w) || ct > 254 {
        return Err(bad());
    }
    let rows = dst.len() / w;
    let data = fastbytes::get(&mut p, ct * w + rows * (1 + w))?;
    let mut inner = &*data;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let mut dict = [vdupq_n_u8(0); 255];
        for slot in &mut dict[..ct] {
            let a = take(&mut inner, w)?;
            let mut b = [0u8; 16];
            b[..w].copy_from_slice(a);
            *slot = vld1q_u8(b.as_ptr());
        }
        let ids = take(&mut inner, rows)?;
        let mut prev = vdupq_n_u8(0);
        let safe_rows = dst.len().saturating_sub(16) / w;
        let ip = ids.as_ptr();
        let mut dp = dst.as_mut_ptr();
        let mut exc_p = inner.as_ptr();
        let exc_end = exc_p.add(inner.len());
        let ct_u8 = ct as u8;
        for j in 0..rows {
            let id = *ip.add(j);
            let d = if id < ct_u8 {
                *dict.get_unchecked(usize::from(id))
            } else if id == 255 && (exc_end as usize - exc_p as usize) >= w {
                let dv = if (exc_end as usize - exc_p as usize) >= 16 {
                    vld1q_u8(exc_p)
                } else {
                    let mut b = [0u8; 16];
                    std::ptr::copy_nonoverlapping(exc_p, b.as_mut_ptr(), w);
                    vld1q_u8(b.as_ptr())
                };
                exc_p = exc_p.add(w);
                dv
            } else {
                return Err(bad());
            };
            prev = vaddq_u8(prev, d);
            if j < safe_rows {
                vst1q_u8(dp, prev);
            } else {
                let mut b = [0u8; 16];
                vst1q_u8(b.as_mut_ptr(), prev);
                std::ptr::copy_nonoverlapping(b.as_ptr(), dp, w);
            }
            dp = dp.add(w);
        }
        if exc_p != exc_end || p.len() != dst.len() - rows * w {
            return Err(bad());
        }
        dst[rows * w..].copy_from_slice(p);
        return Ok(());
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut dict = [0u128; 255];
        for slot in &mut dict[..ct] {
            let a = take(&mut inner, w)?;
            *slot = load(a, 0, w);
        }
        let ids = take(&mut inner, rows)?;
        let mut prev = 0u128;
        for (j, &id) in ids.iter().enumerate() {
            let d = if usize::from(id) < ct {
                dict[usize::from(id)]
            } else if id == 255 && inner.len() >= w {
                let v = load(inner, 0, w);
                inner = &inner[w..];
                v
            } else {
                return Err(bad());
            };
            prev = add(prev, d);
            let at = j * w;
            let a = prev.to_le_bytes();
            if at + 16 <= dst.len() {
                dst[at..at + 16].copy_from_slice(&a);
            } else {
                dst[at..at + w].copy_from_slice(&a[..w]);
            }
        }
        if !inner.is_empty() || p.len() != dst.len() - rows * w {
            return Err(bad());
        }
        dst[rows * w..].copy_from_slice(p);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_carries_and_exceptions() {
        let mut r = 987654321u32;
        for w in 2..=16 {
            let mut s = vec![];
            let mut v = [0u8; 16];
            for j in 0..1200 {
                for (i, x) in v[..w].iter_mut().enumerate() {
                    r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                    *x = x.wrapping_add(if j % 3 == 0 { (r >> 24) as u8 } else { i as u8 });
                }
                s.extend_from_slice(&v[..w]);
            }
            s.push(99);
            let f = pack(&s, w, 3);
            let mut d = vec![0; s.len()];
            unpack(&f[1..], &mut d).unwrap();
            assert_eq!(d, s);
            assert!(unpack(&f[1..f.len() - 1], &mut d).is_err());
        }
    }
}
