//! Writing meta-blocks: headers, prefix codes, context maps, block switches and the data.

use super::super::enc_tables_gen::*;
use super::super::prefix::*;
use super::entropy::*;
use super::util::*;

const MAX_HUFFMAN_TREE_SIZE: usize = 2 * NUM_COMMAND_SYMBOLS + 1;
/// The largest distance alphabet with no postfix and no direct codes.
pub const MAX_SIMPLE_DISTANCE_ALPHABET_SIZE: usize = 140;

fn block_length_prefix_code(len: u32) -> usize {
    let mut code = if len >= 177 {
        if len >= 753 {
            20
        } else {
            14
        }
    } else if len >= 41 {
        7
    } else {
        0
    };
    while code < NUM_BLOCK_LEN_SYMBOLS - 1 && len >= BLOCK_LEN_BASE[code + 1] {
        code += 1;
    }
    code
}

fn get_block_length_prefix_code(len: u32) -> (usize, u32, u32) {
    let code = block_length_prefix_code(len);
    (
        code,
        u32::from(BLOCK_LEN_EXTRA_BITS[code]),
        len - BLOCK_LEN_BASE[code],
    )
}

#[derive(Clone, Copy)]
struct BlockTypeCodeCalculator {
    last_type: usize,
    second_last_type: usize,
}

impl BlockTypeCodeCalculator {
    fn new() -> Self {
        BlockTypeCodeCalculator {
            last_type: 1,
            second_last_type: 0,
        }
    }
    fn next(&mut self, ty: u8) -> usize {
        let ty = ty as usize;
        let code = if ty == self.last_type + 1 {
            1
        } else if ty == self.second_last_type {
            0
        } else {
            ty + 2
        };
        self.second_last_type = self.last_type;
        self.last_type = ty;
        code
    }
}

/// Returns (nibble code, bit count, bits) of a meta-block length.
fn encode_mlen(length: usize) -> (u64, usize, u64) {
    let lg = if length == 1 {
        1
    } else {
        log2_floor_nonzero(length - 1) as usize + 1
    };
    let mnibbles = (if lg < 16 { 16 } else { lg + 3 }) / 4;
    ((mnibbles - 4) as u64, mnibbles * 4, (length - 1) as u64)
}

fn store_command_extra(cmd: &Command, pos: &mut usize, storage: &mut [u8]) {
    let copylen_code = cmd.copy_length_code();
    let inscode = get_insert_length_code(cmd.insert_len as usize);
    let copycode = get_copy_length_code(copylen_code as usize);
    let insnumextra = get_insert_extra(inscode);
    let insextraval = u64::from(cmd.insert_len - get_insert_base(inscode));
    let copyextraval = u64::from(copylen_code - get_copy_base(copycode));
    let bits = (copyextraval << insnumextra) | insextraval;
    write_bits(
        (insnumextra + get_copy_extra(copycode)) as usize,
        bits,
        pos,
        storage,
    );
}

struct BlockSplitCode {
    calc: BlockTypeCodeCalculator,
    type_depths: [u8; 258],
    type_bits: [u16; 258],
    length_depths: [u8; NUM_BLOCK_LEN_SYMBOLS],
    length_bits: [u16; NUM_BLOCK_LEN_SYMBOLS],
}

fn store_var_len_uint8(n: usize, pos: &mut usize, storage: &mut [u8]) {
    if n == 0 {
        write_bits(1, 0, pos, storage);
    } else {
        let nbits = log2_floor_nonzero(n) as usize;
        write_bits(1, 1, pos, storage);
        write_bits(3, nbits as u64, pos, storage);
        write_bits(nbits, (n - (1usize << nbits)) as u64, pos, storage);
    }
}

pub fn store_compressed_meta_block_header(
    is_final: bool,
    length: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    write_bits(1, u64::from(is_final), pos, storage);
    if is_final {
        write_bits(1, 0, pos, storage);
    }
    let (nibbles, nbits, bits) = encode_mlen(length);
    write_bits(2, nibbles, pos, storage);
    write_bits(nbits, bits, pos, storage);
    if !is_final {
        write_bits(1, 0, pos, storage);
    }
}

pub fn store_uncompressed_meta_block_header(length: usize, pos: &mut usize, storage: &mut [u8]) {
    write_bits(1, 0, pos, storage);
    let (nibbles, nbits, bits) = encode_mlen(length);
    write_bits(2, nibbles, pos, storage);
    write_bits(nbits, bits, pos, storage);
    write_bits(1, 1, pos, storage);
}

fn store_huffman_tree_of_huffman_tree_to_bit_mask(
    num_codes: usize,
    code_length_bitdepth: &[u8],
    pos: &mut usize,
    storage: &mut [u8],
) {
    const STORAGE_ORDER: [usize; 18] =
        [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    const SYMBOLS: [u64; 6] = [0, 7, 3, 2, 1, 15];
    const BIT_LENGTHS: [usize; 6] = [2, 4, 3, 2, 2, 4];
    let mut skip_some = 0usize;
    let mut codes_to_store = 18usize;
    if num_codes > 1 {
        while codes_to_store > 0 {
            if code_length_bitdepth[STORAGE_ORDER[codes_to_store - 1]] != 0 {
                break;
            }
            codes_to_store -= 1;
        }
    }
    if code_length_bitdepth[STORAGE_ORDER[0]] == 0 && code_length_bitdepth[STORAGE_ORDER[1]] == 0 {
        skip_some = 2;
        if code_length_bitdepth[STORAGE_ORDER[2]] == 0 {
            skip_some = 3;
        }
    }
    write_bits(2, skip_some as u64, pos, storage);
    for i in skip_some..codes_to_store {
        let l = code_length_bitdepth[STORAGE_ORDER[i]] as usize;
        write_bits(BIT_LENGTHS[l], SYMBOLS[l], pos, storage);
    }
}

fn store_simple_huffman_tree(
    depths: &[u8],
    symbols: &mut [usize; 4],
    num_symbols: usize,
    max_bits: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    write_bits(2, 1, pos, storage);
    write_bits(2, (num_symbols - 1) as u64, pos, storage);
    for i in 0..num_symbols {
        for j in i + 1..num_symbols {
            if depths[symbols[j]] < depths[symbols[i]] {
                symbols.swap(j, i);
            }
        }
    }
    for s in &symbols[..num_symbols] {
        write_bits(max_bits, *s as u64, pos, storage);
    }
    if num_symbols == 4 {
        write_bits(1, u64::from(depths[symbols[0]] == 1), pos, storage);
    }
}

pub fn store_huffman_tree(
    depths: &[u8],
    num: usize,
    tree: &mut [HuffmanTree],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut huffman_tree = [0u8; NUM_COMMAND_SYMBOLS];
    let mut extra_bits = [0u8; NUM_COMMAND_SYMBOLS];
    let mut huffman_tree_size = 0usize;
    let mut code_length_bitdepth = [0u8; 18];
    let mut code_length_bitdepth_symbols = [0u16; 18];
    let mut histogram = [0u32; 18];
    let mut num_codes = 0usize;
    let mut code = 0usize;
    write_huffman_tree(
        depths,
        num,
        &mut huffman_tree_size,
        &mut huffman_tree,
        &mut extra_bits,
    );
    for i in 0..huffman_tree_size {
        histogram[huffman_tree[i] as usize] += 1;
    }
    for i in 0..18 {
        if histogram[i] != 0 {
            if num_codes == 0 {
                code = i;
                num_codes = 1;
            } else if num_codes == 1 {
                num_codes = 2;
                break;
            }
        }
    }
    create_huffman_tree(&histogram, 18, 5, tree, &mut code_length_bitdepth);
    convert_bit_depths_to_symbols(&code_length_bitdepth, 18, &mut code_length_bitdepth_symbols);
    store_huffman_tree_of_huffman_tree_to_bit_mask(num_codes, &code_length_bitdepth, pos, storage);
    if num_codes == 1 {
        code_length_bitdepth[code] = 0;
    }
    for i in 0..huffman_tree_size {
        let ix = huffman_tree[i] as usize;
        write_bits(
            code_length_bitdepth[ix] as usize,
            u64::from(code_length_bitdepth_symbols[ix]),
            pos,
            storage,
        );
        match ix {
            16 => write_bits(2, u64::from(extra_bits[i]), pos, storage),
            17 => write_bits(3, u64::from(extra_bits[i]), pos, storage),
            _ => {}
        }
    }
}

/// Builds the code of `histogram[..histogram_length]` into `depth` and `bits` and stores it.
pub fn build_and_store_huffman_tree(
    histogram: &[u32],
    histogram_length: usize,
    alphabet_size: usize,
    tree: &mut [HuffmanTree],
    depth: &mut [u8],
    bits: &mut [u16],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut count = 0usize;
    let mut s4 = [0usize; 4];
    for i in 0..histogram_length {
        if histogram[i] != 0 {
            if count < 4 {
                s4[count] = i;
            } else if count > 4 {
                break;
            }
            count += 1;
        }
    }
    let mut max_bits = 0usize;
    let mut counter = alphabet_size - 1;
    while counter != 0 {
        counter >>= 1;
        max_bits += 1;
    }
    if count <= 1 {
        write_bits(4, 1, pos, storage);
        write_bits(max_bits, s4[0] as u64, pos, storage);
        depth[s4[0]] = 0;
        bits[s4[0]] = 0;
        return;
    }
    for d in &mut depth[..histogram_length] {
        *d = 0;
    }
    create_huffman_tree(histogram, histogram_length, 15, tree, depth);
    convert_bit_depths_to_symbols(depth, histogram_length, bits);
    if count <= 4 {
        store_simple_huffman_tree(depth, &mut s4, count, max_bits, pos, storage);
    } else {
        store_huffman_tree(depth, histogram_length, tree, pos, storage);
    }
}

fn sort_by_count(a: &HuffmanTree, b: &HuffmanTree) -> bool {
    a.total_count < b.total_count
}

fn store_static_code_length_code(pos: &mut usize, storage: &mut [u8]) {
    write_bits(40, 0xFF_5555_5554, pos, storage);
}

/// A faster code builder for the fast meta-blocks: depth limit 14 and no run-length tuning.
pub fn build_and_store_huffman_tree_fast(
    tree: &mut [HuffmanTree],
    histogram: &[u32],
    histogram_total: usize,
    max_bits: usize,
    depth: &mut [u8],
    bits: &mut [u16],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut count = 0usize;
    let mut symbols = [0usize; 4];
    let mut length = 0usize;
    let mut total = histogram_total;
    while total != 0 {
        if histogram[length] != 0 {
            if count < 4 {
                symbols[count] = length;
            }
            count += 1;
            total -= histogram[length] as usize;
        }
        length += 1;
    }
    if count <= 1 {
        write_bits(4, 1, pos, storage);
        write_bits(max_bits, symbols[0] as u64, pos, storage);
        depth[symbols[0]] = 0;
        bits[symbols[0]] = 0;
        return;
    }
    for d in &mut depth[..length] {
        *d = 0;
    }
    let sentinel = HuffmanTree::new(u32::MAX, -1, -1);
    let mut count_limit = 1u32;
    loop {
        let mut node = 0usize;
        let mut l = length;
        while l != 0 {
            l -= 1;
            if histogram[l] != 0 {
                let c = if histogram[l] >= count_limit {
                    histogram[l]
                } else {
                    count_limit
                };
                tree[node] = HuffmanTree::new(c, -1, l as i16);
                node += 1;
            }
        }
        let n = node;
        let mut i = 0usize;
        let mut j = n + 1;
        sort_huffman_tree_items(tree, n, sort_by_count);
        tree[node] = sentinel;
        node += 1;
        tree[node] = sentinel;
        node += 1;
        let mut k = n as i64 - 1;
        while k > 0 {
            let left;
            let right;
            if tree[i].total_count <= tree[j].total_count {
                left = i;
                i += 1;
            } else {
                left = j;
                j += 1;
            }
            if tree[i].total_count <= tree[j].total_count {
                right = i;
                i += 1;
            } else {
                right = j;
                j += 1;
            }
            tree[node - 1].total_count =
                tree[left].total_count.wrapping_add(tree[right].total_count);
            tree[node - 1].index_left = left as i16;
            tree[node - 1].index_right_or_value = right as i16;
            tree[node] = sentinel;
            node += 1;
            k -= 1;
        }
        if set_depth(2 * n - 1, tree, depth, 14) {
            break;
        }
        count_limit *= 2;
    }
    convert_bit_depths_to_symbols(depth, length, bits);
    if count <= 4 {
        write_bits(2, 1, pos, storage);
        write_bits(2, (count - 1) as u64, pos, storage);
        for i in 0..count {
            for j in i + 1..count {
                if depth[symbols[j]] < depth[symbols[i]] {
                    symbols.swap(j, i);
                }
            }
        }
        for s in &symbols[..count] {
            write_bits(max_bits, *s as u64, pos, storage);
        }
        if count == 4 {
            write_bits(1, u64::from(depth[symbols[0]] == 1), pos, storage);
        }
    } else {
        let mut previous_value = 8u8;
        store_static_code_length_code(pos, storage);
        let mut i = 0;
        while i < length {
            let value = depth[i];
            let mut reps = 1usize;
            let mut k = i + 1;
            while k < length && depth[k] == value {
                reps += 1;
                k += 1;
            }
            i += reps;
            if value == 0 {
                write_bits(
                    ZERO_REPS_DEPTH[reps] as usize,
                    ZERO_REPS_BITS[reps],
                    pos,
                    storage,
                );
            } else {
                if previous_value != value {
                    write_bits(
                        CODE_LENGTH_DEPTH[value as usize] as usize,
                        u64::from(CODE_LENGTH_BITS[value as usize]),
                        pos,
                        storage,
                    );
                    reps -= 1;
                }
                if reps < 3 {
                    while reps != 0 {
                        reps -= 1;
                        write_bits(
                            CODE_LENGTH_DEPTH[value as usize] as usize,
                            u64::from(CODE_LENGTH_BITS[value as usize]),
                            pos,
                            storage,
                        );
                    }
                } else {
                    reps -= 3;
                    write_bits(
                        NON_ZERO_REPS_DEPTH[reps] as usize,
                        NON_ZERO_REPS_BITS[reps],
                        pos,
                        storage,
                    );
                }
                previous_value = value;
            }
        }
    }
}

fn move_to_front_transform(v_in: &[u32], v_out: &mut [u32]) {
    if v_in.is_empty() {
        return;
    }
    let max_value = *v_in.iter().max().unwrap();
    let mut mtf: Vec<u8> = (0..=max_value as u8).collect();
    for (i, &v) in v_in.iter().enumerate() {
        let index = mtf.iter().position(|&m| u32::from(m) == v).unwrap();
        v_out[i] = index as u32;
        let value = mtf[index];
        mtf.copy_within(0..index, 1);
        mtf[0] = value;
    }
}

fn run_length_code_zeros(
    in_size: usize,
    v: &mut [u32],
    out_size: &mut usize,
    max_run_length_prefix: &mut u32,
) {
    let mut max_reps = 0u32;
    let mut i = 0;
    while i < in_size {
        let mut reps = 0u32;
        while i < in_size && v[i] != 0 {
            i += 1;
        }
        while i < in_size && v[i] == 0 {
            reps += 1;
            i += 1;
        }
        max_reps = max_reps.max(reps);
    }
    let mut max_prefix = if max_reps > 0 {
        log2_floor_nonzero(max_reps as usize)
    } else {
        0
    };
    max_prefix = max_prefix.min(*max_run_length_prefix);
    *max_run_length_prefix = max_prefix;
    *out_size = 0;
    i = 0;
    while i < in_size {
        if v[i] != 0 {
            v[*out_size] = v[i] + *max_run_length_prefix;
            i += 1;
            *out_size += 1;
        } else {
            let mut reps = 1u32;
            let mut k = i + 1;
            while k < in_size && v[k] == 0 {
                reps += 1;
                k += 1;
            }
            i += reps as usize;
            while reps != 0 {
                if reps < (2u32 << max_prefix) {
                    let run_length_prefix = log2_floor_nonzero(reps as usize);
                    let extra_bits = reps - (1u32 << run_length_prefix);
                    v[*out_size] = run_length_prefix + (extra_bits << 9);
                    *out_size += 1;
                    break;
                } else {
                    let extra_bits = (1u32 << max_prefix) - 1;
                    v[*out_size] = max_prefix + (extra_bits << 9);
                    reps -= (2u32 << max_prefix) - 1;
                    *out_size += 1;
                }
            }
        }
    }
}

const MAX_CONTEXT_MAP_SYMBOLS: usize = 272;

fn encode_context_map(
    context_map: &[u32],
    context_map_size: usize,
    num_clusters: usize,
    tree: &mut [HuffmanTree],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut histogram = [0u32; MAX_CONTEXT_MAP_SYMBOLS];
    let mut depths = [0u8; MAX_CONTEXT_MAP_SYMBOLS];
    let mut bits = [0u16; MAX_CONTEXT_MAP_SYMBOLS];
    let mut max_run_length_prefix = 6u32;
    let mut num_rle_symbols = 0usize;
    store_var_len_uint8(num_clusters - 1, pos, storage);
    if num_clusters == 1 {
        return;
    }
    let mut rle_symbols = vec![0u32; context_map_size];
    move_to_front_transform(&context_map[..context_map_size], &mut rle_symbols);
    run_length_code_zeros(
        context_map_size,
        &mut rle_symbols,
        &mut num_rle_symbols,
        &mut max_run_length_prefix,
    );
    for &s in &rle_symbols[..num_rle_symbols] {
        histogram[(s & 0x1FF) as usize] += 1;
    }
    let use_rle = max_run_length_prefix > 0;
    write_bits(1, u64::from(use_rle), pos, storage);
    if use_rle {
        write_bits(4, u64::from(max_run_length_prefix - 1), pos, storage);
    }
    let alphabet = num_clusters + max_run_length_prefix as usize;
    build_and_store_huffman_tree(
        &histogram,
        alphabet,
        alphabet,
        tree,
        &mut depths,
        &mut bits,
        pos,
        storage,
    );
    for &s in &rle_symbols[..num_rle_symbols] {
        let rle_symbol = (s & 0x1FF) as usize;
        let extra_bits_val = s >> 9;
        write_bits(
            depths[rle_symbol] as usize,
            u64::from(bits[rle_symbol]),
            pos,
            storage,
        );
        if rle_symbol > 0 && rle_symbol <= max_run_length_prefix as usize {
            write_bits(rle_symbol, u64::from(extra_bits_val), pos, storage);
        }
    }
    write_bits(1, 1, pos, storage);
}

fn store_block_switch(
    code: &mut BlockSplitCode,
    block_len: u32,
    block_type: u8,
    is_first_block: bool,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let typecode = code.calc.next(block_type);
    if !is_first_block {
        write_bits(
            code.type_depths[typecode] as usize,
            u64::from(code.type_bits[typecode]),
            pos,
            storage,
        );
    }
    let (lencode, nextra, extra) = get_block_length_prefix_code(block_len);
    write_bits(
        code.length_depths[lencode] as usize,
        u64::from(code.length_bits[lencode]),
        pos,
        storage,
    );
    write_bits(nextra as usize, u64::from(extra), pos, storage);
}

fn build_and_store_block_split_code(
    types: &[u8],
    lengths: &[u32],
    num_blocks: usize,
    num_types: usize,
    tree: &mut [HuffmanTree],
    code: &mut BlockSplitCode,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut type_histo = [0u32; 258];
    let mut length_histo = [0u32; NUM_BLOCK_LEN_SYMBOLS];
    let mut calc = BlockTypeCodeCalculator::new();
    for i in 0..num_blocks {
        let type_code = calc.next(types[i]);
        if i != 0 {
            type_histo[type_code] += 1;
        }
        length_histo[block_length_prefix_code(lengths[i])] += 1;
    }
    store_var_len_uint8(num_types - 1, pos, storage);
    if num_types > 1 {
        build_and_store_huffman_tree(
            &type_histo,
            num_types + 2,
            num_types + 2,
            tree,
            &mut code.type_depths,
            &mut code.type_bits,
            pos,
            storage,
        );
        build_and_store_huffman_tree(
            &length_histo,
            NUM_BLOCK_LEN_SYMBOLS,
            NUM_BLOCK_LEN_SYMBOLS,
            tree,
            &mut code.length_depths,
            &mut code.length_bits,
            pos,
            storage,
        );
        store_block_switch(code, lengths[0], types[0], true, pos, storage);
    }
}

fn store_trivial_context_map(
    num_types: usize,
    context_bits: usize,
    tree: &mut [HuffmanTree],
    pos: &mut usize,
    storage: &mut [u8],
) {
    store_var_len_uint8(num_types - 1, pos, storage);
    if num_types > 1 {
        let repeat_code = context_bits - 1;
        let repeat_bits = (1u64 << repeat_code) - 1;
        let alphabet_size = num_types + repeat_code;
        let mut histogram = [0u32; MAX_CONTEXT_MAP_SYMBOLS];
        let mut depths = [0u8; MAX_CONTEXT_MAP_SYMBOLS];
        let mut bits = [0u16; MAX_CONTEXT_MAP_SYMBOLS];
        write_bits(1, 1, pos, storage);
        write_bits(4, (repeat_code - 1) as u64, pos, storage);
        histogram[repeat_code] = num_types as u32;
        histogram[0] = 1;
        for i in context_bits..alphabet_size {
            histogram[i] = 1;
        }
        build_and_store_huffman_tree(
            &histogram,
            alphabet_size,
            alphabet_size,
            tree,
            &mut depths,
            &mut bits,
            pos,
            storage,
        );
        for i in 0..num_types {
            let code = if i == 0 { 0 } else { i + context_bits - 1 };
            write_bits(depths[code] as usize, u64::from(bits[code]), pos, storage);
            write_bits(
                depths[repeat_code] as usize,
                u64::from(bits[repeat_code]),
                pos,
                storage,
            );
            write_bits(repeat_code, repeat_bits, pos, storage);
        }
        write_bits(1, 1, pos, storage);
    }
}

struct BlockEncoder<'a> {
    histogram_length: usize,
    block_types: &'a [u8],
    block_lengths: &'a [u32],
    num_blocks: usize,
    num_block_types: usize,
    code: BlockSplitCode,
    block_ix: usize,
    block_len: usize,
    entropy_ix: usize,
    depths: Vec<u8>,
    bits: Vec<u16>,
}

impl<'a> BlockEncoder<'a> {
    fn new(histogram_length: usize, split: &'a BlockSplit) -> Self {
        BlockEncoder {
            histogram_length,
            block_types: &split.types,
            block_lengths: &split.lengths,
            num_blocks: split.num_blocks,
            num_block_types: split.num_types,
            code: BlockSplitCode {
                calc: BlockTypeCodeCalculator::new(),
                type_depths: [0; 258],
                type_bits: [0; 258],
                length_depths: [0; NUM_BLOCK_LEN_SYMBOLS],
                length_bits: [0; NUM_BLOCK_LEN_SYMBOLS],
            },
            block_ix: 0,
            block_len: if split.num_blocks == 0 {
                0
            } else {
                split.lengths[0] as usize
            },
            entropy_ix: 0,
            depths: Vec::new(),
            bits: Vec::new(),
        }
    }

    fn store_switch_codes(
        &mut self,
        tree: &mut [HuffmanTree],
        pos: &mut usize,
        storage: &mut [u8],
    ) {
        build_and_store_block_split_code(
            self.block_types,
            self.block_lengths,
            self.num_blocks,
            self.num_block_types,
            tree,
            &mut self.code,
            pos,
            storage,
        );
    }

    fn build_and_store_entropy_codes<const N: usize>(
        &mut self,
        histograms: &[Histogram<N>],
        alphabet_size: usize,
        tree: &mut [HuffmanTree],
        pos: &mut usize,
        storage: &mut [u8],
    ) {
        let table_size = histograms.len() * self.histogram_length;
        self.depths = vec![0u8; table_size];
        self.bits = vec![0u16; table_size];
        for (i, h) in histograms.iter().enumerate() {
            let ix = i * self.histogram_length;
            build_and_store_huffman_tree(
                &h.data,
                self.histogram_length,
                alphabet_size,
                tree,
                &mut self.depths[ix..],
                &mut self.bits[ix..],
                pos,
                storage,
            );
        }
    }

    fn next_block(&mut self, pos: &mut usize, storage: &mut [u8]) -> usize {
        self.block_ix += 1;
        let block_len = self.block_lengths[self.block_ix];
        let block_type = self.block_types[self.block_ix];
        self.block_len = block_len as usize;
        store_block_switch(&mut self.code, block_len, block_type, false, pos, storage);
        block_type as usize
    }

    fn store_symbol(&mut self, symbol: usize, pos: &mut usize, storage: &mut [u8]) {
        if self.block_len == 0 {
            let block_type = self.next_block(pos, storage);
            self.entropy_ix = block_type * self.histogram_length;
        }
        self.block_len -= 1;
        let ix = self.entropy_ix + symbol;
        write_bits(
            self.depths[ix] as usize,
            u64::from(self.bits[ix]),
            pos,
            storage,
        );
    }

    fn store_symbol_with_context(
        &mut self,
        symbol: usize,
        context: usize,
        context_map: &[u32],
        pos: &mut usize,
        storage: &mut [u8],
        context_bits: usize,
    ) {
        if self.block_len == 0 {
            let block_type = self.next_block(pos, storage);
            self.entropy_ix = block_type << context_bits;
        }
        self.block_len -= 1;
        let histo_ix = context_map[self.entropy_ix + context] as usize;
        let ix = histo_ix * self.histogram_length + symbol;
        write_bits(
            self.depths[ix] as usize,
            u64::from(self.bits[ix]),
            pos,
            storage,
        );
    }
}

fn jump_to_byte_boundary(pos: &mut usize, storage: &mut [u8]) {
    *pos = (*pos + 7) & !7;
    storage[*pos >> 3] = 0;
}

/// Stores a full meta-block (several block types, context maps).
pub fn store_meta_block(
    input: &[u8],
    start_pos: usize,
    length: usize,
    mask: usize,
    mut prev_byte: u8,
    mut prev_byte2: u8,
    is_last: bool,
    dist: &DistanceParams,
    literal_context_mode: u8,
    commands: &[Command],
    mb: &MetaBlockSplit,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut p = start_pos;
    let num_distance_symbols = dist.alphabet_size_max as usize;
    let num_effective_distance_symbols = dist.alphabet_size_limit as usize;
    store_compressed_meta_block_header(is_last, length, pos, storage);
    let mut tree = vec![HuffmanTree::default(); MAX_HUFFMAN_TREE_SIZE];
    let mut literal_enc = BlockEncoder::new(NUM_LITERAL_SYMBOLS, &mb.literal_split);
    let mut command_enc = BlockEncoder::new(NUM_COMMAND_SYMBOLS, &mb.command_split);
    let mut distance_enc = BlockEncoder::new(num_effective_distance_symbols, &mb.distance_split);
    literal_enc.store_switch_codes(&mut tree, pos, storage);
    command_enc.store_switch_codes(&mut tree, pos, storage);
    distance_enc.store_switch_codes(&mut tree, pos, storage);
    write_bits(2, u64::from(dist.distance_postfix_bits), pos, storage);
    write_bits(
        4,
        u64::from(dist.num_direct_distance_codes >> dist.distance_postfix_bits),
        pos,
        storage,
    );
    for _ in 0..mb.literal_split.num_types {
        write_bits(2, u64::from(literal_context_mode), pos, storage);
    }
    if mb.literal_context_map_size == 0 {
        store_trivial_context_map(
            mb.literal_histograms.len(),
            LITERAL_CONTEXT_BITS as usize,
            &mut tree,
            pos,
            storage,
        );
    } else {
        encode_context_map(
            &mb.literal_context_map,
            mb.literal_context_map_size,
            mb.literal_histograms.len(),
            &mut tree,
            pos,
            storage,
        );
    }
    if mb.distance_context_map_size == 0 {
        store_trivial_context_map(
            mb.distance_histograms.len(),
            DISTANCE_CONTEXT_BITS as usize,
            &mut tree,
            pos,
            storage,
        );
    } else {
        encode_context_map(
            &mb.distance_context_map,
            mb.distance_context_map_size,
            mb.distance_histograms.len(),
            &mut tree,
            pos,
            storage,
        );
    }
    literal_enc.build_and_store_entropy_codes(
        &mb.literal_histograms,
        NUM_LITERAL_SYMBOLS,
        &mut tree,
        pos,
        storage,
    );
    command_enc.build_and_store_entropy_codes(
        &mb.command_histograms,
        NUM_COMMAND_SYMBOLS,
        &mut tree,
        pos,
        storage,
    );
    distance_enc.build_and_store_entropy_codes(
        &mb.distance_histograms,
        num_distance_symbols,
        &mut tree,
        pos,
        storage,
    );
    for cmd in commands {
        let cmd_code = cmd.cmd_prefix as usize;
        command_enc.store_symbol(cmd_code, pos, storage);
        store_command_extra(cmd, pos, storage);
        if mb.literal_context_map_size == 0 {
            for _ in 0..cmd.insert_len {
                literal_enc.store_symbol(input[p & mask] as usize, pos, storage);
                p += 1;
            }
        } else {
            for _ in 0..cmd.insert_len {
                let context = literal_context(literal_context_mode, prev_byte, prev_byte2) as usize;
                let literal = input[p & mask];
                literal_enc.store_symbol_with_context(
                    literal as usize,
                    context,
                    &mb.literal_context_map,
                    pos,
                    storage,
                    LITERAL_CONTEXT_BITS as usize,
                );
                prev_byte2 = prev_byte;
                prev_byte = literal;
                p += 1;
            }
        }
        p += cmd.copy_length() as usize;
        if cmd.copy_length() != 0 {
            prev_byte2 = input[(p - 2) & mask];
            prev_byte = input[(p - 1) & mask];
            if cmd.cmd_prefix >= 128 {
                let dist_code = (cmd.dist_prefix & 0x3FF) as usize;
                let distnumextra = u32::from(cmd.dist_prefix >> 10);
                let distextra = u64::from(cmd.dist_extra);
                if mb.distance_context_map_size == 0 {
                    distance_enc.store_symbol(dist_code, pos, storage);
                } else {
                    let context = cmd.distance_context() as usize;
                    distance_enc.store_symbol_with_context(
                        dist_code,
                        context,
                        &mb.distance_context_map,
                        pos,
                        storage,
                        DISTANCE_CONTEXT_BITS as usize,
                    );
                }
                write_bits(distnumextra as usize, distextra, pos, storage);
            }
        }
    }
    if is_last {
        jump_to_byte_boundary(pos, storage);
    }
}

fn build_histograms(
    input: &[u8],
    start_pos: usize,
    mask: usize,
    commands: &[Command],
    lit_histo: &mut HistogramLiteral,
    cmd_histo: &mut HistogramCommand,
    dist_histo: &mut HistogramDistance,
) {
    let mut p = start_pos;
    for cmd in commands {
        cmd_histo.add(cmd.cmd_prefix as usize);
        for _ in 0..cmd.insert_len {
            lit_histo.add(input[p & mask] as usize);
            p += 1;
        }
        p += cmd.copy_length() as usize;
        if cmd.copy_length() != 0 && cmd.cmd_prefix >= 128 {
            dist_histo.add((cmd.dist_prefix & 0x3FF) as usize);
        }
    }
}

fn store_data_with_huffman_codes(
    input: &[u8],
    start_pos: usize,
    mask: usize,
    commands: &[Command],
    lit_depth: &[u8],
    lit_bits: &[u16],
    cmd_depth: &[u8],
    cmd_bits: &[u16],
    dist_depth: &[u8],
    dist_bits: &[u16],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut p = start_pos;
    for cmd in commands {
        let cmd_code = cmd.cmd_prefix as usize;
        write_bits(
            cmd_depth[cmd_code] as usize,
            u64::from(cmd_bits[cmd_code]),
            pos,
            storage,
        );
        store_command_extra(cmd, pos, storage);
        for _ in 0..cmd.insert_len {
            let literal = input[p & mask] as usize;
            write_bits(
                lit_depth[literal] as usize,
                u64::from(lit_bits[literal]),
                pos,
                storage,
            );
            p += 1;
        }
        p += cmd.copy_length() as usize;
        if cmd.copy_length() != 0 && cmd.cmd_prefix >= 128 {
            let dist_code = (cmd.dist_prefix & 0x3FF) as usize;
            let distnumextra = (cmd.dist_prefix >> 10) as usize;
            let distextra = u64::from(cmd.dist_extra);
            write_bits(
                dist_depth[dist_code] as usize,
                u64::from(dist_bits[dist_code]),
                pos,
                storage,
            );
            write_bits(distnumextra, distextra, pos, storage);
        }
    }
}

/// Stores a meta-block with one literal, one command and one distance code.
pub fn store_meta_block_trivial(
    input: &[u8],
    start_pos: usize,
    length: usize,
    mask: usize,
    is_last: bool,
    dist: &DistanceParams,
    commands: &[Command],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let num_distance_symbols = dist.alphabet_size_max as usize;
    let mut tree = vec![HuffmanTree::default(); MAX_HUFFMAN_TREE_SIZE];
    store_compressed_meta_block_header(is_last, length, pos, storage);
    let mut lit_histo = HistogramLiteral::new();
    let mut cmd_histo = HistogramCommand::new();
    let mut dist_histo = HistogramDistance::new();
    lit_histo.clear();
    cmd_histo.clear();
    dist_histo.clear();
    build_histograms(
        input,
        start_pos,
        mask,
        commands,
        &mut lit_histo,
        &mut cmd_histo,
        &mut dist_histo,
    );
    write_bits(13, 0, pos, storage);
    let mut lit_depth = [0u8; NUM_LITERAL_SYMBOLS];
    let mut lit_bits = [0u16; NUM_LITERAL_SYMBOLS];
    let mut cmd_depth = [0u8; NUM_COMMAND_SYMBOLS];
    let mut cmd_bits = [0u16; NUM_COMMAND_SYMBOLS];
    let mut dist_depth = [0u8; MAX_SIMPLE_DISTANCE_ALPHABET_SIZE];
    let mut dist_bits = [0u16; MAX_SIMPLE_DISTANCE_ALPHABET_SIZE];
    build_and_store_huffman_tree(
        &lit_histo.data,
        NUM_LITERAL_SYMBOLS,
        NUM_LITERAL_SYMBOLS,
        &mut tree,
        &mut lit_depth,
        &mut lit_bits,
        pos,
        storage,
    );
    build_and_store_huffman_tree(
        &cmd_histo.data,
        NUM_COMMAND_SYMBOLS,
        NUM_COMMAND_SYMBOLS,
        &mut tree,
        &mut cmd_depth,
        &mut cmd_bits,
        pos,
        storage,
    );
    build_and_store_huffman_tree(
        &dist_histo.data,
        MAX_SIMPLE_DISTANCE_ALPHABET_SIZE,
        num_distance_symbols,
        &mut tree,
        &mut dist_depth,
        &mut dist_bits,
        pos,
        storage,
    );
    store_data_with_huffman_codes(
        input,
        start_pos,
        mask,
        commands,
        &lit_depth,
        &lit_bits,
        &cmd_depth,
        &cmd_bits,
        &dist_depth,
        &dist_bits,
        pos,
        storage,
    );
    if is_last {
        jump_to_byte_boundary(pos, storage);
    }
}

/// Stores a meta-block with codes built by the fast builder (or the static ones when short).
pub fn store_meta_block_fast(
    input: &[u8],
    start_pos: usize,
    length: usize,
    mask: usize,
    is_last: bool,
    dist: &DistanceParams,
    commands: &[Command],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let num_distance_symbols = dist.alphabet_size_max as usize;
    let distance_alphabet_bits = log2_floor_nonzero(num_distance_symbols - 1) as usize + 1;
    let mut tree = vec![HuffmanTree::default(); MAX_HUFFMAN_TREE_SIZE];
    store_compressed_meta_block_header(is_last, length, pos, storage);
    write_bits(13, 0, pos, storage);
    let mut lit_depth = [0u8; NUM_LITERAL_SYMBOLS];
    let mut lit_bits = [0u16; NUM_LITERAL_SYMBOLS];
    if commands.len() <= 128 {
        let mut histogram = [0u32; NUM_LITERAL_SYMBOLS];
        let mut p = start_pos;
        let mut num_literals = 0usize;
        for cmd in commands {
            for _ in 0..cmd.insert_len {
                histogram[input[p & mask] as usize] += 1;
                p += 1;
            }
            num_literals += cmd.insert_len as usize;
            p += cmd.copy_length() as usize;
        }
        build_and_store_huffman_tree_fast(
            &mut tree,
            &histogram,
            num_literals,
            8,
            &mut lit_depth,
            &mut lit_bits,
            pos,
            storage,
        );
        write_bits(56, 0x92_6244_1630_7003, pos, storage);
        write_bits(3, 0, pos, storage);
        write_bits(28, 0x0369_DC03, pos, storage);
        let cmd_depth: Vec<u8> = STATIC_COMMAND_CODE_DEPTH.to_vec();
        store_data_with_huffman_codes(
            input,
            start_pos,
            mask,
            commands,
            &lit_depth,
            &lit_bits,
            &cmd_depth,
            &STATIC_COMMAND_CODE_BITS,
            &STATIC_DISTANCE_CODE_DEPTH,
            &STATIC_DISTANCE_CODE_BITS,
            pos,
            storage,
        );
    } else {
        let mut lit_histo = HistogramLiteral::new();
        let mut cmd_histo = HistogramCommand::new();
        let mut dist_histo = HistogramDistance::new();
        lit_histo.clear();
        cmd_histo.clear();
        dist_histo.clear();
        build_histograms(
            input,
            start_pos,
            mask,
            commands,
            &mut lit_histo,
            &mut cmd_histo,
            &mut dist_histo,
        );
        let mut cmd_depth = [0u8; NUM_COMMAND_SYMBOLS];
        let mut cmd_bits = [0u16; NUM_COMMAND_SYMBOLS];
        let mut dist_depth = [0u8; MAX_SIMPLE_DISTANCE_ALPHABET_SIZE];
        let mut dist_bits = [0u16; MAX_SIMPLE_DISTANCE_ALPHABET_SIZE];
        build_and_store_huffman_tree_fast(
            &mut tree,
            &lit_histo.data,
            lit_histo.total_count,
            8,
            &mut lit_depth,
            &mut lit_bits,
            pos,
            storage,
        );
        build_and_store_huffman_tree_fast(
            &mut tree,
            &cmd_histo.data,
            cmd_histo.total_count,
            10,
            &mut cmd_depth,
            &mut cmd_bits,
            pos,
            storage,
        );
        build_and_store_huffman_tree_fast(
            &mut tree,
            &dist_histo.data,
            dist_histo.total_count,
            distance_alphabet_bits,
            &mut dist_depth,
            &mut dist_bits,
            pos,
            storage,
        );
        store_data_with_huffman_codes(
            input,
            start_pos,
            mask,
            commands,
            &lit_depth,
            &lit_bits,
            &cmd_depth,
            &cmd_bits,
            &dist_depth,
            &dist_bits,
            pos,
            storage,
        );
    }
    if is_last {
        jump_to_byte_boundary(pos, storage);
    }
}

/// Stores `len` bytes of the ring buffer as an uncompressed meta-block.
pub fn store_uncompressed_meta_block(
    is_final_block: bool,
    input: &[u8],
    position: usize,
    mask: usize,
    mut len: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut masked_pos = position & mask;
    store_uncompressed_meta_block_header(len, pos, storage);
    jump_to_byte_boundary(pos, storage);
    if masked_pos + len > mask + 1 {
        let len1 = mask + 1 - masked_pos;
        let at = *pos >> 3;
        storage[at..at + len1].copy_from_slice(&input[masked_pos..masked_pos + len1]);
        *pos += len1 << 3;
        len -= len1;
        masked_pos = 0;
    }
    let at = *pos >> 3;
    storage[at..at + len].copy_from_slice(&input[masked_pos..masked_pos + len]);
    *pos += len << 3;
    write_bits_prepare_storage(*pos, storage);
    if is_final_block {
        write_bits(1, 1, pos, storage);
        write_bits(1, 1, pos, storage);
        jump_to_byte_boundary(pos, storage);
    }
}
