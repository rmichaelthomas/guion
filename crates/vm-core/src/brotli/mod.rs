//! Our own Brotli (RFC 7932): a complete decoder with the static dictionary and its 121
//! transforms, and the large-window extension. Everything here is safe Rust.

#![allow(
    clippy::needless_range_loop,
    clippy::type_complexity,
    clippy::too_many_arguments
)]

pub mod decode;
pub mod dict;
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
