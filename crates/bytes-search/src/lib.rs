//! Guion's own byte and substring search.
//!
//! Single bytes are found a block at a time with plain safe loops the compiler turns into vector
//! compares; substrings are found with a rare-byte prefilter backed by the Two-Way algorithm, so the
//! worst case is linear in the haystack. Nothing here is `unsafe` and nothing depends on another
//! crate.

#![forbid(unsafe_code)]

mod finder;

pub(crate) use finder_support::{find_candidates, find_pair};

pub use finder::{byte_rank, find, find_iter, FindIter, Finder};

/// Bytes examined per block by the scanners; wide enough that the compiler uses full vector
/// registers, narrow enough that the position of a hit is found with one short scan.
const BLOCK: usize = 64;

#[inline(always)]
fn splat(byte: u8) -> u64 {
    u64::from(byte) * LOW_BIT
}

/// The first hit in a short slice, eight bytes to a step. `word` flags the bytes of a word that
/// hit (see `zero_bytes`); `hit` tests one byte for the unaligned tail. `base` is added to the
/// index found.
#[inline(always)]
fn short_first(
    hay: &[u8],
    base: usize,
    word: impl Fn(u64) -> u64,
    hit: impl Fn(u8) -> bool,
) -> Option<usize> {
    let (words, tail) = hay.as_chunks::<8>();
    for (index, chunk) in words.iter().enumerate() {
        let flagged = word(u64::from_le_bytes(*chunk));
        if flagged != 0 {
            return Some(base + index * 8 + (flagged.trailing_zeros() / 8) as usize);
        }
    }
    tail.iter()
        .position(|&byte| hit(byte))
        .map(|offset| base + words.len() * 8 + offset)
}

macro_rules! forward_scan {
    ($haystack:expr, $hit:expr, $word:expr) => {{
        let haystack: &[u8] = $haystack;
        if haystack.len() < 64 {
            return short_first(haystack, 0, $word, $hit);
        }
        // Hits are often close (field separators), so the first 16 bytes get a cheap look of
        // their own before the long-range blocks.
        let (head, rest) = match haystack.split_first_chunk::<16>() {
            Some((head, rest)) => (Some(head), rest),
            None => (None, haystack),
        };
        let mut base = 0;
        if let Some(head) = head {
            let mut any = 0u8;
            for &byte in head {
                any |= u8::from($hit(byte));
            }
            if any != 0 {
                return head.iter().position(|&byte| $hit(byte));
            }
            base = 16;
        }
        let (blocks, remainder) = rest.as_chunks::<BLOCK>();
        for (index, block) in blocks.iter().enumerate() {
            let mut any = 0u8;
            for &byte in block {
                any |= u8::from($hit(byte));
            }
            if any != 0 {
                for (quarter, sixteen) in block.as_chunks::<16>().0.iter().enumerate() {
                    let mut hits = 0u8;
                    for &byte in sixteen {
                        hits |= u8::from($hit(byte));
                    }
                    if hits != 0 {
                        return sixteen
                            .iter()
                            .position(|&byte| $hit(byte))
                            .map(|offset| base + index * BLOCK + quarter * 16 + offset);
                    }
                }
            }
        }
        short_first(remainder, base + blocks.len() * BLOCK, $word, $hit)
    }};
}

macro_rules! reverse_scan {
    ($haystack:expr, $hit:expr) => {{
        let haystack: &[u8] = $haystack;
        let (remainder, blocks) = haystack.as_rchunks::<BLOCK>();
        for (index, block) in blocks.iter().enumerate().rev() {
            let mut any = 0u8;
            for &byte in block {
                any |= u8::from($hit(byte));
            }
            if any != 0 {
                return block
                    .iter()
                    .rposition(|&byte| $hit(byte))
                    .map(|offset| remainder.len() + index * BLOCK + offset);
            }
        }
        remainder.iter().rposition(|&byte| $hit(byte))
    }};
}

/// The index of the first `needle` byte in `haystack`.
pub fn find_byte(needle: u8, haystack: &[u8]) -> Option<usize> {
    let rep = splat(needle);
    forward_scan!(haystack, |byte| byte == needle, |word| zero_bytes(
        word ^ rep
    ))
}

/// The index of the first byte equal to either of two bytes.
pub fn find_byte2(first: u8, second: u8, haystack: &[u8]) -> Option<usize> {
    let (a, b) = (splat(first), splat(second));
    forward_scan!(
        haystack,
        |byte| (byte == first) | (byte == second),
        |word| zero_bytes(word ^ a) | zero_bytes(word ^ b)
    )
}

/// The index of the first byte equal to any of three bytes.
pub fn find_byte3(first: u8, second: u8, third: u8, haystack: &[u8]) -> Option<usize> {
    let (a, b, c) = (splat(first), splat(second), splat(third));
    forward_scan!(
        haystack,
        |byte| (byte == first) | (byte == second) | (byte == third),
        |word| zero_bytes(word ^ a) | zero_bytes(word ^ b) | zero_bytes(word ^ c)
    )
}

/// The index of the last `needle` byte in `haystack`.
pub fn rfind_byte(needle: u8, haystack: &[u8]) -> Option<usize> {
    reverse_scan!(haystack, |byte| byte == needle)
}

/// The index of the last byte equal to either of two bytes.
pub fn rfind_byte2(first: u8, second: u8, haystack: &[u8]) -> Option<usize> {
    reverse_scan!(haystack, |byte| (byte == first) | (byte == second))
}

/// The index of the last byte equal to any of three bytes.
pub fn rfind_byte3(first: u8, second: u8, third: u8, haystack: &[u8]) -> Option<usize> {
    reverse_scan!(haystack, |byte| (byte == first)
        | (byte == second)
        | (byte == third))
}

/// The number of `needle` bytes in `haystack`.
///
/// Eight blocks of 32 bytes are counted in one u8 lane each (at most 8 per lane), those lanes are
/// folded into u16 lanes, and the u16 lanes are summed once per 1 MiB so the horizontal sum stays
/// off the hot path.
#[inline(never)]
pub fn count_byte(needle: u8, haystack: &[u8]) -> usize {
    let mut total = 0;
    for part in haystack.chunks(256 * 4096) {
        let (rounds, rest) = part.as_chunks::<256>();
        let mut wide = [0u16; 32];
        for round in rounds {
            let mut lanes = [0u8; 32];
            for sub in round.as_chunks::<32>().0 {
                for (lane, &byte) in lanes.iter_mut().zip(sub) {
                    *lane += u8::from(byte == needle);
                }
            }
            for (sum, &lane) in wide.iter_mut().zip(&lanes) {
                *sum += u16::from(lane);
            }
        }
        total += wide.iter().map(|&sum| usize::from(sum)).sum::<usize>();
        total += rest.iter().filter(|&&byte| byte == needle).count();
    }
    total
}

/// Which bytes an iterator looks for.
#[derive(Clone, Copy)]
enum Wanted {
    One(u8),
    Two(u8, u8),
    Three(u8, u8, u8),
}

/// The indices of every byte equal to one of up to three bytes, front to back.
///
/// Dense hits (a separator every few bytes) are read eight bytes at a time as a bit mask; long
/// stretches without a hit are skipped with the block scanners.
#[derive(Clone)]
pub struct ByteIter<'h> {
    wanted: Wanted,
    haystack: &'h [u8],
    at: usize,
    end: usize,
    /// High bit of each byte of the word starting at `word_base` that is a hit, not yet returned.
    mask: u64,
    word_base: usize,
}

const LOW_7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
const LOW_BIT: u64 = 0x0101_0101_0101_0101;

/// The high bit of every zero byte of `word` and of no other byte.
#[inline(always)]
fn zero_bytes(word: u64) -> u64 {
    let carried = (word & LOW_7).wrapping_add(LOW_7);
    !(carried | word | LOW_7)
}

impl<'h> ByteIter<'h> {
    fn new(wanted: Wanted, haystack: &'h [u8]) -> Self {
        Self {
            wanted,
            haystack,
            at: 0,
            end: haystack.len(),
            mask: 0,
            word_base: 0,
        }
    }

    fn find_in(&self, slice: &[u8]) -> Option<usize> {
        match self.wanted {
            Wanted::One(a) => find_byte(a, slice),
            Wanted::Two(a, b) => find_byte2(a, b, slice),
            Wanted::Three(a, b, c) => find_byte3(a, b, c, slice),
        }
    }

    fn rfind_in(&self, slice: &[u8]) -> Option<usize> {
        match self.wanted {
            Wanted::One(a) => rfind_byte(a, slice),
            Wanted::Two(a, b) => rfind_byte2(a, b, slice),
            Wanted::Three(a, b, c) => rfind_byte3(a, b, c, slice),
        }
    }

    /// The hit flags of the eight bytes at `at`.
    #[inline(always)]
    fn word_flags(&self, word: u64) -> u64 {
        match self.wanted {
            Wanted::One(a) => zero_bytes(word ^ (u64::from(a) * LOW_BIT)),
            Wanted::Two(a, b) => {
                zero_bytes(word ^ (u64::from(a) * LOW_BIT))
                    | zero_bytes(word ^ (u64::from(b) * LOW_BIT))
            }
            Wanted::Three(a, b, c) => {
                zero_bytes(word ^ (u64::from(a) * LOW_BIT))
                    | zero_bytes(word ^ (u64::from(b) * LOW_BIT))
                    | zero_bytes(word ^ (u64::from(c) * LOW_BIT))
            }
        }
    }
}

impl Iterator for ByteIter<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        loop {
            if self.mask != 0 {
                let bit = self.mask.trailing_zeros() as usize / 8;
                self.mask &= self.mask - 1;
                return Some(self.word_base + bit);
            }
            if self.at >= self.end {
                return None;
            }
            let rest = &self.haystack[self.at..self.end];
            let Some((word, _)) = rest.split_first_chunk::<8>() else {
                let found = self.find_in(rest)? + self.at;
                self.at = found + 1;
                return Some(found);
            };
            let flags = self.word_flags(u64::from_le_bytes(*word));
            if flags != 0 {
                self.word_base = self.at;
                self.at += 8;
                self.mask = flags;
                continue;
            }
            // Nothing in this word: jump to the next hit with the block scanner and read the word
            // that starts there.
            match self.find_in(&rest[8..]) {
                Some(offset) => self.at += 8 + offset,
                None => {
                    self.at = self.end;
                    return None;
                }
            }
        }
    }

    fn count(self) -> usize {
        let slice = &self.haystack[self.at.min(self.end)..self.end];
        self.mask.count_ones() as usize
            + match self.wanted {
                Wanted::One(a) => count_byte(a, slice),
                Wanted::Two(a, b) => count_matching(slice, |byte| (byte == a) | (byte == b)),
                Wanted::Three(a, b, c) => {
                    count_matching(slice, |byte| (byte == a) | (byte == b) | (byte == c))
                }
            }
    }
}

#[inline(never)]
fn count_matching(haystack: &[u8], hit: impl Fn(u8) -> bool) -> usize {
    let mut total = 0;
    let (rounds, rest) = haystack.as_chunks::<256>();
    for round in rounds {
        let mut lanes = [0u8; 32];
        for sub in round.as_chunks::<32>().0 {
            for (lane, &byte) in lanes.iter_mut().zip(sub) {
                *lane += u8::from(hit(byte));
            }
        }
        total += lanes.iter().map(|&lane| usize::from(lane)).sum::<usize>();
    }
    total + rest.iter().filter(|&&byte| hit(byte)).count()
}

impl DoubleEndedIterator for ByteIter<'_> {
    fn next_back(&mut self) -> Option<usize> {
        if self.mask != 0 {
            // Hand the pending hits of the current word back to the scanner.
            self.at = self.word_base + self.mask.trailing_zeros() as usize / 8;
            self.mask = 0;
        }
        if self.at >= self.end {
            return None;
        }
        let found = self.rfind_in(&self.haystack[self.at..self.end])? + self.at;
        self.end = found;
        Some(found)
    }
}

/// The positions of every `needle` byte, front to back.
pub fn find_byte_iter(needle: u8, haystack: &[u8]) -> ByteIter<'_> {
    ByteIter::new(Wanted::One(needle), haystack)
}

/// The positions of every byte equal to either of two bytes.
pub fn find_byte2_iter(first: u8, second: u8, haystack: &[u8]) -> ByteIter<'_> {
    ByteIter::new(Wanted::Two(first, second), haystack)
}

/// The positions of every byte equal to any of three bytes.
pub fn find_byte3_iter(first: u8, second: u8, third: u8, haystack: &[u8]) -> ByteIter<'_> {
    ByteIter::new(Wanted::Three(first, second, third), haystack)
}

mod finder_support {
    /// Candidate scans work in smaller blocks than the single-byte scanners: needles that match
    /// often leave a hit within a few dozen bytes.
    const BLOCK: usize = 32;
    const BLOCK_PAIR: usize = 64;

    #[inline(always)]
    fn word(block: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(*block[at..].first_chunk::<8>().unwrap())
    }

    /// The first index at which `x[i] == a` and `y[i] == b`, given that there is one.
    #[inline(always)]
    fn locate_pair(x: &[u8; BLOCK_PAIR], y: &[u8; BLOCK_PAIR], a: u8, b: u8) -> usize {
        locate_pair_in(x, y, a, b)
    }

    #[inline(always)]
    fn locate_pair_in<const N: usize>(x: &[u8; N], y: &[u8; N], a: u8, b: u8) -> usize {
        for k in 0..N / 8 {
            let flags = super::zero_bytes(word(x, k * 8) ^ (u64::from(a) * super::LOW_BIT))
                & super::zero_bytes(word(y, k * 8) ^ (u64::from(b) * super::LOW_BIT));
            if flags != 0 {
                return k * 8 + flags.trailing_zeros() as usize / 8;
            }
        }
        0
    }

    /// The first index at which all four blocks hold their wanted byte, given that there is one.
    #[inline(always)]
    fn locate_four(blocks: [&[u8; BLOCK]; 4], x: [u8; 4]) -> usize {
        for k in 0..BLOCK / 8 {
            let mut flags = u64::MAX;
            for (block, byte) in blocks.iter().zip(x) {
                flags &=
                    super::zero_bytes(word(*block, k * 8) ^ (u64::from(byte) * super::LOW_BIT));
            }
            if flags != 0 {
                return k * 8 + flags.trailing_zeros() as usize / 8;
            }
        }
        0
    }

    /// The first index `i` at which `s[k][i] == x[k]` for the four slices; the slices are one
    /// haystack seen at four offsets and have one length. The index is a candidate start for a
    /// needle whose bytes `x[k]` sit at those offsets.
    pub(crate) fn find_candidates(s: [&[u8]; 4], x: [u8; 4]) -> Option<usize> {
        debug_assert!(s.iter().all(|slice| slice.len() == s[0].len()));
        let mut base = 0;
        if s[0].len() >= BLOCK {
            let h0 = s[0].first_chunk::<BLOCK>().unwrap();
            let h1 = s[1].first_chunk::<BLOCK>().unwrap();
            let h2 = s[2].first_chunk::<BLOCK>().unwrap();
            let h3 = s[3].first_chunk::<BLOCK>().unwrap();
            let mut any = 0u8;
            for j in 0..BLOCK {
                any |=
                    u8::from((h0[j] == x[0]) & (h1[j] == x[1]) & (h2[j] == x[2]) & (h3[j] == x[3]));
            }
            if any != 0 {
                return Some(locate_four([h0, h1, h2, h3], x));
            }
            base = BLOCK;
        }
        let (c0, t0) = s[0][base..].as_chunks::<BLOCK>();
        let (c1, t1) = s[1][base..].as_chunks::<BLOCK>();
        let (c2, t2) = s[2][base..].as_chunks::<BLOCK>();
        let (c3, t3) = s[3][base..].as_chunks::<BLOCK>();
        for (index, (((b0, b1), b2), b3)) in c0.iter().zip(c1).zip(c2).zip(c3).enumerate() {
            let mut any = 0u8;
            for j in 0..BLOCK {
                any |=
                    u8::from((b0[j] == x[0]) & (b1[j] == x[1]) & (b2[j] == x[2]) & (b3[j] == x[3]));
            }
            if any != 0 {
                return Some(base + index * BLOCK + locate_four([b0, b1, b2, b3], x));
            }
        }
        (0..t0.len())
            .find(|&j| (t0[j] == x[0]) & (t1[j] == x[1]) & (t2[j] == x[2]) & (t3[j] == x[3]))
            .map(|offset| base + c0.len() * BLOCK + offset)
    }

    /// The first index `i` with `first[i] == a` and `second[i] == b`; the slices have one length.
    pub(crate) fn find_pair(first: &[u8], second: &[u8], a: u8, b: u8) -> Option<usize> {
        debug_assert_eq!(first.len(), second.len());
        let mut base = 0;
        if let (Some(h1), Some(h2)) = (first.first_chunk::<32>(), second.first_chunk::<32>()) {
            let mut any = 0u8;
            for j in 0..32 {
                any |= u8::from((h1[j] == a) & (h2[j] == b));
            }
            if any != 0 {
                return Some(locate_pair_in(h1, h2, a, b));
            }
            base = 32;
            if let (Some(h1), Some(h2)) = (
                first[32..].first_chunk::<32>(),
                second[32..].first_chunk::<32>(),
            ) {
                let mut any = 0u8;
                for j in 0..32 {
                    any |= u8::from((h1[j] == a) & (h2[j] == b));
                }
                if any != 0 {
                    return Some(32 + locate_pair_in(h1, h2, a, b));
                }
                base = 64;
            }
        }
        let (c1, t1) = first[base..].as_chunks::<BLOCK_PAIR>();
        let (c2, t2) = second[base..].as_chunks::<BLOCK_PAIR>();
        for (index, (x, y)) in c1.iter().zip(c2).enumerate() {
            let mut any = 0u8;
            for j in 0..BLOCK_PAIR {
                any |= u8::from((x[j] == a) & (y[j] == b));
            }
            if any != 0 {
                return Some(base + index * BLOCK_PAIR + locate_pair(x, y, a, b));
            }
        }
        (0..t1.len())
            .find(|&j| (t1[j] == a) & (t2[j] == b))
            .map(|offset| base + c1.len() * BLOCK_PAIR + offset)
    }
}
