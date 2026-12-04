//! The `.xz` container decoder: stream headers and footers, blocks with their filter chains,
//! the index, the CRC-32, CRC-64 and SHA-256 checks, several streams in a row, and stream
//! padding. Bad input gets a typed error before much work is done: sizes announced in headers
//! are checked against the data, and nothing is allocated for them.

use super::crc64;
use super::filters::{Bcj, BcjKind, Delta};
use super::lzma2dec::{dict_size_from_prop, Event, Lzma2Decoder};
use super::source::Source;
use crate::compress::{failure, CompressFailure};
use crate::deflate::crc32 as crc32_of;
use sha2::{Digest, Sha256};

pub const HEADER_MAGIC: [u8; 6] = *b"\xfd7zXZ\0";
pub const FOOTER_MAGIC: [u8; 2] = *b"YZ";

pub fn unsupported(what: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_UNSUPPORTED",
        format!("the xz data uses something this reader does not support: {what}"),
    )
}

pub fn xz_corrupt(why: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_CORRUPT",
        format!("the xz data is not valid: {why}"),
    )
}

pub fn memlimit_failure(needed: u64, limit: u64) -> CompressFailure {
    failure(
        "E_COMPRESS_MEMLIMIT",
        format!("decoding needs about {needed} bytes of memory, more than the limit of {limit}"),
    )
}

/// The integrity check of an `.xz` stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    None,
    Crc32,
    Crc64,
    Sha256,
}

impl CheckKind {
    pub fn id(self) -> u8 {
        match self {
            CheckKind::None => 0,
            CheckKind::Crc32 => 1,
            CheckKind::Crc64 => 4,
            CheckKind::Sha256 => 10,
        }
    }

    pub fn from_id(id: u8) -> Result<CheckKind, CompressFailure> {
        match id {
            0 => Ok(CheckKind::None),
            1 => Ok(CheckKind::Crc32),
            4 => Ok(CheckKind::Crc64),
            10 => Ok(CheckKind::Sha256),
            2 | 3 | 5..=9 | 11..=15 => Err(unsupported(&format!("the integrity check type {id}"))),
            _ => Err(xz_corrupt("the stream flags name an invalid check type")),
        }
    }

    pub fn size(self) -> usize {
        match self {
            CheckKind::None => 0,
            CheckKind::Crc32 => 4,
            CheckKind::Crc64 => 8,
            CheckKind::Sha256 => 32,
        }
    }
}

/// A running integrity check.
pub enum Check {
    None,
    Crc32(u32),
    Crc64(u64),
    Sha256(Box<Sha256>),
}

impl Check {
    pub fn new(kind: CheckKind) -> Check {
        match kind {
            CheckKind::None => Check::None,
            CheckKind::Crc32 => Check::Crc32(0),
            CheckKind::Crc64 => Check::Crc64(!0),
            CheckKind::Sha256 => Check::Sha256(Box::new(Sha256::new())),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Check::None => {}
            Check::Crc32(state) => *state = crc32_update_xz(*state, data),
            Check::Crc64(state) => *state = crc64::update(*state, data),
            Check::Sha256(hasher) => hasher.update(data),
        }
    }

    pub fn finish(self) -> Vec<u8> {
        match self {
            Check::None => Vec::new(),
            Check::Crc32(state) => state.to_le_bytes().to_vec(),
            Check::Crc64(state) => (!state).to_le_bytes().to_vec(),
            Check::Sha256(hasher) => hasher.finalize().to_vec(),
        }
    }
}

fn crc32_update_xz(state: u32, data: &[u8]) -> u32 {
    crate::deflate::crc32_update(state, data)
}

/// Reads a variable-length integer from a byte slice at `*at`.
fn slice_vli(data: &[u8], at: &mut usize) -> Result<u64, CompressFailure> {
    let mut value = 0u64;
    for i in 0..9 {
        let b = *data
            .get(*at)
            .ok_or_else(|| xz_corrupt("a header ends in the middle of an integer"))?;
        *at += 1;
        value |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            if b == 0 && i > 0 {
                return Err(xz_corrupt(
                    "an integer is written in more bytes than it needs",
                ));
            }
            return Ok(value);
        }
    }
    Err(xz_corrupt("an integer is longer than nine bytes"))
}

/// One filter of a block, as its header names it.
#[derive(Clone, Debug)]
pub enum BlockFilter {
    Delta { distance: usize },
    Bcj { kind: BcjKind, start: u32 },
    Lzma2 { dict_size: u32 },
}

pub struct BlockHeader {
    pub size: usize,
    pub compressed: Option<u64>,
    pub uncompressed: Option<u64>,
    pub filters: Vec<BlockFilter>,
}

fn parse_block_header(header: &[u8]) -> Result<BlockHeader, CompressFailure> {
    let size = header.len();
    let body = &header[..size - 4];
    let stored = u32::from_le_bytes([
        header[size - 4],
        header[size - 3],
        header[size - 2],
        header[size - 1],
    ]);
    if crc32_of(body) != stored {
        return Err(xz_corrupt("a block header's CRC does not match"));
    }
    let flags = header[1];
    if flags & 0x3c != 0 {
        return Err(unsupported("reserved bits in a block header"));
    }
    let count = usize::from(flags & 3) + 1;
    let mut at = 2usize;
    let mut compressed = None;
    let mut uncompressed = None;
    if flags & 0x40 != 0 {
        let v = slice_vli(body, &mut at)?;
        if v == 0 || v >= (1 << 63) - 1024 {
            return Err(xz_corrupt(
                "a block header's compressed size is out of range",
            ));
        }
        compressed = Some(v);
    }
    if flags & 0x80 != 0 {
        let v = slice_vli(body, &mut at)?;
        if v >= (1 << 63) {
            return Err(xz_corrupt(
                "a block header's uncompressed size is out of range",
            ));
        }
        uncompressed = Some(v);
    }
    let mut filters = Vec::with_capacity(count);
    for n in 0..count {
        let id = slice_vli(body, &mut at)?;
        let props_len = slice_vli(body, &mut at)? as usize;
        if props_len > body.len().saturating_sub(at) {
            return Err(xz_corrupt("a block header ends in the middle of a filter"));
        }
        let props = &body[at..at + props_len];
        at += props_len;
        let last = n == count - 1;
        let filter = match id {
            0x21 => {
                if !last || props_len != 1 {
                    return Err(unsupported(
                        "an LZMA2 filter that is not the last, or has odd properties",
                    ));
                }
                match dict_size_from_prop(props[0]) {
                    Some(dict_size) => BlockFilter::Lzma2 { dict_size },
                    None => return Err(unsupported("an LZMA2 dictionary size that is too large")),
                }
            }
            0x03 => {
                if last || props_len != 1 {
                    return Err(unsupported(
                        "a delta filter that is last, or has odd properties",
                    ));
                }
                BlockFilter::Delta {
                    distance: usize::from(props[0]) + 1,
                }
            }
            0x04..=0x0b => {
                if last {
                    return Err(unsupported("a branch filter that is last"));
                }
                let kind = BcjKind::from_id(id).expect("ids 4 to 11 are branch filters");
                let start = match props_len {
                    0 => 0,
                    4 => u32::from_le_bytes([props[0], props[1], props[2], props[3]]),
                    _ => return Err(unsupported("a branch filter with odd properties")),
                };
                if start % kind.alignment() != 0 {
                    return Err(unsupported(
                        "a branch filter start offset that is not aligned",
                    ));
                }
                BlockFilter::Bcj { kind, start }
            }
            _ => return Err(unsupported(&format!("the filter {id:#x}"))),
        };
        filters.push(filter);
    }
    if body[at..].iter().any(|&b| b != 0) {
        return Err(unsupported("non-zero padding in a block header"));
    }
    Ok(BlockHeader {
        size,
        compressed,
        uncompressed,
        filters,
    })
}

/// A decoding filter between the LZMA2 output and the result.
#[allow(clippy::large_enum_variant)]
enum Stage {
    Delta(Delta),
    Bcj(Bcj),
}

pub struct Chain {
    /// In decoding order: the filter nearest the LZMA2 data first.
    stages: Vec<(Stage, Vec<u8>)>,
}

impl Chain {
    pub fn decoder(filters: &[BlockFilter]) -> Chain {
        let mut stages = Vec::new();
        for f in filters.iter().rev() {
            match f {
                BlockFilter::Delta { distance } => {
                    stages.push((Stage::Delta(Delta::new(*distance, false)), Vec::new()))
                }
                BlockFilter::Bcj { kind, start } => {
                    stages.push((Stage::Bcj(Bcj::new(*kind, *start, false)), Vec::new()))
                }
                BlockFilter::Lzma2 { .. } => {}
            }
        }
        Chain { stages }
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    /// Passes `input` through the chain; the bytes that are finished (all of them at `end`)
    /// go to `deliver`.
    pub fn feed(
        &mut self,
        input: &[u8],
        end: bool,
        deliver: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    ) -> Result<(), CompressFailure> {
        let mut current: Vec<u8> = input.to_vec();
        for (stage, pending) in &mut self.stages {
            pending.extend_from_slice(&current);
            let done = match stage {
                Stage::Delta(delta) => {
                    delta.code(pending);
                    pending.len()
                }
                Stage::Bcj(bcj) => {
                    if end {
                        let n = bcj.code(pending);
                        let _ = n;
                        pending.len()
                    } else {
                        bcj.code(pending)
                    }
                }
            };
            current = pending.drain(..done).collect();
        }
        if !current.is_empty() {
            deliver(&current)?;
        }
        Ok(())
    }
}

/// Where the decoded bytes go.
pub enum Target<'a> {
    Memory(&'a mut Vec<u8>),
    Stream(&'a mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>),
}

/// What a decode is allowed.
pub struct Allowance {
    /// The most output bytes in all.
    pub limit: u64,
    /// The most memory the decoder may need.
    pub memlimit: u64,
}

/// The memory a block's decoder needs, as liblzma reckons it: the dictionary and the tables.
fn block_memory(dict_size: u64) -> u64 {
    dict_size.saturating_add(1 << 16)
}

pub struct IndexRecord {
    pub unpadded: u64,
    pub uncompressed: u64,
}

pub fn block_memory_pub(dict_size: u64) -> u64 {
    block_memory(dict_size)
}

const WINDOW_SLACK: usize = 4 << 20;

struct Stream {
    check: CheckKind,
    records: Vec<IndexRecord>,
}

/// Decodes every stream of an `.xz` file read from `src`. Returns the output size.
pub fn decode<S: Source>(
    src: &mut S,
    target: &mut Target,
    allow: &Allowance,
) -> Result<u64, CompressFailure> {
    if src.at_end() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the xz data is empty: an xz stream has at least a header",
        ));
    }
    let mut total = 0u64;
    let mut first = true;
    loop {
        // Stream padding: zero bytes in fours; then the end or another stream.
        if !first {
            let mut pad = 0usize;
            loop {
                if src.at_end() {
                    if !pad.is_multiple_of(4) {
                        return Err(xz_corrupt("stream padding is not a multiple of four bytes"));
                    }
                    return Ok(total);
                }
                let b = src.take(1)?[0];
                if b != 0 {
                    if !pad.is_multiple_of(4) {
                        return Err(xz_corrupt("stream padding is not a multiple of four bytes"));
                    }
                    // `b` is the first byte of another stream; read the rest of its header.
                    let rest = src.take(11)?.to_vec();
                    let mut header = vec![b];
                    header.extend_from_slice(&rest);
                    let stream = begin_stream(&header, false)?;
                    total = decode_stream(src, target, allow, stream, total)?;
                    break;
                }
                pad += 1;
            }
            continue;
        }
        first = false;
        let header = src.take(12)?.to_vec();
        let stream = begin_stream(&header, true)?;
        total = decode_stream(src, target, allow, stream, total)?;
    }
}

fn begin_stream(header: &[u8], first: bool) -> Result<Stream, CompressFailure> {
    if header[..6] != HEADER_MAGIC {
        if first {
            return Err(xz_corrupt("it does not begin with the xz header magic"));
        }
        if header[0] != 0xfd {
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                "data follows the last xz stream and is not another stream",
            ));
        }
        return Err(xz_corrupt("a later stream has a bad header magic"));
    }
    let stored = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if crc32_of(&header[6..8]) != stored {
        return Err(xz_corrupt("a stream header's CRC does not match"));
    }
    if header[6] != 0 || header[7] & 0xf0 != 0 {
        return Err(unsupported("reserved stream flags"));
    }
    Ok(Stream {
        check: CheckKind::from_id(header[7] & 0x0f)?,
        records: Vec::new(),
    })
}

fn decode_stream<S: Source>(
    src: &mut S,
    target: &mut Target,
    allow: &Allowance,
    mut stream: Stream,
    mut total: u64,
) -> Result<u64, CompressFailure> {
    let check_kind = stream.check;
    loop {
        let size_byte = src.take(1)?[0];
        if size_byte == 0 {
            break;
        }
        let header_len = (usize::from(size_byte) + 1) * 4;
        let mut header = vec![size_byte];
        header.extend_from_slice(src.take(header_len - 1)?);
        let parsed = parse_block_header(&header)?;
        let (record, produced) = decode_block(src, target, allow, &parsed, check_kind, total)?;
        total += produced;
        stream.records.push(record);
    }
    // The index: its indicator byte (0) was just read.
    let mut used = 1u64;
    let mut index_bytes: Vec<u8> = vec![0];
    let count = {
        let mut local = Vec::new();
        let v = read_vli_collect(src, &mut used, &mut local)?;
        index_bytes.extend_from_slice(&local);
        v
    };
    if count != stream.records.len() as u64 {
        return Err(xz_corrupt(
            "the index does not count the blocks that were read",
        ));
    }
    for record in &stream.records {
        let mut local = Vec::new();
        let unpadded = read_vli_collect(src, &mut used, &mut local)?;
        index_bytes.extend_from_slice(&local);
        let mut local = Vec::new();
        let uncompressed = read_vli_collect(src, &mut used, &mut local)?;
        index_bytes.extend_from_slice(&local);
        if unpadded == 0 || unpadded >= (1 << 63) {
            return Err(xz_corrupt(
                "the index has an unpadded size that is out of range",
            ));
        }
        if uncompressed >= (1 << 63) {
            return Err(xz_corrupt(
                "the index has an uncompressed size that is out of range",
            ));
        }
        if unpadded != record.unpadded || uncompressed != record.uncompressed {
            return Err(xz_corrupt(
                "the index does not match the blocks that were read",
            ));
        }
    }
    let pad = (4 - (used % 4) as usize) % 4;
    if pad > 0 {
        let bytes = src.take(pad)?;
        if bytes.iter().any(|&b| b != 0) {
            return Err(xz_corrupt("the index has non-zero padding"));
        }
        used += pad as u64;
        index_bytes.extend(std::iter::repeat_n(0u8, pad));
    }
    let stored = {
        let b = src.take(4)?;
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    if crc32_of(&index_bytes) != stored {
        return Err(xz_corrupt("the index's CRC does not match"));
    }
    used += 4;
    let footer = src.take(12)?.to_vec();
    let footer_crc = u32::from_le_bytes([footer[0], footer[1], footer[2], footer[3]]);
    if crc32_of(&footer[4..10]) != footer_crc {
        return Err(xz_corrupt("a stream footer's CRC does not match"));
    }
    if footer[10..12] != FOOTER_MAGIC {
        return Err(xz_corrupt("a stream footer has a bad magic"));
    }
    let backward = (u64::from(u32::from_le_bytes([
        footer[4], footer[5], footer[6], footer[7],
    ])) + 1)
        * 4;
    if backward != used {
        return Err(xz_corrupt(
            "a stream footer's backward size does not match the index",
        ));
    }
    if footer[8] != 0 || footer[9] & 0x0f != check_kind_id(check_kind) || footer[9] & 0xf0 != 0 {
        return Err(xz_corrupt("a stream's header and footer flags differ"));
    }
    Ok(total)
}

fn check_kind_id(kind: CheckKind) -> u8 {
    kind.id()
}

/// Reads a VLI, appending the bytes read to `bytes` as well.
fn read_vli_collect<S: Source>(
    src: &mut S,
    used: &mut u64,
    bytes: &mut Vec<u8>,
) -> Result<u64, CompressFailure> {
    let mut value = 0u64;
    for i in 0..9 {
        let b = src.take(1)?[0];
        *used += 1;
        bytes.push(b);
        value |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            if b == 0 && i > 0 {
                return Err(xz_corrupt(
                    "an integer is written in more bytes than it needs",
                ));
            }
            return Ok(value);
        }
    }
    Err(xz_corrupt("an integer is longer than nine bytes"))
}

fn decode_block<S: Source>(
    src: &mut S,
    target: &mut Target,
    allow: &Allowance,
    header: &BlockHeader,
    check_kind: CheckKind,
    total_before: u64,
) -> Result<(IndexRecord, u64), CompressFailure> {
    let dict_size = match header.filters.last() {
        Some(BlockFilter::Lzma2 { dict_size }) => *dict_size,
        _ => return Err(unsupported("a filter chain that does not end in LZMA2")),
    };
    let need = block_memory(u64::from(dict_size));
    if need > allow.memlimit {
        return Err(memlimit_failure(need, allow.memlimit));
    }
    let mut chain = Chain::decoder(&header.filters);
    let mut lzma2 = Lzma2Decoder::new(dict_size as usize);
    let mut check = Check::new(check_kind);
    let mut compressed = 0u64;
    let mut produced = 0u64;
    let direct = chain.is_empty() && matches!(target, Target::Memory(_));
    let mut raw: Vec<u8> = Vec::new();
    let mut win;
    let mut drained = 0u64;
    let mut emitted = 0usize;
    let start;
    {
        let vec_len = match target {
            Target::Memory(vec) if direct => vec.len(),
            _ => 0,
        };
        start = vec_len;
        win = super::decode::Window::reset_at(vec_len, dict_size as usize);
    }
    loop {
        let (event, used) = if direct {
            let Target::Memory(vec) = target else {
                unreachable!()
            };
            lzma2.next_chunk(src, vec, &mut win, 0, allow.limit)?
        } else {
            lzma2.next_chunk(src, &mut raw, &mut win, total_before + drained, allow.limit)?
        };
        compressed += used;
        if let Some(limit) = header.compressed {
            if compressed > limit {
                return Err(xz_corrupt("a block is longer than its header says"));
            }
        }
        if matches!(event, Event::End) {
            break;
        }
        if !direct {
            // Deliver what the chunk produced, then keep only the dictionary.
            let end = raw.len();
            let fresh = raw[emitted..end].to_vec();
            emitted = end;
            produced += fresh.len() as u64;
            chain.feed(&fresh, false, &mut |bytes| {
                check.update(bytes);
                deliver(target, bytes)
            })?;
            if raw.len() > dict_size as usize + WINDOW_SLACK {
                let cut = raw.len() - dict_size as usize;
                raw.drain(..cut);
                emitted -= cut;
                drained += cut as u64;
                win.drained(cut);
            }
        }
    }
    if !direct {
        chain.feed(&[], true, &mut |bytes| {
            check.update(bytes);
            deliver(target, bytes)
        })?;
    } else if let Target::Memory(vec) = target {
        produced = (vec.len() - start) as u64;
        check.update(&vec[start..]);
    }
    if let Some(expected) = header.compressed {
        if compressed != expected {
            return Err(xz_corrupt("a block is shorter than its header says"));
        }
    }
    if let Some(expected) = header.uncompressed {
        if produced != expected {
            return Err(xz_corrupt("a block's size differs from its header"));
        }
    }
    // Block padding, then the check.
    let pad = (4 - (compressed % 4) as usize) % 4;
    if pad > 0 {
        let bytes = src.take(pad)?;
        if bytes.iter().any(|&b| b != 0) {
            return Err(xz_corrupt("a block has non-zero padding"));
        }
    }
    let size = check_kind.size();
    if size > 0 {
        let stored = src.take(size)?.to_vec();
        if check.finish() != stored {
            return Err(xz_corrupt(
                "a block's integrity check does not match its data",
            ));
        }
    }
    let unpadded = header.size as u64 + compressed + size as u64;
    Ok((
        IndexRecord {
            unpadded,
            uncompressed: produced,
        },
        produced,
    ))
}

fn deliver(target: &mut Target, bytes: &[u8]) -> Result<(), CompressFailure> {
    match target {
        Target::Memory(vec) => {
            vec.extend_from_slice(bytes);
            Ok(())
        }
        Target::Stream(sink) => sink(bytes),
    }
}
