// Learn a small set of conditional byte alphabets. A single ordinary entropy
// stream contains ranks; each decoder lookup emits a byte and the state for
// the next lookup. Eight independent segments hide that dependency.
use crate::{Result, ans, bad, take};
fn spans(n: usize, lane: usize) -> (usize, usize) {
    (
        lane * (n / 8),
        if lane == 7 { n } else { (lane + 1) * (n / 8) },
    )
}
fn ranked(count: &[u32]) -> Vec<u8> {
    let mut ids = (0..=255).collect::<Vec<_>>();
    ids.sort_unstable_by_key(|&x| (std::cmp::Reverse(count[x as usize]), x));
    ids
}
pub(crate) fn candidate(data: &[u8], external: Option<&[u8]>) -> Vec<u8> {
    let n = data.len();
    let mut global = [0u32; 256];
    let mut keyct = [0u32; 256];
    for &b in data {
        global[b as usize] += 1;
    }
    for &b in external.unwrap_or(data) {
        keyct[b as usize] += 1;
    }
    let mut keys = ranked(&keyct);
    keys.truncate(if n >= 200000 {
        31
    } else if n >= 44000 {
        15
    } else if n >= 6000 {
        7
    } else {
        3
    });
    let rows = keys.len() + 1;
    let k = if n >= 90000 {
        64
    } else if n >= 16000 {
        32
    } else if n >= 6000 {
        24
    } else {
        16
    };
    let mut class = [0u8; 256];
    for (i, &b) in keys.iter().enumerate() {
        class[b as usize] = (i + 1) as u8;
    }
    let mut counts = vec![[0u32; 256]; rows];
    let process = |v: &mut dyn FnMut(usize, usize, u8)| {
        for lane in 0..8 {
            let (a, b) = spans(n, lane);
            let mut prev = 0;
            for (j, &x) in data[a..b].iter().enumerate() {
                let ctx = external.map_or(prev, |t| t[a + j]);
                v(a + j, class[ctx as usize] as usize, x);
                prev = x;
            }
        }
    };
    process(&mut |_, c, v| counts[c][v as usize] += 1);
    let base = ranked(&global);
    let mut wire = Vec::new();
    wire.extend((n as u32).to_le_bytes());
    wire.extend([
        if external.is_some() { 23 } else { 22 },
        (rows - 1) as u8,
        k as u8,
    ]);
    wire.extend(keys);
    wire.extend(&base);
    let mut enc = vec![[0u8; 256]; rows];
    for (c, ct) in counts.iter().enumerate() {
        let sort = ranked(ct);
        let mut used = [false; 256];
        for (r, &s) in sort[..k].iter().enumerate() {
            used[s as usize] = true;
            enc[c][s as usize] = r as u8;
            wire.push(s);
        }
        let mut rank = k;
        for &s in &base {
            if !used[s as usize] {
                enc[c][s as usize] = rank as u8;
                rank += 1;
            }
        }
    }
    let mut ranks = vec![0; n];
    process(&mut |i, c, v| ranks[i] = enc[c][v as usize]);
    ans::put_optimal(&ranks, &mut wire);
    wire
}
/// Compact order-1 conditional coding (Mode 24 internal, Mode 25 external):
/// Stores ONLY active base symbols (`n_base` instead of 256) and per-row active top-k
/// (`row_k <= k`), cutting header overhead by 4-6x while using the exact same 8-lane LUT decoder!
/// Fast entropy early-exit skips `ans::put_optimal` whenever ranks + header cannot beat `max_wire`.
pub(crate) fn candidate_compact(
    data: &[u8],
    external: Option<&[u8]>,
    max_wire: usize,
) -> Option<Vec<u8>> {
    let n = data.len();
    let mut global = [0u32; 256];
    let mut keyct = [0u32; 256];
    for &b in data {
        global[b as usize] += 1;
    }
    for &b in external.unwrap_or(data) {
        keyct[b as usize] += 1;
    }
    let mut base: Vec<u8> = (0..=255u8).filter(|&x| global[x as usize] > 0).collect();
    if base.is_empty() {
        return None;
    }
    base.sort_unstable_by_key(|&x| (std::cmp::Reverse(global[x as usize]), x));
    let n_base = base.len();
    let mut keys: Vec<u8> = (0..=255u8).filter(|&x| keyct[x as usize] > 0).collect();
    keys.sort_unstable_by_key(|&x| (std::cmp::Reverse(keyct[x as usize]), x));
    let max_keys = if n >= 160_000 {
        31
    } else if n >= 8_000 {
        15
    } else {
        11
    };
    keys.truncate(max_keys.min(keys.len().saturating_sub(1)));
    let rows = keys.len() + 1;
    let max_k = if n >= 160_000 {
        28
    } else if n >= 32_000 {
        20
    } else if n >= 8_000 {
        14
    } else {
        10
    }
    .min(n_base);
    let mut class = [0u8; 256];
    for (i, &b) in keys.iter().enumerate() {
        class[b as usize] = (i + 1) as u8;
    }
    let mut counts = vec![[0u32; 256]; rows];
    if let Some(ext) = external {
        for j in 0..n {
            let c = class[ext[j] as usize] as usize;
            counts[c][data[j] as usize] += 1;
        }
    } else {
        for lane in 0..8 {
            let (a, b) = spans(n, lane);
            let mut prev = 0u8;
            for &x in &data[a..b] {
                counts[class[prev as usize] as usize][x as usize] += 1;
                prev = x;
            }
        }
    }
    let mut wire = Vec::with_capacity(n / 2 + 512);
    wire.extend((n as u32).to_le_bytes());
    wire.extend([
        if external.is_some() { 25 } else { 24 },
        (rows - 1) as u8,
        (n_base - 1) as u8,
    ]);
    wire.extend(&keys);
    wire.extend(&base);
    let mut enc = vec![[0u8; 256]; rows];
    for (c, ct) in counts.iter().enumerate() {
        let mut active: Vec<u8> = base.iter().copied().filter(|&s| ct[s as usize] > 0).collect();
        active.sort_unstable_by_key(|&x| (std::cmp::Reverse(ct[x as usize]), x));
        let mut rk = active.len().min(max_k);
        // Trim trailing symbols that already match the base order (avoid paying header bytes for no gain).
        while rk > 0 {
            let s = active[rk - 1];
            let mut base_rank = 0usize;
            for &b in &base {
                if b == s {
                    break;
                }
                base_rank += 1;
            }
            if base_rank < rk && ct[s as usize] < 4 {
                rk -= 1;
            } else {
                break;
            }
        }
        wire.push(rk as u8);
        let mut used = [false; 256];
        for (r, &s) in active[..rk].iter().enumerate() {
            used[s as usize] = true;
            enc[c][s as usize] = r as u8;
            wire.push(s);
        }
        let mut rank = rk;
        for &s in &base {
            if !used[s as usize] {
                enc[c][s as usize] = rank as u8;
                rank += 1;
            }
        }
    }
    let mut ranks = vec![0u8; n];
    if let Some(ext) = external {
        for j in 0..n {
            ranks[j] = enc[class[ext[j] as usize] as usize][data[j] as usize];
        }
    } else {
        for lane in 0..8 {
            let (a, b) = spans(n, lane);
            let mut prev = 0u8;
            for j in a..b {
                let x = data[j];
                ranks[j] = enc[class[prev as usize] as usize][x as usize];
                prev = x;
            }
        }
    }
    if max_wire != usize::MAX {
        let lb = wire.len() + (ans::entropy_bits(&ranks) / 8.0) as usize + 24;
        if lb >= max_wire {
            return None;
        }
    }
    ans::put_optimal(&ranks, &mut wire);
    (wire.len() < max_wire).then_some(wire)
}

pub(crate) fn get(p: &mut &[u8], n: usize, external: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    get_into(p, n, external, &mut out)?;
    Ok(out)
}

pub(crate) fn get_into(
    p: &mut &[u8],
    n: usize,
    external: Option<&[u8]>,
    out: &mut Vec<u8>,
) -> Result<()> {
    get_common(p, n, external, false, out)
}

pub(crate) fn get_compact_into(
    p: &mut &[u8],
    n: usize,
    external: Option<&[u8]>,
    out: &mut Vec<u8>,
) -> Result<()> {
    get_common(p, n, external, true, out)
}

fn get_common(
    p: &mut &[u8],
    n: usize,
    external: Option<&[u8]>,
    compact: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    let f = take(p, 2)?;
    let rows = 1 + f[0] as usize;
    let (fixed_k, n_base) = if compact {
        (0usize, 1 + f[1] as usize)
    } else {
        let k = f[1] as usize;
        if k == 0 || k > 64 {
            return Err(bad());
        }
        (k, 256usize)
    };
    if rows > 32 || external.is_some_and(|v| v.len() != n) {
        return Err(bad());
    }
    let mut class = [0usize; 256];
    for (i, &s) in take(p, rows - 1)?.iter().enumerate() {
        if class[s as usize] != 0 {
            return Err(bad());
        }
        class[s as usize] = (i + 1) << 8;
    }
    let base = take(p, n_base)?;
    let mut base_lut = [0u16; 256];
    let mut unique = [0u64; 4];
    for (idx, &s) in base.iter().enumerate() {
        let su = s as usize;
        let word = &mut unique[su >> 6];
        let bit = 1u64 << (su & 63);
        if *word & bit != 0 {
            return Err(bad());
        }
        *word |= bit;
        base_lut[idx] = (class[su] | su) as u16;
    }
    let mut lut_buf = std::mem::MaybeUninit::<[u16; 32 * 256]>::uninit();
    let lptr = lut_buf.as_mut_ptr().cast::<u16>();
    for row_i in 0..rows {
        let k = if compact {
            let rk = take(p, 1)?[0] as usize;
            if rk > n_base || rk > 64 {
                return Err(bad());
            }
            rk
        } else {
            fixed_k
        };
        let mut used = [0u64; 4];
        let top = take(p, k)?;
        let row_ptr = unsafe { lptr.add(row_i * 256) };
        for (r, &s) in top.iter().enumerate() {
            let su = s as usize;
            let word = &mut used[su >> 6];
            let bit = 1u64 << (su & 63);
            if *word & bit != 0 || (compact && ((unique[su >> 6] >> (su & 63)) & 1) == 0) {
                return Err(bad());
            }
            *word |= bit;
            unsafe { *row_ptr.add(r) = (class[su] | su) as u16 };
        }
        let mut j = k;
        for (idx, &s) in base.iter().enumerate() {
            let su = s as usize;
            if (used[su >> 6] >> (su & 63)) & 1 == 0 {
                unsafe { *row_ptr.add(j) = base_lut[idx] };
                j += 1;
            }
        }
        debug_assert_eq!(j, n_base);
    }
    if !matches!(p.get(4), Some(0 | 1 | 2 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11)) {
        return Err(bad());
    }
    static CTX_RANKS: crate::Pool<Vec<u8>> = crate::Pool::new();
    CTX_RANKS.with(Vec::new, |rank_buf| {
    let ranks = ans::get_into(p, n, rank_buf)?;
    if ranks.len() != n {
        return Err(bad());
    }
    if compact && n_base < 256 {
        let max_r = (n_base - 1) as u8;
        #[cfg(target_arch = "aarch64")]
        {
            use std::arch::aarch64::*;
            unsafe {
                let mut hi = vdupq_n_u8(0);
                let mut i = 0usize;
                let rp = ranks.as_ptr();
                while i + 16 <= n {
                    hi = vmaxq_u8(hi, vld1q_u8(rp.add(i)));
                    i += 16;
                }
                if vmaxvq_u8(hi) > max_r {
                    return Err(bad());
                }
                while i < n {
                    if *rp.add(i) > max_r {
                        return Err(bad());
                    }
                    i += 1;
                }
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        if ranks.iter().any(|&r| r > max_r) {
            return Err(bad());
        }
    }
    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();
    let rptr = ranks.as_ptr();
    let lptr = lptr as *const u16;
    if let Some(ext) = external {
        let eptr = ext.as_ptr();
        let mut i = 0usize;
        while i + 4 <= n {
            unsafe {
                let c0 = *class.get_unchecked(*eptr.add(i) as usize);
                let c1 = *class.get_unchecked(*eptr.add(i + 1) as usize);
                let c2 = *class.get_unchecked(*eptr.add(i + 2) as usize);
                let c3 = *class.get_unchecked(*eptr.add(i + 3) as usize);
                let r0 = *rptr.add(i) as usize;
                let r1 = *rptr.add(i + 1) as usize;
                let r2 = *rptr.add(i + 2) as usize;
                let r3 = *rptr.add(i + 3) as usize;
                *out_ptr.add(i) = *lptr.add(c0 | r0) as u8;
                *out_ptr.add(i + 1) = *lptr.add(c1 | r1) as u8;
                *out_ptr.add(i + 2) = *lptr.add(c2 | r2) as u8;
                *out_ptr.add(i + 3) = *lptr.add(c3 | r3) as u8;
            }
            i += 4;
        }
        while i < n {
            unsafe {
                let c = *class.get_unchecked(*eptr.add(i) as usize);
                let r = *rptr.add(i) as usize;
                *out_ptr.add(i) = *lptr.add(c | r) as u8;
            }
            i += 1;
        }
    } else {
        let stride = n / 8;
        let init = class[0];
        let mut s0 = init;
        let mut s1 = init;
        let mut s2 = init;
        let mut s3 = init;
        let mut s4 = init;
        let mut s5 = init;
        let mut s6 = init;
        let mut s7 = init;
        unsafe {
            let mut r0 = rptr;
            let mut r1 = rptr.add(stride);
            let mut r2 = rptr.add(stride * 2);
            let mut r3 = rptr.add(stride * 3);
            let mut r4 = rptr.add(stride * 4);
            let mut r5 = rptr.add(stride * 5);
            let mut r6 = rptr.add(stride * 6);
            let mut r7 = rptr.add(stride * 7);
            let mut o0 = out_ptr;
            let mut o1 = out_ptr.add(stride);
            let mut o2 = out_ptr.add(stride * 2);
            let mut o3 = out_ptr.add(stride * 3);
            let mut o4 = out_ptr.add(stride * 4);
            let mut o5 = out_ptr.add(stride * 5);
            let mut o6 = out_ptr.add(stride * 6);
            let mut o7 = out_ptr.add(stride * 7);
            for _ in 0..stride {
                let v0 = *lptr.add((s0 & 0xff00) | (*r0 as usize)) as usize;
                let v1 = *lptr.add((s1 & 0xff00) | (*r1 as usize)) as usize;
                let v2 = *lptr.add((s2 & 0xff00) | (*r2 as usize)) as usize;
                let v3 = *lptr.add((s3 & 0xff00) | (*r3 as usize)) as usize;
                let v4 = *lptr.add((s4 & 0xff00) | (*r4 as usize)) as usize;
                let v5 = *lptr.add((s5 & 0xff00) | (*r5 as usize)) as usize;
                let v6 = *lptr.add((s6 & 0xff00) | (*r6 as usize)) as usize;
                let v7 = *lptr.add((s7 & 0xff00) | (*r7 as usize)) as usize;
                *o0 = v0 as u8;
                *o1 = v1 as u8;
                *o2 = v2 as u8;
                *o3 = v3 as u8;
                *o4 = v4 as u8;
                *o5 = v5 as u8;
                *o6 = v6 as u8;
                *o7 = v7 as u8;
                s0 = v0;
                s1 = v1;
                s2 = v2;
                s3 = v3;
                s4 = v4;
                s5 = v5;
                s6 = v6;
                s7 = v7;
                r0 = r0.add(1);
                r1 = r1.add(1);
                r2 = r2.add(1);
                r3 = r3.add(1);
                r4 = r4.add(1);
                r5 = r5.add(1);
                r6 = r6.add(1);
                r7 = r7.add(1);
                o0 = o0.add(1);
                o1 = o1.add(1);
                o2 = o2.add(1);
                o3 = o3.add(1);
                o4 = o4.add(1);
                o5 = o5.add(1);
                o6 = o6.add(1);
                o7 = o7.add(1);
            }
            for at in stride * 8..n {
                let v = *lptr.add((s7 & 0xff00) | (*rptr.add(at) as usize)) as usize;
                s7 = v;
                *out_ptr.add(at) = v as u8;
            }
        }
    }
    unsafe { out.set_len(n) };
    Ok(())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn internal_and_external_alphabets_with_unequal_lanes() {
        let mut rng = 71u32;
        let ctx: Vec<_> = (0..65003)
            .map(|_| {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                (rng >> 28) as u8
            })
            .collect();
        let data: Vec<_> = ctx
            .iter()
            .enumerate()
            .map(|(i, &b)| b.wrapping_mul(23).wrapping_add((i % 3) as u8))
            .collect();
        for c in [None, Some(ctx.as_slice())] {
            let b = candidate(&data, c);
            let mut p = &b[..];
            assert_eq!(&*ans::get_context(&mut p, data.len(), c).unwrap(), &data);
            assert!(p.is_empty());
            assert!(ans::get_context(&mut &b[..b.len() - 1], data.len(), c).is_err());

            let bc = candidate_compact(&data, c, usize::MAX).unwrap();
            let mut pc = &bc[..];
            assert_eq!(&*ans::get_context(&mut pc, data.len(), c).unwrap(), &data);
            assert!(pc.is_empty());
            assert!(ans::get_context(&mut &bc[..bc.len() - 1], data.len(), c).is_err());
        }
    }
}
