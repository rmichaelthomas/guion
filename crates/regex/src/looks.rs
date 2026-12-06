//! Zero-width assertions evaluated at a byte position of a haystack.

use crate::classes::is_word_char;
use crate::parse::Look;

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub fn prev_char(hay: &[u8], at: usize) -> Option<char> {
    if at == 0 {
        return None;
    }
    let mut start = at - 1;
    while start > 0 && at - start < 4 && hay[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    std::str::from_utf8(&hay[start..at]).ok()?.chars().next()
}

pub fn next_char(hay: &[u8], at: usize) -> Option<char> {
    if at >= hay.len() {
        return None;
    }
    let end = (at + 4).min(hay.len());
    match std::str::from_utf8(&hay[at..end]) {
        Ok(s) => s.chars().next(),
        Err(e) => std::str::from_utf8(&hay[at..at + e.valid_up_to()])
            .ok()?
            .chars()
            .next(),
    }
}

fn word_before(hay: &[u8], at: usize, unicode: bool) -> bool {
    if unicode {
        prev_char(hay, at).is_some_and(is_word_char)
    } else {
        at > 0 && is_word_byte(hay[at - 1])
    }
}

fn word_after(hay: &[u8], at: usize, unicode: bool) -> bool {
    if unicode {
        next_char(hay, at).is_some_and(is_word_char)
    } else {
        at < hay.len() && is_word_byte(hay[at])
    }
}

pub fn holds(look: Look, hay: &[u8], at: usize) -> bool {
    let len = hay.len();
    match look {
        Look::Start => at == 0,
        Look::End => at == len,
        Look::StartLF => at == 0 || hay[at - 1] == b'\n',
        Look::EndLF => at == len || hay[at] == b'\n',
        Look::StartCRLF => {
            at == 0
                || hay[at - 1] == b'\n'
                || (hay[at - 1] == b'\r' && (at == len || hay[at] != b'\n'))
        }
        Look::EndCRLF => {
            at == len || hay[at] == b'\r' || (hay[at] == b'\n' && (at == 0 || hay[at - 1] != b'\r'))
        }
        Look::WordAscii => word_before(hay, at, false) != word_after(hay, at, false),
        Look::NotWordAscii => word_before(hay, at, false) == word_after(hay, at, false),
        Look::WordUnicode => word_before(hay, at, true) != word_after(hay, at, true),
        Look::NotWordUnicode => word_before(hay, at, true) == word_after(hay, at, true),
        Look::WordStartAscii => !word_before(hay, at, false) && word_after(hay, at, false),
        Look::WordEndAscii => word_before(hay, at, false) && !word_after(hay, at, false),
        Look::WordStartUnicode => !word_before(hay, at, true) && word_after(hay, at, true),
        Look::WordEndUnicode => word_before(hay, at, true) && !word_after(hay, at, true),
        Look::WordStartHalfAscii => !word_before(hay, at, false),
        Look::WordEndHalfAscii => !word_after(hay, at, false),
        Look::WordStartHalfUnicode => !word_before(hay, at, true),
        Look::WordEndHalfUnicode => !word_after(hay, at, true),
    }
}
