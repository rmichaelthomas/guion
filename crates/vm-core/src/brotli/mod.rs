//! Our own Brotli (RFC 7932): a complete decoder with the static dictionary and its 121
//! transforms, and the large-window extension. Everything here is safe Rust.

#![allow(
    clippy::needless_range_loop,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::explicit_counter_loop,
    clippy::needless_late_init,
    clippy::manual_memcpy,
    clippy::large_enum_variant,
    clippy::implicit_saturating_sub,
    clippy::collapsible_if,
    clippy::collapsible_else_if
)]

pub mod decode;
pub mod dict;
#[allow(clippy::excessive_precision)]
mod enc_tables_gen;
pub mod encode;
pub mod huffman;
pub mod prefix;
mod tables_gen;

pub use decode::{DEFAULT_MAX_WINDOW_LOG, LARGE_MAX_WINDOW_LOG};

use crate::compress::CompressFailure;

/// Decompresses one Brotli stream, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    decode::decompress(data, limit, DEFAULT_MAX_WINDOW_LOG)
}

/// Decompresses a stream whose window is up to `1 << max_window_log` bytes (above 24, the
/// large-window extension is accepted).
pub fn decompress_window(
    data: &[u8],
    limit: u64,
    max_window_log: u32,
) -> Result<Vec<u8>, CompressFailure> {
    decode::decompress(data, limit, max_window_log)
}

/// Compresses `data` at `quality` (0 to 11) with a window of `1 << window_log` bytes (10 to 24,
/// or up to 30 for the large-window extension).
pub fn compress(data: &[u8], quality: u32, window_log: u32) -> Vec<u8> {
    encode::stream::compress(data, quality, window_log)
}

/// The default quality of `brotli_compress`.
pub const DEFAULT_QUALITY: u32 = 11;
/// The default window of `brotli_compress`: 4 MiB.
pub const DEFAULT_WINDOW_LOG: u32 = 22;

/// Checks a quality argument: 0 to 11.
pub fn check_quality(quality: i64) -> Result<u32, CompressFailure> {
    if (0..=11).contains(&quality) {
        Ok(quality as u32)
    } else {
        Err(crate::compress::failure(
            "E_COMPRESS_ARGUMENT",
            format!("the Brotli quality must be 0 to 11, not {quality}"),
        ))
    }
}

/// Checks a window argument: 10 to 24, or 25 to 30 for the large-window extension.
pub fn check_window_log(window_log: i64) -> Result<u32, CompressFailure> {
    if (10..=30).contains(&window_log) {
        Ok(window_log as u32)
    } else {
        Err(crate::compress::failure(
            "E_COMPRESS_ARGUMENT",
            format!("the Brotli window must be 10 to 30 bits, not {window_log}"),
        ))
    }
}

/// Why a streamed compression stopped.
#[derive(Debug)]
pub enum StreamError {
    Read(std::io::Error),
    Write(std::io::Error),
    /// The input ended before the size it was announced with.
    Shrank,
}

/// Compresses `size` bytes read from `reader` into `writer` as one stream. The bytes are those
/// `compress` makes of the whole input; memory stays bounded by the window, not the size.
/// Returns the number of bytes written.
pub fn compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    quality: u32,
    window_log: u32,
    mut writer: W,
) -> Result<u64, StreamError> {
    let hint = size.min(1 << 30) as usize;
    let mut encoder = encode::stream::Encoder::new(quality, window_log, hint.max(1));
    // The fast qualities cut blocks at the window size, so feed them whole windows.
    let piece_len = if quality <= 1 {
        1usize << window_log.clamp(10, 24)
    } else {
        1 << 20
    };
    let mut piece = vec![0u8; piece_len.min(hint.max(1))];
    let mut out = Vec::new();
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
        out.clear();
        encoder.write(&piece[..want], &mut out);
        writer.write_all(&out).map_err(StreamError::Write)?;
        written += out.len() as u64;
    }
    out.clear();
    encoder.finish(&mut out);
    writer.write_all(&out).map_err(StreamError::Write)?;
    written += out.len() as u64;
    Ok(written)
}

/// Decompresses the stream read from `reader`, handing the output to `sink` as it is produced
/// and keeping only a window of it. The second value is the reader's own error when reading
/// failed.
pub fn decompress_stream<R: std::io::Read>(
    reader: R,
    limit: u64,
    max_window_log: u32,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    decode::decompress_stream(reader, limit, max_window_log, sink)
}

/// [`decompress_stream`] for data that arrives slowly: everything a sender has flushed is handed
/// over before more is read.
pub fn decompress_arriving<R: std::io::Read>(
    reader: R,
    limit: u64,
    max_window_log: u32,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    decode::decompress_arriving(reader, limit, max_window_log, sink)
}
