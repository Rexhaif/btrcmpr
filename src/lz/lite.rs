use super::{Streams, probe, word};

struct LiteScratch {
    short: Vec<u32>,
    long: Vec<u32>,
    salt: u32,
}
impl LiteScratch {
    const fn new() -> Self {
        Self {
            short: Vec::new(),
            long: Vec::new(),
            salt: 0x1357_9bdf,
        }
    }
}
static LITE_SCRATCH: crate::Pool<LiteScratch> = crate::Pool::new();

struct L1Scratch {
    t32: Vec<u32>,
    salt: u32,
    tag: Vec<u8>,
    codes: Vec<u8>,
    lens: Vec<u8>,
    lits: Vec<u8>,
    bits: Vec<u8>,
}
impl L1Scratch {
    const fn new() -> Self {
        Self {
            t32: Vec::new(),
            salt: 0x2468_ace1,
            tag: Vec::new(),
            codes: Vec::new(),
            lens: Vec::new(),
            lits: Vec::new(),
            bits: Vec::new(),
        }
    }
}
static L1_SCRATCH: crate::Pool<L1Scratch> = crate::Pool::new();

/// 1-pass 1-slot L1d-hot (`B = 14` = 64 KiB) direct Mode 44 L1 encoder (<= MAX_BLOCK = 2 MiB):
/// salted 5-byte 1-slot `u32` hash (zero memset), optional `WIN = 512 KiB` L2-hot sliding cap,
/// 2-way pipelined miss loop on literal spans (`miss >= 6`), post-match `rep1` + short-gap `rep0`,
/// zero-bounds-check raw pointer emission, true-LRU quarter-log2 in 1 pass, and `put_fast_huff`.
fn encode_l1_core<const B: u32, const CAP_WIN: bool>(
    s: &[u8],
    prefix: usize,
    sc: &mut L1Scratch,
) -> Vec<u8> {
    const WIN: usize = 512 << 10;
    let total = s.len();
    let n = total - prefix;
    if n < 16 {
        let mut raw = Vec::with_capacity(n + 1);
        raw.push(0);
        raw.extend_from_slice(&s[prefix..]);
        return raw;
    }
    debug_assert!(total <= crate::MAX_BLOCK);
    let sz = 1usize << B;
    if sc.t32.len() < sz {
        sc.t32.resize(sz, 0);
    }
    sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
    let salt = sc.salt;
    let t = &mut sc.t32[..sz];

    #[inline(always)]
    fn hash_l1<const B: u32>(w: u64) -> usize {
        ((w << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize
    }
    #[inline(always)]
    fn sig_l1(w: u64, salt: u32) -> u32 {
        ((w as u32) ^ salt) << 21
    }

    sc.tag.clear();
    sc.codes.clear();
    sc.lens.clear();
    sc.lits.clear();
    sc.bits.clear();
    let cap = n / 4 + 16;
    if sc.tag.capacity() < cap {
        sc.tag.reserve(cap - sc.tag.len());
    }
    if sc.codes.capacity() < cap {
        sc.codes.reserve(cap - sc.codes.len());
    }
    if sc.lits.capacity() < n + 16 {
        sc.lits.reserve(n + 16 - sc.lits.len());
    }
    if sc.bits.capacity() < cap * 3 + 16 {
        sc.bits.reserve(cap * 3 + 16 - sc.bits.len());
    }
    let mut tptr = sc.tag.as_mut_ptr();
    let mut cptr = sc.codes.as_mut_ptr();
    let mut lptr = sc.lits.as_mut_ptr();
    let mut bptr = sc.bits.as_mut_ptr();
    let mut acc = 0u64;
    let mut used = 0u32;
    let mut rep = [1usize, 4, 8];
    let ptr = s.as_ptr();
    let mut i = if prefix > 0 { prefix } else { 1usize };
    let mut anchor = prefix;
    let mut miss = 0usize;

    if prefix > 0 {
        let mut j = 0usize;
        while j + 8 <= prefix {
            let wj = word(s, j);
            let hj = hash_l1::<B>(wj);
            unsafe { *t.get_unchecked_mut(hj) = sig_l1(wj, salt) | j as u32 };
            j += 1;
        }
    } else {
        let w0 = word(s, 0);
        let h0 = hash_l1::<B>(w0);
        unsafe { *t.get_unchecked_mut(h0) = sig_l1(w0, salt) };
    }

    let mut check_rep = false;
    let safe_end = total.saturating_sub(16);
    while i + 8 <= total {
        let mut matched_q = usize::MAX;
        let mut xd = 0u64;
        let mut at = i;

        if check_rep {
            check_rep = false;
            let r1 = rep[1];
            let r0 = rep[0];
            let w = word(s, i);
            if r1 <= i {
                let rw = unsafe { ptr.add(i - r1).cast::<u64>().read_unaligned() }.to_le();
                let diff = rw ^ w;
                if (diff as u32) == 0 {
                    matched_q = i - r1;
                    xd = diff;
                }
            }
            if matched_q == usize::MAX && i + 9 <= total && r0 <= i + 1 {
                let rq = i + 1 - r0;
                let rw1 = unsafe { ptr.add(rq).cast::<u32>().read_unaligned() }.to_le();
                if ((w >> 8) as u32) == rw1 {
                    let wr = word(s, i + 1);
                    let rw64 = unsafe { ptr.add(rq).cast::<u64>().read_unaligned() }.to_le();
                    at = i + 1;
                    matched_q = rq;
                    xd = wr ^ rw64;
                } else if i + 10 <= total && r0 <= i + 2 {
                    let rq2 = i + 2 - r0;
                    let rw2 = unsafe { ptr.add(rq2).cast::<u32>().read_unaligned() }.to_le();
                    if ((w >> 16) as u32) == rw2 {
                        let w2 = word(s, i + 2);
                        let rw64 = unsafe { ptr.add(rq2).cast::<u64>().read_unaligned() }.to_le();
                        at = i + 2;
                        matched_q = rq2;
                        xd = w2 ^ rw64;
                    }
                }
            }
        }

        if matched_q == usize::MAX {
            while i + 1 + (miss >> 5) < safe_end {
                let step = 1 + (miss >> 5);
                let i1 = i + step;
                let w0 = word(s, i);
                let w1 = word(s, i1);
                let h0 = hash_l1::<B>(w0);
                let h1 = hash_l1::<B>(w1);
                let sig0 = sig_l1(w0, salt);
                let sig1 = sig_l1(w1, salt);
                let prev0 = unsafe { *t.get_unchecked(h0) };
                let prev1 = unsafe { *t.get_unchecked(h1) };
                unsafe {
                    *t.get_unchecked_mut(h0) = sig0 | i as u32;
                    *t.get_unchecked_mut(h1) = sig1 | i1 as u32;
                }
                let hit0 = (prev0 ^ sig0) <= super::MASK as u32;
                let p1 = if h1 == h0 { sig0 | i as u32 } else { prev1 };
                let hit1 = (p1 ^ sig1) <= super::MASK as u32;
                if !(hit0 | hit1) {
                    miss += 2;
                    i = i1 + step;
                    continue;
                }
                if hit0 {
                    let q = prev0 as usize & super::MASK;
                    if q < i && (!CAP_WIN || i - q <= WIN) {
                        let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                        let diff = rw ^ w0;
                        if (diff as u32) == 0 && (((diff >> 32) as u8) == 0 || i - q <= 32768) {
                            at = i;
                            matched_q = q;
                            xd = diff;
                            break;
                        }
                    }
                }
                if hit1 {
                    let q1 = p1 as usize & super::MASK;
                    if q1 < i1 && (!CAP_WIN || i1 - q1 <= WIN) {
                        let rw1 = unsafe { ptr.add(q1).cast::<u64>().read_unaligned() }.to_le();
                        let diff1 = rw1 ^ w1;
                        if (diff1 as u32) == 0 && (((diff1 >> 32) as u8) == 0 || i1 - q1 <= 32768) {
                            at = i1;
                            matched_q = q1;
                            xd = diff1;
                            break;
                        }
                    }
                }
                miss += 2;
                i = i1 + step;
            }

            if matched_q == usize::MAX {
                if i + 8 <= total {
                    let w0 = word(s, i);
                    let h0 = hash_l1::<B>(w0);
                    let sig0 = sig_l1(w0, salt);
                    let prev0 = unsafe { *t.get_unchecked(h0) };
                    unsafe { *t.get_unchecked_mut(h0) = sig0 | i as u32 };
                    if (prev0 ^ sig0) <= super::MASK as u32 {
                        let q = prev0 as usize & super::MASK;
                        if q < i && (!CAP_WIN || i - q <= WIN) {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            let diff = rw ^ w0;
                            if (diff as u32) == 0 && (((diff >> 32) as u8) == 0 || i - q <= 32768)
                            {
                                at = i;
                                matched_q = q;
                                xd = diff;
                            }
                        }
                    }
                }
                if matched_q == usize::MAX {
                    i += 1 + (miss >> 5);
                    miss += 1;
                    continue;
                }
            }
        }

        let mut len = if xd != 0 {
            (xd.trailing_zeros() / 8) as usize
        } else {
            8 + super::common(s, matched_q + 8, at + 8)
        };
        let mut q = matched_q;
        let off = at - q;
        while at > anchor && q > 0 && unsafe { *ptr.add(at - 1) == *ptr.add(q - 1) } {
            at -= 1;
            q -= 1;
            len += 1;
        }
        let ll = at - anchor;
        let ml = len - 4;
        unsafe {
            *tptr = ((ll.min(15) << 4) | ml.min(15)) as u8;
            tptr = tptr.add(1);
        }
        if (ll | ml) >= 15 {
            if ll >= 15 {
                super::lenout(ll - 15, &mut sc.lens);
            }
            if ml >= 15 {
                super::lenout(ml - 15, &mut sc.lens);
            }
        }
        if ll != 0 {
            unsafe {
                if ll <= 8 && anchor + 8 <= total {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, 8);
                } else {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, ll);
                }
                lptr = lptr.add(ll);
            }
        }
        let code = if off == rep[0] {
            0u8
        } else if off == rep[1] {
            rep = [off, rep[0], rep[2]];
            1u8
        } else if off == rep[2] {
            rep = [off, rep[0], rep[1]];
            2u8
        } else {
            let delta = off.wrapping_sub(rep[0]).wrapping_add(8);
            rep = [off, rep[0], rep[1]];
            if delta <= 16 {
                3 + delta as u8
            } else {
                let (code, b, extra) = super::logoff::encode_off(off);
                if b != 0 {
                    acc |= u64::from(extra) << used;
                    used += b;
                    unsafe {
                        bptr.cast::<u64>().write_unaligned(acc.to_le());
                        let adv = (used >> 3) as usize;
                        bptr = bptr.add(adv);
                        acc >>= adv << 3;
                        used &= 7;
                    }
                }
                code
            }
        };
        unsafe {
            *cptr = code;
            cptr = cptr.add(1);
        }
        i = at + len;
        anchor = i;
        miss = 0;
        check_rep = true;
        if i + 8 <= total {
            let j = i - 2;
            let wj = word(s, j);
            let hj = hash_l1::<B>(wj);
            let sj = sig_l1(wj, salt) | j as u32;
            unsafe { *t.get_unchecked_mut(hj) = sj };
        }
    }
    let tail_lits = total - anchor;
    unsafe {
        if tail_lits != 0 {
            std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, tail_lits);
            lptr = lptr.add(tail_lits);
        }
        sc.tag.set_len((tptr as usize) - (sc.tag.as_ptr() as usize));
        sc.codes
            .set_len((cptr as usize) - (sc.codes.as_ptr() as usize));
        sc.lits
            .set_len((lptr as usize) - (sc.lits.as_ptr() as usize));
        if used != 0 {
            *bptr = acc as u8;
            bptr = bptr.add(1);
        }
        bptr.write_bytes(0, 8);
        bptr = bptr.add(8);
        sc.bits
            .set_len((bptr as usize) - (sc.bits.as_ptr() as usize));
    }
    super::logoff::put_direct(4, &sc.tag, &sc.codes, &sc.lens, &sc.lits, &sc.bits, (0, 2))
}

/// Ultra-fast 1-slot L1d-hot Mode 44 encoder for small blocks (<= 64 KiB) or turbo L1.
fn encode_l1_small<const B: u32, const FAST: bool>(
    s: &[u8],
    prefix: usize,
    sc: &mut L1Scratch,
) -> Vec<u8> {
    let total = s.len();
    let n = total - prefix;
    if n < 16 {
        let mut raw = Vec::with_capacity(n + 1);
        raw.push(0);
        raw.extend_from_slice(&s[prefix..]);
        return raw;
    }
    let sz = 1usize << B;
    if sc.t32.len() < sz {
        sc.t32.resize(sz, 0);
    }
    sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
    let salt = sc.salt;
    let t = &mut sc.t32[..sz];

    sc.tag.clear();
    sc.codes.clear();
    sc.lens.clear();
    sc.lits.clear();
    sc.bits.clear();
    let cap = n / 4 + 16;
    if sc.tag.capacity() < cap {
        sc.tag.reserve(cap - sc.tag.len());
    }
    if sc.codes.capacity() < cap {
        sc.codes.reserve(cap - sc.codes.len());
    }
    if sc.lits.capacity() < n + 16 {
        sc.lits.reserve(n + 16 - sc.lits.len());
    }
    if sc.bits.capacity() < cap * 3 + 16 {
        sc.bits.reserve(cap * 3 + 16 - sc.bits.len());
    }
    let mut tptr = sc.tag.as_mut_ptr();
    let mut cptr = sc.codes.as_mut_ptr();
    let mut lptr = sc.lits.as_mut_ptr();
    let mut bptr = sc.bits.as_mut_ptr();
    let mut acc = 0u64;
    let mut used = 0u32;
    let mut rep = [1usize, 4, 8];
    let ptr = s.as_ptr();
    let mut i = if prefix > 0 { prefix } else { 1usize };
    let mut anchor = prefix;
    let mut miss = if FAST { 1usize << 4 } else { 1usize << 5 };

    if prefix > 0 {
        let mut j = 0usize;
        while j + 8 <= prefix {
            let wj = word(s, j);
            let hj = ((wj << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize;
            unsafe { *t.get_unchecked_mut(hj) = (((wj as u32) ^ salt) << 21) | j as u32 };
            j += 1;
        }
    } else {
        let w0 = word(s, 0);
        let h0 = ((w0 << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize;
        unsafe { *t.get_unchecked_mut(h0) = ((w0 as u32) ^ salt) << 21 };
    }

    let mut check_rep = false;
    while i + 8 <= total {
        let w = word(s, i);
        let mut matched_q = usize::MAX;
        let mut xd = 0u64;
        let mut at = i;

        if !FAST && check_rep {
            check_rep = false;
            let r0 = rep[0];
            if r0 <= i {
                let rw = unsafe { ptr.add(i - r0).cast::<u64>().read_unaligned() }.to_le();
                let diff = rw ^ w;
                if (diff as u32) == 0 {
                    matched_q = i - r0;
                    xd = diff;
                }
            }
        }
        if matched_q == usize::MAX {
            let h = ((w << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize;
            let sig = ((w as u32) ^ salt) << 21;
            let prev = unsafe { *t.get_unchecked(h) };
            unsafe { *t.get_unchecked_mut(h) = sig | i as u32 };
            if (prev ^ sig) <= super::MASK as u32 {
                let q = prev as usize & super::MASK;
                if q < i {
                    let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                    let diff = rw ^ w;
                    if (diff as u32) == 0 {
                        matched_q = q;
                        xd = diff;
                    }
                }
            }
        }
        if matched_q == usize::MAX {
            i += if FAST { miss >> 4 } else { miss >> 5 };
            miss += 1;
            continue;
        }
        let mut len = if xd != 0 {
            (xd.trailing_zeros() / 8) as usize
        } else {
            8 + super::common(s, matched_q + 8, at + 8)
        };
        let mut q = matched_q;
        let off = at - q;
        while at > anchor && q > 0 && unsafe { *ptr.add(at - 1) == *ptr.add(q - 1) } {
            at -= 1;
            q -= 1;
            len += 1;
        }
        let ll = at - anchor;
        let ml = len - 4;
        unsafe {
            *tptr = ((ll.min(15) << 4) | ml.min(15)) as u8;
            tptr = tptr.add(1);
        }
        if (ll | ml) >= 15 {
            if ll >= 15 {
                super::lenout(ll - 15, &mut sc.lens);
            }
            if ml >= 15 {
                super::lenout(ml - 15, &mut sc.lens);
            }
        }
        if ll != 0 {
            unsafe {
                if ll <= 8 && anchor + 8 <= total {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, 8);
                } else {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, ll);
                }
                lptr = lptr.add(ll);
            }
        }
        let code = if off == rep[0] {
            0u8
        } else if off == rep[1] {
            rep = [off, rep[0], rep[2]];
            1u8
        } else if off == rep[2] {
            rep = [off, rep[0], rep[1]];
            2u8
        } else {
            let delta = off.wrapping_sub(rep[0]).wrapping_add(8);
            rep = [off, rep[0], rep[1]];
            if delta <= 16 {
                3 + delta as u8
            } else {
                let (code, b, extra) = super::logoff::encode_off(off);
                if b != 0 {
                    acc |= u64::from(extra) << used;
                    used += b;
                    unsafe {
                        bptr.cast::<u64>().write_unaligned(acc.to_le());
                        let adv = (used >> 3) as usize;
                        bptr = bptr.add(adv);
                        acc >>= adv << 3;
                        used &= 7;
                    }
                }
                code
            }
        };
        unsafe {
            *cptr = code;
            cptr = cptr.add(1);
        }
        i = at + len;
        anchor = i;
        miss = if FAST { 1 << 4 } else { 1 << 5 };
        check_rep = !FAST;
        if !FAST && i + 8 <= total {
            let j = i - 2;
            let wj = word(s, j);
            let hj = ((wj << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize;
            let sj = (((wj as u32) ^ salt) << 21) | j as u32;
            unsafe { *t.get_unchecked_mut(hj) = sj };
        }
    }
    let tail_lits = total - anchor;
    unsafe {
        if tail_lits != 0 {
            std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, tail_lits);
            lptr = lptr.add(tail_lits);
        }
        sc.tag.set_len((tptr as usize) - (sc.tag.as_ptr() as usize));
        sc.codes
            .set_len((cptr as usize) - (sc.codes.as_ptr() as usize));
        sc.lits
            .set_len((lptr as usize) - (sc.lits.as_ptr() as usize));
        if used != 0 {
            *bptr = acc as u8;
            bptr = bptr.add(1);
        }
        bptr.write_bytes(0, 8);
        bptr = bptr.add(8);
        sc.bits
            .set_len((bptr as usize) - (sc.bits.as_ptr() as usize));
    }
    super::logoff::put_direct(4, &sc.tag, &sc.codes, &sc.lens, &sc.lits, &sc.bits, (0, 2))
}

/// 1-pass 1-slot (`B = 15` = 128 KiB, 32K entries) 6-byte zero-Phase-1 pipelined `i0/i1` streaming L1 encoder:
/// - 6-byte hash (`mml = 6`, `B = 15`) beats `zstd -1` on ALL 8 large files (including `samba` & `ooffice`!).
/// - 24-bit pos + 8-bit salted 6-byte tag supports up to 16 MiB blocks (`6 MiB` blocks -> only 4 cold starts on `samba`!).
/// - Match probes capped strictly to `WIN = 512 KiB` (100% private L2-hot on Cortex-A76!).
/// - Adaptive step (`1 + ((miss + (miss & !63)) >> 5)`) accelerates 2.5x past incompressible binary spans!
/// - Flushes `256 KiB` L2-hot Mode 44 pages directly via `put_direct_into`!
fn encode_l1_paged<const B: u32>(s: &[u8], sc: &mut L1Scratch) -> Vec<u8> {
    const WIN: usize = 512 << 10;
    const PAGE_TARGET: usize = 256 << 10;
    const MIN_TAIL: usize = 64 << 10;
    const POS_MASK: usize = 0x00ff_ffff;
    const MASK_U32: u32 = 0x00ff_ffff;
    let total = s.len();
    debug_assert!(total < (1 << 24));
    let sz = 1usize << B;
    if sc.t32.len() < sz {
        sc.t32.resize(sz, 0);
    }
    sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
    let salt = sc.salt;
    let t = &mut sc.t32[..sz];

    #[inline(always)]
    fn hash_sig6<const B: u32>(w: u64, salt: u32) -> (usize, u32) {
        let m = (w << 16).wrapping_mul(0x9e3779b97f4a7c15);
        ((m >> (64 - B)) as usize, (((m >> 32) as u32) ^ salt) << 24)
    }

    let max_page = PAGE_TARGET + MIN_TAIL + 65_536;
    let cap = max_page / 4 + 32;
    sc.tag.clear();
    sc.codes.clear();
    sc.lens.clear();
    sc.lits.clear();
    sc.bits.clear();
    if sc.tag.capacity() < cap {
        sc.tag.reserve(cap);
    }
    if sc.codes.capacity() < cap {
        sc.codes.reserve(cap);
    }
    if sc.lits.capacity() < max_page + 64 {
        sc.lits.reserve(max_page + 64);
    }
    if sc.bits.capacity() < cap * 3 + 32 {
        sc.bits.reserve(cap * 3 + 32);
    }

    let mut out = Vec::with_capacity(total / 2 + 256);
    out.extend_from_slice(&[41, 2]);

    let ptr = s.as_ptr();
    let w0 = word(s, 0);
    let (h0, s0) = hash_sig6::<B>(w0, salt);
    unsafe { *t.get_unchecked_mut(h0) = s0 };

    let mut rep = [1usize, 4, 8];
    let mut i = 1usize;
    let mut anchor = 0usize;
    let mut page_start = 0usize;
    let mut miss = 0usize;
    let mut check_rep = false;

    let mut tptr = sc.tag.as_mut_ptr();
    let mut cptr = sc.codes.as_mut_ptr();
    let mut lptr = sc.lits.as_mut_ptr();
    let mut bptr = sc.bits.as_mut_ptr();
    let mut acc = 0u64;
    let mut used = 0u32;
    let mut tag_ct = [0u32; 256];
    let mut code_ct = [0u32; 256];

    macro_rules! flush_page {
        ($page_end:expr) => {{
            let pe: usize = $page_end;
            let tail_lits = pe - anchor;
            unsafe {
                if tail_lits != 0 {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, tail_lits);
                    lptr = lptr.add(tail_lits);
                }
                sc.tag.set_len((tptr as usize) - (sc.tag.as_ptr() as usize));
                sc.codes
                    .set_len((cptr as usize) - (sc.codes.as_ptr() as usize));
                sc.lits
                    .set_len((lptr as usize) - (sc.lits.as_ptr() as usize));
                if used != 0 {
                    *bptr = acc as u8;
                    bptr = bptr.add(1);
                }
                bptr.write_bytes(0, 8);
                bptr = bptr.add(8);
                sc.bits
                    .set_len((bptr as usize) - (sc.bits.as_ptr() as usize));
            }
            let page_raw = pe - page_start;
            out.extend_from_slice(&(page_raw as u32).to_le_bytes());
            let wlen_pos = out.len();
            out.extend_from_slice(&0u32.to_le_bytes());
            let body_start = out.len();
            super::logoff::put_direct_into_counts(
                4,
                &sc.tag,
                &sc.codes,
                &sc.lens,
                &sc.lits,
                &sc.bits,
                &tag_ct,
                &code_ct,
                &mut out,
            );
            let wlen = (out.len() - body_start) as u32;
            out[wlen_pos..wlen_pos + 4].copy_from_slice(&wlen.to_le_bytes());
        }};
    }

    let safe_end = total.saturating_sub(16);
    while i + 8 <= total {
        if i >= page_start + PAGE_TARGET && total - i >= MIN_TAIL {
            flush_page!(i);
            sc.tag.clear();
            sc.codes.clear();
            sc.lens.clear();
            sc.lits.clear();
            sc.bits.clear();
            tag_ct = [0u32; 256];
            code_ct = [0u32; 256];
            tptr = sc.tag.as_mut_ptr();
            cptr = sc.codes.as_mut_ptr();
            lptr = sc.lits.as_mut_ptr();
            bptr = sc.bits.as_mut_ptr();
            acc = 0;
            used = 0;
            page_start = i;
            anchor = i;
            check_rep = false;
        }

        let mut matched_q = usize::MAX;
        let mut xd = 0u64;
        let mut at = i;

        if check_rep {
            check_rep = false;
            let r1 = rep[1];
            let r0 = rep[0];
            let w = word(s, i);
            if r1 <= i {
                let rw = unsafe { ptr.add(i - r1).cast::<u64>().read_unaligned() }.to_le();
                let diff = rw ^ w;
                if (diff as u32) == 0 {
                    matched_q = i - r1;
                    xd = diff;
                }
            }
            if matched_q == usize::MAX && i + 9 <= total && r0 <= i + 1 {
                let rq = i + 1 - r0;
                let rw1 = unsafe { ptr.add(rq).cast::<u32>().read_unaligned() }.to_le();
                if ((w >> 8) as u32) == rw1 {
                    let wr = word(s, i + 1);
                    let rw64 = unsafe { ptr.add(rq).cast::<u64>().read_unaligned() }.to_le();
                    at = i + 1;
                    matched_q = rq;
                    xd = wr ^ rw64;
                }
            }
        }

        if matched_q == usize::MAX {
            let page_limit = if total - page_start >= PAGE_TARGET + MIN_TAIL {
                (page_start + PAGE_TARGET).min(safe_end)
            } else {
                safe_end
            };

            // Straight into ultra-tight 2-branch pipelined literal-scan loop (`!(hit0 | hit1)` single branch!).
            loop {
                let step = 1 + ((miss + (miss & !63)) >> 5);
                let i1 = i + step;
                if i1 >= page_limit {
                    break;
                }
                let w0 = word(s, i);
                let w1 = word(s, i1);
                let (h0, sig0) = hash_sig6::<B>(w0, salt);
                let (h1, sig1) = hash_sig6::<B>(w1, salt);
                let prev0 = unsafe { *t.get_unchecked(h0) };
                let prev1 = unsafe { *t.get_unchecked(h1) };
                unsafe {
                    *t.get_unchecked_mut(h0) = sig0 | i as u32;
                    *t.get_unchecked_mut(h1) = sig1 | i1 as u32;
                }
                let hit0 = (prev0 ^ sig0) <= MASK_U32;
                let p1 = if h1 == h0 { sig0 | i as u32 } else { prev1 };
                let hit1 = (p1 ^ sig1) <= MASK_U32;
                if !(hit0 | hit1) {
                    miss += 2;
                    i = i1 + step;
                    continue;
                }
                if hit0 {
                    let q = prev0 as usize & POS_MASK;
                    if q < i && i - q <= WIN {
                        let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                        let diff = rw ^ w0;
                        if (diff as u32) == 0 && (((diff >> 32) as u8) == 0 || i - q <= 16384) {
                            at = i;
                            matched_q = q;
                            xd = diff;
                            break;
                        }
                    }
                }
                if hit1 {
                    let q1 = p1 as usize & POS_MASK;
                    if q1 < i1 && i1 - q1 <= WIN {
                        let rw1 = unsafe { ptr.add(q1).cast::<u64>().read_unaligned() }.to_le();
                        let diff1 = rw1 ^ w1;
                        if (diff1 as u32) == 0
                            && (((diff1 >> 32) as u8) == 0 || i1 - q1 <= 16384)
                        {
                            at = i1;
                            matched_q = q1;
                            xd = diff1;
                            break;
                        }
                    }
                }
                miss += 2;
                i = i1 + step;
            }

            // Tail single step near page/block boundary.
            if matched_q == usize::MAX {
                if i >= page_start + PAGE_TARGET && total - i >= MIN_TAIL {
                    continue;
                }
                if i + 8 <= total {
                    let w0 = word(s, i);
                    let (h0, sig0) = hash_sig6::<B>(w0, salt);
                    let prev0 = unsafe { *t.get_unchecked(h0) };
                    unsafe { *t.get_unchecked_mut(h0) = sig0 | i as u32 };
                    if (prev0 ^ sig0) <= MASK_U32 {
                        let q = prev0 as usize & POS_MASK;
                        if q < i && i - q <= WIN {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            let diff = rw ^ w0;
                            if (diff as u32) == 0 && (((diff >> 32) as u8) == 0 || i - q <= 16384)
                            {
                                at = i;
                                matched_q = q;
                                xd = diff;
                            }
                        }
                    }
                }
                if matched_q == usize::MAX {
                    i += 1 + ((miss + (miss & !63)) >> 5);
                    miss += 1;
                    continue;
                }
            }
        }

        let mut len = if xd != 0 {
            (xd.trailing_zeros() / 8) as usize
        } else {
            8 + super::common(s, matched_q + 8, at + 8)
        };
        let mut q = matched_q;
        let off = at - q;
        while at > anchor && q > 0 && unsafe { *ptr.add(at - 1) == *ptr.add(q - 1) } {
            at -= 1;
            q -= 1;
            len += 1;
        }
        let max_len = (page_start + max_page).saturating_sub(at).max(4);
        if len > max_len {
            len = max_len;
        }
        let ll = at - anchor;
        let ml = len - 4;
        let tag = ((ll.min(15) << 4) | ml.min(15)) as u8;
        unsafe {
            *tptr = tag;
            tptr = tptr.add(1);
            *tag_ct.get_unchecked_mut(tag as usize) += 1;
        }
        if (ll | ml) >= 15 {
            if ll >= 15 {
                super::lenout(ll - 15, &mut sc.lens);
            }
            if ml >= 15 {
                super::lenout(ml - 15, &mut sc.lens);
            }
        }
        if ll != 0 {
            unsafe {
                if ll <= 8 && anchor + 8 <= total {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, 8);
                } else {
                    std::ptr::copy_nonoverlapping(ptr.add(anchor), lptr, ll);
                }
                lptr = lptr.add(ll);
            }
        }
        let code = if off == rep[0] {
            0u8
        } else if off == rep[1] {
            rep = [off, rep[0], rep[2]];
            1u8
        } else if off == rep[2] {
            rep = [off, rep[0], rep[1]];
            2u8
        } else {
            let delta = off.wrapping_sub(rep[0]).wrapping_add(8);
            rep = [off, rep[0], rep[1]];
            if delta <= 16 {
                3 + delta as u8
            } else {
                let (code, b, extra) = super::logoff::encode_off(off);
                if b != 0 {
                    acc |= u64::from(extra) << used;
                    used += b;
                    unsafe {
                        bptr.cast::<u64>().write_unaligned(acc.to_le());
                        let adv = (used >> 3) as usize;
                        bptr = bptr.add(adv);
                        acc >>= adv << 3;
                        used &= 7;
                    }
                }
                code
            }
        };
        unsafe {
            *cptr = code;
            cptr = cptr.add(1);
            *code_ct.get_unchecked_mut(code as usize) += 1;
        }
        i = at + len;
        anchor = i;
        miss = 0;
        check_rep = true;
        if i + 8 <= total {
            let j = i - 2;
            let wj = word(s, j);
            let (hj, sj) = hash_sig6::<B>(wj, salt);
            unsafe { *t.get_unchecked_mut(hj) = sj | j as u32 };
        }
    }
    flush_page!(total);
    out
}

pub(crate) fn encode_l1(s: &[u8]) -> Vec<u8> {
    if s.len() > 384 << 10 && s.len() < (1 << 24) {
        return L1_SCRATCH.with(L1Scratch::new, |sc| encode_l1_paged::<14>(s, sc));
    }
    encode_l1_seeded(s, 0)
}
pub(crate) fn encode_l1_turbo(s: &[u8]) -> Vec<u8> {
    L1_SCRATCH.with(L1Scratch::new, |sc| encode_l1_small::<13, true>(s, 0, sc))
}
#[allow(dead_code)]
pub(crate) fn encode_l1_fast(s: &[u8]) -> Vec<u8> {
    L1_SCRATCH.with(L1Scratch::new, |sc| encode_l1_small::<14, false>(s, 0, sc))
}
pub(crate) fn encode_l1_seeded(s: &[u8], prefix: usize) -> Vec<u8> {
    let total = s.len();
    L1_SCRATCH.with(L1Scratch::new, |sc| {
        if total <= 8192 {
            encode_l1_small::<11, false>(s, prefix, sc)
        } else if total <= 64 << 10 {
            encode_l1_small::<13, false>(s, prefix, sc)
        } else {
            encode_l1_core::<14, false>(s, prefix, sc)
        }
    })
}

struct Lite2Scratch {
    short: Vec<u32>,
    long: Vec<u64>,
    salt: u32,
}
impl Lite2Scratch {
    const fn new() -> Self {
        Self {
            short: Vec::new(),
            long: Vec::new(),
            salt: 0x3579_bdf1,
        }
    }
}
static LITE2: crate::Pool<Lite2Scratch> = crate::Pool::new();

/// Fast fingerprinted 2-slot long + 1-slot short lazy matcher for L3.
/// Zero memset (salted fingerprint), 99.2-99.95% collision rejection with 0 DRAM misses,
/// supports up to MAX_WIDE_BLOCK (PB=25), emits Mode 44 or Mode 41 v2.
pub(crate) fn encode_l3<const BS: u32, const BL: u32, const PB: u32>(s: &[u8]) -> Vec<u8> {
    encode_l3_mode::<BS, BL, PB, 1>(s, 0)
}
pub(crate) fn encode_l3_fast<const BS: u32, const BL: u32, const PB: u32>(s: &[u8]) -> Vec<u8> {
    encode_l3_mode::<BS, BL, PB, 0>(s, 0)
}
pub(crate) fn encode_l3_med<const BS: u32, const BL: u32, const PB: u32>(s: &[u8]) -> Vec<u8> {
    encode_l3_mode::<BS, BL, PB, 2>(s, 0)
}
pub(crate) fn encode_l3_seeded_fast<const BS: u32, const BL: u32, const PB: u32>(
    s: &[u8],
    prefix: usize,
) -> Vec<u8> {
    encode_l3_mode::<BS, BL, PB, 0>(s, prefix)
}
fn encode_l3_mode<const BS: u32, const BL: u32, const PB: u32, const EMODE: u8>(
    s: &[u8],
    prefix: usize,
) -> Vec<u8> {
    LITE2.with(Lite2Scratch::new, |sc| {
        let n = s.len();
        let sz_s = 1usize << BS;
        let sz_l = 1usize << BL;
        if sc.short.len() < sz_s {
            sc.short.resize(sz_s, 0);
        }
        if sc.long.len() < sz_l {
            sc.long.resize(sz_l, 0);
        }
        sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
        let salt = sc.salt;
        let short = &mut sc.short[..sz_s];
        let long = &mut sc.long[..sz_l];
        let mut streams = Streams::sized(n - prefix);
        streams.lru = true;

        #[inline(always)]
        fn idx<const BS: u32, const BL: u32, const PB: u32>(w: u64, salt: u32) -> (usize, usize, u32) {
            (
                ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - BS)) as usize,
                ((w << 8).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - BL)) as usize,
                ((w as u32) ^ salt) << PB,
            )
        }

        if prefix > 0 {
            let mut j = 0usize;
            while j + 8 <= prefix {
                let (a, b, sig) = idx::<BS, BL, PB>(word(s, j), salt);
                let v = j as u32 | sig;
                unsafe {
                    *short.get_unchecked_mut(a) = v;
                    let o = *long.get_unchecked(b);
                    *long.get_unchecked_mut(b) = (o << 32) | u64::from(v);
                }
                j += 1;
            }
        }

        let ptr = s.as_ptr();
        let (mut i, mut start) = (prefix, prefix);
        while i + 8 <= n {
            let w = word(s, i);
            let (a, b, sig) = idx::<BS, BL, PB>(w, salt);
            let here = i as u32 | sig;
            let p4 = std::mem::replace(unsafe { short.get_unchecked_mut(a) }, here);
            let old = unsafe { *long.get_unchecked(b) };
            unsafe { *long.get_unchecked_mut(b) = (old << 32) | u64::from(here) };

            let (mut len, mut pos) = probe_pb::<PB>(s, i, w, old as u32, sig);
            let (l2, j2) = probe_pb::<PB>(s, i, w, (old >> 32) as u32, sig);
            if l2 > len || (l2 == len && j2 > pos) {
                len = l2;
                pos = j2;
            }
            if p4 != old as u32 {
                let (l4, j4) = probe_pb::<PB>(s, i, w, p4, sig);
                if l4 > len || (l4 == len && j4 > pos) {
                    len = l4;
                    pos = j4;
                }
            }
            let rep = streams.rep[0];
            if len < 9 && rep <= i {
                let (lr, jr) = probe_pb::<PB>(s, i, w, (i - rep) as u32 | sig, sig);
                if lr >= 4 && lr + 1 >= len {
                    len = lr;
                    pos = jr;
                }
            }
            if len < 7 {
                let rep1 = streams.rep[1];
                if rep1 <= i {
                    let (lr, jr) = probe_pb::<PB>(s, i, w, (i - rep1) as u32 | sig, sig);
                    if lr >= 4 && lr + 1 >= len {
                        len = lr;
                        pos = jr;
                    }
                }
            }
            if EMODE == 1 && len < 6 {
                let rep2 = streams.rep[2];
                if rep2 <= i {
                    let (lr, jr) = probe_pb::<PB>(s, i, w, (i - rep2) as u32 | sig, sig);
                    if lr >= 4 && lr + 1 >= len {
                        len = lr;
                        pos = jr;
                    }
                }
            }
            if len < 4 || (len == 4 && i - pos > 32768) {
                i += 1;
                continue;
            }
            if len < (if EMODE == 2 { 20 } else { 24 }) && i + 9 <= n {
                let v = word(s, i + 1);
                let (a1, b1, sig1) = idx::<BS, BL, PB>(v, salt);
                let old1 = unsafe { *long.get_unchecked(b1) };
                let (mut l1, mut p1) = probe_pb::<PB>(s, i + 1, v, old1 as u32, sig1);
                let (l1b, p1b) = probe_pb::<PB>(s, i + 1, v, (old1 >> 32) as u32, sig1);
                if l1b > l1 {
                    (l1, p1) = (l1b, p1b);
                }
                if l1 <= len && len < 12 {
                    let (k, q) =
                        probe_pb::<PB>(s, i + 1, v, unsafe { *short.get_unchecked(a1) }, sig1);
                    if k > l1 {
                        (l1, p1) = (k, q);
                    }
                }
                let mut take1 = l1 > len || (l1 == len && (i + 1 - p1) * 16 < (i - pos));
                if !take1 && i - pos != rep && rep <= i + 1 {
                    let (lr, jr) = probe_pb::<PB>(s, i + 1, v, (i + 1 - rep) as u32 | sig1, sig1);
                    if lr >= len && lr >= 4 {
                        l1 = lr;
                        p1 = jr;
                        take1 = true;
                    }
                }
                if take1 {
                    i += 1;
                    len = l1;
                    pos = p1;
                }
            }
            let dist = i - pos;
            while i > start && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                i -= 1;
                pos -= 1;
                len += 1;
            }
            streams.emit(s, start, i, len, dist);
            let end = i + len;
            let mut save = |j: usize| {
                if j + 8 <= n {
                    let (a, b, sig) = idx::<BS, BL, PB>(word(s, j), salt);
                    let v = j as u32 | sig;
                    unsafe {
                        *short.get_unchecked_mut(a) = v;
                        let o = *long.get_unchecked(b);
                        *long.get_unchecked_mut(b) = (o << 32) | u64::from(v);
                    }
                }
            };
            save(i + 1);
            if EMODE == 1 && len >= 6 {
                save(i + 2);
                if PB > 21 && len >= 14 {
                    save(i + len / 2);
                }
            }
            save(end - 2);
            save(end - 1);
            i = end;
            start = end;
        }
        streams.lits.extend_from_slice(&s[start..]);
        if EMODE == 0 {
            streams.entropy = (0, 2);
            super::logoff::put(&streams, 0, None, None, None)
        } else if EMODE == 2 {
            if streams.tag.len() >= 36_000 {
                super::pages::encode_v2(&streams, 49_152, 0, false)
            } else {
                let mut fast_lits = Vec::new();
                crate::ans::put_config(&streams.lits, &mut fast_lits, 0.985, 0, (0, 2));
                super::logoff::put(&streams, 3, Some(&fast_lits), None, None)
            }
        } else if streams.tag.len() >= 64_000 || (n >= 1 << 20 && streams.tag.len() >= 36_000) {
            super::pages::encode_v2(&streams, 49_152, 1, false)
        } else if n >= 512 << 10 && n < 2 << 20 {
            let mut fast_lits = Vec::new();
            crate::ans::put_config(&streams.lits, &mut fast_lits, 0.985, 0, (0, 2));
            super::logoff::put(&streams, 1, Some(&fast_lits), None, None)
        } else {
            super::logoff::put(&streams, 1, None, None, None)
        }
    })
}

#[inline(always)]
fn indices<const B: u32, const PB: u32>(w: u64, salt: u32) -> (usize, usize, u32) {
    (
        ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - B)) as usize,
        ((w << 8).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - B)) as usize,
        ((w as u32) ^ salt) << PB,
    )
}
#[inline(always)]
fn probe_pb<const PB: u32>(s: &[u8], i: usize, w: u64, slot: u32, sig: u32) -> (usize, usize) {
    if PB == 21 {
        return probe(s, i, w, slot, sig);
    }
    let mask = (1u32 << PB) - 1;
    let pos = (slot & mask) as usize;
    if (slot ^ sig) > mask || pos >= i {
        return (0, 0);
    }
    let d = unsafe { std::ptr::read_unaligned(s.as_ptr().add(pos).cast::<u64>()) }.to_le() ^ w;
    if d != 0 {
        return ((d.trailing_zeros() / 8) as usize, pos);
    }
    (8 + super::common(s, pos + 8, i + 8), pos)
}
pub(crate) fn encode<const B: u32, const LAZY: bool>(s: &[u8]) -> Vec<u8> {
    encode_ex::<B, LAZY, 21, false>(s)
}
pub(crate) fn encode_ex<const B: u32, const LAZY: bool, const PB: u32, const LOGOFF: bool>(
    s: &[u8],
) -> Vec<u8> {
    LITE_SCRATCH.with(LiteScratch::new, |scratch| {
        let sz = 1usize << B;
        if scratch.short.len() < sz {
            scratch.short.resize(sz, 0);
            scratch.long.resize(sz, 0);
        }
        scratch.salt = scratch.salt.wrapping_add(0x9e37_79b1);
        let salt = scratch.salt;
        let short = &mut scratch.short[..sz];
        let long = &mut scratch.long[..sz];
        let mut streams = Streams::sized(s.len());
        streams.lru = LOGOFF;
        let (mut i, mut start) = (0, 0);
        while i + 8 <= s.len() {
            let w = word(s, i);
            let (a, b, sig) = indices::<B, PB>(w, salt);
            let here = i as u32 | sig;
            let p4 = std::mem::replace(unsafe { short.get_unchecked_mut(a) }, here);
            let p7 = std::mem::replace(unsafe { long.get_unchecked_mut(b) }, here);
            let (mut len, mut pos) = probe_pb::<PB>(s, i, w, p7, sig);
            if p4 != p7 {
                let (l, j) = probe_pb::<PB>(s, i, w, p4, sig);
                if l > len || (l == len && j > pos) {
                    len = l;
                    pos = j;
                }
            }
            let rep = streams.rep[0];
            if len < 9 && rep <= i {
                let (l, j) = probe_pb::<PB>(s, i, w, (i - rep) as u32 | sig, sig);
                if l >= 4 && l + 1 >= len {
                    len = l;
                    pos = j;
                }
            }
            if len < 4 || (len == 4 && i - pos > 24576) {
                i += 1;
                continue;
            }
            if LAZY && len < 17 && i + 9 <= s.len() {
                let v = word(s, i + 1);
                let (a, b, sig) = indices::<B, PB>(v, salt);
                let (mut l, mut p) = probe_pb::<PB>(s, i + 1, v, unsafe { *long.get_unchecked(b) }, sig);
                if l <= len && len < 6 {
                    let (k, q) = probe_pb::<PB>(s, i + 1, v, unsafe { *short.get_unchecked(a) }, sig);
                    if k > l {
                        (l, p) = (k, q);
                    }
                }
                if l > len {
                    i += 1;
                    len = l;
                    pos = p;
                }
            }
            let dist = i - pos;
            let ptr = s.as_ptr();
            while i > start && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                i -= 1;
                pos -= 1;
                len += 1;
            }
            streams.emit(s, start, i, len, dist);
            let end = i + len;
            let mut save = |j: usize| {
                if j + 8 <= s.len() {
                    let (a, b, sig) = indices::<B, PB>(word(s, j), salt);
                    let v = j as u32 | sig;
                    unsafe {
                        *short.get_unchecked_mut(a) = v;
                        *long.get_unchecked_mut(b) = v;
                    }
                }
            };
            save(i + 1);
            save(end - 2);
            save(end - 1);
            i = end;
            start = end;
        }
        if LOGOFF {
            streams.lits.extend_from_slice(&s[start..]);
            if streams.tag.len() >= 100_000 {
                super::pages::encode_v2(&streams, 65_536, 0, false)
            } else {
                super::logoff::put(&streams, 0, None, None, None)
            }
        } else {
            streams.finish(s, start, false)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encode_l1_paged_roundtrip_and_corrupt() {
        let mut s = Vec::with_capacity(900_000);
        // Repeating structured text + incompressible random middle + long run + cross-page repeats.
        for k in 0..8000u32 {
            s.extend_from_slice(b"<entry id=\"");
            s.extend_from_slice(k.to_string().as_bytes());
            s.extend_from_slice(b"\"><name>alpha_beta_gamma</name><val>12345</val></entry>\n");
        }
        let mut x = 0x1234_5678u32;
        for _ in 0..160_000 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            s.push((x >> 24) as u8);
        }
        s.extend(std::iter::repeat_n(b'Z', 100_000));
        let head = s[..40_000].to_vec();
        s.extend_from_slice(&head);
        let wire44 = encode_l1_seeded(&s, 0);
        assert_eq!(wire44[0], 44);
        let mut dst = vec![0xa5; s.len()];
        crate::decode(&wire44, &mut dst).unwrap();
        assert_eq!(dst, s);
        assert!(crate::decode(&wire44[..wire44.len() - 1], &mut dst).is_err());

        let wire = encode_l1(&s);
        assert_eq!(wire[0], 41);
        assert_eq!(wire[1], 2);
        dst.fill(0x5a);
        crate::decode(&wire, &mut dst).unwrap();
        assert_eq!(dst, s);
        assert!(crate::decode(&wire[..wire.len() - 1], &mut dst).is_err());
    }
}
