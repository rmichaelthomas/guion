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
        zstd::decode::decompress(
            self.compressed,
            1 << 30,
            None,
            zstd::decode::DEFAULT_MAX_WINDOW_LOG,
        )
        .expect("the compressed Unicode tables are valid zstd (the generator wrote them)")
    }
}
