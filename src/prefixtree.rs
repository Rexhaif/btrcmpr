// Each new suffix becomes its bucket's root. Repartition the old search path
// around it; untouched subtrees retain their lexicographic order.
pub(crate) struct Tree {
    roots: Vec<u32>,
    links: Vec<u32>,
    hash_bits: u32,
}
impl Tree {
    pub(crate) fn empty() -> Self {
        Self {
            roots: Vec::new(),
            links: Vec::new(),
            hash_bits: 12,
        }
    }
    pub(crate) fn new(n: usize) -> Self {
        let mut t = Self::empty();
        t.reset(n);
        t
    }
    pub(crate) fn reset(&mut self, n: usize) {
        self.reset_cap(n, 18);
    }
    pub(crate) fn reset_cap(&mut self, n: usize, max_bits: u32) {
        let hash_bits = n
            .max(1)
            .next_power_of_two()
            .trailing_zeros()
            .saturating_sub(1)
            .clamp(11, max_bits);
        self.hash_bits = hash_bits;
        let rsz = 1usize << hash_bits;
        if self.roots.len() < rsz {
            self.roots.resize(rsz, 0);
        }
        self.roots[..rsz].fill(0);
        let lsz = 2 * n;
        if self.links.len() < lsz {
            self.links.resize(lsz, 0);
        }
        // Note: links[2*p], links[2*p+1] are always written before read when p becomes a root.
    }
    #[inline(always)]
    fn key4(&self, w: u64) -> usize {
        ((w as u32).wrapping_mul(0x9e3779b1) >> (32 - self.hash_bits)) as usize
    }
    #[inline(always)]
    fn key5(&self, w: u64) -> usize {
        ((w << 24).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - self.hash_bits)) as usize
    }
    #[inline(always)]
    fn key6(&self, w: u64) -> usize {
        ((w << 16).wrapping_mul(0xcf1bbcdcb7a56463) >> (64 - self.hash_bits)) as usize
    }
    #[inline]
    pub(crate) fn insert<const DEPTH: usize>(&mut self, s: &[u8], p: usize) -> [u32; 2] {
        let w = crate::lz::word(s, p);
        let key = ((w << 40).wrapping_mul(0x9e3779b97f4a7c15) >> (64 - self.hash_bits)) as usize;
        let mut cur = std::mem::replace(&mut self.roots[key], p as u32 + 1);
        let mut left = 2 * p;
        let mut right = left + 1;
        let (mut lower, mut upper) = (0usize, 0usize);
        let (mut best, mut out) = (2, [u32::MAX; 2]);
        let cap = (s.len() - p).min(64);
        for _ in 0..DEPTH {
            if cur == 0 {
                break;
            }
            let q = (cur - 1) as usize;
            let mut l = lower.min(upper);
            while l + 8 <= cap {
                let diff = crate::lz::word(s, p + l) ^ crate::lz::word(s, q + l);
                l += diff.trailing_zeros() as usize / 8;
                if diff != 0 {
                    break;
                }
            }
            while l < cap && s[p + l] == s[q + l] {
                l += 1;
            }
            if l > best {
                out = [cur - 1, out[0]];
                best = l;
            }
            if l == cap {
                self.links[left] = self.links[2 * q];
                self.links[right] = self.links[2 * q + 1];
                return out;
            }
            if s[q + l] < s[p + l] {
                self.links[left] = cur;
                left = 2 * q + 1;
                cur = self.links[left];
                lower = l;
            } else {
                self.links[right] = cur;
                right = 2 * q;
                cur = self.links[right];
                upper = l;
            }
        }
        self.links[left] = 0;
        self.links[right] = 0;
        out
    }

    /// Insert `p` into the 3-byte-hashed Binary Tree and append ALL Pareto-optimal
    /// matches `(len, off)` (increasing length >= 3, increasing distance) into `flat`.
    #[inline]
    pub(crate) fn insert_collect(
        &mut self,
        s: &[u8],
        p: usize,
        depth: usize,
        cap_len: usize,
        flat: &mut Vec<(u32, u32)>,
    ) -> (usize, usize) {
        if p + 8 > s.len() {
            return (0, 0);
        }
        let ptr = s.as_ptr();
        let w = unsafe { ptr.add(p).cast::<u64>().read_unaligned() }.to_le();
        let key = self.key4(w);
        let mut cur = std::mem::replace(&mut self.roots[key], p as u32 + 1);
        let mut left = 2 * p;
        let mut right = left + 1;
        let (mut lower, mut upper) = (0usize, 0usize);
        let mut best = 3usize;
        let mut best_off = 0usize;
        let cap = (s.len() - p).min(cap_len);
        for _ in 0..depth {
            if cur == 0 {
                break;
            }
            let q = (cur - 1) as usize;
            let mut l = lower.min(upper);
            while l + 8 <= cap {
                let a = unsafe { ptr.add(p + l).cast::<u64>().read_unaligned() }.to_le();
                let b = unsafe { ptr.add(q + l).cast::<u64>().read_unaligned() }.to_le();
                let diff = a ^ b;
                if diff != 0 {
                    l += (diff.trailing_zeros() / 8) as usize;
                    break;
                }
                l += 8;
            }
            while l < cap && unsafe { *ptr.add(p + l) == *ptr.add(q + l) } {
                l += 1;
            }
            if l > best {
                best = l;
                best_off = p - q;
                flat.push((l as u32, best_off as u32));
                if l >= cap {
                    self.links[left] = self.links[2 * q];
                    self.links[right] = self.links[2 * q + 1];
                    return (best, best_off);
                }
            }
            if unsafe { *ptr.add(q + l) < *ptr.add(p + l) } {
                self.links[left] = cur;
                left = 2 * q + 1;
                cur = self.links[left];
                lower = l;
            } else {
                self.links[right] = cur;
                right = 2 * q;
                cur = self.links[right];
                upper = l;
            }
        }
        self.links[left] = 0;
        self.links[right] = 0;
        (if best_off != 0 { best } else { 0 }, best_off)
    }

    /// Insert `p` into the K-byte-hashed Binary Tree (`K = 4 | 5 | 6`) and return the single best
    /// `(len, off, score)` match in registers (zero vector allocation, rep-aware scoring).
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn insert_best_rep_k<const K: usize>(
        &mut self,
        s: &[u8],
        p: usize,
        depth: usize,
        cap_len: usize,
        rep: [usize; 3],
    ) -> (usize, usize, isize) {
        if p + 8 > s.len() {
            return (0, 0, -1000);
        }
        let ptr = s.as_ptr();
        let w = unsafe { ptr.add(p).cast::<u64>().read_unaligned() }.to_le();
        let key = if K == 6 {
            self.key6(w)
        } else if K == 5 {
            self.key5(w)
        } else {
            self.key4(w)
        };
        let mut cur = std::mem::replace(&mut self.roots[key], p as u32 + 1);
        let mut left = 2 * p;
        let mut right = left + 1;
        let (mut lower, mut upper) = (0usize, 0usize);
        let mut best = 0usize;
        let mut best_off = 0usize;
        let mut best_score = -1000isize;
        let cap = (s.len() - p).min(cap_len);
        for _ in 0..depth {
            if cur == 0 {
                break;
            }
            let q = (cur - 1) as usize;
            let mut l = lower.min(upper);
            while l + 8 <= cap {
                let a = unsafe { ptr.add(p + l).cast::<u64>().read_unaligned() }.to_le();
                let b = unsafe { ptr.add(q + l).cast::<u64>().read_unaligned() }.to_le();
                let diff = a ^ b;
                if diff != 0 {
                    l += (diff.trailing_zeros() / 8) as usize;
                    break;
                }
                l += 8;
            }
            while l < cap && unsafe { *ptr.add(p + l) == *ptr.add(q + l) } {
                l += 1;
            }
            if l >= 4 {
                let off = p - q;
                if l > 4 || off <= 524_288 || off == rep[0] || off == rep[1] {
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
                    let sc = (l as isize) * 6 - ob;
                    if sc > best_score {
                        best = l;
                        best_off = off;
                        best_score = sc;
                    }
                }
                if l >= cap {
                    self.links[left] = self.links[2 * q];
                    self.links[right] = self.links[2 * q + 1];
                    return (best, best_off, best_score);
                }
            }
            if unsafe { *ptr.add(q + l) < *ptr.add(p + l) } {
                self.links[left] = cur;
                left = 2 * q + 1;
                cur = self.links[left];
                lower = l;
            } else {
                self.links[right] = cur;
                right = 2 * q;
                cur = self.links[right];
                upper = l;
            }
        }
        self.links[left] = 0;
        self.links[right] = 0;
        (best, best_off, best_score)
    }

    /// Insert `p` and return only the single best `(len, off)` match (no vector allocation).
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn insert_best5(
        &mut self,
        s: &[u8],
        p: usize,
        depth: usize,
        cap_len: usize,
    ) -> (usize, usize) {
        self.insert_best_k::<5>(s, p, depth, cap_len)
    }
    #[inline]
    fn insert_best_k<const K: usize>(
        &mut self,
        s: &[u8],
        p: usize,
        depth: usize,
        cap_len: usize,
    ) -> (usize, usize) {
        if p + 8 > s.len() {
            return (0, 0);
        }
        let ptr = s.as_ptr();
        let w = unsafe { ptr.add(p).cast::<u64>().read_unaligned() }.to_le();
        let key = if K == 5 { self.key5(w) } else { self.key4(w) };
        let mut cur = std::mem::replace(&mut self.roots[key], p as u32 + 1);
        let mut left = 2 * p;
        let mut right = left + 1;
        let (mut lower, mut upper) = (0usize, 0usize);
        let mut best = 3usize;
        let mut best_off = 0usize;
        let mut best_score = 0isize;
        let cap = (s.len() - p).min(cap_len);
        for _ in 0..depth {
            if cur == 0 {
                break;
            }
            let q = (cur - 1) as usize;
            let mut l = lower.min(upper);
            while l + 8 <= cap {
                let a = unsafe { ptr.add(p + l).cast::<u64>().read_unaligned() }.to_le();
                let b = unsafe { ptr.add(q + l).cast::<u64>().read_unaligned() }.to_le();
                let diff = a ^ b;
                if diff != 0 {
                    l += (diff.trailing_zeros() / 8) as usize;
                    break;
                }
                l += 8;
            }
            while l < cap && unsafe { *ptr.add(p + l) == *ptr.add(q + l) } {
                l += 1;
            }
            if l >= 4 {
                let off = p - q;
                let sc = (l as isize) * 6 - (off.ilog2() as isize);
                if sc > best_score {
                    best = l;
                    best_off = off;
                    best_score = sc;
                }
                if l >= cap {
                    self.links[left] = self.links[2 * q];
                    self.links[right] = self.links[2 * q + 1];
                    return (best, best_off);
                }
            }
            if unsafe { *ptr.add(q + l) < *ptr.add(p + l) } {
                self.links[left] = cur;
                left = 2 * q + 1;
                cur = self.links[left];
                lower = l;
            } else {
                self.links[right] = cur;
                right = 2 * q;
                cur = self.links[right];
                upper = l;
            }
        }
        self.links[left] = 0;
        self.links[right] = 0;
        (if best_off != 0 { best } else { 0 }, best_off)
    }

    #[inline]
    pub(crate) fn insert_only(&mut self, s: &[u8], p: usize, depth: usize, cap_len: usize) {
        self.insert_only_k::<4>(s, p, depth, cap_len)
    }
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn insert_only5(&mut self, s: &[u8], p: usize, depth: usize, cap_len: usize) {
        self.insert_only_k::<5>(s, p, depth, cap_len)
    }
    #[inline]
    pub(crate) fn insert_only_k<const K: usize>(
        &mut self,
        s: &[u8],
        p: usize,
        depth: usize,
        cap_len: usize,
    ) {
        if p + 8 > s.len() {
            return;
        }
        let ptr = s.as_ptr();
        let w = unsafe { ptr.add(p).cast::<u64>().read_unaligned() }.to_le();
        let key = if K == 6 {
            self.key6(w)
        } else if K == 5 {
            self.key5(w)
        } else {
            self.key4(w)
        };
        let mut cur = std::mem::replace(&mut self.roots[key], p as u32 + 1);
        let mut left = 2 * p;
        let mut right = left + 1;
        let (mut lower, mut upper) = (0usize, 0usize);
        let cap = (s.len() - p).min(cap_len);
        for _ in 0..depth {
            if cur == 0 {
                break;
            }
            let q = (cur - 1) as usize;
            let mut l = lower.min(upper);
            while l + 8 <= cap {
                let a = unsafe { ptr.add(p + l).cast::<u64>().read_unaligned() }.to_le();
                let b = unsafe { ptr.add(q + l).cast::<u64>().read_unaligned() }.to_le();
                let diff = a ^ b;
                if diff != 0 {
                    l += (diff.trailing_zeros() / 8) as usize;
                    break;
                }
                l += 8;
            }
            while l < cap && unsafe { *ptr.add(p + l) == *ptr.add(q + l) } {
                l += 1;
            }
            if l >= cap {
                self.links[left] = self.links[2 * q];
                self.links[right] = self.links[2 * q + 1];
                return;
            }
            if unsafe { *ptr.add(q + l) < *ptr.add(p + l) } {
                self.links[left] = cur;
                left = 2 * q + 1;
                cur = self.links[left];
                lower = l;
            } else {
                self.links[right] = cur;
                right = 2 * q;
                cur = self.links[right];
                upper = l;
            }
        }
        self.links[left] = 0;
        self.links[right] = 0;
    }
}
