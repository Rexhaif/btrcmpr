use crate::{Result, bad, fastbytes, lz, take, u32in};

#[inline(always)]
fn next_line(s: &[u8]) -> usize {
    let n = s.len();
    let ptr = s.as_ptr();
    let mut i = 0usize;
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        let nl = vdupq_n_u8(10);
        while i + 32 <= n {
            let eq0 = vceqq_u8(vld1q_u8(ptr.add(i)), nl);
            let eq1 = vceqq_u8(vld1q_u8(ptr.add(i + 16)), nl);
            if vmaxvq_u8(vorrq_u8(eq0, eq1)) != 0 {
                let b0 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(eq0),
                )));
                if b0 != 0 {
                    return i + (b0.trailing_zeros() / 4) as usize + 1;
                }
                let b1 = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                    vreinterpretq_u16_u8(eq1),
                )));
                return i + 16 + (b1.trailing_zeros() / 4) as usize + 1;
            }
            i += 32;
        }
        if i + 16 <= n {
            let eq = vceqq_u8(vld1q_u8(ptr.add(i)), nl);
            let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(eq),
            )));
            if bits != 0 {
                return i + (bits.trailing_zeros() / 4) as usize + 1;
            }
            i += 16;
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    while i + 8 <= n {
        let x = unsafe { ptr.add(i).cast::<u64>().read_unaligned().to_le() } ^ 0x0a0a0a0a0a0a0a0a;
        let m = x.wrapping_sub(0x0101010101010101) & !x & 0x8080808080808080;
        if m != 0 {
            return i + (m.trailing_zeros() as usize / 8) + 1;
        }
        i += 8;
    }
    while i < n {
        if unsafe { *ptr.add(i) } == 10 {
            return i + 1;
        }
        i += 1;
    }
    n
}
pub(crate) fn detect(s: &[u8]) -> Option<[u8; 2]> {
    if s.len() < 256 << 10 {
        return None;
    }
    let (mut spaces, mut digits) = (0, 0);
    for i in 0..128 {
        let c = s[(s.len() - 1) * i / 127];
        spaces += usize::from(c == 32);
        digits += usize::from(c.is_ascii_digit());
    }
    if spaces < 26 || digits < 10 {
        return None;
    }
    let mut freq = [0usize; 161];
    let mut total = 0;
    for i in 0..4 {
        let start = (s.len() - 4096) * i / 3;
        let mut p = &s[start..start + 4096];
        let k = next_line(p);
        p = &p[k..];
        while !p.is_empty() {
            let n = next_line(p);
            if n <= 160 && p[n - 1] == 10 {
                freq[n] += 1;
            }
            total += n;
            p = &p[n..];
        }
    }
    let mut win = [0; 2];
    let mut sum = 0;
    for item in &mut win {
        let w = (12..freq.len()).max_by_key(|&i| freq[i] * i)?;
        let gain = freq[w] * w;
        if gain == 0 {
            return None;
        }
        sum += gain;
        freq[w] = 0;
        *item = w as u8;
    }
    (sum * 5 >= total * 3).then_some(win)
}

#[inline]
fn hash(s: &[u8]) -> u64 {
    let mut h = 0x9e3779b185ebca87u64;
    for v in s.chunks_exact(8) {
        h = (h ^ u64::from_le_bytes(v.try_into().unwrap())).wrapping_mul(0xc2b2ae3d27d4eb4f);
    }
    let t = s.len() & 7;
    if t != 0 {
        let tail = if s.len() >= 8 {
            u64::from_le_bytes(s[s.len() - 8..].try_into().unwrap()) >> (8 * (8 - t))
        } else {
            let mut x = 0u64;
            for (k, &v) in s.iter().enumerate() {
                x |= u64::from(v) << (8 * k);
            }
            x
        };
        h = (h ^ tail).wrapping_mul(0x9e3779b185ebca87);
    }
    (h ^ (h >> 31)).wrapping_mul(0xc2b2ae3d27d4eb4f)
}
pub(crate) fn boundaries(s: &[u8], widths: [u8; 2]) -> [[u8; 2]; 2] {
    let mut rows = [Vec::new(), Vec::new()];
    let span = s.len().min(4096);
    for k in 0..8 {
        let a = (s.len() - span) * k / 7;
        let mut p = &s[a..a + span];
        p = &p[next_line(p)..];
        while !p.is_empty() {
            let n = next_line(p);
            if p[n - 1] == 10 {
                for (g, &w) in rows.iter_mut().zip(&widths) {
                    if n == w as usize && g.len() < 256 {
                        g.push(&p[..n]);
                    }
                }
            }
            p = &p[n..];
        }
    }
    std::array::from_fn(|i| {
        let r = &rows[i];
        let w = widths[i] as usize;
        if r.len() < 16 {
            return [w as u8; 2];
        }
        let blank = |c: usize| r.iter().filter(|x| x[c] == 32).count() * 5 >= r.len() * 4;
        let cut: Vec<_> = std::iter::once(0)
            .chain((1..w).filter(|&j| blank(j) && !blank(j - 1)).take(24))
            .chain(std::iter::once(w))
            .collect();
        let l = cut.len();
        let mut costs = vec![0usize; l * l];
        for b in 1..l {
            for a in 0..b {
                let mut table = [0u64; 512];
                let mut ct = 0;
                let width = cut[b] - cut[a];
                for &x in r {
                    let h = hash(&x[cut[a]..cut[b]]) | 1;
                    let mut slot = (h >> 55) as usize;
                    while table[slot] != 0 && table[slot] != h {
                        slot = (slot + 1) & 511;
                    }
                    if table[slot] == 0 {
                        table[slot] = h;
                        ct += 1usize;
                    }
                }
                let bits = usize::BITS - (ct - 1).leading_zeros();
                costs[a * l + b] =
                    (ct * width * 8 + r.len() * bits as usize).min(r.len() * width * 8) + r.len();
            }
        }
        let mut best = (costs[l - 1], w, w);
        for i in 1..l - 1 {
            best = best.min((costs[i] + costs[i * l + l - 1], cut[i], w));
            for j in i + 1..l - 1 {
                best = best.min((
                    costs[i] + costs[i * l + j] + costs[j * l + l - 1],
                    cut[i],
                    cut[j],
                ));
            }
        }
        [best.1 as u8, best.2 as u8]
    })
}
fn book(s: &[u8], rows: &[u32], w: usize, cuts: [u8; 2], body: &mut Vec<u8>, level: u8) {
    body.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    if rows.is_empty() {
        return;
    }
    let sort_freq = level >= 2;
    let l1_fast = level == 1;
    static FT_HT: crate::Pool<(Vec<u32>, u32, Vec<u8>)> = crate::Pool::new();
    FT_HT.with(|| (Vec::new(), 1, Vec::new()), |(ht, gen_id, ids_u8)| {
        let mut a = 0;
        for b in [usize::from(cuts[0]), usize::from(cuts[1]), w] {
            if a == b {
                continue;
            }
            let width = b - a;
            body.push(width as u8);
            if l1_fast {
                // 2 KiB L1d-hot stack table for L01: only emit 1-byte dicts (`n <= 256`), bail immediately on high-card columns!
                let mut tab = [0u16; 512];
                let mut pool = [0u32; 256];
                let mut head_sig = [0u64; 256];
                let mut n = 0usize;
                ids_u8.clear();
                ids_u8.reserve(rows.len());
                let mut id_p = ids_u8.as_mut_ptr();
                let mut high_card = false;
                let sp = s.as_ptr();
                if width <= 8 {
                    let mut last_val = u64::MAX;
                    let mut last_id = 0u8;
                    let load_small = |p: *const u8| -> u64 {
                        unsafe {
                            if width == 8 {
                                p.cast::<u64>().read_unaligned().to_le()
                            } else if width >= 4 {
                                let lo = p.cast::<u32>().read_unaligned().to_le() as u64;
                                let hi = p.add(width - 4).cast::<u32>().read_unaligned().to_le() as u64;
                                lo | (hi << ((width - 4) * 8))
                            } else if width >= 2 {
                                let lo = p.cast::<u16>().read_unaligned().to_le() as u64;
                                let hi = p.add(width - 2).cast::<u16>().read_unaligned().to_le() as u64;
                                lo | (hi << ((width - 2) * 8))
                            } else {
                                *p as u64
                            }
                        }
                    };
                    for &row_off in rows {
                        let off = row_off as usize + a;
                        let val = load_small(unsafe { sp.add(off) });
                        if val == last_val && n != 0 {
                            unsafe {
                                *id_p = last_id;
                                id_p = id_p.add(1);
                            }
                            continue;
                        }
                        let mut slot = (val.wrapping_mul(0x9e3779b185ebca87) >> 55) as usize;
                        let id = loop {
                            let entry = unsafe { *tab.get_unchecked(slot) };
                            if entry == 0 {
                                if n == 256 {
                                    high_card = true;
                                    break 0u8;
                                }
                                let id = n;
                                pool[id] = off as u32;
                                head_sig[id] = val;
                                n += 1;
                                unsafe { *tab.get_unchecked_mut(slot) = (id + 1) as u16 };
                                break id as u8;
                            }
                            let k = (entry - 1) as usize;
                            if unsafe { *head_sig.get_unchecked(k) } == val {
                                break k as u8;
                            }
                            slot = (slot + 1) & 511;
                        };
                        if high_card {
                            break;
                        }
                        last_val = val;
                        last_id = id;
                        unsafe {
                            *id_p = id;
                            id_p = id_p.add(1);
                        }
                    }
                } else {
                    let mut last_off = usize::MAX;
                    let mut last_head = 0u64;
                    let mut last_tail = 0u64;
                    let mut last_id = 0u8;
                    let mid_off = width / 2 - 4;
                    let tail_off = width - 8;
                    for &row_off in rows {
                        let off = row_off as usize + a;
                        let vp = unsafe { sp.add(off) };
                        let hd = unsafe { vp.cast::<u64>().read_unaligned().to_le() };
                        let tl = unsafe { vp.add(tail_off).cast::<u64>().read_unaligned().to_le() };
                        if hd == last_head
                            && tl == last_tail
                            && last_off != usize::MAX
                            && (width <= 16
                                || unsafe {
                                    std::slice::from_raw_parts(sp.add(last_off + 8), width - 16)
                                        == std::slice::from_raw_parts(vp.add(8), width - 16)
                                })
                        {
                            unsafe {
                                *id_p = last_id;
                                id_p = id_p.add(1);
                            }
                            continue;
                        }
                        let md = if width > 16 {
                            unsafe { vp.add(mid_off).cast::<u64>().read_unaligned().to_le() }
                        } else {
                            0
                        };
                        let h = (hd ^ tl.rotate_left(17) ^ md.rotate_left(37))
                            .wrapping_mul(0x9e3779b185ebca87);
                        let mut slot = (h >> 55) as usize;
                        let v = unsafe { std::slice::from_raw_parts(vp, width) };
                        let id = loop {
                            let entry = unsafe { *tab.get_unchecked(slot) };
                            if entry == 0 {
                                if n == 256 {
                                    high_card = true;
                                    break 0u8;
                                }
                                let id = n;
                                pool[id] = off as u32;
                                head_sig[id] = hd ^ tl.rotate_left(13);
                                n += 1;
                                unsafe { *tab.get_unchecked_mut(slot) = (id + 1) as u16 };
                                break id as u8;
                            }
                            let k = (entry - 1) as usize;
                            if unsafe { *head_sig.get_unchecked(k) } == (hd ^ tl.rotate_left(13)) {
                                let pv = unsafe {
                                    std::slice::from_raw_parts(sp.add(pool[k] as usize), width)
                                };
                                if pv == v {
                                    break k as u8;
                                }
                            }
                            slot = (slot + 1) & 511;
                        };
                        if high_card {
                            break;
                        }
                        last_off = off;
                        last_head = hd;
                        last_tail = tl;
                        last_id = id;
                        unsafe {
                            *id_p = id;
                            id_p = id_p.add(1);
                        }
                    }
                }
                if !high_card {
                    unsafe { ids_u8.set_len(rows.len()) };
                }
                let bytes = usize::from(n > 1);
                if high_card || n * width + bytes * rows.len() >= width * rows.len() {
                    body.extend_from_slice(&0u32.to_le_bytes());
                    body.reserve(rows.len() * width);
                    let mut dst = unsafe { body.as_mut_ptr().add(body.len()) };
                    for &row_off in rows {
                        unsafe {
                            copy_cell(sp.add(row_off as usize + a), dst, width);
                            dst = dst.add(width);
                        }
                    }
                    unsafe { body.set_len(body.len() + rows.len() * width) };
                } else {
                    body.extend_from_slice(&(n as u32).to_le_bytes());
                    for &poff in &pool[..n] {
                        body.extend_from_slice(&s[poff as usize..poff as usize + width]);
                    }
                    if bytes == 1 {
                        body.extend_from_slice(ids_u8);
                    }
                }
                a = b;
                continue;
            }
            let slots = (rows.len() * 2).next_power_of_two();
            if ht.len() < slots {
                ht.resize(slots, 0);
            }
            let use_gen = rows.len() < (1 << 20);
            let gen_hi: u32 = if use_gen {
                *gen_id = (*gen_id + 1) & 0xfff;
                if *gen_id == 0 {
                    ht.fill(0);
                    *gen_id = 1;
                }
                *gen_id << 20
            } else {
                ht[..slots].fill(0);
                0
            };
            let index = &mut ht[..slots];
            let mut pool = Vec::<u32>::with_capacity(rows.len().min(4096));
            let mut ids = Vec::with_capacity(rows.len());
            let mut freq = if sort_freq {
                Vec::with_capacity(rows.len().min(4096))
            } else {
                Vec::new()
            };
            let shift = 64 - slots.ilog2();
            let mask = slots - 1;
            let sp = s.as_ptr();
            for &row_off in rows {
                let off = row_off as usize + a;
                let v = unsafe { std::slice::from_raw_parts(sp.add(off), width) };
                let mut slot = (hash(v) >> shift) as usize;
                let id = loop {
                    let entry = unsafe { *index.get_unchecked(slot) };
                    let empty = if use_gen {
                        (entry & 0xfff0_0000) != gen_hi
                    } else {
                        entry == 0
                    };
                    if empty {
                        let id = pool.len();
                        pool.push(off as u32);
                        if sort_freq {
                            freq.push(0u32);
                        }
                        unsafe {
                            *index.get_unchecked_mut(slot) = if use_gen {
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
                    let pv = unsafe { std::slice::from_raw_parts(sp.add(*pool.get_unchecked(k) as usize), width) };
                    if pv == v {
                        break k;
                    }
                    slot = (slot + 1) & mask;
                };
                ids.push(id);
                if sort_freq {
                    freq[id] += 1;
                }
            }
            let n = pool.len();
            let bytes = if n <= 1 {
                0
            } else if n <= 256 {
                1
            } else if n <= 65536 {
                2
            } else {
                3
            };
            if n * width + bytes * rows.len() >= width * rows.len() {
                body.extend_from_slice(&0u32.to_le_bytes());
                for &row_off in rows {
                    body.extend_from_slice(&s[row_off as usize + a..row_off as usize + b]);
                }
            } else {
                body.extend_from_slice(&(n as u32).to_le_bytes());
                if sort_freq {
                    let mut ord: Vec<_> = (0..n).collect();
                    ord.sort_unstable_by_key(|&i| (std::cmp::Reverse(freq[i]), i));
                    let mut rank = vec![0; n];
                    for (j, &i) in ord.iter().enumerate() {
                        rank[i] = j;
                        let poff = pool[i] as usize;
                        body.extend_from_slice(&s[poff..poff + width]);
                    }
                    for byte in 0..bytes {
                        body.extend(ids.iter().map(|&i| (rank[i] >> (8 * byte)) as u8));
                    }
                } else {
                    for &poff in &pool {
                        body.extend_from_slice(&s[poff as usize..poff as usize + width]);
                    }
                    for byte in 0..bytes {
                        body.extend(ids.iter().map(|&i| (i >> (8 * byte)) as u8));
                    }
                }
            }
            a = b;
        }
    });
}
#[inline(always)]
unsafe fn copy_cell(s: *const u8, d: *mut u8, n: usize) {
    unsafe {
        if n >= 16 {
            let mut at = 0;
            while at + 16 < n {
                crate::lz::copy16(s.add(at), d.add(at));
                at += 16;
            }
            crate::lz::copy16(s.add(n - 16), d.add(n - 16));
        } else if n >= 8 {
            std::ptr::copy_nonoverlapping(s, d, 8);
            std::ptr::copy_nonoverlapping(s.add(n - 8), d.add(n - 8), 8);
        } else if n >= 4 {
            std::ptr::copy_nonoverlapping(s, d, 4);
            std::ptr::copy_nonoverlapping(s.add(n - 4), d.add(n - 4), 4);
        } else if n >= 2 {
            std::ptr::copy_nonoverlapping(s, d, 2);
            std::ptr::copy_nonoverlapping(s.add(n - 2), d.add(n - 2), 2);
        } else if n != 0 {
            *d = *s;
        }
    }
}
pub(crate) fn pack(s: &[u8], widths: [u8; 2], cuts: [[u8; 2]; 2], level: u8) -> Vec<u8> {
    static FT_ENC: crate::Pool<(Vec<u32>, Vec<u32>, Vec<u8>, Vec<u8>, Vec<u8>)> = crate::Pool::new();
    FT_ENC.with(
        || (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        |(g0, g1, order, raw, body)| {
        g0.clear();
        g1.clear();
        order.clear();
        raw.clear();
        body.clear();
        let w0 = usize::from(widths[0]);
        let w1 = usize::from(widths[1]);
        let est = s.len() / w0.min(w1).max(1) + 64;
        if g0.capacity() < est {
            g0.reserve(est);
        }
        if g1.capacity() < est {
            g1.reserve(est);
        }
        if order.capacity() < est + s.len() / 64 + 16 {
            order.reserve(est + s.len() / 64 + 16);
        }
        if body.capacity() < s.len() / 2 {
            body.reserve(s.len() / 2);
        }
        let mut g0_p = g0.as_mut_ptr();
        let mut g1_p = g1.as_mut_ptr();
        let mut ord_p = order.as_mut_ptr();
        let mut ord_lim = unsafe { ord_p.add(order.capacity() - 8) };
        let mut off = 0usize;
        while off < s.len() {
            let n = next_line(&s[off..]);
            if ord_p >= ord_lim {
                let olen = (ord_p as usize) - (order.as_ptr() as usize);
                unsafe { order.set_len(olen) };
                order.reserve(est);
                ord_p = unsafe { order.as_mut_ptr().add(olen) };
                ord_lim = unsafe { order.as_mut_ptr().add(order.capacity() - 8) };
            }
            if n < 255 {
                unsafe {
                    *ord_p = n as u8;
                    ord_p = ord_p.add(1);
                }
            } else {
                unsafe {
                    *ord_p = 255;
                    ord_p.add(1).cast::<u32>().write_unaligned((n as u32).to_le());
                    ord_p = ord_p.add(5);
                }
            }
            if n == w0 {
                unsafe {
                    *g0_p = off as u32;
                    g0_p = g0_p.add(1);
                }
            } else if n == w1 {
                unsafe {
                    *g1_p = off as u32;
                    g1_p = g1_p.add(1);
                }
            } else {
                raw.extend_from_slice(&s[off..off + n]);
            }
            off += n;
        }
        unsafe {
            g0.set_len((g0_p as usize - g0.as_ptr() as usize) / 4);
            g1.set_len((g1_p as usize - g1.as_ptr() as usize) / 4);
            order.set_len(ord_p as usize - order.as_ptr() as usize);
        }
        body.extend_from_slice(&(order.len() as u32).to_le_bytes());
        body.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        body.extend_from_slice(order);
        body.extend_from_slice(raw);
        book(s, g0, w0, cuts[0], body, level);
        book(s, g1, w1, cuts[1], body, level);
        let mut out = vec![68, widths[0], widths[1]];
        out.push(1);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        let coded = if level <= 1 {
            lz::lite::encode_l1_turbo(body)
        } else if level <= 3 {
            lz::lite::encode_l1(body)
        } else if level <= 13 {
            lz::bucket_lazy(body, level, true, false)
        } else {
            lz::optimal(body, level)
        };
        out.extend(coded);
        if out.len() > s.len() {
            out.clear();
            out.push(0);
            out.extend_from_slice(s);
        }
        out
    })
}

#[derive(Default, Clone, Copy)]
struct Cell<'a> {
    w: usize,
    n: usize,
    bytes: usize,
    values: &'a [u8],
    ids: &'a [u8],
}
struct Rows<'a> {
    width: usize,
    count: usize,
    at: usize,
    len: usize,
    cells: [Cell<'a>; 3],
}
impl<'a> Rows<'a> {
    fn read(p: &mut &'a [u8], width: usize, limit: usize) -> Result<Self> {
        let count = u32in(p)?;
        if count > limit / width {
            return Err(bad());
        }
        let mut r = Self {
            width,
            count,
            at: 0,
            len: 0,
            cells: [Cell::default(); 3],
        };
        let mut used = 0;
        while count != 0 && used < width {
            let w = usize::from(take(p, 1)?[0]);
            let n = u32in(p)?;
            if r.len == 3 || w == 0 || w > width - used || n > count {
                return Err(bad());
            }
            let bytes = if n <= 1 {
                0
            } else if n <= 256 {
                1
            } else if n <= 65536 {
                2
            } else {
                3
            };
            let values = take(p, if n == 0 { count * w } else { n * w })?;
            let ids = take(p, count * bytes)?;
            if bytes == 1 && n < 256 {
                #[cfg(target_arch = "aarch64")]
                let mx = unsafe {
                    use std::arch::aarch64::*;
                    let mut vmx = vdupq_n_u8(0);
                    let mut k = 0usize;
                    let ip = ids.as_ptr();
                    while k + 16 <= ids.len() {
                        vmx = vmaxq_u8(vmx, vld1q_u8(ip.add(k)));
                        k += 16;
                    }
                    let mut m = vmaxvq_u8(vmx);
                    while k < ids.len() {
                        m = m.max(*ip.add(k));
                        k += 1;
                    }
                    m
                };
                #[cfg(not(target_arch = "aarch64"))]
                let mx = ids.iter().copied().max().unwrap_or(0);
                if usize::from(mx) >= n {
                    return Err(bad());
                }
            }
            r.cells[r.len] = Cell {
                w,
                n,
                bytes,
                values,
                ids,
            };
            r.len += 1;
            used += w;
        }
        Ok(r)
    }
    #[inline]
    fn copy(&mut self, dst: &mut [u8], n: usize) -> Result<()> {
        if n > self.count - self.at {
            return Err(bad());
        }
        // Tile into 64-row (~4 KiB) L1d strips so all column passes hit L1d instead of 3x DRAM writes!
        const TILE: usize = 64;
        let stride = self.width;
        let mut done = 0usize;
        while done < n {
            let chunk = (n - done).min(TILE);
            let offset = self.at + done;
            let base_dst = unsafe { dst.as_mut_ptr().add(done * stride) };
            let mut col = 0;
            for c in &self.cells[..self.len] {
                let w = c.w;
                let vptr = c.values.as_ptr();
                let iptr = c.ids.as_ptr();
                let mut row_p = unsafe { base_dst.add(col) };
                match (c.n, c.bytes) {
                    (0, _) => unsafe {
                        let mut sp = vptr.add(offset * w);
                        if w >= 16 && w <= 32 {
                            let tail = w - 16;
                            for _ in 0..chunk {
                                crate::lz::copy16(sp, row_p);
                                crate::lz::copy16(sp.add(tail), row_p.add(tail));
                                sp = sp.add(w);
                                row_p = row_p.add(stride);
                            }
                        } else if w >= 8 && w < 16 {
                            let tail = w - 8;
                            for _ in 0..chunk {
                                std::ptr::copy_nonoverlapping(sp, row_p, 8);
                                std::ptr::copy_nonoverlapping(sp.add(tail), row_p.add(tail), 8);
                                sp = sp.add(w);
                                row_p = row_p.add(stride);
                            }
                        } else {
                            for _ in 0..chunk {
                                copy_cell(sp, row_p, w);
                                sp = sp.add(w);
                                row_p = row_p.add(stride);
                            }
                        }
                    },
                    (_, 0) => unsafe {
                        for _ in 0..chunk {
                            copy_cell(vptr, row_p, w);
                            row_p = row_p.add(stride);
                        }
                    },
                    (_, 1) => unsafe {
                        let ip = iptr.add(offset);
                        if w >= 16 && w <= 32 {
                            let tail = w - 16;
                            for k in 0..chunk {
                                let sp = vptr.add(usize::from(*ip.add(k)) * w);
                                crate::lz::copy16(sp, row_p);
                                crate::lz::copy16(sp.add(tail), row_p.add(tail));
                                row_p = row_p.add(stride);
                            }
                        } else if w >= 33 && w <= 48 {
                            let tail = w - 16;
                            for k in 0..chunk {
                                let sp = vptr.add(usize::from(*ip.add(k)) * w);
                                crate::lz::copy16(sp, row_p);
                                crate::lz::copy16(sp.add(16), row_p.add(16));
                                crate::lz::copy16(sp.add(tail), row_p.add(tail));
                                row_p = row_p.add(stride);
                            }
                        } else if w >= 8 && w < 16 {
                            let tail = w - 8;
                            for k in 0..chunk {
                                let sp = vptr.add(usize::from(*ip.add(k)) * w);
                                std::ptr::copy_nonoverlapping(sp, row_p, 8);
                                std::ptr::copy_nonoverlapping(sp.add(tail), row_p.add(tail), 8);
                                row_p = row_p.add(stride);
                            }
                        } else {
                            for k in 0..chunk {
                                let id = usize::from(*ip.add(k));
                                copy_cell(vptr.add(id * w), row_p, w);
                                row_p = row_p.add(stride);
                            }
                        }
                    },
                    (_, 2) => {
                        let lo = unsafe { iptr.add(offset) };
                        let hi = unsafe { iptr.add(self.count + offset) };
                        for k in 0..chunk {
                            let id =
                                unsafe { usize::from(*lo.add(k)) | (usize::from(*hi.add(k)) << 8) };
                            if id >= c.n {
                                return Err(bad());
                            }
                            unsafe {
                                copy_cell(vptr.add(id * w), row_p, w);
                                row_p = row_p.add(stride);
                            }
                        }
                    }
                    _ => {
                        let b0 = unsafe { iptr.add(offset) };
                        let b1 = unsafe { iptr.add(self.count + offset) };
                        let b2 = unsafe { iptr.add(2 * self.count + offset) };
                        for k in 0..chunk {
                            let id = unsafe {
                                usize::from(*b0.add(k))
                                    | (usize::from(*b1.add(k)) << 8)
                                    | (usize::from(*b2.add(k)) << 16)
                            };
                            if id >= c.n {
                                return Err(bad());
                            }
                            unsafe {
                                copy_cell(vptr.add(id * w), row_p, w);
                                row_p = row_p.add(stride);
                            }
                        }
                    }
                }
                col += w;
            }
            done += chunk;
        }
        self.at += n;
        Ok(())
    }
}
pub(crate) fn unpack(mut p: &[u8], dst: &mut [u8]) -> Result<()> {
    let h = take(&mut p, 3)?;
    let (w, v) = (usize::from(h[0]), usize::from(h[1]));
    if !(12..=160).contains(&w) || !(12..=160).contains(&v) || w == v {
        return Err(bad());
    }
    let cap = dst.len() * 2 + 4096;
    static FT_DEC: crate::Pool<Vec<u8>> = crate::Pool::new();
    FT_DEC.with(Vec::new, |dec_buf| {
    let body_cow;
    let mut p: &[u8] = match h[2] {
        0 => {
            body_cow = fastbytes::get(&mut p, cap)?;
            if !p.is_empty() {
                return Err(bad());
            }
            &*body_cow
        }
        1 => {
            let sz = u32in(&mut p)?;
            if sz > cap || !matches!(p.first(), Some(1 | 13 | 16 | 17 | 41 | 44)) {
                return Err(bad());
            }
            dec_buf.clear();
            dec_buf.reserve(sz);
            unsafe { dec_buf.set_len(sz) };
            crate::decode(p, dec_buf)?;
            dec_buf.as_slice()
        }
        _ => return Err(bad()),
    };
    let os = u32in(&mut p)?;
    let rs = u32in(&mut p)?;
    let mut order = take(&mut p, os)?;
    let mut raw = take(&mut p, rs)?;
    let mut groups = [
        Rows::read(&mut p, w, dst.len())?,
        Rows::read(&mut p, v, dst.len())?,
    ];
    if !p.is_empty() {
        return Err(bad());
    }
    let mut out = dst;
    while !order.is_empty() {
        let c = take(&mut order, 1)?[0];
        let mut n = usize::from(c);
        if n == w || n == v {
            let extra = {
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    use std::arch::aarch64::*;
                    let op = order.as_ptr();
                    let olen = order.len();
                    let vc = vdupq_n_u8(c);
                    let mut k = 0usize;
                    let mut found = olen;
                    while k + 16 <= olen {
                        let ne = vmvnq_u8(vceqq_u8(vld1q_u8(op.add(k)), vc));
                        if vmaxvq_u8(ne) != 0 {
                            let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(
                                vshrn_n_u16::<4>(vreinterpretq_u16_u8(ne)),
                            ));
                            found = k + (bits.trailing_zeros() / 4) as usize;
                            break;
                        }
                        k += 16;
                    }
                    if found == olen {
                        while k < olen && *op.add(k) == c {
                            k += 1;
                        }
                        found = k;
                    }
                    found
                }
                #[cfg(not(target_arch = "aarch64"))]
                {
                    order.iter().position(|&x| x != c).unwrap_or(order.len())
                }
            };
            order = &order[extra..];
            let count = extra + 1;
            n *= count;
            let (d, rest) = out.split_at_mut_checked(n).ok_or_else(bad)?;
            out = rest;
            groups[usize::from(usize::from(c) == v)].copy(d, count)?;
        } else {
            if n == 255 {
                n = u32in(&mut order)?;
            }
            if n == 0 {
                return Err(bad());
            }
            let (d, rest) = out.split_at_mut_checked(n).ok_or_else(bad)?;
            out = rest;
            crate::copy_bytes(take(&mut raw, n)?, d);
        }
    }
    if !out.is_empty() || !raw.is_empty() || groups.iter().any(|g| g.at != g.count) {
        return Err(bad());
    }
    Ok(())
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_widths_and_arbitrary_block_edges() {
        let mut s = vec![b'x'; 360];
        s.push(10);
        for i in 0..3000 {
            s.extend_from_slice(format!("{i:08}     {:05}\n", i % 39).as_bytes());
            if i % 3 == 0 {
                s.extend_from_slice(b"a short line\n");
            }
            if i % 37 == 0 {
                s.extend_from_slice(b"\n");
            }
        }
        s.extend_from_slice(b"partial row");
        for lv in [1, 3, 22] {
            let f = pack(&s, [19, 13], boundaries(&s, [19, 13]), lv);
            assert_eq!(f[0], 68);
            let mut out = vec![0; s.len()];
            unpack(&f[1..], &mut out).unwrap();
            assert_eq!(s, out);
            assert!(unpack(&f[1..f.len() - 1], &mut out).is_err());
        }
    }
}
