//! The encoder: parameters, match finders, block coding and frame assembly.

pub mod block;
pub mod dfast;
pub mod dict;
pub mod fast;
pub mod geartab;
pub mod lazy;
pub mod ldm;
pub mod matcher;
pub mod opt;
pub mod params;
pub mod seqstore;
pub mod split;
pub mod stream;
pub mod train;

use block::{compress_seqstore, Entropy, Repeat, MIN_BLOCK_FOR_COMPRESSION};
use matcher::MatchState;
use params::{cparams_for, CParams, Strategy};
use seqstore::SeqStore;

use crate::zstd::xxhash::Xxh64;

pub const BLOCK_SIZE_MAX: usize = 128 << 10;
/// The first byte of data sits at this index, so an index of zero always means "empty".
pub const WINDOW_START_INDEX: u32 = 2;

#[derive(Clone, Debug)]
pub struct Options {
    pub level: i32,
    pub checksum: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            level: params::DEFAULT_LEVEL,
            checksum: false,
        }
    }
}

/// One frame's compression state.
pub struct FrameEncoder {
    pub cp: CParams,
    pub(crate) ms: MatchState,
    pub(crate) store: SeqStore,
    pub(crate) prev: Entropy,
    next: Entropy,
    rep: [u32; 3],
    first_block: bool,
    /// Added to the caller's index base: the two-pass strategy forgets its first pass this way.
    pub(crate) shift: u32,
    /// Input consumed minus output produced so far, the splitter's licence to split.
    savings: i64,
    opt: Option<opt::OptState>,
    ldm: Option<ldm::Ldm>,
    consumed: u64,
    produced: u64,
}

/// The fast, double-fast, lazy and binary-tree-lazy parsers over `buf[start..end]`.
fn basic_block(
    ms: &mut MatchState,
    store: &mut SeqStore,
    rep: &mut [u32; 3],
    buf: &[u8],
    base: u32,
    start: usize,
    end: usize,
) -> usize {
    match ms.cp.strategy {
        Strategy::Fast => fast::compress_block(ms, store, rep, buf, base, start, end),
        Strategy::DFast => dfast::compress_block(ms, store, rep, buf, base, start, end),
        _ => lazy::compress_block(ms, store, rep, buf, base, start, end),
    }
}

fn is_rle(src: &[u8]) -> bool {
    src.iter().all(|&byte| byte == src[0])
}

impl FrameEncoder {
    /// A fresh frame state whose first block starts from `entropy` and the repeat offsets `rep`
    /// (a dictionary's, or all zero for a job that continues a frame it did not start).
    pub fn with_state(cp: CParams, entropy: Option<Entropy>, rep: [u32; 3]) -> Self {
        let mut encoder = Self::new(cp);
        if let Some(entropy) = entropy {
            encoder.prev = entropy;
        }
        encoder.rep = rep;
        encoder
    }

    /// Indexes `buf[..len]`, bytes that precede the data about to be encoded (a dictionary or the
    /// overlap of an earlier job), into the match finder. With `dictionary` set the content stays
    /// reachable until the data has passed a window's length beyond it.
    pub fn load_prefix(&mut self, buf: &[u8], base: u32, len: usize, dictionary: bool) {
        let max = 1usize << (self.cp.hash_log + 3).max(self.cp.chain_log + 1).min(31);
        let from = len.saturating_sub(max);
        self.ms.next_to_update = base + from as u32;
        if dictionary {
            self.ms.loaded_dict_end = base + len as u32;
        }
        if len - from > 8 {
            match self.cp.strategy {
                Strategy::Fast => fast::fill_hash_table(&mut self.ms, buf, base, len),
                Strategy::DFast => dfast::fill_double_hash_table(&mut self.ms, buf, base, len),
                Strategy::Greedy | Strategy::Lazy | Strategy::Lazy2 | Strategy::BtLazy2 => {
                    lazy::prime(&mut self.ms, buf, base, len)
                }
                _ => opt::prime(&mut self.ms, buf, base, len),
            }
        }
        self.ms.next_to_update = base + len as u32;
    }

    /// Ends a dictionary's reach once the block about to be encoded lies a window beyond it.
    fn enforce_max_dist(&mut self, block_end_index: u32) {
        let max_dist = 1u32 << self.cp.window_log;
        let loaded = self.ms.loaded_dict_end;
        if loaded != 0 && u64::from(block_end_index) > u64::from(max_dist) + u64::from(loaded) {
            self.ms.window_start = self.ms.window_start.max(block_end_index - max_dist);
            self.ms.loaded_dict_end = 0;
        }
    }

    pub fn new(cp: CParams) -> Self {
        let mut ms = MatchState::new(cp);
        ms.window_start = WINDOW_START_INDEX;
        ms.next_to_update = WINDOW_START_INDEX;
        FrameEncoder {
            cp,
            ms,
            store: SeqStore::new(),
            prev: Entropy::new(),
            next: Entropy::new(),
            rep: [1, 4, 8],
            first_block: true,
            shift: 0,
            savings: 0,
            opt: (cp.strategy >= Strategy::BtOpt).then(opt::OptState::new),
            ldm: None,
            consumed: 0,
            produced: 0,
        }
    }

    fn block_size_max(&self) -> usize {
        BLOCK_SIZE_MAX.min(1usize << self.cp.window_log)
    }

    /// Runs the parser over `buf[start..end]`; returns the repeat offsets it ended on.
    fn parse(&mut self, buf: &[u8], base: u32, start: usize, end: usize) -> [u32; 3] {
        let mut rep = self.rep;
        let raw_base = base;
        let mut base = base + self.shift;
        let curr = start as u32 + base;
        if curr > self.ms.next_to_update + 384 {
            self.ms.next_to_update = curr - 192.min(curr - self.ms.next_to_update - 384);
        }
        self.store.reset();
        let mut ldm_seqs = self
            .ldm
            .as_mut()
            .map(|ldm| ldm.generate(buf, raw_base, start, end));
        let last = match self.cp.strategy {
            Strategy::Fast
            | Strategy::DFast
            | Strategy::Greedy
            | Strategy::Lazy
            | Strategy::Lazy2
            | Strategy::BtLazy2 => match ldm_seqs.as_mut() {
                None => basic_block(
                    &mut self.ms,
                    &mut self.store,
                    &mut rep,
                    buf,
                    base,
                    start,
                    end,
                ),
                Some(seqs) => ldm::block_compress(
                    seqs,
                    &mut self.ms,
                    &mut self.store,
                    &mut rep,
                    buf,
                    base,
                    start,
                    end,
                    &mut |ms, store, rep, from, to| {
                        basic_block(ms, store, rep, buf, base, from, to)
                    },
                ),
            },
            Strategy::BtOpt | Strategy::BtUltra | Strategy::BtUltra2 => {
                let os = self.opt.as_mut().expect("optimal parser state");
                let level = if self.cp.strategy == Strategy::BtOpt {
                    0
                } else {
                    2
                };
                let size = end - start;
                if self.cp.strategy == Strategy::BtUltra2
                    && os.is_fresh()
                    && self.ms.loaded_dict_end == 0
                    && curr == self.ms.window_start
                    && size > 8
                {
                    // A first pass over the first block only seeds the statistics; its
                    // sequences and its place in the window are then forgotten.
                    let mut scratch = rep;
                    opt::parse_block(
                        &mut self.ms,
                        os,
                        &self.prev,
                        &mut self.store,
                        &mut scratch,
                        buf,
                        base,
                        start,
                        end,
                        2,
                        ldm_seqs.as_ref(),
                    );
                    self.store.reset();
                    self.shift += size as u32;
                    base += size as u32;
                    self.ms.window_start += size as u32;
                    self.ms.next_to_update = self.ms.window_start;
                }
                opt::parse_block(
                    &mut self.ms,
                    os,
                    &self.prev,
                    &mut self.store,
                    &mut rep,
                    buf,
                    base,
                    start,
                    end,
                    level,
                    ldm_seqs.as_ref(),
                )
            }
        };
        self.store.store_last_literals(&buf[end - last..end]);
        rep
    }

    /// Whether parsed blocks may be cut where separate tables pay off.
    fn splits_after_parse(&self) -> bool {
        self.cp.strategy >= Strategy::BtOpt && self.cp.window_log >= 17
    }

    /// How many bytes the block starting at `data[0]` takes (`data` is everything left).
    pub fn next_block_size(&self, data: &[u8]) -> usize {
        split::optimal_block_size(data, self.block_size_max(), self.cp.strategy, self.savings)
    }

    /// Encodes one block's worth of parsed sequences (`seq_range`, `lit_range` into the store)
    /// for the source bytes `src`, appending header and body. Returns the kind written:
    /// 0 raw, 1 run-length, 2 compressed.
    fn finish_block(
        &mut self,
        src: &[u8],
        seq_range: (usize, usize),
        lit_range: (usize, usize),
        parsed: bool,
        last: bool,
        out: &mut Vec<u8>,
    ) -> u32 {
        let size = src.len();
        let header_at = out.len();
        out.extend_from_slice(&[0, 0, 0]);
        let mut c_size = 0usize;
        if parsed {
            c_size = compress_seqstore(
                &self.store.seqs[seq_range.0..seq_range.1],
                &self.store.lits[lit_range.0..lit_range.1],
                &self.prev,
                &mut self.next,
                self.cp.strategy,
                size,
                out,
            )
            .unwrap_or(0);
            if !self.first_block && c_size < 25 && is_rle(src) {
                out.truncate(header_at + 3);
                out.push(src[0]);
                c_size = 1;
            }
        }
        let (kind, field) = if c_size == 0 {
            out.truncate(header_at + 3);
            out.extend_from_slice(src);
            (0u32, size)
        } else if c_size == 1 {
            (1, size)
        } else {
            (2, c_size)
        };
        let header = u32::from(last) + (kind << 1) + ((field as u32) << 3);
        out[header_at..header_at + 3].copy_from_slice(&header.to_le_bytes()[..3]);
        if kind == 2 {
            std::mem::swap(&mut self.prev, &mut self.next);
        }
        if self.prev.of.repeat == Repeat::Valid {
            self.prev.of.repeat = Repeat::Check;
        }
        self.savings += size as i64 - (out.len() - header_at) as i64;
        self.consumed += size as u64;
        self.produced += (out.len() - header_at) as u64;
        kind
    }

    /// Appends one block (header included) for `buf[start..end]`; a parsed block may become
    /// several when the strategy splits after parsing.
    pub fn encode_block(
        &mut self,
        buf: &[u8],
        base: u32,
        start: usize,
        end: usize,
        last: bool,
        out: &mut Vec<u8>,
    ) {
        let size = end - start;
        self.enforce_max_dist(end as u32 + base + self.shift);
        if size < MIN_BLOCK_FOR_COMPRESSION {
            self.finish_block(&buf[start..end], (0, 0), (0, 0), false, last, out);
            self.first_block = false;
            return;
        }
        let rep_after = self.parse(buf, base, start, end);
        let nb_seq = self.store.seqs.len();
        let splits = if self.splits_after_parse() {
            let chunks = split::Chunks::new(&self.store.seqs, &self.store.lits);
            split::derive_block_splits(&chunks, &self.prev, self.cp.strategy)
        } else {
            Vec::new()
        };
        if splits.is_empty() {
            let kind = self.finish_block(
                &buf[start..end],
                (0, nb_seq),
                (0, self.store.lits.len()),
                true,
                last,
                out,
            );
            if kind == 2 {
                self.rep = rep_after;
            }
            self.first_block = false;
            return;
        }
        // Several blocks: `d_rep` is the history a decoder will have, `c_rep` the one the
        // parser assumed; partitions emitted raw or run-length make them diverge.
        let mut d_rep = self.rep;
        let mut c_rep = self.rep;
        let mut seq_at = 0usize;
        let mut lit_at = 0usize;
        let mut src_at = start;
        for (index, &seq_end) in splits.iter().enumerate() {
            let is_last = index + 1 == splits.len();
            let (lit_end, src_bytes) = {
                let seqs = &self.store.seqs[seq_at..seq_end];
                let lit_bytes: usize = seqs.iter().map(|seq| seq.lit_len as usize).sum();
                let match_bytes: usize = seqs.iter().map(|seq| seq.ml_base as usize + 3).sum();
                if is_last {
                    (self.store.lits.len(), end - src_at)
                } else {
                    (lit_at + lit_bytes, lit_bytes + match_bytes)
                }
            };
            let d_original = d_rep;
            split::resolve_off_codes(
                &mut d_rep,
                &mut c_rep,
                &mut self.store.seqs[seq_at..seq_end],
            );
            let kind = self.finish_block(
                &buf[src_at..src_at + src_bytes],
                (seq_at, seq_end),
                (lit_at, lit_end),
                true,
                last && is_last,
                out,
            );
            if kind != 2 {
                d_rep = d_original;
            }
            seq_at = seq_end;
            lit_at = lit_end;
            src_at += src_bytes;
        }
        self.rep = d_rep;
        self.first_block = false;
    }
}

fn frame_header(cp: &CParams, content_size: u64, checksum: bool, dict_id: u32) -> Vec<u8> {
    let window_size = 1u64 << cp.window_log;
    let single_segment = window_size >= content_size;
    let dict_code =
        u32::from(dict_id > 0) + u32::from(dict_id >= 256) + u32::from(dict_id >= 65536);
    let fcs_code = u32::from(content_size >= 256)
        + u32::from(content_size >= 65536 + 256)
        + u32::from(content_size >= 0xFFFF_FFFF);
    let descriptor =
        dict_code + (u32::from(checksum) << 2) + (u32::from(single_segment) << 5) + (fcs_code << 6);
    let mut out = Vec::with_capacity(18);
    out.extend_from_slice(&0xFD2F_B528u32.to_le_bytes());
    out.push(descriptor as u8);
    if !single_segment {
        out.push(((cp.window_log - 10) << 3) as u8);
    }
    match dict_code {
        1 => out.push(dict_id as u8),
        2 => out.extend_from_slice(&(dict_id as u16).to_le_bytes()),
        3 => out.extend_from_slice(&dict_id.to_le_bytes()),
        _ => {}
    }
    match fcs_code {
        0 => {
            if single_segment {
                out.push(content_size as u8);
            }
        }
        1 => out.extend_from_slice(&((content_size - 256) as u16).to_le_bytes()),
        2 => out.extend_from_slice(&(content_size as u32).to_le_bytes()),
        _ => out.extend_from_slice(&content_size.to_le_bytes()),
    }
    out
}

/// Compresses `data` into one frame at the given level.
pub fn compress(data: &[u8], options: &Options) -> Vec<u8> {
    let cp = cparams_for(options.level, Some(data.len() as u64), 0);
    compress_with_params(data, cp, options.checksum)
}

/// Encodes `buf[prefix..]` as blocks appended to `out`; `last` marks the end of the frame.
fn encode_blocks(
    encoder: &mut FrameEncoder,
    buf: &[u8],
    base: u32,
    prefix: usize,
    last: bool,
    out: &mut Vec<u8>,
) {
    if buf.len() == prefix {
        if last {
            out.extend_from_slice(&[1, 0, 0]);
        }
        return;
    }
    let mut at = prefix;
    while at < buf.len() {
        let size = encoder.next_block_size(&buf[at..]);
        let end = at + size;
        encoder.encode_block(buf, base, at, end, last && end == buf.len(), out);
        at = end;
    }
}

fn append_checksum(data: &[u8], out: &mut Vec<u8>) {
    let mut hash = Xxh64::new(0);
    hash.update(data);
    out.extend_from_slice(&(hash.digest() as u32).to_le_bytes());
}

/// Compresses `data` into one frame with explicit parameters.
pub fn compress_with_params(data: &[u8], cp: CParams, checksum: bool) -> Vec<u8> {
    let mut encoder = FrameEncoder::new(cp);
    let mut out = frame_header(&cp, data.len() as u64, checksum, 0);
    encode_blocks(&mut encoder, data, WINDOW_START_INDEX, 0, true, &mut out);
    if checksum {
        append_checksum(data, &mut out);
    }
    out
}

/// The parameters of long-distance matching at `level` with a window of `1 << window_log`
/// (shrunk when the input is smaller than the window).
pub fn long_cparams(level: i32, size: u64, window_log: u32) -> CParams {
    let mut cp = cparams_for(level, Some(size), 0);
    cp.window_log = window_log;
    params::adjust(cp, Some(size), 0)
}

/// Compresses `data` into one frame with long-distance matching. Indexes are 32 bits, so the
/// input must be under 3 GiB; the caller checks.
pub fn compress_long(data: &[u8], level: i32, window_log: u32, checksum: bool) -> Vec<u8> {
    let cp = long_cparams(level, data.len() as u64, window_log);
    let mut encoder = FrameEncoder::new(cp);
    encoder.ldm = Some(ldm::Ldm::new(
        ldm::LdmParams::derive(&cp),
        WINDOW_START_INDEX,
    ));
    let mut out = frame_header(&cp, data.len() as u64, checksum, 0);
    encode_blocks(&mut encoder, data, WINDOW_START_INDEX, 0, true, &mut out);
    if checksum {
        append_checksum(data, &mut out);
    }
    out
}

/// Compresses `data` into one frame that names `dictionary`.
pub fn compress_with_dictionary(
    data: &[u8],
    level: i32,
    dictionary: &dict::EncDict,
    checksum: bool,
) -> Vec<u8> {
    let cp = cparams_for(level, Some(data.len() as u64), dictionary.content.len());
    let mut encoder = FrameEncoder::with_state(cp, dictionary.entropy.clone(), dictionary.reps);
    let mut buf = Vec::with_capacity(dictionary.content.len() + data.len());
    buf.extend_from_slice(&dictionary.content);
    buf.extend_from_slice(data);
    let base = WINDOW_START_INDEX;
    encoder.load_prefix(&buf, base, dictionary.content.len(), true);
    let mut out = frame_header(&cp, data.len() as u64, checksum, dictionary.id);
    encode_blocks(
        &mut encoder,
        &buf,
        base,
        dictionary.content.len(),
        true,
        &mut out,
    );
    if checksum {
        append_checksum(data, &mut out);
    }
    out
}

/// Runs `count` jobs, given a function that compresses job `n`, and returns their outputs in
/// order: one after another, or on several threads.
pub type JobFn<'a> = &'a (dyn Fn(usize) -> Vec<u8> + Sync);
pub type JobRunner<'a> = dyn Fn(usize, JobFn<'_>) -> Vec<Vec<u8>> + 'a;

/// The size of the pieces a parallel compression splits its input into, and how much of the
/// piece before each is shown to the next as history. Both depend only on the parameters, never
/// on how many workers there are, so the output is the same for any number of them.
pub fn job_plan(cp: &CParams) -> (usize, usize) {
    let job_log = (cp.window_log + 2).clamp(20, 30);
    let overlap_log = match cp.strategy {
        Strategy::BtUltra2 => 9,
        Strategy::BtUltra | Strategy::BtOpt => 8,
        Strategy::BtLazy2 | Strategy::Lazy2 => 7,
        _ => 6,
    };
    let ratio = 9 - overlap_log;
    let overlap = if ratio >= 8 {
        0
    } else {
        1usize << (cp.window_log - ratio)
    };
    (1usize << job_log, overlap)
}

/// Compresses one job: `data[start..end]` with up to `overlap` bytes before it as history.
fn compress_job(data: &[u8], start: usize, end: usize, overlap: usize, cp: CParams) -> Vec<u8> {
    let history = overlap.min(start);
    let buf = &data[start - history..end];
    let rep = if start == 0 { [1, 4, 8] } else { [0, 0, 0] };
    let mut encoder = FrameEncoder::with_state(cp, None, rep);
    let base = WINDOW_START_INDEX;
    if history > 0 {
        encoder.load_prefix(buf, base, history, false);
    }
    let mut out = Vec::with_capacity((end - start) / 2 + 64);
    encode_blocks(
        &mut encoder,
        buf,
        base,
        history,
        end == data.len(),
        &mut out,
    );
    out
}

/// Compresses `data` into one frame by cutting it into jobs that are compressed independently
/// (each seeing the end of the one before it), `workers` at a time. `spawn` runs the jobs: it
/// receives how many there are and a function that compresses job `n`, and returns every job's
/// output in order.
pub fn compress_jobs(data: &[u8], level: i32, checksum: bool, run: &JobRunner) -> Vec<u8> {
    let cp = cparams_for(level, Some(data.len() as u64), 0);
    compress_jobs_with(data, cp, checksum, run)
}

/// [`compress_jobs`] with explicit parameters.
pub fn compress_jobs_with(data: &[u8], cp: CParams, checksum: bool, run: &JobRunner) -> Vec<u8> {
    let (job_size, overlap) = job_plan(&cp);
    let jobs = data.len().div_ceil(job_size).max(1);
    let one = |n: usize| {
        let start = n * job_size;
        compress_job(data, start, (start + job_size).min(data.len()), overlap, cp)
    };
    let mut out = frame_header(&cp, data.len() as u64, checksum, 0);
    for piece in run(jobs, &one) {
        out.extend_from_slice(&piece);
    }
    if checksum {
        append_checksum(data, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"a".to_vec(),
            b"abcabcabcabc".to_vec(),
            vec![7u8; 100_000],
        ];
        let mut text = Vec::new();
        for n in 0..4000u32 {
            text.extend_from_slice(format!("row {n},{},{}\n", n * 7 % 13, n % 5).as_bytes());
        }
        out.push(text);
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut noise = Vec::new();
        for _ in 0..70_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            noise.push((state >> 24) as u8);
        }
        out.push(noise.clone());
        let mut mixed = noise[..30_000].to_vec();
        mixed.extend_from_slice(&noise[..30_000]);
        mixed.extend(std::iter::repeat_n(b'z', 5000));
        out.push(mixed);
        out
    }

    #[test]
    fn every_parser_round_trips() {
        for level in 1..=19 {
            for (index, data) in samples().iter().enumerate() {
                let packed = compress(
                    data,
                    &Options {
                        level,
                        checksum: level % 2 == 0,
                    },
                );
                let back = crate::zstd::decompress(&packed, u64::MAX)
                    .unwrap_or_else(|error| panic!("level {level} sample {index}: {error}"));
                assert!(&back == data, "level {level} sample {index} differs");
            }
        }
    }

    fn serial(count: usize, job: &(dyn Fn(usize) -> Vec<u8> + Sync)) -> Vec<Vec<u8>> {
        (0..count).map(job).collect()
    }

    #[test]
    fn jobs_make_one_valid_frame_at_every_level() {
        let mut data = Vec::new();
        for n in 0..260_000u32 {
            data.extend_from_slice(
                format!("{n},{},{}\n", n * 7 % 13, (n % 1009) * (n % 31)).as_bytes(),
            );
        }
        assert!(data.len() > 3 << 20);
        for level in [1, 3, 5, 8, 12, 16, 19] {
            // A small window makes the jobs small enough to have several in a short input.
            let mut cp = cparams_for(level, Some(data.len() as u64), 0);
            cp.window_log = cp.window_log.min(18);
            let packed = compress_jobs_with(&data, cp, true, &serial);
            assert!(job_plan(&cp).0 < data.len());
            let back = crate::zstd::decompress(&packed, u64::MAX).unwrap();
            assert!(back == data, "level {level}");
        }
    }

    #[test]
    fn a_dictionary_frame_round_trips_and_helps() {
        let content: Vec<u8> = (0..400u32)
            .flat_map(|n| format!("name={n};kind=widget;state=active;\n").into_bytes())
            .collect();
        let dict = dict::EncDict {
            id: 77,
            content: content.clone(),
            entropy: None,
            reps: [1, 4, 8],
        };
        let sample: Vec<u8> = (150..170u32)
            .flat_map(|n| format!("name={n};kind=widget;state=active;\n").into_bytes())
            .collect();
        let parsed = crate::zstd::decode::Dictionary {
            id: 77,
            content,
            entropy: None,
            reps: [1, 4, 8],
        };
        for level in [1, 3, 6, 9, 14, 19] {
            let packed = compress_with_dictionary(&sample, level, &dict, false);
            let back = crate::zstd::decode::decompress(&packed, u64::MAX, Some(&parsed), 27)
                .unwrap_or_else(|error| panic!("level {level}: {error}"));
            assert!(back == sample, "level {level}");
            let plain = compress(
                &sample,
                &Options {
                    level,
                    checksum: false,
                },
            );
            assert!(packed.len() < plain.len(), "level {level}");
        }
    }

    #[test]
    fn long_matching_round_trips_and_finds_distant_repeats() {
        let mut state = 7u64;
        let mut noise = Vec::new();
        for _ in 0..300_000 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            noise.push((state >> 33) as u8);
        }
        // A block of noise, a long stretch of other noise, then the first block again.
        let mut data = noise[..100_000].to_vec();
        data.extend_from_slice(&noise[100_000..300_000]);
        data.extend_from_slice(&noise[..100_000]);
        for level in [1, 3, 6, 12, 16, 19] {
            let long = compress_long(&data, level, 20, level % 2 == 0);
            let back = crate::zstd::decompress(&long, u64::MAX).unwrap();
            assert!(back == data, "level {level}");
            // The window of the ordinary parsers at this size cannot see the repeat.
            let mut cp = cparams_for(level, Some(data.len() as u64), 0);
            cp.window_log = 17;
            let plain = compress_with_params(&data, cp, false);
            assert!(
                long.len() + 50_000 < plain.len(),
                "level {level}: {} {}",
                long.len(),
                plain.len()
            );
        }
    }
}
