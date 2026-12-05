//! Two-stage lookup tables over all code points, written as bytes `guion-unicode` reads in place.
//!
//! Layout (see `crates/unicode/src/trie.rs`): one byte of value width (1, 2, 4 or 8), then 8704
//! little-endian `u16` block numbers (one per 128 code points), then the unique blocks of 128 values each,
//! little-endian.

use std::collections::HashMap;

pub const CODE_POINTS: usize = 0x11_0000;
pub const BLOCK: usize = 128;

/// A value per code point.
pub struct Table {
    pub values: Vec<u64>,
}

impl Table {
    pub fn new(default: u64) -> Table {
        Table {
            values: vec![default; CODE_POINTS],
        }
    }

    pub fn set_range(&mut self, low: u32, high: u32, value: u64) {
        for cp in low..=high {
            self.values[cp as usize] = value;
        }
    }

    pub fn get(&self, cp: u32) -> u64 {
        self.values[cp as usize]
    }

    /// Writes the table with the narrowest width that holds every value (at least `min_width`).
    pub fn to_bytes(&self, min_width: usize) -> Vec<u8> {
        let max = self.values.iter().copied().max().unwrap_or(0);
        let mut width = min_width.max(1);
        while width < 8 && max >> (8 * width) != 0 {
            width *= 2;
        }
        let mut blocks: Vec<&[u64]> = Vec::new();
        let mut seen: HashMap<&[u64], u16> = HashMap::new();
        let mut index: Vec<u16> = Vec::with_capacity(CODE_POINTS / BLOCK);
        for chunk in self.values.chunks(BLOCK) {
            let number = *seen.entry(chunk).or_insert_with(|| {
                blocks.push(chunk);
                (blocks.len() - 1) as u16
            });
            index.push(number);
        }
        let mut out = Vec::with_capacity(1 + index.len() * 2 + blocks.len() * BLOCK * width);
        out.push(width as u8);
        for number in &index {
            out.extend_from_slice(&number.to_le_bytes());
        }
        for block in &blocks {
            for value in block.iter() {
                out.extend_from_slice(&value.to_le_bytes()[..width]);
            }
        }
        out
    }
}
