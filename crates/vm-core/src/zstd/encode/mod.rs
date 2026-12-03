//! The encoder: parameters, match finders, block coding and frame assembly.

pub mod block;
pub mod dfast;
pub mod fast;
pub mod lazy;
pub mod matcher;
pub mod opt;
pub mod params;
pub mod seqstore;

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
    ms: MatchState,
    store: SeqStore,
    prev: Entropy,
    next: Entropy,
    rep: [u32; 3],
    first_block: bool,
    /// Added to the caller's index base: the two-pass strategy forgets its first pass this way.
    shift: u32,
    opt: Option<opt::OptState>,
    consumed: u64,
    produced: u64,
}

fn is_rle(src: &[u8]) -> bool {
    src.iter().all(|&byte| byte == src[0])
}

impl FrameEncoder {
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
            opt: (cp.strategy >= Strategy::BtOpt).then(opt::OptState::new),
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
        let mut base = base + self.shift;
        let curr = start as u32 + base;
        if curr > self.ms.next_to_update + 384 {
            self.ms.next_to_update = curr - 192.min(curr - self.ms.next_to_update - 384);
        }
        self.store.reset();
        let last = match self.cp.strategy {
            Strategy::Fast => fast::compress_block(
                &mut self.ms,
                &mut self.store,
                &mut rep,
                buf,
                base,
                start,
                end,
            ),
            Strategy::DFast => dfast::compress_block(
                &mut self.ms,
                &mut self.store,
                &mut rep,
                buf,
                base,
                start,
                end,
            ),
            Strategy::Greedy | Strategy::Lazy | Strategy::Lazy2 | Strategy::BtLazy2 => {
                lazy::compress_block(
                    &mut self.ms,
                    &mut self.store,
                    &mut rep,
                    buf,
                    base,
                    start,
                    end,
                )
            }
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
                )
            }
        };
        self.store.store_last_literals(&buf[end - last..end]);
        rep
    }

    /// Appends one block (header included) for `buf[start..end]`.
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
        let header_at = out.len();
        out.extend_from_slice(&[0, 0, 0]);
        let mut c_size = 0usize;
        let mut rep_after = self.rep;
        if size >= MIN_BLOCK_FOR_COMPRESSION {
            rep_after = self.parse(buf, base, start, end);
            c_size = compress_seqstore(
                &self.store,
                &self.prev,
                &mut self.next,
                self.cp.strategy,
                size,
                out,
            )
            .unwrap_or(0);
            if !self.first_block && c_size < 25 && is_rle(&buf[start..end]) {
                out.truncate(header_at + 3);
                out.push(buf[start]);
                c_size = 1;
            }
        }
        let last_flag = u32::from(last);
        let (kind, field) = if c_size == 0 {
            out.truncate(header_at + 3);
            out.extend_from_slice(&buf[start..end]);
            (0u32, size)
        } else if c_size == 1 {
            (1, size)
        } else {
            (2, c_size)
        };
        let header = last_flag + (kind << 1) + ((field as u32) << 3);
        out[header_at..header_at + 3].copy_from_slice(&header.to_le_bytes()[..3]);
        if c_size > 1 {
            std::mem::swap(&mut self.prev, &mut self.next);
            self.rep = rep_after;
        }
        if self.prev.of.repeat == Repeat::Valid {
            self.prev.of.repeat = Repeat::Check;
        }
        self.first_block = false;
        self.consumed += size as u64;
        self.produced += (out.len() - header_at) as u64;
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
    let mut encoder = FrameEncoder::new(cp);
    let mut out = frame_header(&cp, data.len() as u64, options.checksum, 0);
    let block_max = encoder.block_size_max();
    let base = WINDOW_START_INDEX;
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0]);
    }
    let mut at = 0;
    while at < data.len() {
        let size = (data.len() - at).min(block_max);
        let last = at + size == data.len();
        encoder.encode_block(data, base, at, at + size, last, &mut out);
        at += size;
    }
    if options.checksum {
        let mut hash = Xxh64::new(0);
        hash.update(data);
        out.extend_from_slice(&(hash.digest() as u32).to_le_bytes());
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
}
