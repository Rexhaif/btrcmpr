// Static order-zero rANS. Four independent 32-bit states share a 16-bit digit stream.
use crate::{Result, bad, take, u32in};
const L: u32 = 1 << 16;
pub fn put_policy(data: &[u8], out: &mut Vec<u8>, raw_fraction: f64) {
    put_inner(data, out, raw_fraction, 0)
}
pub fn put_tight(data: &[u8], out: &mut Vec<u8>) {
    let mut best = Vec::new();
    let est = put_config_est(data, &mut best, 0.995, 0, (0, 0));
    if let Some(&m) = best.get(4)
        && matches!(m, 4..=7 | 10)
    {
        // Protect 10 GB/s alphabet bit-unpack (7) on small streams;
        // small Huffman (< 8192) uses 4 KiB 1-sym table (require 4%), larger streams require 2%.
        let margin = if m == 7 && data.len() < 8192 {
            best.len() / 16
        } else if data.len() < 8192 {
            best.len() / 24
        } else {
            best.len() / 48
        };
        let lower_bound = (est / 8.0) as usize + 24;
        if lower_bound + margin < best.len() {
            let mut exact = Vec::new();
            put_inner(data, &mut exact, 0.995, 2);
            if exact.len() + margin < best.len() {
                best = exact;
            }
        }
    }
    out.extend(best);
}
pub(crate) fn put_tight_fast(data: &[u8], out: &mut Vec<u8>) {
    let mut best = Vec::new();
    let est = put_config_est(data, &mut best, 0.995, 0, (0, 0));
    if let Some(&m) = best.get(4)
        && matches!(m, 4..=7 | 10)
    {
        let margin = if m == 7 && data.len() < 8192 {
            best.len() / 24
        } else {
            best.len() / 96
        };
        let lower_bound = (est / 8.0) as usize + 24;
        if lower_bound + margin < best.len() {
            let mut exact = Vec::new();
            put_inner(data, &mut exact, 0.995, 4);
            if exact.len() + margin < best.len() {
                best = exact;
            }
        }
    }
    out.extend(best);
}
pub(crate) fn put_optimal(data: &[u8], out: &mut Vec<u8>) {
    let mut best = Vec::new();
    let est = put_config_est(data, &mut best, 0.995, 0, (0, 0));
    if let Some(&m) = best.get(4)
        && matches!(m, 4..=7 | 10)
    {
        let margin = if m == 7 && data.len() < 8192 {
            best.len() / 24
        } else if data.len() < 8192 {
            best.len() / 128
        } else {
            best.len() / 256
        };
        let lower_bound = (est / 8.0) as usize + 24;
        if lower_bound + margin < best.len() {
            let mut exact = Vec::new();
            put_inner(data, &mut exact, 0.995, 3);
            if exact.len() + margin < best.len() {
                best = exact;
            }
        }
    }
    out.extend(best);
}
pub(crate) fn entropy_bits(data: &[u8]) -> f64 {
    let n = data.len();
    if n < 2 {
        return 0.0;
    }
    let counts = fast_counts(data);
    let mut est = n as f64 * fast_log(n);
    for &c in &counts {
        if c != 0 {
            est -= c as f64 * fast_log(c as usize);
        }
    }
    est
}
pub(crate) fn put_alternative(data: &[u8], out: &mut Vec<u8>, mode: usize) {
    if mode == 1 {
        return put_tight(data, out);
    }
    if mode == 3 && data.len() <= 8192 {
        return put_optimal(data, out);
    }
    let mut best = Vec::new();
    if mode == 2 || mode == 5 {
        put_inner(data, &mut best, 0.995, 1);
    } else if mode == 3 {
        put_inner(data, &mut best, 0.995, 2);
    } else {
        put_inner(data, &mut best, 0.995, 0);
    }
    if mode >= 4 {
        for m in 1..=2 {
            let mut v = Vec::new();
            put_inner(data, &mut v, 0.997, m);
            if v.len() + best.len() / 256 < best.len() {
                best = v;
            }
        }
    }
    out.extend(best);
}
fn put_inner(data: &[u8], out: &mut Vec<u8>, raw_fraction: f64, method: u8) {
    put_config(data, out, raw_fraction, method, (0, 0))
}
/// Ultra-fast L01 Mode 10 Huffman / RLE / raw encoder (pure Huffman for literals -> max decode speed!):
/// skips `fast_log` (256 FP calls), `alphabet::put`, `huff::short::put`, and `palette::put` DP!
pub(crate) fn put_fast_huff(data: &[u8], out: &mut Vec<u8>) {
    let n = data.len();
    out.extend((n as u32).to_le_bytes());
    if n < 64 {
        if n > 3 && data[1..].iter().all(|&v| v == data[0]) {
            out.extend([1, data[0]]);
        } else {
            out.push(0);
            out.extend(data);
        }
        return;
    }
    let counts = fast_counts(data);
    if counts[usize::from(data[0])] as usize == n {
        out.extend([1, data[0]]);
        return;
    }
    if !crate::huff::put_fast(data, &counts, out) {
        out.push(0);
        out.extend(data);
    }
}

/// Ultra-fast L01 command-stream encoder (`tags`, `codes`, `lens`):
/// uses fast 11-bit rANS when a single symbol dominates (>40%) to beat Huffman's 1-bit floor!
pub(crate) fn put_fast_cmd(data: &[u8], out: &mut Vec<u8>) {
    let n = data.len();
    if n < 64 {
        out.extend((n as u32).to_le_bytes());
        if n > 3 && data[1..].iter().all(|&v| v == data[0]) {
            out.extend([1, data[0]]);
        } else {
            out.push(0);
            out.extend(data);
        }
        return;
    }
    let counts = fast_counts(data);
    put_fast_cmd_counts(data, &counts, out);
}

pub(crate) fn put_fast_cmd_counts(data: &[u8], counts: &[u32; 256], out: &mut Vec<u8>) {
    let n = data.len();
    out.extend((n as u32).to_le_bytes());
    if n < 64 {
        if n > 3 && data[1..].iter().all(|&v| v == data[0]) {
            out.extend([1, data[0]]);
        } else {
            out.push(0);
            out.extend(data);
        }
        return;
    }
    if counts[usize::from(data[0])] as usize == n {
        out.extend([1, data[0]]);
        return;
    }
    if n >= 4096 {
        let mut max_c = 0u32;
        for &c in counts {
            if c > max_c {
                max_c = c;
            }
        }
        if (max_c as usize) * 5 > n * 2 {
            put_rans::<11>(data, counts, out, false);
            return;
        }
    }
    if !crate::huff::put_fast(data, counts, out) {
        out.push(0);
        out.extend(data);
    }
}

pub(crate) fn put_config(
    data: &[u8],
    out: &mut Vec<u8>,
    raw_fraction: f64,
    method: u8,
    entropy: (usize, usize),
) {
    let _ = put_config_est(data, out, raw_fraction, method, entropy);
}
fn put_config_est(
    data: &[u8],
    out: &mut Vec<u8>,
    raw_fraction: f64,
    method: u8,
    entropy: (usize, usize),
) -> f64 {
    let n = data.len();
    out.extend((n as u32).to_le_bytes());
    if n < 64 {
        if n > 3 && data[1..].iter().all(|&v| v == data[0]) {
            out.extend([1, data[0]]);
        } else {
            out.push(0);
            out.extend(data);
        }
        return (n * 8) as f64;
    }
    let counts = fast_counts(data);
    if counts[usize::from(data[0])] as usize == n {
        out.extend([1, data[0]]);
        return 0.0;
    }
    let mut estimate = n as f64 * fast_log(n);
    for &c in &counts {
        if c != 0 {
            estimate -= c as f64 * fast_log(c as usize);
        }
    }
    if method < 2 && crate::alphabet::put(data, &counts, estimate, out) {
        return estimate;
    }
    if n <= 512
        && method < 2
        && estimate / 8. + 39. < n as f64 * raw_fraction
        && crate::huff::short::put(data, &counts, out, estimate)
    {
        return estimate;
    }
    if estimate / 8. + 75. > n as f64 * raw_fraction {
        out.push(0);
        out.extend(data);
        return estimate;
    }
    // Skip palette DP on fast path (`entropy == (0, 2)`) or when method != 0.
    if method == 0
        && entropy != (0, 2)
        && n >= 16_384
        && crate::palette::put(data, &counts, out, estimate, entropy.1 & 3)
    {
        return estimate;
    }
    let huff_tol = if entropy == (2, 1) || entropy == (0, 2) {
        1.18
    } else {
        1.06
    };
    if method < 2 && crate::huff::put(data, &counts, out, estimate, huff_tol) {
        return estimate;
    }
    let n_active = counts.iter().filter(|&&c| c != 0).count();
    let use_log12 =
        (method == 3 && n >= 28_672 && n_active >= 64) || (method == 2 && n >= 49_152 && n_active >= 64);
    if use_log12 {
        put_rans::<12>(data, &counts, out, true);
    } else {
        put_rans::<11>(data, &counts, out, method == 2 || method == 3);
    }
    estimate
}

fn put_rans<const LOG: u32>(data: &[u8], counts: &[u32; 256], out: &mut Vec<u8>, kl_opt: bool) {
    let m: u32 = 1 << LOG;
    let n = data.len();
    let mut freq = [0u32; 256];
    let mut active = [0u8; 256];
    let mut n_active = 0usize;
    let (mut sum, mut most) = (0u32, 0usize);
    for (i, &c) in counts.iter().enumerate() {
        if c != 0 {
            freq[i] = ((u64::from(c) * u64::from(m) + n as u64 / 2) / n as u64).max(1) as u32;
            sum += freq[i];
            active[n_active] = i as u8;
            n_active += 1;
            if c > counts[most] {
                most = i;
            }
        }
    }
    let active = &active[..n_active];
    // Fast proportional pre-scaling when sum drifts far from M (e.g. many rare symbols clamped to 1).
    if kl_opt && sum.abs_diff(m) > 24 {
        let mut fixed = 0u32;
        let mut var_count = 0u64;
        for &sym in active {
            let i = sym as usize;
            if freq[i] == 1 {
                fixed += 1;
            } else {
                var_count += u64::from(counts[i]);
            }
        }
        if var_count > 0 && m > fixed {
            let avail = u64::from(m - fixed);
            sum = 0;
            for &sym in active {
                let i = sym as usize;
                if freq[i] > 1 {
                    freq[i] = ((u64::from(counts[i]) * avail + var_count / 2) / var_count).max(1)
                        as u32;
                }
                sum += freq[i];
            }
        }
    }
    if kl_opt {
        // O(delta * n_active) KL-optimal adjustment using 1/(f + 0.5) ~ ln(1 + 1/f), zero log2 calls!
        while sum < m {
            let mut best_i = active[0] as usize;
            let mut best_gain = -1.0f32;
            for &sym in active {
                let i = sym as usize;
                let gain = counts[i] as f32 / (freq[i] as f32 + 0.5);
                if gain > best_gain {
                    best_gain = gain;
                    best_i = i;
                }
            }
            freq[best_i] += 1;
            sum += 1;
        }
        while sum > m {
            let mut best_i = active[0] as usize;
            let mut best_loss = f32::INFINITY;
            for &sym in active {
                let i = sym as usize;
                let f = freq[i];
                if f > 1 {
                    let loss = counts[i] as f32 / (f as f32 - 0.5);
                    if loss < best_loss {
                        best_loss = loss;
                        best_i = i;
                    }
                }
            }
            freq[best_i] -= 1;
            sum -= 1;
        }
    } else if sum <= m {
        freq[most] += m - sum;
    } else {
        while sum > m {
            let mut best_i = most;
            let mut best_f = 0u32;
            for &sym in active {
                let i = sym as usize;
                if freq[i] > best_f {
                    best_f = freq[i];
                    best_i = i;
                }
            }
            let k = (sum - m).min((freq[best_i] / 2).max(1));
            freq[best_i] -= k;
            sum -= k;
        }
    }
    let mut starts = [0u32; 256];
    let mut inv = [0u64; 256];
    let mut acc = 0;
    let mut present = [0u8; 32];
    for i in 0..256 {
        starts[i] = acc;
        let f = freq[i];
        acc += f;
        if f != 0 {
            inv[i] = (1u64 << 32).div_ceil(f as u64);
            present[i / 8] |= 1 << (i % 8)
        }
    }
    let start = out.len();
    let last_byte = (0..32).rev().find(|&b| present[b] != 0).unwrap_or(0);
    out.push(if LOG == 12 { 9 } else { 8 });
    out.push(last_byte as u8);
    out.extend_from_slice(&present[..=last_byte]);
    for &f in &freq {
        if f != 0 {
            let v = f - 1;
            if v < 128 {
                out.push(v as u8);
            } else {
                out.push((v as u8) | 128);
                out.push((v >> 7) as u8);
            }
        }
    }
    let mut states = [L; 4];
    thread_local! {
        static WORDS: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    WORDS.with_borrow_mut(|words| {
        if words.capacity() < n + 8 {
            words.reserve(n + 8 - words.len());
        }
        let mut wptr = words.as_mut_ptr();
        let dptr = data.as_ptr();
        let mut i = n;
        while (i & 3) != 0 {
            i -= 1;
            let c = unsafe { *dptr.add(i) } as usize;
            let f = unsafe { *freq.get_unchecked(c) };
            let lane = i & 3;
            let mut x = states[lane];
            if x >= (f << (32 - LOG)) {
                unsafe {
                    wptr.write(x as u16);
                    wptr = wptr.add(1);
                }
                x >>= 16
            }
            let inv_c = unsafe { *inv.get_unchecked(c) };
            let mut q = ((x as u64 * inv_c) >> 32) as u32;
            q -= u32::from((q as u64 * f as u64) > x as u64);
            states[lane] = (q << LOG) + (x - q * f) + unsafe { *starts.get_unchecked(c) };
        }
        let mut s0 = states[0];
        let mut s1 = states[1];
        let mut s2 = states[2];
        let mut s3 = states[3];
        macro_rules! enc_lane {
            ($s:expr, $c:expr) => {{
                let c = $c as usize;
                let f = unsafe { *freq.get_unchecked(c) };
                let mut x = $s;
                let emit = usize::from(x >= (f << (32 - LOG)));
                unsafe {
                    wptr.write(x as u16);
                    wptr = wptr.add(emit);
                }
                x >>= emit << 4;
                let inv_c = unsafe { *inv.get_unchecked(c) };
                let mut q = ((x as u64 * inv_c) >> 32) as u32;
                q -= u32::from((q as u64 * f as u64) > x as u64);
                $s = (q << LOG) + (x - q * f) + unsafe { *starts.get_unchecked(c) };
            }};
        }
        while i >= 4 {
            i -= 4;
            let w = unsafe { dptr.add(i).cast::<u32>().read_unaligned() }.to_le();
            enc_lane!(s3, (w >> 24) & 0xff);
            enc_lane!(s2, (w >> 16) & 0xff);
            enc_lane!(s1, (w >> 8) & 0xff);
            enc_lane!(s0, w & 0xff);
        }
        states = [s0, s1, s2, s3];
        let nwords = (wptr as usize - words.as_ptr() as usize) / 2;
        for x in states {
            out.extend(x.to_le_bytes())
        }
        out.extend((nwords as u32).to_le_bytes());
        let base_out = out.len();
        out.reserve(nwords * 2);
        unsafe {
            let mut dst = out.as_mut_ptr().add(base_out);
            let mut src = words.as_ptr().add(nwords);
            while src > words.as_ptr() {
                src = src.sub(1);
                dst.cast::<u16>().write_unaligned(src.read().to_le());
                dst = dst.add(2);
            }
            out.set_len(base_out + nwords * 2);
        }
    });
    if out.len() - start > n {
        out.truncate(start);
        out.push(0);
        out.extend(data)
    }
}
fn fast_counts(data: &[u8]) -> [u32; 256] {
    if data.len() < 1024 {
        let mut counts = [0u32; 256];
        for &v in data {
            counts[v as usize] += 1;
        }
        return counts;
    }
    let mut c0 = [0u32; 256];
    let mut c1 = [0u32; 256];
    let mut c2 = [0u32; 256];
    let mut c3 = [0u32; 256];
    let mut p = data.as_ptr();
    let end = unsafe { p.add(data.len() & !7) };
    while p < end {
        let w = unsafe { p.cast::<u64>().read_unaligned() }.to_le();
        unsafe {
            *c0.get_unchecked_mut((w & 0xff) as usize) += 1;
            *c1.get_unchecked_mut(((w >> 8) & 0xff) as usize) += 1;
            *c2.get_unchecked_mut(((w >> 16) & 0xff) as usize) += 1;
            *c3.get_unchecked_mut(((w >> 24) & 0xff) as usize) += 1;
            *c0.get_unchecked_mut(((w >> 32) & 0xff) as usize) += 1;
            *c1.get_unchecked_mut(((w >> 40) & 0xff) as usize) += 1;
            *c2.get_unchecked_mut(((w >> 48) & 0xff) as usize) += 1;
            *c3.get_unchecked_mut((w >> 56) as usize) += 1;
            p = p.add(8);
        }
    }
    for &v in &data[data.len() & !7..] {
        c0[v as usize] += 1;
    }
    let mut out = [0u32; 256];
    for j in 0..256 {
        out[j] = c0[j] + c1[j] + c2[j] + c3[j];
    }
    out
}
#[inline]
fn fast_log(n: usize) -> f64 {
    // Estimate coding cost by interpolating log2 over 16 intervals (compile-time const LUT!).
    const LUT: [f64; 17] = [
        0.0,
        0.0874628412503394,
        0.16992500144231237,
        0.24792751344358546,
        0.32192809488736235,
        0.39231742277876027,
        0.45943161863729725,
        0.5235619560570128,
        0.5849625007211562,
        0.6438561897747244,
        0.7004397181410922,
        0.7548875021634687,
        0.8073549220576042,
        0.8579809951275721,
        0.9068905956085185,
        0.9541963103868752,
        1.0,
    ];
    let e = (n as f64).to_bits();
    let exp = ((e >> 52) as i32 - 1023) as f64;
    let i = (e >> 48) as usize & 15;
    let part = ((e & ((1u64 << 48) - 1)) >> 25) as f64 * (1. / 8388608.);
    exp + LUT[i] + part * (LUT[i + 1] - LUT[i])
}
pub(crate) enum DecBuf<'a, 'b> {
    Borrowed(&'a [u8]),
    Scratch(&'b [u8]),
}
impl std::ops::Deref for DecBuf<'_, '_> {
    type Target = [u8];
    #[inline(always)]
    fn deref(&self) -> &[u8] {
        match self {
            DecBuf::Borrowed(s) => s,
            DecBuf::Scratch(s) => s,
        }
    }
}
pub(crate) fn get_into<'a, 'b>(
    p: &mut &'a [u8],
    limit: usize,
    scratch: &'b mut Vec<u8>,
) -> Result<DecBuf<'a, 'b>> {
    get_context_into(p, limit, None, scratch)
}
pub(crate) fn get_context_into<'a, 'b>(
    p: &mut &'a [u8],
    limit: usize,
    ext: Option<&[u8]>,
    scratch: &'b mut Vec<u8>,
) -> Result<DecBuf<'a, 'b>> {
    let n = u32in(p)?;
    if n > limit {
        return Err(bad());
    }
    let mode = take(p, 1)?[0];
    if mode == 0 {
        return Ok(DecBuf::Borrowed(take(p, n)?));
    }
    match mode {
        1 => {
            let b = take(p, 1)?[0];
            scratch.clear();
            scratch.resize(n, b);
        }
        22 | 23 => {
            if mode == 23 && ext.is_none() {
                return Err(bad());
            }
            crate::context::get_into(p, n, if mode == 23 { ext } else { None }, scratch)?;
        }
        24 | 25 => {
            if mode == 25 && ext.is_none() {
                return Err(bad());
            }
            crate::context::get_compact_into(
                p,
                n,
                if mode == 25 { ext } else { None },
                scratch,
            )?;
        }
        5 => crate::palette::get_into(p, n, scratch)?,
        7 => crate::alphabet::get_into(p, n, scratch)?,
        6 => crate::huff::short::get_into(p, n, scratch)?,
        4 => crate::huff::get_into(p, n, scratch)?,
        10 => crate::huff::get_compact_into(p, n, scratch)?,
        11 => decode_tans_into(p, n, scratch)?,
        9 => decode_rans_into::<12>(p, n, mode, scratch)?,
        2 | 8 => decode_rans_into::<11>(p, n, mode, scratch)?,
        _ => return Err(bad()),
    }
    Ok(DecBuf::Scratch(scratch.as_slice()))
}
pub fn get<'a>(p: &mut &'a [u8], limit: usize) -> Result<std::borrow::Cow<'a, [u8]>> {
    get_context(p, limit, None)
}
pub fn get_context<'a>(
    p: &mut &'a [u8],
    limit: usize,
    ext: Option<&[u8]>,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    use std::borrow::Cow;
    let n = u32in(p)?;
    if n > limit {
        return Err(bad());
    }
    let mode = take(p, 1)?[0];

    if mode == 22 || mode == 23 {
        if mode == 23 && ext.is_none() {
            return Err(bad());
        }
        return Ok(Cow::Owned(crate::context::get(
            p,
            n,
            if mode == 23 { ext } else { None },
        )?));
    }
    if mode == 24 || mode == 25 {
        if mode == 25 && ext.is_none() {
            return Err(bad());
        }
        let mut out = Vec::with_capacity(n);
        crate::context::get_compact_into(p, n, if mode == 25 { ext } else { None }, &mut out)?;
        return Ok(Cow::Owned(out));
    }
    if mode == 0 {
        return Ok(Cow::Borrowed(take(p, n)?));
    }
    if mode == 1 {
        return Ok(Cow::Owned(vec![take(p, 1)?[0]; n]));
    }

    if mode == 5 {
        return Ok(Cow::Owned(crate::palette::get(p, n)?));
    }
    if mode == 7 {
        return Ok(Cow::Owned(crate::alphabet::get(p, n)?));
    }
    if mode == 6 {
        return Ok(Cow::Owned(crate::huff::short::get(p, n)?));
    }
    if mode == 4 {
        return Ok(Cow::Owned(crate::huff::get(p, n)?));
    }
    if mode == 10 {
        return Ok(Cow::Owned(crate::huff::get_compact(p, n)?));
    }
    if mode == 11 {
        let mut out = Vec::with_capacity(n);
        decode_tans_into(p, n, &mut out)?;
        return Ok(Cow::Owned(out));
    }
    if mode == 9 {
        return Ok(Cow::Owned(decode_rans::<12>(p, n, mode)?));
    }
    if mode != 2 && mode != 8 {
        return Err(bad());
    }
    Ok(Cow::Owned(decode_rans::<11>(p, n, mode)?))
}

#[inline(always)]
fn fill_rans_entries(tptr: *mut u32, start: usize, f: usize, base_entry: u32) {
    let mut r = 0usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        const INIT: [u32; 4] = [0, 1 << 20, 2 << 20, 3 << 20];
        let mut v = vaddq_u32(vdupq_n_u32(base_entry), vld1q_u32(INIT.as_ptr()));
        let step = vdupq_n_u32(4 << 20);
        let mut dst = tptr.add(start);
        while r + 4 <= f {
            vst1q_u32(dst, v);
            v = vaddq_u32(v, step);
            dst = dst.add(4);
            r += 4;
        }
    }
    while r < f {
        unsafe { tptr.add(start + r).write(base_entry | ((r as u32) << 20)) };
        r += 1;
    }
}

fn decode_rans<const LOG: u32>(p: &mut &[u8], n: usize, mode: u8) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    decode_rans_into::<LOG>(p, n, mode, &mut out)?;
    Ok(out)
}

fn decode_rans_into<const LOG: u32>(
    p: &mut &[u8],
    n: usize,
    mode: u8,
    out: &mut Vec<u8>,
) -> Result<()> {
    let m: usize = 1 << LOG;
    // Compact decode table (8 KiB for LOG=11, 16 KiB for LOG=12):
    // bits 0..8 = sym, bits 8..20 = f (1..=4095), bits 20..32 = rem (0..4094).
    let mut tab_uninit = std::mem::MaybeUninit::<[u32; 4096]>::uninit();
    let tptr_mut = tab_uninit.as_mut_ptr().cast::<u32>();
    let mut i = 0usize;
    if mode == 2 {
        let present = take(p, 32)?;
        for (byte_idx, &mask) in present.iter().enumerate() {
            let mut mm = mask;
            while mm != 0 {
                let bit = mm.trailing_zeros() as usize;
                mm &= mm - 1;
                let c = byte_idx * 8 + bit;
                let f = u16::from_le_bytes(take(p, 2)?.try_into().unwrap()) as usize;
                if f == 0 || i + f > m {
                    return Err(bad());
                }
                let base_entry = (c as u32) | ((f as u32) << 8);
                fill_rans_entries(tptr_mut, i, f, base_entry);
                i += f;
            }
        }
    } else {
        let last_byte = take(p, 1)?[0] as usize;
        if last_byte >= 32 {
            return Err(bad());
        }
        let max_b1 = if LOG == 12 { 32 } else { 16 };
        let present = take(p, last_byte + 1)?;
        for (byte_idx, &mask) in present.iter().enumerate() {
            let mut mm = mask;
            while mm != 0 {
                let bit = mm.trailing_zeros() as usize;
                mm &= mm - 1;
                let c = byte_idx * 8 + bit;
                let b0 = take(p, 1)?[0] as usize;
                let v = if b0 < 128 {
                    b0
                } else {
                    let b1 = take(p, 1)?[0] as usize;
                    if b1 >= max_b1 {
                        return Err(bad());
                    }
                    (b0 & 127) | (b1 << 7)
                };
                let f = v + 1;
                if i + f > m {
                    return Err(bad());
                }
                let base_entry = (c as u32) | ((f as u32) << 8);
                fill_rans_entries(tptr_mut, i, f, base_entry);
                i += f;
            }
        }
    }
    if i != m {
        return Err(bad());
    }
    let tab: &[u32] = unsafe { std::slice::from_raw_parts(tptr_mut, m) };
    let mut states = [0u32; 4];
    for x in &mut states {
        *x = u32in(p)? as u32;
        if *x < L {
            return Err(bad());
        }
    }
    let nw = u32in(p)?;
    let digits = take(p, nw.checked_mul(2).ok_or_else(bad)?)?;
    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();
    let mut k = 0usize;
    let mut xs = states;

    #[cfg(target_arch = "aarch64")]
    let mut at = {
        let mut dp = digits.as_ptr();
        let d_end = unsafe { dp.add(digits.len()) };
        let mut op = out_ptr;
        let mut x0 = xs[0];
        let mut x1 = xs[1];
        let mut x2 = xs[2];
        let mut x3 = xs[3];
        let tptr = tab.as_ptr();
        macro_rules! run_asm {
            ($mask_imm:literal, $shift_imm:literal) => {
                loop {
                    let rem_out = (n - k) / 4;
                    let rem_dig = (d_end as usize).saturating_sub(dp as usize) / 8;
                    let iters = rem_out.min(rem_dig);
                    if iters == 0 {
                        break;
                    }
                    k += iters * 4;
                    unsafe {
                        let cnt = iters;
                        core::arch::asm!(
                            "2:",
                            concat!("and {e0:w}, {x0:w}, ", $mask_imm),
                            concat!("and {e1:w}, {x1:w}, ", $mask_imm),
                            concat!("and {e2:w}, {x2:w}, ", $mask_imm),
                            concat!("and {e3:w}, {x3:w}, ", $mask_imm),
                            "ldr {e0:w}, [{tab}, {e0}, lsl #2]",
                            "ldr {e1:w}, [{tab}, {e1}, lsl #2]",
                            "ldr {e2:w}, [{tab}, {e2}, lsl #2]",
                            "ldr {e3:w}, [{tab}, {e3}, lsl #2]",
                            "ldr {t}, [{dp}]",
                            concat!("lsr {x0:w}, {x0:w}, ", $shift_imm),
                            concat!("lsr {x1:w}, {x1:w}, ", $shift_imm),
                            concat!("lsr {x2:w}, {x2:w}, ", $shift_imm),
                            concat!("lsr {x3:w}, {x3:w}, ", $shift_imm),
                            "and {w:w}, {e0:w}, #0xff",
                            "bfi {w:w}, {e1:w}, #8, #8",
                            "bfi {w:w}, {e2:w}, #16, #8",
                            "bfi {w:w}, {e3:w}, #24, #8",
                            "ubfx {f0:w}, {e0:w}, #8, #12",
                            "ubfx {f1:w}, {e1:w}, #8, #12",
                            "ubfx {f2:w}, {e2:w}, #8, #12",
                            "ubfx {f3:w}, {e3:w}, #8, #12",
                            "str {w:w}, [{op}], #4",
                            "lsr {e0:w}, {e0:w}, #20",
                            "lsr {e1:w}, {e1:w}, #20",
                            "lsr {e2:w}, {e2:w}, #20",
                            "lsr {e3:w}, {e3:w}, #20",
                            "madd {x0:w}, {x0:w}, {f0:w}, {e0:w}",
                            "madd {x1:w}, {x1:w}, {f1:w}, {e1:w}",
                            "madd {x2:w}, {x2:w}, {f2:w}, {e2:w}",
                            "madd {x3:w}, {x3:w}, {f3:w}, {e3:w}",
                            // Independent threshold tests for all 4 lanes (breaks cmp->cinc->lsr chain!).
                            "cmp {x0:w}, #16, lsl #12",
                            "cset {e0}, lo",
                            "mov {f0:w}, {t:w}",
                            "bfi {f0:w}, {x0:w}, #16, #16",
                            "csel {x0:w}, {f0:w}, {x0:w}, lo",
                            "cmp {x1:w}, #16, lsl #12",
                            "cinc {e1}, {e0}, lo",
                            "lsl {w}, {e0}, #4",
                            "lsr {f1}, {t}, {w}",
                            "bfi {f1:w}, {x1:w}, #16, #16",
                            "csel {x1:w}, {f1:w}, {x1:w}, lo",
                            "cmp {x2:w}, #16, lsl #12",
                            "cinc {e2}, {e1}, lo",
                            "lsl {w}, {e1}, #4",
                            "lsr {f2}, {t}, {w}",
                            "bfi {f2:w}, {x2:w}, #16, #16",
                            "csel {x2:w}, {f2:w}, {x2:w}, lo",
                            "cmp {x3:w}, #16, lsl #12",
                            "cinc {e3}, {e2}, lo",
                            "lsl {w}, {e2}, #4",
                            "lsr {f3}, {t}, {w}",
                            "bfi {f3:w}, {x3:w}, #16, #16",
                            "csel {x3:w}, {f3:w}, {x3:w}, lo",
                            "add {dp}, {dp}, {e3}, lsl #1",
                            "subs {cnt}, {cnt}, #1",
                            "b.ne 2b",
                            tab = in(reg) tptr,
                            dp = inout(reg) dp,
                            op = inout(reg) op,
                            cnt = inout(reg) cnt => _,
                            x0 = inout(reg) x0,
                            x1 = inout(reg) x1,
                            x2 = inout(reg) x2,
                            x3 = inout(reg) x3,
                            e0 = out(reg) _,
                            e1 = out(reg) _,
                            e2 = out(reg) _,
                            e3 = out(reg) _,
                            f0 = out(reg) _,
                            f1 = out(reg) _,
                            f2 = out(reg) _,
                            f3 = out(reg) _,
                            w = out(reg) _,
                            t = out(reg) _,
                            options(nostack),
                        );
                    }
                }
            };
        }
        if LOG == 12 {
            run_asm!("#0xfff", "#12");
        } else {
            run_asm!("#0x7ff", "#11");
        }
        xs = [x0, x1, x2, x3];
        let _ = op;
        (dp as usize) - (digits.as_ptr() as usize)
    };

    #[cfg(not(target_arch = "aarch64"))]
    let mut at = {
        let mask = (m - 1) as u32;
        let mut at = 0usize;
        while k + 16 <= n && at + 32 <= digits.len() {
            for _ in 0..4 {
                let mut y = [0; 4];
                for j in 0..4 {
                    let x = xs[j];
                    let e = tab[(x & mask) as usize];
                    unsafe { *out_ptr.add(k + j) = e as u8 };
                    y[j] = (x >> LOG) * ((e >> 8) & 0xfff) + (e >> 20);
                }
                for j in 0..4 {
                    let w =
                        unsafe { std::ptr::read_unaligned(digits.as_ptr().add(at).cast::<u16>()) }
                            .to_le() as u32;
                    let small = y[j] < L;
                    xs[j] = if small { (y[j] << 16) + w } else { y[j] };
                    at += 2 * small as usize
                }
                k += 4;
            }
        }
        at
    };

    let mask = (m - 1) as u32;
    states = xs;
    for i in k..n {
        let x = states[i & 3];
        let e = tab[(x & mask) as usize];
        let mut y = (x >> LOG) * ((e >> 8) & 0xfff) + (e >> 20);
        if y < L {
            let w = digits.get(at..at + 2).ok_or_else(bad)?;
            at += 2;
            y = (y << 16) + u16::from_le_bytes(w.try_into().unwrap()) as u32
        }
        states[i & 3] = y;
        unsafe { *out_ptr.add(i) = e as u8 };
    }
    if at != digits.len() || states != [L; 4] {
        return Err(bad());
    }
    unsafe { out.set_len(n) };
    Ok(())
}

// ============================================================================
// Mode 11: 4-Lane Interleaved tANS (Finite State Entropy, LOG = 10 or 11)
// - Zero multiplies on encode & decode (~3x faster than rANS at identical ratio)
// - 4 KiB (LOG=10) or 8 KiB (LOG=11) L1d-hot decode table
// - 2-lane interleaved ARM64 inline ASM bulk decoder (4 symbols per refill)
// ============================================================================

#[allow(dead_code)]
#[inline(always)]
fn put_var_u32(out: &mut Vec<u8>, mut v: usize) {
    while v >= 128 {
        out.push((v as u8) | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline(always)]
fn get_var_u32(p: &mut &[u8]) -> Result<usize> {
    let mut v = 0usize;
    let mut shift = 0u32;
    loop {
        let b = take(p, 1)?[0];
        v |= usize::from(b & 127) << shift;
        if b < 128 {
            return Ok(v);
        }
        shift += 7;
        if shift >= 28 {
            return Err(bad());
        }
    }
}

#[allow(dead_code)]
fn normalize_freq<const LOG: u32>(counts: &[u32; 256], n: usize, kl_opt: bool) -> [u32; 256] {
    let m: u32 = 1 << LOG;
    let mut freq = [0u32; 256];
    let mut active = [0u8; 256];
    let mut n_active = 0usize;
    let (mut sum, mut most) = (0u32, 0usize);
    for (i, &c) in counts.iter().enumerate() {
        if c != 0 {
            freq[i] = ((u64::from(c) * u64::from(m) + n as u64 / 2) / n as u64).max(1) as u32;
            sum += freq[i];
            active[n_active] = i as u8;
            n_active += 1;
            if c > counts[most] {
                most = i;
            }
        }
    }
    let active = &active[..n_active];
    if kl_opt && sum.abs_diff(m) > 24 {
        let mut fixed = 0u32;
        let mut var_count = 0u64;
        for &sym in active {
            let i = sym as usize;
            if freq[i] == 1 {
                fixed += 1;
            } else {
                var_count += u64::from(counts[i]);
            }
        }
        if var_count > 0 && m > fixed {
            let avail = u64::from(m - fixed);
            sum = 0;
            for &sym in active {
                let i = sym as usize;
                if freq[i] > 1 {
                    freq[i] = ((u64::from(counts[i]) * avail + var_count / 2) / var_count).max(1)
                        as u32;
                }
                sum += freq[i];
            }
        }
    }
    if kl_opt {
        while sum < m {
            let mut best_i = active[0] as usize;
            let mut best_gain = -1.0f32;
            for &sym in active {
                let i = sym as usize;
                let gain = counts[i] as f32 / (freq[i] as f32 + 0.5);
                if gain > best_gain {
                    best_gain = gain;
                    best_i = i;
                }
            }
            freq[best_i] += 1;
            sum += 1;
        }
        while sum > m {
            let mut best_i = active[0] as usize;
            let mut best_loss = f32::INFINITY;
            for &sym in active {
                let i = sym as usize;
                let f = freq[i];
                if f > 1 {
                    let loss = counts[i] as f32 / (f as f32 - 0.5);
                    if loss < best_loss {
                        best_loss = loss;
                        best_i = i;
                    }
                }
            }
            freq[best_i] -= 1;
            sum -= 1;
        }
    } else if sum <= m {
        freq[most] += m - sum;
    } else {
        while sum > m {
            let mut best_i = most;
            let mut best_f = 0u32;
            for &sym in active {
                let i = sym as usize;
                if freq[i] > best_f {
                    best_f = freq[i];
                    best_i = i;
                }
            }
            let k = (sum - m).min((freq[best_i] / 2).max(1));
            freq[best_i] -= k;
            sum -= k;
        }
    }
    freq
}

#[allow(dead_code)]
fn put_tans<const LOG: u32>(data: &[u8], counts: &[u32; 256], out: &mut Vec<u8>, kl_opt: bool) {
    let m: usize = 1 << LOG;
    let mask = m - 1;
    let step = (m >> 1) + (m >> 3) + 3;
    let n = data.len();
    let freq = normalize_freq::<LOG>(counts, n, kl_opt);

    // Single-pass fused spread + encoder table build (matches decoder 1-loop table build!).
    let mut enc_state = [0u16; 4096];
    let mut pos = 0usize;
    let mut present = [0u8; 32];
    let mut sym_base = [0u16; 256];
    let mut nb_hi = [0u8; 256];
    let mut nb_lo = [0u8; 256];
    let mut thresh = [0u16; 256];
    let mut acc_base = 0usize;
    for s in 0..256 {
        let f = freq[s] as usize;
        if f != 0 {
            present[s >> 3] |= 1u8 << (s & 7);
            sym_base[s] = acc_base as u16;
            let k = f.ilog2();
            let hi = LOG - k;
            nb_hi[s] = hi as u8;
            nb_lo[s] = (hi - 1) as u8;
            thresh[s] = ((f << hi) - m) as u16;
            for j in 0..f {
                enc_state[acc_base + j] = pos as u16;
                pos = (pos + step) & mask;
            }
            acc_base += f;
        }
    }

    let start = out.len();
    let last_byte = (0..32).rev().find(|&b| present[b] != 0).unwrap_or(0);
    let log_code = (LOG - 9) as u8;
    out.push(11);
    out.push((last_byte as u8) | (log_code << 5));
    out.extend_from_slice(&present[..=last_byte]);
    for &f in &freq {
        if f != 0 {
            let v = f - 1;
            if v < 128 {
                out.push(v as u8);
            } else {
                out.push((v as u8) | 128);
                out.push((v >> 7) as u8);
            }
        }
    }

    let qstep = n.div_ceil(4);
    let states_pos = out.len();
    out.extend_from_slice(&[0u8; 8]);

    thread_local! {
        static TANS_LANE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut init_states = [0u16; 4];
    TANS_LANE.with_borrow_mut(|lbuf| {
        for j in 0..4 {
            let a = (j * qstep).min(n);
            let b = ((j + 1) * qstep).min(n);
            if a == b {
                init_states[j] = 0;
                put_var_u32(out, 0);
                continue;
            }
            lbuf.clear();
            let cap_need = (b - a) * 2 + 32;
            if lbuf.capacity() < cap_need {
                lbuf.reserve(cap_need - lbuf.len());
            }
            let mut dst_p = lbuf.as_mut_ptr();
            let mut state = 0usize;
            let mut acc = 0u64;
            let mut used = 0u32;
            let dptr = data.as_ptr();
            let mut idx = b;
            while idx > a {
                idx -= 1;
                let s = unsafe { *dptr.add(idx) } as usize;
                let th = unsafe { *thresh.get_unchecked(s) } as usize;
                let nb = if state < th {
                    unsafe { *nb_lo.get_unchecked(s) }
                } else {
                    unsafe { *nb_hi.get_unchecked(s) }
                };
                if nb != 0 {
                    let bits = (state as u64) & ((1u64 << nb) - 1);
                    acc |= bits << used;
                    used += u32::from(nb);
                    if used >= 32 {
                        unsafe {
                            dst_p.cast::<u32>().write_unaligned((acc as u32).to_le());
                            dst_p = dst_p.add(4);
                        }
                        acc >>= 32;
                        used -= 32;
                    }
                }
                let x = (state + m) >> nb;
                let base_i = unsafe { *sym_base.get_unchecked(s) } as usize;
                let f = unsafe { *freq.get_unchecked(s) } as usize;
                state = unsafe { *enc_state.get_unchecked(base_i + (x - f)) } as usize;
            }
            // Sentinel `1` bit marks exact MSB start for the backward MSB-first decoder.
            acc |= 1u64 << used;
            used += 1;
            while used > 0 {
                unsafe {
                    *dst_p = acc as u8;
                    dst_p = dst_p.add(1);
                }
                acc >>= 8;
                used = used.saturating_sub(8);
            }
            let llen = (dst_p as usize) - (lbuf.as_ptr() as usize);
            unsafe { lbuf.set_len(llen) };
            init_states[j] = state as u16;
            put_var_u32(out, llen);
            out.extend_from_slice(lbuf);
        }
    });
    for (j, &st) in init_states.iter().enumerate() {
        out[states_pos + j * 2..states_pos + j * 2 + 2].copy_from_slice(&st.to_le_bytes());
    }
    if out.len() - start > n {
        out.truncate(start);
        out.push(0);
        out.extend_from_slice(data);
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
unsafe fn decode_tans_quad_asm(
    tab: *const u32,
    cnt: usize,
    ptrs: &mut [usize; 8], // [p0, p1, p2, p3, o0, o1, o2, o3]
    states: &mut [usize; 4],
    doff: &mut [usize; 4],
) {
    let mut s0 = states[0];
    let mut s1 = states[1];
    let mut s2 = states[2];
    let mut s3 = states[3];
    let mut dpack = (doff[0] as u64)
        | ((doff[1] as u64) << 16)
        | ((doff[2] as u64) << 32)
        | ((doff[3] as u64) << 48);
    let ap = ptrs.as_mut_ptr();
    unsafe {
        core::arch::asm!(
            "2:",
            // Load p0..p3 and refill 64-bit MSB-aligned bit buffers bb0..bb3
            "ldp {e0}, {e1}, [{ap}, #0]",
            "ldur {bb0}, [{e0}, #-8]",
            "ldur {bb1}, [{e1}, #-8]",
            "ldp {n0}, {n1}, [{ap}, #16]",
            "ldur {bb2}, [{n0}, #-8]",
            "ldur {bb3}, [{n1}, #-8]",
            "and {t0}, {dp}, #7",
            "ubfx {t1}, {dp}, #16, #3",
            "lsl {bb0}, {bb0}, {t0}",
            "lsl {bb1}, {bb1}, {t1}",
            "ubfx {t0}, {dp}, #32, #3",
            "ubfx {t1}, {dp}, #48, #3",
            "lsl {bb2}, {bb2}, {t0}",
            "lsl {bb3}, {bb3}, {t1}",

            // === Symbol 0 across all 4 lanes (4-way parallel table loads!) ===
            "ldr {e0:w}, [{tab}, {s0}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s1}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s0}, {bb0}, #1",
            "lsr {s1}, {bb1}, #1",
            "lsr {s0}, {s0}, {t0}",
            "lsr {s1}, {s1}, {t1}",
            "add {s0:w}, {s0:w}, {e0:w}, lsr #18",
            "add {s1:w}, {s1:w}, {e1:w}, lsr #18",
            "lsl {bb0}, {bb0}, {n0}",
            "lsl {bb1}, {bb1}, {n1}",
            "add {dp}, {dp}, {n0}",
            "add {dp}, {dp}, {n1}, lsl #16",
            "and {w0:w}, {e0:w}, #0xff",
            "and {w1:w}, {e1:w}, #0xff",

            "ldr {e0:w}, [{tab}, {s2}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s3}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s2}, {bb2}, #1",
            "lsr {s3}, {bb3}, #1",
            "lsr {s2}, {s2}, {t0}",
            "lsr {s3}, {s3}, {t1}",
            "add {s2:w}, {s2:w}, {e0:w}, lsr #18",
            "add {s3:w}, {s3:w}, {e1:w}, lsr #18",
            "lsl {bb2}, {bb2}, {n0}",
            "lsl {bb3}, {bb3}, {n1}",
            "add {dp}, {dp}, {n0}, lsl #32",
            "add {dp}, {dp}, {n1}, lsl #48",
            "and {w2:w}, {e0:w}, #0xff",
            "and {w3:w}, {e1:w}, #0xff",

            // === Symbol 1 across all 4 lanes ===
            "ldr {e0:w}, [{tab}, {s0}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s1}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s0}, {bb0}, #1",
            "lsr {s1}, {bb1}, #1",
            "lsr {s0}, {s0}, {t0}",
            "lsr {s1}, {s1}, {t1}",
            "add {s0:w}, {s0:w}, {e0:w}, lsr #18",
            "add {s1:w}, {s1:w}, {e1:w}, lsr #18",
            "lsl {bb0}, {bb0}, {n0}",
            "lsl {bb1}, {bb1}, {n1}",
            "add {dp}, {dp}, {n0}",
            "add {dp}, {dp}, {n1}, lsl #16",
            "bfi {w0:w}, {e0:w}, #8, #8",
            "bfi {w1:w}, {e1:w}, #8, #8",

            "ldr {e0:w}, [{tab}, {s2}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s3}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s2}, {bb2}, #1",
            "lsr {s3}, {bb3}, #1",
            "lsr {s2}, {s2}, {t0}",
            "lsr {s3}, {s3}, {t1}",
            "add {s2:w}, {s2:w}, {e0:w}, lsr #18",
            "add {s3:w}, {s3:w}, {e1:w}, lsr #18",
            "lsl {bb2}, {bb2}, {n0}",
            "lsl {bb3}, {bb3}, {n1}",
            "add {dp}, {dp}, {n0}, lsl #32",
            "add {dp}, {dp}, {n1}, lsl #48",
            "bfi {w2:w}, {e0:w}, #8, #8",
            "bfi {w3:w}, {e1:w}, #8, #8",

            // === Symbol 2 across all 4 lanes ===
            "ldr {e0:w}, [{tab}, {s0}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s1}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s0}, {bb0}, #1",
            "lsr {s1}, {bb1}, #1",
            "lsr {s0}, {s0}, {t0}",
            "lsr {s1}, {s1}, {t1}",
            "add {s0:w}, {s0:w}, {e0:w}, lsr #18",
            "add {s1:w}, {s1:w}, {e1:w}, lsr #18",
            "lsl {bb0}, {bb0}, {n0}",
            "lsl {bb1}, {bb1}, {n1}",
            "add {dp}, {dp}, {n0}",
            "add {dp}, {dp}, {n1}, lsl #16",
            "bfi {w0:w}, {e0:w}, #16, #8",
            "bfi {w1:w}, {e1:w}, #16, #8",

            "ldr {e0:w}, [{tab}, {s2}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s3}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s2}, {bb2}, #1",
            "lsr {s3}, {bb3}, #1",
            "lsr {s2}, {s2}, {t0}",
            "lsr {s3}, {s3}, {t1}",
            "add {s2:w}, {s2:w}, {e0:w}, lsr #18",
            "add {s3:w}, {s3:w}, {e1:w}, lsr #18",
            "lsl {bb2}, {bb2}, {n0}",
            "lsl {bb3}, {bb3}, {n1}",
            "add {dp}, {dp}, {n0}, lsl #32",
            "add {dp}, {dp}, {n1}, lsl #48",
            "bfi {w2:w}, {e0:w}, #16, #8",
            "bfi {w3:w}, {e1:w}, #16, #8",

            // === Symbol 3 across all 4 lanes ===
            "ldr {e0:w}, [{tab}, {s0}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s1}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s0}, {bb0}, #1",
            "lsr {s1}, {bb1}, #1",
            "lsr {s0}, {s0}, {t0}",
            "lsr {s1}, {s1}, {t1}",
            "add {s0:w}, {s0:w}, {e0:w}, lsr #18",
            "add {s1:w}, {s1:w}, {e1:w}, lsr #18",
            "add {dp}, {dp}, {n0}",
            "add {dp}, {dp}, {n1}, lsl #16",
            "bfi {w0:w}, {e0:w}, #24, #8",
            "bfi {w1:w}, {e1:w}, #24, #8",

            "ldr {e0:w}, [{tab}, {s2}, lsl #2]",
            "ldr {e1:w}, [{tab}, {s3}, lsl #2]",
            "ubfx {n0}, {e0}, #8, #4",
            "ubfx {n1}, {e1}, #8, #4",
            "ubfx {t0}, {e0}, #12, #6",
            "ubfx {t1}, {e1}, #12, #6",
            "lsr {s2}, {bb2}, #1",
            "lsr {s3}, {bb3}, #1",
            "lsr {s2}, {s2}, {t0}",
            "lsr {s3}, {s3}, {t1}",
            "add {s2:w}, {s2:w}, {e0:w}, lsr #18",
            "add {s3:w}, {s3:w}, {e1:w}, lsr #18",
            "add {dp}, {dp}, {n0}, lsl #32",
            "add {dp}, {dp}, {n1}, lsl #48",
            "bfi {w2:w}, {e0:w}, #24, #8",
            "bfi {w3:w}, {e1:w}, #24, #8",

            // Store 16 output bytes (4 lanes x 4 bytes) and advance o0..o3
            "ldp {e0}, {e1}, [{ap}, #32]",
            "str {w0:w}, [{e0}], #4",
            "str {w1:w}, [{e1}], #4",
            "stp {e0}, {e1}, [{ap}, #32]",
            "ldp {e0}, {e1}, [{ap}, #48]",
            "str {w2:w}, [{e0}], #4",
            "str {w3:w}, [{e1}], #4",
            "stp {e0}, {e1}, [{ap}, #48]",

            // Advance p0..p3 backwards by consumed bytes and mask all 4 bit offsets in 1 op!
            "ldp {e0}, {e1}, [{ap}, #0]",
            "ubfx {t0}, {dp}, #3, #4",
            "ubfx {t1}, {dp}, #19, #4",
            "sub {e0}, {e0}, {t0}",
            "sub {e1}, {e1}, {t1}",
            "stp {e0}, {e1}, [{ap}, #0]",
            "ldp {e0}, {e1}, [{ap}, #16]",
            "ubfx {t0}, {dp}, #35, #4",
            "ubfx {t1}, {dp}, #51, #4",
            "sub {e0}, {e0}, {t0}",
            "sub {e1}, {e1}, {t1}",
            "stp {e0}, {e1}, [{ap}, #16]",
            "and {dp}, {dp}, #0x0007000700070007",

            "subs {cnt}, {cnt}, #1",
            "b.ne 2b",
            tab = in(reg) tab,
            cnt = inout(reg) cnt => _,
            ap = in(reg) ap,
            dp = inout(reg) dpack,
            s0 = inout(reg) s0,
            s1 = inout(reg) s1,
            s2 = inout(reg) s2,
            s3 = inout(reg) s3,
            bb0 = out(reg) _,
            bb1 = out(reg) _,
            bb2 = out(reg) _,
            bb3 = out(reg) _,
            w0 = out(reg) _,
            w1 = out(reg) _,
            w2 = out(reg) _,
            w3 = out(reg) _,
            e0 = out(reg) _,
            e1 = out(reg) _,
            n0 = out(reg) _,
            n1 = out(reg) _,
            t0 = out(reg) _,
            t1 = out(reg) _,
            options(nostack),
        );
    }
    states[0] = s0;
    states[1] = s1;
    states[2] = s2;
    states[3] = s3;
    doff[0] = (dpack & 7) as usize;
    doff[1] = ((dpack >> 16) & 7) as usize;
    doff[2] = ((dpack >> 32) & 7) as usize;
    doff[3] = ((dpack >> 48) & 7) as usize;
}

fn decode_tans_into(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    let hdr = take(p, 1)?[0];
    let log_code = u32::from((hdr >> 5) & 3);
    let log: u32 = 9 + log_code;
    let last_byte = usize::from(hdr & 31);
    let m: usize = 1 << log;
    let mask = m - 1;
    let step = (m >> 1) + (m >> 3) + 3;
    let max_b1 = 1usize << (log - 7);
    let present = take(p, last_byte + 1)?;

    // Single-pass fused spread + decode table build (zero sym_tab, zero next_x, zero inner ilog2!):
    // [0..8] = sym, [8..12] = nb (0..=12), [12..18] = 63 - nb (51..=63), [18..30] = new_base (0..=4095).
    let mut tab_uninit = std::mem::MaybeUninit::<[u32; 4096]>::uninit();
    let tptr = tab_uninit.as_mut_ptr().cast::<u32>();
    let mut pos = 0usize;
    let mut sum = 0usize;
    for (bi, &pm) in present.iter().enumerate() {
        let mut mm = pm;
        while mm != 0 {
            let bit = mm.trailing_zeros() as usize;
            mm &= mm - 1;
            let c = bi * 8 + bit;
            let b0 = take(p, 1)?[0] as usize;
            let v = if b0 < 128 {
                b0
            } else {
                let b1 = take(p, 1)?[0] as usize;
                if b1 >= max_b1 {
                    return Err(bad());
                }
                (b0 & 127) | (b1 << 7)
            };
            let f = v + 1;
            if sum + f > m {
                return Err(bad());
            }
            sum += f;
            let k = f.ilog2();
            let hi = log - k;
            let split = (1usize << (k + 1)) - f;
            let mut e = (c as u32) | (hi << 8) | ((63 - hi) << 12) | ((((f << hi) - m) as u32) << 18);
            let de = (1u32 << hi) << 18;
            for _ in 0..split {
                unsafe { tptr.add(pos).write(e) };
                e += de;
                pos = (pos + step) & mask;
            }
            if f > split {
                let lo = hi - 1;
                let mut e2 = (c as u32) | (lo << 8) | ((63 - lo) << 12);
                let de2 = (1u32 << lo) << 18;
                for _ in split..f {
                    unsafe { tptr.add(pos).write(e2) };
                    e2 += de2;
                    pos = (pos + step) & mask;
                }
            }
        }
    }
    if sum != m {
        return Err(bad());
    }
    let tab: &[u32] = unsafe { std::slice::from_raw_parts(tptr, m) };

    let mut states = [0usize; 4];
    let sb = take(p, 8)?;
    for j in 0..4 {
        let st = u16::from_le_bytes([sb[j * 2], sb[j * 2 + 1]]) as usize;
        if st >= m {
            return Err(bad());
        }
        states[j] = st;
    }
    let mut lanes: [&[u8]; 4] = [&[]; 4];
    for slot in &mut lanes {
        let llen = get_var_u32(p)?;
        *slot = take(p, llen)?;
    }

    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();
    let qstep = n.div_ceil(4);
    let mut pos_j = [0usize; 4];
    let mut end_j = [0usize; 4];
    let mut ptr_j = [std::ptr::null::<u8>(); 4];
    let mut doff_j = [0usize; 4];
    for j in 0..4 {
        pos_j[j] = (j * qstep).min(n);
        end_j[j] = ((j + 1) * qstep).min(n);
        if pos_j[j] == end_j[j] {
            if !lanes[j].is_empty() || states[j] != 0 {
                return Err(bad());
            }
            ptr_j[j] = lanes[j].as_ptr();
            continue;
        }
        let &top = lanes[j].last().ok_or_else(bad)?;
        if top == 0 {
            return Err(bad());
        }
        let mut bo = top.leading_zeros() as usize + 1;
        let mut endp = unsafe { lanes[j].as_ptr().add(lanes[j].len()) };
        if bo == 8 {
            endp = unsafe { endp.sub(1) };
            bo = 0;
        }
        ptr_j[j] = endp;
        doff_j[j] = bo;
    }

    #[cfg(target_arch = "aarch64")]
    {
        let mut ptrs = [
            ptr_j[0] as usize,
            ptr_j[1] as usize,
            ptr_j[2] as usize,
            ptr_j[3] as usize,
            unsafe { out_ptr.add(pos_j[0]) } as usize,
            unsafe { out_ptr.add(pos_j[1]) } as usize,
            unsafe { out_ptr.add(pos_j[2]) } as usize,
            unsafe { out_ptr.add(pos_j[3]) } as usize,
        ];
        let bases = [
            lanes[0].as_ptr() as usize,
            lanes[1].as_ptr() as usize,
            lanes[2].as_ptr() as usize,
            lanes[3].as_ptr() as usize,
        ];
        loop {
            let rem_sym = (0..4)
                .map(|j| (end_j[j] - pos_j[j]) / 4)
                .min()
                .unwrap_or(0);
            if rem_sym == 0 {
                break;
            }
            let min_rem = (0..4)
                .map(|j| ptrs[j].saturating_sub(bases[j]))
                .min()
                .unwrap_or(0);
            let k = (min_rem.saturating_sub(2) / 6).min(rem_sym);
            if k == 0 {
                break;
            }
            unsafe {
                decode_tans_quad_asm(tab.as_ptr(), k, &mut ptrs, &mut states, &mut doff_j);
            }
            for j in 0..4 {
                pos_j[j] += k * 4;
            }
        }
        for j in 0..4 {
            ptr_j[j] = ptrs[j] as *const u8;
        }
    }

    // Exact bounds-checked tail for all remaining symbols in each lane (and portable fallback).
    for j in 0..4 {
        if pos_j[j] == end_j[j] {
            if !lanes[j].is_empty() {
                let rem_bytes = (ptr_j[j] as usize) - (lanes[j].as_ptr() as usize);
                if rem_bytes * 8 != doff_j[j] || states[j] != 0 {
                    return Err(bad());
                }
            }
            continue;
        }
        let base = lanes[j].as_ptr() as usize;
        let rem_bytes = (ptr_j[j] as usize).checked_sub(base).ok_or_else(bad)?;
        let mut rem_bits = rem_bytes
            .checked_mul(8)
            .and_then(|v| v.checked_sub(doff_j[j]))
            .ok_or_else(bad)?;
        let mut st = states[j];
        let src = lanes[j];
        for at in pos_j[j]..end_j[j] {
            let e = tab[st];
            let sym = e as u8;
            let nb = ((e >> 8) & 15) as usize;
            let b = (e >> 18) as usize;
            if nb > rem_bits {
                return Err(bad());
            }
            let val = if nb == 0 {
                0usize
            } else {
                let lo = rem_bits - nb;
                let byte_i = lo >> 3;
                let bit_i = lo & 7;
                let mut raw = u32::from(src[byte_i]);
                if byte_i + 1 < src.len() {
                    raw |= u32::from(src[byte_i + 1]) << 8;
                }
                if byte_i + 2 < src.len() {
                    raw |= u32::from(src[byte_i + 2]) << 16;
                }
                ((raw >> bit_i) & ((1u32 << nb) - 1)) as usize
            };
            rem_bits -= nb;
            st = b + val;
            unsafe { *out_ptr.add(at) = sym };
        }
        if rem_bits != 0 || st != 0 {
            return Err(bad());
        }
    }
    unsafe { out.set_len(n) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tans_mode11_roundtrip_skewed_and_corrupt_rejection() {
        // 1. Extreme skew (>80% single symbol -> exercises nb == 0 branch!)
        let mut skewed = vec![0u8; 20_000];
        for i in (0..skewed.len()).step_by(7) {
            skewed[i] = ((i * 13) % 19 + 1) as u8;
        }
        // 2. Large multi-symbol (>16 KiB -> exercises LOG = 11!)
        let mut big = Vec::with_capacity(40_000);
        for i in 0..40_000usize {
            let v = match i % 10 {
                0..=3 => b'a',
                4..=5 => b'e',
                6 => b' ',
                _ => ((i.wrapping_mul(37) ^ (i >> 3)) & 0xff) as u8,
            };
            big.push(v);
        }
        // 3. Small 267-byte odd length
        let small: Vec<u8> = (0..267).map(|i| (i % 5) as u8).collect();
        // 4. High-entropy near-random data (tests >1.0 B/sym worst-case lane buffer sizing!)
        let mut x = 0x1234_5678u32;
        let high_ent: Vec<u8> = (0..12_000)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 24) as u8
            })
            .collect();
        let mut wire_he = Vec::new();
        put_config(&high_ent, &mut wire_he, 1.5, 2, (0, 0));
        let mut p_he = wire_he.as_slice();
        let mut out_he = Vec::new();
        assert_eq!(&get_into(&mut p_he, high_ent.len(), &mut out_he).unwrap()[..], &high_ent[..]);

        for data in [&skewed[..], &big[..], &small[..]] {
            let mut wire = Vec::new();
            wire.extend((data.len() as u32).to_le_bytes());
            let counts = fast_counts(data);
            if data.len() > 25_000 {
                put_tans::<12>(data, &counts, &mut wire, true);
            } else if data.len() < 1000 {
                put_tans::<9>(data, &counts, &mut wire, false);
            } else {
                put_tans::<11>(data, &counts, &mut wire, true);
            }
            assert_eq!(wire[4], 11, "expected Mode 11 tANS for len={}", data.len());
            let mut p = wire.as_slice();
            let mut out = Vec::new();
            let dec = get_into(&mut p, data.len(), &mut out).unwrap();
            assert_eq!(&dec[..], data);
            assert!(p.is_empty());

            // Truncation & corrupt sentinel rejection
            let mut p_trunc = &wire[..wire.len() - 1];
            assert!(get_into(&mut p_trunc, data.len(), &mut out).is_err());
            let mut zero_sent = wire.clone();
            let last = zero_sent.len() - 1;
            zero_sent[last] = 0;
            let mut p_flip = zero_sent.as_slice();
            assert!(get_into(&mut p_flip, data.len(), &mut out).is_err());
        }
    }
}
