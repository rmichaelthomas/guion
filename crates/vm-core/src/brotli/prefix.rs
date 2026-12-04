//! Tables and small functions shared by the decoder and the encoder: the prefix codes for
//! insert and copy lengths and block lengths, the command lookup, contexts and distance codes.

pub const NUM_LITERAL_SYMBOLS: usize = 256;
pub const NUM_COMMAND_SYMBOLS: usize = 704;
pub const NUM_BLOCK_LEN_SYMBOLS: usize = 26;
pub const NUM_DISTANCE_SHORT_CODES: u32 = 16;
pub const MAX_DISTANCE_BITS: u32 = 24;
pub const LARGE_MAX_DISTANCE_BITS: u32 = 62;
pub const WINDOW_GAP: usize = 16;
pub const MAX_ALLOWED_DISTANCE: u32 = 0x7FFF_FFFC;
pub const LITERAL_CONTEXT_BITS: u32 = 6;
pub const DISTANCE_CONTEXT_BITS: u32 = 2;
pub const MIN_DICTIONARY_WORD_LENGTH: usize = 4;
pub const MAX_DICTIONARY_WORD_LENGTH: usize = 24;

pub const INSERT_EXTRA_BITS: [u8; 24] = [
    0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 12, 14, 24,
];
pub const INSERT_BASE: [u32; 24] = [
    0, 1, 2, 3, 4, 5, 6, 8, 10, 14, 18, 26, 34, 50, 66, 98, 130, 194, 322, 578, 1090, 2114, 6210,
    22594,
];
pub const COPY_EXTRA_BITS: [u8; 24] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10, 24,
];
pub const COPY_BASE: [u32; 24] = [
    2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 18, 22, 30, 38, 54, 70, 102, 134, 198, 326, 582, 1094, 2118,
];

/// Block length prefix codes: the extra bits and the first length of each of the 26 codes.
pub const BLOCK_LEN_EXTRA_BITS: [u8; 26] = [
    2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24,
];
pub const BLOCK_LEN_BASE: [u32; 26] = [
    1, 5, 9, 13, 17, 25, 33, 41, 49, 65, 81, 97, 113, 145, 177, 209, 241, 305, 369, 497, 753, 1265,
    2289, 4337, 8433, 16625,
];

/// Where the insert and copy length codes of each of the eleven command cells start.
pub const INSERT_RANGE_BASE: [u8; 11] = [0, 0, 0, 0, 8, 8, 0, 16, 8, 16, 16];
pub const COPY_RANGE_BASE: [u8; 11] = [0, 8, 0, 8, 0, 8, 16, 0, 16, 8, 16];

#[derive(Clone, Copy, Default)]
pub struct CmdLut {
    pub insert_extra_bits: u8,
    pub copy_extra_bits: u8,
    /// 0 when the distance is the last one (commands below 128), -1 when it is coded.
    pub distance_code: i8,
    pub context: u8,
    pub insert_offset: u32,
    pub copy_offset: u32,
}

const fn build_cmd_lut() -> [CmdLut; NUM_COMMAND_SYMBOLS] {
    let mut lut = [CmdLut {
        insert_extra_bits: 0,
        copy_extra_bits: 0,
        distance_code: 0,
        context: 0,
        insert_offset: 0,
        copy_offset: 0,
    }; NUM_COMMAND_SYMBOLS];
    let mut cmd = 0;
    while cmd < NUM_COMMAND_SYMBOLS {
        let cell = cmd >> 6;
        let insert_code = INSERT_RANGE_BASE[cell] as usize + ((cmd >> 3) & 7);
        let copy_code = COPY_RANGE_BASE[cell] as usize + (cmd & 7);
        let copy_context = if copy_code > 3 { 3 } else { copy_code };
        lut[cmd] = CmdLut {
            insert_extra_bits: INSERT_EXTRA_BITS[insert_code],
            copy_extra_bits: COPY_EXTRA_BITS[copy_code],
            distance_code: if cell < 2 { 0 } else { -1 },
            context: copy_context as u8,
            insert_offset: INSERT_BASE[insert_code],
            copy_offset: COPY_BASE[copy_code],
        };
        cmd += 1;
    }
    lut
}

pub static CMD_LUT: [CmdLut; NUM_COMMAND_SYMBOLS] = build_cmd_lut();

/// The context for a distance, from the copy length: 0 for 2, 1 for 3, 2 for 4, 3 above.
#[inline(always)]
pub fn distance_context(copy_length: usize) -> usize {
    if copy_length > 4 {
        3
    } else {
        copy_length - 2
    }
}

/// The literal context from the two previous bytes, for a context mode (0 to 3).
#[inline(always)]
pub fn literal_context(mode: u8, p1: u8, p2: u8) -> u8 {
    let base = (mode as usize & 3) << 9;
    super::tables_gen::CONTEXT_LOOKUP[base + p1 as usize]
        | super::tables_gen::CONTEXT_LOOKUP[base + 256 + p2 as usize]
}

/// The distance alphabet size for the given parameters and largest number of distance bits.
pub fn distance_alphabet_size(npostfix: u32, ndirect: u32, max_bits: u32) -> u32 {
    NUM_DISTANCE_SHORT_CODES + ndirect + (max_bits << (npostfix + 1))
}

/// The largest distance alphabet that cannot express a distance above `max_distance` and the
/// largest distance it can express, so that large-window streams cannot overflow 32 bits.
pub fn distance_code_limit(max_distance: u32, npostfix: u32, ndirect: u32) -> (u32, u32) {
    if max_distance <= ndirect {
        return (max_distance + NUM_DISTANCE_SHORT_CODES, max_distance);
    }
    let forbidden = max_distance + 1;
    let mut offset = forbidden - ndirect - 1;
    let postfix = (1u32 << npostfix) - 1;
    offset = (offset >> npostfix) + 4;
    let mut tmp = offset / 2;
    let mut ndistbits = 0u32;
    while tmp != 0 {
        ndistbits += 1;
        tmp >>= 1;
    }
    ndistbits -= 1;
    let half = (offset >> ndistbits) & 1;
    let mut group = ((ndistbits - 1) << 1) | half;
    if group == 0 {
        return (ndirect + NUM_DISTANCE_SHORT_CODES, ndirect);
    }
    group -= 1;
    let ndistbits = (group >> 1) + 1;
    let extra = (1u32 << ndistbits) - 1;
    let mut start = (1u32 << (ndistbits + 1)) - 4;
    start += (group & 1) << ndistbits;
    let alphabet = ((group << npostfix) | postfix) + ndirect + NUM_DISTANCE_SHORT_CODES + 1;
    let distance = ((start + extra) << npostfix) + postfix + ndirect + 1;
    (alphabet, distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_table_matches_the_specification_at_known_points() {
        // RFC 7932 section 5: command 0 is insert 0 copy 2 with the last distance.
        assert_eq!(CMD_LUT[0].insert_offset, 0);
        assert_eq!(CMD_LUT[0].copy_offset, 2);
        assert_eq!(CMD_LUT[0].distance_code, 0);
        assert_eq!(CMD_LUT[128].distance_code, -1);
        assert_eq!(CMD_LUT[703].insert_offset, 22594);
        assert_eq!(CMD_LUT[703].insert_extra_bits, 24);
        assert_eq!(CMD_LUT[703].copy_offset, 2118);
    }

    #[test]
    fn large_window_limit_matches_the_reference() {
        // The reference documents 544 for the largest allowed distance, 3 postfix bits and 120
        // direct codes.
        let (alphabet, _) = distance_code_limit(MAX_ALLOWED_DISTANCE, 3, 120);
        assert_eq!(alphabet, 544);
    }
}
