//! Unicode normalization forms (UAX #15): NFC, NFD, NFKC and NFKD, with quick checks.

use crate::tables::{COMPOSE, NORM, NORM_POOL};
use crate::trie::{word, Trie};
use guion_sort::ColdSort as _;

const T_NORM: Trie<&'static [u8]> = Trie::new(NORM);

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// A normalization form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

impl Form {
    pub fn from_name(name: &str) -> Option<Form> {
        match name {
            "NFC" => Some(Form::Nfc),
            "NFD" => Some(Form::Nfd),
            "NFKC" => Some(Form::Nfkc),
            "NFKD" => Some(Form::Nfkd),
            _ => None,
        }
    }

    fn compat(self) -> bool {
        matches!(self, Form::Nfkc | Form::Nfkd)
    }

    fn composes(self) -> bool {
        matches!(self, Form::Nfc | Form::Nfkc)
    }
}

/// The answer of a quick check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    Yes,
    No,
    Maybe,
}

#[inline]
fn data(c: u32) -> u32 {
    T_NORM.get32(c)
}

#[inline]
fn ccc(data: u32) -> u8 {
    (data & 0xff) as u8
}

const HAS_NFD: u32 = 1 << 8;
const HAS_NFKD: u32 = 1 << 9;
const COMPOSES_SECOND: u32 = 1 << 15;

fn qc_bits(data: u32, form: Form) -> Quick {
    let bits = match form {
        Form::Nfc => (data >> 10) & 3,
        Form::Nfkc => (data >> 12) & 3,
        _ => 0,
    };
    match bits {
        0 => Quick::Yes,
        1 => Quick::Maybe,
        _ => Quick::No,
    }
}

fn is_hangul_syllable(c: u32) -> bool {
    (S_BASE..S_BASE + S_COUNT).contains(&c)
}

/// Pushes the full decomposition of `c`, canonical or (with `compat`) compatibility.
fn decompose_into(c: u32, compat: bool, out: &mut Vec<u32>) {
    if c < 0x80 {
        out.push(c);
        return;
    }
    if is_hangul_syllable(c) {
        let s = c - S_BASE;
        out.push(L_BASE + s / N_COUNT);
        out.push(V_BASE + (s % N_COUNT) / T_COUNT);
        let t = s % T_COUNT;
        if t != 0 {
            out.push(T_BASE + t);
        }
        return;
    }
    let d = data(c);
    let flag = if compat { HAS_NFKD } else { HAS_NFD };
    if d & flag == 0 {
        out.push(c);
        return;
    }
    let at = (d >> 16) as usize;
    let nfd_len = word(NORM_POOL, at) as usize;
    if compat {
        let after = at + 1 + nfd_len;
        let nfkd_len = word(NORM_POOL, after) as usize;
        if nfkd_len != 0 {
            for i in 0..nfkd_len {
                out.push(word(NORM_POOL, after + 1 + i));
            }
            return;
        }
    }
    if nfd_len == 0 {
        out.push(c);
        return;
    }
    for i in 0..nfd_len {
        out.push(word(NORM_POOL, at + 1 + i));
    }
}

/// The primary composite of a pair, if there is one.
pub fn compose_pair(first: u32, second: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&first) && (V_BASE..V_BASE + V_COUNT).contains(&second) {
        return Some(S_BASE + ((first - L_BASE) * V_COUNT + (second - V_BASE)) * T_COUNT);
    }
    if is_hangul_syllable(first)
        && (first - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&second)
    {
        return Some(first + (second - T_BASE));
    }
    let (mut low, mut high) = (0usize, COMPOSE.len() / 12);
    while low < high {
        let mid = (low + high) / 2;
        let (a, b) = (word(COMPOSE, mid * 3), word(COMPOSE, mid * 3 + 1));
        match (a, b).cmp(&(first, second)) {
            std::cmp::Ordering::Equal => return Some(word(COMPOSE, mid * 3 + 2)),
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
        }
    }
    None
}

/// Canonical ordering: a stable sort of every run of nonzero combining classes.
fn reorder(buffer: &mut [(u32, u8)]) {
    let mut start = 0;
    while start < buffer.len() {
        if buffer[start].1 == 0 {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < buffer.len() && buffer[end].1 != 0 {
            end += 1;
        }
        if end - start > 1 {
            buffer[start..end].cold_sort_by_key(|entry| entry.1);
        }
        start = end;
    }
}

fn compose(buffer: &[(u32, u8)], out: &mut String) {
    let mut chars: Vec<u32> = Vec::with_capacity(buffer.len());
    let mut starter: Option<usize> = None;
    let mut last_class: Option<u8> = None;
    for &(c, class) in buffer {
        if let Some(at) = starter {
            let blocked = match last_class {
                Some(previous) => previous == 0 || previous >= class,
                None => false,
            };
            if !blocked {
                if let Some(composite) = compose_pair(chars[at], c) {
                    chars[at] = composite;
                    continue;
                }
            }
        }
        if class == 0 {
            starter = Some(chars.len());
            last_class = None;
        } else {
            last_class = Some(class);
        }
        chars.push(c);
    }
    for c in chars {
        if let Some(c) = char::from_u32(c) {
            out.push(c);
        }
    }
}

/// Whether a segment of the text can start at `cp`, whatever precedes it.
#[inline]
fn is_stable_starter(cp: u32, d: u32, form: Form) -> bool {
    if cp < 0x80 {
        return true;
    }
    let decomposes = if form.compat() { HAS_NFKD } else { HAS_NFD };
    if ccc(d) != 0 || d & decomposes != 0 {
        return false;
    }
    if is_hangul_syllable(cp) {
        return form.composes();
    }
    !form.composes() || (d & COMPOSES_SECOND == 0 && qc_bits(d, form) == Quick::Yes)
}

fn normalize_segment(
    segment: &str,
    form: Form,
    buffer: &mut Vec<(u32, u8)>,
    scratch: &mut Vec<u32>,
    out: &mut String,
) {
    buffer.clear();
    for c in segment.chars() {
        scratch.clear();
        decompose_into(c as u32, form.compat(), scratch);
        for &part in scratch.iter() {
            buffer.push((part, ccc(data(part))));
        }
    }
    reorder(buffer);
    if form.composes() {
        compose(buffer, out);
    } else {
        for &(c, _) in buffer.iter() {
            if let Some(c) = char::from_u32(c) {
                out.push(c);
            }
        }
    }
}

/// Normalizes `text` to `form`.
pub fn normalize(text: &str, form: Form) -> String {
    let mut out = String::with_capacity(text.len());
    let mut buffer: Vec<(u32, u8)> = Vec::new();
    let mut scratch: Vec<u32> = Vec::new();
    let mut segment_start = 0usize;
    let mut dirty = false;
    for (at, c) in text.char_indices() {
        let cp = c as u32;
        if cp < 0x80 || is_stable_starter(cp, data(cp), form) {
            if at > segment_start {
                let segment = &text[segment_start..at];
                if dirty {
                    normalize_segment(segment, form, &mut buffer, &mut scratch, &mut out);
                } else {
                    out.push_str(segment);
                }
            }
            segment_start = at;
            dirty = false;
        } else {
            dirty = true;
        }
    }
    let segment = &text[segment_start..];
    if dirty {
        normalize_segment(segment, form, &mut buffer, &mut scratch, &mut out);
    } else {
        out.push_str(segment);
    }
    out
}

/// The quick check of `text` for `form`.
pub fn quick_check(text: &str, form: Form) -> Quick {
    let mut result = Quick::Yes;
    let mut last_class = 0u8;
    let flag = if form.compat() { HAS_NFKD } else { HAS_NFD };
    for c in text.chars() {
        let cp = c as u32;
        if cp < 0x80 {
            last_class = 0;
            continue;
        }
        let d = data(cp);
        let class = ccc(d);
        if class != 0 && last_class > class {
            return Quick::No;
        }
        last_class = class;
        if is_hangul_syllable(cp) {
            if !form.composes() {
                return Quick::No;
            }
            continue;
        }
        if form.composes() {
            match qc_bits(d, form) {
                Quick::No => return Quick::No,
                Quick::Maybe => result = Quick::Maybe,
                Quick::Yes => {}
            }
        } else if d & flag != 0 {
            return Quick::No;
        }
    }
    result
}

/// Whether `text` is in `form`.
pub fn is_normalized(text: &str, form: Form) -> bool {
    match quick_check(text, form) {
        Quick::Yes => true,
        Quick::No => false,
        Quick::Maybe => normalize(text, form) == text,
    }
}

/// Whether a character is a starter (combining class 0) that has no canonical decomposition, so it stands
/// for itself in NFD.
pub fn is_nfd_starter(cp: u32) -> bool {
    if cp < 0x80 {
        return true;
    }
    let d = data(cp);
    ccc(d) == 0 && d & HAS_NFD == 0 && !is_hangul_syllable(cp)
}

/// The canonical combining class of a code point (as [`crate::props::combining_class`]).
pub fn combining_class_of(cp: u32) -> u8 {
    ccc(data(cp))
}

/// The full canonical (or compatibility) decomposition of one character, not reordered.
pub fn decompose_char(c: char, compat: bool) -> Vec<char> {
    let mut parts = Vec::new();
    decompose_into(c as u32, compat, &mut parts);
    parts.into_iter().filter_map(char::from_u32).collect()
}
