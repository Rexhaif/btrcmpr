use crate::{Result, bad, take, u32in};

fn scan_start(s: &[u8]) -> Option<usize> {
    if !s.starts_with(&[0xff, 0xd8]) || !s.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut i = 2;
    loop {
        if *s.get(i)? != 0xff {
            return None;
        }
        while *s.get(i)? == 0xff {
            i += 1;
        }
        let marker = s[i];
        i += 1;
        if matches!(marker, 0 | 1 | 0xd0..=0xd9) {
            return None;
        }
        let n = u16::from_be_bytes(s.get(i..i + 2)?.try_into().ok()?) as usize;
        if n < 2 || n > (s.len() - 2).checked_sub(i)? {
            return None;
        }
        i += n;
        if marker == 0xda {
            return Some(i);
        }
    }
}

#[inline]
fn next_ff(s: &[u8]) -> usize {
    for (i, w) in s.chunks_exact(8).enumerate() {
        let x = !u64::from_le_bytes(w.try_into().unwrap());
        if x.wrapping_sub(0x0101010101010101) & !x & 0x8080808080808080 != 0 {
            return i * 8 + w.iter().position(|&v| v == 255).unwrap();
        }
    }
    let at = s.len() & !7;
    at + s[at..]
        .iter()
        .position(|&v| v == 255)
        .unwrap_or(s.len() - at)
}

pub(super) fn pack(s: &[u8]) -> Option<Vec<u8>> {
    let start = scan_start(s)?;
    let mut p = &s[start..s.len() - 2];
    let mut out = Vec::with_capacity(s.len());
    out.push(64);
    out.extend_from_slice(&(start as u32).to_le_bytes());
    out.extend_from_slice(&s[..start]);
    while !p.is_empty() {
        let n = next_ff(p);
        out.extend_from_slice(&p[..n]);
        if n == p.len() {
            break;
        }
        if p.get(n + 1) != Some(&0) {
            return None;
        }
        out.push(255);
        p = &p[n + 2..];
    }
    (out.len() <= s.len()).then_some(out)
}

pub(super) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let start = u32in(&mut p)?;
    let (d, end) = dst
        .split_at_mut_checked(dst.len().checked_sub(2).ok_or_else(bad)?)
        .ok_or_else(bad)?;
    let (header, mut scan) = d.split_at_mut_checked(start).ok_or_else(bad)?;
    header.copy_from_slice(take(&mut p, start)?);
    while !p.is_empty() {
        let n = next_ff(p);
        let (chunk, tail) = scan.split_at_mut_checked(n).ok_or_else(bad)?;
        chunk.copy_from_slice(&p[..n]);
        scan = tail;
        if n == p.len() {
            break;
        }
        let (ff, tail) = scan.split_at_mut_checked(2).ok_or_else(bad)?;
        ff.copy_from_slice(&[255, 0]);
        scan = tail;
        p = &p[n + 1..];
    }
    if !scan.is_empty() {
        return Err(bad());
    }
    end.copy_from_slice(&[255, 217]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stuffed_scan_round_trip_and_markers() {
        let mut s = vec![255, 216, 255, 224, 0, 4, 1, 2, 255, 218, 0, 2];
        for i in 0..120 {
            s.extend([i, 255, 0]);
        }
        s.extend([255, 217]);
        let packed = pack(&s).unwrap();
        let mut out = vec![0; s.len()];
        unpack(&packed[1..], &mut out).unwrap();
        assert_eq!(s, out);
        assert!(unpack(&packed[1..], &mut out[1..]).is_err());
        assert!(unpack(&packed[1..packed.len() - 1], &mut out).is_err());
        s[14] = 0xd0;
        assert!(pack(&s).is_none());
    }
}
