//! The generated tables are stored compressed with Guion's own zstd and decoded the first time one is used.
//! The decoder is the one in `guion-vm-core` (`crates/vm-core/src/zstd`), included here by path because
//! `guion-vm-core` depends on this crate; nothing in it is copied or changed.

use std::sync::OnceLock;

#[path = "zstd_decoder.rs"]
#[allow(dead_code, clippy::all)]
mod zstd;

/// A table stored as a zstd frame, decoded once on first use.
pub struct Blob {
    compressed: &'static [u8],
    decoded: OnceLock<Vec<u8>>,
}

impl Blob {
    pub const fn new(compressed: &'static [u8]) -> Blob {
        Blob {
            compressed,
            decoded: OnceLock::new(),
        }
    }

    /// The table's bytes.
    #[inline]
    pub fn get(&self) -> &[u8] {
        self.decoded.get_or_init(|| self.decode())
    }

    #[cold]
    fn decode(&self) -> Vec<u8> {
        unpack(self.compressed)
    }
}

/// The bytes of a table that a generator stored as a zstd frame. Other crates of Guion use this for
/// their own tables, so the browser holds one decoder for all of them.
#[doc(hidden)]
#[inline(never)]
pub fn unpack(frame: &[u8]) -> Vec<u8> {
    zstd::decode::decompress(frame, 1 << 30, None, zstd::decode::DEFAULT_MAX_WINDOW_LOG)
        .expect("a compressed table is valid zstd (the generator wrote it)")
}
