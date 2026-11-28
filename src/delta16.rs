use crate::{Result, bad};

#[inline(always)]
fn pack8<const W: usize>(x: &[u16], shift: usize, out: &mut Vec<u8>) {
    let mut word = 0u64;
    for (i, &v) in x.iter().take(8).enumerate() {
        word |= u64::from((v >> shift) & ((1 << W) - 1)) << (i * W);
    }
    out.extend_from_slice(&word.to_le_bytes()[..W]);
}
#[inline(always)]
fn pack_pair<const W: usize>(x: &[u16; 16], shift: usize, out: &mut Vec<u8>) {
    pack8::<W>(x, shift, out);
    pack8::<W>(&x[8..], shift, out);
}
fn packed(x: &[u16; 16], w: usize, out: &mut Vec<u8>) {
    if w == 0 {
        return;
    }
    if w == 16 {
        for v in x {
            out.extend_from_slice(&v.to_le_bytes());
        }
        return;
    }
    let shift = if w >= 8 {
        out.extend(x.iter().map(|v| *v as u8));
        8
    } else {
        0
    };
    match w - shift {
        0 => {}
        1 => pack_pair::<1>(x, shift, out),
        2 => pack_pair::<2>(x, shift, out),
        3 => pack_pair::<3>(x, shift, out),
        4 => pack_pair::<4>(x, shift, out),
        5 => pack_pair::<5>(x, shift, out),
        6 => pack_pair::<6>(x, shift, out),
        7 => pack_pair::<7>(x, shift, out),
        _ => unreachable!(),
    }
}
pub(super) fn pack(s: &[u8]) -> Vec<u8> {
    let g = s.len() / 32;
    let mut out = Vec::with_capacity(s.len() + 17 + g);
    out.resize(1 + g, 0);
    out[0] = 66;
    let mut last = 0u16;
    for (j, src) in s.chunks_exact(32).enumerate() {
        let mut x = [0u16; 16];
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        let w = unsafe { arm::residuals(src.as_ptr(), &mut x, &mut last) };
        #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
        let w = {
            let mut all = 0u16;
            for (i, p) in src.chunks_exact(2).enumerate() {
                let v = u16::from_le_bytes([p[0], p[1]]);
                let d = v.wrapping_sub(last);
                last = v;
                x[i] = (d << 1) ^ (((d as i16) >> 15) as u16);
                all |= x[i];
            }
            16 - all.leading_zeros() as usize
        };
        out[1 + j] = w as u8;
        packed(&x, w, &mut out);
    }
    out.extend([0; 16]);
    out.extend_from_slice(&s[g * 32..]);
    out
}
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod arm {
    use std::arch::aarch64::*;
    #[inline(always)]
    pub(super) unsafe fn residuals(p: *const u8, out: &mut [u16; 16], last: &mut u16) -> usize {
        unsafe {
            let a = vld1q_u16(p.cast());
            let b = vld1q_u16(p.add(16).cast());
            let u = vsubq_u16(a, vextq_u16::<7>(vdupq_n_u16(*last), a));
            let v = vsubq_u16(b, vextq_u16::<7>(a, b));
            let zig = |x| {
                veorq_u16(
                    vshlq_n_u16::<1>(x),
                    vreinterpretq_u16_s16(vshrq_n_s16::<15>(vreinterpretq_s16_u16(x))),
                )
            };
            let (u, v) = (zig(u), zig(v));
            vst1q_u16(out.as_mut_ptr(), u);
            vst1q_u16(out.as_mut_ptr().add(8), v);
            *last = vgetq_lane_u16::<7>(b);
            16 - vmaxvq_u16(vorrq_u16(u, v)).leading_zeros() as usize
        }
    }
    use crate::bitgroup::bits;
    #[inline(always)]
    unsafe fn restore(z: uint16x8_t, prev: u16) -> uint16x8_t {
        unsafe {
            let zero = vdupq_n_u16(0);
            let mut v = veorq_u16(
                vshrq_n_u16::<1>(z),
                vsubq_u16(zero, vandq_u16(z, vdupq_n_u16(1))),
            );
            v = vaddq_u16(v, vextq_u16::<7>(zero, v));
            v = vaddq_u16(v, vextq_u16::<6>(zero, v));
            v = vaddq_u16(v, vextq_u16::<4>(zero, v));
            vaddq_u16(vdupq_n_u16(prev), v)
        }
    }
    pub(super) unsafe fn group(p: *const u8, w: usize, d: *mut u8, prev: u16) -> u16 {
        unsafe {
            let (a, b) = match w {
                0 => {
                    let v = vdupq_n_u16(prev);
                    vst1q_u16(d.cast(), v);
                    vst1q_u16(d.add(16).cast(), v);
                    return prev;
                }
                8 => (vmovl_u8(vld1_u8(p)), vmovl_u8(vld1_u8(p.add(8)))),
                16 => (vld1q_u16(p.cast()), vld1q_u16(p.add(16).cast())),
                1..=7 => (bits(p, w), bits(p.add(w), w)),
                _ => {
                    let h = w - 8;
                    let a = vmovl_u8(vld1_u8(p));
                    let b = vmovl_u8(vld1_u8(p.add(8)));
                    (
                        vorrq_u16(a, vshlq_n_u16::<8>(bits(p.add(16), h))),
                        vorrq_u16(b, vshlq_n_u16::<8>(bits(p.add(16 + h), h))),
                    )
                }
            };
            let a = restore(a, prev);
            let b = restore(b, vgetq_lane_u16::<7>(a));
            vst1q_u16(d.cast(), a);
            vst1q_u16(d.add(16).cast(), b);
            vgetq_lane_u16::<7>(b)
        }
    }
}
#[cfg(any(test, not(all(target_arch = "aarch64", target_endian = "little"))))]
fn scalar(p: &[u8], w: usize, d: &mut [u8], mut last: u16) -> u16 {
    for (i, v) in d.chunks_exact_mut(2).enumerate() {
        let bits = |p: &[u8], b: usize| {
            let at = (i / 8) * b + (i % 8) * b / 8;
            let n = u16::from_le_bytes([p[at], p[at + 1]]);
            (n >> ((i % 8 * b) & 7)) & ((1 << b) - 1)
        };
        let z = match w {
            0 => 0,
            16 => u16::from_le_bytes([p[i * 2], p[i * 2 + 1]]),
            8 => u16::from(p[i]),
            1..=7 => bits(p, w),
            _ => u16::from(p[i]) | (bits(&p[16..], w - 8) << 8),
        };
        last = last.wrapping_add((z >> 1) ^ 0u16.wrapping_sub(z & 1));
        v.copy_from_slice(&last.to_le_bytes());
    }
    last
}
pub(super) fn unpack(p: &[u8], dst: &mut [u8]) -> Result<()> {
    let (groups, tail) = (dst.len() / 32, dst.len() % 32);
    let (widths, body) = p.split_at_checked(groups).ok_or_else(bad)?;
    let payload = body.len().checked_sub(16 + tail).ok_or_else(bad)?;
    let mut at = 0usize;
    let mut last = 0;
    for (&w, d) in widths.iter().zip(dst.chunks_exact_mut(32)) {
        let w = usize::from(w);
        if w > 16 || 2 * w > payload - at {
            return Err(bad());
        }
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        // The 16-byte pad covers unaligned vector reads at the end of a group.
        unsafe {
            last = arm::group(body.as_ptr().add(at), w, d.as_mut_ptr(), last);
        }
        #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
        {
            last = scalar(&body[at..], w, d, last);
        }
        at += 2 * w;
    }
    if at != payload {
        return Err(bad());
    }
    dst[groups * 32..].copy_from_slice(&body[payload + 16..]);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn widths_wraparound_and_short_tail() {
        let mut last = 60123u16;
        let mut s = vec![];
        let mut rng = 0x12345678u32;
        for w in 0..=16 {
            for _ in 0..16 {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                let z = (rng as u16) & ((1u32 << w) - 1) as u16;
                last = last.wrapping_add((z >> 1) ^ 0u16.wrapping_sub(z & 1));
                s.extend_from_slice(&last.to_le_bytes());
            }
        }
        s.extend([17, 33, 47]);
        let f = pack(&s);
        let mut d = vec![0; s.len()];
        unpack(&f[1..], &mut d).unwrap();
        assert_eq!(d, s);
        let g = s.len() / 32;
        let mut at = 1 + g;
        let mut last = 0;
        for (j, &w) in f[1..1 + g].iter().enumerate() {
            last = scalar(&f[at..], w as usize, &mut d[j * 32..j * 32 + 32], last);
            at += 2 * w as usize;
        }
        assert_eq!(d, s);
        let mut broken = f;
        broken[1] = 17;
        assert!(unpack(&broken[1..], &mut d).is_err());
    }
}
