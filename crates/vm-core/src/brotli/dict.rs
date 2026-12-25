//! The static dictionary of RFC 7932 (122,784 bytes, appendix A) and its 121 transforms.

use std::sync::OnceLock;

use super::tables_gen::{
    DICT_OFFSETS, DICT_SIZE_BITS, PREFIX_SUFFIX, PREFIX_SUFFIX_MAP, TRANSFORMS_DATA,
};

/// The dictionary words, grouped by length from 4 to 24. The bytes are stored compressed (see
/// `cargo xtask packed-tables`) and read on first use.
pub fn dictionary() -> &'static [u8] {
    static WORDS: OnceLock<Vec<u8>> = OnceLock::new();
    WORDS.get_or_init(|| guion_unicode::unpack(include_bytes!("dictionary.bin.zst")))
}

pub const NUM_TRANSFORMS: usize = 121;

pub const TRANSFORM_IDENTITY: u8 = 0;
pub const TRANSFORM_UPPERCASE_FIRST: u8 = 10;
pub const TRANSFORM_UPPERCASE_ALL: u8 = 11;
pub const TRANSFORM_OMIT_FIRST_1: u8 = 12;

/// The number of words of `length` bytes, as a power of two (0 when there are none).
#[inline(always)]
pub fn size_bits(length: usize) -> u32 {
    u32::from(DICT_SIZE_BITS[length])
}

/// Where the words of `length` bytes start in the dictionary.
#[inline(always)]
pub fn offset(length: usize) -> usize {
    DICT_OFFSETS[length] as usize
}

/// The word `index` of `length` bytes.
#[inline(always)]
pub fn word(length: usize, index: usize) -> &'static [u8] {
    let start = offset(length) + index * length;
    &dictionary()[start..start + length]
}

/// The prefix, type and suffix of a transform.
#[inline]
pub fn transform_parts(index: usize) -> (&'static [u8], u8, &'static [u8]) {
    let row = &TRANSFORMS_DATA[index * 3..index * 3 + 3];
    (affix(row[0] as usize), row[1], affix(row[2] as usize))
}

fn affix(id: usize) -> &'static [u8] {
    let at = PREFIX_SUFFIX_MAP[id] as usize;
    let len = PREFIX_SUFFIX[at] as usize;
    &PREFIX_SUFFIX[at + 1..at + 1 + len]
}

fn to_upper(word: &mut [u8]) -> usize {
    if word[0] < 0xC0 {
        if word[0].is_ascii_lowercase() {
            word[0] ^= 32;
        }
        1
    } else if word[0] < 0xE0 {
        word[1] ^= 32;
        2
    } else {
        word[2] ^= 5;
        3
    }
}

/// Applies transform `index` to `word` and appends the result to `out`. Returns its length.
pub fn transform_into(out: &mut Vec<u8>, word: &[u8], index: usize) -> usize {
    let (prefix, kind, suffix) = transform_parts(index);
    let start = out.len();
    out.extend_from_slice(prefix);
    let mut len = word.len();
    let mut source = word;
    if kind <= 9 {
        len = len.saturating_sub(usize::from(kind));
    } else if (TRANSFORM_OMIT_FIRST_1..=TRANSFORM_OMIT_FIRST_1 + 8).contains(&kind) {
        let skip = usize::from(kind - (TRANSFORM_OMIT_FIRST_1 - 1));
        source = &word[skip.min(word.len())..];
        len = len.saturating_sub(skip);
    }
    let body = out.len();
    out.extend_from_slice(&source[..len]);
    // The reference changes bytes in place and may touch up to two bytes past the word (a
    // truncated multi-byte character); give it zeroed room so the same bytes come out.
    out.extend_from_slice(suffix);
    if kind == TRANSFORM_UPPERCASE_FIRST || kind == TRANSFORM_UPPERCASE_ALL {
        out.extend_from_slice(&[0, 0, 0]);
        if kind == TRANSFORM_UPPERCASE_FIRST {
            to_upper(&mut out[body..]);
        } else {
            let mut at = body;
            let mut left = len;
            while left > 0 {
                let step = to_upper(&mut out[at..]);
                at += step;
                left = left.saturating_sub(step);
            }
        }
        out.truncate(out.len() - 3);
    }
    out.len() - start
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn dictionary_is_the_one_in_google_brotli_v1_2_1() {
        let digest = Sha256::digest(dictionary());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "20e42eb1b511c21806d4d227d07e5dd06877d8ce7b3a817f378f313653f35c70"
        );
        assert_eq!(offset(25), dictionary().len());
        assert_eq!(dictionary(), include_bytes!("dictionary.bin"));
    }

    #[test]
    fn transforms_apply_the_documented_rules() {
        let mut out = Vec::new();
        // Transform 0 is the identity, 1 adds a space, 4 uppercases the first letter and adds one, 3 omits the first byte.
        assert_eq!(transform_into(&mut out, b"time", 0), 4);
        assert_eq!(out, b"time");
        out.clear();
        transform_into(&mut out, b"time", 4);
        assert_eq!(out, b"Time ");
        out.clear();
        transform_into(&mut out, b"time", 3);
        assert_eq!(out, b"ime");
        out.clear();
        transform_into(&mut out, b"time", 1);
        assert_eq!(out, b"time ");
    }
}
