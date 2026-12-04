//! Prefix-code decoding tables: eight bits at the root and a second level for longer codes.
//! An entry is `symbol << 8 | bits`; for a root entry that points at a second-level table, the
//! entry is `start << 8 | (8 + bits of the table)`, `start` being an index into the same vector.

pub const ROOT_BITS: u32 = 10;
pub const MAX_CODE_LENGTH: usize = 15;

/// Appends the table for a code with one symbol (it takes no bits) and returns its root.
pub fn build_single(table: &mut Vec<u32>, symbol: u32) -> usize {
    let root = table.len();
    table.resize(root + (1 << ROOT_BITS), symbol << 8);
    root
}

/// Appends the table of the complete prefix code whose symbol lengths are `lens` (0 for a symbol
/// that is not used) and returns its root. The caller has checked the code is complete.
pub fn build(table: &mut Vec<u32>, lens: &[u8]) -> usize {
    let mut count = [0usize; MAX_CODE_LENGTH + 2];
    for &len in lens {
        count[len as usize] += 1;
    }
    count[0] = 0;
    let mut first = [0usize; MAX_CODE_LENGTH + 2];
    for len in 1..=MAX_CODE_LENGTH {
        first[len + 1] = first[len] + count[len];
    }
    let used = first[MAX_CODE_LENGTH + 1];
    let mut sorted = vec![0u16; used];
    let mut slot = first;
    for (symbol, &len) in lens.iter().enumerate() {
        if len != 0 {
            sorted[slot[len as usize]] = symbol as u16;
            slot[len as usize] += 1;
        }
    }
    // The reversed canonical code of each symbol, in sorted order.
    let mut codes = vec![0u16; used];
    let mut sub_bits = [0u8; 1 << ROOT_BITS];
    let mut code = 0u32;
    let mut at = 0;
    for len in 1..=MAX_CODE_LENGTH {
        for _ in 0..count[len] {
            let reversed = (code as u16).reverse_bits() >> (16 - len);
            codes[at] = reversed;
            if len > ROOT_BITS as usize {
                let prefix = (reversed & ((1 << ROOT_BITS) - 1)) as usize;
                sub_bits[prefix] = sub_bits[prefix].max(len as u8 - ROOT_BITS as u8);
            }
            code += 1;
            at += 1;
        }
        code <<= 1;
    }
    let root = table.len();
    table.resize(root + (1 << ROOT_BITS), 0);
    let mut sub_start = [0u32; 1 << ROOT_BITS];
    for prefix in 0..(1usize << ROOT_BITS) {
        if sub_bits[prefix] != 0 {
            let start = table.len();
            sub_start[prefix] = start as u32;
            table.resize(start + (1usize << sub_bits[prefix]), 0);
            table[root + prefix] =
                ((start as u32) << 8) | (ROOT_BITS + u32::from(sub_bits[prefix]));
        }
    }
    let mut at = 0;
    for len in 1..=MAX_CODE_LENGTH {
        for _ in 0..count[len] {
            let symbol = u32::from(sorted[at]);
            let reversed = codes[at] as usize;
            if len <= ROOT_BITS as usize {
                let entry = (symbol << 8) | len as u32;
                let mut index = reversed;
                while index < (1 << ROOT_BITS) {
                    table[root + index] = entry;
                    index += 1 << len;
                }
            } else {
                let prefix = reversed & ((1 << ROOT_BITS) - 1);
                let size = 1usize << sub_bits[prefix];
                let entry = (symbol << 8) | (len as u32 - ROOT_BITS);
                let mut index = reversed >> ROOT_BITS;
                let start = sub_start[prefix] as usize;
                while index < size {
                    table[start + index] = entry;
                    index += 1 << (len - ROOT_BITS as usize);
                }
            }
            at += 1;
        }
    }
    root
}

/// Reads a symbol from the low bits of `bits` (at least 15 valid) and returns it with the
/// number of bits it took.
#[inline(always)]
pub fn decode(table: &[u32], root: usize, bits: u64) -> (u32, u32) {
    let entry = table[root + (bits & ((1 << ROOT_BITS) - 1)) as usize];
    let first = entry & 0xFF;
    if first <= ROOT_BITS {
        return (entry >> 8, first);
    }
    let extra = first - ROOT_BITS;
    let second = table[(entry >> 8) as usize + ((bits >> ROOT_BITS) & ((1 << extra) - 1)) as usize];
    (second >> 8, ROOT_BITS + (second & 0xFF))
}
