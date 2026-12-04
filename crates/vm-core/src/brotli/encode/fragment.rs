//! The fast one-pass encoder of quality 0.

use super::super::enc_tables_gen::*;
use super::bit_stream::{build_and_store_huffman_tree_fast, store_huffman_tree};
use super::entropy::*;
use super::util::*;

const HASH_MUL32: u32 = 0x1E35_A7BD;
const MAX_DISTANCE: usize = (1 << 18) - 16;
const WINDOW_GAP: usize = 16;

/// The state kept between fragments: the command and distance codes of the last one.
pub struct OnePassArena {
    pub cmd_depth: [u8; 128],
    pub cmd_bits: [u16; 128],
    pub cmd_histo: [u32; 128],
    pub lit_depth: [u8; 256],
    pub lit_bits: [u16; 256],
    pub cmd_code: [u8; 512],
    pub cmd_code_numbits: usize,
    histogram: [u32; 256],
    tree: Vec<HuffmanTree>,
}

impl OnePassArena {
    pub fn new() -> Self {
        let mut cmd_code = [0u8; 512];
        cmd_code[..DEFAULT_COMMAND_CODE.len()].copy_from_slice(&DEFAULT_COMMAND_CODE);
        let mut a = OnePassArena {
            cmd_depth: [0; 128],
            cmd_bits: [0; 128],
            cmd_histo: [0; 128],
            lit_depth: [0; 256],
            lit_bits: [0; 256],
            cmd_code,
            cmd_code_numbits: 448,
            histogram: [0; 256],
            tree: vec![HuffmanTree::default(); 2 * 704 + 1],
        };
        a.cmd_depth.copy_from_slice(&DEFAULT_COMMAND_DEPTHS);
        a.cmd_bits.copy_from_slice(&DEFAULT_COMMAND_BITS);
        a
    }
}

impl Default for OnePassArena {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(always)]
fn hash(data: &[u8], p: usize, shift: u32) -> u32 {
    let h = (load_u64(data, p) << 24).wrapping_mul(u64::from(HASH_MUL32));
    (h >> shift) as u32
}

#[inline(always)]
fn hash_bytes_at_offset(v: u64, offset: u32, shift: u32) -> u32 {
    let h = ((v >> (8 * offset)) << 24).wrapping_mul(u64::from(HASH_MUL32));
    (h >> shift) as u32
}

#[inline(always)]
fn is_match(data: &[u8], p1: usize, p2: usize) -> bool {
    load_u32(data, p1) == load_u32(data, p2) && data[p1 + 4] == data[p2 + 4]
}

fn build_and_store_literal_prefix_code(
    s: &mut OnePassArena,
    input: &[u8],
    input_size: usize,
    pos: &mut usize,
    storage: &mut [u8],
) -> usize {
    s.histogram = [0; 256];
    let mut histogram_total;
    if input_size < (1 << 15) {
        for &b in &input[..input_size] {
            s.histogram[b as usize] += 1;
        }
        histogram_total = input_size;
        for i in 0..256 {
            let adjust = 2 * s.histogram[i].min(11);
            s.histogram[i] += adjust;
            histogram_total += adjust as usize;
        }
    } else {
        const SAMPLE_RATE: usize = 29;
        let mut i = 0;
        while i < input_size {
            s.histogram[input[i] as usize] += 1;
            i += SAMPLE_RATE;
        }
        histogram_total = input_size.div_ceil(SAMPLE_RATE);
        for i in 0..256 {
            let adjust = 1 + 2 * s.histogram[i].min(11);
            s.histogram[i] += adjust;
            histogram_total += adjust as usize;
        }
    }
    build_and_store_huffman_tree_fast(
        &mut s.tree,
        &s.histogram,
        histogram_total,
        8,
        &mut s.lit_depth,
        &mut s.lit_bits,
        pos,
        storage,
    );
    let mut literal_ratio = 0usize;
    for i in 0..256 {
        if s.histogram[i] != 0 {
            literal_ratio += s.histogram[i] as usize * s.lit_depth[i] as usize;
        }
    }
    (literal_ratio * 125) / histogram_total
}

/// Builds the command and distance codes (64 symbols each) from the histogram and stores them.
pub fn build_and_store_command_prefix_code(
    s: &mut OnePassArena,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut tmp_depth = [0u8; NUM_COMMAND];
    let mut tmp_bits = [0u16; 72];
    {
        let histo = s.cmd_histo;
        create_huffman_tree(&histo[..64], 64, 15, &mut s.tree, &mut s.cmd_depth[..64]);
        create_huffman_tree(&histo[64..], 64, 14, &mut s.tree, &mut s.cmd_depth[64..]);
    }
    let depth = s.cmd_depth;
    tmp_depth[..24].copy_from_slice(&depth[..24]);
    tmp_depth[24..32].copy_from_slice(&depth[40..48]);
    tmp_depth[32..40].copy_from_slice(&depth[24..32]);
    tmp_depth[40..48].copy_from_slice(&depth[48..56]);
    tmp_depth[48..56].copy_from_slice(&depth[32..40]);
    tmp_depth[56..64].copy_from_slice(&depth[56..64]);
    convert_bit_depths_to_symbols(&tmp_depth, 64, &mut tmp_bits);
    let bits = &mut s.cmd_bits;
    bits[..48].copy_from_slice(&tmp_bits[..48]);
    bits[24..40].copy_from_slice(&tmp_bits[32..48]);
    bits[32..48].copy_from_slice(&tmp_bits[48..64]);
    bits[40..56].copy_from_slice(&tmp_bits[24..40]);
    bits[48..64].copy_from_slice(&tmp_bits[40..56]);
    bits[56..72].copy_from_slice(&tmp_bits[56..72]);
    {
        let mut dist_bits = [0u16; 64];
        convert_bit_depths_to_symbols(&depth[64..], 64, &mut dist_bits);
        bits[64..128].copy_from_slice(&dist_bits);
    }
    let mut full = [0u8; NUM_COMMAND];
    full[..8].copy_from_slice(&depth[..8]);
    full[64..72].copy_from_slice(&depth[8..16]);
    full[128..136].copy_from_slice(&depth[16..24]);
    full[192..200].copy_from_slice(&depth[24..32]);
    full[384..392].copy_from_slice(&depth[32..40]);
    for i in 0..8 {
        full[128 + 8 * i] = depth[40 + i];
        full[256 + 8 * i] = depth[48 + i];
        full[448 + 8 * i] = depth[56 + i];
    }
    store_huffman_tree(&full, NUM_COMMAND, &mut s.tree, pos, storage);
    store_huffman_tree(&depth[64..], 64, &mut s.tree, pos, storage);
}

const NUM_COMMAND: usize = 704;

/// REQUIRES: insertlen < 6210
fn emit_insert_len(
    insertlen: usize,
    depth: &[u8],
    bits: &[u16],
    histo: &mut [u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    if insertlen < 6 {
        let code = insertlen + 40;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        histo[code] += 1;
    } else if insertlen < 130 {
        let tail = insertlen - 2;
        let nbits = log2_floor_nonzero(tail) - 1;
        let prefix = tail >> nbits;
        let inscode = ((nbits as usize) << 1) + prefix + 42;
        write_bits(
            depth[inscode] as usize,
            u64::from(bits[inscode]),
            pos,
            storage,
        );
        write_bits(
            nbits as usize,
            (tail - (prefix << nbits)) as u64,
            pos,
            storage,
        );
        histo[inscode] += 1;
    } else if insertlen < 2114 {
        let tail = insertlen - 66;
        let nbits = log2_floor_nonzero(tail);
        let code = nbits as usize + 50;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(
            nbits as usize,
            (tail - (1usize << nbits)) as u64,
            pos,
            storage,
        );
        histo[code] += 1;
    } else {
        write_bits(depth[61] as usize, u64::from(bits[61]), pos, storage);
        write_bits(12, (insertlen - 2114) as u64, pos, storage);
        histo[61] += 1;
    }
}

fn emit_long_insert_len(
    insertlen: usize,
    depth: &[u8],
    bits: &[u16],
    histo: &mut [u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    if insertlen < 22594 {
        write_bits(depth[62] as usize, u64::from(bits[62]), pos, storage);
        write_bits(14, (insertlen - 6210) as u64, pos, storage);
        histo[62] += 1;
    } else {
        write_bits(depth[63] as usize, u64::from(bits[63]), pos, storage);
        write_bits(24, (insertlen - 22594) as u64, pos, storage);
        histo[63] += 1;
    }
}

fn emit_copy_len(
    copylen: usize,
    depth: &[u8],
    bits: &[u16],
    histo: &mut [u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    if copylen < 10 {
        write_bits(
            depth[copylen + 14] as usize,
            u64::from(bits[copylen + 14]),
            pos,
            storage,
        );
        histo[copylen + 14] += 1;
    } else if copylen < 134 {
        let tail = copylen - 6;
        let nbits = log2_floor_nonzero(tail) - 1;
        let prefix = tail >> nbits;
        let code = ((nbits as usize) << 1) + prefix + 20;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(
            nbits as usize,
            (tail - (prefix << nbits)) as u64,
            pos,
            storage,
        );
        histo[code] += 1;
    } else if copylen < 2118 {
        let tail = copylen - 70;
        let nbits = log2_floor_nonzero(tail);
        let code = nbits as usize + 28;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(
            nbits as usize,
            (tail - (1usize << nbits)) as u64,
            pos,
            storage,
        );
        histo[code] += 1;
    } else {
        write_bits(depth[39] as usize, u64::from(bits[39]), pos, storage);
        write_bits(24, (copylen - 2118) as u64, pos, storage);
        histo[39] += 1;
    }
}

fn emit_copy_len_last_distance(
    copylen: usize,
    depth: &[u8],
    bits: &[u16],
    histo: &mut [u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    if copylen < 12 {
        write_bits(
            depth[copylen - 4] as usize,
            u64::from(bits[copylen - 4]),
            pos,
            storage,
        );
        histo[copylen - 4] += 1;
    } else if copylen < 72 {
        let tail = copylen - 8;
        let nbits = log2_floor_nonzero(tail) - 1;
        let prefix = tail >> nbits;
        let code = ((nbits as usize) << 1) + prefix + 4;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(
            nbits as usize,
            (tail - (prefix << nbits)) as u64,
            pos,
            storage,
        );
        histo[code] += 1;
    } else if copylen < 136 {
        let tail = copylen - 8;
        let code = (tail >> 5) + 30;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(5, (tail & 31) as u64, pos, storage);
        write_bits(depth[64] as usize, u64::from(bits[64]), pos, storage);
        histo[code] += 1;
        histo[64] += 1;
    } else if copylen < 2120 {
        let tail = copylen - 72;
        let nbits = log2_floor_nonzero(tail);
        let code = nbits as usize + 28;
        write_bits(depth[code] as usize, u64::from(bits[code]), pos, storage);
        write_bits(
            nbits as usize,
            (tail - (1usize << nbits)) as u64,
            pos,
            storage,
        );
        write_bits(depth[64] as usize, u64::from(bits[64]), pos, storage);
        histo[code] += 1;
        histo[64] += 1;
    } else {
        write_bits(depth[39] as usize, u64::from(bits[39]), pos, storage);
        write_bits(24, (copylen - 2120) as u64, pos, storage);
        write_bits(depth[64] as usize, u64::from(bits[64]), pos, storage);
        histo[39] += 1;
        histo[64] += 1;
    }
}

fn emit_distance(
    distance: usize,
    depth: &[u8],
    bits: &[u16],
    histo: &mut [u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    let d = distance + 3;
    let nbits = log2_floor_nonzero(d) - 1;
    let prefix = (d >> nbits) & 1;
    let offset = (2 + prefix) << nbits;
    let distcode = 2 * (nbits as usize - 1) + prefix + 80;
    write_bits(
        depth[distcode] as usize,
        u64::from(bits[distcode]),
        pos,
        storage,
    );
    write_bits(nbits as usize, (d - offset) as u64, pos, storage);
    histo[distcode] += 1;
}

fn emit_literals(
    input: &[u8],
    len: usize,
    depth: &[u8],
    bits: &[u16],
    pos: &mut usize,
    storage: &mut [u8],
) {
    for &lit in &input[..len] {
        write_bits(
            depth[lit as usize] as usize,
            u64::from(bits[lit as usize]),
            pos,
            storage,
        );
    }
}

/// A non-final meta-block header with a length of up to `1 << 24`.
pub fn store_meta_block_header(
    len: usize,
    is_uncompressed: bool,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut nibbles = 6usize;
    write_bits(1, 0, pos, storage);
    if len <= (1 << 16) {
        nibbles = 4;
    } else if len <= (1 << 20) {
        nibbles = 5;
    }
    write_bits(2, (nibbles - 4) as u64, pos, storage);
    write_bits(nibbles * 4, (len - 1) as u64, pos, storage);
    write_bits(1, u64::from(is_uncompressed), pos, storage);
}

fn update_bits(mut n_bits: usize, mut bits: u32, mut pos: usize, array: &mut [u8]) {
    while n_bits > 0 {
        let byte_pos = pos >> 3;
        let n_unchanged_bits = pos & 7;
        let n_changed_bits = n_bits.min(8 - n_unchanged_bits);
        let total_bits = n_unchanged_bits + n_changed_bits;
        let mask = (!((1u32 << total_bits) - 1)) | ((1u32 << n_unchanged_bits) - 1);
        let unchanged_bits = u32::from(array[byte_pos]) & mask;
        let changed_bits = bits & ((1u32 << n_changed_bits) - 1);
        array[byte_pos] = ((changed_bits << n_unchanged_bits) | unchanged_bits) as u8;
        n_bits -= n_changed_bits;
        bits >>= n_changed_bits;
        pos += n_changed_bits;
    }
}

/// Rewinds the writer to `new_pos`, clearing the bits above it in its byte.
pub fn rewind_bit_position(new_pos: usize, pos: &mut usize, storage: &mut [u8]) {
    let bitpos = new_pos & 7;
    let mask = (1usize << bitpos) - 1;
    storage[new_pos >> 3] &= mask as u8;
    *pos = new_pos;
}

fn should_merge_block(s: &mut OnePassArena, data: &[u8], len: usize) -> bool {
    const SAMPLE_RATE: usize = 43;
    let mut histo = [0u32; 256];
    let mut i = 0;
    while i < len {
        histo[data[i] as usize] += 1;
        i += SAMPLE_RATE;
    }
    let total = len.div_ceil(SAMPLE_RATE);
    let mut r = (fast_log2(total) + 0.5) * total as f64 + 200.0;
    for i in 0..256 {
        r -= histo[i] as f64 * (f64::from(s.lit_depth[i]) + fast_log2(histo[i] as usize));
    }
    r >= 0.0
}

const MIN_RATIO: usize = 980;

fn should_use_uncompressed_mode(
    metablock_start: usize,
    next_emit: usize,
    insertlen: usize,
    literal_ratio: usize,
) -> bool {
    let compressed = next_emit - metablock_start;
    if compressed * 50 > insertlen {
        false
    } else {
        literal_ratio > MIN_RATIO
    }
}

/// Replaces what was written since `storage_ix_start` with one uncompressed meta-block.
pub fn emit_uncompressed_meta_block(
    data: &[u8],
    begin: usize,
    end: usize,
    storage_ix_start: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let len = end - begin;
    rewind_bit_position(storage_ix_start, pos, storage);
    store_meta_block_header(len, true, pos, storage);
    *pos = (*pos + 7) & !7;
    let at = *pos >> 3;
    storage[at..at + len].copy_from_slice(&data[begin..end]);
    *pos += len << 3;
    storage[*pos >> 3] = 0;
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    EmitCommands,
    EmitRemainder,
    NextBlock,
}

#[allow(clippy::too_many_arguments)]
fn compress_fragment_fast_impl(
    s: &mut OnePassArena,
    data: &[u8],
    mut input_size: usize,
    is_last: bool,
    table: &mut [i32],
    table_bits: u32,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let mut next_emit = 0usize;
    let mut input = 0usize;
    let base_ip = 0usize;
    const FIRST_BLOCK_SIZE: usize = 3 << 15;
    const MERGE_BLOCK_SIZE: usize = 1 << 16;
    const INPUT_MARGIN_BYTES: usize = WINDOW_GAP;
    const MIN_MATCH_LEN: usize = 5;
    let mut metablock_start = input;
    let mut block_size = input_size.min(FIRST_BLOCK_SIZE);
    let mut total_block_size = block_size;
    let mut mlen_storage_ix = *pos + 3;
    let shift = 64 - table_bits;
    let mut ip;
    let mut ip_end = 0usize;
    store_meta_block_header(block_size, false, pos, storage);
    write_bits(13, 0, pos, storage);
    let mut literal_ratio =
        build_and_store_literal_prefix_code(s, &data[input..], block_size, pos, storage);
    {
        let mut i = 0;
        while i + 7 < s.cmd_code_numbits {
            write_bits(8, u64::from(s.cmd_code[i >> 3]), pos, storage);
            i += 8;
        }
    }
    write_bits(
        s.cmd_code_numbits & 7,
        u64::from(s.cmd_code[s.cmd_code_numbits >> 3]),
        pos,
        storage,
    );
    let mut state = State::EmitCommands;
    loop {
        match state {
            State::EmitCommands => {
                s.cmd_histo.copy_from_slice(&CMD_HISTO_SEED);
                ip = input;
                let mut last_distance: i64 = -1;
                ip_end = input + block_size;
                state = 'scan: {
                    if block_size >= INPUT_MARGIN_BYTES {
                        let len_limit =
                            (block_size - MIN_MATCH_LEN).min(input_size - INPUT_MARGIN_BYTES);
                        let ip_limit = input + len_limit;
                        ip += 1;
                        let mut next_hash = hash(data, ip, shift);
                        loop {
                            let mut skip = 32u32;
                            let mut next_ip = ip;
                            let mut candidate;
                            loop {
                                loop {
                                    let h = next_hash;
                                    let bytes_between_hash_lookups = skip >> 5;
                                    skip += 1;
                                    ip = next_ip;
                                    next_ip = ip + bytes_between_hash_lookups as usize;
                                    if next_ip > ip_limit {
                                        break 'scan State::EmitRemainder;
                                    }
                                    next_hash = hash(data, next_ip, shift);
                                    candidate = (ip as i64 - last_distance) as usize;
                                    if is_match(data, ip, candidate) && candidate < ip {
                                        table[h as usize] = (ip - base_ip) as i32;
                                        break;
                                    }
                                    candidate = base_ip + table[h as usize] as usize;
                                    table[h as usize] = (ip - base_ip) as i32;
                                    if is_match(data, ip, candidate) {
                                        break;
                                    }
                                }
                                if ip - candidate > MAX_DISTANCE {
                                    continue;
                                }
                                break;
                            }
                            {
                                let base = ip;
                                let matched = 5 + find_match_length_with_limit(
                                    &data[candidate + 5..],
                                    &data[ip + 5..],
                                    ip_end - ip - 5,
                                );
                                let distance = (base - candidate) as i64;
                                let insert = base - next_emit;
                                ip += matched;
                                if insert < 6210 {
                                    emit_insert_len(
                                        insert,
                                        &s.cmd_depth,
                                        &s.cmd_bits,
                                        &mut s.cmd_histo,
                                        pos,
                                        storage,
                                    );
                                } else if should_use_uncompressed_mode(
                                    metablock_start,
                                    next_emit,
                                    insert,
                                    literal_ratio,
                                ) {
                                    emit_uncompressed_meta_block(
                                        data,
                                        metablock_start,
                                        base,
                                        mlen_storage_ix - 3,
                                        pos,
                                        storage,
                                    );
                                    input_size -= base - input;
                                    input = base;
                                    next_emit = input;
                                    break 'scan State::NextBlock;
                                } else {
                                    emit_long_insert_len(
                                        insert,
                                        &s.cmd_depth,
                                        &s.cmd_bits,
                                        &mut s.cmd_histo,
                                        pos,
                                        storage,
                                    );
                                }
                                emit_literals(
                                    &data[next_emit..],
                                    insert,
                                    &s.lit_depth,
                                    &s.lit_bits,
                                    pos,
                                    storage,
                                );
                                if distance == last_distance {
                                    write_bits(
                                        s.cmd_depth[64] as usize,
                                        u64::from(s.cmd_bits[64]),
                                        pos,
                                        storage,
                                    );
                                    s.cmd_histo[64] += 1;
                                } else {
                                    emit_distance(
                                        distance as usize,
                                        &s.cmd_depth,
                                        &s.cmd_bits,
                                        &mut s.cmd_histo,
                                        pos,
                                        storage,
                                    );
                                    last_distance = distance;
                                }
                                emit_copy_len_last_distance(
                                    matched,
                                    &s.cmd_depth,
                                    &s.cmd_bits,
                                    &mut s.cmd_histo,
                                    pos,
                                    storage,
                                );
                                next_emit = ip;
                                if ip >= ip_limit {
                                    break 'scan State::EmitRemainder;
                                }
                                let input_bytes = load_u64(data, ip - 3);
                                let mut prev_hash = hash_bytes_at_offset(input_bytes, 0, shift);
                                let cur_hash = hash_bytes_at_offset(input_bytes, 3, shift);
                                table[prev_hash as usize] = (ip - base_ip - 3) as i32;
                                prev_hash = hash_bytes_at_offset(input_bytes, 1, shift);
                                table[prev_hash as usize] = (ip - base_ip - 2) as i32;
                                prev_hash = hash_bytes_at_offset(input_bytes, 2, shift);
                                table[prev_hash as usize] = (ip - base_ip - 1) as i32;
                                candidate = base_ip + table[cur_hash as usize] as usize;
                                table[cur_hash as usize] = (ip - base_ip) as i32;
                            }
                            while is_match(data, ip, candidate) {
                                let base = ip;
                                let matched = 5 + find_match_length_with_limit(
                                    &data[candidate + 5..],
                                    &data[ip + 5..],
                                    ip_end - ip - 5,
                                );
                                if ip - candidate > MAX_DISTANCE {
                                    break;
                                }
                                ip += matched;
                                last_distance = (base - candidate) as i64;
                                emit_copy_len(
                                    matched,
                                    &s.cmd_depth,
                                    &s.cmd_bits,
                                    &mut s.cmd_histo,
                                    pos,
                                    storage,
                                );
                                emit_distance(
                                    last_distance as usize,
                                    &s.cmd_depth,
                                    &s.cmd_bits,
                                    &mut s.cmd_histo,
                                    pos,
                                    storage,
                                );
                                next_emit = ip;
                                if ip >= ip_limit {
                                    break 'scan State::EmitRemainder;
                                }
                                let input_bytes = load_u64(data, ip - 3);
                                let mut prev_hash = hash_bytes_at_offset(input_bytes, 0, shift);
                                let cur_hash = hash_bytes_at_offset(input_bytes, 3, shift);
                                table[prev_hash as usize] = (ip - base_ip - 3) as i32;
                                prev_hash = hash_bytes_at_offset(input_bytes, 1, shift);
                                table[prev_hash as usize] = (ip - base_ip - 2) as i32;
                                prev_hash = hash_bytes_at_offset(input_bytes, 2, shift);
                                table[prev_hash as usize] = (ip - base_ip - 1) as i32;
                                candidate = base_ip + table[cur_hash as usize] as usize;
                                table[cur_hash as usize] = (ip - base_ip) as i32;
                            }
                            ip += 1;
                            next_hash = hash(data, ip, shift);
                        }
                    }
                    State::EmitRemainder
                };
            }
            State::EmitRemainder => {
                input += block_size;
                input_size -= block_size;
                block_size = input_size.min(MERGE_BLOCK_SIZE);
                if input_size > 0
                    && total_block_size + block_size <= (1 << 20)
                    && should_merge_block(s, &data[input..], block_size)
                {
                    total_block_size += block_size;
                    update_bits(20, (total_block_size - 1) as u32, mlen_storage_ix, storage);
                    state = State::EmitCommands;
                    continue;
                }
                if next_emit < ip_end {
                    let insert = ip_end - next_emit;
                    if insert < 6210 {
                        emit_insert_len(
                            insert,
                            &s.cmd_depth,
                            &s.cmd_bits,
                            &mut s.cmd_histo,
                            pos,
                            storage,
                        );
                        emit_literals(
                            &data[next_emit..],
                            insert,
                            &s.lit_depth,
                            &s.lit_bits,
                            pos,
                            storage,
                        );
                    } else if should_use_uncompressed_mode(
                        metablock_start,
                        next_emit,
                        insert,
                        literal_ratio,
                    ) {
                        emit_uncompressed_meta_block(
                            data,
                            metablock_start,
                            ip_end,
                            mlen_storage_ix - 3,
                            pos,
                            storage,
                        );
                    } else {
                        emit_long_insert_len(
                            insert,
                            &s.cmd_depth,
                            &s.cmd_bits,
                            &mut s.cmd_histo,
                            pos,
                            storage,
                        );
                        emit_literals(
                            &data[next_emit..],
                            insert,
                            &s.lit_depth,
                            &s.lit_bits,
                            pos,
                            storage,
                        );
                    }
                }
                next_emit = ip_end;
                state = State::NextBlock;
            }
            State::NextBlock => {
                if input_size > 0 {
                    metablock_start = input;
                    block_size = input_size.min(FIRST_BLOCK_SIZE);
                    total_block_size = block_size;
                    mlen_storage_ix = *pos + 3;
                    store_meta_block_header(block_size, false, pos, storage);
                    write_bits(13, 0, pos, storage);
                    literal_ratio = build_and_store_literal_prefix_code(
                        s,
                        &data[input..],
                        block_size,
                        pos,
                        storage,
                    );
                    build_and_store_command_prefix_code(s, pos, storage);
                    state = State::EmitCommands;
                    continue;
                }
                if !is_last {
                    s.cmd_code[0] = 0;
                    let mut numbits = 0usize;
                    let mut code = [0u8; 512];
                    build_and_store_command_prefix_code(s, &mut numbits, &mut code);
                    s.cmd_code = code;
                    s.cmd_code_numbits = numbits;
                }
                return;
            }
        }
    }
}

/// Compresses `input` (a fragment of at most the window size) as meta-blocks at quality 0.
pub fn compress_fragment_fast(
    s: &mut OnePassArena,
    input: &[u8],
    input_size: usize,
    is_last: bool,
    table: &mut [i32],
    table_size: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let initial_storage_ix = *pos;
    let table_bits = log2_floor_nonzero(table_size);
    if input_size == 0 {
        write_bits(1, 1, pos, storage);
        write_bits(1, 1, pos, storage);
        *pos = (*pos + 7) & !7;
        return;
    }
    compress_fragment_fast_impl(
        s, input, input_size, is_last, table, table_bits, pos, storage,
    );
    if *pos - initial_storage_ix > 31 + (input_size << 3) {
        emit_uncompressed_meta_block(input, 0, input_size, initial_storage_ix, pos, storage);
    }
    if is_last {
        write_bits(1, 1, pos, storage);
        write_bits(1, 1, pos, storage);
        *pos = (*pos + 7) & !7;
    }
}
