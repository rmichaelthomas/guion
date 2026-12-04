//! The LZMA decoder: one symbol loop shared by the `.lzma` format, raw LZMA1 and LZMA2 chunks.
//! The output vector is the dictionary: matches copy from earlier in it, so decoding in memory
//! needs no window buffer. A streaming caller drains the front of it as it goes.

use super::model::*;
use super::rangedec::RangeDecoder;
use crate::compress::{failure, limit_failure, CompressFailure};

pub fn corrupt(why: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_CORRUPT",
        format!("the LZMA data is not valid: {why}"),
    )
}

pub fn truncated() -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        "the LZMA data ends before the stream is complete",
    )
}

/// How a call of [`LzmaDecoder::decode`] stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// The output reached the target length.
    Target,
    /// The end-of-payload marker was decoded.
    EndMarker,
    /// The output passed the slice length; call again.
    Slice,
}

/// Where the output vector's history begins, for distance checks and position contexts.
#[derive(Clone, Copy)]
pub struct Window {
    /// Index in the output vector of the first byte a match may reach.
    pub valid_from: usize,
    /// Added to the vector length to get the position since the last dictionary reset.
    pub pos_offset: usize,
    /// The most a match distance may reach (the dictionary size).
    pub dict_size: usize,
}

impl Window {
    /// A fresh window: the history starts at `at`.
    pub fn reset_at(at: usize, dict_size: usize) -> Window {
        Window {
            valid_from: at,
            pos_offset: 0usize.wrapping_sub(at),
            dict_size,
        }
    }

    /// Records that `cut` bytes were taken off the front of the output vector.
    pub fn drained(&mut self, cut: usize) {
        self.valid_from = self.valid_from.saturating_sub(cut);
        self.pos_offset = self.pos_offset.wrapping_add(cut);
    }
}

pub struct LzmaDecoder {
    pub props: Props,
    pub probs: Probs,
    pub state: usize,
    pub reps: [u32; 4],
}

impl LzmaDecoder {
    pub fn new(props: Props) -> LzmaDecoder {
        LzmaDecoder {
            props,
            probs: Probs::new(props.lc, props.lp),
            state: 0,
            reps: [0; 4],
        }
    }

    /// Starts over with the properties of a new chunk.
    pub fn set_props(&mut self, props: Props) {
        self.props = props;
        self.probs = Probs::new(props.lc, props.lp);
        self.state = 0;
        self.reps = [0; 4];
    }

    /// Resets the state and the probabilities, keeping the properties.
    pub fn reset_state(&mut self) {
        self.probs.reset();
        self.state = 0;
        self.reps = [0; 4];
    }

    /// Decodes symbols into `out` until it holds `target` bytes (`Stop::Target`), an end marker
    /// comes (`Stop::EndMarker`, only when `eopm` allows it), or it passes `slice_end`
    /// (`Stop::Slice`). `limit` is the longest `out` may become; a symbol that would pass it is
    /// `E_COMPRESS_LIMIT`.
    #[allow(clippy::too_many_arguments)]
    pub fn decode(
        &mut self,
        rc: &mut RangeDecoder,
        out: &mut Vec<u8>,
        win: &Window,
        target: usize,
        slice_end: usize,
        limit: u64,
        eopm: bool,
    ) -> Result<Stop, CompressFailure> {
        let lc = self.props.lc;
        let lp_mask = (1usize << self.props.lp) - 1;
        let pb_mask = (1usize << self.props.pb) - 1;
        let probs = &mut self.probs;
        let mut state = self.state;
        let [mut rep0, mut rep1, mut rep2, mut rep3] = self.reps;
        let limit_len = usize::try_from(limit).unwrap_or(usize::MAX);
        let result = loop {
            if out.len() >= target {
                break Stop::Target;
            }
            if out.len() >= slice_end {
                break Stop::Slice;
            }
            let pos = win.pos_offset.wrapping_add(out.len());
            let pos_state = pos & pb_mask;
            if rc.bit(&mut probs.is_match[state][pos_state]) == 0 {
                if out.len() >= limit_len {
                    return Err(limit_len_failure(limit));
                }
                let prev = if out.len() > win.valid_from {
                    out[out.len() - 1]
                } else {
                    0
                };
                let lit_state = ((pos & lp_mask) << lc) + (usize::from(prev) >> (8 - lc));
                let base = 0x300 * lit_state;
                let lit = &mut probs.literal[base..base + 0x300];
                let mut symbol = 1usize;
                if state >= 7 {
                    let dist = rep0 as usize;
                    if dist >= out.len() {
                        return Err(corrupt("a distance reaches before the data"));
                    }
                    let mut match_byte = usize::from(out[out.len() - dist - 1]);
                    let mut offset = 0x100usize;
                    while symbol < 0x100 {
                        match_byte <<= 1;
                        let match_bit = match_byte & offset;
                        let bit = rc.bit(&mut lit[offset + match_bit + symbol]) as usize;
                        symbol = (symbol << 1) | bit;
                        if bit != 0 {
                            offset &= match_bit;
                        } else {
                            offset &= !match_bit;
                        }
                    }
                } else {
                    while symbol < 0x100 {
                        symbol = (symbol << 1) | rc.bit(&mut lit[symbol]) as usize;
                    }
                }
                out.push(symbol as u8);
                state = state_after_literal(state);
                continue;
            }
            let len;
            if rc.bit(&mut probs.is_rep[state]) == 0 {
                // A match with a new distance.
                rep3 = rep2;
                rep2 = rep1;
                rep1 = rep0;
                len = decode_len(rc, &mut probs.len, pos_state);
                state = state_after_match(state);
                rep0 = decode_distance(rc, probs, len);
                if rep0 == 0xffff_ffff {
                    if !eopm {
                        return Err(corrupt("an end marker where none is allowed"));
                    }
                    break Stop::EndMarker;
                }
            } else {
                if rc.bit(&mut probs.is_rep_g0[state]) == 0 {
                    if rc.bit(&mut probs.is_rep0_long[state][pos_state]) == 0 {
                        // A one-byte repeat of the last distance.
                        if out.len() >= limit_len {
                            return Err(limit_len_failure(limit));
                        }
                        let dist = rep0 as usize;
                        if dist >= out.len() - win.valid_from || dist >= win.dict_size {
                            return Err(corrupt("a distance reaches before the data"));
                        }
                        state = state_after_short_rep(state);
                        let b = out[out.len() - dist - 1];
                        out.push(b);
                        continue;
                    }
                } else {
                    let dist;
                    if rc.bit(&mut probs.is_rep_g1[state]) == 0 {
                        dist = rep1;
                    } else {
                        if rc.bit(&mut probs.is_rep_g2[state]) == 0 {
                            dist = rep2;
                        } else {
                            dist = rep3;
                            rep3 = rep2;
                        }
                        rep2 = rep1;
                    }
                    rep1 = rep0;
                    rep0 = dist;
                }
                len = decode_len(rc, &mut probs.rep_len, pos_state);
                state = state_after_rep(state);
            }
            let len = len + MATCH_LEN_MIN;
            let dist = rep0 as usize;
            if dist >= out.len() - win.valid_from || dist >= win.dict_size {
                return Err(corrupt("a distance reaches before the data"));
            }
            let end = out.len() + len;
            if end > limit_len {
                return Err(limit_len_failure(limit));
            }
            if end > target {
                // A match may not run past the end the size announced.
                return Err(corrupt("a match runs past the end of the data"));
            }
            let start = out.len() - dist - 1;
            if dist + 1 >= len {
                out.extend_from_within(start..start + len);
            } else {
                out.reserve(len);
                for k in 0..len {
                    let b = out[start + k];
                    out.push(b);
                }
            }
        };
        self.state = state;
        self.reps = [rep0, rep1, rep2, rep3];
        if rc.overrun() {
            return Err(truncated());
        }
        Ok(result)
    }
}

impl LzmaDecoder {
    /// Reads the symbol that must come after the announced size: the end marker. Anything else
    /// means the size was too small.
    pub fn expect_eopm(
        &mut self,
        rc: &mut RangeDecoder,
        out: &[u8],
        win: &Window,
    ) -> Result<(), CompressFailure> {
        let pos = win.pos_offset.wrapping_add(out.len());
        let pos_state = pos & ((1usize << self.props.pb) - 1);
        let probs = &mut self.probs;
        let more = || corrupt("the data continues past the size announced for it");
        if rc.bit(&mut probs.is_match[self.state][pos_state]) == 0 {
            return Err(more());
        }
        if rc.bit(&mut probs.is_rep[self.state]) != 0 {
            return Err(more());
        }
        let len = decode_len(rc, &mut probs.len, pos_state);
        if decode_distance(rc, probs, len) != 0xffff_ffff {
            return Err(more());
        }
        if rc.overrun() {
            return Err(truncated());
        }
        Ok(())
    }
}

fn limit_len_failure(limit: u64) -> CompressFailure {
    limit_failure(limit)
}

#[inline(always)]
fn decode_len(rc: &mut RangeDecoder, lp: &mut LenProbs, pos_state: usize) -> usize {
    if rc.bit(&mut lp.choice) == 0 {
        let t = &mut lp.low[pos_state];
        return bittree(rc, t, 3);
    }
    if rc.bit(&mut lp.choice2) == 0 {
        let t = &mut lp.mid[pos_state];
        return 8 + bittree(rc, t, 3);
    }
    16 + bittree(rc, &mut lp.high, 8)
}

#[inline(always)]
fn bittree(rc: &mut RangeDecoder, probs: &mut [u16], bits: u32) -> usize {
    let mut m = 1usize;
    for _ in 0..bits {
        m = (m << 1) | rc.bit(&mut probs[m]) as usize;
    }
    m - (1usize << bits)
}

#[inline(always)]
fn reverse_bittree(rc: &mut RangeDecoder, probs: &mut [u16], bits: u32) -> u32 {
    let mut m = 1usize;
    let mut result = 0u32;
    for i in 0..bits {
        let bit = rc.bit(&mut probs[m]);
        m = (m << 1) | bit as usize;
        result |= bit << i;
    }
    result
}

#[inline(always)]
fn decode_distance(rc: &mut RangeDecoder, probs: &mut Probs, len: usize) -> u32 {
    let len_state = len.min(LEN_STATES - 1);
    let slot = bittree(rc, &mut probs.pos_slot[len_state], 6) as u32;
    if slot < 4 {
        return slot;
    }
    let direct = (slot >> 1) - 1;
    let mut dist = (2 | (slot & 1)) << direct;
    if slot < END_POS_MODEL_INDEX as u32 {
        let base = (dist - slot) as usize;
        dist += reverse_bittree(rc, &mut probs.pos_special[base..], direct);
    } else {
        dist += rc.direct(direct - ALIGN_BITS) << ALIGN_BITS;
        dist += reverse_bittree(rc, &mut probs.align, ALIGN_BITS);
    }
    dist
}
