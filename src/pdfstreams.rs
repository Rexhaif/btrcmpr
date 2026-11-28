use crate::{Result, bad, lz, take, u32in};
use std::ops::Range;
fn search(s: &[u8], needle: &[u8]) -> Option<usize> {
    let first = needle[0];
    let n = s.len();
    let ptr = s.as_ptr();
    let mut at = 0usize;
    while at < n {
        #[cfg(target_arch = "aarch64")]
        let found = unsafe {
            use std::arch::aarch64::*;
            let vf = vdupq_n_u8(first);
            let mut i = at;
            let mut hit_pos = None;
            while i + 16 <= n {
                let eq = vceqq_u8(vld1q_u8(ptr.add(i)), vf);
                let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(eq),
                )));
                if bits != 0 {
                    hit_pos = Some(i + (bits.trailing_zeros() / 4) as usize);
                    break;
                }
                i += 16;
            }
            if hit_pos.is_none() {
                while i < n {
                    if *ptr.add(i) == first {
                        hit_pos = Some(i);
                        break;
                    }
                    i += 1;
                }
            }
            hit_pos
        };
        #[cfg(not(target_arch = "aarch64"))]
        let found = s[at..].iter().position(|&c| c == first).map(|k| at + k);
        at = found?;
        if s[at..].starts_with(needle) {
            return Some(at);
        }
        at += 1;
    }
    None
}
pub(crate) fn detect(s: &[u8]) -> Option<Vec<Range<usize>>> {
    if s.len() < 16 << 10 {
        return None;
    }
    // A binary stream should be visible somewhere in the file, including in a PDF fragment.
    if (0..64)
        .filter(|&i| s[(s.len() - 1) * i / 63] >= 128)
        .count()
        < 4
    {
        return None;
    }
    let head = &s[..s.len().min(64 << 10)];
    if !head.starts_with(b"%PDF-")
        && (!head.first()?.is_ascii_whitespace() && !head.starts_with(b"<")
            || search(head, b"/FlateDecode").is_none())
    {
        return None;
    }
    let mut spans = vec![];
    let mut cursor = 0;
    let mut total = 0;
    while let Some(off) = search(&s[cursor..], b">>stream") {
        let a = cursor + off;
        cursor = a + 8;
        if s.get(cursor) == Some(&13) {
            cursor += 1;
            if s.get(cursor) == Some(&10) {
                cursor += 1;
            }
        } else if s.get(cursor) == Some(&10) {
            cursor += 1;
        } else {
            continue;
        }
        let window = &s[a.saturating_sub(512)..a];
        let Some(obj) = window.windows(2).rposition(|x| x == b"<<") else {
            continue;
        };
        let dict = &window[obj..];
        if ![
            b"/FlateDecode".as_slice(),
            b"/DCTDecode",
            b"/JPXDecode",
            b"/JBIG2Decode",
            b"/CCITTFaxDecode",
        ]
        .iter()
        .any(|name| search(dict, name).is_some())
        {
            continue;
        }
        let Some(k) = search(dict, b"/Length") else {
            continue;
        };
        let mut text = &dict[k + 7..];
        text = text.trim_ascii_start();
        let len = text.iter().take_while(|c| c.is_ascii_digit()).count();
        if len == 0 || len > 10 {
            continue;
        }
        let after = text[len..].trim_ascii_start();
        if !after.is_empty() && after[0] != b'/' {
            continue;
        }
        let Some(n) = text[..len].iter().try_fold(0usize, |v, &c| {
            v.checked_mul(10)?.checked_add(usize::from(c - b'0'))
        }) else {
            continue;
        };
        let end = cursor.saturating_add(n).min(s.len());
        if end - cursor >= 512 {
            total += end - cursor;
            spans.push(cursor..end);
            if spans.len() > 32768 {
                return None;
            }
        }
        cursor = end;
    }
    (total >= s.len() / 3).then_some(spans)
}
pub(crate) fn pack(
    s: &[u8],
    from: usize,
    spans: &[Range<usize>],
    preset: crate::Preset,
) -> Result<Vec<u8>> {
    let first = spans.partition_point(|r| r.end <= from);
    static PDFS_ENC: crate::Pool<(Vec<u8>, Vec<u8>, Vec<u8>)> = crate::Pool::new();
    PDFS_ENC.with(
        || (Vec::new(), Vec::new(), Vec::new()),
        |(meta, plain, raw)| {
        meta.clear();
        plain.clear();
        raw.clear();
        let mut prev = 0;
        let mut total_raw = 0;
        let lv = preset.level();
        for r in &spans[first..] {
            if r.start >= from + s.len() {
                break;
            }
            let a = r.start.saturating_sub(from);
            let b = (r.end - from).min(s.len());
            plain.extend_from_slice(&s[prev..a]);
            total_raw += b - a;
            if lv <= 2 && b - a >= 32 << 10 {
                crate::fastbytes::put_fast(&s[a..b], raw);
            } else if lv >= 15 && b - a >= 32 << 10 {
                crate::fastbytes::put_search::<2>(&s[a..b], raw);
            } else if lv >= 3 && b - a >= 32 << 10 {
                crate::fastbytes::put(&s[a..b], raw);
            } else {
                raw.extend_from_slice(&((b - a) as u32).to_le_bytes());
                raw.extend_from_slice(&0u32.to_le_bytes());
                raw.extend_from_slice(&s[a..b]);
            }
            meta.extend_from_slice(&((a - prev) as u32).to_le_bytes());
            meta.extend_from_slice(&((b - a) as u32).to_le_bytes());
            prev = b;
        }
        if meta.is_empty() {
            return crate::encode_preset(s, preset);
        }
        if total_raw == s.len() {
            let mut out = vec![0];
            out.extend_from_slice(s);
            return Ok(out);
        }
        plain.extend_from_slice(&s[prev..]);
        let mut out = Vec::with_capacity(5 + meta.len() + raw.len() + plain.len() / 2 + 64);
        out.push(73);
        out.extend_from_slice(&((meta.len() / 8) as u32).to_le_bytes());
        out.extend_from_slice(meta);
        out.extend_from_slice(raw);
        let encoded = if lv <= 2 {
            lz::lite::encode_l1(plain)
        } else if lv <= 5 {
            lz::lite::encode_l3::<14, 14, 21>(plain)
        } else if lv <= 14 && plain.len() < 32 << 10 {
            lz::bucket_lazy(plain, 12, false, false)
        } else if lv <= 9 {
            lz::bucket_lazy(plain, 12, false, false)
        } else if lv <= 14 {
            lz::bucket_lazy(plain, 12, false, true)
        } else {
            lz::optimal(plain, lv.min(14))
        };
        if encoded.len() < plain.len() {
            out.extend(encoded);
        } else {
            out.push(0);
            out.extend_from_slice(plain);
        }
        if out.len() > s.len() {
            out.clear();
            out.push(0);
            out.extend_from_slice(s);
        }
        Ok(out)
    })
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let n = u32in(&mut p)?;
    if n == 0 || n > 32768 || n > dst.len() {
        return Err(bad());
    }
    let meta = take(&mut p, n * 8)?;
    let mut raw_len = 0;
    let mut total = 0usize;
    let fields = |q: &[u8]| {
        (
            u32::from_le_bytes(q[..4].try_into().unwrap()) as usize,
            u32::from_le_bytes(q[4..8].try_into().unwrap()) as usize,
        )
    };
    for q in meta.chunks_exact(8) {
        let (a, b) = fields(q);
        if b == 0 {
            return Err(bad());
        }
        total = total
            .checked_add(a)
            .and_then(|x| x.checked_add(b))
            .filter(|&x| x <= dst.len())
            .ok_or_else(bad)?;
        raw_len += b;
        crate::fastbytes::get_into(&mut p, &mut dst[total - b..total])?;
    }
    if !matches!(p.first(), Some(0 | 1 | 13 | 16 | 17 | 41 | 44)) {
        return Err(bad());
    }
    let plain_len = dst.len() - raw_len;
    let mut plain = Vec::with_capacity(plain_len);
    unsafe { plain.set_len(plain_len) };
    crate::decode(p, &mut plain)?;
    let mut txt = plain.as_slice();
    let mut out = dst;
    for q in meta.chunks_exact(8) {
        let (a, b) = fields(q);
        out[..a].copy_from_slice(take(&mut txt, a)?);
        out = &mut out[a + b..];
    }
    out.copy_from_slice(txt);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_stream_and_partial_blocks() {
        let mut s = b"%PDF-1.4\n".to_vec();
        for k in [4096, 18000, 40000] {
            s.extend_from_slice(b"\n/metadata ".repeat(128).as_slice());
            s.extend_from_slice(
                format!(" obj<</Length {k}/Filter /FlateDecode>>stream\r\n").as_bytes(),
            );
            s.extend((0..k).map(|i| ((i * 57 + i / 3) % 251) as u8));
            s.extend_from_slice(b"\nendstream\nendobj\n");
        }
        s.truncate(s.len() - 4000);
        let spans = detect(&s).unwrap();
        assert_eq!(spans.len(), 3);
        let lv = crate::Preset::new(3).unwrap();
        for start in [0, 2000, 10000] {
            let end = s.len() - 1024;
            let f = pack(&s[start..end], start, &spans, lv).unwrap();
            assert_eq!(f[0], 73);
            let mut d = vec![0; end - start];
            crate::decode(&f, &mut d).unwrap();
            assert_eq!(d, s[start..end]);
            assert!(crate::decode(&f[..f.len() - 1], &mut d).is_err());
        }
    }
}
