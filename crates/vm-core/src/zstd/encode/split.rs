//! Block splitting: choosing where full 128 KiB blocks should end by comparing the byte-pair
//! statistics of their parts (before parsing), and, for the strongest strategies, splitting a
//! parsed block where separate entropy tables would pay off (after parsing).

use super::block::{estimate_block_size, Entropy};
use super::params::Strategy;
use super::seqstore::{SeqDef, REP_NUM};

const BLOCK_MAX: usize = 128 << 10;
const CHUNK_SIZE: usize = 8 << 10;
const THRESHOLD_PENALTY_RATE: u64 = 16;
const THRESHOLD_BASE: u64 = THRESHOLD_PENALTY_RATE - 2;
const THRESHOLD_PENALTY: u64 = 3;
const HASH_TABLE_SIZE: usize = 1 << 10;
const KNUTH: u32 = 0x9E37_79B9;

struct Fingerprint {
    events: [u32; HASH_TABLE_SIZE],
    nb_events: usize,
}

impl Fingerprint {
    fn new() -> Box<Self> {
        Box::new(Fingerprint {
            events: [0; HASH_TABLE_SIZE],
            nb_events: 0,
        })
    }
}

#[inline(always)]
fn hash2(src: &[u8], at: usize, hash_log: u32) -> usize {
    if hash_log == 8 {
        usize::from(src[at])
    } else {
        (u32::from(u16::from_le_bytes([src[at], src[at + 1]])).wrapping_mul(KNUTH)
            >> (32 - hash_log)) as usize
    }
}

fn record(fp: &mut Fingerprint, src: &[u8], rate: usize, hash_log: u32) {
    fp.events[..1 << hash_log].fill(0);
    let limit = src.len() - 2 + 1;
    let mut n = 0;
    while n < limit {
        fp.events[hash2(src, n, hash_log)] += 1;
        n += rate;
    }
    fp.nb_events = limit / rate;
}

fn distance(a: &Fingerprint, b: &Fingerprint, hash_log: u32) -> u64 {
    let mut total = 0u64;
    for n in 0..1usize << hash_log {
        let d = i64::from(a.events[n]) * b.nb_events as i64
            - i64::from(b.events[n]) * a.nb_events as i64;
        total += d.unsigned_abs();
    }
    total
}

/// Whether `new` is "too different" from `reference`.
fn differs(reference: &Fingerprint, new: &Fingerprint, penalty: u64, hash_log: u32) -> bool {
    let p50 = reference.nb_events as u64 * new.nb_events as u64;
    let deviation = distance(reference, new, hash_log);
    let threshold = p50 * (THRESHOLD_BASE + penalty) / THRESHOLD_PENALTY_RATE;
    deviation >= threshold
}

fn split_by_chunks(block: &[u8], level: usize) -> usize {
    const RATES: [usize; 4] = [43, 11, 5, 1];
    const HASH_LOGS: [u32; 4] = [8, 9, 10, 10];
    let rate = RATES[level];
    let hash_log = HASH_LOGS[level];
    let mut past = Fingerprint::new();
    let mut new = Fingerprint::new();
    record(&mut past, &block[..CHUNK_SIZE], rate, hash_log);
    let mut penalty = THRESHOLD_PENALTY;
    let mut pos = CHUNK_SIZE;
    while pos <= block.len() - CHUNK_SIZE {
        record(&mut new, &block[pos..pos + CHUNK_SIZE], rate, hash_log);
        if differs(&past, &new, penalty, hash_log) {
            return pos;
        }
        for n in 0..HASH_TABLE_SIZE {
            past.events[n] += new.events[n];
        }
        past.nb_events += new.nb_events;
        penalty = penalty.saturating_sub(1);
        pos += CHUNK_SIZE;
    }
    block.len()
}

fn split_from_borders(block: &[u8]) -> usize {
    const SEGMENT: usize = 512;
    let mut begin = Fingerprint::new();
    let mut end = Fingerprint::new();
    let mut middle = Fingerprint::new();
    for &byte in &block[..SEGMENT] {
        begin.events[usize::from(byte)] += 1;
    }
    for &byte in &block[block.len() - SEGMENT..] {
        end.events[usize::from(byte)] += 1;
    }
    begin.nb_events = SEGMENT;
    end.nb_events = SEGMENT;
    if !differs(&begin, &end, 0, 8) {
        return block.len();
    }
    let mid = block.len() / 2 - SEGMENT / 2;
    for &byte in &block[mid..mid + SEGMENT] {
        middle.events[usize::from(byte)] += 1;
    }
    middle.nb_events = SEGMENT;
    let from_begin = distance(&begin, &middle, 8) as i64;
    let from_end = distance(&end, &middle, 8) as i64;
    let min_distance = (SEGMENT * SEGMENT / 3) as i64;
    if (from_begin - from_end).abs() < min_distance {
        return 64 << 10;
    }
    if from_begin > from_end {
        32 << 10
    } else {
        96 << 10
    }
}

/// How many bytes of `src` the next block should take. `savings` is the input consumed so far
/// minus the output produced; splitting is only attempted once the data has proven compressible.
pub fn optimal_block_size(
    src: &[u8],
    block_size_max: usize,
    strategy: Strategy,
    savings: i64,
) -> usize {
    const LEVELS: [usize; 10] = [0, 0, 1, 2, 2, 3, 3, 4, 4, 4];
    if src.len() < BLOCK_MAX || block_size_max < BLOCK_MAX {
        return src.len().min(block_size_max);
    }
    if savings < 3 {
        return BLOCK_MAX;
    }
    let level = LEVELS[strategy.number() as usize];
    let block = &src[..block_size_max];
    if level == 0 {
        split_from_borders(block)
    } else {
        split_by_chunks(block, level - 1)
    }
}

// ---------------------------------------------------------------------------------------------
// Post-parse splitting

const MIN_SEQUENCES_BLOCK_SPLITTING: usize = 300;
const MAX_NB_BLOCK_SPLITS: usize = 196;

/// A view of a block's sequences and the literals they consume.
pub struct Chunks<'a> {
    pub seqs: &'a [SeqDef],
    pub lits: &'a [u8],
    /// `lit_prefix[i]` is the literal bytes used by the first `i` sequences.
    lit_prefix: Vec<usize>,
}

impl<'a> Chunks<'a> {
    pub fn new(seqs: &'a [SeqDef], lits: &'a [u8]) -> Self {
        let mut lit_prefix = Vec::with_capacity(seqs.len() + 1);
        let mut total = 0usize;
        lit_prefix.push(0);
        for seq in seqs {
            total += seq.lit_len as usize;
            lit_prefix.push(total);
        }
        Chunks {
            seqs,
            lits,
            lit_prefix,
        }
    }

    /// The literals of sequences `start..end` (the block's trailing literals go with the last).
    pub fn literals(&self, start: usize, end: usize) -> &'a [u8] {
        let from = self.lit_prefix[start];
        let to = if end == self.seqs.len() {
            self.lits.len()
        } else {
            self.lit_prefix[end]
        };
        &self.lits[from..to]
    }
}

fn derive_helper(
    splits: &mut Vec<usize>,
    chunks: &Chunks,
    start: usize,
    end: usize,
    prev: &Entropy,
    strategy: Strategy,
) {
    if end - start < MIN_SEQUENCES_BLOCK_SPLITTING || splits.len() >= MAX_NB_BLOCK_SPLITS {
        return;
    }
    let mid = (start + end) / 2;
    let estimate = |from: usize, to: usize| {
        estimate_block_size(
            &chunks.seqs[from..to],
            chunks.literals(from, to),
            prev,
            strategy,
        )
    };
    let (Some(whole), Some(first), Some(second)) = (
        estimate(start, end),
        estimate(start, mid),
        estimate(mid, end),
    ) else {
        return;
    };
    if first + second < whole {
        derive_helper(splits, chunks, start, mid, prev, strategy);
        splits.push(mid);
        derive_helper(splits, chunks, mid, end, prev, strategy);
    }
}

/// The sequence indices where a block should be cut, followed by the sequence count; empty when
/// the block stays whole.
pub fn derive_block_splits(chunks: &Chunks, prev: &Entropy, strategy: Strategy) -> Vec<usize> {
    let nb_seq = chunks.seqs.len();
    if nb_seq <= 4 {
        return Vec::new();
    }
    let mut splits = Vec::new();
    derive_helper(&mut splits, chunks, 0, nb_seq, prev, strategy);
    if splits.is_empty() {
        return splits;
    }
    splits.push(nb_seq);
    splits
}

/// Replaces repeat-offset codes whose meaning differs between what the compressor assumed and
/// what a decoder will have, after partitions emitted raw or run-length disturbed the history.
pub fn resolve_off_codes(d_rep: &mut [u32; 3], c_rep: &mut [u32; 3], seqs: &mut [SeqDef]) {
    let resolve = |rep: &[u32; 3], off_base: u32, ll0: bool| -> u32 {
        let adjusted = off_base - 1 + u32::from(ll0);
        if adjusted == REP_NUM as u32 {
            rep[0].wrapping_sub(1)
        } else {
            rep[adjusted as usize]
        }
    };
    for seq in seqs.iter_mut() {
        let ll0 = seq.lit_len == 0;
        let off_base = seq.off_base;
        if off_base <= REP_NUM as u32 {
            let d_raw = resolve(d_rep, off_base, ll0);
            let c_raw = resolve(c_rep, off_base, ll0);
            if d_raw != c_raw {
                seq.off_base = c_raw + REP_NUM as u32;
            }
        }
        super::seqstore::update_rep(d_rep, seq.off_base, ll0);
        super::seqstore::update_rep(c_rep, off_base, ll0);
    }
}
