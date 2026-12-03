//! Our own zstd (RFC 8878): a complete decoder and an encoder with every level from 1 to 19,
//! dictionaries and their training, parallel and long-distance modes, and file streaming.
//! Everything here is safe Rust.

pub mod bits;
pub mod decode;
pub mod encode;
pub mod entropy;
pub mod fse;
pub mod huffman;
pub mod xxhash;

pub use decode::{content_size, Dictionary, DEFAULT_MAX_WINDOW_LOG};

use crate::compress::CompressFailure;

/// Decompresses every zstd frame of `data`, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    decode::decompress(data, limit, None, DEFAULT_MAX_WINDOW_LOG)
}

#[doc(hidden)]
pub use decode::decompress_measured;

/// The level `zstd_compress` uses.
pub const DEFAULT_LEVEL: i32 = encode::params::DEFAULT_LEVEL;

/// Compresses `data` as one frame at `level` (1 to 19), with the content size and no checksum.
pub fn compress(data: &[u8], level: i32) -> Vec<u8> {
    encode::compress(
        data,
        &encode::Options {
            level,
            checksum: false,
        },
    )
}
