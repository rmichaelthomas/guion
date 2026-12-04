//! The LZMA encoder proper: symbol coding, the price tables, and the two parsers that choose
//! the symbols (a quick greedy one and the optimal one), in the manner of liblzma.

use super::matchfinder::{common_len, Match, MatchFinder, MfKind};
use super::model::*;
use super::rangeenc::*;

pub const OPTS: usize = 1 << 12;
pub const LOOP_INPUT_MAX: usize = OPTS + 1;
pub const CHUNK_MAX: usize = 1 << 16;
const NONE: u32 = u32::MAX;
const LEN_SYMBOLS: usize = 272;

#[derive(Clone, Copy, Debug)]
pub struct EncParams {
    pub lc: u32,
    pub lp: u32,
    pub pb: u32,
    pub dict_size: u32,
    pub fast: bool,
    pub nice_len: u32,
    pub mf: MfKind,
    pub depth: u32,
}

#[derive(Clone, Copy, Default)]
struct Optimal {
    state: usize,
    prev_1_is_literal: bool,
    prev_2: bool,
    pos_prev_2: u32,
    back_prev_2: u32,
    price: u32,
    pos_prev: u32,
    back_prev: u32,
    backs: [u32; REPS],
}

struct LenPrices {
    prices: Vec<u32>,
    table_size: usize,
    counters: [u32; POS_STATES_MAX],
}

impl LenPrices {
    fn new(table_size: usize) -> LenPrices {
        LenPrices {
            prices: vec![0; POS_STATES_MAX * LEN_SYMBOLS],
            table_size,
            counters: [0; POS_STATES_MAX],
        }
    }

    fn update(&mut self, probs: &LenProbs, pos_state: usize) {
        let table_size = self.table_size;
        self.counters[pos_state] = table_size as u32;
        let a0 = bit0_price(probs.choice);
        let a1 = bit1_price(probs.choice);
        let b0 = a1 + bit0_price(probs.choice2);
        let b1 = a1 + bit1_price(probs.choice2);
        let prices = &mut self.prices[pos_state * LEN_SYMBOLS..(pos_state + 1) * LEN_SYMBOLS];
        let mut i = 0;
        while i < table_size && i < 8 {
            prices[i] = a0 + bittree_price(&probs.low[pos_state], 3, i as u32);
            i += 1;
        }
        while i < table_size && i < 16 {
            prices[i] = b0 + bittree_price(&probs.mid[pos_state], 3, (i - 8) as u32);
            i += 1;
        }
        while i < table_size {
            prices[i] = b1 + bittree_price(&probs.high, 8, (i - 16) as u32);
            i += 1;
        }
    }

    #[inline(always)]
    fn price(&self, len: u32, pos_state: usize) -> u32 {
        self.prices[pos_state * LEN_SYMBOLS + (len as usize - MATCH_LEN_MIN)]
    }
}

fn encode_len(
    rc: &mut RangeEncoder,
    probs: &mut LenProbs,
    prices: &mut LenPrices,
    pos_state: usize,
    len: u32,
    fast: bool,
) {
    let mut len = len - MATCH_LEN_MIN as u32;
    if len < 8 {
        rc.bit(&mut probs.choice, 0);
        rc.bittree(&mut probs.low[pos_state], 3, len);
    } else {
        rc.bit(&mut probs.choice, 1);
        len -= 8;
        if len < 8 {
            rc.bit(&mut probs.choice2, 0);
            rc.bittree(&mut probs.mid[pos_state], 3, len);
        } else {
            rc.bit(&mut probs.choice2, 1);
            len -= 8;
            rc.bittree(&mut probs.high, 8, len);
        }
    }
    if !fast {
        prices.counters[pos_state] -= 1;
        if prices.counters[pos_state] == 0 {
            prices.update(probs, pos_state);
        }
    }
}

pub struct Lzma1Encoder {
    pub params: EncParams,
    probs: Probs,
    state: usize,
    reps: [u32; REPS],
    pub rc: RangeEncoder,
    pub uncomp_size: u64,
    pub is_initialized: bool,
    pub use_eopm: bool,
    pos_mask: u32,
    matches: [Match; MATCH_LEN_MAX + 2],
    matches_count: u32,
    longest_match_length: u32,
    opts: Vec<Optimal>,
    opts_end_index: usize,
    opts_current_index: usize,
    match_prices: LenPrices,
    rep_prices: LenPrices,
    dist_slot_prices: [[u32; 64]; LEN_STATES],
    dist_prices: [[u32; FULL_DISTANCES]; LEN_STATES],
    dist_table_size: usize,
    match_price_count: u32,
    align_prices: [u32; 16],
    align_price_count: u32,
}

pub enum Run {
    NeedInput,
    Done,
}

impl Lzma1Encoder {
    pub fn new(params: EncParams, use_eopm: bool) -> Box<Lzma1Encoder> {
        let mut log_size = 0;
        while (1u64 << log_size) < u64::from(params.dict_size) {
            log_size += 1;
        }
        let nice = params.nice_len.max(params.mf.hash_bytes()) as usize;
        let table_size = nice + 1 - MATCH_LEN_MIN;
        let mut e = Box::new(Lzma1Encoder {
            params,
            probs: Probs::new(params.lc, params.lp),
            state: 0,
            reps: [0; REPS],
            rc: RangeEncoder::new(),
            uncomp_size: 0,
            is_initialized: false,
            use_eopm,
            pos_mask: (1 << params.pb) - 1,
            matches: [Match::default(); MATCH_LEN_MAX + 2],
            matches_count: 0,
            longest_match_length: 0,
            opts: if params.fast {
                Vec::new()
            } else {
                vec![Optimal::default(); OPTS + 2]
            },
            opts_end_index: 0,
            opts_current_index: 0,
            match_prices: LenPrices::new(table_size.min(LEN_SYMBOLS)),
            rep_prices: LenPrices::new(table_size.min(LEN_SYMBOLS)),
            dist_slot_prices: [[0; 64]; LEN_STATES],
            dist_prices: [[0; FULL_DISTANCES]; LEN_STATES],
            dist_table_size: (log_size * 2) as usize,
            match_price_count: 0,
            align_prices: [0; 16],
            align_price_count: 0,
        });
        e.reset();
        e
    }

    /// Back to the state of a fresh stream (the position count stays).
    pub fn reset(&mut self) {
        self.rc.reset();
        self.state = 0;
        self.reps = [0; REPS];
        self.probs.reset();
        if !self.params.fast {
            for ps in 0..(1usize << self.params.pb) {
                self.match_prices.update(&self.probs.len, ps);
                self.rep_prices.update(&self.probs.rep_len, ps);
            }
        }
        self.match_price_count = u32::MAX / 2;
        self.align_price_count = u32::MAX / 2;
        self.opts_end_index = 0;
        self.opts_current_index = 0;
    }

    #[inline(always)]
    fn lit_base(&self, pos: u32, prev: u8) -> usize {
        let lp_mask = (1usize << self.params.lp) - 1;
        0x300
            * (((pos as usize & lp_mask) << self.params.lc)
                + (usize::from(prev) >> (8 - self.params.lc)))
    }

    // ----- encoding of symbols -----

    fn encode_literal(&mut self, mf: &MatchFinder, position: u32) {
        let at = mf.read_pos - mf.read_ahead;
        let cur = mf.buf[at];
        let prev = if at > 0 { mf.buf[at - 1] } else { 0 };
        let base = self.lit_base(position, prev);
        let lit = &mut self.probs.literal[base..base + 0x300];
        if self.state < 7 {
            self.state = state_after_literal(self.state);
            self.rc.bittree(lit, 8, u32::from(cur));
        } else {
            self.state = state_after_literal(self.state);
            let mut match_byte = u32::from(mf.buf[at - self.reps[0] as usize - 1]);
            let mut offset = 0x100u32;
            let mut symbol = u32::from(cur) + 0x100;
            loop {
                match_byte <<= 1;
                let match_bit = match_byte & offset;
                let idx = (offset + match_bit + (symbol >> 8)) as usize;
                let bit = (symbol >> 7) & 1;
                self.rc.bit(&mut lit[idx], bit);
                symbol <<= 1;
                offset &= !(match_byte ^ symbol);
                if symbol >= 0x10000 {
                    break;
                }
            }
        }
    }

    fn encode_match(&mut self, pos_state: usize, distance: u32, len: u32) {
        self.state = state_after_match(self.state);
        encode_len(
            &mut self.rc,
            &mut self.probs.len,
            &mut self.match_prices,
            pos_state,
            len,
            self.params.fast,
        );
        let dist_slot = pos_slot_of(distance);
        let dist_state = len_state(len as usize);
        self.rc
            .bittree(&mut self.probs.pos_slot[dist_state], 6, dist_slot);
        if dist_slot >= 4 {
            let footer_bits = (dist_slot >> 1) - 1;
            let base = (2 | (dist_slot & 1)) << footer_bits;
            let reduced = distance.wrapping_sub(base);
            if dist_slot < END_POS_MODEL_INDEX as u32 {
                let at = (base - dist_slot) as usize;
                self.rc
                    .bittree_reverse(&mut self.probs.pos_special[at..], footer_bits, reduced);
            } else {
                self.rc
                    .direct(reduced >> ALIGN_BITS, footer_bits - ALIGN_BITS);
                self.rc
                    .bittree_reverse(&mut self.probs.align, ALIGN_BITS, reduced & 15);
                self.align_price_count += 1;
            }
        }
        self.reps[3] = self.reps[2];
        self.reps[2] = self.reps[1];
        self.reps[1] = self.reps[0];
        self.reps[0] = distance;
        self.match_price_count += 1;
    }

    fn encode_rep(&mut self, pos_state: usize, rep: u32, len: u32) {
        let s = self.state;
        if rep == 0 {
            self.rc.bit(&mut self.probs.is_rep_g0[s], 0);
            self.rc.bit(
                &mut self.probs.is_rep0_long[s][pos_state],
                u32::from(len != 1),
            );
        } else {
            let distance = self.reps[rep as usize];
            self.rc.bit(&mut self.probs.is_rep_g0[s], 1);
            if rep == 1 {
                self.rc.bit(&mut self.probs.is_rep_g1[s], 0);
            } else {
                self.rc.bit(&mut self.probs.is_rep_g1[s], 1);
                self.rc.bit(&mut self.probs.is_rep_g2[s], rep - 2);
                if rep == 3 {
                    self.reps[3] = self.reps[2];
                }
                self.reps[2] = self.reps[1];
            }
            self.reps[1] = self.reps[0];
            self.reps[0] = distance;
        }
        if len == 1 {
            self.state = state_after_short_rep(self.state);
        } else {
            encode_len(
                &mut self.rc,
                &mut self.probs.rep_len,
                &mut self.rep_prices,
                pos_state,
                len,
                self.params.fast,
            );
            self.state = state_after_rep(self.state);
        }
    }

    fn encode_symbol(&mut self, mf: &mut MatchFinder, back: u32, len: u32, position: u32) {
        let pos_state = (position & self.pos_mask) as usize;
        if back == NONE {
            self.rc
                .bit(&mut self.probs.is_match[self.state][pos_state], 0);
            self.encode_literal(mf, position);
        } else {
            self.rc
                .bit(&mut self.probs.is_match[self.state][pos_state], 1);
            if back < REPS as u32 {
                self.rc.bit(&mut self.probs.is_rep[self.state], 1);
                self.encode_rep(pos_state, back, len);
            } else {
                self.rc.bit(&mut self.probs.is_rep[self.state], 0);
                self.encode_match(pos_state, back - REPS as u32, len);
            }
        }
        mf.read_ahead -= len as usize;
    }

    fn encode_eopm(&mut self, position: u32) {
        let pos_state = (position & self.pos_mask) as usize;
        self.rc
            .bit(&mut self.probs.is_match[self.state][pos_state], 1);
        self.rc.bit(&mut self.probs.is_rep[self.state], 0);
        self.encode_match(pos_state, u32::MAX, MATCH_LEN_MIN as u32);
    }

    /// Runs the encoder over what the match finder holds. With a `limit` (LZMA2) it stops when
    /// the chunk is full; returns `NeedInput` if it ran out of data before finishing.
    pub fn run(&mut self, mf: &mut MatchFinder, limit: usize, finish: bool) -> Run {
        if !self.is_initialized {
            if mf.read_pos == mf.read_limit() {
                if !finish {
                    return Run::NeedInput;
                }
            } else {
                mf.skip(1);
                mf.read_ahead = 0;
                self.rc.bit(&mut self.probs.is_match[0][0], 0);
                let first = u32::from(mf.buf[0]);
                self.rc.bittree(&mut self.probs.literal[0..0x300], 8, first);
                self.uncomp_size += 1;
            }
            self.is_initialized = true;
        }
        loop {
            if limit != usize::MAX
                && (mf.read_pos - mf.read_ahead >= limit
                    || self.rc.pending() >= CHUNK_MAX - LOOP_INPUT_MAX)
            {
                break;
            }
            if mf.read_pos >= mf.read_limit() {
                if !finish {
                    return Run::NeedInput;
                }
                if mf.read_ahead == 0 {
                    break;
                }
            }
            let (back, len) = if self.params.fast {
                self.optimum_fast(mf)
            } else {
                self.optimum_normal(mf, self.uncomp_size as u32)
            };
            self.encode_symbol(mf, back, len, self.uncomp_size as u32);
            self.uncomp_size += u64::from(len);
        }
        if self.use_eopm {
            self.encode_eopm(self.uncomp_size as u32);
        }
        self.rc.flush();
        Run::Done
    }

    // ----- the greedy parser -----

    fn optimum_fast(&mut self, mf: &mut MatchFinder) -> (u32, u32) {
        let nice_len = mf.nice_len;
        let (mut len_main, mut matches_count);
        if mf.read_ahead == 0 {
            let (best, count) = mf.find(&mut self.matches);
            len_main = best;
            matches_count = count;
        } else {
            len_main = self.longest_match_length;
            matches_count = self.matches_count;
        }
        let buf = mf.read_pos - 1;
        let buf_avail = (mf.avail() + 1).min(MATCH_LEN_MAX);
        if buf_avail < 2 {
            return (NONE, 1);
        }
        let mut rep_len = 0u32;
        let mut rep_index = 0u32;
        for i in 0..REPS {
            let back = self.reps[i] as usize + 1;
            if back > buf {
                continue;
            }
            let back_pos = buf - back;
            if mf.buf[buf] != mf.buf[back_pos] || mf.buf[buf + 1] != mf.buf[back_pos + 1] {
                continue;
            }
            let len = common_len(&mf.buf, buf, back_pos, 2, buf_avail) as u32;
            if len >= nice_len {
                mf.skip(len as usize - 1);
                return (i as u32, len);
            }
            if len > rep_len {
                rep_index = i as u32;
                rep_len = len;
            }
        }
        if len_main >= nice_len {
            let dist = self.matches[matches_count as usize - 1].dist;
            mf.skip(len_main as usize - 1);
            return (dist + REPS as u32, len_main);
        }
        let mut back_main = 0u32;
        if len_main >= 2 {
            back_main = self.matches[matches_count as usize - 1].dist;
            while matches_count > 1 && len_main == self.matches[matches_count as usize - 2].len + 1
            {
                if (back_main >> 7) <= self.matches[matches_count as usize - 2].dist {
                    break;
                }
                matches_count -= 1;
                len_main = self.matches[matches_count as usize - 1].len;
                back_main = self.matches[matches_count as usize - 1].dist;
            }
            if len_main == 2 && back_main >= 0x80 {
                len_main = 1;
            }
        }
        if rep_len >= 2
            && (rep_len + 1 >= len_main
                || (rep_len + 2 >= len_main && back_main > (1 << 9))
                || (rep_len + 3 >= len_main && back_main > (1 << 15)))
        {
            mf.skip(rep_len as usize - 1);
            return (rep_index, rep_len);
        }
        if len_main < 2 || buf_avail <= 2 {
            return (NONE, 1);
        }
        let (best, count) = mf.find(&mut self.matches);
        self.longest_match_length = best;
        self.matches_count = count;
        if self.longest_match_length >= 2 {
            let new_dist = self.matches[self.matches_count as usize - 1].dist;
            let lml = self.longest_match_length;
            if (lml >= len_main && new_dist < back_main)
                || (lml == len_main + 1 && (new_dist >> 7) <= back_main)
                || lml > len_main + 1
                || (lml + 1 >= len_main && len_main >= 3 && (back_main >> 7) > new_dist)
            {
                return (NONE, 1);
            }
        }
        let buf = buf + 1;
        let limit = len_main.saturating_sub(1).max(2) as usize;
        for i in 0..REPS {
            let back = self.reps[i] as usize + 1;
            if back > buf {
                continue;
            }
            let b = buf - back;
            if mf.buf[buf..buf + limit] == mf.buf[b..b + limit] {
                return (NONE, 1);
            }
        }
        mf.skip(len_main as usize - 2);
        (back_main + REPS as u32, len_main)
    }

    // ----- prices -----

    fn literal_price(
        &self,
        pos: u32,
        prev: u8,
        match_mode: bool,
        match_byte: u32,
        symbol: u32,
    ) -> u32 {
        let base = self.lit_base(pos, prev);
        let sub = &self.probs.literal[base..base + 0x300];
        if !match_mode {
            bittree_price(sub, 8, symbol)
        } else {
            let mut price = 0;
            let mut offset = 0x100u32;
            let mut symbol = symbol + 0x100;
            let mut match_byte = match_byte;
            loop {
                match_byte <<= 1;
                let match_bit = match_byte & offset;
                let idx = (offset + match_bit + (symbol >> 8)) as usize;
                let bit = (symbol >> 7) & 1;
                price += bit_price(sub[idx], bit);
                symbol <<= 1;
                offset &= !(match_byte ^ symbol);
                if symbol >= 0x10000 {
                    break;
                }
            }
            price
        }
    }

    #[inline(always)]
    fn short_rep_price(&self, state: usize, pos_state: usize) -> u32 {
        bit0_price(self.probs.is_rep_g0[state])
            + bit0_price(self.probs.is_rep0_long[state][pos_state])
    }

    #[inline(always)]
    fn pure_rep_price(&self, rep_index: u32, state: usize, pos_state: usize) -> u32 {
        if rep_index == 0 {
            bit0_price(self.probs.is_rep_g0[state])
                + bit1_price(self.probs.is_rep0_long[state][pos_state])
        } else {
            let mut price = bit1_price(self.probs.is_rep_g0[state]);
            if rep_index == 1 {
                price += bit0_price(self.probs.is_rep_g1[state]);
            } else {
                price += bit1_price(self.probs.is_rep_g1[state]);
                price += bit_price(self.probs.is_rep_g2[state], rep_index - 2);
            }
            price
        }
    }

    #[inline(always)]
    fn rep_price(&self, rep_index: u32, len: u32, state: usize, pos_state: usize) -> u32 {
        self.rep_prices.price(len, pos_state) + self.pure_rep_price(rep_index, state, pos_state)
    }

    #[inline(always)]
    fn dist_len_price(&self, dist: u32, len: u32, pos_state: usize) -> u32 {
        let dist_state = len_state(len as usize);
        let mut price = if (dist as usize) < FULL_DISTANCES {
            self.dist_prices[dist_state][dist as usize]
        } else {
            let slot = pos_slot_of(dist) as usize;
            self.dist_slot_prices[dist_state][slot] + self.align_prices[(dist & 15) as usize]
        };
        price += self.match_prices.price(len, pos_state);
        price
    }

    fn fill_dist_prices(&mut self) {
        let table = self.dist_table_size.min(64);
        for dist_state in 0..LEN_STATES {
            for slot in 0..table {
                self.dist_slot_prices[dist_state][slot] =
                    bittree_price(&self.probs.pos_slot[dist_state], 6, slot as u32);
            }
            for slot in END_POS_MODEL_INDEX..table {
                self.dist_slot_prices[dist_state][slot] +=
                    direct_price(((slot as u32 >> 1) - 1) - ALIGN_BITS);
            }
            for i in 0..4 {
                self.dist_prices[dist_state][i] = self.dist_slot_prices[dist_state][i];
            }
        }
        for i in 4..FULL_DISTANCES {
            let slot = pos_slot_of(i as u32);
            let footer_bits = (slot >> 1) - 1;
            let base = (2 | (slot & 1)) << footer_bits;
            let at = (base - slot) as usize;
            let price =
                bittree_reverse_price(&self.probs.pos_special[at..], footer_bits, i as u32 - base);
            for dist_state in 0..LEN_STATES {
                self.dist_prices[dist_state][i] =
                    price + self.dist_slot_prices[dist_state][slot as usize];
            }
        }
        self.match_price_count = 0;
    }

    fn fill_align_prices(&mut self) {
        for i in 0..16 {
            self.align_prices[i] = bittree_reverse_price(&self.probs.align, ALIGN_BITS, i as u32);
        }
        self.align_price_count = 0;
    }

    // ----- the optimal parser -----

    fn backward(&mut self, mut cur: usize) -> (u32, u32) {
        self.opts_end_index = cur;
        let mut pos_mem = self.opts[cur].pos_prev as usize;
        let mut back_mem = self.opts[cur].back_prev;
        loop {
            if self.opts[cur].prev_1_is_literal {
                self.opts[pos_mem].back_prev = NONE;
                self.opts[pos_mem].prev_1_is_literal = false;
                self.opts[pos_mem].pos_prev = pos_mem as u32 - 1;
                if self.opts[cur].prev_2 {
                    self.opts[pos_mem - 1].prev_1_is_literal = false;
                    self.opts[pos_mem - 1].pos_prev = self.opts[cur].pos_prev_2;
                    self.opts[pos_mem - 1].back_prev = self.opts[cur].back_prev_2;
                }
            }
            let pos_prev = pos_mem;
            let back_cur = back_mem;
            back_mem = self.opts[pos_prev].back_prev;
            pos_mem = self.opts[pos_prev].pos_prev as usize;
            self.opts[pos_prev].back_prev = back_cur;
            self.opts[pos_prev].pos_prev = cur as u32;
            cur = pos_prev;
            if cur == 0 {
                break;
            }
        }
        self.opts_current_index = self.opts[0].pos_prev as usize;
        (self.opts[0].back_prev, self.opts[0].pos_prev)
    }

    /// Returns `Err((back, len))` when the parse is already decided, or the end index.
    fn helper1(&mut self, mf: &mut MatchFinder, position: u32) -> Result<usize, (u32, u32)> {
        let nice_len = mf.nice_len;
        let (len_main, matches_count);
        if mf.read_ahead == 0 {
            let (best, count) = mf.find(&mut self.matches);
            len_main = best;
            matches_count = count;
        } else {
            len_main = self.longest_match_length;
            matches_count = self.matches_count;
        }
        let buf_avail = (mf.avail() + 1).min(MATCH_LEN_MAX);
        if buf_avail < 2 {
            return Err((NONE, 1));
        }
        let buf = mf.read_pos - 1;
        let mut rep_lens = [0u32; REPS];
        let mut rep_max_index = 0usize;
        for i in 0..REPS {
            let back = self.reps[i] as usize + 1;
            if back > buf {
                rep_lens[i] = 0;
                continue;
            }
            let b = buf - back;
            if mf.buf[buf] != mf.buf[b] || mf.buf[buf + 1] != mf.buf[b + 1] {
                rep_lens[i] = 0;
                continue;
            }
            rep_lens[i] = common_len(&mf.buf, buf, b, 2, buf_avail) as u32;
            if rep_lens[i] > rep_lens[rep_max_index] {
                rep_max_index = i;
            }
        }
        if rep_lens[rep_max_index] >= nice_len {
            let len = rep_lens[rep_max_index];
            mf.skip(len as usize - 1);
            return Err((rep_max_index as u32, len));
        }
        if len_main >= nice_len {
            let dist = self.matches[matches_count as usize - 1].dist;
            mf.skip(len_main as usize - 1);
            return Err((dist + REPS as u32, len_main));
        }
        let current_byte = mf.buf[buf];
        let r0 = self.reps[0] as usize + 1;
        let match_byte = if r0 <= buf { mf.buf[buf - r0] } else { 0 };
        if len_main < 2 && current_byte != match_byte && rep_lens[rep_max_index] < 2 {
            return Err((NONE, 1));
        }
        self.opts[0].state = self.state;
        let pos_state = (position & self.pos_mask) as usize;
        let prev = if buf > 0 { mf.buf[buf - 1] } else { 0 };
        self.opts[1].price = bit0_price(self.probs.is_match[self.state][pos_state])
            + self.literal_price(
                position,
                prev,
                self.state >= 7,
                u32::from(match_byte),
                u32::from(current_byte),
            );
        self.opts[1].back_prev = NONE;
        self.opts[1].prev_1_is_literal = false;
        let match_price = bit1_price(self.probs.is_match[self.state][pos_state]);
        let rep_match_price = match_price + bit1_price(self.probs.is_rep[self.state]);
        if match_byte == current_byte {
            let short_rep_price = rep_match_price + self.short_rep_price(self.state, pos_state);
            if short_rep_price < self.opts[1].price {
                self.opts[1].price = short_rep_price;
                self.opts[1].back_prev = 0;
                self.opts[1].prev_1_is_literal = false;
            }
        }
        let len_end = len_main.max(rep_lens[rep_max_index]) as usize;
        if len_end < 2 {
            return Err((self.opts[1].back_prev, 1));
        }
        self.opts[1].pos_prev = 0;
        for i in 0..REPS {
            self.opts[0].backs[i] = self.reps[i];
        }
        let mut len = len_end;
        loop {
            self.opts[len].price = INFINITY_PRICE;
            len -= 1;
            if len < 2 {
                break;
            }
        }
        for i in 0..REPS {
            let mut rep_len = rep_lens[i];
            if rep_len < 2 {
                continue;
            }
            let price = rep_match_price + self.pure_rep_price(i as u32, self.state, pos_state);
            loop {
                let cur_and_len_price = price + self.rep_prices.price(rep_len, pos_state);
                let o = &mut self.opts[rep_len as usize];
                if cur_and_len_price < o.price {
                    o.price = cur_and_len_price;
                    o.pos_prev = 0;
                    o.back_prev = i as u32;
                    o.prev_1_is_literal = false;
                }
                rep_len -= 1;
                if rep_len < 2 {
                    break;
                }
            }
        }
        let normal_match_price = match_price + bit0_price(self.probs.is_rep[self.state]);
        let mut len = if rep_lens[0] >= 2 { rep_lens[0] + 1 } else { 2 };
        if len <= len_main {
            let mut i = 0usize;
            while len > self.matches[i].len {
                i += 1;
            }
            loop {
                let dist = self.matches[i].dist;
                let cur_and_len_price =
                    normal_match_price + self.dist_len_price(dist, len, pos_state);
                let o = &mut self.opts[len as usize];
                if cur_and_len_price < o.price {
                    o.price = cur_and_len_price;
                    o.pos_prev = 0;
                    o.back_prev = dist + REPS as u32;
                    o.prev_1_is_literal = false;
                }
                if len == self.matches[i].len {
                    i += 1;
                    if i == matches_count as usize {
                        break;
                    }
                }
                len += 1;
            }
        }
        Ok(len_end)
    }

    #[allow(clippy::too_many_arguments)]
    fn helper2(
        &mut self,
        mf: &MatchFinder,
        reps: &mut [u32; REPS],
        buf: usize,
        mut len_end: usize,
        position: u32,
        cur: usize,
        nice_len: u32,
        buf_avail_full: usize,
    ) -> usize {
        let mut matches_count = self.matches_count;
        let mut new_len = self.longest_match_length;
        let mut pos_prev = self.opts[cur].pos_prev as usize;
        let mut state;
        if self.opts[cur].prev_1_is_literal {
            pos_prev -= 1;
            if self.opts[cur].prev_2 {
                state = self.opts[self.opts[cur].pos_prev_2 as usize].state;
                if self.opts[cur].back_prev_2 < REPS as u32 {
                    state = state_after_rep(state);
                } else {
                    state = state_after_match(state);
                }
            } else {
                state = self.opts[pos_prev].state;
            }
            state = state_after_literal(state);
        } else {
            state = self.opts[pos_prev].state;
        }
        if pos_prev == cur - 1 {
            if self.opts[cur].back_prev == 0 {
                state = state_after_short_rep(state);
            } else {
                state = state_after_literal(state);
            }
        } else {
            let pos;
            if self.opts[cur].prev_1_is_literal && self.opts[cur].prev_2 {
                pos_prev = self.opts[cur].pos_prev_2 as usize;
                pos = self.opts[cur].back_prev_2;
                state = state_after_rep(state);
            } else {
                pos = self.opts[cur].back_prev;
                if pos < REPS as u32 {
                    state = state_after_rep(state);
                } else {
                    state = state_after_match(state);
                }
            }
            let backs = self.opts[pos_prev].backs;
            if pos < REPS as u32 {
                reps[0] = backs[pos as usize];
                let mut i = 1;
                while i <= pos as usize {
                    reps[i] = backs[i - 1];
                    i += 1;
                }
                while i < REPS {
                    reps[i] = backs[i];
                    i += 1;
                }
            } else {
                reps[0] = pos - REPS as u32;
                for i in 1..REPS {
                    reps[i] = backs[i - 1];
                }
            }
        }
        self.opts[cur].state = state;
        self.opts[cur].backs = *reps;
        let cur_price = self.opts[cur].price;
        let current_byte = mf.buf[buf];
        let r0 = reps[0] as usize + 1;
        let match_byte = if r0 <= buf { mf.buf[buf - r0] } else { 0 };
        let pos_state = (position & self.pos_mask) as usize;
        let prev = if buf > 0 { mf.buf[buf - 1] } else { 0 };
        let cur_and_1_price = cur_price
            + bit0_price(self.probs.is_match[state][pos_state])
            + self.literal_price(
                position,
                prev,
                state >= 7,
                u32::from(match_byte),
                u32::from(current_byte),
            );
        let mut next_is_literal = false;
        if cur_and_1_price < self.opts[cur + 1].price {
            let o = &mut self.opts[cur + 1];
            o.price = cur_and_1_price;
            o.pos_prev = cur as u32;
            o.back_prev = NONE;
            o.prev_1_is_literal = false;
            next_is_literal = true;
        }
        let match_price = cur_price + bit1_price(self.probs.is_match[state][pos_state]);
        let rep_match_price = match_price + bit1_price(self.probs.is_rep[state]);
        if match_byte == current_byte
            && !((self.opts[cur + 1].pos_prev as usize) < cur && self.opts[cur + 1].back_prev == 0)
        {
            let short_rep_price = rep_match_price + self.short_rep_price(state, pos_state);
            if short_rep_price <= self.opts[cur + 1].price {
                let o = &mut self.opts[cur + 1];
                o.price = short_rep_price;
                o.pos_prev = cur as u32;
                o.back_prev = 0;
                o.prev_1_is_literal = false;
                next_is_literal = true;
            }
        }
        if buf_avail_full < 2 {
            return len_end;
        }
        let buf_avail = buf_avail_full.min(nice_len as usize);
        if !next_is_literal && match_byte != current_byte && r0 <= buf {
            let buf_back = buf - r0;
            let limit = buf_avail_full.min(nice_len as usize + 1);
            let len_test = common_len(&mf.buf, buf, buf_back, 1, limit) as u32 - 1;
            if len_test >= 2 {
                let state_2 = state_after_literal(state);
                let pos_state_next = ((position + 1) & self.pos_mask) as usize;
                let next_rep_match_price = cur_and_1_price
                    + bit1_price(self.probs.is_match[state_2][pos_state_next])
                    + bit1_price(self.probs.is_rep[state_2]);
                let offset = cur + 1 + len_test as usize;
                while len_end < offset {
                    len_end += 1;
                    self.opts[len_end].price = INFINITY_PRICE;
                }
                let cur_and_len_price =
                    next_rep_match_price + self.rep_price(0, len_test, state_2, pos_state_next);
                if cur_and_len_price < self.opts[offset].price {
                    let o = &mut self.opts[offset];
                    o.price = cur_and_len_price;
                    o.pos_prev = cur as u32 + 1;
                    o.back_prev = 0;
                    o.prev_1_is_literal = true;
                    o.prev_2 = false;
                }
            }
        }
        let mut start_len = 2u32;
        for rep_index in 0..REPS {
            let back = reps[rep_index] as usize + 1;
            if back > buf {
                continue;
            }
            let buf_back = buf - back;
            if mf.buf[buf] != mf.buf[buf_back] || mf.buf[buf + 1] != mf.buf[buf_back + 1] {
                continue;
            }
            let mut len_test = common_len(&mf.buf, buf, buf_back, 2, buf_avail) as u32;
            while len_end < cur + len_test as usize {
                len_end += 1;
                self.opts[len_end].price = INFINITY_PRICE;
            }
            let len_test_temp = len_test;
            let price = rep_match_price + self.pure_rep_price(rep_index as u32, state, pos_state);
            loop {
                let cur_and_len_price = price + self.rep_prices.price(len_test, pos_state);
                let o = &mut self.opts[cur + len_test as usize];
                if cur_and_len_price < o.price {
                    o.price = cur_and_len_price;
                    o.pos_prev = cur as u32;
                    o.back_prev = rep_index as u32;
                    o.prev_1_is_literal = false;
                }
                len_test -= 1;
                if len_test < 2 {
                    break;
                }
            }
            len_test = len_test_temp;
            if rep_index == 0 {
                start_len = len_test + 1;
            }
            let mut len_test_2 = len_test + 1;
            let limit = buf_avail_full.min((len_test_2 + nice_len) as usize);
            if (len_test_2 as usize) < limit {
                len_test_2 = common_len(&mf.buf, buf, buf_back, len_test_2 as usize, limit) as u32;
            }
            len_test_2 -= len_test + 1;
            if len_test_2 >= 2 {
                let mut state_2 = state_after_rep(state);
                let mut pos_state_next = ((position + len_test) & self.pos_mask) as usize;
                let cur_and_len_literal_price = price
                    + self.rep_prices.price(len_test, pos_state)
                    + bit0_price(self.probs.is_match[state_2][pos_state_next])
                    + self.literal_price(
                        position + len_test,
                        mf.buf[buf + len_test as usize - 1],
                        true,
                        u32::from(mf.buf[buf_back + len_test as usize]),
                        u32::from(mf.buf[buf + len_test as usize]),
                    );
                state_2 = state_after_literal(state_2);
                pos_state_next = ((position + len_test + 1) & self.pos_mask) as usize;
                let next_rep_match_price = cur_and_len_literal_price
                    + bit1_price(self.probs.is_match[state_2][pos_state_next])
                    + bit1_price(self.probs.is_rep[state_2]);
                let offset = cur + len_test as usize + 1 + len_test_2 as usize;
                while len_end < offset {
                    len_end += 1;
                    self.opts[len_end].price = INFINITY_PRICE;
                }
                let cur_and_len_price =
                    next_rep_match_price + self.rep_price(0, len_test_2, state_2, pos_state_next);
                if cur_and_len_price < self.opts[offset].price {
                    let o = &mut self.opts[offset];
                    o.price = cur_and_len_price;
                    o.pos_prev = (cur + len_test as usize + 1) as u32;
                    o.back_prev = 0;
                    o.prev_1_is_literal = true;
                    o.prev_2 = true;
                    o.pos_prev_2 = cur as u32;
                    o.back_prev_2 = rep_index as u32;
                }
            }
        }
        if new_len as usize > buf_avail {
            new_len = buf_avail as u32;
            matches_count = 0;
            while new_len > self.matches[matches_count as usize].len {
                matches_count += 1;
            }
            self.matches[matches_count as usize].len = new_len;
            matches_count += 1;
        }
        if new_len >= start_len {
            let normal_match_price = match_price + bit0_price(self.probs.is_rep[state]);
            while len_end < cur + new_len as usize {
                len_end += 1;
                self.opts[len_end].price = INFINITY_PRICE;
            }
            let mut i = 0usize;
            while start_len > self.matches[i].len {
                i += 1;
            }
            let mut len_test = start_len;
            loop {
                let cur_back = self.matches[i].dist;
                let mut cur_and_len_price =
                    normal_match_price + self.dist_len_price(cur_back, len_test, pos_state);
                {
                    let o = &mut self.opts[cur + len_test as usize];
                    if cur_and_len_price < o.price {
                        o.price = cur_and_len_price;
                        o.pos_prev = cur as u32;
                        o.back_prev = cur_back + REPS as u32;
                        o.prev_1_is_literal = false;
                    }
                }
                if len_test == self.matches[i].len {
                    let buf_back = buf - (cur_back as usize + 1);
                    let mut len_test_2 = len_test + 1;
                    let limit = buf_avail_full.min((len_test_2 + nice_len) as usize);
                    if (len_test_2 as usize) < limit {
                        len_test_2 =
                            common_len(&mf.buf, buf, buf_back, len_test_2 as usize, limit) as u32;
                    }
                    len_test_2 -= len_test + 1;
                    if len_test_2 >= 2 {
                        let mut state_2 = state_after_match(state);
                        let mut pos_state_next = ((position + len_test) & self.pos_mask) as usize;
                        let cur_and_len_literal_price = cur_and_len_price
                            + bit0_price(self.probs.is_match[state_2][pos_state_next])
                            + self.literal_price(
                                position + len_test,
                                mf.buf[buf + len_test as usize - 1],
                                true,
                                u32::from(mf.buf[buf_back + len_test as usize]),
                                u32::from(mf.buf[buf + len_test as usize]),
                            );
                        state_2 = state_after_literal(state_2);
                        pos_state_next = (pos_state_next + 1) & self.pos_mask as usize;
                        let next_rep_match_price = cur_and_len_literal_price
                            + bit1_price(self.probs.is_match[state_2][pos_state_next])
                            + bit1_price(self.probs.is_rep[state_2]);
                        let offset = cur + len_test as usize + 1 + len_test_2 as usize;
                        while len_end < offset {
                            len_end += 1;
                            self.opts[len_end].price = INFINITY_PRICE;
                        }
                        cur_and_len_price = next_rep_match_price
                            + self.rep_price(0, len_test_2, state_2, pos_state_next);
                        if cur_and_len_price < self.opts[offset].price {
                            let o = &mut self.opts[offset];
                            o.price = cur_and_len_price;
                            o.pos_prev = (cur + len_test as usize + 1) as u32;
                            o.back_prev = 0;
                            o.prev_1_is_literal = true;
                            o.prev_2 = true;
                            o.pos_prev_2 = cur as u32;
                            o.back_prev_2 = cur_back + REPS as u32;
                        }
                    }
                    i += 1;
                    if i == matches_count as usize {
                        break;
                    }
                }
                len_test += 1;
            }
        }
        len_end
    }

    fn optimum_normal(&mut self, mf: &mut MatchFinder, position: u32) -> (u32, u32) {
        if self.opts_end_index != self.opts_current_index {
            let cur = self.opts_current_index;
            let len = self.opts[cur].pos_prev - cur as u32;
            let back = self.opts[cur].back_prev;
            self.opts_current_index = self.opts[cur].pos_prev as usize;
            return (back, len);
        }
        if mf.read_ahead == 0 {
            if self.match_price_count >= (1 << 7) {
                self.fill_dist_prices();
            }
            if self.align_price_count >= 16 {
                self.fill_align_prices();
            }
        }
        let mut len_end = match self.helper1(mf, position) {
            Ok(end) => end,
            Err(result) => return result,
        };
        let mut reps = self.reps;
        let mut cur = 1usize;
        while cur < len_end {
            let (best, count) = mf.find(&mut self.matches);
            self.longest_match_length = best;
            self.matches_count = count;
            if self.longest_match_length >= mf.nice_len {
                break;
            }
            let buf = mf.read_pos - 1;
            let avail_full = (mf.avail() + 1).min(OPTS - 1 - cur);
            len_end = self.helper2(
                mf,
                &mut reps,
                buf,
                len_end,
                position + cur as u32,
                cur,
                mf.nice_len,
                avail_full,
            );
            cur += 1;
        }
        self.backward(cur)
    }
}
