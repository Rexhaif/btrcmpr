mod columns;
use crate::{Result, bad, take, u32in};

#[derive(Clone, Copy, Default)]
struct Field {
    at: usize,
    step: f64,
}
#[derive(Clone, Copy)]
pub(crate) struct Plan {
    width: usize,
    origin: usize,
    fields: [Field; 4],
    count: usize,
}

fn fit(mut v: Vec<f64>) -> Option<f64> {
    if v.len() < 32 || v.iter().any(|x| !x.is_finite() || x.abs() > 1e30) {
        return None;
    }
    v.sort_unstable_by(|a, b| a.total_cmp(b));
    let peak = v[0].abs().max(v[v.len() - 1].abs());
    if peak < 1e-25 {
        return None;
    }
    let d: Vec<_> = v
        .windows(2)
        .map(|a| a[1] - a[0])
        .filter(|&x| x > peak * 1e-11)
        .collect();
    if d.len() < v.len() / 4 {
        return None;
    }
    let small = d.iter().copied().reduce(f64::min)?;
    for divisor in 1..=128 {
        let mut step = small / (divisor as f64);
        if peak / step > 2.0e9 {
            break;
        }
        let mut ok = 0;
        let (mut xy, mut xx) = (0., 0.);
        for &x in &d {
            let n = (x / step).round();
            if (x / step - n).abs() < 0.025 {
                ok += 1;
                xy += x * n;
                xx += n * n;
            }
        }
        if ok * 40 < d.len() * 39 || xx == 0. {
            continue;
        }
        step = xy / xx;
        let (mut xy, mut xx, mut good) = (0., 0., 0);
        for &x in &v {
            let k = (x / step).round();
            if (x / step - k).abs() < 0.10 {
                good += 1;
                xy += x * k;
                xx += k * k;
            }
        }
        if good * 40 < v.len() * 39 || xx == 0. {
            continue;
        }
        step = xy / xx;
        if v.iter()
            .filter(|&&x| (x / step - (x / step).round()).abs() < 1e-4)
            .count()
            * 40
            >= v.len() * 39
        {
            let mut ratios: Vec<_> = v
                .iter()
                .filter_map(|&x| {
                    let q = (x / step).round();
                    (q != 0. && (x / step - q).abs() < 1e-4).then_some(x / q)
                })
                .collect();
            let mid = ratios.len() / 2;
            if mid == 0 {
                return None;
            }
            ratios.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
            return Some(ratios[mid]);
        }
    }
    None
}
pub(crate) fn detect(s: &[u8], period: usize) -> Option<Plan> {
    if !(8..=128).contains(&period) {
        return None;
    }
    let mut best: Option<Plan> = None;
    for w in 8..=period {
        if !period.is_multiple_of(w) {
            continue;
        }
        if let Some(p) = fit_layout(s, w)
            && best.is_none_or(|b| (p.count * b.width, p.count) > (b.count * p.width, b.count))
        {
            best = Some(p);
        }
    }
    best
}
fn fit_layout(s: &[u8], w: usize) -> Option<Plan> {
    if !(8..=128).contains(&w) || s.len() / w < 520 {
        return None;
    }

    let mut fields = [Field::default(); 4];
    let mut seen = [false; 128];
    let mut count = 0;
    for c in 0..w {
        if (0..8).any(|i| seen[(c + i) % w]) {
            continue;
        }
        let step = [2, 3, 5].into_iter().find_map(|div| {
            let start = (s.len() / div / w) * w;
            if start + c + 255 * w + 8 > s.len() {
                return None;
            }
            fit((0..256)
                .map(|j| {
                    let i = start + c + j * w;
                    f64::from_le_bytes(s[i..i + 8].try_into().unwrap())
                })
                .collect())
        });
        if let Some(step) = step {
            fields[count] = Field { at: c, step };
            count += 1;
            for i in 0..8 {
                seen[(c + i) % w] = true;
            }
            if count == 4 {
                break;
            }
        }
    }
    if count == 0 {
        return None;
    }
    let origin = fields[0].at;
    for f in &mut fields[..count] {
        f.at -= origin;
    }
    Some(Plan {
        width: w,
        origin,
        fields,
        count,
    })
}
#[inline]
fn read64(s: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(s[i..i + 8].try_into().unwrap())
}
fn gaps(width: usize, fields: &[Field]) -> Vec<(usize, usize)> {
    let mut g = vec![];
    let mut at = 0;
    for f in fields {
        if at < f.at {
            g.push((at, f.at));
        }
        at = f.at + 8;
    }
    if at < width {
        g.push((at, width));
    }
    g
}
const GROUP: usize = 32;
fn indexes(q: &[i32], out: &mut Vec<u8>) {
    for group in q.chunks(GROUP) {
        let lo = *group.iter().min().unwrap();
        let hi = *group.iter().max().unwrap();
        let d = hi.wrapping_sub(lo) as u32;
        let bytes = (32 - d.leading_zeros()).div_ceil(8) as usize;
        out.push(bytes as u8);
        out.extend_from_slice(&lo.to_le_bytes());
        fn emit<const N: usize>(group: &[i32], lo: i32, out: &mut Vec<u8>) {
            for &v in group {
                out.extend_from_slice(&v.wrapping_sub(lo).to_le_bytes()[..N]);
            }
        }
        match bytes {
            0 => {}
            1 => emit::<1>(group, lo, out),
            2 => emit::<2>(group, lo, out),
            3 => emit::<3>(group, lo, out),
            _ => emit::<4>(group, lo, out),
        }
    }
}
pub(crate) fn pack(s: &[u8], start: usize, pl: Plan, level: u8) -> Option<Vec<u8>> {
    let w = pl.width;
    let skip = (pl.origin + w - start % w) % w;
    if skip > s.len() {
        return None;
    }
    let count = (s.len() - skip) / w;
    let fields = &pl.fields[..pl.count];
    let end = skip + count * w;
    let mut out = vec![69, w as u8, skip as u8, pl.count as u8];
    out.extend_from_slice(&s[..skip]);
    out.extend_from_slice(&s[end..]);
    for f in fields {
        out.push(f.at as u8);
        out.extend_from_slice(&f.step.to_le_bytes());
    }
    let rs = &s[skip..end];
    for f in fields {
        let mut corr = Vec::with_capacity(count);
        let mut exc = vec![];
        let mut q = Vec::with_capacity(count);
        let inv = 1. / f.step;
        for row in rs.chunks_exact(w) {
            let bits = read64(row, f.at);
            let x = f64::from_bits(bits);
            let ix = (x * inv).round_ties_even() as i32;
            q.push(ix);
            let predict = (f64::from(ix) * f.step).to_bits();
            let diff = bits.wrapping_sub(predict) as i64;
            let z = ((diff << 1) ^ (diff >> 63)) as u64;
            corr.push(z.min(255) as u8);
            if z >= 255 {
                exc.extend_from_slice(&bits.to_le_bytes());
            }
        }
        if corr.iter().all(|&x| x < 16) {
            out.push(1);
            out.extend(
                corr.chunks(2)
                    .map(|c| c[0] | (c.get(1).copied().unwrap_or(0) << 4)),
            );
        } else {
            out.push(0);
            out.extend_from_slice(&corr);
        }
        out.extend_from_slice(&(exc.len() as u32).to_le_bytes());
        out.extend(exc);
        indexes(&q, &mut out);
    }
    let holes = gaps(w, fields);
    columns::encode(rs, w, &holes, &mut out, level >= 16);
    (out.len() <= s.len()).then_some(out)
}
#[inline(always)]
fn read_delta<const W: usize>(qp: *const u8, j: usize) -> i32 {
    unsafe {
        match W {
            0 => 0,
            1 => *qp.add(j) as i32,
            2 => qp.add(j * 2).cast::<u16>().read_unaligned().to_le() as i32,
            3 => {
                let p = qp.add(j * 3);
                u32::from_le_bytes([*p, *p.add(1), *p.add(2), 0]) as i32
            }
            _ => qp.add(j * 4).cast::<u32>().read_unaligned().to_le() as i32,
        }
    }
}

#[inline(always)]
fn restore<const W: usize, const EX: bool>(
    mut dst_ptr: *mut u8,
    stride: usize,
    qs: &[u8],
    z: &[u8],
    exc: &mut &[u8],
    lo: i32,
    f: Field,
) -> Result<()> {
    let n = z.len();
    let qp = qs.as_ptr();
    let zp = z.as_ptr();
    let mut j = 0usize;

    // Run full ARM64 NEON float64x2_t vector path whenever THIS 32-row group has no 255 outlier
    // (99.8% of groups even when the block as a whole has outliers!).
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        unsafe {
            let has_255 = if n == 32 {
                vmaxvq_u8(vmaxq_u8(vld1q_u8(zp), vld1q_u8(zp.add(16)))) == 255
            } else {
                let mut found = false;
                for k in 0..n {
                    if *zp.add(k) == 255 {
                        found = true;
                        break;
                    }
                }
                found
            };
            if has_255 && !EX {
                return Err(bad());
            }
            if !has_255 {
                let vstep = vdupq_n_f64(f.step);
                let vlo4 = vdupq_n_s32(lo);
                let v1 = vdupq_n_u64(1);
                let vz = vdupq_n_u64(0);
                let mut out = dst_ptr.add(f.at);
                // 24-bit (W == 3) shuffle table: unpacks four 3-byte LE ints in 1 vqtbl1q_u8!
                const IDX3: [u8; 16] = [0, 1, 2, 255, 3, 4, 5, 255, 6, 7, 8, 255, 9, 10, 11, 255];
                let shuf3 = vld1q_u8(IDX3.as_ptr());
                while j + 4 <= n {
                    let d4: int32x4_t = match W {
                        0 => vdupq_n_s32(0),
                        1 => {
                            let u = qp.add(j).cast::<u32>().read_unaligned().to_le();
                            let b8 = vreinterpret_u8_u64(vcreate_u64(u as u64));
                            vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(vmovl_u8(b8))))
                        }
                        2 => {
                            let h4 = vld1_u16(qp.add(j * 2).cast::<u16>());
                            vreinterpretq_s32_u32(vmovl_u16(h4))
                        }
                        3 if j * 3 + 16 <= qs.len() => {
                            let raw = vld1q_u8(qp.add(j * 3));
                            vreinterpretq_s32_u8(vqtbl1q_u8(raw, shuf3))
                        }
                        4 => vld1q_s32(qp.add(j * 4).cast::<i32>()),
                        _ => {
                            let arr = [
                                read_delta::<W>(qp, j),
                                read_delta::<W>(qp, j + 1),
                                read_delta::<W>(qp, j + 2),
                                read_delta::<W>(qp, j + 3),
                            ];
                            vld1q_s32(arr.as_ptr())
                        }
                    };
                    let idx4 = vaddq_s32(vlo4, d4);
                    let p01 = vreinterpretq_u64_f64(vmulq_f64(
                        vcvtq_f64_s64(vmovl_s32(vget_low_s32(idx4))),
                        vstep,
                    ));
                    let p23 = vreinterpretq_u64_f64(vmulq_f64(
                        vcvtq_f64_s64(vmovl_high_s32(idx4)),
                        vstep,
                    ));
                    let cw = zp.add(j).cast::<u32>().read_unaligned().to_le();
                    let cb = vreinterpret_u8_u64(vcreate_u64(cw as u64));
                    let c32 = vmovl_u16(vget_low_u16(vmovl_u8(cb)));
                    let c01 = vmovl_u32(vget_low_u32(c32));
                    let c23 = vmovl_high_u32(c32);
                    let zz01 = veorq_u64(vshrq_n_u64::<1>(c01), vsubq_u64(vz, vandq_u64(c01, v1)));
                    let zz23 = veorq_u64(vshrq_n_u64::<1>(c23), vsubq_u64(vz, vandq_u64(c23, v1)));
                    let r01 = vaddq_u64(p01, zz01);
                    let r23 = vaddq_u64(p23, zz23);
                    vst1_u64(out.cast::<u64>(), vget_low_u64(r01));
                    vst1_u64(out.add(stride).cast::<u64>(), vget_high_u64(r01));
                    vst1_u64(out.add(stride * 2).cast::<u64>(), vget_low_u64(r23));
                    vst1_u64(out.add(stride * 3).cast::<u64>(), vget_high_u64(r23));
                    out = out.add(stride * 4);
                    j += 4;
                }
                dst_ptr = dst_ptr.add(j * stride);
            }
        }
    }

    let mut out = unsafe { dst_ptr.add(f.at) };
    while j < n {
        let c = unsafe { *zp.add(j) };
        let d = read_delta::<W>(qp, j);
        let bits = (f64::from(lo.wrapping_add(d)) * f.step).to_bits();
        let mut v = bits.wrapping_add((u64::from(c) >> 1) ^ 0u64.wrapping_sub(u64::from(c & 1)));
        if c == 255 {
            if !EX {
                return Err(bad());
            }
            v = u64::from_le_bytes(take(exc, 8)?.try_into().unwrap());
        }
        unsafe {
            out.cast::<u64>().write_unaligned(v.to_le());
            out = out.add(stride);
        }
        j += 1;
    }
    Ok(())
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let h = take(&mut p, 3)?;
    let (w, skip, nf) = (h[0] as usize, h[1] as usize, h[2] as usize);
    if !(8..=128).contains(&w) || !(1..=4).contains(&nf) || skip >= w || skip > dst.len() {
        return Err(bad());
    }
    let count = (dst.len() - skip) / w;
    let end = skip + count * w;
    let tail = dst.len() - end;
    dst[..skip].copy_from_slice(take(&mut p, skip)?);
    dst[end..].copy_from_slice(take(&mut p, tail)?);
    let mut fields = [Field::default(); 4];
    let mut pos = 0;
    for f in &mut fields[..nf] {
        let at = usize::from(take(&mut p, 1)?[0]);
        let step = f64::from_le_bytes(take(&mut p, 8)?.try_into().unwrap());
        if at < pos || at + 8 > w || !step.is_finite() || step <= 0. {
            return Err(bad());
        }
        *f = Field { at, step };
        pos = at + 8;
    }
    let rs = &mut dst[skip..end];
    // Pre-parse all field cursors and column gaps so we can execute ONE fused L1d-hot pass
    // per 32-row chunk (1.8 KiB) instead of 6 separate full-buffer DRAM passes!
    struct FieldStream<'a> {
        f: Field,
        packed_nibbles: bool,
        corr_raw: &'a [u8],
        exc: &'a [u8],
        groups: &'a [u8],
    }
    let mut fstreams: [FieldStream<'_>; 4] = [
        FieldStream { f: Field::default(), packed_nibbles: false, corr_raw: &[], exc: &[], groups: &[] },
        FieldStream { f: Field::default(), packed_nibbles: false, corr_raw: &[], exc: &[], groups: &[] },
        FieldStream { f: Field::default(), packed_nibbles: false, corr_raw: &[], exc: &[], groups: &[] },
        FieldStream { f: Field::default(), packed_nibbles: false, corr_raw: &[], exc: &[], groups: &[] },
    ];
    for fi in 0..nf {
        let packed_nibbles = match take(&mut p, 1)?[0] {
            0 => false,
            1 => true,
            _ => return Err(bad()),
        };
        let corr_raw = take(&mut p, if packed_nibbles { count.div_ceil(2) } else { count })?;
        let ex = u32in(&mut p)?;
        let exc = take(&mut p, ex)?;
        let groups_start = p;
        // Advance `p` past this field's group headers/payloads to locate the next field.
        let mut rem = count;
        while rem > 0 {
            let gn = rem.min(GROUP);
            let bytes = usize::from(take(&mut p, 1)?[0]);
            let _lo = take(&mut p, 4)?;
            if bytes > 4 {
                return Err(bad());
            }
            let _qs = take(&mut p, gn * bytes)?;
            rem -= gn;
        }
        let glen = groups_start.len() - p.len();
        fstreams[fi] = FieldStream {
            f: fields[fi],
            packed_nibbles,
            corr_raw,
            exc,
            groups: &groups_start[..glen],
        };
    }
    let holes = gaps(w, &fields[..nf]);
    let mut col_dec = columns::Decoder::parse(&mut p, count, &holes)?;
    if !p.is_empty() {
        return Err(bad());
    }

    let mut row_ptr = rs.as_mut_ptr();
    let mut done = 0usize;
    let mut nib_buf = [0u8; GROUP];
    while done < count {
        let gn = (count - done).min(GROUP);
        for fs in &mut fstreams[..nf] {
            let z: &[u8] = if fs.packed_nibbles {
                let src = &fs.corr_raw[done / 2..];
                #[cfg(target_arch = "aarch64")]
                if gn == GROUP {
                    unsafe {
                        use std::arch::aarch64::*;
                        let raw = vld1q_u8(src.as_ptr());
                        let lo4 = vandq_u8(raw, vdupq_n_u8(15));
                        let hi4 = vshrq_n_u8::<4>(raw);
                        vst1q_u8(nib_buf.as_mut_ptr(), vzip1q_u8(lo4, hi4));
                        vst1q_u8(nib_buf.as_mut_ptr().add(16), vzip2q_u8(lo4, hi4));
                    }
                    &nib_buf[..GROUP]
                } else {
                    for k in 0..gn {
                        let b = src[k >> 1];
                        nib_buf[k] = if k & 1 == 0 { b & 15 } else { b >> 4 };
                    }
                    &nib_buf[..gn]
                }
                #[cfg(not(target_arch = "aarch64"))]
                {
                    for k in 0..gn {
                        let b = src[k >> 1];
                        nib_buf[k] = if k & 1 == 0 { b & 15 } else { b >> 4 };
                    }
                    &nib_buf[..gn]
                }
            } else {
                &fs.corr_raw[done..done + gn]
            };
            let bytes = usize::from(take(&mut fs.groups, 1)?[0]);
            let lo = i32::from_le_bytes(take(&mut fs.groups, 4)?.try_into().unwrap());
            let qs = take(&mut fs.groups, gn * bytes)?;
            macro_rules! decode_group {
                ($width:expr) => {
                    if fs.exc.is_empty() {
                        restore::<$width, false>(row_ptr, w, qs, z, &mut fs.exc, lo, fs.f)?;
                    } else {
                        restore::<$width, true>(row_ptr, w, qs, z, &mut fs.exc, lo, fs.f)?;
                    }
                };
            }
            match bytes {
                0 => decode_group!(0),
                1 => decode_group!(1),
                2 => decode_group!(2),
                3 => decode_group!(3),
                _ => decode_group!(4),
            }
        }
        col_dec.write_rows(row_ptr, w, done, gn);
        row_ptr = unsafe { row_ptr.add(gn * w) };
        done += gn;
    }
    for fs in &fstreams[..nf] {
        if !fs.exc.is_empty() {
            return Err(bad());
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_bits_at_unaligned_block_boundaries() {
        let mut s = vec![];
        for i in 0..2000 {
            s.extend_from_slice(&(i as f64 * 0.00031).to_le_bytes());
            s.extend_from_slice(&(i as u32 % 48).to_le_bytes());
            s.extend_from_slice(&((i * 17 % 321) as f64 * 0.00707).to_le_bytes());
        }
        let plan = detect(&s, 20).unwrap();
        assert_eq!(plan.count, 2);
        s[60..68].copy_from_slice(&0x7ff84123456789abu64.to_le_bytes());
        for start in [0, 7, 17, 110] {
            let src = &s[start..s.len() - 3];
            let wire = pack(src, start, plan, 3).unwrap();
            let mut d = vec![0; src.len()];
            unpack(&wire[1..], &mut d).unwrap();
            assert_eq!(d, src);
            assert!(unpack(&wire[1..wire.len() - 1], &mut d).is_err());
        }
    }
}
