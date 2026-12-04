//! The fixed tables of deflate (RFC 1951): length and distance code bases, the code-length
//! alphabet's order and the fixed Huffman code. Built at compile time.

pub const LENGTH_CODES: usize = 29;
pub const LITERALS: usize = 256;
pub const L_CODES: usize = LITERALS + 1 + LENGTH_CODES;
pub const D_CODES: usize = 30;
pub const BL_CODES: usize = 19;
pub const HEAP_SIZE: usize = 2 * L_CODES + 1;
pub const MAX_BITS: usize = 15;
pub const END_BLOCK: usize = 256;

pub const EXTRA_LBITS: [u8; LENGTH_CODES] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub const EXTRA_DBITS: [u8; D_CODES] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
pub const EXTRA_BLBITS: [u8; BL_CODES] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];
pub const BL_ORDER: [u8; BL_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

pub struct Tables {
    /// Base match length of each length code (length minus 3).
    pub base_length: [u16; LENGTH_CODES],
    /// Length code of each length minus 3.
    pub length_code: [u8; 256],
    /// Base distance (minus 1) of each distance code.
    pub base_dist: [u16; D_CODES],
    /// Distance code of the distances 0 to 255, then of `256 + (distance >> 7)`.
    pub dist_code: [u8; 512],
    /// The fixed literal/length code: bit-reversed code and length.
    pub static_ltree: [(u16, u8); L_CODES + 2],
    pub static_dtree: [(u16, u8); D_CODES],
}

const fn reverse_bits(mut code: u32, mut len: u32) -> u32 {
    let mut result = 0;
    while len > 0 {
        result |= code & 1;
        code >>= 1;
        result <<= 1;
        len -= 1;
    }
    result >> 1
}

const fn build() -> Tables {
    let mut base_length = [0u16; LENGTH_CODES];
    let mut length_code = [0u8; 256];
    let mut length = 0usize;
    let mut code = 0usize;
    while code < LENGTH_CODES - 1 {
        base_length[code] = length as u16;
        let mut n = 0;
        while n < (1usize << EXTRA_LBITS[code]) {
            length_code[length] = code as u8;
            length += 1;
            n += 1;
        }
        code += 1;
    }
    // Length 258 (255 here) takes the last code, not the one the run above gives it.
    length_code[length - 1] = code as u8;

    let mut base_dist = [0u16; D_CODES];
    let mut dist_code = [0u8; 512];
    let mut dist = 0usize;
    let mut code = 0usize;
    while code < 16 {
        base_dist[code] = dist as u16;
        let mut n = 0;
        while n < (1usize << EXTRA_DBITS[code]) {
            dist_code[dist] = code as u8;
            dist += 1;
            n += 1;
        }
        code += 1;
    }
    dist >>= 7;
    while code < D_CODES {
        base_dist[code] = (dist << 7) as u16;
        let mut n = 0;
        while n < (1usize << (EXTRA_DBITS[code] - 7)) {
            dist_code[256 + dist] = code as u8;
            dist += 1;
            n += 1;
        }
        code += 1;
    }

    // The fixed literal/length code: 8, 9, 7 and 8 bits for 0-143, 144-255, 256-279, 280-287.
    let mut bl_count = [0u32; MAX_BITS + 1];
    let mut lens = [0u8; L_CODES + 2];
    let mut n = 0;
    while n < L_CODES + 2 {
        let len = if n <= 143 {
            8
        } else if n <= 255 {
            9
        } else if n <= 279 {
            7
        } else {
            8
        };
        lens[n] = len;
        bl_count[len as usize] += 1;
        n += 1;
    }
    let mut next_code = [0u32; MAX_BITS + 1];
    let mut c = 0u32;
    let mut bits = 1;
    while bits <= MAX_BITS {
        c = (c + bl_count[bits - 1]) << 1;
        next_code[bits] = c;
        bits += 1;
    }
    let mut static_ltree = [(0u16, 0u8); L_CODES + 2];
    let mut n = 0;
    while n < L_CODES + 2 {
        let len = lens[n] as usize;
        static_ltree[n] = (reverse_bits(next_code[len], len as u32) as u16, len as u8);
        next_code[len] += 1;
        n += 1;
    }
    let mut static_dtree = [(0u16, 0u8); D_CODES];
    let mut n = 0;
    while n < D_CODES {
        static_dtree[n] = (reverse_bits(n as u32, 5) as u16, 5);
        n += 1;
    }
    Tables {
        base_length,
        length_code,
        base_dist,
        dist_code,
        static_ltree,
        static_dtree,
    }
}

pub static TABLES: Tables = build();

/// The distance code of a distance minus one.
#[inline(always)]
pub fn d_code(dist: usize) -> usize {
    if dist < 256 {
        TABLES.dist_code[dist] as usize
    } else {
        TABLES.dist_code[256 + (dist >> 7)] as usize
    }
}

/// Reverses the low `len` bits of `code`.
pub fn bi_reverse(code: u32, len: u32) -> u32 {
    reverse_bits(code, len)
}
