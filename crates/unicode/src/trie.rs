//! Reads the two-stage tables `cargo xtask unicode-data` writes: one byte of value width, 8704 little-endian
//! `u16` block numbers (one per 128 code points), then the unique blocks of 128 little-endian values.

use crate::blob::Blob;

const INDEX_ENTRIES: usize = 0x11_0000 >> 7;
const VALUES: usize = 1 + INDEX_ENTRIES * 2;

#[derive(Clone, Copy)]
pub struct Trie<S: Source = &'static Blob> {
    source: S,
}

/// Where a table's bytes come from: a decoded-on-first-use [`Blob`], or bytes stored as they are (for the
/// tables normalization reads for every character).
pub trait Source: Copy {
    fn bytes(&self) -> &'static [u8];
}

impl Source for &'static Blob {
    #[inline]
    fn bytes(&self) -> &'static [u8] {
        self.get()
    }
}

impl Source for &'static [u8] {
    #[inline]
    fn bytes(&self) -> &'static [u8] {
        self
    }
}

impl<S: Source> Trie<S> {
    pub const fn new(source: S) -> Trie<S> {
        Trie { source }
    }

    #[inline]
    fn bytes(&self) -> &'static [u8] {
        self.source.bytes()
    }

    #[inline]
    fn slot(bytes: &[u8], cp: u32) -> usize {
        let block_at = 1 + ((cp >> 7) as usize) * 2;
        let block = u16::from_le_bytes([bytes[block_at], bytes[block_at + 1]]) as usize;
        (block << 7) | (cp & 127) as usize
    }

    #[inline]
    pub fn get8(&self, cp: u32) -> u8 {
        let bytes = self.bytes();
        bytes[VALUES + Self::slot(bytes, cp)]
    }

    #[inline]
    pub fn get16(&self, cp: u32) -> u16 {
        let bytes = self.bytes();
        let slot = Self::slot(bytes, cp);
        if bytes[0] == 1 {
            return u16::from(bytes[VALUES + slot]);
        }
        let at = VALUES + slot * 2;
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    #[inline]
    pub fn get32(&self, cp: u32) -> u32 {
        let bytes = self.bytes();
        let slot = Self::slot(bytes, cp);
        match bytes[0] {
            1 => u32::from(bytes[VALUES + slot]),
            2 => {
                let at = VALUES + slot * 2;
                u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
            }
            _ => {
                let at = VALUES + slot * 4;
                u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
            }
        }
    }

    #[inline]
    pub fn get64(&self, cp: u32) -> u64 {
        let bytes = self.bytes();
        let slot = Self::slot(bytes, cp);
        match bytes[0] {
            1 => u64::from(bytes[VALUES + slot]),
            2 => {
                let at = VALUES + slot * 2;
                u64::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
            }
            4 => {
                let at = VALUES + slot * 4;
                u64::from(u32::from_le_bytes([
                    bytes[at],
                    bytes[at + 1],
                    bytes[at + 2],
                    bytes[at + 3],
                ]))
            }
            _ => {
                let at = VALUES + slot * 8;
                let mut word = [0u8; 8];
                word.copy_from_slice(&bytes[at..at + 8]);
                u64::from_le_bytes(word)
            }
        }
    }
}

/// A little-endian `u32` at word index `index` of a pool.
#[inline]
pub fn word(pool: &[u8], index: usize) -> u32 {
    let at = index * 4;
    u32::from_le_bytes([pool[at], pool[at + 1], pool[at + 2], pool[at + 3]])
}
