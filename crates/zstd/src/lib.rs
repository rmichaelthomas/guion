//! The reading half of Guion's own zstd (RFC 8878), and the bit, entropy and hash routines the
//! encoder in `guion-vm-core` shares with it. Everything here is safe Rust.
//!
//! It is a crate of its own so that every user in one program shares one decoder: `guion-vm-core`,
//! and the crates that store their tables compressed.

#![forbid(unsafe_code)]

/// The failure type of Guion's compression formats.
mod compress {
    pub use guion_deflate::{failure, limit_failure, CompressFailure};
}

pub mod bits;
pub mod decode;
pub mod entropy;
pub mod fse;
pub mod huffman;
pub mod xxhash;

/// The bytes of a table that a generator stored as a zstd frame. Panics on a damaged frame: the
/// frames are built into the program, never given to it.
#[inline(never)]
pub fn unpack(frame: &[u8]) -> Vec<u8> {
    decode::decompress(frame, 1 << 30, None, decode::DEFAULT_MAX_WINDOW_LOG)
        .expect("a compressed table is valid zstd (the generator wrote it)")
}
