use crate::{Result, ans, bad, lz};

/// 1-instruction edge-rotation lookup table for 1-bit bi-level / sparse 2D images:
/// for `p in 1..=254`, rotates `cur ^ prev` so the lowest `0<->1` bit transition in `prev`
/// aligns to bit 0 (`v.rotate_right(rot)` on encode, `sym.rotate_left(rot)` on decode).
const EDGE_ROT: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut p = 1usize;
    while p < 255 {
        let x = if (p & 1) == 0 { p as u8 } else { !(p as u8) };
        t[p] = x.trailing_zeros() as u8;
        p += 1;
    }
    t
};

#[inline]
fn put_sparse_stream(v: &[u8], out: &mut Vec<u8>, level: u8, try_ctx: bool) {
    if level <= 12 {
        ans::put_fast_cmd(v, out);
        return;
    }
    if try_ctx && v.len() >= 1024 {
        let mut plain = Vec::new();
        ans::put_tight(v, &mut plain);
        let limit = plain.len().saturating_sub(16);
        if let Some(ctx) = crate::context::candidate_compact(v, None, limit) {
            out.extend_from_slice(&ctx);
        } else {
            out.extend_from_slice(&plain);
        }
    } else {
        ans::put_tight(v, out);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Plan {
    width: usize,
    delta: bool,
    grid: Option<crate::gridfloat::Plan>,
}
impl Plan {
    #[inline]
    pub(crate) fn is_plain_transpose(self) -> bool {
        self.grid.is_none() && !self.delta && self.width > 16
    }
    #[inline]
    pub(crate) fn width(self) -> usize {
        self.width
    }
}

pub(crate) fn detect(s: &[u8]) -> Option<Plan> {
    if s.len() < 192 << 10 {
        return None;
    }
    let mut scores = [0u16; 1025];
    let mut rng = 5637u32;
    let mut printable = 0;
    let mut zeros = 0;
    let points: [usize; 64] = std::array::from_fn(|_| {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let i = 1024 + ((u64::from(rng) * (s.len() - 1024) as u64) >> 32) as usize;
        printable += usize::from((32..127).contains(&s[i]));
        zeros += usize::from(s[i] == 0);
        i
    });
    if printable > 48 {
        return None;
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let c4 = vdupq_n_u8(4);
        let c1 = vdupq_n_u8(1);
        for i in points {
            let x = s[i];
            let vx = vdupq_n_u8(x);
            let vx_hi = vdupq_n_u8(x >> 4);
            let base = s.as_ptr().add(i);
            let sp = scores.as_mut_ptr().add(1);
            // Reverse chunks of 16 bytes: `s[i - k - 16 .. i - k]` maps to `scores[k + 1 .. k + 17]`.
            let mut k = 0usize;
            while k < 1024 {
                let raw = vld1q_u8(base.sub(k + 16));
                let rev = vextq_u8::<8>(vrev64q_u8(raw), vrev64q_u8(raw));
                let eq = vceqq_u8(rev, vx);
                let hi = vceqq_u8(vshrq_n_u8::<4>(rev), vx_hi);
                let add = vbslq_u8(eq, c4, vandq_u8(hi, c1));
                let lo = vmovl_u8(vget_low_u8(add));
                let hi16 = vmovl_high_u8(add);
                vst1q_u16(sp.add(k), vaddq_u16(vld1q_u16(sp.add(k)), lo));
                vst1q_u16(sp.add(k + 8), vaddq_u16(vld1q_u16(sp.add(k + 8)), hi16));
                k += 16;
            }
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    for i in points {
        let x = s[i];
        for (score, &v) in scores[1..].iter_mut().zip(s[i - 1024..i].iter().rev()) {
            *score += if x == v {
                4
            } else {
                u16::from(x >> 4 == v >> 4)
            };
        }
    }
    let mean = scores[1..]
        .iter()
        .map(|&x| u32::from(x))
        .sum::<u32>()
        .div_euclid(1024) as u16;
    let peak = *scores[2..].iter().max()?;
    let gain = peak.saturating_sub(mean);
    if gain < if zeros > 42 { 18 } else { 37 } {
        return None;
    }
    let width = (2..=1024).find(|&d| scores[d] >= mean + gain * 9 / 10)?;
    if width == 2 && zeros < 18 {
        return None;
    }
    if width > 256 && (zeros < 32 || gain < 25) {
        return None;
    }
    let grid = if zeros < 18 {
        crate::gridfloat::detect(s, width)
    } else {
        None
    };
    if zeros < 18 && grid.is_none() {
        return None;
    }
    Some(Plan {
        grid,
        width,
        delta: width == 2,
    })
}

fn transpose(src: &[u8], dst: &mut [u8], rows: usize, cols: usize) {
    debug_assert_eq!(src.len(), rows * cols);
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        let full = cols & !7;
        let full_r = rows & !7;
        // Pre-zero linearly (~25 GB/s NEON memset) so all-zero 16x8 tiles execute ZERO strided stores!
        if full_r != 0 && full != 0 {
            dst.fill(0);
        }
        // 64x64 L1d-resident blocking (8 KiB src+dst tile) with 16x8 all-zero fast skip.
        for r0 in (0..full_r).step_by(64) {
            let r_end = (r0 + 64).min(full_r);
            for c0 in (0..full).step_by(64) {
                let c_end = (c0 + 64).min(full);
                let mut c = c0;
                while c + 16 <= c_end {
                    for r in (r0..r_end).step_by(8) {
                        unsafe {
                            let p = src.as_ptr().add(r * cols + c);
                            let q0 = vld1q_u8(p);
                            let q1 = vld1q_u8(p.add(cols));
                            let q2 = vld1q_u8(p.add(2 * cols));
                            let q3 = vld1q_u8(p.add(3 * cols));
                            let q4 = vld1q_u8(p.add(4 * cols));
                            let q5 = vld1q_u8(p.add(5 * cols));
                            let q6 = vld1q_u8(p.add(6 * cols));
                            let q7 = vld1q_u8(p.add(7 * cols));
                            let or_all = vorrq_u8(
                                vorrq_u8(vorrq_u8(q0, q1), vorrq_u8(q2, q3)),
                                vorrq_u8(vorrq_u8(q4, q5), vorrq_u8(q6, q7)),
                            );
                            if vmaxvq_u32(vreinterpretq_u32_u8(or_all)) == 0 {
                                continue;
                            }
                            let d0 = dst.as_mut_ptr().add(c * rows + r);
                            let qs = [q0, q1, q2, q3, q4, q5, q6, q7];
                            for half in 0..2 {
                                let x: [uint8x8_t; 8] = if half == 0 {
                                    std::array::from_fn(|i| vget_low_u8(qs[i]))
                                } else {
                                    std::array::from_fn(|i| vget_high_u8(qs[i]))
                                };
                                let d = d0.add(half * 8 * rows);
                                let a: [uint16x4_t; 8] = std::array::from_fn(|i| {
                                    vreinterpret_u16_u8(if i & 1 == 0 {
                                        vtrn1_u8(x[i], x[i + 1])
                                    } else {
                                        vtrn2_u8(x[i - 1], x[i])
                                    })
                                });
                                let b: [uint32x2_t; 8] = std::array::from_fn(|i| {
                                    vreinterpret_u32_u16(if i & 2 == 0 {
                                        vtrn1_u16(a[i], a[i + 2])
                                    } else {
                                        vtrn2_u16(a[i - 2], a[i])
                                    })
                                });
                                for i in 0..4 {
                                    vst1_u8(
                                        d.add(i * rows),
                                        vreinterpret_u8_u32(vtrn1_u32(b[i], b[i + 4])),
                                    );
                                    vst1_u8(
                                        d.add((i + 4) * rows),
                                        vreinterpret_u8_u32(vtrn2_u32(b[i], b[i + 4])),
                                    );
                                }
                            }
                        }
                    }
                    c += 16;
                }
                while c < c_end {
                    for r in (r0..r_end).step_by(8) {
                        unsafe {
                            let p = src.as_ptr().add(r * cols + c);
                            let x: [uint8x8_t; 8] = std::array::from_fn(|i| vld1_u8(p.add(i * cols)));
                            let o0 = vorr_u8(vorr_u8(x[0], x[1]), vorr_u8(x[2], x[3]));
                            let o1 = vorr_u8(vorr_u8(x[4], x[5]), vorr_u8(x[6], x[7]));
                            if vget_lane_u64::<0>(vreinterpret_u64_u8(vorr_u8(o0, o1))) == 0 {
                                continue;
                            }
                            let d = dst.as_mut_ptr().add(c * rows + r);
                            let a: [uint16x4_t; 8] = std::array::from_fn(|i| {
                                vreinterpret_u16_u8(if i & 1 == 0 {
                                    vtrn1_u8(x[i], x[i + 1])
                                } else {
                                    vtrn2_u8(x[i - 1], x[i])
                                })
                            });
                            let b: [uint32x2_t; 8] = std::array::from_fn(|i| {
                                vreinterpret_u32_u16(if i & 2 == 0 {
                                    vtrn1_u16(a[i], a[i + 2])
                                } else {
                                    vtrn2_u16(a[i - 2], a[i])
                                })
                            });
                            for i in 0..4 {
                                vst1_u8(
                                    d.add(i * rows),
                                    vreinterpret_u8_u32(vtrn1_u32(b[i], b[i + 4])),
                                );
                                vst1_u8(
                                    d.add((i + 4) * rows),
                                    vreinterpret_u8_u32(vtrn2_u32(b[i], b[i + 4])),
                                );
                            }
                        }
                    }
                    c += 8;
                }
            }
        }
        for r in (0..(rows & !7)).step_by(8) {
            for c in full..cols {
                for k in 0..8 {
                    dst[c * rows + r + k] = src[(r + k) * cols + c];
                }
            }
        }
        for r in (rows & !7)..rows {
            for c in 0..cols {
                dst[c * rows + r] = src[r * cols + c];
            }
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    for r in 0..rows {
        for c in 0..cols {
            dst[c * rows + r] = src[r * cols + c];
        }
    }
}

pub(crate) fn pack(s: &[u8], start: usize, p: Plan, level: u8) -> Vec<u8> {
    if let Some(grid) = p.grid
        && let Some(v) = crate::gridfloat::pack(s, start, grid, level)
    {
        return v;
    }
    if p.delta {
        let coded = crate::delta16::pack(s);
        if coded.len() <= s.len() {
            return coded;
        }
    }
    let w = p.width;
    if !p.delta && w <= 16 && s.len() >= w {
        let v = crate::rowdiff::pack(s, w, level);
        if v.len() <= s.len() {
            return v;
        }
    }
    let n = s.len() / w;
    static PER_TMP: crate::Pool<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> = crate::Pool::new();
    PER_TMP.with(
        || (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        |(tmp, trans, mask, nz)| {
        tmp.clear();
        tmp.reserve(s.len());
        unsafe { tmp.set_len(s.len()) };

        // Fused Sparse-Column Row-XOR (Mode 65, flag = 2 raw / 3 row-xor):
        // Separates `mask` (85% zeros -> ultra-fast fastbytes/L3!) from `nz` (0% zeros -> Mode 10 Huffman!)
        // so neither histogram pollutes the other, and decodes directly into `dst` with ZERO transpose!
        if !p.delta && w > 16 && n >= 16 && s.len() >= 16 << 10 {
            let body_len = n * w;
            tmp[..w].copy_from_slice(&s[..w]);
            #[cfg(target_arch = "aarch64")]
            unsafe {
                use std::arch::aarch64::*;
                let sp = s.as_ptr();
                let dp = tmp.as_mut_ptr();
                let mut i = w;
                while i + 16 <= body_len {
                    vst1q_u8(dp.add(i), veorq_u8(vld1q_u8(sp.add(i)), vld1q_u8(sp.add(i - w))));
                    i += 16;
                }
                while i < body_len {
                    *dp.add(i) = *sp.add(i) ^ *sp.add(i - w);
                    i += 1;
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            for i in w..body_len {
                tmp[i] = s[i] ^ s[i - w];
            }
            let samp = body_len.min(8192);
            let samp_step = (body_len / samp).max(1);
            let mut s_xor = 0usize;
            let mut s_raw = 0usize;
            let mut idx = 0usize;
            while idx < body_len {
                s_xor += usize::from(unsafe { *tmp.get_unchecked(idx) } != 0);
                s_raw += usize::from(unsafe { *s.get_unchecked(idx) } != 0);
                idx += samp_step;
            }
            let samples = body_len.div_ceil(samp_step);
            if s_xor.min(s_raw) * 4 < samples {
                let use_xor = s_xor <= s_raw;
                if use_xor {
                    // Mode 65, flag = 4: Branchless Row-Major 2D Edge-Rotated Sparse Row-XOR!
                    // Raw `row_bits` + only 2 entropy streams (`rm_xor`, `nz` rotated by `EDGE_ROT[prev]`)
                    // with ZERO transpose, ZERO LZ, ZERO per-byte branches, and pooled zero-malloc decode!
                    let row_bits_len = n.div_ceil(8);
                    let mask_stride = w.div_ceil(8);
                    static PER_ROW4: crate::Pool<(Vec<u8>, Vec<u8>, Vec<u8>)> = crate::Pool::new();
                    if let Some(out4) = PER_ROW4.with(
                        || (Vec::new(), Vec::new(), Vec::new()),
                        |(row_bits, rmask, nz_s)| {
                            row_bits.clear();
                            row_bits.resize(row_bits_len, 0);
                            rmask.clear();
                            rmask.reserve(n * mask_stride + 16);
                            nz_s.clear();
                            nz_s.reserve(body_len / 4 + 64);
                            let sp = s.as_ptr();
                            let xp = tmp.as_ptr();
                            let mut rm_p = rmask.as_mut_ptr();
                            let mut nz_p = nz_s.as_mut_ptr();
                            let nz_end = unsafe { nz_p.add(body_len / 4) };
                            let mut act_rows = 0usize;
                            for r in 0..n {
                                let row_off = r * w;
                                let mut any = false;
                                #[cfg(target_arch = "aarch64")]
                                unsafe {
                                    use std::arch::aarch64::*;
                                    let rp = xp.add(row_off);
                                    let mut k = 0usize;
                                    let mut acc = vdupq_n_u8(0);
                                    while k + 16 <= w {
                                        acc = vorrq_u8(acc, vld1q_u8(rp.add(k)));
                                        k += 16;
                                    }
                                    if vmaxvq_u32(vreinterpretq_u32_u8(acc)) != 0 {
                                        any = true;
                                    } else {
                                        while k < w {
                                            if *rp.add(k) != 0 {
                                                any = true;
                                                break;
                                            }
                                            k += 1;
                                        }
                                    }
                                }
                                #[cfg(not(target_arch = "aarch64"))]
                                {
                                    any = tmp[row_off..row_off + w].iter().any(|&b| b != 0);
                                }
                                if !any {
                                    continue;
                                }
                                row_bits[r >> 3] |= 1u8 << (r & 7);
                                act_rows += 1;
                                let prev_off = row_off.wrapping_sub(w);
                                let mut g = 0usize;
                                #[cfg(target_arch = "aarch64")]
                                unsafe {
                                    use std::arch::aarch64::*;
                                    const POW2: [u8; 16] = [
                                        1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128,
                                    ];
                                    let vpow = vld1q_u8(POW2.as_ptr());
                                    let xrow = xp.add(row_off);
                                    let prow = sp.add(prev_off);
                                    while g + 16 <= w {
                                        let vx = vld1q_u8(xrow.add(g));
                                        let nz = vtstq_u8(vx, vx);
                                        let bits = vandq_u8(nz, vpow);
                                        let s1 = vpaddq_u8(bits, bits);
                                        let s2 = vpaddq_u8(s1, s1);
                                        let s3 = vpaddq_u8(s2, s2);
                                        let mb16 = vgetq_lane_u16::<0>(vreinterpretq_u16_u8(s3));
                                        rm_p.cast::<u16>().write_unaligned(mb16.to_le());
                                        rm_p = rm_p.add(2);
                                        let mut m = mb16 as u32;
                                        if m != 0 {
                                            if nz_p.add(16) > nz_end {
                                                return None;
                                            }
                                            if r == 0 {
                                                while m != 0 {
                                                    let k = m.trailing_zeros() as usize;
                                                    m &= m - 1;
                                                    *nz_p = *xrow.add(g + k);
                                                    nz_p = nz_p.add(1);
                                                }
                                            } else {
                                                while m != 0 {
                                                    let k = m.trailing_zeros() as usize;
                                                    m &= m - 1;
                                                    let v = *xrow.add(g + k);
                                                    let pv = *prow.add(g + k);
                                                    let rot = *EDGE_ROT.get_unchecked(pv as usize);
                                                    *nz_p = v.rotate_right(u32::from(rot));
                                                    nz_p = nz_p.add(1);
                                                }
                                            }
                                        }
                                        g += 16;
                                    }
                                }
                                while g < w {
                                    let rem = (w - g).min(8);
                                    if rem == 8
                                        && unsafe {
                                            xp.add(row_off + g).cast::<u64>().read_unaligned()
                                        } == 0
                                    {
                                        unsafe {
                                            *rm_p = 0;
                                            rm_p = rm_p.add(1);
                                        }
                                        g += 8;
                                        continue;
                                    }
                                    if unsafe { nz_p.add(rem) } > nz_end {
                                        return None;
                                    }
                                    let mut mb = 0u8;
                                    if r == 0 {
                                        for k in 0..rem {
                                            let v = unsafe { *xp.add(row_off + g + k) };
                                            if v != 0 {
                                                mb |= 1u8 << k;
                                                unsafe {
                                                    *nz_p = v;
                                                    nz_p = nz_p.add(1);
                                                }
                                            }
                                        }
                                    } else {
                                        for k in 0..rem {
                                            let v = unsafe { *xp.add(row_off + g + k) };
                                            if v != 0 {
                                                mb |= 1u8 << k;
                                                let pv = unsafe { *sp.add(prev_off + g + k) };
                                                let rot = unsafe {
                                                    *EDGE_ROT.get_unchecked(pv as usize)
                                                };
                                                unsafe {
                                                    *nz_p = v.rotate_right(u32::from(rot));
                                                    nz_p = nz_p.add(1);
                                                }
                                            }
                                        }
                                    }
                                    unsafe {
                                        *rm_p = mb;
                                        rm_p = rm_p.add(1);
                                    }
                                    g += 8;
                                }
                            }
                            let rm_len = (rm_p as usize) - (rmask.as_ptr() as usize);
                            let nz_len = (nz_p as usize) - (nz_s.as_ptr() as usize);
                            unsafe {
                                rmask.set_len(rm_len);
                                nz_s.set_len(nz_len);
                            }
                            if nz_len * 4 >= body_len {
                                return None;
                            }
                            if act_rows > 1 {
                                for r in (1..act_rows).rev() {
                                    let base = r * mask_stride;
                                    let prev = base - mask_stride;
                                    #[cfg(target_arch = "aarch64")]
                                    unsafe {
                                        use std::arch::aarch64::*;
                                        let mp = rmask.as_mut_ptr();
                                        let mut k = 0usize;
                                        while k + 16 <= mask_stride {
                                            vst1q_u8(
                                                mp.add(base + k),
                                                veorq_u8(
                                                    vld1q_u8(mp.add(base + k)),
                                                    vld1q_u8(mp.add(prev + k)),
                                                ),
                                            );
                                            k += 16;
                                        }
                                        while k < mask_stride {
                                            *mp.add(base + k) ^= *mp.add(prev + k);
                                            k += 1;
                                        }
                                    }
                                    #[cfg(not(target_arch = "aarch64"))]
                                    for k in 0..mask_stride {
                                        rmask[base + k] ^= rmask[prev + k];
                                    }
                                }
                            }
                            let tail = &s[body_len..];
                            let mut out = Vec::with_capacity(
                                16 + row_bits_len + rm_len / 2 + nz_s.len() + tail.len(),
                            );
                            out.push(65);
                            out.push(4);
                            out.extend_from_slice(&(w as u16).to_le_bytes());
                            out.extend_from_slice(&(act_rows as u32).to_le_bytes());
                            out.extend_from_slice(row_bits);
                            put_sparse_stream(rmask, &mut out, level, true);
                            put_sparse_stream(nz_s, &mut out, level, true);
                            out.extend_from_slice(tail);
                            (out.len() <= s.len()).then_some(out)
                        },
                    ) {
                        return out4;
                    }
                }
                let src_body = if use_xor { &tmp[..body_len] } else { &s[..body_len] };
                let mask_len = body_len.div_ceil(8);
                trans.clear();
                trans.reserve(body_len);
                unsafe { trans.set_len(body_len) };
                transpose(src_body, trans, n, w);

                mask.clear();
                mask.resize(mask_len, 0);
                nz.clear();
                nz.reserve(body_len / 4);
                let tp = trans.as_ptr();
                let mp = mask.as_mut_ptr();
                let mut pos = 0usize;
                while pos + 8 <= body_len {
                    let v = unsafe { tp.add(pos).cast::<u64>().read_unaligned() };
                    if v != 0 {
                        let mut mb = 0u8;
                        for b in 0..8 {
                            let c = unsafe { *tp.add(pos + b) };
                            if c != 0 {
                                mb |= 1u8 << b;
                                nz.push(c);
                            }
                        }
                        unsafe { *mp.add(pos >> 3) = mb };
                    }
                    pos += 8;
                }
                if pos < body_len {
                    let mut mb = 0u8;
                    for b in 0..(body_len - pos) {
                        let c = unsafe { *tp.add(pos + b) };
                        if c != 0 {
                            mb |= 1u8 << b;
                            nz.push(c);
                        }
                    }
                    unsafe { *mp.add(pos >> 3) = mb };
                }
                if nz.len() * 4 < body_len {
                    let wrap = |c: Vec<u8>, orig: &[u8]| -> Vec<u8> {
                        if c.len() > orig.len() {
                            let mut r = Vec::with_capacity(1 + orig.len());
                            r.push(0);
                            r.extend_from_slice(orig);
                            r
                        } else {
                            c
                        }
                    };
                    let mask_wire = if mask.len() < 32 {
                        let mut r = Vec::with_capacity(1 + mask.len());
                        r.push(0);
                        r.extend_from_slice(mask);
                        r
                    } else {
                        wrap(crate::fastbytes::block(mask, if level <= 1 { 1 } else { 2 }), mask)
                    };
                    let nz_wire = if nz.len() < 32 {
                        let mut r = Vec::with_capacity(1 + nz.len());
                        r.push(0);
                        r.extend_from_slice(nz);
                        r
                    } else if level <= 3 {
                        wrap(lz::lite::encode_l1(nz), nz)
                    } else if level <= 12 {
                        wrap(lz::lite::encode_l3_fast::<13, 13, 21>(nz), nz)
                    } else {
                        wrap(lz::optimal(nz, level.min(18)), nz)
                    };
                    let tail = &s[body_len..];
                    let total = 4 + 8 + mask_wire.len() + nz_wire.len() + tail.len();
                    if total <= s.len() {
                        let mut out = Vec::with_capacity(total);
                        out.push(65);
                        out.push(if use_xor { 3 } else { 2 });
                        out.extend_from_slice(&(w as u16).to_le_bytes());
                        out.extend_from_slice(&(nz.len() as u32).to_le_bytes());
                        out.extend_from_slice(&(mask_wire.len() as u32).to_le_bytes());
                        out.extend_from_slice(&mask_wire);
                        out.extend_from_slice(&nz_wire);
                        out.extend_from_slice(tail);
                        return out;
                    }
                }
            }
        }

        transpose(&s[..n * w], &mut tmp[..n * w], n, w);
        tmp[n * w..].copy_from_slice(&s[n * w..]);
        let mode_flag = if p.delta {
            for lane in tmp[..n * w].chunks_exact_mut(n.max(1)) {
                for i in (1..lane.len()).rev() {
                    lane[i] = lane[i].wrapping_sub(lane[i - 1]);
                }
            }
            1u8
        } else {
            0u8
        };

        let inner = if level <= 10 {
            let mut chosen: Option<Vec<u8>> = None;
            if !p.delta && tmp.len() >= 32 << 10 {
                let fb = crate::fastbytes::block(tmp, if level <= 1 { 1 } else { 2 });
                let ok = if level <= 3 {
                    fb.len() * 19 < s.len() * 2
                } else {
                    fb.len() * 21 < s.len() * 2
                };
                if ok {
                    chosen = Some(fb);
                }
            }
            chosen.unwrap_or_else(|| {
                if level <= 9 {
                    lz::lite::encode_l1(tmp)
                } else {
                    lz::lite::encode_l3_fast::<13, 13, 21>(tmp)
                }
            })
        } else if level <= 11 {
            lz::lite::encode_l3_fast::<13, 13, 21>(tmp)
        } else if level <= 15 {
            lz::bucket_lazy_fast(tmp, 12)
        } else {
            lz::optimal_fast(tmp, 14)
        };
        let mut out = Vec::with_capacity(inner.len() + 4);
        out.push(65);
        out.push(mode_flag);
        out.extend_from_slice(&(w as u16).to_le_bytes());
        out.extend_from_slice(&inner);
        if out.len() <= s.len() {
            out
        } else {
            let mut out = Vec::with_capacity(s.len() + 1);
            out.push(0);
            out.extend_from_slice(s);
            out
        }
    })
}
pub(crate) fn unpack(p: &[u8], out: &mut [u8]) -> Result<()> {
    let (&delta, mut p) = p.split_first().ok_or_else(bad)?;
    let (w, rest) = p.split_at_checked(2).ok_or_else(bad)?;
    p = rest;
    let w = u16::from_le_bytes(w.try_into().unwrap()) as usize;
    if !(2..=1024).contains(&w) || delta > 4 {
        return Err(bad());
    }
    let n = out.len() / w;
    if delta == 4 {
        let body_len = n * w;
        let tail_len = out.len() - body_len;
        let row_bits_len = n.div_ceil(8);
        let mask_stride = w.div_ceil(8);
        let act_rows = crate::u32in(&mut p)?;
        if act_rows > n {
            return Err(bad());
        }
        let rm_len = act_rows.checked_mul(mask_stride).ok_or_else(bad)?;
        let row_bits = crate::take(&mut p, row_bits_len)?;
        static PER_RM4: crate::Pool<(Vec<u8>, Vec<u8>)> = crate::Pool::new();
        return PER_RM4.with(|| (Vec::new(), Vec::new()), |(rm_buf, nz_buf)| {
            let rm_dec = ans::get_into(&mut p, rm_len, rm_buf)?;
            if rm_dec.len() != rm_len {
                return Err(bad());
            }
            let rm_owned = match rm_dec {
                ans::DecBuf::Borrowed(sl) => {
                    rm_buf.clear();
                    rm_buf.extend_from_slice(sl);
                    rm_buf.as_mut_slice()
                }
                ans::DecBuf::Scratch(_) => rm_buf.as_mut_slice(),
            };
            let nz_dec = ans::get_into(&mut p, body_len, nz_buf)?;
            if p.len() != tail_len {
                return Err(bad());
            }
            if act_rows > 1 {
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    use std::arch::aarch64::*;
                    let mp = rm_owned.as_mut_ptr();
                    for r in 1..act_rows {
                        let mut prev = mp.add((r - 1) * mask_stride);
                        let mut cur = mp.add(r * mask_stride);
                        let mut rem = mask_stride;
                        while rem >= 16 {
                            vst1q_u8(cur, veorq_u8(vld1q_u8(cur), vld1q_u8(prev)));
                            cur = cur.add(16);
                            prev = prev.add(16);
                            rem -= 16;
                        }
                        while rem > 0 {
                            *cur ^= *prev;
                            cur = cur.add(1);
                            prev = prev.add(1);
                            rem -= 1;
                        }
                    }
                }
                #[cfg(not(target_arch = "aarch64"))]
                for i in mask_stride..rm_len {
                    rm_owned[i] ^= rm_owned[i - mask_stride];
                }
            }
            let dst_ptr = out.as_mut_ptr();
            let rb_ptr = row_bits.as_ptr();
            let rm_ptr = rm_owned.as_ptr();
            let nz_ptr = nz_dec.as_ptr();
            let nz_len = nz_dec.len();
            let mut ni = 0usize;
            let mut act_idx = 0usize;
            for r in 0..n {
                let row_ptr = unsafe { dst_ptr.add(r * w) };
                if r == 0 {
                    unsafe { std::ptr::write_bytes(row_ptr, 0, w) };
                } else {
                    unsafe { std::ptr::copy_nonoverlapping(row_ptr.sub(w), row_ptr, w) };
                }
                let active = unsafe { (*rb_ptr.add(r >> 3) >> (r & 7)) & 1 } != 0;
                if !active {
                    continue;
                }
                if act_idx >= act_rows {
                    return Err(bad());
                }
                let rmp = unsafe { rm_ptr.add(act_idx * mask_stride) };
                act_idx += 1;
                let mut g = 0usize;
                while g + 8 <= mask_stride {
                    let mut m64 = unsafe { rmp.add(g).cast::<u64>().read_unaligned() }.to_le();
                    if m64 != 0 {
                        let cnt = m64.count_ones() as usize;
                        if ni + cnt > nz_len {
                            return Err(bad());
                        }
                        let base_col = g * 8;
                        while m64 != 0 {
                            let bit = m64.trailing_zeros() as usize;
                            m64 &= m64 - 1;
                            let col = base_col + bit;
                            if col >= w {
                                return Err(bad());
                            }
                            // 100% branchless edge-rotation inverse (`EDGE_ROT[0] == EDGE_ROT[255] == 0`)!
                            unsafe {
                                let pv = *row_ptr.add(col);
                                let sym = *nz_ptr.add(ni);
                                ni += 1;
                                let rot = *EDGE_ROT.get_unchecked(pv as usize);
                                *row_ptr.add(col) = pv ^ sym.rotate_left(u32::from(rot));
                            }
                        }
                    }
                    g += 8;
                }
                while g < mask_stride {
                    let mut mb = unsafe { *rmp.add(g) };
                    if mb != 0 {
                        let cnt = mb.count_ones() as usize;
                        if ni + cnt > nz_len {
                            return Err(bad());
                        }
                        let base_col = g * 8;
                        while mb != 0 {
                            let bit = mb.trailing_zeros() as usize;
                            mb &= mb - 1;
                            let col = base_col + bit;
                            if col >= w {
                                return Err(bad());
                            }
                            unsafe {
                                let pv = *row_ptr.add(col);
                                let sym = *nz_ptr.add(ni);
                                ni += 1;
                                let rot = *EDGE_ROT.get_unchecked(pv as usize);
                                *row_ptr.add(col) = pv ^ sym.rotate_left(u32::from(rot));
                            }
                        }
                    }
                    g += 1;
                }
            }
            if act_idx != act_rows || ni != nz_len {
                return Err(bad());
            }
            out[body_len..].copy_from_slice(p);
            Ok(())
        });
    }
    if delta >= 2 {
        let body_len = n * w;
        let tail_len = out.len() - body_len;
        let mask_len = body_len.div_ceil(8);
        let nz_len = crate::u32in(&mut p)?;
        let mask_wlen = crate::u32in(&mut p)?;
        if nz_len > body_len || mask_wlen == 0 || p.len() < mask_wlen + tail_len {
            return Err(bad());
        }
        let mask_wire = crate::take(&mut p, mask_wlen)?;
        let nz_wire_len = p.len() - tail_len;
        let nz_wire = crate::take(&mut p, nz_wire_len)?;
        let tail = p;
        if mask_wire.first() == Some(&65) || nz_wire.first() == Some(&65) {
            return Err(bad());
        }
        static PER_SPARSE: crate::Pool<(Vec<u8>, Vec<u8>)> = crate::Pool::new();
        return PER_SPARSE.with(|| (Vec::new(), Vec::new()), |(mask, nz)| {
            mask.clear();
            mask.reserve(mask_len + 8);
            unsafe { mask.set_len(mask_len) };
            crate::decode(mask_wire, mask)?;
            nz.clear();
            nz.reserve(nz_len);
            unsafe { nz.set_len(nz_len) };
            crate::decode(nz_wire, nz)?;

            // Zero output linearly (~25 GB/s NEON memset), then scatter ONLY non-zero bytes!
            out[..body_len].fill(0);
            let dst_ptr = out.as_mut_ptr();
            let mp = mask.as_ptr();
            let nz_ptr = nz.as_ptr();
            let mut nz_i = 0usize;
            let mut c = 0usize;
            let mut col_start = 0usize;
            let mut col_end = n;
            let mut wi = 0usize;
            let full_words = body_len / 64;
            while wi < full_words {
                let mut m64 = unsafe { mp.add(wi * 8).cast::<u64>().read_unaligned() }.to_le();
                if m64 != 0 {
                    let base_pos = wi * 64;
                    let cnt = m64.count_ones() as usize;
                    if nz_i + cnt > nz_len {
                        return Err(bad());
                    }
                    while m64 != 0 {
                        let bit = m64.trailing_zeros() as usize;
                        m64 &= m64 - 1;
                        let pos = base_pos + bit;
                        while pos >= col_end {
                            c += 1;
                            col_start = col_end;
                            col_end += n;
                        }
                        unsafe {
                            *dst_ptr.add((pos - col_start) * w + c) = *nz_ptr.add(nz_i);
                        }
                        nz_i += 1;
                    }
                }
                wi += 1;
            }
            for bi in (full_words * 8)..mask_len {
                let mut mb = unsafe { *mp.add(bi) };
                if mb != 0 {
                    let base_pos = bi * 8;
                    while mb != 0 {
                        let bit = mb.trailing_zeros() as usize;
                        mb &= mb - 1;
                        let pos = base_pos + bit;
                        if pos >= body_len || nz_i >= nz_len {
                            return Err(bad());
                        }
                        while pos >= col_end {
                            c += 1;
                            col_start = col_end;
                            col_end += n;
                        }
                        unsafe {
                            *dst_ptr.add((pos - col_start) * w + c) = *nz_ptr.add(nz_i);
                        }
                        nz_i += 1;
                    }
                }
            }
            if nz_i != nz_len {
                return Err(bad());
            }
            // Sequential NEON Row-XOR inverse when flag == 3 (zero loop-carried stall within a row!).
            if delta == 3 && n > 1 {
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    use std::arch::aarch64::*;
                    for r in 1..n {
                        let mut prev = dst_ptr.add((r - 1) * w);
                        let mut cur = dst_ptr.add(r * w);
                        let mut rem = w;
                        while rem >= 16 {
                            vst1q_u8(cur, veorq_u8(vld1q_u8(cur), vld1q_u8(prev)));
                            cur = cur.add(16);
                            prev = prev.add(16);
                            rem -= 16;
                        }
                        while rem > 0 {
                            *cur ^= *prev;
                            cur = cur.add(1);
                            prev = prev.add(1);
                            rem -= 1;
                        }
                    }
                }
                #[cfg(not(target_arch = "aarch64"))]
                for i in w..body_len {
                    out[i] ^= out[i - w];
                }
            }
            out[body_len..].copy_from_slice(tail);
            Ok(())
        });
    }
    if !matches!(p.first(), Some(1 | 13 | 16 | 17 | 41 | 44 | 74)) {
        return Err(bad());
    }
    static PER_DEC: crate::Pool<Vec<u8>> = crate::Pool::new();
    PER_DEC.with(Vec::new, |tmp| {
        tmp.clear();
        tmp.reserve(out.len());
        unsafe { tmp.set_len(out.len()) };
        crate::decode(p, tmp)?;
        if delta != 0 {
            for lane in tmp[..n * w].chunks_exact_mut(n.max(1)) {
                let mut x = 0u8;
                for v in lane {
                    x = x.wrapping_add(*v);
                    *v = x;
                }
            }
        }
        transpose(&tmp[..n * w], &mut out[..n * w], w, n);
        out[n * w..].copy_from_slice(&tmp[n * w..]);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiles_and_tails_match_row_major_indices() {
        for rows in [1, 7, 8, 9, 31, 66] {
            for cols in [2, 7, 8, 13, 28, 65, 216] {
                let input: Vec<_> = (0..rows * cols)
                    .map(|i| ((i * 119) ^ (i / 7)) as u8)
                    .collect();
                let mut tmp = vec![0; input.len()];
                transpose(&input, &mut tmp, rows, cols);
                for r in 0..rows {
                    for c in 0..cols {
                        assert_eq!(input[r * cols + c], tmp[c * rows + r]);
                    }
                }
                let mut back = vec![0; input.len()];
                transpose(&tmp, &mut back, cols, rows);
                assert_eq!(input, back);
            }
        }
        // Exercise sparse linear zero-skip transpose path (>= 32 rows, >= 64 cols, > 85% zeros).
        for (rows, cols) in [(33, 65), (64, 131), (216, 137)] {
            let mut input = vec![0u8; rows * cols];
            for k in (0..input.len()).step_by(29) {
                input[k] = ((k * 37) % 251 + 1) as u8;
            }
            let mut tmp = vec![0xa5u8; input.len()];
            transpose(&input, &mut tmp, rows, cols);
            for r in 0..rows {
                for c in 0..cols {
                    assert_eq!(input[r * cols + c], tmp[c * rows + r]);
                }
            }
            let mut back = vec![0x5au8; input.len()];
            transpose(&tmp, &mut back, cols, rows);
            assert_eq!(input, back);
        }
        // Exercise row-major edge-rotated sparse row-XOR Mode 65 flag 4 (both aligned & unaligned width) + corrupt rejection.
        for &(rows, w) in &[(200usize, 216usize), (180, 213)] {
            let mut fax = vec![0u8; rows * w + 17];
            for r in 20..160 {
                fax[r * w + 30] = 0x3c ^ ((r & 1) as u8);
                fax[r * w + 31] = 0xff;
                if r % 5 == 0 {
                    fax[r * w + 100 + (r % 50)] = (r as u8) | 1;
                }
            }
            fax[rows * w + 5] = 0xab;
            let plan = Plan {
                width: w,
                delta: false,
                grid: None,
            };
            for lv in [1u8, 3, 10, 22] {
                let wire = pack(&fax, 0, plan, lv);
                assert_eq!(wire[0], 65);
                assert_eq!(wire[1], 4);
                let mut out = vec![0xa5; fax.len()];
                crate::decode(&wire, &mut out).unwrap();
                assert_eq!(out, fax);
                assert!(crate::decode(&wire[..wire.len() - 1], &mut out).is_err());
            }
        }
        // All-zero sparse matrix edge case.
        let zeros = vec![0u8; 100 * 216 + 3];
        let zplan = Plan {
            width: 216,
            delta: false,
            grid: None,
        };
        let zwire = pack(&zeros, 0, zplan, 1);
        let mut zout = vec![0x5a; zeros.len()];
        crate::decode(&zwire, &mut zout).unwrap();
        assert_eq!(zout, zeros);
    }
}
