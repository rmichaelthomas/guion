//! Searching the static dictionary and its transforms for matches (encoder side).

use std::sync::OnceLock;

use super::super::dict::{self, size_bits, TRANSFORM_UPPERCASE_FIRST};
use super::util::{find_match_length_with_limit, load_u32};

static BUCKETS: &[u8] = include_bytes!("../dict_buckets.bin");
fn words() -> &'static [u8] {
    static WORDS: OnceLock<Vec<u8>> = OnceLock::new();
    WORDS.get_or_init(|| guion_unicode::unpack(include_bytes!("../dict_words.bin.zst")))
}
static HASH_WORDS: &[u8] = include_bytes!("../dict_hash_words.bin");
static HASH_LENGTHS: &[u8] = include_bytes!("../dict_hash_lengths.bin");

pub const MAX_STATIC_DICTIONARY_MATCH_LEN: usize = 37;
pub const INVALID_MATCH: u32 = 0xFFF_FFFF;
const CUTOFF_TRANSFORMS_COUNT: usize = 10;
const CUTOFF_TRANSFORMS: u64 = 0x071B_520A_DA2D_3200;
const HASH_MUL32: u32 = 0x1E35_A7BD;

#[derive(Clone, Copy)]
struct DictWord {
    len: u8,
    transform: u8,
    idx: u16,
}

#[inline(always)]
fn hash15(data: &[u8]) -> usize {
    (load_u32(data, 0).wrapping_mul(HASH_MUL32) >> (32 - 15)) as usize
}

#[inline(always)]
pub fn hash14(data: &[u8]) -> usize {
    (load_u32(data, 0).wrapping_mul(HASH_MUL32) >> (32 - 14)) as usize
}

#[inline(always)]
fn bucket(i: usize) -> usize {
    usize::from(u16::from_le_bytes([BUCKETS[2 * i], BUCKETS[2 * i + 1]]))
}

#[inline(always)]
fn dict_word(i: usize) -> DictWord {
    let words = words();
    DictWord {
        len: words[4 * i],
        transform: words[4 * i + 1],
        idx: u16::from_le_bytes([words[4 * i + 2], words[4 * i + 3]]),
    }
}

#[inline(always)]
fn add_match(distance: usize, len: usize, len_code: usize, matches: &mut [u32]) {
    let m = ((distance << 5) + len_code) as u32;
    if m < matches[len] {
        matches[len] = m;
    }
}

fn word_bytes(len: usize, id: usize) -> &'static [u8] {
    let offset = dict::offset(len) + len * id;
    &dict::dictionary()[offset..offset + len]
}

fn dict_match_length(data: &[u8], id: usize, len: usize, maxlen: usize) -> usize {
    find_match_length_with_limit(word_bytes(len, id), data, len.min(maxlen))
}

fn is_match(w: &DictWord, data: &[u8], max_length: usize) -> bool {
    let wl = w.len as usize;
    if wl > max_length {
        return false;
    }
    let dictw = word_bytes(wl, w.idx as usize);
    if w.transform == 0 {
        find_match_length_with_limit(dictw, data, wl) == wl
    } else if w.transform == 10 {
        dictw[0].is_ascii_lowercase()
            && (dictw[0] ^ 32) == data[0]
            && find_match_length_with_limit(&dictw[1..], &data[1..], wl - 1) == wl - 1
    } else {
        for i in 0..wl {
            if dictw[i].is_ascii_lowercase() {
                if (dictw[i] ^ 32) != data[i] {
                    return false;
                }
            } else if dictw[i] != data[i] {
                return false;
            }
        }
        true
    }
}

/// For each length `l` with a match in the static dictionary, lowers `matches[l]` to the least
/// `(distance << 5) + length code`. Returns whether any match was found.
pub fn find_all_static_dictionary_matches(
    data: &[u8],
    min_length: usize,
    max_length: usize,
    matches: &mut [u32],
) -> bool {
    let mut has_found_match = false;
    {
        let mut offset = bucket(hash15(data));
        let mut end = offset == 0;
        while !end {
            let mut w = dict_word(offset);
            offset += 1;
            let l = (w.len & 0x1F) as usize;
            let n = 1usize << size_bits(l);
            let id = w.idx as usize;
            end = (w.len & 0x80) != 0;
            w.len = l as u8;
            if w.transform == 0 {
                let matchlen = dict_match_length(data, id, l, max_length);
                /* Transform "" + BROTLI_TRANSFORM_IDENTITY + "" */
                if matchlen == l {
                    add_match(id, l, l, matches);
                    has_found_match = true;
                }
                /* Transforms "" + BROTLI_TRANSFORM_OMIT_LAST_1 + "" and
                "" + BROTLI_TRANSFORM_OMIT_LAST_1 + "ing " */
                if matchlen >= l - 1 {
                    add_match(id + 12 * n, l - 1, l, matches);
                    if l + 2 < max_length
                        && data[l - 1] == b'i'
                        && data[l] == b'n'
                        && data[l + 1] == b'g'
                        && data[l + 2] == b' '
                    {
                        add_match(id + 49 * n, l + 3, l, matches);
                    }
                    has_found_match = true;
                }
                /* Transform "" + BROTLI_TRANSFORM_OMIT_LAST_# + "" (# = 2 .. 9) */
                let mut minlen = min_length;
                if l > 9 {
                    minlen = minlen.max(l - 9);
                }
                let maxlen = matchlen.min(l.saturating_sub(2));
                for len in minlen..=maxlen {
                    let cut = l - len;
                    let transform_id =
                        (cut << 2) + ((CUTOFF_TRANSFORMS >> (cut * 6)) & 0x3F) as usize;
                    add_match(id + transform_id * n, len, l, matches);
                    has_found_match = true;
                }
                if matchlen < l || l + 6 >= max_length {
                    continue;
                }
                let s = &data[l..];
                /* Transforms "" + BROTLI_TRANSFORM_IDENTITY + <suffix> */
                if s[0] == b' ' {
                    add_match(id + n, l + 1, l, matches);
                    if s[1] == b'a' {
                        if s[2] == b' ' {
                            add_match(id + 28 * n, l + 3, l, matches);
                        } else if s[2] == b's' {
                            if s[3] == b' ' {
                                add_match(id + 46 * n, l + 4, l, matches);
                            }
                        } else if s[2] == b't' {
                            if s[3] == b' ' {
                                add_match(id + 60 * n, l + 4, l, matches);
                            }
                        } else if s[2] == b'n' {
                            if s[3] == b'd' && s[4] == b' ' {
                                add_match(id + 10 * n, l + 5, l, matches);
                            }
                        }
                    } else if s[1] == b'b' {
                        if s[2] == b'y' && s[3] == b' ' {
                            add_match(id + 38 * n, l + 4, l, matches);
                        }
                    } else if s[1] == b'i' {
                        if s[2] == b'n' {
                            if s[3] == b' ' {
                                add_match(id + 16 * n, l + 4, l, matches);
                            }
                        } else if s[2] == b's' {
                            if s[3] == b' ' {
                                add_match(id + 47 * n, l + 4, l, matches);
                            }
                        }
                    } else if s[1] == b'f' {
                        if s[2] == b'o' {
                            if s[3] == b'r' && s[4] == b' ' {
                                add_match(id + 25 * n, l + 5, l, matches);
                            }
                        } else if s[2] == b'r' {
                            if s[3] == b'o' && s[4] == b'm' && s[5] == b' ' {
                                add_match(id + 37 * n, l + 6, l, matches);
                            }
                        }
                    } else if s[1] == b'o' {
                        if s[2] == b'f' {
                            if s[3] == b' ' {
                                add_match(id + 8 * n, l + 4, l, matches);
                            }
                        } else if s[2] == b'n' {
                            if s[3] == b' ' {
                                add_match(id + 45 * n, l + 4, l, matches);
                            }
                        }
                    } else if s[1] == b'n' {
                        if s[2] == b'o' && s[3] == b't' && s[4] == b' ' {
                            add_match(id + 80 * n, l + 5, l, matches);
                        }
                    } else if s[1] == b't' {
                        if s[2] == b'h' {
                            if s[3] == b'e' {
                                if s[4] == b' ' {
                                    add_match(id + 5 * n, l + 5, l, matches);
                                }
                            } else if s[3] == b'a' {
                                if s[4] == b't' && s[5] == b' ' {
                                    add_match(id + 29 * n, l + 6, l, matches);
                                }
                            }
                        } else if s[2] == b'o' {
                            if s[3] == b' ' {
                                add_match(id + 17 * n, l + 4, l, matches);
                            }
                        }
                    } else if s[1] == b'w' {
                        if s[2] == b'i' && s[3] == b't' && s[4] == b'h' && s[5] == b' ' {
                            add_match(id + 35 * n, l + 6, l, matches);
                        }
                    }
                } else if s[0] == b'"' {
                    add_match(id + 19 * n, l + 1, l, matches);
                    if s[1] == b'>' {
                        add_match(id + 21 * n, l + 2, l, matches);
                    }
                } else if s[0] == b'.' {
                    add_match(id + 20 * n, l + 1, l, matches);
                    if s[1] == b' ' {
                        add_match(id + 31 * n, l + 2, l, matches);
                        if s[2] == b'T' && s[3] == b'h' {
                            if s[4] == b'e' {
                                if s[5] == b' ' {
                                    add_match(id + 43 * n, l + 6, l, matches);
                                }
                            } else if s[4] == b'i' {
                                if s[5] == b's' && s[6] == b' ' {
                                    add_match(id + 75 * n, l + 7, l, matches);
                                }
                            }
                        }
                    }
                } else if s[0] == b',' {
                    add_match(id + 76 * n, l + 1, l, matches);
                    if s[1] == b' ' {
                        add_match(id + 14 * n, l + 2, l, matches);
                    }
                } else if s[0] == b'\n' {
                    add_match(id + 22 * n, l + 1, l, matches);
                    if s[1] == b'\t' {
                        add_match(id + 50 * n, l + 2, l, matches);
                    }
                } else if s[0] == b']' {
                    add_match(id + 24 * n, l + 1, l, matches);
                } else if s[0] == b'\'' {
                    add_match(id + 36 * n, l + 1, l, matches);
                } else if s[0] == b':' {
                    add_match(id + 51 * n, l + 1, l, matches);
                } else if s[0] == b'(' {
                    add_match(id + 57 * n, l + 1, l, matches);
                } else if s[0] == b'=' {
                    if s[1] == b'"' {
                        add_match(id + 70 * n, l + 2, l, matches);
                    } else if s[1] == b'\'' {
                        add_match(id + 86 * n, l + 2, l, matches);
                    }
                } else if s[0] == b'a' {
                    if s[1] == b'l' && s[2] == b' ' {
                        add_match(id + 84 * n, l + 3, l, matches);
                    }
                } else if s[0] == b'e' {
                    if s[1] == b'd' {
                        if s[2] == b' ' {
                            add_match(id + 53 * n, l + 3, l, matches);
                        }
                    } else if s[1] == b'r' {
                        if s[2] == b' ' {
                            add_match(id + 82 * n, l + 3, l, matches);
                        }
                    } else if s[1] == b's' {
                        if s[2] == b't' && s[3] == b' ' {
                            add_match(id + 95 * n, l + 4, l, matches);
                        }
                    }
                } else if s[0] == b'f' {
                    if s[1] == b'u' && s[2] == b'l' && s[3] == b' ' {
                        add_match(id + 90 * n, l + 4, l, matches);
                    }
                } else if s[0] == b'i' {
                    if s[1] == b'v' {
                        if s[2] == b'e' && s[3] == b' ' {
                            add_match(id + 92 * n, l + 4, l, matches);
                        }
                    } else if s[1] == b'z' {
                        if s[2] == b'e' && s[3] == b' ' {
                            add_match(id + 100 * n, l + 4, l, matches);
                        }
                    }
                } else if s[0] == b'l' {
                    if s[1] == b'e' {
                        if s[2] == b's' && s[3] == b's' && s[4] == b' ' {
                            add_match(id + 93 * n, l + 5, l, matches);
                        }
                    } else if s[1] == b'y' {
                        if s[2] == b' ' {
                            add_match(id + 61 * n, l + 3, l, matches);
                        }
                    }
                } else if s[0] == b'o' {
                    if s[1] == b'u' && s[2] == b's' && s[3] == b' ' {
                        add_match(id + 106 * n, l + 4, l, matches);
                    }
                }
            } else {
                /* Set is_all_caps=0 for BROTLI_TRANSFORM_UPPERCASE_FIRST and
                    is_all_caps=1 otherwise (BROTLI_TRANSFORM_UPPERCASE_ALL)
                transform. */
                let is_all_caps = w.transform != TRANSFORM_UPPERCASE_FIRST;
                if !is_match(&w, data, max_length) {
                    continue;
                }
                /* Transform "" + kUppercase{First,All} + "" */
                add_match(id + (if is_all_caps { 44 } else { 9 }) * n, l, l, matches);
                has_found_match = true;
                if l + 1 >= max_length {
                    continue;
                }
                /* Transforms "" + kUppercase{First,All} + <suffix> */
                let s = &data[l..];
                if s[0] == b' ' {
                    add_match(
                        id + (if is_all_caps { 68 } else { 4 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                } else if s[0] == b'"' {
                    add_match(
                        id + (if is_all_caps { 87 } else { 66 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                    if s[1] == b'>' {
                        add_match(
                            id + (if is_all_caps { 97 } else { 69 }) * n,
                            l + 2,
                            l,
                            matches,
                        );
                    }
                } else if s[0] == b'.' {
                    add_match(
                        id + (if is_all_caps { 101 } else { 79 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                    if s[1] == b' ' {
                        add_match(
                            id + (if is_all_caps { 114 } else { 88 }) * n,
                            l + 2,
                            l,
                            matches,
                        );
                    }
                } else if s[0] == b',' {
                    add_match(
                        id + (if is_all_caps { 112 } else { 99 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                    if s[1] == b' ' {
                        add_match(
                            id + (if is_all_caps { 107 } else { 58 }) * n,
                            l + 2,
                            l,
                            matches,
                        );
                    }
                } else if s[0] == b'\'' {
                    add_match(
                        id + (if is_all_caps { 94 } else { 74 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                } else if s[0] == b'(' {
                    add_match(
                        id + (if is_all_caps { 113 } else { 78 }) * n,
                        l + 1,
                        l,
                        matches,
                    );
                } else if s[0] == b'=' {
                    if s[1] == b'"' {
                        add_match(
                            id + (if is_all_caps { 105 } else { 104 }) * n,
                            l + 2,
                            l,
                            matches,
                        );
                    } else if s[1] == b'\'' {
                        add_match(
                            id + (if is_all_caps { 116 } else { 108 }) * n,
                            l + 2,
                            l,
                            matches,
                        );
                    }
                }
            }
        }
    }
    /* Transforms with prefixes " " and "." */
    if max_length >= 5 && (data[0] == b' ' || data[0] == b'.') {
        let is_space = data[0] == b' ';
        let mut offset = bucket(hash15(&data[1..]));
        let mut end = offset == 0;
        while !end {
            let mut w = dict_word(offset);
            offset += 1;
            let l = (w.len & 0x1F) as usize;
            let n = 1usize << size_bits(l);
            let id = w.idx as usize;
            end = (w.len & 0x80) != 0;
            w.len = l as u8;
            if w.transform == 0 {
                if !is_match(&w, &data[1..], max_length - 1) {
                    continue;
                }
                /* Transforms " " + BROTLI_TRANSFORM_IDENTITY + "" and
                "." + BROTLI_TRANSFORM_IDENTITY + "" */
                add_match(id + (if is_space { 6 } else { 32 }) * n, l + 1, l, matches);
                has_found_match = true;
                if l + 2 >= max_length {
                    continue;
                }
                /* Transforms " " + BROTLI_TRANSFORM_IDENTITY + <suffix> and
                              "." + BROTLI_TRANSFORM_IDENTITY + <suffix>
                */
                let s = &data[l + 1..];
                if s[0] == b' ' {
                    add_match(id + (if is_space { 2 } else { 77 }) * n, l + 2, l, matches);
                } else if s[0] == b'(' {
                    add_match(id + (if is_space { 89 } else { 67 }) * n, l + 2, l, matches);
                } else if is_space {
                    if s[0] == b',' {
                        add_match(id + 103 * n, l + 2, l, matches);
                        if s[1] == b' ' {
                            add_match(id + 33 * n, l + 3, l, matches);
                        }
                    } else if s[0] == b'.' {
                        add_match(id + 71 * n, l + 2, l, matches);
                        if s[1] == b' ' {
                            add_match(id + 52 * n, l + 3, l, matches);
                        }
                    } else if s[0] == b'=' {
                        if s[1] == b'"' {
                            add_match(id + 81 * n, l + 3, l, matches);
                        } else if s[1] == b'\'' {
                            add_match(id + 98 * n, l + 3, l, matches);
                        }
                    }
                }
            } else if is_space {
                /* Set is_all_caps=0 for BROTLI_TRANSFORM_UPPERCASE_FIRST and
                    is_all_caps=1 otherwise (BROTLI_TRANSFORM_UPPERCASE_ALL)
                transform. */
                let is_all_caps = w.transform != TRANSFORM_UPPERCASE_FIRST;
                if !is_match(&w, &data[1..], max_length - 1) {
                    continue;
                }
                /* Transforms " " + kUppercase{First,All} + "" */
                add_match(
                    id + (if is_all_caps { 85 } else { 30 }) * n,
                    l + 1,
                    l,
                    matches,
                );
                has_found_match = true;
                if l + 2 >= max_length {
                    continue;
                }
                /* Transforms " " + kUppercase{First,All} + <suffix> */
                let s = &data[l + 1..];
                if s[0] == b' ' {
                    add_match(
                        id + (if is_all_caps { 83 } else { 15 }) * n,
                        l + 2,
                        l,
                        matches,
                    );
                } else if s[0] == b',' {
                    if !is_all_caps {
                        add_match(id + 109 * n, l + 2, l, matches);
                    }
                    if s[1] == b' ' {
                        add_match(
                            id + (if is_all_caps { 111 } else { 65 }) * n,
                            l + 3,
                            l,
                            matches,
                        );
                    }
                } else if s[0] == b'.' {
                    add_match(
                        id + (if is_all_caps { 115 } else { 96 }) * n,
                        l + 2,
                        l,
                        matches,
                    );
                    if s[1] == b' ' {
                        add_match(
                            id + (if is_all_caps { 117 } else { 91 }) * n,
                            l + 3,
                            l,
                            matches,
                        );
                    }
                } else if s[0] == b'=' {
                    if s[1] == b'"' {
                        add_match(
                            id + (if is_all_caps { 110 } else { 118 }) * n,
                            l + 3,
                            l,
                            matches,
                        );
                    } else if s[1] == b'\'' {
                        add_match(
                            id + (if is_all_caps { 119 } else { 120 }) * n,
                            l + 3,
                            l,
                            matches,
                        );
                    }
                }
            }
        }
    }
    if max_length >= 6 {
        /* Transforms with prefixes "e ", "s ", ", " and "\xC2\xA0" */
        if (data[1] == b' ' && (data[0] == b'e' || data[0] == b's' || data[0] == b','))
            || (data[0] == 0xC2 && data[1] == 0xA0)
        {
            let mut offset = bucket(hash15(&data[2..]));
            let mut end = offset == 0;
            while !end {
                let mut w = dict_word(offset);
                offset += 1;
                let l = (w.len & 0x1F) as usize;
                let n = 1usize << size_bits(l);
                let id = w.idx as usize;
                end = (w.len & 0x80) != 0;
                w.len = l as u8;
                if w.transform == 0 && is_match(&w, &data[2..], max_length - 2) {
                    if data[0] == 0xC2 {
                        add_match(id + 102 * n, l + 2, l, matches);
                        has_found_match = true;
                    } else if l + 2 < max_length && data[l + 2] == b' ' {
                        let t = if data[0] == b'e' {
                            18
                        } else if data[0] == b's' {
                            7
                        } else {
                            13
                        };
                        add_match(id + t * n, l + 3, l, matches);
                        has_found_match = true;
                    }
                }
            }
        }
    }
    if max_length >= 9 {
        /* Transforms with prefixes " the " and ".com/" */
        if (data[0] == b' '
            && data[1] == b't'
            && data[2] == b'h'
            && data[3] == b'e'
            && data[4] == b' ')
            || (data[0] == b'.'
                && data[1] == b'c'
                && data[2] == b'o'
                && data[3] == b'm'
                && data[4] == b'/')
        {
            let mut offset = bucket(hash15(&data[5..]));
            let mut end = offset == 0;
            while !end {
                let mut w = dict_word(offset);
                offset += 1;
                let l = (w.len & 0x1F) as usize;
                let n = 1usize << size_bits(l);
                let id = w.idx as usize;
                end = (w.len & 0x80) != 0;
                w.len = l as u8;
                if w.transform == 0 && is_match(&w, &data[5..], max_length - 5) {
                    add_match(
                        id + (if data[0] == b' ' { 41 } else { 72 }) * n,
                        l + 5,
                        l,
                        matches,
                    );
                    has_found_match = true;
                    if l + 5 < max_length {
                        let s = &data[l + 5..];
                        if data[0] == b' ' {
                            if l + 8 < max_length
                                && s[0] == b' '
                                && s[1] == b'o'
                                && s[2] == b'f'
                                && s[3] == b' '
                            {
                                add_match(id + 62 * n, l + 9, l, matches);
                                if l + 12 < max_length
                                    && s[4] == b't'
                                    && s[5] == b'h'
                                    && s[6] == b'e'
                                    && s[7] == b' '
                                {
                                    add_match(id + 73 * n, l + 13, l, matches);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    has_found_match
}

pub struct SearchStats {
    pub num_lookups: usize,
    pub num_matches: usize,
}

/// A candidate copy: length, distance and score.
#[derive(Clone, Copy, Default)]
pub struct HasherSearchResult {
    pub len: usize,
    pub distance: usize,
    pub score: usize,
    pub len_code_delta: i32,
}

pub const LITERAL_BYTE_SCORE: usize = 135;
pub const DISTANCE_BIT_PENALTY: usize = 30;
pub const SCORE_BASE: usize = DISTANCE_BIT_PENALTY * 8 * std::mem::size_of::<usize>();

#[inline(always)]
pub fn backward_reference_score(copy_length: usize, backward_reference_offset: usize) -> usize {
    SCORE_BASE + LITERAL_BYTE_SCORE * copy_length
        - DISTANCE_BIT_PENALTY * super::util::log2_floor_nonzero(backward_reference_offset) as usize
}

#[inline(always)]
pub fn backward_reference_score_using_last_distance(copy_length: usize) -> usize {
    LITERAL_BYTE_SCORE * copy_length + SCORE_BASE + 15
}

#[inline(always)]
pub fn backward_reference_penalty_using_last_distance(distance_short_code: usize) -> usize {
    39 + ((0x1CA10 >> (distance_short_code & 0xE)) & 0xE)
}

#[allow(clippy::too_many_arguments)]
fn test_static_dictionary_item(
    len: usize,
    word_idx: usize,
    data: &[u8],
    max_length: usize,
    max_backward: usize,
    max_distance: usize,
    out: &mut HasherSearchResult,
) -> bool {
    if len > max_length {
        return false;
    }
    let matchlen = find_match_length_with_limit(data, word_bytes(len, word_idx), len);
    if matchlen + CUTOFF_TRANSFORMS_COUNT <= len || matchlen == 0 {
        return false;
    }
    let cut = len - matchlen;
    let transform_id = (cut << 2) + ((CUTOFF_TRANSFORMS >> (cut * 6)) & 0x3F) as usize;
    let backward = max_backward + 1 + word_idx + (transform_id << size_bits(len));
    if backward > max_distance {
        return false;
    }
    let score = backward_reference_score(matchlen, backward);
    if score < out.score {
        return false;
    }
    out.len = matchlen;
    out.len_code_delta = len as i32 - matchlen as i32;
    out.distance = backward;
    out.score = score;
    true
}

/// Looks `data` up in the dictionary's hash table (the fast encoders' search).
#[allow(clippy::too_many_arguments)]
pub fn search_in_static_dictionary(
    stats: &mut SearchStats,
    data: &[u8],
    max_length: usize,
    max_backward: usize,
    max_distance: usize,
    out: &mut HasherSearchResult,
    shallow: bool,
) {
    if stats.num_matches < (stats.num_lookups >> 7) {
        return;
    }
    let mut key = hash14(data) << 1;
    for _ in 0..(if shallow { 1 } else { 2 }) {
        stats.num_lookups += 1;
        let length = HASH_LENGTHS[key] as usize;
        if length != 0 {
            let word = usize::from(u16::from_le_bytes([
                HASH_WORDS[2 * key],
                HASH_WORDS[2 * key + 1],
            ]));
            if test_static_dictionary_item(
                length,
                word,
                data,
                max_length,
                max_backward,
                max_distance,
                out,
            ) {
                stats.num_matches += 1;
            }
        }
        key += 1;
    }
}
