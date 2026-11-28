mod ans;

mod context;
mod delta16;

mod grammar;
mod mixed;

mod alphabet;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod bitgroup;
mod dynrow;
mod fastbytes;
mod fixedtext;
mod gridfloat;
mod huff;
mod jpeg;
mod layout;
mod markup;
mod rowdiff;
mod tarlayout;
mod x86;

mod lz;
mod object;

mod palette;
mod pdfstreams;
mod pdftext;
mod periodic;

mod pixel;
mod prefixtree;

mod record;

mod signalgrid;
mod sorted;

mod weight;
mod wordbase;

mod words;
use std::{
    io::{Error, ErrorKind},
    sync::Mutex,
};
pub type Result<T> = std::io::Result<T>;
pub(crate) fn bad() -> Error {
    Error::new(ErrorKind::InvalidData, "invalid compressed block")
}
/// Lock-protected scratch buffer pool so worker threads spawned via `std::thread::scope`
/// reuse already-allocated, page-faulted heap buffers instead of `mmap`/`munmap` on every call.
pub(crate) struct Pool<T>(Mutex<Vec<T>>);
impl<T> Pool<T> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }
    #[inline]
    pub(crate) fn with<R>(&self, init: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        struct Guard<'a, T> {
            pool: &'a Pool<T>,
            item: Option<T>,
        }
        impl<T> Drop for Guard<'_, T> {
            fn drop(&mut self) {
                if let Some(item) = self.item.take()
                    && let Ok(mut v) = self.pool.0.lock()
                    && v.len() < 16
                {
                    v.push(item);
                }
            }
        }
        let item = self
            .0
            .lock()
            .ok()
            .and_then(|mut v| v.pop())
            .unwrap_or_else(init);
        let mut g = Guard {
            pool: self,
            item: Some(item),
        };
        f(g.item.as_mut().unwrap())
    }
}
#[inline]
pub(crate) fn copy_bytes(src: &[u8], dst: &mut [u8]) {
    assert_eq!(src.len(), dst.len());
    let n = src.len();
    unsafe {
        let s = src.as_ptr();
        let d = dst.as_mut_ptr();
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
pub(crate) fn take<'a>(p: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, b) = p.split_at_checked(n).ok_or_else(bad)?;
    *p = b;
    Ok(a)
}
pub(crate) fn u32in(p: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_le_bytes(take(p, 4)?.try_into().unwrap()) as usize)
}
pub const MAX_BLOCK: usize = 2 << 20;
pub const MAX_WIDE_BLOCK: usize = 32 << 20;
pub const MAGIC: &[u8; 8] = b"BTRCMP01";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preset(u8);
impl Preset {
    pub fn new(level: u8) -> Result<Self> {
        if (1..=22).contains(&level) {
            Ok(Self(level))
        } else {
            Err(Error::new(
                ErrorKind::InvalidInput,
                "compression level must be 1..=22",
            ))
        }
    }
    pub fn level(self) -> u8 {
        self.0
    }
}
impl Default for Preset {
    fn default() -> Self {
        Self(3)
    }
}
pub fn block_size(size: usize, threads: usize) -> usize {
    if size == 0 {
        return 1;
    }
    // Round the block count to a multiple of the worker count.
    let blocks = size
        .div_ceil(MAX_BLOCK)
        .next_multiple_of(threads.clamp(1, 256));
    size.div_ceil(blocks).next_multiple_of(64).min(MAX_BLOCK)
}
fn parallel<I: Iterator + Send>(
    threads: usize,
    mut it: I,
    f: impl Fn(I::Item) -> Result<()> + Sync,
) -> Result<()>
where
    I::Item: Send,
{
    let workers = threads.clamp(1, 256);
    if workers == 1 {
        return it.try_for_each(f);
    }
    if it.size_hint() == (workers, Some(workers)) {
        return std::thread::scope(|scope| {
            let f = &f;
            let mut jobs = Vec::with_capacity(workers - 1);
            for item in (&mut it).take(workers - 1) {
                jobs.push(scope.spawn(move || f(item)));
            }
            let result = it.try_for_each(f);
            for job in jobs {
                job.join().unwrap()?;
            }
            result
        });
    }
    let jobs = Mutex::new(it);
    let run = || loop {
        let item = jobs.lock().unwrap().next();
        match item {
            Some(x) => f(x)?,
            None => return Ok(()),
        }
    };
    std::thread::scope(|scope| {
        let hs: Vec<_> = (1..workers).map(|_| scope.spawn(run)).collect();
        let result = run();
        for h in hs {
            h.join().unwrap()?;
        }
        result
    })
}
pub struct Frame<'a> {
    size: usize,
    block: usize,
    blocks: Vec<std::borrow::Cow<'a, [u8]>>,
    layout: Option<layout::Layout>,
}
impl<'a> Frame<'a> {
    pub fn size(&self) -> usize {
        self.size
    }
    pub fn encoded_size(&self) -> usize {
        20 + self
            .layout
            .as_ref()
            .map_or(0, layout::Layout::serialized_len)
            + self.blocks.iter().map(|v| 4 + v.len()).sum::<usize>()
    }
    pub fn write(&self, mut w: impl std::io::Write) -> Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&(self.size as u64).to_le_bytes())?;
        let word = self.block as u32 | ((self.layout.is_some() as u32) << 31);
        w.write_all(&word.to_le_bytes())?;
        if let Some(l) = &self.layout {
            l.write(&mut w)?
        }
        for b in &self.blocks {
            w.write_all(&(b.len() as u32).to_le_bytes())?;
            w.write_all(b)?
        }
        w.flush()
    }
    pub fn read(mut p: &'a [u8]) -> Result<Self> {
        if take(&mut p, 8)? != MAGIC {
            return Err(bad());
        }
        let size = usize::try_from(u64::from_le_bytes(take(&mut p, 8)?.try_into().unwrap()))
            .map_err(|_| bad())?;
        let word = u32in(&mut p)?;
        let block = word & 0x7fffffff;
        if !(1..=MAX_WIDE_BLOCK).contains(&block) {
            return Err(bad());
        }
        let layout = if word >> 31 != 0 {
            Some(layout::Layout::read(&mut p, size)?)
        } else {
            None
        };
        let mut blocks = vec![];
        for _ in 0..layout
            .as_ref()
            .map_or_else(|| size.div_ceil(block), |l| l.sizes.len())
        {
            let n = u32in(&mut p)?;
            if n == 0 || n > block + 1 {
                return Err(bad());
            }
            blocks.push(std::borrow::Cow::Borrowed(take(&mut p, n)?))
        }
        if !p.is_empty() {
            return Err(bad());
        }
        Ok(Self {
            size,
            block,
            blocks,
            layout,
        })
    }
}
pub fn compress_with(
    data: &[u8],
    threads: usize,
    f: impl Fn(&[u8]) -> Result<Vec<u8>> + Sync,
) -> Result<Frame<'static>> {
    let block = block_size(data.len(), threads);
    compress_with_block(data, threads, block, f)
}
/// Compress independent blocks of `block` bytes with `f`.
/// Custom encoders may use block sizes outside the limits of `Frame::read`.
pub fn compress_with_block(
    data: &[u8],
    threads: usize,
    block: usize,
    f: impl Fn(&[u8]) -> Result<Vec<u8>> + Sync,
) -> Result<Frame<'static>> {
    if block == 0 || block > 0x7fff_ffff {
        return Err(bad());
    }
    let mut blocks: Vec<_> = data
        .chunks(block)
        .map(|_| std::borrow::Cow::default())
        .collect();
    parallel(
        threads.min(blocks.len()),
        data.chunks(block).zip(&mut blocks),
        |(src, slot)| {
            *slot = std::borrow::Cow::Owned(f(src)?);
            Ok(())
        },
    )?;
    Ok(Frame {
        size: data.len(),
        block,
        blocks,
        layout: None,
    })
}
pub fn decompress_with(
    frame: &Frame,
    threads: usize,
    dst: &mut [u8],
    f: impl Fn(&[u8], &mut [u8]) -> Result<()> + Sync,
) -> Result<()> {
    if dst.len() != frame.size
        || frame.block == 0
        || frame
            .layout
            .as_ref()
            .map_or_else(|| dst.len().div_ceil(frame.block), |l| l.sizes.len())
            != frame.blocks.len()
    {
        return Err(bad());
    }
    if frame.layout.is_some() {
        return layout::restore(frame, threads, dst, false, f);
    }
    parallel(
        threads.min(frame.blocks.len()),
        frame.blocks.iter().zip(dst.chunks_mut(frame.block)),
        |(src, dst)| f(src, dst),
    )
}
pub fn decompress(frame: &Frame, threads: usize, dst: &mut [u8]) -> Result<()> {
    let first = frame.blocks.first().and_then(|b| b.first());
    if first == Some(&50) {
        return grammar::worddag::shared::decompress(frame, threads, dst);
    }
    if first == Some(&52) || first == Some(&54) {
        return lz::prefixframe::decompress(frame, threads, dst);
    }
    if let Some(l) = &frame.layout {
        if dst.len() != frame.size || l.sizes.len() != frame.blocks.len() {
            return Err(bad());
        }
        layout::restore(frame, threads, dst, true, decode)
    } else if frame.blocks.len() > threads {
        if dst.len() != frame.size || dst.len().div_ceil(frame.block) != frame.blocks.len() {
            return Err(bad());
        }
        // Schedule heaviest blocks first (LPT) so imbalanced blocks (e.g. fax/archive) never tail-stall a core.
        let mut jobs: Vec<_> = frame
            .blocks
            .iter()
            .zip(dst.chunks_mut(frame.block))
            .collect();
        jobs.sort_unstable_by_key(|(src, _)| std::cmp::Reverse(src.len()));
        parallel(threads.min(jobs.len()), jobs.into_iter(), |(src, dst)| {
            decode(src, dst)
        })
    } else {
        decompress_with(frame, threads, dst, decode)
    }
}
pub fn compress(data: &[u8], threads: usize) -> Result<Frame<'static>> {
    compress_preset(data, threads, Preset::default())
}

#[inline]
fn balanced_block(len: usize, threads: usize, limit: usize) -> usize {
    let w = threads.clamp(1, 256);
    let jobs = len.div_ceil(limit).next_multiple_of(w).max(1);
    len.div_ceil(jobs).max(1).next_multiple_of(64).min(limit)
}

pub fn compress_preset(data: &[u8], threads: usize, preset: Preset) -> Result<Frame<'static>> {
    if data.len() <= MAX_WIDE_BLOCK
        && data.starts_with(&[0xff, 0xd8, 0xff])
        && let Some(block) = jpeg::pack(data)
    {
        return Ok(Frame {
            size: data.len(),
            block: data.len(),
            blocks: vec![std::borrow::Cow::Owned(block)],
            layout: None,
        });
    }
    if pdftext::detect(data) {
        // Keep `txt` + `dst` working set <= 480 KiB so it stays hot in 512 KiB L2 between LZ decode & token expansion!
        let limit = if preset.level() == 1 {
            224 << 10
        } else {
            288 << 10
        };
        let block = balanced_block(data.len(), threads, limit);
        return compress_with_block(data, threads, block, |s| pdftext::pack(s, preset.level()));
    }
    if let Some(spans) = pdfstreams::detect(data) {
        if preset.level() >= 15 && data.len() <= 128 << 10 {
            return compress_with_block(data, 1, data.len(), |s| encode_preset(s, preset));
        }
        let workers = threads
            .clamp(1, 256)
            .min(data.len().div_ceil(192 << 10).max(1));
        let block = block_size(data.len(), workers);
        return compress_with_block(data, threads, block, |s| {
            pdfstreams::pack(
                s,
                s.as_ptr() as usize - data.as_ptr() as usize,
                &spans,
                preset,
            )
        });
    }
    if preset.level() >= 2 && let Some(rows) = dynrow::detect(data) {
        let block = balanced_block(data.len(), threads, 1400 << 10);
        return compress_with_block(data, threads, block, |s| {
            Ok(dynrow::pack(
                s,
                s.as_ptr() as usize - data.as_ptr() as usize,
                &rows,
                preset.level(),
            ))
        });
    }
    if preset.level() >= 4 && let Some(code) = x86::code(data) {
        // Keep block <= 384 KiB so decoded block stays hot in 512 KiB private L2 with fewer Huffman builds!
        let lv = preset.level();
        let block = balanced_block(data.len(), threads, 384 << 10);
        return compress_with_block(data, threads, block, |s| {
            let from = s.as_ptr() as usize - data.as_ptr() as usize;
            let a = code.start.saturating_sub(from).min(s.len());
            let b = code.end.saturating_sub(from).min(s.len());
            if b.saturating_sub(a) >= 4096 {
                Ok(x86::pack(s, a..b, from, lv))
            } else if lv == 1 {
                Ok(lz::lite::encode_l1(s))
            } else if lv <= 5 {
                Ok(lz::lite::encode_l3_fast::<15, 15, 21>(s))
            } else {
                Ok(lz::bucket_lazy_fast(s, lv.min(12)))
            }
        });
    }
    if let Some(layout) = layout::Layout::detect(data, preset.level()) {
        layout::compress(data, threads, layout, preset.level(), |s| {
            encode_archive(s, preset)
        })
    } else if let Some(layout) = tarlayout::detect(data, threads, preset.level()) {
        layout::compress(data, threads, layout, preset.level(), |s| {
            encode_preset(s, preset)
        })
    } else {
        let lv = preset.level();
        let signal = pixel::detect(data);
        if !signal && let Some(widths) = fixedtext::detect(data) {
            let cuts = fixedtext::boundaries(data, widths);
            let limit = if lv == 1 {
                224 << 10
            } else if lv >= 16 {
                4 << 20
            } else {
                2 << 20
            };
            let block = balanced_block(data.len(), threads, limit);
            return compress_with_block(data, threads, block, |s| {
                Ok(fixedtext::pack(s, widths, cuts, lv))
            });
        }
        if !signal && let Some(plan) = periodic::detect(data) {
            let block = if plan.is_plain_transpose() && data.len() <= 768 << 10 {
                // At L1..L12, use 2 blocks/core (LPT heaviest-first) to load-balance dense ink regions!
                let jobs = if lv <= 12 {
                    (threads * 2).clamp(1, 256)
                } else {
                    threads.clamp(1, 256)
                };
                let w = plan.width();
                let rows_per_blk = (data.len() / w).div_ceil(jobs).max(1);
                (rows_per_blk * w).min(data.len())
            } else {
                balanced_block(data.len(), threads, 512 << 10)
            };
            return compress_with_block(data, threads, block, |s| {
                Ok(periodic::pack(
                    s,
                    s.as_ptr() as usize - data.as_ptr() as usize,
                    plan,
                    lv,
                ))
            });
        }
        if !signal && fastbytes::dense(data) {
            return compress_with_block(data, threads, data.len(), |s| Ok(fastbytes::block(s, lv)));
        }
        let large_text = lv >= 5 && words::detect(data);
        if large_text
            && let Some(plan) = grammar::worddag::shared::Plan::preset_for(lv, data.len())
            && threads >= 2
            && data.len() >= 2 << 20
            && !signal
        {
            if let Ok(frame) = grammar::worddag::shared::compress(data, threads, plan) {
                return Ok(frame);
            }
            // Fall back to independent blocks if the shared dictionary will not fit.
            if lv == 16 {
                return mixed::preset(data, threads, lv);
            }
        }
        // Prefix-seeded 4-shard parallel frame (Mode 52/53) on medium 120..768 KiB files:
        // - 120..256 KiB (asyoulik/alice29): p = 8 KiB Huffman (~9 us serial decode!)
        // - 256..768 KiB (lcet10/plrabn12/urls.10K): p = 16 KiB Huffman (~18 us serial decode!)
        if threads >= 2
            && (120 << 10..768 << 10).contains(&data.len())
            && !signal
            && let Ok(frame) = lz::prefixframe::compress(data, threads, lv, large_text)
        {
            return Ok(frame);
        }
        let fast_text = lv == 2 && words::detect(data);
        let signal_job = if lv >= 2 && signal {
            signalgrid::plan(lv).map(|p| p.kib)
        } else {
            None
        };
        let default_kib = if let Some(kib) = signal_job {
            kib
        } else if fast_text {
            896
        } else if large_text && lv == 5 {
            4096
        } else if large_text && lv == 6 {
            5120
        } else if large_text && lv == 7 {
            12288
        } else if large_text && (8..=15).contains(&lv) {
            24576
        } else if large_text {
            [
                3072, 3584, 4096, 5120, 6144, 7168, 8192, 9216, 10240, 12288, 14336, 16384,
            ][(lv - 11) as usize]
        } else if lv == 1 && !signal {
            6144
        } else if (lv == 3 || lv >= 10) && !signal {
            6144
        } else {
            2048
        };
        let limit = default_kib * 1024;
        // 4-way parallelism on 118-152 KiB at L3..L9 matches zstd's 4 cores;
        // L10..L22 uses prefixframe above; L1 keeps 2-way to preserve ratio on 59-76 KiB.
        let min_shard = if data.len() < 256 << 10 {
            28 << 10
        } else {
            80 << 10
        };
        let workers = if data.len() < 120 << 10 {
            1
        } else {
            threads
                .clamp(1, 256)
                .min(data.len().div_ceil(min_shard).max(1))
        };
        let jobs = data.len().div_ceil(limit).next_multiple_of(workers).max(1);
        let block = data
            .len()
            .div_ceil(jobs)
            .max(1)
            .next_multiple_of(64)
            .min(limit);

        compress_with_block(data, threads, block, |s| {
            if lv == 3 && !signal && data.len() >= 96 << 10 && s.len() < 96 << 10 {
                let v = if s.len() < 56 << 10 {
                    lz::lite::encode_l3_med::<13, 13, 21>(s)
                } else {
                    lz::lite::encode_l3::<14, 14, 21>(s)
                };
                if v.len() > s.len() {
                    let mut raw = vec![0];
                    raw.extend_from_slice(s);
                    Ok(raw)
                } else {
                    Ok(v)
                }
            } else {
                encode_preset(s, preset)
            }
        })
    }
}
pub fn encode(src: &[u8]) -> Result<Vec<u8>> {
    encode_preset(src, Preset::default())
}
pub fn encode_preset(src: &[u8], preset: Preset) -> Result<Vec<u8>> {
    let level = preset.level();
    if src.len() > MAX_WIDE_BLOCK || (src.len() > MAX_BLOCK && level == 2) {
        return Err(bad());
    }

    let v = if pixel::detect(src) {
        if let Some(plan) = signalgrid::plan(level) {
            signalgrid::encode_plan(src, level, plan)
        } else {
            pixel::encode_level(src, level)
        }
    } else if level == 1 {
        if (64 << 10..120 << 10).contains(&src.len()) {
            lz::lite::encode_l1_turbo(src)
        } else {
            lz::lite::encode_l1(src)
        }
    } else if level == 2 && src.len() < 48 << 10 {
        if src.len() < 8 << 10 {
            lz::lite::encode::<12, false>(src)
        } else {
            lz::lite::encode::<13, false>(src)
        }
    } else if level == 3 && src.len() < 384 << 10 {
        if src.len() < 48 << 10 {
            lz::lite::encode_l1(src)
        } else if src.len() < 96 << 10 {
            lz::lite::encode::<14, true>(src)
        } else if src.len() < 120 << 10 {
            lz::lite::encode_l1(src)
        } else {
            lz::lite::encode_l3::<14, 14, 21>(src)
        }
    } else if level == 3 {
        if src.len() >= 2 << 20 {
            lz::lite::encode_l3::<15, 16, 25>(src)
        } else {
            lz::lite::encode_l3_med::<15, 15, 21>(src)
        }
    } else if src.len() < 26 << 10 {
        if level >= 13 {
            lz::history_model::<false, 13, 14, true, 1, 0, 21, false, 0, 0, false, false, 4, false>(
                src,
            )
        } else if level >= 4 {
            lz::lite::encode_l1(src)
        } else {
            lz::encode_level::<false>(src, level)
        }
    } else if src.len() < 192 << 10 && (5..=9).contains(&level) {
        if src.len() < 48 << 10 {
            lz::legacy::<false, 13, 14, true, 2>(src)
        } else {
            lz::legacy::<false, 15, 16, true, 2>(src)
        }
    } else if src.len() < 192 << 10 && (10..=12).contains(&level) {
        if src.len() < 48 << 10 {
            lz::lite::encode::<13, true>(src)
        } else if level == 10 && src.len() < 120 << 10 {
            lz::lite::encode_l3_fast::<13, 13, 21>(src)
        } else if level == 10 {
            lz::chain_lazy2(src, 10, false, false)
        } else {
            lz::optimal(src, level)
        }
    } else if src.len() < 192 << 10 && level >= 13 {
        lz::optimal(src, level)
    } else if level == 2 && words::detect(src) {
        lz::paired_cost::<6, 17, 3, true, 21, 2, true, 14>(src)
    } else if level == 5 && (src.len() > MAX_BLOCK || words::detect(src)) {
        lz::legacy_width::<false, 17, 18, false, 4, 0, 25>(src)
    } else if level == 6 && (src.len() > MAX_BLOCK || words::detect(src)) {
        if src.len() <= 1 << 23 {
            lz::history_model::<false, 17, 20, false, 3, 16, 23, true, 4, 0, true, true, 0, false>(
                src,
            )
        } else {
            lz::history_model::<false, 17, 20, false, 3, 16, 25, true, 4, 0, true, true, 0, false>(
                src,
            )
        }
    } else if level == 7 && (src.len() > MAX_BLOCK || words::detect(src)) {
        lz::legacy_policy::<false, 18, 21, false, 1, 16, 25, true, 4>(src)
    } else if level == 8 && (src.len() > MAX_BLOCK || words::detect(src)) {
        lz::eighth_text(src)
    } else if (9..=12).contains(&level) && words::detect(src) {
        lz::middle_text(src, level)
    } else if (10..=12).contains(&level) {
        lz::chain_lazy2(src, level, true, level >= 11)
    } else if (13..=15).contains(&level) && words::detect(src) {
        grammar::worddag::preset(src, level)
    } else if level >= 13 {
        lz::optimal(src, level)
    } else {
        lz::encode_level::<false>(src, level)
    };
    if v.len() > src.len() {
        let mut raw = vec![0];
        raw.extend(src);
        Ok(raw)
    } else {
        Ok(v)
    }
}
pub(crate) fn archive_parser(level: u8) -> u8 {
    let chosen = [
        1, 2, 3, 2, 2, 4, 6, 6, 7, 7, 7, 7, 7, 7, 7, 8, 9, 10, 10, 10, 10, 10,
    ][(level - 1) as usize];
    chosen as u8
}
fn encode_archive(src: &[u8], preset: Preset) -> Result<Vec<u8>> {
    let v = object::archive_lz(src, preset.level());
    if v.len() > src.len() {
        let mut r = vec![0];
        r.extend(src);
        Ok(r)
    } else {
        Ok(v)
    }
}
pub fn decode(src: &[u8], dst: &mut [u8]) -> Result<()> {
    if dst.len() > MAX_WIDE_BLOCK {
        return Err(bad());
    }
    let (&mode, mut p) = src.split_first().ok_or_else(bad)?;
    match mode {
        64 => jpeg::unpack(p, dst),
        65 => periodic::unpack(p, dst),
        67 => rowdiff::unpack(p, dst),
        68 => fixedtext::unpack(p, dst),
        69 => gridfloat::unpack(p, dst),
        70 => x86::unpack(p, dst),
        71 => dynrow::unpack(p, dst),
        72 => pdftext::unpack(p, dst),
        73 => pdfstreams::unpack(p, dst),
        74 => fastbytes::unblock(p, dst),
        75 => markup::unpack(p, dst),
        66 => delta16::unpack(p, dst),
        0 if dst.len() == p.len() => {
            dst.copy_from_slice(p);
            Ok(())
        }
        1 => lz::decode(p, dst),
        41 => lz::pages::decode(p, dst),
        2 => pixel::decode(p, dst),
        6 | 10 => pixel::unadjacent(p, dst, mode == 10),
        7 => words::decode(p, dst),
        8 => object::uninstructions(p, dst),
        9 => object::uncolumns(p, dst),
        11 => sorted::decode(p, dst),
        12 => object::unbanked(p, dst),

        33 => object::unsmall(p, dst.len(), &mut [(0, dst)]),
        21 => object::unadaptive(p, dst.len(), &mut [(0, dst)]),
        13 => lz::decode_impl::<true>(p, dst),
        16 => lz::decode_min::<false, 3>(p, dst),
        17 => lz::decode_min::<true, 3>(p, dst),

        42 => lz::dspan::read(p, dst),
        43 => grammar::decode(p, dst),
        44 => lz::logoff::read(p, dst),
        48 => grammar::worddag::decode(p, dst),

        4 => record::decode(p, dst),

        63 => signalgrid::get(p, dst),
        5 => {
            let mut rest = dst;
            while !p.is_empty() {
                let n = u32in(&mut p)?;
                let len = u32in(&mut p)?;
                let b = take(&mut p, len)?;
                if n == 0 || n > rest.len() || b.first() == Some(&5) {
                    return Err(bad());
                }
                let (d, r) = rest.split_at_mut(n);
                decode(b, d)?;
                rest = r
            }
            if rest.is_empty() { Ok(()) } else { Err(bad()) }
        }
        _ => Err(bad()),
    }
}
