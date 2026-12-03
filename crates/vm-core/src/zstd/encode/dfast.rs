//! The double-hash parser (levels 3 and 4): a table of eight-byte hashes for long matches and
//! one of short hashes, checking the long one first.

use super::matcher::{count, hash_at, read32, read64, MatchState, HASH_READ_SIZE};
use super::seqstore::{offset_to_offbase, SeqStore, REPCODE1};

const SEARCH_STRENGTH: usize = 8;

/// Fills both tables from `buf` up to `end` at a stride, for a dictionary or a skipped span.
pub fn fill_double_hash_table(ms: &mut MatchState, buf: &[u8], base: u32, end: usize) {
    let hbits_l = ms.cp.hash_log;
    let hbits_s = ms.cp.chain_log;
    let mls = ms.cp.min_match;
    let mut ip = (ms.next_to_update - base) as usize;
    let limit = end.saturating_sub(HASH_READ_SIZE);
    while ip + 2 <= limit {
        let small = super::matcher::hash_mls(buf, ip, hbits_s, mls);
        let large = hash_at::<8>(buf, ip, hbits_l);
        ms.chain[small] = ip as u32 + base;
        ms.hash[large] = ip as u32 + base;
        ip += 3;
    }
}

pub fn compress_block(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
) -> usize {
    match ms.cp.min_match {
        5 => block::<5>(ms, store, rep, buf, base, istart, iend),
        6 => block::<6>(ms, store, rep, buf, base, istart, iend),
        7 => block::<7>(ms, store, rep, buf, base, istart, iend),
        _ => block::<4>(ms, store, rep, buf, base, istart, iend),
    }
}

enum Outcome {
    Stored,
    Long,
    SearchNextLong,
    Exhausted,
}

fn block<const MLS: u32>(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
) -> usize {
    let hbits_l = ms.cp.hash_log;
    let hbits_s = ms.cp.chain_log;
    let end_index = iend as u32 + base;
    let prefix_lowest_index = ms.lowest_prefix_index(end_index, ms.cp.window_log);
    let prefix_lowest = (prefix_lowest_index - base) as usize;
    let ilimit = iend.saturating_sub(HASH_READ_SIZE);
    let mut offset_1 = rep[0] as usize;
    let mut offset_2 = rep[1] as usize;
    let mut saved1 = 0usize;
    let mut saved2 = 0usize;
    let mut anchor = istart;
    let mut ip = istart;
    let k_step_incr = 1usize << SEARCH_STRENGTH;

    ip += usize::from(ip == prefix_lowest);
    {
        let current = ip as u32 + base;
        let window_low = ms.lowest_prefix_index(current, ms.cp.window_log);
        let max_rep = (current - window_low) as usize;
        if offset_2 > max_rep {
            saved2 = offset_2;
            offset_2 = 0;
        }
        if offset_1 > max_rep {
            saved1 = offset_1;
            offset_1 = 0;
        }
    }
    let hash_long = &mut ms.hash;
    let hash_small = &mut ms.chain;

    'outer: loop {
        let mut step = 1usize;
        let mut next_step = ip + k_step_incr;
        let mut ip1 = ip + step;
        if ip1 > ilimit {
            break 'outer;
        }
        let mut hl0 = hash_at::<8>(buf, ip, hbits_l);
        let mut idxl0 = hash_long[hl0];
        let mut hl1 = 0usize;
        let mut idxl1;
        let mut curr;
        let mut m_len = 0usize;
        let mut offset = 0usize;
        let mut match_s0 = 0usize;
        let mut match_l1 = 0usize;
        let outcome = loop {
            let hs0 = hash_at::<MLS>(buf, ip, hbits_s);
            let idxs0 = hash_small[hs0];
            curr = ip as u32 + base;
            hash_long[hl0] = curr;
            hash_small[hs0] = curr;
            if offset_1 > 0 && read32(buf, ip + 1 - offset_1) == read32(buf, ip + 1) {
                m_len = count(buf, ip + 1 + 4, ip + 1 + 4 - offset_1, iend) + 4;
                ip += 1;
                store.store(buf, anchor, ip - anchor, REPCODE1, m_len);
                break Outcome::Stored;
            }
            hl1 = hash_at::<8>(buf, ip1, hbits_l);
            if idxl0 >= prefix_lowest_index {
                let match_l0 = (idxl0 - base) as usize;
                if read64(buf, match_l0) == read64(buf, ip) {
                    m_len = count(buf, ip + 8, match_l0 + 8, iend) + 8;
                    offset = ip - match_l0;
                    let mut m = match_l0;
                    while ip > anchor && m > prefix_lowest && buf[ip - 1] == buf[m - 1] {
                        ip -= 1;
                        m -= 1;
                        m_len += 1;
                    }
                    break Outcome::Long;
                }
            }
            idxl1 = hash_long[hl1];
            if idxs0 >= prefix_lowest_index {
                match_s0 = (idxs0 - base) as usize;
                if read32(buf, match_s0) == read32(buf, ip) {
                    if idxl1 > prefix_lowest_index {
                        match_l1 = (idxl1 - base) as usize;
                    } else {
                        match_l1 = usize::MAX;
                    }
                    break Outcome::SearchNextLong;
                }
            }
            if ip1 >= next_step {
                step += 1;
                next_step += k_step_incr;
            }
            ip = ip1;
            ip1 += step;
            hl0 = hl1;
            idxl0 = idxl1;
            if ip1 > ilimit {
                break Outcome::Exhausted;
            }
        };
        match outcome {
            Outcome::Exhausted => break 'outer,
            Outcome::Stored => {}
            Outcome::Long | Outcome::SearchNextLong => {
                if matches!(outcome, Outcome::SearchNextLong) {
                    m_len = count(buf, ip + 4, match_s0 + 4, iend) + 4;
                    offset = ip - match_s0;
                    if match_l1 != usize::MAX && read64(buf, match_l1) == read64(buf, ip1) {
                        let l1_len = count(buf, ip1 + 8, match_l1 + 8, iend) + 8;
                        if l1_len > m_len {
                            ip = ip1;
                            m_len = l1_len;
                            offset = ip - match_l1;
                            match_s0 = match_l1;
                        }
                    }
                    while ip > anchor
                        && match_s0 > prefix_lowest
                        && buf[ip - 1] == buf[match_s0 - 1]
                    {
                        ip -= 1;
                        match_s0 -= 1;
                        m_len += 1;
                    }
                }
                offset_2 = offset_1;
                offset_1 = offset;
                if step < 4 {
                    hash_long[hl1] = ip1 as u32 + base;
                }
                store.store(
                    buf,
                    anchor,
                    ip - anchor,
                    offset_to_offbase(offset as u32),
                    m_len,
                );
            }
        }
        ip += m_len;
        anchor = ip;
        if ip <= ilimit {
            let index_to_insert = curr + 2;
            let at = (index_to_insert - base) as usize;
            hash_long[hash_at::<8>(buf, at, hbits_l)] = index_to_insert;
            hash_long[hash_at::<8>(buf, ip - 2, hbits_l)] = (ip - 2) as u32 + base;
            hash_small[hash_at::<MLS>(buf, at, hbits_s)] = index_to_insert;
            hash_small[hash_at::<MLS>(buf, ip - 1, hbits_s)] = (ip - 1) as u32 + base;
            while ip <= ilimit && offset_2 > 0 && read32(buf, ip) == read32(buf, ip - offset_2) {
                let r_len = count(buf, ip + 4, ip + 4 - offset_2, iend) + 4;
                std::mem::swap(&mut offset_1, &mut offset_2);
                hash_small[hash_at::<MLS>(buf, ip, hbits_s)] = ip as u32 + base;
                hash_long[hash_at::<8>(buf, ip, hbits_l)] = ip as u32 + base;
                store.store(buf, anchor, 0, REPCODE1, r_len);
                ip += r_len;
                anchor = ip;
            }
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
