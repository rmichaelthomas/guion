//! Substring search: a rare-byte prefilter in front of the Two-Way algorithm.
//!
//! A `Finder` is built once for a needle and searches any number of haystacks. A search looks for
//! the needle's rarest byte with the block scanner and checks the needle around each hit. When too
//! many hits turn out to be false (a haystack that is mostly the needle's rare byte) it hands the
//! rest of the haystack to Two-Way, which is linear whatever the input, so no haystack takes
//! quadratic time.

use crate::find_byte;
use guion_sort::ColdSort as _;

/// How common each byte is in typical text, 0 (never) to 255 (very common): the prefilter looks for
/// the needle byte with the lowest rank.
const RANK: [u8; 256] = build_rank();

/// How common the byte is in typical text, 0 (never) to 255 (very common).
pub fn byte_rank(byte: u8) -> u8 {
    RANK[usize::from(byte)]
}

const fn build_rank() -> [u8; 256] {
    let mut rank = [0u8; 256];
    let mut byte = 0;
    while byte < 256 {
        rank[byte] = match byte as u8 {
            b' ' => 255,
            b'e' => 250,
            b't' | b'a' | b'o' => 245,
            b'i' | b'n' | b's' | b'r' => 240,
            b'h' | b'l' | b'd' | b'c' | b'u' => 225,
            b'm' | b'f' | b'p' | b'g' | b'w' | b'y' | b'b' => 205,
            b'v' | b'k' => 165,
            b'x' | b'j' | b'q' | b'z' => 120,
            b'\n' | b',' | b'.' | b'-' | b'_' | b'"' | b'\'' | b'/' | b':' => 190,
            b'0'..=b'9' => 180,
            b'A'..=b'Z' => 140,
            b'(' | b')' | b';' | b'=' | b'<' | b'>' | b'{' | b'}' | b'[' | b']' | b'\t' | b'\r' => {
                130
            }
            0xD0 | 0xD1 => 235,
            0xE4..=0xE9 => 200,
            0xC3 | 0xE2 | 0x80..=0xBF => 110,
            0xC0 | 0xC1 | 0xF5..=0xFF => 0,
            0x00 | 0x01..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F => 10,
            _ => 90,
        };
        byte += 1;
    }
    rank
}

/// After this many false candidates, a search whose candidates average less than
/// `FALSE_HIT_MIN_GAP` bytes apart switches to Two-Way.
/// A long needle's search moves to four tested offsets after this many false candidates closer
/// than `QUAD_MAX_GAP` bytes on average.
const QUAD_AFTER: usize = 4;
const QUAD_MAX_GAP: usize = 512;
const FALSE_HIT_MIN: usize = 8;
const FALSE_HIT_MIN_GAP: usize = 16;

/// Whether two slices of one length are equal; short ones are compared as one or two words so the
/// check costs less than a call into `memcmp`.
#[inline(always)]
fn equal(a: &[u8], b: &[u8]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    let m = a.len();
    if m >= 8 {
        let word = |s: &[u8], at: usize| u64::from_le_bytes(*s[at..].first_chunk::<8>().unwrap());
        if m <= 16 {
            return word(a, 0) == word(b, 0) && word(a, m - 8) == word(b, m - 8);
        }
        if m <= 32 {
            let wide =
                |s: &[u8], at: usize| u128::from_le_bytes(*s[at..].first_chunk::<16>().unwrap());
            return wide(a, 0) == wide(b, 0) && wide(a, m - 16) == wide(b, m - 16);
        }
    } else if m >= 4 {
        let word = |s: &[u8], at: usize| u32::from_le_bytes(*s[at..].first_chunk::<4>().unwrap());
        return word(a, 0) == word(b, 0) && word(a, m - 4) == word(b, m - 4);
    }
    // Fewer than four bytes: a plain loop beats a call into `memcmp`.
    a.iter().zip(b).all(|(x, y)| x == y)
}

/// A needle prepared for searching.
#[derive(Debug)]
pub struct Finder {
    needle: Vec<u8>,
    /// Offsets of up to four of the needle's rarest bytes; a candidate start is a position where
    /// all of them match. A search starts with the first two and moves to all four when the first
    /// two keep producing false candidates.
    rare: [usize; 4],
    two_way: TwoWay,
    /// Set once a search has needed all four offsets: later searches for the same needle start
    /// with them (the same text tends to repeat the same near-misses).
    prefer_quad: std::sync::atomic::AtomicBool,
}

impl Clone for Finder {
    fn clone(&self) -> Self {
        Self {
            needle: self.needle.clone(),
            rare: self.rare,
            two_way: self.two_way.clone(),
            prefer_quad: std::sync::atomic::AtomicBool::new(
                self.prefer_quad.load(std::sync::atomic::Ordering::Relaxed),
            ),
        }
    }
}

#[derive(Clone, Debug)]
struct TwoWay {
    crit_pos: usize,
    period: usize,
    /// True when the needle's period is longer than half of it (no memory between windows).
    long_period: bool,
    /// Bit set of the low six bits of every needle byte, to skip whole windows.
    byteset: u64,
}

fn maximal_suffix(needle: &[u8], reversed: bool) -> (usize, usize) {
    let mut left = 0;
    let mut right = 1;
    let mut offset = 0;
    let mut period = 1;
    while let Some(&a) = needle.get(right + offset) {
        let b = needle[left + offset];
        if (a < b && !reversed) || (a > b && reversed) {
            right += offset + 1;
            offset = 0;
            period = right - left;
        } else if a == b {
            if offset + 1 == period {
                right += offset + 1;
                offset = 0;
            } else {
                offset += 1;
            }
        } else {
            left = right;
            right += 1;
            offset = 0;
            period = 1;
        }
    }
    (left, period)
}

impl TwoWay {
    fn new(needle: &[u8]) -> Self {
        let m = needle.len();
        let (crit_a, period_a) = maximal_suffix(needle, false);
        let (crit_b, period_b) = maximal_suffix(needle, true);
        let (crit_pos, mut period) = if crit_a > crit_b {
            (crit_a, period_a)
        } else {
            (crit_b, period_b)
        };
        let long_period =
            !(period + crit_pos <= m && needle[..crit_pos] == needle[period..period + crit_pos]);
        if long_period {
            period = crit_pos.max(m - crit_pos) + 1;
        }
        let byteset = needle
            .iter()
            .fold(0u64, |set, &byte| set | (1u64 << (byte & 63)));
        TwoWay {
            crit_pos,
            period,
            long_period,
            byteset,
        }
    }

    /// The first match at or after `from`, or `None`.
    fn find(&self, needle: &[u8], haystack: &[u8], from: usize) -> Option<usize> {
        let m = needle.len();
        let mut position = from;
        let mut memory = 0;
        while position + m <= haystack.len() {
            let tail = haystack[position + m - 1];
            if self.byteset & (1u64 << (tail & 63)) == 0 {
                position += m;
                memory = 0;
                continue;
            }
            let start = if self.long_period {
                self.crit_pos
            } else {
                self.crit_pos.max(memory)
            };
            let window = &haystack[position..position + m];
            let mut i = start;
            while i < m && needle[i] == window[i] {
                i += 1;
            }
            if i < m {
                position += i - self.crit_pos + 1;
                memory = 0;
                continue;
            }
            let start = if self.long_period { 0 } else { memory };
            let mut j = self.crit_pos;
            while j > start && needle[j - 1] == window[j - 1] {
                j -= 1;
            }
            if j <= start {
                return Some(position);
            }
            position += self.period;
            memory = if self.long_period { 0 } else { m - self.period };
        }
        None
    }
}

impl Finder {
    /// Prepares `needle` (any length, empty included) for searching.
    pub fn new(needle: &(impl AsRef<[u8]> + ?Sized)) -> Self {
        let needle = needle.as_ref().to_vec();
        let mut order: Vec<usize> = (0..needle.len()).collect();
        // Rarest bytes first; among equals prefer the ones far apart (earlier offsets first, then
        // the last), which makes a candidate more selective.
        order.cold_sort_by_key(|&offset| (RANK[usize::from(needle[offset])], offset));
        // Short needles match often, so they get four bytes of selectivity at once. Longer ones
        // first look at their two rarest bytes; a haystack that keeps producing false candidates
        // (text that repeats the needle's start) moves the search to four offsets, adding the
        // needle's first and last byte.
        let m = needle.len();
        let short = m <= 8;
        let mut rare = [0usize; 4];
        for (k, slot) in rare.iter_mut().enumerate() {
            *slot = if short {
                order.get(k % m.clamp(1, 4)).copied().unwrap_or(0)
            } else {
                match k {
                    2 => 0,
                    3 => m - 1,
                    _ => order[k],
                }
            };
        }
        let two_way = TwoWay::new(&needle);
        Self {
            needle,
            rare,
            two_way,
            prefer_quad: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn single_byte(&self) -> Option<u8> {
        match self.needle.as_slice() {
            [byte] => Some(*byte),
            _ => None,
        }
    }

    /// The needle this finder looks for.
    pub fn needle(&self) -> &[u8] {
        &self.needle
    }

    /// The first position at which the needle occurs in `haystack`.
    pub fn find(&self, haystack: &[u8]) -> Option<usize> {
        self.find_from(haystack, 0)
    }

    /// The first position at or after `from` at which the needle occurs.
    pub fn find_from(&self, haystack: &[u8], from: usize) -> Option<usize> {
        let m = self.needle.len();
        if from + m > haystack.len() {
            return None;
        }
        match m {
            0 => Some(from),
            1 => find_byte(self.needle[0], &haystack[from..]).map(|at| at + from),
            _ if haystack.len() - from < 64 => self.two_way.find(&self.needle, haystack, from),
            _ => self.prefiltered(haystack, from),
        }
    }

    fn candidate(
        &self,
        haystack: &[u8],
        position: usize,
        count: usize,
        quad: bool,
    ) -> Option<usize> {
        let n = &self.needle;
        let slice = |k: usize| &haystack[position + self.rare[k]..position + self.rare[k] + count];
        if !quad {
            return crate::find_pair(slice(0), slice(1), n[self.rare[0]], n[self.rare[1]]);
        }
        crate::find_candidates(
            [slice(0), slice(1), slice(2), slice(3)],
            [
                n[self.rare[0]],
                n[self.rare[1]],
                n[self.rare[2]],
                n[self.rare[3]],
            ],
        )
    }

    fn prefiltered(&self, haystack: &[u8], from: usize) -> Option<usize> {
        let m = self.needle.len();
        let mut position = from;
        let mut quad = self.prefer_quad.load(std::sync::atomic::Ordering::Relaxed);
        let mut false_hits = 0usize;
        let mut travelled = 0usize;
        let last_start = haystack.len() - m;
        while position <= last_start {
            let count = last_start + 1 - position;
            let start = position + self.candidate(haystack, position, count, quad)?;
            if equal(&haystack[start..start + m], &self.needle) {
                return Some(start);
            }
            false_hits += 1;
            travelled += start + 1 - position;
            position = start + 1;
            if !quad {
                // Candidates keep failing: add the needle's first and last byte to the test.
                if false_hits >= QUAD_AFTER && travelled < false_hits * QUAD_MAX_GAP {
                    quad = true;
                    self.prefer_quad
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    false_hits = 0;
                    travelled = 0;
                }
            } else if false_hits >= FALSE_HIT_MIN && travelled < false_hits * FALSE_HIT_MIN_GAP {
                // A prefilter that stops at a false candidate every few bytes is slower than
                // Two-Way, which skips by whole needle lengths.
                return self.two_way.find(&self.needle, haystack, position);
            }
        }
        None
    }
}

/// The first position at which `needle` occurs in `haystack`.
pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    match needle {
        [byte] => find_byte(*byte, haystack),
        _ => Finder::new(needle).find(haystack),
    }
}

/// The positions of the non-overlapping occurrences of a needle, front to back. An empty needle
/// matches at every position, as the standard library's `str::matches` does not but `memmem` does.
pub struct FindIter<'h, 'n> {
    haystack: &'h [u8],
    finder: std::borrow::Cow<'n, Finder>,
    at: usize,
    done: bool,
    /// One-byte needles walk the haystack with the byte iterator, which reads dense hits a word
    /// at a time.
    bytes: Option<crate::ByteIter<'h>>,
}

impl Iterator for FindIter<'_, '_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if let Some(bytes) = &mut self.bytes {
            return bytes.next();
        }
        if self.done {
            return None;
        }
        let found = self.finder.find_from(self.haystack, self.at);
        match found {
            Some(position) => {
                let step = self.finder.needle.len();
                if step == 0 {
                    if position >= self.haystack.len() {
                        self.done = true;
                    }
                    self.at = position + 1;
                } else {
                    self.at = position + step;
                }
                Some(position)
            }
            None => {
                self.done = true;
                None
            }
        }
    }
}

impl Finder {
    /// The non-overlapping occurrences of the needle in `haystack`.
    pub fn find_iter<'h>(&self, haystack: &'h [u8]) -> FindIter<'h, '_> {
        FindIter {
            haystack,
            finder: std::borrow::Cow::Borrowed(self),
            at: 0,
            done: false,
            bytes: self
                .single_byte()
                .map(|byte| crate::find_byte_iter(byte, haystack)),
        }
    }
}

/// The non-overlapping occurrences of `needle` in `haystack`.
pub fn find_iter<'h>(haystack: &'h [u8], needle: &[u8]) -> FindIter<'h, 'static> {
    FindIter {
        haystack,
        finder: std::borrow::Cow::Owned(Finder::new(needle)),
        at: 0,
        done: false,
        bytes: match needle {
            [byte] => Some(crate::find_byte_iter(*byte, haystack)),
            _ => None,
        },
    }
}
