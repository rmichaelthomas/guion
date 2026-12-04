//! Greedy search for backward references with lazy matching (qualities 2 to 9).

use super::super::prefix::NUM_DISTANCE_SHORT_CODES;
use super::hasher::*;
use super::static_dict::*;
use super::util::*;

const WINDOW_GAP: usize = 16;

pub fn max_backward_limit(lgwin: u32) -> usize {
    (1usize << lgwin) - WINDOW_GAP
}

pub fn compute_distance_code(distance: usize, max_distance: usize, dist_cache: &[i32]) -> usize {
    if distance <= max_distance {
        let distance_plus_3 = distance.wrapping_add(3);
        let offset0 = distance_plus_3.wrapping_sub(dist_cache[0] as usize);
        let offset1 = distance_plus_3.wrapping_sub(dist_cache[1] as usize);
        if distance == dist_cache[0] as usize {
            return 0;
        } else if distance == dist_cache[1] as usize {
            return 1;
        } else if offset0 < 7 {
            return (0x9750468usize >> (4 * offset0)) & 0xF;
        } else if offset1 < 7 {
            return (0xFDB1ACEusize >> (4 * offset1)) & 0xF;
        } else if distance == dist_cache[2] as usize {
            return 2;
        } else if distance == dist_cache[3] as usize {
            return 3;
        }
    }
    distance + NUM_DISTANCE_SHORT_CODES as usize - 1
}

/// The settings the search reads.
pub struct RefParams<'a> {
    pub quality: i32,
    pub lgwin: u32,
    pub dist: &'a DistanceParams,
}

/// Appends the commands that cover `num_bytes` bytes at `position` of the ring buffer.
#[allow(clippy::too_many_arguments)]
pub fn create_backward_references(
    num_bytes: usize,
    mut position: usize,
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
    let mut insert_length = *last_insert_len;
    let pos_end = position + num_bytes;
    let store_lookahead = hasher.store_lookahead;
    let hash_type_length = hasher.hash_type_length;
    let store_end = if num_bytes >= store_lookahead {
        position + num_bytes - store_lookahead + 1
    } else {
        position
    };
    let random_heuristics_window_size: usize = if params.quality < 9 { 64 } else { 512 };
    let mut apply_random_heuristics = position + random_heuristics_window_size;
    let k_min_score = SCORE_BASE + 100;
    hasher.prepare_distance_cache(dist_cache);
    while position + hash_type_length < pos_end {
        let mut max_length = pos_end - position;
        let mut max_distance = position.min(max_backward_limit);
        let mut dictionary_start = position.min(max_backward_limit);
        let mut sr = HasherSearchResult {
            len: 0,
            len_code_delta: 0,
            distance: 0,
            score: k_min_score,
        };
        hasher.find_longest_match(
            &Search {
                data: ringbuffer,
                ring_buffer_mask: ringbuffer_mask,
                distance_cache: dist_cache,
                cur_ix: position,
                max_length,
                max_backward: max_distance,
                dictionary_distance: dictionary_start,
                max_distance: params.dist.max_distance,
            },
            &mut sr,
        );
        if sr.score > k_min_score {
            let mut delayed_backward_references_in_row = 0;
            max_length -= 1;
            loop {
                let cost_diff_lazy = 175usize;
                let mut sr2 = HasherSearchResult {
                    len: if params.quality < 5 {
                        (sr.len - 1).min(max_length)
                    } else {
                        0
                    },
                    len_code_delta: 0,
                    distance: 0,
                    score: k_min_score,
                };
                max_distance = (position + 1).min(max_backward_limit);
                dictionary_start = (position + 1).min(max_backward_limit);
                hasher.find_longest_match(
                    &Search {
                        data: ringbuffer,
                        ring_buffer_mask: ringbuffer_mask,
                        distance_cache: dist_cache,
                        cur_ix: position + 1,
                        max_length,
                        max_backward: max_distance,
                        dictionary_distance: dictionary_start,
                        max_distance: params.dist.max_distance,
                    },
                    &mut sr2,
                );
                if sr2.score >= sr.score + cost_diff_lazy {
                    position += 1;
                    insert_length += 1;
                    sr = sr2;
                    delayed_backward_references_in_row += 1;
                    if delayed_backward_references_in_row < 4
                        && position + hash_type_length < pos_end
                    {
                        max_length -= 1;
                        continue;
                    }
                }
                break;
            }
            apply_random_heuristics = position + 2 * sr.len + random_heuristics_window_size;
            dictionary_start = position.min(max_backward_limit);
            let distance_code = compute_distance_code(sr.distance, dictionary_start, dist_cache);
            if sr.distance <= dictionary_start && distance_code > 0 {
                dist_cache[3] = dist_cache[2];
                dist_cache[2] = dist_cache[1];
                dist_cache[1] = dist_cache[0];
                dist_cache[0] = sr.distance as i32;
                hasher.prepare_distance_cache(dist_cache);
            }
            commands.push(Command::new(
                params.dist,
                insert_length,
                sr.len,
                sr.len_code_delta,
                distance_code,
            ));
            *num_literals += insert_length;
            insert_length = 0;
            let mut range_start = position + 2;
            let range_end = (position + sr.len).min(store_end);
            if sr.distance < (sr.len >> 2) {
                range_start = range_end
                    .min(range_start.max((position + sr.len).saturating_sub(sr.distance << 2)));
            }
            hasher.store_range(ringbuffer, ringbuffer_mask, range_start, range_end);
            position += sr.len;
        } else {
            insert_length += 1;
            position += 1;
            if position > apply_random_heuristics {
                if position > apply_random_heuristics + 4 * random_heuristics_window_size {
                    let k_margin = (store_lookahead - 1).max(4);
                    let pos_jump = (position + 16).min(pos_end - k_margin);
                    while position < pos_jump {
                        hasher.store(ringbuffer, ringbuffer_mask, position);
                        insert_length += 4;
                        position += 4;
                    }
                } else {
                    let k_margin = (store_lookahead - 1).max(2);
                    let pos_jump = (position + 8).min(pos_end - k_margin);
                    while position < pos_jump {
                        hasher.store(ringbuffer, ringbuffer_mask, position);
                        insert_length += 2;
                        position += 2;
                    }
                }
            }
        }
    }
    insert_length += pos_end - position;
    *last_insert_len = insert_length;
}
