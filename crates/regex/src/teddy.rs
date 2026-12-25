//! Teddy: a vector search for the first of a small set of literals.
//!
//! Each literal goes into one of eight buckets. For the first `m` (at most three) bytes of a
//! literal, two 16-entry tables, indexed by the low and by the high nibble of a text byte, say
//! which buckets accept that byte at that offset. A block of text is searched by looking up its
//! bytes (one vector per offset), and-ing the answers, and any lane left non-zero is a candidate
//! start, which is checked against the whole literals. So `find` returns only real starts, the
//! same ones the plain search `find_scalar` returns, whichever instruction set ran.
//!
//! The vector code is NEON on aarch64, AVX2 or SSSE3 on x86_64 (picked at run time) and simd128 on
//! wasm32 when the module is built with it; elsewhere `Teddy::new` gives nothing and the caller
//! uses its scalar searches. Every `unsafe` block is one of two kinds, and says which: a call to a
//! function that needs a CPU feature the code has just checked for, or an unaligned load of bytes
//! that the loop bounds put inside the slice.
#![allow(unsafe_code)]
// Where no vector code is built (wasm32 without simd128) `Teddy::new` gives nothing, and the
// rest is never used.
#![cfg_attr(
    not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )),
    allow(dead_code, unused_variables)
)]

use guion_sort::ColdSort as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Isa {
    #[cfg(target_arch = "aarch64")]
    Neon,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "x86_64")]
    Ssse3,
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    Simd128,
    /// Never chosen: it keeps the enum non-empty where no vector code is built.
    #[allow(dead_code)]
    None,
}

fn detect() -> Isa {
    #[cfg(target_arch = "aarch64")]
    {
        Isa::Neon
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            Isa::Avx2
        } else if std::arch::is_x86_feature_detected!("ssse3") {
            Isa::Ssse3
        } else {
            Isa::None
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        Isa::Simd128
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        Isa::None
    }
}

/// The lookup tables for the three offsets chosen.
#[derive(Debug)]
struct Tables {
    /// The first bytes of the literals, when they are so rare in the text first searched that
    /// scanning for them alone beats the lookups.
    scan: Option<Vec<u8>>,
    /// The literals (their indices) that each bucket stands for.
    buckets: [Vec<u16>; 8],
    /// How many bytes of a literal are looked up (1 to 3), and at which offsets.
    m: usize,
    offs: [usize; 3],
    /// The largest offset: a block needs that many bytes past its sixteen.
    reach: usize,
    lo: [[u8; 16]; 3],
    hi: [[u8; 16]; 3],
}

/// Text bytes looked at to choose the offsets, and the least text worth choosing on.
const SAMPLE: usize = 16 * 1024;
const SAMPLE_MIN: usize = 256;
/// How many leading offsets of a literal are candidates.
const OFFSETS: usize = 12;

#[derive(Debug)]
pub struct Teddy {
    isa: Isa,
    lits: Vec<Vec<u8>>,
    shortest: usize,
    /// For each literal, its first eight bytes (fewer when it is shorter) and the mask of the
    /// bytes that count: one masked word compare rejects most false candidates.
    heads: Vec<(u64, u64)>,
    /// Chosen on the first search of enough text: the offsets at which the bytes of the literals
    /// are rarest in that text (which depends on the language: the lead byte of a Cyrillic
    /// letter is half of all the bytes, the byte after it much fewer).
    tables: std::cell::OnceCell<Option<Tables>>,
}

impl Teddy {
    /// A searcher for `lits` (non-empty literals), when a vector instruction set is there and
    /// the set is small enough to be worth it.
    pub fn new(lits: &[Vec<u8>]) -> Option<Teddy> {
        let isa = detect();
        if isa == Isa::None
            || lits.is_empty()
            || lits.len() > 64
            || lits.iter().any(|l| l.is_empty())
        {
            return None;
        }
        Some(Self::build(isa, lits))
    }

    fn build(isa: Isa, lits: &[Vec<u8>]) -> Teddy {
        Teddy {
            isa,
            lits: lits.to_vec(),
            shortest: lits.iter().map(|l| l.len()).min().unwrap_or(1),
            heads: lits
                .iter()
                .map(|l| {
                    let n = l.len().min(8);
                    let mut key = [0u8; 8];
                    key[..n].copy_from_slice(&l[..n]);
                    let mask = if n == 8 {
                        u64::MAX
                    } else {
                        (1u64 << (8 * n)) - 1
                    };
                    (u64::from_le_bytes(key), mask)
                })
                .collect(),
            tables: std::cell::OnceCell::new(),
        }
    }

    /// The tables for the three offsets where `sample` accepts the fewest bytes.
    fn choose(&self, sample: &[u8]) -> Option<Tables> {
        let lits = &self.lits;
        let reachable = self.shortest.min(OFFSETS);
        let mut scored: Vec<(usize, usize)> = (0..reachable)
            .map(|k| {
                let mut lo_set = 0u16;
                let mut hi_set = 0u16;
                for l in lits {
                    lo_set |= 1 << (l[k] & 0x0F);
                    hi_set |= 1 << (l[k] >> 4);
                }
                let accepted = sample
                    .iter()
                    .filter(|&&b| lo_set >> (b & 0x0F) & 1 == 1 && hi_set >> (b >> 4) & 1 == 1)
                    .count();
                (accepted, k)
            })
            .collect();
        scored.cold_sort_unstable();
        // The number of offsets that costs least per text byte: each one is a lookup in every
        // block (about 0.01 ns a byte), each candidate a check of the literals (about 10 ns).
        let mut m = 1;
        let mut best = f64::MAX;
        let mut rate = 1.0f64;
        for (i, &(accepted, _)) in scored.iter().take(3).enumerate() {
            rate *= (accepted as f64 + 1.0) / (sample.len() as f64 + 1.0);
            let cost = 0.01 * (i + 1) as f64 + 10.0 * rate;
            if cost < best {
                best = cost;
                m = i + 1;
            }
        }
        // Too many candidates to beat the caller's other searches (a two-byte keyword set in
        // ordinary text, say): leave it to them.
        if best > 1.0 {
            return None;
        }
        let mut chosen: Vec<usize> = scored[..m].iter().map(|&(_, k)| k).collect();
        chosen.cold_sort_unstable();
        let mut offs = [0usize; 3];
        offs[..m].copy_from_slice(&chosen);
        // Literals whose byte at the first chosen offset is the same share a bucket, which keeps
        // that offset's tables from admitting combinations that no literal has.
        let mut firsts: Vec<u8> = lits.iter().map(|l| l[offs[0]]).collect();
        firsts.cold_sort_unstable();
        firsts.dedup();
        let mut lo = [[0u8; 16]; 3];
        let mut hi = [[0u8; 16]; 3];
        let mut buckets: [Vec<u16>; 8] = Default::default();
        for (index, lit) in lits.iter().enumerate() {
            let bucket = firsts.iter().position(|&b| b == lit[offs[0]]).unwrap_or(0) % 8;
            buckets[bucket].push(index as u16);
            let bit = 1u8 << bucket;
            for j in 0..m {
                let c = lit[offs[j]];
                lo[j][(c & 0x0F) as usize] |= bit;
                hi[j][(c >> 4) as usize] |= bit;
            }
        }
        // An offset past `m` accepts anything.
        for j in m..3 {
            lo[j] = [0xFF; 16];
            hi[j] = [0xFF; 16];
        }
        let mut firsts_all: Vec<u8> = lits.iter().map(|l| l[0]).collect();
        firsts_all.cold_sort_unstable();
        firsts_all.dedup();
        let scan = (firsts_all.len() <= 3
            && sample.iter().filter(|b| firsts_all.contains(b)).count() * 150 < sample.len())
        .then_some(firsts_all);
        Some(Tables {
            scan,
            buckets,
            m,
            offs,
            reach: offs[m - 1],
            lo,
            hi,
        })
    }

    /// The same searcher with the vector code switched off, for tests that compare the two.
    #[cfg(test)]
    fn scalar_only(lits: &[Vec<u8>]) -> Teddy {
        Self::build(Isa::None, lits)
    }

    fn starts_at(&self, hay: &[u8], p: usize) -> bool {
        let rest = &hay[p..];
        let word = rest.first_chunk::<8>().map(|w| u64::from_le_bytes(*w));
        let fits_at = |i: usize| {
            let l = &self.lits[i];
            if rest.len() < l.len() {
                return false;
            }
            if let Some(w) = word {
                let (key, mask) = self.heads[i];
                if w & mask != key {
                    return false;
                }
                return l.len() <= 8 || crate::literal::same_bytes(&rest[8..l.len()], &l[8..]);
            }
            crate::literal::same_bytes(&rest[..l.len()], l)
        };
        let Some(Some(t)) = self.tables.get() else {
            return (0..self.lits.len()).any(fits_at);
        };
        // Only the literals of the buckets that accept these bytes can start here.
        let mut mask = 0xFFu8;
        for j in 0..t.m {
            let Some(&b) = rest.get(t.offs[j]) else {
                return false;
            };
            mask &= t.lo[j][(b & 0x0F) as usize] & t.hi[j][(b >> 4) as usize];
        }
        while mask != 0 {
            let bucket = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if t.buckets[bucket].iter().any(|&i| fits_at(i as usize)) {
                return true;
            }
        }
        false
    }

    /// The first position where one of the literals starts, by looking at every position.
    #[cfg(test)]
    pub fn find_scalar(&self, hay: &[u8]) -> Option<usize> {
        (0..hay.len()).find(|&p| {
            self.lits
                .iter()
                .any(|l| hay[p..].len() >= l.len() && hay[p..p + l.len()] == l[..])
        })
    }

    /// The first position where one of the literals starts.
    ///
    /// `None` means the caller should search another way: the literals are too common in the
    /// text first searched for this search to beat the other ones.
    pub fn find(&self, hay: &[u8]) -> Option<Option<usize>> {
        if hay.len() < SAMPLE_MIN && self.tables.get().is_none() {
            // Too little text to choose the offsets on: the caller's other search does it.
            return None;
        }
        let t = self
            .tables
            .get_or_init(|| self.choose(&hay[..hay.len().min(SAMPLE)]))
            .as_ref()?;
        Some(self.find_vector(t, hay))
    }

    fn find_vector(&self, t: &Tables, hay: &[u8]) -> Option<usize> {
        if let Some(firsts) = &t.scan {
            let mut pos = 0;
            while let Some(i) = find_any_byte(firsts, &hay[pos..]) {
                if self.starts_at(hay, pos + i) {
                    return Some(pos + i);
                }
                pos += i + 1;
            }
            return None;
        }
        #[allow(unused_mut)]
        let mut pos = 0;
        match self.isa {
            #[cfg(target_arch = "aarch64")]
            Isa::Neon => {
                // SAFETY: NEON is part of every aarch64 target.
                return unsafe {
                    match t.m {
                        1 => self.neon_loop::<1>(t, hay),
                        2 => self.neon_loop::<2>(t, hay),
                        _ => self.neon_loop::<3>(t, hay),
                    }
                };
            }
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 => {
                while pos + 32 + t.reach <= hay.len() {
                    // SAFETY: `detect` saw AVX2; the loop bound keeps the 32-byte loads inside.
                    let mask = unsafe { avx2_block(t, hay, pos) };
                    if let Some(p) = self.candidates_wide(hay, pos, mask) {
                        return Some(p);
                    }
                    pos += 32;
                }
            }
            #[cfg(target_arch = "x86_64")]
            Isa::Ssse3 => {
                while pos + 16 + t.reach <= hay.len() {
                    // SAFETY: `detect` saw SSSE3; the loop bound keeps the loads inside.
                    let mask = unsafe { ssse3_block(t, hay, pos) };
                    if let Some(p) = self.candidates_wide(hay, pos, u32::from(mask)) {
                        return Some(p);
                    }
                    pos += 16;
                }
            }
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            Isa::Simd128 => {
                while pos + 16 + t.reach <= hay.len() {
                    // SAFETY: simd128 is enabled for this build; the loop bound keeps the
                    // loads inside.
                    let mask = unsafe { wasm_block(t, hay, pos) };
                    if let Some(p) = self.candidates_wide(hay, pos, u32::from(mask)) {
                        return Some(p);
                    }
                    pos += 16;
                }
            }
            Isa::None => {}
        }
        (pos..hay.len()).find(|&p| self.starts_at(hay, p))
    }

    /// # Safety
    /// Always safe to call on aarch64, where NEON is part of every target; `unsafe` only because
    /// of `target_feature`.
    #[cfg(target_arch = "aarch64")]
    #[target_feature(enable = "neon")]
    unsafe fn neon_loop<const M: usize>(&self, t: &Tables, hay: &[u8]) -> Option<usize> {
        let mut pos = 0;
        // Four blocks at a time while none holds a candidate.
        while pos + 64 + t.reach <= hay.len() {
            // SAFETY: NEON is on; the loop bound keeps the loads of all four blocks inside.
            if unsafe { neon_any4::<M>(t, hay, pos) } {
                break;
            }
            pos += 64;
        }
        while pos + 32 + t.reach <= hay.len() {
            // SAFETY: NEON is on; the loop bound keeps the 16-byte loads of both blocks, at
            // every offset, inside `hay`.
            let (first, second) = unsafe { neon_blocks::<M>(t, hay, pos) };
            if first | second != 0 {
                if let Some(p) = self.candidates_nibbles(hay, pos, first) {
                    return Some(p);
                }
                if let Some(p) = self.candidates_nibbles(hay, pos + 16, second) {
                    return Some(p);
                }
            }
            pos += 32;
        }
        while pos + 16 + t.reach <= hay.len() {
            // SAFETY: as above, for one block.
            let (first, _) = unsafe { neon_blocks_one::<M>(t, hay, pos) };
            if let Some(p) = self.candidates_nibbles(hay, pos, first) {
                return Some(p);
            }
            pos += 16;
        }
        (pos..hay.len()).find(|&p| self.starts_at(hay, p))
    }

    /// The first real start among the lanes of a 16-lane result given as four bits per lane.
    #[cfg(target_arch = "aarch64")]
    fn candidates_nibbles(&self, hay: &[u8], pos: usize, mut bits: u64) -> Option<usize> {
        while bits != 0 {
            let lane = (bits.trailing_zeros() / 4) as usize;
            if self.starts_at(hay, pos + lane) {
                return Some(pos + lane);
            }
            bits &= !(0xF << (lane * 4));
        }
        None
    }

    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    ))]
    fn candidates_wide(&self, hay: &[u8], pos: usize, mut bits: u32) -> Option<usize> {
        while bits != 0 {
            let lane = bits.trailing_zeros() as usize;
            if self.starts_at(hay, pos + lane) {
                return Some(pos + lane);
            }
            bits &= bits - 1;
        }
        None
    }
}

/// The and of the lookups for one 16-byte block at `pos`.
///
/// # Safety
/// `pos + 16 + t.reach <= hay.len()`.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
unsafe fn neon_acc<const M: usize>(
    t: &Tables,
    hay: &[u8],
    pos: usize,
) -> std::arch::aarch64::uint8x16_t {
    use std::arch::aarch64::*;
    // SAFETY (all loads): the caller's bound puts `pos + offs[j] + 16` within `hay` for j < m,
    // and `vld1q_u8` reads 16 bytes with no alignment need.
    unsafe {
        let low_mask = vdupq_n_u8(0x0F);
        let mut acc = vdupq_n_u8(0xFF);
        for j in 0..M {
            let v = vld1q_u8(hay.as_ptr().add(pos + t.offs[j]));
            let lo = vld1q_u8(t.lo[j].as_ptr());
            let hi = vld1q_u8(t.hi[j].as_ptr());
            let a = vqtbl1q_u8(lo, vandq_u8(v, low_mask));
            let b = vqtbl1q_u8(hi, vshrq_n_u8::<4>(v));
            acc = vandq_u8(acc, vandq_u8(a, b));
        }
        acc
    }
}

/// Four bits per lane (set when the lane's byte may start a literal) of one block.
///
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
fn neon_nibbles(acc: std::arch::aarch64::uint8x16_t) -> u64 {
    use std::arch::aarch64::*;
    // Register-only operations: no memory is touched.
    let nonzero = vtstq_u8(acc, acc);
    let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(nonzero));
    vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed))
}

/// The candidate lanes of the two blocks at `pos` and `pos + 16`.
///
/// # Safety
/// `pos + 32 + t.reach <= hay.len()`.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn neon_blocks<const M: usize>(t: &Tables, hay: &[u8], pos: usize) -> (u64, u64) {
    use std::arch::aarch64::*;
    // SAFETY: both blocks are inside by the caller's bound.
    unsafe {
        let a = neon_acc::<M>(t, hay, pos);
        let b = neon_acc::<M>(t, hay, pos + 16);
        let both = vorrq_u8(a, b);
        let wide = vreinterpretq_u64_u8(both);
        if vgetq_lane_u64::<0>(wide) | vgetq_lane_u64::<1>(wide) == 0 {
            return (0, 0);
        }
        (neon_nibbles(a), neon_nibbles(b))
    }
}

/// Whether any lane of the four blocks at `pos`, `pos + 16`, `pos + 32` and `pos + 48` is a
/// candidate.
///
/// # Safety
/// `pos + 64 + t.reach <= hay.len()`.
#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
unsafe fn neon_any4<const M: usize>(t: &Tables, hay: &[u8], pos: usize) -> bool {
    use std::arch::aarch64::*;
    // SAFETY: all four blocks are inside by the caller's bound.
    unsafe {
        let a = neon_acc::<M>(t, hay, pos);
        let b = neon_acc::<M>(t, hay, pos + 16);
        let c = neon_acc::<M>(t, hay, pos + 32);
        let d = neon_acc::<M>(t, hay, pos + 48);
        let both = vorrq_u8(vorrq_u8(a, b), vorrq_u8(c, d));
        let wide = vreinterpretq_u64_u8(both);
        vgetq_lane_u64::<0>(wide) | vgetq_lane_u64::<1>(wide) != 0
    }
}

/// The candidate lanes of the one block at `pos`.
///
/// # Safety
/// `pos + 16 + t.reach <= hay.len()`.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn neon_blocks_one<const M: usize>(t: &Tables, hay: &[u8], pos: usize) -> (u64, u64) {
    // SAFETY: the block is inside by the caller's bound.
    unsafe { (neon_nibbles(neon_acc::<M>(t, hay, pos)), 0) }
}

/// # Safety
/// SSSE3 is available and `pos + 16 + t.reach <= hay.len()`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn ssse3_block(t: &Tables, hay: &[u8], pos: usize) -> u16 {
    use std::arch::x86_64::*;
    // SAFETY (all loads): within `hay` by the caller's bound; `loadu` needs no alignment.
    unsafe {
        let low_mask = _mm_set1_epi8(0x0F);
        let mut acc = _mm_set1_epi8(-1);
        for j in 0..t.m {
            let v = _mm_loadu_si128(hay.as_ptr().add(pos + t.offs[j]) as *const __m128i);
            let lo = _mm_loadu_si128(t.lo[j].as_ptr() as *const __m128i);
            let hi = _mm_loadu_si128(t.hi[j].as_ptr() as *const __m128i);
            let a = _mm_shuffle_epi8(lo, _mm_and_si128(v, low_mask));
            let b = _mm_shuffle_epi8(hi, _mm_and_si128(_mm_srli_epi16::<4>(v), low_mask));
            acc = _mm_and_si128(acc, _mm_and_si128(a, b));
        }
        let zero = _mm_cmpeq_epi8(acc, _mm_setzero_si128());
        !(_mm_movemask_epi8(zero) as u16)
    }
}

/// # Safety
/// AVX2 is available and `pos + 32 + t.reach <= hay.len()`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx2_block(t: &Tables, hay: &[u8], pos: usize) -> u32 {
    use std::arch::x86_64::*;
    // SAFETY (all loads): within `hay` by the caller's bound; `loadu` needs no alignment.
    unsafe {
        let low_mask = _mm256_set1_epi8(0x0F);
        let mut acc = _mm256_set1_epi8(-1);
        for j in 0..t.m {
            let v = _mm256_loadu_si256(hay.as_ptr().add(pos + t.offs[j]) as *const __m256i);
            let lo =
                _mm256_broadcastsi128_si256(_mm_loadu_si128(t.lo[j].as_ptr() as *const __m128i));
            let hi =
                _mm256_broadcastsi128_si256(_mm_loadu_si128(t.hi[j].as_ptr() as *const __m128i));
            let a = _mm256_shuffle_epi8(lo, _mm256_and_si256(v, low_mask));
            let b = _mm256_shuffle_epi8(hi, _mm256_and_si256(_mm256_srli_epi16::<4>(v), low_mask));
            acc = _mm256_and_si256(acc, _mm256_and_si256(a, b));
        }
        let zero = _mm256_cmpeq_epi8(acc, _mm256_setzero_si256());
        !(_mm256_movemask_epi8(zero) as u32)
    }
}

/// # Safety
/// `pos + 16 + t.reach <= hay.len()`.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
unsafe fn wasm_block(t: &Tables, hay: &[u8], pos: usize) -> u16 {
    use std::arch::wasm32::*;
    // SAFETY (all loads): within `hay` by the caller's bound; `v128_load` needs no alignment.
    unsafe {
        let low_mask = u8x16_splat(0x0F);
        let mut acc = u8x16_splat(0xFF);
        for j in 0..t.m {
            let v = v128_load(hay.as_ptr().add(pos + t.offs[j]) as *const v128);
            let lo = v128_load(t.lo[j].as_ptr() as *const v128);
            let hi = v128_load(t.hi[j].as_ptr() as *const v128);
            let a = u8x16_swizzle(lo, v128_and(v, low_mask));
            let b = u8x16_swizzle(hi, u8x16_shr(v, 4));
            acc = v128_and(acc, v128_and(a, b));
        }
        let zero = u8x16_eq(acc, u8x16_splat(0));
        !u8x16_bitmask(zero)
    }
}

/// The index of the first byte of `hay` that is one of `needles` (one to three): sixty-four bytes a
/// step on aarch64 and x86_64 with one combined test per step, the portable search elsewhere.
pub fn find_any_byte(needles: &[u8], hay: &[u8]) -> Option<usize> {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    {
        let mut want = [needles[0]; 3];
        for (i, &b) in needles.iter().enumerate() {
            want[i] = b;
        }
        // One byte: the portable search reads eight bytes a load and is as quick.
        if needles.len() > 1 && hay.len() >= 64 {
            // SAFETY: NEON is part of every aarch64 target and SSE2 of every x86_64 one; the
            // function loads 64 bytes only while 64 remain.
            return match needles.len() {
                1 => unsafe { wide_find::<1>(want, hay) },
                2 => unsafe { wide_find::<2>(want, hay) },
                _ => unsafe { wide_find::<3>(want, hay) },
            }
            .ok();
        }
        let tail = hay;
        let found = match needles.len() {
            1 => guion_bytes_search::find_byte(needles[0], tail),
            2 => guion_bytes_search::find_byte2(needles[0], needles[1], tail),
            _ => guion_bytes_search::find_byte3(needles[0], needles[1], needles[2], tail),
        };
        return found;
    }
    #[allow(unreachable_code)]
    match needles.len() {
        1 => guion_bytes_search::find_byte(needles[0], hay),
        2 => guion_bytes_search::find_byte2(needles[0], needles[1], hay),
        _ => guion_bytes_search::find_byte3(needles[0], needles[1], needles[2], hay),
    }
}

/// `Ok(index)` of the first byte equal to one of `want` (a needle may repeat), `Err` when none.
///
/// # Safety
/// `hay` holds at least 64 bytes.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn wide_find<const N: usize>(want: [u8; 3], hay: &[u8]) -> Result<usize, usize> {
    use std::arch::aarch64::*;
    let mut pos = 0;
    // SAFETY: the loop bound keeps each 16-byte load inside `hay`.
    unsafe {
        let (a, b, c) = (
            vdupq_n_u8(want[0]),
            vdupq_n_u8(want[1]),
            vdupq_n_u8(want[2]),
        );
        let hits =
            |v: uint8x16_t| vorrq_u8(vceqq_u8(v, a), vorrq_u8(vceqq_u8(v, b), vceqq_u8(v, c)));
        while pos + 64 <= hay.len() {
            let p = hay.as_ptr().add(pos);
            let h0 = hits(vld1q_u8(p));
            let h1 = hits(vld1q_u8(p.add(16)));
            let h2 = hits(vld1q_u8(p.add(32)));
            let h3 = hits(vld1q_u8(p.add(48)));
            if vmaxvq_u8(vorrq_u8(vorrq_u8(h0, h1), vorrq_u8(h2, h3))) != 0 {
                // Four bits a byte; the first set one says which byte.
                for (k, h) in [h0, h1, h2, h3].into_iter().enumerate() {
                    let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(h));
                    let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed));
                    if bits != 0 {
                        return Ok(pos + 16 * k + (bits.trailing_zeros() / 4) as usize);
                    }
                }
            }
            pos += 64;
        }
        // What is left, sixteen bytes a step, the last step ending at the end of `hay` (it
        // may look again at bytes known not to match, which cannot change the first hit).
        let narrow = |h: uint8x16_t| {
            let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(h));
            vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed))
        };
        while pos < hay.len() {
            let at = pos.min(hay.len() - 16);
            // SAFETY: `hay` holds at least 64 bytes, so `at + 16 <= hay.len()`.
            let bits = narrow(hits(vld1q_u8(hay.as_ptr().add(at))));
            if bits != 0 {
                return Ok(at + (bits.trailing_zeros() / 4) as usize);
            }
            pos = at + 16;
        }
    }
    Err(hay.len())
}

/// # Safety
/// `hay` holds at least 64 bytes.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn wide_find<const N: usize>(want: [u8; 3], hay: &[u8]) -> Result<usize, usize> {
    use std::arch::x86_64::*;
    let mut pos = 0;
    // SAFETY: the loop bound keeps each 16-byte load inside `hay`.
    unsafe {
        let (a, b, c) = (
            _mm_set1_epi8(want[0] as i8),
            _mm_set1_epi8(want[1] as i8),
            _mm_set1_epi8(want[2] as i8),
        );
        let hits = |v: __m128i| {
            let mut h = _mm_cmpeq_epi8(v, a);
            if N > 1 {
                h = _mm_or_si128(h, _mm_cmpeq_epi8(v, b));
            }
            if N > 2 {
                h = _mm_or_si128(h, _mm_cmpeq_epi8(v, c));
            }
            h
        };
        while pos + 64 <= hay.len() {
            let p = hay.as_ptr().add(pos) as *const __m128i;
            let h = [
                hits(_mm_loadu_si128(p)),
                hits(_mm_loadu_si128(p.add(1))),
                hits(_mm_loadu_si128(p.add(2))),
                hits(_mm_loadu_si128(p.add(3))),
            ];
            if _mm_movemask_epi8(_mm_or_si128(
                _mm_or_si128(h[0], h[1]),
                _mm_or_si128(h[2], h[3]),
            )) != 0
            {
                for (k, v) in h.into_iter().enumerate() {
                    let bits = _mm_movemask_epi8(v) as u32;
                    if bits != 0 {
                        return Ok(pos + 16 * k + bits.trailing_zeros() as usize);
                    }
                }
            }
            pos += 64;
        }
        // What is left, sixteen bytes a step, the last step ending at the end of `hay` (it
        // may look again at bytes known not to match, which cannot change the first hit).
        while pos < hay.len() {
            let at = pos.min(hay.len() - 16);
            // SAFETY: `hay` holds at least 64 bytes, so `at + 16 <= hay.len()`.
            let v = _mm_loadu_si128(hay.as_ptr().add(at) as *const __m128i);
            let bits = _mm_movemask_epi8(hits(v)) as u32;
            if bits != 0 {
                return Ok(at + bits.trailing_zeros() as usize);
            }
            pos = at + 16;
        }
    }
    Err(hay.len())
}

/// A substring search that looks, a vector at a time, for two rare bytes of the needle at their
/// offsets and checks the whole needle at each place both are. Where it meets too many false
/// places the caller's own search finishes the text.
/// Texts shorter than this are left to the caller's own search.
pub const PACKED_MIN: usize = 2048;

#[derive(Debug)]
pub struct PackedPair {
    needle: Vec<u8>,
    i: usize,
    j: usize,
}

impl PackedPair {
    pub fn new(needle: &[u8]) -> Option<PackedPair> {
        if !cfg!(any(target_arch = "aarch64", target_arch = "x86_64")) || needle.len() < 2 {
            return None;
        }
        let rank = |k: usize| guion_bytes_search::byte_rank(needle[k]);
        let mut order: Vec<usize> = (0..needle.len()).collect();
        order.cold_sort_by_key(|&k| (rank(k), k));
        // Two different offsets; two different bytes when the needle has them.
        let i = order[0];
        let j = order
            .iter()
            .copied()
            .skip(1)
            .find(|&k| needle[k] != needle[i])
            .unwrap_or(order[1]);
        Some(PackedPair {
            needle: needle.to_vec(),
            i: i.min(j),
            j: i.max(j),
        })
    }

    /// The first place the needle starts in `hay`; `finish` searches the rest when this search
    /// meets many false places.
    pub fn find(&self, hay: &[u8], finish: impl Fn(&[u8]) -> Option<usize>) -> Option<usize> {
        let m = self.needle.len();
        let (a, b) = (self.needle[self.i], self.needle[self.j]);
        let mut pos = 0;
        let mut false_hits = 0usize;
        while pos + 64 + self.j < hay.len() && pos + m <= hay.len() {
            // SAFETY: NEON is part of every aarch64 target and SSE2 of every x86_64 one; the
            // loop bound keeps every load inside `hay`.
            let found = unsafe { wide_pair(a, b, self.i, self.j, hay, pos) };
            let Some(cand) = found else {
                return self.tail(hay, hay.len().saturating_sub(self.j + 63).max(pos));
            };
            if cand + m <= hay.len()
                && crate::literal::same_bytes(&hay[cand..cand + m], &self.needle)
            {
                return Some(cand);
            }
            false_hits += 1;
            pos = cand + 1;
            if false_hits >= 16 && pos < false_hits * 24 {
                return finish(&hay[pos..]).map(|p| p + pos);
            }
        }
        self.tail(hay, pos)
    }

    fn tail(&self, hay: &[u8], from: usize) -> Option<usize> {
        let m = self.needle.len();
        (from..hay.len().saturating_sub(m - 1))
            .find(|&p| crate::literal::same_bytes(&hay[p..p + m], &self.needle))
    }
}

/// The first position `p >= pos` below the loop's bound where `hay[p + i] == a` and
/// `hay[p + j] == b`, looking at 64 positions a step.
///
/// # Safety
/// The caller keeps `pos + 64 + j <= hay.len()` for the first step; later steps are checked here.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn wide_pair(a: u8, b: u8, i: usize, j: usize, hay: &[u8], mut pos: usize) -> Option<usize> {
    use std::arch::aarch64::*;
    // SAFETY: each load reads 16 bytes at `pos + k + i` or `+ j`, below `pos + 64 + j`, which the
    // loop condition keeps within `hay`.
    unsafe {
        let (va, vb) = (vdupq_n_u8(a), vdupq_n_u8(b));
        let base = hay.as_ptr();
        while pos + 64 + j <= hay.len() {
            let mut h = [vdupq_n_u8(0); 4];
            for (k, slot) in h.iter_mut().enumerate() {
                let x = vld1q_u8(base.add(pos + 16 * k + i));
                let y = vld1q_u8(base.add(pos + 16 * k + j));
                *slot = vandq_u8(vceqq_u8(x, va), vceqq_u8(y, vb));
            }
            if vmaxvq_u8(vorrq_u8(vorrq_u8(h[0], h[1]), vorrq_u8(h[2], h[3]))) != 0 {
                for (k, v) in h.into_iter().enumerate() {
                    let narrowed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(v));
                    let bits = vget_lane_u64::<0>(vreinterpret_u64_u8(narrowed));
                    if bits != 0 {
                        return Some(pos + 16 * k + (bits.trailing_zeros() / 4) as usize);
                    }
                }
            }
            pos += 64;
        }
    }
    None
}

/// # Safety
/// As for the aarch64 form.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn wide_pair(a: u8, b: u8, i: usize, j: usize, hay: &[u8], mut pos: usize) -> Option<usize> {
    use std::arch::x86_64::*;
    // SAFETY: each load reads 16 bytes at `pos + k + i` or `+ j`, below `pos + 64 + j`, which the
    // loop condition keeps within `hay`.
    unsafe {
        let (va, vb) = (_mm_set1_epi8(a as i8), _mm_set1_epi8(b as i8));
        let base = hay.as_ptr();
        while pos + 64 + j <= hay.len() {
            let mut h = [_mm_setzero_si128(); 4];
            for (k, slot) in h.iter_mut().enumerate() {
                let x = _mm_loadu_si128(base.add(pos + 16 * k + i) as *const __m128i);
                let y = _mm_loadu_si128(base.add(pos + 16 * k + j) as *const __m128i);
                *slot = _mm_and_si128(_mm_cmpeq_epi8(x, va), _mm_cmpeq_epi8(y, vb));
            }
            if _mm_movemask_epi8(_mm_or_si128(
                _mm_or_si128(h[0], h[1]),
                _mm_or_si128(h[2], h[3]),
            )) != 0
            {
                for (k, v) in h.into_iter().enumerate() {
                    let bits = _mm_movemask_epi8(v) as u32;
                    if bits != 0 {
                        return Some(pos + 16 * k + bits.trailing_zeros() as usize);
                    }
                }
            }
            pos += 64;
        }
    }
    None
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
unsafe fn wide_pair(_: u8, _: u8, _: usize, _: usize, _: &[u8], _: usize) -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic generator, so that the test needs no outside crate.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[test]
    fn the_vector_search_finds_what_the_plain_search_finds() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let alphabet = b"abcdeABCDE \xCE\xB1\xD0\xA8\n";
        for _ in 0..1500 {
            let count = 1 + rng.below(9);
            let lits: Vec<Vec<u8>> = (0..count)
                .map(|_| {
                    (0..1 + rng.below(6))
                        .map(|_| alphabet[rng.below(alphabet.len())])
                        .collect()
                })
                .collect();
            let Some(fast) = Teddy::new(&lits) else {
                continue;
            };
            let plain = Teddy::scalar_only(&lits);
            for _ in 0..6 {
                let len = rng.below(700);
                let hay: Vec<u8> = (0..len)
                    .map(|_| alphabet[rng.below(alphabet.len())])
                    .collect();
                if let Some(found) = fast.find(&hay) {
                    assert_eq!(found, plain.find_scalar(&hay), "{lits:?} {hay:?}");
                }
                if let Some(found) = plain.find(&hay) {
                    assert_eq!(found, plain.find_scalar(&hay));
                }
            }
        }
    }

    #[test]
    fn a_literal_at_every_offset_of_a_block_is_found() {
        let lits = vec![b"needle".to_vec(), b"NEEDLE".to_vec(), b"hay".to_vec()];
        let Some(t) = Teddy::new(&lits) else { return };
        for at in 0..300 {
            let mut hay = vec![b'x'; 400];
            hay[at..at + 6].copy_from_slice(b"needle");
            assert_eq!(t.find(&hay), Some(Some(at)));
            assert_eq!(t.find(&hay[..at + 5]), Some(None));
        }
    }

    #[test]
    fn the_byte_search_finds_the_first_of_every_position() {
        let mut hay = vec![b'a'; 300];
        for at in 0..300 {
            hay[at] = b'z';
            assert_eq!(find_any_byte(b"z", &hay), Some(at));
            assert_eq!(find_any_byte(b"qz", &hay), Some(at));
            assert_eq!(find_any_byte(b"qrz", &hay), Some(at));
            assert_eq!(find_any_byte(b"z", &hay[at..]), Some(0));
            assert_eq!(find_any_byte(b"qz", &hay[..at]), None);
            hay[at] = b'a';
        }
        assert_eq!(find_any_byte(b"z", b""), None);
    }

    #[test]
    fn the_packed_pair_search_finds_what_the_plain_search_finds() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..400 {
            let needle: Vec<u8> = (0..2 + round % 6)
                .map(|_| b"abc"[(next() % 3) as usize])
                .collect();
            let len = (next() % 400) as usize;
            let hay: Vec<u8> = (0..len).map(|_| b"abc"[(next() % 3) as usize]).collect();
            let want = hay.windows(needle.len()).position(|w| w == &needle[..]);
            let pair = PackedPair::new(&needle).unwrap();
            let got = pair.find(&hay, |rest| {
                rest.windows(needle.len()).position(|w| w == &needle[..])
            });
            assert_eq!(got, want, "{needle:?} {hay:?}");
        }
    }
}
