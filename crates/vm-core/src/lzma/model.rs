//! What the LZMA encoder and decoder share: the probability model, the state machine and the
//! constants of the LZMA format.

pub const STATES: usize = 12;
pub const POS_STATES_MAX: usize = 16;
pub const MATCH_LEN_MIN: usize = 2;
pub const MATCH_LEN_MAX: usize = 273;
pub const PROB_INIT: u16 = 1024;
pub const END_POS_MODEL_INDEX: usize = 14;
pub const FULL_DISTANCES: usize = 128;
pub const ALIGN_BITS: u32 = 4;
pub const LEN_STATES: usize = 4;
pub const REPS: usize = 4;

/// Next state after a literal.
pub const LIT_NEXT: [u8; STATES] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 4, 5];

#[inline(always)]
pub fn state_after_literal(state: usize) -> usize {
    usize::from(LIT_NEXT[state])
}
#[inline(always)]
pub fn state_after_match(state: usize) -> usize {
    if state < 7 {
        7
    } else {
        10
    }
}
#[inline(always)]
pub fn state_after_rep(state: usize) -> usize {
    if state < 7 {
        8
    } else {
        11
    }
}
#[inline(always)]
pub fn state_after_short_rep(state: usize) -> usize {
    if state < 7 {
        9
    } else {
        11
    }
}

/// The length coder's probabilities.
#[derive(Clone)]
pub struct LenProbs {
    pub choice: u16,
    pub choice2: u16,
    pub low: [[u16; 8]; POS_STATES_MAX],
    pub mid: [[u16; 8]; POS_STATES_MAX],
    pub high: [u16; 256],
}

impl LenProbs {
    pub fn new() -> LenProbs {
        LenProbs {
            choice: PROB_INIT,
            choice2: PROB_INIT,
            low: [[PROB_INIT; 8]; POS_STATES_MAX],
            mid: [[PROB_INIT; 8]; POS_STATES_MAX],
            high: [PROB_INIT; 256],
        }
    }
}

impl Default for LenProbs {
    fn default() -> Self {
        Self::new()
    }
}

/// All the adaptive probabilities of an LZMA stream.
#[derive(Clone)]
pub struct Probs {
    pub is_match: [[u16; POS_STATES_MAX]; STATES],
    pub is_rep: [u16; STATES],
    pub is_rep_g0: [u16; STATES],
    pub is_rep_g1: [u16; STATES],
    pub is_rep_g2: [u16; STATES],
    pub is_rep0_long: [[u16; POS_STATES_MAX]; STATES],
    pub pos_slot: [[u16; 64]; LEN_STATES],
    pub pos_special: [u16; FULL_DISTANCES - END_POS_MODEL_INDEX + 1],
    pub align: [u16; 16],
    pub len: LenProbs,
    pub rep_len: LenProbs,
    pub literal: Vec<u16>,
}

impl Probs {
    pub fn new(lc: u32, lp: u32) -> Probs {
        Probs {
            is_match: [[PROB_INIT; POS_STATES_MAX]; STATES],
            is_rep: [PROB_INIT; STATES],
            is_rep_g0: [PROB_INIT; STATES],
            is_rep_g1: [PROB_INIT; STATES],
            is_rep_g2: [PROB_INIT; STATES],
            is_rep0_long: [[PROB_INIT; POS_STATES_MAX]; STATES],
            pos_slot: [[PROB_INIT; 64]; LEN_STATES],
            pos_special: [PROB_INIT; FULL_DISTANCES - END_POS_MODEL_INDEX + 1],
            align: [PROB_INIT; 16],
            len: LenProbs::new(),
            rep_len: LenProbs::new(),
            literal: vec![PROB_INIT; 0x300usize << (lc + lp)],
        }
    }

    /// Resets every probability to its start value, keeping the literal table's size.
    pub fn reset(&mut self) {
        let literal = std::mem::take(&mut self.literal);
        let mut fresh = Probs::new(0, 0);
        fresh.literal = literal;
        fresh.literal.fill(PROB_INIT);
        *self = fresh;
    }
}

/// The three numbers that shape the literal and position contexts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Props {
    pub lc: u32,
    pub lp: u32,
    pub pb: u32,
}

impl Props {
    /// Reads the packed properties byte.
    pub fn from_byte(byte: u8) -> Option<Props> {
        if byte >= 9 * 5 * 5 {
            return None;
        }
        let mut b = u32::from(byte);
        let lc = b % 9;
        b /= 9;
        Some(Props {
            lc,
            lp: b % 5,
            pb: b / 5,
        })
    }

    pub fn to_byte(self) -> u8 {
        ((self.pb * 5 + self.lp) * 9 + self.lc) as u8
    }
}

/// The slot of a distance (zero based) in the distance coder.
#[inline(always)]
pub fn pos_slot_of(dist: u32) -> u32 {
    if dist < 4 {
        dist
    } else {
        let bits = 31 - dist.leading_zeros();
        (bits << 1) | ((dist >> (bits - 1)) & 1)
    }
}

/// Which length state a match of `len` bytes uses for its distance slot.
#[inline(always)]
pub fn len_state(len: usize) -> usize {
    (len - MATCH_LEN_MIN).min(LEN_STATES - 1)
}
