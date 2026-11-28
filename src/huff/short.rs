use super::{K, codes, lengths};
use crate::{Result, bad, take};

pub(crate) fn put(data: &[u8], counts: &[u32; 256], out: &mut Vec<u8>, ideal: f64) -> bool {
    let lens = lengths(counts);
    let mut present = [0u8; 32];
    let mut widths = [0u8; 128];
    let (mut distinct, mut bits) = (0usize, 0usize);
    for (c, &k) in lens.iter().enumerate() {
        if k != 0 {
            present[c >> 3] |= 1 << (c & 7);
            widths[distinct / 2] |= k << ((distinct & 1) * 4);
            distinct += 1;
            bits += usize::from(k) * counts[c] as usize;
        }
    }
    let widths = &widths[..distinct.div_ceil(2)];
    if 38 + widths.len() + bits.div_ceil(8) >= data.len() || bits as f64 > ideal * 1.08 + 320.0 {
        return false;
    }
    let tab = codes(&lens).unwrap();
    let mut enc = [0u32; 256];
    for i in 0..256 {
        enc[i] = u32::from(tab[i]) | (u32::from(lens[i]) << 16);
    }
    out.reserve(1 + 32 + widths.len() + 2 + bits.div_ceil(8) + 16);
    out.push(6);
    out.extend_from_slice(&present);
    out.extend_from_slice(widths);
    out.extend_from_slice(&(bits as u16).to_le_bytes());
    let start = out.len();
    let mut dst = unsafe { out.as_mut_ptr().add(start) };
    let (mut word, mut used) = (0u64, 0u32);
    let mut chunks = data.chunks_exact(4);
    for g in &mut chunks {
        let e0 = unsafe { *enc.get_unchecked(g[0] as usize) };
        let e1 = unsafe { *enc.get_unchecked(g[1] as usize) };
        let e2 = unsafe { *enc.get_unchecked(g[2] as usize) };
        let e3 = unsafe { *enc.get_unchecked(g[3] as usize) };
        word |= u64::from(e0 & 0xffff) << used;
        used += e0 >> 16;
        word |= u64::from(e1 & 0xffff) << used;
        used += e1 >> 16;
        word |= u64::from(e2 & 0xffff) << used;
        used += e2 >> 16;
        word |= u64::from(e3 & 0xffff) << used;
        used += e3 >> 16;
        unsafe {
            dst.cast::<u64>().write_unaligned(word.to_le());
            let adv = (used >> 3) as usize;
            dst = dst.add(adv);
            word >>= adv << 3;
            used &= 7;
        }
    }
    for &v in chunks.remainder() {
        let e = unsafe { *enc.get_unchecked(v as usize) };
        word |= u64::from(e & 0xffff) << used;
        used += e >> 16;
        unsafe {
            dst.cast::<u32>().write_unaligned((word as u32).to_le());
            let adv = (used >> 3) as usize;
            dst = dst.add(adv);
            word >>= adv << 3;
            used &= 7;
        }
    }
    unsafe {
        if used != 0 {
            *dst = word as u8;
            dst = dst.add(1);
        }
        dst.write_bytes(0, 3);
        dst = dst.add(3);
        out.set_len((dst as usize) - (out.as_ptr() as usize));
    }
    true
}

pub(crate) fn get(p: &mut &[u8], n: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(n);
    get_into(p, n, &mut out)?;
    Ok(out)
}

pub(crate) fn get_into(p: &mut &[u8], n: usize, out: &mut Vec<u8>) -> Result<()> {
    if !(32..=4096).contains(&n) {
        return Err(bad());
    }
    let present = take(p, 32)?;
    let distinct: usize = present.iter().map(|v| v.count_ones() as usize).sum();
    let widths = take(p, distinct.div_ceil(2))?;
    let mut lens = [0u8; 256];
    let (mut at, mut max) = (0, 0);
    for (j, &m) in present.iter().enumerate() {
        let mut m = m;
        while m != 0 {
            let i = m.trailing_zeros() as usize;
            let w = (widths[at / 2] >> ((at & 1) * 4)) & 15;
            if w == 0 || w as usize > K {
                return Err(bad());
            }
            lens[8 * j + i] = w;
            max = max.max(w);
            at += 1;
            m &= m - 1;
        }
    }
    let codes = codes(&lens)?;
    let tsize = 1usize << max;
    let mut tab = [0u16; 1 << K];
    for (c, &w) in lens.iter().enumerate() {
        if w != 0 {
            let entry = u16::from(w) << 8 | c as u16;
            let step = 1usize << w;
            let mut x = codes[c] as usize;
            while x < tsize {
                unsafe { *tab.get_unchecked_mut(x) = entry };
                x += step;
            }
        }
    }
    let bits = usize::from(u16::from_le_bytes(take(p, 2)?.try_into().unwrap()));
    let s = take(p, bits.div_ceil(8) + 3)?;
    out.clear();
    out.reserve(n);
    let out_ptr = out.as_mut_ptr();
    let s_ptr = s.as_ptr();
    let t_ptr = tab.as_ptr();
    let mask = tsize - 1;
    let mut bit = 0usize;
    let mut pos = 0usize;
    // Fast 4-symbol unrolled loop while at least 44 bits remain before end of buffer (safe 64-bit load)
    while pos + 4 <= n && (bit >> 3) + 8 <= s.len() && bit + 4 * K <= bits {
        unsafe {
            let mut bb = s_ptr.add(bit >> 3).cast::<u64>().read_unaligned().to_le() >> (bit & 7);
            let e0 = *t_ptr.add((bb as usize) & mask);
            let l0 = usize::from(e0 >> 8);
            bb >>= l0;
            let e1 = *t_ptr.add((bb as usize) & mask);
            let l1 = usize::from(e1 >> 8);
            bb >>= l1;
            let e2 = *t_ptr.add((bb as usize) & mask);
            let l2 = usize::from(e2 >> 8);
            bb >>= l2;
            let e3 = *t_ptr.add((bb as usize) & mask);
            let l3 = usize::from(e3 >> 8);
            let w = (e0 as u32 & 0xff)
                | ((e1 as u32 & 0xff) << 8)
                | ((e2 as u32 & 0xff) << 16)
                | ((e3 as u32 & 0xff) << 24);
            out_ptr.add(pos).cast::<u32>().write_unaligned(w.to_le());
            bit += l0 + l1 + l2 + l3;
            pos += 4;
        }
    }
    while pos < n {
        if bit >= bits {
            return Err(bad());
        }
        // Three pad bytes cover the last 32-bit load.
        let word = unsafe { s_ptr.add(bit >> 3).cast::<u32>().read_unaligned() }.to_le();
        let e = unsafe { *t_ptr.add(((word >> (bit & 7)) as usize) & mask) };
        unsafe { *out_ptr.add(pos) = e as u8 };
        pos += 1;
        bit += usize::from(e >> 8);
    }
    if bit != bits {
        return Err(bad());
    }
    unsafe { out.set_len(n) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disjoint_alphabet_and_truncation() {
        let data: Vec<u8> = (0..973)
            .map(|i| [1, 63, 150, 255][(i ^ (i / 7)) & 3])
            .collect();
        let mut counts = [0; 256];
        for &c in &data {
            counts[c as usize] += 1;
        }
        let mut b = vec![];
        assert!(put(&data, &counts, &mut b, 2.0 * data.len() as f64));
        let mut p = &b[1..];
        assert_eq!(get(&mut p, data.len()).unwrap(), data);
        assert!(p.is_empty());
        for end in [2, 32, b.len() - 1] {
            assert!(get(&mut &b[1..end], data.len()).is_err());
        }
        b[33] = 255;
        assert!(get(&mut &b[1..], data.len()).is_err());
    }
}
