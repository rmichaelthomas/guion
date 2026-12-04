//! The two-pass encoder of quality 1: commands first, then prefix codes from their statistics.

use super::super::enc_tables_gen::*;
use super::bit_cost::bits_entropy;
use super::bit_stream::{build_and_store_huffman_tree_fast, store_huffman_tree};
use super::entropy::*;
use super::fragment::{rewind_bit_position, store_meta_block_header};
use super::util::*;

const HASH_MUL32: u32 = 0x1E35_A7BD;
const MAX_DISTANCE: usize = (1 << 18) - 16;
const WINDOW_GAP: usize = 16;
pub const BLOCK_SIZE: usize = 1 << 17;

pub struct TwoPassArena {
    cmd_histo: [u32; 128],
    cmd_depth: [u8; 128],
    cmd_bits: [u16; 128],
    lit_histo: [u32; 256],
    lit_depth: [u8; 256],
    lit_bits: [u16; 256],
    tree: Vec<HuffmanTree>,
}

impl TwoPassArena {
    pub fn new() -> Self {
        TwoPassArena {
            cmd_histo: [0; 128],
            cmd_depth: [0; 128],
            cmd_bits: [0; 128],
            lit_histo: [0; 256],
            lit_depth: [0; 256],
            lit_bits: [0; 256],
            tree: vec![HuffmanTree::default(); 2 * 704 + 1],
        }
    }
}

impl Default for TwoPassArena {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(always)]
fn hash(data: &[u8], p: usize, shift: u32, length: usize) -> u32 {
    let h = (load_u64(data, p) << ((8 - length) * 8)).wrapping_mul(u64::from(HASH_MUL32));
    (h >> shift) as u32
}

#[inline(always)]
fn hash_at(v: u64, offset: usize, shift: u32, length: usize) -> u32 {
    let h = ((v >> (8 * offset)) << ((8 - length) * 8)).wrapping_mul(u64::from(HASH_MUL32));
    (h >> shift) as u32
}

#[inline(always)]
fn is_match(data: &[u8], p1: usize, p2: usize, length: usize) -> bool {
    if load_u32(data, p1) == load_u32(data, p2) {
        if length == 4 {
            return true;
        }
        return data[p1 + 4] == data[p2 + 4] && data[p1 + 5] == data[p2 + 5];
    }
    false
}

fn build_and_store_command_prefix_code(s: &mut TwoPassArena, pos: &mut usize, storage: &mut [u8]) {
    let mut tmp_depth = [0u8; 704];
    let mut tmp_bits = [0u16; 64];
    {
        let histo = s.cmd_histo;
        create_huffman_tree(&histo[..64], 64, 15, &mut s.tree, &mut s.cmd_depth[..64]);
        create_huffman_tree(&histo[64..], 64, 14, &mut s.tree, &mut s.cmd_depth[64..]);
    }
    let d = s.cmd_depth;
    tmp_depth[..24].copy_from_slice(&d[24..48]);
    tmp_depth[24..32].copy_from_slice(&d[0..8]);
    tmp_depth[32..40].copy_from_slice(&d[48..56]);
    tmp_depth[40..48].copy_from_slice(&d[8..16]);
    tmp_depth[48..56].copy_from_slice(&d[56..64]);
    tmp_depth[56..64].copy_from_slice(&d[16..24]);
    convert_bit_depths_to_symbols(&tmp_depth, 64, &mut tmp_bits);
    let b = &mut s.cmd_bits;
    b[0..8].copy_from_slice(&tmp_bits[24..32]);
    b[8..16].copy_from_slice(&tmp_bits[40..48]);
    b[16..24].copy_from_slice(&tmp_bits[56..64]);
    b[24..48].copy_from_slice(&tmp_bits[0..24]);
    b[48..56].copy_from_slice(&tmp_bits[32..40]);
    b[56..64].copy_from_slice(&tmp_bits[48..56]);
    let mut dist_bits = [0u16; 64];
    convert_bit_depths_to_symbols(&d[64..], 64, &mut dist_bits);
    b[64..128].copy_from_slice(&dist_bits);
    let mut full = [0u8; 704];
    full[0..8].copy_from_slice(&d[24..32]);
    full[64..72].copy_from_slice(&d[32..40]);
    full[128..136].copy_from_slice(&d[40..48]);
    full[192..200].copy_from_slice(&d[48..56]);
    full[384..392].copy_from_slice(&d[56..64]);
    for i in 0..8 {
        full[128 + 8 * i] = d[i];
        full[256 + 8 * i] = d[8 + i];
        full[448 + 8 * i] = d[16 + i];
    }
    store_huffman_tree(&full, 704, &mut s.tree, pos, storage);
    store_huffman_tree(&d[64..], 64, &mut s.tree, pos, storage);
}

fn emit_insert_len(insertlen: u32, commands: &mut Vec<u32>) {
    let v = if insertlen < 6 {
        insertlen
    } else if insertlen < 130 {
        let tail = insertlen - 2;
        let nbits = log2_floor_nonzero(tail as usize) - 1;
        let prefix = tail >> nbits;
        let inscode = (nbits << 1) + prefix + 2;
        let extra = tail - (prefix << nbits);
        inscode | (extra << 8)
    } else if insertlen < 2114 {
        let tail = insertlen - 66;
        let nbits = log2_floor_nonzero(tail as usize);
        let code = nbits + 10;
        let extra = tail - (1 << nbits);
        code | (extra << 8)
    } else if insertlen < 6210 {
        21 | ((insertlen - 2114) << 8)
    } else if insertlen < 22594 {
        22 | ((insertlen - 6210) << 8)
    } else {
        23 | ((insertlen - 22594) << 8)
    };
    commands.push(v);
}

fn emit_copy_len(copylen: usize, commands: &mut Vec<u32>) {
    let v = if copylen < 10 {
        (copylen + 38) as u32
    } else if copylen < 134 {
        let tail = copylen - 6;
        let nbits = log2_floor_nonzero(tail) as usize - 1;
        let prefix = tail >> nbits;
        let code = (nbits << 1) + prefix + 44;
        let extra = tail - (prefix << nbits);
        (code | (extra << 8)) as u32
    } else if copylen < 2118 {
        let tail = copylen - 70;
        let nbits = log2_floor_nonzero(tail) as usize;
        let code = nbits + 52;
        let extra = tail - (1 << nbits);
        (code | (extra << 8)) as u32
    } else {
        (63 | ((copylen - 2118) << 8)) as u32
    };
    commands.push(v);
}

fn emit_copy_len_last_distance(copylen: usize, commands: &mut Vec<u32>) {
    if copylen < 12 {
        commands.push((copylen + 20) as u32);
    } else if copylen < 72 {
        let tail = copylen - 8;
        let nbits = log2_floor_nonzero(tail) as usize - 1;
        let prefix = tail >> nbits;
        let code = (nbits << 1) + prefix + 28;
        let extra = tail - (prefix << nbits);
        commands.push((code | (extra << 8)) as u32);
    } else if copylen < 136 {
        let tail = copylen - 8;
        let code = (tail >> 5) + 54;
        let extra = tail & 31;
        commands.push((code | (extra << 8)) as u32);
        commands.push(64);
    } else if copylen < 2120 {
        let tail = copylen - 72;
        let nbits = log2_floor_nonzero(tail) as usize;
        let code = nbits + 52;
        let extra = tail - (1 << nbits);
        commands.push((code | (extra << 8)) as u32);
        commands.push(64);
    } else {
        commands.push((63 | ((copylen - 2120) << 8)) as u32);
        commands.push(64);
    }
}

fn emit_distance(distance: u32, commands: &mut Vec<u32>) {
    let d = distance + 3;
    let nbits = log2_floor_nonzero(d as usize) - 1;
    let prefix = (d >> nbits) & 1;
    let offset = (2 + prefix) << nbits;
    let distcode = 2 * (nbits - 1) + prefix + 80;
    let extra = d - offset;
    commands.push(distcode | (extra << 8));
}

fn update_table(
    data: &[u8],
    ip: usize,
    base_ip: usize,
    table: &mut [i32],
    shift: u32,
    min_match: usize,
    first: bool,
) -> usize {
    let cur_hash;
    if min_match == 4 {
        let v = load_u64(data, ip - 3);
        cur_hash = hash_at(v, 3, shift, min_match);
        let mut p = hash_at(v, 0, shift, min_match);
        table[p as usize] = (ip - base_ip - 3) as i32;
        p = hash_at(v, 1, shift, min_match);
        table[p as usize] = (ip - base_ip - 2) as i32;
        // The reference uses offset 0 here in the first block and offset 2 in the loop.
        p = hash_at(v, if first { 0 } else { 2 }, shift, min_match);
        table[p as usize] = (ip - base_ip - 1) as i32;
    } else {
        let v = load_u64(data, ip - 5);
        let mut p = hash_at(v, 0, shift, min_match);
        table[p as usize] = (ip - base_ip - 5) as i32;
        p = hash_at(v, 1, shift, min_match);
        table[p as usize] = (ip - base_ip - 4) as i32;
        p = hash_at(v, 2, shift, min_match);
        table[p as usize] = (ip - base_ip - 3) as i32;
        let v = load_u64(data, ip - 2);
        cur_hash = hash_at(v, 2, shift, min_match);
        p = hash_at(v, 0, shift, min_match);
        table[p as usize] = (ip - base_ip - 2) as i32;
        p = hash_at(v, 1, shift, min_match);
        table[p as usize] = (ip - base_ip - 1) as i32;
    }
    cur_hash as usize
}

#[allow(clippy::too_many_arguments)]
fn create_commands(
    data: &[u8],
    input: usize,
    block_size: usize,
    input_size: usize,
    base_ip: usize,
    table: &mut [i32],
    table_bits: u32,
    min_match: usize,
    literals: &mut Vec<u8>,
    commands: &mut Vec<u32>,
) {
    let mut ip = input;
    let shift = 64 - table_bits;
    let ip_end = input + block_size;
    let mut next_emit = input;
    let mut last_distance: i64 = -1;
    'outer: {
        if block_size >= WINDOW_GAP {
            let len_limit = (block_size - min_match).min(input_size - WINDOW_GAP);
            let ip_limit = input + len_limit;
            ip += 1;
            let mut next_hash = hash(data, ip, shift, min_match);
            loop {
                let mut skip = 32u32;
                let mut next_ip = ip;
                let mut candidate;
                loop {
                    loop {
                        let h = next_hash;
                        let step = skip >> 5;
                        skip += 1;
                        ip = next_ip;
                        next_ip = ip + step as usize;
                        if next_ip > ip_limit {
                            break 'outer;
                        }
                        next_hash = hash(data, next_ip, shift, min_match);
                        candidate = (ip as i64 - last_distance) as usize;
                        if is_match(data, ip, candidate, min_match) && candidate < ip {
                            table[h as usize] = (ip - base_ip) as i32;
                            break;
                        }
                        candidate = base_ip + table[h as usize] as usize;
                        table[h as usize] = (ip - base_ip) as i32;
                        if is_match(data, ip, candidate, min_match) {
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
                    let matched = min_match
                        + find_match_length_with_limit(
                            &data[candidate + min_match..],
                            &data[ip + min_match..],
                            ip_end - ip - min_match,
                        );
                    let distance = (base - candidate) as i64;
                    let insert = base - next_emit;
                    ip += matched;
                    emit_insert_len(insert as u32, commands);
                    literals.extend_from_slice(&data[next_emit..next_emit + insert]);
                    if distance == last_distance {
                        commands.push(64);
                    } else {
                        emit_distance(distance as u32, commands);
                        last_distance = distance;
                    }
                    emit_copy_len_last_distance(matched, commands);
                    next_emit = ip;
                    if ip >= ip_limit {
                        break 'outer;
                    }
                    let cur = update_table(data, ip, base_ip, table, shift, min_match, true);
                    candidate = base_ip + table[cur] as usize;
                    table[cur] = (ip - base_ip) as i32;
                }
                while ip - candidate <= MAX_DISTANCE && is_match(data, ip, candidate, min_match) {
                    let base = ip;
                    let matched = min_match
                        + find_match_length_with_limit(
                            &data[candidate + min_match..],
                            &data[ip + min_match..],
                            ip_end - ip - min_match,
                        );
                    ip += matched;
                    last_distance = (base - candidate) as i64;
                    emit_copy_len(matched, commands);
                    emit_distance(last_distance as u32, commands);
                    next_emit = ip;
                    if ip >= ip_limit {
                        break 'outer;
                    }
                    let cur = update_table(data, ip, base_ip, table, shift, min_match, false);
                    candidate = base_ip + table[cur] as usize;
                    table[cur] = (ip - base_ip) as i32;
                }
                ip += 1;
                next_hash = hash(data, ip, shift, min_match);
            }
        }
    }
    if next_emit < ip_end {
        let insert = ip_end - next_emit;
        emit_insert_len(insert as u32, commands);
        literals.extend_from_slice(&data[next_emit..ip_end]);
    }
}

const INSERT_OFFSET: [u32; 24] = [
    0, 1, 2, 3, 4, 5, 6, 8, 10, 14, 18, 26, 34, 50, 66, 98, 130, 194, 322, 578, 1090, 2114, 6210,
    22594,
];

fn store_commands(
    s: &mut TwoPassArena,
    literals: &[u8],
    commands: &[u32],
    pos: &mut usize,
    storage: &mut [u8],
) {
    s.lit_histo = [0; 256];
    s.cmd_depth = [0; 128];
    s.cmd_bits = [0; 128];
    s.cmd_histo = [0; 128];
    for &l in literals {
        s.lit_histo[l as usize] += 1;
    }
    build_and_store_huffman_tree_fast(
        &mut s.tree,
        &s.lit_histo,
        literals.len(),
        8,
        &mut s.lit_depth,
        &mut s.lit_bits,
        pos,
        storage,
    );
    for &c in commands {
        s.cmd_histo[(c & 0xFF) as usize] += 1;
    }
    s.cmd_histo[1] += 1;
    s.cmd_histo[2] += 1;
    s.cmd_histo[64] += 1;
    s.cmd_histo[84] += 1;
    build_and_store_command_prefix_code(s, pos, storage);
    let mut li = 0usize;
    for &cmd in commands {
        let code = (cmd & 0xFF) as usize;
        let extra = cmd >> 8;
        write_bits(
            s.cmd_depth[code] as usize,
            u64::from(s.cmd_bits[code]),
            pos,
            storage,
        );
        write_bits(
            TWO_PASS_NUM_EXTRA_BITS[code] as usize,
            u64::from(extra),
            pos,
            storage,
        );
        if code < 24 {
            let insert = INSERT_OFFSET[code] + extra;
            for _ in 0..insert {
                let lit = literals[li] as usize;
                write_bits(
                    s.lit_depth[lit] as usize,
                    u64::from(s.lit_bits[lit]),
                    pos,
                    storage,
                );
                li += 1;
            }
        }
    }
}

fn should_compress(
    s: &mut TwoPassArena,
    input: &[u8],
    input_size: usize,
    num_literals: usize,
) -> bool {
    const MIN_RATIO: f64 = 0.98;
    const SAMPLE_RATE: usize = 43;
    let corpus_size = input_size as f64;
    if (num_literals as f64) < MIN_RATIO * corpus_size {
        true
    } else {
        let max_total_bit_cost = corpus_size * 8.0 * MIN_RATIO / SAMPLE_RATE as f64;
        s.lit_histo = [0; 256];
        let mut i = 0;
        while i < input_size {
            s.lit_histo[input[i] as usize] += 1;
            i += SAMPLE_RATE;
        }
        bits_entropy(&s.lit_histo) < max_total_bit_cost
    }
}

fn emit_uncompressed_meta_block(
    input: &[u8],
    input_size: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    store_meta_block_header(input_size, true, pos, storage);
    *pos = (*pos + 7) & !7;
    let at = *pos >> 3;
    storage[at..at + input_size].copy_from_slice(&input[..input_size]);
    *pos += input_size << 3;
    storage[*pos >> 3] = 0;
}

/// Compresses `input` at quality 1 into `storage` at bit `pos`.
pub fn compress_fragment_two_pass(
    s: &mut TwoPassArena,
    input: &[u8],
    input_size: usize,
    is_last: bool,
    command_buf: &mut Vec<u32>,
    literal_buf: &mut Vec<u8>,
    table: &mut [i32],
    table_size: usize,
    pos: &mut usize,
    storage: &mut [u8],
) {
    let initial = *pos;
    let table_bits = log2_floor_nonzero(table_size);
    let min_match = if table_bits <= 15 { 4 } else { 6 };
    let mut off = 0usize;
    let mut remaining = input_size;
    while remaining > 0 {
        let block_size = remaining.min(BLOCK_SIZE);
        command_buf.clear();
        literal_buf.clear();
        create_commands(
            input,
            off,
            block_size,
            remaining,
            0,
            table,
            table_bits,
            min_match,
            literal_buf,
            command_buf,
        );
        let num_literals = literal_buf.len();
        if should_compress(s, &input[off..], block_size, num_literals) {
            store_meta_block_header(block_size, false, pos, storage);
            write_bits(13, 0, pos, storage);
            store_commands(s, literal_buf, command_buf, pos, storage);
        } else {
            emit_uncompressed_meta_block(&input[off..], block_size, pos, storage);
        }
        off += block_size;
        remaining -= block_size;
    }
    if *pos - initial > 31 + (input_size << 3) {
        rewind_bit_position(initial, pos, storage);
        emit_uncompressed_meta_block(input, input_size, pos, storage);
    }
    if is_last {
        write_bits(1, 1, pos, storage);
        write_bits(1, 1, pos, storage);
        *pos = (*pos + 7) & !7;
    }
}
