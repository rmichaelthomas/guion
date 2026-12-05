//! Reads the two-stage tables `cargo xtask unicode-data` writes: one byte of value width, 8704 little-endian
//! `u16` block numbers (one per 128 code points), then the unique blocks of 128 little-endian values.

const INDEX_ENTRIES: usize = 0x11_0000 >> 7;
const VALUES: usize = 1 + INDEX_ENTRIES * 2;

#[derive(Clone, Copy)]
pub struct Trie {
    bytes: &'static [u8],
}

impl Trie {
    pub const fn new(bytes: &'static [u8]) -> Trie {
        Trie { bytes }
    }

    #[inline]
    fn slot(&self, cp: u32) -> usize {
        let block_at = 1 + ((cp >> 7) as usize) * 2;
        let block = u16::from_le_bytes([self.bytes[block_at], self.bytes[block_at + 1]]) as usize;
        (block << 7) | (cp & 127) as usize
    }

    #[inline]
    pub fn get8(&self, cp: u32) -> u8 {
        self.bytes[VALUES + self.slot(cp)]
    }

    #[inline]
    pub fn get16(&self, cp: u32) -> u16 {
        if self.bytes[0] == 1 {
            return u16::from(self.get8(cp));
        }
        let at = VALUES + self.slot(cp) * 2;
        u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]])
    }

    #[inline]
    pub fn get32(&self, cp: u32) -> u32 {
        match self.bytes[0] {
            1 => u32::from(self.get8(cp)),
            2 => u32::from(self.get16(cp)),
            _ => {
                let at = VALUES + self.slot(cp) * 4;
                u32::from_le_bytes([
                    self.bytes[at],
                    self.bytes[at + 1],
                    self.bytes[at + 2],
                    self.bytes[at + 3],
                ])
            }
        }
    }

    #[inline]
    pub fn get64(&self, cp: u32) -> u64 {
        match self.bytes[0] {
            1 | 2 | 4 => u64::from(self.get32(cp)),
            _ => {
                let at = VALUES + self.slot(cp) * 8;
                let mut word = [0u8; 8];
                word.copy_from_slice(&self.bytes[at..at + 8]);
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
