use crate::{Result, bad, take};

#[inline]
fn value<const W: usize>(r: &[u8], a: usize) -> u32 {
    let mut b = [0; 4];
    b[..W].copy_from_slice(&r[a..a + W]);
    u32::from_le_bytes(b)
}
fn put<const W: usize>(rs: &[u8], width: usize, a: usize, out: &mut Vec<u8>) {
    let n = rs.len() / width;
    let cap = (n / 3).clamp(1, 4095);
    let slots = (cap * 2).next_power_of_two();
    let mut table = vec![0u16; slots];
    let mut dict = vec![];
    let mut ids = Vec::<u16>::with_capacity(n);
    let mut prev = 0;
    let mut last = 0;
    for r in rs.chunks_exact(width) {
        let x = value::<W>(r, a);
        let id = if x == prev && last != 0 {
            last - 1
        } else {
            let mut slot = (x.wrapping_mul(0x9e3779b1) >> (32 - slots.ilog2())) as usize;
            loop {
                let rank = table[slot];
                if rank == 0 {
                    dict.push(x);
                    table[slot] = dict.len() as u16;
                    break table[slot] - 1;
                }
                if dict[(rank - 1) as usize] == x {
                    break rank - 1;
                }
                slot = (slot + 1) & (slots - 1);
            }
        };
        if dict.len() > cap {
            break;
        }
        prev = x;
        last = id + 1;
        ids.push(id);
    }
    let bytes = if dict.len() < 2 {
        0
    } else if dict.len() <= 256 {
        1
    } else {
        2
    };
    if ids.len() != n || dict.len() * W + bytes * n >= n * W || dict.is_empty() {
        out.extend_from_slice(&0u16.to_le_bytes());
        for r in rs.chunks_exact(width) {
            out.extend_from_slice(&r[a..a + W]);
        }
        return;
    }
    out.extend_from_slice(&(dict.len() as u16).to_le_bytes());
    for x in dict {
        out.extend_from_slice(&x.to_le_bytes()[..W]);
    }
    match bytes {
        1 => out.extend(ids.iter().map(|&v| v as u8)),
        2 => {
            for i in ids {
                out.extend_from_slice(&i.to_le_bytes());
            }
        }
        _ => {}
    }
}
#[inline(always)]
unsafe fn store_w<const W: usize>(dst: *mut u8, v: u32) {
    unsafe {
        match W {
            1 => *dst = v as u8,
            2 => dst.cast::<u16>().write_unaligned((v as u16).to_le()),
            3 => {
                dst.cast::<u16>().write_unaligned((v as u16).to_le());
                *dst.add(2) = (v >> 16) as u8;
            }
            _ => dst.cast::<u32>().write_unaligned(v.to_le()),
        }
    }
}

enum ColOp<'a> {
    RawGap { a: usize, len: usize, data: &'a [u8] },
    RawSub { a: usize, w: usize, data: &'a [u8] },
    Const { a: usize, w: usize, val: u32 },
    Dict8 { a: usize, w: usize, dict: Box<[u32; 256]>, ids: &'a [u8] },
    Dict16 { a: usize, w: usize, dict: Vec<u32>, ids: &'a [u8] },
}

pub(super) struct Decoder<'a> {
    ops: Vec<ColOp<'a>>,
}

impl<'a> Decoder<'a> {
    pub(super) fn parse(p: &mut &'a [u8], n: usize, gaps: &[(usize, usize)]) -> Result<Self> {
        let mut ops = Vec::with_capacity(gaps.len() * 4);
        for &(mut a, b) in gaps {
            match take(p, 1)?[0] {
                0 => {
                    let len = b - a;
                    let data = take(p, n * len)?;
                    ops.push(ColOp::RawGap { a, len, data });
                }
                1 => {
                    while a < b {
                        let v = (b - a).min(4);
                        let ct = usize::from(u16::from_le_bytes(take(p, 2)?.try_into().unwrap()));
                        if ct > 4095 || ct > n {
                            return Err(bad());
                        }
                        if ct == 0 {
                            let data = take(p, n * v)?;
                            ops.push(ColOp::RawSub { a, w: v, data });
                        } else {
                            let table = take(p, ct * v)?;
                            if ct == 1 {
                                let mut b4 = [0u8; 4];
                                b4[..v].copy_from_slice(table);
                                ops.push(ColOp::Const { a, w: v, val: u32::from_le_bytes(b4) });
                            } else if ct <= 256 {
                                let mut dict = Box::new([0u32; 256]);
                                for (j, x) in table.chunks_exact(v).enumerate() {
                                    let mut b4 = [0u8; 4];
                                    b4[..v].copy_from_slice(x);
                                    dict[j] = u32::from_le_bytes(b4);
                                }
                                let ids = take(p, n)?;
                                if ct < 256 {
                                    let max_id = (ct - 1) as u8;
                                    #[cfg(target_arch = "aarch64")]
                                    {
                                        use std::arch::aarch64::*;
                                        unsafe {
                                            let mut hi = vdupq_n_u8(0);
                                            let mut i = 0usize;
                                            let ip = ids.as_ptr();
                                            while i + 16 <= n {
                                                hi = vmaxq_u8(hi, vld1q_u8(ip.add(i)));
                                                i += 16;
                                            }
                                            if vmaxvq_u8(hi) > max_id {
                                                return Err(bad());
                                            }
                                            while i < n {
                                                if *ip.add(i) > max_id {
                                                    return Err(bad());
                                                }
                                                i += 1;
                                            }
                                        }
                                    }
                                    #[cfg(not(target_arch = "aarch64"))]
                                    if ids.iter().any(|&id| id > max_id) {
                                        return Err(bad());
                                    }
                                }
                                ops.push(ColOp::Dict8 { a, w: v, dict, ids });
                            } else {
                                let mut dict = Vec::with_capacity(ct);
                                for x in table.chunks_exact(v) {
                                    let mut b4 = [0u8; 4];
                                    b4[..v].copy_from_slice(x);
                                    dict.push(u32::from_le_bytes(b4));
                                }
                                let ids = take(p, 2 * n)?;
                                for pair in ids.chunks_exact(2) {
                                    let id = u16::from_le_bytes([pair[0], pair[1]]) as usize;
                                    if id >= ct {
                                        return Err(bad());
                                    }
                                }
                                ops.push(ColOp::Dict16 { a, w: v, dict, ids });
                            }
                        }
                        a += v;
                    }
                }
                _ => return Err(bad()),
            }
        }
        Ok(Self { ops })
    }

    #[inline(always)]
    pub(super) fn write_rows(&mut self, row_ptr: *mut u8, stride: usize, start: usize, gn: usize) {
        unsafe {
            for op in &self.ops {
                match op {
                    ColOp::RawGap { a, len, data } => {
                        let mut sp = data.as_ptr().add(start * *len);
                        let mut dp = row_ptr.add(*a);
                        match *len {
                            4 => {
                                for _ in 0..gn {
                                    dp.cast::<u32>().write_unaligned(sp.cast::<u32>().read_unaligned());
                                    sp = sp.add(4);
                                    dp = dp.add(stride);
                                }
                            }
                            8 => {
                                for _ in 0..gn {
                                    dp.cast::<u64>().write_unaligned(sp.cast::<u64>().read_unaligned());
                                    sp = sp.add(8);
                                    dp = dp.add(stride);
                                }
                            }
                            12 => {
                                for _ in 0..gn {
                                    dp.cast::<u64>().write_unaligned(sp.cast::<u64>().read_unaligned());
                                    dp.add(8).cast::<u32>().write_unaligned(sp.add(8).cast::<u32>().read_unaligned());
                                    sp = sp.add(12);
                                    dp = dp.add(stride);
                                }
                            }
                            16 => {
                                for _ in 0..gn {
                                    crate::lz::copy16(sp, dp);
                                    sp = sp.add(16);
                                    dp = dp.add(stride);
                                }
                            }
                            l => {
                                for _ in 0..gn {
                                    std::ptr::copy_nonoverlapping(sp, dp, l);
                                    sp = sp.add(l);
                                    dp = dp.add(stride);
                                }
                            }
                        }
                    }
                    ColOp::RawSub { a, w, data } => {
                        let mut sp = data.as_ptr().add(start * *w);
                        let mut dp = row_ptr.add(*a);
                        let wv = *w;
                        for _ in 0..gn {
                            std::ptr::copy_nonoverlapping(sp, dp, wv);
                            sp = sp.add(wv);
                            dp = dp.add(stride);
                        }
                    }
                    ColOp::Const { a, w, val } => {
                        let mut dp = row_ptr.add(*a);
                        let v = *val;
                        match *w {
                            1 => for _ in 0..gn { *dp = v as u8; dp = dp.add(stride); },
                            2 => for _ in 0..gn { store_w::<2>(dp, v); dp = dp.add(stride); },
                            3 => for _ in 0..gn { store_w::<3>(dp, v); dp = dp.add(stride); },
                            _ => for _ in 0..gn { store_w::<4>(dp, v); dp = dp.add(stride); },
                        }
                    }
                    ColOp::Dict8 { a, w, dict, ids } => {
                        let ip = ids.as_ptr().add(start);
                        let mut dp = row_ptr.add(*a);
                        let d = dict.as_ptr();
                        match *w {
                            1 => for k in 0..gn { *dp = *d.add(*ip.add(k) as usize) as u8; dp = dp.add(stride); },
                            2 => for k in 0..gn { store_w::<2>(dp, *d.add(*ip.add(k) as usize)); dp = dp.add(stride); },
                            3 => for k in 0..gn { store_w::<3>(dp, *d.add(*ip.add(k) as usize)); dp = dp.add(stride); },
                            _ => for k in 0..gn { store_w::<4>(dp, *d.add(*ip.add(k) as usize)); dp = dp.add(stride); },
                        }
                    }
                    ColOp::Dict16 { a, w, dict, ids } => {
                        let ip = ids.as_ptr().add(start * 2);
                        let mut dp = row_ptr.add(*a);
                        let d = dict.as_ptr();
                        for k in 0..gn {
                            let id = ip.add(k * 2).cast::<u16>().read_unaligned().to_le() as usize;
                            let v = *d.add(id);
                            match *w {
                                1 => *dp = v as u8,
                                2 => store_w::<2>(dp, v),
                                3 => store_w::<3>(dp, v),
                                _ => store_w::<4>(dp, v),
                            }
                            dp = dp.add(stride);
                        }
                    }
                }
            }
        }
    }
}

fn gather<const N: usize>(rs: &[u8], w: usize, a: usize, dst: &mut [u8]) {
    let n = rs.len() / w;
    let mut sp = unsafe { rs.as_ptr().add(a) };
    let mut dp = dst.as_mut_ptr();
    for _ in 0..n {
        unsafe {
            std::ptr::copy_nonoverlapping(sp, dp, N);
            sp = sp.add(w);
            dp = dp.add(N);
        }
    }
}
pub(super) fn encode(rs: &[u8], w: usize, gaps: &[(usize, usize)], out: &mut Vec<u8>, dense: bool) {
    for &(mut a, b) in gaps {
        out.push(u8::from(dense));
        if !dense {
            let n = b - a;
            let k = out.len();
            out.resize(k + rs.len() / w * n, 0);
            let dst = &mut out[k..];
            match n {
                4 => gather::<4>(rs, w, a, dst),
                8 => gather::<8>(rs, w, a, dst),
                12 => gather::<12>(rs, w, a, dst),
                16 => gather::<16>(rs, w, a, dst),
                24 => gather::<24>(rs, w, a, dst),
                _ => {
                    for (r, d) in rs.chunks_exact(w).zip(dst.chunks_exact_mut(n)) {
                        d.copy_from_slice(&r[a..b]);
                    }
                }
            }
            continue;
        }
        while a < b {
            let v = (b - a).min(4);
            match v {
                1 => put::<1>(rs, w, a, out),
                2 => put::<2>(rs, w, a, out),
                3 => put::<3>(rs, w, a, out),
                _ => put::<4>(rs, w, a, out),
            }
            a += v;
        }
    }
}
