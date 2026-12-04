//! The sequences and literals a block's parser produced, before entropy coding.

pub const MIN_MATCH: usize = 3;
pub const REP_NUM: usize = 3;

/// Offset values in a stored sequence: 1 to 3 name a repeat offset, larger values are the
/// distance plus 3.
pub const REPCODE1: u32 = 1;
pub const REPCODE2: u32 = 2;
pub const REPCODE3: u32 = 3;

#[inline(always)]
pub fn offset_to_offbase(offset: u32) -> u32 {
    offset + REP_NUM as u32
}

#[derive(Clone, Copy, Default, Debug)]
pub struct SeqDef {
    pub lit_len: u32,
    pub off_base: u32,
    /// Match length minus 3.
    pub ml_base: u32,
}

#[derive(Default, Clone)]
pub struct SeqStore {
    pub seqs: Vec<SeqDef>,
    pub lits: Vec<u8>,
}

impl SeqStore {
    pub fn new() -> Self {
        SeqStore {
            seqs: Vec::with_capacity(8192),
            lits: Vec::with_capacity(1 << 17),
        }
    }

    pub fn reset(&mut self) {
        self.seqs.clear();
        self.lits.clear();
    }

    /// Stores `lit_len` literals starting at `buf[anchor]`, then the match.
    #[inline(always)]
    pub fn store(
        &mut self,
        buf: &[u8],
        anchor: usize,
        lit_len: usize,
        off_base: u32,
        match_len: usize,
    ) {
        self.lits.extend_from_slice(&buf[anchor..anchor + lit_len]);
        self.seqs.push(SeqDef {
            lit_len: lit_len as u32,
            off_base,
            ml_base: (match_len - MIN_MATCH) as u32,
        });
    }

    pub fn store_last_literals(&mut self, literals: &[u8]) {
        self.lits.extend_from_slice(literals);
    }
}

/// Updates the repeat offsets for a sequence the way a decoder does.
pub fn update_rep(rep: &mut [u32; 3], off_base: u32, ll0: bool) {
    if off_base > REP_NUM as u32 {
        rep[2] = rep[1];
        rep[1] = rep[0];
        rep[0] = off_base - REP_NUM as u32;
    } else {
        let code = off_base - 1 + u32::from(ll0);
        if code > 0 {
            let current = if code == REP_NUM as u32 {
                rep[0] - 1
            } else {
                rep[code as usize]
            };
            rep[2] = if code >= 2 { rep[1] } else { rep[2] };
            rep[1] = rep[0];
            rep[0] = current;
        }
    }
}
