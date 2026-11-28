// Decode a large job in smaller metadata pages, retaining the original match
// history and sharing one block-wide literal model across page boundaries.
use super::{BookTags, Streams, from_page, lenin};
use crate::{Result, ans, bad, take, u32in};

pub(super) const COMMANDS: usize = 131_072;
pub(crate) struct Cursor {
    pub(super) at: usize,
    pub(super) rep: [usize; 3],
}
impl Default for Cursor {
    fn default() -> Self {
        Self {
            at: 0,
            rep: [1, 4, 8],
        }
    }
}

pub(super) fn encode<const N: usize>(st: &Streams, global: &[u8]) -> Vec<u8> {
    encode_variant(st, global, N, 1)
}

fn put_field(stream: &[u8], out: &mut Vec<u8>, exact: bool) {
    if exact {
        ans::put_alternative(stream, out, 3)
    } else {
        ans::put_policy(stream, out, 0.985)
    }
}
pub(super) fn encode_variant(st: &Streams, global: &[u8], per_page: usize, policy: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(global.len() + 2 * st.tag.len());
    out.extend([41, 1]);
    out.extend(global);
    let mut lens = st.lens.as_slice();
    let mut far = st.far.as_slice();
    let (mut lo, mut mi, mut at, mut lit) = (0, 0, 0, 0);
    for (i, (tags, offs)) in st
        .tag
        .chunks(per_page)
        .zip(st.offs.chunks(per_page))
        .enumerate()
    {
        let (lo0, mi0, at0, lit0) = (lo, mi, at, lit);
        let (x, y) = (lens, far);
        for (&t, &o) in tags.iter().zip(offs) {
            let mut ll = usize::from(t >> 4);
            let m = usize::from(t & 15);
            if ll == 15 {
                ll += lenin(&mut lens).expect("encoder literal length");
            }
            let ml = m
                + st.minimum
                + if m == 15 {
                    lenin(&mut lens).expect("encoder match length")
                } else {
                    0
                };
            lo += usize::from(o >= 84);
            mi += usize::from(o >= 212);
            if o == 255 {
                lenin(&mut far).expect("encoder distance");
            }
            at += ll + ml;
            lit += ll;
        }
        if (i + 1) * per_page >= st.tag.len() {
            at += st.lits.len() - lit;
            lit = st.lits.len();
        }
        let far_page = &y[..y.len() - far.len()];
        out.extend(((at - at0) as u32).to_le_bytes());
        out.extend(((lit - lit0) as u32).to_le_bytes());
        let field = out.len();
        out.extend([0; 4]);
        let start = out.len();
        out.push(match (st.minimum, far_page.is_empty()) {
            (3, true) => 16,
            (3, false) => 17,
            (_, true) => 1,
            _ => 13,
        });
        put_field(tags, &mut out, policy == 1 || policy == 2);
        put_field(offs, &mut out, policy == 1 || policy == 3);
        ans::put_policy(&x[..x.len() - lens.len()], &mut out, 0.985);
        out.extend([0; 5]); // literal bytes are in the block-wide stream
        for v in [&st.low[lo0..lo], &st.mid[mi0..mi]] {
            let mut padded = Vec::with_capacity(v.len() + 16);
            padded.extend(v);
            padded.extend([0; 16]);
            ans::put_policy(&padded, &mut out, 0.985);
        }
        if !far_page.is_empty() {
            ans::put_policy(far_page, &mut out, 0.985);
        }
        let bytes = (out.len() - start) as u32;
        out[field..field + 4].copy_from_slice(&bytes.to_le_bytes());
    }
    debug_assert!(lens.is_empty() && far.is_empty() && lo == st.low.len() && mi == st.mid.len());
    out
}

#[inline]
fn hist_entropy_bits(counts: &[u32], total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let tot = total as f64;
    let log_tot = tot.log2();
    let mut bits = tot * log_tot;
    for &c in counts {
        if c != 0 {
            let cf = c as f64;
            bits -= cf * cf.log2();
        }
    }
    bits
}

/// Adaptive entropy-merged paged format (Mode 41, version 2):
/// First slices the command stream into fine segments, then greedily merges adjacent
/// segments whenever their combined order-0 entropy + header penalty beats splitting.
/// Stationary regions stay merged (zero header bloat, fastest decode); heterogeneous
/// boundaries (e.g. XML schemas, tar archive members) split at exact transitions!
pub(crate) fn encode_v2(st: &Streams, per_page: usize, mode: u8, try_ctx_lits: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(st.lits.len() + 2 * st.tag.len() + 256);
    out.extend([41, 2]);
    let n_cmds = st.tag.len();
    if n_cmds == 0 {
        return out;
    }

    struct Seg {
        cmd0: usize,
        cmd1: usize,
        lo0: usize,
        lo1: usize,
        mi0: usize,
        mi1: usize,
        lit0: usize,
        lit1: usize,
        at0: usize,
        at1: usize,
        lens0: usize,
        lens1: usize,
        far0: usize,
        far1: usize,
        tag_ct: [u32; 256],
        off_ct: [u32; 64],
        lit_ct: [u32; 256],
    }

    let seg_cmds = (per_page / 4).clamp(3_072, 8_192);
    let seg_raw = if mode >= 2 { 65_536usize } else { 98_304usize };
    let seg_lits = 24_576usize;
    let min_seg_cmds = 2_048usize;
    let max_page_cmds = (per_page * 2).max(65_536);

    let mut lens = st.lens.as_slice();
    let mut far = st.far.as_slice();
    let lens_base = st.lens.len();
    let far_base = st.far.len();
    let (mut lo, mut mi, mut at, mut lit) = (0usize, 0usize, 0usize, 0usize);
    let mut segs: Vec<Seg> = Vec::new();
    let mut cmd_i = 0usize;
    while cmd_i < n_cmds {
        let (lo0, mi0, at0, lit0) = (lo, mi, at, lit);
        let lens0 = lens_base - lens.len();
        let far0 = far_base - far.len();
        let mut tag_ct = [0u32; 256];
        let mut off_ct = [0u32; 64];
        let mut lit_ct = [0u32; 256];
        let mut end_cmd = cmd_i;
        while end_cmd < n_cmds {
            let t = st.tag[end_cmd];
            let o = st.offs[end_cmd];
            let mut lens_probe = lens;
            let mut ll = usize::from(t >> 4);
            let m = usize::from(t & 15);
            if ll == 15 {
                ll += lenin(&mut lens_probe).expect("encoder literal length");
            }
            // Isolate huge literal runs (e.g. incompressible .gif/.pdf blobs inside tar)
            // into their own segment so they emit as raw Mode 0 literals without polluting neighbors!
            if mode >= 1 && ll >= 8_192 && end_cmd > cmd_i + 64 {
                break;
            }
            lens = lens_probe;
            tag_ct[t as usize] += 1;
            off_ct[(o >> 2) as usize] += 1;
            let ml = m
                + st.minimum
                + if m == 15 {
                    lenin(&mut lens).expect("encoder match length")
                } else {
                    0
                };
            lo += usize::from(o >= 84);
            mi += usize::from(o >= 212);
            if o == 255 {
                lenin(&mut far).expect("encoder distance");
            }
            at += ll + ml;
            lit += ll;
            end_cmd += 1;
            let cnt = end_cmd - cmd_i;
            if mode >= 1 && ll >= 8_192 && n_cmds - end_cmd >= 64 {
                break;
            }
            if cnt >= min_seg_cmds
                && n_cmds - end_cmd >= min_seg_cmds
                && (cnt >= seg_cmds || at - at0 >= seg_raw || lit - lit0 >= seg_lits)
            {
                break;
            }
        }
        if end_cmd == n_cmds {
            at += st.lits.len() - lit;
            lit = st.lits.len();
        }
        for &b in &st.lits[lit0..lit] {
            lit_ct[b as usize] += 1;
        }
        segs.push(Seg {
            cmd0: cmd_i,
            cmd1: end_cmd,
            lo0,
            lo1: lo,
            mi0,
            mi1: mi,
            lit0,
            lit1: lit,
            at0,
            at1: at,
            lens0,
            lens1: lens_base - lens.len(),
            far0,
            far1: far_base - far.len(),
            tag_ct,
            off_ct,
            lit_ct,
        });
        cmd_i = end_cmd;
    }

    // Greedy adjacent merge based on exact order-0 entropy gain vs page-header + table-build penalty.
    let merge_penalty_bits = if mode >= 2 { 2_600.0 } else { 3_600.0 };
    let mut merged: Vec<Seg> = Vec::with_capacity(segs.len());
    for seg in segs {
        if let Some(cur) = merged.last_mut() {
            let cur_cmds = cur.cmd1 - cur.cmd0;
            let seg_cmds_n = seg.cmd1 - seg.cmd0;
            if cur_cmds + seg_cmds_n <= max_page_cmds {
                let cur_lits = cur.lit1 - cur.lit0;
                let seg_lits_n = seg.lit1 - seg.lit0;
                let h_cur = hist_entropy_bits(&cur.tag_ct, cur_cmds)
                    + hist_entropy_bits(&cur.off_ct, cur_cmds)
                    + hist_entropy_bits(&cur.lit_ct, cur_lits);
                let h_seg = hist_entropy_bits(&seg.tag_ct, seg_cmds_n)
                    + hist_entropy_bits(&seg.off_ct, seg_cmds_n)
                    + hist_entropy_bits(&seg.lit_ct, seg_lits_n);
                let mut sum_tag = [0u32; 256];
                let mut sum_off = [0u32; 64];
                let mut sum_lit = [0u32; 256];
                for i in 0..256 {
                    sum_tag[i] = cur.tag_ct[i] + seg.tag_ct[i];
                    sum_lit[i] = cur.lit_ct[i] + seg.lit_ct[i];
                }
                for i in 0..64 {
                    sum_off[i] = cur.off_ct[i] + seg.off_ct[i];
                }
                let h_both = hist_entropy_bits(&sum_tag, cur_cmds + seg_cmds_n)
                    + hist_entropy_bits(&sum_off, cur_cmds + seg_cmds_n)
                    + hist_entropy_bits(&sum_lit, cur_lits + seg_lits_n);
                if h_both <= h_cur + h_seg + merge_penalty_bits {
                    cur.cmd1 = seg.cmd1;
                    cur.lo1 = seg.lo1;
                    cur.mi1 = seg.mi1;
                    cur.lit1 = seg.lit1;
                    cur.at1 = seg.at1;
                    cur.lens1 = seg.lens1;
                    cur.far1 = seg.far1;
                    cur.tag_ct = sum_tag;
                    cur.off_ct = sum_off;
                    cur.lit_ct = sum_lit;
                    continue;
                }
            }
        }
        merged.push(seg);
    }

    for seg in merged {
        let tags = &st.tag[seg.cmd0..seg.cmd1];
        let offs = &st.offs[seg.cmd0..seg.cmd1];
        let lens_page = &st.lens[seg.lens0..seg.lens1];
        let far_page = &st.far[seg.far0..seg.far1];
        let lits_page = &st.lits[seg.lit0..seg.lit1];
        let low_page = &st.low[seg.lo0..seg.lo1];
        let mid_page = &st.mid[seg.mi0..seg.mi1];
        let page_raw = seg.at1 - seg.at0;

        // Enable Mode 24 (compact order-1 context) when literals are compact enough that
        // decode overhead stays minimal while capturing 15-25% literal savings on XML/C/text.
        let custom_lits = if try_ctx_lits
            && lits_page.len() >= 2_048
            && lits_page.len() * 3 <= page_raw
        {
            let mut plain = Vec::new();
            match mode {
                0 => ans::put_config(lits_page, &mut plain, 0.985, 0, st.entropy),
                1 => ans::put_tight(lits_page, &mut plain),
                3 => ans::put_tight_fast(lits_page, &mut plain),
                _ => ans::put_optimal(lits_page, &mut plain),
            }
            let min_save = if lits_page.len() * 8 <= page_raw {
                32
            } else {
                plain.len() / 64 + 32
            };
            let limit = plain.len().saturating_sub(min_save);
            if let Some(ctx) = crate::context::candidate_compact(lits_page, None, limit) {
                Some(ctx)
            } else {
                Some(plain)
            }
        } else {
            None
        };

        let page_wire = super::logoff::put_page(
            st.minimum,
            tags,
            offs,
            lens_page,
            lits_page,
            low_page,
            mid_page,
            far_page,
            mode,
            custom_lits.as_deref(),
            try_ctx_lits && mode == 2,
            page_raw,
        );

        out.extend((page_raw as u32).to_le_bytes());
        out.extend((page_wire.len() as u32).to_le_bytes());
        out.extend_from_slice(&page_wire);
    }
    debug_assert!(lens.is_empty() && far.is_empty() && lo == st.low.len() && mi == st.mid.len());
    out
}

pub(crate) fn decode_with_prefix(mut p: &[u8], prefix: &[u8], dst: &mut [u8]) -> Result<()> {
    let ver = take(&mut p, 1)?[0];
    if ver != 2 {
        return Err(bad());
    }
    let mut cursor = Cursor::default();
    while !p.is_empty() {
        let bytes = u32in(&mut p)?;
        let packed = u32in(&mut p)?;
        if bytes == 0 || bytes > dst.len() - cursor.at {
            return Err(bad());
        }
        let end = cursor.at + bytes;
        let (&mode, inner) = take(&mut p, packed)?.split_first().ok_or_else(bad)?;
        match mode {
            44 => super::logoff::read_paged_with_prefix(inner, prefix, &mut dst[..end], &mut cursor),
            _ => Err(bad()),
        }?;
    }
    if cursor.at != dst.len() {
        return Err(bad());
    }
    Ok(())
}

pub(crate) fn decode(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let ver = take(&mut p, 1)?[0];
    if ver == 2 {
        let mut cursor = Cursor::default();
        while !p.is_empty() {
            let bytes = u32in(&mut p)?;
            let packed = u32in(&mut p)?;
            if bytes == 0 || bytes > dst.len() - cursor.at {
                return Err(bad());
            }
            let end = cursor.at + bytes;
            let (&mode, inner) = take(&mut p, packed)?.split_first().ok_or_else(bad)?;
            macro_rules! page2 {
                ($e:literal,$m:literal) => {
                    from_page::<$e, $m, false, false, false, false, true, false>(
                        inner,
                        &mut dst[..end],
                        &[],
                        &[],
                        0,
                        BookTags::default(),
                        &mut cursor,
                        [0; 3],
                    )
                };
            }
            match mode {
                1 => page2!(false, 4),
                13 => page2!(true, 4),
                16 => page2!(false, 3),
                17 => page2!(true, 3),
                44 => super::logoff::read_paged(inner, &mut dst[..end], &mut cursor),
                _ => Err(bad()),
            }?;
        }
        if cursor.at != dst.len() {
            return Err(bad());
        }
        return Ok(());
    }
    if ver != 1 || !matches!(p.get(4), Some(0 | 1 | 2 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 22 | 24)) {
        return Err(bad());
    }
    let literals = ans::get(&mut p, dst.len())?;
    let mut lits = &*literals;
    let mut cursor = Cursor::default();
    while !p.is_empty() {
        let bytes = u32in(&mut p)?;
        let ll = u32in(&mut p)?;
        let packed = u32in(&mut p)?;
        if bytes == 0 || bytes > dst.len() - cursor.at || ll > bytes {
            return Err(bad());
        }
        let end = cursor.at + bytes;
        let ext = take(&mut lits, ll)?;
        let (&mode, inner) = take(&mut p, packed)?.split_first().ok_or_else(bad)?;
        macro_rules! page {
            ($e:literal,$m:literal) => {
                from_page::<$e, $m, true, true, false, false, true, false>(
                    inner,
                    &mut dst[..end],
                    ext,
                    &[],
                    0,
                    BookTags::default(),
                    &mut cursor,
                    [0; 3],
                )
            };
        }
        match mode {
            1 => page!(false, 4),
            13 => page!(true, 4),
            16 => page!(false, 3),
            17 => page!(true, 3),
            _ => Err(bad()),
        }?;
    }
    if cursor.at != dst.len() || !lits.is_empty() {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn carries_offsets_and_history_and_rejects_damaged_page() {
        let s = b"abcdabcdabcdabcdabcdabcdabcdabcd tail";
        let mut st = Streams::new();
        for j in 1..8 {
            st.emit(s, if j == 1 { 0 } else { 4 * j }, 4 * j, 4, 4);
        }
        st.lits.extend_from_slice(&s[32..]);
        let mut global = vec![];
        ans::put_tight(&st.lits, &mut global);
        let wire = encode::<2>(&st, &global);
        let mut buf = vec![0; s.len()];
        crate::decode(&wire, &mut buf).unwrap();
        assert_eq!(&buf, s);
        assert!(crate::decode(&wire[..wire.len() - 1], &mut buf).is_err());
        let mut bad = wire.clone();
        let n = 2 + global.len();
        bad[n..n + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(crate::decode(&bad, &mut buf).is_err());
        let mut bad = wire;
        bad[n + 12] = 41;
        assert!(crate::decode(&bad, &mut buf).is_err());
    }
}
