//! The generated tables are stored compressed with Guion's own zstd and decoded the first time one is used.

use std::sync::OnceLock;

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
        guion_zstd::unpack(self.compressed)
    }
}
