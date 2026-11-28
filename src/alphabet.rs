use crate::{Result, bad, take};
fn encode<const B: usize>(s: &[u8], rank: &[u8; 256], out: &mut Vec<u8>) {
    let mut chunks = s.chunks_exact(8);
    for g in &mut chunks {
        let mut word = 0u64;
        for j in 0..8 {
            word |= u64::from(rank[g[j] as usize]) << (j * B);
        }
        out.extend_from_slice(&word.to_le_bytes()[..B]);
    }
    let tail = chunks.remainder();
    if !tail.is_empty() {
        let mut word = 0u64;
        for (j, &v) in tail.iter().enumerate() {
            word |= u64::from(rank[v as usize]) << (j * B);
        }
        out.extend_from_slice(&word.to_le_bytes()[..B]);
    }
}
pub(crate) fn put(s: &[u8], freq: &[u32; 256], cost: f64, out: &mut Vec<u8>) -> bool {
    let mut symbols = [0u8; 64];
    let mut count = 0;
    for (j, &v) in freq.iter().enumerate() {
        if v != 0 {
            if count == 64 {
                return false;
            }
            symbols[count] = j as u8;
            count += 1;
        }
    }
    if count < 2 {
        return false;
    }
    let b = usize::BITS as usize - (count - 1).leading_zeros() as usize;
    let size = 2 + count + s.len().div_ceil(8) * b + 16;
    if size >= s.len() || size as f64 > cost / 8. * 1.04 + 24.0 {
        return false;
    }
    let mut rank = [0; 256];
    for (i, &v) in symbols[..count].iter().enumerate() {
        rank[v as usize] = i as u8;
    }
    out.extend([7, count as u8]);
    out.extend_from_slice(&symbols[..count]);
    match b {
        1 => encode::<1>(s, &rank, out),
        2 => encode::<2>(s, &rank, out),
        3 => encode::<3>(s, &rank, out),
        4 => encode::<4>(s, &rank, out),
        5 => encode::<5>(s, &rank, out),
        _ => encode::<6>(s, &rank, out),
    }
    out.extend([0; 16]);
    true
}
pub(crate) fn get(p: &mut &[u8], n: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    get_into(p, n, &mut out)?;
    Ok(out)
}
pub(crate) fn get_into(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    let count = usize::from(take(p, 1)?[0]);
    if !(2..=64).contains(&count) {
        return Err(bad());
    }
    let symbols = take(p, count)?;
    if !symbols.windows(2).all(|w| w[0] < w[1]) {
        return Err(bad());
    }
    let width = usize::BITS as usize - (count - 1).leading_zeros() as usize;
    let len = n
        .div_ceil(8)
        .checked_mul(width)
        .and_then(|v| v.checked_add(16))
        .ok_or_else(bad)?;
    let raw = take(p, len)?;
    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    let start = {
        use std::arch::aarch64::*;
        let mut table = [0u8; 64];
        table[..count].copy_from_slice(symbols);
        // Each 16-symbol group has 2 * width bytes and a full vector of input padding.
        unsafe {
            let ptr = table.as_ptr();
            let t = uint8x16x4_t(
                vld1q_u8(ptr),
                vld1q_u8(ptr.add(16)),
                vld1q_u8(ptr.add(32)),
                vld1q_u8(ptr.add(48)),
            );
            let mut high = vdupq_n_u8(0);
            let groups = n / 16;
            for j in 0..groups {
                let s = raw.as_ptr().add(2 * j * width);
                let a = vmovn_u16(crate::bitgroup::bits(s, width));
                let b = vmovn_u16(crate::bitgroup::bits(s.add(width), width));
                let ix = vcombine_u8(a, b);
                high = vmaxq_u8(high, ix);
                vst1q_u8(out_ptr.add(j * 16), vqtbl4q_u8(t, ix));
            }
            if vmaxvq_u8(high) as usize >= count {
                return Err(bad());
            }
        }
        n & !15
    };
    #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
    let start = 0;
    for i in start..n {
        let bit = i * width;
        let a = bit / 8;
        let x = u16::from_le_bytes([raw[a], raw[a + 1]]);
        let rank = usize::from(x >> (bit & 7)) & ((1 << width) - 1);
        unsafe { *out_ptr.add(i) = *symbols.get(rank).ok_or_else(bad)? };
    }
    unsafe { out.set_len(n) };
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_width_and_tail() {
        for n in [509, 1024, 1163] {
            for ct in [2, 4, 8, 16, 32, 64] {
                let s: Vec<_> = (0..n).map(|i| ((i * 7 + 11) % ct * 3) as u8).collect();
                let mut f = [0u32; 256];
                for &c in &s {
                    f[c as usize] += 1;
                }
                let mut wire = vec![];
                assert!(put(&s, &f, 8. * n as f64, &mut wire));
                assert_eq!(get(&mut &wire[1..], n).unwrap(), s);
                assert!(get(&mut &wire[1..wire.len() - 1], n).is_err());
            }
        }
        let bad_wire = [
            3, 0, 1, 2, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert!(get(&mut &bad_wire[..], 1).is_err());
    }
}
