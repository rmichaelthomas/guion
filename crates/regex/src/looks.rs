//! Zero-width assertions evaluated at a byte position of a haystack.

use crate::classes::is_word_char;
use crate::parse::Look;

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The scalar value whose last byte is just before `at`; `None` at the start or when the bytes
/// there are not the end of a well-formed sequence.
pub fn prev_char(hay: &[u8], at: usize) -> Option<char> {
    if at == 0 {
        return None;
    }
    let last = hay[at - 1];
    if last < 0x80 {
        return Some(char::from(last));
    }
    let mut start = at - 1;
    while start > 0 && at - start < 4 && hay[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    decode(&hay[start..at])
}

/// The scalar value that starts at `at`; `None` at the end or at an ill-formed sequence.
pub fn next_char(hay: &[u8], at: usize) -> Option<char> {
    let first = *hay.get(at)?;
    if first < 0x80 {
        return Some(char::from(first));
    }
    let width = match first {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return None,
    };
    decode(hay.get(at..at + width)?)
}

/// The one scalar value that `bytes` is exactly, if it is one.
fn decode(bytes: &[u8]) -> Option<char> {
    let cont = |b: u8| (b & 0xC0 == 0x80).then_some(u32::from(b & 0x3F));
    let value = match *bytes {
        [a] if a < 0x80 => u32::from(a),
        [a @ 0xC2..=0xDF, b] => (u32::from(a & 0x1F) << 6) | cont(b)?,
        [a @ 0xE0..=0xEF, b, c] => {
            let v = (u32::from(a & 0x0F) << 12) | (cont(b)? << 6) | cont(c)?;
            (v >= 0x800).then_some(v)?
        }
        [a @ 0xF0..=0xF4, b, c, d] => {
            let v = (u32::from(a & 0x07) << 18) | (cont(b)? << 12) | (cont(c)? << 6) | cont(d)?;
            (v >= 0x10000).then_some(v)?
        }
        _ => return None,
    };
    char::from_u32(value)
}

/// Whether `at` is in the middle of a UTF-8 sequence.
pub(crate) fn inside_char(hay: &[u8], at: usize) -> bool {
    at > 0 && at < hay.len() && hay[at] & 0xC0 == 0x80
}

/// Whether the character that ends at `at` is a word character.
pub(crate) fn word_before_unicode(hay: &[u8], at: usize) -> bool {
    word_before(hay, at, true)
}

/// Whether the character that starts at `at` is a word character.
pub(crate) fn word_after_unicode(hay: &[u8], at: usize) -> bool {
    word_after(hay, at, true)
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

/// What the two sides of one position are, worked out when first asked: Unicode word boundaries
/// are asked of the same position by every thread that reaches it.
pub struct Sides {
    at: usize,
    before: u8,
    after: u8,
}

impl Sides {
    pub fn new() -> Self {
        Sides {
            at: usize::MAX,
            before: 2,
            after: 2,
        }
    }

    fn word_before(&mut self, hay: &[u8], at: usize) -> bool {
        self.reset(at);
        if self.before == 2 {
            self.before = u8::from(word_before(hay, at, true));
        }
        self.before == 1
    }

    fn word_after(&mut self, hay: &[u8], at: usize) -> bool {
        self.reset(at);
        if self.after == 2 {
            self.after = u8::from(word_after(hay, at, true));
        }
        self.after == 1
    }

    fn reset(&mut self, at: usize) {
        if self.at != at {
            *self = Sides {
                at,
                before: 2,
                after: 2,
            };
        }
    }
}

impl Default for Sides {
    fn default() -> Self {
        Self::new()
    }
}

/// `holds` with the Unicode word sides of the position remembered in `sides`.
pub fn holds_with(look: Look, hay: &[u8], at: usize, sides: &mut Sides) -> bool {
    match look {
        Look::WordUnicode => sides.word_before(hay, at) != sides.word_after(hay, at),
        // Not a boundary does not hold inside a character, where there is no boundary to deny.
        Look::NotWordUnicode => {
            !inside_char(hay, at) && sides.word_before(hay, at) == sides.word_after(hay, at)
        }
        Look::WordStartUnicode => !sides.word_before(hay, at) && sides.word_after(hay, at),
        Look::WordEndUnicode => sides.word_before(hay, at) && !sides.word_after(hay, at),
        Look::WordStartHalfUnicode => !sides.word_before(hay, at),
        Look::WordEndHalfUnicode => !sides.word_after(hay, at),
        other => holds(other, hay, at),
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
        Look::NotWordUnicode => {
            !inside_char(hay, at) && word_before(hay, at, true) == word_after(hay, at, true)
        }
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
