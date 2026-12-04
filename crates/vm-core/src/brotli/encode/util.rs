//! Small shared pieces of the encoder: logarithms, the bit writer, commands and histograms.

use super::super::enc_tables_gen::LOG2_TABLE;
use super::super::prefix::{COPY_BASE, COPY_EXTRA_BITS, INSERT_BASE, INSERT_EXTRA_BITS};

#[inline(always)]
pub fn log2_floor_nonzero(n: usize) -> u32 {
    usize::BITS - 1 - n.leading_zeros()
}

/// `log2` of small integers by table, with `log2(0) == 0`.
#[inline(always)]
pub fn fast_log2(v: usize) -> f64 {
    if v < 256 {
        LOG2_TABLE[v]
    } else {
        (v as f64).log2()
    }
}

// ---------------------------------------------------------------------------------------------
// The bit writer: `pos` counts bits into `array`, which the caller keeps 8 bytes longer than
// the bits written so far.

#[inline(always)]
pub fn write_bits(n_bits: usize, bits: u64, pos: &mut usize, array: &mut [u8]) {
    debug_assert!(n_bits <= 56);
    debug_assert!(n_bits == 64 || (bits >> n_bits) == 0);
    let at = *pos >> 3;
    let v = u64::from(array[at]) | (bits << (*pos & 7));
    array[at..at + 8].copy_from_slice(&v.to_le_bytes());
    *pos += n_bits;
}

#[inline(always)]
pub fn write_bits_prepare_storage(pos: usize, array: &mut [u8]) {
    debug_assert!(pos & 7 == 0);
    array[pos >> 3] = 0;
}

// ---------------------------------------------------------------------------------------------
// Insert and copy length codes.

#[inline(always)]
pub fn get_insert_length_code(insert_len: usize) -> u16 {
    if insert_len < 6 {
        insert_len as u16
    } else if insert_len < 130 {
        let nbits = log2_floor_nonzero(insert_len - 2) - 1;
        ((nbits << 1) + ((insert_len - 2) >> nbits) as u32 + 2) as u16
    } else if insert_len < 2114 {
        (log2_floor_nonzero(insert_len - 66) + 10) as u16
    } else if insert_len < 6210 {
        21
    } else if insert_len < 22594 {
        22
    } else {
        23
    }
}

#[inline(always)]
pub fn get_copy_length_code(copy_len: usize) -> u16 {
    if copy_len < 10 {
        (copy_len - 2) as u16
    } else if copy_len < 134 {
        let nbits = log2_floor_nonzero(copy_len - 6) - 1;
        ((nbits << 1) + ((copy_len - 6) >> nbits) as u32 + 4) as u16
    } else if copy_len < 2118 {
        (log2_floor_nonzero(copy_len - 70) + 12) as u16
    } else {
        23
    }
}

#[inline(always)]
pub fn combine_length_codes(inscode: u16, copycode: u16, use_last_distance: bool) -> u16 {
    let bits64 = (copycode & 0x7) | ((inscode & 0x7) << 3);
    if use_last_distance && inscode < 8 && copycode < 16 {
        if copycode < 8 {
            bits64
        } else {
            bits64 | 64
        }
    } else {
        let mut offset = 2 * u32::from((copycode >> 3) + 3 * (inscode >> 3));
        offset = (offset << 5) + 0x40 + ((0x0052_0D40u32 >> offset) & 0xC0);
        (offset as u16) | bits64
    }
}

#[inline(always)]
pub fn get_length_code(insert_len: usize, copy_len: usize, use_last_distance: bool) -> u16 {
    combine_length_codes(
        get_insert_length_code(insert_len),
        get_copy_length_code(copy_len),
        use_last_distance,
    )
}

#[inline(always)]
pub fn get_insert_base(code: u16) -> u32 {
    INSERT_BASE[code as usize]
}
#[inline(always)]
pub fn get_insert_extra(code: u16) -> u32 {
    u32::from(INSERT_EXTRA_BITS[code as usize])
}
#[inline(always)]
pub fn get_copy_base(code: u16) -> u32 {
    COPY_BASE[code as usize]
}
#[inline(always)]
pub fn get_copy_extra(code: u16) -> u32 {
    u32::from(COPY_EXTRA_BITS[code as usize])
}

// ---------------------------------------------------------------------------------------------
// Distance parameters and codes.

#[derive(Clone, Copy, Debug)]
pub struct DistanceParams {
    pub distance_postfix_bits: u32,
    pub num_direct_distance_codes: u32,
    pub alphabet_size_max: u32,
    pub alphabet_size_limit: u32,
    pub max_distance: usize,
}

impl DistanceParams {
    pub fn new(postfix_bits: u32, num_direct: u32, large_window: bool) -> Self {
        use super::super::prefix::*;
        let mut alphabet_size_max =
            distance_alphabet_size(postfix_bits, num_direct, MAX_DISTANCE_BITS);
        let mut alphabet_size_limit = alphabet_size_max;
        let mut max_distance = num_direct + (1u32 << (MAX_DISTANCE_BITS + postfix_bits + 2))
            - (1u32 << (postfix_bits + 2));
        if large_window {
            let (limit, max) = distance_code_limit(MAX_ALLOWED_DISTANCE, postfix_bits, num_direct);
            alphabet_size_max =
                distance_alphabet_size(postfix_bits, num_direct, LARGE_MAX_DISTANCE_BITS);
            alphabet_size_limit = limit;
            max_distance = max;
        }
        DistanceParams {
            distance_postfix_bits: postfix_bits,
            num_direct_distance_codes: num_direct,
            alphabet_size_max,
            alphabet_size_limit,
            max_distance: max_distance as usize,
        }
    }
}

#[inline(always)]
pub fn prefix_encode_copy_distance(
    distance_code: usize,
    num_direct_codes: usize,
    postfix_bits: usize,
) -> (u16, u32) {
    if distance_code < 16 + num_direct_codes {
        return (distance_code as u16, 0);
    }
    let dist = (1usize << (postfix_bits + 2)) + (distance_code - 16 - num_direct_codes);
    let bucket = log2_floor_nonzero(dist) as usize - 1;
    let postfix_mask = (1usize << postfix_bits) - 1;
    let postfix = dist & postfix_mask;
    let prefix = (dist >> bucket) & 1;
    let offset = (2 + prefix) << bucket;
    let nbits = bucket - postfix_bits;
    let code = ((nbits << 10)
        | (16 + num_direct_codes + ((2 * (nbits - 1) + prefix) << postfix_bits) + postfix))
        as u16;
    (code, ((dist - offset) >> postfix_bits) as u32)
}

// ---------------------------------------------------------------------------------------------
// Commands.

#[derive(Clone, Copy, Debug, Default)]
pub struct Command {
    pub insert_len: u32,
    /// The copy length in the low 25 bits and `copy_code - copy_len` in the high 7.
    pub copy_len: u32,
    pub dist_extra: u32,
    pub cmd_prefix: u16,
    /// The distance code in the low 10 bits and the number of extra bits in the high 6.
    pub dist_prefix: u16,
}

impl Command {
    pub fn new(
        dist: &DistanceParams,
        insert_len: usize,
        copy_len: usize,
        copy_len_code_delta: i32,
        distance_code: usize,
    ) -> Self {
        let delta = u32::from((copy_len_code_delta as i8) as u8);
        let (dist_prefix, dist_extra) = prefix_encode_copy_distance(
            distance_code,
            dist.num_direct_distance_codes as usize,
            dist.distance_postfix_bits as usize,
        );
        let cmd_prefix = get_length_code(
            insert_len,
            (copy_len as i64 + i64::from(copy_len_code_delta)) as usize,
            (dist_prefix & 0x3FF) == 0,
        );
        Command {
            insert_len: insert_len as u32,
            copy_len: (copy_len as u32) | (delta << 25),
            dist_extra,
            cmd_prefix,
            dist_prefix,
        }
    }

    pub fn insert_only(insert_len: usize) -> Self {
        Command {
            insert_len: insert_len as u32,
            copy_len: 4 << 25,
            dist_extra: 0,
            dist_prefix: 16,
            cmd_prefix: get_length_code(insert_len, 4, false),
        }
    }

    #[inline(always)]
    pub fn copy_length(&self) -> u32 {
        self.copy_len & 0x1FF_FFFF
    }

    #[inline(always)]
    pub fn copy_length_code(&self) -> u32 {
        let modifier = self.copy_len >> 25;
        let delta = ((modifier | ((modifier & 0x40) << 1)) as u8) as i8;
        (self.copy_length() as i32 + i32::from(delta)) as u32
    }

    pub fn restore_distance_code(&self, dist: &DistanceParams) -> u32 {
        if u32::from(self.dist_prefix & 0x3FF) < 16 + dist.num_direct_distance_codes {
            u32::from(self.dist_prefix & 0x3FF)
        } else {
            let dcode = u32::from(self.dist_prefix & 0x3FF);
            let nbits = u32::from(self.dist_prefix >> 10);
            let extra = self.dist_extra;
            let postfix_mask = (1u32 << dist.distance_postfix_bits) - 1;
            let hcode = (dcode - dist.num_direct_distance_codes - 16) >> dist.distance_postfix_bits;
            let lcode = (dcode - dist.num_direct_distance_codes - 16) & postfix_mask;
            let offset = ((2 + (hcode & 1)) << nbits) - 4;
            ((offset + extra) << dist.distance_postfix_bits)
                + lcode
                + dist.num_direct_distance_codes
                + 16
        }
    }

    #[inline(always)]
    pub fn distance_context(&self) -> u32 {
        let r = u32::from(self.cmd_prefix >> 6);
        let c = u32::from(self.cmd_prefix & 7);
        if (r == 0 || r == 2 || r == 4 || r == 7) && c <= 2 {
            c
        } else {
            3
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Histograms.

pub const NUM_HISTOGRAM_DISTANCE_SYMBOLS: usize = 544;

#[derive(Clone)]
pub struct Histogram<const N: usize> {
    pub data: [u32; N],
    pub total_count: usize,
    pub bit_cost: f64,
}

pub type HistogramLiteral = Histogram<256>;
pub type HistogramCommand = Histogram<704>;
pub type HistogramDistance = Histogram<NUM_HISTOGRAM_DISTANCE_SYMBOLS>;

impl<const N: usize> Histogram<N> {
    pub const SIZE: usize = N;

    pub fn new() -> Self {
        Histogram {
            data: [0; N],
            total_count: 0,
            bit_cost: f64::INFINITY,
        }
    }

    pub fn clear(&mut self) {
        self.data = [0; N];
        self.total_count = 0;
        self.bit_cost = f64::INFINITY;
    }

    #[inline(always)]
    pub fn add(&mut self, value: usize) {
        self.data[value] += 1;
        self.total_count += 1;
    }

    pub fn add_histogram(&mut self, other: &Histogram<N>) {
        self.total_count += other.total_count;
        for (slot, value) in self.data.iter_mut().zip(other.data.iter()) {
            *slot += value;
        }
    }
}

impl<const N: usize> Default for Histogram<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl HistogramLiteral {
    pub fn add_vector(&mut self, values: &[u8]) {
        self.total_count += values.len();
        for &value in values {
            self.data[value as usize] += 1;
        }
    }
}

pub fn clear_histograms<const N: usize>(histograms: &mut [Histogram<N>]) {
    for histogram in histograms {
        histogram.clear();
    }
}

// ---------------------------------------------------------------------------------------------
// Block splits and the meta-block description.

#[derive(Clone, Default)]
pub struct BlockSplit {
    pub num_types: usize,
    pub num_blocks: usize,
    pub types: Vec<u8>,
    pub lengths: Vec<u32>,
}

#[derive(Clone, Default)]
pub struct MetaBlockSplit {
    pub literal_split: BlockSplit,
    pub command_split: BlockSplit,
    pub distance_split: BlockSplit,
    pub literal_context_map: Vec<u32>,
    pub literal_context_map_size: usize,
    pub distance_context_map: Vec<u32>,
    pub distance_context_map_size: usize,
    pub literal_histograms: Vec<HistogramLiteral>,
    pub command_histograms: Vec<HistogramCommand>,
    pub distance_histograms: Vec<HistogramDistance>,
}

// ---------------------------------------------------------------------------------------------
// Matching.

/// The number of leading bytes `s1` and `s2` share, at most `limit` (both hold at least `limit`).
#[inline(always)]
pub fn find_match_length_with_limit(s1: &[u8], s2: &[u8], limit: usize) -> usize {
    let a = &s1[..limit];
    let b = &s2[..limit];
    let mut matched = 0usize;
    while matched + 8 <= limit {
        let x = u64::from_le_bytes(a[matched..matched + 8].try_into().unwrap())
            ^ u64::from_le_bytes(b[matched..matched + 8].try_into().unwrap());
        if x != 0 {
            return matched + (x.trailing_zeros() >> 3) as usize;
        }
        matched += 8;
    }
    while matched < limit && a[matched] == b[matched] {
        matched += 1;
    }
    matched
}

#[inline(always)]
pub fn load_u32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

#[inline(always)]
pub fn load_u64(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}
