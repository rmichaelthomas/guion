//! Splitting a meta-block's literals, commands and distances into block types (qualities 10+).

use super::bit_cost::population_cost;
use super::cluster::*;
use super::metablock::MAX_NUMBER_OF_BLOCK_TYPES;
use super::util::*;

const MAX_LITERAL_HISTOGRAMS: usize = 100;
const MAX_COMMAND_HISTOGRAMS: usize = 50;
const LITERAL_BLOCK_SWITCH_COST: f64 = 28.1;
const COMMAND_BLOCK_SWITCH_COST: f64 = 13.5;
const DISTANCE_BLOCK_SWITCH_COST: f64 = 14.6;
const LITERAL_STRIDE_LENGTH: usize = 70;
const COMMAND_STRIDE_LENGTH: usize = 40;
const DISTANCE_STRIDE_LENGTH: usize = 40;
const SYMBOLS_PER_LITERAL_HISTOGRAM: usize = 544;
const SYMBOLS_PER_COMMAND_HISTOGRAM: usize = 530;
const SYMBOLS_PER_DISTANCE_HISTOGRAM: usize = 544;
const MIN_LENGTH_FOR_BLOCK_SPLITTING: usize = 128;
const ITER_MUL_FOR_REFINING: usize = 2;
const MIN_ITERS_FOR_REFINING: usize = 100;
const HISTOGRAMS_PER_BATCH: usize = 64;
const CLUSTERS_PER_BATCH: usize = 16;

fn my_rand(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(16807);
    *seed
}

fn bit_cost(count: usize) -> f64 {
    if count == 0 {
        -2.0
    } else {
        fast_log2(count)
    }
}

fn add_vector<const N: usize>(h: &mut Histogram<N>, data: &[u16]) {
    h.total_count += data.len();
    for &d in data {
        h.data[d as usize] += 1;
    }
}

fn initial_entropy_codes<const N: usize>(
    data: &[u16],
    length: usize,
    stride: usize,
    num_histograms: usize,
    histograms: &mut [Histogram<N>],
) {
    let mut seed = 7u32;
    let block_length = length / num_histograms;
    clear_histograms(&mut histograms[..num_histograms]);
    for i in 0..num_histograms {
        let mut pos = length * i / num_histograms;
        if i != 0 {
            pos += (my_rand(&mut seed) as usize) % block_length;
        }
        if pos + stride >= length {
            pos = length - stride - 1;
        }
        add_vector(&mut histograms[i], &data[pos..pos + stride]);
    }
}

fn random_sample<const N: usize>(
    seed: &mut u32,
    data: &[u16],
    length: usize,
    mut stride: usize,
    sample: &mut Histogram<N>,
) {
    let mut pos = 0usize;
    if stride >= length {
        stride = length;
    } else {
        pos = (my_rand(seed) as usize) % (length - stride + 1);
    }
    add_vector(sample, &data[pos..pos + stride]);
}

fn refine_entropy_codes<const N: usize>(
    data: &[u16],
    length: usize,
    stride: usize,
    num_histograms: usize,
    histograms: &mut [Histogram<N>],
    tmp: &mut Histogram<N>,
) {
    let mut iters = ITER_MUL_FOR_REFINING * length / stride + MIN_ITERS_FOR_REFINING;
    let mut seed = 7u32;
    iters = iters.div_ceil(num_histograms) * num_histograms;
    for iter in 0..iters {
        tmp.clear();
        random_sample(&mut seed, data, length, stride, tmp);
        histograms[iter % num_histograms].add_histogram(tmp);
    }
}

#[allow(clippy::too_many_arguments)]
fn find_blocks<const N: usize>(
    data: &[u16],
    length: usize,
    block_switch_bitcost: f64,
    num_histograms: usize,
    histograms: &[Histogram<N>],
    insert_cost: &mut [f64],
    cost: &mut [f64],
    switch_signal: &mut [u8],
    block_id: &mut [u8],
) -> usize {
    let alphabet_size = N;
    let bitmap_len = (num_histograms + 7) >> 3;
    let mut num_blocks = 1usize;
    if num_histograms <= 1 {
        for b in &mut block_id[..length] {
            *b = 0;
        }
        return 1;
    }
    for c in &mut insert_cost[..alphabet_size * num_histograms] {
        *c = 0.0;
    }
    for i in 0..num_histograms {
        insert_cost[i] = fast_log2(histograms[i].total_count as u32 as usize);
    }
    let mut i = alphabet_size;
    while i != 0 {
        i -= 1;
        for j in 0..num_histograms {
            insert_cost[i * num_histograms + j] =
                insert_cost[j] - bit_cost(histograms[j].data[i] as usize);
        }
    }
    for c in &mut cost[..num_histograms] {
        *c = 0.0;
    }
    for s in &mut switch_signal[..length * bitmap_len] {
        *s = 0;
    }
    for byte_ix in 0..length {
        let ix = byte_ix * bitmap_len;
        let symbol = data[byte_ix] as usize;
        let insert_cost_ix = symbol * num_histograms;
        let mut min_cost = 1e99f64;
        let mut block_switch_cost = block_switch_bitcost;
        const PROLOGUE_LENGTH: usize = 2000;
        const MULTIPLIER: f64 = 0.07 / 2000.0;
        for k in 0..num_histograms {
            cost[k] += insert_cost[insert_cost_ix + k];
            if cost[k] < min_cost {
                min_cost = cost[k];
                block_id[byte_ix] = k as u8;
            }
        }
        if byte_ix < PROLOGUE_LENGTH {
            block_switch_cost *= 0.77 + MULTIPLIER * byte_ix as f64;
        }
        for k in 0..num_histograms {
            cost[k] -= min_cost;
            if cost[k] >= block_switch_cost {
                let mask = 1u8 << (k & 7);
                cost[k] = block_switch_cost;
                switch_signal[ix + (k >> 3)] |= mask;
            }
        }
    }
    let mut byte_ix = length - 1;
    let mut ix = byte_ix * bitmap_len;
    let mut cur_id = block_id[byte_ix];
    while byte_ix > 0 {
        let mask = 1u8 << (cur_id & 7);
        byte_ix -= 1;
        ix -= bitmap_len;
        if switch_signal[ix + (cur_id >> 3) as usize] & mask != 0 && cur_id != block_id[byte_ix] {
            cur_id = block_id[byte_ix];
            num_blocks += 1;
        }
        block_id[byte_ix] = cur_id;
    }
    num_blocks
}

fn remap_block_ids(
    block_ids: &mut [u8],
    length: usize,
    new_id: &mut [u16],
    num_histograms: usize,
) -> usize {
    const INVALID_ID: u16 = 256;
    let mut next_id = 0u16;
    for slot in &mut new_id[..num_histograms] {
        *slot = INVALID_ID;
    }
    for i in 0..length {
        if new_id[block_ids[i] as usize] == INVALID_ID {
            new_id[block_ids[i] as usize] = next_id;
            next_id += 1;
        }
    }
    for i in 0..length {
        block_ids[i] = new_id[block_ids[i] as usize] as u8;
    }
    next_id as usize
}

fn build_block_histograms<const N: usize>(
    data: &[u16],
    length: usize,
    block_ids: &[u8],
    num_histograms: usize,
    histograms: &mut [Histogram<N>],
) {
    clear_histograms(&mut histograms[..num_histograms]);
    for i in 0..length {
        histograms[block_ids[i] as usize].add(data[i] as usize);
    }
}

fn cluster_blocks<const N: usize>(
    data: &[u16],
    length: usize,
    num_blocks: usize,
    block_ids: &[u8],
    split: &mut BlockSplit,
) {
    let mut histogram_symbols = vec![0u32; num_blocks];
    let mut u32s = vec![0u32; num_blocks + 4 * HISTOGRAMS_PER_BATCH];
    let expected_num_clusters =
        CLUSTERS_PER_BATCH * (num_blocks + HISTOGRAMS_PER_BATCH - 1) / HISTOGRAMS_PER_BATCH;
    let mut all_histograms: Vec<Histogram<N>> = Vec::with_capacity(expected_num_clusters);
    let mut cluster_size: Vec<u32> = Vec::with_capacity(expected_num_clusters);
    let mut num_clusters = 0usize;
    let mut histograms: Vec<Histogram<N>> =
        vec![Histogram::new(); num_blocks.min(HISTOGRAMS_PER_BATCH)];
    let mut max_num_pairs = HISTOGRAMS_PER_BATCH * HISTOGRAMS_PER_BATCH / 2;
    let pairs_capacity = max_num_pairs + 1;
    let mut pairs = vec![HistogramPair::default(); pairs_capacity];
    let mut pos = 0usize;
    let mut tmp: [Histogram<N>; 2] = [Histogram::new(), Histogram::new()];
    let (sizes, rest) = u32s.split_at_mut(HISTOGRAMS_PER_BATCH);
    let (new_clusters, rest) = rest.split_at_mut(HISTOGRAMS_PER_BATCH);
    let (symbols, rest) = rest.split_at_mut(HISTOGRAMS_PER_BATCH);
    let (remap, block_lengths) = rest.split_at_mut(HISTOGRAMS_PER_BATCH);
    {
        let mut block_idx = 0usize;
        for i in 0..length {
            block_lengths[block_idx] += 1;
            if i + 1 == length || block_ids[i] != block_ids[i + 1] {
                block_idx += 1;
            }
        }
    }
    let mut i = 0;
    while i < num_blocks {
        let num_to_combine = (num_blocks - i).min(HISTOGRAMS_PER_BATCH);
        for j in 0..num_to_combine {
            let block_length = block_lengths[i + j] as usize;
            histograms[j].clear();
            for k in 0..block_length {
                histograms[j].add(data[pos + k] as usize);
            }
            pos += block_length;
            histograms[j].bit_cost = population_cost(&histograms[j]);
            new_clusters[j] = j as u32;
            symbols[j] = j as u32;
            sizes[j] = 1;
        }
        let num_new_clusters = histogram_combine(
            &mut histograms,
            &mut tmp[0],
            sizes,
            symbols,
            new_clusters,
            &mut pairs,
            num_to_combine,
            num_to_combine,
            HISTOGRAMS_PER_BATCH,
            max_num_pairs,
        );
        for j in 0..num_new_clusters {
            all_histograms.push(histograms[new_clusters[j] as usize].clone());
            cluster_size.push(sizes[new_clusters[j] as usize]);
            remap[new_clusters[j] as usize] = j as u32;
        }
        for j in 0..num_to_combine {
            histogram_symbols[i + j] = num_clusters as u32 + remap[symbols[j] as usize];
        }
        num_clusters += num_new_clusters;
        i += HISTOGRAMS_PER_BATCH;
    }
    max_num_pairs = (64 * num_clusters).min((num_clusters / 2) * num_clusters);
    if pairs.len() < max_num_pairs + 1 {
        pairs = vec![HistogramPair::default(); max_num_pairs + 1];
    }
    let mut clusters: Vec<u32> = (0..num_clusters as u32).collect();
    let num_final_clusters = histogram_combine(
        &mut all_histograms,
        &mut tmp[0],
        &mut cluster_size,
        &mut histogram_symbols,
        &mut clusters,
        &mut pairs,
        num_clusters,
        num_blocks,
        MAX_NUMBER_OF_BLOCK_TYPES,
        max_num_pairs,
    );
    const INVALID_INDEX: u32 = u32::MAX;
    let mut new_index = vec![INVALID_INDEX; num_clusters];
    pos = 0;
    let mut next_index = 0u32;
    for i in 0..num_blocks {
        tmp[0].clear();
        for j in 0..block_lengths[i] as usize {
            tmp[0].add(data[pos + j] as usize);
        }
        pos += block_lengths[i] as usize;
        let mut best_out = if i == 0 {
            histogram_symbols[0]
        } else {
            histogram_symbols[i - 1]
        };
        let (t0, t1) = tmp.split_at_mut(1);
        let mut best_bits =
            histogram_bit_cost_distance(&t0[0], &all_histograms[best_out as usize], &mut t1[0]);
        for j in 0..num_final_clusters {
            let cur_bits = histogram_bit_cost_distance(
                &t0[0],
                &all_histograms[clusters[j] as usize],
                &mut t1[0],
            );
            if cur_bits < best_bits {
                best_bits = cur_bits;
                best_out = clusters[j];
            }
        }
        histogram_symbols[i] = best_out;
        if new_index[best_out as usize] == INVALID_INDEX {
            new_index[best_out as usize] = next_index;
            next_index += 1;
        }
    }
    split.types.resize(num_blocks.max(split.types.len()), 0);
    split.lengths.resize(num_blocks.max(split.lengths.len()), 0);
    let mut cur_length = 0u32;
    let mut block_idx = 0usize;
    let mut max_type = 0u8;
    for i in 0..num_blocks {
        cur_length += block_lengths[i];
        if i + 1 == num_blocks || histogram_symbols[i] != histogram_symbols[i + 1] {
            let id = new_index[histogram_symbols[i] as usize] as u8;
            split.types[block_idx] = id;
            split.lengths[block_idx] = cur_length;
            max_type = max_type.max(id);
            cur_length = 0;
            block_idx += 1;
        }
    }
    split.num_blocks = block_idx;
    split.num_types = max_type as usize + 1;
}

#[allow(clippy::too_many_arguments)]
fn split_byte_vector<const N: usize>(
    data: &[u16],
    length: usize,
    symbols_per_histogram: usize,
    max_histograms: usize,
    sampling_stride_length: usize,
    block_switch_cost: f64,
    quality: i32,
    split: &mut BlockSplit,
) {
    let data_size = N;
    let mut num_histograms = length / symbols_per_histogram + 1;
    if num_histograms > max_histograms {
        num_histograms = max_histograms;
    }
    if length == 0 {
        split.num_types = 1;
        return;
    }
    if length < MIN_LENGTH_FOR_BLOCK_SPLITTING {
        split.types.resize(split.num_blocks + 1, 0);
        split.lengths.resize(split.num_blocks + 1, 0);
        split.num_types = 1;
        split.types[split.num_blocks] = 0;
        split.lengths[split.num_blocks] = length as u32;
        split.num_blocks += 1;
        return;
    }
    let mut histograms: Vec<Histogram<N>> = vec![Histogram::new(); num_histograms + 1];
    let (hs, tmp) = histograms.split_at_mut(num_histograms);
    initial_entropy_codes(data, length, sampling_stride_length, num_histograms, hs);
    refine_entropy_codes(
        data,
        length,
        sampling_stride_length,
        num_histograms,
        hs,
        &mut tmp[0],
    );
    let mut block_ids = vec![0u8; length];
    let mut num_blocks = 0usize;
    let bitmaplen = (num_histograms + 7) >> 3;
    let mut insert_cost = vec![0f64; data_size * num_histograms];
    let mut cost = vec![0f64; num_histograms];
    let mut switch_signal = vec![0u8; length * bitmaplen];
    let mut new_id = vec![0u16; num_histograms];
    let iters = if quality < 11 { 3 } else { 10 };
    for _ in 0..iters {
        num_blocks = find_blocks(
            data,
            length,
            block_switch_cost,
            num_histograms,
            hs,
            &mut insert_cost,
            &mut cost,
            &mut switch_signal,
            &mut block_ids,
        );
        num_histograms = remap_block_ids(&mut block_ids, length, &mut new_id, num_histograms);
        build_block_histograms(data, length, &block_ids, num_histograms, hs);
    }
    drop(histograms);
    cluster_blocks::<N>(data, length, num_blocks, &block_ids, split);
}

/// Splits the literals, commands and distances of a meta-block into block types.
pub fn split_block(
    cmds: &[Command],
    data: &[u8],
    pos: usize,
    mask: usize,
    quality: i32,
    literal_split: &mut BlockSplit,
    insert_and_copy_split: &mut BlockSplit,
    dist_split: &mut BlockSplit,
) {
    {
        let literals_count: usize = cmds.iter().map(|c| c.insert_len as usize).sum();
        let mut literals: Vec<u16> = Vec::with_capacity(literals_count);
        let mut from_pos = pos & mask;
        for c in cmds {
            let mut insert_len = c.insert_len as usize;
            if from_pos + insert_len > mask {
                let head_size = mask + 1 - from_pos;
                literals.extend(
                    data[from_pos..from_pos + head_size]
                        .iter()
                        .map(|&b| u16::from(b)),
                );
                from_pos = 0;
                insert_len -= head_size;
            }
            if insert_len > 0 {
                literals.extend(
                    data[from_pos..from_pos + insert_len]
                        .iter()
                        .map(|&b| u16::from(b)),
                );
            }
            from_pos = (from_pos + insert_len + c.copy_length() as usize) & mask;
        }
        split_byte_vector::<256>(
            &literals,
            literals_count,
            SYMBOLS_PER_LITERAL_HISTOGRAM,
            MAX_LITERAL_HISTOGRAMS,
            LITERAL_STRIDE_LENGTH,
            LITERAL_BLOCK_SWITCH_COST,
            quality,
            literal_split,
        );
    }
    {
        let codes: Vec<u16> = cmds.iter().map(|c| c.cmd_prefix).collect();
        split_byte_vector::<704>(
            &codes,
            cmds.len(),
            SYMBOLS_PER_COMMAND_HISTOGRAM,
            MAX_COMMAND_HISTOGRAMS,
            COMMAND_STRIDE_LENGTH,
            COMMAND_BLOCK_SWITCH_COST,
            quality,
            insert_and_copy_split,
        );
    }
    {
        let prefixes: Vec<u16> = cmds
            .iter()
            .filter(|c| c.copy_length() != 0 && c.cmd_prefix >= 128)
            .map(|c| c.dist_prefix & 0x3FF)
            .collect();
        split_byte_vector::<NUM_HISTOGRAM_DISTANCE_SYMBOLS>(
            &prefixes,
            prefixes.len(),
            SYMBOLS_PER_DISTANCE_HISTOGRAM,
            MAX_COMMAND_HISTOGRAMS,
            DISTANCE_STRIDE_LENGTH,
            DISTANCE_BLOCK_SWITCH_COST,
            quality,
            dist_split,
        );
    }
}
