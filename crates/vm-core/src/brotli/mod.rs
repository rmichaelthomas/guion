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
