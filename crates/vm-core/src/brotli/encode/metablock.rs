//! Building a meta-block's block splits, histograms and context maps from its commands.

use super::super::prefix::{
    literal_context, DISTANCE_CONTEXT_BITS, LITERAL_CONTEXT_BITS, NUM_COMMAND_SYMBOLS,
};
use super::bit_cost::bits_entropy;
use super::entropy::optimize_huffman_counts_for_rle;
use super::util::*;

pub const MAX_NUMBER_OF_BLOCK_TYPES: usize = 256;
pub const MAX_STATIC_CONTEXTS: usize = 13;

/// The greedy splitter of one block category (command or distance, or literals with no contexts).
pub struct BlockSplitter<const N: usize> {
    alphabet_size: usize,
    min_block_size: usize,
    split_threshold: f64,
    num_blocks: usize,
    combined_histo: [Histogram<N>; 2],
    target_block_size: usize,
    block_size: usize,
    curr_histogram_ix: usize,
    last_histogram_ix: [usize; 2],
    last_entropy: [f64; 2],
    merge_last_count: usize,
}

impl<const N: usize> BlockSplitter<N> {
    pub fn new(
        alphabet_size: usize,
        min_block_size: usize,
        split_threshold: f64,
        num_symbols: usize,
        split: &mut BlockSplit,
        histograms: &mut Vec<Histogram<N>>,
    ) -> Self {
        let max_num_blocks = num_symbols / min_block_size + 1;
        let max_num_types = max_num_blocks.min(MAX_NUMBER_OF_BLOCK_TYPES + 1);
        split.types.resize(max_num_blocks, 0);
        split.lengths.resize(max_num_blocks, 0);
        split.num_blocks = max_num_blocks;
        *histograms = vec![Histogram::new(); max_num_types];
        histograms[0].clear();
        BlockSplitter {
            alphabet_size,
            min_block_size,
            split_threshold,
            num_blocks: 0,
            combined_histo: [Histogram::new(), Histogram::new()],
            target_block_size: min_block_size,
            block_size: 0,
            curr_histogram_ix: 0,
            last_histogram_ix: [0, 0],
            last_entropy: [0.0; 2],
            merge_last_count: 0,
        }
    }

    pub fn finish_block(
        &mut self,
        split: &mut BlockSplit,
        histograms: &mut Vec<Histogram<N>>,
        is_final: bool,
    ) {
        self.block_size = self.block_size.max(self.min_block_size);
        if self.num_blocks == 0 {
            split.lengths[0] = self.block_size as u32;
            split.types[0] = 0;
            self.last_entropy[0] = bits_entropy(&histograms[0].data[..self.alphabet_size]);
            self.last_entropy[1] = self.last_entropy[0];
            self.num_blocks += 1;
            split.num_types += 1;
            self.curr_histogram_ix += 1;
            if self.curr_histogram_ix < histograms.len() {
                histograms[self.curr_histogram_ix].clear();
            }
            self.block_size = 0;
        } else if self.block_size > 0 {
            let entropy =
                bits_entropy(&histograms[self.curr_histogram_ix].data[..self.alphabet_size]);
            let mut combined_entropy = [0f64; 2];
            let mut diff = [0f64; 2];
            for j in 0..2 {
                let last = self.last_histogram_ix[j];
                self.combined_histo[j] = histograms[self.curr_histogram_ix].clone();
                let other = histograms[last].clone();
                self.combined_histo[j].add_histogram(&other);
                combined_entropy[j] =
                    bits_entropy(&self.combined_histo[j].data[..self.alphabet_size]);
                diff[j] = combined_entropy[j] - entropy - self.last_entropy[j];
            }
            if split.num_types < MAX_NUMBER_OF_BLOCK_TYPES
                && diff[0] > self.split_threshold
                && diff[1] > self.split_threshold
            {
                split.lengths[self.num_blocks] = self.block_size as u32;
                split.types[self.num_blocks] = split.num_types as u8;
                self.last_histogram_ix[1] = self.last_histogram_ix[0];
                self.last_histogram_ix[0] = split.num_types as u8 as usize;
                self.last_entropy[1] = self.last_entropy[0];
                self.last_entropy[0] = entropy;
                self.num_blocks += 1;
                split.num_types += 1;
                self.curr_histogram_ix += 1;
                if self.curr_histogram_ix < histograms.len() {
                    histograms[self.curr_histogram_ix].clear();
                }
                self.block_size = 0;
                self.merge_last_count = 0;
                self.target_block_size = self.min_block_size;
            } else if diff[1] < diff[0] - 20.0 {
                split.lengths[self.num_blocks] = self.block_size as u32;
                split.types[self.num_blocks] = split.types[self.num_blocks - 2];
                self.last_histogram_ix.swap(0, 1);
                histograms[self.last_histogram_ix[0]] = self.combined_histo[1].clone();
                self.last_entropy[1] = self.last_entropy[0];
                self.last_entropy[0] = combined_entropy[1];
                self.num_blocks += 1;
                self.block_size = 0;
                histograms[self.curr_histogram_ix].clear();
                self.merge_last_count = 0;
                self.target_block_size = self.min_block_size;
            } else {
                split.lengths[self.num_blocks - 1] += self.block_size as u32;
                histograms[self.last_histogram_ix[0]] = self.combined_histo[0].clone();
                self.last_entropy[0] = combined_entropy[0];
                if split.num_types == 1 {
                    self.last_entropy[1] = self.last_entropy[0];
                }
                self.block_size = 0;
                histograms[self.curr_histogram_ix].clear();
                self.merge_last_count += 1;
                if self.merge_last_count > 1 {
                    self.target_block_size += self.min_block_size;
                }
            }
        }
        if is_final {
            histograms.truncate(split.num_types);
            split.num_blocks = self.num_blocks;
        }
    }

    #[inline]
    pub fn add_symbol(
        &mut self,
        split: &mut BlockSplit,
        histograms: &mut Vec<Histogram<N>>,
        symbol: usize,
    ) {
        histograms[self.curr_histogram_ix].add(symbol);
        self.block_size += 1;
        if self.block_size == self.target_block_size {
            self.finish_block(split, histograms, false);
        }
    }
}

/// The splitter of literals with a fixed number of static contexts.
pub struct ContextBlockSplitter {
    alphabet_size: usize,
    num_contexts: usize,
    max_block_types: usize,
    min_block_size: usize,
    split_threshold: f64,
    num_blocks: usize,
    target_block_size: usize,
    block_size: usize,
    curr_histogram_ix: usize,
    last_histogram_ix: [usize; 2],
    last_entropy: [f64; 2 * MAX_STATIC_CONTEXTS],
    merge_last_count: usize,
}

impl ContextBlockSplitter {
    pub fn new(
        alphabet_size: usize,
        num_contexts: usize,
        min_block_size: usize,
        split_threshold: f64,
        num_symbols: usize,
        split: &mut BlockSplit,
        histograms: &mut Vec<HistogramLiteral>,
    ) -> Self {
        let max_num_blocks = num_symbols / min_block_size + 1;
        let max_block_types = MAX_NUMBER_OF_BLOCK_TYPES / num_contexts;
        let max_num_types = max_num_blocks.min(max_block_types + 1);
        split.types.resize(max_num_blocks, 0);
        split.lengths.resize(max_num_blocks, 0);
        split.num_blocks = max_num_blocks;
        *histograms = vec![HistogramLiteral::new(); max_num_types * num_contexts];
        clear_histograms(&mut histograms[..num_contexts]);
        ContextBlockSplitter {
            alphabet_size,
            num_contexts,
            max_block_types,
            min_block_size,
            split_threshold,
            num_blocks: 0,
            target_block_size: min_block_size,
            block_size: 0,
            curr_histogram_ix: 0,
            last_histogram_ix: [0, 0],
            last_entropy: [0.0; 2 * MAX_STATIC_CONTEXTS],
            merge_last_count: 0,
        }
    }

    pub fn finish_block(
        &mut self,
        split: &mut BlockSplit,
        histograms: &mut Vec<HistogramLiteral>,
        is_final: bool,
    ) {
        let num_contexts = self.num_contexts;
        if self.block_size < self.min_block_size {
            self.block_size = self.min_block_size;
        }
        if self.num_blocks == 0 {
            split.lengths[0] = self.block_size as u32;
            split.types[0] = 0;
            for i in 0..num_contexts {
                self.last_entropy[i] = bits_entropy(&histograms[i].data[..self.alphabet_size]);
                self.last_entropy[num_contexts + i] = self.last_entropy[i];
            }
            self.num_blocks += 1;
            split.num_types += 1;
            self.curr_histogram_ix += num_contexts;
            if self.curr_histogram_ix < histograms.len() {
                let at = self.curr_histogram_ix;
                clear_histograms(&mut histograms[at..at + num_contexts]);
            }
            self.block_size = 0;
        } else if self.block_size > 0 {
            let mut entropy = [0f64; MAX_STATIC_CONTEXTS];
            let mut combined_histo: Vec<HistogramLiteral> =
                vec![HistogramLiteral::new(); 2 * num_contexts];
            let mut combined_entropy = [0f64; 2 * MAX_STATIC_CONTEXTS];
            let mut diff = [0f64; 2];
            for i in 0..num_contexts {
                let curr = self.curr_histogram_ix + i;
                entropy[i] = bits_entropy(&histograms[curr].data[..self.alphabet_size]);
                for j in 0..2 {
                    let jx = j * num_contexts + i;
                    let last = self.last_histogram_ix[j] + i;
                    combined_histo[jx] = histograms[curr].clone();
                    let other = histograms[last].clone();
                    combined_histo[jx].add_histogram(&other);
                    combined_entropy[jx] =
                        bits_entropy(&combined_histo[jx].data[..self.alphabet_size]);
                    diff[j] += combined_entropy[jx] - entropy[i] - self.last_entropy[jx];
                }
            }
            if split.num_types < self.max_block_types
                && diff[0] > self.split_threshold
                && diff[1] > self.split_threshold
            {
                split.lengths[self.num_blocks] = self.block_size as u32;
                split.types[self.num_blocks] = split.num_types as u8;
                self.last_histogram_ix[1] = self.last_histogram_ix[0];
                self.last_histogram_ix[0] = split.num_types * num_contexts;
                for i in 0..num_contexts {
                    self.last_entropy[num_contexts + i] = self.last_entropy[i];
                    self.last_entropy[i] = entropy[i];
                }
                self.num_blocks += 1;
                split.num_types += 1;
                self.curr_histogram_ix += num_contexts;
                if self.curr_histogram_ix < histograms.len() {
                    let at = self.curr_histogram_ix;
                    clear_histograms(&mut histograms[at..at + num_contexts]);
                }
                self.block_size = 0;
                self.merge_last_count = 0;
                self.target_block_size = self.min_block_size;
            } else if diff[1] < diff[0] - 20.0 {
                split.lengths[self.num_blocks] = self.block_size as u32;
                split.types[self.num_blocks] = split.types[self.num_blocks - 2];
                self.last_histogram_ix.swap(0, 1);
                for i in 0..num_contexts {
                    histograms[self.last_histogram_ix[0] + i] =
                        combined_histo[num_contexts + i].clone();
                    self.last_entropy[num_contexts + i] = self.last_entropy[i];
                    self.last_entropy[i] = combined_entropy[num_contexts + i];
                    histograms[self.curr_histogram_ix + i].clear();
                }
                self.num_blocks += 1;
                self.block_size = 0;
                self.merge_last_count = 0;
                self.target_block_size = self.min_block_size;
            } else {
                split.lengths[self.num_blocks - 1] += self.block_size as u32;
                for i in 0..num_contexts {
                    histograms[self.last_histogram_ix[0] + i] = combined_histo[i].clone();
                    self.last_entropy[i] = combined_entropy[i];
                    if split.num_types == 1 {
                        self.last_entropy[num_contexts + i] = self.last_entropy[i];
                    }
                    histograms[self.curr_histogram_ix + i].clear();
                }
                self.block_size = 0;
                self.merge_last_count += 1;
                if self.merge_last_count > 1 {
                    self.target_block_size += self.min_block_size;
                }
            }
        }
        if is_final {
            histograms.truncate(split.num_types * num_contexts);
            split.num_blocks = self.num_blocks;
        }
    }

    #[inline]
    pub fn add_symbol(
        &mut self,
        split: &mut BlockSplit,
        histograms: &mut Vec<HistogramLiteral>,
        symbol: usize,
        context: usize,
    ) {
        histograms[self.curr_histogram_ix + context].add(symbol);
        self.block_size += 1;
        if self.block_size == self.target_block_size {
            self.finish_block(split, histograms, false);
        }
    }
}

fn map_static_contexts(num_contexts: usize, static_context_map: &[u32], mb: &mut MetaBlockSplit) {
    mb.literal_context_map_size = mb.literal_split.num_types << LITERAL_CONTEXT_BITS;
    mb.literal_context_map = vec![0; mb.literal_context_map_size];
    for i in 0..mb.literal_split.num_types {
        let offset = (i * num_contexts) as u32;
        for j in 0..(1usize << LITERAL_CONTEXT_BITS) {
            mb.literal_context_map[(i << LITERAL_CONTEXT_BITS) + j] =
                offset + static_context_map[j];
        }
    }
}

/// Builds the meta-block of the commands with the greedy splitters (qualities 5 to 9).
pub fn build_meta_block_greedy(
    ringbuffer: &[u8],
    mut pos: usize,
    mask: usize,
    mut prev_byte: u8,
    mut prev_byte2: u8,
    literal_context_mode: u8,
    num_contexts: usize,
    static_context_map: &[u32],
    commands: &[Command],
    mb: &mut MetaBlockSplit,
) {
    let num_literals: usize = commands.iter().map(|c| c.insert_len as usize).sum();
    let n_commands = commands.len();
    enum Lit {
        Plain(BlockSplitter<256>),
        Ctx(ContextBlockSplitter),
    }
    let mut lit = if num_contexts == 1 {
        Lit::Plain(BlockSplitter::new(
            256,
            512,
            400.0,
            num_literals,
            &mut mb.literal_split,
            &mut mb.literal_histograms,
        ))
    } else {
        Lit::Ctx(ContextBlockSplitter::new(
            256,
            num_contexts,
            512,
            400.0,
            num_literals,
            &mut mb.literal_split,
            &mut mb.literal_histograms,
        ))
    };
    let mut cmd_blocks = BlockSplitter::<704>::new(
        NUM_COMMAND_SYMBOLS,
        1024,
        500.0,
        n_commands,
        &mut mb.command_split,
        &mut mb.command_histograms,
    );
    let mut dist_blocks = BlockSplitter::<544>::new(
        64,
        512,
        100.0,
        n_commands,
        &mut mb.distance_split,
        &mut mb.distance_histograms,
    );
    for cmd in commands {
        cmd_blocks.add_symbol(
            &mut mb.command_split,
            &mut mb.command_histograms,
            cmd.cmd_prefix as usize,
        );
        for _ in 0..cmd.insert_len {
            let literal = ringbuffer[pos & mask];
            match &mut lit {
                Lit::Plain(s) => s.add_symbol(
                    &mut mb.literal_split,
                    &mut mb.literal_histograms,
                    literal as usize,
                ),
                Lit::Ctx(s) => {
                    let context =
                        literal_context(literal_context_mode, prev_byte, prev_byte2) as usize;
                    s.add_symbol(
                        &mut mb.literal_split,
                        &mut mb.literal_histograms,
                        literal as usize,
                        static_context_map[context] as usize,
                    );
                }
            }
            prev_byte2 = prev_byte;
            prev_byte = literal;
            pos += 1;
        }
        pos += cmd.copy_length() as usize;
        if cmd.copy_length() != 0 {
            prev_byte2 = ringbuffer[(pos - 2) & mask];
            prev_byte = ringbuffer[(pos - 1) & mask];
            if cmd.cmd_prefix >= 128 {
                dist_blocks.add_symbol(
                    &mut mb.distance_split,
                    &mut mb.distance_histograms,
                    (cmd.dist_prefix & 0x3FF) as usize,
                );
            }
        }
    }
    match &mut lit {
        Lit::Plain(s) => s.finish_block(&mut mb.literal_split, &mut mb.literal_histograms, true),
        Lit::Ctx(s) => s.finish_block(&mut mb.literal_split, &mut mb.literal_histograms, true),
    }
    cmd_blocks.finish_block(&mut mb.command_split, &mut mb.command_histograms, true);
    dist_blocks.finish_block(&mut mb.distance_split, &mut mb.distance_histograms, true);
    if num_contexts > 1 {
        map_static_contexts(num_contexts, static_context_map, mb);
    }
}

pub fn optimize_histograms(num_distance_codes: usize, mb: &mut MetaBlockSplit) {
    let mut good_for_rle = [0u8; NUM_COMMAND_SYMBOLS];
    for h in &mut mb.literal_histograms {
        optimize_huffman_counts_for_rle(256, &mut h.data, &mut good_for_rle);
    }
    for h in &mut mb.command_histograms {
        optimize_huffman_counts_for_rle(NUM_COMMAND_SYMBOLS, &mut h.data, &mut good_for_rle);
    }
    for h in &mut mb.distance_histograms {
        optimize_huffman_counts_for_rle(num_distance_codes, &mut h.data, &mut good_for_rle);
    }
}

struct BlockSplitIterator<'a> {
    split: &'a BlockSplit,
    idx: usize,
    ty: usize,
    length: usize,
}

impl<'a> BlockSplitIterator<'a> {
    fn new(split: &'a BlockSplit) -> Self {
        BlockSplitIterator {
            split,
            idx: 0,
            ty: 0,
            length: split.lengths.first().copied().unwrap_or(0) as usize,
        }
    }
    fn next(&mut self) {
        if self.length == 0 {
            self.idx += 1;
            self.ty = self.split.types[self.idx] as usize;
            self.length = self.split.lengths[self.idx] as usize;
        }
        self.length -= 1;
    }
}

/// Counts the symbols of the commands into the histograms of their block types and contexts.
pub fn build_histograms_with_context(
    cmds: &[Command],
    literal_split: &BlockSplit,
    insert_and_copy_split: &BlockSplit,
    dist_split: &BlockSplit,
    ringbuffer: &[u8],
    start_pos: usize,
    mask: usize,
    mut prev_byte: u8,
    mut prev_byte2: u8,
    context_modes: Option<&[u8]>,
    literal_histograms: &mut [HistogramLiteral],
    insert_and_copy_histograms: &mut [HistogramCommand],
    copy_dist_histograms: &mut [HistogramDistance],
) {
    let mut pos = start_pos;
    let mut literal_it = BlockSplitIterator::new(literal_split);
    let mut insert_and_copy_it = BlockSplitIterator::new(insert_and_copy_split);
    let mut dist_it = BlockSplitIterator::new(dist_split);
    for cmd in cmds {
        insert_and_copy_it.next();
        insert_and_copy_histograms[insert_and_copy_it.ty].add(cmd.cmd_prefix as usize);
        for _ in 0..cmd.insert_len {
            literal_it.next();
            let mut context = literal_it.ty;
            if let Some(modes) = context_modes {
                context = (context << LITERAL_CONTEXT_BITS)
                    + literal_context(modes[context], prev_byte, prev_byte2) as usize;
            }
            literal_histograms[context].add(ringbuffer[pos & mask] as usize);
            prev_byte2 = prev_byte;
            prev_byte = ringbuffer[pos & mask];
            pos += 1;
        }
        pos += cmd.copy_length() as usize;
        if cmd.copy_length() != 0 {
            prev_byte2 = ringbuffer[(pos - 2) & mask];
            prev_byte = ringbuffer[(pos - 1) & mask];
            if cmd.cmd_prefix >= 128 {
                dist_it.next();
                let context =
                    (dist_it.ty << DISTANCE_CONTEXT_BITS) + cmd.distance_context() as usize;
                copy_dist_histograms[context].add((cmd.dist_prefix & 0x3FF) as usize);
            }
        }
    }
}

const MAX_NPOSTFIX: u32 = 3;

fn recompute_distance_prefixes(cmds: &mut [Command], orig: &DistanceParams, new: &DistanceParams) {
    if orig.distance_postfix_bits == new.distance_postfix_bits
        && orig.num_direct_distance_codes == new.num_direct_distance_codes
    {
        return;
    }
    for cmd in cmds {
        if cmd.copy_length() != 0 && cmd.cmd_prefix >= 128 {
            let code = cmd.restore_distance_code(orig);
            let (prefix, extra) = prefix_encode_copy_distance(
                code as usize,
                new.num_direct_distance_codes as usize,
                new.distance_postfix_bits as usize,
            );
            cmd.dist_prefix = prefix;
            cmd.dist_extra = extra;
        }
    }
}

fn compute_distance_cost(
    cmds: &[Command],
    orig: &DistanceParams,
    new: &DistanceParams,
    tmp: &mut HistogramDistance,
) -> Option<f64> {
    let equal_params = orig.distance_postfix_bits == new.distance_postfix_bits
        && orig.num_direct_distance_codes == new.num_direct_distance_codes;
    let mut extra_bits = 0.0f64;
    tmp.clear();
    for cmd in cmds {
        if cmd.copy_length() != 0 && cmd.cmd_prefix >= 128 {
            let dist_prefix;
            if equal_params {
                dist_prefix = cmd.dist_prefix;
            } else {
                let distance = cmd.restore_distance_code(orig);
                if distance as usize > new.max_distance {
                    return None;
                }
                dist_prefix = prefix_encode_copy_distance(
                    distance as usize,
                    new.num_direct_distance_codes as usize,
                    new.distance_postfix_bits as usize,
                )
                .0;
            }
            tmp.add((dist_prefix & 0x3FF) as usize);
            extra_bits += f64::from(dist_prefix >> 10);
        }
    }
    Some(super::bit_cost::population_cost(tmp) + extra_bits)
}

/// Quality-dependent settings the meta-block builder needs.
pub struct BuildParams {
    pub quality: i32,
    pub large_window: bool,
    pub disable_literal_context_modeling: bool,
    pub dist: DistanceParams,
}

/// Builds the meta-block with the full block splitter and clustering (qualities 10 and 11).
pub fn build_meta_block(
    ringbuffer: &[u8],
    pos: usize,
    mask: usize,
    params: &mut BuildParams,
    prev_byte: u8,
    prev_byte2: u8,
    cmds: &mut [Command],
    literal_context_mode: u8,
    mb: &mut MetaBlockSplit,
) {
    const MAX_NUMBER_OF_HISTOGRAMS: usize = 256;
    let mut literal_context_multiplier = 1usize;
    let mut ndirect_msb = 0u32;
    let mut check_orig = true;
    let mut best_dist_cost = 1e99f64;
    let orig_params = params.dist;
    let mut tmp = HistogramDistance::new();
    for npostfix in 0..=MAX_NPOSTFIX {
        while ndirect_msb < 16 {
            let ndirect = ndirect_msb << npostfix;
            let new_params = DistanceParams::new(npostfix, ndirect, params.large_window);
            if npostfix == orig_params.distance_postfix_bits
                && ndirect == orig_params.num_direct_distance_codes
            {
                check_orig = false;
            }
            let dist_cost = compute_distance_cost(cmds, &orig_params, &new_params, &mut tmp);
            match dist_cost {
                None => break,
                Some(c) if c > best_dist_cost => break,
                Some(c) => {
                    best_dist_cost = c;
                    params.dist = new_params;
                }
            }
            ndirect_msb += 1;
        }
        if ndirect_msb > 0 {
            ndirect_msb -= 1;
        }
        ndirect_msb /= 2;
    }
    if check_orig {
        if let Some(c) = compute_distance_cost(cmds, &orig_params, &orig_params, &mut tmp) {
            if c < best_dist_cost {
                params.dist = orig_params;
            }
        }
    }
    recompute_distance_prefixes(cmds, &orig_params, &params.dist);
    super::block_splitter::split_block(
        cmds,
        ringbuffer,
        pos,
        mask,
        params.quality,
        &mut mb.literal_split,
        &mut mb.command_split,
        &mut mb.distance_split,
    );
    let mut literal_context_modes: Option<Vec<u8>> = None;
    if !params.disable_literal_context_modeling {
        literal_context_multiplier = 1 << LITERAL_CONTEXT_BITS;
        literal_context_modes = Some(vec![literal_context_mode; mb.literal_split.num_types]);
    }
    let literal_histograms_size = mb.literal_split.num_types * literal_context_multiplier;
    let mut literal_histograms = vec![HistogramLiteral::new(); literal_histograms_size];
    let distance_histograms_size = mb.distance_split.num_types << DISTANCE_CONTEXT_BITS;
    let mut distance_histograms = vec![HistogramDistance::new(); distance_histograms_size];
    mb.command_histograms = vec![HistogramCommand::new(); mb.command_split.num_types];
    build_histograms_with_context(
        cmds,
        &mb.literal_split,
        &mb.command_split,
        &mb.distance_split,
        ringbuffer,
        pos,
        mask,
        prev_byte,
        prev_byte2,
        literal_context_modes.as_deref(),
        &mut literal_histograms,
        &mut mb.command_histograms,
        &mut distance_histograms,
    );
    mb.literal_context_map_size = mb.literal_split.num_types << LITERAL_CONTEXT_BITS;
    mb.literal_context_map = vec![0; mb.literal_context_map_size];
    mb.literal_histograms = vec![HistogramLiteral::new(); mb.literal_context_map_size];
    let n = super::cluster::cluster_histograms(
        &literal_histograms,
        literal_histograms_size,
        MAX_NUMBER_OF_HISTOGRAMS,
        &mut mb.literal_histograms,
        &mut mb.literal_context_map,
    );
    mb.literal_histograms.truncate(n);
    if params.disable_literal_context_modeling {
        let mut i = mb.literal_split.num_types;
        while i != 0 {
            i -= 1;
            for j in 0..(1usize << LITERAL_CONTEXT_BITS) {
                mb.literal_context_map[(i << LITERAL_CONTEXT_BITS) + j] = mb.literal_context_map[i];
            }
        }
    }
    mb.distance_context_map_size = mb.distance_split.num_types << DISTANCE_CONTEXT_BITS;
    mb.distance_context_map = vec![0; mb.distance_context_map_size];
    mb.distance_histograms = vec![HistogramDistance::new(); mb.distance_context_map_size];
    let n = super::cluster::cluster_histograms(
        &distance_histograms,
        mb.distance_context_map_size,
        MAX_NUMBER_OF_HISTOGRAMS,
        &mut mb.distance_histograms,
        &mut mb.distance_context_map,
    );
    mb.distance_histograms.truncate(n);
}
