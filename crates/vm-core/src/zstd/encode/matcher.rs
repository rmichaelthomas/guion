//! State shared by the match finders: the hash tables, the window bounds, hashing and
//! match-length counting.

use super::params::{CParams, Strategy};

/// Whether greedy to lazy2 use the row-based finder (everything but tiny windows).
pub fn uses_row_finder(cp: &CParams) -> bool {
    (Strategy::Greedy..=Strategy::Lazy2).contains(&cp.strategy) && cp.window_log > 14
}

pub const HASH_READ_SIZE: usize = 8;

#[inline(always)]
pub fn read16(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([buf[at], buf[at + 1]])
}

#[inline(always)]
pub fn read32(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(buf[at..at + 4].try_into().expect("four bytes"))
}

#[inline(always)]
pub fn read64(buf: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(buf[at..at + 8].try_into().expect("eight bytes"))
}

const PRIME3: u32 = 506_832_829;
const PRIME4: u32 = 2_654_435_761;
const PRIME5: u64 = 889_523_592_379;
const PRIME6: u64 = 227_718_039_650_203;
const PRIME7: u64 = 58_295_818_150_454_627;
const PRIME8: u64 = 0xCF1B_BCDC_B7A5_6463;

/// Hashes `MLS` bytes at `at` into `bits` bits.
#[inline(always)]
pub fn hash_at<const MLS: u32>(buf: &[u8], at: usize, bits: u32) -> usize {
    match MLS {
        5 => (((read64(buf, at) << 24).wrapping_mul(PRIME5)) >> (64 - bits)) as usize,
        6 => (((read64(buf, at) << 16).wrapping_mul(PRIME6)) >> (64 - bits)) as usize,
        7 => (((read64(buf, at) << 8).wrapping_mul(PRIME7)) >> (64 - bits)) as usize,
        8 => ((read64(buf, at).wrapping_mul(PRIME8)) >> (64 - bits)) as usize,
        _ => ((read32(buf, at).wrapping_mul(PRIME4)) >> (32 - bits)) as usize,
    }
}

/// Hash of three bytes (for the three-byte table of the optimal parsers).
#[inline(always)]
pub fn hash3_at(buf: &[u8], at: usize, bits: u32) -> usize {
    (((read32(buf, at) << 8).wrapping_mul(PRIME3)) >> (32 - bits)) as usize
}

/// Runtime-dispatched hash on the minimum match length.
#[inline(always)]
pub fn hash_mls(buf: &[u8], at: usize, bits: u32, mls: u32) -> usize {
    match mls {
        5 => hash_at::<5>(buf, at, bits),
        6 => hash_at::<6>(buf, at, bits),
        7 => hash_at::<7>(buf, at, bits),
        8 => hash_at::<8>(buf, at, bits),
        _ => hash_at::<4>(buf, at, bits),
    }
}

/// Length of the common prefix of `buf[ip..limit]` and `buf[m..]`.
#[inline(always)]
pub fn count(buf: &[u8], ip: usize, m: usize, limit: usize) -> usize {
    let start = ip;
    let mut ip = ip;
    let mut m = m;
    while ip + 8 <= limit {
        let diff = read64(buf, ip) ^ read64(buf, m);
        if diff != 0 {
            return ip - start + (diff.trailing_zeros() >> 3) as usize;
        }
        ip += 8;
        m += 8;
    }
    if ip + 4 <= limit && read32(buf, ip) == read32(buf, m) {
        ip += 4;
        m += 4;
    }
    if ip + 2 <= limit && read16(buf, ip) == read16(buf, m) {
        ip += 2;
        m += 2;
    }
    if ip < limit && buf[ip] == buf[m] {
        ip += 1;
    }
    ip - start
}

/// The reference encoder's bit mixer (from XXH3), used to derive the row finder's hash salt.
fn bitmix(mut value: u64, len: u64) -> u64 {
    value ^= value.rotate_right(49) ^ value.rotate_right(24);
    value = value.wrapping_mul(0x9FB2_1C65_1E98_DF25);
    value ^= (value >> 35).wrapping_add(len);
    value = value.wrapping_mul(0x9FB2_1C65_1E98_DF25);
    value ^ (value >> 28)
}

/// The salt of a freshly reset context, so output does not depend on earlier compressions.
pub fn fresh_hash_salt() -> u64 {
    bitmix(0, 8) ^ bitmix(0, 4)
}

/// Hashes `mls` bytes with a salt, to `bits` bits (the row finder's tagged hash).
#[inline(always)]
pub fn hash_salted<const MLS: u32>(buf: &[u8], at: usize, bits: u32, salt: u64) -> u32 {
    match MLS {
        5 => ((((read64(buf, at) << 24).wrapping_mul(PRIME5)) ^ salt) >> (64 - bits)) as u32,
        6 => ((((read64(buf, at) << 16).wrapping_mul(PRIME6)) ^ salt) >> (64 - bits)) as u32,
        _ => ((read32(buf, at).wrapping_mul(PRIME4)) ^ salt as u32) >> (32 - bits),
    }
}

/// Match-finder state that lives across blocks.
pub struct MatchState {
    pub cp: CParams,
    pub hash: Vec<u32>,
    pub chain: Vec<u32>,
    /// Row finder: one tag byte per hash entry, the first byte of a row being its head index.
    pub tags: Vec<u8>,
    pub row_hash_log: u32,
    pub hash_salt: u64,
    /// The three-byte table of the optimal parsers (empty unless the minimum match is 3).
    pub hash3: Vec<u32>,
    pub hash_log3: u32,
    pub lazy_skipping: bool,
    /// Next index (not position) whose chain/tree insertion is pending.
    pub next_to_update: u32,
    /// Index of the first byte of the window.
    pub window_start: u32,
    /// Index where a loaded dictionary ends; zero when none is in play.
    pub loaded_dict_end: u32,
}

impl MatchState {
    pub fn new(cp: CParams) -> Self {
        let row = uses_row_finder(&cp);
        let with_chain = cp.strategy > Strategy::Fast && !row;
        let row_log = cp.search_log.clamp(4, 6);
        MatchState {
            cp,
            hash: vec![0; 1usize << cp.hash_log],
            chain: if with_chain {
                vec![0; 1usize << cp.chain_log]
            } else {
                Vec::new()
            },
            tags: if row {
                vec![0; 1usize << cp.hash_log]
            } else {
                Vec::new()
            },
            row_hash_log: if row { cp.hash_log - row_log } else { 0 },
            hash_salt: fresh_hash_salt(),
            hash3: if cp.strategy >= Strategy::BtOpt && cp.min_match == 3 {
                vec![0; 1usize << cp.window_log.min(17)]
            } else {
                Vec::new()
            },
            hash_log3: if cp.strategy >= Strategy::BtOpt && cp.min_match == 3 {
                cp.window_log.min(17)
            } else {
                0
            },
            lazy_skipping: false,
            next_to_update: 0,
            window_start: 0,
            loaded_dict_end: 0,
        }
    }

    /// The lowest index a match may start from when parsing at index `current`.
    #[inline(always)]
    pub fn lowest_prefix_index(&self, current: u32, window_log: u32) -> u32 {
        let max_distance = 1u32 << window_log;
        let lowest_valid = self.window_start;
        let within_window = if current - lowest_valid > max_distance {
            current - max_distance
        } else {
            lowest_valid
        };
        if self.loaded_dict_end != 0 {
            lowest_valid
        } else {
            within_window
        }
    }

    /// Subtracts `delta` from every stored index (entries that would fall below the first byte
    /// of the window become empty), so indexes can keep growing past 32 bits. The binary tree's
    /// "unsorted" mark, a stored 1, is kept.
    pub fn rebase(&mut self, delta: u32, first_index: u32) {
        let keep_mark = self.cp.strategy == Strategy::BtLazy2;
        let reduce = |entry: &mut u32| {
            *entry = if *entry < delta.saturating_add(2) {
                0
            } else {
                *entry - delta
            };
        };
        self.hash.iter_mut().for_each(reduce);
        self.hash3.iter_mut().for_each(reduce);
        for entry in self.chain.iter_mut() {
            if keep_mark && *entry == 1 {
                continue;
            }
            reduce(entry);
        }
        self.next_to_update = self.next_to_update.saturating_sub(delta).max(first_index);
        self.window_start = self.window_start.saturating_sub(delta).max(first_index);
        self.loaded_dict_end = self.loaded_dict_end.saturating_sub(delta);
    }
}
