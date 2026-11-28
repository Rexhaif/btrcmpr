pub(crate) mod lite;
pub(crate) mod logoff;
pub(crate) mod prefixframe;
use crate::{Result, ans, bad, take};
#[inline(always)]
pub(crate) fn word(s: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(s[i..i + 8].try_into().unwrap())
}
#[inline(always)]
pub(crate) fn common(s: &[u8], mut a: usize, mut b: usize) -> usize {
    let start = b;
    while b + 8 <= s.len() {
        let d = word(s, a) ^ word(s, b);
        if d != 0 {
            return b - start + d.trailing_zeros() as usize / 8;
        }
        a += 8;
        b += 8
    }
    while b < s.len() && s[a] == s[b] {
        a += 1;
        b += 1
    }
    b - start
}
const MASK: usize = (1 << 21) - 1;
#[derive(Clone, Copy)]
struct Key {
    a: usize,
    b: usize,
    sig: u32,
}
#[inline(always)]
fn hashes(w: u64) -> Key {
    let h = (w as u32).wrapping_mul(0x9e3779b1);
    Key {
        a: (h >> 16) as usize,
        b: ((w << 8).wrapping_mul(0xcf1bbcdcb7a56463) >> 48) as usize,
        sig: h << 21,
    }
}
#[inline(always)]
fn probe(s: &[u8], i: usize, w: u64, slot: u32, sig: u32) -> (usize, usize) {
    let pos = slot as usize & MASK;
    if (slot ^ sig) > MASK as u32 || pos >= i {
        return (0, 0);
    }
    // Stored positions and i have eight readable bytes; pos is strictly earlier.
    let d = unsafe { std::ptr::read_unaligned(s.as_ptr().add(pos).cast::<u64>()) }.to_le() ^ w;
    if d != 0 {
        return ((d.trailing_zeros() / 8) as usize, pos);
    }
    (8 + common(s, pos + 8, i + 8), pos)
}
fn lenout(mut n: usize, v: &mut Vec<u8>) {
    while n >= 128 {
        v.push(n as u8 | 128);
        n >>= 7
    }
    v.push(n as u8)
}
#[inline(always)]
pub(crate) fn lenin(v: &mut &[u8]) -> Result<usize> {
    let mut n = 0;
    for shift in (0..=21).step_by(7) {
        let b = take(v, 1)?[0];
        n |= ((b & 127) as usize) << shift;
        if b < 128 {
            return Ok(n);
        }
    }
    Err(bad())
}
pub(crate) struct Streams {
    tag: Vec<u8>,
    offs: Vec<u8>,
    lits: Vec<u8>,
    lens: Vec<u8>,
    low: Vec<u8>,
    mid: Vec<u8>,
    far: Vec<u8>,
    pub(crate) rep: [usize; 3],
    pub(crate) lru: bool,
    minimum: usize,
    // Histogram and rank planner for these streams only.
    entropy: (usize, usize),
}
impl Streams {
    fn new() -> Self {
        Self {
            tag: vec![],
            offs: vec![],
            lits: vec![],
            lens: vec![],
            low: vec![],
            mid: vec![],
            far: vec![],
            rep: [1, 4, 8],
            lru: false,
            minimum: 4,
            entropy: (0, 0),
        }
    }
    pub(crate) fn sized(n: usize) -> Self {
        let mut s = Self::new();
        s.tag.reserve(n / 8);
        s.offs.reserve(n / 8);
        s.lits.reserve(n / 5 + 16);
        s.low.reserve(n / 8 + 16);
        s.mid.reserve(n / 32 + 16);
        s
    }
    #[inline(always)]
    pub(crate) fn emit(&mut self, s: &[u8], anchor: usize, i: usize, best: usize, off: usize) {
        let ll = i - anchor;
        let ml = best - self.minimum;
        self.tag.push(((ll.min(15) << 4) | ml.min(15)) as u8);
        if ll >= 15 {
            lenout(ll - 15, &mut self.lens)
        }
        if ml >= 15 {
            lenout(ml - 15, &mut self.lens)
        }
        if ll != 0 {
            if ll <= 8 && anchor + 8 <= s.len() && self.lits.capacity() - self.lits.len() >= 8 {
                let n = self.lits.len();
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        s.as_ptr().add(anchor),
                        self.lits.as_mut_ptr().add(n),
                        8,
                    );
                    self.lits.set_len(n + ll);
                }
            } else {
                self.lits.extend_from_slice(&s[anchor..i]);
            }
        }
        self.offset(off);
    }
    #[inline(always)]
    fn offset(&mut self, off: usize) {
        if off == self.rep[0] {
            self.offs.push(0);
            if !self.lru {
                self.rep = [off, self.rep[0], self.rep[1]];
            }
            return;
        } else if off == self.rep[1] {
            self.offs.push(1);
            if self.lru {
                self.rep = [off, self.rep[0], self.rep[2]];
            } else {
                self.rep = [off, self.rep[0], self.rep[1]];
            }
            return;
        } else if off == self.rep[2] {
            self.offs.push(2);
        } else {
            let delta = off.wrapping_sub(self.rep[0]).wrapping_add(8);
            if delta <= 16 {
                self.offs.push(3 + delta as u8)
            } else if off <= 64 {
                self.offs.push(19 + off as u8)
            } else if off + 19 < 32768 {
                let v = off + 19;
                self.offs.push(84 + (v >> 8) as u8);
                self.low.push(v as u8)
            } else {
                let v = off + 19;
                let high = v >> 16;
                self.offs.push(212 + high.min(43) as u8);
                if high >= 43 {
                    lenout(high - 43, &mut self.far);
                }
                self.low.push(v as u8);
                self.mid.push((v >> 8) as u8)
            }
        }
        self.rep = [off, self.rep[0], self.rep[1]];
    }
    pub(crate) fn clear_reuse(&mut self) {
        self.tag.clear();
        self.offs.clear();
        self.lits.clear();
        self.lens.clear();
        self.low.clear();
        self.mid.clear();
        self.far.clear();
        self.rep = [1, 4, 8];
        self.lru = false;
        self.minimum = 4;
        self.entropy = (0, 0);
    }
    pub(crate) fn finish_borrow(&mut self, s: &[u8], anchor: usize, archive: bool) -> Vec<u8> {
        self.lits.extend_from_slice(&s[anchor..]);
        self.low.extend_from_slice(&[0; 16]);
        self.mid.extend_from_slice(&[0; 16]);
        let extended = !self.far.is_empty();
        let mut out = Vec::with_capacity(s.len() / 2 + 128);
        out.push(match (self.minimum == 3, extended) {
            (true, true) => 17,
            (true, false) => 16,
            (false, true) => 13,
            (false, false) => 1,
        });
        let raw_frac = if archive { 0.90 } else { 0.985 };
        for v in [
            &self.tag, &self.offs, &self.lens, &self.lits, &self.low, &self.mid,
        ] {
            ans::put_config(v, &mut out, raw_frac, 0, self.entropy);
        }
        if extended {
            ans::put_config(&self.far, &mut out, 0.985, 0, self.entropy);
        }
        out
    }
    pub(crate) fn finish(self, s: &[u8], anchor: usize, archive: bool) -> Vec<u8> {
        self.finish_policy(s, anchor, archive, false)
    }
    fn finish_policy(self, s: &[u8], anchor: usize, archive: bool, tight: bool) -> Vec<u8> {
        self.finish_literals(s, anchor, archive, tight, None)
    }
    pub(crate) fn finish_literals(
        self,
        s: &[u8],
        anchor: usize,
        archive: bool,
        tight: bool,
        custom: Option<&[u8]>,
    ) -> Vec<u8> {
        self.finish_coded::<0>(s, anchor, archive, tight, custom)
    }
    fn finish_coded<const PACK: u8>(
        mut self,
        s: &[u8],
        anchor: usize,
        archive: bool,
        tight: bool,
        custom: Option<&[u8]>,
    ) -> Vec<u8> {
        self.lits.extend(&s[anchor..]);

        if PACK == 6 && self.tag.len() >= 48_000 {
            return pages::encode_v2(&self, 49_152, if s.len() >= 1 << 20 { 2 } else { 1 }, false);
        }
        if PACK >= 4 {
            if PACK == 7 {
                self.entropy = (2, 1);
            }
            return logoff::put(
                &self,
                if PACK == 5 || PACK == 7 {
                    0
                } else if PACK == 6 && s.len() >= 1 << 20 {
                    2
                } else {
                    1
                },
                custom,
                None,
                None,
            );
        }
        if PACK == 3
            && self.tag.len() >= 2 * pages::COMMANDS
            && let Some(literals) = custom
        {
            return pages::encode::<{ pages::COMMANDS }>(&self, literals);
        }
        self.low.extend([0; 16]);
        self.mid.extend([0; 16]);
        let extended = !self.far.is_empty();
        let mut out = vec![match (self.minimum == 3, extended) {
            (true, true) => 17,
            (true, false) => 16,
            (false, true) => 13,
            (false, false) => 1,
        }];
        for (stream, v) in [
            &self.tag, &self.offs, &self.lens, &self.lits, &self.low, &self.mid,
        ]
        .into_iter()
        .enumerate()
        {
            if stream == 3
                && let Some(payload) = custom
            {
                out.extend(payload);
            } else if PACK != 0 && (stream <= 1 || (PACK == 2 && stream == 2)) {
                ans::put_alternative(v, &mut out, 3);
            } else if tight {
                ans::put_tight(v, &mut out)
            } else {
                ans::put_config(
                    v,
                    &mut out,
                    if archive { 0.90 } else { 0.985 },
                    0,
                    self.entropy,
                )
            }
        }
        if extended {
            ans::put_config(&self.far, &mut out, 0.985, 0, self.entropy);
        }
        out
    }
}
pub fn encode<const ARCHIVE: bool>(s: &[u8]) -> Vec<u8> {
    legacy::<ARCHIVE, 16, 16, false, 0>(s)
}
pub(crate) fn legacy<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
>(
    s: &[u8],
) -> Vec<u8> {
    legacy_ext::<ARCHIVE, SHORT, LONG, TWICE, FILL, 0>(s)
}
pub(crate) fn legacy_ext<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
    const EXTRA: u32,
>(
    s: &[u8],
) -> Vec<u8> {
    legacy_width::<ARCHIVE, SHORT, LONG, TWICE, FILL, EXTRA, 21>(s)
}
pub(crate) fn legacy_width<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
    const EXTRA: u32,
    const PB: u32,
>(
    s: &[u8],
) -> Vec<u8> {
    legacy_policy::<ARCHIVE, SHORT, LONG, TWICE, FILL, EXTRA, PB, false, 0>(s)
}

// Distant matches need more offset bytes and can miss the decoder cache.
#[inline(always)]
fn history_value(len: usize, off: usize, repeat: usize) -> isize {
    if len < 4 {
        return -200;
    }
    let cost = if off == repeat {
        0
    } else {
        3 + 5 * (off >= 65) as isize
            + 3 * (off >= 1024) as isize
            + 6 * (off >= 32749) as isize
            + 3 * (off >= 262144) as isize
            + 4 * (off >= 2818029) as isize
    };
    5 * len as isize - cost
}
pub(crate) fn legacy_policy<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
    const EXTRA: u32,
    const PB: u32,
    const COST: bool,
    const GATE: u32,
>(
    s: &[u8],
) -> Vec<u8> {
    history_model::<
        ARCHIVE,
        SHORT,
        LONG,
        TWICE,
        FILL,
        EXTRA,
        PB,
        COST,
        GATE,
        0,
        false,
        false,
        0,
        false,
    >(s)
}

// Maximum distance by match length (4 through 12). Repeat distances are exempt.
#[inline(always)]
fn remote_short<const LIMIT: u8>(len: usize, off: usize, rep: usize) -> bool {
    if LIMIT == 0 || !(4..13).contains(&len) || off == rep {
        return false;
    }
    let powers = if LIMIT == 1 {
        [14, 18, 21, 23, 24, 25, 25, 25, 25]
    } else {
        [13, 17, 19, 21, 22, 23, 24, 25, 25]
    };
    off > 1usize << powers[len - 4]
}
#[inline(always)]
fn local_price<const LIMIT: u8>(len: usize, off: usize, rep: usize) -> isize {
    if remote_short::<LIMIT>(len, off, rep) {
        return -180;
    }
    let price = history_value(len, off, rep);
    if LIMIT != 0 && off != rep {
        price
            - 3 * ((off >= 262_144) as isize
                + (off >= 1_048_576) as isize
                + (off >= 4_194_304) as isize)
    } else {
        price
    }
}
pub(crate) fn history_model<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
    const EXTRA: u32,
    const PB: u32,
    const COST: bool,
    const GATE: u32,
    const LIMIT: u8,
    const CONTEXT: bool,
    const DISTINCT: bool,
    const PACK: u8,
    const NINTH: bool,
>(
    s: &[u8],
) -> Vec<u8> {
    history_model_seeded::<
        ARCHIVE, SHORT, LONG, TWICE, FILL, EXTRA, PB, COST, GATE, LIMIT, CONTEXT, DISTINCT, PACK,
        NINTH,
    >(s, 0)
}

pub(crate) fn history_model_seeded<
    const ARCHIVE: bool,
    const SHORT: u32,
    const LONG: u32,
    const TWICE: bool,
    const FILL: usize,
    const EXTRA: u32,
    const PB: u32,
    const COST: bool,
    const GATE: u32,
    const LIMIT: u8,
    const CONTEXT: bool,
    const DISTINCT: bool,
    const PACK: u8,
    const NINTH: bool,
>(
    s: &[u8],
    prefix: usize,
) -> Vec<u8> {
    #[inline(always)]
    fn wide_probe<const PB: u32>(
        s: &[u8],
        i: usize,
        w: u64,
        slot: u32,
        sig: u32,
    ) -> (usize, usize) {
        if PB == 21 {
            return probe(s, i, w, slot, sig);
        }
        let mask = (1u32 << PB) - 1;
        let pos = (slot & mask) as usize;
        if (slot ^ sig) > mask || pos >= i {
            return (0, 0);
        }
        let d = word(s, pos) ^ w;
        if d != 0 {
            return (d.trailing_zeros() as usize / 8, pos);
        }
        (8 + common(s, pos + 8, i + 8), pos)
    }
    #[inline(always)]
    fn superkey<const B: u32>(s: &[u8], i: usize, w: u64) -> usize {
        let x = u32::from_le_bytes(s[i + 8..i + 12].try_into().unwrap()) as u64;
        ((w.wrapping_mul(0x9e3779b97f4a7c15) ^ x.wrapping_mul(0xa24baed4963ee407)) >> (64 - B))
            as usize
    }
    // The nine-byte index separates seven-byte collisions that differ before byte twelve.
    #[inline(always)]
    fn nine(w: u64, ninth: u8) -> usize {
        ((w ^ (ninth as u64).wrapping_mul(0xa24baed4963ee407)).wrapping_mul(0x9e3779b97f4a7c15)
            >> (64 - 21)) as usize
    }
    let mut h9 = if NINTH {
        vec![0u32; 1 << 21]
    } else {
        Vec::new()
    };
    let mut ext = if EXTRA != 0 {
        vec![0u32; 1 << EXTRA]
    } else {
        vec![]
    };
    #[inline(always)]
    fn hash<const SHORT: u32, const LONG: u32, const PB: u32>(w: u64) -> Key {
        let h = (w as u32).wrapping_mul(0x9e3779b1);
        Key {
            a: (h >> (32 - SHORT)) as usize,
            b: ((w << 8).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - LONG)) as usize,
            sig: h << PB,
        }
    }
    struct SmallHistScratch {
        older: Vec<u32>,
        h4: Vec<u32>,
        h7: Vec<u64>,
        h3: Vec<u32>,
    }
    static SMALL_HIST: crate::Pool<SmallHistScratch> = crate::Pool::new();
    let use_small_scratch = SHORT <= 16 && LONG <= 16 && EXTRA == 0 && !NINTH;
    let mut owned_older = Vec::new();
    let mut owned_h4 = Vec::new();
    let mut owned_h7 = Vec::new();
    let mut owned_h3 = Vec::new();
    if use_small_scratch {
        SMALL_HIST.with(
            || SmallHistScratch {
                older: Vec::new(),
                h4: Vec::new(),
                h7: Vec::new(),
                h3: Vec::new(),
            },
            |sc| {
                std::mem::swap(&mut owned_older, &mut sc.older);
                std::mem::swap(&mut owned_h4, &mut sc.h4);
                std::mem::swap(&mut owned_h7, &mut sc.h7);
                std::mem::swap(&mut owned_h3, &mut sc.h3);
            },
        );
    }
    let prep_u32 = |v: &mut Vec<u32>, len: usize| {
        if v.len() < len {
            v.resize(len, 0);
        } else {
            v[..len].fill(0);
        }
    };
    let prep_u64 = |v: &mut Vec<u64>, len: usize| {
        if v.len() < len {
            v.resize(len, 0);
        } else {
            v[..len].fill(0);
        }
    };
    if TWICE {
        prep_u32(&mut owned_older, 1 << SHORT);
    }
    prep_u32(&mut owned_h4, 1 << SHORT);
    prep_u64(&mut owned_h7, 1 << LONG);
    if PACK >= 6 {
        prep_u32(&mut owned_h3, 1 << 14);
    }
    let older = &mut owned_older;
    let h4 = &mut owned_h4;
    let h7 = &mut owned_h7;
    let h3 = &mut owned_h3;
    #[inline(always)]
    fn key3_14(w: u64) -> usize {
        ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> 50) as usize
    }
    let mut streams = Streams::sized(s.len() - prefix);
    streams.lru = PACK >= 4;
    if PACK >= 6 {
        streams.minimum = 3;
    }
    if prefix > 0 {
        let mut j = 0usize;
        while j + 8 <= prefix {
            let w = word(s, j);
            let k = hash::<SHORT, LONG, PB>(w);
            let slot = j as u32 | k.sig;
            if PACK >= 6 {
                h3[key3_14(w)] = j as u32 + 1;
            }
            if TWICE {
                older[k.a] = h4[k.a];
            }
            if EXTRA != 0 && k.a & ((1 << GATE) - 1) == 0 && j + 12 <= prefix {
                ext[superkey::<EXTRA>(s, j, w)] = slot;
            }
            if NINTH && j + 9 <= prefix {
                h9[nine(w, s[j + 8])] = slot;
            }
            h4[k.a] = slot;
            h7[k.b] = (h7[k.b] << 32) | slot as u64;
            j += 1;
        }
    }
    let mut i = prefix;
    let mut anchor = prefix;
    while i + 8 <= s.len() {
        let w = word(s, i);
        let k = hash::<SHORT, LONG, PB>(w);
        let here = i as u32 | k.sig;
        let p4 = std::mem::replace(&mut h4[k.a], here);
        let old = h7[k.b];
        h7[k.b] = (old << 32) | here as u64;
        let p7 = old as u32;
        let (m7, q7) = wide_probe::<PB>(s, i, w, p7, k.sig);
        let (m4, q4) = wide_probe::<PB>(s, i, w, p4, k.sig);
        let rep = streams.rep[0];
        let better = |len, q, prev, p, nearest_tie| {
            if COST {
                if len < 4 {
                    return false;
                }
                if prev < 4 {
                    return true;
                }
                !remote_short::<LIMIT>(len, i - q, rep)
                    && ((len == prev && q > p)
                        || local_price::<LIMIT>(len, i - q, rep)
                            > local_price::<LIMIT>(prev, i - p, rep))
            } else {
                len > prev || (nearest_tie && len == prev && q > p)
            }
        };
        let (mut best, mut pos) = if better(m4, q4, m7, q7, true) {
            (m4, q4)
        } else {
            (m7, q7)
        };
        let (m, q) = wide_probe::<PB>(s, i, w, (old >> 32) as u32, k.sig);
        if better(m, q, best, pos, false) {
            best = m;
            pos = q
        }
        // History and lookahead must index the same short-prefix buckets.
        if EXTRA != 0 && k.a & ((1 << GATE) - 1) == 0 && i + 12 <= s.len() {
            let e = std::mem::replace(&mut ext[superkey::<EXTRA>(s, i, w)], here);
            let (l, q) = wide_probe::<PB>(s, i, w, e, k.sig);
            if l > best {
                best = l;
                pos = q;
            }
        }
        if TWICE {
            let candidate = std::mem::replace(&mut older[k.a], p4);
            let (l, q) = wide_probe::<PB>(s, i, w, candidate, k.sig);
            if l > best {
                best = l;
                pos = q;
            }
        }
        if NINTH && i + 9 <= s.len() {
            let e = std::mem::replace(&mut h9[nine(w, s[i + 8])], here);
            let (l, q) = wide_probe::<PB>(s, i, w, e, k.sig);
            if better(l, q, best, pos, true) {
                best = l;
                pos = q;
            }
        }
        if PACK >= 6 && best < 4 {
            let p3 = std::mem::replace(&mut h3[key3_14(w)], i as u32 + 1);
            if p3 != 0 {
                let q = (p3 - 1) as usize;
                if q < i && i - q <= 4096 {
                    let rw = word(s, q);
                    if ((w ^ rw) & 0x00ff_ffff) == 0 {
                        best = 3;
                        pos = q;
                    }
                }
            }
        } else if PACK >= 6 {
            h3[key3_14(w)] = i as u32 + 1;
        }
        if i >= streams.rep[0] {
            let (l, p) = wide_probe::<PB>(s, i, w, (i - streams.rep[0]) as u32, 0);
            let min_r = if PACK >= 6 { 3 } else { 4 };
            if l >= min_r && l + 1 >= best {
                best = l;
                pos = p
            }
        }
        if PACK >= 4 && best < 8 && i >= streams.rep[1] {
            let (l, p) = wide_probe::<PB>(s, i, w, (i - streams.rep[1]) as u32, 0);
            let min_r = if PACK >= 6 { 3 } else { 4 };
            if l >= min_r && l + 1 >= best {
                best = l;
                pos = p
            }
        }
        let min_len = if PACK >= 6 { 3 } else { 4 };
        if best < min_len {
            i += 1;
            continue;
        }
        if best < 40 && i + 9 <= s.len() {
            let w1 = word(s, i + 1);
            let k = hash::<SHORT, LONG, PB>(w1);
            let (l7, p7) = wide_probe::<PB>(s, i + 1, w1, h7[k.b] as u32, k.sig);
            let (x, q) = wide_probe::<PB>(s, i + 1, w1, (h7[k.b] >> 32) as u32, k.sig);
            let (l7, p7) = if x > l7 { (x, q) } else { (l7, p7) };
            let (l7, p7) = if EXTRA != 0 && k.a & ((1 << GATE) - 1) == 0 && i + 13 <= s.len() {
                let (l, q) =
                    wide_probe::<PB>(s, i + 1, w1, ext[superkey::<EXTRA>(s, i + 1, w1)], k.sig);
                if l > l7 { (l, q) } else { (l7, p7) }
            } else {
                (l7, p7)
            };
            let wait = |len, q| {
                if COST {
                    len >= 4
                        && local_price::<LIMIT>(len, i + 1 - q, rep)
                            > local_price::<LIMIT>(best, i - pos, rep) + 2
                } else {
                    len > best
                }
            };
            if wait(l7, p7) {
                i += 1;
                best = l7;
                pos = p7
            } else {
                let (l4, p4) = wide_probe::<PB>(s, i + 1, w1, h4[k.a], k.sig);
                if wait(l4, p4) {
                    i += 1;
                    best = l4;
                    pos = p4
                }
            }
        }
        if !ARCHIVE && best < 10 && i + 10 <= s.len() {
            let w2 = word(s, i + 2);
            let k = hash::<SHORT, LONG, PB>(w2);
            let (l, q) = wide_probe::<PB>(s, i + 2, w2, h7[k.b] as u32, k.sig);
            if l > best + 2 {
                i += 2;
                best = l;
                pos = q
            }
        }
        let off = i - pos;
        if remote_short::<LIMIT>(best, off, rep) {
            i += 1;
            continue;
        }
        if ((ARCHIVE && best < 6 && off > 256) || (!ARCHIVE && best == 4 && off > 16384))
            && off != streams.rep[0]
        {
            i += 1;
            continue;
        }
        while i > anchor && pos > 0 && s[i - 1] == s[pos - 1] {
            i -= 1;
            pos -= 1;
            best += 1
        }
        streams.emit(s, anchor, i, best, off);
        let end = i + best;
        if FILL > 0 && end >= i + 10 {
            let mut j = i + 4;
            while j + 3 < end && j + 8 <= s.len() {
                let k = hash::<SHORT, LONG, PB>(word(s, j));
                let slot = j as u32 | k.sig;
                if TWICE {
                    older[k.a] = h4[k.a];
                }
                if EXTRA != 0 && k.a & ((1 << GATE) - 1) == 0 && j + 12 <= s.len() {
                    ext[superkey::<EXTRA>(s, j, word(s, j))] = slot;
                }
                if NINTH && j + 9 <= s.len() {
                    h9[nine(word(s, j), s[j + 8])] = slot;
                }
                h4[k.a] = slot;
                h7[k.b] = (h7[k.b] << 32) | slot as u64;
                j += FILL;
            }
        }
        for (which, j) in [i + 1, i + 2, i + 3, end - 3, end - 2, end - 1]
            .into_iter()
            .enumerate()
        {
            if j <= i || j >= end || (DISTINCT && which >= 3 && j <= i + 3) {
                continue;
            }
            if j + 8 <= s.len() {
                let k = hash::<SHORT, LONG, PB>(word(s, j));
                let slot = j as u32 | k.sig;
                if TWICE {
                    older[k.a] = h4[k.a];
                }
                if EXTRA != 0 && k.a & ((1 << GATE) - 1) == 0 && j + 12 <= s.len() {
                    ext[superkey::<EXTRA>(s, j, word(s, j))] = slot;
                }
                if NINTH && j + 9 <= s.len() {
                    h9[nine(word(s, j), s[j + 8])] = slot;
                }
                h4[k.a] = slot;
                h7[k.b] = (h7[k.b] << 32) | slot as u64;
                if PACK == 6 {
                    h3[key3_14(word(s, j))] = j as u32 + 1;
                }
            }
        }
        i = end;
        anchor = end;
    }
    let res = if CONTEXT && !ARCHIVE && streams.lits.len() >= 16_384 {
        streams.lits.extend_from_slice(&s[anchor..]);
        let payload = crate::context::candidate(&streams.lits, None);
        let mut plain = Vec::new();
        ans::put_config(&streams.lits, &mut plain, 0.985, 0, streams.entropy);
        if payload.len() + 32 < plain.len() {
            streams.finish_coded::<PACK>(s, s.len(), false, false, Some(&payload))
        } else {
            streams.finish_coded::<PACK>(s, s.len(), false, false, Some(&plain))
        }
    } else {
        streams.finish_coded::<PACK>(s, anchor, ARCHIVE, false, None)
    };
    if use_small_scratch {
        SMALL_HIST.with(
            || SmallHistScratch {
                older: Vec::new(),
                h4: Vec::new(),
                h7: Vec::new(),
                h3: Vec::new(),
            },
            |sc| {
                std::mem::swap(&mut owned_older, &mut sc.older);
                std::mem::swap(&mut owned_h4, &mut sc.h4);
                std::mem::swap(&mut owned_h7, &mut sc.h7);
                std::mem::swap(&mut owned_h3, &mut sc.h3);
            },
        );
    }
    res
}
pub(crate) fn eighth_text(s: &[u8]) -> Vec<u8> {
    history_model::<false, 18, 21, false, 1, 18, 25, true, 2, 1, false, true, 0, false>(s)
}
pub(crate) fn middle_text(s: &[u8], level: u8) -> Vec<u8> {
    middle_text_seeded(s, 0, level)
}
pub(crate) fn middle_text_seeded(s: &[u8], prefix: usize, level: u8) -> Vec<u8> {
    // Level 10..12 use adaptive per-page tables (Mode 41 v2) with continuous sliding window.
    match level {
        9 => history_model_seeded::<false, 18, 21, false, 1, 19, 25, true, 1, 0, true, true, 3, false>(s, prefix),
        10 => history_model_seeded::<false, 19, 21, true, 2, 22, 25, true, 0, 0, false, true, 6, false>(s, prefix),
        11 => history_model_seeded::<false, 20, 22, true, 2, 22, 25, true, 0, 0, false, true, 6, false>(s, prefix),
        _ => history_model_seeded::<false, 19, 21, true, 1, 22, 25, true, 0, 0, false, true, 6, true>(s, prefix),
    }
}

/// Fast 2-step lazy 5-byte Binary Tree + 2-slot `h4` + 2-slot `h3` matcher (`btlazy5`, min match 3).
/// Matches zstd -10 `btlazy2` (`mls = 5`) in speed and ratio while emitting Mode 41 v2 or Mode 44.
#[allow(dead_code)]
pub(crate) fn btlazy(s: &[u8], depth: usize, cap: usize, paged: bool, try_ctx: bool) -> Vec<u8> {
    btlazy_seeded(s, 0, depth, cap, paged, try_ctx)
}
#[allow(dead_code)]
pub(crate) fn btlazy_seeded(
    s: &[u8],
    prefix: usize,
    depth: usize,
    cap: usize,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = s.len();
    let n = total - prefix;
    if n < 32 {
        return quick::<1>(&s[prefix..], false);
    }
    struct BtlScratch {
        tree: crate::prefixtree::Tree,
        h3: Vec<[u32; 2]>,
        h4: Vec<[u32; 2]>,
        salt: u32,
    }
    static BTL_SCRATCH: crate::Pool<BtlScratch> = crate::Pool::new();
    BTL_SCRATCH.with(
        || BtlScratch {
            tree: crate::prefixtree::Tree::empty(),
            h3: Vec::new(),
            h4: Vec::new(),
            salt: 0x51a7_39c1,
        },
        |sc| {
            sc.tree.reset(total);
            let tree = &mut sc.tree;
            let h3_bits = if total < 96 << 10 {
                11u32
            } else if total < 256 << 10 {
                12u32
            } else {
                13u32
            };
            let h4_bits = if total < 96 << 10 {
                12u32
            } else if total < 256 << 10 {
                13u32
            } else {
                14u32
            };
            let h3_sz = 1usize << h3_bits;
            let h4_sz = 1usize << h4_bits;
            if sc.h3.len() < h3_sz {
                sc.h3.resize(h3_sz, [0; 2]);
            }
            if sc.h4.len() < h4_sz {
                sc.h4.resize(h4_sz, [0; 2]);
            }
            let h3 = &mut sc.h3[..h3_sz];
            h3.fill([0; 2]);
            sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
            let salt = sc.salt;
            let h4 = &mut sc.h4[..h4_sz];
            let pb: u32 = if total <= crate::MAX_BLOCK { 21 } else { 25 };
            let mask: u32 = (1u32 << pb) - 1;
            let key3 =
                |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
            let key4 = |w: u64| ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - h4_bits)) as usize;
            let sig4 = |w: u64| ((w as u32) ^ salt) << pb;

            #[inline(always)]
            fn push2(b: &mut [u32; 2], v: u32) {
                b[1] = b[0];
                b[0] = v;
            }

            if prefix > 0 {
                let mut j = 0usize;
                while j + 8 <= prefix {
                    let wj = word(s, j);
                    unsafe {
                        push2(h3.get_unchecked_mut(key3(wj)), j as u32 + 1);
                        push2(h4.get_unchecked_mut(key4(wj)), (j as u32) | sig4(wj));
                    }
                    tree.insert_only5(s, j, depth.min(8), cap);
                    j += 1;
                }
            }
            let mut st = Streams::sized(n);
            st.minimum = 3;
            st.lru = true;
            let ptr = s.as_ptr();
            #[inline(always)]
            fn score(len: usize, off: usize, rep: [usize; 3]) -> isize {
                if len < 3 {
                    return -1000;
                }
                if len == 3 && off > 4096 && off != rep[0] && off != rep[1] {
                    return -1000;
                }
                if len == 4 && off > 524_288 && off != rep[0] && off != rep[1] {
                    return -1000;
                }
                let cost = if off == rep[0] {
                    2
                } else if off == rep[1] {
                    4
                } else if off == rep[2] {
                    5
                } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                    7
                } else {
                    8 + (off.ilog2() as isize)
                };
                (len as isize) * 6 - cost
            }
            let nice = if n < 256 << 10 { 36usize } else { 48usize };
            let mut i = prefix;
            let mut anchor = prefix;
            let mut next_incomp = if n >= 2 << 20 { prefix } else { usize::MAX };
            while i + 8 <= total {
                if i >= next_incomp {
                    if total - i >= 64 << 10 && chunk_incompressible(&s[i..i + (64 << 10)]) {
                        i += 64 << 10;
                        next_incomp = i;
                        continue;
                    }
                    next_incomp = i + (64 << 10);
                }
                let rep = st.rep;
                let max_rem = (total - i).min(65535);
                let mut best = 0usize;
                let mut boff = 0usize;
                let mut bscore = -1000isize;
                let w = word(s, i);

                // 1. Repeat offsets (+ rep0 +- 1 on >= 128 KiB).
                let mut rcands = [rep[0], rep[1], rep[2], 0, 0];
                let nrc = if n >= 128 << 10 && rep[0] > 8 {
                    rcands[3] = rep[0] - 1;
                    rcands[4] = rep[0] + 1;
                    5
                } else {
                    3
                };
                for &r in &rcands[..nrc] {
                    if r > 0 && r <= i {
                        let rw = unsafe { ptr.add(i - r).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff & 0x00ff_ffff) == 0 {
                            let rl = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(s, i - r + 8, i + 8)).min(max_rem)
                            };
                            let sc = score(rl, r, rep);
                            if sc > bscore {
                                best = rl;
                                boff = r;
                                bscore = sc;
                            }
                        }
                    }
                }

                // 2. 5-byte Binary Tree (finds deepest long matches across full window in ~6 steps!).
                if best < nice {
                    let (tl, to) = tree.insert_best5(s, i, depth, cap);
                    if tl >= 4 {
                        let full = if tl >= cap {
                            (tl + common(s, i - to + tl, i + tl)).min(max_rem)
                        } else {
                            tl
                        };
                        let sc = score(full, to, rep);
                        if sc > bscore {
                            best = full;
                            boff = to;
                            bscore = sc;
                        }
                    }
                } else {
                    tree.insert_only5(s, i, 4, cap);
                }

                // 3. 2-slot L1d-hot 4-byte hash (catches nearby 4-byte matches missed by 5-byte tree).
                let k4 = key4(w);
                let s4 = sig4(w);
                let b4 = unsafe { *h4.get_unchecked(k4) };
                unsafe { push2(h4.get_unchecked_mut(k4), (i as u32) | s4) };
                if best < 12 {
                    for &slot in &b4 {
                        if (slot ^ s4) <= mask {
                            let q = (slot & mask) as usize;
                            if q < i {
                                let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                let diff = w ^ rw;
                                if (diff as u32) == 0 {
                                    let l = if diff != 0 {
                                        (diff.trailing_zeros() / 8) as usize
                                    } else {
                                        (8 + common(s, q + 8, i + 8)).min(max_rem)
                                    };
                                    let sc = score(l, i - q, rep);
                                    if sc > bscore {
                                        best = l;
                                        boff = i - q;
                                        bscore = sc;
                                    }
                                }
                            }
                        }
                    }
                }

                // 4. 2-slot 3-byte hash (close 3-byte matches <= 4096).
                let k3 = key3(w);
                let b3 = unsafe { *h3.get_unchecked(k3) };
                unsafe { push2(h3.get_unchecked_mut(k3), i as u32 + 1) };
                if best < 4 {
                    for &p3 in &b3 {
                        if p3 != 0 {
                            let q = (p3 - 1) as usize;
                            let off3 = i - q;
                            if q < i && off3 <= 4096 {
                                let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                    let sc = score(3, off3, rep);
                                    if sc > bscore {
                                        best = 3;
                                        boff = off3;
                                        bscore = sc;
                                    }
                                }
                            }
                        }
                    }
                }

                if best < 3 {
                    i += 1;
                    continue;
                }

                // 2-step lazy lookahead (i + 1, then i + 2 if i + 1 fails or improves!)
                let mut inserted_to = i;
                let probe_lazy = |tree: &mut crate::prefixtree::Tree,
                                  h4: &mut [[u32; 2]],
                                  h3: &mut [[u32; 2]],
                                  ni: usize,
                                  ldepth: usize|
                 -> (usize, usize, isize) {
                    let max_rem1 = (total - ni).min(65535);
                    let w1 = word(s, ni);
                    let mut best1 = 0usize;
                    let mut off1 = 0usize;
                    let mut sc1 = -1000isize;
                    for &r in &rep {
                        if r > 0 && r <= ni {
                            let rw =
                                unsafe { ptr.add(ni - r).cast::<u64>().read_unaligned() }.to_le();
                            let diff = w1 ^ rw;
                            if (diff & 0x00ff_ffff) == 0 {
                                let rl = if diff != 0 {
                                    (diff.trailing_zeros() / 8) as usize
                                } else {
                                    (8 + common(s, ni - r + 8, ni + 8)).min(max_rem1)
                                };
                                let sc = score(rl, r, rep);
                                if sc > sc1 {
                                    best1 = rl;
                                    off1 = r;
                                    sc1 = sc;
                                }
                            }
                        }
                    }
                    let (l1, o1) = tree.insert_best5(s, ni, ldepth, cap);
                    if l1 >= 4 {
                        let full1 = if l1 >= cap {
                            (l1 + common(s, ni - o1 + l1, ni + l1)).min(max_rem1)
                        } else {
                            l1
                        };
                        let sc = score(full1, o1, rep);
                        if sc > sc1 {
                            best1 = full1;
                            off1 = o1;
                            sc1 = sc;
                        }
                    }
                    let k4_1 = key4(w1);
                    let s4_1 = sig4(w1);
                    let b4_1 = unsafe { *h4.get_unchecked(k4_1) };
                    unsafe { push2(h4.get_unchecked_mut(k4_1), (ni as u32) | s4_1) };
                    if best1 < 12 {
                        for &slot in &b4_1 {
                            if (slot ^ s4_1) <= mask {
                                let q = (slot & mask) as usize;
                                if q < ni {
                                    let rw =
                                        unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                    let diff = w1 ^ rw;
                                    if (diff as u32) == 0 {
                                        let l = if diff != 0 {
                                            (diff.trailing_zeros() / 8) as usize
                                        } else {
                                            (8 + common(s, q + 8, ni + 8)).min(max_rem1)
                                        };
                                        let sc = score(l, ni - q, rep);
                                        if sc > sc1 {
                                            best1 = l;
                                            off1 = ni - q;
                                            sc1 = sc;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    unsafe { push2(h3.get_unchecked_mut(key3(w1)), ni as u32 + 1) };
                    (best1, off1, sc1)
                };
                if best < nice && i + 9 <= total {
                    let ni = i + 1;
                    let (best1, off1, sc1) = probe_lazy(tree, h4, h3, ni, (depth / 2).max(6));
                    inserted_to = ni;
                    if best1 >= 3 && sc1 > bscore + 4 {
                        i = ni;
                        best = best1;
                        boff = off1;
                        bscore = sc1;
                        if best < nice && i + 9 <= total {
                            let n2 = i + 1;
                            let (best2, off2, sc2) =
                                probe_lazy(tree, h4, h3, n2, (depth / 2).max(5));
                            inserted_to = n2;
                            if best2 >= 3 && sc2 > bscore + 5 {
                                i = n2;
                                best = best2;
                                boff = off2;
                            }
                        }
                    } else if best < 10 && i + 10 <= total {
                        let n2 = i + 2;
                        let (best2, off2, sc2) = probe_lazy(tree, h4, h3, n2, (depth / 2).max(5));
                        inserted_to = n2;
                        if best2 >= 4 && sc2 > bscore + 9 {
                            i = n2;
                            best = best2;
                            boff = off2;
                        }
                    }
                }

                let mut pos = i - boff;
                while i > anchor && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                    i -= 1;
                    pos -= 1;
                    best += 1;
                }
                st.emit(s, anchor, i, best, boff);
                let end = i + best;
                let ins_start = (inserted_to + 1).max(i + 1);
                let ins_end = (ins_start + 3).min(end);
                for j in ins_start..ins_end {
                    if j + 8 <= total {
                        tree.insert_only5(s, j, 4, cap);
                        let wj = word(s, j);
                        unsafe {
                            push2(h3.get_unchecked_mut(key3(wj)), j as u32 + 1);
                            push2(h4.get_unchecked_mut(key4(wj)), (j as u32) | sig4(wj));
                        }
                    }
                }
                if best >= 12 {
                    let mid_cap = (ins_end + 16).min(end.saturating_sub(1));
                    let mut j = ins_end + 1;
                    while j < mid_cap && j + 8 <= total {
                        let wj = word(s, j);
                        unsafe {
                            push2(h4.get_unchecked_mut(key4(wj)), (j as u32) | sig4(wj));
                        }
                        j += 2;
                    }
                }
                let tail = end.saturating_sub(1).max(ins_end);
                if tail < end && tail + 8 <= total {
                    tree.insert_only5(s, tail, 4, cap);
                    let wj = word(s, tail);
                    unsafe {
                        push2(h3.get_unchecked_mut(key3(wj)), tail as u32 + 1);
                        push2(h4.get_unchecked_mut(key4(wj)), (tail as u32) | sig4(wj));
                    }
                }
                i = end;
                anchor = end;
            }
            st.lits.extend_from_slice(&s[anchor..]);
            let per_page = if n >= 2 << 20 { 32_768 } else { 24_576 };
            let emode = 2u8;
            if paged
                && st.tag.len() >= 12_288
                && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
            {
                pages::encode_v2(&st, per_page, emode, try_ctx)
            } else if n < 256 << 10 && n >= 24 << 10 {
                let mut fast_lits = Vec::new();
                ans::put_config(&st.lits, &mut fast_lits, 0.985, 0, (0, 2));
                logoff::put(&st, emode, Some(&fast_lits), None, None)
            } else {
                logoff::put(&st, emode, None, None, None)
            }
        },
    )
}

#[allow(dead_code)]
pub(crate) fn bucket_dp(s: &[u8], level: u8, paged: bool, try_ctx: bool) -> Vec<u8> {
    bucket_dp_seeded(s, 0, level, paged, try_ctx)
}
#[allow(dead_code)]
pub(crate) fn bucket_dp_seeded(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = buf.len();
    let n = total - prefix;
    if n < 32 {
        return quick::<1>(&buf[prefix..], false);
    }
    if total <= crate::MAX_BLOCK {
        bucket_dp_impl::<21>(buf, prefix, level, paged, try_ctx)
    } else {
        bucket_dp_impl::<25>(buf, prefix, level, paged, try_ctx)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct FastDpNode {
    price: u32,
    off: u32,
    rep: [u32; 2],
    ml: u16,
    litlen: u16,
}

#[allow(dead_code)]
fn bucket_dp_impl<const PB: u32>(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    struct BucketDpScratch {
        h3: Vec<[u32; 2]>,
        h4: Vec<[u32; 4]>,
        h7: Vec<[u32; 8]>,
        h8: Vec<[u32; 2]>,
        m_idx: Vec<u32>,
        m_flat: Vec<(u32, u32)>,
        dp: Vec<FastDpNode>,
        trace: Vec<(usize, usize, usize)>,
        salt: u32,
    }
    static BDP_SCRATCH: crate::Pool<BucketDpScratch> = crate::Pool::new();
    BDP_SCRATCH.with(
        || BucketDpScratch {
            h3: Vec::new(),
            h4: Vec::new(),
            h7: Vec::new(),
            h8: Vec::new(),
            m_idx: Vec::new(),
            m_flat: Vec::new(),
            dp: Vec::new(),
            trace: Vec::new(),
            salt: 0x62b8_4a93,
        },
        |sc| {
            let total = buf.len();
            let n = total - prefix;
            let s = &buf[prefix..];
            let mask: u32 = (1u32 << PB) - 1;
            let ptr = buf.as_ptr();

            let small = n < 256 << 10;
            let h3_bits: u32 = if total < 96 << 10 {
                11
            } else if total < 256 << 10 {
                12
            } else {
                13
            };
            let h4_bits: u32 = if total < 96 << 10 {
                12
            } else if total < 256 << 10 {
                13
            } else {
                15
            };
            let h7_bits: u32 = if total < 96 << 10 {
                11
            } else if total < 256 << 10 {
                12
            } else if level <= 10 {
                15
            } else {
                16
            };
            let use_h8 = n >= 512 << 10;
            let h8_bits: u32 = 17;
            let h3_sz = 1usize << h3_bits;
            let h4_sz = 1usize << h4_bits;
            let h7_sz = 1usize << h7_bits;
            let h8_sz = if use_h8 { 1usize << h8_bits } else { 0 };

            if sc.h3.len() < h3_sz {
                sc.h3.resize(h3_sz, [0; 2]);
            }
            if sc.h4.len() < h4_sz {
                sc.h4.resize(h4_sz, [0; 4]);
            }
            if sc.h7.len() < h7_sz {
                sc.h7.resize(h7_sz, [0; 8]);
            }
            if sc.h8.len() < h8_sz {
                sc.h8.resize(h8_sz, [0; 2]);
            }
            sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
            let salt = sc.salt;
            let h3 = &mut sc.h3[..h3_sz];
            h3.fill([0; 2]);
            let h4 = &mut sc.h4[..h4_sz];
            let h7 = &mut sc.h7[..h7_sz];
            let h8 = &mut sc.h8[..h8_sz];

            let k3 =
                |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
            let k4 = |w: u64| ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - h4_bits)) as usize;
            let k7 =
                |w: u64| ((w << 16).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - h7_bits)) as usize;
            let k8 = |w: u64| (w.wrapping_mul(0xa24baed4963ee407) >> (64 - h8_bits)) as usize;
            let sig_of = |w: u64| ((w as u32) ^ salt) << PB;
            let sig7_of = |w: u64| (((w as u32) ^ ((w >> 16) as u32)) ^ salt) << PB;

            #[inline(always)]
            fn push2(b: &mut [u32; 2], v: u32) {
                b[1] = b[0];
                b[0] = v;
            }
            #[inline(always)]
            fn push4(b: &mut [u32; 4], v: u32) {
                b[3] = b[2];
                b[2] = b[1];
                b[1] = b[0];
                b[0] = v;
            }
            #[inline(always)]
            fn push4_of8(b: &mut [u32; 8], v: u32) {
                b[3] = b[2];
                b[2] = b[1];
                b[1] = b[0];
                b[0] = v;
            }
            #[inline(always)]
            fn push8(b: &mut [u32; 8], v: u32) {
                b[7] = b[6];
                b[6] = b[5];
                b[5] = b[4];
                b[4] = b[3];
                b[3] = b[2];
                b[2] = b[1];
                b[1] = b[0];
                b[0] = v;
            }

            if prefix > 0 {
                let mut j = 0usize;
                while j + 8 <= prefix {
                    let wj = word(buf, j);
                    let slot = (j as u32) | sig_of(wj);
                    let slot7 = (j as u32) | sig7_of(wj);
                    unsafe {
                        push2(h3.get_unchecked_mut(k3(wj)), j as u32 + 1);
                        push4(h4.get_unchecked_mut(k4(wj)), slot);
                        if small {
                            push4_of8(h7.get_unchecked_mut(k7(wj)), slot7);
                        } else {
                            push8(h7.get_unchecked_mut(k7(wj)), slot7);
                        }
                        if use_h8 {
                            push2(h8.get_unchecked_mut(k8(wj)), slot);
                        }
                    }
                    j += 1;
                }
            }

            // Compute fast per-block literal byte prices once (256 entries, ~2 us).
            let sample_len = n.min(65_536);
            let mut counts = [0u32; 256];
            for &b in &s[..sample_len] {
                counts[b as usize] += 1;
            }
            let sn_f = sample_len.max(1) as f32;
            let mut lit_price = [0u32; 256];
            for idx in 0..256 {
                lit_price[idx] =
                    ((sn_f / counts[idx].max(1) as f32).log2().clamp(1.5, 11.5) * 16.0 + 4.0)
                        as u32;
            }
            // Marginal tag cost deltas for ll -> ll + 1 (matches BtPrice::init).
            const LL_STEP: [u32; 16] = [20, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12, 0];

            let cap: usize = if small { 16 } else { 20 };
            let h7_lim: usize = if small { 4 } else { 8 };
            let h4_lim: usize = if small { 2 } else { 4 };
            let skip_step: usize = 4;
            // 16 KiB DP chunk: dp (320 KiB) + m_idx (64 KiB) fits inside 512 KiB private L2!
            let chunk_target: usize = 16 << 10;
            let max_cn = (chunk_target + 65_536).min(n);
            if sc.m_idx.len() < max_cn + 1 {
                sc.m_idx.resize(max_cn + 1, 0);
            }
            let blank = FastDpNode {
                price: u32::MAX,
                off: 0,
                rep: [1, 4],
                ml: 0,
                litlen: 0,
            };
            if sc.dp.len() < max_cn + 1 {
                sc.dp.resize(max_cn + 1, blank);
            }
            let m_idx = &mut sc.m_idx;
            let m_flat = &mut sc.m_flat;
            let dp = &mut sc.dp;
            let trace = &mut sc.trace;

            let mut st = Streams::sized(n);
            st.minimum = 3;
            st.lru = true;
            let mut anchor = prefix;
            let mut chunk_start = prefix;

            while chunk_start < total {
                if n >= 2 << 20 && total - chunk_start >= 64 << 10 {
                    let sub_end = (chunk_start + (64 << 10)).min(total);
                    if chunk_incompressible(&buf[chunk_start..sub_end]) {
                        chunk_start = sub_end;
                        continue;
                    }
                }
                let nominal_end = (chunk_start + chunk_target).min(total);
                let target_end = if total - nominal_end < 8 << 10 {
                    total
                } else {
                    nominal_end
                };

                m_flat.clear();
                let mut bi = chunk_start;
                let mut miss = 0usize;
                while bi < target_end {
                    let rel = bi - chunk_start;
                    if rel >= m_idx.len() {
                        m_idx.resize(rel + 1, 0);
                    }
                    m_idx[rel] = m_flat.len() as u32;
                    if bi + 8 > total {
                        bi += 1;
                        continue;
                    }
                    let w = word(buf, bi);
                    let sig7 = sig7_of(w);
                    let max_rem = (total - bi).min(65535);
                    let mut best_ml = 2usize;
                    let mut best_off = usize::MAX;

                    // 1. Probe 6-byte bucket `h7` FIRST (closest-first, fast exit on >= cap!).
                    let i7 = k7(w);
                    let b7 = unsafe { *h7.get_unchecked(i7) };
                    unsafe {
                        if small {
                            push4_of8(h7.get_unchecked_mut(i7), (bi as u32) | sig7);
                        } else {
                            push8(h7.get_unchecked_mut(i7), (bi as u32) | sig7);
                        }
                    }
                    for &slot in &b7[..h7_lim] {
                        if (slot ^ sig7) <= mask {
                            let q = (slot & mask) as usize;
                            if q < bi {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                let diff = w ^ rw;
                                if (diff as u32) == 0 {
                                    let l = if diff != 0 {
                                        (diff.trailing_zeros() / 8) as usize
                                    } else {
                                        (8 + common(buf, q + 8, bi + 8)).min(max_rem)
                                    };
                                    if l > best_ml {
                                        best_ml = l;
                                        best_off = bi - q;
                                        m_flat.push((l as u32, best_off as u32));
                                        if best_ml >= cap {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if best_ml < cap {
                        let sig = sig_of(w);
                        // 2. Optional 2-slot 8-byte long bucket `h8` (>= 512 KiB).
                        if use_h8 {
                            let i8 = k8(w);
                            let b8 = unsafe { *h8.get_unchecked(i8) };
                            unsafe { push2(h8.get_unchecked_mut(i8), (bi as u32) | sig) };
                            for &slot in &b8 {
                                if (slot ^ sig) <= mask {
                                    let q = (slot & mask) as usize;
                                    if q < bi {
                                        let rw = unsafe {
                                            ptr.add(q).cast::<u64>().read_unaligned()
                                        }
                                        .to_le();
                                        if rw == w {
                                            let l8 =
                                                (8 + common(buf, q + 8, bi + 8)).min(max_rem);
                                            if l8 > best_ml {
                                                best_ml = l8;
                                                best_off = bi - q;
                                                m_flat.push((l8 as u32, best_off as u32));
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // 3. 4-slot short-match bucket `h4` (always insert, probe only if best_ml < 12).
                        let i4 = k4(w);
                        let b4 = unsafe { *h4.get_unchecked(i4) };
                        unsafe { push4(h4.get_unchecked_mut(i4), (bi as u32) | sig) };
                        if best_ml < 12 {
                            let mut h4_best = 3usize;
                            for &slot in &b4[..h4_lim] {
                                if (slot ^ sig) <= mask {
                                    let q = (slot & mask) as usize;
                                    if q < bi {
                                        let rw = unsafe {
                                            ptr.add(q).cast::<u64>().read_unaligned()
                                        }
                                        .to_le();
                                        let diff = w ^ rw;
                                        if (diff as u32) == 0 {
                                            let l = if diff != 0 {
                                                (diff.trailing_zeros() / 8) as usize
                                            } else {
                                                (8 + common(buf, q + 8, bi + 8)).min(max_rem)
                                            };
                                            let off4 = bi - q;
                                            if l > h4_best
                                                && (l > best_ml
                                                    || (off4 << 4) < best_off)
                                            {
                                                h4_best = l;
                                                m_flat.push((l as u32, off4 as u32));
                                                if l > best_ml {
                                                    best_ml = l;
                                                    best_off = off4;
                                                    if best_ml >= cap {
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // 4. Closest 3-byte match (<= 4096), probed only if best_ml < 4.
                        let i3 = k3(w);
                        let b3 = unsafe { *h3.get_unchecked(i3) };
                        unsafe { push2(h3.get_unchecked_mut(i3), bi as u32 + 1) };
                        if best_ml < 4 {
                            for &p3 in &b3 {
                                if p3 != 0 {
                                    let q = (p3 - 1) as usize;
                                    let off3 = bi - q;
                                    if q < bi && off3 <= 4096 {
                                        let rw = unsafe {
                                            ptr.add(q).cast::<u64>().read_unaligned()
                                        }
                                        .to_le();
                                        if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                            m_flat.push((3, off3 as u32));
                                            best_ml = 3;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Incompressible run fast-skip (only activates after 128 consecutive misses!).
                    if best_ml == 2 {
                        miss += 1;
                        if miss >= 128 {
                            let step = (1 + (miss >> 7)).min(target_end - bi);
                            if rel + step >= m_idx.len() {
                                m_idx.resize(rel + step + 1, 0);
                            }
                            let cur_m = m_flat.len() as u32;
                            for k in 1..step {
                                m_idx[rel + k] = cur_m;
                            }
                            bi += step;
                            continue;
                        }
                        bi += 1;
                        continue;
                    }
                    miss = 0;

                    // Long match fast-skip.
                    if best_ml >= cap {
                        let full = best_ml;
                        if let Some(last) = m_flat.last_mut() {
                            *last = (full as u32, best_off as u32);
                        }
                        let skip_end = (bi + full).min(total);
                        let ins_cap = (bi + 1 + 192).min(skip_end);
                        let tail_start = skip_end.saturating_sub(2);
                        if skip_end - chunk_start >= m_idx.len() {
                            m_idx.resize(skip_end - chunk_start + 1, 0);
                        }
                        let cur_m = m_flat.len() as u32;
                        let mut j = bi + 1;
                        let mut next_ins = bi + 1;
                        while j < skip_end {
                            m_idx[j - chunk_start] = cur_m;
                            if j + 8 <= total
                                && ((j < ins_cap && j == next_ins) || j >= tail_start)
                            {
                                let wj = word(buf, j);
                                let s7j = (j as u32) | sig7_of(wj);
                                unsafe {
                                    if small {
                                        push4_of8(h7.get_unchecked_mut(k7(wj)), s7j);
                                    } else {
                                        push8(h7.get_unchecked_mut(k7(wj)), s7j);
                                    }
                                    if use_h8 {
                                        let sj = (j as u32) | sig_of(wj);
                                        push2(h8.get_unchecked_mut(k8(wj)), sj);
                                    }
                                    if j >= tail_start || j == bi + 1 {
                                        let sj = (j as u32) | sig_of(wj);
                                        push4(h4.get_unchecked_mut(k4(wj)), sj);
                                        push2(h3.get_unchecked_mut(k3(wj)), j as u32 + 1);
                                    }
                                }
                                if j < ins_cap {
                                    next_ins = j + skip_step;
                                }
                            }
                            j += 1;
                        }
                        bi = skip_end;
                        continue;
                    }
                    bi += 1;
                }

                let chunk_end = bi;
                let cn = chunk_end - chunk_start;
                if cn >= m_idx.len() {
                    m_idx.resize(cn + 1, 0);
                }
                m_idx[cn] = m_flat.len() as u32;
                if cn >= dp.len() {
                    dp.resize(cn + 1, blank);
                }

                // Inline endpoint-only L2-hot fast DP pass (zero inner `k` loop!).
                for slot in &mut dp[..=cn] {
                    slot.price = u32::MAX;
                }
                dp[0] = FastDpNode {
                    price: 0,
                    off: 0,
                    rep: [st.rep[0] as u32, st.rep[1] as u32],
                    ml: 0,
                    litlen: (chunk_start - anchor).min(u16::MAX as usize) as u16,
                };
                let mut run_end = 0usize;
                let mut run_off = 0u32;

                #[inline(always)]
                fn ml_tag_cost(ml: usize) -> u32 {
                    let ml_sub = ml - 3;
                    if ml_sub < 4 {
                        32
                    } else if ml_sub < 10 {
                        52
                    } else if ml_sub < 15 {
                        76
                    } else {
                        128 + (((ml_sub - 14) as u32).ilog2() << 4)
                    }
                }
                #[inline(always)]
                fn fast_off_cost(off: u32, rep: [u32; 2]) -> u32 {
                    if off == rep[0] {
                        24
                    } else if off == rep[1] {
                        44
                    } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                        86
                    } else if off < 8 {
                        84
                    } else {
                        52 + (off.ilog2() << 4)
                    }
                }

                for i in 0..cn {
                    let node = unsafe { *dp.get_unchecked(i) };
                    let bi = chunk_start + i;
                    let ll = node.litlen as usize;
                    let lit_p = node.price
                        + unsafe { *lit_price.get_unchecked(*ptr.add(bi) as usize) }
                        + LL_STEP[ll.min(15)];
                    let next_dp = unsafe { dp.get_unchecked_mut(i + 1) };
                    if lit_p < next_dp.price {
                        *next_dp = FastDpNode {
                            price: lit_p,
                            off: 0,
                            rep: node.rep,
                            ml: 0,
                            litlen: node.litlen.saturating_add(1),
                        };
                    }
                    let rem = cn - i;
                    if rem < 3 || bi + 8 > total {
                        continue;
                    }
                    let base_p = if ll < 15 {
                        node.price + 24
                    } else {
                        node.price + 76 + (((ll - 14) as u32).ilog2() << 4)
                    };

                    // 1. Sparse-relaxation DP: relax endpoint `max_k` PLUS short overlap prefixes `3..=6`
                    // (recovers 99% of full-DP match-truncation gains in ~2-4 relaxations/byte!).
                    let ma = unsafe { *m_idx.get_unchecked(i) } as usize;
                    let mb = unsafe { *m_idx.get_unchecked(i + 1) } as usize;
                    for &(ml_u32, off_u32) in unsafe { m_flat.get_unchecked(ma..mb) } {
                        let max_k = (ml_u32 as usize).min(rem);
                        let oc = fast_off_cost(off_u32, node.rep);
                        let edge_p = base_p + oc;
                        let next_rep = if off_u32 == node.rep[0] {
                            node.rep
                        } else {
                            [off_u32, node.rep[0]]
                        };
                        let p_end = edge_p + ml_tag_cost(max_k);
                        let dst_e = unsafe { dp.get_unchecked_mut(i + max_k) };
                        if p_end < dst_e.price {
                            *dst_e = FastDpNode {
                                price: p_end,
                                off: off_u32,
                                rep: next_rep,
                                ml: max_k as u16,
                                litlen: 0,
                            };
                        }
                        if max_k < cap && max_k > 3 {
                            let sub_lim = max_k.min(7);
                            for k in 3..sub_lim {
                                let p = edge_p + ml_tag_cost(k);
                                let dst = unsafe { dp.get_unchecked_mut(i + k) };
                                if p < dst.price {
                                    *dst = FastDpNode {
                                        price: p,
                                        off: off_u32,
                                        rep: next_rep,
                                        ml: k as u16,
                                        litlen: 0,
                                    };
                                }
                            }
                        }
                    }

                    // 2. Sparse-relaxation of live `rep[0]` and `rep[1]`.
                    let w = unsafe { ptr.add(bi).cast::<u64>().read_unaligned() }.to_le();
                    for ri in 0..2 {
                        let r = node.rep[ri];
                        let off = r as usize;
                        if off > 0 && off <= bi {
                            let rl = if r == run_off && bi < run_end {
                                (run_end - bi).min(rem)
                            } else {
                                let rw = unsafe { ptr.add(bi - off).cast::<u64>().read_unaligned() }
                                    .to_le();
                                let diff = w ^ rw;
                                if (diff & 0x00ff_ffff) != 0 {
                                    0
                                } else if diff != 0 {
                                    ((diff.trailing_zeros() / 8) as usize).min(rem)
                                } else {
                                    let full = 8 + common(buf, bi - off + 8, bi + 8);
                                    if full >= 24 {
                                        run_off = r;
                                        run_end = bi + full;
                                    }
                                    full.min(rem)
                                }
                            };
                            if rl >= 3 {
                                let oc = if ri == 0 { 24 } else { 44 };
                                let edge_p = base_p + oc;
                                let next_rep = if ri == 0 {
                                    node.rep
                                } else {
                                    [r, node.rep[0]]
                                };
                                let p_end = edge_p + ml_tag_cost(rl);
                                let dst_e = unsafe { dp.get_unchecked_mut(i + rl) };
                                if p_end < dst_e.price {
                                    *dst_e = FastDpNode {
                                        price: p_end,
                                        off: r,
                                        rep: next_rep,
                                        ml: rl as u16,
                                        litlen: 0,
                                    };
                                }
                                if rl < cap && rl > 3 {
                                    let sub_lim = rl.min(6);
                                    for k in 3..sub_lim {
                                        let p = edge_p + ml_tag_cost(k);
                                        let dst = unsafe { dp.get_unchecked_mut(i + k) };
                                        if p < dst.price {
                                            *dst = FastDpNode {
                                                price: p,
                                                off: r,
                                                rep: next_rep,
                                                ml: k as u16,
                                                litlen: 0,
                                            };
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                trace.clear();
                let mut cur = cn;
                while cur > 0 {
                    let node = dp[cur];
                    if node.ml == 0 {
                        cur -= 1;
                    } else {
                        let ml = node.ml as usize;
                        trace.push((cur - ml, ml, node.off as usize));
                        cur -= ml;
                    }
                }
                for &(rel_pos, ml, off) in trace.iter().rev() {
                    let abs_pos = chunk_start + rel_pos;
                    st.emit(s, anchor - prefix, abs_pos - prefix, ml, off);
                    anchor = abs_pos + ml;
                }
                chunk_start = chunk_end;
            }
            st.lits.extend_from_slice(&s[anchor - prefix..]);

            let per_page = if n >= 2 << 20 { 32_768 } else { 24_576 };
            let emode = if level <= 10 { 3 } else if n >= 2 << 20 { 2 } else { 3 };
            if paged
                && st.tag.len() >= 12_288
                && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
            {
                pages::encode_v2(&st, per_page, emode, try_ctx)
            } else if n < 160 << 10 && st.lits.len() * 10 <= n * 6 {
                st.entropy = (0, 2);
                logoff::put(&st, 0, None, None, None)
            } else if n < 256 << 10 && n >= 24 << 10 {
                let mut fast_lits = Vec::new();
                ans::put_config(&st.lits, &mut fast_lits, 0.985, 0, (0, 2));
                logoff::put(&st, emode, Some(&fast_lits), None, None)
            } else {
                logoff::put(&st, emode, None, None, None)
            }
        },
    )
}

/// 1-cycle-insert hash-chain lazy-2 matcher (L6..L12, minimum match length 3):
/// replaces pointer-chasing binary trees with a flat single-linked chain (`head[] + chain[]`, HALF the RAM!),
/// indexing EVERY position in 2 cycles with zero tree rotations and zero missing interior match bytes,
/// walking up to 32-48 recency-ordered candidates with `s[q + best]` / `s[q + best - 1]` early rejection!
pub(crate) fn chain_lazy2(s: &[u8], level: u8, paged: bool, try_ctx: bool) -> Vec<u8> {
    chain_lazy2_seeded(s, 0, level, paged, try_ctx)
}

pub(crate) fn chain_lazy2_seeded(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = buf.len();
    let n = total - prefix;
    if n < 32 {
        return quick::<1>(&buf[prefix..], false);
    }
    if total >= 2 << 20 {
        neon_bucket_lazy(buf, prefix, level, paged, try_ctx)
    } else if total >= 256 << 10 {
        chain_lazy2_impl::<5>(buf, prefix, level, paged, try_ctx)
    } else {
        chain_lazy2_impl::<4>(buf, prefix, level, paged, try_ctx)
    }
}

/// Split 32-Slot NEON Tag-Row (`2 MiB` L3-hot `[u8; 32]` + O(1) ring `[u32; 32]`) + 4-Slot `h4` + 2-Slot `h3` + 1-Slot `h8` Lazy-2 (`>= 2 MiB`):
/// - All 32 5-byte tags sit in 32 contiguous bytes (`2 × vld1q_u8` + `2 × vceqq_u8` = 32 candidates in 4 cycles!).
/// - Non-overlapping 7-bit tag (`| 1`, bits `40..47` vs bucket bits `48..63`) rejects 99.2% of collisions with ZERO `pos[]`/`buf[]` loads!
/// - O(1) circular ring-buffer insert (1 byte + 1 `u32` store, ZERO 64-byte shift!) with bit-rotated exact recency-order walk!
fn neon_bucket_lazy(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    #[repr(C, align(32))]
    #[derive(Clone, Copy)]
    struct TagRow([u8; 32]);
    #[repr(C, align(64))]
    #[derive(Clone, Copy)]
    struct PosRow([u32; 32]);
    #[repr(C, align(16))]
    #[derive(Clone, Copy)]
    struct Line4([u32; 4]);

    struct NeonBucketScratch {
        tags: Vec<TagRow>,
        pos: Vec<PosRow>,
        cur: Vec<u8>,
        h4: Vec<Line4>,
        h3: Vec<[u32; 2]>,
        h8: Vec<u32>,
        salt: u32,
        base: u32,
    }
    static NBS: crate::Pool<NeonBucketScratch> = crate::Pool::new();
    NBS.with(
        || NeonBucketScratch {
            tags: Vec::new(),
            pos: Vec::new(),
            cur: Vec::new(),
            h4: Vec::new(),
            h3: Vec::new(),
            h8: Vec::new(),
            salt: 0x3c6e_f372,
            base: 1,
        },
        |sc| {
            let total = buf.len();
            let n = total - prefix;
            let s = &buf[prefix..];
            let ptr = buf.as_ptr();
            debug_assert!(total < (1 << 24) - 2);

            const H5_BITS: u32 = 16; // 64K × 32B tags = 2 MiB (L3-hot!), 64K × 128B pos = 8 MiB!
            const H4_BITS: u32 = 14; // 16K × 16B = 256 KiB (L2-hot!)
            const H3_BITS: u32 = 12; // 4K × 8B = 32 KiB (L1d-hot!)
            const H8_BITS: u32 = 16; // 64K × 4B = 256 KiB (L2-hot!)
            const H5_SZ: usize = 1 << H5_BITS;
            const H4_SZ: usize = 1 << H4_BITS;
            const H3_SZ: usize = 1 << H3_BITS;
            const H8_SZ: usize = 1 << H8_BITS;

            if sc.tags.len() < H5_SZ {
                sc.tags.resize(H5_SZ, TagRow([0; 32]));
                sc.pos.resize(H5_SZ, PosRow([0; 32]));
                sc.cur.resize(H5_SZ, 0);
            } else {
                // Zeroing 2 MiB tags takes ~0.15 ms and guarantees 0 stale slots!
                unsafe {
                    std::ptr::write_bytes(sc.tags.as_mut_ptr(), 0, H5_SZ);
                    std::ptr::write_bytes(sc.cur.as_mut_ptr(), 0, H5_SZ);
                }
            }
            if sc.h4.len() < H4_SZ {
                sc.h4.resize(H4_SZ, Line4([0; 4]));
            }
            if sc.h3.len() < H3_SZ {
                sc.h3.resize(H3_SZ, [0; 2]);
            }
            if sc.h8.len() < H8_SZ {
                sc.h8.resize(H8_SZ, 0);
            }
            sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
            let salt = sc.salt;
            if (sc.base as usize) + total + 2 >= (u32::MAX as usize) - 16 {
                sc.h3.fill([0; 2]);
                sc.h8.fill(0);
                sc.base = 1;
            }
            let base = sc.base;
            let tags = &mut sc.tags[..H5_SZ];
            let pos = &mut sc.pos[..H5_SZ];
            let cur = &mut sc.cur[..H5_SZ];
            let h4 = &mut sc.h4[..H4_SZ];
            let h3 = &mut sc.h3[..H3_SZ];
            let h8 = &mut sc.h8[..H8_SZ];

            // Non-overlapping row index (bits 48..63) and 7-bit non-zero tag (bits 40..47 | 1)!
            #[inline(always)]
            fn kh5(w: u64) -> (usize, u8) {
                let h = (w << 24).wrapping_mul(0x9e3779b97f4a7c15);
                ((h >> (64 - H5_BITS)) as usize, ((h >> (64 - H5_BITS - 8)) as u8) | 1)
            }
            // Non-overlapping h4 bucket (bits 18..31) and 8-bit salted tag (bits 10..17 << 24)!
            #[inline(always)]
            fn kh4(w: u64, salt: u32) -> (usize, u32) {
                let h = (w as u32).wrapping_mul(0x9e3779b1);
                (
                    (h >> (32 - H4_BITS)) as usize,
                    (((h >> (32 - H4_BITS - 8)) ^ salt) & 0xff) << 24,
                )
            }
            #[inline(always)]
            fn k3(w: u64) -> usize {
                ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - H3_BITS)) as usize
            }
            #[inline(always)]
            fn k8(w: u64) -> usize {
                (w.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - H8_BITS)) as usize
            }

            #[inline(always)]
            fn push4(b: &mut Line4, v: u32) {
                b.0[3] = b.0[2];
                b.0[2] = b.0[1];
                b.0[1] = b.0[0];
                b.0[0] = v;
            }
            #[inline(always)]
            fn push2(b: &mut [u32; 2], v: u32) {
                b[1] = b[0];
                b[0] = v;
            }

            #[inline(always)]
            fn score(len: usize, off: usize, rep: [usize; 3]) -> isize {
                if len < 3 {
                    return -1000;
                }
                let ob2 = if off == rep[0] {
                    4isize
                } else if off == rep[1] {
                    8
                } else if off == rep[2] {
                    10
                } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                    14
                } else {
                    20 + ((off.ilog2() as isize) << 1)
                };
                let gain = (len as isize) * 11 - ob2;
                if gain <= 0 { -1000 } else { gain }
            }

            macro_rules! insert_pos {
                ($j:expr, $short:expr) => {{
                    let j: usize = $j;
                    if j + 8 <= total {
                        let wj = word(buf, j);
                        let (k5, t5) = kh5(wj);
                        unsafe {
                            let c = *cur.get_unchecked(k5) as usize;
                            *tags.get_unchecked_mut(k5).0.get_unchecked_mut(c) = t5;
                            *pos.get_unchecked_mut(k5).0.get_unchecked_mut(c) = j as u32;
                            *cur.get_unchecked_mut(k5) = ((c + 1) & 31) as u8;
                            *h8.get_unchecked_mut(k8(wj)) = base + j as u32;
                            if $short {
                                let (k4, t4) = kh4(wj, salt);
                                push4(h4.get_unchecked_mut(k4), t4 | (j as u32));
                                push2(h3.get_unchecked_mut(k3(wj)), base + j as u32);
                            }
                        }
                    }
                }};
            }

            let nice: usize = if level <= 10 { 56 } else { 72 };
            let ins_limit: usize = if level <= 10 { 24 } else { 36 };

            if prefix > 0 {
                let mut j = 0usize;
                while j + 8 <= prefix {
                    insert_pos!(j, true);
                    j += 1;
                }
            }

            #[inline(always)]
            #[allow(clippy::too_many_arguments)]
            fn probe_neon(
                buf: &[u8],
                ptr: *const u8,
                total: usize,
                p: usize,
                salt: u32,
                base: u32,
                rep: [usize; 3],
                tags: &[TagRow],
                pos: &[PosRow],
                cur: &[u8],
                h4: &[Line4],
                h3: &[[u32; 2]],
                h8: &[u32],
                nice: usize,
            ) -> (usize, usize, isize) {
                let w = word(buf, p);
                let max_rem = (total - p).min(65535);
                let mut best = 0usize;
                let mut boff = 0usize;
                let mut bsc = -1000isize;

                // 1. Repeat offsets + rep0 +- 1 (0 extra bits!).
                let mut cands = [rep[0], rep[1], rep[2], 0, 0];
                let nc = if rep[0] > 8 {
                    cands[3] = rep[0] - 1;
                    cands[4] = rep[0] + 1;
                    5
                } else {
                    3
                };
                for &r in &cands[..nc] {
                    if r > 0 && r <= p {
                        let rw = unsafe { ptr.add(p - r).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff & 0x00ff_ffff) == 0 {
                            let rl = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(buf, p - r + 8, p + 8)).min(max_rem)
                            };
                            let s0 = score(rl, r, rep);
                            if s0 > bsc {
                                best = rl;
                                boff = r;
                                bsc = s0;
                            }
                        }
                    }
                }

                // 2. 1-slot L2-hot 8-byte long-match shortcut (distant matches up to full block!).
                if best < nice {
                    let p8 = unsafe { *h8.get_unchecked(k8(w)) };
                    if p8 >= base {
                        let q = (p8 - base) as usize;
                        if q < p {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            if rw == w {
                                let l = (8 + common(buf, q + 8, p + 8)).min(max_rem);
                                let sc8 = score(l, p - q, rep);
                                if sc8 > bsc {
                                    best = l;
                                    boff = p - q;
                                    bsc = sc8;
                                }
                            }
                        }
                    }
                }

                // 3. 32-Slot Split Tag-Row NEON Matcher (32 bytes = 2 NEON loads, exact recency walk!).
                if best < nice {
                    let (k5, my_tag) = kh5(w);
                    let trow = unsafe { tags.get_unchecked(k5) };
                    let hits32: u32;
                    #[cfg(target_arch = "aarch64")]
                    unsafe {
                        use std::arch::aarch64::*;
                        let tp = trow.0.as_ptr();
                        let vt = vdupq_n_u8(my_tag);
                        let eq0 = vceqq_u8(vld1q_u8(tp), vt);
                        let eq1 = vceqq_u8(vld1q_u8(tp.add(16)), vt);
                        let bm = vld1q_u8(
                            [1u8, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr(),
                        );
                        let m0 = vandq_u8(eq0, bm);
                        let m1 = vandq_u8(eq1, bm);
                        let lo0 = vaddv_u8(vget_low_u8(m0)) as u32;
                        let hi0 = vaddv_u8(vget_high_u8(m0)) as u32;
                        let lo1 = vaddv_u8(vget_low_u8(m1)) as u32;
                        let hi1 = vaddv_u8(vget_high_u8(m1)) as u32;
                        hits32 = lo0 | (hi0 << 8) | (lo1 << 16) | (hi1 << 24);
                    }
                    #[cfg(not(target_arch = "aarch64"))]
                    {
                        let mut m = 0u32;
                        for idx in 0..32 {
                            if trow.0[idx] == my_tag {
                                m |= 1u32 << idx;
                            }
                        }
                        hits32 = m;
                    }
                    if hits32 != 0 {
                        let prow = unsafe { pos.get_unchecked(k5) };
                        let c = unsafe { *cur.get_unchecked(k5) } as u32;
                        let mut rot = hits32.rotate_right(c);
                        let mut chk = best.max(4);
                        let mut end16 = if p + chk < total {
                            unsafe { ptr.add(p + chk - 1).cast::<u16>().read_unaligned() }
                        } else {
                            0
                        };
                        while rot != 0 {
                            let d = rot.leading_zeros();
                            rot &= !(0x8000_0000u32 >> d);
                            let idx = (c.wrapping_sub(1 + d) & 31) as usize;
                            let q = unsafe { *prow.0.get_unchecked(idx) } as usize;
                            if q >= p {
                                continue;
                            }
                            if best >= 4 && p + chk < total {
                                if unsafe { ptr.add(q + chk - 1).cast::<u16>().read_unaligned() }
                                    != end16
                                {
                                    continue;
                                }
                            }
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            let diff = w ^ rw;
                            if (diff as u32) == 0 {
                                let l = if diff != 0 {
                                    (diff.trailing_zeros() / 8) as usize
                                } else {
                                    (8 + common(buf, q + 8, p + 8)).min(max_rem)
                                };
                                let sc = score(l, p - q, rep);
                                if sc > bsc {
                                    best = l;
                                    boff = p - q;
                                    bsc = sc;
                                    if best >= nice {
                                        break;
                                    }
                                    chk = best;
                                    if p + chk < total {
                                        end16 = unsafe {
                                            ptr.add(p + chk - 1).cast::<u16>().read_unaligned()
                                        };
                                    }
                                }
                            }
                        }
                    }
                }

                // 4. 4-slot L2-hot 4-byte close bucket (`off <= 16384`).
                if best < 10 {
                    let (k4, t4) = kh4(w, salt);
                    let line4 = unsafe { h4.get_unchecked(k4) };
                    for &slot in &line4.0 {
                        if (slot & 0xff00_0000) == t4 {
                            let q = (slot & 0x00ff_ffff) as usize;
                            if q < p && p - q <= 16384 {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                let diff = w ^ rw;
                                if (diff as u32) == 0 {
                                    let l = if diff != 0 {
                                        (diff.trailing_zeros() / 8) as usize
                                    } else {
                                        (8 + common(buf, q + 8, p + 8)).min(max_rem)
                                    };
                                    let sc4 = score(l, p - q, rep);
                                    if sc4 > bsc {
                                        best = l;
                                        boff = p - q;
                                        bsc = sc4;
                                    }
                                }
                            }
                        }
                    }
                }

                // 5. 2-slot L1d-hot 3-byte close bucket (`off <= 256`).
                if best < 4 {
                    let b3 = unsafe { *h3.get_unchecked(k3(w)) };
                    for &p3 in &b3 {
                        if p3 >= base {
                            let q = (p3 - base) as usize;
                            if q < p && p - q <= 256 {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                    let sc3 = score(3, p - q, rep);
                                    if sc3 > bsc {
                                        best = 3;
                                        boff = p - q;
                                        bsc = sc3;
                                    }
                                }
                            }
                        }
                    }
                }
                (best, boff, bsc)
            }

            let mut st = Streams::sized(n);
            st.minimum = 3;
            st.lru = true;
            let mut i = prefix;
            let mut anchor = prefix;
            let mut miss = 0usize;
            let mut next_incomp = prefix;

            while i + 8 <= total {
                if i >= next_incomp {
                    if total - i >= 64 << 10 && chunk_incompressible(&buf[i..i + (64 << 10)]) {
                        i += 64 << 10;
                        next_incomp = i;
                        continue;
                    }
                    next_incomp = i + (64 << 10);
                }

                let rep = st.rep;
                let (mut best, mut boff, mut bsc) = probe_neon(
                    buf, ptr, total, i, salt, base, rep, tags, pos, cur, h4, h3, h8, nice,
                );
                insert_pos!(i, true);

                if best < 3 {
                    miss += 1;
                    i += if miss >= 128 { 1 + (miss >> 7) } else { 1 };
                    continue;
                }
                miss = 0;

                let orig_pos = i;
                let orig_len = best;
                let orig_off = boff;
                let mut inserted_to = i;
                for _slide in 0..3 {
                    if best >= nice || i + 9 > total {
                        break;
                    }
                    let n1 = i + 1;
                    let (l1, o1, sc1) = probe_neon(
                        buf, ptr, total, n1, salt, base, rep, tags, pos, cur, h4, h3, h8, nice,
                    );
                    insert_pos!(n1, true);
                    inserted_to = n1;
                    if l1 >= 3 && sc1 > bsc + 4 {
                        i = n1;
                        best = l1;
                        boff = o1;
                        bsc = sc1;
                        continue;
                    }
                    if best < 28 && i + 10 <= total {
                        let n2 = i + 2;
                        let (l2, o2, sc2) = probe_neon(
                            buf, ptr, total, n2, salt, base, rep, tags, pos, cur, h4, h3, h8, nice,
                        );
                        insert_pos!(n2, false);
                        inserted_to = n2;
                        if l2 >= 4 && sc2 > bsc + 9 {
                            i = n2;
                            best = l2;
                            boff = o2;
                            bsc = sc2;
                            continue;
                        }
                    }
                    break;
                }

                let mut mpos = i - boff;
                while i > anchor && mpos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(mpos - 1) } {
                    i -= 1;
                    mpos -= 1;
                    best += 1;
                }
                if i >= orig_pos + 3 {
                    let trunc = (i - orig_pos).min(orig_len);
                    if trunc >= 3 && score(trunc, orig_off, st.rep) > 0 {
                        st.emit(s, anchor - prefix, orig_pos - prefix, trunc, orig_off);
                        anchor = orig_pos + trunc;
                    }
                }
                st.emit(s, anchor - prefix, i - prefix, best, boff);
                let end = i + best;
                let mut ins = (inserted_to + 1).max(i + 1);
                let ins_cap = (ins + ins_limit).min(end);
                while ins < ins_cap {
                    insert_pos!(ins, ins < i + 6);
                    ins += 1;
                }
                let tail_ins = end.saturating_sub(2);
                if tail_ins > ins {
                    ins = tail_ins;
                }
                while ins < end {
                    insert_pos!(ins, true);
                    ins += 1;
                }
                i = end;
                anchor = end;
            }
            sc.base = base.wrapping_add(total as u32 + 1);
            st.lits.extend_from_slice(&s[anchor - prefix..]);
            let per_page = 49_152;
            let use_ctx = try_ctx || n >= 1 << 20;
            if paged && st.tag.len() >= 12_288 {
                pages::encode_v2(&st, per_page, 2, use_ctx)
            } else {
                logoff::put(&st, 2, None, None, None)
            }
        },
    )
}

/// 28-bit Virtual-Hash Tagged Chain Lazy-2 with Exact Half-Bit Net-Gain Filtering (`MML=5` on >= 256 KiB, `MML=4` on < 256 KiB):
/// - Packs an 8-bit hash tag into bits `24..32` of every `head[]` & `chain[]` `u32` entry (rejects 99.6% of collisions with 0 `buf[q]` loads!).
/// - Exact half-bit net-gain `score()` (`len * 11 - ob2 > 0`) eliminates negative-value far 3/4/5-byte matches AND protects `rep[0]`!
/// - Bounded 2-slide Lazy-2 + Truncated Prefix-Split!
fn chain_lazy2_impl<const MML: usize>(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    struct ChainScratch {
        head: Vec<u32>,
        chain: Vec<u32>,
        h3: Vec<[u32; 2]>,
        h4: Vec<u32>,
        base: u32,
    }
    static CHL: crate::Pool<ChainScratch> = crate::Pool::new();
    CHL.with(
        || ChainScratch {
            head: Vec::new(),
            chain: Vec::new(),
            h3: Vec::new(),
            h4: Vec::new(),
            base: 1,
        },
        |sc| {
            let total = buf.len();
            let n = total - prefix;
            let s = &buf[prefix..];
            let ptr = buf.as_ptr();
            debug_assert!(total < (1 << 24) - 2);

            let hbits: u32 = if MML == 5 {
                20
            } else {
                (total >> 1).next_power_of_two().trailing_zeros().clamp(13, 16)
            };
            let cbits: u32 = if MML == 4 && total <= 144 << 10 {
                if total <= 64 << 10 { 16 } else { 17 }
            } else {
                total.next_power_of_two().trailing_zeros().clamp(14, 22)
            };
            let hsz = 1usize << hbits;
            let csz = 1usize << cbits;
            let cmask = csz - 1;
            let win = csz.min(4 << 20);
            if sc.head.len() < hsz {
                sc.head.resize(hsz, 0);
            }
            if sc.chain.len() < csz {
                sc.chain.resize(csz, 0);
            }
            let h3_bits: u32 = if total < 96 << 10 { 11 } else { 12 };
            let h3_sz = 1usize << h3_bits;
            if sc.h3.len() < h3_sz {
                sc.h3.resize(h3_sz, [0; 2]);
            }
            let use_h4 = MML == 5;
            let h4_bits: u32 = 14;
            let h4_sz = if use_h4 { 1usize << h4_bits } else { 0 };
            if sc.h4.len() < h4_sz {
                sc.h4.resize(h4_sz, 0);
            }

            sc.head[..hsz].fill(0);
            if (sc.base as usize) + total + 2 >= (u32::MAX as usize) - 16 {
                sc.h3.fill([0; 2]);
                sc.h4.fill(0);
                sc.base = 1;
            }
            let base = sc.base;
            let head = &mut sc.head[..hsz];
            let chain = &mut sc.chain[..csz];
            let h3 = &mut sc.h3[..h3_sz];
            let h4 = &mut sc.h4[..h4_sz];

            let kh_tag = |w: u64| -> (usize, u32) {
                let h = if MML == 5 {
                    (w << 24).wrapping_mul(0x9e3779b97f4a7c15)
                } else {
                    (w << 32).wrapping_mul(0x9e3779b97f4a7c15)
                };
                // Non-overlapping 8-bit tag right below bucket index bits!
                (
                    (h >> (64 - hbits)) as usize,
                    ((h >> (64 - hbits - 8)) as u32) << 24,
                )
            };
            let k3 =
                |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
            let k4 = |w: u64| ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - h4_bits)) as usize;

            // Exact half-bit net-gain score over literals (1 bit = 2 units):
            // `MML == 5` (XML/structured): 5.5 bits/lit (`*11`); `MML == 4` (prose): 6.0 bits/lit (`*12`) + close 3B!
            #[inline(always)]
            fn score<const MML: usize>(len: usize, off: usize, rep: [usize; 3]) -> isize {
                if len < 3 {
                    return -1000;
                }
                let ob2 = if off == rep[0] {
                    4isize
                } else if off == rep[1] {
                    8
                } else if off == rep[2] {
                    10
                } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                    14
                } else {
                    20 + ((off.ilog2() as isize) << 1)
                };
                let gain = if MML == 4 {
                    if len == 3 && off <= 1024 {
                        40 - ob2
                    } else {
                        (len as isize) * 12 - ob2
                    }
                } else {
                    (len as isize) * 11 - ob2
                };
                if gain <= 0 { -1000 } else { gain }
            }

            let tiny_m4 = MML == 4 && total < 48 << 10;
            let small_m4 = MML == 4 && total < 144 << 10;
            let max_steps: usize = if tiny_m4 {
                if level <= 10 { 14 } else { 24 }
            } else if small_m4 {
                if level <= 10 { 18 } else { 28 }
            } else if MML == 4 {
                if level <= 10 { 28 } else { 44 }
            } else if level <= 10 {
                36
            } else if level == 11 {
                42
            } else {
                56
            };
            let nice: usize = if small_m4 { 32 } else if MML == 4 { 40 } else { 48 };
            let ins_limit: usize = if tiny_m4 {
                10
            } else if small_m4 {
                14
            } else if MML == 4 {
                20
            } else {
                28
            };

            let mut inserted = 0usize;
            macro_rules! insert_one {
                ($j:expr) => {{
                    let j: usize = $j;
                    if j + 8 <= total {
                        let wj = word(buf, j);
                        let (hk, tag) = kh_tag(wj);
                        let enc = tag | ((j + 1) as u32);
                        unsafe {
                            let prev = *head.get_unchecked(hk);
                            *chain.get_unchecked_mut(j & cmask) = prev;
                            *head.get_unchecked_mut(hk) = enc;
                        }
                    }
                }};
            }
            macro_rules! update_short {
                ($j:expr) => {{
                    let j: usize = $j;
                    if j + 8 <= total {
                        let wj = word(buf, j);
                        let enc = base + j as u32;
                        unsafe {
                            let b3 = h3.get_unchecked_mut(k3(wj));
                            b3[1] = b3[0];
                            b3[0] = enc;
                            if use_h4 {
                                *h4.get_unchecked_mut(k4(wj)) = enc;
                            }
                        }
                    }
                }};
            }

            if prefix > 0 {
                let mut j = 0usize;
                while j + 8 <= prefix {
                    insert_one!(j);
                    update_short!(j);
                    j += 1;
                }
                inserted = prefix;
            }

            let mut st = Streams::sized(n);
            st.minimum = 3;
            st.lru = true;
            let mut i = prefix;
            let mut anchor = prefix;
            let mut miss = 0usize;
            let mut next_incomp = if n >= 2 << 20 { prefix } else { usize::MAX };

            #[inline(always)]
            #[allow(clippy::too_many_arguments)]
            fn probe_chain<const MML: usize>(
                buf: &[u8],
                ptr: *const u8,
                total: usize,
                p: usize,
                base: u32,
                rep: [usize; 3],
                head: &[u32],
                chain: &[u32],
                h3: &[[u32; 2]],
                h4: &[u32],
                use_h4: bool,
                cmask: usize,
                win: usize,
                kh_tag: impl Fn(u64) -> (usize, u32),
                k3: impl Fn(u64) -> usize,
                k4: impl Fn(u64) -> usize,
                max_steps: usize,
                nice: usize,
            ) -> (usize, usize, isize) {
                let w = word(buf, p);
                let max_rem = (total - p).min(65535);
                let mut best = 0usize;
                let mut boff = 0usize;
                let mut bsc = -1000isize;

                // 1. Repeat offsets + rep0 +- 1 (0 extra bits!).
                let mut cands = [rep[0], rep[1], rep[2], 0, 0];
                let nc = if rep[0] > 8 {
                    cands[3] = rep[0] - 1;
                    cands[4] = rep[0] + 1;
                    5
                } else {
                    3
                };
                for &r in &cands[..nc] {
                    if r > 0 && r <= p {
                        let rw = unsafe { ptr.add(p - r).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff & 0x00ff_ffff) == 0 {
                            let rl = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(buf, p - r + 8, p + 8)).min(max_rem)
                            };
                            let s0 = score::<MML>(rl, r, rep);
                            if s0 > bsc {
                                best = rl;
                                boff = r;
                                bsc = s0;
                            }
                        }
                    }
                }

                // 2. Tagged recency-ordered hash chain + `u16` end-word check!
                if best < nice {
                    let (hk, my_tag) = kh_tag(w);
                    let mut cur = unsafe { *head.get_unchecked(hk) };
                    let min_q = p.saturating_sub(win);
                    let mut chk = best.max(3);
                    let mut end16 = if p + chk < total {
                        unsafe { ptr.add(p + chk - 1).cast::<u16>().read_unaligned() }
                    } else {
                        0
                    };
                    let mut steps_left = max_steps;
                    let mut hops_left = if MML == 4 { max_steps * 2 } else { max_steps };
                    while cur != 0 && hops_left != 0 {
                        hops_left -= 1;
                        let q = ((cur & 0x00ff_ffff) - 1) as usize;
                        if q < min_q || q >= p {
                            break;
                        }
                        let tag = cur & 0xff00_0000;
                        cur = unsafe { *chain.get_unchecked(q & cmask) };
                        if tag != my_tag {
                            continue;
                        }
                        if steps_left == 0 {
                            break;
                        }
                        steps_left -= 1;
                        if best >= 3 && p + chk < total {
                            if unsafe { ptr.add(q + chk - 1).cast::<u16>().read_unaligned() } != end16
                            {
                                continue;
                            }
                        }
                        let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff as u32) == 0 {
                            let l = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(buf, q + 8, p + 8)).min(max_rem)
                            };
                            let sc = score::<MML>(l, p - q, rep);
                            if sc > bsc {
                                best = l;
                                boff = p - q;
                                bsc = sc;
                                if best >= nice {
                                    break;
                                }
                                chk = best;
                                if p + chk < total {
                                    end16 = unsafe {
                                        ptr.add(p + chk - 1).cast::<u16>().read_unaligned()
                                    };
                                }
                            }
                        }
                    }
                }

                // 3. L1d-hot 1-slot 4-byte close match (`MML == 5`, `off <= 8192`).
                if use_h4 && best < 6 {
                    let p4 = unsafe { *h4.get_unchecked(k4(w)) };
                    if p4 >= base {
                        let q = (p4 - base) as usize;
                        if q < p && p - q <= 8192 {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            let diff = w ^ rw;
                            if (diff as u32) == 0 {
                                let l = if diff != 0 {
                                    (diff.trailing_zeros() / 8) as usize
                                } else {
                                    (8 + common(buf, q + 8, p + 8)).min(max_rem)
                                };
                                let sc4 = score::<MML>(l, p - q, rep);
                                if sc4 > bsc {
                                    best = l;
                                    boff = p - q;
                                    bsc = sc4;
                                }
                            }
                        }
                    }
                }

                // 4. L1d-hot 2-slot 3-byte close match (`off <= 1024` for MML==4, `off <= 256` for MML==5).
                if best < 4 {
                    let b3 = unsafe { *h3.get_unchecked(k3(w)) };
                    let h3_cap = if MML == 4 { 1024 } else { 256 };
                    for &p3 in &b3 {
                        if p3 >= base {
                            let q = (p3 - base) as usize;
                            if q < p && p - q <= h3_cap {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                    let sc3 = score::<MML>(3, p - q, rep);
                                    if sc3 > bsc {
                                        best = 3;
                                        boff = p - q;
                                        bsc = sc3;
                                    }
                                }
                            }
                        }
                    }
                }
                (best, boff, bsc)
            }

            while i + 8 <= total {
                if i >= next_incomp {
                    if total - i >= 64 << 10 && chunk_incompressible(&buf[i..i + (64 << 10)]) {
                        i += 64 << 10;
                        inserted = i;
                        next_incomp = i;
                        continue;
                    }
                    next_incomp = i + (64 << 10);
                }
                while inserted < i {
                    insert_one!(inserted);
                    inserted += 1;
                }

                let rep = st.rep;
                let (mut best, mut boff, mut bsc) = probe_chain::<MML>(
                    buf, ptr, total, i, base, rep, head, chain, h3, h4, use_h4, cmask, win, kh_tag,
                    k3, k4, max_steps, nice,
                );
                insert_one!(i);
                update_short!(i);
                inserted = i + 1;

                if best < 3 {
                    miss += 1;
                    i += if miss >= 128 { 1 + (miss >> 7) } else { 1 };
                    continue;
                }
                miss = 0;

                // Bounded 2-slide Lazy-2 + Truncated Prefix-Split (in half-bits: +4 / +9 == +2 / +4.5 bits!).
                let orig_pos = i;
                let orig_len = best;
                let orig_off = boff;
                let lazy_slides = if small_m4 && total < 128 << 10 { 1 } else { 2 };
                let lazy_steps = if tiny_m4 {
                    5
                } else if small_m4 {
                    8
                } else {
                    max_steps
                };
                for _slide in 0..lazy_slides {
                    if best >= nice || i + 9 > total {
                        break;
                    }
                    let n1 = i + 1;
                    let (l1, o1, sc1) = probe_chain::<MML>(
                        buf, ptr, total, n1, base, rep, head, chain, h3, h4, use_h4, cmask, win,
                        kh_tag, k3, k4, lazy_steps, nice,
                    );
                    insert_one!(n1);
                    update_short!(n1);
                    inserted = n1 + 1;
                    if l1 >= 3 && sc1 > bsc + 4 {
                        i = n1;
                        best = l1;
                        boff = o1;
                        bsc = sc1;
                        continue;
                    }
                    if best < (if MML == 5 { 32 } else { 14 }) && i + 10 <= total {
                        let n2 = i + 2;
                        let (l2, o2, sc2) = probe_chain::<MML>(
                            buf,
                            ptr,
                            total,
                            n2,
                            base,
                            rep,
                            head,
                            chain,
                            h3,
                            h4,
                            use_h4,
                            cmask,
                            win,
                            kh_tag,
                            k3,
                            k4,
                            lazy_steps / 2,
                            nice,
                        );
                        insert_one!(n2);
                        update_short!(n2);
                        inserted = n2 + 1;
                        if l2 >= 4 && sc2 > bsc + 9 {
                            i = n2;
                            best = l2;
                            boff = o2;
                            bsc = sc2;
                            continue;
                        }
                    }
                    break;
                }

                let mut pos = i - boff;
                while i > anchor && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                    i -= 1;
                    pos -= 1;
                    best += 1;
                }
                if i >= orig_pos + 3 {
                    let trunc = (i - orig_pos).min(orig_len);
                    if trunc >= 3 && score::<MML>(trunc, orig_off, st.rep) > 0 {
                        st.emit(s, anchor - prefix, orig_pos - prefix, trunc, orig_off);
                        anchor = orig_pos + trunc;
                    }
                }
                st.emit(s, anchor - prefix, i - prefix, best, boff);
                let end = i + best;
                let ins_cap = (inserted + ins_limit).min(end);
                while inserted < ins_cap {
                    insert_one!(inserted);
                    inserted += 1;
                }
                let tail_ins = end.saturating_sub(2);
                if tail_ins > inserted {
                    inserted = tail_ins;
                }
                while inserted < end {
                    insert_one!(inserted);
                    inserted += 1;
                }
                i = end;
                anchor = end;
            }
            sc.base = base.wrapping_add(total as u32 + 1);
            st.lits.extend_from_slice(&s[anchor - prefix..]);
            let per_page = if n >= 2 << 20 { 49_152 } else { 32_768 };
            let emode = 2u8;
            let use_ctx = try_ctx || n >= 1 << 20;
            if paged
                && st.tag.len() >= 12_288
                && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
            {
                pages::encode_v2(&st, per_page, emode, use_ctx)
            } else {
                logoff::put(&st, emode, None, None, None)
            }
        },
    )
}

#[allow(dead_code)]
pub(crate) fn bt_lazy2(s: &[u8], level: u8, paged: bool, try_ctx: bool) -> Vec<u8> {
    bt_lazy2_seeded(s, 0, level, paged, try_ctx)
}

#[allow(dead_code)]
pub(crate) fn bt_lazy2_seeded(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = buf.len();
    let n = total - prefix;
    if n < 32 {
        return quick::<1>(&buf[prefix..], false);
    }
    if total >= 256 << 10 {
        if total <= crate::MAX_BLOCK {
            bt_lazy2_impl::<6, 21>(buf, prefix, level, paged, try_ctx)
        } else {
            bt_lazy2_impl::<6, 25>(buf, prefix, level, paged, try_ctx)
        }
    } else {
        bt_lazy2_impl::<5, 21>(buf, prefix, level, paged, try_ctx)
    }
}

fn bt_lazy2_impl<const K: usize, const PB: u32>(
    buf: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = buf.len();
    let n = total - prefix;
    struct BtLazyScratch {
        tree: crate::prefixtree::Tree,
        h3: Vec<[u32; 2]>,
        h4: Vec<[u32; 4]>,
        h8: Vec<u32>,
        salt: u32,
    }
    static BTL: crate::Pool<BtLazyScratch> = crate::Pool::new();
    BTL.with(
        || BtLazyScratch {
            tree: crate::prefixtree::Tree::empty(),
            h3: Vec::new(),
            h4: Vec::new(),
            h8: Vec::new(),
            salt: 0x3c6e_f372,
        },
        |sc| {
            let s = &buf[prefix..];
            let ptr = buf.as_ptr();
            let mask: u32 = (1u32 << PB) - 1;
            let max_bits = if K == 6 {
                if total >= 2 << 20 { 19 } else { 18 }
            } else {
                15
            };
            sc.tree.reset_cap(total, max_bits);
            let h3_bits: u32 = if total < 96 << 10 {
                11
            } else if total < 256 << 10 {
                12
            } else {
                13
            };
            let h4_bits: u32 = if total < 96 << 10 {
                12
            } else if total < 256 << 10 {
                13
            } else {
                15
            };
            let h3_sz = 1usize << h3_bits;
            let h4_sz = 1usize << h4_bits;
            if sc.h3.len() < h3_sz {
                sc.h3.resize(h3_sz, [0; 2]);
            }
            if sc.h4.len() < h4_sz {
                sc.h4.resize(h4_sz, [0; 4]);
            }
            sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
            let salt = sc.salt;
            let h3 = &mut sc.h3[..h3_sz];
            h3.fill([0; 2]);
            let h4 = &mut sc.h4[..h4_sz];
            let use_h8 = n >= 512 << 10;
            let h8_bits: u32 = 16;
            let h8_sz = if use_h8 { 1usize << h8_bits } else { 0 };
            if sc.h8.len() < h8_sz {
                sc.h8.resize(h8_sz, 0);
            }
            let h8 = &mut sc.h8[..h8_sz];
            if use_h8 {
                h8.fill(0);
            }

            let k3 =
                |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
            let k4 = |w: u64| ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - h4_bits)) as usize;
            let k8 = |w: u64| (w.wrapping_mul(0xa24baed4963ee407) >> (64 - h8_bits)) as usize;
            let sig_of = |w: u64| ((w as u32) ^ salt) << PB;
            #[inline(always)]
            fn push2(b: &mut [u32; 2], v: u32) {
                b[1] = b[0];
                b[0] = v;
            }
            #[inline(always)]
            fn push4(b: &mut [u32; 4], v: u32) {
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    use std::arch::aarch64::*;
                    let p = b.as_mut_ptr();
                    let q0 = vld1q_u32(p);
                    vst1q_u32(p, vextq_u32::<3>(vdupq_n_u32(v), q0));
                }
                #[cfg(not(target_arch = "aarch64"))]
                {
                    b[3] = b[2];
                    b[2] = b[1];
                    b[1] = b[0];
                    b[0] = v;
                }
            }
            #[inline(always)]
            fn score(len: usize, off: usize, rep: [usize; 3]) -> isize {
                if len < 3 {
                    return -1000;
                }
                if len == 3 && off > 4096 && off != rep[0] && off != rep[1] {
                    return -1000;
                }
                if len == 4 && off > 524_288 && off != rep[0] && off != rep[1] {
                    return -1000;
                }
                let ob = if off == rep[0] {
                    2
                } else if off == rep[1] {
                    4
                } else if off == rep[2] {
                    5
                } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                    7
                } else {
                    8 + (off.ilog2() as isize)
                };
                (len as isize) * 6 - ob
            }

            let depth: usize = if K == 5 {
                if level <= 10 { 14 } else { 20 }
            } else if level <= 10 {
                16
            } else if level == 11 {
                24
            } else {
                32
            };
            let ins_depth: usize = if K == 5 { 6 } else if level <= 10 { 8 } else { 12 };
            let cap: usize = if K == 5 { 36 } else if level <= 10 { 48 } else { 64 };

            if prefix > 0 {
                let mut j = 0usize;
                while j + 8 <= prefix {
                    let w = word(buf, j);
                    push2(unsafe { h3.get_unchecked_mut(k3(w)) }, j as u32 + 1);
                    push4(unsafe { h4.get_unchecked_mut(k4(w)) }, (j as u32) | sig_of(w));
                    sc.tree.insert_only_k::<K>(buf, j, ins_depth, cap);
                    if use_h8 {
                        unsafe { *h8.get_unchecked_mut(k8(w)) = j as u32 + 1 };
                    }
                    j += 1;
                }
            }

            let tree = &mut sc.tree;
            let mut st = Streams::sized(n);
            st.minimum = 3;
            st.lru = true;
            let mut i = prefix;
            let mut anchor = prefix;
            let mut miss = 0usize;
            let mut next_incomp = if n >= 2 << 20 { prefix } else { usize::MAX };

            #[inline(always)]
            #[allow(clippy::too_many_arguments)]
            fn probe_one<const K: usize>(
                buf: &[u8],
                ptr: *const u8,
                total: usize,
                p: usize,
                rep: [usize; 3],
                tree: &mut crate::prefixtree::Tree,
                h3: &mut [[u32; 2]],
                h4: &mut [[u32; 4]],
                h8: &mut [u32],
                use_h8: bool,
                mask: u32,
                k3: impl Fn(u64) -> usize,
                k4: impl Fn(u64) -> usize,
                k8: impl Fn(u64) -> usize,
                sig_of: impl Fn(u64) -> u32,
                depth: usize,
                ins_depth: usize,
                cap: usize,
            ) -> (usize, usize, isize) {
                let w = word(buf, p);
                let max_rem = (total - p).min(65535);
                let mut best = 0usize;
                let mut boff = 0usize;
                let mut bsc = -1000isize;

                // 1. Check rep[0..3].
                for &r in &rep {
                    if r > 0 && r <= p {
                        let rw = unsafe { ptr.add(p - r).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff & 0x00ff_ffff) == 0 {
                            let rl = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(buf, p - r + 8, p + 8)).min(max_rem)
                            };
                            let s0 = score(rl, r, rep);
                            if s0 > bsc {
                                best = rl;
                                boff = r;
                                bsc = s0;
                            }
                        }
                    }
                }
                // 2. K-byte-hashed Binary Tree (`key6` on >= 256 KiB, `key5` on < 256 KiB).
                if best >= cap {
                    tree.insert_only_k::<K>(buf, p, ins_depth, cap);
                } else {
                    let (mut tl, to, mut tsc) =
                        tree.insert_best_rep_k::<K>(buf, p, depth, cap, rep);
                    if tl >= cap && tl < max_rem {
                        tl = (tl + common(buf, p - to + tl, p + tl)).min(max_rem);
                        tsc = score(tl, to, rep);
                    }
                    if tsc > bsc {
                        best = tl;
                        boff = to;
                        bsc = tsc;
                    }
                }
                // 3. Optional 8-byte far-match hash.
                if use_h8 {
                    let hk = k8(w);
                    let prev8 = unsafe { *h8.get_unchecked(hk) };
                    unsafe { *h8.get_unchecked_mut(hk) = p as u32 + 1 };
                    if prev8 != 0 && best < cap {
                        let q = (prev8 - 1) as usize;
                        if q < p && word(buf, q) == w {
                            let l8 = (8 + common(buf, q + 8, p + 8)).min(max_rem);
                            let sc8 = score(l8, p - q, rep);
                            if sc8 > bsc {
                                best = l8;
                                boff = p - q;
                                bsc = sc8;
                            }
                        }
                    }
                }
                // 4. 4-slot L2-hot 4-byte short-match bucket `h4` (catches close 4-5 byte matches!).
                let hk4 = k4(w);
                let sig = sig_of(w);
                let b4 = unsafe { *h4.get_unchecked(hk4) };
                push4(unsafe { h4.get_unchecked_mut(hk4) }, (p as u32) | sig);
                if best < 16 {
                    for &slot in &b4 {
                        if (slot ^ sig) <= mask {
                            let q = (slot & mask) as usize;
                            if q < p {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                let diff = w ^ rw;
                                if (diff as u32) == 0 {
                                    let l = if diff != 0 {
                                        (diff.trailing_zeros() / 8) as usize
                                    } else {
                                        (8 + common(buf, q + 8, p + 8)).min(max_rem)
                                    };
                                    let sc4 = score(l, p - q, rep);
                                    if sc4 > bsc {
                                        best = l;
                                        boff = p - q;
                                        bsc = sc4;
                                        if best >= 16 {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // 5. Close 3-byte hash `h3` (only when no >= 4-byte match found).
                let hk3 = k3(w);
                let b3 = unsafe { *h3.get_unchecked(hk3) };
                push2(unsafe { h3.get_unchecked_mut(hk3) }, p as u32 + 1);
                if best < 4 {
                    for &p3 in &b3 {
                        if p3 != 0 {
                            let q = (p3 - 1) as usize;
                            if q < p && p - q <= 4096 {
                                let rw =
                                    unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                                if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                    let sc3 = score(3, p - q, rep);
                                    if sc3 > bsc {
                                        best = 3;
                                        boff = p - q;
                                        bsc = sc3;
                                    }
                                }
                            }
                        }
                    }
                }
                (best, boff, bsc)
            }

            while i + 8 <= total {
                if i >= next_incomp {
                    if total - i >= 64 << 10 && chunk_incompressible(&buf[i..i + (64 << 10)]) {
                        i += 64 << 10;
                        next_incomp = i;
                        continue;
                    }
                    next_incomp = i + (64 << 10);
                }

                let rep = st.rep;
                let (mut best, mut boff, mut bsc) = probe_one::<K>(
                    buf, ptr, total, i, rep, tree, h3, h4, h8, use_h8, mask, k3, k4, k8, sig_of,
                    depth, ins_depth, cap,
                );
                if best < 3 {
                    miss += 1;
                    i += if miss >= 128 { 1 + (miss >> 7) } else { 1 };
                    continue;
                }
                miss = 0;

                // 2-step lazy lookahead (each probed position is inserted cleanly into BT + h4!).
                let mut inserted_to = i;
                if best < cap && i + 9 <= total {
                    let n1 = i + 1;
                    let (l1, o1, sc1) = probe_one::<K>(
                        buf, ptr, total, n1, rep, tree, h3, h4, h8, use_h8, mask, k3, k4, k8,
                        sig_of, depth, ins_depth, cap,
                    );
                    inserted_to = n1;
                    if l1 >= 3 && sc1 > bsc + 4 {
                        i = n1;
                        best = l1;
                        boff = o1;
                        bsc = sc1;
                        if best < cap && i + 9 <= total {
                            let n2 = i + 1;
                            let (l2, o2, sc2) = probe_one::<K>(
                                buf,
                                ptr,
                                total,
                                n2,
                                rep,
                                tree,
                                h3,
                                h4,
                                h8,
                                use_h8,
                                mask,
                                k3,
                                k4,
                                k8,
                                sig_of,
                                depth.min(12),
                                ins_depth,
                                cap,
                            );
                            inserted_to = n2;
                            if l2 >= 3 && sc2 > bsc + 5 {
                                i = n2;
                                best = l2;
                                boff = o2;
                            }
                        }
                    } else if best < 12 && i + 10 <= total {
                        let n2 = i + 2;
                        let (l2, o2, sc2) = probe_one::<K>(
                            buf,
                            ptr,
                            total,
                            n2,
                            rep,
                            tree,
                            h3,
                            h4,
                            h8,
                            use_h8,
                            mask,
                            k3,
                            k4,
                            k8,
                            sig_of,
                            depth.min(12),
                            ins_depth,
                            cap,
                        );
                        inserted_to = n2;
                        if l2 >= 4 && sc2 > bsc + 9 {
                            i = n2;
                            best = l2;
                            boff = o2;
                        }
                    }
                }

                let mut pos = i - boff;
                while i > anchor && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                    i -= 1;
                    pos -= 1;
                    best += 1;
                }
                st.emit(s, anchor - prefix, i - prefix, best, boff);
                let end = i + best;
                let ins_start = (inserted_to + 1).max(i + 1);
                let mut ins_pos = |j: usize, with_bt: bool| {
                    if j < end && j + 8 <= total {
                        let wj = word(buf, j);
                        push2(unsafe { h3.get_unchecked_mut(k3(wj)) }, j as u32 + 1);
                        push4(
                            unsafe { h4.get_unchecked_mut(k4(wj)) },
                            (j as u32) | sig_of(wj),
                        );
                        if with_bt {
                            tree.insert_only_k::<K>(buf, j, ins_depth, cap);
                        }
                        if use_h8 {
                            unsafe { *h8.get_unchecked_mut(k8(wj)) = j as u32 + 1 };
                        }
                    }
                };
                // Dense `K`-byte BT insertion on first few bytes + stepped middle + tail!
                let head_end = (ins_start + if K == 6 { 3 } else { 2 }).min(end);
                for j in ins_start..head_end {
                    ins_pos(j, true);
                }
                if K == 6 && best >= 12 {
                    let mid_cap = (head_end + 16).min(end.saturating_sub(2));
                    let mut j = head_end + 1;
                    while j < mid_cap {
                        ins_pos(j, true);
                        j += 3;
                    }
                }
                if end > head_end {
                    ins_pos(end - 1, true);
                }
                i = end;
                anchor = end;
            }
            st.lits.extend_from_slice(&s[anchor - prefix..]);
            let per_page = if n >= 2 << 20 { 32_768 } else { 24_576 };
            let emode = if level <= 10 {
                1
            } else if n >= 512 << 10 {
                2
            } else {
                1
            };
            if paged
                && st.tag.len() >= 12_288
                && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
            {
                pages::encode_v2(&st, per_page, emode, try_ctx)
            } else if level <= 10 && n < 160 << 10 && st.lits.len() * 10 <= n * 6 {
                st.entropy = (0, 2);
                logoff::put(&st, 0, None, None, None)
            } else if n < 256 << 10 && n >= 24 << 10 {
                let mut fast_lits = Vec::new();
                ans::put_config(&st.lits, &mut fast_lits, 0.985, 0, (0, 2));
                logoff::put(&st, emode, Some(&fast_lits), None, None)
            } else {
                logoff::put(&st, emode, None, None, None)
            }
        },
    )
}

/// Cache-line-bucketed 2-step lazy matcher (L10..L12, minimum match length 3).
/// Replaces pointer-chasing binary trees with 4-slot `h4` (16B) + 8-slot `h7` (32B half cache-line)
/// salted-fingerprint buckets + `h3` + `rep[0..3]` + `rep0 +- 1` -> 18 candidates in 2 cache loads,
/// zero `memset` on table reuse, emitting Mode 41 v2 or Mode 44 (`min = 3`, true-LRU, `LOG_LEN`).
#[allow(dead_code)]
pub(crate) fn bucket_lazy(s: &[u8], level: u8, paged: bool, try_ctx: bool) -> Vec<u8> {
    bucket_lazy_seeded(s, 0, level, paged, try_ctx)
}
pub(crate) fn bucket_lazy_fast(s: &[u8], level: u8) -> Vec<u8> {
    if s.len() < 32 {
        return quick::<1>(s, false);
    }
    if s.len() <= crate::MAX_BLOCK {
        bucket_lazy_impl::<21, true>(s, 0, level, false, false)
    } else {
        bucket_lazy_impl::<25, true>(s, 0, level, false, false)
    }
}

pub(crate) fn bucket_lazy_seeded(
    s: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    let total = s.len();
    let n = total - prefix;
    if n < 32 {
        return quick::<1>(&s[prefix..], false);
    }
    if total <= crate::MAX_BLOCK {
        bucket_lazy_impl::<21, false>(s, prefix, level, paged, try_ctx)
    } else {
        bucket_lazy_impl::<25, false>(s, prefix, level, paged, try_ctx)
    }
}

fn bucket_lazy_impl<const PB: u32, const FAST_ENT: bool>(
    s: &[u8],
    prefix: usize,
    level: u8,
    paged: bool,
    try_ctx: bool,
) -> Vec<u8> {
    struct BucketScratch {
        h3: Vec<[u32; 2]>,
        h4: Vec<[u32; 4]>,
        h7: Vec<[u32; 16]>,
        h8: Vec<[u32; 4]>,
        salt: u32,
    }
    static BKT: crate::Pool<BucketScratch> = crate::Pool::new();
    BKT.with(
        || BucketScratch {
            h3: Vec::new(),
            h4: Vec::new(),
            h7: Vec::new(),
            h8: Vec::new(),
            salt: 0x517c_c1b7,
        },
        |sc| {
        let total = s.len();
        let n = total - prefix;
        let ptr = s.as_ptr();
        let mask: u32 = (1u32 << PB) - 1;

        let h3_bits: u32 = if total < 96 << 10 {
            11
        } else if total < 256 << 10 {
            12
        } else {
            13
        };
        let h4_bits: u32 = if total < 96 << 10 {
            12
        } else if total < 256 << 10 {
            13
        } else if level <= 10 {
            15
        } else {
            16
        };
        // Full 64-byte cache-line 16-slot `h7` (same memory footprint as 8-slot @ +1 bit, 2x history!).
        let h7_bits: u32 = if total < 96 << 10 {
            11
        } else if total < 256 << 10 {
            12
        } else if level <= 10 {
            14
        } else {
            15
        };
        let use_h8 = n >= 512 << 10;
        let h8_bits: u32 = 16;
        let h8_sz = if use_h8 { 1usize << h8_bits } else { 0 };

        let h3_sz = 1usize << h3_bits;
        let h4_sz = 1usize << h4_bits;
        let h7_sz = 1usize << h7_bits;
        if sc.h3.len() < h3_sz {
            sc.h3.resize(h3_sz, [0; 2]);
        }
        if sc.h4.len() < h4_sz {
            sc.h4.resize(h4_sz, [0; 4]);
        }
        if sc.h7.len() < h7_sz {
            sc.h7.resize(h7_sz, [0; 16]);
        }
        if sc.h8.len() < h8_sz {
            sc.h8.resize(h8_sz, [0; 4]);
        }
        sc.salt = sc.salt.wrapping_add(0x9e37_79b1);
        let salt = sc.salt;
        let h3 = &mut sc.h3[..h3_sz];
        h3.fill([0; 2]);
        let h4 = &mut sc.h4[..h4_sz];
        let h7 = &mut sc.h7[..h7_sz];
        let h8 = &mut sc.h8[..h8_sz];

        let k3 = |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
        let k4 = |w: u64| ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - h4_bits)) as usize;
        let k7 = |w: u64| ((w << 16).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - h7_bits)) as usize;
        let k8 = |w: u64| (w.wrapping_mul(0xa24baed4963ee407) >> (64 - h8_bits)) as usize;
        let sig_of = |w: u64| ((w as u32) ^ salt) << PB;
        let sig7_of = |w: u64| (((w as u32) ^ ((w >> 16) as u32)) ^ salt) << PB;

        #[inline(always)]
        fn push2(b: &mut [u32; 2], v: u32) {
            b[1] = b[0];
            b[0] = v;
        }
        #[inline(always)]
        fn push4(b: &mut [u32; 4], v: u32) {
            #[cfg(target_arch = "aarch64")]
            unsafe {
                use std::arch::aarch64::*;
                let p = b.as_mut_ptr();
                let q0 = vld1q_u32(p);
                vst1q_u32(p, vextq_u32::<3>(vdupq_n_u32(v), q0));
            }
            #[cfg(not(target_arch = "aarch64"))]
            {
                b[3] = b[2];
                b[2] = b[1];
                b[1] = b[0];
                b[0] = v;
            }
        }
        #[inline(always)]
        fn push16(b: &mut [u32; 16], v: u32) {
            #[cfg(target_arch = "aarch64")]
            unsafe {
                use std::arch::aarch64::*;
                let p = b.as_mut_ptr();
                let q0 = vld1q_u32(p);
                let q1 = vld1q_u32(p.add(4));
                let q2 = vld1q_u32(p.add(8));
                let q3 = vld1q_u32(p.add(12));
                vst1q_u32(p.add(12), vextq_u32::<3>(q2, q3));
                vst1q_u32(p.add(8), vextq_u32::<3>(q1, q2));
                vst1q_u32(p.add(4), vextq_u32::<3>(q0, q1));
                vst1q_u32(p, vextq_u32::<3>(vdupq_n_u32(v), q0));
            }
            #[cfg(not(target_arch = "aarch64"))]
            {
                let mut k = 15;
                while k > 0 {
                    b[k] = b[k - 1];
                    k -= 1;
                }
                b[0] = v;
            }
        }

        // Seed tables from prefix (for prefixframe Mode 52/53).
        if prefix > 0 {
            let mut j = 0usize;
            while j + 8 <= prefix {
                let wj = word(s, j);
                let slot = (j as u32) | sig_of(wj);
                let slot7 = (j as u32) | sig7_of(wj);
                push2(unsafe { h3.get_unchecked_mut(k3(wj)) }, j as u32 + 1);
                push4(unsafe { h4.get_unchecked_mut(k4(wj)) }, slot);
                push16(unsafe { h7.get_unchecked_mut(k7(wj)) }, slot7);
                if use_h8 {
                    push4(unsafe { h8.get_unchecked_mut(k8(wj)) }, slot);
                }
                j += 1;
            }
        }

        #[inline(always)]
        fn score(len: usize, off: usize, rep: [usize; 3]) -> isize {
            if len < 3 {
                return -1000;
            }
            if len == 3 && off > 4096 && off != rep[0] && off != rep[1] {
                return -1000;
            }
            if len == 4 && off > 524_288 && off != rep[0] && off != rep[1] {
                return -1000;
            }
            let ob = if off == rep[0] {
                2
            } else if off == rep[1] {
                4
            } else if off == rep[2] {
                5
            } else if off.wrapping_sub(rep[0]).wrapping_add(8) <= 16 {
                7
            } else {
                8 + (off.ilog2() as isize)
            };
            (len as isize) * 6 - ob
        }

        let fast_med = level <= 10 && n < 256 << 10;
        let h7_slots = if fast_med { 12usize } else { 16usize };
        let lazy_cap = if fast_med {
            36usize
        } else if level >= 12 {
            64usize
        } else {
            48usize
        };
        let probe_pos = |s: &[u8],
                         i: usize,
                         w: u64,
                         rep: [usize; 3],
                         h3: &[[u32; 2]],
                         h4: &[[u32; 4]],
                         h7: &[[u32; 16]],
                         h8: &[[u32; 4]],
                         use_delta: bool|
         -> (usize, usize, isize) {
            let sig = sig_of(w);
            let sig7 = sig7_of(w);
            let mut best = 0usize;
            let mut boff = 0usize;
            let mut bsc = -1000isize;
            let max_rem = (total - i).min(65535);

            // 1. Repeat offsets + optional rep0 +- 1 (0 extra bits!).
            let mut cands = [rep[0], rep[1], rep[2], 0, 0];
            let nc = if use_delta && !fast_med && rep[0] > 8 {
                cands[3] = rep[0] - 1;
                cands[4] = rep[0] + 1;
                5
            } else {
                3
            };
            for &r in &cands[..nc] {
                if r > 0 && r <= i {
                    let rw = unsafe { ptr.add(i - r).cast::<u64>().read_unaligned() }.to_le();
                    let diff = w ^ rw;
                    if (diff & 0x00ff_ffff) == 0 {
                        let rl = if diff != 0 {
                            (diff.trailing_zeros() / 8) as usize
                        } else {
                            (8 + common(s, i - r + 8, i + 8)).min(max_rem)
                        };
                        let sc = score(rl, r, rep);
                        if sc > bsc {
                            best = rl;
                            boff = r;
                            bsc = sc;
                        }
                    }
                }
            }

            // 2. Full 64B cache-line 16-slot `h7` with NEON 4-lane signature pre-filtering (~4 ns!).
            let b7 = unsafe { h7.get_unchecked(k7(w)) };
            #[cfg(target_arch = "aarch64")]
            {
                let mut hm: u32 = unsafe {
                    use std::arch::aarch64::*;
                    let p = b7.as_ptr();
                    let vs = vdupq_n_u32(sig7);
                    let vm = vdupq_n_u32(mask);
                    let bit = vld1q_u32([1u32, 2, 4, 8].as_ptr());
                    let c0 = vcleq_u32(veorq_u32(vld1q_u32(p), vs), vm);
                    let c1 = vcleq_u32(veorq_u32(vld1q_u32(p.add(4)), vs), vm);
                    let c2 = vcleq_u32(veorq_u32(vld1q_u32(p.add(8)), vs), vm);
                    let mut m = vaddvq_u32(vandq_u32(c0, bit))
                        | (vaddvq_u32(vandq_u32(c1, bit)) << 4)
                        | (vaddvq_u32(vandq_u32(c2, bit)) << 8);
                    if h7_slots > 12 {
                        let c3 = vcleq_u32(veorq_u32(vld1q_u32(p.add(12)), vs), vm);
                        m |= vaddvq_u32(vandq_u32(c3, bit)) << 12;
                    }
                    m
                };
                while hm != 0 {
                    let idx = hm.trailing_zeros() as usize;
                    hm &= hm - 1;
                    let slot = unsafe { *b7.get_unchecked(idx) };
                    let q = (slot & mask) as usize;
                    if q < i {
                        let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff as u32) == 0 {
                            let l = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(s, q + 8, i + 8)).min(max_rem)
                            };
                            let sc = score(l, i - q, rep);
                            if sc > bsc {
                                best = l;
                                boff = i - q;
                                bsc = sc;
                                if best >= lazy_cap {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            for &slot in &b7[..h7_slots] {
                if (slot ^ sig7) <= mask {
                    let q = (slot & mask) as usize;
                    if q < i {
                        let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                        let diff = w ^ rw;
                        if (diff as u32) == 0 {
                            let l = if diff != 0 {
                                (diff.trailing_zeros() / 8) as usize
                            } else {
                                (8 + common(s, q + 8, i + 8)).min(max_rem)
                            };
                            let sc = score(l, i - q, rep);
                            if sc > bsc {
                                best = l;
                                boff = i - q;
                                bsc = sc;
                                if best >= lazy_cap {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if use_h8 && best < lazy_cap {
                let b8 = unsafe { *h8.get_unchecked(k8(w)) };
                for &slot in &b8 {
                    if (slot ^ sig) <= mask {
                        let q = (slot & mask) as usize;
                        if q < i {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            if rw == w {
                                let l = (8 + common(s, q + 8, i + 8)).min(max_rem);
                                let sc = score(l, i - q, rep);
                                if sc > bsc {
                                    best = l;
                                    boff = i - q;
                                    bsc = sc;
                                }
                            }
                        }
                    }
                }
            }

            // 3. 4-slot short-match bucket `h4` (skip if already found >= 24-byte match).
            if best < 24 {
                let b4 = unsafe { *h4.get_unchecked(k4(w)) };
                for &slot in &b4 {
                    if (slot ^ sig) <= mask {
                        let q = (slot & mask) as usize;
                        if q < i {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            let diff = w ^ rw;
                            if (diff as u32) == 0 {
                                let l = if diff != 0 {
                                    (diff.trailing_zeros() / 8) as usize
                                } else {
                                    (8 + common(s, q + 8, i + 8)).min(max_rem)
                                };
                                let sc = score(l, i - q, rep);
                                if sc > bsc {
                                    best = l;
                                    boff = i - q;
                                    bsc = sc;
                                    if best >= 16 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 4. 2-slot 3-byte close match `h3` (only when no >= 4-byte match found yet).
            if best < 4 {
                let b3 = unsafe { *h3.get_unchecked(k3(w)) };
                for &p3 in &b3 {
                    if p3 != 0 {
                        let q = (p3 - 1) as usize;
                        if q < i && i - q <= 4096 {
                            let rw = unsafe { ptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                let sc = score(3, i - q, rep);
                                if sc > bsc {
                                    best = 3;
                                    boff = i - q;
                                    bsc = sc;
                                }
                            }
                        }
                    }
                }
            }
            (best, boff, bsc)
        };

        let mut st = Streams::sized(n);
        st.minimum = 3;
        st.lru = true;
        let mut i = prefix;
        let mut anchor = prefix;
        let mut miss = 0usize;
        let mut next_incomp = if n >= 2 << 20 { prefix } else { usize::MAX };

        while i + 8 <= total {
            if i >= next_incomp {
                if total - i >= 64 << 10 && chunk_incompressible(&s[i..i + (64 << 10)]) {
                    i += 64 << 10;
                    next_incomp = i;
                    continue;
                }
                next_incomp = i + (64 << 10);
            }

            let rep = st.rep;
            let w = word(s, i);
            let (mut best, mut boff, mut bsc) = probe_pos(s, i, w, rep, h3, h4, h7, h8, true);
            let slot0 = (i as u32) | sig_of(w);
            let slot7_0 = (i as u32) | sig7_of(w);
            unsafe {
                push2(h3.get_unchecked_mut(k3(w)), i as u32 + 1);
                push4(h4.get_unchecked_mut(k4(w)), slot0);
                push16(h7.get_unchecked_mut(k7(w)), slot7_0);
                if use_h8 {
                    push4(h8.get_unchecked_mut(k8(w)), slot0);
                }
            }

            if best < 3 {
                miss += 1;
                i += if miss >= 128 { 1 + (miss >> 7) } else { 1 };
                continue;
            }
            miss = 0;

            // 2-step lazy lookahead: check i+1, then i+2.
            let mut inserted_to = i;
            if best < lazy_cap && i + 9 <= total {
                let n1 = i + 1;
                let w1 = word(s, n1);
                let (l1, o1, sc1) = probe_pos(s, n1, w1, rep, h3, h4, h7, h8, true);
                if l1 >= 3 && sc1 > bsc + 4 {
                    let s1 = (n1 as u32) | sig_of(w1);
                    let s7_1 = (n1 as u32) | sig7_of(w1);
                    unsafe {
                        push2(h3.get_unchecked_mut(k3(w1)), n1 as u32 + 1);
                        push4(h4.get_unchecked_mut(k4(w1)), s1);
                        push16(h7.get_unchecked_mut(k7(w1)), s7_1);
                        if use_h8 {
                            push4(h8.get_unchecked_mut(k8(w1)), s1);
                        }
                    }
                    inserted_to = n1;
                    i = n1;
                    best = l1;
                    boff = o1;
                    bsc = sc1;
                    if best < lazy_cap && i + 9 <= total {
                        let n2 = i + 1;
                        let w2 = word(s, n2);
                        let (l2, o2, sc2) = probe_pos(s, n2, w2, rep, h3, h4, h7, h8, false);
                        if l2 >= 3 && sc2 > bsc + 5 {
                            let s2 = (n2 as u32) | sig_of(w2);
                            let s7_2 = (n2 as u32) | sig7_of(w2);
                            unsafe {
                                push2(h3.get_unchecked_mut(k3(w2)), n2 as u32 + 1);
                                push4(h4.get_unchecked_mut(k4(w2)), s2);
                                push16(h7.get_unchecked_mut(k7(w2)), s7_2);
                                if use_h8 {
                                    push4(h8.get_unchecked_mut(k8(w2)), s2);
                                }
                            }
                            inserted_to = n2;
                            i = n2;
                            best = l2;
                            boff = o2;
                        }
                    }
                } else if best < (if level <= 10 { 12 } else { 16 }) && i + 10 <= total {
                    let n2 = i + 2;
                    let w2 = word(s, n2);
                    let (l2, o2, sc2) = probe_pos(s, n2, w2, rep, h3, h4, h7, h8, false);
                    if l2 >= 4 && sc2 > bsc + 9 {
                        for j in [i + 1, n2] {
                            let wj = word(s, j);
                            let sj = (j as u32) | sig_of(wj);
                            let s7j = (j as u32) | sig7_of(wj);
                            unsafe {
                                push2(h3.get_unchecked_mut(k3(wj)), j as u32 + 1);
                                push4(h4.get_unchecked_mut(k4(wj)), sj);
                                push16(h7.get_unchecked_mut(k7(wj)), s7j);
                                if use_h8 {
                                    push4(h8.get_unchecked_mut(k8(wj)), sj);
                                }
                            }
                        }
                        inserted_to = n2;
                        i = n2;
                        best = l2;
                        boff = o2;
                    }
                }
            }

            let mut pos = i - boff;
            while i > anchor && pos > 0 && unsafe { *ptr.add(i - 1) == *ptr.add(pos - 1) } {
                i -= 1;
                pos -= 1;
                best += 1;
            }
            st.emit(s, anchor, i, best, boff);
            let end = i + best;
            let ins_start = (inserted_to + 1).max(i + 1);
            let mut insert_at = |j: usize, with_h3: bool, with_h4: bool| {
                if j < end && j + 8 <= total {
                    let wj = word(s, j);
                    let sj = (j as u32) | sig_of(wj);
                    let s7j = (j as u32) | sig7_of(wj);
                    unsafe {
                        if with_h3 {
                            push2(h3.get_unchecked_mut(k3(wj)), j as u32 + 1);
                        }
                        if with_h4 {
                            push4(h4.get_unchecked_mut(k4(wj)), sj);
                        }
                        push16(h7.get_unchecked_mut(k7(wj)), s7j);
                        if use_h8 {
                            push4(h8.get_unchecked_mut(k8(wj)), sj);
                        }
                    }
                }
            };
            if fast_med {
                let head_end = (ins_start + 10).min(end);
                for j in ins_start..head_end {
                    insert_at(j, j < ins_start + 2, j < ins_start + 4);
                }
                if end > head_end {
                    insert_at(end - 1, true, true);
                }
            } else {
                let head_end = (ins_start + 4).min(end);
                for j in ins_start..head_end {
                    insert_at(j, true, true);
                }
                if best >= 12 {
                    let mid_span = if n >= 512 << 10 { 24 } else { 16 };
                    let mid_cap = (head_end + mid_span).min(end.saturating_sub(2));
                    let mut j = head_end + 1;
                    while j < mid_cap {
                        insert_at(j, false, false);
                        j += 2;
                    }
                }
                if end >= 2 {
                    let t0 = (end - 2).max(head_end);
                    for j in t0..end {
                        insert_at(j, true, true);
                    }
                }
            }
            i = end;
            anchor = end;
        }
        st.lits.extend_from_slice(&s[anchor..]);
        if FAST_ENT {
            st.entropy = (0, 2);
            return logoff::put(&st, 0, None, None, None);
        }
        let per_page = if n >= 2 << 20 { 32_768 } else { 24_576 };
        let emode = if level <= 10 { 1 } else if n >= 512 << 10 { 2 } else { 1 };
        if paged
            && st.tag.len() >= 12_288
            && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
        {
            pages::encode_v2(&st, per_page, emode, try_ctx)
        } else if level <= 10 && n < 160 << 10 && st.lits.len() * 10 <= n * 6 {
            st.entropy = (0, 2);
            logoff::put(&st, 0, None, None, None)
        } else if n < 256 << 10 && n >= 24 << 10 {
            let mut fast_lits = Vec::new();
            ans::put_config(&st.lits, &mut fast_lits, 0.985, 0, (0, 2));
            logoff::put(&st, emode, Some(&fast_lits), None, None)
        } else {
            logoff::put(&st, emode, None, None, None)
        }
    })
}
pub fn encode_level<const ARCHIVE: bool>(s: &[u8], level: u8) -> Vec<u8> {
    match level {
        1 => quick::<1>(s, ARCHIVE),
        2 => quick::<2>(s, ARCHIVE),
        3 => encode::<ARCHIVE>(s),
        4 if !ARCHIVE => legacy::<false, 17, 17, false, 0>(s),
        _ => dense::<false>(s, level, ARCHIVE),
    }
}
fn quick<const Q: u8>(s: &[u8], archive: bool) -> Vec<u8> {
    quick_core::<Q>(s, archive)
}
fn quick_core<const Q: u8>(s: &[u8], archive: bool) -> Vec<u8> {
    if Q == 1 {
        #[cfg(target_arch = "aarch64")]
        if s.len() <= crate::MAX_BLOCK {
            return if archive {
                emitoffset::archive(s)
            } else {
                emitoffset::text(s)
            };
        }
        return quicktwo::encode(s, archive);
    }
    quick_impl::<Q, 15, false, 2>(s, archive)
}

pub(crate) fn quick_impl<const Q: u8, const B: u32, const LAZY: bool, const TAIL: usize>(
    s: &[u8],
    archive: bool,
) -> Vec<u8> {
    #[inline(always)]
    fn key<const Q: u8, const B: u32>(w: u64) -> usize {
        let (shift, mul) = if Q == 1 {
            (24, 0x9e3779b97f4a7c15)
        } else {
            (8, 0xcf1bbcdcb7a56463)
        };
        ((w << shift).wrapping_mul(mul) >> (64 - B)) as usize
    }
    #[inline(always)]
    fn sk<const B: u32>(w: u64) -> usize {
        ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - B)) as usize
    }
    let mut tab = vec![0u32; 1 << B];
    let mut short = if Q == 2 { vec![0u32; 1 << B] } else { vec![] };
    let mut streams = Streams::sized(s.len());
    let mut i = 0;
    let mut anchor = 0;
    while i + 8 <= s.len() {
        let w = word(s, i);
        let k = hashes(w);
        let sig = k.sig;
        let idx = key::<Q, B>(w);
        let prev = std::mem::replace(&mut tab[idx], sig | i as u32);
        let (mut len, mut pos) = probe(s, i, w, prev, sig);
        if Q == 2 {
            let old = std::mem::replace(&mut short[sk::<B>(w)], sig | i as u32);
            let (l, p) = probe(s, i, w, old, sig);
            if l > len {
                (len, pos) = (l, p);
            }
        }
        if len < 4 || (len == 4 && i - pos > 12_000) {
            i += 1;
            continue;
        }
        if LAZY && len < 20 && i + 9 <= s.len() {
            let w1 = word(s, i + 1);
            let sig = hashes(w1).sig;
            let (l, p) = probe(s, i + 1, w1, tab[key::<Q, B>(w1)], sig);
            if l > len {
                i += 1;
                len = l;
                pos = p;
            }
        }
        let off = i - pos;
        while i > anchor && pos > 0 && s[i - 1] == s[pos - 1] {
            i -= 1;
            pos -= 1;
            len += 1;
        }
        streams.emit(s, anchor, i, len, off);
        i += len;
        anchor = i;
        for j in i.saturating_sub(TAIL)..i {
            if j + 8 <= s.len() {
                let w = word(s, j);
                let k = hashes(w);
                let idx = key::<Q, B>(w);
                tab[idx] = k.sig | j as u32;
                if Q == 2 {
                    short[sk::<B>(w)] = k.sig | j as u32;
                }
            }
        }
    }
    streams.finish(s, anchor, archive)
}

// Chained searches use two prefix lengths. Long keys reach older phrases
// without walking all the nearby short-prefix collisions.
struct Search<'a> {
    s: &'a [u8],
    head: Vec<u32>,
    long: Vec<u32>,
    prev: Vec<u32>,
    back: Vec<u32>,
    bits: usize,
    depth: usize,
    nice: usize,
}
impl<'a> Search<'a> {
    fn new(s: &'a [u8], level: u8) -> Self {
        let bits = if level < 7 {
            16
        } else if level < 12 {
            17
        } else {
            18
        };
        let depth = [
            2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 40, 48, 64, 80, 96, 128, 160,
        ][(level - 4) as usize];
        Self {
            s,
            head: vec![0; 1 << bits],
            long: vec![0; 1 << bits],
            prev: vec![0; s.len()],
            back: vec![0; s.len()],
            bits,
            depth,
            nice: 24 + level as usize * 3,
        }
    }
    #[inline(always)]
    fn keys(&self, w: u64) -> (usize, usize) {
        (
            ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - self.bits)) as usize,
            ((w << 8).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - self.bits)) as usize,
        )
    }
    #[inline(always)]
    fn add(&mut self, i: usize) {
        let (a, b) = self.keys(word(self.s, i));
        self.prev[i] = std::mem::replace(&mut self.head[a], i as u32 + 1);
        self.back[i] = std::mem::replace(&mut self.long[b], i as u32 + 1);
    }
    #[inline]
    fn find(&self, i: usize) -> (usize, usize) {
        let s = self.s;
        let w = word(s, i);
        let (a, b) = self.keys(w);
        let mut best = 3usize;
        let mut pos = i;
        let mut score = 0isize;
        for (mut next, chain, limit) in [
            (self.long[b], &self.back, self.depth.div_ceil(2)),
            (self.head[a], &self.prev, self.depth),
        ] {
            for _ in 0..limit {
                if next == 0 {
                    break;
                }
                let j = (next - 1) as usize;
                if i + best < s.len() && s[j + best] == s[i + best] {
                    let x = w ^ word(s, j);
                    let len = if x == 0 {
                        8 + common(s, j + 8, i + 8)
                    } else {
                        x.trailing_zeros() as usize / 8
                    };
                    if len >= 4 {
                        let v = (len as isize) * 6 - (i - j).ilog2() as isize;
                        if v > score {
                            best = len;
                            pos = j;
                            score = v;
                            if best >= self.nice {
                                return (best, pos);
                            }
                        }
                    }
                }
                next = chain[j];
            }
        }
        if pos == i { (0, i) } else { (best, pos) }
    }
}
pub(crate) fn dense<const TIGHT: bool>(s: &[u8], level: u8, archive: bool) -> Vec<u8> {
    let mut search = Search::new(s, level);
    let mut streams = Streams::sized(s.len());
    let use_logoff = !archive && level >= 8;
    streams.lru = use_logoff;
    let mut anchor = 0;
    let mut i = 0;
    let mut indexed = 0;
    while i + 8 <= s.len() {
        while indexed < i {
            search.add(indexed);
            indexed += 1;
        }
        let (mut len, mut pos) = search.find(i);
        if len < 4 {
            i += 1;
            continue;
        }
        let mut score = 6 * len as isize - (i - pos).ilog2() as isize;
        let ahead = if level < 6 {
            1
        } else if level <= 10 {
            1
        } else if level < 12 {
            2
        } else {
            3
        };
        let base = i;
        if len < search.nice {
            for k in 1..=ahead {
                let at = base + k;
                if at + 8 > s.len() {
                    break;
                }
                while indexed < at {
                    search.add(indexed);
                    indexed += 1;
                }
                let (l, p) = search.find(at);
                if l < 4 {
                    continue;
                }
                let value = (l as isize - k as isize) * 6 - (at - p).ilog2() as isize;
                if value > score {
                    score = value;
                    i = at;
                    len = l;
                    pos = p;
                }
            }
        }
        let off = i - pos;
        while i > anchor && pos > 0 && s[i - 1] == s[pos - 1] {
            i -= 1;
            pos -= 1;
            len += 1;
        }
        streams.emit(s, anchor, i, len, off);
        i += len;
        anchor = i;
    }
    if use_logoff {
        streams.lits.extend_from_slice(&s[anchor..]);
        logoff::put(&streams, if TIGHT { 1 } else { 0 }, None, None, None)
    } else {
        streams.finish_policy(s, anchor, archive, TIGHT)
    }
}
pub(super) const SHUF: [[u8; 16]; 17] = {
    let mut v = [[0; 16]; 17];
    let mut l = 0;
    while l < 17 {
        let mut j = 0;
        while j < 16 {
            v[l][j] = if j < l { j as u8 } else { (16 + j - l) as u8 };
            j += 1
        }
        l += 1
    }
    v
};
const BATCH: usize = 64;

const BOOK_BIT: u32 = 1 << 31;
#[derive(Clone)]
pub(super) struct Fields {
    src: [u32; BATCH],
    dst: [u32; BATCH],
    lit: [u32; BATCH],
    ll: [u32; BATCH],
    ml: [u32; BATCH],
}
impl Fields {
    fn new() -> Self {
        Self {
            src: [0; BATCH],
            dst: [0; BATCH],
            lit: [0; BATCH],
            ll: [0; BATCH],
            ml: [0; BATCH],
        }
    }
}
#[cfg(target_arch = "aarch64")]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn prep16_prefix<const MIN: usize, const RESOLVE_SPECIAL: bool>(
    f: &mut Fields,
    k: usize,
    t: *const u8,
    o: *const u8,
    abs: &mut [u32; BATCH + 3],
    read_len: &mut impl FnMut() -> Result<usize>,
    at: &mut usize,
    lit: &mut usize,
    n: usize,
    plen: u32,
) -> Result<()> {
    use std::arch::aarch64::*;
    unsafe {
        let t0 = vld1q_u8(t);
        let lm = vshrq_n_u8::<4>(t0);
        let mm = vandq_u8(t0, vdupq_n_u8(15));
        let big = vceqq_u8(vmaxq_u8(lm, mm), vdupq_n_u8(15));
        let mask = |v| {
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                v,
            )))) & 0x1111111111111111
        };
        if RESOLVE_SPECIAL {
            let o0 = vld1q_u8(o);
            let special = vcltq_u8(o0, vdupq_n_u8(20));
            let mut m = mask(special);
            while m != 0 {
                let j = k + 3 + (m.trailing_zeros() / 4) as usize;
                m &= m - 1;
                let c = abs[j];
                abs[j] = if c < 3 {
                    abs[j - 1 - c as usize]
                } else {
                    abs[j - 1].wrapping_add(c).wrapping_sub(11)
                };
            }
        }
        macro_rules! widen_keep {
            ($v:expr, $dst:expr) => {{
                let lo = vmovl_u8(vget_low_u8($v));
                let hi = vmovl_high_u8($v);
                let r0 = vmovl_u16(vget_low_u16(lo));
                let r1 = vmovl_high_u16(lo);
                let r2 = vmovl_u16(vget_low_u16(hi));
                let r3 = vmovl_high_u16(hi);
                let ptr = $dst;
                vst1q_u32(ptr, r0);
                vst1q_u32(ptr.add(4), r1);
                vst1q_u32(ptr.add(8), r2);
                vst1q_u32(ptr.add(12), r3);
                [r0, r1, r2, r3]
            }};
        }
        let mut ll_v = widen_keep!(lm, f.ll.as_mut_ptr().add(k));
        let mut ml_v = widen_keep!(
            vaddq_u8(mm, vdupq_n_u8(MIN as u8)),
            f.ml.as_mut_ptr().add(k)
        );
        let mut m = mask(big);
        if m != 0 {
            let mut touched = 0u32;
            while m != 0 {
                let off_j = (m.trailing_zeros() / 4) as usize;
                let j = k + off_j;
                m &= m - 1;
                touched |= 1u32 << (off_j >> 2);
                if f.ll[j] == 15 {
                    let e = read_len()?;
                    if e > n {
                        return Err(bad());
                    }
                    f.ll[j] += e as u32;
                }
                if f.ml[j] == (15 + MIN) as u32 {
                    let e = read_len()?;
                    if e > n {
                        return Err(bad());
                    }
                    f.ml[j] += e as u32;
                }
            }
            for q in 0..4 {
                if (touched & (1u32 << q)) != 0 {
                    ll_v[q] = vld1q_u32(f.ll.as_ptr().add(k + (q << 2)));
                    ml_v[q] = vld1q_u32(f.ml.as_ptr().add(k + (q << 2)));
                }
            }
        }
        let z = vdupq_n_u32(0);
        let pv = vdupq_n_u32(plen);
        let bbit = vdupq_n_u32(BOOK_BIT);
        let mut dest = vdupq_n_u32(*at as u32);
        let mut lp = vdupq_n_u32(*lit as u32);
        let mut invalid = z;
        macro_rules! prefix_sum {
            ($v:expr) => {{
                let v = $v;
                let v = vaddq_u32(v, vextq_u32::<3>(z, v));
                vaddq_u32(v, vextq_u32::<2>(z, v))
            }};
        }
        for q in 0..4 {
            let h = k + (q << 2);
            let ll = ll_v[q];
            let ml = ml_v[q];
            let end = vaddq_u32(dest, prefix_sum!(vaddq_u32(ll, ml)));
            dest = vdupq_laneq_u32::<3>(end);
            let d = vsubq_u32(end, ml);
            let le = vaddq_u32(lp, prefix_sum!(ll));
            lp = vdupq_laneq_u32::<3>(le);
            let off = vsubq_u32(vld1q_u32(abs.as_ptr().add(h + 3)), vdupq_n_u32(19));
            let in_dst = vcleq_u32(off, d);
            let p_end = vaddq_u32(d, pv);
            invalid = vorrq_u32(invalid, vorrq_u32(vcgtq_u32(off, p_end), vceqq_u32(off, z)));
            let p_src = vorrq_u32(vsubq_u32(p_end, off), bbit);
            let source = vbslq_u32(in_dst, vsubq_u32(d, off), p_src);
            vst1q_u32(f.src.as_mut_ptr().add(h), source);
            vst1q_u32(f.dst.as_mut_ptr().add(h), d);
            vst1q_u32(f.lit.as_mut_ptr().add(h), vsubq_u32(le, ll));
        }
        *at = vgetq_lane_u32::<0>(dest) as usize;
        *lit = vgetq_lane_u32::<0>(lp) as usize;
        if vmaxvq_u32(invalid) != 0 || *at > n {
            return Err(bad());
        }
        Ok(())
    }
}

#[cfg(target_arch = "aarch64")]
#[inline(always)]
#[allow(clippy::too_many_arguments)] // Hot loop over separate, bounded wire streams.
unsafe fn prep16<const MIN: usize, const BOOK: bool, const RESOLVE_SPECIAL: bool>(
    f: &mut Fields,
    k: usize,
    t: *const u8,
    o: *const u8,
    abs: &mut [u32; BATCH + 3],
    read_len: &mut impl FnMut() -> Result<usize>,
    at: &mut usize,
    lit: &mut usize,
    n: usize,
    book_base: u32,
    entries: u32,
) -> Result<()> {
    use std::arch::aarch64::*;
    unsafe {
        let t0 = vld1q_u8(t);
        let lm = vshrq_n_u8::<4>(t0);
        let mm = vandq_u8(t0, vdupq_n_u8(15));
        let big = vceqq_u8(vmaxq_u8(lm, mm), vdupq_n_u8(15));
        let mask = |v| {
            vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                v,
            )))) & 0x1111111111111111
        };
        if RESOLVE_SPECIAL {
            let o0 = vld1q_u8(o);
            let special = vcltq_u8(o0, vdupq_n_u8(20));
            let mut m = mask(special);
            while m != 0 {
                let j = k + 3 + (m.trailing_zeros() / 4) as usize;
                m &= m - 1;
                let c = abs[j];
                abs[j] = if c < 3 {
                    abs[j - 1 - c as usize]
                } else {
                    abs[j - 1].wrapping_add(c).wrapping_sub(11)
                };
            }
        }
        macro_rules! widen_keep {
            ($v:expr, $dst:expr) => {{
                let lo = vmovl_u8(vget_low_u8($v));
                let hi = vmovl_high_u8($v);
                let r0 = vmovl_u16(vget_low_u16(lo));
                let r1 = vmovl_high_u16(lo);
                let r2 = vmovl_u16(vget_low_u16(hi));
                let r3 = vmovl_high_u16(hi);
                let ptr = $dst;
                vst1q_u32(ptr, r0);
                vst1q_u32(ptr.add(4), r1);
                vst1q_u32(ptr.add(8), r2);
                vst1q_u32(ptr.add(12), r3);
                [r0, r1, r2, r3]
            }};
        }
        let mut ll_v = widen_keep!(lm, f.ll.as_mut_ptr().add(k));
        let mut ml_v = widen_keep!(
            vaddq_u8(mm, vdupq_n_u8(MIN as u8)),
            f.ml.as_mut_ptr().add(k)
        );
        let mut m = mask(big);
        if m != 0 {
            let mut touched = 0u32;
            while m != 0 {
                let off_j = (m.trailing_zeros() / 4) as usize;
                let j = k + off_j;
                m &= m - 1;
                touched |= 1u32 << (off_j >> 2);
                if f.ll[j] == 15 {
                    let e = read_len()?;
                    if e > n {
                        return Err(bad());
                    }
                    f.ll[j] += e as u32;
                }
                if f.ml[j] == (15 + MIN) as u32 {
                    let e = read_len()?;
                    if e > n {
                        return Err(bad());
                    }
                    f.ml[j] += e as u32;
                }
            }
            for q in 0..4 {
                if (touched & (1u32 << q)) != 0 {
                    ll_v[q] = vld1q_u32(f.ll.as_ptr().add(k + (q << 2)));
                    ml_v[q] = vld1q_u32(f.ml.as_ptr().add(k + (q << 2)));
                }
            }
        }
        let z = vdupq_n_u32(0);
        let mut dest = vdupq_n_u32(*at as u32);
        let mut lp = vdupq_n_u32(*lit as u32);
        let mut invalid = z;
        macro_rules! prefix {
            ($v:expr) => {{
                let v = $v;
                let v = vaddq_u32(v, vextq_u32::<3>(z, v));
                vaddq_u32(v, vextq_u32::<2>(z, v))
            }};
        }
        for q in 0..4 {
            let h = k + (q << 2);
            let ll = ll_v[q];
            let ml = ml_v[q];
            let end = vaddq_u32(dest, prefix!(vaddq_u32(ll, ml)));
            dest = vdupq_laneq_u32::<3>(end);
            let d = vsubq_u32(end, ml);
            let le = vaddq_u32(lp, prefix!(ll));
            lp = vdupq_laneq_u32::<3>(le);
            let off = vsubq_u32(vld1q_u32(abs.as_ptr().add(h + 3)), vdupq_n_u32(19));
            let source = if BOOK {
                let id = vsubq_u32(off, vdupq_n_u32(book_base));
                let in_book = vcltq_u32(id, vdupq_n_u32(entries));
                let shift = vandq_u32(
                    vcgeq_u32(off, vdupq_n_u32(book_base + entries)),
                    vdupq_n_u32(entries),
                );
                let back = vsubq_u32(off, shift);
                let range = vbslq_u32(in_book, vcgtq_u32(ml, vdupq_n_u32(16)), vcgtq_u32(back, d));
                invalid = vorrq_u32(invalid, vorrq_u32(range, vceqq_u32(off, z)));
                vbslq_u32(
                    in_book,
                    vorrq_u32(vshlq_n_u32::<4>(id), vdupq_n_u32(BOOK_BIT)),
                    vsubq_u32(d, back),
                )
            } else {
                invalid = vorrq_u32(invalid, vorrq_u32(vcgtq_u32(off, d), vceqq_u32(off, z)));
                vsubq_u32(d, off)
            };
            vst1q_u32(f.src.as_mut_ptr().add(h), source);
            vst1q_u32(f.dst.as_mut_ptr().add(h), d);
            vst1q_u32(f.lit.as_mut_ptr().add(h), vsubq_u32(le, ll));
        }
        *at = vgetq_lane_u32::<0>(dest) as usize;
        *lit = vgetq_lane_u32::<0>(lp) as usize;
        if vmaxvq_u32(invalid) != 0 || *at > n {
            return Err(bad());
        }
        Ok(())
    }
}
#[inline(always)]
pub(crate) unsafe fn copy16(s: *const u8, d: *mut u8) {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        use std::arch::aarch64::*;
        vst1q_u8(d, vld1q_u8(s))
    }
    #[cfg(not(target_arch = "aarch64"))]
    unsafe {
        std::ptr::copy(s, d, 16)
    }
}
#[inline(never)]
pub(super) unsafe fn long_literals(s: *const u8, d: *mut u8, n: usize) {
    unsafe { std::ptr::copy_nonoverlapping(s, d, n) }
}
#[inline(never)]
pub(crate) unsafe fn long_match(d: *mut u8, off: usize, ml: usize) {
    unsafe { copy_match(d, off, ml) }
}
#[inline(always)]
unsafe fn copy_match(d: *mut u8, off: usize, ml: usize) {
    use std::ptr::copy_nonoverlapping as cp;
    // Precondition: off <= produced; room for ml+16 bytes beyond d.
    unsafe {
        let s = d.sub(off);
        #[cfg(target_arch = "aarch64")]
        if off <= 16 {
            use std::arch::aarch64::*;
            const IX: [[u8; 16]; 17] = {
                let mut t = [[0; 16]; 17];
                let mut i = 1;
                while i <= 16 {
                    let mut j = 0;
                    while j < 16 {
                        t[i][j] = (j % i) as u8;
                        j += 1
                    }
                    i += 1
                }
                t
            };
            const STEP: [usize; 17] = [
                0, 16, 16, 15, 16, 15, 12, 14, 16, 9, 10, 11, 12, 13, 14, 15, 16,
            ];
            if off == 1 {
                if ml >= 64 {
                    std::ptr::write_bytes(d, *s, ml);
                    return;
                }
                let v = vdupq_n_u8(*s);
                let mut a = 0;
                while a < ml {
                    vst1q_u8(d.add(a), v);
                    a += 16;
                }
                return;
            }
            let v = vqtbl1q_u8(vld1q_u8(s), vld1q_u8(IX[off].as_ptr()));
            let mut a = 0;
            while a < ml {
                vst1q_u8(d.add(a), v);
                a += STEP[off]
            }
            return;
        }
        if off >= 16 {
            let mut k = 0;
            if off >= 64 && ml >= 128 {
                while k + 64 <= ml {
                    cp(s.add(k), d.add(k), 64);
                    k += 64
                }
            }
            while k < ml {
                cp(s.add(k), d.add(k), 16);
                k += 16
            }
        } else if off == 1 {
            std::ptr::write_bytes(d, *s, ml)
        } else {
            cp(s, d, off);
            let mut k = off;
            while k < ml {
                let step = k.min(ml - k);
                cp(d, d.add(k), step);
                k += step
            }
        }
    }
}
// Expand sixteen variable-width offsets without a branch for each width.
// Prefix sums give each lane its index in the two compact byte streams.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
#[cfg(test)]
unsafe fn expand16<const FAR: bool>(
    c: *const u8,
    l: *const u8,
    m: *const u8,
    d: *mut u32,
    far: &mut &[u8],
    n: usize,
) -> Result<(usize, usize)> {
    unsafe { expand_book16::<FAR, false>(c, l, m, d, far, n, BookTags::default()) }
}
#[derive(Clone, Copy, Default)]
pub(crate) struct BookTags {
    direct: u8,
    ext: u8,
}
impl BookTags {
    pub(crate) fn direct_id(self, c: u8) -> bool {
        (self.direct..84).contains(&c)
    }
    pub(crate) fn extra_id(self, c: u8) -> bool {
        (self.ext..212).contains(&c)
    }
    fn mapped(self, c: u8, original: u32) -> u32 {
        if self.direct_id(c) {
            (1 << 28) + ((self.ext as u32 - 85) << 8) + c.wrapping_sub(84) as u32
        } else if self.extra_id(c) {
            (1 << 28) + original
        } else {
            original
        }
    }
}
#[cfg(target_arch = "aarch64")]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn expand_book16<const FAR: bool, const TAGGED: bool>(
    c: *const u8,
    l: *const u8,
    m: *const u8,
    d: *mut u32,
    far: &mut &[u8],
    n: usize,
    codes: BookTags,
) -> Result<(usize, usize)> {
    use std::arch::aarch64::*;
    unsafe {
        let z = vdupq_n_u8(0);
        let c = vld1q_u8(c);
        let med = vcgeq_u8(c, vdupq_n_u8(84));
        let long = vcgeq_u8(c, vdupq_n_u8(212));
        macro_rules! scan {
            ($mask:expr) => {{
                let mut v = vshrq_n_u8::<7>($mask);
                v = vaddq_u8(v, vextq_u8::<15>(z, v));
                v = vaddq_u8(v, vextq_u8::<14>(z, v));
                v = vaddq_u8(v, vextq_u8::<12>(z, v));
                vaddq_u8(v, vextq_u8::<8>(z, v))
            }};
        }
        let a = scan!(med);
        let b = scan!(long);
        let ls = vqtbl1q_u8(vld1q_u8(l), vsubq_u8(a, vdupq_n_u8(1)));
        let ms = vqtbl1q_u8(vld1q_u8(m), vsubq_u8(b, vdupq_n_u8(1)));
        let x = vbslq_u8(med, ls, c);
        let y = vbslq_u8(long, ms, vandq_u8(med, vsubq_u8(c, vdupq_n_u8(84))));
        let mut h = vandq_u8(long, vsubq_u8(c, vdupq_n_u8(212)));
        // Most escape payloads fit one byte. Gather up to sixteen in one
        // instruction; entries that might be multibyte retain the scalar
        // varint path. Zero-mask lanes must not consume an escape byte.
        let mut sparse = 0;
        if FAR {
            let mask = vceqq_u8(c, vdupq_n_u8(255));
            sparse = vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(
                vreinterpretq_u16_u8(mask),
            ))) & 0x1111111111111111;
            if sparse != 0 && far.len() >= 16 {
                let v = vld1q_u8(far.as_ptr());
                if vmaxvq_u8(v) < 128 {
                    let sum = scan!(mask);
                    let extra = vandq_u8(mask, vqtbl1q_u8(v, vsubq_u8(sum, vdupq_n_u8(1))));
                    if n >> 16 < 128 && vmaxvq_u8(extra) as usize > n >> 16 {
                        return Err(bad());
                    }
                    h = vaddq_u8(h, extra);
                    *far = &far[vgetq_lane_u8::<15>(sum) as usize..];
                    sparse = 0;
                }
            }
        }
        if TAGGED {
            let direct = vandq_u8(
                vcgeq_u8(c, vdupq_n_u8(codes.direct)),
                vcltq_u8(c, vdupq_n_u8(84)),
            );
            let ext = vandq_u8(
                vcgeq_u8(c, vdupq_n_u8(codes.ext)),
                vcltq_u8(c, vdupq_n_u8(212)),
            );
            let x = vbslq_u8(direct, vsubq_u8(c, vdupq_n_u8(84)), x);
            let y = vbslq_u8(direct, vdupq_n_u8(codes.ext - 85), y);
            let flag = vandq_u8(vorrq_u8(direct, ext), vdupq_n_u8(16));
            vst4q_u8(d.cast(), uint8x16x4_t(x, y, h, flag));
        } else {
            vst4q_u8(d.cast(), uint8x16x4_t(x, y, h, z));
        }
        while sparse != 0 {
            let j = (sparse.trailing_zeros() / 4) as usize;
            sparse &= sparse - 1;
            let extra = match far.split_first() {
                Some((&x, rest)) if x < 128 => {
                    *far = rest;
                    x as usize
                }
                _ => lenin(far)?,
            };
            if extra > n >> 16 {
                return Err(bad());
            }
            *d.add(j) += (extra as u32) << 16;
        }
        Ok((
            vgetq_lane_u8::<15>(a) as usize,
            vgetq_lane_u8::<15>(b) as usize,
        ))
    }
}
fn leaf_get<'a, const LEAF: bool>(
    p: &mut &'a [u8],
    n: usize,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    if LEAF && !matches!(p.get(4), Some(0 | 1 | 2 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11)) {
        return Err(bad());
    }
    ans::get(p, n)
}
pub fn decode(p: &[u8], dst: &mut [u8]) -> Result<()> {
    decode_impl::<false>(p, dst)
}
pub fn decode_impl<const EXTENDED: bool>(p: &[u8], dst: &mut [u8]) -> Result<()> {
    decode_min::<EXTENDED, 4>(p, dst)
}
pub fn decode_min<const EXTENDED: bool, const MIN: usize>(p: &[u8], dst: &mut [u8]) -> Result<()> {
    decode_core::<EXTENDED, MIN, false, false>(p, dst, &[])
}
pub(crate) fn decode_core<
    const EXTENDED: bool,
    const MIN: usize,
    const EXTERNAL: bool,
    const LEAF: bool,
>(
    p: &[u8],
    dst: &mut [u8],
    external: &[u8],
) -> Result<()> {
    decode_books::<EXTENDED, MIN, EXTERNAL, LEAF, false, false>(
        p,
        dst,
        external,
        &[],
        0,
        BookTags::default(),
    )
}
pub(crate) fn decode_books<
    const EXTENDED: bool,
    const MIN: usize,
    const EXTERNAL: bool,
    const LEAF: bool,
    const BOOK: bool,
    const TAGGED: bool,
>(
    p: &[u8],
    dst: &mut [u8],
    external: &[u8],
    book: &[[u8; 16]],
    book_base: u32,
    codes: BookTags,
) -> Result<()> {
    from_page::<EXTENDED, MIN, EXTERNAL, LEAF, BOOK, TAGGED, false, false>(
        p,
        dst,
        external,
        book,
        book_base,
        codes,
        &mut pages::Cursor::default(),
        [0; 3],
    )
}
#[derive(Clone, Copy, Default)]
pub(super) struct Ready {
    start: usize,
    lstart: usize,
    at: usize,
    lit: usize,
    count: usize,
}
#[inline(always)]
pub(super) fn restore_ready_prefix(
    dst: &mut [u8],
    lits: &[u8],
    prefix: &[u8],
    f: &Fields,
    run: Ready,
    early: bool,
    prefetch: bool,
) {
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (early, prefetch);
    let n = dst.len();
    let plen = prefix.len();
    let Ready {
        start,
        lstart,
        at,
        lit,
        ..
    } = run;
    if at + 32 <= n && lit + 16 <= lits.len() {
        unsafe {
            #[cfg(target_arch = "aarch64")]
            if prefetch && !early {
                for (&p, &d) in f.src[..run.count].iter().zip(&f.dst) {
                    if p < BOOK_BIT && d - p >= 32768 {
                        core::arch::asm!("prfm pldl1keep, [{p}]", p=in(reg)dst.as_ptr().add(p as usize), options(readonly, nostack, preserves_flags));
                    }
                }
            }
            let dst_base = dst.as_mut_ptr();
            let lit_base = lits.as_ptr();
            let pre_base = prefix.as_ptr();
            let ll_p = f.ll.as_ptr();
            let ml_p = f.ml.as_ptr();
            let dst_p = f.dst.as_ptr();
            let lit_p = f.lit.as_ptr();
            let src_p = f.src.as_ptr();
            for j in 0..run.count {
                let ll = *ll_p.add(j) as usize;
                let ml = *ml_p.add(j) as usize;
                let dj = *dst_p.add(j);
                let sj = *src_p.add(j);
                let d = dst_base.add(dj as usize);
                let l = lit_base.add(*lit_p.add(j) as usize);
                if sj < BOOK_BIT {
                    let off = dj.wrapping_sub(sj) as usize;
                    let source = dst_base.add(sj as usize);
                    #[cfg(target_arch = "aarch64")]
                    if ll + ml <= 16 && off >= ll + ml {
                        use std::arch::aarch64::*;
                        let a = vld1q_u8(l);
                        let b = vld1q_u8(source);
                        let ix = vld1q_u8(SHUF.as_ptr().add(ll).cast());
                        vst1q_u8(d.sub(ll), vqtbl2q_u8(uint8x16x2_t(a, b), ix));
                        continue;
                    }
                    if ll != 0 {
                        copy16(l, d.sub(ll));
                        if ll > 16 {
                            long_literals(l.add(16), d.sub(ll).add(16), ll - 16);
                        }
                    }
                    if ml <= 16 && off >= ml {
                        copy16(source, d);
                    } else if ml <= 32 && off >= 16 {
                        copy16(source, d);
                        copy16(source.add(16), d.add(16));
                    } else if ml <= 64 && off >= 16 {
                        copy16(source, d);
                        copy16(source.add(16), d.add(16));
                        copy16(source.add(32), d.add(32));
                        if ml > 48 {
                            copy16(source.add(48), d.add(48));
                        }
                    } else if off == 1 && ml <= 32 {
                        #[cfg(target_arch = "aarch64")]
                        {
                            use std::arch::aarch64::*;
                            let v = vdupq_n_u8(*source);
                            vst1q_u8(d, v);
                            if ml > 16 {
                                vst1q_u8(d.add(16), v);
                            }
                        }
                        #[cfg(not(target_arch = "aarch64"))]
                        long_match(d, off, ml);
                    } else {
                        long_match(d, off, ml);
                    }
                } else {
                    let ppos = (sj - BOOK_BIT) as usize;
                    #[cfg(target_arch = "aarch64")]
                    if ll + ml <= 16 && ppos + 16 <= plen {
                        use std::arch::aarch64::*;
                        let a = vld1q_u8(l);
                        let b = vld1q_u8(pre_base.add(ppos));
                        let ix = vld1q_u8(SHUF.as_ptr().add(ll).cast());
                        vst1q_u8(d.sub(ll), vqtbl2q_u8(uint8x16x2_t(a, b), ix));
                        continue;
                    }
                    if ll != 0 {
                        copy16(l, d.sub(ll));
                        if ll > 16 {
                            long_literals(l.add(16), d.sub(ll).add(16), ll - 16);
                        }
                    }
                    if ppos + ml <= plen {
                        if ml <= 16 && ppos + 16 <= plen {
                            copy16(pre_base.add(ppos), d);
                        } else {
                            std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, ml);
                        }
                    } else {
                        let first = plen - ppos;
                        std::ptr::copy_nonoverlapping(pre_base.add(ppos), d, first);
                        let rem = ml - first;
                        long_match(d.add(first), dj as usize + first, rem);
                    }
                }
            }
        }
    } else {
        let mut j = start;
        let mut l = lstart;
        for h in 0..run.count {
            let ll = f.ll[h] as usize;
            let ml = f.ml[h] as usize;
            dst[j..j + ll].copy_from_slice(&lits[l..l + ll]);
            j += ll;
            l += ll;
            let sj = f.src[h];
            if sj >= BOOK_BIT {
                let ppos = (sj - BOOK_BIT) as usize;
                let first = ml.min(plen - ppos);
                dst[j..j + first].copy_from_slice(&prefix[ppos..ppos + first]);
                j += first;
                let rem = ml - first;
                if rem != 0 {
                    let off = j;
                    let mut k = 0;
                    while k < rem {
                        let m = off.min(rem - k);
                        dst.copy_within(k..k + m, j + k);
                        k += m;
                    }
                    j += rem;
                }
            } else {
                let off = f.dst[h].wrapping_sub(sj) as usize;
                let k = off.min(ml);
                dst.copy_within(j - off..j - off + k, j);
                let mut k = k;
                while k < ml {
                    let m = k.min(ml - k);
                    dst.copy_within(j..j + m, j + k);
                    k += m;
                }
                j += ml;
            }
        }
    }
}

// Preparation checked every source and output range. Apply matches in output order.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn restore_ready<const BOOK: bool>(
    dst: &mut [u8],
    lits: &[u8],
    book: &[[u8; 16]],
    f: &Fields,
    run: Ready,
    early: bool,
    prefetch: bool,
) {
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (early, prefetch);
    let n = dst.len();
    let Ready {
        start,
        lstart,
        at,
        lit,
        ..
    } = run;
    if at + 32 <= n && lit + 16 <= lits.len() {
        unsafe {
            // All match positions for this batch have been validated. A
            // non-binding hint may also target a match produced later in
            // the batch; the actual copies still run in output order.
            #[cfg(target_arch = "aarch64")]
            if prefetch && !early {
                for (&p, &d) in f.src[..run.count].iter().zip(&f.dst) {
                    if (!BOOK || p < BOOK_BIT) && d - p >= 32768 {
                        core::arch::asm!("prfm pldl1keep, [{p}]",p=in(reg)dst.as_ptr().add(p as usize),options(readonly,nostack,preserves_flags));
                    }
                }
            }

            // The vector and scalar preparation paths checked the source
            // ranges. Resolve dictionary indices before the copy loop.
            let mut pointers = [std::ptr::null(); BATCH];
            if BOOK {
                for (ptr, &s) in pointers[..run.count].iter_mut().zip(&f.src) {
                    *ptr = if s >= BOOK_BIT {
                        book.as_ptr().cast::<u8>().add((s - BOOK_BIT) as usize)
                    } else {
                        dst.as_ptr().add(s as usize)
                    };
                }
            }
            let dst_base = dst.as_mut_ptr();
            let lit_base = lits.as_ptr();
            let ll_p = f.ll.as_ptr();
            let ml_p = f.ml.as_ptr();
            let dst_p = f.dst.as_ptr();
            let lit_p = f.lit.as_ptr();
            let src_p = f.src.as_ptr();
            let ptr_p = pointers.as_ptr();
            for j in 0..run.count {
                let ll = *ll_p.add(j) as usize;
                let ml = *ml_p.add(j) as usize;
                let dj = *dst_p.add(j);
                let sj = *src_p.add(j);
                let d = dst_base.add(dj as usize);
                let l = lit_base.add(*lit_p.add(j) as usize);
                let off = dj.wrapping_sub(sj) as usize;
                let source = if BOOK {
                    *ptr_p.add(j)
                } else {
                    dst_base.add(sj as usize)
                };
                #[cfg(target_arch = "aarch64")]
                if ll + ml <= 16 && off >= ll + ml {
                    use std::arch::aarch64::*;
                    let a = vld1q_u8(l);
                    let b = vld1q_u8(source);
                    let ix = vld1q_u8(SHUF.as_ptr().add(ll).cast());
                    vst1q_u8(d.sub(ll), vqtbl2q_u8(uint8x16x2_t(a, b), ix));
                    continue;
                }
                if ll != 0 {
                    copy16(l, d.sub(ll));
                    if ll > 16 {
                        long_literals(l.add(16), d.sub(ll).add(16), ll - 16)
                    }
                }
                if ml <= 16 && off >= ml {
                    copy16(source, d)
                } else if ml <= 32 && off >= 16 && (!BOOK || sj < BOOK_BIT) {
                    copy16(source, d);
                    copy16(source.add(16), d.add(16));
                } else if ml <= 64 && off >= 16 && (!BOOK || sj < BOOK_BIT) {
                    copy16(source, d);
                    copy16(source.add(16), d.add(16));
                    copy16(source.add(32), d.add(32));
                    if ml > 48 {
                        copy16(source.add(48), d.add(48));
                    }
                } else if off == 1 && ml <= 32 && (!BOOK || sj < BOOK_BIT) {
                    #[cfg(target_arch = "aarch64")]
                    {
                        use std::arch::aarch64::*;
                        let v = vdupq_n_u8(*source);
                        vst1q_u8(d, v);
                        if ml > 16 {
                            vst1q_u8(d.add(16), v);
                        }
                    }
                    #[cfg(not(target_arch = "aarch64"))]
                    long_match(d, off, ml);
                } else {
                    long_match(d, off, ml)
                }
            }
        }
    } else {
        let mut j = start;
        let mut l = lstart;
        for h in 0..run.count {
            let ll = f.ll[h] as usize;
            let ml = f.ml[h] as usize;
            let off = f.dst[h].wrapping_sub(f.src[h]) as usize;
            dst[j..j + ll].copy_from_slice(&lits[l..l + ll]);
            j += ll;
            l += ll;
            if BOOK && f.src[h] >= BOOK_BIT {
                dst[j..j + ml].copy_from_slice(&book[((f.src[h] - BOOK_BIT) / 16) as usize][..ml]);
                j += ml;
                continue;
            }
            let k = off.min(ml);
            dst.copy_within(j - off..j - off + k, j);
            let mut k = k;
            while k < ml {
                let m = k.min(ml - k);
                dst.copy_within(j..j + m, j + k);
                k += m
            }
            j += ml;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn from_page<
    const EXTENDED: bool,
    const MIN: usize,
    const EXTERNAL: bool,
    const LEAF: bool,
    const BOOK: bool,
    const TAGGED: bool,
    const PAGED: bool,
    const SPAN: bool,
>(
    mut p: &[u8],
    dst: &mut [u8],
    external: &[u8],
    book: &[[u8; 16]],
    book_base: u32,
    codes: BookTags,
    cursor: &mut pages::Cursor,
    cuts: [u8; 3],
) -> Result<()> {
    let n = dst.len();
    let size = if PAGED {
        n.checked_sub(cursor.at).ok_or_else(bad)?
    } else {
        n
    };
    let tags = leaf_get::<LEAF>(&mut p, size / MIN)?;
    let offs = if LEAF {
        leaf_get::<true>(&mut p, tags.len())?
    } else {
        ans::get_context(&mut p, tags.len(), Some(&tags))?
    };
    if offs.len() != tags.len() {
        return Err(bad());
    }
    let lens = leaf_get::<LEAF>(&mut p, size)?;
    let mut lens = &lens[..];
    let encoded_lits = leaf_get::<LEAF>(&mut p, size)?;
    let lits = if EXTERNAL {
        if !encoded_lits.is_empty() || external.len() > size {
            return Err(bad());
        }
        external
    } else {
        &*encoded_lits
    };
    let lo = leaf_get::<LEAF>(&mut p, tags.len() + 16)?;
    let mi = leaf_get::<LEAF>(&mut p, tags.len() + 16)?;
    let far = if EXTENDED {
        leaf_get::<LEAF>(&mut p, tags.len() * 3 + if SPAN { 16 } else { 0 })?
    } else {
        std::borrow::Cow::Borrowed(&[][..])
    };
    let mut far = &*far;
    if lo.len() < 16 || mi.len() < 16 {
        return Err(bad());
    }
    let (mut li, mut ji) = (0, 0);
    let mut rep = if PAGED { cursor.rep } else { [1, 4, 8] };
    let mut at = if PAGED { cursor.at } else { 0 };
    let mut lit = 0;
    let f = &mut Fields::new();
    let prefetch = n > crate::MAX_BLOCK;
    let early = EXTENDED && n > (4 << 20);
    let batch = if early { 32 } else { BATCH };
    for (ts, os) in tags.chunks(batch).zip(offs.chunks(batch)) {
        #[cfg(target_arch = "aarch64")]
        if PAGED || (!BOOK && !EXTERNAL && n > 4 << 20 && n <= 5 << 20) {
            // These are hints on sequential input. Only the checked slices below are read.
            for ptr in [
                ts.as_ptr().wrapping_add(256),
                os.as_ptr().wrapping_add(256),
                lo.as_ptr().wrapping_add(li + 256),
                mi.as_ptr().wrapping_add(ji + 128),
                lens.as_ptr().wrapping_add(64),
                lits.as_ptr().wrapping_add(lit + 512),
            ] {
                unsafe {
                    core::arch::asm!("prfm pldl1keep, [{p}]", p=in(reg)ptr,options(readonly,nostack,preserves_flags));
                }
            }
        }
        let start = at;
        let lstart = lit;
        let mut abs = [0u32; BATCH + 3];
        abs[..3].copy_from_slice(&[rep[2] as u32 + 19, rep[1] as u32 + 19, rep[0] as u32 + 19]);
        let mut k = 0;
        #[cfg(target_arch = "aarch64")]
        while k + 16 <= os.len() && li + 16 <= lo.len() && ji + 16 <= mi.len() {
            let (a, b) = if SPAN {
                let (a, b, h) = unsafe {
                    dspan::sixteen(
                        os.as_ptr().add(k),
                        lo.as_ptr().add(li),
                        mi.as_ptr().add(ji),
                        far,
                        abs.as_mut_ptr().add(k + 3),
                        cuts,
                    )?
                };
                far = &far[h..];
                (a, b)
            } else {
                unsafe {
                    expand_book16::<EXTENDED, TAGGED>(
                        os.as_ptr().add(k),
                        lo.as_ptr().add(li),
                        mi.as_ptr().add(ji),
                        abs.as_mut_ptr().add(k + 3),
                        &mut far,
                        n,
                        codes,
                    )?
                }
            };
            li += a;
            ji += b;
            k += 16;
        }
        for (&c, d) in os[k..].iter().zip(&mut abs[k + 3..]) {
            *d = if SPAN {
                dspan::scalar(c, &lo, &mi, &mut li, &mut ji, &mut far, cuts)?
            } else if c < 84 {
                c as u32
            } else {
                let l = *lo.get(li).ok_or_else(bad)? as u32;
                li += 1;
                if c < 212 {
                    ((c as u32 - 84) << 8) | l
                } else {
                    let m = *mi.get(ji).ok_or_else(bad)? as u32;
                    ji += 1;
                    ((c as u32 - 212) << 16) | (m << 8) | l
                }
            }
        }
        if TAGGED {
            for (i, &c) in os.iter().enumerate().skip(k) {
                abs[i + 3] = codes.mapped(c, abs[i + 3]);
            }
        }
        if EXTENDED && !SPAN {
            for (j, &c) in os.iter().enumerate().skip(k) {
                if c == 255 {
                    let extra = lenin(&mut far)?;
                    if extra > n >> 16 {
                        return Err(bad());
                    }
                    abs[j + 3] += (extra as u32) << 16;
                }
            }
        }
        let mut j = 0;
        #[cfg(target_arch = "aarch64")]
        while j + 16 <= ts.len() {
            unsafe {
                let mut read_len = || lenin(&mut lens);
                prep16::<MIN, BOOK, true>(
                    f,
                    j,
                    ts.as_ptr().add(j),
                    os.as_ptr().add(j),
                    &mut abs,
                    &mut read_len,
                    &mut at,
                    &mut lit,
                    n,
                    book_base,
                    book.len() as u32,
                )?
            }
            #[cfg(target_arch = "aarch64")]
            if early {
                for h in j..j + 16 {
                    if (!BOOK || f.src[h] < BOOK_BIT) && f.dst[h] - f.src[h] >= 32768 {
                        let p = dst.as_ptr().wrapping_add(f.src[h] as usize);
                        unsafe {
                            core::arch::asm!("prfm pldl1keep, [{p}]",p=in(reg)p,options(readonly,nostack,preserves_flags));
                            if (p as usize & 63) > 48 {
                                core::arch::asm!("prfum pldl1keep, [{p}, #15]",p=in(reg)p,options(readonly,nostack,preserves_flags));
                            }
                        }
                    }
                }
            }
            j += 16;
        }
        for j in j..ts.len() {
            let t = ts[j];
            let c = abs[j + 3];
            let code = if c >= 20 {
                c
            } else if c < 3 {
                abs[j + 2 - c as usize]
            } else {
                abs[j + 2].wrapping_add(c).wrapping_sub(11)
            };
            abs[j + 3] = code;
            let mut ll = (t >> 4) as usize;
            let mut ml = (t & 15) as usize + MIN;
            if ll == 15 {
                ll += lenin(&mut lens)?
            }
            if ml == 15 + MIN {
                ml += lenin(&mut lens)?
            }
            let off = code.wrapping_sub(19) as usize;
            let source = if BOOK && off.wrapping_sub(book_base as usize) < book.len() {
                if ml > 16 {
                    return Err(bad());
                }
                BOOK_BIT | (((off - book_base as usize) * 16) as u32)
            } else {
                let off = if BOOK && off >= book_base as usize + book.len() {
                    off - book.len()
                } else {
                    off
                };
                if off == 0 || off > at + ll {
                    return Err(bad());
                }
                (at + ll - off) as u32
            };
            f.ll[j] = ll as u32;
            f.ml[j] = ml as u32;
            f.src[j] = source;
            f.dst[j] = (at + ll) as u32;
            f.lit[j] = lit as u32;
            lit += ll;
            at += ll + ml;
        }
        let tail = &abs[ts.len()..ts.len() + 3];
        rep = [
            tail[2].wrapping_sub(19) as usize,
            tail[1].wrapping_sub(19) as usize,
            tail[0].wrapping_sub(19) as usize,
        ];
        if at > n || lit > lits.len() {
            return Err(bad());
        }
        let run = Ready {
            start,
            lstart,
            at,
            lit,
            count: ts.len(),
        };
        restore_ready::<BOOK>(dst, lits, book, f, run, early, prefetch);
    }
    if !lens.is_empty()
        || far.len() != if SPAN { 16 } else { 0 }
        || !p.is_empty()
        || li + 16 != lo.len()
        || ji + 16 != mi.len()
        || lits.len() - lit != n - at
    {
        return Err(bad());
    }
    if PAGED {
        cursor.at = n;
        cursor.rep = rep;
    }
    dst[at..].copy_from_slice(&lits[lit..]);
    Ok(())
}

// Two suffix-order neighbors give the longest previous match at each byte.
// Short-distance and repeat candidates compete with those longer references
// in a shortest-path parse, where every edge is priced in sixteenths of a bit.
pub(crate) fn optimal(s: &[u8], level: u8) -> Vec<u8> {
    optimal_bt(s, level)
}

#[derive(Clone, Copy)]
struct BtOptNode {
    price: u32,
    off: u32,
    ml: u32,
    litlen: u32,
    rep: [u32; 3],
}

struct BtPrice {
    lit: [u32; 256],
    tag: [u32; 256],
    off: [u32; logoff::NUM_CODES],
    len: [u32; logoff::NUM_LEN_CODES],
    ll_marg: [u32; 16],
}

impl BtPrice {
    fn init(s: &[u8]) -> Self {
        let mut counts = [0u32; 256];
        for &b in &s[..s.len().min(262_144)] {
            counts[b as usize] += 1;
        }
        let sn = s.len().min(262_144).max(1) as f64;
        let mut lit = [0u32; 256];
        for i in 0..256 {
            lit[i] = ((sn / counts[i].max(1) as f64).log2().clamp(1.5, 11.5) * 16.0 + 4.0) as u32;
        }
        let mut tag = [0u32; 256];
        for ll in 0..16usize {
            let lb = if ll == 0 {
                24
            } else if ll < 4 {
                44
            } else if ll < 15 {
                68
            } else {
                80
            };
            for ml in 0..16usize {
                let mb = if ml < 4 {
                    32
                } else if ml < 10 {
                    52
                } else {
                    76
                };
                tag[(ll << 4) | ml] = lb + mb;
            }
        }
        let mut off = [0u32; logoff::NUM_CODES];
        off[0] = 24;
        off[1] = 44;
        off[2] = 56;
        for slot in &mut off[3..20] {
            *slot = 88;
        }
        for slot in &mut off[20..28] {
            *slot = 84;
        }
        for c in 28..logoff::NUM_CODES {
            off[c] = 82 + ((c - 28) as u32 / 8).min(24);
        }
        let mut len = [0u32; logoff::NUM_LEN_CODES];
        for i in 0..logoff::NUM_LEN_CODES {
            len[i] = 52 + (i as u32 / 4).min(28);
        }
        let mut ll_marg = [0u32; 16];
        for ll in 1..16 {
            ll_marg[ll] = tag[ll << 4].saturating_sub(tag[0]);
        }
        Self {
            lit,
            tag,
            off,
            len,
            ll_marg,
        }
    }

    fn from_trace(
        buf: &[u8],
        chunk_start: usize,
        chunk_end: usize,
        init_anchor: usize,
        init_rep: [u32; 3],
        trace: &[(usize, usize, usize)],
    ) -> Self {
        let mut lit_ct = [0u32; 256];
        let mut tag_ct = [0u32; 256];
        let mut off_ct = [0u32; logoff::NUM_CODES];
        let mut len_ct = [0u32; logoff::NUM_LEN_CODES];
        let (mut n_lits, mut n_cmds, mut n_lens) = (0usize, 0usize, 0usize);
        let mut rep = init_rep;
        let mut anchor = init_anchor;
        for &(rel_pos, ml, off) in trace.iter().rev() {
            let pos = chunk_start + rel_pos;
            let ll = pos - anchor;
            for &b in &buf[anchor..pos] {
                lit_ct[b as usize] += 1;
            }
            n_lits += ll;
            let ml_sub = ml - 3;
            tag_ct[(ll.min(15) << 4) | ml_sub.min(15)] += 1;
            if ll >= 15 {
                let (lc, _, _) = logoff::encode_len((ll - 15) as u32);
                len_ct[lc as usize] += 1;
                n_lens += 1;
            }
            if ml_sub >= 15 {
                let (lc, _, _) = logoff::encode_len((ml_sub - 15) as u32);
                len_ct[lc as usize] += 1;
                n_lens += 1;
            }
            let off_u = off as u32;
            let oc = if off_u == rep[0] {
                0usize
            } else if off_u == rep[1] {
                1
            } else if off_u == rep[2] {
                2
            } else {
                let delta = off_u.wrapping_sub(rep[0]).wrapping_add(8);
                if delta <= 16 {
                    3 + delta as usize
                } else {
                    logoff::encode_off(off).0 as usize
                }
            };
            off_ct[oc] += 1;
            rep = next_rep_lru(off_u, rep);
            n_cmds += 1;
            anchor = pos + ml;
        }
        for &b in &buf[anchor..chunk_end] {
            lit_ct[b as usize] += 1;
        }
        n_lits += chunk_end - anchor;

        fn from_counts<const K: usize>(ct: &[u32; K], total: usize, floor: f64, ceil: f64) -> [u32; K] {
            let tot = (total as f64) + 16.0;
            let mut out = [0u32; K];
            for i in 0..K {
                let b = (tot / (ct[i] as f64 + 0.5)).log2().clamp(floor, ceil);
                out[i] = (b * 16.0) as u32;
            }
            out
        }
        let lit = if n_lits >= 64 {
            from_counts::<256>(&lit_ct, n_lits, 0.35, 11.5)
        } else {
            [112; 256]
        };
        let tag = if n_cmds >= 32 {
            from_counts::<256>(&tag_ct, n_cmds, 0.35, 11.0)
        } else {
            [96; 256]
        };
        let off = if n_cmds >= 32 {
            from_counts::<{ logoff::NUM_CODES }>(&off_ct, n_cmds, 0.35, 10.8)
        } else {
            [88; logoff::NUM_CODES]
        };
        let len = if n_lens >= 32 {
            from_counts::<{ logoff::NUM_LEN_CODES }>(&len_ct, n_lens, 0.35, 10.5)
        } else {
            let mut d = [0u32; logoff::NUM_LEN_CODES];
            for i in 0..logoff::NUM_LEN_CODES {
                d[i] = 52 + (i as u32 / 4).min(28);
            }
            d
        };
        let mut base0 = 0u32;
        for ml in 0..6 {
            base0 += tag[ml];
        }
        base0 /= 6;
        let mut ll_marg = [0u32; 16];
        for ll in 1..16 {
            let mut avg = 0u32;
            for ml in 0..6 {
                avg += tag[(ll << 4) | ml];
            }
            ll_marg[ll] = (avg / 6).saturating_sub(base0).max(ll_marg[ll - 1]);
        }
        Self {
            lit,
            tag,
            off,
            len,
            ll_marg,
        }
    }

    #[inline(always)]
    fn len_cost(&self, rem: u32) -> u32 {
        let (code, b, _) = logoff::encode_len(rem);
        self.len[code as usize] + (b << 4)
    }

    #[inline(always)]
    fn ll_marginal(&self, ll: u32) -> u32 {
        let base = self.ll_marg[ll.min(15) as usize];
        if ll < 15 {
            base
        } else {
            base + self.len_cost(ll - 15)
        }
    }

    #[inline(always)]
    fn off_total(&self, off: u32, rep: [u32; 3]) -> u32 {
        if off == rep[0] {
            self.off[0]
        } else if off == rep[1] {
            self.off[1]
        } else if off == rep[2] {
            self.off[2]
        } else {
            let delta = off.wrapping_sub(rep[0]).wrapping_add(8);
            if delta <= 16 {
                self.off[3 + delta as usize]
            } else {
                let (code, b, _) = logoff::encode_off(off as usize);
                self.off[code as usize] + (b << 4)
            }
        }
    }
}

#[inline(always)]
fn next_rep_lru(off: u32, rep: [u32; 3]) -> [u32; 3] {
    if off == rep[0] {
        rep
    } else if off == rep[1] {
        [off, rep[0], rep[2]]
    } else {
        [off, rep[0], rep[1]]
    }
}

fn bt_dp_pass_chunk<const COARSE: bool>(
    buf: &[u8],
    chunk_start: usize,
    chunk_end: usize,
    init_litlen: u32,
    init_rep: [u32; 3],
    cap: usize,
    prices: &BtPrice,
    m_idx: &[u32],
    m_flat: &[(u32, u32)],
    dp: &mut [BtOptNode],
    trace: &mut Vec<(usize, usize, usize)>,
) {
    let total = buf.len();
    let cn = chunk_end - chunk_start;
    let ptr = buf.as_ptr();
    for slot in &mut dp[..=cn] {
        slot.price = u32::MAX;
    }
    dp[0] = BtOptNode {
        price: 0,
        off: 0,
        ml: 0,
        litlen: init_litlen,
        rep: init_rep,
    };

    let mut run_end = 0usize;
    let mut run_off = 0u32;

    for i in 0..cn {
        let node = dp[i];
        if node.price == u32::MAX {
            continue;
        }
        let bi = chunk_start + i;
        let ll = node.litlen;
        let ll_old = prices.ll_marginal(ll);
        let ll_new = prices.ll_marginal(ll + 1);
        let lit_p = node.price + prices.lit[buf[bi] as usize] + ll_new - ll_old;
        if lit_p < dp[i + 1].price {
            dp[i + 1] = BtOptNode {
                price: lit_p,
                off: 0,
                ml: 0,
                litlen: ll + 1,
                rep: node.rep,
            };
        }
        let rem = cn - i;
        if rem < 3 || bi + 8 > total {
            continue;
        }
        let ll_code = (ll.min(15) as usize) << 4;
        let ll_ex = if ll >= 15 { prices.len_cost(ll - 15) } else { 0 };
        let base_p = node.price.saturating_sub(ll_old) + ll_ex;

        // 1. Cached 4-byte Binary Tree + 3-byte Hash + 8-byte Long Hash Pareto-optimal matches.
        let ma = m_idx[i] as usize;
        let mb = m_idx[i + 1] as usize;
        let mut prev_ml = 2usize;
        for &(ml_u32, off_u32) in &m_flat[ma..mb] {
            let max_k = (ml_u32 as usize).min(rem);
            if max_k <= prev_ml {
                continue;
            }
            let next_rep = next_rep_lru(off_u32, node.rep);
            let edge_p = base_p + prices.off_total(off_u32, node.rep);
            let mut k = (prev_ml + 1).max(3);
            prev_ml = max_k;
            if max_k >= cap {
                let ml_sub = (max_k - 3) as u32;
                let ml_ex = if ml_sub >= 15 {
                    prices.len_cost(ml_sub - 15)
                } else {
                    0
                };
                let p = edge_p + prices.tag[ll_code | ml_sub.min(15) as usize] + ml_ex;
                if p < dp[i + max_k].price {
                    dp[i + max_k] = BtOptNode {
                        price: p,
                        off: off_u32,
                        ml: max_k as u32,
                        litlen: 0,
                        rep: next_rep,
                    };
                }
                continue;
            }
            loop {
                let ml_sub = (k - 3) as u32;
                let ml_ex = if ml_sub >= 15 {
                    prices.len_cost(ml_sub - 15)
                } else {
                    0
                };
                let p = edge_p + prices.tag[ll_code | ml_sub.min(15) as usize] + ml_ex;
                if p < dp[i + k].price {
                    dp[i + k] = BtOptNode {
                        price: p,
                        off: off_u32,
                        ml: k as u32,
                        litlen: 0,
                        rep: next_rep,
                    };
                }
                if k == max_k {
                    break;
                }
                k = if COARSE {
                    if k < 12 {
                        k + 1
                    } else if k < 48 {
                        (k + 4).min(max_k)
                    } else {
                        (k + 16).min(max_k)
                    }
                } else if total >= 2 << 20 || total < 256 << 10 {
                    if k < 24 {
                        k + 1
                    } else if k < 64 {
                        (k + 3).min(max_k)
                    } else if k < 160 {
                        (k + 12).min(max_k)
                    } else {
                        (k + 48).min(max_k)
                    }
                } else if k < 48 {
                    k + 1
                } else if k < 128 {
                    (k + 2).min(max_k)
                } else if k < 256 {
                    (k + 8).min(max_k)
                } else {
                    (k + 32).min(max_k)
                };
            }
        }

        // 2. Live 3-slot true-LRU repeat offsets + rep0 +- 1..2 delta candidates (0 extra bits!).
        let w = unsafe { ptr.add(bi).cast::<u64>().read_unaligned() }.to_le();
        let mut cands = [0u32; 7];
        let mut nc = 3usize;
        cands[0] = node.rep[0];
        cands[1] = node.rep[1];
        cands[2] = node.rep[2];
        if !COARSE && total >= 128 << 10 && node.rep[0] > 8 {
            cands[3] = node.rep[0] - 1;
            cands[4] = node.rep[0] + 1;
            cands[5] = node.rep[0] - 2;
            cands[6] = node.rep[0] + 2;
            nc = 7;
        }
        for &r in &cands[..nc] {
            let off = r as usize;
            if off > 0 && off <= bi {
                let rl = if r == run_off && bi < run_end {
                    (run_end - bi).min(rem)
                } else {
                    let mw = unsafe { ptr.add(bi - off).cast::<u64>().read_unaligned() }.to_le();
                    let diff = w ^ mw;
                    if (diff & 0x00ff_ffff) != 0 {
                        continue;
                    }
                    let l = if diff != 0 {
                        (diff.trailing_zeros() / 8) as usize
                    } else {
                        (8 + common(buf, bi - off + 8, bi + 8)).min(rem)
                    }
                    .min(rem);
                    if l >= cap {
                        run_off = r;
                        run_end = bi + l;
                    }
                    l
                };
                if rl < 3 {
                    continue;
                }
                let next_rep = next_rep_lru(r, node.rep);
                let edge_p = base_p + prices.off_total(r, node.rep);
                if rl >= cap {
                    let ml_sub = (rl - 3) as u32;
                    let ml_ex = if ml_sub >= 15 {
                        prices.len_cost(ml_sub - 15)
                    } else {
                        0
                    };
                    let p = edge_p + prices.tag[ll_code | ml_sub.min(15) as usize] + ml_ex;
                    if p < dp[i + rl].price {
                        dp[i + rl] = BtOptNode {
                            price: p,
                            off: r,
                            ml: rl as u32,
                            litlen: 0,
                            rep: next_rep,
                        };
                    }
                    break;
                }
                let mut k = 3usize;
                loop {
                    let ml_sub = (k - 3) as u32;
                    let ml_ex = if ml_sub >= 15 {
                        prices.len_cost(ml_sub - 15)
                    } else {
                        0
                    };
                    let p = edge_p + prices.tag[ll_code | ml_sub.min(15) as usize] + ml_ex;
                    if p < dp[i + k].price {
                        dp[i + k] = BtOptNode {
                            price: p,
                            off: r,
                            ml: k as u32,
                            litlen: 0,
                            rep: next_rep,
                        };
                    }
                    if k == rl {
                        break;
                    }
                    k = if k < 24 {
                        k + 1
                    } else if k < 64 {
                        (k + 2).min(rl)
                    } else {
                        (k + 16).min(rl)
                    };
                }
            }
        }
    }

    trace.clear();
    let mut at = cn;
    while at > 0 {
        let nd = dp[at];
        if nd.ml == 0 {
            at -= 1;
        } else {
            let ml = nd.ml as usize;
            at -= ml;
            trace.push((at, ml, nd.off as usize));
        }
    }
}

pub(crate) fn optimal_bt(s: &[u8], level: u8) -> Vec<u8> {
    optimal_bt_seeded(s, 0, level)
}

#[inline]
fn chunk_incompressible(c: &[u8]) -> bool {
    let n = c.len();
    if n < 32 << 10 {
        return false;
    }
    let mut ct = [0u32; 256];
    let mut hits = 0usize;
    let mut h = [0u32; 2048];
    let step = (n / 1024).max(1);
    let mut probes = 0usize;
    let mut pos = 0usize;
    while pos + 8 <= n && probes < 1024 {
        ct[c[pos] as usize] += 1;
        let w = u32::from_le_bytes(c[pos..pos + 4].try_into().unwrap());
        let k = (w.wrapping_mul(0x9e3779b1) >> 21) as usize;
        if h[k] == w {
            hits += 1;
        } else {
            h[k] = w;
        }
        pos += step;
        probes += 1;
    }
    if hits * 200 >= probes {
        return false;
    }
    let pf = probes as f64;
    let mut ent = pf * pf.log2();
    for &x in &ct {
        if x != 0 {
            let cf = x as f64;
            ent -= cf * cf.log2();
        }
    }
    ent > pf * 7.93
}

struct OptScratch {
    tree: crate::prefixtree::Tree,
    h3: Vec<[u32; 2]>,
    h8: Vec<u32>,
    m_idx: Vec<u32>,
    m_flat: Vec<(u32, u32)>,
    dp: Vec<BtOptNode>,
    trace: Vec<(usize, usize, usize)>,
}
static OPT_SCRATCH: crate::Pool<OptScratch> = crate::Pool::new();

pub(crate) fn optimal_fast(buf: &[u8], level: u8) -> Vec<u8> {
    optimal_bt_impl::<true>(buf, 0, level)
}
pub(crate) fn optimal_bt_seeded(buf: &[u8], prefix: usize, level: u8) -> Vec<u8> {
    optimal_bt_impl::<false>(buf, prefix, level)
}
fn optimal_bt_impl<const FORCE_FAST: bool>(buf: &[u8], prefix: usize, level: u8) -> Vec<u8> {
    let total = buf.len();
    let n = total - prefix;
    let s = &buf[prefix..];
    if n < 32 {
        return quick::<1>(s, false);
    }
    if prefix == 0 && chunk_incompressible(s) {
        return lite::encode_l1(s);
    }
    let (base_depth, cap, base_two_pass) = match level {
        0..=9 => (8, 48, false),
        10 => (14, 64, false),
        11 => (18, 64, false),
        12 => (24, 64, false),
        13..=14 => (32, 80, false),
        15 => (40, 96, false),
        16..=17 => (48, 96, true),
        18..=19 => (64, 128, true),
        20 => (80, 128, true),
        21 => (96, 128, true),
        _ => (128, 128, true),
    };
    let fast_huff = FORCE_FAST || (prefix > 0 && (64 << 10..112 << 10).contains(&n));
    let small_opt = !FORCE_FAST
        && ((prefix == 0 && (24 << 10..96 << 10).contains(&n))
            || (prefix > 0 && n < 64 << 10));
    let med_prefix = !FORCE_FAST && prefix > 0 && (112 << 10..256 << 10).contains(&n);
    let depth = if level <= 10 {
        if n >= 2 << 20 {
            6
        } else if n >= 512 << 10 {
            8
        } else if n >= 128 << 10 {
            6
        } else {
            6
        }
    } else if small_opt {
        base_depth.min(9)
    } else if n < 16 << 10 {
        base_depth.min(10)
    } else if n < 96 << 10 {
        base_depth.min(10)
    } else if med_prefix {
        base_depth.min(13)
    } else if n < 160 << 10 {
        base_depth.min(10)
    } else if n < 512 << 10 {
        base_depth.min(12)
    } else if n >= 2 << 20 {
        base_depth.min(24)
    } else if level >= 20 {
        base_depth.min(84)
    } else {
        base_depth.min(80)
    };
    let cap = if n >= 512 << 10 && n < 2 << 20 && level >= 20 {
        320
    } else if n >= 512 << 10 && n < 2 << 20 && level >= 18 {
        256
    } else if n >= 2 << 20 && level >= 18 {
        256
    } else if level <= 10 {
        24
    } else {
        cap
    };
    let two_pass = base_two_pass && !fast_huff && (n >= 36 << 10);
    let three_pass = level >= 20 && n >= 512 << 10 && n < 2 << 20;

    OPT_SCRATCH.with(
        || OptScratch {
            tree: crate::prefixtree::Tree::empty(),
            h3: Vec::new(),
            h8: Vec::new(),
            m_idx: Vec::new(),
            m_flat: Vec::new(),
            dp: Vec::new(),
            trace: Vec::new(),
        },
        |sc| {
    sc.tree.reset(total);
    let tree = &mut sc.tree;
    let h3_bits: u32 = if total < 64 << 10 { 13 } else { 15 };
    let h3_sz = 1usize << h3_bits;
    if sc.h3.len() < h3_sz {
        sc.h3.resize(h3_sz, [0; 2]);
    }
    let h3 = &mut sc.h3[..h3_sz];
    h3.fill([0; 2]);
    let use_h8 = total >= 128 << 10;
    let h8_bits = if use_h8 {
        (total / 2).next_power_of_two().trailing_zeros().clamp(15, 16)
    } else {
        0
    };
    let h8_sz = if use_h8 { 1usize << h8_bits } else { 0 };
    if sc.h8.len() < h8_sz {
        sc.h8.resize(h8_sz, 0);
    }
    let h8 = &mut sc.h8[..h8_sz];
    if use_h8 {
        h8.fill(0);
    }
    let key3 = |w: u64| ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h3_bits)) as usize;
    #[inline(always)]
    fn push_h3(b: &mut [u32; 2], v: u32) {
        b[1] = b[0];
        b[0] = v;
    }
    let ins_depth = if level <= 10 {
        4
    } else if n >= 2 << 20 {
        12
    } else {
        depth.min(24)
    };
    if prefix > 0 {
        let pstep = if prefix > 96 << 10 { 2 } else { 1 };
        let mut j = 0usize;
        while j + 8 <= prefix {
            let w = word(buf, j);
            push_h3(&mut h3[key3(w)], j as u32 + 1);
            tree.insert_only(buf, j, ins_depth, cap);
            if use_h8 {
                let hk = (w.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h8_bits)) as usize;
                h8[hk] = j as u32 + 1;
            }
            j += pstep;
        }
    }

    // Chunked optimal parsing (128 KiB L2-hot DP buffer + local/carry-forward BtPrice!),
    // sharing the full continuous sliding window (`tree`, `h3`, `h8`) and `st.rep` across chunks!
    let chunk_target: usize = if three_pass { 64 << 10 } else { 128 << 10 };
    let max_cn = (chunk_target + 65_536).min(n);
    if sc.m_idx.len() < max_cn + 1 {
        sc.m_idx.resize(max_cn + 1, 0);
    }
    let m_idx = &mut sc.m_idx;
    let m_flat = &mut sc.m_flat;
    if sc.dp.len() < max_cn + 1 {
        sc.dp.resize(
            max_cn + 1,
            BtOptNode {
                price: u32::MAX,
                off: 0,
                ml: 0,
                litlen: 0,
                rep: [1, 4, 8],
            },
        );
    }
    let dp = &mut sc.dp;
    let trace = &mut sc.trace;
    let skip_step = if level <= 10 {
        if n >= 128 << 10 { 8 } else { 6 }
    } else if n >= 2 << 20 {
        6
    } else if n >= 512 << 10 && n < 2 << 20 && level >= 15 {
        2
    } else {
        4
    };
    let bptr = buf.as_ptr();

    #[inline]
    fn chunk_hist16(c: &[u8]) -> [u16; 16] {
        let mut h = [0u16; 16];
        let step = (c.len() / 512).max(1);
        let mut i = 0usize;
        let mut k = 0usize;
        while i < c.len() && k < 512 {
            h[(c[i] >> 4) as usize] += 1;
            i += step;
            k += 1;
        }
        h
    }
    #[inline]
    fn hist_shifted(a: &[u16; 16], b: &[u16; 16]) -> bool {
        let mut diff = 0u32;
        for i in 0..16 {
            diff += a[i].abs_diff(b[i]) as u32;
        }
        diff > 240
    }

    let mut st = Streams::sized(n);
    st.minimum = 3;
    st.lru = true;
    let mut anchor = prefix;
    let mut chunk_start = prefix;
    let mut carry_prices: Option<(BtPrice, [u16; 16])> = None;

    while chunk_start < total {
        // Fast skip for 64 KiB truly random sub-blocks (`ent > 7.93 && hits < 0.5%`).
        if n >= 2 << 20 && total - chunk_start >= 64 << 10 {
            let sub_end = (chunk_start + (64 << 10)).min(total);
            if chunk_incompressible(&buf[chunk_start..sub_end]) {
                chunk_start = sub_end;
                continue;
            }
        }
        let nominal_end = (chunk_start + chunk_target).min(total);
        // Merge a tiny final tail (< 32 KiB) into the current chunk.
        let target_end = if total - nominal_end < 32 << 10 {
            total
        } else {
            nominal_end
        };

        if n >= 512 << 10 && n < 2 << 20 && chunk_incompressible(&buf[chunk_start..target_end]) {
            chunk_start = target_end;
            continue;
        }

        m_flat.clear();
        let mut bi = chunk_start;
        while bi < target_end {
            let rel = bi - chunk_start;
            if rel >= m_idx.len() {
                m_idx.resize(rel + 1, 0);
            }
            m_idx[rel] = m_flat.len() as u32;
            if bi + 8 <= total {
                let w = word(buf, bi);
                let hk3 = key3(w);
                let b3 = h3[hk3];
                push_h3(&mut h3[hk3], bi as u32 + 1);
                for &p3 in &b3 {
                    if p3 != 0 {
                        let q = (p3 - 1) as usize;
                        let off3 = bi - q;
                        if off3 <= 32768 {
                            let rw = unsafe { bptr.add(q).cast::<u64>().read_unaligned() }.to_le();
                            if ((w ^ rw) & 0x00ff_ffff) == 0 {
                                m_flat.push((3, off3 as u32));
                                break;
                            }
                        }
                    }
                }
            }
            let (mut bl, mut bo) = tree.insert_collect(buf, bi, depth, cap, m_flat);
            if use_h8 && bi + 8 <= total {
                let w = word(buf, bi);
                let hk = (w.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h8_bits)) as usize;
                let prev = std::mem::replace(&mut h8[hk], bi as u32 + 1);
                if prev != 0 {
                    let q = (prev - 1) as usize;
                    if word(buf, q) == w {
                        let l8 = (8 + common(buf, q + 8, bi + 8)).min(total - bi).min(65535);
                        if l8 > bl {
                            bl = l8;
                            bo = bi - q;
                            m_flat.push((l8 as u32, bo as u32));
                        }
                    }
                }
            }
            if bl >= cap {
                let max_rem = (total - bi).min(65535);
                let full = if bl < max_rem {
                    (bl + common(buf, bi - bo + bl, bi + bl)).min(max_rem)
                } else {
                    max_rem
                };
                if let Some(last) = m_flat.last_mut() {
                    *last = (full as u32, bo as u32);
                }
                let skip_end = (bi + full).min(total);
                let ins_cap = (bi + 1 + 1024).min(skip_end);
                let tail_start = skip_end.saturating_sub(4);
                let mut j = bi + 1;
                let mut next_ins = bi + 1;
                if skip_end - chunk_start >= m_idx.len() {
                    m_idx.resize(skip_end - chunk_start + 1, 0);
                }
                while j < skip_end {
                    m_idx[j - chunk_start] = m_flat.len() as u32;
                    if (j < ins_cap && j == next_ins) || j >= tail_start {
                        tree.insert_only(buf, j, ins_depth, cap);
                        if j + 8 <= total {
                            let w = word(buf, j);
                            push_h3(&mut h3[key3(w)], j as u32 + 1);
                            if use_h8 {
                                let hk =
                                    (w.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - h8_bits)) as usize;
                                h8[hk] = j as u32 + 1;
                            }
                        }
                        if j < ins_cap {
                            next_ins = j + skip_step;
                        }
                    }
                    j += 1;
                }
                bi = skip_end;
                continue;
            }
            bi += 1;
        }
        let chunk_end = bi;
        let cn = chunk_end - chunk_start;
        if cn >= m_idx.len() {
            m_idx.resize(cn + 1, 0);
        }
        m_idx[cn] = m_flat.len() as u32;
        if cn >= dp.len() {
            dp.resize(
                cn + 1,
                BtOptNode {
                    price: u32::MAX,
                    off: 0,
                    ml: 0,
                    litlen: 0,
                    rep: [1, 4, 8],
                },
            );
        }

        let init_rep = [st.rep[0] as u32, st.rep[1] as u32, st.rep[2] as u32];
        let init_litlen = (chunk_start - anchor) as u32;
        if two_pass && n >= 2 << 20 {
            // Large multi-MB blocks: carry-forward BtPrice on stationary chunks (1 pass -> fast!),
            // and re-estimate via fast coarse pass 1 whenever a chunk's distribution shifts!
            let cur_h = chunk_hist16(&buf[chunk_start..chunk_end]);
            let need_reest = match &carry_prices {
                None => true,
                Some((_, prev_h)) => hist_shifted(prev_h, &cur_h),
            };
            let p_use = if need_reest {
                let init_p = BtPrice::init(&buf[chunk_start..chunk_end]);
                bt_dp_pass_chunk::<true>(
                    buf,
                    chunk_start,
                    chunk_end,
                    init_litlen,
                    init_rep,
                    cap,
                    &init_p,
                    m_idx,
                    m_flat,
                    dp,
                    trace,
                );
                BtPrice::from_trace(buf, chunk_start, chunk_end, anchor, init_rep, trace)
            } else {
                carry_prices.take().unwrap().0
            };
            bt_dp_pass_chunk::<false>(
                buf,
                chunk_start,
                chunk_end,
                init_litlen,
                init_rep,
                cap,
                &p_use,
                m_idx,
                m_flat,
                dp,
                trace,
            );
            let next_p = BtPrice::from_trace(buf, chunk_start, chunk_end, anchor, init_rep, trace);
            carry_prices = Some((next_p, cur_h));
        } else if two_pass {
            let init_p = BtPrice::init(&buf[chunk_start..chunk_end]);
            bt_dp_pass_chunk::<true>(
                buf,
                chunk_start,
                chunk_end,
                init_litlen,
                init_rep,
                cap,
                &init_p,
                m_idx,
                m_flat,
                dp,
                trace,
            );
            let p1 = BtPrice::from_trace(buf, chunk_start, chunk_end, anchor, init_rep, trace);
            if three_pass {
                // Coarse pass 2 converges prices in ~1/5th the time of an exact pass, then exact pass 3!
                bt_dp_pass_chunk::<true>(
                    buf,
                    chunk_start,
                    chunk_end,
                    init_litlen,
                    init_rep,
                    cap,
                    &p1,
                    m_idx,
                    m_flat,
                    dp,
                    trace,
                );
                let p2 = BtPrice::from_trace(buf, chunk_start, chunk_end, anchor, init_rep, trace);
                bt_dp_pass_chunk::<false>(
                    buf,
                    chunk_start,
                    chunk_end,
                    init_litlen,
                    init_rep,
                    cap,
                    &p2,
                    m_idx,
                    m_flat,
                    dp,
                    trace,
                );
            } else {
                bt_dp_pass_chunk::<false>(
                    buf,
                    chunk_start,
                    chunk_end,
                    init_litlen,
                    init_rep,
                    cap,
                    &p1,
                    m_idx,
                    m_flat,
                    dp,
                    trace,
                );
            }
        } else if level <= 10 {
            let init_p = BtPrice::init(&buf[chunk_start..chunk_end]);
            bt_dp_pass_chunk::<true>(
                buf,
                chunk_start,
                chunk_end,
                init_litlen,
                init_rep,
                cap,
                &init_p,
                m_idx,
                m_flat,
                dp,
                trace,
            );
        } else {
            let init_p = BtPrice::init(&buf[chunk_start..chunk_end]);
            bt_dp_pass_chunk::<false>(
                buf,
                chunk_start,
                chunk_end,
                init_litlen,
                init_rep,
                cap,
                &init_p,
                m_idx,
                m_flat,
                dp,
                trace,
            );
        }
        for &(rel_pos, ml, off) in trace.iter().rev() {
            let abs_pos = chunk_start + rel_pos;
            st.emit(s, anchor - prefix, abs_pos - prefix, ml, off);
            anchor = abs_pos + ml;
        }
        chunk_start = chunk_end;
    }
    st.lits.extend_from_slice(&s[anchor - prefix..]);

    let use_all_huff = fast_huff
        || (med_prefix && n >= 160 << 10)
        || (small_opt && st.lits.len() * 5 <= n);
    if use_all_huff {
        st.entropy = (0, 2);
    }
    let mode = if use_all_huff {
        0
    } else if level <= 10 && n >= 512 << 10 {
        3
    } else if med_prefix || small_opt {
        1
    } else if level >= 16 && n >= 2 << 20 {
        2
    } else {
        1
    };
    let per_page = if n >= 2 << 20 { 32_768 } else { 24_576 };
    // Avoid order-1 context decode overhead on < 2 MiB blocks (xml L22 has -5.5 KB headroom from tarlayout!).
    let try_ctx = level >= 17 && n >= 2 << 20;
    // Allow adaptive entropy-merged paging on any block >= 512 KiB (even low-command XML shards!)
    // or any block with enough commands.
    if !use_all_huff
        && st.tag.len() >= 12_288
        && (n >= 512 << 10 || st.tag.len() >= per_page + per_page / 2)
    {
        return pages::encode_v2(&st, per_page, mode, try_ctx);
    }

    let custom_lits = if !use_all_huff && (small_opt || med_prefix) {
        // Pure Mode 10 Huffman on medium/prefix-seeded literal streams keeps decode 1.1x+ faster than zstd!
        let mut fast_lits = Vec::new();
        ans::put_config(&st.lits, &mut fast_lits, 0.985, 0, (0, 2));
        Some(fast_lits)
    } else if try_ctx && st.lits.len() >= 4_096 && st.lits.len() * 8 <= n {
        let mut plain_lits = Vec::new();
        if mode == 2 {
            ans::put_optimal(&st.lits, &mut plain_lits);
        } else {
            ans::put_tight(&st.lits, &mut plain_lits);
        }
        let limit = plain_lits.len().saturating_sub(32);
        if let Some(ctx_lits) = crate::context::candidate_compact(&st.lits, None, limit) {
            Some(ctx_lits)
        } else {
            Some(plain_lits)
        }
    } else {
        None
    };

    let custom_tags = if try_ctx && st.tag.len() >= 4_096 && st.tag.len() * 8 <= n {
        let mut plain = Vec::new();
        if mode == 2 {
            ans::put_optimal(&st.tag, &mut plain);
        } else {
            ans::put_tight(&st.tag, &mut plain);
        }
        let limit = plain.len().saturating_sub(plain.len() / 128 + 32);
        if let Some(ctx) = crate::context::candidate_compact(&st.tag, None, limit) {
            Some(ctx)
        } else {
            Some(plain)
        }
    } else {
        None
    };

    let (codes, bits) = logoff::convert_offsets(&st);
    let custom_offs = if try_ctx && codes.len() >= 4_096 && codes.len() * 8 <= n {
        let mut plain = Vec::new();
        if mode == 2 {
            ans::put_optimal(&codes, &mut plain);
        } else {
            ans::put_tight(&codes, &mut plain);
        }
        let mut limit = plain.len().saturating_sub(plain.len() / 128 + 32);
        let mut best: Option<Vec<u8>> = None;
        if let Some(c) = crate::context::candidate_compact(&codes, Some(&st.tag), limit) {
            limit = c.len();
            best = Some(c);
        }
        if let Some(c) = crate::context::candidate_compact(&codes, None, limit) {
            best = Some(c);
        }
        if let Some(c) = best {
            Some(c)
        } else {
            Some(plain)
        }
    } else {
        None
    };

    logoff::put_with_tags(
        &st,
        mode,
        custom_tags.as_deref(),
        custom_lits.as_deref(),
        custom_offs.as_deref(),
        Some((&codes, &bits)),
    )
    })
}
#[allow(dead_code)]
pub(crate) fn optimal_parse<const PRICED: bool>(s: &[u8], level: u8) -> Vec<u8> {
    optimal_engine::<PRICED, 0>(s, level)
}
#[allow(dead_code)]
pub(crate) fn optimal_engine<const PRICED: bool, const BT: usize>(s: &[u8], level: u8) -> Vec<u8> {
    if s.len() < 16 {
        return quick::<1>(s, false);
    }
    let n = s.len();
    let min = if PRICED || level >= 14 { 3 } else { 4 };
    let mut near = if level >= 16 && BT == 0 {
        vec![[u32::MAX; 2]; n]
    } else {
        vec![]
    };
    if level >= 16 && BT == 0 {
        let mut x = Vec::with_capacity(n + 1);
        x.extend(s.iter().map(|&b| b as u32 + 1));
        x.push(0);
        let sa = crate::sorted::suffixes(&x, 257);
        drop(x);
        let mut stack = Vec::<u32>::with_capacity(4096);
        for &p in &sa {
            if p as usize == n {
                continue;
            }
            while let Some(&q) = stack.last() {
                if q < p {
                    break;
                }
                stack.pop();
                near[q as usize][1] = p;
            }
            if let Some(&q) = stack.last() {
                near[p as usize][0] = q;
            }
            stack.push(p);
        }
        drop(sa);
        drop(stack);
    }
    let mut tree = (BT != 0).then(|| crate::prefixtree::Tree::new(n));
    let mut counts = [0u32; 256];
    for &c in s {
        counts[c as usize] += 1;
    }
    let mut lit = [0u32; 256];
    for (i, c) in counts.into_iter().enumerate() {
        lit[i] = ((n as f64 / c.max(1) as f64).log2().clamp(2.5, 11.) * 16. + 9.) as u32;
    }
    let mut cost = vec![u32::MAX; n + 1];
    cost[0] = 0;
    // A zero-length step is a literal; its offset stores the previous match
    // distance so the repeat candidate is available on the next edge.
    let mut step = vec![(0u32, 1u32); n + 1];
    let mut h3 = vec![u32::MAX; 1 << 16];
    let mut h8 = vec![u32::MAX; 1 << 17];
    let mut h4b = vec![u32::MAX; 1 << 16];
    let mut h4 = vec![u32::MAX; 1 << 16];
    let mut h6 = vec![u32::MAX; 1 << 17];

    let mut gaps = if PRICED { vec![0u8; n + 1] } else { vec![] };
    let mut limit_long = 0;
    let cap = if level >= 20 { 96 } else { 64 };
    for i in 0..n {
        let base = cost[i];
        let prev = step[i].1;
        let gap = if PRICED { gaps[i] } else { 0 };
        let literal_price = lit[s[i] as usize];

        let literal = base + literal_price;
        if literal < cost[i + 1] {
            cost[i + 1] = literal;
            step[i + 1] = (0, prev);
            if PRICED {
                gaps[i + 1] = (gap + 1).min(15);
            }
        }
        if i + 8 > n {
            continue;
        }
        let w = word(s, i);
        let a = ((w as u32).wrapping_mul(0x9e3779b1) >> 16) as usize;
        let b = ((w << 16).wrapping_mul(0x9e3779b97f4a7c15) >> 47) as usize;
        let q = std::mem::replace(&mut h4[a], i as u32);
        let q2 = std::mem::replace(&mut h4b[a], q);
        let p3 = if min == 3 {
            std::mem::replace(
                &mut h3[((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> 48) as usize],
                i as u32,
            )
        } else {
            u32::MAX
        };
        let p8 = std::mem::replace(
            &mut h8[(w.wrapping_mul(0xa24baed4963ee407) >> 47) as usize],
            i as u32,
        );
        let r = std::mem::replace(&mut h6[b], i as u32);
        let rep = (i as u32).checked_sub(prev).unwrap_or(u32::MAX);
        let mut matches = [(u32::MAX, 0u32, 0usize); 8];
        let mut used = 0;
        let neighbors = if let Some(t) = &mut tree {
            t.insert::<BT>(s, i)
        } else if level >= 16 {
            near[i]
        } else {
            [u32::MAX; 2]
        };
        for cand in [rep, q, p3, r, q2, p8, neighbors[0], neighbors[1]] {
            if cand >= i as u32 {
                continue;
            }
            let p = cand as usize;
            let off = (i - p) as u32;
            if matches[..used].iter().any(|&(_, d, _)| d == off) {
                continue;
            }
            let xor = w ^ word(s, p);
            let mut len = (xor.trailing_zeros() / 8) as usize;
            if len < min || (len == 3 && off > 4096 && off != prev) {
                continue;
            }
            if xor == 0 {
                let bound = (n - i).min(cap);
                while len + 8 <= bound {
                    let z = word(s, i + len) ^ word(s, p + len);
                    len += (z.trailing_zeros() / 8) as usize;
                    if z != 0 {
                        break;
                    }
                }
                if len >= cap && i >= limit_long {
                    len += common(s, p + len, i + len);
                    if len > cap {
                        limit_long = i + len - cap / 2;
                    }
                }
            }
            let distance = if off == prev {
                24
            } else {
                48 + off.ilog2() * 16
            };

            matches[used] = (distance, off, len);
            used += 1;
        }
        matches[..used].sort_unstable_by_key(|e| e.0);
        let mut first = min;
        for &(dist, off, len) in &matches[..used] {
            if first > len {
                continue;
            }
            let base = base + dist;
            let mut k = first;
            loop {
                let length_price =
                    40 + (k - min + 1).ilog2() * 13 + if k >= 15 + min { 32 } else { 0 };

                let price = base + length_price;
                if price < cost[i + k] {
                    cost[i + k] = price;
                    step[i + k] = (k as u32, off);
                    if PRICED {
                        gaps[i + k] = 0;
                    }
                }
                if k == len {
                    break;
                }
                k = if k < 24 {
                    k + 1
                } else if k < 96 {
                    (k + 4).min(len)
                } else {
                    len
                };
            }
            first = len + 1;
        }
    }
    let mut seq = vec![];
    let mut at = n;
    while at > 0 {
        let (len, off) = step[at];
        if len == 0 {
            at -= 1;
        } else {
            at -= len as usize;
            seq.push((at, len as usize, off as usize));
        }
    }

    let mut st = Streams::sized(n);
    st.minimum = min;
    let mut at = 0;
    for &(i, l, o) in seq.iter().rev() {
        st.emit(s, at, i, l, o);
        at = i + l;
    }
    st.finish_policy(s, at, false, level >= 17)
}

#[inline(always)]
fn fastkey<const W: usize, const B: usize>(w: u64) -> usize {
    ((w << (64 - W * 8)).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - B)) as usize
}
#[inline(always)]
fn partial(s: &[u8], i: usize, w: u64, slot: u32, sig: u32) -> (usize, usize) {
    let p = slot as usize & MASK;
    if (slot ^ sig) > MASK as u32 || p >= i {
        return (0, 0);
    }
    let x = unsafe { s.as_ptr().add(p).cast::<u64>().read_unaligned() }.to_le() ^ w;
    ((x.trailing_zeros() / 8) as usize, p)
}

pub(crate) fn paired_cost<
    const W: usize,
    const B: usize,
    const TAIL: usize,
    const LAZY: bool,
    const PB: u32,
    const START: usize,
    const DEEP: bool,
    const OPT: usize,
>(
    s: &[u8],
) -> Vec<u8> {
    #[inline(always)]
    fn key<const W: usize, const B: usize, const OPT: usize>(w: u64) -> usize {
        if OPT & 4 == 0 {
            fastkey::<W, B>(w)
        } else {
            let h = (w << (64 - W * 8)).wrapping_mul(0x9e3779b97f4a7c15);
            (((h >> (64 - B - 2)) as usize) * 3) >> 4
        }
    }
    #[inline(always)]
    fn sig<const P: u32>(w: u64) -> u32 {
        (w as u32).wrapping_mul(0x9e3779b1) << P
    }
    #[inline(always)]
    fn part<const P: u32>(s: &[u8], i: usize, w: u64, slot: u32, sig: u32) -> (usize, usize) {
        if P == 21 {
            return partial(s, i, w, slot, sig);
        }
        let m = (1u32 << P) - 1;
        let p = (slot & m) as usize;
        if (slot ^ sig) > m || p >= i {
            return (0, 0);
        }
        (((w ^ word(s, p)).trailing_zeros() / 8) as usize, p)
    }
    let mut table = vec![0u32; if OPT & 4 == 0 { 1 << B } else { 3 << (B - 2) }];
    let mut st = Streams::sized(s.len());
    let mut i = 0;
    let mut anchor = 0;
    while i + 9 <= s.len() {
        let a = word(s, i);
        let b = word(s, i + 1);
        let ka = key::<W, B, OPT>(a);
        let kb = key::<W, B, OPT>(b);
        let sa = sig::<PB>(a);
        let sb = sig::<PB>(b);
        let pa = table[ka];
        let pb = table[kb];
        table[ka] = i as u32 | sa;
        table[kb] = (i + 1) as u32 | sb;
        let (mut la, mut pos) = part::<PB>(s, i, a, pa, sa);
        let (mut lb, p) = part::<PB>(s, i + 1, b, if ka == kb { i as u32 | sa } else { pb }, sb);
        if la == 4 && i - pos > 12000 {
            la = 0;
        }
        if lb == 4 && i + 1 - p > 12000 {
            lb = 0;
        }
        if DEEP && lb == 8 && la >= 6 {
            lb += common(s, p + 8, i + 9);
            if la == 8 {
                la += common(s, pos + 8, i + 8);
            }
        }
        if la < 4 && lb < 4 {
            i += 2;
            continue;
        }
        if la < 4
            || (LAZY
                && (lb >= la + 2
                    || (lb == la + 1
                        && (OPT & 3 == 2
                            || (OPT & 3 == 1 && i + 1 - p < (i - pos).saturating_mul(2))))))
        {
            i += 1;
            la = lb;
            pos = p;
        }
        if la == 8 {
            la += common(s, pos + 8, i + 8);
        }
        let off = i - pos;
        while i > anchor && pos > 0 && s[i - 1] == s[pos - 1] {
            i -= 1;
            pos -= 1;
            la += 1;
        }
        st.emit(s, anchor, i, la, off);
        let first = i + 2;
        for j in first..(first + START).min(i + la).min(s.len().saturating_sub(7)) {
            let w = word(s, j);
            table[key::<W, B, OPT>(w)] = j as u32 | sig::<PB>(w);
        }
        if OPT & 8 != 0 && la >= 14 {
            let j = i + la / 2;
            if j + 8 <= s.len() {
                let w = word(s, j);
                table[key::<W, B, OPT>(w)] = j as u32 | sig::<PB>(w);
            }
        }
        i += la;
        anchor = i;
        if i + 8 <= s.len() {
            for j in i - TAIL..i {
                let w = word(s, j);
                table[key::<W, B, OPT>(w)] = j as u32 | sig::<PB>(w);
            }
        }
    }
    st.finish(s, anchor, false)
}

#[cfg(test)]
mod preset_tests {
    use super::*;
    #[test]
    fn rejecting_a_short_match_after_lookahead() {
        let mut s = Vec::new();
        for i in 0..4000u32 {
            s.extend(b"abcd");
            s.extend(i.wrapping_mul(0x9e3779b1).to_le_bytes());
        }
        let b = dense::<false>(&s, 10, true);
        let mut d = vec![0; s.len()];
        decode(&b[1..], &mut d).unwrap();
        assert_eq!(d, s);
    }
    #[test]
    fn far_references_and_short_matches() {
        // Cover long offsets in both SIMD batches and the scalar tail.
        let mut s = vec![0u8; 3_010_000];
        let mut rng_state = 29u32;
        for q in &mut s {
            rng_state = rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
            *q = (rng_state >> 24) as u8;
        }
        let n = s.len();
        let mut st = Streams::sized(n);
        st.minimum = 3;
        let mut anchor = 0;
        for k in 0..75 {
            let pos = n - 470 + 6 * k;
            let old = k * 17;
            let ll = if k % 2 == 0 { 3 } else { 5 };
            s.copy_within(old..old + ll, pos);
            st.emit(&s, anchor, pos, ll, pos - old);
            anchor = pos + ll;
        }
        let b = st.finish(&s, anchor, false);
        assert_eq!(b[0], 17);
        let mut out = vec![0x65; s.len()];
        decode_min::<true, 3>(&b[1..], &mut out).unwrap();
        assert_eq!(s, out);
        assert!(decode_min::<true, 3>(&b[1..b.len() - 1], &mut out).is_err());
    }
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn mixed_far_lanes_advance_only_the_marked_offsets() {
        let codes = [
            255, 20, 255, 211, 255, 84, 212, 23, 255, 0, 1, 2, 3, 4, 5, 255,
        ];
        let low = [0x12; 16];
        let mid = [0x34; 16];
        let run = |bytes: &[u8], limit: usize| -> Result<([u32; 16], usize)> {
            let mut far = bytes;
            let mut out = [0; 16];
            let counts = unsafe {
                expand16::<true>(
                    codes.as_ptr(),
                    low.as_ptr(),
                    mid.as_ptr(),
                    out.as_mut_ptr(),
                    &mut far,
                    limit,
                )?
            };
            assert_eq!(counts, (8, 6));
            Ok((out, bytes.len() - far.len()))
        };
        // The unpadded scalar tail must match the padded vector path.
        let mut single = [0; 16];
        single[..5].copy_from_slice(&[0, 1, 5, 10, 42]);
        let (dense, consumed) = run(&single, 8 << 20).unwrap();
        assert_eq!(consumed, 5);
        assert_eq!(run(&single[..5], 8 << 20).unwrap(), (dense, 5));
        assert_eq!(
            dense,
            [
                0x2b3412, 20, 0x2c3412, 0x7f12, 0x303412, 0x12, 0x3412, 23, 0x353412, 0, 1, 2, 3,
                4, 5, 0x553412
            ]
        );
        let (multi, consumed) = run(&[0x81, 1, 1, 5, 10, 42], 16 << 20).unwrap();
        assert_eq!(consumed, 6);
        assert_eq!(multi[0], 0xac3412);
        assert_eq!(multi[1..], dense[1..]);
        assert!(run(&single[..4], 8 << 20).is_err());
        assert!(run(&[0x80], 8 << 20).is_err());
        assert!(run(&single, 1 << 20).is_err());
    }
}

pub(crate) mod pages;

pub(crate) mod dspan;

#[cfg(target_arch = "aarch64")]
mod emitoffset;

#[cfg(target_arch = "aarch64")]
mod lengthword;

#[cfg(target_arch = "aarch64")]
mod pairhead;

mod quicktwo;
#[cfg(target_arch = "aarch64")]
pub(crate) mod sharedentropy;
