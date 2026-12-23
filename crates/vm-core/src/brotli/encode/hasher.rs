//! The hash tables that find backward references.

use super::static_dict::*;
use super::util::*;

const HASH_MUL32: u32 = 0x1E35_A7BD;
const HASH_MUL64: u64 = 0x1FE3_5A7B_D357_9BD3;
const WINDOW_GAP: usize = 16;
pub const MAX_TREE_COMP_LENGTH: usize = 128;
const MAX_TREE_SEARCH_DEPTH: usize = 64;

/// How the encoder picked the hasher.
#[derive(Clone, Copy, Debug)]
pub struct HasherParams {
    pub kind: u32,
    pub bucket_bits: u32,
    pub block_bits: u32,
    pub num_last_distances_to_check: u32,
}

#[derive(Clone, Copy, Default)]
pub struct BackwardMatch {
    pub distance: u32,
    pub length_and_code: u32,
}

impl BackwardMatch {
    pub fn new(dist: usize, len: usize) -> Self {
        BackwardMatch {
            distance: dist as u32,
            length_and_code: (len << 5) as u32,
        }
    }
    pub fn dictionary(dist: usize, len: usize, len_code: usize) -> Self {
        BackwardMatch {
            distance: dist as u32,
            length_and_code: ((len << 5) | if len == len_code { 0 } else { len_code }) as u32,
        }
    }
    #[inline(always)]
    pub fn length(&self) -> usize {
        (self.length_and_code >> 5) as usize
    }
    #[inline(always)]
    pub fn length_code(&self) -> usize {
        let code = (self.length_and_code & 31) as usize;
        if code != 0 {
            code
        } else {
            self.length()
        }
    }
}

pub fn prepare_distance_cache(distance_cache: &mut [i32], num_distances: usize) {
    if num_distances > 4 {
        let last_distance = distance_cache[0];
        distance_cache[4] = last_distance - 1;
        distance_cache[5] = last_distance + 1;
        distance_cache[6] = last_distance - 2;
        distance_cache[7] = last_distance + 2;
        distance_cache[8] = last_distance - 3;
        distance_cache[9] = last_distance + 3;
        if num_distances > 10 {
            let next_last_distance = distance_cache[1];
            distance_cache[10] = next_last_distance - 1;
            distance_cache[11] = next_last_distance + 1;
            distance_cache[12] = next_last_distance - 2;
            distance_cache[13] = next_last_distance + 2;
            distance_cache[14] = next_last_distance - 3;
            distance_cache[15] = next_last_distance + 3;
        }
    }
}

/// The arguments of a longest-match search.
pub struct Search<'a> {
    pub data: &'a [u8],
    pub ring_buffer_mask: usize,
    pub distance_cache: &'a [i32],
    pub cur_ix: usize,
    pub max_length: usize,
    pub max_backward: usize,
    pub dictionary_distance: usize,
    pub max_distance: usize,
}

// ---------------------------------------------------------------------------------------------
// H2, H3, H4, H54: a table of the latest position per hash of the next bytes.

pub struct Quick {
    bucket_bits: u32,
    sweep_bits: u32,
    hash_len: u32,
    use_dictionary: bool,
    buckets: Vec<u32>,
}

impl Quick {
    fn new(bucket_bits: u32, sweep_bits: u32, hash_len: u32, use_dictionary: bool) -> Self {
        Quick {
            bucket_bits,
            sweep_bits,
            hash_len,
            use_dictionary,
            buckets: vec![0; 1 << bucket_bits],
        }
    }

    #[inline(always)]
    fn hash_bytes(&self, data: &[u8], at: usize) -> usize {
        let h = (load_u64(data, at) << (64 - 8 * self.hash_len)).wrapping_mul(HASH_MUL64);
        (h >> (64 - self.bucket_bits)) as usize
    }

    #[inline(always)]
    fn store(&mut self, data: &[u8], mask: usize, ix: usize) {
        let key = self.hash_bytes(data, ix & mask);
        if self.sweep_bits == 0 {
            self.buckets[key] = ix as u32;
        } else {
            let off = ix & (((1usize << self.sweep_bits) - 1) << 3);
            self.buckets[(key + off) & ((1 << self.bucket_bits) - 1)] = ix as u32;
        }
    }

    fn find_longest_match(
        &mut self,
        stats: &mut SearchStats,
        s: &Search,
        out: &mut HasherSearchResult,
    ) {
        let data = s.data;
        let sweep = 1usize << self.sweep_bits;
        let sweep_mask = (sweep - 1) << 3;
        let bucket_mask = (1usize << self.bucket_bits) - 1;
        let best_len_in = out.len;
        let cur_ix_masked = s.cur_ix & s.ring_buffer_mask;
        let mut compare_char = data[cur_ix_masked + best_len_in];
        let key = self.hash_bytes(data, cur_ix_masked);
        let min_score = out.score;
        let mut best_score = out.score;
        let mut best_len = best_len_in;
        let cached_backward = s.distance_cache[0] as usize;
        let mut prev_ix = s.cur_ix.wrapping_sub(cached_backward);
        out.len_code_delta = 0;
        if prev_ix < s.cur_ix {
            prev_ix &= s.ring_buffer_mask;
            if compare_char == data[prev_ix + best_len] {
                let len = find_match_length_with_limit(
                    &data[prev_ix..],
                    &data[cur_ix_masked..],
                    s.max_length,
                );
                if len >= 4 {
                    let score = backward_reference_score_using_last_distance(len);
                    if best_score < score {
                        out.len = len;
                        out.distance = cached_backward;
                        out.score = score;
                        if sweep == 1 {
                            self.buckets[key] = s.cur_ix as u32;
                            return;
                        } else {
                            best_len = len;
                            best_score = score;
                            compare_char = data[cur_ix_masked + len];
                        }
                    }
                }
            }
        }
        let mut key_out = 0usize;
        if sweep == 1 {
            prev_ix = self.buckets[key] as usize;
            self.buckets[key] = s.cur_ix as u32;
            let backward = s.cur_ix.wrapping_sub(prev_ix);
            prev_ix &= s.ring_buffer_mask;
            if compare_char != data[prev_ix + best_len_in] {
                return;
            }
            if backward == 0 || backward > s.max_backward {
                return;
            }
            let len = find_match_length_with_limit(
                &data[prev_ix..],
                &data[cur_ix_masked..],
                s.max_length,
            );
            if len >= 4 {
                let score = backward_reference_score(len, backward);
                if best_score < score {
                    out.len = len;
                    out.distance = backward;
                    out.score = score;
                    return;
                }
            }
        } else {
            let mut keys = [0usize; 8];
            for i in 0..sweep {
                keys[i] = (key + (i << 3)) & bucket_mask;
            }
            key_out = keys[(s.cur_ix & sweep_mask) >> 3];
            for i in 0..sweep {
                prev_ix = self.buckets[keys[i]] as usize;
                let backward = s.cur_ix.wrapping_sub(prev_ix);
                prev_ix &= s.ring_buffer_mask;
                if compare_char != data[prev_ix + best_len] {
                    continue;
                }
                if backward == 0 || backward > s.max_backward {
                    continue;
                }
                let len = find_match_length_with_limit(
                    &data[prev_ix..],
                    &data[cur_ix_masked..],
                    s.max_length,
                );
                if len >= 4 {
                    let score = backward_reference_score(len, backward);
                    if best_score < score {
                        best_len = len;
                        out.len = len;
                        compare_char = data[cur_ix_masked + len];
                        best_score = score;
                        out.score = score;
                        out.distance = backward;
                    }
                }
            }
        }
        if self.use_dictionary && min_score == out.score {
            search_in_static_dictionary(
                stats,
                &data[cur_ix_masked..],
                s.max_length,
                s.dictionary_distance,
                s.max_distance,
                out,
                true,
            );
        }
        if sweep != 1 {
            self.buckets[key_out] = s.cur_ix as u32;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// H5 and H6: per hash, a small ring of the latest positions.

pub struct Longest {
    wide: bool,
    bucket_bits: u32,
    block_size: usize,
    block_mask: usize,
    block_bits: u32,
    num_last_distances_to_check: usize,
    num: Vec<u16>,
    buckets: Vec<u32>,
}

impl Longest {
    fn new(wide: bool, p: &HasherParams) -> Self {
        let bucket_size = 1usize << p.bucket_bits;
        let block_size = 1usize << p.block_bits;
        Longest {
            wide,
            bucket_bits: p.bucket_bits,
            block_size,
            block_mask: block_size - 1,
            block_bits: p.block_bits,
            num_last_distances_to_check: p.num_last_distances_to_check as usize,
            num: vec![0; bucket_size],
            buckets: vec![0; bucket_size * block_size],
        }
    }

    #[inline(always)]
    fn hash_bytes(&self, data: &[u8], at: usize) -> usize {
        if self.wide {
            let hash_mul = HASH_MUL64 << (64 - 5 * 8);
            (load_u64(data, at).wrapping_mul(hash_mul) >> (64 - 15)) as usize
        } else {
            (load_u32(data, at).wrapping_mul(HASH_MUL32) >> (32 - self.bucket_bits)) as usize
        }
    }

    #[inline(always)]
    fn store(&mut self, data: &[u8], mask: usize, ix: usize) {
        let key = self.hash_bytes(data, ix & mask);
        let minor_ix = self.num[key] as usize & self.block_mask;
        let offset = minor_ix + (key << self.block_bits);
        self.num[key] = self.num[key].wrapping_add(1);
        self.buckets[offset] = ix as u32;
    }

    fn find_longest_match(
        &mut self,
        stats: &mut SearchStats,
        s: &Search,
        out: &mut HasherSearchResult,
    ) {
        let data = s.data;
        let mask = s.ring_buffer_mask;
        let cur_ix_masked = s.cur_ix & mask;
        let min_score = out.score;
        let mut best_score = out.score;
        let mut best_len = out.len;
        let key = self.hash_bytes(data, cur_ix_masked);
        let bucket_base = key << self.block_bits;
        out.len = 0;
        out.len_code_delta = 0;
        for i in 0..self.num_last_distances_to_check {
            let backward = s.distance_cache[i] as usize;
            let mut prev_ix = s.cur_ix.wrapping_sub(backward);
            if prev_ix >= s.cur_ix {
                continue;
            }
            if backward > s.max_backward {
                continue;
            }
            prev_ix &= mask;
            if cur_ix_masked + best_len > mask {
                break;
            }
            if prev_ix + best_len > mask
                || data[cur_ix_masked + best_len] != data[prev_ix + best_len]
            {
                continue;
            }
            let len = find_match_length_with_limit(
                &data[prev_ix..],
                &data[cur_ix_masked..],
                s.max_length,
            );
            if len >= 3 || (len == 2 && i < 2) {
                let mut score = backward_reference_score_using_last_distance(len);
                if best_score < score {
                    if i != 0 {
                        score -= backward_reference_penalty_using_last_distance(i);
                    }
                    if best_score < score {
                        best_score = score;
                        best_len = len;
                        out.len = best_len;
                        out.distance = backward;
                        out.score = best_score;
                    }
                }
            }
        }
        if best_len < 3 {
            best_len = 3;
        }
        {
            let num = self.num[key] as usize;
            let down = if num > self.block_size {
                num - self.block_size
            } else {
                0
            };
            let mut i = num;
            if self.wide {
                let first4 = load_u32(data, cur_ix_masked);
                let max_length_m4 = s.max_length.wrapping_sub(4);
                while i > down {
                    i -= 1;
                    let mut prev_ix = self.buckets[bucket_base + (i & self.block_mask)] as usize;
                    let backward = s.cur_ix.wrapping_sub(prev_ix);
                    if backward > s.max_backward {
                        break;
                    }
                    prev_ix &= mask;
                    if cur_ix_masked + best_len > mask {
                        break;
                    }
                    if prev_ix + best_len > mask
                        || load_u32(data, cur_ix_masked + best_len - 3)
                            != load_u32(data, prev_ix + best_len - 3)
                    {
                        continue;
                    }
                    if first4 != load_u32(data, prev_ix) {
                        continue;
                    }
                    let len = find_match_length_with_limit(
                        &data[prev_ix + 4..],
                        &data[cur_ix_masked + 4..],
                        max_length_m4,
                    ) + 4;
                    let score = backward_reference_score(len, backward);
                    if best_score < score {
                        best_score = score;
                        best_len = len;
                        out.len = best_len;
                        out.distance = backward;
                        out.score = best_score;
                    }
                }
            } else {
                while i > down {
                    i -= 1;
                    let mut prev_ix = self.buckets[bucket_base + (i & self.block_mask)] as usize;
                    let backward = s.cur_ix.wrapping_sub(prev_ix);
                    if backward > s.max_backward {
                        break;
                    }
                    prev_ix &= mask;
                    if cur_ix_masked + best_len > mask {
                        break;
                    }
                    if prev_ix + best_len > mask
                        || load_u32(data, cur_ix_masked + best_len - 3)
                            != load_u32(data, prev_ix + best_len - 3)
                    {
                        continue;
                    }
                    let len = find_match_length_with_limit(
                        &data[prev_ix..],
                        &data[cur_ix_masked..],
                        s.max_length,
                    );
                    if len >= 4 {
                        let score = backward_reference_score(len, backward);
                        if best_score < score {
                            best_score = score;
                            best_len = len;
                            out.len = best_len;
                            out.distance = backward;
                            out.score = best_score;
                        }
                    }
                }
            }
            self.buckets[bucket_base + (self.num[key] as usize & self.block_mask)] =
                s.cur_ix as u32;
            self.num[key] = self.num[key].wrapping_add(1);
        }
        if min_score == out.score {
            search_in_static_dictionary(
                stats,
                &data[cur_ix_masked..],
                s.max_length,
                s.dictionary_distance,
                s.max_distance,
                out,
                false,
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// H40, H41, H42: chains of positions per hash, forgetting the oldest.

#[derive(Clone, Copy, Default)]
struct Slot {
    delta: u16,
    next: u16,
}

pub struct Forgetful {
    num_banks: usize,
    bank_bits: u32,
    num_last_distances_to_check: usize,
    max_hops: usize,
    addr: Vec<u32>,
    head: Vec<u16>,
    tiny_hash: Vec<u8>,
    banks: Vec<Slot>,
    free_slot_idx: Vec<u16>,
}

const FORGETFUL_BUCKET_BITS: u32 = 15;

impl Forgetful {
    fn new(
        num_banks: usize,
        bank_bits: u32,
        num_last_distances_to_check: usize,
        quality: i32,
    ) -> Self {
        Forgetful {
            num_banks,
            bank_bits,
            num_last_distances_to_check,
            max_hops: (if quality > 6 { 7usize } else { 8usize }) << (quality - 4),
            addr: vec![0xCCCC_CCCC; 1 << FORGETFUL_BUCKET_BITS],
            head: vec![0; 1 << FORGETFUL_BUCKET_BITS],
            tiny_hash: vec![0; 65536],
            banks: vec![Slot::default(); num_banks << bank_bits],
            free_slot_idx: vec![0; num_banks],
        }
    }

    #[inline(always)]
    fn hash_bytes(data: &[u8], at: usize) -> usize {
        (load_u32(data, at).wrapping_mul(HASH_MUL32) >> (32 - FORGETFUL_BUCKET_BITS)) as usize
    }

    #[inline(always)]
    fn store(&mut self, data: &[u8], mask: usize, ix: usize) {
        let key = Self::hash_bytes(data, ix & mask);
        let bank = key & (self.num_banks - 1);
        let idx = (self.free_slot_idx[bank] as usize) & ((1 << self.bank_bits) - 1);
        self.free_slot_idx[bank] = self.free_slot_idx[bank].wrapping_add(1);
        let mut delta = ix.wrapping_sub(self.addr[key] as usize);
        self.tiny_hash[ix as u16 as usize] = key as u8;
        if delta > 0xFFFF {
            delta = 0xFFFF;
        }
        let slot = &mut self.banks[(bank << self.bank_bits) + idx];
        slot.delta = delta as u16;
        slot.next = self.head[key];
        self.addr[key] = ix as u32;
        self.head[key] = idx as u16;
    }

    fn find_longest_match(
        &mut self,
        stats: &mut SearchStats,
        s: &Search,
        out: &mut HasherSearchResult,
    ) {
        let data = s.data;
        let mask = s.ring_buffer_mask;
        let cur_ix_masked = s.cur_ix & mask;
        let min_score = out.score;
        let mut best_score = out.score;
        let mut best_len = out.len;
        let key = Self::hash_bytes(data, cur_ix_masked);
        let tiny_hash = key as u8;
        out.len = 0;
        out.len_code_delta = 0;
        for i in 0..self.num_last_distances_to_check {
            let backward = s.distance_cache[i] as usize;
            let mut prev_ix = s.cur_ix.wrapping_sub(backward);
            if i > 0 && self.tiny_hash[prev_ix as u16 as usize] != tiny_hash {
                continue;
            }
            if prev_ix >= s.cur_ix || backward > s.max_backward {
                continue;
            }
            prev_ix &= mask;
            let len = find_match_length_with_limit(
                &data[prev_ix..],
                &data[cur_ix_masked..],
                s.max_length,
            );
            if len >= 2 {
                let mut score = backward_reference_score_using_last_distance(len);
                if best_score < score {
                    if i != 0 {
                        score -= backward_reference_penalty_using_last_distance(i);
                    }
                    if best_score < score {
                        best_score = score;
                        best_len = len;
                        out.len = best_len;
                        out.distance = backward;
                        out.score = best_score;
                    }
                }
            }
        }
        if best_len < 3 {
            best_len = 3;
        }
        {
            let bank = key & (self.num_banks - 1);
            let mut backward = 0usize;
            let mut hops = self.max_hops;
            let mut delta = s.cur_ix.wrapping_sub(self.addr[key] as usize);
            let mut slot = self.head[key] as usize;
            while hops > 0 {
                hops -= 1;
                let last = slot;
                backward = backward.wrapping_add(delta);
                if backward > s.max_backward {
                    break;
                }
                let prev_ix = s.cur_ix.wrapping_sub(backward) & mask;
                let sl = self.banks[(bank << self.bank_bits) + last];
                slot = sl.next as usize;
                delta = sl.delta as usize;
                if cur_ix_masked + best_len > mask
                    || prev_ix + best_len > mask
                    || load_u32(data, cur_ix_masked + best_len - 3)
                        != load_u32(data, prev_ix + best_len - 3)
                {
                    continue;
                }
                let len = find_match_length_with_limit(
                    &data[prev_ix..],
                    &data[cur_ix_masked..],
                    s.max_length,
                );
                if len >= 4 {
                    let score = backward_reference_score(len, backward);
                    if best_score < score {
                        best_score = score;
                        best_len = len;
                        out.len = best_len;
                        out.distance = backward;
                        out.score = best_score;
                    }
                }
            }
            self.store(data, mask, s.cur_ix);
        }
        if out.score == min_score {
            search_in_static_dictionary(
                stats,
                &data[cur_ix_masked..],
                s.max_length,
                s.dictionary_distance,
                s.max_distance,
                out,
                false,
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// H10: a binary tree per hash (qualities 10 and 11).

/// The positions a new match tree has room for before it grows with the input.
const FIRST_TREE_NODES: usize = 1 << 19;

pub struct BinaryTree {
    window_mask: usize,
    buckets: Vec<u32>,
    invalid_pos: u32,
    forest: Vec<u32>,
    /// The most positions the forest keeps.
    nodes: usize,
}

const TREE_BUCKET_BITS: u32 = 17;

impl BinaryTree {
    fn new(lgwin: u32, one_shot: bool, input_size: usize) -> Self {
        let mut num_nodes = 1usize << lgwin;
        if one_shot && input_size < num_nodes {
            num_nodes = input_size;
        }
        let window_mask = (1usize << lgwin) - 1;
        let invalid_pos = 0u32.wrapping_sub(window_mask as u32);
        BinaryTree {
            nodes: num_nodes,
            window_mask,
            buckets: vec![invalid_pos; 1 << TREE_BUCKET_BITS],
            invalid_pos,
            // Two entries for each position seen, up to two for each place in the window.
            forest: vec![0; 2 * num_nodes.min(FIRST_TREE_NODES)],
        }
    }

    #[cold]
    #[inline(never)]
    fn grow_forest(&mut self, needed: usize) {
        self.forest
            .resize(needed.next_power_of_two().min(2 * self.nodes), 0);
    }

    #[inline(always)]
    fn hash_bytes(data: &[u8], at: usize) -> usize {
        (load_u32(data, at).wrapping_mul(HASH_MUL32) >> (32 - TREE_BUCKET_BITS)) as usize
    }

    #[inline(always)]
    fn left_child_index(&self, pos: usize) -> usize {
        2 * (pos & self.window_mask)
    }

    #[inline(always)]
    fn right_child_index(&self, pos: usize) -> usize {
        2 * (pos & self.window_mask) + 1
    }

    /// Stores `cur_ix` and finds the matches on its way down the tree; returns how many matches
    /// were pushed to `matches` (if given).
    #[allow(clippy::too_many_arguments)]
    fn store_and_find_matches(
        &mut self,
        data: &[u8],
        cur_ix: usize,
        ring_buffer_mask: usize,
        max_length: usize,
        max_backward: usize,
        best_len: &mut usize,
        mut matches: Option<(&mut Vec<BackwardMatch>, usize)>,
    ) {
        // Positions arrive before anything that points at them, so this covers every node
        // the walk below reads.
        let needed = self.right_child_index(cur_ix) + 1;
        if needed > self.forest.len() {
            self.grow_forest(needed);
        }
        let cur_ix_masked = cur_ix & ring_buffer_mask;
        let max_comp_len = max_length.min(MAX_TREE_COMP_LENGTH);
        let should_reroot_tree = max_length >= MAX_TREE_COMP_LENGTH;
        let key = Self::hash_bytes(data, cur_ix_masked);
        let mut prev_ix = self.buckets[key] as usize;
        let mut node_left = self.left_child_index(cur_ix);
        let mut node_right = self.right_child_index(cur_ix);
        let mut best_len_left = 0usize;
        let mut best_len_right = 0usize;
        if should_reroot_tree {
            self.buckets[key] = cur_ix as u32;
        }
        let mut depth_remaining = MAX_TREE_SEARCH_DEPTH;
        loop {
            let backward = cur_ix.wrapping_sub(prev_ix);
            let prev_ix_masked = prev_ix & ring_buffer_mask;
            if backward == 0 || backward > max_backward || depth_remaining == 0 {
                if should_reroot_tree {
                    self.forest[node_left] = self.invalid_pos;
                    self.forest[node_right] = self.invalid_pos;
                }
                break;
            }
            let cur_len = best_len_left.min(best_len_right);
            let len = cur_len
                + find_match_length_with_limit(
                    &data[cur_ix_masked + cur_len..],
                    &data[prev_ix_masked + cur_len..],
                    max_length - cur_len,
                );
            if let Some((m, _)) = matches.as_mut() {
                if len > *best_len {
                    *best_len = len;
                    m.push(BackwardMatch::new(backward, len));
                }
            }
            if len >= max_comp_len {
                if should_reroot_tree {
                    self.forest[node_left] = self.forest[self.left_child_index(prev_ix)];
                    self.forest[node_right] = self.forest[self.right_child_index(prev_ix)];
                }
                break;
            }
            if data[cur_ix_masked + len] > data[prev_ix_masked + len] {
                best_len_left = len;
                if should_reroot_tree {
                    self.forest[node_left] = prev_ix as u32;
                }
                node_left = self.right_child_index(prev_ix);
                prev_ix = self.forest[node_left] as usize;
            } else {
                best_len_right = len;
                if should_reroot_tree {
                    self.forest[node_right] = prev_ix as u32;
                }
                node_right = self.left_child_index(prev_ix);
                prev_ix = self.forest[node_right] as usize;
            }
            depth_remaining -= 1;
        }
    }

    fn store(&mut self, data: &[u8], mask: usize, ix: usize) {
        let max_backward = self.window_mask - WINDOW_GAP + 1;
        let mut best_len = 0usize;
        self.store_and_find_matches(
            data,
            ix,
            mask,
            MAX_TREE_COMP_LENGTH,
            max_backward,
            &mut best_len,
            None,
        );
    }

    pub fn store_range(&mut self, data: &[u8], mask: usize, ix_start: usize, ix_end: usize) {
        let mut i = ix_start;
        let mut j = ix_start;
        if ix_start + 63 <= ix_end {
            i = ix_end - 63;
        }
        if ix_start + 512 <= i {
            while j < i {
                self.store(data, mask, j);
                j += 8;
            }
        }
        while i < ix_end {
            self.store(data, mask, i);
            i += 1;
        }
    }

    fn stitch_to_previous_block(
        &mut self,
        num_bytes: usize,
        position: usize,
        ringbuffer: &[u8],
        mask: usize,
    ) {
        if num_bytes >= 3 && position >= MAX_TREE_COMP_LENGTH {
            let i_start = position - MAX_TREE_COMP_LENGTH + 1;
            let i_end = position.min(i_start + num_bytes);
            for i in i_start..i_end {
                let max_backward = self.window_mask - (WINDOW_GAP - 1).max(position - i);
                let mut best_len = 0usize;
                self.store_and_find_matches(
                    ringbuffer,
                    i,
                    mask,
                    MAX_TREE_COMP_LENGTH,
                    max_backward,
                    &mut best_len,
                    None,
                );
            }
        }
    }

    /// Finds all matches of the bytes at `cur_ix`, longest last, pushing them to `matches`.
    #[allow(clippy::too_many_arguments)]
    pub fn find_all_matches(
        &mut self,
        data: &[u8],
        ring_buffer_mask: usize,
        cur_ix: usize,
        max_length: usize,
        max_backward: usize,
        dictionary_distance: usize,
        quality: i32,
        max_dist: usize,
        matches: &mut Vec<BackwardMatch>,
    ) {
        let orig = matches.len();
        let cur_ix_masked = cur_ix & ring_buffer_mask;
        let mut best_len = 1usize;
        let short_match_max_backward = if quality != 11 { 16 } else { 64 };
        let mut stop = cur_ix.wrapping_sub(short_match_max_backward);
        if cur_ix < short_match_max_backward {
            stop = 0;
        }
        let mut i = cur_ix.wrapping_sub(1);
        while i > stop && best_len <= 2 {
            let backward = cur_ix.wrapping_sub(i);
            if backward > max_backward {
                break;
            }
            let prev_ix = i & ring_buffer_mask;
            i -= 1;
            if data[cur_ix_masked] != data[prev_ix] || data[cur_ix_masked + 1] != data[prev_ix + 1]
            {
                continue;
            }
            let len =
                find_match_length_with_limit(&data[prev_ix..], &data[cur_ix_masked..], max_length);
            if len > best_len {
                best_len = len;
                matches.push(BackwardMatch::new(backward, len));
            }
        }
        if best_len < max_length {
            self.store_and_find_matches(
                data,
                cur_ix,
                ring_buffer_mask,
                max_length,
                max_backward,
                &mut best_len,
                Some((matches, 0)),
            );
        }
        let mut dict_matches = [INVALID_MATCH; MAX_STATIC_DICTIONARY_MATCH_LEN + 1];
        let minlen = best_len.saturating_add(1).max(4);
        if find_all_static_dictionary_matches(
            &data[cur_ix_masked..],
            minlen,
            max_length,
            &mut dict_matches,
        ) {
            let maxlen = MAX_STATIC_DICTIONARY_MATCH_LEN.min(max_length);
            for l in minlen..=maxlen {
                let dict_id = dict_matches[l];
                if dict_id < INVALID_MATCH {
                    let distance = dictionary_distance + (dict_id >> 5) as usize + 1;
                    if distance <= max_dist {
                        matches.push(BackwardMatch::dictionary(
                            distance,
                            l,
                            (dict_id & 31) as usize,
                        ));
                    }
                }
            }
        }
        let _ = orig;
    }
}

// ---------------------------------------------------------------------------------------------
// The hasher chosen for a quality and window.

pub enum Kind {
    Quick(Quick),
    Longest(Longest),
    Forgetful(Forgetful),
    Tree(BinaryTree),
}

pub struct Hasher {
    pub kind: Kind,
    pub stats: SearchStats,
    pub hash_type_length: usize,
    pub store_lookahead: usize,
}

impl Hasher {
    pub fn new(
        p: &HasherParams,
        quality: i32,
        lgwin: u32,
        one_shot: bool,
        input_size: usize,
    ) -> Hasher {
        let kind = match p.kind {
            2 => Kind::Quick(Quick::new(16, 0, 5, true)),
            3 => Kind::Quick(Quick::new(16, 1, 5, false)),
            4 => Kind::Quick(Quick::new(17, 2, 5, true)),
            54 => Kind::Quick(Quick::new(20, 2, 7, false)),
            5 => Kind::Longest(Longest::new(false, p)),
            6 => Kind::Longest(Longest::new(true, p)),
            40 => Kind::Forgetful(Forgetful::new(1, 16, 4, quality)),
            41 => Kind::Forgetful(Forgetful::new(1, 16, 10, quality)),
            42 => Kind::Forgetful(Forgetful::new(512, 9, 16, quality)),
            10 => Kind::Tree(BinaryTree::new(lgwin, one_shot, input_size)),
            other => panic!("no such hasher {other}"),
        };
        let (hash_type_length, store_lookahead) = match &kind {
            Kind::Quick(_) => (8, 8),
            Kind::Longest(l) => {
                if l.wide {
                    (8, 8)
                } else {
                    (4, 4)
                }
            }
            Kind::Forgetful(_) => (4, 4),
            Kind::Tree(_) => (4, MAX_TREE_COMP_LENGTH),
        };
        Hasher {
            kind,
            stats: SearchStats {
                num_lookups: 0,
                num_matches: 0,
            },
            hash_type_length,
            store_lookahead,
        }
    }

    #[inline(always)]
    pub fn store(&mut self, data: &[u8], mask: usize, ix: usize) {
        match &mut self.kind {
            Kind::Quick(h) => h.store(data, mask, ix),
            Kind::Longest(h) => h.store(data, mask, ix),
            Kind::Forgetful(h) => h.store(data, mask, ix),
            Kind::Tree(h) => h.store(data, mask, ix),
        }
    }

    pub fn store_range(&mut self, data: &[u8], mask: usize, ix_start: usize, ix_end: usize) {
        match &mut self.kind {
            Kind::Tree(h) => h.store_range(data, mask, ix_start, ix_end),
            _ => {
                for i in ix_start..ix_end {
                    self.store(data, mask, i);
                }
            }
        }
    }

    pub fn stitch_to_previous_block(
        &mut self,
        num_bytes: usize,
        position: usize,
        ringbuffer: &[u8],
        mask: usize,
    ) {
        if let Kind::Tree(h) = &mut self.kind {
            h.stitch_to_previous_block(num_bytes, position, ringbuffer, mask);
        } else if num_bytes >= self.hash_type_length - 1 && position >= 3 {
            self.store(ringbuffer, mask, position - 3);
            self.store(ringbuffer, mask, position - 2);
            self.store(ringbuffer, mask, position - 1);
        }
    }

    pub fn prepare_distance_cache(&self, distance_cache: &mut [i32]) {
        match &self.kind {
            Kind::Longest(h) => {
                prepare_distance_cache(distance_cache, h.num_last_distances_to_check)
            }
            Kind::Forgetful(h) => {
                prepare_distance_cache(distance_cache, h.num_last_distances_to_check)
            }
            _ => {}
        }
    }

    pub fn find_longest_match(&mut self, s: &Search, out: &mut HasherSearchResult) {
        match &mut self.kind {
            Kind::Quick(h) => h.find_longest_match(&mut self.stats, s, out),
            Kind::Longest(h) => h.find_longest_match(&mut self.stats, s, out),
            Kind::Forgetful(h) => h.find_longest_match(&mut self.stats, s, out),
            Kind::Tree(_) => unreachable!("the tree hasher finds all matches"),
        }
    }

    pub fn tree(&mut self) -> &mut BinaryTree {
        match &mut self.kind {
            Kind::Tree(t) => t,
            _ => unreachable!(),
        }
    }
}
