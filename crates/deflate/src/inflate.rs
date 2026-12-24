//! The deflate decoder (RFC 1951): stored, fixed-Huffman and dynamic-Huffman blocks over a
//! 32 KiB window. It reads from a byte slice with a 64-bit bit buffer and two-level lookup
//! tables, and writes into a buffer that keeps the window in front of the next byte.
//!
//! A call to [`Inflater::decode`] stops at a symbol boundary when the input or the output room
//! runs out, so the caller can supply more of either and call again. Whole bytes the bit buffer
//! holds are always given back, so what is consumed is exact.

use super::tables::{BL_ORDER, MAX_BITS};

const LITLEN_ROOT: u32 = 10;
const DIST_ROOT: u32 = 10;
const CODELEN_ROOT: u32 = 7;

const F_LITERAL: u32 = 1 << 4;
const F_EOB: u32 = 1 << 5;
const F_SUBTABLE: u32 = 1 << 6;
const F_INVALID: u32 = 1 << 7;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Room the output buffer must have past the write position before a symbol is decoded: the
/// longest match plus slack for the eight-byte copies.
pub const OUT_SLACK: usize = 3 + 258 + 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InflateError {
    /// The input ended before the stream did.
    Truncated,
    /// The stream is not valid deflate data; the text says how.
    Corrupt(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NeedInput,
    OutputFull,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Header,
    Stored,
    Block,
    Done,
}

pub struct Inflater {
    state: State,
    last_block: bool,
    bitbuf: u64,
    bitcnt: u32,
    stored_left: usize,
    litlen: Vec<u32>,
    dist: Vec<u32>,
    codelen: Vec<u32>,
    scratch: Vec<(u16, u16, u8)>,
    /// The decoded bytes: `out[..op]` is produced, the rest is room.
    pub out: Vec<u8>,
    pub op: usize,
    /// Where the current stream began in `out`; a reference may not reach before it.
    base: usize,
}

impl Default for Inflater {
    fn default() -> Self {
        Self::new()
    }
}

struct Bits {
    buf: u64,
    cnt: u32,
    pos: usize,
}

impl Bits {
    fn refill_slow(&mut self, input: &[u8]) {
        while self.cnt <= 56 && self.pos < input.len() {
            self.buf |= u64::from(input[self.pos]) << self.cnt;
            self.pos += 1;
            self.cnt += 8;
        }
    }

    /// Makes at least `n` bits (up to 32) available if the input holds them.
    #[inline]
    fn need(&mut self, n: u32, input: &[u8]) -> bool {
        if self.cnt < n {
            self.refill_slow(input);
        }
        self.cnt >= n
    }

    #[inline(always)]
    fn take(&mut self, n: u32) -> u32 {
        let value = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.cnt -= n;
        value
    }

    #[inline(always)]
    fn drop_bits(&mut self, n: u32) {
        self.buf >>= n;
        self.cnt -= n;
    }
}

enum Step {
    Done,
    Input,
    Room,
}

impl Inflater {
    pub fn new() -> Inflater {
        Inflater {
            state: State::Header,
            last_block: false,
            bitbuf: 0,
            bitcnt: 0,
            stored_left: 0,
            litlen: Vec::new(),
            dist: Vec::new(),
            codelen: Vec::new(),
            scratch: Vec::new(),
            out: Vec::new(),
            op: 0,
            base: 0,
        }
    }

    /// Starts a new stream after the previous one ended, keeping the output so far.
    pub fn restart(&mut self) {
        self.state = State::Header;
        self.last_block = false;
        self.bitbuf = 0;
        self.bitcnt = 0;
        self.base = self.op;
    }

    /// Forgets the output so far, after the caller has taken it.
    pub fn clear_output(&mut self) {
        self.op = 0;
        self.base = 0;
    }

    /// Slides the window: the bytes before the last 32 KiB are dropped from the buffer and
    /// the write position moves down with the rest. Returns how many bytes were dropped.
    pub fn slide(&mut self) -> usize {
        if self.op <= 32768 {
            return 0;
        }
        let drop = self.op - 32768;
        self.out.copy_within(drop..self.op, 0);
        self.op = 32768;
        self.base = self.base.saturating_sub(drop);
        drop
    }

    /// Makes sure the output buffer is at least `size` bytes long.
    pub fn reserve_to(&mut self, size: usize) {
        if self.out.is_empty() {
            self.out = vec![0u8; size];
        } else if self.out.len() < size {
            self.out.resize(size, 0);
        }
    }

    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// Decodes from `input` into `self.out`. Returns the bytes of `input` consumed and why it
    /// stopped. With `eof` set, `input` is all there will be, and running out is `Truncated`.
    pub fn decode(&mut self, input: &[u8], eof: bool) -> Result<(usize, Status), InflateError> {
        let mut bits = Bits {
            buf: self.bitbuf,
            cnt: self.bitcnt,
            pos: 0,
        };
        let result = self.run(&mut bits, input, eof);
        // Give back whole bytes the buffer holds, so the caller's count is exact.
        let whole = (bits.cnt / 8) as usize;
        bits.pos -= whole;
        bits.cnt -= whole as u32 * 8;
        bits.buf &= (1u64 << bits.cnt) - 1;
        self.bitbuf = bits.buf;
        self.bitcnt = bits.cnt;
        match result {
            Ok(Step::Done) => {
                // The stream ends on a byte boundary for whatever follows it.
                self.bitbuf = 0;
                self.bitcnt = 0;
                Ok((bits.pos, Status::End))
            }
            Ok(Step::Input) => Ok((bits.pos, Status::NeedInput)),
            Ok(Step::Room) => Ok((bits.pos, Status::OutputFull)),
            Err(error) => Err(error),
        }
    }

    fn run(&mut self, bits: &mut Bits, input: &[u8], eof: bool) -> Result<Step, InflateError> {
        loop {
            match self.state {
                State::Done => return Ok(Step::Done),
                State::Header => {
                    if self.last_block {
                        // The final block's bits end the stream; skip to the byte boundary.
                        let partial = bits.cnt % 8;
                        bits.drop_bits(partial);
                        self.state = State::Done;
                        continue;
                    }
                    let (pos, buf, cnt) = (bits.pos, bits.buf, bits.cnt);
                    match self.read_block_header(bits, input) {
                        Ok(true) => {}
                        Ok(false) => {
                            if eof {
                                return Err(InflateError::Truncated);
                            }
                            bits.pos = pos;
                            bits.buf = buf;
                            bits.cnt = cnt;
                            return Ok(Step::Input);
                        }
                        Err(error) => return Err(error),
                    }
                }
                State::Stored => {
                    while self.stored_left > 0 {
                        if self.op + 1 > self.out.len() {
                            return Ok(Step::Room);
                        }
                        // The bit buffer is empty here: stored data is whole bytes.
                        let available = input.len() - bits.pos;
                        if available == 0 {
                            if eof {
                                return Err(InflateError::Truncated);
                            }
                            return Ok(Step::Input);
                        }
                        let room = self.out.len() - self.op;
                        let n = self.stored_left.min(available).min(room);
                        self.out[self.op..self.op + n]
                            .copy_from_slice(&input[bits.pos..bits.pos + n]);
                        self.op += n;
                        bits.pos += n;
                        self.stored_left -= n;
                    }
                    self.state = State::Header;
                }
                State::Block => match self.decode_block(bits, input, eof)? {
                    Step::Done => self.state = State::Header,
                    other => return Ok(other),
                },
            }
        }
    }

    /// Reads a block header and sets up its tables. `Ok(false)` means the input ran out.
    fn read_block_header(&mut self, bits: &mut Bits, input: &[u8]) -> Result<bool, InflateError> {
        if !bits.need(3, input) {
            return Ok(false);
        }
        let header = bits.take(3);
        self.last_block = header & 1 != 0;
        match header >> 1 {
            0 => {
                // Stored: skip to the byte boundary, then LEN and NLEN.
                let partial = bits.cnt % 8;
                bits.drop_bits(partial);
                if !bits.need(32, input) {
                    return Ok(false);
                }
                let len = bits.take(16);
                let nlen = bits.take(16);
                if len != (!nlen & 0xffff) {
                    return Err(InflateError::Corrupt("invalid stored block lengths"));
                }
                // Hand the buffered whole bytes back so the copy reads the input directly.
                let whole = (bits.cnt / 8) as usize;
                bits.pos -= whole;
                bits.cnt = 0;
                bits.buf = 0;
                self.stored_left = len as usize;
                self.state = State::Stored;
                Ok(true)
            }
            1 => {
                self.load_fixed();
                self.state = State::Block;
                Ok(true)
            }
            2 => {
                let done = self.read_dynamic(bits, input)?;
                if done {
                    self.state = State::Block;
                }
                Ok(done)
            }
            _ => Err(InflateError::Corrupt("invalid block type")),
        }
    }

    fn load_fixed(&mut self) {
        let mut lens = [0u8; 288];
        for (n, len) in lens.iter_mut().enumerate() {
            *len = if n < 144 {
                8
            } else if n < 256 {
                9
            } else if n < 280 {
                7
            } else {
                8
            };
        }
        build_table(
            &lens,
            LITLEN_ROOT,
            litlen_entry,
            &mut self.litlen,
            &mut self.scratch,
        )
        .expect("the fixed literal/length code is complete");
        build_table(
            &[5u8; 32],
            DIST_ROOT,
            dist_entry,
            &mut self.dist,
            &mut self.scratch,
        )
        .expect("the fixed distance code is complete");
    }

    fn read_dynamic(&mut self, bits: &mut Bits, input: &[u8]) -> Result<bool, InflateError> {
        if !bits.need(14, input) {
            return Ok(false);
        }
        let hlit = bits.take(5) as usize + 257;
        let hdist = bits.take(5) as usize + 1;
        let hclen = bits.take(4) as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(InflateError::Corrupt("too many length or distance symbols"));
        }
        let mut clens = [0u8; 19];
        for rank in 0..hclen {
            if !bits.need(3, input) {
                return Ok(false);
            }
            clens[usize::from(BL_ORDER[rank])] = bits.take(3) as u8;
        }
        if build_table(
            &clens,
            CODELEN_ROOT,
            codelen_entry,
            &mut self.codelen,
            &mut self.scratch,
        )
        .is_err()
        {
            return Err(InflateError::Corrupt("invalid code lengths set"));
        }
        let total = hlit + hdist;
        let mut lens = [0u8; 286 + 30];
        let mut i = 0;
        while i < total {
            if !bits.need(7, input) && bits.cnt == 0 {
                return Ok(false);
            }
            let entry = self.codelen[(bits.buf & ((1 << CODELEN_ROOT) - 1)) as usize];
            let used = entry & 15;
            if used == 0 || used > bits.cnt {
                // Either an unused code, or the bits for it are not all here.
                if used == 0 {
                    return Err(InflateError::Corrupt("invalid code lengths set"));
                }
                return Ok(false);
            }
            let symbol = (entry >> 16) as usize;
            if symbol < 16 {
                bits.drop_bits(used);
                lens[i] = symbol as u8;
                i += 1;
                continue;
            }
            let (extra, base) = match symbol {
                16 => (2, 3),
                17 => (3, 3),
                _ => (7, 11),
            };
            if bits.cnt < used + extra && !bits.need(used + extra, input) {
                return Ok(false);
            }
            bits.drop_bits(used);
            let repeat = base + bits.take(extra) as usize;
            let value = if symbol == 16 {
                if i == 0 {
                    return Err(InflateError::Corrupt("invalid bit length repeat"));
                }
                lens[i - 1]
            } else {
                0
            };
            if i + repeat > total {
                return Err(InflateError::Corrupt("invalid bit length repeat"));
            }
            for slot in &mut lens[i..i + repeat] {
                *slot = value;
            }
            i += repeat;
        }
        if lens[256] == 0 {
            return Err(InflateError::Corrupt(
                "invalid code -- missing end-of-block",
            ));
        }
        if build_table(
            &lens[..hlit],
            LITLEN_ROOT,
            litlen_entry,
            &mut self.litlen,
            &mut self.scratch,
        )
        .is_err()
        {
            return Err(InflateError::Corrupt("invalid literal/lengths set"));
        }
        if build_table(
            &lens[hlit..total],
            DIST_ROOT,
            dist_entry,
            &mut self.dist,
            &mut self.scratch,
        )
        .is_err()
        {
            return Err(InflateError::Corrupt("invalid distances set"));
        }
        Ok(true)
    }

    fn decode_block(
        &mut self,
        bits: &mut Bits,
        input: &[u8],
        eof: bool,
    ) -> Result<Step, InflateError> {
        let litlen = &self.litlen[..];
        let dist_table = &self.dist[..];
        let Ok(litlen_root) = <&[u32; 1 << LITLEN_ROOT]>::try_from(&litlen[..1 << LITLEN_ROOT])
        else {
            return Err(InflateError::Corrupt("invalid literal/lengths set"));
        };
        let Ok(dist_root) = <&[u32; 1 << DIST_ROOT]>::try_from(&dist_table[..1 << DIST_ROOT])
        else {
            return Err(InflateError::Corrupt("invalid distances set"));
        };
        let out = &mut self.out[..];
        let mut op = self.op;
        let base = self.base;
        let mut buf = bits.buf;
        let mut cnt = bits.cnt;
        let mut pos = bits.pos;
        let result = loop {
            if op + OUT_SLACK > out.len() {
                break Ok(Step::Room);
            }
            if pos + 8 > input.len() {
                // The last few bytes: take it one symbol at a time with every read checked.
                bits.buf = buf;
                bits.cnt = cnt;
                bits.pos = pos;
                let (spos, sbuf, scnt) = (pos, buf, cnt);
                bits.refill_slow(input);
                let step = slow_symbol(bits, litlen, dist_table, out, &mut op, base);
                match step {
                    Ok(SlowResult::Symbol) => {
                        buf = bits.buf;
                        cnt = bits.cnt;
                        pos = bits.pos;
                        continue;
                    }
                    Ok(SlowResult::End) => {
                        buf = bits.buf;
                        cnt = bits.cnt;
                        pos = bits.pos;
                        break Ok(Step::Done);
                    }
                    Ok(SlowResult::Short) => {
                        pos = spos;
                        buf = sbuf;
                        cnt = scnt;
                        if eof {
                            break Err(InflateError::Truncated);
                        }
                        break Ok(Step::Input);
                    }
                    Err(error) => break Err(error),
                }
            }
            // Refill: at least 56 bits are held afterwards.
            let word = u64::from_le_bytes(input[pos..pos + 8].try_into().unwrap());
            buf |= word << cnt;
            pos += ((63 - cnt) >> 3) as usize;
            cnt |= 56;

            let mut entry = litlen_root[(buf & ((1 << LITLEN_ROOT) - 1)) as usize];
            if entry & F_LITERAL != 0 {
                // A run of literals: up to three from one refill (each takes at most ten bits).
                buf >>= entry & 15;
                cnt -= entry & 15;
                out[op] = (entry >> 16) as u8;
                op += 1;
                entry = litlen_root[(buf & ((1 << LITLEN_ROOT) - 1)) as usize];
                if entry & F_LITERAL != 0 {
                    buf >>= entry & 15;
                    cnt -= entry & 15;
                    out[op] = (entry >> 16) as u8;
                    op += 1;
                    entry = litlen_root[(buf & ((1 << LITLEN_ROOT) - 1)) as usize];
                    if entry & F_LITERAL != 0 {
                        buf >>= entry & 15;
                        cnt -= entry & 15;
                        out[op] = (entry >> 16) as u8;
                        op += 1;
                    }
                }
                continue;
            }
            if entry & F_SUBTABLE != 0 {
                buf >>= entry & 15;
                cnt -= entry & 15;
                let sub_bits = (entry >> 8) & 31;
                entry = litlen[(entry >> 16) as usize + (buf & ((1 << sub_bits) - 1)) as usize];
                if entry & F_LITERAL != 0 {
                    buf >>= entry & 15;
                    cnt -= entry & 15;
                    out[op] = (entry >> 16) as u8;
                    op += 1;
                    continue;
                }
            }
            buf >>= entry & 15;
            cnt -= entry & 15;
            if entry & (F_EOB | F_INVALID) != 0 {
                if entry & F_EOB != 0 {
                    break Ok(Step::Done);
                }
                break Err(InflateError::Corrupt("invalid literal/length code"));
            }
            let extra = (entry >> 8) & 31;
            let length = (entry >> 16) as usize + (buf & ((1u64 << extra) - 1)) as usize;
            buf >>= extra;
            cnt -= extra;
            let mut entry = dist_root[(buf & ((1 << DIST_ROOT) - 1)) as usize];
            if entry & F_SUBTABLE != 0 {
                buf >>= entry & 15;
                cnt -= entry & 15;
                let sub_bits = (entry >> 8) & 31;
                entry = dist_table[(entry >> 16) as usize + (buf & ((1 << sub_bits) - 1)) as usize];
            }
            if entry & F_INVALID != 0 {
                break Err(InflateError::Corrupt("invalid distance code"));
            }
            buf >>= entry & 15;
            cnt -= entry & 15;
            let extra = (entry >> 8) & 31;
            let distance = (entry >> 16) as usize + (buf & ((1u64 << extra) - 1)) as usize;
            buf >>= extra;
            cnt -= extra;
            if distance > op - base {
                break Err(InflateError::Corrupt("invalid distance too far back"));
            }
            copy_match(out, op, distance, length);
            op += length;
        };
        bits.buf = buf;
        bits.cnt = cnt;
        bits.pos = pos;
        self.op = op;
        result
    }
}

enum SlowResult {
    Symbol,
    End,
    Short,
}

/// Decodes one symbol with the bits left at the end of the input, checking every read.
fn slow_symbol(
    bits: &mut Bits,
    litlen: &[u32],
    dist_table: &[u32],
    out: &mut [u8],
    op: &mut usize,
    base: usize,
) -> Result<SlowResult, InflateError> {
    let mut entry = litlen[(bits.buf & ((1 << LITLEN_ROOT) - 1)) as usize];
    let mut taken = 0u32;
    if entry & F_SUBTABLE != 0 {
        taken += entry & 15;
        let sub_bits = (entry >> 8) & 31;
        entry =
            litlen[(entry >> 16) as usize + ((bits.buf >> taken) & ((1 << sub_bits) - 1)) as usize];
    }
    taken += entry & 15;
    if taken > bits.cnt {
        return Ok(SlowResult::Short);
    }
    if entry & F_INVALID != 0 {
        return Err(InflateError::Corrupt("invalid literal/length code"));
    }
    if entry & F_LITERAL != 0 {
        bits.drop_bits(taken);
        out[*op] = (entry >> 16) as u8;
        *op += 1;
        return Ok(SlowResult::Symbol);
    }
    if entry & F_EOB != 0 {
        bits.drop_bits(taken);
        return Ok(SlowResult::End);
    }
    let extra = (entry >> 8) & 31;
    let mut buf = bits.buf >> taken;
    let mut have = bits.cnt - taken;
    if extra > have {
        return Ok(SlowResult::Short);
    }
    let length = (entry >> 16) as usize + (buf & ((1u64 << extra) - 1)) as usize;
    buf >>= extra;
    have -= extra;
    let mut entry = dist_table[(buf & ((1 << DIST_ROOT) - 1)) as usize];
    let mut used = 0u32;
    if entry & F_SUBTABLE != 0 {
        used += entry & 15;
        let sub_bits = (entry >> 8) & 31;
        entry =
            dist_table[(entry >> 16) as usize + ((buf >> used) & ((1 << sub_bits) - 1)) as usize];
    }
    used += entry & 15;
    if used > have {
        return Ok(SlowResult::Short);
    }
    if entry & F_INVALID != 0 {
        return Err(InflateError::Corrupt("invalid distance code"));
    }
    buf >>= used;
    have -= used;
    let extra = (entry >> 8) & 31;
    if extra > have {
        return Ok(SlowResult::Short);
    }
    let distance = (entry >> 16) as usize + (buf & ((1u64 << extra) - 1)) as usize;
    buf >>= extra;
    have -= extra;
    if distance > *op - base {
        return Err(InflateError::Corrupt("invalid distance too far back"));
    }
    copy_match(out, *op, distance, length);
    *op += length;
    bits.buf = buf;
    bits.cnt = have;
    Ok(SlowResult::Symbol)
}

/// Copies sixteen bytes within `out`; the sixteen are read before any is written.
#[inline(always)]
fn copy16(out: &mut [u8], src: usize, dst: usize) {
    let chunk: [u8; 16] = out[src..src + 16].try_into().unwrap();
    out[dst..dst + 16].copy_from_slice(&chunk);
}

#[inline(always)]
fn copy8(out: &mut [u8], src: usize, dst: usize) {
    let chunk: [u8; 8] = out[src..src + 8].try_into().unwrap();
    out[dst..dst + 8].copy_from_slice(&chunk);
}

/// Copies `length` bytes from `distance` back, reading bytes this copy has just written when
/// the two overlap. The buffer has `OUT_SLACK` bytes of room past `op`; the sixteen-byte
/// copies may write up to fifteen bytes beyond the match, which later output overwrites.
#[inline(always)]
fn copy_match(out: &mut [u8], op: usize, distance: usize, length: usize) {
    let src = op - distance;
    if distance >= 16 {
        copy16(out, src, op);
        if length > 16 {
            let mut i = 16;
            while i < length {
                copy16(out, src + i, op + i);
                i += 16;
            }
        }
    } else if distance >= 8 {
        copy8(out, src, op);
        let mut i = 8;
        while i < length {
            copy8(out, src + i, op + i);
            i += 8;
        }
    } else {
        // A short period: build sixteen bytes of the pattern by doubling, and lay it down in
        // steps that keep its phase.
        let word: [u8; 16] = out[src..src + 16].try_into().unwrap();
        let mut pattern = u128::from_le_bytes(word) & ((1u128 << (8 * distance)) - 1);
        let mut filled = distance;
        while filled < 16 {
            pattern |= pattern << (8 * filled);
            filled *= 2;
        }
        let bytes = pattern.to_le_bytes();
        let step = (16 / distance) * distance;
        let mut i = 0;
        while i < length {
            out[op + i..op + i + 16].copy_from_slice(&bytes);
            i += step;
        }
    }
}

fn litlen_entry(symbol: usize) -> u32 {
    match symbol {
        0..=255 => F_LITERAL | ((symbol as u32) << 16),
        256 => F_EOB,
        257..=285 => {
            let index = symbol - 257;
            (u32::from(LEN_BASE[index]) << 16) | (u32::from(LEN_EXTRA[index]) << 8)
        }
        _ => F_INVALID,
    }
}

fn dist_entry(symbol: usize) -> u32 {
    if symbol < 30 {
        (u32::from(DIST_BASE[symbol]) << 16) | (u32::from(DIST_EXTRA[symbol]) << 8)
    } else {
        F_INVALID
    }
}

fn codelen_entry(symbol: usize) -> u32 {
    (symbol as u32) << 16
}

/// Builds a two-level decoding table for the canonical code of `lens`. Each entry holds the
/// bits to consume, flags and a value; `make` gives an entry for a symbol without its length.
/// Fails for an over-subscribed code, and for an incomplete one unless it is a single code of
/// one bit (or none at all), as zlib does.
fn build_table(
    lens: &[u8],
    root: u32,
    make: fn(usize) -> u32,
    table: &mut Vec<u32>,
    scratch: &mut Vec<(u16, u16, u8)>,
) -> Result<(), ()> {
    let mut count = [0u32; MAX_BITS + 1];
    for &len in lens {
        count[usize::from(len)] += 1;
    }
    count[0] = 0;
    let max_len = (1..=MAX_BITS).rev().find(|&l| count[l] != 0).unwrap_or(0);
    let mut left: i32 = 1;
    for len in 1..=MAX_BITS {
        left <<= 1;
        left -= count[len] as i32;
        if left < 0 {
            return Err(());
        }
    }
    if left > 0 && max_len != 0 && (root == CODELEN_ROOT || max_len != 1) {
        return Err(());
    }
    table.clear();
    table.resize(1 << root, F_INVALID);
    if max_len == 0 {
        return Ok(());
    }
    let mut next_code = [0u32; MAX_BITS + 2];
    let mut code = 0u32;
    for len in 1..=MAX_BITS {
        code = (code + count[len - 1]) << 1;
        next_code[len] = code;
    }
    scratch.clear();
    let root_mask = (1usize << root) - 1;
    for (symbol, &len) in lens.iter().enumerate() {
        if len == 0 {
            continue;
        }
        let len = u32::from(len);
        let code = next_code[len as usize];
        next_code[len as usize] += 1;
        let reversed = (code.reverse_bits() >> (32 - len)) as usize;
        if len <= root {
            let entry = make(symbol) | len;
            let mut index = reversed;
            while index <= root_mask {
                table[index] = entry;
                index += 1 << len;
            }
        } else {
            scratch.push((symbol as u16, reversed as u16, len as u8));
        }
    }
    if scratch.is_empty() {
        return Ok(());
    }
    // Long codes: one subtable per root prefix, as wide as its longest code needs.
    let mut sub_bits = [0u8; 1 << LITLEN_ROOT];
    for &(_, reversed, len) in scratch.iter() {
        let prefix = usize::from(reversed) & root_mask;
        sub_bits[prefix] = sub_bits[prefix].max(len - root as u8);
    }
    let mut offsets = [0u32; 1 << LITLEN_ROOT];
    for prefix in 0..=root_mask {
        if sub_bits[prefix] != 0 {
            let offset = table.len();
            offsets[prefix] = offset as u32;
            table.resize(offset + (1usize << sub_bits[prefix]), F_INVALID);
            table[prefix] =
                F_SUBTABLE | ((offset as u32) << 16) | (u32::from(sub_bits[prefix]) << 8) | root;
        }
    }
    for &(symbol, reversed, len) in scratch.iter() {
        let reversed = usize::from(reversed);
        let prefix = reversed & root_mask;
        let width = u32::from(len) - root;
        let entry = make(usize::from(symbol)) | width;
        let offset = offsets[prefix] as usize;
        let size = 1usize << sub_bits[prefix];
        let mut index = reversed >> root;
        while index < size {
            table[offset + index] = entry;
            index += 1 << width;
        }
    }
    Ok(())
}
