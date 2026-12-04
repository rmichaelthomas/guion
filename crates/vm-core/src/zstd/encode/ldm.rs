//! Long-distance matching: a rolling hash picks positions across the whole input, a table keeps
//! the recent ones, and matches found there (far beyond what the ordinary finders reach) are
//! handed to the block parsers as ready-made sequences.

use super::dfast::fill_double_hash_table;
use super::fast::fill_hash_table;
use super::geartab::GEAR_TABLE;
use super::matcher::{count, MatchState};
use super::params::{CParams, Strategy};
use super::seqstore::{offset_to_offbase, SeqStore};
use crate::zstd::xxhash::xxh64;

const BUCKET_SIZE_LOG_DEFAULT: u32 = 4;
const BUCKET_SIZE_LOG_MAX: u32 = 8;
const MIN_MATCH_LENGTH: u32 = 64;
const HASH_LOG_MIN: u32 = 6;
const HASH_LOG_MAX: u32 = 30;
/// Split points are collected this many at a time, as the reference does; where a match lets
/// the hash skip ahead decides which later points of a batch are dropped.
const BATCH: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct LdmParams {
    pub window_log: u32,
    pub hash_log: u32,
    pub bucket_size_log: u32,
    pub min_match: u32,
    pub hash_rate_log: u32,
}

impl LdmParams {
    /// The reference's defaults for a compression strategy and window.
    pub fn derive(cp: &CParams) -> Self {
        let strategy = cp.strategy.number();
        let window_log = cp.window_log;
        let hash_rate_log = 7 - strategy / 3;
        let hash_log = window_log
            .saturating_sub(hash_rate_log)
            .clamp(HASH_LOG_MIN, HASH_LOG_MAX);
        let mut min_match = MIN_MATCH_LENGTH;
        if cp.strategy >= Strategy::BtUltra {
            min_match /= 2;
        }
        let bucket_size_log = strategy.clamp(BUCKET_SIZE_LOG_DEFAULT, BUCKET_SIZE_LOG_MAX);
        LdmParams {
            window_log,
            hash_log,
            bucket_size_log: bucket_size_log.min(hash_log),
            min_match,
            hash_rate_log,
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct RawSeq {
    pub lit_len: u32,
    pub match_len: u32,
    pub offset: u32,
}

/// Sequences found for one block, consumed as the parser advances.
#[derive(Clone, Default)]
pub struct RawSeqStore {
    pub seqs: Vec<RawSeq>,
    pub pos: usize,
    pub pos_in_seq: usize,
}

impl RawSeqStore {
    /// Moves forward by `bytes` of the block.
    pub fn skip_bytes(&mut self, bytes: usize) {
        let mut current = (self.pos_in_seq + bytes) as u32;
        while current > 0 && self.pos < self.seqs.len() {
            let seq = self.seqs[self.pos];
            let size = seq.lit_len + seq.match_len;
            if current >= size {
                current -= size;
                self.pos += 1;
            } else {
                self.pos_in_seq = current as usize;
                break;
            }
        }
        if current == 0 || self.pos == self.seqs.len() {
            self.pos_in_seq = 0;
        }
    }

    /// Drops `bytes` from the front, shortening the sequence they end in.
    fn skip_sequences(&mut self, mut bytes: usize, min_match: u32) {
        while bytes > 0 && self.pos < self.seqs.len() {
            let at = self.pos;
            if bytes <= self.seqs[at].lit_len as usize {
                self.seqs[at].lit_len -= bytes as u32;
                return;
            }
            bytes -= self.seqs[at].lit_len as usize;
            self.seqs[at].lit_len = 0;
            if bytes < self.seqs[at].match_len as usize {
                self.seqs[at].match_len -= bytes as u32;
                if self.seqs[at].match_len < min_match {
                    if at + 1 < self.seqs.len() {
                        let carried = self.seqs[at].match_len;
                        self.seqs[at + 1].lit_len += carried;
                    }
                    self.pos += 1;
                }
                return;
            }
            bytes -= self.seqs[at].match_len as usize;
            self.seqs[at].match_len = 0;
            self.pos += 1;
        }
    }

    /// The next sequence, cut short at `remaining` bytes of the block (offset 0 means the rest
    /// of the block is literals).
    fn next_split(&mut self, remaining: u32, min_match: u32) -> RawSeq {
        let mut seq = self.seqs[self.pos];
        if remaining >= seq.lit_len + seq.match_len {
            self.pos += 1;
            return seq;
        }
        if remaining <= seq.lit_len {
            seq.offset = 0;
        } else if remaining < seq.lit_len + seq.match_len {
            seq.match_len = remaining - seq.lit_len;
            if seq.match_len < min_match {
                seq.offset = 0;
            }
        }
        self.skip_sequences(remaining as usize, min_match);
        seq
    }
}

#[derive(Clone, Copy, Default)]
struct Entry {
    offset: u32,
    checksum: u32,
}

pub struct Ldm {
    pub params: LdmParams,
    table: Vec<Entry>,
    bucket_offsets: Vec<u8>,
    /// Index of the first byte a match may start from.
    window_start: u32,
    stop_mask: u64,
}

struct Candidate {
    split: usize,
    hash: usize,
    checksum: u32,
}

impl Ldm {
    pub fn new(params: LdmParams, first_index: u32) -> Self {
        let bits = params.min_match.min(64);
        let rate = params.hash_rate_log;
        let stop_mask = if rate > 0 && rate <= bits {
            ((1u64 << rate) - 1) << (bits - rate)
        } else {
            (1u64 << rate) - 1
        };
        Ldm {
            params,
            table: vec![Entry::default(); 1usize << params.hash_log],
            bucket_offsets: vec![0; 1usize << (params.hash_log - params.bucket_size_log)],
            window_start: first_index,
            stop_mask,
        }
    }

    /// Moves every stored index by `add` (a negative number when the stream is rebased); an
    /// index that would fall below the first one becomes empty (0).
    pub fn rebase(&mut self, add: i64, first_index: u32) {
        for entry in self.table.iter_mut() {
            let moved = i64::from(entry.offset) + add;
            entry.offset = if entry.offset == 0 || moved < i64::from(first_index) {
                0
            } else {
                moved as u32
            };
        }
        let moved = i64::from(self.window_start) + add;
        self.window_start = moved.max(i64::from(first_index)) as u32;
    }

    fn insert(&mut self, hash: usize, entry: Entry) {
        let offset = self.bucket_offsets[hash];
        self.table[(hash << self.params.bucket_size_log) + usize::from(offset)] = entry;
        self.bucket_offsets[hash] =
            ((u32::from(offset) + 1) & ((1u32 << self.params.bucket_size_log) - 1)) as u8;
    }

    /// Feeds bytes from `from`, up to `size` of them or until a batch of split points is full.
    /// Split offsets are relative to `from`. Returns the bytes consumed.
    fn gear_feed(
        &self,
        hash: &mut u64,
        buf: &[u8],
        from: usize,
        size: usize,
        splits: &mut Vec<usize>,
    ) -> usize {
        let mut value = *hash;
        let mut n = 0;
        while n < size {
            value = (value << 1).wrapping_add(GEAR_TABLE[usize::from(buf[from + n])]);
            n += 1;
            if value & self.stop_mask == 0 {
                splits.push(n);
                if splits.len() == BATCH {
                    break;
                }
            }
        }
        *hash = value;
        n
    }

    /// Finds the long matches of `buf[start..end]` against everything hashed so far, indexing
    /// the block as it goes. `base` is the index of `buf[0]`.
    pub fn generate(&mut self, buf: &[u8], base: u32, start: usize, end: usize) -> RawSeqStore {
        let max_dist = 1u64 << self.params.window_log;
        let block_end_index = u64::from(base) + end as u64;
        if block_end_index > max_dist {
            self.window_start = self.window_start.max((block_end_index - max_dist) as u32);
        }
        let mut store = RawSeqStore::default();
        let min_match = self.params.min_match as usize;
        if end - start < min_match {
            return store;
        }
        let entries = 1usize << self.params.bucket_size_log;
        let h_bits = self.params.hash_log - self.params.bucket_size_log;
        let lowest_index = self.window_start;
        let low_prefix = (self.window_start.saturating_sub(base)) as usize;
        let ilimit = end - super::matcher::HASH_READ_SIZE;
        let mut anchor = start;
        let mut ip = start;
        // The reference "resets" its rolling hash by hashing the first bytes into a local copy
        // and dropping it, so the state simply carries on from its initial value (and from
        // wherever a long match left it); output compatibility keeps that behavior.
        let mut hash_state = 0xFFFF_FFFFu64;
        ip += min_match;
        let mut splits: Vec<usize> = Vec::with_capacity(BATCH);
        let mut candidates: Vec<Candidate> = Vec::with_capacity(BATCH);
        while ip < ilimit {
            splits.clear();
            let hashed = self.gear_feed(&mut hash_state, buf, ip, ilimit - ip, &mut splits);
            candidates.clear();
            for &offset in &splits {
                let split = ip + offset - min_match;
                let xx = xxh64(&buf[split..split + min_match], 0);
                candidates.push(Candidate {
                    split,
                    hash: (xx & ((1u64 << h_bits) - 1)) as usize,
                    checksum: (xx >> 32) as u32,
                });
            }
            for candidate in &candidates {
                let split = candidate.split;
                let new_entry = Entry {
                    offset: split as u32 + base,
                    checksum: candidate.checksum,
                };
                if split < anchor {
                    self.insert(candidate.hash, new_entry);
                    continue;
                }
                let bucket = candidate.hash << self.params.bucket_size_log;
                let mut best: Option<(u32, usize, usize)> = None;
                let mut best_length = 0usize;
                for slot in 0..entries {
                    let current = self.table[bucket + slot];
                    if current.checksum != candidate.checksum || current.offset <= lowest_index {
                        continue;
                    }
                    let matched = (current.offset - base) as usize;
                    let forward = count(buf, split, matched, end);
                    if forward < min_match {
                        continue;
                    }
                    let mut backward = 0usize;
                    while split - backward > anchor
                        && matched - backward > low_prefix
                        && buf[split - backward - 1] == buf[matched - backward - 1]
                    {
                        backward += 1;
                    }
                    if forward + backward > best_length {
                        best_length = forward + backward;
                        best = Some((current.offset, forward, backward));
                    }
                }
                let Some((best_offset, forward, backward)) = best else {
                    self.insert(candidate.hash, new_entry);
                    continue;
                };
                store.seqs.push(RawSeq {
                    lit_len: (split - backward - anchor) as u32,
                    match_len: (forward + backward) as u32,
                    offset: new_entry.offset - best_offset,
                });
                self.insert(candidate.hash, new_entry);
                anchor = split + forward;
                if anchor > ip + hashed {
                    ip = anchor - hashed;
                    break;
                }
            }
            ip += hashed;
        }
        store
    }
}

/// Parses a stretch of the block with the ordinary finders: `(ms, store, rep, start, end)`, and
/// returns the trailing literal count.
pub type StretchParser<'a> =
    dyn FnMut(&mut MatchState, &mut SeqStore, &mut [u32; 3], usize, usize) -> usize + 'a;

/// Parses `buf[start..end]` with the ordinary finders for the stretches between the long
/// matches in `ldm`, and the long matches themselves; returns the trailing literal count.
#[allow(clippy::too_many_arguments)]
pub fn block_compress(
    ldm: &mut RawSeqStore,
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    start: usize,
    end: usize,
    parse: &mut StretchParser<'_>,
) -> usize {
    let min_match = ms.cp.min_match;
    let mut ip = start;
    let limit_table_update = |ms: &mut MatchState, at: usize| {
        let current = at as u32 + base;
        if current > ms.next_to_update + 1024 {
            ms.next_to_update = current - 512.min(current - ms.next_to_update - 1024);
        }
    };
    let fill_fast_tables = |ms: &mut MatchState, at: usize| match ms.cp.strategy {
        Strategy::Fast => fill_hash_table(ms, buf, base, at),
        Strategy::DFast => fill_double_hash_table(ms, buf, base, at),
        _ => {}
    };
    while ldm.pos < ldm.seqs.len() && ip < end {
        let sequence = ldm.next_split((end - ip) as u32, min_match);
        if sequence.offset == 0 {
            break;
        }
        limit_table_update(ms, ip);
        fill_fast_tables(ms, ip);
        let new_lit_len = parse(ms, store, rep, ip, ip + sequence.lit_len as usize);
        ip += sequence.lit_len as usize;
        rep[2] = rep[1];
        rep[1] = rep[0];
        rep[0] = sequence.offset;
        store.store(
            buf,
            ip - new_lit_len,
            new_lit_len,
            offset_to_offbase(sequence.offset),
            sequence.match_len as usize,
        );
        ip += sequence.match_len as usize;
    }
    limit_table_update(ms, ip);
    fill_fast_tables(ms, ip);
    parse(ms, store, rep, ip, end)
}
