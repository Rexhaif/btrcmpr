// Prefix-seeded parallel frame (Mode 52 pipelined leader + Mode 53 shards; Mode 54 also decodable).
// Splits `data` into `threads` equal shards. Shard 0 encodes a tiny prefix `data[0..P]` (8-16 KiB)
// standalone followed by `data[P..shard]` seeded with `data[0..P]`. On decode, workers 1..N launch
// entropy decoding immediately at t=0 while Thread 0 decodes tiny `part_a` (~15 us) and signals
// `gate` LONG before workers finish entropy decoding -> ZERO futex blocking, direct 1-to-1 spawn!
use super::{
    bucket_lazy_seeded, chain_lazy2_seeded, lite, logoff, middle_text_seeded, optimal_bt_seeded,
    optimal_fast, pages,
};
use crate::{Frame, MAX_WIDE_BLOCK, Result, bad, parallel, take, u32in};
use std::borrow::Cow;
use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicU8, AtomicUsize, Ordering},
};

struct PrefixGate {
    // 0 = decoding prefix, 1 = prefix ready, 2 = failed
    state: AtomicU8,
    waiters: AtomicUsize,
    lock: Mutex<()>,
    cv: Condvar,
}
impl PrefixGate {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            waiters: AtomicUsize::new(0),
            lock: Mutex::new(()),
            cv: Condvar::new(),
        }
    }
    #[inline]
    fn finish(&self, ok: bool) {
        self.state.store(if ok { 1 } else { 2 }, Ordering::SeqCst);
        // Lock-free fast path: zero Mutex/futex syscall when all workers are spinning!
        if self.waiters.load(Ordering::SeqCst) != 0 {
            let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.cv.notify_all();
        }
    }
    #[inline]
    fn wait(&self) -> Result<()> {
        for _ in 0..8192 {
            let s = self.state.load(Ordering::Acquire);
            if s != 0 {
                return if s == 1 { Ok(()) } else { Err(bad()) };
            }
            std::hint::spin_loop();
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let mut g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let res = loop {
            let s = self.state.load(Ordering::Acquire);
            if s == 1 {
                break Ok(());
            }
            if s == 2 {
                break Err(bad());
            }
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        };
        drop(g);
        self.waiters.fetch_sub(1, Ordering::Relaxed);
        res
    }
}

#[derive(Clone, Copy)]
struct RoSlice(*const u8, usize);
unsafe impl Send for RoSlice {}
unsafe impl Sync for RoSlice {}

fn decode_seeded(wire: &[u8], prefix: &[u8], dst: &mut [u8]) -> Result<()> {
    let (&mode, inner) = wire.split_first().ok_or_else(bad)?;
    match mode {
        0 if inner.len() == dst.len() => {
            dst.copy_from_slice(inner);
            Ok(())
        }
        44 => logoff::read_with_prefix(inner, prefix, dst),
        41 => pages::decode_with_prefix(inner, prefix, dst),
        _ => Err(bad()),
    }
}

fn decode_seeded_wait(wire: &[u8], ro: RoSlice, gate: &PrefixGate, dst: &mut [u8]) -> Result<()> {
    let (&mode, inner) = wire.split_first().ok_or_else(bad)?;
    match mode {
        0 if inner.len() == dst.len() => {
            dst.copy_from_slice(inner);
            Ok(())
        }
        44 => logoff::read_with_prefix_wait(
            inner,
            || {
                gate.wait()?;
                Ok((ro.0, ro.1))
            },
            dst,
        ),
        41 => {
            gate.wait()?;
            let prefix = unsafe { std::slice::from_raw_parts(ro.0, ro.1) };
            pages::decode_with_prefix(inner, prefix, dst)
        }
        _ => Err(bad()),
    }
}

fn encode_seeded_buf(buf: &[u8], p: usize, level: u8, text: bool) -> Vec<u8> {
    let shard_len = buf.len() - p;
    let v = if level == 1 {
        lite::encode_l1_seeded(buf, p)
    } else if level <= 3 {
        if shard_len < 56 << 10 {
            lite::encode_l3_seeded_fast::<13, 13, 21>(buf, p)
        } else {
            lite::encode_l3_seeded_fast::<14, 14, 21>(buf, p)
        }
    } else if level >= 13 {
        optimal_bt_seeded(buf, p, level)
    } else if (10..=12).contains(&level) {
        chain_lazy2_seeded(buf, p, level, shard_len >= 512 << 10, false)
    } else if text && shard_len >= 1 << 20 {
        middle_text_seeded(buf, p, level)
    } else {
        bucket_lazy_seeded(buf, p, level, shard_len >= 512 << 10, false)
    };
    if v.len() > shard_len {
        let mut raw = Vec::with_capacity(1 + shard_len);
        raw.push(0);
        raw.extend_from_slice(&buf[p..]);
        raw
    } else {
        v
    }
}

fn encode_seeded(prefix: &[u8], shard: &[u8], level: u8, text: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity(prefix.len() + shard.len());
    buf.extend_from_slice(prefix);
    buf.extend_from_slice(shard);
    encode_seeded_buf(&buf, prefix.len(), level, text)
}

fn encode_prefix(prefix: &[u8], level: u8) -> Vec<u8> {
    let v = if level <= 1 {
        lite::encode_l1(prefix)
    } else if level <= 3 {
        lite::encode_l3_fast::<13, 13, 21>(prefix)
    } else if level <= 12 {
        super::bucket_lazy_fast(prefix, level)
    } else {
        optimal_fast(prefix, level)
    };
    if v.len() > prefix.len() {
        let mut raw = Vec::with_capacity(1 + prefix.len());
        raw.push(0);
        raw.extend_from_slice(prefix);
        raw
    } else {
        v
    }
}

pub(crate) fn compress(data: &[u8], threads: usize, level: u8, text: bool) -> Result<Frame<'static>> {
    let workers = threads.clamp(2, 256);
    if data.len() < 112 << 10 {
        return Err(bad());
    }
    let shard = data
        .len()
        .div_ceil(workers)
        .next_multiple_of(64)
        .min(MAX_WIDE_BLOCK);
    let count = data.len().div_ceil(shard);
    if count < 2 || shard > MAX_WIDE_BLOCK {
        return Err(bad());
    }
    let p = if level <= 1 || data.len() < 256 << 10 {
        8 << 10
    } else if data.len() < 1 << 20 {
        16 << 10
    } else {
        64 << 10
    };
    if p >= shard || shard + p > MAX_WIDE_BLOCK {
        return Err(bad());
    }
    let prefix = &data[..p];
    let mut blocks: Vec<Cow<'static, [u8]>> = vec![Cow::default(); count];
    parallel(
        workers.min(count),
        (0..count).zip(&mut blocks),
        |(k, slot)| {
            if k == 0 {
                let s0_end = shard.min(data.len());
                let part_a = encode_prefix(prefix, level);
                let part_b = encode_seeded_buf(&data[..s0_end], p, level, text);
                let mut b0 = Vec::with_capacity(9 + part_a.len() + part_b.len());
                b0.push(52);
                b0.extend_from_slice(&(p as u32).to_le_bytes());
                b0.extend_from_slice(&(part_a.len() as u32).to_le_bytes());
                b0.extend_from_slice(&part_a);
                b0.extend_from_slice(&part_b);
                if b0.len() > shard + 1 {
                    return Err(bad());
                }
                *slot = Cow::Owned(b0);
            } else {
                let a = k * shard;
                let b = ((k + 1) * shard).min(data.len());
                let part = encode_seeded(prefix, &data[a..b], level, text);
                let mut bk = Vec::with_capacity(1 + part.len());
                bk.push(53);
                bk.extend_from_slice(&part);
                if bk.len() > shard + 1 {
                    return Err(bad());
                }
                *slot = Cow::Owned(bk);
            }
            Ok(())
        },
    )?;

    Ok(Frame {
        size: data.len(),
        block: shard,
        blocks,
        layout: None,
    })
}

pub(crate) fn decompress(f: &Frame<'_>, threads: usize, dst: &mut [u8]) -> Result<()> {
    if f.block == 0
        || f.block > MAX_WIDE_BLOCK
        || dst.len() != f.size
        || f.layout.is_some()
        || dst.len().div_ceil(f.block) != f.blocks.len()
        || f.blocks.len() < 2
    {
        return Err(bad());
    }
    let mut b0 = &f.blocks[0][..];
    let tag0 = take(&mut b0, 1)?[0];
    if tag0 != 54 && tag0 != 52 {
        return Err(bad());
    }
    let p = u32in(&mut b0)?;
    let s0_len = f.block.min(f.size);
    if p == 0 || p >= s0_len || p > dst.len() {
        return Err(bad());
    }
    let workers = threads.clamp(1, 256).min(f.blocks.len());

    struct FailGuard<'a>(&'a PrefixGate, bool);
    impl Drop for FailGuard<'_> {
        fn drop(&mut self) {
            if !self.1 {
                self.0.finish(false);
            }
        }
    }

    if tag0 == 54 {
        let shard0 = b0;
        let (s0, tail) = dst.split_at_mut(s0_len);
        let mut worker_jobs: Vec<(&[u8], &mut [u8])> = Vec::with_capacity(f.blocks.len() - 1);
        for (blk, out) in f.blocks[1..].iter().zip(tail.chunks_mut(f.block)) {
            let (&tag, inner) = blk.split_first().ok_or_else(bad)?;
            if tag != 53 {
                return Err(bad());
            }
            worker_jobs.push((inner, out));
        }
        if workers <= 1 {
            crate::decode(shard0, s0)?;
            let prefix = &s0[..p];
            for (wire, out) in worker_jobs {
                decode_seeded(wire, prefix, out)?;
            }
            return Ok(());
        }
        let mut stack_buf = [0u8; 16384];
        let mut heap_buf = if p > 16384 { vec![0u8; p] } else { Vec::new() };
        let pre_ptr = if p <= 16384 {
            stack_buf.as_mut_ptr()
        } else {
            heap_buf.as_mut_ptr()
        };
        let ro = RoSlice(pre_ptr as *const u8, p);
        let gate = PrefixGate::new();

        let mut run_leader = || -> Result<()> {
            let mut fg = FailGuard(&gate, false);
            let res = if shard0.first() == Some(&44) {
                logoff::read_and_signal_prefix(
                    &shard0[1..],
                    p,
                    |pre: &[u8]| {
                        unsafe {
                            std::ptr::copy_nonoverlapping(pre.as_ptr(), pre_ptr, p);
                        }
                        fg.1 = true;
                        gate.finish(true);
                    },
                    s0,
                )
            } else {
                crate::decode(shard0, s0)
            };
            if res.is_ok() && !fg.1 {
                unsafe {
                    std::ptr::copy_nonoverlapping(s0.as_ptr(), pre_ptr, p);
                }
                fg.1 = true;
                gate.finish(true);
            }
            res
        };

        if workers == f.blocks.len() {
            return std::thread::scope(|sc| {
                let gate = &gate;
                let mut handles = Vec::with_capacity(workers - 1);
                for (wire, out) in worker_jobs {
                    handles.push(sc.spawn(move || decode_seeded_wait(wire, ro, gate, out)));
                }
                let mut res = run_leader();
                for h in handles {
                    let wr = h.join().unwrap();
                    if res.is_ok() {
                        res = wr;
                    }
                }
                res
            });
        }

        let next = AtomicUsize::new(0);
        let jobs_mutex: Vec<Mutex<Option<(&[u8], &mut [u8])>>> = worker_jobs
            .into_iter()
            .map(|j| Mutex::new(Some(j)))
            .collect();
        let n_worker_jobs = jobs_mutex.len();
        let run_worker = || -> Result<()> {
            loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                if idx >= n_worker_jobs {
                    return Ok(());
                }
                if let Some((wire, out)) = jobs_mutex[idx].lock().unwrap().take() {
                    decode_seeded_wait(wire, ro, &gate, out)?;
                }
            }
        };
        return std::thread::scope(|sc| {
            let mut handles = Vec::with_capacity(workers - 1);
            for _ in 0..(workers - 1) {
                handles.push(sc.spawn(&run_worker));
            }
            let mut res = run_leader();
            if res.is_ok() {
                res = run_worker();
            }
            for h in handles {
                let wr = h.join().unwrap();
                if res.is_ok() {
                    res = wr;
                }
            }
            res
        });
    }

    // Mode 52 (pipelined tiny part_a + part_b): part_a wakes workers at ~15 us -> ZERO futex waits!
    let a_len = u32in(&mut b0)?;
    let part_a = take(&mut b0, a_len)?;
    let part_b = b0;

    let (prefix_mut, rest) = dst.split_at_mut(p);
    let first_rem = s0_len - p;
    let (s0, tail) = rest.split_at_mut(first_rem);

    let mut worker_jobs: Vec<(&[u8], &mut [u8])> = Vec::with_capacity(f.blocks.len() - 1);
    for (blk, out) in f.blocks[1..].iter().zip(tail.chunks_mut(f.block)) {
        let (&tag, inner) = blk.split_first().ok_or_else(bad)?;
        if tag != 53 {
            return Err(bad());
        }
        worker_jobs.push((inner, out));
    }

    if workers <= 1 {
        crate::decode(part_a, prefix_mut)?;
        decode_seeded(part_b, prefix_mut, s0)?;
        for (wire, out) in worker_jobs {
            decode_seeded(wire, prefix_mut, out)?;
        }
        return Ok(());
    }

    let prefix_ptr = prefix_mut.as_mut_ptr();
    let ro = RoSlice(prefix_ptr as *const u8, p);
    let gate = PrefixGate::new();

    if workers == f.blocks.len() {
        // Direct 1-to-1 spawn (zero Vec<Mutex> heap allocation or locking!).
        return std::thread::scope(|sc| {
            let gate = &gate;
            let mut handles = Vec::with_capacity(workers - 1);
            for (wire, out) in worker_jobs {
                handles.push(sc.spawn(move || decode_seeded_wait(wire, ro, gate, out)));
            }
            let mut fg = FailGuard(gate, false);
            let prefix_wr = unsafe { std::slice::from_raw_parts_mut(prefix_ptr, p) };
            let r0 = crate::decode(part_a, prefix_wr);
            fg.1 = true;
            gate.finish(r0.is_ok());

            let mut res = r0;
            if res.is_ok() {
                let prefix_ro = unsafe { std::slice::from_raw_parts(ro.0, ro.1) };
                res = decode_seeded(part_b, prefix_ro, s0);
            }
            for h in handles {
                let wr = h.join().unwrap();
                if res.is_ok() {
                    res = wr;
                }
            }
            res
        });
    }

    let next = AtomicUsize::new(0);
    let jobs_mutex: Vec<Mutex<Option<(&[u8], &mut [u8])>>> = worker_jobs
        .into_iter()
        .map(|j| Mutex::new(Some(j)))
        .collect();
    let n_worker_jobs = jobs_mutex.len();

    let run_worker = || -> Result<()> {
        loop {
            let idx = next.fetch_add(1, Ordering::Relaxed);
            if idx >= n_worker_jobs {
                return Ok(());
            }
            if let Some((wire, out)) = jobs_mutex[idx].lock().unwrap().take() {
                decode_seeded_wait(wire, ro, &gate, out)?;
            }
        }
    };

    std::thread::scope(|sc| {
        let mut handles = Vec::with_capacity(workers - 1);
        for _ in 0..(workers - 1) {
            handles.push(sc.spawn(&run_worker));
        }
        let mut fg = FailGuard(&gate, false);
        let prefix_wr = unsafe { std::slice::from_raw_parts_mut(prefix_ptr, p) };
        let r0 = crate::decode(part_a, prefix_wr);
        fg.1 = true;
        gate.finish(r0.is_ok());

        let mut res = r0;
        if res.is_ok() {
            let prefix_ro = unsafe { std::slice::from_raw_parts(ro.0, ro.1) };
            res = decode_seeded(part_b, prefix_ro, s0);
        }
        if res.is_ok() {
            res = run_worker();
        }
        for h in handles {
            let wr = h.join().unwrap();
            if res.is_ok() {
                res = wr;
            }
        }
        res
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefix_seeded_shards_roundtrip_and_reject_corrupt_offsets() {
        let mut s = Vec::with_capacity(320_000);
        for i in 0..8000 {
            s.extend_from_slice(
                format!(
                    "<entry id=\"{i:05}\"><name>alpha_beta_gamma_{}</name><val>{}</val></entry>\n",
                    i % 37,
                    i % 97
                )
                .as_bytes(),
            );
        }
        for lv in [1u8, 3, 10, 22] {
            let f = compress(&s, 4, lv, false).unwrap();
            assert_eq!(f.blocks[0][0], 52);
            let mut wire = Vec::new();
            f.write(&mut wire).unwrap();
            let parsed = Frame::read(&wire).unwrap();
            for t in [1usize, 2, 4] {
                let mut out = vec![0u8; s.len()];
                decompress(&parsed, t, &mut out).unwrap();
                assert_eq!(out, s, "mismatch at level {lv} threads {t}");
            }
            // Truncated leader block must fail cleanly without deadlocking workers!
            let mut bad_f = Frame::read(&wire).unwrap();
            let mut b0 = bad_f.blocks[0].to_vec();
            b0.pop();
            bad_f.blocks[0] = Cow::Owned(b0);
            let mut out = vec![0u8; s.len()];
            assert!(decompress(&bad_f, 4, &mut out).is_err());
        }
    }
}
