//! The functions `std:compress`, zip and tar call: presets, checks and filter chains named in
//! text, one-shot and streamed compression, and decompression with the matching limits.

use super::filters::BcjKind;
use super::legacy::{raw_decode, RawFilter};
use super::lzma2enc::{LzmaOpts, DICT_SIZE_MAX, DICT_SIZE_MIN};
use super::matchfinder::MfKind;
use super::model::Props;
use super::source::{SliceSource, Source};
use super::xzdec::CheckKind;
use super::xzenc::{self, FilterSpec};
use crate::compress::{failure, CompressFailure};

/// The preset `xz_compress` uses: 6, xz's default.
pub const DEFAULT_PRESET: u32 = 6;

fn argument(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_ARGUMENT", message)
}

/// Checks a preset argument: 0 to 9, or -1 for the default 6.
pub fn check_preset(preset: i64) -> Result<u32, CompressFailure> {
    if preset == -1 {
        return Ok(DEFAULT_PRESET);
    }
    if (0..=9).contains(&preset) {
        Ok(preset as u32)
    } else {
        Err(argument(format!(
            "the xz preset must be 0 to 9, not {preset}"
        )))
    }
}

/// Reads a preset written as text: `6`, `6e` (extreme) or `-1`.
pub fn parse_preset_text(text: &str) -> Result<(u32, bool), CompressFailure> {
    let (digits, extreme) = match text.strip_suffix('e') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let number: i64 = digits.parse().map_err(|_| {
        argument(format!(
            "`{text}` is not an xz preset (0 to 9, with an optional `e`)"
        ))
    })?;
    Ok((check_preset(number)?, extreme))
}

/// A check named in text: `none`, `crc32`, `crc64`, `sha256` or `default` (CRC-64).
pub fn check_from_name(name: &str) -> Result<CheckKind, CompressFailure> {
    match name {
        "none" => Ok(CheckKind::None),
        "crc32" => Ok(CheckKind::Crc32),
        "crc64" | "default" => Ok(CheckKind::Crc64),
        "sha256" => Ok(CheckKind::Sha256),
        other => Err(argument(format!(
            "the check must be \"none\", \"crc32\", \"crc64\" or \"sha256\", not `{other}`"
        ))),
    }
}

fn number(key: &str, value: &str) -> Result<u32, CompressFailure> {
    value.parse::<u32>().map_err(|_| {
        argument(format!(
            "the filter option `{key}` must be a whole number, not `{value}`"
        ))
    })
}

fn lzma_options(options: &[(&str, &str)]) -> Result<LzmaOpts, CompressFailure> {
    let mut preset = DEFAULT_PRESET;
    let mut extreme = false;
    for (key, value) in options {
        if *key == "preset" {
            (preset, extreme) = parse_preset_text(value)?;
        }
    }
    let mut o = LzmaOpts::from_preset(preset, extreme).expect("a checked preset");
    for (key, value) in options {
        match *key {
            "preset" => {}
            "dict" => o.dict_size = number(key, value)?,
            "lc" => o.lc = number(key, value)?,
            "lp" => o.lp = number(key, value)?,
            "pb" => o.pb = number(key, value)?,
            "nice" => o.nice_len = number(key, value)?,
            "depth" => o.depth = number(key, value)?,
            "mode" => {
                o.fast = match *value {
                    "fast" => true,
                    "normal" => false,
                    other => {
                        return Err(argument(format!(
                            "the filter option `mode` must be fast or normal, not `{other}`"
                        )))
                    }
                }
            }
            "mf" => {
                o.mf = match *value {
                    "hc3" => MfKind::Hc3,
                    "hc4" => MfKind::Hc4,
                    "bt2" => MfKind::Bt2,
                    "bt3" => MfKind::Bt3,
                    "bt4" => MfKind::Bt4,
                    other => {
                        return Err(argument(format!(
                            "the filter option `mf` must be hc3, hc4, bt2, bt3 or bt4, not `{other}`"
                        )))
                    }
                }
            }
            other => {
                return Err(argument(format!(
                    "an lzma filter has no option `{other}` (the options are preset, dict, lc, lp, pb, mode, nice, mf and depth)"
                )))
            }
        }
    }
    if o.dict_size < DICT_SIZE_MIN || o.dict_size > DICT_SIZE_MAX {
        return Err(argument(format!(
            "the dictionary size must be between {DICT_SIZE_MIN} and {DICT_SIZE_MAX}"
        )));
    }
    o.validate().map_err(argument)?;
    Ok(o)
}

/// Reads a filter chain written as text, the filters in encoding order, separated by commas:
/// `delta:dist=4`, a branch filter (`x86`, `powerpc`, `ia64`, `arm`, `armthumb`, `sparc`,
/// `arm64`, `riscv`) with an optional `start=`, `lzma2` and `lzma1` with `preset=` (`6`, `6e`),
/// `dict=`, `lc=`, `lp=`, `pb=`, `mode=`, `nice=`, `mf=` and `depth=`.
pub fn parse_filters(text: &str) -> Result<Vec<FilterSpec>, CompressFailure> {
    let mut chain = Vec::new();
    for item in text.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err(argument("a filter chain has an empty filter in it"));
        }
        let mut parts = item.split(':');
        let name = parts.next().unwrap_or("").trim();
        let mut options: Vec<(&str, &str)> = Vec::new();
        for part in parts {
            let (key, value) = part.split_once('=').ok_or_else(|| {
                argument(format!(
                    "the filter option `{part}` needs a value, as in `key=value`"
                ))
            })?;
            options.push((key.trim(), value.trim()));
        }
        let spec = match name {
            "lzma2" => FilterSpec::Lzma2(lzma_options(&options)?),
            "lzma1" => FilterSpec::Lzma1(lzma_options(&options)?),
            "delta" => {
                let mut distance = 1;
                for (key, value) in &options {
                    match *key {
                        "dist" => distance = number(key, value)?,
                        other => {
                            return Err(argument(format!(
                                "the delta filter has no option `{other}` (it takes dist)"
                            )))
                        }
                    }
                }
                if !(1..=256).contains(&distance) {
                    return Err(argument("the delta distance must be between 1 and 256"));
                }
                FilterSpec::Delta { distance }
            }
            other => match BcjKind::from_name(other) {
                Some(kind) => {
                    let mut start = 0;
                    for (key, value) in &options {
                        match *key {
                            "start" => start = number(key, value)?,
                            bad => {
                                return Err(argument(format!(
                                    "the {other} filter has no option `{bad}` (it takes start)"
                                )))
                            }
                        }
                    }
                    if start % kind.alignment() != 0 {
                        return Err(argument(format!(
                            "the start offset of the {other} filter must be a multiple of {}",
                            kind.alignment()
                        )));
                    }
                    FilterSpec::Bcj { kind, start }
                }
                None => {
                    return Err(argument(format!(
                        "`{other}` is not a filter (delta, x86, powerpc, ia64, arm, armthumb, sparc, arm64, riscv, lzma1 or lzma2)"
                    )))
                }
            },
        };
        chain.push(spec);
    }
    Ok(chain)
}

fn preset_chain(preset: u32, extreme: bool) -> Vec<FilterSpec> {
    vec![FilterSpec::Lzma2(
        LzmaOpts::from_preset(preset, extreme).expect("a checked preset"),
    )]
}

fn text_failure(message: String) -> CompressFailure {
    argument(message)
}

/// `.xz` at a preset with a check.
pub fn xz_compress_preset(
    data: &[u8],
    preset: u32,
    extreme: bool,
    check: CheckKind,
) -> Result<Vec<u8>, CompressFailure> {
    xzenc::xz_compress(data, &preset_chain(preset, extreme), check).map_err(text_failure)
}

/// `.xz` with a filter chain written as text.
pub fn xz_compress_filters(
    data: &[u8],
    filters: &str,
    check: CheckKind,
) -> Result<Vec<u8>, CompressFailure> {
    xzenc::xz_compress(data, &parse_filters(filters)?, check).map_err(text_failure)
}

/// `.lzma` at a preset.
pub fn alone_compress_preset(
    data: &[u8],
    preset: u32,
    extreme: bool,
) -> Result<Vec<u8>, CompressFailure> {
    let o = LzmaOpts::from_preset(preset, extreme).expect("a checked preset");
    xzenc::alone_compress(data, &o).map_err(text_failure)
}

fn single_lzma1(filters: &str) -> Result<LzmaOpts, CompressFailure> {
    match parse_filters(filters)?.as_slice() {
        [FilterSpec::Lzma1(o)] => Ok(*o),
        _ => Err(argument(
            "a .lzma file is written with exactly one lzma1 filter",
        )),
    }
}

/// `.lzma` with the options of one `lzma1` filter written as text.
pub fn alone_compress_filters(data: &[u8], filters: &str) -> Result<Vec<u8>, CompressFailure> {
    xzenc::alone_compress(data, &single_lzma1(filters)?).map_err(text_failure)
}

/// A raw stream: the filters, then LZMA1 or LZMA2.
pub fn raw_compress_filters(data: &[u8], filters: &str) -> Result<Vec<u8>, CompressFailure> {
    xzenc::raw_compress(data, &parse_filters(filters)?).map_err(text_failure)
}

/// Decompresses a raw stream written with `filters` (the same text that wrote it; the
/// dictionary size and, for LZMA1, lc, lp and pb must be the ones it was written with).
pub fn raw_decompress(
    data: &[u8],
    filters: &str,
    limit: u64,
    memlimit: u64,
) -> Result<Vec<u8>, CompressFailure> {
    let mut out = Vec::new();
    raw_decompress_to(data, filters, limit, memlimit, &mut |bytes| {
        out.extend_from_slice(bytes);
        Ok(())
    })?;
    Ok(out)
}

/// `raw_decompress`, delivering the output to `emit` as it is produced.
pub fn raw_decompress_to(
    data: &[u8],
    filters: &str,
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    raw_decode(data, &raw_chain(filters)?, limit, memlimit, emit)
}

/// The decoding chain a filter text names.
fn raw_chain(filters: &str) -> Result<Vec<RawFilter>, CompressFailure> {
    let mut chain = Vec::new();
    for f in parse_filters(filters)? {
        chain.push(match f {
            FilterSpec::Delta { distance } => RawFilter::Delta {
                distance: distance as usize,
            },
            FilterSpec::Bcj { kind, start } => RawFilter::Bcj { kind, start },
            FilterSpec::Lzma1(o) => RawFilter::Lzma1 {
                props: Props {
                    lc: o.lc,
                    lp: o.lp,
                    pb: o.pb,
                },
                dict_size: o.dict_size,
            },
            FilterSpec::Lzma2(o) => RawFilter::Lzma2 {
                dict_size: o.dict_size,
            },
        });
    }
    Ok(chain)
}

/// `raw_decompress_to` reading the compressed bytes from `reader` in bounded memory; the second
/// value is the read error, if reading failed.
pub fn raw_decompress_stream<R: std::io::Read>(
    reader: R,
    filters: &str,
    limit: u64,
    memlimit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut src = super::source::ReadSource::new(reader);
    let result = raw_chain(filters)
        .and_then(|chain| super::legacy::raw_decode_from(&mut src, &chain, limit, memlimit, emit));
    (result, src.io_error.take())
}

/// Why a streamed compression stopped.
#[derive(Debug)]
pub enum StreamError {
    Read(std::io::Error),
    Write(std::io::Error),
    /// The input ended before the size it was announced with.
    Shrank,
}

/// Compresses `size` bytes read from `reader` into `writer` as one `.xz` stream at a preset.
/// Memory stays bounded by the dictionary window, not the size. Returns the bytes written.
pub fn compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    preset: u32,
    extreme: bool,
    check: CheckKind,
    mut writer: W,
) -> Result<u64, StreamError> {
    let chain = preset_chain(preset, extreme);
    let mut encoder = xzenc::XzWriter::new(&chain, check, Some(size)).expect("a checked preset");
    let mut piece = vec![0u8; 1 << 20];
    let mut remaining = size;
    let mut written = 0u64;
    while remaining > 0 {
        let want = remaining.min(piece.len() as u64) as usize;
        let mut filled = 0;
        while filled < want {
            match reader.read(&mut piece[filled..want]) {
                Ok(0) => return Err(StreamError::Shrank),
                Ok(count) => filled += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(StreamError::Read(error)),
            }
        }
        remaining -= want as u64;
        encoder.write(&piece[..want]);
        let out = encoder.take();
        writer.write_all(&out).map_err(StreamError::Write)?;
        written += out.len() as u64;
    }
    encoder.finish();
    encoder.trailer();
    let out = encoder.take();
    writer.write_all(&out).map_err(StreamError::Write)?;
    written += out.len() as u64;
    Ok(written)
}

/// Reads exactly `buf.len()` bytes from `reader`.
fn read_exact_piece<R: std::io::Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), StreamError> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(StreamError::Shrank),
            Ok(count) => filled += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(StreamError::Read(error)),
        }
    }
    Ok(())
}

/// Compresses `size` bytes read from `reader` into `writer` as a `.lzma` file at a preset, in
/// pieces: memory stays bounded by the dictionary window, not the size.
pub fn alone_compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    preset: u32,
    extreme: bool,
    mut writer: W,
) -> Result<u64, StreamError> {
    let opts = LzmaOpts::from_preset(preset, extreme).expect("a checked preset");
    let (header, opts) = xzenc::alone_header(&opts, size).expect("a checked preset");
    writer.write_all(&header).map_err(StreamError::Write)?;
    let mut stream = super::lzma2enc::Lzma1Stream::new(&opts, Some(size));
    let mut written = header.len() as u64;
    let mut piece = vec![0u8; 1 << 20];
    let mut remaining = size;
    while remaining > 0 {
        let want = remaining.min(piece.len() as u64) as usize;
        read_exact_piece(&mut reader, &mut piece[..want])?;
        remaining -= want as u64;
        stream.write(&piece[..want]);
        let out = std::mem::take(&mut stream.out);
        writer.write_all(&out).map_err(StreamError::Write)?;
        written += out.len() as u64;
    }
    stream.finish();
    let out = std::mem::take(&mut stream.out);
    writer.write_all(&out).map_err(StreamError::Write)?;
    Ok(written + out.len() as u64)
}

/// Compresses `size` bytes read from `reader` into `writer` through a raw filter chain, in
/// pieces. A chain that is not valid is the inner `Err`.
pub fn raw_compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    filters: &str,
    mut writer: W,
) -> Result<Result<u64, CompressFailure>, StreamError> {
    let chain = match parse_filters(filters) {
        Ok(chain) => chain,
        Err(found) => return Ok(Err(found)),
    };
    let done = xzenc::raw_compress_pieces(
        size,
        &chain,
        &mut |buf| read_exact_piece(&mut reader, buf),
        &mut |bytes| writer.write_all(bytes).map_err(StreamError::Write),
    )?;
    Ok(done.map_err(text_failure))
}

/// Checks a level given to a tar or zip writer: 0 to 9 are xz presets, 10 to 19 the same presets
/// with the extreme flag, and -1 is the default preset 6.
pub fn check_level(level: i64) -> Result<(u32, bool), CompressFailure> {
    match level {
        -1 => Ok((DEFAULT_PRESET, false)),
        0..=9 => Ok((level as u32, false)),
        10..=19 => Ok(((level - 10) as u32, true)),
        other => Err(argument(format!(
            "the xz level must be 0 to 9, or 10 to 19 for the extreme presets, not {other}"
        ))),
    }
}

/// An LZMA stream in the shape zip method 14 holds: a four-byte version and property size, the
/// five property bytes, then LZMA1 data that ends with an end marker.
pub struct ZipLzma {
    stream: super::lzma2enc::Lzma1Stream,
    header: Option<Vec<u8>>,
}

impl ZipLzma {
    pub fn new(level: i64, size_hint: u64) -> Result<ZipLzma, CompressFailure> {
        let (preset, extreme) = check_level(level)?;
        let o = LzmaOpts::from_preset(preset, extreme).expect("a checked preset");
        let o = super::lzma2enc::cap_dict(o, size_hint);
        let mut header = vec![9u8, 4, 5, 0];
        header.push(((o.pb * 5 + o.lp) * 9 + o.lc) as u8);
        header.extend_from_slice(&super::lzma2enc::alone_dict_size(o.dict_size).to_le_bytes());
        Ok(ZipLzma {
            stream: super::lzma2enc::Lzma1Stream::new(&o, Some(size_hint)),
            header: Some(header),
        })
    }

    pub fn write(&mut self, data: &[u8], out: &mut Vec<u8>) {
        if let Some(header) = self.header.take() {
            out.extend_from_slice(&header);
        }
        self.stream.write(data);
        out.append(&mut self.stream.out);
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if let Some(header) = self.header.take() {
            out.extend_from_slice(&header);
        }
        self.stream.finish();
        out.append(&mut self.stream.out);
    }
}

/// Decodes the data of a zip method 14 entry held in `data`: `size` is the declared size when
/// the entry has no end marker.
pub fn zip_lzma_decode(
    data: &[u8],
    size: Option<u64>,
    limit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    zip_lzma_decode_from(&mut SliceSource::new(data), size, limit, emit)
}

/// `zip_lzma_decode` reading the entry from `reader` in bounded memory; the second value is the
/// read error, if reading failed.
pub fn zip_lzma_decode_stream<R: std::io::Read>(
    reader: R,
    size: Option<u64>,
    limit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut src = super::source::ReadSource::new(reader);
    let result = zip_lzma_decode_from(&mut src, size, limit, emit);
    (result, src.io_error.take())
}

fn zip_lzma_decode_from<S: Source>(
    src: &mut S,
    size: Option<u64>,
    limit: u64,
    emit: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> Result<u64, CompressFailure> {
    let corrupt = |why: &str| {
        failure(
            "E_COMPRESS_CORRUPT",
            format!("the LZMA entry is damaged: {why}"),
        )
    };
    let header_error = || {
        failure(
            "E_COMPRESS_TRUNCATED",
            "the LZMA entry ends before its header",
        )
    };
    let head = src.take(4).map_err(|_| header_error())?.to_vec();
    let props_size = usize::from(u16::from_le_bytes([head[2], head[3]]));
    if props_size != 5 {
        return Err(failure(
            "E_COMPRESS_UNSUPPORTED",
            format!("an LZMA entry with {props_size} property bytes (only 5 is defined)"),
        ));
    }
    let props_bytes = src.take(5).map_err(|_| header_error())?.to_vec();
    let props = Props::from_byte(props_bytes[0]).ok_or_else(|| corrupt("bad properties"))?;
    let dict_size = u32::from_le_bytes([
        props_bytes[1],
        props_bytes[2],
        props_bytes[3],
        props_bytes[4],
    ]);
    let dict = (u64::from(dict_size).max(4096) + 15) & !15;
    super::legacy::run_lzma1_from(src, props, dict as usize, size, limit, emit)
}
