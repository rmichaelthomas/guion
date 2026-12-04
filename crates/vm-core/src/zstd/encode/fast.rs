//! The fastest parser (levels 1 and 2): one hash table, probing every few bytes, with a check
//! of the most recent offset at each probe.

use super::matcher::{count, hash_at, read32, MatchState, HASH_READ_SIZE};
use super::seqstore::{offset_to_offbase, SeqStore, REPCODE1};

const SEARCH_STRENGTH: usize = 8;

/// Fills the hash table with positions of `buf[from..end]` at a stride (used before a dictionary
/// or a long skipped region).
pub fn fill_hash_table(ms: &mut MatchState, buf: &[u8], base: u32, end: usize) {
    let hlog = ms.cp.hash_log;
    let mls = ms.cp.min_match;
    let mut ip = (ms.next_to_update - base) as usize;
    let limit = end.saturating_sub(HASH_READ_SIZE);
    while ip + 3 < limit + 2 {
        let h = super::matcher::hash_mls(buf, ip, hlog, mls);
        ms.hash[h] = ip as u32 + base;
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

enum Found {
    None,
    Rep,
    Offset,
}

#[allow(clippy::too_many_arguments)]
fn block<const MLS: u32>(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
) -> usize {
    let hlog = ms.cp.hash_log;
    let target = ms.cp.target_length as usize;
    let step_size = target + usize::from(target == 0) + 1;
    let end_index = iend as u32 + base;
    let prefix_start_index = ms.lowest_prefix_index(end_index, ms.cp.window_log);
    let prefix_start = (prefix_start_index - base) as usize;
    let ilimit = iend.saturating_sub(HASH_READ_SIZE);
    let mut anchor = istart;
    let mut ip0 = istart;
    let mut rep1 = rep[0] as usize;
    let mut rep2 = rep[1] as usize;
    let mut saved1 = 0usize;
    let mut saved2 = 0usize;
    let k_step_incr = 1usize << (SEARCH_STRENGTH - 1);

    ip0 += usize::from(ip0 == prefix_start);
    {
        let curr = ip0 as u32 + base;
        let window_low = ms.lowest_prefix_index(curr, ms.cp.window_log);
        let max_rep = (curr - window_low) as usize;
        if rep2 > max_rep {
            saved2 = rep2;
            rep2 = 0;
        }
        if rep1 > max_rep {
            saved1 = rep1;
            rep1 = 0;
        }
    }

    let table = &mut ms.hash;

    'start: loop {
        let mut step = step_size;
        let mut next_step = ip0 + k_step_incr;
        let mut ip1 = ip0 + 1;
        let mut ip2 = ip0 + step;
        let mut ip3 = ip2 + 1;
        if ip3 >= ilimit {
            break 'start;
        }
        let mut hash0 = hash_at::<MLS>(buf, ip0, hlog);
        let mut hash1 = hash_at::<MLS>(buf, ip1, hlog);
        let mut match_idx = table[hash0];
        let mut current0: u32;
        let mut m_len: usize;
        let mut match0: usize;
        let found = loop {
            let rval = read32(buf, ip2 - rep1);
            current0 = ip0 as u32 + base;
            table[hash0] = current0;
            if read32(buf, ip2) == rval && rep1 > 0 {
                ip0 = ip2;
                match0 = ip0 - rep1;
                m_len = usize::from(buf[ip0 - 1] == buf[match0 - 1]);
                ip0 -= m_len;
                match0 -= m_len;
                m_len += 4;
                table[hash1] = ip1 as u32 + base;
                break Found::Rep;
            }
            if match_idx >= prefix_start_index
                && read32(buf, ip0) == read32(buf, (match_idx - base) as usize)
            {
                table[hash1] = ip1 as u32 + base;
                match0 = (match_idx - base) as usize;
                m_len = 4;
                break Found::Offset;
            }
            match_idx = table[hash1];
            hash0 = hash1;
            hash1 = hash_at::<MLS>(buf, ip2, hlog);
            ip0 = ip1;
            ip1 = ip2;
            ip2 = ip3;
            current0 = ip0 as u32 + base;
            table[hash0] = current0;
            if match_idx >= prefix_start_index
                && read32(buf, ip0) == read32(buf, (match_idx - base) as usize)
            {
                if step <= 4 {
                    table[hash1] = ip1 as u32 + base;
                }
                match0 = (match_idx - base) as usize;
                m_len = 4;
                break Found::Offset;
            }
            match_idx = table[hash1];
            hash0 = hash1;
            hash1 = hash_at::<MLS>(buf, ip2, hlog);
            ip0 = ip1;
            ip1 = ip2;
            ip2 = ip0 + step;
            ip3 = ip1 + step;
            if ip2 >= next_step {
                step += 1;
                next_step += k_step_incr;
            }
            if ip3 >= ilimit {
                m_len = 0;
                match0 = 0;
                break Found::None;
            }
        };
        let offcode;
        match found {
            Found::None => break 'start,
            Found::Rep => {
                offcode = REPCODE1;
            }
            Found::Offset => {
                rep2 = rep1;
                rep1 = ip0 - match0;
                offcode = offset_to_offbase(rep1 as u32);
                while ip0 > anchor && match0 > prefix_start && buf[ip0 - 1] == buf[match0 - 1] {
                    ip0 -= 1;
                    match0 -= 1;
                    m_len += 1;
                }
            }
        }
        m_len += count(buf, ip0 + m_len, match0 + m_len, iend);
        store.store(buf, anchor, ip0 - anchor, offcode, m_len);
        ip0 += m_len;
        anchor = ip0;
        if ip0 <= ilimit {
            let cur0 = (current0 - base) as usize + 2;
            table[hash_at::<MLS>(buf, cur0, hlog)] = cur0 as u32 + base;
            table[hash_at::<MLS>(buf, ip0 - 2, hlog)] = (ip0 - 2) as u32 + base;
            if rep2 > 0 {
                while ip0 <= ilimit && read32(buf, ip0) == read32(buf, ip0 - rep2) {
                    let r_len = count(buf, ip0 + 4, ip0 + 4 - rep2, iend) + 4;
                    std::mem::swap(&mut rep1, &mut rep2);
                    table[hash_at::<MLS>(buf, ip0, hlog)] = ip0 as u32 + base;
                    store.store(buf, anchor, 0, REPCODE1, r_len);
                    ip0 += r_len;
                    anchor = ip0;
                }
            }
        }
    }

    saved2 = if saved1 != 0 && rep1 != 0 {
        saved1
    } else {
        saved2
    };
    rep[0] = if rep1 != 0 {
        rep1 as u32
    } else {
        saved1 as u32
    };
    rep[1] = if rep2 != 0 {
        rep2 as u32
    } else {
        saved2 as u32
    };
    iend - anchor
}
