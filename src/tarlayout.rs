use crate::layout::{Layout, Piece};
use std::collections::BTreeMap;
fn extension(name: &[u8]) -> [u8; 8] {
    let base = name.rsplit(|&c| c == b'/').next().unwrap_or(name);
    let mut key = [0; 8];
    if let Some(at) = base.iter().rposition(|&c| c == b'.') {
        let ext = &base[at + 1..];
        if !ext.is_empty() && ext.len() <= 8 {
            for (k, &c) in key.iter_mut().zip(ext) {
                *k = c.to_ascii_lowercase();
            }
        }
    }
    key
}
pub(crate) fn detect(s: &[u8], threads: usize, level: u8) -> Option<Layout> {
    if s.len() < 256 << 10 || s.get(257..262)? != b"ustar" {
        return None;
    }
    let mut groups = BTreeMap::<[u8; 8], Vec<Piece>>::new();
    let mut headers = vec![];
    let mut at = 0;
    let mut last = 0;
    let mut files = 0;
    let piece = |start, len| Piece {
        start,
        len,
        w: 0,
        phase: 0,
    };
    let mut member_ends = vec![];
    while let Some(h) = s.get(at..at + 512) {
        if h.iter().all(|&v| v == 0) {
            break;
        }
        let sum = h[..148]
            .iter()
            .chain(&h[156..])
            .map(|&c| usize::from(c))
            .sum::<usize>()
            + 256;
        if sum != super::layout::octal(&h[148..156])? {
            return None;
        }
        let n = super::layout::octal(&h[124..136])?;
        let start = at + 512;
        let end = start.checked_add(n)?;
        s.get(start..end)?;
        if n != 0 {
            let name = &h[..h[..100].iter().position(|&x| x == 0).unwrap_or(100)];
            let key = extension(name);
            headers.push(piece(last, start - last));
            groups.entry(key).or_default().push(piece(start, n));
            last = end;
            files += 1;
            member_ends.push(end.checked_add(511)? / 512 * 512);
        }
        at = end.checked_add(511)? / 512 * 512;
    }
    if files < 6 || files > 4096 || last < s.len() / 2 {
        return None;
    }
    // Single-extension tar (e.g. archive of homogeneous XML/text files): keep file order intact
    // (zero scatter overhead!) while aligning block boundaries to member boundaries so no file
    // is split mid-stream across independent compression blocks.
    if groups.len() < 2 {
        let w = threads.clamp(1, 256);
        let max_blk = if level <= 2 {
            crate::MAX_BLOCK
        } else {
            crate::MAX_WIDE_BLOCK
        };
        let target_jobs = s.len().div_ceil(max_blk).max(w);
        let mut sizes = Vec::with_capacity(target_jobs + 1);
        let mut prev = 0usize;
        for k in 1..target_jobs {
            let ideal = s.len() * k / target_jobs;
            let idx = member_ends.partition_point(|&e| e < ideal);
            let mut cut = if idx < member_ends.len() {
                let hi = member_ends[idx];
                if idx > 0 {
                    let lo = member_ends[idx - 1];
                    if lo > prev && ideal - lo <= hi - ideal { lo } else { hi }
                } else {
                    hi
                }
            } else {
                s.len()
            };
            cut = cut.min(s.len());
            if cut > prev && cut - prev <= max_blk {
                sizes.push(cut - prev);
                prev = cut;
            }
        }
        while prev < s.len() {
            let step = (s.len() - prev).min(max_blk);
            sizes.push(step);
            prev += step;
        }
        return if sizes.len() >= 2 && sizes.iter().all(|&x| x <= max_blk) {
            Some(Layout::linear(s.len(), sizes))
        } else {
            None
        };
    }
    if files > 512 {
        return None;
    }
    if last < s.len() {
        headers.push(piece(last, s.len() - last));
    }
    let mut pieces = headers;
    for group in groups.into_values() {
        pieces.extend(group);
    }
    let limit = if level <= 1 {
        384 << 10
    } else {
        crate::MAX_BLOCK
    };
    let jobs = s
        .len()
        .div_ceil(limit)
        .next_multiple_of(threads.clamp(1, 256));
    let cap = s.len().div_ceil(jobs).div_ceil(64) * 64;
    let sizes = (0..s.len())
        .step_by(cap)
        .map(|i| (s.len() - i).min(cap))
        .collect();
    Some(Layout::new(pieces, sizes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headers_payloads_and_padding_restore_in_order() {
        let mut s = vec![];
        for i in 0..9 {
            let mut h = [0u8; 512];
            let name = format!("dir/item{i}.{}", ["bin", "txt", "rs"][i % 3]);
            h[..name.len()].copy_from_slice(name.as_bytes());
            let len = 35000 + i * 41;
            h[124..135].copy_from_slice(format!("{len:011o}").as_bytes());
            h[257..262].copy_from_slice(b"ustar");
            let sum = h.iter().map(|&c| usize::from(c)).sum::<usize>() + 8 * 32;
            h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
            s.extend_from_slice(&h);
            s.extend((0..len).map(|j| (i + j / 53) as u8));
            s.resize(s.len().next_multiple_of(512), i as u8);
        }
        s.extend([0; 1024]);
        assert!(detect(&s, 4, 3).is_some());
        let f = crate::compress_preset(&s, 4, crate::Preset::new(3).unwrap()).unwrap();
        assert!(f.layout.is_some());
        let mut wire = vec![];
        f.write(&mut wire).unwrap();
        let f = crate::Frame::read(&wire).unwrap();
        let mut dst = vec![0; s.len()];
        crate::decompress(&f, 4, &mut dst).unwrap();
        assert_eq!(dst, s);
        s[10] ^= 1;
        assert!(detect(&s, 4, 3).is_none());
    }
}
