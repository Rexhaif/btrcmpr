use crate::{Result, ans, bad, fastbytes, take, u32in, wordbase::plain};
use std::borrow::Cow;

pub(crate) struct Plan {
    starts: Vec<usize>,
    head: usize,
    fixed: usize,
    cut: usize,
}
fn record(s: &[u8]) -> Option<(usize, &[u8], usize)> {
    let t = *s.first()?;
    if t != 1 && t != 3 {
        return None;
    }
    let n = usize::from(u16::from_be_bytes(s.get(1..3)?.try_into().ok()?));
    let h = 3 + usize::from(t == 3);
    let pad = if t == 3 { usize::from(*s.get(3)?) } else { 0 };
    if n == 0 || pad > 3 {
        return None;
    }
    let end = h + n + pad;
    if end > s.len() || !end.is_multiple_of(4) {
        return None;
    }
    Some((end, &s[h..h + n], pad))
}
fn string(s: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&n, p) = s.split_first()?;
    p.split_at_checked(usize::from(n))
}
fn printable(s: &[u8]) -> bool {
    !s.is_empty() && s.iter().all(|c| (32..127).contains(c))
}
fn fields(s: &[u8], h: usize, f: usize) -> Option<[&[u8]; 4]> {
    let (a, p) = string(s.get(h..)?)?;
    let (b, p) = string(p)?;
    let (c, p) = p.split_at_checked(f)?;
    let (d, p) = string(p)?;
    (p.is_empty()).then_some([a, b, c, d])
}
pub(crate) fn detect(s: &[u8]) -> Option<Plan> {
    if s.len() < 256 << 10 || !matches!(s.first(), Some(1 | 3)) {
        return None;
    }
    let mut samples = vec![];
    let mut at = 0;
    let mut starts = vec![0];
    while samples.len() < 512 {
        let (n, p, _) = record(s.get(at..)?)?;
        samples.push(p);
        at += n;
        starts.push(at);
    }
    let mut votes = [[0u16; 97]; 65];
    for &r in samples.iter().take(96) {
        for (h, row) in votes.iter_mut().enumerate().take(r.len().min(65)) {
            let Some((a, p)) = string(&r[h..]) else {
                continue;
            };
            let Some((b, p)) = string(p) else {
                continue;
            };
            if a.len() < 3 || b.len() < 3 || !printable(a) || !printable(b) {
                continue;
            }
            for (f, &n) in p.iter().enumerate().take(97) {
                if usize::from(n) + f + 1 == p.len() && printable(&p[f + 1..]) {
                    row[f] += 1;
                }
            }
        }
    }
    let (v, h, f) = votes
        .iter()
        .enumerate()
        .flat_map(|(h, r)| r.iter().enumerate().map(move |(f, &v)| (v, h, f)))
        .max()?;
    if v < 80 {
        return None;
    }
    let valid: Vec<_> = samples.iter().filter_map(|r| fields(r, h, f)).collect();
    let mut cut = f;
    let mut seen_tab = [0u64; 1024];
    for j in 0..f {
        seen_tab.fill(0);
        let mut distinct = 0usize;
        for x in &valid {
            let h = cell_hash(&x[2][j..]) | 1;
            let mut slot = (h >> 54) as usize;
            while seen_tab[slot] != 0 && seen_tab[slot] != h {
                slot = (slot + 1) & 1023;
            }
            if seen_tab[slot] == 0 {
                seen_tab[slot] = h;
                distinct += 1;
            }
        }
        if distinct * 2 < valid.len() {
            cut = j;
            break;
        }
    }
    let sp = s.as_ptr();
    let slen = s.len();
    starts.reserve(slen / 80);
    while at < slen {
        if at + 3 > slen {
            return None;
        }
        let (t, n, h, pad) = unsafe {
            let t = *sp.add(at);
            if t != 1 && t != 3 {
                return None;
            }
            let n = (usize::from(*sp.add(at + 1)) << 8) | usize::from(*sp.add(at + 2));
            let h = 3 + usize::from(t == 3);
            let pad = if t == 3 {
                if at + 4 > slen {
                    return None;
                }
                usize::from(*sp.add(at + 3))
            } else {
                0
            };
            (t, n, h, pad)
        };
        let _ = t;
        let end = h + n + pad;
        if n == 0 || pad > 3 || at + end > slen || (end & 3) != 0 {
            return None;
        }
        at += end;
        starts.push(at);
    }
    Some(Plan {
        starts,
        head: h,
        fixed: f,
        cut,
    })
}
fn wr(n: usize, out: &mut Vec<u8>) {
    out.extend_from_slice(&(n as u32).to_le_bytes());
}
fn entropy(a: &[u8], out: &mut Vec<u8>, level: u8) {
    if level <= 1 {
        ans::put_config(a, out, 0.85, 0, (0, 2));
    } else {
        ans::put_config(a, out, 0.995, 0, (2, 1));
    }
}
fn split(s: &[u8], sep: u8) -> Option<[&[u8]; 3]> {
    let mut it = s.split(|&c| c == sep);
    let a = [it.next()?, it.next()?, it.next()?];
    (it.next().is_none()
        && a.iter()
            .all(|v| !v.is_empty() && v.len() <= 10 && v.iter().all(u8::is_ascii_digit)))
    .then_some(a)
}
fn triple(s: &[u8], sep: u8) -> Option<[u16; 3]> {
    let mut vals = [0u16; 3];
    let mut k = 0;
    let mut digits = 0;
    for &c in s {
        if c == sep {
            if digits == 0 || k == 2 {
                return None;
            }
            k += 1;
            digits = 0;
        } else if c.is_ascii_digit() && digits < 4 && (digits == 0 || vals[k] != 0) {
            vals[k] = vals[k] * 10 + u16::from(c - b'0');
            digits += 1;
        } else {
            return None;
        }
    }
    (k == 2 && digits != 0).then_some(vals)
}
fn numbers(s: &[&[u8]], out: &mut Vec<u8>) -> bool {
    let Some(&sep) = s
        .first()
        .and_then(|v| v.iter().find(|c| !c.is_ascii_digit()))
    else {
        return false;
    };
    if s.len() < 128 || s.iter().take(24).any(|v| triple(v, sep).is_none()) {
        return false;
    }
    let mut lo = [u16::MAX; 3];
    let mut hi = [0; 3];
    let mut rows = Vec::with_capacity(s.len());
    for v in s {
        let Some(x) = triple(v, sep) else {
            return false;
        };
        for i in 0..3 {
            lo[i] = lo[i].min(x[i]);
            hi[i] = hi[i].max(x[i]);
        }
        rows.push(x);
    }
    if (0..3).any(|i| hi[i] - lo[i] > 255) {
        return false;
    }
    out.extend([3, sep]);
    for i in 0..3 {
        out.extend_from_slice(&lo[i].to_le_bytes());
        out.push((hi[i] - lo[i]) as u8);
        out.extend(rows.iter().map(|x| (x[i] - lo[i]) as u8));
    }
    true
}
fn decimal(mut n: u16) -> [u8; 6] {
    let mut s = [0; 6];
    let mut d = 1;
    while n / d >= 10 {
        d *= 10;
    }
    let mut i = 1;
    while d != 0 {
        s[i] = b'0' + (n / d) as u8;
        i += 1;
        n %= d;
        d /= 10;
    }
    s[0] = i as u8 - 1;
    s
}
#[inline(always)]
fn cell_hash(v: &[u8]) -> u64 {
    let mut h = 0x9e3779b185ebca87u64 ^ (v.len() as u64).wrapping_mul(0xc2b2ae3d27d4eb4f);
    let mut p = v.as_ptr();
    let mut n = v.len();
    unsafe {
        while n >= 8 {
            h = (h ^ p.cast::<u64>().read_unaligned().to_le()).wrapping_mul(0xc2b2ae3d27d4eb4f);
            p = p.add(8);
            n -= 8;
        }
        if n >= 4 {
            h = (h ^ u64::from(p.cast::<u32>().read_unaligned().to_le()))
                .wrapping_mul(0x9e3779b185ebca87);
            p = p.add(4);
            n -= 4;
        }
        while n > 0 {
            h = (h ^ u64::from(*p)).wrapping_mul(0x9e3779b185ebca87);
            p = p.add(1);
            n -= 1;
        }
    }
    (h ^ (h >> 31)).wrapping_mul(0xc2b2ae3d27d4eb4f)
}

fn read_numbers<'a>(p: &mut &'a [u8], count: usize) -> Result<Cells<'a>> {
    let sep = take(p, 1)?[0];
    let mut books = Box::new([[[0u8; 6]; 256]; 3]);
    let mut ix = [&[][..]; 3];
    for i in 0..3 {
        let base = u16::from_le_bytes(take(p, 2)?.try_into().unwrap());
        let span = take(p, 1)?[0];
        if u32::from(base) + u32::from(span) > 9999 {
            return Err(bad());
        }
        for j in 0..=span {
            books[i][j as usize] = decimal(base + u16::from(j));
        }
        ix[i] = take(p, count)?;
        if span < 255 {
            #[cfg(target_arch = "aarch64")]
            {
                use std::arch::aarch64::*;
                unsafe {
                    let mut hi = vdupq_n_u8(0);
                    let mut j = 0usize;
                    let ip = ix[i].as_ptr();
                    while j + 16 <= count {
                        hi = vmaxq_u8(hi, vld1q_u8(ip.add(j)));
                        j += 16;
                    }
                    if vmaxvq_u8(hi) > span {
                        return Err(bad());
                    }
                    while j < count {
                        if *ip.add(j) > span {
                            return Err(bad());
                        }
                        j += 1;
                    }
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            if ix[i].iter().any(|&v| v > span) {
                return Err(bad());
            }
        }
    }
    Ok(Cells::Numbers { sep, books, ix })
}
fn cells(s: &[&[u8]], out: &mut Vec<u8>, split_ok: bool, level: u8) {
    if split_ok && numbers(s, out) {
        return;
    }
    thread_local! {
        static DYN_HT: std::cell::RefCell<(Vec<u32>, u32)> = const {
            std::cell::RefCell::new((Vec::new(), 1))
        };
    }
    let mut dict: Vec<&[u8]> = Vec::with_capacity(s.len().min(4096));
    let mut ids = Vec::with_capacity(s.len());
    let mut high_card = false;
    DYN_HT.with_borrow_mut(|(ht, gen_id)| {
        let slots = (s.len() * 2).next_power_of_two().max(16);
        let shift = 64 - slots.ilog2();
        let mask = slots - 1;
        if ht.len() < slots {
            ht.resize(slots, 0);
        }
        let table = &mut ht[..slots];
        let use_gen = s.len() < (1 << 20);
        let gen_hi: u32 = if use_gen {
            *gen_id = (*gen_id + 1) & 0xfff;
            if *gen_id == 0 {
                table.fill(0);
                *gen_id = 1;
            }
            *gen_id << 20
        } else {
            table.fill(0);
            0
        };
        let mut last_val: &[u8] = &[];
        let mut last_id = u32::MAX;
        for (idx, &v) in s.iter().enumerate() {
            let id = if last_id != u32::MAX && v == last_val {
                last_id as usize
            } else {
                let mut slot = (cell_hash(v) >> shift) as usize;
                let found = loop {
                    let entry = unsafe { *table.get_unchecked(slot) };
                    let empty = if use_gen {
                        (entry & 0xfff0_0000) != gen_hi
                    } else {
                        entry == 0
                    };
                    if empty {
                        let id = dict.len();
                        dict.push(v);
                        unsafe {
                            *table.get_unchecked_mut(slot) = if use_gen {
                                gen_hi | (id as u32)
                            } else {
                                (id + 1) as u32
                            };
                        }
                        break id;
                    }
                    let k = if use_gen {
                        (entry & 0x000f_ffff) as usize
                    } else {
                        (entry - 1) as usize
                    };
                    if unsafe { *dict.get_unchecked(k) } == v {
                        break k;
                    }
                    slot = (slot + 1) & mask;
                };
                last_val = v;
                last_id = found as u32;
                found
            };
            ids.push(id);
            if level <= 1 && idx == 255 && dict.len() > 192 {
                high_card = true;
                break;
            }
        }
    });
    if (high_card || dict.len() * 3 > s.len())
        && split_ok
        && let Some(&sep) = s
            .first()
            .and_then(|v| v.iter().find(|x| !x.is_ascii_digit()))
        && let Some(pieces) = s.iter().map(|v| split(v, sep)).collect::<Option<Vec<_>>>()
    {
        out.extend([2, sep]);
        for j in 0..3 {
            let col: Vec<_> = pieces.iter().map(|p| p[j]).collect();
            cells(&col, out, false, level);
        }
        return;
    }
    let unique = !high_card && dict.len() * 2 < s.len() && dict.len() <= 65535;
    out.push(u8::from(unique));
    let rows = if unique { dict.as_slice() } else { s };
    wr(rows.len(), out);
    let lens: Vec<_> = rows.iter().map(|v| v.len() as u8).collect();
    entropy(&lens, out, level);
    let mut text = Vec::with_capacity(rows.iter().map(|v| v.len()).sum());
    for r in rows {
        text.extend_from_slice(r);
    }
    entropy(&text, out, level);
    if unique && dict.len() > 1 {
        let low: Vec<_> = ids.iter().map(|&i| i as u8).collect();
        entropy(&low, out, level);
        if dict.len() > 256 {
            let high: Vec<_> = ids.iter().map(|&i| (i >> 8) as u8).collect();
            entropy(&high, out, level);
        }
    }
}
pub(crate) fn pack(s: &[u8], start: usize, pl: &Plan, level: u8) -> Vec<u8> {
    let i = pl.starts.partition_point(|&x| x < start);
    let j = pl
        .starts
        .partition_point(|&x| x <= start + s.len())
        .saturating_sub(1);
    if i >= j {
        let mut v = vec![0];
        v.extend_from_slice(s);
        return v;
    }
    let pre = pl.starts[i] - start;
    let end = pl.starts[j] - start;
    let nr_est = j - i;
    let mut out = Vec::with_capacity(s.len() / 2 + 256);
    out.extend([71, pl.head as u8, pl.fixed as u8, pl.cut as u8]);
    for k in [pre, s.len() - end, nr_est] {
        wr(k, &mut out);
    }
    out.extend_from_slice(&s[..pre]);
    out.extend_from_slice(&s[end..]);
    let mut order = Vec::with_capacity(nr_est);
    let mut exc = Vec::new();
    let mut heads = Vec::with_capacity(nr_est);
    let mut free = Vec::with_capacity(nr_est * pl.cut);
    let mut col: [Vec<&[u8]>; 4] = [
        Vec::with_capacity(nr_est),
        Vec::with_capacity(nr_est),
        Vec::with_capacity(nr_est),
        Vec::with_capacity(nr_est),
    ];
    for range in pl.starts[i..=j].windows(2) {
        let r = &s[range[0] - start..range[1] - start];
        let (n, p, pad) = record(r).unwrap();
        if r[0] == (if (p.len() + 3) % 4 == 0 { 1 } else { 3 })
            && r[n - pad..].iter().all(|&v| v == 0)
            && let Some(val) = fields(p, pl.head, pl.fixed)
        {
            order.push(1);
            heads.push(&p[..pl.head]);
            free.extend_from_slice(&val[2][..pl.cut]);
            col[0].push(val[0]);
            col[1].push(val[1]);
            col[2].push(&val[2][pl.cut..]);
            col[3].push(val[3]);
        } else {
            order.push(0);
            wr(r.len(), &mut exc);
            exc.extend_from_slice(r);
        }
    }
    entropy(&order, &mut out, level);
    fastbytes::put(&exc, &mut out);
    wr(heads.len(), &mut out);
    let nh = heads.len();
    let mut head_cols = vec![0u8; pl.head * nh];
    for (i, &r) in heads.iter().enumerate() {
        for j in 0..pl.head {
            unsafe { *head_cols.get_unchecked_mut(j * nh + i) = *r.get_unchecked(j) };
        }
    }
    for j in 0..pl.head {
        entropy(&head_cols[j * nh..(j + 1) * nh], &mut out, level);
    }
    entropy(&free, &mut out, level);
    for c in col {
        cells(&c, &mut out, true, level);
    }
    if out.len() > s.len() {
        out.truncate(0);
        out.push(0);
        out.extend_from_slice(s);
    }
    out
}
enum Cells<'a> {
    Direct {
        off: Vec<(u32, u8)>,
        txt: Cow<'a, [u8]>,
    },
    Const {
        val: Vec<u8>,
    },
    Dict8 {
        off: Vec<(u32, u8)>,
        txt: Cow<'a, [u8]>,
        ids: Cow<'a, [u8]>,
    },
    Dict16 {
        off: Vec<(u32, u8)>,
        txt: Cow<'a, [u8]>,
        ids: Vec<u16>,
    },
    Numbers {
        sep: u8,
        books: Box<[[[u8; 6]; 256]; 3]>,
        ix: [&'a [u8]; 3],
    },
}
impl<'a> Cells<'a> {
    #[inline(always)]
    fn len_at(&self, i: usize) -> usize {
        match self {
            Cells::Direct { off, .. } => unsafe { off.get_unchecked(i).1 as usize },
            Cells::Const { val } => val.len(),
            Cells::Dict8 { off, ids, .. } => unsafe {
                off.get_unchecked(*ids.get_unchecked(i) as usize).1 as usize
            },
            Cells::Dict16 { off, ids, .. } => unsafe {
                off.get_unchecked(*ids.get_unchecked(i) as usize).1 as usize
            },
            Cells::Numbers { books, ix, .. } => unsafe {
                let n0 = books[0].get_unchecked(*ix[0].get_unchecked(i) as usize)[0] as usize;
                let n1 = books[1].get_unchecked(*ix[1].get_unchecked(i) as usize)[0] as usize;
                let n2 = books[2].get_unchecked(*ix[2].get_unchecked(i) as usize)[0] as usize;
                n0 + n1 + n2 + 2
            },
        }
    }
    #[inline(always)]
    unsafe fn write_at(&self, i: usize, dst: *mut u8) -> usize {
        unsafe {
            match self {
                Cells::Direct { off, txt } => {
                    let (a, n) = *off.get_unchecked(i);
                    let nu = n as usize;
                    std::ptr::copy_nonoverlapping(txt.as_ptr().add(a as usize), dst, nu);
                    nu
                }
                Cells::Const { val } => {
                    std::ptr::copy_nonoverlapping(val.as_ptr(), dst, val.len());
                    val.len()
                }
                Cells::Dict8 { off, txt, ids } => {
                    let (a, n) = *off.get_unchecked(*ids.get_unchecked(i) as usize);
                    let nu = n as usize;
                    std::ptr::copy_nonoverlapping(txt.as_ptr().add(a as usize), dst, nu);
                    nu
                }
                Cells::Dict16 { off, txt, ids } => {
                    let (a, n) = *off.get_unchecked(*ids.get_unchecked(i) as usize);
                    let nu = n as usize;
                    std::ptr::copy_nonoverlapping(txt.as_ptr().add(a as usize), dst, nu);
                    nu
                }
                Cells::Numbers { sep, books, ix } => {
                    let t0 = books[0].get_unchecked(*ix[0].get_unchecked(i) as usize);
                    let t1 = books[1].get_unchecked(*ix[1].get_unchecked(i) as usize);
                    let t2 = books[2].get_unchecked(*ix[2].get_unchecked(i) as usize);
                    let n0 = t0[0] as usize;
                    let n1 = t1[0] as usize;
                    let n2 = t2[0] as usize;
                    std::ptr::copy_nonoverlapping(t0.as_ptr().add(1), dst, n0);
                    *dst.add(n0) = *sep;
                    std::ptr::copy_nonoverlapping(t1.as_ptr().add(1), dst.add(n0 + 1), n1);
                    *dst.add(n0 + 1 + n1) = *sep;
                    std::ptr::copy_nonoverlapping(t2.as_ptr().add(1), dst.add(n0 + n1 + 2), n2);
                    n0 + n1 + n2 + 2
                }
            }
        }
    }
    #[inline(always)]
    fn slice_at(&self, i: usize) -> &[u8] {
        match self {
            Cells::Direct { off, txt } => {
                let (a, n) = off[i];
                &txt[a as usize..a as usize + usize::from(n)]
            }
            Cells::Const { val } => val,
            Cells::Dict8 { off, txt, ids } => {
                let (a, n) = off[ids[i] as usize];
                &txt[a as usize..a as usize + usize::from(n)]
            }
            Cells::Dict16 { off, txt, ids } => {
                let (a, n) = off[ids[i] as usize];
                &txt[a as usize..a as usize + usize::from(n)]
            }
            Cells::Numbers { .. } => unreachable!(),
        }
    }
}
fn read_cells<'a>(
    p: &mut &'a [u8],
    count: usize,
    limit: usize,
    split_ok: bool,
) -> Result<Cells<'a>> {
    let tag = take(p, 1)?[0];
    if tag == 3 && split_ok {
        return read_numbers(p, count);
    }
    if tag == 2 && split_ok {
        let sep = take(p, 1)?[0];
        let a = read_cells(p, count, limit, false)?;
        let b = read_cells(p, count, limit, false)?;
        let c = read_cells(p, count, limit, false)?;
        let mut off = Vec::with_capacity(count);
        let mut txt = Vec::with_capacity((count * 12).min(limit));
        for i in 0..count {
            let (x, y, z) = (a.slice_at(i), b.slice_at(i), c.slice_at(i));
            let n = x.len() + y.len() + z.len() + 2;
            if n > 255 || txt.len() + n > limit {
                return Err(bad());
            }
            off.push((txt.len() as u32, n as u8));
            txt.extend_from_slice(x);
            txt.push(sep);
            txt.extend_from_slice(y);
            txt.push(sep);
            txt.extend_from_slice(z);
        }
        return Ok(Cells::Direct {
            off,
            txt: Cow::Owned(txt),
        });
    }
    let n = u32in(p)?;
    if n > count || tag > 1 || tag == 0 && n != count || tag == 1 && (n == 0 || n > 65535) {
        return Err(bad());
    }
    let lengths = plain(p, n)?;
    if lengths.len() != n {
        return Err(bad());
    }
    let mut end = 0usize;
    let mut off = Vec::with_capacity(n);
    for &v in &*lengths {
        off.push((end as u32, v));
        end += usize::from(v);
    }
    if end > limit {
        return Err(bad());
    }
    let txt = plain(p, end)?;
    if txt.len() != end {
        return Err(bad());
    }
    if tag == 0 {
        return Ok(Cells::Direct { off, txt });
    }
    if n == 1 {
        return Ok(Cells::Const {
            val: txt.into_owned(),
        });
    }
    let lo = plain(p, count)?;
    if lo.len() != count {
        return Err(bad());
    }
    if n <= 256 {
        if n < 256 {
            let max_id = (n - 1) as u8;
            #[cfg(target_arch = "aarch64")]
            {
                use std::arch::aarch64::*;
                unsafe {
                    let mut hi = vdupq_n_u8(0);
                    let mut j = 0usize;
                    let ip = lo.as_ptr();
                    while j + 16 <= count {
                        hi = vmaxq_u8(hi, vld1q_u8(ip.add(j)));
                        j += 16;
                    }
                    if vmaxvq_u8(hi) > max_id {
                        return Err(bad());
                    }
                    while j < count {
                        if *ip.add(j) > max_id {
                            return Err(bad());
                        }
                        j += 1;
                    }
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            if lo.iter().any(|&v| v > max_id) {
                return Err(bad());
            }
        }
        return Ok(Cells::Dict8 { off, txt, ids: lo });
    }
    let hi = plain(p, count)?;
    if hi.len() != count {
        return Err(bad());
    }
    let mut ids = Vec::with_capacity(count);
    for (&l, &h) in lo.iter().zip(&*hi) {
        let id = u16::from(l) | (u16::from(h) << 8);
        if usize::from(id) >= n {
            return Err(bad());
        }
        ids.push(id);
    }
    Ok(Cells::Dict16 { off, txt, ids })
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let pr = take(&mut p, 3)?;
    let (h, f, cut) = (usize::from(pr[0]), usize::from(pr[1]), usize::from(pr[2]));
    if h > 64 || f > 96 || cut > f {
        return Err(bad());
    }
    let pre = u32in(&mut p)?;
    let tail = u32in(&mut p)?;
    let rows = u32in(&mut p)?;
    if pre > dst.len() || tail > dst.len() - pre || rows > (dst.len() - pre - tail) / 4 {
        return Err(bad());
    }
    dst[..pre].copy_from_slice(take(&mut p, pre)?);
    let end = dst.len() - tail;
    dst[end..].copy_from_slice(take(&mut p, tail)?);
    let order = plain(&mut p, rows)?;
    if order.len() != rows {
        return Err(bad());
    }
    let ex = fastbytes::get(&mut p, dst.len() + rows * 4)?;
    let mut exc = &*ex;
    let nr = u32in(&mut p)?;
    if nr > rows || nr * (h + f + 3) > dst.len() {
        return Err(bad());
    }
    let mut prefix_cols: Vec<Cow<'_, [u8]>> = Vec::with_capacity(h);
    for _ in 0..h {
        let col = plain(&mut p, nr)?;
        if col.len() != nr {
            return Err(bad());
        }
        prefix_cols.push(col);
    }
    let free = plain(&mut p, nr * cut)?;
    if free.len() != nr * cut {
        return Err(bad());
    }
    let col = [
        read_cells(&mut p, nr, dst.len(), true)?,
        read_cells(&mut p, nr, dst.len(), true)?,
        read_cells(&mut p, nr, dst.len(), true)?,
        read_cells(&mut p, nr, dst.len(), true)?,
    ];
    if !p.is_empty() {
        return Err(bad());
    }
    let mut col_ptrs = [std::ptr::null::<u8>(); 64];
    for (j, c) in prefix_cols.iter().enumerate() {
        col_ptrs[j] = c.as_ptr();
    }
    let free_ptr = free.as_ptr();
    let mut strip = [[0u8; 64]; 8];
    let mut strip_base = usize::MAX;
    let mut i = 0usize;
    let mut out_ptr = unsafe { dst.as_mut_ptr().add(pre) };
    let out_end = unsafe { dst.as_mut_ptr().add(end) };
    let c_expected = f - cut;
    for &tag in &*order {
        if tag == 0 {
            let n = u32in(&mut exc)?;
            if (out_end as usize) - (out_ptr as usize) < n {
                return Err(bad());
            }
            let src = take(&mut exc, n)?;
            unsafe {
                std::ptr::copy_nonoverlapping(src.as_ptr(), out_ptr, n);
                out_ptr = out_ptr.add(n);
            }
            continue;
        }
        if tag != 1 || i >= nr {
            return Err(bad());
        }
        let la = col[0].len_at(i);
        let lb = col[1].len_at(i);
        let lc = col[2].len_at(i);
        let ld = col[3].len_at(i);
        if lc != c_expected {
            return Err(bad());
        }
        let n = h + f + 3 + la + lb + ld;
        let head = if (n + 3) % 4 == 0 { 3 } else { 4 };
        let pad = (4 - (n + head) % 4) % 4;
        let total = n + head + pad;
        if (out_end as usize) - (out_ptr as usize) < total {
            return Err(bad());
        }
        // Transpose 8 rows of `prefix_cols` at a time into L1-resident stack buffer!
        if h != 0 && (i & !7) != strip_base {
            strip_base = i & !7;
            let count8 = (nr - strip_base).min(8);
            unsafe {
                for j in 0..h {
                    let cp = (*col_ptrs.get_unchecked(j)).add(strip_base);
                    if count8 == 8 {
                        let w = cp.cast::<u64>().read_unaligned().to_le();
                        strip[0][j] = w as u8;
                        strip[1][j] = (w >> 8) as u8;
                        strip[2][j] = (w >> 16) as u8;
                        strip[3][j] = (w >> 24) as u8;
                        strip[4][j] = (w >> 32) as u8;
                        strip[5][j] = (w >> 40) as u8;
                        strip[6][j] = (w >> 48) as u8;
                        strip[7][j] = (w >> 56) as u8;
                    } else {
                        for r in 0..count8 {
                            strip[r][j] = *cp.add(r);
                        }
                    }
                }
            }
        }
        unsafe {
            *out_ptr = if head == 3 { 1 } else { 3 };
            let nb = (n as u16).to_be_bytes();
            *out_ptr.add(1) = nb[0];
            *out_ptr.add(2) = nb[1];
            if head == 4 {
                *out_ptr.add(3) = pad as u8;
            }
            let mut k = out_ptr.add(head);
            if h != 0 {
                std::ptr::copy_nonoverlapping(strip[i & 7].as_ptr(), k, h);
                k = k.add(h);
            }
            *k = la as u8;
            k = k.add(1);
            k = k.add(col[0].write_at(i, k));
            *k = lb as u8;
            k = k.add(1);
            k = k.add(col[1].write_at(i, k));
            if cut != 0 {
                std::ptr::copy_nonoverlapping(free_ptr.add(i * cut), k, cut);
                k = k.add(cut);
            }
            k = k.add(col[2].write_at(i, k));
            *k = ld as u8;
            k = k.add(1);
            k = k.add(col[3].write_at(i, k));
            if pad != 0 {
                k.write_bytes(0, pad);
            }
            out_ptr = out_ptr.add(total);
        }
        i += 1;
    }
    if !exc.is_empty() || out_ptr != out_end || i != nr {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inferred_fields_padding_and_partial_records() {
        let mut s = vec![];
        for i in 0..7200usize {
            let mut p = vec![0x90, 0xf1, 0, 0x88, 0xc5, i as u8, (i >> 8) as u8];
            if i % 207 == 0 {
                p.push(0);
            }
            let a = format!("{:04}.00", i % 23);
            let b = format!("{}/{}/{}", i % 12 + 1, i % 27 + 1, 1900 + i % 125);
            for x in [a, b] {
                p.push(x.len() as u8);
                p.extend_from_slice(x.as_bytes());
            }
            p.extend_from_slice(&(i as u64).to_be_bytes());
            p.extend_from_slice(b"fixed");
            let v = ["alpha", "cell two", "seven77"][i % 3];
            p.push(v.len() as u8);
            p.extend_from_slice(v.as_bytes());
            let h = if (p.len() + 3) % 4 == 0 { 3 } else { 4 };
            let pad = (4 - (p.len() + h) % 4) % 4;
            s.push(if h == 3 { 1 } else { 3 });
            s.extend_from_slice(&(p.len() as u16).to_be_bytes());
            if h == 4 {
                s.push(pad as u8);
            }
            s.extend_from_slice(&p);
            s.resize(s.len() + pad, if i % 137 == 0 { 0x57 } else { 0 });
        }
        let pl = detect(&s).unwrap();
        for start in [0, 7, 303] {
            let raw = &s[start..s.len() - 113];
            let f = pack(raw, start, &pl, 3);
            assert_eq!(f[0], 71);
            let mut d = vec![0; raw.len()];
            unpack(&f[1..], &mut d).unwrap();
            assert_eq!(d, raw);
            assert!(unpack(&f[1..f.len() - 1], &mut d).is_err());
        }
    }
}
