//! The optimal parsers of levels 16 to 19 (btopt, btultra, btultra2): a binary-tree match finder
//! that reports every useful match at a position, and a shortest-path search over a price model
//! built from running symbol statistics.

use super::block::{ll_code, ml_code, Entropy, Repeat};
use super::ldm::RawSeqStore;
use super::matcher::{count, hash3_at, hash_at, read32, MatchState};
use super::seqstore::{offset_to_offbase, update_rep, SeqStore};
use crate::zstd::entropy::highbit32;
use crate::zstd::fse::{LL_BITS, ML_BITS};

const LITFREQ_ADD: u32 = 2;
const MAX_PRICE: i32 = 1 << 30;
const PREDEF_THRESHOLD: usize = 8;
const BITCOST_ACCURACY: u32 = 8;
const BITCOST_MULTIPLIER: u32 = 1 << BITCOST_ACCURACY;
pub const OPT_NUM: usize = 1 << 12;
const OPT_SIZE: usize = OPT_NUM + 3;
const MAX_LL: usize = 35;
const MAX_ML: usize = 52;
const MAX_OFF: usize = 31;
const MAX_LIT: usize = 255;

#[derive(Clone, Copy, Default)]
struct Optimal {
    price: i32,
    off: u32,
    mlen: u32,
    litlen: u32,
    rep: [u32; 3],
}

#[derive(Clone, Copy, Default)]
struct Match {
    off: u32,
    len: u32,
}

/// Symbol statistics and the base prices derived from them. They persist from block to block,
/// scaled down at the start of each one.
#[derive(Clone)]
struct Stats {
    lit_freq: [u32; MAX_LIT + 1],
    ll_freq: [u32; MAX_LL + 1],
    ml_freq: [u32; MAX_ML + 1],
    of_freq: [u32; MAX_OFF + 1],
    lit_sum: u32,
    ll_sum: u32,
    ml_sum: u32,
    of_sum: u32,
    lit_base: u32,
    ll_base: u32,
    ml_base: u32,
    of_base: u32,
    predef: bool,
}

#[inline(always)]
fn bit_weight(stat: u32) -> u32 {
    highbit32(stat + 1) * BITCOST_MULTIPLIER
}

#[inline(always)]
fn frac_weight(raw: u32) -> u32 {
    let stat = raw + 1;
    let hb = highbit32(stat);
    hb * BITCOST_MULTIPLIER + ((stat << BITCOST_ACCURACY) >> hb)
}

#[inline(always)]
fn weight<const OPT: u32>(stat: u32) -> u32 {
    if OPT > 0 {
        frac_weight(stat)
    } else {
        bit_weight(stat)
    }
}

fn downscale(table: &mut [u32], shift: u32, base_one: bool) -> u32 {
    let mut sum = 0;
    for entry in table.iter_mut() {
        let base = if base_one { 1 } else { u32::from(*entry > 0) };
        let value = base + (*entry >> shift);
        sum += value;
        *entry = value;
    }
    sum
}

fn scale(table: &mut [u32], log_target: u32) -> u32 {
    let previous: u32 = table.iter().sum();
    let factor = previous >> log_target;
    if factor <= 1 {
        return previous;
    }
    downscale(table, highbit32(factor), true)
}

impl Stats {
    fn new() -> Self {
        Stats {
            lit_freq: [0; MAX_LIT + 1],
            ll_freq: [0; MAX_LL + 1],
            ml_freq: [0; MAX_ML + 1],
            of_freq: [0; MAX_OFF + 1],
            lit_sum: 0,
            ll_sum: 0,
            ml_sum: 0,
            of_sum: 0,
            lit_base: 0,
            ll_base: 0,
            ml_base: 0,
            of_base: 0,
            predef: false,
        }
    }

    fn set_base_prices<const OPT: u32>(&mut self) {
        self.lit_base = weight::<OPT>(self.lit_sum);
        self.ll_base = weight::<OPT>(self.ll_sum);
        self.ml_base = weight::<OPT>(self.ml_sum);
        self.of_base = weight::<OPT>(self.of_sum);
    }

    /// First block: seed from the source (or the dictionary's tables); later blocks: scale down.
    fn rescale<const OPT: u32>(&mut self, src: &[u8], costs: &Entropy) {
        self.predef = false;
        if self.ll_sum == 0 {
            if src.len() <= PREDEF_THRESHOLD {
                self.predef = true;
            }
            if costs.huf.repeat == Repeat::Valid {
                self.predef = false;
                self.lit_sum = 0;
                for lit in 0..=MAX_LIT {
                    let bits = u32::from(costs.huf.table.nb_bits[lit]);
                    self.lit_freq[lit] = if bits > 0 { 1 << (11 - bits) } else { 1 };
                    self.lit_sum += self.lit_freq[lit];
                }
                let from_fse =
                    |state: &super::block::FseState, freq: &mut [u32], scale_log: u32| {
                        let mut sum = 0;
                        if let Some(encoder) = &state.encoder {
                            for (symbol, slot) in freq.iter_mut().enumerate() {
                                let bits = encoder.max_nb_bits(symbol);
                                *slot = if bits > 0 && bits < scale_log {
                                    1 << (scale_log - bits)
                                } else {
                                    1
                                };
                                sum += *slot;
                            }
                        }
                        sum
                    };
                self.ll_sum = from_fse(&costs.ll, &mut self.ll_freq, 10);
                self.ml_sum = from_fse(&costs.ml, &mut self.ml_freq, 10);
                self.of_sum = from_fse(&costs.of, &mut self.of_freq, 10);
            } else {
                self.lit_freq = [0; MAX_LIT + 1];
                for &byte in src {
                    self.lit_freq[byte as usize] += 1;
                }
                self.lit_sum = downscale(&mut self.lit_freq, 8, false);
                const BASE_LL: [u32; MAX_LL + 1] = [
                    4, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
                    1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
                ];
                self.ll_freq = BASE_LL;
                self.ll_sum = BASE_LL.iter().sum();
                self.ml_freq = [1; MAX_ML + 1];
                self.ml_sum = (MAX_ML + 1) as u32;
                const BASE_OF: [u32; MAX_OFF + 1] = [
                    6, 2, 1, 1, 2, 3, 4, 4, 4, 3, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
                    1, 1, 1, 1, 1, 1,
                ];
                self.of_freq = BASE_OF;
                self.of_sum = BASE_OF.iter().sum();
            }
        } else {
            self.lit_sum = scale(&mut self.lit_freq, 12);
            self.ll_sum = scale(&mut self.ll_freq, 11);
            self.ml_sum = scale(&mut self.ml_freq, 11);
            self.of_sum = scale(&mut self.of_freq, 11);
        }
        self.set_base_prices::<OPT>();
    }

    #[inline(always)]
    fn lit_price<const OPT: u32>(&self, byte: u8) -> u32 {
        if self.predef {
            return 6 * BITCOST_MULTIPLIER;
        }
        let max = self.lit_base.wrapping_sub(BITCOST_MULTIPLIER);
        let price = weight::<OPT>(self.lit_freq[byte as usize]).min(max);
        self.lit_base.wrapping_sub(price)
    }

    #[inline(always)]
    fn ll_price<const OPT: u32>(&self, lit_len: u32) -> u32 {
        if self.predef {
            return weight::<OPT>(lit_len);
        }
        if lit_len as usize == super::BLOCK_SIZE_MAX {
            return BITCOST_MULTIPLIER + self.ll_price::<OPT>(super::BLOCK_SIZE_MAX as u32 - 1);
        }
        let code = ll_code(lit_len) as usize;
        (u32::from(LL_BITS[code]) * BITCOST_MULTIPLIER)
            .wrapping_add(self.ll_base)
            .wrapping_sub(weight::<OPT>(self.ll_freq[code]))
    }

    #[inline(always)]
    fn match_price<const OPT: u32>(&self, off_base: u32, match_len: u32) -> u32 {
        let off_code = highbit32(off_base);
        let ml_base = match_len - 3;
        if self.predef {
            return weight::<OPT>(ml_base) + (16 + off_code) * BITCOST_MULTIPLIER;
        }
        let mut price = (off_code * BITCOST_MULTIPLIER)
            .wrapping_add(self.of_base)
            .wrapping_sub(weight::<OPT>(self.of_freq[off_code as usize]));
        if OPT < 2 && off_code >= 20 {
            price += (off_code - 19) * 2 * BITCOST_MULTIPLIER;
        }
        let code = ml_code(ml_base) as usize;
        price = price
            .wrapping_add(u32::from(ML_BITS[code]) * BITCOST_MULTIPLIER)
            .wrapping_add(self.ml_base)
            .wrapping_sub(weight::<OPT>(self.ml_freq[code]));
        price + BITCOST_MULTIPLIER / 5
    }

    fn update(&mut self, lit_len: u32, literals: &[u8], off_base: u32, match_len: u32) {
        for &byte in &literals[..lit_len as usize] {
            self.lit_freq[byte as usize] += LITFREQ_ADD;
        }
        self.lit_sum += lit_len * LITFREQ_ADD;
        self.ll_freq[ll_code(lit_len) as usize] += 1;
        self.ll_sum += 1;
        self.of_freq[highbit32(off_base) as usize] += 1;
        self.of_sum += 1;
        self.ml_freq[ml_code(match_len - 3) as usize] += 1;
        self.ml_sum += 1;
    }
}

/// The optimal parser's state for one frame.
pub struct OptState {
    stats: Stats,
    price_table: Vec<Optimal>,
    match_table: Vec<Match>,
}

impl Default for OptState {
    fn default() -> Self {
        Self::new()
    }
}

impl OptState {
    pub fn new() -> Self {
        OptState {
            stats: Stats::new(),
            price_table: vec![Optimal::default(); OPT_SIZE],
            match_table: vec![Match::default(); OPT_SIZE],
        }
    }

    /// Whether no block has been parsed yet (the statistics are still empty).
    pub fn is_fresh(&self) -> bool {
        self.stats.ll_sum == 0
    }
}

// ---------------------------------------------------------------------------------------------
// Match finder

const DUMMY: usize = usize::MAX;

#[inline(always)]
fn put(bt: &mut [u32], at: usize, value: u32) {
    if at != DUMMY {
        bt[at] = value;
    }
}

/// Adds position `ip` to the tree; returns how many positions to advance.
fn insert_bt1<const MLS: u32>(
    ms: &mut MatchState,
    buf: &[u8],
    base: u32,
    ip: usize,
    iend: usize,
    target: u32,
) -> u32 {
    let hash_log = ms.cp.hash_log;
    let bt_log = ms.cp.chain_log - 1;
    let bt_mask = (1u32 << bt_log) - 1;
    let window_low = ms.lowest_prefix_index(target, ms.cp.window_log);
    let h = hash_at::<MLS>(buf, ip, hash_log);
    let curr = ip as u32 + base;
    let bt_low = curr.saturating_sub(bt_mask);
    let mut nb_compares = 1u32 << ms.cp.search_log;
    let hash = &mut ms.hash;
    let bt = &mut ms.chain;
    let mut match_index = hash[h];
    let mut smaller = 2 * (curr & bt_mask) as usize;
    let mut larger = smaller + 1;
    let mut common_smaller = 0usize;
    let mut common_larger = 0usize;
    let mut match_end_idx = curr + 8 + 1;
    let mut best_length = 8usize;
    hash[h] = curr;
    while nb_compares > 0 && match_index >= window_low {
        let next = 2 * (match_index & bt_mask) as usize;
        let mut match_length = common_smaller.min(common_larger);
        let m = (match_index - base) as usize;
        match_length += count(buf, ip + match_length, m + match_length, iend);
        if match_length > best_length {
            best_length = match_length;
            if match_length as u32 > match_end_idx - match_index {
                match_end_idx = match_index + match_length as u32;
            }
        }
        if ip + match_length == iend {
            break;
        }
        if buf[m + match_length] < buf[ip + match_length] {
            put(bt, smaller, match_index);
            common_smaller = match_length;
            if match_index <= bt_low {
                smaller = DUMMY;
                break;
            }
            smaller = next + 1;
            match_index = bt[next + 1];
        } else {
            put(bt, larger, match_index);
            common_larger = match_length;
            if match_index <= bt_low {
                larger = DUMMY;
                break;
            }
            larger = next;
            match_index = bt[next];
        }
        nb_compares -= 1;
    }
    put(bt, smaller, 0);
    put(bt, larger, 0);
    let positions = if best_length > 384 {
        192.min(best_length as u32 - 384)
    } else {
        0
    };
    positions.max(match_end_idx - (curr + 8))
}

fn update_tree<const MLS: u32>(ms: &mut MatchState, buf: &[u8], base: u32, ip: usize, iend: usize) {
    let target = ip as u32 + base;
    let mut idx = ms.next_to_update;
    while idx < target {
        idx += insert_bt1::<MLS>(ms, buf, base, (idx - base) as usize, iend, target);
    }
    ms.next_to_update = target;
}

#[inline(always)]
fn read_min_match(buf: &[u8], at: usize, min_match: u32) -> u32 {
    if min_match == 3 {
        read32(buf, at) << 8
    } else {
        read32(buf, at)
    }
}

/// Finds the matches at `ip`, in increasing length, each longer than `length_to_beat - 1`.
#[allow(clippy::too_many_arguments)]
fn get_all_matches<const MLS: u32>(
    matches: &mut [Match],
    ms: &mut MatchState,
    next_to_update3: &mut u32,
    buf: &[u8],
    base: u32,
    ip: usize,
    ilimit: usize,
    rep: &[u32; 3],
    ll0: bool,
    length_to_beat: u32,
) -> usize {
    let curr = ip as u32 + base;
    if curr < ms.next_to_update {
        return 0;
    }
    update_tree::<MLS>(ms, buf, base, ip, ilimit);
    let sufficient_len = ms.cp.target_length.min(OPT_NUM as u32 - 1) as usize;
    let min_match = if MLS == 3 { 3 } else { 4 };
    let hash_log = ms.cp.hash_log;
    let bt_log = ms.cp.chain_log - 1;
    let bt_mask = (1u32 << bt_log) - 1;
    let bt_low = curr.saturating_sub(bt_mask);
    let window_low = ms.lowest_prefix_index(curr, ms.cp.window_log);
    let match_low = window_low.max(1);
    let dict_limit = ms.window_start;
    let h = hash_at::<MLS>(buf, ip, hash_log);
    let mut match_index = ms.hash[h];
    let mut smaller = 2 * (curr & bt_mask) as usize;
    let mut larger = smaller + 1;
    let mut common_smaller = 0usize;
    let mut common_larger = 0usize;
    let mut match_end_idx = curr + 8 + 1;
    let mut mnum = 0usize;
    let mut nb_compares = 1u32 << ms.cp.search_log;
    let mut best_length = length_to_beat as usize - 1;

    // Repeat offsets.
    let last_r = 3 + usize::from(ll0);
    for rep_code in usize::from(ll0)..last_r {
        let rep_offset = if rep_code == 3 {
            rep[0].wrapping_sub(1)
        } else {
            rep[rep_code]
        };
        let rep_index = curr.wrapping_sub(rep_offset);
        let mut rep_len = 0usize;
        if rep_offset.wrapping_sub(1) < curr - dict_limit
            && rep_index >= window_low
            && read_min_match(buf, ip, min_match)
                == read_min_match(buf, ip - rep_offset as usize, min_match)
        {
            rep_len = count(
                buf,
                ip + min_match as usize,
                ip + min_match as usize - rep_offset as usize,
                ilimit,
            ) + min_match as usize;
        }
        if rep_len > best_length {
            best_length = rep_len;
            matches[mnum] = Match {
                off: (rep_code - usize::from(ll0) + 1) as u32,
                len: rep_len as u32,
            };
            mnum += 1;
            if rep_len > sufficient_len || ip + rep_len == ilimit {
                return mnum;
            }
        }
    }

    // The three-byte table.
    if MLS == 3 && best_length < 3 {
        let log3 = ms.hash_log3;
        let mut idx = *next_to_update3;
        let target = curr;
        let h3 = hash3_at(buf, ip, log3);
        while idx < target {
            ms.hash3[hash3_at(buf, (idx - base) as usize, log3)] = idx;
            idx += 1;
        }
        *next_to_update3 = target;
        let match_index3 = ms.hash3[h3];
        if match_index3 >= match_low && curr - match_index3 < (1 << 18) {
            let m = (match_index3 - base) as usize;
            let mlen = count(buf, ip, m, ilimit);
            if mlen >= 3 {
                best_length = mlen;
                matches[0] = Match {
                    off: offset_to_offbase(curr - match_index3),
                    len: mlen as u32,
                };
                mnum = 1;
                if mlen > sufficient_len || ip + mlen == ilimit {
                    ms.next_to_update = curr + 1;
                    return 1;
                }
            }
        }
    }

    ms.hash[h] = curr;
    let bt = &mut ms.chain;
    while nb_compares > 0 && match_index >= match_low {
        let next = 2 * (match_index & bt_mask) as usize;
        let mut match_length = common_smaller.min(common_larger);
        let m = (match_index - base) as usize;
        match_length += count(buf, ip + match_length, m + match_length, ilimit);
        if match_length > best_length {
            if match_length as u32 > match_end_idx - match_index {
                match_end_idx = match_index + match_length as u32;
            }
            best_length = match_length;
            matches[mnum] = Match {
                off: offset_to_offbase(curr - match_index),
                len: match_length as u32,
            };
            mnum += 1;
            if match_length > OPT_NUM || ip + match_length == ilimit {
                break;
            }
        }
        if buf[m + match_length] < buf[ip + match_length] {
            put(bt, smaller, match_index);
            common_smaller = match_length;
            if match_index <= bt_low {
                smaller = DUMMY;
                break;
            }
            smaller = next + 1;
            match_index = bt[next + 1];
        } else {
            put(bt, larger, match_index);
            common_larger = match_length;
            if match_index <= bt_low {
                larger = DUMMY;
                break;
            }
            larger = next;
            match_index = bt[next];
        }
        nb_compares -= 1;
    }
    put(bt, smaller, 0);
    put(bt, larger, 0);
    ms.next_to_update = match_end_idx - 8;
    mnum
}

// ---------------------------------------------------------------------------------------------
// The parser

fn new_rep(rep: &[u32; 3], off_base: u32, ll0: bool) -> [u32; 3] {
    let mut out = *rep;
    update_rep(&mut out, off_base, ll0);
    out
}

/// Parses `buf[istart..iend]` into `store`; returns the number of trailing literals.
#[allow(clippy::too_many_arguments)]
/// Long-distance matches offered to the parser as candidates, not imposed on it.
struct OptLdm {
    seqs: RawSeqStore,
    start: u32,
    end: u32,
    offset: u32,
}

impl OptLdm {
    fn new(seqs: Option<&RawSeqStore>, at: u32, remaining: u32) -> Option<Self> {
        let mut found = OptLdm {
            seqs: seqs.cloned()?,
            start: 0,
            end: 0,
            offset: 0,
        };
        found.next(at, remaining);
        Some(found)
    }

    /// Finds where the next long match begins and ends in the block.
    fn next(&mut self, at: u32, block_remaining: u32) {
        if self.seqs.seqs.is_empty() || self.seqs.pos >= self.seqs.seqs.len() {
            self.start = u32::MAX;
            self.end = u32::MAX;
            return;
        }
        let current = self.seqs.seqs[self.seqs.pos];
        let block_end = at + block_remaining;
        let in_seq = self.seqs.pos_in_seq as u32;
        let literals = current.lit_len.saturating_sub(in_seq);
        let matched = if literals == 0 {
            current.match_len - (in_seq - current.lit_len)
        } else {
            current.match_len
        };
        if literals >= block_remaining {
            self.start = u32::MAX;
            self.end = u32::MAX;
            self.seqs.skip_bytes(block_remaining as usize);
            return;
        }
        self.start = at + literals;
        self.end = self.start + matched;
        self.offset = current.offset;
        if self.end > block_end {
            self.end = block_end;
            self.seqs.skip_bytes((block_end - at) as usize);
        } else {
            self.seqs.skip_bytes((literals + matched) as usize);
        }
    }

    /// Adds the long match covering `at`, if it is long enough to be the longest candidate.
    fn offer(
        &mut self,
        matches: &mut [Match],
        count: &mut usize,
        at: u32,
        block_remaining: u32,
        min_match: u32,
    ) {
        if self.seqs.seqs.is_empty() || self.seqs.pos >= self.seqs.seqs.len() {
            return;
        }
        if at >= self.end {
            if at > self.end {
                self.seqs.skip_bytes((at - self.end) as usize);
            }
            self.next(at, block_remaining);
        }
        let length = self
            .end
            .wrapping_sub(self.start)
            .wrapping_sub(at.wrapping_sub(self.start));
        if at < self.start || at >= self.end || length < min_match {
            return;
        }
        if *count == 0 || (length > matches[*count - 1].len && *count < OPT_NUM) {
            matches[*count] = Match {
                off: offset_to_offbase(self.offset),
                len: length,
            };
            *count += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compress_block<const OPT: u32, const MLS: u32>(
    ms: &mut MatchState,
    os: &mut OptState,
    costs: &Entropy,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
    ldm: Option<&RawSeqStore>,
) -> usize {
    let OptState {
        stats,
        price_table: opt,
        match_table: matches,
    } = os;
    let mut ip = istart;
    let mut anchor = istart;
    if iend - istart < 8 {
        return iend - istart;
    }
    let ilimit = iend - 8;
    let sufficient_len = ms.cp.target_length.min(OPT_NUM as u32 - 1);
    let min_match: u32 = if ms.cp.min_match == 3 { 3 } else { 4 };
    let mut next_to_update3 = ms.next_to_update;
    let mut last_stretch = Optimal::default();
    let mut ldm = OptLdm::new(ldm, 0, (iend - istart) as u32);

    stats.rescale::<OPT>(&buf[istart..iend], costs);
    if ip as u32 + base == ms.window_start {
        ip += 1;
    }

    macro_rules! ll_incprice {
        ($l:expr) => {
            stats.ll_price::<OPT>($l) as i32 - stats.ll_price::<OPT>($l - 1) as i32
        };
    }

    'outer: while ip < ilimit {
        let mut last_pos: usize;
        let mut cur: usize;
        let mut direct = false;
        let lit_len = (ip - anchor) as u32;
        {
            let ll0 = lit_len == 0;
            let nb = get_all_matches::<MLS>(
                matches,
                ms,
                &mut next_to_update3,
                buf,
                base,
                ip,
                iend,
                rep,
                ll0,
                min_match,
            );
            let mut nb = nb;
            if let Some(ldm) = ldm.as_mut() {
                ldm.offer(
                    matches,
                    &mut nb,
                    (ip - istart) as u32,
                    (iend - ip) as u32,
                    min_match,
                );
            }
            if nb == 0 {
                ip += 1;
                continue 'outer;
            }
            opt[0] = Optimal {
                price: stats.ll_price::<OPT>(lit_len) as i32,
                off: 0,
                mlen: 0,
                litlen: lit_len,
                rep: *rep,
            };
            let max_ml = matches[nb - 1].len;
            let max_off = matches[nb - 1].off;
            if max_ml > sufficient_len {
                last_stretch = Optimal {
                    litlen: 0,
                    mlen: max_ml,
                    off: max_off,
                    ..Optimal::default()
                };
                cur = 0;
                last_pos = max_ml as usize;
                direct = true;
            } else {
                cur = 1;
                let mut pos = 1usize;
                while pos < min_match as usize {
                    opt[pos].price = MAX_PRICE;
                    opt[pos].mlen = 0;
                    opt[pos].litlen = lit_len + pos as u32;
                    pos += 1;
                }
                for entry in &matches[..nb] {
                    let end = entry.len as usize;
                    while pos <= end {
                        let match_price = stats.match_price::<OPT>(entry.off, pos as u32) as i32;
                        let sequence_price = opt[0].price + match_price;
                        opt[pos].mlen = pos as u32;
                        opt[pos].off = entry.off;
                        opt[pos].litlen = 0;
                        opt[pos].price = sequence_price + stats.ll_price::<OPT>(0) as i32;
                        pos += 1;
                    }
                }
                last_pos = pos - 1;
                opt[pos].price = MAX_PRICE;
            }
        }

        if !direct {
            cur = 1;
            'positions: while cur <= last_pos {
                'body: {
                    let inr = ip + cur;
                    // Fix the current position with one literal if cheaper.
                    {
                        let litlen = opt[cur - 1].litlen + 1;
                        let price = opt[cur - 1].price
                            + stats.lit_price::<OPT>(buf[ip + cur - 1]) as i32
                            + ll_incprice!(litlen);
                        if price <= opt[cur].price {
                            let prev_match = opt[cur];
                            opt[cur] = opt[cur - 1];
                            opt[cur].litlen = litlen;
                            opt[cur].price = price;
                            if OPT >= 1
                                && prev_match.litlen == 0
                                && ll_incprice!(1) < 0
                                && ip + cur < iend
                            {
                                let with_one = prev_match.price
                                    + stats.lit_price::<OPT>(buf[ip + cur]) as i32
                                    + ll_incprice!(1);
                                let with_more = price
                                    + stats.lit_price::<OPT>(buf[ip + cur]) as i32
                                    + ll_incprice!(litlen + 1);
                                if with_one < with_more && with_one < opt[cur + 1].price {
                                    let prev = cur - prev_match.mlen as usize;
                                    let new_reps = new_rep(
                                        &opt[prev].rep,
                                        prev_match.off,
                                        opt[prev].litlen == 0,
                                    );
                                    opt[cur + 1] = prev_match;
                                    opt[cur + 1].rep = new_reps;
                                    opt[cur + 1].litlen = 1;
                                    opt[cur + 1].price = with_one;
                                    if last_pos < cur + 1 {
                                        last_pos = cur + 1;
                                    }
                                }
                            }
                        }
                    }
                    // Offset history is settled once the match is confirmed.
                    if opt[cur].litlen == 0 {
                        let prev = cur - opt[cur].mlen as usize;
                        let new_reps = new_rep(&opt[prev].rep, opt[cur].off, opt[prev].litlen == 0);
                        opt[cur].rep = new_reps;
                    }
                    if inr > ilimit {
                        break 'body;
                    }
                    if cur == last_pos {
                        break 'positions;
                    }
                    if OPT == 0
                        && opt[cur + 1].price <= opt[cur].price + (BITCOST_MULTIPLIER / 2) as i32
                    {
                        break 'body;
                    }
                    let ll0 = opt[cur].litlen == 0;
                    let base_price = opt[cur].price + stats.ll_price::<OPT>(0) as i32;
                    let cur_rep = opt[cur].rep;
                    let nb = get_all_matches::<MLS>(
                        matches,
                        ms,
                        &mut next_to_update3,
                        buf,
                        base,
                        inr,
                        iend,
                        &cur_rep,
                        ll0,
                        min_match,
                    );
                    let mut nb = nb;
                    if let Some(ldm) = ldm.as_mut() {
                        ldm.offer(
                            matches,
                            &mut nb,
                            (inr - istart) as u32,
                            (iend - inr) as u32,
                            min_match,
                        );
                    }
                    if nb == 0 {
                        break 'body;
                    }
                    let longest = matches[nb - 1].len;
                    if longest > sufficient_len
                        || cur + longest as usize >= OPT_NUM
                        || ip + cur + longest as usize >= iend
                    {
                        last_stretch = Optimal {
                            mlen: longest,
                            off: matches[nb - 1].off,
                            litlen: 0,
                            ..Optimal::default()
                        };
                        last_pos = cur + longest as usize;
                        direct = true;
                        break 'positions;
                    }
                    for match_nb in 0..nb {
                        let offset = matches[match_nb].off;
                        let last_ml = matches[match_nb].len;
                        let start_ml = if match_nb > 0 {
                            matches[match_nb - 1].len + 1
                        } else {
                            min_match
                        };
                        let mut mlen = last_ml;
                        while mlen >= start_ml {
                            let pos = cur + mlen as usize;
                            let price = base_price + stats.match_price::<OPT>(offset, mlen) as i32;
                            if pos > last_pos || price < opt[pos].price {
                                while last_pos < pos {
                                    last_pos += 1;
                                    opt[last_pos].price = MAX_PRICE;
                                    opt[last_pos].litlen = 1;
                                }
                                opt[pos].mlen = mlen;
                                opt[pos].off = offset;
                                opt[pos].litlen = 0;
                                opt[pos].price = price;
                            } else if OPT == 0 {
                                break;
                            }
                            mlen -= 1;
                        }
                    }
                    opt[last_pos + 1].price = MAX_PRICE;
                }
                cur += 1;
            }
            if !direct {
                last_stretch = opt[last_pos];
                cur = last_pos - last_stretch.mlen as usize;
            }
        }

        // The shortest path is in `opt`, as stretches ending at `last_pos`.
        if last_stretch.mlen == 0 {
            ip += last_pos;
            continue;
        }
        if last_stretch.litlen == 0 {
            *rep = new_rep(&opt[cur].rep, last_stretch.off, opt[cur].litlen == 0);
        } else {
            *rep = last_stretch.rep;
            cur -= last_stretch.litlen as usize;
        }
        // Rewrite the stretches (a match followed by literals) as sequences (literals, then a
        // match), in reverse, from `store_end` down.
        let store_end = cur + 2;
        let mut stretch_pos = cur;
        // Literals trailing the last match are not stored here: parsing resumes after the match,
        // as the reference does (its stretch is written whole, its literal count then replaced
        // by the one preceding the match).
        opt[store_end] = last_stretch;
        let mut store_start = store_end;
        loop {
            let next = opt[stretch_pos];
            opt[store_start].litlen = next.litlen;
            if next.mlen == 0 {
                break;
            }
            store_start -= 1;
            opt[store_start] = next;
            stretch_pos -= (next.litlen + next.mlen) as usize;
        }
        for entry in &opt[store_start..=store_end] {
            let llen = entry.litlen;
            let mlen = entry.mlen;
            if mlen == 0 {
                ip = anchor + llen as usize;
                continue;
            }
            stats.update(llen, &buf[anchor..], entry.off, mlen);
            store.store(buf, anchor, llen as usize, entry.off, mlen as usize);
            anchor += (llen + mlen) as usize;
            ip = anchor;
        }
        stats.set_base_prices::<OPT>();
    }
    iend - anchor
}

/// Runs the parser variant the strategy calls for.
#[allow(clippy::too_many_arguments)]
pub fn parse_block(
    ms: &mut MatchState,
    os: &mut OptState,
    costs: &Entropy,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    istart: usize,
    iend: usize,
    optimal_level: u32,
    ldm: Option<&RawSeqStore>,
) -> usize {
    macro_rules! run {
        ($opt:literal) => {
            match ms.cp.min_match.clamp(3, 6) {
                3 => compress_block::<$opt, 3>(
                    ms, os, costs, store, rep, buf, base, istart, iend, ldm,
                ),
                4 => compress_block::<$opt, 4>(
                    ms, os, costs, store, rep, buf, base, istart, iend, ldm,
                ),
                5 => compress_block::<$opt, 5>(
                    ms, os, costs, store, rep, buf, base, istart, iend, ldm,
                ),
                _ => compress_block::<$opt, 6>(
                    ms, os, costs, store, rep, buf, base, istart, iend, ldm,
                ),
            }
        };
    }
    if optimal_level == 0 {
        run!(0)
    } else {
        run!(2)
    }
}

/// Sorts the dictionary or overlap prefix `buf[..iend]` into the binary tree.
pub fn prime(ms: &mut MatchState, buf: &[u8], base: u32, iend: usize) {
    let to = iend.saturating_sub(8);
    match ms.cp.min_match.clamp(3, 6) {
        3 | 4 => update_tree::<4>(ms, buf, base, to, iend),
        5 => update_tree::<5>(ms, buf, base, to, iend),
        _ => update_tree::<6>(ms, buf, base, to, iend),
    }
}
