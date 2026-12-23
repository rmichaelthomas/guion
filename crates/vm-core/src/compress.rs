//! gzip (RFC 1952) and zlib (RFC 1950) over bytes in memory, shared by the native runtime and the
//! browser VM; the codec itself is `crate::deflate`. Every inflate counts the bytes it produces
//! and stops at a ceiling.

use guion_model::BigInt;
use std::fmt;
use std::io::{self, BufRead, Read};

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

thread_local! {
    static CEILING_REACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a decompression on this thread stopped at its ceiling since the last call, which clears
/// it. A run's ceiling is cut by the memory it has left, so a host that reruns work refused for
/// memory asks this as well as the allocation pool.
pub fn take_ceiling_reached() -> bool {
    CEILING_REACHED.with(|reached| reached.replace(false))
}

pub fn limit_failure(limit: u64) -> CompressFailure {
    CEILING_REACHED.with(|reached| reached.set(true));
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

/// Classifies an I/O error met while reading compressed input.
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
    inflate_into(input, crate::deflate::Format::Gzip, sink, limit)
}

/// Inflates one zlib stream of `input` into `sink`. Returns the bytes produced.
pub fn zlib_inflate_into(
    input: &mut dyn BufRead,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    limit: u64,
) -> Result<u64, CompressFailure> {
    inflate_into(input, crate::deflate::Format::Zlib, sink, limit)
}

/// Inflates one raw deflate stream of `input` into `sink`. Returns the bytes produced.
pub fn deflate_inflate_into(
    input: &mut dyn BufRead,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    limit: u64,
) -> Result<u64, CompressFailure> {
    inflate_into(input, crate::deflate::Format::Raw, sink, limit)
}

fn inflate_into(
    input: &mut dyn BufRead,
    format: crate::deflate::Format,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
    limit: u64,
) -> Result<u64, CompressFailure> {
    let mut reader = crate::deflate::InflateReader::new(&mut *input, format, limit);
    let mut total = 0u64;
    while let Some(chunk) = reader.next_chunk()? {
        total += chunk.len() as u64;
        sink(chunk)?;
    }
    Ok(total)
}

/// Compresses `data` as one gzip member at level 6, zlib's default.
pub fn gzip_compress(data: &[u8]) -> Vec<u8> {
    crate::deflate::gzip_compress(data, crate::deflate::DEFAULT_LEVEL)
}

/// Compresses `data` as one zlib stream at level 6, zlib's default.
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    crate::deflate::zlib_compress(data, crate::deflate::DEFAULT_LEVEL)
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
    if gzip {
        crate::deflate::inflate_gzip(data, limit)
    } else {
        crate::deflate::inflate_zlib(data, limit)
    }
}

/// Compresses `data` as one zstd frame at level 3, the default.
pub fn zstd_compress(data: &[u8]) -> Vec<u8> {
    crate::zstd::compress(data, crate::zstd::DEFAULT_LEVEL)
}

/// Decompresses every zstd frame of `data`, concatenated, producing at most `limit` bytes.
/// Skippable frames are skipped; bytes after the last frame that begin no frame are
/// `E_COMPRESS_TRAILING_DATA`.
pub fn zstd_decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    crate::zstd::decompress(data, limit)
}

/// An entry name made relative to the extraction directory, or an error naming the problem.
pub fn safe_relative(
    name: &str,
    what: &str,
    code: &'static str,
) -> Result<Vec<String>, CompressFailure> {
    if name.starts_with('/') || name.starts_with('\\') {
        return Err(failure(
            code,
            format!("{what} `{name}` is an absolute path"),
        ));
    }
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(failure(
                    code,
                    format!("{what} `{name}` climbs out of the destination with `..`"),
                ));
            }
            other if other.contains('\\') || other.contains('\0') || other.ends_with(':') => {
                return Err(failure(
                    code,
                    format!("{what} `{name}` has a component that is not a plain name"),
                ));
            }
            other => parts.push(other.to_owned()),
        }
    }
    Ok(parts)
}

/// A link target that stays below the destination whatever else is extracted: relative, and
/// with no `..` component at all (so a chain of links cannot climb out).
pub fn safe_link_target(
    target: &str,
    name: &str,
    code: &'static str,
) -> Result<Vec<String>, CompressFailure> {
    if target.is_empty() {
        return Err(failure(code, format!("link `{name}` has an empty target")));
    }
    if target.starts_with('/') {
        return Err(failure(
            code,
            format!("link `{name}` points at the absolute path `{target}`"),
        ));
    }
    if target.split('/').any(|part| part == "..") {
        return Err(failure(
            code,
            format!("link `{name}` points at `{target}`, which climbs with `..`"),
        ));
    }
    safe_relative(target, "link target", code)
}

#[cfg(test)]
mod zstd_header_tests {
    use super::*;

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
