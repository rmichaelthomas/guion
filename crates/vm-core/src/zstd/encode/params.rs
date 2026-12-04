//! Compression parameters: the per-level table and its adjustment for the input size, following
//! the reference encoder's choices so levels mean the same thing.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Strategy {
    Fast = 1,
    DFast = 2,
    Greedy = 3,
    Lazy = 4,
    Lazy2 = 5,
    BtLazy2 = 6,
    BtOpt = 7,
    BtUltra = 8,
    BtUltra2 = 9,
}

impl Strategy {
    pub fn number(self) -> u32 {
        self as u32
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CParams {
    pub window_log: u32,
    pub chain_log: u32,
    pub hash_log: u32,
    pub search_log: u32,
    pub min_match: u32,
    pub target_length: u32,
    pub strategy: Strategy,
}

const fn row(w: u32, c: u32, h: u32, s: u32, l: u32, t: u32, strategy: Strategy) -> CParams {
    CParams {
        window_log: w,
        chain_log: c,
        hash_log: h,
        search_log: s,
        min_match: l,
        target_length: t,
        strategy,
    }
}

use Strategy::{BtLazy2, BtOpt, BtUltra, BtUltra2, DFast, Fast, Greedy, Lazy, Lazy2};

/// Indexed `[table][level]`: table 0 is for sources above 256 KB, then up to 256 KB, 128 KB,
/// and 16 KB. Row 0 is the base for negative levels.
const TABLE: [[CParams; 23]; 4] = [
    [
        row(19, 12, 13, 1, 6, 1, Fast),
        row(19, 13, 14, 1, 7, 0, Fast),
        row(20, 15, 16, 1, 6, 0, Fast),
        row(21, 16, 17, 1, 5, 0, DFast),
        row(21, 18, 18, 1, 5, 0, DFast),
        row(21, 18, 19, 3, 5, 2, Greedy),
        row(21, 18, 19, 3, 5, 4, Lazy),
        row(21, 19, 20, 4, 5, 8, Lazy),
        row(21, 19, 20, 4, 5, 16, Lazy2),
        row(22, 20, 21, 4, 5, 16, Lazy2),
        row(22, 21, 22, 5, 5, 16, Lazy2),
        row(22, 21, 22, 6, 5, 16, Lazy2),
        row(22, 22, 23, 6, 5, 32, Lazy2),
        row(22, 22, 22, 4, 5, 32, BtLazy2),
        row(22, 22, 23, 5, 5, 32, BtLazy2),
        row(22, 23, 23, 6, 5, 32, BtLazy2),
        row(22, 22, 22, 5, 5, 48, BtOpt),
        row(23, 23, 22, 5, 4, 64, BtOpt),
        row(23, 23, 22, 6, 3, 64, BtUltra),
        row(23, 24, 22, 7, 3, 256, BtUltra2),
        row(25, 25, 23, 7, 3, 256, BtUltra2),
        row(26, 26, 24, 7, 3, 512, BtUltra2),
        row(27, 27, 25, 9, 3, 999, BtUltra2),
    ],
    [
        row(18, 12, 13, 1, 5, 1, Fast),
        row(18, 13, 14, 1, 6, 0, Fast),
        row(18, 14, 14, 1, 5, 0, DFast),
        row(18, 16, 16, 1, 4, 0, DFast),
        row(18, 16, 17, 3, 5, 2, Greedy),
        row(18, 17, 18, 5, 5, 2, Greedy),
        row(18, 18, 19, 3, 5, 4, Lazy),
        row(18, 18, 19, 4, 4, 4, Lazy),
        row(18, 18, 19, 4, 4, 8, Lazy2),
        row(18, 18, 19, 5, 4, 8, Lazy2),
        row(18, 18, 19, 6, 4, 8, Lazy2),
        row(18, 18, 19, 5, 4, 12, BtLazy2),
        row(18, 19, 19, 7, 4, 12, BtLazy2),
        row(18, 18, 19, 4, 4, 16, BtOpt),
        row(18, 18, 19, 4, 3, 32, BtOpt),
        row(18, 18, 19, 6, 3, 128, BtOpt),
        row(18, 19, 19, 6, 3, 128, BtUltra),
        row(18, 19, 19, 8, 3, 256, BtUltra),
        row(18, 19, 19, 6, 3, 128, BtUltra2),
        row(18, 19, 19, 8, 3, 256, BtUltra2),
        row(18, 19, 19, 10, 3, 512, BtUltra2),
        row(18, 19, 19, 12, 3, 512, BtUltra2),
        row(18, 19, 19, 13, 3, 999, BtUltra2),
    ],
    [
        row(17, 12, 12, 1, 5, 1, Fast),
        row(17, 12, 13, 1, 6, 0, Fast),
        row(17, 13, 15, 1, 5, 0, Fast),
        row(17, 15, 16, 2, 5, 0, DFast),
        row(17, 17, 17, 2, 4, 0, DFast),
        row(17, 16, 17, 3, 4, 2, Greedy),
        row(17, 16, 17, 3, 4, 4, Lazy),
        row(17, 16, 17, 3, 4, 8, Lazy2),
        row(17, 16, 17, 4, 4, 8, Lazy2),
        row(17, 16, 17, 5, 4, 8, Lazy2),
        row(17, 16, 17, 6, 4, 8, Lazy2),
        row(17, 17, 17, 5, 4, 8, BtLazy2),
        row(17, 18, 17, 7, 4, 12, BtLazy2),
        row(17, 18, 17, 3, 4, 12, BtOpt),
        row(17, 18, 17, 4, 3, 32, BtOpt),
        row(17, 18, 17, 6, 3, 256, BtOpt),
        row(17, 18, 17, 6, 3, 128, BtUltra),
        row(17, 18, 17, 8, 3, 256, BtUltra),
        row(17, 18, 17, 10, 3, 512, BtUltra),
        row(17, 18, 17, 5, 3, 256, BtUltra2),
        row(17, 18, 17, 7, 3, 512, BtUltra2),
        row(17, 18, 17, 9, 3, 512, BtUltra2),
        row(17, 18, 17, 11, 3, 999, BtUltra2),
    ],
    [
        row(14, 12, 13, 1, 5, 1, Fast),
        row(14, 14, 15, 1, 5, 0, Fast),
        row(14, 14, 15, 1, 4, 0, Fast),
        row(14, 14, 15, 2, 4, 0, DFast),
        row(14, 14, 14, 4, 4, 2, Greedy),
        row(14, 14, 14, 3, 4, 4, Lazy),
        row(14, 14, 14, 4, 4, 8, Lazy2),
        row(14, 14, 14, 6, 4, 8, Lazy2),
        row(14, 14, 14, 8, 4, 8, Lazy2),
        row(14, 15, 14, 5, 4, 8, BtLazy2),
        row(14, 15, 14, 9, 4, 8, BtLazy2),
        row(14, 15, 14, 3, 4, 12, BtOpt),
        row(14, 15, 14, 4, 3, 24, BtOpt),
        row(14, 15, 14, 5, 3, 32, BtUltra),
        row(14, 15, 15, 6, 3, 64, BtUltra),
        row(14, 15, 15, 7, 3, 256, BtUltra),
        row(14, 15, 15, 5, 3, 48, BtUltra2),
        row(14, 15, 15, 6, 3, 128, BtUltra2),
        row(14, 15, 15, 7, 3, 256, BtUltra2),
        row(14, 15, 15, 8, 3, 256, BtUltra2),
        row(14, 15, 15, 8, 3, 512, BtUltra2),
        row(14, 15, 15, 9, 3, 512, BtUltra2),
        row(14, 15, 15, 10, 3, 999, BtUltra2),
    ],
];

pub const DEFAULT_LEVEL: i32 = 3;
pub const MAX_LEVEL: i32 = 19;
pub const MIN_LEVEL: i32 = 1;
const WINDOW_LOG_MIN: u32 = 10;
const HASH_LOG_MIN: u32 = 6;
pub const WINDOW_LOG_MAX: u32 = 30;

fn highbit(value: u32) -> u32 {
    31 - value.leading_zeros()
}

/// The parameters for `level` when the input is `size` bytes (`None` when unknown), with an
/// optional dictionary of `dict_size` bytes.
pub fn cparams_for(level: i32, size: Option<u64>, dict_size: usize) -> CParams {
    let row_size = match size {
        None if dict_size == 0 => u64::MAX,
        None => dict_size as u64 + 500,
        Some(size) => size + dict_size as u64,
    };
    let table = usize::from(row_size <= 256 << 10)
        + usize::from(row_size <= 128 << 10)
        + usize::from(row_size <= 16 << 10);
    let level = level.clamp(MIN_LEVEL, MAX_LEVEL) as usize;
    adjust(TABLE[table][level], size, dict_size)
}

/// The reference encoder's `ZSTD_adjustCParams_internal`: shrink the window and tables for
/// small inputs.
pub fn adjust(mut cp: CParams, size: Option<u64>, dict_size: usize) -> CParams {
    let max_window_resize = 1u64 << (WINDOW_LOG_MAX - 1);
    let dict_size = dict_size as u64;
    if let Some(src) = size {
        if src <= max_window_resize && dict_size <= max_window_resize {
            let total = (src + dict_size) as u32;
            let src_log = if total < (1 << HASH_LOG_MIN) {
                HASH_LOG_MIN
            } else {
                highbit(total - 1) + 1
            };
            cp.window_log = cp.window_log.min(src_log);
        }
        let dict_and_window = dict_and_window_log(cp.window_log, src, dict_size);
        let cycle_log = cp.chain_log - u32::from(cp.strategy >= BtLazy2);
        cp.hash_log = cp.hash_log.min(dict_and_window + 1);
        if cycle_log > dict_and_window {
            cp.chain_log -= cycle_log - dict_and_window;
        }
    } else if dict_size <= max_window_resize {
        // Unknown source: keep the level's window.
    }
    cp.window_log = cp.window_log.max(WINDOW_LOG_MIN);
    // The row-based finder (greedy to lazy2) keys 32 bits of hash minus the row bits.
    if (Strategy::Greedy..=Strategy::Lazy2).contains(&cp.strategy) {
        let row_log = cp.search_log.clamp(4, 6);
        let max_hash_log = 24 + row_log;
        cp.hash_log = cp.hash_log.min(max_hash_log);
    }
    cp
}

fn dict_and_window_log(window_log: u32, src: u64, dict: u64) -> u32 {
    if dict == 0 {
        return window_log;
    }
    let window = 1u64 << window_log;
    let both = dict + window;
    if window >= dict + src {
        window_log
    } else if both >= 1u64 << WINDOW_LOG_MAX {
        WINDOW_LOG_MAX
    } else {
        highbit((both - 1) as u32) + 1
    }
}
