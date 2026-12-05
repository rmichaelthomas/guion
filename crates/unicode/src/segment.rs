//! Text segmentation (UAX #29): grapheme cluster, word and sentence boundaries.
//!
//! Each function returns the byte offsets of the boundaries, starting with 0 and ending with the length of
//! the text; an empty text has just `[0]`.

use crate::tables::*;
use crate::trie::Trie;

pub(crate) const T_SEG: Trie = Trie::new(&SEG);

#[inline]
pub(crate) fn seg(c: char) -> u32 {
    T_SEG.get32(c as u32)
}

#[inline]
fn gcb(value: u32) -> u8 {
    (value & 31) as u8
}
#[inline]
fn wb(value: u32) -> u8 {
    ((value >> 5) & 31) as u8
}
#[inline]
fn sb(value: u32) -> u8 {
    ((value >> 10) & 31) as u8
}
#[inline]
fn incb(value: u32) -> u8 {
    ((value >> 21) & 3) as u8
}
#[inline]
fn ext_pict(value: u32) -> bool {
    value >> 23 & 1 == 1
}

// ---- grapheme clusters ----------------------------------------------------------------------------------

/// The grapheme cluster boundaries of `text`.
pub fn grapheme_breaks(text: &str) -> Vec<usize> {
    let mut out = Vec::with_capacity(text.len() / 2 + 2);
    out.push(0);
    let mut chars = text.char_indices();
    let Some((_, first)) = chars.next() else {
        return out;
    };
    let mut prev_value = seg(first);
    let mut prev_ascii = (first as u32) < 0x80;
    let mut prev_char = first;
    let mut pict = 0u8; // 0 none, 1 ExtPict Extend*, 2 after ZWJ
    let mut incb_state = 0u8;
    let mut ri_run = 0u32;
    let update = |pict: &mut u8, incb_state: &mut u8, ri_run: &mut u32, value: u32| {
        let class = gcb(value);
        *ri_run = if class == GCB_RI { *ri_run + 1 } else { 0 };
        *pict = if ext_pict(value) || (*pict == 1 && class == GCB_EX) {
            1
        } else if *pict == 1 && class == GCB_ZWJ {
            2
        } else {
            0
        };
        match incb(value) {
            3 => *incb_state = 2,
            2 => {}
            _ => *incb_state = 0,
        }
    };
    update(&mut pict, &mut incb_state, &mut ri_run, prev_value);
    for (at, c) in chars {
        let value = seg(c);
        let cur_ascii = (c as u32) < 0x80;
        let no_break = if prev_ascii && cur_ascii {
            prev_char == '\r' && c == '\n'
        } else {
            let (p, q) = (gcb(prev_value), gcb(value));
            if p == GCB_CR && q == GCB_LF {
                true
            } else if matches!(p, GCB_CN | GCB_CR | GCB_LF) || matches!(q, GCB_CN | GCB_CR | GCB_LF)
            {
                false
            } else {
                (p == GCB_L && matches!(q, GCB_L | GCB_V | GCB_LV | GCB_LVT))
                    || (matches!(p, GCB_LV | GCB_V) && matches!(q, GCB_V | GCB_T))
                    || (matches!(p, GCB_LVT | GCB_T) && q == GCB_T)
                    || matches!(q, GCB_EX | GCB_ZWJ | GCB_SM)
                    || p == GCB_PP
                    || (incb(value) == 1 && incb_state == 2)
                    || (p == GCB_ZWJ && pict == 2 && ext_pict(value))
                    || (p == GCB_RI && q == GCB_RI && ri_run % 2 == 1)
            }
        };
        if !no_break {
            out.push(at);
        }
        update(&mut pict, &mut incb_state, &mut ri_run, value);
        prev_value = value;
        prev_ascii = cur_ascii;
        prev_char = c;
    }
    out.push(text.len());
    out
}

// ---- words ------------------------------------------------------------------------------------------------

fn is_newline(class: u8) -> bool {
    matches!(class, WB_CR | WB_LF | WB_NL)
}

fn is_ignorable(class: u8) -> bool {
    matches!(class, WB_EXTEND | WB_FO | WB_ZWJ)
}

fn is_ahletter(class: u8) -> bool {
    matches!(class, WB_LE | WB_HL)
}

fn is_midnumletq(class: u8) -> bool {
    matches!(class, WB_MB | WB_SQ)
}

/// The word boundaries of `text`.
pub fn word_breaks(text: &str) -> Vec<usize> {
    let mut offsets: Vec<usize> = Vec::new();
    let mut values: Vec<u32> = Vec::new();
    for (at, c) in text.char_indices() {
        offsets.push(at);
        values.push(seg(c));
    }
    let n = values.len();
    let class = |i: usize| wb(values[i]);
    let mut out = vec![0];
    if n == 0 {
        return out;
    }
    // The index of the last non-ignorable character at or before `i`, stopping at a newline.
    let effective_back = |mut i: usize| -> Option<usize> {
        loop {
            let c = class(i);
            if !is_ignorable(c) {
                return Some(i);
            }
            if i == 0 {
                return None;
            }
            i -= 1;
        }
    };
    let next_effective = |mut i: usize| -> Option<usize> {
        i += 1;
        while i < n && is_ignorable(class(i)) {
            i += 1;
        }
        (i < n).then_some(i)
    };
    for i in 1..n {
        let (p, q) = (class(i - 1), class(i));
        let no_break = (|| {
            if p == WB_CR && q == WB_LF {
                return true;
            }
            if is_newline(p) || is_newline(q) {
                return false;
            }
            if p == WB_ZWJ && ext_pict(values[i]) {
                return true;
            }
            if p == WB_WSEGSPACE && q == WB_WSEGSPACE {
                return true;
            }
            if is_ignorable(q) {
                return true;
            }
            // WB4: look through ignorables before.
            let Some(a) = effective_back(i - 1) else {
                return false;
            };
            let pa = class(a);
            if is_newline(pa) {
                return false;
            }
            let ahead = || next_effective(i).map(class);
            let behind = || {
                if a == 0 {
                    None
                } else {
                    effective_back(a - 1).map(class)
                }
            };
            if is_ahletter(pa) && is_ahletter(q) {
                return true;
            }
            if is_ahletter(pa)
                && (q == WB_ML || is_midnumletq(q))
                && ahead().is_some_and(is_ahletter)
            {
                return true;
            }
            if (pa == WB_ML || is_midnumletq(pa))
                && is_ahletter(q)
                && behind().is_some_and(is_ahletter)
            {
                return true;
            }
            if pa == WB_HL && q == WB_SQ {
                return true;
            }
            if pa == WB_HL && q == WB_DQ && ahead() == Some(WB_HL) {
                return true;
            }
            if pa == WB_DQ && q == WB_HL && behind() == Some(WB_HL) {
                return true;
            }
            if pa == WB_NU && q == WB_NU {
                return true;
            }
            if is_ahletter(pa) && q == WB_NU {
                return true;
            }
            if pa == WB_NU && is_ahletter(q) {
                return true;
            }
            if (pa == WB_MN || is_midnumletq(pa)) && q == WB_NU && behind() == Some(WB_NU) {
                return true;
            }
            if pa == WB_NU && (q == WB_MN || is_midnumletq(q)) && ahead() == Some(WB_NU) {
                return true;
            }
            if pa == WB_KA && q == WB_KA {
                return true;
            }
            if (is_ahletter(pa) || matches!(pa, WB_NU | WB_KA | WB_EX)) && q == WB_EX {
                return true;
            }
            if pa == WB_EX && (is_ahletter(q) || matches!(q, WB_NU | WB_KA)) {
                return true;
            }
            if pa == WB_RI && q == WB_RI {
                // Count the regional indicators before, looking through ignorables.
                let mut count = 0;
                let mut j = a as isize;
                while j >= 0 {
                    let cj = class(j as usize);
                    if cj == WB_RI {
                        count += 1;
                    } else if !is_ignorable(cj) {
                        break;
                    }
                    j -= 1;
                }
                return count % 2 == 1;
            }
            false
        })();
        if !no_break {
            out.push(offsets[i]);
        }
    }
    out.push(text.len());
    out
}

// ---- sentences ----------------------------------------------------------------------------------------------

fn is_parasep(class: u8) -> bool {
    matches!(class, SB_SE | SB_CR | SB_LF)
}

fn is_saterm(class: u8) -> bool {
    matches!(class, SB_ST | SB_AT)
}

/// The sentence boundaries of `text`.
pub fn sentence_breaks(text: &str) -> Vec<usize> {
    let mut offsets: Vec<usize> = Vec::new();
    let mut classes: Vec<u8> = Vec::new();
    for (at, c) in text.char_indices() {
        offsets.push(at);
        classes.push(sb(seg(c)));
    }
    let n = classes.len();
    let mut out = vec![0];
    if n == 0 {
        return out;
    }
    let skippable = |class: u8| matches!(class, SB_EX | SB_FO);
    // Effective previous index (skipping Extend and Format) at or before `i`; `None` when there is none.
    let back = |start: usize| -> Option<usize> {
        let mut i = start;
        loop {
            if !skippable(classes[i]) {
                // Extend and Format after a paragraph separator stand alone.
                return Some(if i != start && is_parasep(classes[i]) {
                    start
                } else {
                    i
                });
            }
            if i == 0 {
                return Some(start);
            }
            i -= 1;
        }
    };
    for i in 1..n {
        let (p, q) = (classes[i - 1], classes[i]);
        if p == SB_CR && q == SB_LF {
            continue;
        }
        if is_parasep(p) {
            out.push(offsets[i]);
            continue;
        }
        if skippable(q) {
            continue;
        }
        let Some(k) = back(i - 1) else {
            out.push(offsets[i]);
            continue;
        };
        if is_parasep(classes[k]) {
            // Extend or Format right after a paragraph separator stand alone.
            out.push(offsets[i]);
            continue;
        }
        let prev = |j: usize| if j == 0 { None } else { back(j - 1) };
        let ck = classes[k];
        let decided = (|| {
            // SB6
            if ck == SB_AT && q == SB_NU {
                return Some(false);
            }
            // SB7
            if ck == SB_AT && q == SB_UP {
                if let Some(before) = prev(k) {
                    if matches!(classes[before], SB_UP | SB_LO) {
                        return Some(false);
                    }
                }
            }
            // Find SATerm Close* Sp* ending at k.
            let mut j = k;
            let mut had_space = false;
            while classes[j] == SB_SP {
                had_space = true;
                match prev(j) {
                    Some(b) => j = b,
                    None => return None,
                }
            }
            let mut had_close = false;
            while classes[j] == SB_CL {
                had_close = true;
                match prev(j) {
                    Some(b) => j = b,
                    None => return None,
                }
            }
            let _ = had_close;
            if !is_saterm(classes[j]) {
                return None;
            }
            // SB8
            if classes[j] == SB_AT {
                let mut m = i;
                loop {
                    let cm = classes[m];
                    if cm == SB_LO {
                        return Some(false);
                    }
                    if matches!(cm, SB_LE | SB_UP) || is_parasep(cm) || is_saterm(cm) {
                        break;
                    }
                    m += 1;
                    if m >= n {
                        break;
                    }
                }
            }
            // SB8a
            if matches!(q, SB_SC | SB_ST | SB_AT) {
                return Some(false);
            }
            // SB9
            if !had_space && (q == SB_CL || q == SB_SP || is_parasep(q)) {
                return Some(false);
            }
            // SB10
            if q == SB_SP || is_parasep(q) {
                return Some(false);
            }
            // SB11
            Some(true)
        })();
        if decided == Some(true) {
            out.push(offsets[i]);
        }
    }
    out.push(text.len());
    out
}

/// The grapheme clusters of `text`.
pub fn graphemes(text: &str) -> Vec<&str> {
    split(text, &grapheme_breaks(text))
}

/// The words (and the text between them) of `text`.
pub fn words(text: &str) -> Vec<&str> {
    split(text, &word_breaks(text))
}

/// The sentences of `text`.
pub fn sentences(text: &str) -> Vec<&str> {
    split(text, &sentence_breaks(text))
}

fn split<'a>(text: &'a str, breaks: &[usize]) -> Vec<&'a str> {
    breaks
        .windows(2)
        .map(|pair| &text[pair[0]..pair[1]])
        .collect()
}
