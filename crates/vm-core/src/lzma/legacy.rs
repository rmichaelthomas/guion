//! The `.lzma` ("LZMA_Alone") format and raw filter chains: LZMA1 with its thirteen-byte
//! header, and LZMA2 or LZMA1 streams with no container at all.

use super::decode::{corrupt, truncated, LzmaDecoder, Stop, Window};
use super::filters::{Bcj, Delta};
use super::lzma2dec::{Event, Lzma2Decoder};
use super::model::Props;
use super::rangedec::RangeDecoder;
use super::source::{SliceSource, Source};
use super::xzdec::{memlimit_failure, unsupported, BlockFilter, Chain};
use crate::compress::{failure, CompressFailure};

/// The memory a legacy LZMA decoder needs: the dictionary and the literal table.
fn alone_memory(dict_size: u64, props: Props) -> u64 {
    dict_size
        .saturating_add(2 * (0x300u64 << (props.lc + props.lp)))
        .saturating_add(1 << 16)
}

/// The header of a `.lzma` file.
pub struct AloneHeader {
    pub props: Props,
    pub dict_size: u32,
    pub size: Option<u64>,
}

/// Parses the thirteen header bytes. `picky` applies the checks that tell a `.lzma` file from
/// other data when the format is guessed.
pub fn parse_alone_header(data: &[u8], picky: bool) -> Result<AloneHeader, CompressFailure> {
    if data.len() < 13 {
        return Err(truncated());
    }
    let props =
        Props::from_byte(data[0]).ok_or_else(|| corrupt("the properties byte is out of range"))?;
    let dict_size = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    let size = u64::from_le_bytes([
        data[5], data[6], data[7], data[8], data[9], data[10], data[11], data[12],
    ]);
    if picky {
        // Guessing the format: the dictionary size must be 2^n or 2^n + 2^(n-1), and the size
        // a plausible one.
        let mut d = dict_size.wrapping_sub(1);
        d |= d >> 2;
        d |= d >> 3;
        d |= d >> 4;
        d |= d >> 8;
        d |= d >> 16;
        d = d.wrapping_add(1);
        if dict_size != u32::MAX && (d != dict_size || dict_size == 0) {
            return Err(corrupt("it is not a .lzma file"));
        }
        if size != u64::MAX && size >= 1 << 38 {
            return Err(corrupt("it is not a .lzma file"));
        }
    }
    Ok(AloneHeader {
        props,
        dict_size,
        size: if size == u64::MAX { None } else { Some(size) },
    })
}

/// Decompresses a `.lzma` file held in memory, delivering the output to `emit` in pieces (and
/// keeping only the dictionary).
pub fn alone_decode(
    data: &[u8],
    picky: bool,
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    alone_decode_from(&mut SliceSource::new(data), picky, limit, memlimit, emit)
}

/// Decompresses a `.lzma` file read from `src`, holding only the dictionary and a bounded piece
/// of the compressed input.
pub fn alone_decode_from<S: Source>(
    src: &mut S,
    picky: bool,
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    let header_bytes = src.take(13)?.to_vec();
    let header = parse_alone_header(&header_bytes, picky)?;
    let dict_size = (u64::from(header.dict_size).max(4096) + 15) & !15;
    let need = alone_memory(dict_size, header.props);
    if need > memlimit {
        return Err(memlimit_failure(need, memlimit));
    }
    run_lzma1_from(
        src,
        header.props,
        dict_size as usize,
        header.size,
        limit,
        emit,
    )
}

/// Decodes one LZMA1 stream held in memory.
pub fn run_lzma1(
    body: &[u8],
    props: Props,
    dict_size: usize,
    size: Option<u64>,
    limit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    run_lzma1_from(
        &mut SliceSource::new(body),
        props,
        dict_size,
        size,
        limit,
        emit,
    )
}

/// Compressed bytes kept ahead of the decoder. Producing `STEP` output bytes (and the match that
/// may run past them) reads at most seven compressed bytes per output byte, so `MARGIN` bytes
/// are always enough for one step, whatever the data holds.
const MARGIN: usize = 160 << 10;
const STEP: usize = 16 << 10;
const KEEP_SLACK: usize = 1 << 20;

/// Tops `buf` up to `want` bytes beyond `pos` (fewer at the end of the input), dropping what the
/// decoder has already read.
fn refill<S: Source>(
    src: &mut S,
    buf: &mut Vec<u8>,
    pos: &mut usize,
    want: usize,
) -> Result<(), CompressFailure> {
    if *pos >= 1 << 16 {
        buf.drain(..*pos);
        *pos = 0;
    }
    while buf.len() - *pos < want {
        let more = src.take_some(want - (buf.len() - *pos))?;
        if more.is_empty() {
            break;
        }
        buf.extend_from_slice(more);
    }
    Ok(())
}

/// Decodes one LZMA1 stream (`size` bytes announced, or an end marker) read from `src`. Bytes
/// after the end are `E_COMPRESS_TRAILING_DATA`. Memory is the dictionary plus a bounded piece of
/// the compressed input, whatever the stream's length.
pub fn run_lzma1_from<S: Source>(
    src: &mut S,
    props: Props,
    dict_size: usize,
    size: Option<u64>,
    limit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    let first = src.take(5)?;
    if first[0] != 0 {
        return Err(corrupt("the range coder does not start with a zero byte"));
    }
    let mut code = u32::from_be_bytes([first[1], first[2], first[3], first[4]]);
    let mut range = 0xffff_ffffu32;
    let mut inbuf: Vec<u8> = Vec::new();
    let mut inpos = 0usize;
    let mut decoder = LzmaDecoder::new(props);
    let mut out: Vec<u8> = Vec::new();
    let mut win = Window::reset_at(0, dict_size);
    let mut emitted = 0usize;
    let mut drained = 0u64;
    let target_total = size.unwrap_or(u64::MAX);
    let mut ended = false;
    loop {
        refill(src, &mut inbuf, &mut inpos, MARGIN)?;
        let mut rc = RangeDecoder {
            data: &inbuf,
            pos: inpos,
            range,
            code,
        };
        let remaining = target_total.saturating_sub(drained + out.len() as u64);
        let target = out
            .len()
            .saturating_add(usize::try_from(remaining).unwrap_or(usize::MAX));
        let slice_end = out.len().saturating_add(STEP);
        let room = limit.saturating_sub(drained);
        let stop = decoder.decode(
            &mut rc,
            &mut out,
            &win,
            target,
            slice_end,
            room,
            size.is_none(),
        )?;
        if rc.overrun() {
            return Err(truncated());
        }
        inpos = rc.pos;
        range = rc.range;
        code = rc.code;
        emit(&out[emitted..])?;
        emitted = out.len();
        match stop {
            Stop::Slice => {
                if out.len() > dict_size + KEEP_SLACK {
                    let cut = out.len() - dict_size;
                    out.drain(..cut);
                    emitted -= cut;
                    drained += cut as u64;
                    win.drained(cut);
                }
            }
            Stop::EndMarker => {
                ended = true;
                break;
            }
            Stop::Target => break,
        }
    }
    let total = drained + out.len() as u64;
    refill(src, &mut inbuf, &mut inpos, MARGIN)?;
    let mut rc = RangeDecoder {
        data: &inbuf,
        pos: inpos,
        range,
        code,
    };
    if size.is_some() && !ended {
        // The announced size has been reached: the end marker is allowed but not required.
        let clean = rc.clone().finished();
        if !clean {
            decoder.expect_eopm(&mut rc, &out, &win)?;
        }
    }
    if rc.overrun() {
        return Err(truncated());
    }
    if !rc.finished() {
        if rc.pos < rc.data.len() {
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                "data follows the end of the LZMA stream",
            ));
        }
        return Err(corrupt("the range coder did not end cleanly"));
    }
    Ok(total)
}

/// One filter of a raw chain.
#[derive(Clone, Debug)]
pub enum RawFilter {
    Delta {
        distance: usize,
    },
    Bcj {
        kind: super::filters::BcjKind,
        start: u32,
    },
    Lzma1 {
        props: Props,
        dict_size: u32,
    },
    Lzma2 {
        dict_size: u32,
    },
}

/// Decompresses a raw stream held in memory: the filters in encoding order, the last LZMA1 or
/// LZMA2.
pub fn raw_decode(
    data: &[u8],
    filters: &[RawFilter],
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    raw_decode_from(&mut SliceSource::new(data), filters, limit, memlimit, emit)
}

/// Decompresses a raw stream read from `src`, in bounded memory.
pub fn raw_decode_from<S: Source>(
    src: &mut S,
    filters: &[RawFilter],
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    let (last, rest) = match filters.split_last() {
        Some(split) => split,
        None => return Err(unsupported("an empty filter chain")),
    };
    let mut block_filters = Vec::new();
    for f in rest {
        block_filters.push(match f {
            RawFilter::Delta { distance } => BlockFilter::Delta {
                distance: *distance,
            },
            RawFilter::Bcj { kind, start } => BlockFilter::Bcj {
                kind: *kind,
                start: *start,
            },
            _ => return Err(unsupported("an LZMA filter that is not the last")),
        });
    }
    let mut chain = Chain::decoder(&block_filters);
    let _ = (Bcj::new, Delta::new);
    let mut total = 0u64;
    let mut deliver = |bytes: &[u8]| -> Result<(), CompressFailure> {
        total += bytes.len() as u64;
        emit(bytes)
    };
    match last {
        RawFilter::Lzma1 { props, dict_size } => {
            let dict = (u64::from(*dict_size).max(4096) + 15) & !15;
            let need = alone_memory(dict, *props);
            if need > memlimit {
                return Err(memlimit_failure(need, memlimit));
            }
            if chain.is_empty() {
                return run_lzma1_from(src, *props, dict as usize, None, limit, &mut deliver);
            }
            let mut produced = 0u64;
            run_lzma1_from(src, *props, dict as usize, None, limit, &mut |bytes| {
                produced += bytes.len() as u64;
                chain.feed(bytes, false, &mut deliver)
            })?;
            chain.feed(&[], true, &mut deliver)?;
            Ok(produced)
        }
        RawFilter::Lzma2 { dict_size } => {
            let need = super::xzdec::block_memory_pub(u64::from(*dict_size));
            if need > memlimit {
                return Err(memlimit_failure(need, memlimit));
            }
            let mut lz = Lzma2Decoder::new(*dict_size as usize);
            let mut raw: Vec<u8> = Vec::new();
            let mut win = Window::reset_at(0, *dict_size as usize);
            let mut emitted = 0usize;
            let mut drained = 0u64;
            loop {
                let (event, _) = lz.next_chunk(src, &mut raw, &mut win, drained, limit)?;
                let end = raw.len();
                let fresh = raw[emitted..end].to_vec();
                emitted = end;
                chain.feed(&fresh, matches!(event, Event::End), &mut deliver)?;
                if matches!(event, Event::End) {
                    break;
                }
                if raw.len() > *dict_size as usize + (4 << 20) {
                    let cut = raw.len() - *dict_size as usize;
                    raw.drain(..cut);
                    emitted -= cut;
                    drained += cut as u64;
                    win.drained(cut);
                }
            }
            if !src.at_end() {
                return Err(failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "data follows the end of the LZMA2 stream",
                ));
            }
            Ok(total)
        }
        _ => Err(unsupported(
            "a raw chain that does not end in LZMA1 or LZMA2",
        )),
    }
}
