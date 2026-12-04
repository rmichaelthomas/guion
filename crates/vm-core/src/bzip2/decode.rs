//! The bzip2 decoder: stream header, blocks (Huffman, move-to-front and run-length stages, the
//! Burrows-Wheeler inverse, the first run-length stage), randomised blocks, the block and
//! combined CRCs, and several streams one after another.

use super::crc;
use super::rand_table::RAND_TABLE;
use crate::compress::{failure, limit_failure, CompressFailure};
use std::io::Read;

const BLOCK_MAGIC: u64 = 0x3141_5926_5359;
const END_MAGIC: u64 = 0x1772_4538_5090;
const MAX_CODE_LEN: usize = 20;
const MAX_ALPHA: usize = 258;
const LOOKUP_BITS: u32 = 10;

fn corrupt(why: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_CORRUPT",
        format!("the bzip2 data is not valid: {why}"),
    )
}

fn truncated() -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        "the bzip2 data ends before the stream is complete",
    )
}

/// Reads bits most significant first from a byte source.
pub struct BitReader<R: Read> {
    src: R,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    bits: u64,
    nbits: u32,
    eof: bool,
    pub io_error: Option<std::io::Error>,
}

impl<R: Read> BitReader<R> {
    pub fn new(src: R) -> Self {
        BitReader {
            src,
            buf: vec![0; 1 << 16],
            pos: 0,
            end: 0,
            bits: 0,
            nbits: 0,
            eof: false,
            io_error: None,
        }
    }

    fn fill_buf(&mut self) {
        if self.eof {
            return;
        }
        loop {
            match self.src.read(&mut self.buf) {
                Ok(0) => {
                    self.eof = true;
                    self.pos = 0;
                    self.end = 0;
                    return;
                }
                Ok(count) => {
                    self.pos = 0;
                    self.end = count;
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.eof = true;
                    self.pos = 0;
                    self.end = 0;
                    self.io_error = Some(error);
                    return;
                }
            }
        }
    }

    /// Tops the bit buffer up to at least 57 bits, or as many as the input has left.
    #[inline(always)]
    fn refill(&mut self) {
        if self.nbits >= 57 {
            return;
        }
        if self.end - self.pos >= 8 {
            let mut word = [0u8; 8];
            word.copy_from_slice(&self.buf[self.pos..self.pos + 8]);
            self.bits |= u64::from_be_bytes(word) >> self.nbits;
            let take = (64 - self.nbits) / 8;
            self.pos += take as usize;
            self.nbits += take * 8;
            return;
        }
        self.refill_slow();
    }

    #[cold]
    fn refill_slow(&mut self) {
        while self.nbits <= 56 {
            if self.pos == self.end {
                self.fill_buf();
                if self.pos == self.end {
                    return;
                }
            }
            self.bits |= u64::from(self.buf[self.pos]) << (56 - self.nbits);
            self.pos += 1;
            self.nbits += 8;
        }
    }

    /// Reads `n` bits (at most 32).
    #[inline]
    pub fn get(&mut self, n: u32) -> Result<u32, CompressFailure> {
        if self.nbits < n {
            self.refill();
            if self.nbits < n {
                return Err(truncated());
            }
        }
        let v = (self.bits >> (64 - n)) as u32;
        self.bits <<= n;
        self.nbits -= n;
        Ok(v)
    }

    fn get_bit(&mut self) -> Result<bool, CompressFailure> {
        Ok(self.get(1)? != 0)
    }

    fn get48(&mut self) -> Result<u64, CompressFailure> {
        let hi = u64::from(self.get(24)?);
        let lo = u64::from(self.get(24)?);
        Ok(hi << 24 | lo)
    }

    /// Drops the bits up to the next byte boundary.
    fn align(&mut self) {
        let drop = self.nbits % 8;
        self.bits <<= drop;
        self.nbits -= drop;
    }

    /// True when no byte is left to read (after `align`).
    fn at_end(&mut self) -> bool {
        if self.nbits > 0 {
            return false;
        }
        if self.pos == self.end {
            self.fill_buf();
        }
        self.pos == self.end
    }
}

/// A Huffman table for decoding: a lookup of the first `LOOKUP_BITS` bits, and canonical
/// limits for longer codes.
struct Table {
    /// (length << 16 | symbol), or 0 for a code longer than `LOOKUP_BITS`.
    lookup: Vec<u32>,
    limit: [u32; MAX_CODE_LEN + 2],
    base: [i32; MAX_CODE_LEN + 2],
    perm: Vec<u16>,
    min_len: u32,
    max_len: u32,
}

impl Table {
    fn new(lengths: &[u8]) -> Result<Table, CompressFailure> {
        let alpha = lengths.len();
        let min_len = u32::from(*lengths.iter().min().unwrap());
        let max_len = u32::from(*lengths.iter().max().unwrap());
        let mut count = [0u32; MAX_CODE_LEN + 2];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let mut perm = Vec::with_capacity(alpha);
        for l in min_len..=max_len {
            for (sym, &len) in lengths.iter().enumerate() {
                if u32::from(len) == l {
                    perm.push(sym as u16);
                }
            }
        }
        // Canonical codes: the first code of each length, left-aligned to MAX_CODE_LEN bits.
        let mut limit = [0u32; MAX_CODE_LEN + 2];
        let mut base = [0i32; MAX_CODE_LEN + 2];
        let mut lookup = vec![0u32; 1 << LOOKUP_BITS];
        let mut code = 0u32;
        let mut index = 0u32;
        for l in min_len..=max_len {
            let n = count[l as usize];
            // Codes of this length are code .. code + n.
            if u64::from(code) + u64::from(n) > 1u64 << l {
                return Err(corrupt("a Huffman table is over-subscribed"));
            }
            base[l as usize] = index as i32 - code as i32;
            limit[l as usize] = if n == 0 {
                0
            } else {
                (code + n) << (MAX_CODE_LEN as u32 - l)
            };
            if l <= LOOKUP_BITS {
                for i in 0..n {
                    let c = code + i;
                    let sym = u32::from(perm[(index + i) as usize]);
                    let first = (c << (LOOKUP_BITS - l)) as usize;
                    let span = 1usize << (LOOKUP_BITS - l);
                    for slot in &mut lookup[first..first + span] {
                        *slot = l << 16 | sym;
                    }
                }
            }
            index += n;
            code = (code + n) << 1;
        }
        Ok(Table {
            lookup,
            limit,
            base,
            perm,
            min_len,
            max_len,
        })
    }

    /// Decodes one symbol from the top of `bits` (left-aligned, at least `max_len` valid or
    /// padded with zeros); returns (symbol, length).
    #[inline(always)]
    fn decode(&self, bits: u64) -> Option<(u16, u32)> {
        let e = self.lookup[(bits >> (64 - LOOKUP_BITS)) as usize];
        if e != 0 {
            return Some(((e & 0xffff) as u16, e >> 16));
        }
        self.decode_long(bits)
    }

    #[cold]
    fn decode_long(&self, bits: u64) -> Option<(u16, u32)> {
        let top = (bits >> (64 - MAX_CODE_LEN as u32)) as u32;
        let mut l = self.min_len.max(LOOKUP_BITS + 1);
        while l <= self.max_len {
            if top < self.limit[l as usize] {
                let code = top >> (MAX_CODE_LEN as u32 - l);
                let idx = code as i32 + self.base[l as usize];
                return self.perm.get(idx as usize).map(|&s| (s, l));
            }
            l += 1;
        }
        None
    }
}

/// One stream's decoder state, reused across blocks.
pub struct Decoder<R: Read> {
    pub bits: BitReader<R>,
    tt: Vec<u32>,
    scratch: Vec<u8>,
}

impl<R: Read> Decoder<R> {
    pub fn new(src: R) -> Self {
        Decoder {
            bits: BitReader::new(src),
            tt: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Reads a `BZh1` to `BZh9` header; returns the block size multiplier, or None when the
    /// input is at its end.
    fn read_header(&mut self, first: bool) -> Result<Option<u32>, CompressFailure> {
        if !first && self.bits.at_end() {
            return Ok(None);
        }
        let mut head = [0u8; 4];
        for (i, slot) in head.iter_mut().enumerate() {
            *slot = match self.bits.get(8) {
                Ok(v) => v as u8,
                Err(_) if i > 0 || first => {
                    return Err(if first && i == 0 {
                        failure(
                            "E_COMPRESS_TRUNCATED",
                            "the bzip2 data is empty: a bzip2 stream has at least a header",
                        )
                    } else {
                        truncated()
                    })
                }
                Err(e) => return Err(e),
            };
        }
        if &head[..3] != b"BZh" {
            if first {
                return Err(corrupt("it does not begin with `BZh`"));
            }
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                "data follows the last bzip2 stream and is not another stream",
            ));
        }
        if !(b'1'..=b'9').contains(&head[3]) {
            return Err(corrupt("the block size is not `1` to `9`"));
        }
        Ok(Some(u32::from(head[3] - b'0')))
    }

    /// Decodes every stream, appending the output to `dest` after each block; `flush` is called
    /// with `dest` after every block and may empty it. `base` counts bytes already produced
    /// and flushed; `limit` bounds the total.
    pub fn run(
        &mut self,
        dest: &mut Vec<u8>,
        limit: u64,
        flush: &mut dyn FnMut(&mut Vec<u8>) -> Result<(), CompressFailure>,
    ) -> Result<u64, CompressFailure> {
        let mut total = 0u64;
        let mut first = true;
        loop {
            let level = match self.read_header(first) {
                Ok(Some(level)) => level,
                Ok(None) => break,
                Err(error) => return Err(error),
            };
            first = false;
            let mut combined = 0u32;
            loop {
                let magic = self.bits.get48()?;
                if magic == END_MAGIC {
                    let stored = self.bits.get(32)?;
                    if stored != combined {
                        return Err(corrupt("the stream's combined CRC does not match"));
                    }
                    self.bits.align();
                    break;
                }
                if magic != BLOCK_MAGIC {
                    return Err(corrupt("a block does not begin with its marker"));
                }
                let stored = self.bits.get(32)?;
                let start = dest.len();
                self.block(level, dest, total, limit)?;
                let got = crc::crc32(&dest[start..]);
                if got != stored {
                    return Err(corrupt("a block's CRC does not match its data"));
                }
                combined = (combined << 1 | combined >> 31) ^ got;
                total += (dest.len() - start) as u64;
                flush(dest)?;
            }
        }
        Ok(total)
    }

    /// Decodes one block after its CRC, appending the output to `dest`.
    fn block(
        &mut self,
        level: u32,
        dest: &mut Vec<u8>,
        produced: u64,
        limit: u64,
    ) -> Result<(), CompressFailure> {
        let randomised = self.bits.get_bit()?;
        let orig_ptr = self.bits.get(24)? as usize;
        // Which byte values occur.
        let used_groups = self.bits.get(16)?;
        let mut seq_to_unseq = [0u8; 256];
        let mut in_use = 0usize;
        for g in 0..16 {
            if used_groups & (0x8000 >> g) != 0 {
                let bits = self.bits.get(16)?;
                for k in 0..16 {
                    if bits & (0x8000 >> k) != 0 {
                        seq_to_unseq[in_use] = (g * 16 + k) as u8;
                        in_use += 1;
                    }
                }
            }
        }
        if in_use == 0 {
            return Err(corrupt("a block uses no byte values"));
        }
        let alpha = in_use + 2;
        let groups = self.bits.get(3)? as usize;
        if !(2..=6).contains(&groups) {
            return Err(corrupt("a block has a bad number of Huffman tables"));
        }
        let n_selectors = self.bits.get(15)? as usize;
        if n_selectors < 1 {
            return Err(corrupt("a block has no selectors"));
        }
        let mut selectors = Vec::with_capacity(n_selectors.min(18002));
        let mut order = [0u8, 1, 2, 3, 4, 5];
        for _ in 0..n_selectors {
            let mut j = 0usize;
            while self.bits.get_bit()? {
                j += 1;
                if j >= groups {
                    return Err(corrupt("a selector is out of range"));
                }
            }
            let v = order[j];
            order.copy_within(0..j, 1);
            order[0] = v;
            // Selectors beyond bzip2's 18002 are read and ignored, as libbz2 does.
            if selectors.len() < 18002 {
                selectors.push(v);
            }
        }
        let mut tables = Vec::with_capacity(groups);
        let mut lengths = [0u8; MAX_ALPHA];
        for _ in 0..groups {
            let mut curr = self.bits.get(5)? as i32;
            for slot in lengths.iter_mut().take(alpha) {
                loop {
                    if !(1..=MAX_CODE_LEN as i32).contains(&curr) {
                        return Err(corrupt("a Huffman code length is out of range"));
                    }
                    if !self.bits.get_bit()? {
                        break;
                    }
                    if self.bits.get_bit()? {
                        curr -= 1;
                    } else {
                        curr += 1;
                    }
                }
                *slot = curr as u8;
            }
            tables.push(Table::new(&lengths[..alpha])?);
        }

        // Huffman, run-length and move-to-front decoding into `tt`.
        let block_max = 100_000 * level as usize;
        self.tt.clear();
        self.tt.resize(block_max, 0);
        let tt = &mut self.tt[..];
        let mut unzftab = [0u32; 256];
        let mut mtf = [0u8; 256];
        mtf[..in_use].copy_from_slice(&seq_to_unseq[..in_use]);
        let eob = (in_use + 1) as u16;
        let mut nblock = 0usize;
        let mut run_len = 0usize;
        let mut run_weight = 1usize;
        let mut selector_at = 0usize;
        'blocks: loop {
            if selector_at >= selectors.len() {
                return Err(corrupt("a block ran out of selectors"));
            }
            let table = &tables[selectors[selector_at] as usize];
            selector_at += 1;
            for _ in 0..50 {
                self.bits.refill();
                let (sym, len) = match table.decode(self.bits.bits) {
                    Some(found) => found,
                    None => return Err(corrupt("a Huffman code is not in its table")),
                };
                if len > self.bits.nbits {
                    return Err(truncated());
                }
                self.bits.bits <<= len;
                self.bits.nbits -= len;
                if sym <= 1 {
                    // RUNA and RUNB: bijective base 2 digits of a run of the front symbol.
                    if run_weight > 2 * 1024 * 1024 {
                        return Err(corrupt("a run is too long"));
                    }
                    run_len += run_weight << sym;
                    run_weight <<= 1;
                    continue;
                }
                if run_len > 0 {
                    let byte = mtf[0];
                    if nblock + run_len > block_max {
                        return Err(corrupt("a block is longer than its declared size"));
                    }
                    unzftab[byte as usize] += run_len as u32;
                    tt[nblock..nblock + run_len].fill(u32::from(byte));
                    nblock += run_len;
                    run_len = 0;
                    run_weight = 1;
                }
                if sym == eob {
                    break 'blocks;
                }
                if nblock >= block_max {
                    return Err(corrupt("a block is longer than its declared size"));
                }
                let idx = (sym - 1) as usize;
                if idx >= in_use {
                    return Err(corrupt("a move-to-front index is out of range"));
                }
                let byte = mtf[idx];
                mtf.copy_within(0..idx, 1);
                mtf[0] = byte;
                unzftab[byte as usize] += 1;
                tt[nblock] = u32::from(byte);
                nblock += 1;
            }
        }
        if orig_ptr >= nblock {
            return Err(corrupt("a block's starting position is out of range"));
        }

        // Inverse Burrows-Wheeler transform.
        let mut cftab = [0u32; 257];
        for i in 0..256 {
            cftab[i + 1] = cftab[i] + unzftab[i];
        }
        for i in 0..nblock {
            let byte = (tt[i] & 0xff) as usize;
            let slot = cftab[byte] as usize;
            tt[slot] |= (i as u32) << 8;
            cftab[byte] += 1;
        }
        self.scratch.clear();
        self.scratch.resize(nblock, 0);
        let bytes = &mut self.scratch[..];
        let mut pos = (tt[orig_ptr] >> 8) as usize;
        if randomised {
            let mut r_to_go = 0u32;
            let mut r_pos = 0usize;
            for out in bytes.iter_mut() {
                let entry = tt[pos];
                *out = (entry & 0xff) as u8;
                pos = (entry >> 8) as usize;
                if r_to_go == 0 {
                    r_to_go = u32::from(RAND_TABLE[r_pos]);
                    r_pos = (r_pos + 1) & 511;
                }
                r_to_go -= 1;
                if r_to_go == 1 {
                    *out ^= 1;
                }
            }
        } else {
            for out in bytes.iter_mut() {
                let entry = tt[pos];
                *out = (entry & 0xff) as u8;
                pos = (entry >> 8) as usize;
            }
        }

        // Undo the first run-length stage: four equal bytes are followed by a repeat count.
        let room = limit.saturating_sub(produced);
        let start = dest.len();
        dest.reserve(nblock + nblock / 8);
        let mut prev: i32 = -1;
        let mut count = 0u32;
        let mut i = 0usize;
        while i < nblock {
            let stop = (i + 4096).min(nblock);
            while i < stop {
                let b = bytes[i];
                i += 1;
                if count == 4 {
                    let n = b as usize;
                    let byte = prev as u8;
                    dest.resize(dest.len() + n, byte);
                    count = 0;
                    prev = -1;
                    continue;
                }
                if i32::from(b) == prev {
                    count += 1;
                } else {
                    prev = i32::from(b);
                    count = 1;
                }
                dest.push(b);
            }
            if (dest.len() - start) as u64 > room {
                return Err(limit_failure(limit));
            }
        }
        Ok(())
    }
}

/// Decompresses every bzip2 stream of `data`, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    let mut decoder = Decoder::new(data);
    let mut out = Vec::new();
    decoder.run(&mut out, limit, &mut |_| Ok(()))?;
    Ok(out)
}

/// Decompresses the streams read from `reader`, handing the output to `sink` a block at a time.
pub fn decompress_stream<R: Read>(
    reader: R,
    limit: u64,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut decoder = Decoder::new(reader);
    let mut buffer = Vec::new();
    let result = decoder.run(&mut buffer, limit, &mut |buffer| {
        sink(buffer)?;
        buffer.clear();
        Ok(())
    });
    let io_error = decoder.bits.io_error.take();
    let result = match (result, &io_error) {
        (Err(_), Some(error)) => Err(failure(
            "E_COMPRESS_IO",
            format!("the bzip2 data could not be read: {error}"),
        )),
        (result, _) => result,
    };
    (result, io_error)
}
