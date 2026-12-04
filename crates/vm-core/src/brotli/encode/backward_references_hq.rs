//! The shortest-path (Zopfli) search for backward references (qualities 10 and 11).

use super::super::prefix::{NUM_COMMAND_SYMBOLS, NUM_DISTANCE_SHORT_CODES};
use super::backward_references::*;
use super::hasher::*;
use super::literal_cost::estimate_bit_costs_for_literals;
use super::util::*;

const INFINITY: f32 = 1.7e38;
const DISTANCE_CACHE_INDEX: [usize; 16] = [0, 1, 2, 3, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1];
const DISTANCE_CACHE_OFFSET: [i32; 16] = [0, 0, 0, 0, -1, 1, -2, 2, -3, 3, -1, 1, -2, 2, -3, 3];
const MAX_ZOPFLI_LEN_QUALITY_10: usize = 150;
const MAX_ZOPFLI_LEN_QUALITY_11: usize = 325;
const LONG_COPY_QUICK_STEP: usize = 16384;
const MAX_NUM_MATCHES_H10: usize = 128;

fn max_zopfli_len(quality: i32) -> usize {
    if quality <= 10 {
        MAX_ZOPFLI_LEN_QUALITY_10
    } else {
        MAX_ZOPFLI_LEN_QUALITY_11
    }
}

fn max_zopfli_candidates(quality: i32) -> usize {
    if quality <= 10 {
        1
    } else {
        5
    }
}

#[derive(Clone, Copy)]
pub struct ZopfliNode {
    pub length: u32,
    pub distance: u32,
    pub dcode_insert_length: u32,
    /// The cost, the offset of the next node or the shortcut, by phase.
    pub u: u32,
}

impl ZopfliNode {
    fn stub() -> Self {
        ZopfliNode {
            length: 1,
            distance: 0,
            dcode_insert_length: 0,
            u: INFINITY.to_bits(),
        }
    }
    #[inline(always)]
    fn cost(&self) -> f32 {
        f32::from_bits(self.u)
    }
    #[inline(always)]
    fn set_cost(&mut self, c: f32) {
        self.u = c.to_bits();
    }
    #[inline(always)]
    fn copy_length(&self) -> u32 {
        self.length & 0x1FF_FFFF
    }
    #[inline(always)]
    fn length_code(&self) -> u32 {
        let modifier = self.length >> 25;
        self.copy_length() + 9 - modifier
    }
    #[inline(always)]
    fn distance_code(&self) -> u32 {
        let short_code = self.dcode_insert_length >> 27;
        if short_code == 0 {
            self.distance + NUM_DISTANCE_SHORT_CODES - 1
        } else {
            short_code - 1
        }
    }
    #[inline(always)]
    fn command_length(&self) -> u32 {
        self.copy_length() + (self.dcode_insert_length & 0x7FF_FFFF)
    }
}

fn init_zopfli_nodes(nodes: &mut [ZopfliNode]) {
    for n in nodes {
        *n = ZopfliNode::stub();
    }
}

struct ZopfliCostModel {
    cost_cmd: [f32; NUM_COMMAND_SYMBOLS],
    cost_dist: Vec<f32>,
    distance_histogram_size: usize,
    literal_costs: Vec<f32>,
    min_cost_cmd: f32,
    num_bytes: usize,
}

fn set_cost(histogram: &[u32], histogram_size: usize, literal_histogram: bool, cost: &mut [f32]) {
    let mut sum = 0usize;
    for &h in &histogram[..histogram_size] {
        sum += h as usize;
    }
    let log2sum = fast_log2(sum) as f32;
    let mut missing_symbol_sum = sum;
    if !literal_histogram {
        for &h in &histogram[..histogram_size] {
            if h == 0 {
                missing_symbol_sum += 1;
            }
        }
    }
    let missing_symbol_cost = fast_log2(missing_symbol_sum) as f32 + 2.0;
    for i in 0..histogram_size {
        if histogram[i] == 0 {
            cost[i] = missing_symbol_cost;
            continue;
        }
        cost[i] = log2sum - fast_log2(histogram[i] as usize) as f32;
        if cost[i] < 1.0 {
            cost[i] = 1.0;
        }
    }
}

impl ZopfliCostModel {
    fn new(dist: &DistanceParams, num_bytes: usize) -> Self {
        ZopfliCostModel {
            cost_cmd: [0.0; NUM_COMMAND_SYMBOLS],
            cost_dist: vec![0.0; dist.alphabet_size_limit as usize],
            distance_histogram_size: dist.alphabet_size_limit as usize,
            literal_costs: vec![0.0; num_bytes + 2],
            min_cost_cmd: 0.0,
            num_bytes,
        }
    }

    fn set_from_commands(
        &mut self,
        position: usize,
        ringbuffer: &[u8],
        ringbuffer_mask: usize,
        commands: &[Command],
        last_insert_len: usize,
    ) {
        let mut histogram_literal = [0u32; 256];
        let mut histogram_cmd = [0u32; NUM_COMMAND_SYMBOLS];
        let mut histogram_dist = [0u32; NUM_HISTOGRAM_DISTANCE_SYMBOLS];
        let mut cost_literal = [0f32; 256];
        let mut pos = position - last_insert_len;
        for c in commands {
            let inslength = c.insert_len as usize;
            let copylength = c.copy_length() as usize;
            let distcode = (c.dist_prefix & 0x3FF) as usize;
            let cmdcode = c.cmd_prefix as usize;
            histogram_cmd[cmdcode] += 1;
            if cmdcode >= 128 {
                histogram_dist[distcode] += 1;
            }
            for j in 0..inslength {
                histogram_literal[ringbuffer[(pos + j) & ringbuffer_mask] as usize] += 1;
            }
            pos += inslength + copylength;
        }
        set_cost(&histogram_literal, 256, true, &mut cost_literal);
        set_cost(
            &histogram_cmd,
            NUM_COMMAND_SYMBOLS,
            false,
            &mut self.cost_cmd,
        );
        set_cost(
            &histogram_dist,
            self.distance_histogram_size,
            false,
            &mut self.cost_dist,
        );
        let mut min_cost_cmd = INFINITY;
        for &c in &self.cost_cmd {
            min_cost_cmd = min_cost_cmd.min(c);
        }
        self.min_cost_cmd = min_cost_cmd;
        let mut literal_carry = 0f32;
        self.literal_costs[0] = 0.0;
        for i in 0..self.num_bytes {
            literal_carry += cost_literal[ringbuffer[(position + i) & ringbuffer_mask] as usize];
            self.literal_costs[i + 1] = self.literal_costs[i] + literal_carry;
            literal_carry -= self.literal_costs[i + 1] - self.literal_costs[i];
        }
    }

    fn set_from_literal_costs(
        &mut self,
        position: usize,
        ringbuffer: &[u8],
        ringbuffer_mask: usize,
    ) {
        let num_bytes = self.num_bytes;
        let mut histograms = vec![0usize; 3 * 256];
        estimate_bit_costs_for_literals(
            position,
            num_bytes,
            ringbuffer_mask,
            ringbuffer,
            &mut histograms,
            &mut self.literal_costs[1..],
        );
        let mut literal_carry = 0f32;
        self.literal_costs[0] = 0.0;
        for i in 0..num_bytes {
            literal_carry += self.literal_costs[i + 1];
            self.literal_costs[i + 1] = self.literal_costs[i] + literal_carry;
            literal_carry -= self.literal_costs[i + 1] - self.literal_costs[i];
        }
        for i in 0..NUM_COMMAND_SYMBOLS {
            self.cost_cmd[i] = fast_log2(11 + i) as f32;
        }
        for i in 0..self.distance_histogram_size {
            self.cost_dist[i] = fast_log2(20 + i) as f32;
        }
        self.min_cost_cmd = fast_log2(11) as f32;
    }

    #[inline(always)]
    fn literal_costs(&self, from: usize, to: usize) -> f32 {
        self.literal_costs[to] - self.literal_costs[from]
    }
}

#[inline(always)]
fn update_zopfli_node(
    nodes: &mut [ZopfliNode],
    pos: usize,
    start_pos: usize,
    len: usize,
    len_code: usize,
    dist: usize,
    short_code: usize,
    cost: f32,
) {
    let next = &mut nodes[pos + len];
    next.length = (len | ((len + 9 - len_code) << 25)) as u32;
    next.distance = dist as u32;
    next.dcode_insert_length = ((short_code << 27) | (pos - start_pos)) as u32;
    next.set_cost(cost);
}

#[derive(Clone, Copy, Default)]
struct PosData {
    pos: usize,
    distance_cache: [i32; 4],
    costdiff: f32,
    cost: f32,
}

struct StartPosQueue {
    q: [PosData; 8],
    idx: usize,
}

impl StartPosQueue {
    fn new() -> Self {
        StartPosQueue {
            q: [PosData::default(); 8],
            idx: 0,
        }
    }
    fn size(&self) -> usize {
        self.idx.min(8)
    }
    fn push(&mut self, posdata: &PosData) {
        let mut offset = !self.idx & 7;
        self.idx += 1;
        let len = self.size();
        self.q[offset] = *posdata;
        for _ in 1..len {
            if self.q[offset & 7].costdiff > self.q[(offset + 1) & 7].costdiff {
                self.q.swap(offset & 7, (offset + 1) & 7);
            }
            offset += 1;
        }
    }
    fn at(&self, k: usize) -> &PosData {
        &self.q[k.wrapping_sub(self.idx) & 7]
    }
}

fn compute_minimum_copy_length(
    start_cost: f32,
    nodes: &[ZopfliNode],
    num_bytes: usize,
    pos: usize,
) -> usize {
    let mut min_cost = start_cost;
    let mut len = 2usize;
    let mut next_len_bucket = 4usize;
    let mut next_len_offset = 10usize;
    while pos + len <= num_bytes && nodes[pos + len].cost() <= min_cost {
        len += 1;
        if len == next_len_offset {
            min_cost += 1.0;
            next_len_offset += next_len_bucket;
            next_len_bucket *= 2;
        }
    }
    len
}

fn compute_distance_shortcut(
    block_start: usize,
    pos: usize,
    max_backward_limit: usize,
    gap: usize,
    nodes: &[ZopfliNode],
) -> u32 {
    let c_len = nodes[pos].copy_length() as usize;
    let i_len = (nodes[pos].dcode_insert_length & 0x7FF_FFFF) as usize;
    let dist = nodes[pos].distance as usize;
    if pos == 0 {
        0
    } else if dist + c_len <= block_start + pos + gap
        && dist <= max_backward_limit + gap
        && nodes[pos].distance_code() > 0
    {
        pos as u32
    } else {
        nodes[pos - c_len - i_len].u
    }
}

fn compute_distance_cache(
    pos: usize,
    starting_dist_cache: &[i32],
    nodes: &[ZopfliNode],
    dist_cache: &mut [i32; 4],
) {
    let mut idx = 0usize;
    let mut p = nodes[pos].u as usize;
    while idx < 4 && p > 0 {
        let i_len = (nodes[p].dcode_insert_length & 0x7FF_FFFF) as usize;
        let c_len = nodes[p].copy_length() as usize;
        let dist = nodes[p].distance;
        dist_cache[idx] = dist as i32;
        idx += 1;
        p = nodes[p - c_len - i_len].u as usize;
    }
    let mut s = 0;
    while idx < 4 {
        dist_cache[idx] = starting_dist_cache[s];
        s += 1;
        idx += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_node(
    block_start: usize,
    pos: usize,
    max_backward_limit: usize,
    gap: usize,
    starting_dist_cache: &[i32],
    model: &ZopfliCostModel,
    queue: &mut StartPosQueue,
    nodes: &mut [ZopfliNode],
) {
    let node_cost = nodes[pos].cost();
    nodes[pos].u = compute_distance_shortcut(block_start, pos, max_backward_limit, gap, nodes);
    if node_cost <= model.literal_costs(0, pos) {
        let mut posdata = PosData {
            pos,
            cost: node_cost,
            costdiff: node_cost - model.literal_costs(0, pos),
            distance_cache: [0; 4],
        };
        compute_distance_cache(pos, starting_dist_cache, nodes, &mut posdata.distance_cache);
        queue.push(&posdata);
    }
}

#[allow(clippy::too_many_arguments)]
fn update_nodes(
    num_bytes: usize,
    block_start: usize,
    pos: usize,
    ringbuffer: &[u8],
    ringbuffer_mask: usize,
    params: &RefParams,
    max_backward_limit: usize,
    starting_dist_cache: &[i32],
    matches: &[BackwardMatch],
    model: &ZopfliCostModel,
    queue: &mut StartPosQueue,
    nodes: &mut [ZopfliNode],
) -> usize {
    let cur_ix = block_start + pos;
    let cur_ix_masked = cur_ix & ringbuffer_mask;
    let max_distance = cur_ix.min(max_backward_limit);
    let dictionary_start = cur_ix.min(max_backward_limit);
    let max_len = num_bytes - pos;
    let max_zopfli_len = max_zopfli_len(params.quality);
    let max_iters = max_zopfli_candidates(params.quality);
    let mut result = 0usize;
    evaluate_node(
        block_start,
        pos,
        max_backward_limit,
        0,
        starting_dist_cache,
        model,
        queue,
        nodes,
    );
    let min_len;
    {
        let posdata = queue.at(0);
        let min_cost = posdata.cost + model.min_cost_cmd + model.literal_costs(posdata.pos, pos);
        min_len = compute_minimum_copy_length(min_cost, nodes, num_bytes, pos);
    }
    let mut k = 0usize;
    while k < max_iters && k < queue.size() {
        let posdata = *queue.at(k);
        let start = posdata.pos;
        let inscode = get_insert_length_code(pos - start);
        let start_costdiff = posdata.costdiff;
        let base_cost =
            start_costdiff + get_insert_extra(inscode) as f32 + model.literal_costs(0, pos);
        let mut best_len = min_len - 1;
        let mut j = 0usize;
        while j < NUM_DISTANCE_SHORT_CODES as usize && best_len < max_len {
            let idx = DISTANCE_CACHE_INDEX[j];
            let backward = (posdata.distance_cache[idx] + DISTANCE_CACHE_OFFSET[j]) as usize;
            let mut prev_ix = cur_ix.wrapping_sub(backward);
            let continuation = ringbuffer[cur_ix_masked + best_len];
            if cur_ix_masked + best_len > ringbuffer_mask {
                break;
            }
            if backward > dictionary_start {
                j += 1;
                continue;
            }
            let len;
            if backward <= max_distance {
                if prev_ix >= cur_ix {
                    j += 1;
                    continue;
                }
                prev_ix &= ringbuffer_mask;
                if prev_ix + best_len > ringbuffer_mask
                    || continuation != ringbuffer[prev_ix + best_len]
                {
                    j += 1;
                    continue;
                }
                len = find_match_length_with_limit(
                    &ringbuffer[prev_ix..],
                    &ringbuffer[cur_ix_masked..],
                    max_len,
                );
            } else {
                j += 1;
                continue;
            }
            let dist_cost = base_cost + model.cost_dist[j];
            let mut l = best_len + 1;
            while l <= len {
                let copycode = get_copy_length_code(l);
                let cmdcode = combine_length_codes(inscode, copycode, j == 0);
                let cost = (if cmdcode < 128 { base_cost } else { dist_cost })
                    + get_copy_extra(copycode) as f32
                    + model.cost_cmd[cmdcode as usize];
                if cost < nodes[pos + l].cost() {
                    update_zopfli_node(nodes, pos, start, l, l, backward, j + 1, cost);
                    result = result.max(l);
                }
                best_len = l;
                l += 1;
            }
            j += 1;
        }
        if k >= 2 {
            k += 1;
            continue;
        }
        let mut len = min_len;
        for m in matches {
            let dist = m.distance as usize;
            let is_dictionary_match = dist > dictionary_start;
            let dist_code = dist + NUM_DISTANCE_SHORT_CODES as usize - 1;
            let (dist_symbol, _distextra) = prefix_encode_copy_distance(
                dist_code,
                params.dist.num_direct_distance_codes as usize,
                params.dist.distance_postfix_bits as usize,
            );
            let distnumextra = u32::from(dist_symbol >> 10);
            let dist_cost =
                base_cost + distnumextra as f32 + model.cost_dist[(dist_symbol & 0x3FF) as usize];
            let max_match_len = m.length();
            if len < max_match_len && (is_dictionary_match || max_match_len > max_zopfli_len) {
                len = max_match_len;
            }
            while len <= max_match_len {
                let len_code = if is_dictionary_match {
                    m.length_code()
                } else {
                    len
                };
                let copycode = get_copy_length_code(len_code);
                let cmdcode = combine_length_codes(inscode, copycode, false);
                let cost =
                    dist_cost + get_copy_extra(copycode) as f32 + model.cost_cmd[cmdcode as usize];
                if cost < nodes[pos + len].cost() {
                    update_zopfli_node(nodes, pos, start, len, len_code, dist, 0, cost);
                    result = result.max(len);
                }
                len += 1;
            }
        }
        k += 1;
    }
    result
}

fn compute_shortest_path_from_nodes(num_bytes: usize, nodes: &mut [ZopfliNode]) -> usize {
    let mut index = num_bytes;
    let mut num_commands = 0usize;
    while (nodes[index].dcode_insert_length & 0x7FF_FFFF) == 0 && nodes[index].length == 1 {
        index -= 1;
    }
    nodes[index].u = u32::MAX;
    while index != 0 {
        let len = nodes[index].command_length() as usize;
        index -= len;
        nodes[index].u = len as u32;
        num_commands += 1;
    }
    num_commands
}

fn zopfli_create_commands(
    num_bytes: usize,
    block_start: usize,
    nodes: &[ZopfliNode],
    dist_cache: &mut [i32; 16],
    last_insert_len: &mut usize,
    params: &RefParams,
    commands: &mut Vec<Command>,
    num_literals: &mut usize,
) {
    let max_backward_limit = max_backward_limit(params.lgwin);
    let mut pos = 0usize;
    let mut offset = nodes[0].u;
    let mut i = 0usize;
    while offset != u32::MAX {
        let next = &nodes[pos + offset as usize];
        let copy_length = next.copy_length() as usize;
        let mut insert_length = (next.dcode_insert_length & 0x7FF_FFFF) as usize;
        pos += insert_length;
        offset = next.u;
        if i == 0 {
            insert_length += *last_insert_len;
            *last_insert_len = 0;
        }
        let distance = next.distance as usize;
        let len_code = next.length_code() as usize;
        let dictionary_start = (block_start + pos).min(max_backward_limit);
        let is_dictionary = distance > dictionary_start;
        let dist_code = next.distance_code() as usize;
        commands.push(Command::new(
            params.dist,
            insert_length,
            copy_length,
            len_code as i32 - copy_length as i32,
            dist_code,
        ));
        if !is_dictionary && dist_code > 0 {
            dist_cache[3] = dist_cache[2];
            dist_cache[2] = dist_cache[1];
            dist_cache[1] = dist_cache[0];
            dist_cache[0] = distance as i32;
        }
        *num_literals += insert_length;
        pos += copy_length;
        i += 1;
    }
    *last_insert_len += num_bytes - pos;
}

#[allow(clippy::too_many_arguments)]
fn zopfli_iterate(
    num_bytes: usize,
    position: usize,
    ringbuffer: &[u8],
    ringbuffer_mask: usize,
    params: &RefParams,
    dist_cache: &[i32],
    model: &ZopfliCostModel,
    num_matches: &[u32],
    matches: &[BackwardMatch],
    nodes: &mut [ZopfliNode],
) -> usize {
    let max_backward_limit = max_backward_limit(params.lgwin);
    let max_zopfli_len = max_zopfli_len(params.quality);
    let mut queue = StartPosQueue::new();
    let mut cur_match_pos = 0usize;
    nodes[0].length = 0;
    nodes[0].set_cost(0.0);
    let mut i = 0usize;
    while i + 3 < num_bytes {
        let nm = num_matches[i] as usize;
        let mut skip = update_nodes(
            num_bytes,
            position,
            i,
            ringbuffer,
            ringbuffer_mask,
            params,
            max_backward_limit,
            dist_cache,
            &matches[cur_match_pos..cur_match_pos + nm],
            model,
            &mut queue,
            nodes,
        );
        if skip < LONG_COPY_QUICK_STEP {
            skip = 0;
        }
        cur_match_pos += nm;
        if nm == 1 && matches[cur_match_pos - 1].length() > max_zopfli_len {
            skip = matches[cur_match_pos - 1].length().max(skip);
        }
        if skip > 1 {
            skip -= 1;
            while skip != 0 {
                i += 1;
                if i + 3 >= num_bytes {
                    break;
                }
                evaluate_node(
                    position,
                    i,
                    max_backward_limit,
                    0,
                    dist_cache,
                    model,
                    &mut queue,
                    nodes,
                );
                cur_match_pos += num_matches[i] as usize;
                skip -= 1;
            }
        }
        i += 1;
    }
    compute_shortest_path_from_nodes(num_bytes, nodes)
}

/// The one-pass shortest path of quality 10.
#[allow(clippy::too_many_arguments)]
pub fn create_zopfli_backward_references(
    num_bytes: usize,
    position: usize,
    ringbuffer: &[u8],
    ringbuffer_mask: usize,
    params: &RefParams,
    hasher: &mut Hasher,
    dist_cache: &mut [i32; 16],
    last_insert_len: &mut usize,
    commands: &mut Vec<Command>,
    num_literals: &mut usize,
) {
    let mut nodes = vec![ZopfliNode::stub(); num_bytes + 1];
    let max_backward_limit = max_backward_limit(params.lgwin);
    let max_zopfli_len = max_zopfli_len(params.quality);
    let store_end = if num_bytes >= MAX_TREE_COMP_LENGTH {
        position + num_bytes - MAX_TREE_COMP_LENGTH + 1
    } else {
        position
    };
    nodes[0].length = 0;
    nodes[0].set_cost(0.0);
    let mut model = ZopfliCostModel::new(params.dist, num_bytes);
    model.set_from_literal_costs(position, ringbuffer, ringbuffer_mask);
    let mut queue = StartPosQueue::new();
    let mut matches: Vec<BackwardMatch> = Vec::with_capacity(2 * (MAX_NUM_MATCHES_H10 + 64));
    let hash_type_length = 4usize;
    let mut i = 0usize;
    while i + hash_type_length - 1 < num_bytes {
        let pos = position + i;
        let max_distance = pos.min(max_backward_limit);
        let dictionary_start = pos.min(max_backward_limit);
        matches.clear();
        hasher.tree().find_all_matches(
            ringbuffer,
            ringbuffer_mask,
            pos,
            num_bytes - i,
            max_distance,
            dictionary_start,
            params.quality,
            params.dist.max_distance,
            &mut matches,
        );
        if !matches.is_empty() && matches[matches.len() - 1].length() > max_zopfli_len {
            let last = matches[matches.len() - 1];
            matches.clear();
            matches.push(last);
        }
        let mut skip = update_nodes(
            num_bytes,
            position,
            i,
            ringbuffer,
            ringbuffer_mask,
            params,
            max_backward_limit,
            dist_cache,
            &matches,
            &model,
            &mut queue,
            &mut nodes,
        );
        if skip < LONG_COPY_QUICK_STEP {
            skip = 0;
        }
        if matches.len() == 1 && matches[0].length() > max_zopfli_len {
            skip = matches[0].length().max(skip);
        }
        if skip > 1 {
            hasher.tree().store_range(
                ringbuffer,
                ringbuffer_mask,
                pos + 1,
                (pos + skip).min(store_end),
            );
            skip -= 1;
            while skip != 0 {
                i += 1;
                if i + hash_type_length > num_bytes {
                    break;
                }
                evaluate_node(
                    position,
                    i,
                    max_backward_limit,
                    0,
                    dist_cache,
                    &model,
                    &mut queue,
                    &mut nodes,
                );
                skip -= 1;
            }
        }
        i += 1;
    }
    drop(model);
    let n = compute_shortest_path_from_nodes(num_bytes, &mut nodes);
    let _ = n;
    zopfli_create_commands(
        num_bytes,
        position,
        &nodes,
        dist_cache,
        last_insert_len,
        params,
        commands,
        num_literals,
    );
}

/// The two-pass search of quality 11.
#[allow(clippy::too_many_arguments)]
pub fn create_hq_zopfli_backward_references(
    num_bytes: usize,
    position: usize,
    ringbuffer: &[u8],
    ringbuffer_mask: usize,
    params: &RefParams,
    hasher: &mut Hasher,
    dist_cache: &mut [i32; 16],
    last_insert_len: &mut usize,
    commands: &mut Vec<Command>,
    num_literals: &mut usize,
) {
    let max_backward_limit = max_backward_limit(params.lgwin);
    let mut num_matches = vec![0u32; num_bytes];
    let mut matches: Vec<BackwardMatch> = Vec::with_capacity(4 * num_bytes);
    let store_end = if num_bytes >= MAX_TREE_COMP_LENGTH {
        position + num_bytes - MAX_TREE_COMP_LENGTH + 1
    } else {
        position
    };
    let mut i = 0usize;
    while i + 3 < num_bytes {
        let pos = position + i;
        let max_distance = pos.min(max_backward_limit);
        let dictionary_start = pos.min(max_backward_limit);
        let max_length = num_bytes - i;
        let cur_match_pos = matches.len();
        hasher.tree().find_all_matches(
            ringbuffer,
            ringbuffer_mask,
            pos,
            max_length,
            max_distance,
            dictionary_start,
            params.quality,
            params.dist.max_distance,
            &mut matches,
        );
        let num_found_matches = matches.len() - cur_match_pos;
        num_matches[i] = num_found_matches as u32;
        if num_found_matches > 0 {
            let match_len = matches[matches.len() - 1].length();
            if match_len > MAX_ZOPFLI_LEN_QUALITY_11 {
                let skip = match_len - 1;
                let last = matches[matches.len() - 1];
                matches.truncate(cur_match_pos);
                matches.push(last);
                num_matches[i] = 1;
                hasher.tree().store_range(
                    ringbuffer,
                    ringbuffer_mask,
                    pos + 1,
                    (pos + match_len).min(store_end),
                );
                for k in 0..skip {
                    if i + 1 + k < num_bytes {
                        num_matches[i + 1 + k] = 0;
                    }
                }
                i += skip;
            }
        }
        i += 1;
    }
    let orig_num_literals = *num_literals;
    let orig_last_insert_len = *last_insert_len;
    let orig_dist_cache = *dist_cache;
    let orig_num_commands = commands.len();
    let mut nodes = vec![ZopfliNode::stub(); num_bytes + 1];
    let mut model = ZopfliCostModel::new(params.dist, num_bytes);
    for pass in 0..2 {
        init_zopfli_nodes(&mut nodes);
        if pass == 0 {
            model.set_from_literal_costs(position, ringbuffer, ringbuffer_mask);
        } else {
            let cmds: Vec<Command> = commands[orig_num_commands..].to_vec();
            model.set_from_commands(
                position,
                ringbuffer,
                ringbuffer_mask,
                &cmds,
                orig_last_insert_len,
            );
        }
        commands.truncate(orig_num_commands);
        *num_literals = orig_num_literals;
        *last_insert_len = orig_last_insert_len;
        *dist_cache = orig_dist_cache;
        let _ = zopfli_iterate(
            num_bytes,
            position,
            ringbuffer,
            ringbuffer_mask,
            params,
            dist_cache,
            &model,
            &num_matches,
            &matches,
            &mut nodes,
        );
        zopfli_create_commands(
            num_bytes,
            position,
            &nodes,
            dist_cache,
            last_insert_len,
            params,
            commands,
            num_literals,
        );
    }
}
