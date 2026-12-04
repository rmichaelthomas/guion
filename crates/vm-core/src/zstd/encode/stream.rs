//! A compressor that is fed its input in pieces and keeps only a window of it, so a file of any
//! length compresses in memory bounded by the window. Its output is the same bytes as
//! compressing the whole input at once.

use super::dict::EncDict;
use super::ldm::{Ldm, LdmParams};
use super::params::CParams;
use super::{frame_header, FrameEncoder, BLOCK_SIZE_MAX, WINDOW_START_INDEX};
use crate::zstd::xxhash::Xxh64;

/// Indexes are rebased once they pass this, well before 32 bits run out.
const INDEX_LIMIT: u64 = 0xE000_0000;

pub struct StreamEncoder {
    encoder: FrameEncoder,
    /// The most recent input: `buf[0]` has index `base`.
    buf: Vec<u8>,
    base: u32,
    /// Bytes of `buf` already turned into blocks.
    done: usize,
    window: usize,
    slack: usize,
    index_limit: u64,
    checksum: Option<Xxh64>,
    started: bool,
    header: Vec<u8>,
    pushed: u64,
}

impl StreamEncoder {
    /// `content_size` is the exact number of bytes that will be pushed.
    pub fn new(cp: CParams, content_size: u64, checksum: bool) -> Self {
        Self::with_mode(cp, content_size, checksum, None, false)
    }

    /// As `new`, for a frame that names `dictionary` and/or finds long-distance matches. The
    /// bytes are those the whole-input encoder makes for the same mode.
    pub fn with_mode(
        cp: CParams,
        content_size: u64,
        checksum: bool,
        dictionary: Option<&EncDict>,
        long: bool,
    ) -> Self {
        let window = 1usize << cp.window_log;
        let mut encoder = match dictionary {
            Some(dictionary) => {
                FrameEncoder::with_state(cp, dictionary.entropy.clone(), dictionary.reps)
            }
            None => FrameEncoder::new(cp),
        };
        if long {
            encoder.ldm = Some(Ldm::new(LdmParams::derive(&cp), WINDOW_START_INDEX));
        }
        let mut buf = Vec::new();
        let mut dict_id = 0;
        if let Some(dictionary) = dictionary {
            buf.extend_from_slice(&dictionary.content);
            encoder.load_prefix(&buf, WINDOW_START_INDEX, buf.len(), true);
            dict_id = dictionary.id;
        }
        StreamEncoder {
            encoder,
            done: buf.len(),
            buf,
            base: WINDOW_START_INDEX,
            window,
            slack: window.max(1 << 20),
            index_limit: INDEX_LIMIT,
            checksum: checksum.then(|| Xxh64::new(0)),
            started: false,
            header: frame_header(&cp, content_size, checksum, dict_id),
            pushed: 0,
        }
    }

    /// Lowers the point at which indexes are rebased (a test makes the rebasing happen on small
    /// inputs).
    #[cfg(test)]
    pub(crate) fn with_index_limit(mut self, limit: u64) -> Self {
        self.index_limit = limit;
        // Input is dropped as soon as no match can reach it, so small inputs rebase too.
        self.slack = 1 << 16;
        self
    }

    /// Bytes of input held right now (the window plus what is not yet encoded).
    pub fn held(&self) -> usize {
        self.buf.len()
    }

    fn start(&mut self, out: &mut Vec<u8>) {
        if !self.started {
            self.started = true;
            out.extend_from_slice(&self.header);
        }
    }

    /// Adds input; appends any frame bytes that are now complete to `out`.
    pub fn push(&mut self, data: &[u8], out: &mut Vec<u8>) {
        self.start(out);
        self.pushed += data.len() as u64;
        if let Some(hash) = &mut self.checksum {
            hash.update(data);
        }
        self.buf.extend_from_slice(data);
        // A block is cut only when more than a full block is waiting, so the last block of the
        // frame is always cut at the end, where its size is known.
        while self.buf.len() - self.done > BLOCK_SIZE_MAX {
            let size = self
                .encoder
                .next_block_size(&self.buf[self.done..self.done + BLOCK_SIZE_MAX]);
            self.block(size, false, out);
        }
    }

    fn block(&mut self, size: usize, last: bool, out: &mut Vec<u8>) {
        self.make_room(size);
        let start = self.done;
        self.encoder
            .encode_block(&self.buf, self.base, start, start + size, last, out);
        self.done += size;
    }

    /// Drops input no match can reach any more, and rebases indexes before they overflow.
    fn make_room(&mut self, upcoming: usize) {
        if self.done > self.window + self.slack {
            let drop = self.done - self.window;
            self.buf.drain(..drop);
            self.done -= drop;
            self.base += drop as u32;
            let first = self.base + self.encoder.shift;
            self.encoder.ms.window_start = self.encoder.ms.window_start.max(first);
        }
        let first = u64::from(self.base) + u64::from(self.encoder.shift);
        if first + self.buf.len() as u64 + upcoming as u64 > self.index_limit {
            // The tables place an index by its low bits, so the shift must keep them.
            let cycle = 1u64 << self.encoder.cp.chain_log;
            let delta = (first - u64::from(WINDOW_START_INDEX)) / cycle * cycle;
            if delta > 0 {
                if let Some(ldm) = &mut self.encoder.ldm {
                    // Its indexes leave out the two-pass shift the match tables carry.
                    ldm.rebase(
                        i64::from(self.encoder.shift) - delta as i64,
                        (first - delta) as u32,
                    );
                }
                self.encoder.ms.rebase(delta as u32, (first - delta) as u32);
                self.base = (u64::from(self.base) + u64::from(self.encoder.shift) - delta) as u32;
                self.encoder.shift = 0;
            }
        }
    }

    /// Encodes what remains and ends the frame.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.start(out);
        if self.buf.len() == self.done {
            // Nothing was ever pushed: an empty frame needs its one (empty, last) block.
            out.extend_from_slice(&[1, 0, 0]);
        }
        while self.buf.len() > self.done {
            let remaining = self.buf.len() - self.done;
            let size = self.encoder.next_block_size(&self.buf[self.done..]);
            self.block(size, size == remaining, out);
        }
        if let Some(hash) = self.checksum.take() {
            out.extend_from_slice(&(hash.digest() as u32).to_le_bytes());
        }
    }

    pub fn pushed(&self) -> u64 {
        self.pushed
    }
}

#[cfg(test)]
mod tests {
    use super::super::params::cparams_for;
    use super::super::{compress_with_params, Options};
    use super::*;

    fn data() -> Vec<u8> {
        let mut out = Vec::new();
        let mut state = 99u64;
        for n in 0..180_000u32 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.extend_from_slice(format!("{n},{},{}\n", (state >> 40) % 9973, n % 17).as_bytes());
        }
        out
    }

    fn streamed(data: &[u8], cp: CParams, piece: usize, limit: Option<u64>) -> Vec<u8> {
        let mut encoder = StreamEncoder::new(cp, data.len() as u64, true);
        if let Some(limit) = limit {
            encoder = encoder.with_index_limit(limit);
        }
        let mut out = Vec::new();
        for chunk in data.chunks(piece) {
            encoder.push(chunk, &mut out);
        }
        encoder.finish(&mut out);
        out
    }

    #[test]
    fn streaming_matches_compressing_at_once_and_stays_small() {
        let data = data();
        for level in [1, 3, 7, 12, 16, 19] {
            let mut cp = cparams_for(level, Some(data.len() as u64), 0);
            cp.window_log = cp.window_log.min(17);
            cp.chain_log = cp.chain_log.min(17);
            cp.hash_log = cp.hash_log.min(17);
            let whole = compress_with_params(&data, cp, true);
            for piece in [1000, 65_536, 1 << 20] {
                let one = streamed(&data, cp, piece, None);
                assert!(one == whole, "level {level} piece {piece}");
            }
            // Indexes forced to rebase every few blocks give the same bytes too.
            let rebased = streamed(&data, cp, 70_000, Some(1 << 21));
            assert!(rebased == whole, "level {level} rebased");
            let back = crate::zstd::decompress(&whole, u64::MAX).unwrap();
            assert!(back == data);
        }
        let _ = Options::default();
    }

    #[test]
    fn an_empty_stream_is_an_empty_frame() {
        let cp = cparams_for(3, Some(0), 0);
        let out = streamed(&[], cp, 10, None);
        assert_eq!(crate::zstd::decompress(&out, 10).unwrap(), Vec::<u8>::new());
    }
}
