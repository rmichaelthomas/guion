//! The zstd decoder (RFC 8878): frames, skippable frames, blocks, literals and sequences.
//!
//! Output goes straight into one `Vec<u8>`, which also serves as the window: a match copies from
//! earlier in that vector. A caller that wants the whole output keeps the vector; a streaming
//! caller flushes everything but the last window's worth after each block.

use super::bits::RevReader;
use super::fse::{
    build_table, predefined_table, read_norm_count, rle_table, SeqCell, SeqKind, SeqTable,
    LL_DEFAULT_LOG, LL_DEFAULT_NORM, LL_MAX_LOG, LL_MAX_SYMBOL, ML_DEFAULT_LOG, ML_DEFAULT_NORM,
    ML_MAX_LOG, ML_MAX_SYMBOL, OF_DEFAULT_LOG, OF_DEFAULT_NORM, OF_MAX_LOG, OF_MAX_SYMBOL,
    SEQ_CELLS,
};
use super::huffman::HufTable;
use super::xxhash::{xxh64, Xxh64};
use crate::compress::{failure, limit_failure, CompressFailure};
use std::io::Read;

pub const MAGIC: u32 = 0xFD2F_B528;
pub const DICT_MAGIC: u32 = 0xEC30_A437;
pub const BLOCK_MAX: usize = 1 << 17;
/// The default decoder window limit, as libzstd's: a window log of 27 is 128 MiB.
pub const DEFAULT_MAX_WINDOW_LOG: u32 = 27;

pub fn corrupt(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_CORRUPT", message)
}

pub fn truncated(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_TRUNCATED", message)
}

fn bad(message: &'static str) -> CompressFailure {
    corrupt(format!("the zstd data is not valid: {message}"))
}

// ---------------------------------------------------------------------------------------------
// Dictionaries

/// A parsed dictionary: raw content, or the formatted kind with entropy tables and repeat
/// offsets (magic `0xEC30A437`).
pub struct Dictionary {
    pub id: u32,
    pub content: Vec<u8>,
    pub entropy: Option<DictEntropy>,
    pub reps: [u32; 3],
}

#[allow(dead_code)]
pub struct DictEntropy {
    pub huf: HufTable,
    pub ll: SeqTable,
    pub of: SeqTable,
    pub ml: SeqTable,
    /// The normalized counts the tables came from, so the encoder can reuse them.
    pub ll_norm: Vec<i16>,
    pub of_norm: Vec<i16>,
    pub ml_norm: Vec<i16>,
    pub ll_log: u32,
    pub of_log: u32,
    pub ml_log: u32,
}

impl Dictionary {
    /// Reads a dictionary. Bytes that do not begin with the dictionary magic are raw content.
    pub fn parse(bytes: &[u8]) -> Result<Dictionary, CompressFailure> {
        let invalid = |message: &str| {
            failure(
                "E_COMPRESS_ARGUMENT",
                format!("the zstd dictionary is not valid: {message}"),
            )
        };
        if bytes.len() < 4
            || u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) != DICT_MAGIC
        {
            return Ok(Dictionary {
                id: 0,
                content: bytes.to_vec(),
                entropy: None,
                reps: [1, 4, 8],
            });
        }
        if bytes.len() < 8 {
            return Err(invalid("it ends inside its header"));
        }
        let id = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let mut at = 8usize;
        let (huf, used) = HufTable::read(&bytes[at..]).map_err(invalid)?;
        at += used;
        let mut read_table = |max_symbol: usize,
                              max_log: u32,
                              kind: SeqKind|
         -> Result<(SeqTable, Vec<i16>, u32), CompressFailure> {
            let (norm, used) = read_norm_count(&bytes[at.min(bytes.len())..], max_symbol, max_log)
                .map_err(invalid)?;
            at += used;
            let table = build_table(&norm).map_err(invalid)?;
            let table = SeqTable::from_fse(&table, kind).map_err(invalid)?;
            Ok((table, norm.counts, norm.log))
        };
        let (of, of_norm, of_log) = read_table(OF_MAX_SYMBOL, OF_MAX_LOG, SeqKind::Offsets)?;
        let (ml, ml_norm, ml_log) = read_table(ML_MAX_SYMBOL, ML_MAX_LOG, SeqKind::Matches)?;
        let (ll, ll_norm, ll_log) = read_table(LL_MAX_SYMBOL, LL_MAX_LOG, SeqKind::Literals)?;
        let reps_bytes = bytes
            .get(at..at + 12)
            .ok_or_else(|| invalid("it ends inside its repeat offsets"))?;
        at += 12;
        let content = bytes[at..].to_vec();
        let mut reps = [0u32; 3];
        for (index, slot) in reps.iter_mut().enumerate() {
            let value = u32::from_le_bytes([
                reps_bytes[index * 4],
                reps_bytes[index * 4 + 1],
                reps_bytes[index * 4 + 2],
                reps_bytes[index * 4 + 3],
            ]);
            if value == 0 || value as usize > content.len() {
                return Err(invalid("a repeat offset is zero or past its content"));
            }
            *slot = value;
        }
        Ok(Dictionary {
            id,
            content,
            entropy: Some(DictEntropy {
                huf,
                ll,
                of,
                ml,
                ll_norm,
                of_norm,
                ml_norm,
                ll_log,
                of_log,
                ml_log,
            }),
            reps,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Input

/// Where frames are read from: a slice, or a reader through a bounded buffer.
pub trait Input {
    /// Up to `count` upcoming bytes without consuming them; fewer only at the end of input.
    fn peek(&mut self, count: usize) -> Result<&[u8], CompressFailure>;
    fn consume(&mut self, count: usize);
    /// Consumes exactly `count` bytes, or reports truncation.
    fn take(&mut self, count: usize, what: &'static str) -> Result<&[u8], CompressFailure>;
    /// Consumes and discards `count` bytes, or reports truncation.
    fn skip(&mut self, count: u64, what: &'static str) -> Result<(), CompressFailure>;
}

pub struct SliceInput<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> SliceInput<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        SliceInput { data, pos: 0 }
    }
}

impl Input for SliceInput<'_> {
    fn peek(&mut self, count: usize) -> Result<&[u8], CompressFailure> {
        let end = self.pos.saturating_add(count).min(self.data.len());
        Ok(&self.data[self.pos..end])
    }

    fn consume(&mut self, count: usize) {
        self.pos = (self.pos + count).min(self.data.len());
    }

    fn take(&mut self, count: usize, what: &'static str) -> Result<&[u8], CompressFailure> {
        match self.pos.checked_add(count) {
            Some(end) if end <= self.data.len() => {
                let slice = &self.data[self.pos..end];
                self.pos = end;
                Ok(slice)
            }
            _ => Err(truncated(format!("the zstd data ends inside {what}"))),
        }
    }

    fn skip(&mut self, count: u64, what: &'static str) -> Result<(), CompressFailure> {
        let left = (self.data.len() - self.pos) as u64;
        if count > left {
            return Err(truncated(format!("the zstd data ends inside {what}")));
        }
        self.pos += count as usize;
        Ok(())
    }
}

/// Reads from an `io::Read` through a buffer that never holds more than one block and a chunk.
pub struct ReadInput<R: Read> {
    reader: R,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    eof: bool,
    /// Set when the underlying reader failed; the error is returned by the next fill.
    pub io_error: Option<std::io::Error>,
}

const READ_CHUNK: usize = 64 * 1024;

impl<R: Read> ReadInput<R> {
    pub fn new(reader: R) -> Self {
        ReadInput {
            reader,
            buffer: vec![0; READ_CHUNK],
            start: 0,
            end: 0,
            eof: false,
            io_error: None,
        }
    }

    fn fill(&mut self, wanted: usize) -> Result<(), CompressFailure> {
        if self.end - self.start >= wanted || self.eof {
            return Ok(());
        }
        if self.start > 0 {
            self.buffer.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
        if self.buffer.len() < wanted.max(READ_CHUNK) {
            self.buffer.resize(wanted.max(READ_CHUNK), 0);
        }
        while self.end < wanted {
            match self.reader.read(&mut self.buffer[self.end..]) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(count) => self.end += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let message = format!("the zstd data could not be read: {error}");
                    self.io_error = Some(error);
                    return Err(failure("E_COMPRESS_IO", message));
                }
            }
        }
        Ok(())
    }
}

impl<R: Read> Input for ReadInput<R> {
    fn peek(&mut self, count: usize) -> Result<&[u8], CompressFailure> {
        self.fill(count)?;
        let end = (self.start + count).min(self.end);
        Ok(&self.buffer[self.start..end])
    }

    fn consume(&mut self, count: usize) {
        self.start = (self.start + count).min(self.end);
    }

    fn take(&mut self, count: usize, what: &'static str) -> Result<&[u8], CompressFailure> {
        self.fill(count)?;
        if self.end - self.start < count {
            return Err(truncated(format!("the zstd data ends inside {what}")));
        }
        let slice = &self.buffer[self.start..self.start + count];
        self.start += count;
        Ok(slice)
    }

    fn skip(&mut self, mut count: u64, what: &'static str) -> Result<(), CompressFailure> {
        while count > 0 {
            let step = count.min(READ_CHUNK as u64) as usize;
            self.fill(step)?;
            let available = self.end - self.start;
            if available == 0 {
                return Err(truncated(format!("the zstd data ends inside {what}")));
            }
            let used = available.min(step);
            self.start += used;
            count -= used as u64;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Frame header

pub struct FrameHeader {
    pub window_size: u64,
    pub content_size: Option<u64>,
    pub dict_id: u32,
    pub checksum: bool,
    pub single_segment: bool,
    pub length: usize,
}

/// Parses a frame header from the bytes that follow the magic number's start (`data` begins
/// with the magic). `None` means more bytes are needed.
pub fn parse_frame_header(data: &[u8]) -> Result<Option<FrameHeader>, CompressFailure> {
    let Some(&descriptor) = data.get(4) else {
        return Ok(None);
    };
    if descriptor & 0x08 != 0 {
        return Err(bad("a frame header sets a reserved bit"));
    }
    let single_segment = descriptor & 0x20 != 0;
    let checksum = descriptor & 0x04 != 0;
    let dict_bytes = [0usize, 1, 2, 4][usize::from(descriptor & 3)];
    let size_field = descriptor >> 6;
    let size_bytes = match size_field {
        0 => usize::from(single_segment),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    let length = 5 + usize::from(!single_segment) + dict_bytes + size_bytes;
    if data.len() < length {
        return Ok(None);
    }
    let mut at = 5;
    let mut window_size = 0u64;
    if !single_segment {
        let byte = data[at];
        at += 1;
        let log = 10 + u32::from(byte >> 3);
        let base = 1u64 << log;
        window_size = base + (base >> 3) * u64::from(byte & 7);
    }
    let mut dict_id = 0u32;
    for index in 0..dict_bytes {
        dict_id |= u32::from(data[at + index]) << (8 * index);
    }
    at += dict_bytes;
    let mut size = 0u64;
    for index in 0..size_bytes {
        size |= u64::from(data[at + index]) << (8 * index);
    }
    let content_size = match size_field {
        0 if single_segment => Some(size),
        0 => None,
        1 => Some(size + 256),
        _ => Some(size),
    };
    if single_segment {
        window_size = content_size.unwrap_or(0);
    }
    Ok(Some(FrameHeader {
        window_size,
        content_size,
        dict_id,
        checksum,
        single_segment,
        length,
    }))
}

/// The content size a frame at the start of `data` declares, if it declares one.
pub fn content_size(data: &[u8]) -> Option<u64> {
    if data.len() < 4 || u32::from_le_bytes([data[0], data[1], data[2], data[3]]) != MAGIC {
        return None;
    }
    parse_frame_header(data).ok().flatten()?.content_size
}

// ---------------------------------------------------------------------------------------------
// Blocks

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    None,
    Predefined,
    Own,
}

struct Predefined {
    ll: SeqTable,
    of: SeqTable,
    ml: SeqTable,
}

impl Predefined {
    fn new() -> Self {
        let make = |counts: &[i16], log: u32, kind: SeqKind| {
            SeqTable::from_fse(&predefined_table(counts, log), kind)
                .expect("predefined tables are valid")
        };
        Predefined {
            ll: make(&LL_DEFAULT_NORM, LL_DEFAULT_LOG, SeqKind::Literals),
            of: make(&OF_DEFAULT_NORM, OF_DEFAULT_LOG, SeqKind::Offsets),
            ml: make(&ML_DEFAULT_NORM, ML_DEFAULT_LOG, SeqKind::Matches),
        }
    }
}

/// Bytes past the end of the data that wild copies may scribble on.
const SLACK: usize = 64;

/// The output buffer: `buf[..pos]` is data, the rest is zeroed room to write into.
pub struct Out {
    pub buf: Vec<u8>,
    pub pos: usize,
}

impl Out {
    pub fn new() -> Self {
        Out {
            buf: Vec::new(),
            pos: 0,
        }
    }

    /// Makes room for data up to index `upto` plus the slack, growing no further than `cap`
    /// plus the slack when it can help it.
    #[inline]
    fn ensure(&mut self, upto: usize, cap: usize) {
        let needed = upto.saturating_add(SLACK);
        if self.buf.len() < needed {
            self.grow(needed, cap);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, needed: usize, cap: usize) {
        let doubled = self.buf.len().saturating_mul(2).max(1 << 16);
        let target = doubled.min(cap.saturating_add(SLACK)).max(needed);
        self.buf.resize(target, 0);
    }

    fn push(&mut self, data: &[u8]) {
        self.buf[self.pos..self.pos + data.len()].copy_from_slice(data);
        self.pos += data.len();
    }
}

impl Default for Out {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(always)]
fn copy16(buf: &mut [u8], from: usize, to: usize) {
    let chunk: [u8; 16] = buf[from..from + 16].try_into().expect("16 bytes");
    buf[to..to + 16].copy_from_slice(&chunk);
}

/// Appends `length` bytes copied from `offset` bytes back, byte by byte in effect: a copy
/// whose source overlaps what it writes repeats the pattern. The caller guarantees
/// `SLACK` bytes of room past the end of the copy.
#[inline(always)]
fn copy_match(out: &mut Out, offset: usize, length: usize) {
    copy_match_at(&mut out.buf[..], out.pos, offset, length);
    out.pos += length;
}

/// Copies `length` bytes from `offset` back of `pos` to `pos` in `buf` (it may overlap).
#[inline(always)]
fn copy_match_at(buf: &mut [u8], pos: usize, offset: usize, length: usize) {
    let start = pos - offset;
    if offset >= 16 {
        if length <= 16 {
            copy16(buf, start, pos);
        } else if length <= 32 {
            copy16(buf, start, pos);
            copy16(buf, start + 16, pos + 16);
        } else if offset >= length {
            buf.copy_within(start..start + length, pos);
        } else {
            // Overlapping, but by at least a chunk: copy forward a chunk at a time.
            let rounded = (length + 15) & !15;
            let window = &mut buf[start..pos + rounded];
            let mut done = 0;
            while done < rounded {
                let chunk: [u8; 16] = window[done..done + 16].try_into().expect("16 bytes");
                window[done + offset..done + offset + 16].copy_from_slice(&chunk);
                done += 16;
            }
        }
    } else if offset == 1 {
        let value = buf[start];
        buf[pos..pos + length].fill(value);
    } else if offset >= 8 {
        // Eight bytes at a time never reads what the same step writes.
        let rounded = (length + 7) & !7;
        let window = &mut buf[start..pos + rounded];
        let mut done = 0;
        while done < rounded {
            let chunk: [u8; 8] = window[done..done + 8].try_into().expect("8 bytes");
            window[done + offset..done + offset + 8].copy_from_slice(&chunk);
            done += 8;
        }
    } else {
        // A short period: lay down the first 8 bytes of the pattern, then copy from a whole
        // number of periods back (at least 8) for the rest.
        let mut index = 0;
        for slot in 0..8 {
            buf[pos + slot] = buf[start + index];
            index += 1;
            if index == offset {
                index = 0;
            }
        }
        if length > 8 {
            let far = offset * 8usize.div_ceil(offset);
            let rounded = (length - 8 + 7) & !7;
            let window = &mut buf[pos + 8 - far..pos + 8 + rounded];
            let mut done = 0;
            while done < rounded {
                let chunk: [u8; 8] = window[done..done + 8].try_into().expect("8 bytes");
                window[done + far..done + far + 8].copy_from_slice(&chunk);
                done += 8;
            }
        }
    }
}

/// Appends literals, in 16-byte steps that may write up to 15 bytes past their end.
#[inline(always)]
fn copy_literals_at(buf: &mut [u8], pos: usize, lits: &[u8], at: usize, length: usize) {
    if length <= 16 {
        let chunk: [u8; 16] = lits[at..at + 16].try_into().expect("16 bytes");
        buf[pos..pos + 16].copy_from_slice(&chunk);
    } else {
        let rounded = (length + 15) & !15;
        let source = &lits[at..at + rounded];
        let target = &mut buf[pos..pos + rounded];
        for (to, from) in target.chunks_exact_mut(16).zip(source.chunks_exact(16)) {
            to.copy_from_slice(from);
        }
    }
}

/// What a block needs to know about where it writes.
struct Place<'a> {
    /// Index in `out` where the current frame's data begins.
    frame_start: usize,
    /// Frame bytes already flushed from the front of `out` (history before it is gone).
    flushed: u64,
    dict: &'a [u8],
    /// The largest `out.len()` the caller's limit allows.
    cap: usize,
    block_max: usize,
    /// Offsets beyond this are refused when no dictionary is in use.
    window: u64,
    /// The caller's limit, for the error message.
    limit: u64,
}

/// Why a block's sequences could not be carried out.
#[derive(Clone, Copy)]
enum SeqError {
    RepeatZero,
    Literals,
    Exceeded(usize),
    Window,
    BeforeStart,
    StreamEnd,
}

/// What a block's sequences are executed against.
struct Sequences<'a> {
    ll_cells: &'a [SeqCell],
    of_cells: &'a [SeqCell],
    ml_cells: &'a [SeqCell],
    lits: &'a [u8],
    lit_len: usize,
    count: usize,
    cap: usize,
    frame_start: usize,
    fast_offset: usize,
}

/// A match that is not the common one: one that reaches into a dictionary, or one that is
/// refused.
#[cold]
#[inline(never)]
fn match_slow(out: &mut Out, offset: usize, ml: usize, place: &Place<'_>) -> Result<(), SeqError> {
    let in_frame = out.pos - place.frame_start;
    if offset <= in_frame {
        if place.dict.is_empty() && offset as u64 > place.window {
            return Err(SeqError::Window);
        }
        copy_match(out, offset, ml);
        return Ok(());
    }
    // The match starts in the dictionary, and may run on into the output.
    let dict = place.dict;
    let into_dict = offset - in_frame;
    if place.flushed > 0 || into_dict > dict.len() {
        return Err(SeqError::BeforeStart);
    }
    let from_dict = into_dict.min(ml);
    let begin = dict.len() - into_dict;
    out.push(&dict[begin..begin + from_dict]);
    if ml > from_dict {
        copy_match(out, offset, ml - from_dict);
    }
    Ok(())
}

/// Carries out a block's sequences: for each, its literals and then its match. Returns how many
/// literals were used. Kept apart from the block's setup so that its few live values stay in
/// registers.
#[inline(never)]
fn run_sequences(
    run: &Sequences<'_>,
    reader: RevReader<'_>,
    states: [usize; 3],
    out: &mut Out,
    reps: &mut [u32; 3],
    place: &Place<'_>,
) -> Result<usize, SeqError> {
    let [mut ll_state, mut of_state, mut ml_state] = states;
    // The reader's state lives in local variables, so that it stays in registers.
    let (data, mut pos, mut container, mut bits) = reader.into_parts();
    macro_rules! refill {
        () => {{
            if pos >= 8 {
                let word = u64::from_le_bytes(data[pos - 8..pos].try_into().expect("eight bytes"));
                let have = bits as u32;
                container |= word >> have;
                let take = (63 - have) >> 3;
                pos -= take as usize;
                bits += (take * 8) as i32;
            } else {
                while bits <= 56 && pos > 0 {
                    pos -= 1;
                    container |= u64::from(data[pos]) << (56 - bits);
                    bits += 8;
                }
            }
        }};
    }
    macro_rules! read {
        ($count:expr) => {{
            let count: u32 = $count;
            let value = (container >> 1) >> (63 - count);
            container <<= count;
            bits -= count as i32;
            value
        }};
    }
    let lits = run.lits;
    let lit_len = run.lit_len;
    let mut lit_pos = 0usize;
    let mut remaining = run.count;
    let mut recent = *reps;
    let mut out_pos = out.pos;
    loop {
        // Symbols first, then the extra bits: offset, match length, literal length.
        let ll_cell = run.ll_cells[ll_state & (SEQ_CELLS - 1)];
        let of_cell = run.of_cells[of_state & (SEQ_CELLS - 1)];
        let ml_cell = run.ml_cells[ml_state & (SEQ_CELLS - 1)];
        refill!();
        let extra_total = u32::from(of_cell.extra_bits)
            + u32::from(ml_cell.extra_bits)
            + u32::from(ll_cell.extra_bits);
        let of_value = of_cell.value_base as u64 + read!(u32::from(of_cell.extra_bits));
        if extra_total > 30 {
            refill!();
        }
        let ml = (ml_cell.value_base + read!(u32::from(ml_cell.extra_bits)) as u32) as usize;
        let ll = (ll_cell.value_base + read!(u32::from(ll_cell.extra_bits)) as u32) as usize;
        // Resolve the offset and keep the three recent ones.
        let offset: usize;
        if of_value > 3 {
            offset = (of_value - 3) as usize;
            recent[2] = recent[1];
            recent[1] = recent[0];
            recent[0] = offset as u32;
        } else {
            let index = of_value as usize - 1 + usize::from(ll == 0);
            let value = if index == 3 {
                recent[0].wrapping_sub(1)
            } else {
                recent[index]
            };
            if value == 0 {
                return Err(SeqError::RepeatZero);
            }
            if index != 1 && index != 0 {
                recent[2] = recent[1];
            }
            if index != 0 {
                recent[1] = recent[0];
                recent[0] = value;
            }
            offset = value as usize;
        }
        // Literals, then the match.
        if ll > lit_len - lit_pos {
            return Err(SeqError::Literals);
        }
        let after = out_pos + ll + ml;
        if after > run.cap {
            return Err(SeqError::Exceeded(after));
        }
        copy_literals_at(&mut out.buf[..], out_pos, lits, lit_pos, ll);
        out_pos += ll;
        lit_pos += ll;
        if offset <= out_pos - run.frame_start && offset <= run.fast_offset {
            copy_match_at(&mut out.buf[..], out_pos, offset, ml);
            out_pos += ml;
        } else {
            out.pos = out_pos;
            match_slow(out, offset, ml, place)?;
            out_pos = out.pos;
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
        if extra_total > 30 {
            refill!();
        }
        ll_state = ll_cell.base_state as usize + read!(u32::from(ll_cell.nbits)) as usize;
        ml_state = ml_cell.base_state as usize + read!(u32::from(ml_cell.nbits)) as usize;
        of_state = of_cell.base_state as usize + read!(u32::from(of_cell.nbits)) as usize;
    }
    if pos != 0 || bits != 0 {
        return Err(SeqError::StreamEnd);
    }
    out.pos = out_pos;
    *reps = recent;
    Ok(lit_pos)
}

pub struct BlockDecoder {
    huf: Option<HufTable>,
    own: [Option<SeqTable>; 3],
    slots: [Slot; 3],
    reps: [u32; 3],
    lits: Vec<u8>,
    /// Literals held in `lits`; the buffer has slack past them for wild copies.
    lit_len: usize,
    predefined: Predefined,
}

impl Default for BlockDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockDecoder {
    pub fn new() -> Self {
        BlockDecoder {
            huf: None,
            own: [None, None, None],
            slots: [Slot::None; 3],
            reps: [1, 4, 8],
            lits: Vec::new(),
            lit_len: 0,
            predefined: Predefined::new(),
        }
    }

    /// Resets the per-frame state: repeat offsets and the tables later blocks may repeat.
    pub fn start_frame(&mut self, dict: Option<&Dictionary>) {
        self.huf = None;
        self.own = [None, None, None];
        self.slots = [Slot::None; 3];
        self.reps = [1, 4, 8];
        if let Some(dict) = dict {
            self.reps = dict.reps;
            if let Some(entropy) = &dict.entropy {
                self.huf = Some(entropy.huf.clone());
                self.own = [
                    Some(entropy.ll.clone()),
                    Some(entropy.of.clone()),
                    Some(entropy.ml.clone()),
                ];
                self.slots = [Slot::Own; 3];
            }
        }
    }

    /// Decodes the literals section at the start of `input`. Returns its length in bytes.
    fn literals(&mut self, input: &[u8], block_max: usize) -> Result<usize, CompressFailure> {
        let first = *input
            .first()
            .ok_or_else(|| bad("a block has no literals section"))?;
        let kind = first & 3;
        let format = (first >> 2) & 3;
        let byte = |index: usize| -> Result<u32, CompressFailure> {
            input
                .get(index)
                .map(|&value| u32::from(value))
                .ok_or_else(|| bad("a literals section header is cut short"))
        };
        if kind < 2 {
            let (regen, header) = match format {
                0 | 2 => (u32::from(first >> 3), 1),
                1 => ((u32::from(first) >> 4) | (byte(1)? << 4), 2),
                _ => (
                    (u32::from(first) >> 4) | (byte(1)? << 4) | (byte(2)? << 12),
                    3,
                ),
            };
            let regen = regen as usize;
            if regen > block_max {
                return Err(bad("a literals section is larger than a block may be"));
            }
            self.lits.clear();
            if kind == 0 {
                let body = input
                    .get(header..header + regen)
                    .ok_or_else(|| bad("a raw literals section is cut short"))?;
                self.lits.extend_from_slice(body);
                self.lits.resize(regen + 16, 0);
                self.lit_len = regen;
                return Ok(header + regen);
            }
            let value = *input
                .get(header)
                .ok_or_else(|| bad("an RLE literals section is cut short"))?;
            self.lits.resize(regen + 16, value);
            self.lit_len = regen;
            return Ok(header + 1);
        }
        let (regen, compressed, header, streams4) = match format {
            0 | 1 => {
                let value = u32::from(first) | (byte(1)? << 8) | (byte(2)? << 16);
                (
                    ((value >> 4) & 0x3FF) as usize,
                    ((value >> 14) & 0x3FF) as usize,
                    3,
                    format == 1,
                )
            }
            2 => {
                let value =
                    u32::from(first) | (byte(1)? << 8) | (byte(2)? << 16) | (byte(3)? << 24);
                (
                    ((value >> 4) & 0x3FFF) as usize,
                    ((value >> 18) & 0x3FFF) as usize,
                    4,
                    true,
                )
            }
            _ => {
                let value = u64::from(first)
                    | (u64::from(byte(1)?) << 8)
                    | (u64::from(byte(2)?) << 16)
                    | (u64::from(byte(3)?) << 24)
                    | (u64::from(byte(4)?) << 32);
                (
                    ((value >> 4) & 0x3FFFF) as usize,
                    ((value >> 22) & 0x3FFFF) as usize,
                    5,
                    true,
                )
            }
        };
        if regen > block_max {
            return Err(bad("a literals section is larger than a block may be"));
        }
        let body = input
            .get(header..header + compressed)
            .ok_or_else(|| bad("a compressed literals section is cut short"))?;
        let mut streams = body;
        if kind == 2 {
            let (table, used) = HufTable::read(body).map_err(bad)?;
            self.huf = Some(table);
            streams = &body[used..];
        }
        let table = self
            .huf
            .as_ref()
            .ok_or_else(|| bad("a block reuses a Huffman table that no earlier block set"))?;
        self.lits.clear();
        self.lits.resize(regen + 16, 0);
        self.lit_len = regen;
        if streams4 {
            if streams.len() < 6 {
                return Err(bad("a four-stream literals section is cut short"));
            }
            let size = |index: usize| {
                usize::from(u16::from_le_bytes([
                    streams[index * 2],
                    streams[index * 2 + 1],
                ]))
            };
            let (s1, s2, s3) = (size(0), size(1), size(2));
            let rest = &streams[6..];
            if s1 + s2 + s3 >= rest.len() {
                return Err(bad("the streams of a literals section overrun it"));
            }
            let parts = [
                &rest[..s1],
                &rest[s1..s1 + s2],
                &rest[s1 + s2..s1 + s2 + s3],
                &rest[s1 + s2 + s3..],
            ];
            table
                .decode_4x(parts, &mut self.lits[..regen])
                .map_err(bad)?;
        } else {
            table
                .decode_1x(streams, &mut self.lits[..regen])
                .map_err(bad)?;
        }
        Ok(header + compressed)
    }

    /// Builds or selects the table of one sequence stream. Returns the bytes consumed.
    fn sequence_table(
        &mut self,
        which: usize,
        mode: u8,
        input: &[u8],
        kind: SeqKind,
    ) -> Result<usize, CompressFailure> {
        let (max_symbol, max_log) = match kind {
            SeqKind::Literals => (LL_MAX_SYMBOL, LL_MAX_LOG),
            SeqKind::Offsets => (OF_MAX_SYMBOL, OF_MAX_LOG),
            SeqKind::Matches => (ML_MAX_SYMBOL, ML_MAX_LOG),
        };
        match mode {
            0 => {
                self.slots[which] = Slot::Predefined;
                Ok(0)
            }
            1 => {
                let symbol = *input
                    .first()
                    .ok_or_else(|| bad("an RLE sequence table is cut short"))?;
                if usize::from(symbol) > max_symbol {
                    return Err(bad(
                        "an RLE sequence table names a symbol that does not exist",
                    ));
                }
                self.own[which] = Some(SeqTable::from_fse(&rle_table(symbol), kind).map_err(bad)?);
                self.slots[which] = Slot::Own;
                Ok(1)
            }
            2 => {
                let (norm, used) = read_norm_count(input, max_symbol, max_log).map_err(bad)?;
                let table = build_table(&norm).map_err(bad)?;
                self.own[which] = Some(SeqTable::from_fse(&table, kind).map_err(bad)?);
                self.slots[which] = Slot::Own;
                Ok(used)
            }
            _ => {
                if self.slots[which] == Slot::None {
                    return Err(bad(
                        "a block repeats a sequence table that no earlier block set",
                    ));
                }
                Ok(0)
            }
        }
    }

    /// Decodes one compressed block (`input` is exactly its content) onto the end of `out`.
    fn decode_compressed(
        &mut self,
        input: &[u8],
        out: &mut Out,
        place: &Place<'_>,
    ) -> Result<(), CompressFailure> {
        let block_start = out.pos;
        let literals = self.literals(input, place.block_max)?;
        let mut at = literals;
        let first = *input
            .get(at)
            .ok_or_else(|| bad("a block has no sequences section"))?;
        at += 1;
        let count = if first == 0 {
            0usize
        } else if first < 128 {
            usize::from(first)
        } else if first < 255 {
            let second = *input
                .get(at)
                .ok_or_else(|| bad("a sequence count is cut short"))?;
            at += 1;
            ((usize::from(first) - 128) << 8) + usize::from(second)
        } else {
            let pair = input
                .get(at..at + 2)
                .ok_or_else(|| bad("a sequence count is cut short"))?;
            at += 2;
            usize::from(pair[0]) + (usize::from(pair[1]) << 8) + 0x7F00
        };
        let cap = place.cap.min(block_start + place.block_max);
        let exceeded = |wanted: usize| {
            if wanted > place.cap {
                limit_failure(place.limit)
            } else {
                bad("a block produces more than a block may hold")
            }
        };
        if count == 0 {
            if at != input.len() {
                return Err(bad("a block has bytes after a section with no sequences"));
            }
            if block_start + self.lit_len > cap {
                return Err(exceeded(block_start + self.lit_len));
            }
            out.ensure(block_start + self.lit_len, place.cap);
            out.push(&self.lits[..self.lit_len]);
            return Ok(());
        }
        let modes = *input
            .get(at)
            .ok_or_else(|| bad("a sequences section is cut short"))?;
        at += 1;
        if modes & 3 != 0 {
            return Err(bad("a sequences section sets a reserved bit"));
        }
        at += self.sequence_table(0, modes >> 6, &input[at..], SeqKind::Literals)?;
        at += self.sequence_table(1, (modes >> 4) & 3, &input[at..], SeqKind::Offsets)?;
        at += self.sequence_table(2, (modes >> 2) & 3, &input[at..], SeqKind::Matches)?;
        let stream = &input[at..];
        let ll_table = match self.slots[0] {
            Slot::Predefined => &self.predefined.ll,
            _ => self.own[0].as_ref().expect("a table was set"),
        };
        let of_table = match self.slots[1] {
            Slot::Predefined => &self.predefined.of,
            _ => self.own[1].as_ref().expect("a table was set"),
        };
        let ml_table = match self.slots[2] {
            Slot::Predefined => &self.predefined.ml,
            _ => self.own[2].as_ref().expect("a table was set"),
        };
        let mut reader =
            RevReader::new(stream).ok_or_else(|| bad("a sequence stream has no end marker"))?;
        reader.refill();
        let states = [
            reader.read(ll_table.log) as usize,
            reader.read(of_table.log) as usize,
            reader.read(ml_table.log) as usize,
        ];
        out.ensure(cap, place.cap);
        let mut reps = self.reps;
        let run = Sequences {
            ll_cells: &ll_table.cells[..],
            of_cells: &of_table.cells[..],
            ml_cells: &ml_table.cells[..],
            lits: &self.lits[..],
            lit_len: self.lit_len,
            count,
            cap,
            frame_start: place.frame_start,
            // Offsets past this are refused, and so is anything reaching before the frame or into
            // a dictionary: those go the slow way.
            fast_offset: if place.dict.is_empty() {
                usize::try_from(place.window).unwrap_or(usize::MAX)
            } else {
                usize::MAX
            },
        };
        let lit_pos = match run_sequences(&run, reader, states, out, &mut reps, place) {
            Ok(lit_pos) => lit_pos,
            Err(SeqError::RepeatZero) => return Err(bad("a repeat offset resolves to zero")),
            Err(SeqError::Literals) => {
                return Err(bad("a sequence takes more literals than the block holds"))
            }
            Err(SeqError::Exceeded(wanted)) => return Err(exceeded(wanted)),
            Err(SeqError::Window) => return Err(bad("an offset reaches back past the window")),
            Err(SeqError::StreamEnd) => {
                return Err(bad("a sequence stream does not end where its sequences do"))
            }
            Err(SeqError::BeforeStart) => {
                return Err(bad("an offset reaches back before the start of the data"))
            }
        };
        let lits = &self.lits[..];
        let lit_len = self.lit_len;
        let rest = lit_len - lit_pos;
        if out.pos + rest > cap {
            return Err(exceeded(out.pos + rest));
        }
        out.push(&lits[lit_pos..lit_len]);
        self.reps = reps;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Frames

pub struct DecodeOptions<'a> {
    pub limit: u64,
    pub max_window_log: u32,
    pub dictionary: Option<&'a Dictionary>,
    /// With a `flush`: hand over each block as soon as it is decoded, before asking for more input,
    /// for data that arrives slowly.
    pub prompt: bool,
}

pub type Flush<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>;

/// The most one input byte can expand to: an RLE block of 128 KiB takes four bytes.
const MAX_EXPANSION: usize = BLOCK_MAX / 4;

fn describe_window(window: u64) -> String {
    if window >= 1 << 20 {
        format!("{} MiB", window >> 20)
    } else {
        format!("{window} bytes")
    }
}

/// Decodes every frame of `input`. With `flush`, output is handed over as it is produced and
/// only a window of history is kept; without it, the whole output is returned.
pub fn decode_frames<I: Input>(
    input: &mut I,
    options: &DecodeOptions<'_>,
    mut flush: Option<Flush<'_>>,
    input_hint: usize,
    out: &mut Out,
) -> Result<u64, CompressFailure> {
    let mut decoder = BlockDecoder::new();
    let mut produced_before: u64 = 0;
    let mut frames = 0u64;
    let dict_content: &[u8] = options.dictionary.map_or(&[][..], |dict| &dict.content[..]);
    loop {
        let head = input.peek(4)?;
        if head.is_empty() {
            if frames == 0 {
                return Err(truncated(
                    "the zstd data is empty: a frame has at least a header",
                ));
            }
            break;
        }
        if head.len() < 4 {
            return Err(if frames == 0 {
                truncated("the zstd data ends inside the first frame's magic number")
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "data follows the last zstd frame and is not another frame",
                )
            });
        }
        let magic = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
            input.consume(4);
            let size = input.take(4, "a skippable frame header")?;
            let size = u64::from(u32::from_le_bytes([size[0], size[1], size[2], size[3]]));
            input.skip(size, "a skippable frame")?;
            continue;
        }
        if magic != MAGIC {
            return Err(if frames == 0 {
                corrupt("the data does not begin with a zstd frame")
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "data follows the last zstd frame and is not another frame",
                )
            });
        }
        // The header is at most 18 bytes; no more of it is asked for than it has.
        let mut wanted = if options.prompt { 6 } else { 18 };
        let header = loop {
            let bytes = input.peek(wanted)?;
            match parse_frame_header(bytes)? {
                Some(header) => break header,
                None if wanted < 18 && bytes.len() >= wanted => wanted += 1,
                None => return Err(truncated("the zstd data ends inside a frame header")),
            }
        };
        input.consume(header.length);
        let max_window = 1u64 << options.max_window_log;
        if header.window_size > max_window {
            return Err(corrupt(format!(
                "the zstd frame needs a window of {}, above this decoder's limit of {} (window log {})",
                describe_window(header.window_size),
                describe_window(max_window),
                options.max_window_log
            )));
        }
        let dictionary = match (header.dict_id, options.dictionary) {
            (0, dict) => dict,
            (id, Some(dict)) if dict.id == id => Some(dict),
            (id, Some(dict)) => {
                return Err(corrupt(format!(
                    "the zstd frame names dictionary {id} but the dictionary given is {}",
                    dict.id
                )));
            }
            (id, None) => {
                return Err(corrupt(format!(
                    "the zstd frame names dictionary {id}; decode it with zstd_decompress_with_dictionary"
                )));
            }
        };
        let block_max = (header.window_size as usize).min(BLOCK_MAX);
        let frame_start = if flush.is_some() { 0 } else { out.pos };
        if flush.is_some() {
            out.pos = 0;
        }
        // Reserve from the header's size, as far as the limit and the input could ever expand.
        let allowed = options.limit.saturating_sub(produced_before);
        let bound = (input_hint as u64)
            .saturating_mul(MAX_EXPANSION as u64)
            .saturating_add(BLOCK_MAX as u64);
        let guess = if flush.is_some() {
            (2 * header.window_size + BLOCK_MAX as u64).min(allowed.saturating_add(1))
        } else {
            header
                .content_size
                .unwrap_or(0)
                .min(allowed.saturating_add(1))
                .min(bound)
        };
        let _ = out
            .buf
            .try_reserve_exact((guess.min(usize::MAX as u64 / 2) as usize).saturating_add(SLACK));
        decoder.start_frame(dictionary);
        let mut hasher = header.checksum.then(|| Xxh64::new(0));
        let mut frame_flushed: u64 = 0;
        // How much of `out.buf` the sink has been given.
        let mut handed = 0;
        let window = header.window_size;
        loop {
            let block_header = input.take(3, "a block header")?;
            let word = u32::from(block_header[0])
                | (u32::from(block_header[1]) << 8)
                | (u32::from(block_header[2]) << 16);
            let last = word & 1 != 0;
            let kind = (word >> 1) & 3;
            let size = (word >> 3) as usize;
            let cap = options
                .limit
                .saturating_sub(produced_before + frame_flushed)
                .saturating_add(frame_start as u64)
                .min(usize::MAX as u64) as usize;
            match kind {
                0 | 1 => {
                    if size > block_max {
                        return Err(bad("a block is larger than the block maximum"));
                    }
                    if out.pos + size > cap {
                        return Err(limit_failure(options.limit));
                    }
                    out.ensure(out.pos + size, cap);
                    if kind == 0 {
                        let body = input.take(size, "a raw block")?;
                        out.push(body);
                    } else {
                        let value = input.take(1, "an RLE block")?[0];
                        let at = out.pos;
                        out.buf[at..at + size].fill(value);
                        out.pos += size;
                    }
                }
                2 => {
                    if size > block_max {
                        return Err(bad("a block is larger than the block maximum"));
                    }
                    let body = input.take(size, "a compressed block")?;
                    let place = Place {
                        frame_start,
                        flushed: frame_flushed,
                        dict: dict_content_for(dictionary, dict_content),
                        cap,
                        block_max,
                        window,
                        limit: options.limit,
                    };
                    decoder.decode_compressed(body, out, &place)?;
                }
                _ => return Err(bad("a block has the reserved type")),
            }
            if let Some(flush) = flush.as_mut() {
                let held = out.pos;
                let keep = window.max(1) as usize;
                let drop = if last {
                    held
                } else if held > 2 * keep + BLOCK_MAX {
                    held - keep
                } else {
                    0
                };
                let give = if options.prompt { held } else { drop };
                if give > handed {
                    flush(&out.buf[handed..give])?;
                    if let Some(hasher) = hasher.as_mut() {
                        hasher.update(&out.buf[handed..give]);
                    }
                    handed = give;
                }
                if drop > 0 {
                    out.buf.copy_within(drop..held, 0);
                    out.pos = held - drop;
                    frame_flushed += drop as u64;
                    handed -= drop;
                }
            }
            if last {
                break;
            }
        }
        let frame_total = frame_flushed + (out.pos - frame_start) as u64;
        if let Some(expected) = header.content_size {
            if frame_total != expected {
                return Err(bad(
                    "a frame holds a different amount of data than its header declares",
                ));
            }
        }
        if header.checksum {
            let stored = input.take(4, "a content checksum")?;
            let stored = u32::from_le_bytes([stored[0], stored[1], stored[2], stored[3]]);
            let digest = match hasher.as_ref() {
                Some(hasher) if flush.is_some() => hasher.digest(),
                _ => xxh64(&out.buf[frame_start..out.pos], 0),
            };
            if stored != digest as u32 {
                return Err(corrupt("the zstd frame failed its content checksum"));
            }
        }
        produced_before += frame_total;
        frames += 1;
        if flush.is_some() {
            out.pos = 0;
        }
    }
    out.buf.truncate(out.pos);
    Ok(produced_before)
}

fn dict_content_for<'a>(dictionary: Option<&'a Dictionary>, content: &'a [u8]) -> &'a [u8] {
    if dictionary.is_some() {
        content
    } else {
        &[]
    }
}

/// Decodes every frame of `data` into one vector, producing at most `limit` bytes.
pub fn decompress(
    data: &[u8],
    limit: u64,
    dictionary: Option<&Dictionary>,
    max_window_log: u32,
) -> Result<Vec<u8>, CompressFailure> {
    let mut input = SliceInput::new(data);
    let options = DecodeOptions {
        limit,
        max_window_log,
        dictionary,
        prompt: false,
    };
    let mut out = Out::new();
    decode_frames(&mut input, &options, None, data.len(), &mut out)?;
    Ok(out.buf)
}

/// Like [`decompress`], and also reports the largest capacity the output buffer reached, for
/// tests that bound memory on hostile input.
#[doc(hidden)]
pub fn decompress_measured(
    data: &[u8],
    limit: u64,
    dictionary: Option<&Dictionary>,
    max_window_log: u32,
) -> (Result<Vec<u8>, CompressFailure>, usize) {
    let mut input = SliceInput::new(data);
    let options = DecodeOptions {
        limit,
        max_window_log,
        dictionary,
        prompt: false,
    };
    let mut out = Out::new();
    let result = decode_frames(&mut input, &options, None, data.len(), &mut out);
    let capacity = out.buf.capacity();
    (result.map(|_| std::mem::take(&mut out.buf)), capacity)
}
