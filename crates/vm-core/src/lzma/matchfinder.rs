//! The match finders of the LZMA encoder: hash chains over three or four bytes, and binary
//! trees over two, three or four, in the manner of liblzma. They run over a sliding window
//! whose positions are kept relative to an offset, so the tables never need rewriting when the
//! window moves.

use super::model::MATCH_LEN_MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MfKind {
    Hc3,
    Hc4,
    Bt2,
    Bt3,
    Bt4,
}

impl MfKind {
    pub fn hash_bytes(self) -> u32 {
        match self {
            MfKind::Bt2 => 2,
            MfKind::Hc3 | MfKind::Bt3 => 3,
            MfKind::Hc4 | MfKind::Bt4 => 4,
        }
    }

    pub fn is_tree(self) -> bool {
        matches!(self, MfKind::Bt2 | MfKind::Bt3 | MfKind::Bt4)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Match {
    pub len: u32,
    pub dist: u32,
}

const HASH_2_SIZE: u32 = 1 << 10;
const HASH_3_SIZE: u32 = 1 << 16;
const FIX_3: usize = HASH_2_SIZE as usize;
const FIX_4: usize = (HASH_2_SIZE + HASH_3_SIZE) as usize;
const EXTRA: usize = 64;

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static HASH_TABLE: [u32; 256] = crc_table();

/// The length two buffers agree on from `start` on, up to `limit`.
#[inline(always)]
pub(crate) fn common_len(buf: &[u8], a: usize, b: usize, mut len: usize, limit: usize) -> usize {
    while len + 8 <= limit {
        let x = u64::from_le_bytes(buf[a + len..a + len + 8].try_into().unwrap());
        let y = u64::from_le_bytes(buf[b + len..b + len + 8].try_into().unwrap());
        let d = x ^ y;
        if d != 0 {
            return len + (d.trailing_zeros() / 8) as usize;
        }
        len += 8;
    }
    while len < limit && buf[a + len] == buf[b + len] {
        len += 1;
    }
    len
}

pub struct MatchFinder {
    pub kind: MfKind,
    pub buf: Vec<u8>,
    pub read_pos: usize,
    pub write_pos: usize,
    pub read_ahead: usize,
    pub nice_len: u32,
    depth: u32,
    offset: u32,
    cyclic_pos: u32,
    cyclic_size: u32,
    hash_mask: u32,
    hash: Vec<u32>,
    son: Vec<u32>,
    /// Bytes of history to keep when the window slides.
    keep_before: usize,
    /// Bytes ahead of the read position the finders may look at.
    pub keep_after: usize,
    pub eof: bool,
}

impl MatchFinder {
    /// `capacity` is the window's size in bytes.
    pub fn new(
        kind: MfKind,
        dict_size: u32,
        nice_len: u32,
        depth: u32,
        before: usize,
        after: usize,
        capacity: usize,
    ) -> MatchFinder {
        let cyclic_size = dict_size + 1;
        let hash_bytes = kind.hash_bytes();
        let mut hs;
        if hash_bytes == 2 {
            hs = 0xffffu32;
        } else {
            hs = dict_size.wrapping_sub(1);
            hs |= hs >> 1;
            hs |= hs >> 2;
            hs |= hs >> 4;
            hs |= hs >> 8;
            hs >>= 1;
            hs |= 0xffff;
            if hs > (1 << 24) {
                if hash_bytes == 3 {
                    hs = (1 << 24) - 1;
                } else {
                    hs >>= 1;
                }
            }
        }
        let hash_mask = hs;
        let mut count = hs as usize + 1;
        if hash_bytes > 2 {
            count += HASH_2_SIZE as usize;
        }
        if hash_bytes > 3 {
            count += HASH_3_SIZE as usize;
        }
        let sons = if kind.is_tree() {
            cyclic_size as usize * 2
        } else {
            cyclic_size as usize
        };
        let nice_len = nice_len.max(hash_bytes);
        let depth = if depth == 0 {
            if kind.is_tree() {
                16 + nice_len / 2
            } else {
                4 + nice_len / 4
            }
        } else {
            depth
        };
        MatchFinder {
            kind,
            buf: vec![0; capacity + EXTRA],
            read_pos: 0,
            write_pos: 0,
            read_ahead: 0,
            nice_len,
            depth,
            offset: cyclic_size,
            cyclic_pos: 0,
            cyclic_size,
            hash_mask,
            hash: vec![0; count],
            son: vec![0; sons],
            keep_before: before + dict_size as usize,
            keep_after: after,
            eof: false,
        }
    }

    #[inline(always)]
    pub fn avail(&self) -> usize {
        self.write_pos - self.read_pos
    }

    /// How far the parser may read: up to `keep_after` bytes short of the end of the data,
    /// unless the data has ended.
    #[inline(always)]
    pub fn read_limit(&self) -> usize {
        if self.eof {
            self.write_pos
        } else {
            self.write_pos.saturating_sub(self.keep_after)
        }
    }

    /// The window's room for new bytes, moving the history down when it is full.
    pub fn space(&mut self) -> &mut [u8] {
        let size = self.buf.len() - EXTRA;
        if self.write_pos == size {
            self.slide();
        }
        let end = self.buf.len() - EXTRA;
        &mut self.buf[self.write_pos..end]
    }

    pub fn added(&mut self, count: usize) {
        self.write_pos += count;
    }

    fn slide(&mut self) {
        if self.read_pos <= self.keep_before {
            return;
        }
        let shift = (self.read_pos - self.keep_before) & !15;
        if shift == 0 {
            return;
        }
        self.buf.copy_within(shift..self.write_pos, 0);
        self.read_pos -= shift;
        self.write_pos -= shift;
        self.offset = self.offset.wrapping_add(shift as u32);
    }

    #[inline(always)]
    fn pos(&self) -> u32 {
        (self.read_pos as u32).wrapping_add(self.offset)
    }

    #[inline(always)]
    fn move_pos(&mut self) {
        self.cyclic_pos += 1;
        if self.cyclic_pos == self.cyclic_size {
            self.cyclic_pos = 0;
        }
        self.read_pos += 1;
        if self.pos() == u32::MAX {
            self.normalize();
        }
    }

    fn normalize(&mut self) {
        let subvalue = u32::MAX - self.cyclic_size;
        for h in self.hash.iter_mut() {
            *h = h.saturating_sub(subvalue);
        }
        for s in self.son.iter_mut() {
            *s = s.saturating_sub(subvalue);
        }
        self.offset = self.offset.wrapping_sub(subvalue);
    }

    #[inline(always)]
    fn len_limit(&self) -> Option<usize> {
        let avail = self.avail();
        if self.nice_len as usize <= avail {
            Some(self.nice_len as usize)
        } else if avail < self.kind.hash_bytes() as usize {
            None
        } else {
            Some(avail)
        }
    }

    /// Finds the matches at the current byte, shortest first, and moves on; returns how many
    /// pairs are in `matches`. The longest match is extended up to the longest the format
    /// allows.
    pub fn find(&mut self, matches: &mut [Match]) -> (u32, u32) {
        let count = self.find_raw(matches);
        let mut best = 0;
        if count > 0 {
            best = matches[count as usize - 1].len;
            if best == self.nice_len {
                let limit = (self.avail() + 1).min(MATCH_LEN_MAX);
                let p1 = self.read_pos - 1;
                let p2 = p1 - matches[count as usize - 1].dist as usize - 1;
                best = common_len(&self.buf, p1, p2, best as usize, limit) as u32;
            }
        }
        self.read_ahead += 1;
        (best, count)
    }

    fn find_raw(&mut self, matches: &mut [Match]) -> u32 {
        let len_limit = match self.len_limit() {
            Some(l) => l,
            None => {
                self.read_pos += 1;
                return 0;
            }
        };
        let cur = self.read_pos;
        let pos = self.pos();
        let mut count = 0usize;
        match self.kind {
            MfKind::Bt2 => {
                let hv = u32::from(self.buf[cur]) | u32::from(self.buf[cur + 1]) << 8;
                let cur_match = self.hash[hv as usize];
                self.hash[hv as usize] = pos;
                let n = self.bt_find(len_limit, pos, cur, cur_match, matches, 0, 1);
                self.move_pos();
                n as u32
            }
            MfKind::Bt3 | MfKind::Hc3 => {
                let temp = HASH_TABLE[self.buf[cur] as usize] ^ u32::from(self.buf[cur + 1]);
                let h2 = (temp & (HASH_2_SIZE - 1)) as usize;
                let temp2 = temp ^ (u32::from(self.buf[cur + 2]) << 8);
                let hv = (temp2 & self.hash_mask) as usize;
                let delta2 = pos.wrapping_sub(self.hash[h2]);
                let cur_match = self.hash[FIX_3 + hv];
                self.hash[h2] = pos;
                self.hash[FIX_3 + hv] = pos;
                let mut len_best = 2u32;
                if delta2 < self.cyclic_size && self.buf[cur - delta2 as usize] == self.buf[cur] {
                    len_best =
                        common_len(&self.buf, cur - delta2 as usize, cur, 2, len_limit) as u32;
                    matches[0] = Match {
                        len: len_best,
                        dist: delta2 - 1,
                    };
                    count = 1;
                    if len_best as usize == len_limit {
                        self.tree_or_chain_skip(len_limit, pos, cur, cur_match);
                        return 1;
                    }
                }
                let n = if self.kind == MfKind::Hc3 {
                    count
                        + self.hc_find(
                            len_limit,
                            pos,
                            cur,
                            cur_match,
                            &mut matches[count..],
                            len_best,
                        )
                } else {
                    self.bt_find(len_limit, pos, cur, cur_match, matches, count, len_best)
                };
                self.move_pos();
                n as u32
            }
            MfKind::Bt4 | MfKind::Hc4 => {
                let temp = HASH_TABLE[self.buf[cur] as usize] ^ u32::from(self.buf[cur + 1]);
                let h2 = (temp & (HASH_2_SIZE - 1)) as usize;
                let temp2 = temp ^ (u32::from(self.buf[cur + 2]) << 8);
                let h3 = (temp2 & (HASH_3_SIZE - 1)) as usize;
                let hv = ((temp2 ^ (HASH_TABLE[self.buf[cur + 3] as usize] << 5)) & self.hash_mask)
                    as usize;
                let mut delta2 = pos.wrapping_sub(self.hash[h2]);
                let delta3 = pos.wrapping_sub(self.hash[FIX_3 + h3]);
                let cur_match = self.hash[FIX_4 + hv];
                self.hash[h2] = pos;
                self.hash[FIX_3 + h3] = pos;
                self.hash[FIX_4 + hv] = pos;
                let mut len_best = 1u32;
                if delta2 < self.cyclic_size && self.buf[cur - delta2 as usize] == self.buf[cur] {
                    len_best = 2;
                    matches[0] = Match {
                        len: 2,
                        dist: delta2 - 1,
                    };
                    count = 1;
                }
                if delta2 != delta3
                    && delta3 < self.cyclic_size
                    && self.buf[cur - delta3 as usize] == self.buf[cur]
                {
                    len_best = 3;
                    matches[count].dist = delta3 - 1;
                    count += 1;
                    delta2 = delta3;
                }
                if count != 0 {
                    len_best = common_len(
                        &self.buf,
                        cur - delta2 as usize,
                        cur,
                        len_best as usize,
                        len_limit,
                    ) as u32;
                    matches[count - 1].len = len_best;
                    if len_best as usize == len_limit {
                        self.tree_or_chain_skip(len_limit, pos, cur, cur_match);
                        return count as u32;
                    }
                }
                if len_best < 3 {
                    len_best = 3;
                }
                let n = if self.kind == MfKind::Hc4 {
                    count
                        + self.hc_find(
                            len_limit,
                            pos,
                            cur,
                            cur_match,
                            &mut matches[count..],
                            len_best,
                        )
                } else {
                    self.bt_find(len_limit, pos, cur, cur_match, matches, count, len_best)
                };
                self.move_pos();
                n as u32
            }
        }
    }

    /// The bookkeeping for a position that found nothing more to look for.
    fn tree_or_chain_skip(&mut self, len_limit: usize, pos: u32, cur: usize, cur_match: u32) {
        if self.kind.is_tree() {
            self.bt_skip_one(len_limit, pos, cur, cur_match);
        } else {
            let cp = self.cyclic_pos as usize;
            self.son[cp] = cur_match;
        }
        self.move_pos();
    }

    /// Returns the total number of matches in `matches` (which starts `base` entries in for the
    /// trees, which take the whole slice).
    #[allow(clippy::too_many_arguments)]
    fn bt_find(
        &mut self,
        len_limit: usize,
        pos: u32,
        cur: usize,
        mut cur_match: u32,
        matches: &mut [Match],
        mut count: usize,
        mut len_best: u32,
    ) -> usize {
        let cyclic_size = self.cyclic_size;
        let cyclic_pos = self.cyclic_pos;
        let mut ptr0 = (cyclic_pos as usize) * 2 + 1;
        let mut ptr1 = (cyclic_pos as usize) * 2;
        let mut len0 = 0usize;
        let mut len1 = 0usize;
        let mut depth = self.depth;
        loop {
            let delta = pos.wrapping_sub(cur_match);
            if depth == 0 || delta >= cyclic_size {
                self.son[ptr0] = 0;
                self.son[ptr1] = 0;
                return count;
            }
            depth -= 1;
            let pair = ((cyclic_pos
                .wrapping_sub(delta)
                .wrapping_add(if delta > cyclic_pos { cyclic_size } else { 0 }))
                as usize)
                * 2;
            let pb = cur - delta as usize;
            let mut len = len0.min(len1);
            if self.buf[pb + len] == self.buf[cur + len] {
                len = common_len(&self.buf, pb, cur, len + 1, len_limit);
                if len_best < len as u32 {
                    len_best = len as u32;
                    matches[count] = Match {
                        len: len as u32,
                        dist: delta - 1,
                    };
                    count += 1;
                    if len == len_limit {
                        self.son[ptr1] = self.son[pair];
                        self.son[ptr0] = self.son[pair + 1];
                        return count;
                    }
                }
            }
            if self.buf[pb + len] < self.buf[cur + len] {
                self.son[ptr1] = cur_match;
                ptr1 = pair + 1;
                cur_match = self.son[ptr1];
                len1 = len;
            } else {
                self.son[ptr0] = cur_match;
                ptr0 = pair;
                cur_match = self.son[ptr0];
                len0 = len;
            }
        }
    }

    fn bt_skip_one(&mut self, len_limit: usize, pos: u32, cur: usize, mut cur_match: u32) {
        let cyclic_size = self.cyclic_size;
        let cyclic_pos = self.cyclic_pos;
        let mut ptr0 = (cyclic_pos as usize) * 2 + 1;
        let mut ptr1 = (cyclic_pos as usize) * 2;
        let mut len0 = 0usize;
        let mut len1 = 0usize;
        let mut depth = self.depth;
        loop {
            let delta = pos.wrapping_sub(cur_match);
            if depth == 0 || delta >= cyclic_size {
                self.son[ptr0] = 0;
                self.son[ptr1] = 0;
                return;
            }
            depth -= 1;
            let pair = ((cyclic_pos
                .wrapping_sub(delta)
                .wrapping_add(if delta > cyclic_pos { cyclic_size } else { 0 }))
                as usize)
                * 2;
            let pb = cur - delta as usize;
            let mut len = len0.min(len1);
            if self.buf[pb + len] == self.buf[cur + len] {
                len = common_len(&self.buf, pb, cur, len + 1, len_limit);
                if len == len_limit {
                    self.son[ptr1] = self.son[pair];
                    self.son[ptr0] = self.son[pair + 1];
                    return;
                }
            }
            if self.buf[pb + len] < self.buf[cur + len] {
                self.son[ptr1] = cur_match;
                ptr1 = pair + 1;
                cur_match = self.son[ptr1];
                len1 = len;
            } else {
                self.son[ptr0] = cur_match;
                ptr0 = pair;
                cur_match = self.son[ptr0];
                len0 = len;
            }
        }
    }

    /// Hash-chain search; `matches` starts at the first free entry. Returns how many entries
    /// were added to it (plus nothing for the ones before).
    fn hc_find(
        &mut self,
        len_limit: usize,
        pos: u32,
        cur: usize,
        mut cur_match: u32,
        matches: &mut [Match],
        mut len_best: u32,
    ) -> usize {
        let cyclic_size = self.cyclic_size;
        let cyclic_pos = self.cyclic_pos;
        self.son[cyclic_pos as usize] = cur_match;
        let mut added = 0usize;
        let mut depth = self.depth;
        loop {
            let delta = pos.wrapping_sub(cur_match);
            if depth == 0 || delta >= cyclic_size {
                break;
            }
            depth -= 1;
            let pb = cur - delta as usize;
            cur_match = self.son[(cyclic_pos
                .wrapping_sub(delta)
                .wrapping_add(if delta > cyclic_pos { cyclic_size } else { 0 }))
                as usize];
            if self.buf[pb + len_best as usize] == self.buf[cur + len_best as usize]
                && self.buf[pb] == self.buf[cur]
            {
                let len = common_len(&self.buf, pb, cur, 1, len_limit) as u32;
                if len_best < len {
                    len_best = len;
                    matches[added] = Match {
                        len,
                        dist: delta - 1,
                    };
                    added += 1;
                    if len as usize == len_limit {
                        break;
                    }
                }
            }
        }
        added
    }

    /// Runs `amount` bytes through the finder without looking for matches.
    pub fn skip(&mut self, amount: usize) {
        for _ in 0..amount {
            self.skip_one();
        }
        self.read_ahead += amount;
    }

    fn skip_one(&mut self) {
        let len_limit = match self.len_limit() {
            Some(l) => l,
            None => {
                self.read_pos += 1;
                return;
            }
        };
        let cur = self.read_pos;
        let pos = self.pos();
        match self.kind {
            MfKind::Bt2 => {
                let hv = u32::from(self.buf[cur]) | u32::from(self.buf[cur + 1]) << 8;
                let cur_match = self.hash[hv as usize];
                self.hash[hv as usize] = pos;
                self.bt_skip_one(len_limit, pos, cur, cur_match);
            }
            MfKind::Bt3 | MfKind::Hc3 => {
                let temp = HASH_TABLE[self.buf[cur] as usize] ^ u32::from(self.buf[cur + 1]);
                let h2 = (temp & (HASH_2_SIZE - 1)) as usize;
                let temp2 = temp ^ (u32::from(self.buf[cur + 2]) << 8);
                let hv = (temp2 & self.hash_mask) as usize;
                let cur_match = self.hash[FIX_3 + hv];
                self.hash[h2] = pos;
                self.hash[FIX_3 + hv] = pos;
                if self.kind == MfKind::Hc3 {
                    let cp = self.cyclic_pos as usize;
                    self.son[cp] = cur_match;
                } else {
                    self.bt_skip_one(len_limit, pos, cur, cur_match);
                }
            }
            MfKind::Bt4 | MfKind::Hc4 => {
                let temp = HASH_TABLE[self.buf[cur] as usize] ^ u32::from(self.buf[cur + 1]);
                let h2 = (temp & (HASH_2_SIZE - 1)) as usize;
                let temp2 = temp ^ (u32::from(self.buf[cur + 2]) << 8);
                let h3 = (temp2 & (HASH_3_SIZE - 1)) as usize;
                let hv = ((temp2 ^ (HASH_TABLE[self.buf[cur + 3] as usize] << 5)) & self.hash_mask)
                    as usize;
                let cur_match = self.hash[FIX_4 + hv];
                self.hash[h2] = pos;
                self.hash[FIX_3 + h3] = pos;
                self.hash[FIX_4 + hv] = pos;
                if self.kind == MfKind::Hc4 {
                    let cp = self.cyclic_pos as usize;
                    self.son[cp] = cur_match;
                } else {
                    self.bt_skip_one(len_limit, pos, cur, cur_match);
                }
            }
        }
        self.move_pos();
    }
}
