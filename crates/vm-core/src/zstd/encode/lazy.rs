//! The greedy and lazy parsers (levels 5 to 15): they look up candidates through a hash chain,
//! a row-organised hash with tags, or a binary tree, and compare a few steps ahead before
//! settling on a match.

use super::matcher::{count, hash_at, hash_salted, read32, MatchState, HASH_READ_SIZE};
use super::params::Strategy;
use super::seqstore::{offset_to_offbase, SeqStore, REPCODE1};
use crate::zstd::entropy::highbit32;

const SEARCH_STRENGTH: usize = 8;
const LAZY_SKIPPING_STEP: usize = 8;
const ROW_HASH_CACHE_SIZE: usize = 8;
const ROW_TAG_BITS: u32 = 8;
const DUBT_UNSORTED_MARK: u32 = 1;

const METHOD_HASH_CHAIN: u8 = 0;
const METHOD_BINARY_TREE: u8 = 1;
const METHOD_ROW: u8 = 2;

pub fn compress_block(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
) -> usize {
    let mls = ms.cp.min_match.clamp(4, 6);
    let row = super::matcher::uses_row_finder(&ms.cp);
    macro_rules! go {
        ($method:expr, $depth:expr) => {
            match mls {
                5 => block::<{ $method }, { $depth }, 5>(ms, store, rep, buf, base, istart, iend),
                6 => block::<{ $method }, { $depth }, 6>(ms, store, rep, buf, base, istart, iend),
                _ => block::<{ $method }, { $depth }, 4>(ms, store, rep, buf, base, istart, iend),
            }
        };
    }
    match (ms.cp.strategy, row) {
        (Strategy::Greedy, true) => go!(METHOD_ROW, 0),
        (Strategy::Lazy, true) => go!(METHOD_ROW, 1),
        (Strategy::Lazy2, true) => go!(METHOD_ROW, 2),
        (Strategy::Greedy, false) => go!(METHOD_HASH_CHAIN, 0),
        (Strategy::Lazy, false) => go!(METHOD_HASH_CHAIN, 1),
        (Strategy::Lazy2, false) => go!(METHOD_HASH_CHAIN, 2),
        _ => go!(METHOD_BINARY_TREE, 2),
    }
}

// ---------------------------------------------------------------------------------------------
// Hash chain

#[inline(always)]
fn insert_and_find_first_index<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
) -> u32 {
    let hash_log = ms.cp.hash_log;
    let chain_mask = (1u32 << ms.cp.chain_log) - 1;
    let target = ip as u32 + base;
    let mut idx = ms.next_to_update;
    while idx < target {
        let h = hash_at::<MLS>(buf, (idx - base) as usize, hash_log);
        ms.chain[(idx & chain_mask) as usize] = ms.hash[h];
        ms.hash[h] = idx;
        idx += 1;
        if ms.lazy_skipping {
            break;
        }
    }
    ms.next_to_update = target;
    ms.hash[hash_at::<MLS>(buf, ip, hash_log)]
}

#[inline(always)]
fn hc_find_best<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    ilimit: usize,
    off_base: &mut u32,
) -> usize {
    let chain_size = 1u32 << ms.cp.chain_log;
    let chain_mask = chain_size - 1;
    let curr = ip as u32 + base;
    let max_distance = 1u32 << ms.cp.window_log;
    let lowest_valid = ms.window_start;
    let within = if curr - lowest_valid > max_distance {
        curr - max_distance
    } else {
        lowest_valid
    };
    let low_limit = if ms.loaded_dict_end != 0 {
        lowest_valid
    } else {
        within
    };
    let min_chain = curr.saturating_sub(chain_size);
    let mut nb_attempts = 1u32 << ms.cp.search_log;
    let mut ml = 3usize;
    let mut match_index = insert_and_find_first_index::<MLS>(ms, buf, base, ip);
    while match_index >= low_limit && nb_attempts > 0 {
        let m = (match_index - base) as usize;
        let mut current_ml = 0;
        if read32(buf, m + ml - 3) == read32(buf, ip + ml - 3) {
            current_ml = count(buf, ip, m, ilimit);
        }
        if current_ml > ml {
            ml = current_ml;
            *off_base = offset_to_offbase(curr - match_index);
            if ip + current_ml == ilimit {
                break;
            }
        }
        if match_index <= min_chain {
            break;
        }
        match_index = ms.chain[(match_index & chain_mask) as usize];
        nb_attempts -= 1;
    }
    ml
}

// ---------------------------------------------------------------------------------------------
// Row-based

#[inline(always)]
fn row_next_index(tag_row_head: &mut u8, row_mask: u32) -> u32 {
    let mut next = u32::from(*tag_row_head).wrapping_sub(1) & row_mask;
    if next == 0 {
        next += row_mask;
    }
    *tag_row_head = next as u8;
    next
}

#[inline(always)]
fn row_hash<const MLS: u32>(ms: &MatchState, buf: &[u8], at: usize) -> u32 {
    hash_salted::<MLS>(buf, at, ms.row_hash_log + ROW_TAG_BITS, ms.hash_salt)
}

/// Inserts positions from `from` to `to` (exclusive, buffer offsets) into the row tables.
#[inline(always)]
fn row_update_range<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    from: u32,
    to: u32,
    row_log: u32,
    row_mask: u32,
) {
    let mut idx = from;
    while idx < to {
        let hash = row_hash::<MLS>(ms, buf, (idx - base) as usize);
        let rel_row = ((hash >> ROW_TAG_BITS) << row_log) as usize;
        let pos = row_next_index(&mut ms.tags[rel_row], row_mask) as usize;
        ms.tags[rel_row + pos] = (hash & 0xFF) as u8;
        ms.hash[rel_row + pos] = idx;
        idx += 1;
    }
}

#[inline(always)]
fn row_update<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    row_log: u32,
    row_mask: u32,
) {
    let mut idx = ms.next_to_update;
    let target = ip as u32 + base;
    const SKIP_THRESHOLD: u32 = 384;
    const MAX_START: u32 = 96;
    const MAX_END: u32 = 32;
    if target - idx > SKIP_THRESHOLD {
        let bound = idx + MAX_START;
        row_update_range::<MLS>(ms, buf, base, idx, bound, row_log, row_mask);
        idx = target - MAX_END;
    }
    row_update_range::<MLS>(ms, buf, base, idx, target, row_log, row_mask);
    ms.next_to_update = target;
}

/// Bit `j` of the result is set when `tags[j] == tag`, rotated so bit 0 is the row's head.
#[inline(always)]
fn row_match_mask(tags: &[u8], tag: u8, head: u32, entries: usize) -> u64 {
    const X01: u64 = 0x0101_0101_0101_0101;
    const X7F: u64 = 0x7F7F_7F7F_7F7F_7F7F;
    let splat = u64::from(tag) * X01;
    let mut matches = 0u64;
    for chunk in 0..entries / 8 {
        let word = u64::from_le_bytes(tags[chunk * 8..chunk * 8 + 8].try_into().expect("eight"));
        let x = word ^ splat;
        let zero = !(((x & X7F) + X7F) | x | X7F);
        let bits = ((zero >> 7).wrapping_mul(0x0102_0408_1020_4080)) >> 56;
        matches |= bits << (chunk * 8);
    }
    match entries {
        16 => u64::from((matches as u16).rotate_right(head)),
        32 => u64::from((matches as u32).rotate_right(head)),
        _ => matches.rotate_right(head),
    }
}

#[inline(always)]
fn row_find_best<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    ilimit: usize,
    off_base: &mut u32,
) -> usize {
    let row_log = ms.cp.search_log.clamp(4, 6);
    let curr = ip as u32 + base;
    let max_distance = 1u32 << ms.cp.window_log;
    let lowest_valid = ms.window_start;
    let within = if curr - lowest_valid > max_distance {
        curr - max_distance
    } else {
        lowest_valid
    };
    let low_limit = if ms.loaded_dict_end != 0 {
        lowest_valid
    } else {
        within
    };
    let row_entries = 1usize << row_log;
    let row_mask = row_entries as u32 - 1;
    let capped_search_log = ms.cp.search_log.min(row_log);
    let mut nb_attempts = 1u32 << capped_search_log;
    let mut ml = 3usize;

    let hash;
    if !ms.lazy_skipping {
        row_update::<MLS>(ms, buf, base, ip, row_log, row_mask);
        hash = row_hash::<MLS>(ms, buf, ip);
    } else {
        hash = row_hash::<MLS>(ms, buf, ip);
        ms.next_to_update = curr;
    }
    let rel_row = ((hash >> ROW_TAG_BITS) << row_log) as usize;
    let tag = (hash & 0xFF) as u8;
    let head = u32::from(ms.tags[rel_row]) & row_mask;
    let mut matches = row_match_mask(
        &ms.tags[rel_row..rel_row + row_entries],
        tag,
        head,
        row_entries,
    );
    let mut match_buffer = [0u32; 64];
    let mut num_matches = 0usize;
    while matches > 0 && nb_attempts > 0 {
        let match_pos = ((head + matches.trailing_zeros()) & row_mask) as usize;
        let match_index = ms.hash[rel_row + match_pos];
        matches &= matches - 1;
        if match_pos == 0 {
            continue;
        }
        if match_index < low_limit {
            break;
        }
        match_buffer[num_matches] = match_index;
        num_matches += 1;
        nb_attempts -= 1;
    }
    {
        let pos = row_next_index(&mut ms.tags[rel_row], row_mask) as usize;
        ms.tags[rel_row + pos] = tag;
        ms.hash[rel_row + pos] = ms.next_to_update;
        ms.next_to_update += 1;
    }
    for &match_index in &match_buffer[..num_matches] {
        let m = (match_index - base) as usize;
        let mut current_ml = 0;
        if read32(buf, m + ml - 3) == read32(buf, ip + ml - 3) {
            current_ml = count(buf, ip, m, ilimit);
        }
        if current_ml > ml {
            ml = current_ml;
            *off_base = offset_to_offbase(curr - match_index);
            if ip + current_ml == ilimit {
                break;
            }
        }
    }
    ml
}

// ---------------------------------------------------------------------------------------------
// Binary tree (delayed sorting)

fn update_dubt<const MLS: u32>(ms: &mut MatchState, buf: &[u8], base: u32, ip: usize) {
    let hash_log = ms.cp.hash_log;
    let bt_log = ms.cp.chain_log - 1;
    let bt_mask = (1u32 << bt_log) - 1;
    let target = ip as u32 + base;
    let mut idx = ms.next_to_update;
    while idx < target {
        let h = hash_at::<MLS>(buf, (idx - base) as usize, hash_log);
        let match_index = ms.hash[h];
        let next = 2 * (idx & bt_mask) as usize;
        ms.hash[h] = idx;
        ms.chain[next] = match_index;
        ms.chain[next + 1] = DUBT_UNSORTED_MARK;
        idx += 1;
    }
    ms.next_to_update = target;
}

const DUMMY: usize = usize::MAX;

#[inline(always)]
fn put(bt: &mut [u32], at: usize, value: u32) {
    if at != DUMMY {
        bt[at] = value;
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_dubt1(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    curr: u32,
    input_end: usize,
    mut nb_compares: u32,
    bt_low: u32,
) {
    let bt_log = ms.cp.chain_log - 1;
    let bt_mask = (1u32 << bt_log) - 1;
    let ip = (curr - base) as usize;
    let iend = input_end;
    let mut smaller = 2 * (curr & bt_mask) as usize;
    let mut larger = smaller + 1;
    let bt = &mut ms.chain;
    let mut match_index = bt[smaller];
    let max_distance = 1u32 << ms.cp.window_log;
    let window_valid = ms.window_start;
    let window_low = if curr - window_valid > max_distance {
        curr - max_distance
    } else {
        window_valid
    };
    let mut common_small = 0usize;
    let mut common_large = 0usize;
    while nb_compares > 0 && match_index > window_low {
        let next_ptr = 2 * (match_index & bt_mask) as usize;
        let mut match_length = common_small.min(common_large);
        let m = (match_index - base) as usize;
        match_length += count(buf, ip + match_length, m + match_length, iend);
        if ip + match_length == iend {
            break;
        }
        if buf[m + match_length] < buf[ip + match_length] {
            put(bt, smaller, match_index);
            common_small = match_length;
            if match_index <= bt_low {
                smaller = DUMMY;
                break;
            }
            smaller = next_ptr + 1;
            match_index = bt[next_ptr + 1];
        } else {
            put(bt, larger, match_index);
            common_large = match_length;
            if match_index <= bt_low {
                larger = DUMMY;
                break;
            }
            larger = next_ptr;
            match_index = bt[next_ptr];
        }
        nb_compares -= 1;
    }
    put(bt, smaller, 0);
    put(bt, larger, 0);
}

fn dubt_find_best<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    iend: usize,
    off_base: &mut u32,
) -> usize {
    let hash_log = ms.cp.hash_log;
    let h = hash_at::<MLS>(buf, ip, hash_log);
    let mut match_index = ms.hash[h];
    let curr = ip as u32 + base;
    let max_distance = 1u32 << ms.cp.window_log;
    let lowest_valid = ms.window_start;
    let within = if curr - lowest_valid > max_distance {
        curr - max_distance
    } else {
        lowest_valid
    };
    let window_low = if ms.loaded_dict_end != 0 {
        lowest_valid
    } else {
        within
    };
    let bt_log = ms.cp.chain_log - 1;
    let bt_mask = (1u32 << bt_log) - 1;
    let bt_low = curr.saturating_sub(bt_mask);
    let unsort_limit = bt_low.max(window_low);
    let mut next_candidate = 2 * (match_index & bt_mask) as usize;
    let mut unsorted_mark = next_candidate + 1;
    let mut nb_compares = 1u32 << ms.cp.search_log;
    let mut nb_candidates = nb_compares;
    let mut previous_candidate = 0u32;

    while match_index > unsort_limit
        && ms.chain[unsorted_mark] == DUBT_UNSORTED_MARK
        && nb_candidates > 1
    {
        ms.chain[unsorted_mark] = previous_candidate;
        previous_candidate = match_index;
        match_index = ms.chain[next_candidate];
        next_candidate = 2 * (match_index & bt_mask) as usize;
        unsorted_mark = next_candidate + 1;
        nb_candidates -= 1;
    }
    if match_index > unsort_limit && ms.chain[unsorted_mark] == DUBT_UNSORTED_MARK {
        ms.chain[next_candidate] = 0;
        ms.chain[unsorted_mark] = 0;
    }
    match_index = previous_candidate;
    while match_index != 0 {
        let next_candidate_idx = ms.chain[2 * (match_index & bt_mask) as usize + 1];
        insert_dubt1(
            ms,
            buf,
            base,
            match_index,
            iend,
            nb_candidates,
            unsort_limit,
        );
        match_index = next_candidate_idx;
        nb_candidates += 1;
    }

    let mut common_small = 0usize;
    let mut common_large = 0usize;
    let mut smaller = 2 * (curr & bt_mask) as usize;
    let mut larger = smaller + 1;
    let mut match_end_idx = curr + 8 + 1;
    let mut best_length = 0usize;
    match_index = ms.hash[h];
    ms.hash[h] = curr;
    let bt = &mut ms.chain;
    while nb_compares > 0 && match_index > window_low {
        let next_ptr = 2 * (match_index & bt_mask) as usize;
        let mut match_length = common_small.min(common_large);
        let m = (match_index - base) as usize;
        match_length += count(buf, ip + match_length, m + match_length, iend);
        if match_length > best_length {
            if match_length as u32 > match_end_idx - match_index {
                match_end_idx = match_index + match_length as u32;
            }
            let gain = 4 * (match_length - best_length) as i32;
            let cost = highbit32(curr - match_index + 1) as i32 - highbit32(*off_base) as i32;
            if gain > cost {
                best_length = match_length;
                *off_base = offset_to_offbase(curr - match_index);
            }
            if ip + match_length == iend {
                break;
            }
        }
        if buf[m + match_length] < buf[ip + match_length] {
            put(bt, smaller, match_index);
            common_small = match_length;
            if match_index <= bt_low {
                smaller = DUMMY;
                break;
            }
            smaller = next_ptr + 1;
            match_index = bt[next_ptr + 1];
        } else {
            put(bt, larger, match_index);
            common_large = match_length;
            if match_index <= bt_low {
                larger = DUMMY;
                break;
            }
            larger = next_ptr;
            match_index = bt[next_ptr];
        }
        nb_compares -= 1;
    }
    put(bt, smaller, 0);
    put(bt, larger, 0);
    ms.next_to_update = match_end_idx - 8;
    best_length
}

#[inline(always)]
fn bt_find_best<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    iend: usize,
    off_base: &mut u32,
) -> usize {
    if ip < (ms.next_to_update - base) as usize {
        return 0;
    }
    update_dubt::<MLS>(ms, buf, base, ip);
    dubt_find_best::<MLS>(ms, buf, base, ip, iend, off_base)
}

// ---------------------------------------------------------------------------------------------
// The parser

#[inline(always)]
fn search_max<const METHOD: u8, const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    iend: usize,
    off_base: &mut u32,
) -> usize {
    match METHOD {
        METHOD_HASH_CHAIN => hc_find_best::<MLS>(ms, buf, base, ip, iend, off_base),
        METHOD_BINARY_TREE => bt_find_best::<MLS>(ms, buf, base, ip, iend, off_base),
        _ => row_find_best::<MLS>(ms, buf, base, ip, iend, off_base),
    }
}

fn block<const METHOD: u8, const DEPTH: u32, const MLS: u32>(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
) -> usize {
    let mut ip = istart;
    let mut anchor = istart;
    let ilimit = if METHOD == METHOD_ROW {
        iend.saturating_sub(HASH_READ_SIZE + ROW_HASH_CACHE_SIZE)
    } else {
        iend.saturating_sub(HASH_READ_SIZE)
    };
    let prefix_lowest_index = ms.window_start;
    let prefix_lowest = (prefix_lowest_index - base) as usize;
    let mut offset_1 = rep[0] as usize;
    let mut offset_2 = rep[1] as usize;
    let mut saved1 = 0usize;
    let mut saved2 = 0usize;

    ip += usize::from(ip == prefix_lowest);
    {
        let curr = ip as u32 + base;
        let window_low = ms.lowest_prefix_index(curr, ms.cp.window_log);
        let max_rep = (curr - window_low) as usize;
        if offset_2 > max_rep {
            saved2 = offset_2;
            offset_2 = 0;
        }
        if offset_1 > max_rep {
            saved1 = offset_1;
            offset_1 = 0;
        }
    }
    ms.lazy_skipping = false;

    while ip < ilimit {
        let mut match_length = 0usize;
        let mut off_base = REPCODE1;
        let mut start = ip + 1;
        let mut stored = false;

        if offset_1 > 0 && read32(buf, ip + 1 - offset_1) == read32(buf, ip + 1) {
            match_length = count(buf, ip + 1 + 4, ip + 1 + 4 - offset_1, iend) + 4;
            if DEPTH == 0 {
                stored = true;
            }
        }
        if !stored {
            let mut found = 999_999_999u32;
            let ml2 = search_max::<METHOD, MLS>(ms, buf, base, ip, iend, &mut found);
            if ml2 > match_length {
                match_length = ml2;
                start = ip;
                off_base = found;
            }
            if match_length < 4 {
                let step = ((ip - anchor) >> SEARCH_STRENGTH) + 1;
                ip += step;
                ms.lazy_skipping = step > LAZY_SKIPPING_STEP;
                continue;
            }
            if DEPTH >= 1 {
                while ip < ilimit {
                    ip += 1;
                    if off_base != 0
                        && offset_1 > 0
                        && read32(buf, ip) == read32(buf, ip - offset_1)
                    {
                        let ml_rep = count(buf, ip + 4, ip + 4 - offset_1, iend) + 4;
                        let gain2 = (ml_rep * 3) as i32;
                        let gain1 = (match_length * 3) as i32 - highbit32(off_base) as i32 + 1;
                        if ml_rep >= 4 && gain2 > gain1 {
                            match_length = ml_rep;
                            off_base = REPCODE1;
                            start = ip;
                        }
                    }
                    {
                        let mut candidate = 999_999_999u32;
                        let ml2 =
                            search_max::<METHOD, MLS>(ms, buf, base, ip, iend, &mut candidate);
                        let gain2 = (ml2 * 4) as i32 - highbit32(candidate) as i32;
                        let gain1 = (match_length * 4) as i32 - highbit32(off_base) as i32 + 4;
                        if ml2 >= 4 && gain2 > gain1 {
                            match_length = ml2;
                            off_base = candidate;
                            start = ip;
                            continue;
                        }
                    }
                    if DEPTH == 2 && ip < ilimit {
                        ip += 1;
                        if off_base != 0
                            && offset_1 > 0
                            && read32(buf, ip) == read32(buf, ip - offset_1)
                        {
                            let ml_rep = count(buf, ip + 4, ip + 4 - offset_1, iend) + 4;
                            let gain2 = (ml_rep * 4) as i32;
                            let gain1 = (match_length * 4) as i32 - highbit32(off_base) as i32 + 1;
                            if ml_rep >= 4 && gain2 > gain1 {
                                match_length = ml_rep;
                                off_base = REPCODE1;
                                start = ip;
                            }
                        }
                        {
                            let mut candidate = 999_999_999u32;
                            let ml2 =
                                search_max::<METHOD, MLS>(ms, buf, base, ip, iend, &mut candidate);
                            let gain2 = (ml2 * 4) as i32 - highbit32(candidate) as i32;
                            let gain1 = (match_length * 4) as i32 - highbit32(off_base) as i32 + 7;
                            if ml2 >= 4 && gain2 > gain1 {
                                match_length = ml2;
                                off_base = candidate;
                                start = ip;
                                continue;
                            }
                        }
                    }
                    break;
                }
            }
            if off_base > 3 {
                let offset = (off_base - 3) as usize;
                while start > anchor
                    && start - offset > prefix_lowest
                    && buf[start - 1] == buf[start - offset - 1]
                {
                    start -= 1;
                    match_length += 1;
                }
                offset_2 = offset_1;
                offset_1 = offset;
            }
        }
        store.store(buf, anchor, start - anchor, off_base, match_length);
        ip = start + match_length;
        anchor = ip;
        if ms.lazy_skipping {
            ms.lazy_skipping = false;
        }
        while ip <= ilimit && offset_2 > 0 && read32(buf, ip) == read32(buf, ip - offset_2) {
            match_length = count(buf, ip + 4, ip + 4 - offset_2, iend) + 4;
            std::mem::swap(&mut offset_1, &mut offset_2);
            store.store(buf, anchor, 0, REPCODE1, match_length);
            ip += match_length;
            anchor = ip;
        }
    }
    saved2 = if saved1 != 0 && offset_1 != 0 {
        saved1
    } else {
        saved2
    };
    rep[0] = if offset_1 != 0 {
        offset_1 as u32
    } else {
        saved1 as u32
    };
    rep[1] = if offset_2 != 0 {
        offset_2 as u32
    } else {
        saved2 as u32
    };
    iend - anchor
}

/// Indexes `buf[..iend]` (a dictionary or an overlap prefix) into the finder's tables, as the
/// reference does when it loads dictionary content.
pub fn prime(ms: &mut MatchState, buf: &[u8], base: u32, iend: usize) {
    let to = iend.saturating_sub(HASH_READ_SIZE);
    let mls = ms.cp.min_match.clamp(4, 6);
    let row_log = ms.cp.search_log.clamp(4, 6);
    let row_mask = (1u32 << row_log) - 1;
    let row = super::matcher::uses_row_finder(&ms.cp);
    macro_rules! go {
        ($mls:literal) => {
            if ms.cp.strategy == Strategy::BtLazy2 {
                update_dubt::<$mls>(ms, buf, base, to);
            } else if row {
                row_update::<$mls>(ms, buf, base, to, row_log, row_mask);
            } else {
                insert_and_find_first_index::<$mls>(ms, buf, base, to);
            }
        };
    }
    match mls {
        5 => go!(5),
        6 => go!(6),
        _ => go!(4),
    }
}
