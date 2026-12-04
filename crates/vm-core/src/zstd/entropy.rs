//! Entropy coding for the encoder: histograms, FSE count normalization and cost estimates,
//! Huffman code construction (length-limited), table description writing, and literal stream
//! encoding. These follow the reference encoder's choices closely, so output sizes track it.

// The count normalization and tree construction below follow the reference encoder step for step;
// keeping its index-based loops keeps them checkable against it.
#![allow(clippy::needless_range_loop)]

use super::bits::{BitWriter, SliceWriter};
use super::fse::{write_norm_count, FseEncoder};
use super::huffman::MAX_BITS;

pub fn highbit32(value: u32) -> u32 {
    31 - value.leading_zeros()
}

// ---------------------------------------------------------------------------------------------
// Histograms

/// Counts byte values. Returns the largest count and the highest symbol present.
pub fn count_bytes(src: &[u8], counts: &mut [u32; 256]) -> (u32, usize) {
    let mut c1 = [0u32; 256];
    let mut c2 = [0u32; 256];
    let mut c3 = [0u32; 256];
    let mut c4 = [0u32; 256];
    let mut chunks = src.chunks_exact(4);
    for chunk in &mut chunks {
        c1[chunk[0] as usize] += 1;
        c2[chunk[1] as usize] += 1;
        c3[chunk[2] as usize] += 1;
        c4[chunk[3] as usize] += 1;
    }
    for &byte in chunks.remainder() {
        c1[byte as usize] += 1;
    }
    let mut largest = 0;
    let mut max_symbol = 0;
    for symbol in 0..256 {
        let total = c1[symbol] + c2[symbol] + c3[symbol] + c4[symbol];
        counts[symbol] = total;
        if total > largest {
            largest = total;
        }
        if total > 0 {
            max_symbol = symbol;
        }
    }
    (largest, max_symbol)
}

/// Counts small symbols (codes below 256), over the first `max_symbol_hint + 1` slots.
pub fn count_codes(src: &[u8], counts: &mut [u32], max_symbol: usize) -> u32 {
    counts[..=max_symbol].fill(0);
    for &code in src {
        counts[code as usize] += 1;
    }
    counts[..=max_symbol].iter().copied().max().unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// FSE normalization and costs

pub const FSE_MAX_TABLE_LOG: u32 = 12;
const FSE_DEFAULT_TABLE_LOG: u32 = 11;
const FSE_MIN_TABLE_LOG: u32 = 5;

fn fse_min_table_log(src_size: usize, max_symbol: u32) -> u32 {
    let from_source = highbit32(src_size as u32) + 1;
    let from_symbols = highbit32(max_symbol) + 2;
    from_source.min(from_symbols)
}

pub fn fse_optimal_table_log_internal(
    max_log: u32,
    src_size: usize,
    max_symbol: u32,
    minus: u32,
) -> u32 {
    let max_bits_source = highbit32((src_size - 1) as u32).wrapping_sub(minus);
    let mut log = if max_log == 0 {
        FSE_DEFAULT_TABLE_LOG
    } else {
        max_log
    };
    let min_bits = fse_min_table_log(src_size, max_symbol);
    if max_bits_source < log {
        log = max_bits_source;
    }
    if min_bits > log {
        log = min_bits;
    }
    log.clamp(FSE_MIN_TABLE_LOG, FSE_MAX_TABLE_LOG)
}

pub fn fse_optimal_table_log(max_log: u32, src_size: usize, max_symbol: u32) -> u32 {
    fse_optimal_table_log_internal(max_log, src_size, max_symbol, 2)
}

/// A histogram that cannot be normalized to the requested table size.
#[derive(Debug)]
pub struct NormalizeError;

fn normalize_m2(
    norm: &mut [i16],
    log: u32,
    count: &[u32],
    mut total: u64,
    max_symbol: usize,
    low_prob: i16,
) -> Result<(), NormalizeError> {
    const NOT_YET: i16 = -2;
    let mut distributed: u32 = 0;
    let low_threshold = (total >> log) as u32;
    let mut low_one = ((total * 3) >> (log + 1)) as u32;
    for s in 0..=max_symbol {
        if count[s] == 0 {
            norm[s] = 0;
            continue;
        }
        if count[s] <= low_threshold {
            norm[s] = low_prob;
            distributed += 1;
            total -= u64::from(count[s]);
            continue;
        }
        if count[s] <= low_one {
            norm[s] = 1;
            distributed += 1;
            total -= u64::from(count[s]);
            continue;
        }
        norm[s] = NOT_YET;
    }
    let mut to_distribute = (1u32 << log) - distributed;
    if to_distribute == 0 {
        return Ok(());
    }
    if total / u64::from(to_distribute) > u64::from(low_one) {
        low_one = ((total * 3) / (u64::from(to_distribute) * 2)) as u32;
        for s in 0..=max_symbol {
            if norm[s] == NOT_YET && count[s] <= low_one {
                norm[s] = 1;
                distributed += 1;
                total -= u64::from(count[s]);
            }
        }
        to_distribute = (1u32 << log) - distributed;
    }
    if distributed as usize == max_symbol + 1 {
        let mut max_v = 0;
        let mut max_c = 0;
        for s in 0..=max_symbol {
            if count[s] > max_c {
                max_v = s;
                max_c = count[s];
            }
        }
        norm[max_v] += to_distribute as i16;
        return Ok(());
    }
    if total == 0 {
        let mut s = 0;
        while to_distribute > 0 {
            if norm[s] > 0 {
                to_distribute -= 1;
                norm[s] += 1;
            }
            s = (s + 1) % (max_symbol + 1);
        }
        return Ok(());
    }
    let v_step_log = 62 - u64::from(log);
    let mid = (1u64 << (v_step_log - 1)) - 1;
    let r_step = (((1u64 << v_step_log) * u64::from(to_distribute)) + mid) / total;
    let mut tmp_total = mid;
    for s in 0..=max_symbol {
        if norm[s] == NOT_YET {
            let end = tmp_total + u64::from(count[s]) * r_step;
            let start = (tmp_total >> v_step_log) as u32;
            let finish = (end >> v_step_log) as u32;
            let weight = finish - start;
            if weight < 1 {
                return Err(NormalizeError);
            }
            norm[s] = weight as i16;
            tmp_total = end;
        }
    }
    Ok(())
}

/// Normalizes `count[..=max_symbol]` to a table of `1 << log` cells. `Ok(false)` means one symbol
/// holds everything (the caller should have used a run-length form).
pub fn fse_normalize_count(
    norm: &mut [i16],
    mut log: u32,
    count: &[u32],
    total: usize,
    max_symbol: usize,
    use_low_prob: bool,
) -> Result<bool, NormalizeError> {
    if log == 0 {
        log = FSE_DEFAULT_TABLE_LOG;
    }
    if !(FSE_MIN_TABLE_LOG..=FSE_MAX_TABLE_LOG).contains(&log) {
        return Err(NormalizeError);
    }
    if log < fse_min_table_log(total, max_symbol as u32) {
        return Err(NormalizeError);
    }
    const RTB: [u64; 8] = [0, 473195, 504333, 520860, 550000, 700000, 750000, 830000];
    let low_prob: i16 = if use_low_prob { -1 } else { 1 };
    let scale = 62 - u64::from(log);
    let step = (1u64 << 62) / total as u64;
    let v_step = 1u64 << (scale - 20);
    let mut still_to_distribute: i32 = 1 << log;
    let mut largest = 0usize;
    let mut largest_p: i16 = 0;
    let low_threshold = (total >> log) as u32;
    for s in 0..=max_symbol {
        if count[s] as usize == total {
            return Ok(false);
        }
        if count[s] == 0 {
            norm[s] = 0;
            continue;
        }
        if count[s] <= low_threshold {
            norm[s] = low_prob;
            still_to_distribute -= 1;
        } else {
            let scaled = u64::from(count[s]) * step;
            let mut proba = (scaled >> scale) as i16;
            if proba < 8 {
                let rest_to_beat = v_step * RTB[proba as usize];
                proba += i16::from(scaled - ((proba as u64) << scale) > rest_to_beat);
            }
            if proba > largest_p {
                largest_p = proba;
                largest = s;
            }
            norm[s] = proba;
            still_to_distribute -= i32::from(proba);
        }
    }
    if -still_to_distribute >= i32::from(norm[largest] >> 1) {
        normalize_m2(norm, log, count, total as u64, max_symbol, low_prob)?;
    } else {
        norm[largest] += still_to_distribute as i16;
    }
    Ok(true)
}

/// -log2(x / 256) * 256, for x in 0..256.
const INVERSE_PROBABILITY_LOG256: [u32; 256] = [
    0, 2048, 1792, 1642, 1536, 1453, 1386, 1329, 1280, 1236, 1197, 1162, 1130, 1100, 1073, 1047,
    1024, 1001, 980, 960, 941, 923, 906, 889, 874, 859, 844, 830, 817, 804, 791, 779, 768, 756,
    745, 734, 724, 714, 704, 694, 685, 676, 667, 658, 650, 642, 633, 626, 618, 610, 603, 595, 588,
    581, 574, 567, 561, 554, 548, 542, 535, 529, 523, 517, 512, 506, 500, 495, 489, 484, 478, 473,
    468, 463, 458, 453, 448, 443, 438, 434, 429, 424, 420, 415, 411, 407, 402, 398, 394, 390, 386,
    382, 377, 373, 370, 366, 362, 358, 354, 350, 347, 343, 339, 336, 332, 329, 325, 322, 318, 315,
    311, 308, 305, 302, 298, 295, 292, 289, 286, 282, 279, 276, 273, 270, 267, 264, 261, 258, 256,
    253, 250, 247, 244, 241, 239, 236, 233, 230, 228, 225, 222, 220, 217, 215, 212, 209, 207, 204,
    202, 199, 197, 194, 192, 190, 187, 185, 182, 180, 178, 175, 173, 171, 168, 166, 164, 162, 159,
    157, 155, 153, 151, 149, 146, 144, 142, 140, 138, 136, 134, 132, 130, 128, 126, 123, 121, 119,
    117, 115, 114, 112, 110, 108, 106, 104, 102, 100, 98, 96, 94, 93, 91, 89, 87, 85, 83, 82, 80,
    78, 76, 74, 73, 71, 69, 67, 66, 64, 62, 61, 59, 57, 55, 54, 52, 50, 49, 47, 46, 44, 42, 41, 39,
    37, 36, 34, 33, 31, 30, 28, 26, 25, 23, 22, 20, 19, 17, 16, 14, 13, 11, 10, 8, 7, 5, 4, 2, 1,
];

/// Whether low-probability symbols should use the "less than one" count (-1).
pub fn use_low_prob_count(nb_seq: usize) -> bool {
    nb_seq >= 2048
}

/// Cost in bytes of the normalized-count header for this histogram.
pub fn ncount_cost(count: &[u32], max: usize, nb_seq: usize, fse_log: u32) -> Option<usize> {
    let mut norm = [0i16; 53];
    let log = fse_optimal_table_log(fse_log, nb_seq, max as u32);
    match fse_normalize_count(
        &mut norm,
        log,
        count,
        nb_seq,
        max,
        use_low_prob_count(nb_seq),
    ) {
        Ok(true) => Some(write_norm_count(&norm[..=max], log, max).len()),
        _ => None,
    }
}

/// Cost in bits by the entropy bound.
pub fn entropy_cost(count: &[u32], max: usize, total: usize) -> usize {
    let mut cost = 0u32;
    for &c in &count[..=max] {
        let mut norm = ((256 * u64::from(c)) / total as u64) as usize;
        if c != 0 && norm == 0 {
            norm = 1;
        }
        cost = cost.wrapping_add(c.wrapping_mul(INVERSE_PROBABILITY_LOG256[norm]));
    }
    (cost >> 8) as usize
}

/// Cost in bits of the distribution under a normalized table.
pub fn cross_entropy_cost(norm: &[i16], accuracy_log: u32, count: &[u32], max: usize) -> usize {
    let shift = 8 - accuracy_log;
    let mut cost = 0u32;
    for s in 0..=max {
        let acc = if norm[s] != -1 { norm[s] as u32 } else { 1 };
        let norm256 = (acc << shift) as usize;
        cost = cost.wrapping_add(count[s].wrapping_mul(INVERSE_PROBABILITY_LOG256[norm256 & 255]));
    }
    (cost >> 8) as usize
}

impl FseEncoder {
    /// The largest symbol this table can encode.
    pub fn max_symbol(&self) -> usize {
        self.norm.len() - 1
    }

    /// Bits (scaled by 256) to encode `symbol`; at or above `(log + 1) * 256` it cannot be encoded.
    pub fn bit_cost(&self, symbol: usize, accuracy_log: u32) -> u32 {
        let (delta_nb_bits, _) = self.transform_of(symbol);
        let min_bits = delta_nb_bits >> 16;
        let threshold = (min_bits + 1) << 16;
        let table_size = 1u32 << self.log;
        let delta_from_threshold = threshold.wrapping_sub(delta_nb_bits.wrapping_add(table_size));
        let normalized = (delta_from_threshold << accuracy_log) >> self.log;
        (min_bits + 1) * (1 << accuracy_log) - normalized
    }

    /// Cost in bits of encoding `count` with this table, or `None` if a used symbol has no cell.
    pub fn cost_of(&self, count: &[u32], max: usize) -> Option<usize> {
        if self.max_symbol() < max {
            return None;
        }
        let accuracy = 8;
        let bad = (self.log + 1) << accuracy;
        let mut cost = 0usize;
        for s in 0..=max {
            if count[s] == 0 {
                continue;
            }
            let bit_cost = self.bit_cost(s, accuracy);
            if bit_cost >= bad {
                return None;
            }
            cost += count[s] as usize * bit_cost as usize;
        }
        Some(cost >> accuracy)
    }
}

// ---------------------------------------------------------------------------------------------
// FSE-compressed Huffman weights

/// Compresses a Huffman weight list with FSE. `Some(None)` means one repeated symbol (run
/// length), `None` that the list is not worth compressing.
fn compress_weights(weights: &[u8]) -> Option<Vec<u8>> {
    let size = weights.len();
    if size <= 1 {
        return None;
    }
    let mut count = [0u32; 13];
    let mut max_symbol = 0;
    let mut max_count = 0;
    for &weight in weights {
        count[weight as usize] += 1;
        max_symbol = max_symbol.max(weight as usize);
    }
    for &c in &count {
        max_count = max_count.max(c);
    }
    if max_count as usize == size || max_count == 1 {
        return None;
    }
    let log = fse_optimal_table_log(6, size, max_symbol as u32);
    let mut norm = [0i16; 13];
    match fse_normalize_count(&mut norm, log, &count, size, max_symbol, false) {
        Ok(true) => {}
        _ => return None,
    }
    let mut out = write_norm_count(&norm[..=max_symbol], log, max_symbol);
    let encoder = FseEncoder::new(&norm[..=max_symbol], log);
    let mut writer = BitWriter::new();
    let mut s1 = None;
    let mut s2 = None;
    for index in (0..size).rev() {
        let symbol = weights[index] as usize;
        let slot = if index % 2 == 0 { &mut s1 } else { &mut s2 };
        match slot {
            None => *slot = Some(encoder.init_state(symbol)),
            Some(state) => {
                encoder.encode(state, symbol, &mut writer);
                writer.flush();
            }
        }
    }
    // The last symbol written was weights[0], state 1's; flush state 2 first (read last).
    if let Some(state) = &s2 {
        encoder.flush_state(state, &mut writer);
    }
    if let Some(state) = &s1 {
        encoder.flush_state(state, &mut writer);
    }
    out.extend(writer.finish_with_sentinel());
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Huffman codes

/// An encoding table: a code length and value per byte.
#[derive(Clone)]
pub struct HufCTable {
    pub nb_bits: [u8; 256],
    pub value: [u16; 256],
    pub max_symbol: usize,
    pub log: u32,
}

impl HufCTable {
    pub fn empty() -> Self {
        HufCTable {
            nb_bits: [0; 256],
            value: [0; 256],
            max_symbol: 0,
            log: 0,
        }
    }

    /// Builds the table that decodes with `weights` (symbols 0 to n-2, the last one implied).
    pub fn from_weights(listed: &[u8]) -> Option<Self> {
        let mut sum: u32 = 0;
        for &weight in listed {
            if weight > 0 {
                sum += 1 << (weight - 1);
            }
        }
        if sum == 0 {
            return None;
        }
        let log = 32 - sum.leading_zeros();
        let rest = (1u32 << log) - sum;
        if !rest.is_power_of_two() || log > MAX_BITS {
            return None;
        }
        let last = (32 - rest.leading_zeros()) as u8;
        let mut weights: Vec<u8> = listed.to_vec();
        weights.push(last);
        let mut table = HufCTable::empty();
        table.max_symbol = weights.len() - 1;
        table.log = log;
        let mut per_rank = [0u16; 14];
        for (symbol, &weight) in weights.iter().enumerate() {
            if weight > 0 {
                let bits = log + 1 - u32::from(weight);
                table.nb_bits[symbol] = bits as u8;
                per_rank[bits as usize] += 1;
            }
        }
        let mut value_per_rank = [0u16; 14];
        let mut min = 0u16;
        for n in (1..=log as usize).rev() {
            value_per_rank[n] = min;
            min += per_rank[n];
            min >>= 1;
        }
        for symbol in 0..=table.max_symbol {
            let bits = table.nb_bits[symbol] as usize;
            if bits > 0 {
                table.value[symbol] = value_per_rank[bits];
                value_per_rank[bits] += 1;
            }
        }
        Some(table)
    }

    /// Size in bytes of `count` encoded with this table (no header).
    pub fn estimate_size(&self, count: &[u32; 256], max_symbol: usize) -> usize {
        let mut bits = 0usize;
        for s in 0..=max_symbol {
            bits += self.nb_bits[s] as usize * count[s] as usize;
        }
        bits >> 3
    }

    /// Whether every symbol with a count has a code.
    pub fn covers(&self, count: &[u32; 256], max_symbol: usize) -> bool {
        if self.max_symbol < max_symbol {
            return false;
        }
        (0..=max_symbol).all(|s| count[s] == 0 || self.nb_bits[s] != 0)
    }

    /// The description of this table: FSE-compressed weights when that is smaller than
    /// 4 bits each, else raw 4-bit weights.
    pub fn write(&self) -> Option<Vec<u8>> {
        let max_symbol = self.max_symbol;
        if max_symbol == 0 {
            return None;
        }
        let mut weights = Vec::with_capacity(max_symbol);
        for symbol in 0..max_symbol {
            let bits = u32::from(self.nb_bits[symbol]);
            weights.push(if bits == 0 {
                0
            } else {
                (self.log + 1 - bits) as u8
            });
        }
        if let Some(body) = compress_weights(&weights) {
            if body.len() > 1 && body.len() < max_symbol / 2 {
                let mut out = Vec::with_capacity(body.len() + 1);
                out.push(body.len() as u8);
                out.extend(body);
                return Some(out);
            }
        }
        if max_symbol > 128 {
            return None;
        }
        let mut out = Vec::with_capacity(max_symbol / 2 + 2);
        out.push(128 + (max_symbol as u8 - 1));
        weights.push(0);
        for pair in weights.chunks(2).take(max_symbol.div_ceil(2)) {
            out.push((pair[0] << 4) | pair.get(1).copied().unwrap_or(0));
        }
        Some(out)
    }
}

#[derive(Clone, Copy, Default)]
struct Node {
    count: u32,
    parent: u16,
    byte: u8,
    nb_bits: u8,
}

struct Tree {
    nodes: [Node; 514],
}

impl std::ops::Index<i32> for Tree {
    type Output = Node;
    fn index(&self, index: i32) -> &Node {
        &self.nodes[(index + 1) as usize]
    }
}

impl std::ops::IndexMut<i32> for Tree {
    fn index_mut(&mut self, index: i32) -> &mut Node {
        &mut self.nodes[(index + 1) as usize]
    }
}

const RANK_POSITION_TABLE_SIZE: usize = 192;
const RANK_POSITION_MAX_COUNT_LOG: u32 = 32;
const RANK_POSITION_LOG_BUCKETS_BEGIN: u32 =
    (RANK_POSITION_TABLE_SIZE as u32 - 1) - RANK_POSITION_MAX_COUNT_LOG - 1;
const RANK_POSITION_DISTINCT_COUNT_CUTOFF: u32 =
    RANK_POSITION_LOG_BUCKETS_BEGIN + 31 - RANK_POSITION_LOG_BUCKETS_BEGIN.leading_zeros();

fn rank_index(count: u32) -> u32 {
    if count < RANK_POSITION_DISTINCT_COUNT_CUTOFF {
        count
    } else {
        highbit32(count) + RANK_POSITION_LOG_BUCKETS_BEGIN
    }
}

fn insertion_sort(nodes: &mut [Node]) {
    for i in 1..nodes.len() {
        let key = nodes[i];
        let mut j = i;
        while j > 0 && nodes[j - 1].count < key.count {
            nodes[j] = nodes[j - 1];
            j -= 1;
        }
        nodes[j] = key;
    }
}

fn quick_sort(nodes: &mut [Node], mut low: isize, mut high: isize) {
    if high - low < 8 {
        if high > low {
            insertion_sort(&mut nodes[low as usize..=high as usize]);
        }
        return;
    }
    while low < high {
        let pivot = nodes[high as usize].count;
        let mut i = low - 1;
        for j in low..high {
            if nodes[j as usize].count > pivot {
                i += 1;
                nodes.swap(i as usize, j as usize);
            }
        }
        nodes.swap((i + 1) as usize, high as usize);
        let idx = i + 1;
        if idx - low < high - idx {
            quick_sort(nodes, low, idx - 1);
            low = idx + 1;
        } else {
            quick_sort(nodes, idx + 1, high);
            high = idx - 1;
        }
    }
}

fn sort_symbols(tree: &mut Tree, count: &[u32; 256], max_symbol: usize) {
    let mut base = [0u32; RANK_POSITION_TABLE_SIZE];
    let mut curr = [0u32; RANK_POSITION_TABLE_SIZE];
    for &c in &count[..=max_symbol] {
        base[rank_index(c) as usize] += 1;
    }
    for n in (1..RANK_POSITION_TABLE_SIZE).rev() {
        base[n - 1] += base[n];
        curr[n - 1] = base[n - 1];
    }
    for (symbol, &c) in count[..=max_symbol].iter().enumerate() {
        let rank = rank_index(c) as usize + 1;
        let pos = curr[rank] as usize;
        curr[rank] += 1;
        tree.nodes[pos + 1].count = c;
        tree.nodes[pos + 1].byte = symbol as u8;
    }
    for n in RANK_POSITION_DISTINCT_COUNT_CUTOFF as usize..RANK_POSITION_TABLE_SIZE - 1 {
        let size = (curr[n] - base[n]) as isize;
        let start = base[n] as usize;
        if size > 1 {
            quick_sort(&mut tree.nodes[1 + start..], 0, size - 1);
        }
    }
}

fn build_tree(tree: &mut Tree, max_symbol: i32) -> i32 {
    const START: i32 = 256;
    let mut non_null = max_symbol;
    while tree[non_null].count == 0 {
        non_null -= 1;
    }
    let mut low_s = non_null;
    let node_root = START + low_s - 1;
    let mut low_n = START;
    let mut node_nb = START;
    tree[node_nb].count = tree[low_s].count + tree[low_s - 1].count;
    tree[low_s].parent = node_nb as u16;
    tree[low_s - 1].parent = node_nb as u16;
    node_nb += 1;
    low_s -= 2;
    for n in node_nb..=node_root {
        tree[n].count = 1 << 30;
    }
    tree[-1].count = 1 << 31;
    while node_nb <= node_root {
        let n1 = if tree[low_s].count < tree[low_n].count {
            low_s -= 1;
            low_s + 1
        } else {
            low_n += 1;
            low_n - 1
        };
        let n2 = if tree[low_s].count < tree[low_n].count {
            low_s -= 1;
            low_s + 1
        } else {
            low_n += 1;
            low_n - 1
        };
        tree[node_nb].count = tree[n1].count + tree[n2].count;
        tree[n1].parent = node_nb as u16;
        tree[n2].parent = node_nb as u16;
        node_nb += 1;
    }
    tree[node_root].nb_bits = 0;
    for n in (START..node_root).rev() {
        let parent = tree[n].parent as i32;
        tree[n].nb_bits = tree[parent].nb_bits + 1;
    }
    for n in 0..=non_null {
        let parent = tree[n].parent as i32;
        tree[n].nb_bits = tree[parent].nb_bits + 1;
    }
    non_null
}

fn set_max_height(tree: &mut Tree, last_non_null: i32, target: u32) -> u32 {
    let largest = u32::from(tree[last_non_null].nb_bits);
    if largest <= target {
        return largest;
    }
    let mut total_cost: i32 = 0;
    let base_cost = 1i32 << (largest - target);
    let mut n = last_non_null;
    while u32::from(tree[n].nb_bits) > target {
        total_cost += base_cost - (1 << (largest - u32::from(tree[n].nb_bits)));
        tree[n].nb_bits = target as u8;
        n -= 1;
    }
    while u32::from(tree[n].nb_bits) == target {
        n -= 1;
    }
    total_cost >>= largest - target;
    const NO_SYMBOL: u32 = 0xF0F0_F0F0;
    let mut rank_last = [NO_SYMBOL; (MAX_BITS + 2) as usize];
    let mut current = target;
    let mut pos = n;
    while pos >= 0 {
        let bits = u32::from(tree[pos].nb_bits);
        if bits < current {
            current = bits;
            rank_last[(target - current) as usize] = pos as u32;
        }
        pos -= 1;
    }
    while total_cost > 0 {
        let mut decrease = highbit32(total_cost as u32) + 1;
        while decrease > 1 {
            let high_pos = rank_last[decrease as usize];
            let low_pos = rank_last[decrease as usize - 1];
            if high_pos == NO_SYMBOL {
                decrease -= 1;
                continue;
            }
            if low_pos == NO_SYMBOL {
                break;
            }
            let high_total = tree[high_pos as i32].count;
            let low_total = 2 * tree[low_pos as i32].count;
            if high_total <= low_total {
                break;
            }
            decrease -= 1;
        }
        while decrease <= MAX_BITS && rank_last[decrease as usize] == NO_SYMBOL {
            decrease += 1;
        }
        total_cost -= 1 << (decrease - 1);
        let at = rank_last[decrease as usize] as i32;
        tree[at].nb_bits += 1;
        if rank_last[decrease as usize - 1] == NO_SYMBOL {
            rank_last[decrease as usize - 1] = rank_last[decrease as usize];
        }
        if rank_last[decrease as usize] == 0 {
            rank_last[decrease as usize] = NO_SYMBOL;
        } else {
            rank_last[decrease as usize] -= 1;
            if u32::from(tree[rank_last[decrease as usize] as i32].nb_bits) != target - decrease {
                rank_last[decrease as usize] = NO_SYMBOL;
            }
        }
    }
    while total_cost < 0 {
        if rank_last[1] == NO_SYMBOL {
            while u32::from(tree[n].nb_bits) == target {
                n -= 1;
            }
            tree[n + 1].nb_bits -= 1;
            rank_last[1] = (n + 1) as u32;
            total_cost += 1;
            continue;
        }
        tree[rank_last[1] as i32 + 1].nb_bits -= 1;
        rank_last[1] += 1;
        total_cost += 1;
    }
    target
}

/// Builds a length-limited Huffman table for the histogram, with codes at most `max_bits` long.
pub fn build_huf_table(
    count: &[u32; 256],
    max_symbol: usize,
    mut max_bits: u32,
) -> Option<HufCTable> {
    if max_bits == 0 {
        max_bits = 11;
    }
    let mut tree = Tree {
        nodes: [Node::default(); 514],
    };
    sort_symbols(&mut tree, count, max_symbol);
    let non_null = build_tree(&mut tree, max_symbol as i32);
    let bits = set_max_height(&mut tree, non_null, max_bits);
    if bits > MAX_BITS {
        return None;
    }
    let mut table = HufCTable::empty();
    let mut per_rank = [0u16; 14];
    for n in 0..=non_null {
        per_rank[tree[n].nb_bits as usize] += 1;
    }
    let mut value_per_rank = [0u16; 14];
    let mut min = 0u16;
    for n in (1..=bits as usize).rev() {
        value_per_rank[n] = min;
        min += per_rank[n];
        min >>= 1;
    }
    for n in 0..=max_symbol as i32 {
        table.nb_bits[tree[n].byte as usize] = tree[n].nb_bits;
    }
    for symbol in 0..=max_symbol {
        let nb = table.nb_bits[symbol] as usize;
        if nb > 0 {
            table.value[symbol] = value_per_rank[nb];
            value_per_rank[nb] += 1;
        }
    }
    table.max_symbol = max_symbol;
    table.log = bits;
    Some(table)
}

/// The depth libzstd settles on for a table: a cheap guess, or (for the strongest levels) the
/// depth with the smallest table plus data.
pub fn optimal_huf_log(
    max_log: u32,
    src_size: usize,
    max_symbol: usize,
    count: &[u32; 256],
    optimal_depth: bool,
) -> u32 {
    if !optimal_depth {
        return fse_optimal_table_log_internal(max_log, src_size, max_symbol as u32, 1);
    }
    let cardinality = count[..=max_symbol].iter().filter(|&&c| c != 0).count() as u32;
    let min_log = highbit32(cardinality) + 1;
    let mut opt_size = usize::MAX - 1;
    let mut opt_log = max_log;
    for guess in min_log..=max_log {
        let Some(table) = build_huf_table(count, max_symbol, guess) else {
            continue;
        };
        if table.log < guess && guess > min_log {
            break;
        }
        let Some(header) = table.write() else {
            continue;
        };
        let new_size = table.estimate_size(count, max_symbol) + header.len();
        if new_size > opt_size.saturating_add(1) {
            break;
        }
        if new_size < opt_size {
            opt_size = new_size;
            opt_log = guess;
        }
    }
    opt_log
}

// ---------------------------------------------------------------------------------------------
// Huffman stream encoding

/// Encodes `src` as one stream into `out`; returns the byte count, or `None` if it overflows
/// `limit`.
fn encode_1x(table: &HufCTable, src: &[u8], out: &mut [u8], limit: usize) -> Option<usize> {
    let mut writer = SliceWriter::new(out, limit);
    let nb = &table.nb_bits;
    let val = &table.value;
    let n = src.len() & !3;
    for index in (n..src.len()).rev() {
        let s = src[index] as usize;
        writer.add_clean(u64::from(val[s]), u32::from(nb[s]));
    }
    writer.flush();
    let mut at = n;
    while at > 0 {
        let a = src[at - 1] as usize;
        let b = src[at - 2] as usize;
        let c = src[at - 3] as usize;
        let d = src[at - 4] as usize;
        writer.add_clean(u64::from(val[a]), u32::from(nb[a]));
        writer.add_clean(u64::from(val[b]), u32::from(nb[b]));
        writer.add_clean(u64::from(val[c]), u32::from(nb[c]));
        writer.add_clean(u64::from(val[d]), u32::from(nb[d]));
        writer.flush();
        at -= 4;
    }
    if writer.overflowed() {
        return None;
    }
    writer.finish_with_sentinel()
}

/// A single Huffman stream of `src`, or `None` when it does not fit in `limit` bytes.
pub fn compress_1x(table: &HufCTable, src: &[u8], limit: usize) -> Option<Vec<u8>> {
    if src.is_empty() || limit < 8 {
        return None;
    }
    let mut out = vec![0u8; limit + 16];
    let size = encode_1x(table, src, &mut out, limit)?;
    out.truncate(size);
    Some(out)
}

/// Four Huffman streams with a three-entry jump table.
pub fn compress_4x(table: &HufCTable, src: &[u8], limit: usize) -> Option<Vec<u8>> {
    if limit < 6 + 1 + 1 + 1 + 8 || src.len() < 12 {
        return None;
    }
    let segment = src.len().div_ceil(4);
    let mut out = vec![0u8; limit + 16 + 6];
    let mut at = 6usize;
    let mut sizes = [0usize; 4];
    for (index, part) in [
        &src[..segment],
        &src[segment..2 * segment],
        &src[2 * segment..3 * segment],
        &src[3 * segment..],
    ]
    .iter()
    .enumerate()
    {
        if at >= limit {
            return None;
        }
        let room = limit - at;
        let size = encode_1x(table, part, &mut out[at..], room)?;
        if size == 0 || (index < 3 && size > 65535) {
            return None;
        }
        sizes[index] = size;
        at += size;
    }
    for index in 0..3 {
        out[index * 2..index * 2 + 2].copy_from_slice(&(sizes[index] as u16).to_le_bytes());
    }
    out.truncate(at);
    Some(out)
}
