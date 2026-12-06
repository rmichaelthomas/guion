//! Case mapping and case folding: simple and full mappings, the context-sensitive Final_Sigma, the
//! Turkish, Azerbaijani and Lithuanian tailorings of SpecialCasing, titlecasing at word boundaries and
//! caseless matching.

use crate::normalize::{normalize, Form};
use crate::props::{combining_class, has_binary, is_case_ignorable, is_cased};
use crate::tables::*;
use crate::trie::Trie;

const T_CASE: Trie = Trie::new(&CASE);

const FULL_LOWER_FLAG: u16 = 1;
const FULL_UPPER_FLAG: u16 = 2;
const FULL_TITLE_FLAG: u16 = 4;
const FULL_FOLD_FLAG: u16 = 8;
const CONDITIONAL_FLAG: u16 = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lower,
    Upper,
    Title,
}

/// The languages whose tailorings differ from the root mapping.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tailoring {
    Root,
    Turkic,
    Lithuanian,
}

fn tailoring(language: &str) -> (Tailoring, &'static str) {
    let primary = language
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match primary.as_str() {
        "tr" => (Tailoring::Turkic, "tr"),
        "az" => (Tailoring::Turkic, "az"),
        "lt" => (Tailoring::Lithuanian, "lt"),
        _ => (Tailoring::Root, ""),
    }
}

#[inline]
fn record(cp: u32) -> (u16, i32, i32, i32, i32) {
    CASE_RECORDS[usize::from(T_CASE.get16(cp))]
}

#[inline]
fn shifted(c: char, delta: i32) -> char {
    char::from_u32((c as i64 + i64::from(delta)) as u32).unwrap_or(c)
}

fn full_list(table: &'static [(u32, &'static [u32])], cp: u32) -> Option<&'static [u32]> {
    table
        .binary_search_by(|(key, _)| key.cmp(&cp))
        .ok()
        .map(|at| table[at].1)
}

fn push_all(out: &mut String, list: &[u32]) {
    for &cp in list {
        if let Some(c) = char::from_u32(cp) {
            out.push(c);
        }
    }
}

fn before(text: &str, at: usize) -> impl Iterator<Item = char> + '_ {
    text[..at].chars().rev()
}

fn after(text: &str, at: usize, len: usize) -> impl Iterator<Item = char> + '_ {
    text[at + len..].chars()
}

fn context_holds(context: &str, text: &str, at: usize, c: char) -> bool {
    match context {
        "Final_Sigma" => {
            let preceded = before(text, at)
                .find(|&p| !is_case_ignorable(p))
                .is_some_and(is_cased);
            let followed = after(text, at, c.len_utf8())
                .find(|&n| !is_case_ignorable(n))
                .is_some_and(is_cased);
            preceded && !followed
        }
        "After_Soft_Dotted" => {
            for p in before(text, at) {
                if has_binary(p, BIN_SOFT_DOTTED) {
                    return true;
                }
                let class = combining_class(p);
                if class == 0 || class == 230 {
                    return false;
                }
            }
            false
        }
        "More_Above" => {
            for n in after(text, at, c.len_utf8()) {
                match combining_class(n) {
                    230 => return true,
                    0 => return false,
                    _ => {}
                }
            }
            false
        }
        "Before_Dot" | "Not_Before_Dot" => {
            let mut found = false;
            for n in after(text, at, c.len_utf8()) {
                if n == '\u{307}' {
                    found = true;
                    break;
                }
                let class = combining_class(n);
                if class == 0 || class == 230 {
                    break;
                }
            }
            found == (context == "Before_Dot")
        }
        "After_I" => {
            for p in before(text, at) {
                if p == 'I' {
                    return true;
                }
                let class = combining_class(p);
                if class == 0 || class == 230 {
                    return false;
                }
            }
            false
        }
        _ => false,
    }
}

fn conditional(
    text: &str,
    at: usize,
    c: char,
    language: &str,
    mode: Mode,
) -> Option<&'static [u32]> {
    let cp = c as u32;
    for (entry_cp, entry_language, context, lower, title, upper) in CONDITIONAL_CASING.iter() {
        if *entry_cp != cp {
            continue;
        }
        if !entry_language.is_empty() && *entry_language != language {
            continue;
        }
        if !context.is_empty() && !context_holds(context, text, at, c) {
            continue;
        }
        return Some(match mode {
            Mode::Lower => lower,
            Mode::Title => title,
            Mode::Upper => upper,
        });
    }
    None
}

fn map_char(text: &str, at: usize, c: char, mode: Mode, language: &str, out: &mut String) {
    let cp = c as u32;
    let (flags, lower, upper, title, _) = record(cp);
    if flags & CONDITIONAL_FLAG != 0 {
        if let Some(list) = conditional(text, at, c, language, mode) {
            push_all(out, list);
            return;
        }
    }
    let (flag, table, delta) = match mode {
        Mode::Lower => (FULL_LOWER_FLAG, &FULL_LOWER[..], lower),
        Mode::Upper => (FULL_UPPER_FLAG, &FULL_UPPER[..], upper),
        Mode::Title => (FULL_TITLE_FLAG, &FULL_TITLE[..], title),
    };
    if flags & flag != 0 {
        if let Some(list) = full_list(table, cp) {
            push_all(out, list);
            return;
        }
    }
    out.push(shifted(c, delta));
}

fn needs_tailoring(tailoring: Tailoring) -> bool {
    tailoring != Tailoring::Root
}

/// Lowercases `text` with the full mapping, Final_Sigma and the tailoring of `language` (a BCP 47 tag; only
/// `tr`, `az` and `lt` differ from the root).
pub fn to_lower(text: &str, language: &str) -> String {
    let (kind, tag) = tailoring(language);
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c.is_ascii() && !needs_tailoring(kind) {
            out.push(c.to_ascii_lowercase());
        } else {
            map_char(text, at, c, Mode::Lower, tag, &mut out);
        }
    }
    out
}

/// Uppercases `text` with the full mapping and the tailoring of `language`.
pub fn to_upper(text: &str, language: &str) -> String {
    let (kind, tag) = tailoring(language);
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c.is_ascii() && !needs_tailoring(kind) {
            out.push(c.to_ascii_uppercase());
        } else {
            map_char(text, at, c, Mode::Upper, tag, &mut out);
        }
    }
    out
}

/// Titlecases `text`: at each word boundary the first cased character takes its titlecase mapping and the
/// rest of the word is lowercased (Unicode 3.13, toTitlecase).
pub fn to_title(text: &str, language: &str) -> String {
    let (_, tag) = tailoring(language);
    let breaks = crate::segment::word_breaks(text);
    let mut out = String::with_capacity(text.len());
    for pair in breaks.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let mut seen_cased = false;
        for (offset, c) in text[start..end].char_indices() {
            let at = start + offset;
            if !seen_cased && is_cased(c) {
                seen_cased = true;
                map_char(text, at, c, Mode::Title, tag, &mut out);
            } else if seen_cased {
                map_char(text, at, c, Mode::Lower, tag, &mut out);
            } else {
                out.push(c);
            }
        }
    }
    out
}

/// Full case folding (CaseFolding.txt status C and F): the form for caseless comparison.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        let cp = c as u32;
        let (flags, _, _, _, fold) = record(cp);
        if flags & FULL_FOLD_FLAG != 0 {
            if let Some(list) = full_list(&FULL_FOLD, cp) {
                push_all(&mut out, list);
                continue;
            }
        }
        out.push(shifted(c, fold));
    }
    out
}

/// The simple case folding of one character (status C and S).
pub fn fold_simple_char(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        shifted(c, record(c as u32).4)
    }
}

/// Simple case folding (status C and S): one character for one.
pub fn fold_simple(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_ascii_lowercase()
            } else {
                shifted(c, record(c as u32).4)
            }
        })
        .collect()
}

/// Full case folding with the Turkic mappings (status T) for the dotted and dotless i.
pub fn fold_turkic(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if let Some((_, to)) = FOLD_TURKIC.iter().find(|(from, _)| *from == c as u32) {
            push_all(&mut out, &[*to]);
        } else {
            out.push_str(&fold(c.encode_utf8(&mut [0; 4])));
        }
    }
    out
}

/// Canonical caseless matching (Unicode D145): `NFD(fold(NFD(x)))` agree.
pub fn caseless_eq(left: &str, right: &str) -> bool {
    let key = |text: &str| normalize(&fold(&normalize(text, Form::Nfd)), Form::Nfd);
    key(left) == key(right)
}

/// Compatibility caseless matching (D146): `NFKD(fold(NFKD(fold(NFD(x)))))` agree.
pub fn compat_caseless_eq(left: &str, right: &str) -> bool {
    let key = |text: &str| {
        let step = fold(&normalize(
            &normalize(&fold(&normalize(text, Form::Nfd)), Form::Nfkd),
            Form::Nfkd,
        ));
        normalize(&step, Form::Nfkd)
    };
    key(left) == key(right)
}
