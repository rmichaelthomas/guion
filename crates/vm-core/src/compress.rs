//! gzip (RFC 1952) and zlib (RFC 1950) over bytes in memory, shared by the native runtime and the
//! browser VM. Every inflate counts the bytes it produces and stops at a ceiling.

use flate2::bufread::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};
use flate2::Compression;
use guion_model::BigInt;
use std::fmt;
use std::io::{self, BufRead, Read, Write};

pub const CHUNK: usize = 64 * 1024;

/// A typed failure of a compression or tar operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressFailure {
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for CompressFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CompressFailure {}

pub fn failure(code: &'static str, message: impl Into<String>) -> CompressFailure {
    CompressFailure {
        code,
        message: message.into(),
    }
}

pub fn limit_failure(limit: u64) -> CompressFailure {
    failure(
        "E_COMPRESS_LIMIT",
        format!("decompressed output would exceed the ceiling of {limit} bytes"),
    )
}

/// Finds a [`CompressFailure`] in an I/O error or anything it wraps.
pub fn failure_in(error: &io::Error) -> Option<CompressFailure> {
    let mut current: Option<&(dyn std::error::Error + 'static)> =
        error.get_ref().map(|inner| inner as _);
    while let Some(candidate) = current {
        if let Some(found) = candidate.downcast_ref::<CompressFailure>() {
            return Some(found.clone());
        }
        // `io::Error::source` skips its own payload, so look inside nested I/O errors directly.
        current = match candidate.downcast_ref::<io::Error>() {
            Some(inner) => inner.get_ref().map(|payload| payload as _),
            None => candidate.source(),
        };
    }
    None
}

/// Classifies an error from a flate2 decoder.
pub fn inflate_failure(error: &io::Error, what: &str) -> CompressFailure {
    if let Some(found) = failure_in(error) {
        return found;
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => failure(
            "E_COMPRESS_TRUNCATED",
            format!("the {what} data ends before the stream is complete"),
        ),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => failure(
            "E_COMPRESS_CORRUPT",
            format!("the {what} data is not valid: {error}"),
        ),
        _ => failure(
            "E_COMPRESS_CORRUPT",
            format!("the {what} data could not be read: {error}"),
        ),
    }
}

/// Copies `reader` into `sink` in chunks, counting the bytes and failing at `limit`.
pub fn copy_bounded(
    reader: &mut dyn Read,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    total: &mut u64,
    limit: u64,
    what: &str,
) -> Result<(), CompressFailure> {
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(inflate_failure(&error, what)),
        };
        if total.saturating_add(count as u64) > limit {
            return Err(limit_failure(limit));
        }
        *total += count as u64;
        sink(&chunk[..count])?;
    }
}

/// Inflates every gzip member of `input` into `sink`. Returns the bytes produced.
pub fn gunzip_into(
    input: &mut dyn BufRead,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    limit: u64,
) -> Result<u64, CompressFailure> {
    let mut total = 0u64;
    let mut members = 0u64;
    loop {
        let buffered = input
            .fill_buf()
            .map_err(|error| inflate_failure(&error, "gzip"))?;
        if buffered.is_empty() {
            if members == 0 {
                return Err(failure(
                    "E_COMPRESS_TRUNCATED",
                    "the gzip data is empty: a gzip stream has at least a header",
                ));
            }
            return Ok(total);
        }
        if members > 0 && (buffered[0] != 0x1f || (buffered.len() > 1 && buffered[1] != 0x8b)) {
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                format!(
                    "data follows the last gzip member and is not another member (after {members} member{})",
                    if members == 1 { "" } else { "s" }
                ),
            ));
        }
        let mut decoder = GzDecoder::new(&mut *input);
        copy_bounded(&mut decoder, sink, &mut total, limit, "gzip")?;
        members += 1;
    }
}

/// Inflates one zlib stream of `input` into `sink`. Returns the bytes produced.
pub fn zlib_inflate_into(
    input: &mut dyn BufRead,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    limit: u64,
) -> Result<u64, CompressFailure> {
    let mut total = 0u64;
    if input
        .fill_buf()
        .map_err(|error| inflate_failure(&error, "zlib"))?
        .is_empty()
    {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the zlib data is empty: a zlib stream has at least a header",
        ));
    }
    {
        let mut decoder = ZlibDecoder::new(&mut *input);
        copy_bounded(&mut decoder, sink, &mut total, limit, "zlib")?;
    }
    if !input
        .fill_buf()
        .map_err(|error| inflate_failure(&error, "zlib"))?
        .is_empty()
    {
        return Err(failure(
            "E_COMPRESS_TRAILING_DATA",
            "data follows the end of the zlib stream",
        ));
    }
    Ok(total)
}

pub fn gzip_compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .expect("writing to a Vec cannot fail");
    encoder.finish().expect("writing to a Vec cannot fail")
}

pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .expect("writing to a Vec cannot fail");
    encoder.finish().expect("writing to a Vec cannot fail")
}

/// The ceiling for an in-memory inflate: the caller's `max_output`, never above `ceiling`.
pub fn effective_limit(max_output: &BigInt, ceiling: u64) -> Result<u64, CompressFailure> {
    if max_output.is_negative() {
        return Err(failure(
            "E_COMPRESS_ARGUMENT",
            "max_output must not be negative",
        ));
    }
    let asked = max_output.to_usize().map_or(u64::MAX, |value| value as u64);
    Ok(asked.min(ceiling))
}

pub fn inflate_bytes(
    gzip: bool,
    data: &[u8],
    max_output: &BigInt,
    ceiling: u64,
) -> Result<Vec<u8>, CompressFailure> {
    let limit = effective_limit(max_output, ceiling)?;
    let mut output = Vec::new();
    let mut sink = |chunk: &[u8]| {
        output.extend_from_slice(chunk);
        Ok(())
    };
    let mut input = data;
    if gzip {
        gunzip_into(&mut input, &mut sink, limit)?;
    } else {
        zlib_inflate_into(&mut input, &mut sink, limit)?;
    }
    Ok(output)
}

/// Compresses `data` as one zstd frame at the encoder's fastest level (about zstd level 1).
/// ruzstd 0.9.1 implements only `Uncompressed` and `Fastest`: its `Default` (zstd level 3),
/// `Better` and `Best` levels panic with `unimplemented!()`, so `Fastest` is the best it has.
pub fn zstd_compress(data: &[u8]) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest)
}

const ZSTD_MAGIC: u32 = 0xFD2F_B528;

/// Classifies a failure from the zstd decoder: a read that ran out of input is truncation,
/// anything else is corruption.
fn zstd_failure(error: &(dyn std::error::Error + 'static)) -> CompressFailure {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(candidate) = current {
        if let Some(io_error) = candidate.downcast_ref::<io::Error>() {
            if io_error.kind() == io::ErrorKind::UnexpectedEof {
                return failure(
                    "E_COMPRESS_TRUNCATED",
                    "the zstd data ends before the frame is complete",
                );
            }
            // `io::Error` hides the error it wraps from `source`; look inside it.
            if let Some(inner) = io_error.get_ref() {
                current = Some(inner);
                continue;
            }
        }
        current = candidate.source();
    }
    failure(
        "E_COMPRESS_CORRUPT",
        format!("the zstd data is not valid: {error}"),
    )
}

/// The content size a zstd frame's header declares, if it declares one.
fn zstd_content_size(frame: &[u8]) -> Option<u64> {
    let descriptor = *frame.get(4)?;
    let single_segment = descriptor & 0x20 != 0;
    let size_field = descriptor >> 6;
    let dictionary = match descriptor & 3 {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let at = 5 + usize::from(!single_segment) + dictionary;
    let bytes = frame.get(at..)?;
    match size_field {
        0 if single_segment => Some(u64::from(*bytes.first()?)),
        0 => None,
        1 => Some(u64::from(u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?)) + 256),
        2 => Some(u64::from(u32::from_le_bytes(
            bytes.get(..4)?.try_into().ok()?,
        ))),
        _ => Some(u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?)),
    }
}

/// Decompresses every zstd frame of `data`, concatenated, producing at most `limit` bytes.
/// Skippable frames are skipped; bytes after the last frame that begin no frame are
/// `E_COMPRESS_TRAILING_DATA`.
pub fn zstd_decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the zstd data is empty: a frame has at least a header",
        ));
    }
    let mut rest: &[u8] = data;
    let mut output: Vec<u8> = Vec::new();
    let mut frames = 0u64;
    while !rest.is_empty() {
        let Some(magic) = rest.get(..4) else {
            return Err(if frames == 0 {
                failure(
                    "E_COMPRESS_TRUNCATED",
                    "the zstd data ends inside the first frame's magic number",
                )
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "data follows the last zstd frame and is not another frame",
                )
            });
        };
        let magic = u32::from_le_bytes([magic[0], magic[1], magic[2], magic[3]]);
        if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
            let size = rest.get(4..8).ok_or_else(|| {
                failure(
                    "E_COMPRESS_TRUNCATED",
                    "the zstd data ends inside a skippable frame header",
                )
            })?;
            let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
            rest = rest.get(8usize.saturating_add(size)..).ok_or_else(|| {
                failure(
                    "E_COMPRESS_TRUNCATED",
                    "the zstd data ends inside a skippable frame",
                )
            })?;
            continue;
        }
        if magic != ZSTD_MAGIC {
            return Err(if frames == 0 {
                failure(
                    "E_COMPRESS_CORRUPT",
                    "the data does not begin with a zstd frame",
                )
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "data follows the last zstd frame and is not another frame",
                )
            });
        }
        let mut decoder =
            ruzstd::decoding::StreamingDecoder::new(rest).map_err(|error| zstd_failure(&error))?;
        // One byte past the limit tells an over-limit frame from one that fits exactly.
        let room = limit.saturating_add(1).saturating_sub(output.len() as u64);
        // A frame that declares its content size is read into one allocation. The size is a hint
        // only: a header that lies costs nothing but the reservation, which is capped by `room`
        // and skipped if the allocator refuses it.
        if let Some(size) = zstd_content_size(rest) {
            let _ = output.try_reserve_exact(size.min(room) as usize);
        }
        io::Read::read_to_end(&mut io::Read::take(&mut decoder, room), &mut output)
            .map_err(|error| zstd_failure(&error))?;
        if output.len() as u64 > limit {
            return Err(limit_failure(limit));
        }
        // The decoder reads a frame's content checksum but does not compare it.
        let (remaining, frame) = decoder.into_parts();
        if let Some(expected) = frame.get_checksum_from_data() {
            if frame.get_calculated_checksum() != Some(expected) {
                return Err(failure(
                    "E_COMPRESS_CORRUPT",
                    "the zstd frame failed its content checksum",
                ));
            }
        }
        rest = remaining;
        frames += 1;
    }
    Ok(output)
}

#[cfg(test)]
mod zstd_header_tests {
    use super::*;

    #[test]
    fn content_size_is_read_from_each_header_shape() {
        // Single segment, one-byte size (FCS flag 0), no dictionary.
        assert_eq!(
            zstd_content_size(&[0x28, 0xB5, 0x2F, 0xFD, 0x20, 200]),
            Some(200)
        );
        // Window descriptor, two-byte size (flag 1): the stored value plus 256.
        assert_eq!(
            zstd_content_size(&[0x28, 0xB5, 0x2F, 0xFD, 0x40, 0x58, 4, 0]),
            Some(260)
        );
        // Four-byte size (flag 2) with a one-byte dictionary id.
        assert_eq!(
            zstd_content_size(&[0x28, 0xB5, 0x2F, 0xFD, 0x81, 0x58, 7, 1, 0, 0, 0]),
            Some(1)
        );
        // No size declared, and a header cut short.
        assert_eq!(
            zstd_content_size(&[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58]),
            None
        );
        assert_eq!(
            zstd_content_size(&[0x28, 0xB5, 0x2F, 0xFD, 0xC0, 0x58, 1]),
            None
        );
    }

    #[test]
    fn a_frame_that_lies_about_its_size_still_decodes_or_fails_cleanly() {
        let data = vec![7u8; 5000];
        let mut frame = zstd_compress(&data);
        assert_eq!(zstd_decompress(&frame, u64::MAX).unwrap(), data);
        // A header claiming far more than the frame holds must not allocate that much.
        frame[4] |= 0x80;
        let _ = zstd_decompress(&frame, 1 << 20);
    }
}
