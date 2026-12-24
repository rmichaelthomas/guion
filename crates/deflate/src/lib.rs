//! Our own deflate (RFC 1951) with the zlib (RFC 1950) and gzip (RFC 1952) frames: a decoder
//! for stored, fixed and dynamic blocks with Adler-32 and CRC-32 checks, and an encoder for
//! levels 0 to 9 on zlib's strategy. Everything here is safe Rust, with no outside library, and
//! the same code serves `std:compress`, HTTP bodies, Parquet pages and zip archives.

#![allow(
    clippy::needless_range_loop,
    clippy::manual_memcpy,
    clippy::too_many_arguments,
    clippy::type_complexity
)]

pub mod crc;
mod encode;
mod failure;
pub mod frame;
mod inflate;
pub mod reader;
mod tables;

pub use crc::{adler32, adler32_update, crc32, crc32_update};
pub use failure::{
    failure, failure_in, inflate_failure, limit_failure, take_ceiling_reached, CompressFailure,
};
pub use frame::Format;
pub use reader::InflateReader;

use encode::Deflater;
use inflate::{Inflater, Status, OUT_SLACK};

/// The level `gzip_compress` and `zlib_compress` use: zlib's default.
pub const DEFAULT_LEVEL: u32 = 6;

/// Checks a level argument: 0 to 9, or -1 for the default.
pub fn check_level(level: i64) -> Result<u32, CompressFailure> {
    if level == -1 {
        return Ok(DEFAULT_LEVEL);
    }
    if (0..=9).contains(&level) {
        Ok(level as u32)
    } else {
        Err(failure(
            "E_COMPRESS_ARGUMENT",
            format!("the deflate level must be 0 to 9, not {level}"),
        ))
    }
}

/// A streaming compressor: feed it input with [`Encoder::write`], take what it has produced
/// from `out`, and end the stream with [`Encoder::finish`].
pub struct Encoder {
    deflater: Deflater,
    format: Format,
    crc: u32,
    adler: u32,
    total: u64,
}

impl Encoder {
    pub fn new(level: u32, format: Format) -> Encoder {
        let mut deflater = Deflater::new(level);
        match format {
            Format::Raw => {}
            Format::Zlib => deflater
                .out
                .extend_from_slice(&frame::zlib_header(level as usize)),
            Format::Gzip => deflater
                .out
                .extend_from_slice(&frame::gzip_header(level as usize)),
        }
        Encoder {
            deflater,
            format,
            crc: 0,
            adler: 1,
            total: 0,
        }
    }

    /// A zlib or raw encoder whose window starts with `dictionary` (zlib's `zdict`). A zlib
    /// stream names the dictionary: the FDICT flag and the dictionary's Adler-32 follow the header.
    pub fn with_dictionary(level: u32, format: Format, dictionary: &[u8]) -> Encoder {
        let mut deflater = Deflater::new(level);
        if format == Format::Zlib {
            deflater
                .out
                .extend_from_slice(&frame::zlib_header_flags(level as usize, true));
            deflater
                .out
                .extend_from_slice(&adler32(dictionary).to_be_bytes());
        }
        deflater.set_dictionary(dictionary);
        Encoder {
            deflater,
            format,
            crc: 0,
            adler: 1,
            total: 0,
        }
    }

    pub fn write(&mut self, data: &[u8]) {
        match self.format {
            Format::Raw => {}
            Format::Zlib => self.adler = adler32_update(self.adler, data),
            Format::Gzip => self.crc = crc32_update(self.crc, data),
        }
        self.total += data.len() as u64;
        self.deflater.write(data);
    }

    pub fn finish(&mut self) {
        self.deflater.finish();
        match self.format {
            Format::Raw => {}
            Format::Zlib => self
                .deflater
                .out
                .extend_from_slice(&self.adler.to_be_bytes()),
            Format::Gzip => {
                self.deflater.out.extend_from_slice(&self.crc.to_le_bytes());
                self.deflater
                    .out
                    .extend_from_slice(&(self.total as u32).to_le_bytes());
            }
        }
    }

    /// The compressed bytes produced and not yet taken.
    pub fn out(&mut self) -> &mut Vec<u8> {
        &mut self.deflater.out
    }
}

/// A `Write` that compresses what is written to it and passes the result on to `inner`.
pub struct EncodeWriter<W: std::io::Write> {
    encoder: Encoder,
    inner: W,
}

impl<W: std::io::Write> EncodeWriter<W> {
    pub fn new(inner: W, level: u32, format: Format) -> EncodeWriter<W> {
        EncodeWriter {
            encoder: Encoder::new(level, format),
            inner,
        }
    }

    fn drain(&mut self) -> std::io::Result<()> {
        let out = self.encoder.out();
        if !out.is_empty() {
            self.inner.write_all(out)?;
            out.clear();
        }
        Ok(())
    }

    /// Ends the stream and returns the writer it went to.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.encoder.finish();
        self.drain()?;
        Ok(self.inner)
    }
}

impl<W: std::io::Write> std::io::Write for EncodeWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.encoder.write(buf);
        self.drain()?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Compresses `data` in one call.
pub fn compress(data: &[u8], level: u32, format: Format) -> Vec<u8> {
    let mut encoder = Encoder::new(level, format);
    encoder.out().reserve(data.len() / 2 + 64);
    encoder.write(data);
    encoder.finish();
    std::mem::take(encoder.out())
}

/// Compresses with a preset dictionary: a zlib stream (`Format::Zlib`) or a raw one.
pub fn compress_with_dictionary(
    data: &[u8],
    level: u32,
    format: Format,
    dictionary: &[u8],
) -> Vec<u8> {
    let mut encoder = Encoder::with_dictionary(level, format, dictionary);
    encoder.write(data);
    encoder.finish();
    std::mem::take(encoder.out())
}

pub fn deflate_compress(data: &[u8], level: u32) -> Vec<u8> {
    compress(data, level, Format::Raw)
}

pub fn zlib_compress(data: &[u8], level: u32) -> Vec<u8> {
    compress(data, level, Format::Zlib)
}

pub fn gzip_compress(data: &[u8], level: u32) -> Vec<u8> {
    compress(data, level, Format::Gzip)
}

fn convert(error: inflate::InflateError, what: &str) -> CompressFailure {
    match error {
        inflate::InflateError::Truncated => frame::truncated(what),
        inflate::InflateError::Corrupt(why) => frame::corrupt(what, why),
    }
}

/// Inflates one deflate stream from the start of `data`, appending to `inf.out`; returns how
/// many bytes of `data` it used. `limit` bounds the total output.
fn inflate_stream(
    inf: &mut Inflater,
    data: &[u8],
    limit: u64,
    what: &str,
) -> Result<usize, CompressFailure> {
    let max_len = usize::try_from(limit)
        .unwrap_or(usize::MAX)
        .saturating_add(OUT_SLACK + 1);
    let mut pos = 0;
    loop {
        let (used, status) = inf
            .decode(&data[pos..], true)
            .map_err(|error| convert(error, what))?;
        pos += used;
        match status {
            Status::End => {
                if inf.op as u64 > limit {
                    return Err(limit_failure(limit));
                }
                return Ok(pos);
            }
            Status::OutputFull => {
                if inf.op as u64 > limit {
                    return Err(limit_failure(limit));
                }
                let target = (inf.out.len() * 2).max(1 << 16).min(max_len);
                if target <= inf.out.len() {
                    return Err(limit_failure(limit));
                }
                inf.reserve_to(target);
            }
            Status::NeedInput => return Err(frame::truncated(what)),
        }
    }
}

fn initial_size(hint: Option<usize>, input_len: usize, limit: u64) -> usize {
    let cap = usize::try_from(limit)
        .unwrap_or(usize::MAX)
        .saturating_add(OUT_SLACK + 1);
    let guess = match hint {
        // A deflate stream cannot expand more than 1032 to 1.
        Some(size) if size <= input_len.saturating_mul(1032) => size.saturating_add(OUT_SLACK + 1),
        _ => input_len.saturating_mul(4).max(1 << 16),
    };
    guess.min(cap).max(OUT_SLACK + 1)
}

/// Inflates a raw deflate stream; bytes after it are `E_COMPRESS_TRAILING_DATA`.
pub fn inflate_raw(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the deflate data is empty: a deflate stream has at least one block",
        ));
    }
    let mut inf = Inflater::new();
    inf.reserve_to(initial_size(None, data.len(), limit));
    let used = inflate_stream(&mut inf, data, limit, "deflate")?;
    if used != data.len() {
        return Err(failure(
            "E_COMPRESS_TRAILING_DATA",
            "data follows the end of the deflate stream",
        ));
    }
    inf.out.truncate(inf.op);
    Ok(inf.out)
}

/// Inflates one zlib stream; bytes after it are `E_COMPRESS_TRAILING_DATA`.
pub fn inflate_zlib(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the zlib data is empty: a zlib stream has at least a header",
        ));
    }
    let header = match frame::parse_zlib_header(data)? {
        Some(n) => n,
        None => return Err(frame::truncated("zlib")),
    };
    let mut inf = Inflater::new();
    inf.reserve_to(initial_size(None, data.len(), limit));
    let used = inflate_stream(&mut inf, &data[header..], limit, "zlib")?;
    let end = header + used;
    if data.len() < end + 4 {
        return Err(frame::truncated("zlib"));
    }
    let expected = u32::from_be_bytes([data[end], data[end + 1], data[end + 2], data[end + 3]]);
    if adler32(&inf.out[..inf.op]) != expected {
        return Err(frame::corrupt("zlib", "incorrect data check"));
    }
    if data.len() != end + 4 {
        return Err(failure(
            "E_COMPRESS_TRAILING_DATA",
            "data follows the end of the zlib stream",
        ));
    }
    inf.out.truncate(inf.op);
    Ok(inf.out)
}

/// Starts an inflater whose window holds the last 32 KiB of `dictionary`; its bytes are not output.
fn inflater_with_dictionary(dictionary: &[u8], size: usize) -> (Inflater, usize) {
    let dictionary = if dictionary.len() > 32768 {
        &dictionary[dictionary.len() - 32768..]
    } else {
        dictionary
    };
    let mut inf = Inflater::new();
    inf.reserve_to(dictionary.len() + size);
    inf.out[..dictionary.len()].copy_from_slice(dictionary);
    inf.op = dictionary.len();
    (inf, dictionary.len())
}

fn dictionary_limit(error: CompressFailure, limit: u64) -> CompressFailure {
    if error.code == "E_COMPRESS_LIMIT" {
        limit_failure(limit)
    } else {
        error
    }
}

/// Inflates a raw deflate stream that was made with a preset dictionary.
pub fn inflate_raw_with_dictionary(
    data: &[u8],
    limit: u64,
    dictionary: &[u8],
) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the deflate data is empty: a deflate stream has at least one block",
        ));
    }
    let (mut inf, skip) =
        inflater_with_dictionary(dictionary, initial_size(None, data.len(), limit));
    let used = inflate_stream(&mut inf, data, limit.saturating_add(skip as u64), "deflate")
        .map_err(|error| dictionary_limit(error, limit))?;
    if used != data.len() {
        return Err(failure(
            "E_COMPRESS_TRAILING_DATA",
            "data follows the end of the deflate stream",
        ));
    }
    inf.out.truncate(inf.op);
    inf.out.drain(..skip);
    Ok(inf.out)
}

/// Inflates one zlib stream with a preset dictionary. A stream that names a dictionary must be
/// read with the one whose Adler-32 it names (`E_COMPRESS_CORRUPT` otherwise); a stream that
/// names none is read as usual and the dictionary is not used, as zlib does.
pub fn inflate_zlib_with_dictionary(
    data: &[u8],
    limit: u64,
    dictionary: &[u8],
) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the zlib data is empty: a zlib stream has at least a header",
        ));
    }
    let (header, wanted) = match frame::parse_zlib_header_dict(data)? {
        Some(found) => found,
        None => return Err(frame::truncated("zlib")),
    };
    let (mut inf, skip) = match wanted {
        Some(id) => {
            let have = adler32(dictionary);
            if id != have {
                return Err(frame::corrupt(
                    "zlib",
                    &format!(
                        "the stream needs the dictionary with Adler-32 {id:#010x}, not {have:#010x}"
                    ),
                ));
            }
            inflater_with_dictionary(dictionary, initial_size(None, data.len(), limit))
        }
        None => inflater_with_dictionary(&[], initial_size(None, data.len(), limit)),
    };
    let used = inflate_stream(
        &mut inf,
        &data[header..],
        limit.saturating_add(skip as u64),
        "zlib",
    )
    .map_err(|error| dictionary_limit(error, limit))?;
    let end = header + used;
    if data.len() < end + 4 {
        return Err(frame::truncated("zlib"));
    }
    let expected = u32::from_be_bytes([data[end], data[end + 1], data[end + 2], data[end + 3]]);
    if adler32(&inf.out[skip..inf.op]) != expected {
        return Err(frame::corrupt("zlib", "incorrect data check"));
    }
    if data.len() != end + 4 {
        return Err(failure(
            "E_COMPRESS_TRAILING_DATA",
            "data follows the end of the zlib stream",
        ));
    }
    inf.out.truncate(inf.op);
    inf.out.drain(..skip);
    Ok(inf.out)
}

/// Inflates every gzip member of `data`, concatenated; bytes after the last member that do not
/// begin another are `E_COMPRESS_TRAILING_DATA`.
pub fn inflate_gzip(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the gzip data is empty: a gzip stream has at least a header",
        ));
    }
    let hint = if data.len() >= 18 {
        let tail = &data[data.len() - 4..];
        Some(u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]) as usize)
    } else {
        None
    };
    let mut inf = Inflater::new();
    inf.reserve_to(initial_size(hint, data.len(), limit));
    let mut pos = 0;
    let mut members = 0u64;
    loop {
        if pos >= data.len() {
            break;
        }
        if members > 0 && (data[pos] != 0x1f || (data.len() > pos + 1 && data[pos + 1] != 0x8b)) {
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                format!(
                    "data follows the last gzip member and is not another member (after {members} member{})",
                    if members == 1 { "" } else { "s" }
                ),
            ));
        }
        let header = match frame::parse_gzip_header(&data[pos..])? {
            Some(n) => n,
            None => return Err(frame::truncated("gzip")),
        };
        pos += header;
        let start = inf.op;
        inf.restart();
        let used = inflate_stream(&mut inf, &data[pos..], limit, "gzip")?;
        pos += used;
        if data.len() < pos + 8 {
            return Err(frame::truncated("gzip"));
        }
        let crc = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]);
        pos += 8;
        let produced = &inf.out[start..inf.op];
        if crc32(produced) != crc {
            return Err(frame::corrupt("gzip", "incorrect data check"));
        }
        if produced.len() as u32 != size {
            return Err(frame::corrupt("gzip", "incorrect length check"));
        }
        members += 1;
    }
    inf.out.truncate(inf.op);
    Ok(inf.out)
}

/// Inflates what it can of a zlib stream (or a raw deflate stream without the header), ignoring
/// the checksum, a cut-off end and bytes after it: for readers of damaged files. The flag is true
/// when the output would pass `limit`.
pub fn inflate_lenient(data: &[u8], limit: u64) -> (Vec<u8>, bool) {
    let header = match frame::parse_zlib_header(data) {
        Ok(Some(n)) => n,
        _ => 0,
    };
    let mut inf = Inflater::new();
    inf.reserve_to(initial_size(None, data.len(), limit));
    let over = matches!(
        inflate_stream(&mut inf, &data[header..], limit, "zlib"),
        Err(error) if error.code == "E_COMPRESS_LIMIT"
    );
    inf.out.truncate(inf.op);
    (inf.out, over)
}

/// Inflates in memory in the given format.
pub fn inflate(data: &[u8], format: Format, limit: u64) -> Result<Vec<u8>, CompressFailure> {
    match format {
        Format::Raw => inflate_raw(data, limit),
        Format::Zlib => inflate_zlib(data, limit),
        Format::Gzip => inflate_gzip(data, limit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed;
        let words = [
            "alpha", "beta", "gamma", "delta", "epsilon", ",", "\n", "1234567",
        ];
        let mut data = Vec::new();
        while data.len() < len {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            if (state >> 24).is_multiple_of(5) {
                data.push((state >> 16) as u8);
            } else {
                data.extend_from_slice(words[((state >> 20) % 8) as usize].as_bytes());
            }
        }
        data.truncate(len);
        data
    }

    #[test]
    fn every_level_round_trips_in_every_format() {
        for len in [0usize, 1, 2, 3, 100, 1000, 40_000, 70_000, 300_000] {
            let data = sample(len, len as u32 + 7);
            for level in 0..=9 {
                for format in [Format::Raw, Format::Zlib, Format::Gzip] {
                    let packed = compress(&data, level, format);
                    let back = inflate(&packed, format, u64::MAX).unwrap();
                    assert_eq!(back, data, "level {level} {format:?} len {len}");
                }
            }
        }
    }

    #[test]
    fn streamed_writes_match_one_call() {
        let data = sample(200_000, 3);
        for level in [0, 1, 6, 9] {
            let whole = compress(&data, level, Format::Gzip);
            let mut encoder = Encoder::new(level, Format::Gzip);
            for piece in data.chunks(7919) {
                encoder.write(piece);
            }
            encoder.finish();
            assert_eq!(std::mem::take(encoder.out()), whole, "level {level}");
        }
    }

    #[test]
    fn the_limit_is_exact() {
        let data = vec![7u8; 100_000];
        let packed = compress(&data, 6, Format::Gzip);
        assert_eq!(
            inflate(&packed, Format::Gzip, 100_000).unwrap().len(),
            100_000
        );
        let error = inflate(&packed, Format::Gzip, 99_999).unwrap_err();
        assert_eq!(error.code, "E_COMPRESS_LIMIT");
    }

    #[test]
    fn dictionaries_round_trip_and_name_themselves() {
        let dictionary = sample(50_000, 11);
        let data = [&dictionary[10_000..30_000], &sample(30_000, 5)[..]].concat();
        for level in 0..=9 {
            for format in [Format::Zlib, Format::Raw] {
                let packed = compress_with_dictionary(&data, level, format, &dictionary);
                let back = match format {
                    Format::Zlib => inflate_zlib_with_dictionary(&packed, 1 << 20, &dictionary),
                    _ => inflate_raw_with_dictionary(&packed, 1 << 20, &dictionary),
                };
                assert_eq!(back.unwrap(), data, "level {level}");
                if format == Format::Zlib {
                    assert_eq!(packed[1] & 0x20, 0x20);
                    assert_eq!(packed[2..6], adler32(&dictionary).to_be_bytes());
                    assert!(inflate_zlib(&packed, 1 << 20).is_err());
                    let wrong = inflate_zlib_with_dictionary(&packed, 1 << 20, b"another");
                    assert_eq!(wrong.unwrap_err().code, "E_COMPRESS_CORRUPT");
                }
            }
        }
        let packed = compress_with_dictionary(&data, 6, Format::Zlib, &dictionary);
        let error = inflate_zlib_with_dictionary(&packed, 100, &dictionary).unwrap_err();
        assert_eq!(error.code, "E_COMPRESS_LIMIT");
        let error = inflate_zlib_with_dictionary(&packed[..5], 100, &dictionary).unwrap_err();
        assert_eq!(error.code, "E_COMPRESS_TRUNCATED");
    }
}
