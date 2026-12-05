//! Character names, lookup by name, name aliases and named sequences.

use crate::tables::*;
use crate::trie::word;
use std::collections::HashMap;
use std::sync::OnceLock;

const HANGUL_S_BASE: u32 = 0xAC00;
const HANGUL_L_COUNT: u32 = 19;
const HANGUL_V_COUNT: u32 = 21;
const HANGUL_T_COUNT: u32 = 28;
const HANGUL_S_COUNT: u32 = HANGUL_L_COUNT * HANGUL_V_COUNT * HANGUL_T_COUNT;

fn dictionary_word(id: usize) -> &'static str {
    let start = word(NAME_WORDS.get(), 1 + id) as usize;
    let end = word(NAME_WORDS.get(), 2 + id) as usize;
    let count = word(NAME_WORDS.get(), 0) as usize;
    let base = 4 * (count + 2);
    std::str::from_utf8(&NAME_WORDS.get()[base + start..base + end]).unwrap_or("")
}

fn decode_name(stream_at: usize) -> (String, usize) {
    let mut at = stream_at;
    let mut name = String::new();
    loop {
        let b = NAME_STREAM.get()[at];
        at += 1;
        if b == 0x7f {
            break;
        }
        let id = if b < 0x80 {
            usize::from(b)
        } else {
            let low = NAME_STREAM.get()[at];
            at += 1;
            127 + ((usize::from(b & 0x7f) << 8) | usize::from(low))
        };
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(dictionary_word(id));
    }
    (name, at)
}

fn name_cp(index: usize) -> u32 {
    let at = index * 3;
    u32::from(NAME_CPS.get()[at])
        | (u32::from(NAME_CPS.get()[at + 1]) << 8)
        | (u32::from(NAME_CPS.get()[at + 2]) << 16)
}

fn stored_name(cp: u32) -> Option<String> {
    let (mut low, mut high) = (0usize, NAME_COUNT);
    while low < high {
        let mid = (low + high) / 2;
        match name_cp(mid).cmp(&cp) {
            std::cmp::Ordering::Equal => {
                let block = mid / 32;
                let mut at = word(NAME_BLOCKS.get(), block) as usize;
                for _ in 0..mid % 32 {
                    at = decode_name(at).1;
                }
                return Some(decode_name(at).0);
            }
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
        }
    }
    None
}

/// The Name property of a code point: its name from the Unicode Character Database, `CJK UNIFIED
/// IDEOGRAPH-4E00` style names for the ranges named by rule, `HANGUL SYLLABLE GA`. `None` for a code point
/// with no name (controls, unassigned, private use, surrogates, noncharacters).
pub fn name(c: char) -> Option<String> {
    let cp = c as u32;
    if (HANGUL_S_BASE..HANGUL_S_BASE + HANGUL_S_COUNT).contains(&cp) {
        let s = cp - HANGUL_S_BASE;
        let l = (s / (HANGUL_V_COUNT * HANGUL_T_COUNT)) as usize;
        let v = ((s % (HANGUL_V_COUNT * HANGUL_T_COUNT)) / HANGUL_T_COUNT) as usize;
        let t = (s % HANGUL_T_COUNT) as usize;
        return Some(format!(
            "HANGUL SYLLABLE {}{}{}",
            JAMO_L[l], JAMO_V[v], JAMO_T[t]
        ));
    }
    for (low, high, prefix) in NAME_PATTERNS.iter() {
        if (*low..=*high).contains(&cp) {
            return Some(format!("{prefix}{cp:04X}"));
        }
    }
    stored_name(cp)
}

fn index() -> &'static HashMap<String, u32> {
    static INDEX: OnceLock<HashMap<String, u32>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut map = HashMap::with_capacity(NAME_COUNT + NAME_ALIASES.len());
        let mut at = 0usize;
        for i in 0..NAME_COUNT {
            let (name, next) = decode_name(at);
            at = next;
            map.insert(name, name_cp(i));
        }
        for (alias, cp) in NAME_ALIASES.iter() {
            map.entry((*alias).to_owned()).or_insert(*cp);
        }
        map
    })
}

fn hangul_syllable(rest: &str) -> Option<char> {
    // Match the longest jamo short names: L (up to 2 letters... "SS" "GG"), V, T.
    for (l, lname) in JAMO_L.iter().enumerate() {
        let Some(after_l) = rest.strip_prefix(lname) else {
            continue;
        };
        for (v, vname) in JAMO_V.iter().enumerate() {
            let Some(after_v) = after_l.strip_prefix(vname) else {
                continue;
            };
            for (t, tname) in JAMO_T.iter().enumerate() {
                if after_v == *tname {
                    let cp = HANGUL_S_BASE
                        + (l as u32 * HANGUL_V_COUNT + v as u32) * HANGUL_T_COUNT
                        + t as u32;
                    return char::from_u32(cp);
                }
            }
        }
    }
    None
}

/// What a name stands for: one character or a named sequence of several.
pub fn lookup(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    let upper = upper.trim();
    if let Some(rest) = upper.strip_prefix("HANGUL SYLLABLE ") {
        if let Some(c) = hangul_syllable(rest) {
            return Some(c.to_string());
        }
    }
    for (low, high, prefix) in NAME_PATTERNS.iter() {
        if let Some(hex) = upper.strip_prefix(prefix) {
            if hex.len() >= 4
                && hex
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
            {
                if let Ok(cp) = u32::from_str_radix(hex, 16) {
                    if (*low..=*high).contains(&cp) {
                        return char::from_u32(cp).map(String::from);
                    }
                }
            }
        }
    }
    if let Some(cp) = index().get(upper) {
        return char::from_u32(*cp).map(String::from);
    }
    NAMED_SEQUENCES
        .binary_search_by(|(sequence, _)| (*sequence).cmp(upper))
        .ok()
        .map(|at| {
            NAMED_SEQUENCES[at]
                .1
                .iter()
                .filter_map(|cp| char::from_u32(*cp))
                .collect()
        })
}

/// The name aliases (control names, abbreviations, corrections) of a code point.
pub fn aliases(c: char) -> Vec<&'static str> {
    NAME_ALIASES
        .iter()
        .filter(|(_, cp)| *cp == c as u32)
        .map(|(alias, _)| *alias)
        .collect()
}
