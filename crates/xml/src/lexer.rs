//! The tokenizer: one markup construct or one run of character data at a time, over decoded text.
//!
//! It is resumable: given text that may end mid-construct (`eof == false`), it answers
//! [`Lexed::NeedMore`] instead of an error, and the caller lexes again from the same position once
//! more text has arrived. Spans are byte offsets into the text it was given.

use crate::chars::{is_char, is_name_char, is_name_start, is_space_byte};
use crate::error::{Limits, DOCTYPE, LIMIT, PARSE};
use std::ops::Range;

pub(crate) type Span = Range<usize>;

#[derive(Debug, Clone)]
pub(crate) struct RawAttr {
    /// From the first whitespace before the name to the closing quote.
    pub whole: Span,
    pub name: Span,
    /// Inside the quotes.
    pub value: Span,
    pub quote: u8,
}

#[derive(Debug)]
pub(crate) enum Token {
    /// Character data and references up to the next `<`.
    Text {
        span: Span,
        all_space: bool,
    },
    CData {
        span: Span,
        content: Span,
    },
    Comment {
        span: Span,
        content: Span,
    },
    Pi {
        span: Span,
        target: Span,
        data: Span,
    },
    XmlDecl {
        span: Span,
        encoding: Option<Span>,
    },
    Doctype {
        span: Span,
    },
    StartTag {
        span: Span,
        name: Span,
        attrs: Vec<RawAttr>,
        tail: Span,
        empty: bool,
    },
    EndTag {
        span: Span,
        name: Span,
    },
}

#[derive(Debug)]
pub(crate) enum Lexed {
    Token(Token),
    NeedMore,
    End,
}

#[derive(Debug)]
pub(crate) struct LexError {
    pub code: &'static str,
    pub message: String,
    pub offset: usize,
}

fn err(code: &'static str, message: impl Into<String>, offset: usize) -> LexError {
    LexError {
        code,
        message: message.into(),
        offset,
    }
}

type LexResult<T> = Result<T, LexError>;

/// What stops a scan that ran out of text: wait for more, or fail.
enum Out {
    More,
    Err(LexError),
}

impl From<LexError> for Out {
    fn from(error: LexError) -> Self {
        Out::Err(error)
    }
}

pub(crate) struct Lexer<'a> {
    pub text: &'a str,
    pub bytes: &'a [u8],
    pub eof: bool,
    pub limits: &'a Limits,
}

impl<'a> Lexer<'a> {
    pub fn new(text: &'a str, eof: bool, limits: &'a Limits) -> Self {
        Lexer {
            text,
            bytes: text.as_bytes(),
            eof,
            limits,
        }
    }

    fn end(&self, at: usize) -> Out {
        if self.eof {
            Out::Err(err(PARSE, "the document ends inside markup", at))
        } else {
            Out::More
        }
    }

    /// Lexes the construct at `pos`. `document_start` says `pos` is the very start of the
    /// document, the only place an XML declaration may be.
    pub fn next(&self, pos: usize, document_start: bool) -> LexResult<Lexed> {
        if pos >= self.bytes.len() {
            return Ok(if self.eof {
                Lexed::End
            } else {
                Lexed::NeedMore
            });
        }
        let result = if self.bytes[pos] == b'<' {
            self.markup(pos, document_start)
        } else {
            self.text_run(pos)
        };
        match result {
            Ok(token) => Ok(Lexed::Token(token)),
            Err(Out::More) => Ok(Lexed::NeedMore),
            Err(Out::Err(error)) => Err(error),
        }
    }

    fn char_at(&self, at: usize) -> char {
        self.text[at..].chars().next().unwrap()
    }

    fn check_chars(&self, span: Span) -> LexResult<()> {
        let slice = &self.bytes[span.clone()];
        let mut index = 0;
        while index < slice.len() {
            let b = slice[index];
            if (0x20..0x80).contains(&b) {
                index += 1;
                continue;
            }
            if b < 0x80 {
                if !matches!(b, b'\t' | b'\n' | b'\r') {
                    return Err(err(
                        PARSE,
                        format!("character U+{b:04X} is not allowed in XML"),
                        span.start + index,
                    ));
                }
                index += 1;
                continue;
            }
            let c = self.char_at(span.start + index);
            if !is_char(c) {
                return Err(err(
                    PARSE,
                    format!("character U+{:04X} is not allowed in XML", c as u32),
                    span.start + index,
                ));
            }
            index += c.len_utf8();
        }
        Ok(())
    }

    fn text_run(&self, pos: usize) -> Result<Token, Out> {
        let bytes = self.bytes;
        let mut index = pos;
        let mut all_space = true;
        let max = self.limits.max_text_bytes;
        loop {
            if index >= bytes.len() {
                if !self.eof {
                    if index - pos > max {
                        return Err(Out::Err(err(
                            LIMIT,
                            format!("max_text_bytes ({max}) exceeded by a text run"),
                            pos,
                        )));
                    }
                    return Err(Out::More);
                }
                break;
            }
            let b = bytes[index];
            match b {
                b'<' => break,
                b'&' => {
                    all_space = false;
                    index = self.reference(index)?;
                    continue;
                }
                b']' => {
                    all_space = false;
                    if bytes.len() >= index + 3 {
                        if &bytes[index..index + 3] == b"]]>" {
                            return Err(Out::Err(err(
                                PARSE,
                                "`]]>` is not allowed in character data",
                                index,
                            )));
                        }
                    } else if !self.eof {
                        return Err(Out::More);
                    }
                    index += 1;
                }
                b' ' | b'\t' | b'\n' | b'\r' => index += 1,
                0x20..=0x7F => {
                    all_space = false;
                    index += 1;
                }
                0x00..=0x1F => {
                    return Err(Out::Err(err(
                        PARSE,
                        format!("character U+{b:04X} is not allowed in XML"),
                        index,
                    )));
                }
                _ => {
                    all_space = false;
                    let c = self.char_at(index);
                    if !is_char(c) {
                        return Err(Out::Err(err(
                            PARSE,
                            format!("character U+{:04X} is not allowed in XML", c as u32),
                            index,
                        )));
                    }
                    index += c.len_utf8();
                }
            }
            if index - pos > max {
                return Err(Out::Err(err(
                    LIMIT,
                    format!("max_text_bytes ({max}) exceeded by a text run"),
                    pos,
                )));
            }
        }
        Ok(Token::Text {
            span: pos..index,
            all_space,
        })
    }

    /// Checks the reference at `at` (an `&`) and returns the offset after its `;`.
    fn reference(&self, at: usize) -> Result<usize, Out> {
        let bytes = self.bytes;
        let mut index = at + 1;
        if index >= bytes.len() {
            return Err(self.end(at));
        }
        if bytes[index] == b'#' {
            index += 1;
            let hex = bytes.get(index) == Some(&b'x');
            if hex {
                index += 1;
            }
            let digits_start = index;
            let radix: u32 = if hex { 16 } else { 10 };
            let mut value: u32 = 0;
            while index < bytes.len() && (bytes[index] as char).is_digit(radix) {
                // Leading zeros are allowed; anything past U+10FFFF saturates and is refused below.
                let digit = (bytes[index] as char).to_digit(radix).unwrap();
                value = value
                    .saturating_mul(radix)
                    .saturating_add(digit)
                    .min(0x11_0000);
                index += 1;
            }
            if index >= bytes.len() {
                return Err(self.end(at));
            }
            if index == digits_start || bytes[index] != b';' {
                return Err(Out::Err(err(
                    PARSE,
                    "a character reference must be `&#digits;` or `&#xhex;`",
                    at,
                )));
            }
            let digits = &self.text[digits_start..index];
            match char::from_u32(value) {
                Some(c) if is_char(c) => {}
                _ => {
                    return Err(Out::Err(err(
                        PARSE,
                        format!("&#{digits}; names a character XML does not allow"),
                        at,
                    )))
                }
            }
            return Ok(index + 1);
        }
        let name_end = self.name_end(index)?;
        if name_end == index {
            return Err(Out::Err(err(
                PARSE,
                "`&` must start a reference (write `&amp;` for the character)",
                at,
            )));
        }
        if name_end >= bytes.len() {
            return Err(self.end(at));
        }
        if bytes[name_end] != b';' {
            return Err(Out::Err(err(
                PARSE,
                "an entity reference must end with `;`",
                at,
            )));
        }
        let name = &self.text[index..name_end];
        if !matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") {
            return Err(Out::Err(err(
                PARSE,
                format!(
                    "the entity `{name}` is not declared (only amp, lt, gt, quot and apos are)"
                ),
                at,
            )));
        }
        Ok(name_end + 1)
    }

    /// The end of the `Name` starting at `at` (`at` itself when there is none).
    fn name_end(&self, at: usize) -> Result<usize, Out> {
        let bytes = self.bytes;
        let mut index = at;
        let max = self.limits.max_name_bytes;
        while index < bytes.len() {
            let b = bytes[index];
            let (c, width) = if b < 0x80 {
                (b as char, 1)
            } else {
                let c = self.char_at(index);
                (c, c.len_utf8())
            };
            let ok = if index == at {
                is_name_start(c)
            } else {
                is_name_char(c)
            };
            if !ok {
                return Ok(index);
            }
            index += width;
            if index - at > max {
                return Err(Out::Err(err(
                    LIMIT,
                    format!("max_name_bytes ({max}) exceeded"),
                    at,
                )));
            }
        }
        if self.eof {
            Ok(index)
        } else {
            Err(Out::More)
        }
    }

    fn require_name(&self, at: usize, what: &str) -> Result<usize, Out> {
        let end = self.name_end(at)?;
        if end == at {
            if at >= self.bytes.len() {
                return Err(self.end(at));
            }
            return Err(Out::Err(err(
                PARSE,
                format!("{what} must be an XML name"),
                at,
            )));
        }
        Ok(end)
    }

    fn skip_space(&self, mut at: usize) -> usize {
        while at < self.bytes.len() && is_space_byte(self.bytes[at]) {
            at += 1;
        }
        at
    }

    fn starts(&self, at: usize, literal: &[u8]) -> Result<bool, Out> {
        let available = self.bytes.len().saturating_sub(at);
        if available < literal.len() {
            if self.bytes[at..] == literal[..available] {
                return Err(self.end(at));
            }
            return Ok(false);
        }
        Ok(&self.bytes[at..at + literal.len()] == literal)
    }

    fn find(&self, from: usize, needle: &[u8], start: usize, max: usize) -> Result<usize, Out> {
        let haystack = &self.bytes[from.min(self.bytes.len())..];
        match find_bytes(haystack, needle) {
            Some(found) => {
                if found > max {
                    return Err(Out::Err(err(
                        LIMIT,
                        format!("max_text_bytes ({max}) exceeded"),
                        start,
                    )));
                }
                Ok(from + found)
            }
            None => {
                if haystack.len() > max + needle.len() {
                    return Err(Out::Err(err(
                        LIMIT,
                        format!("max_text_bytes ({max}) exceeded"),
                        start,
                    )));
                }
                Err(self.end(start))
            }
        }
    }

    fn markup(&self, pos: usize, document_start: bool) -> Result<Token, Out> {
        let bytes = self.bytes;
        if pos + 1 >= bytes.len() {
            return Err(self.end(pos));
        }
        match bytes[pos + 1] {
            b'?' => self.instruction(pos, document_start),
            b'!' => {
                if self.starts(pos, b"<!--")? {
                    self.comment(pos)
                } else if self.starts(pos, b"<![CDATA[")? {
                    let content_start = pos + 9;
                    let end = self.find(content_start, b"]]>", pos, self.limits.max_text_bytes)?;
                    self.check_chars(content_start..end)?;
                    Ok(Token::CData {
                        span: pos..end + 3,
                        content: content_start..end,
                    })
                } else if self.starts(pos, b"<!DOCTYPE")? {
                    self.doctype(pos)
                } else {
                    Err(Out::Err(err(
                        PARSE,
                        "`<!` must start a comment, a CDATA section or a DOCTYPE",
                        pos,
                    )))
                }
            }
            b'/' => {
                let name_start = pos + 2;
                let name_end = self.require_name(name_start, "an end tag's name")?;
                let after = self.skip_space(name_end);
                if after >= bytes.len() {
                    return Err(self.end(pos));
                }
                if bytes[after] != b'>' {
                    return Err(Out::Err(err(
                        PARSE,
                        "an end tag must close with `>`",
                        after,
                    )));
                }
                Ok(Token::EndTag {
                    span: pos..after + 1,
                    name: name_start..name_end,
                })
            }
            _ => self.start_tag(pos),
        }
    }

    fn comment(&self, pos: usize) -> Result<Token, Out> {
        let content_start = pos + 4;
        let dashes = self.find(content_start, b"--", pos, self.limits.max_text_bytes)?;
        if dashes + 2 >= self.bytes.len() {
            return Err(self.end(pos));
        }
        if self.bytes[dashes + 2] != b'>' {
            return Err(Out::Err(err(
                PARSE,
                "`--` is not allowed inside a comment",
                dashes,
            )));
        }
        self.check_chars(content_start..dashes)?;
        Ok(Token::Comment {
            span: pos..dashes + 3,
            content: content_start..dashes,
        })
    }

    fn instruction(&self, pos: usize, document_start: bool) -> Result<Token, Out> {
        let target_start = pos + 2;
        let target_end = self.require_name(target_start, "a processing instruction's target")?;
        let target = &self.text[target_start..target_end];
        if target.eq_ignore_ascii_case("xml") {
            if target == "xml" && document_start {
                return self.declaration(pos, target_end);
            }
            return Err(Out::Err(err(
                PARSE,
                "the target `xml` is reserved (an XML declaration must come first)",
                pos,
            )));
        }
        if self.starts(target_end, b"?>")? {
            return Ok(Token::Pi {
                span: pos..target_end + 2,
                target: target_start..target_end,
                data: target_end..target_end,
            });
        }
        if target_end >= self.bytes.len() {
            return Err(self.end(pos));
        }
        if !is_space_byte(self.bytes[target_end]) {
            return Err(Out::Err(err(
                PARSE,
                "a processing instruction's target must be followed by space or `?>`",
                target_end,
            )));
        }
        let data_start = self.skip_space(target_end);
        let end = self.find(data_start, b"?>", pos, self.limits.max_text_bytes)?;
        self.check_chars(data_start..end)?;
        Ok(Token::Pi {
            span: pos..end + 2,
            target: target_start..target_end,
            data: data_start..end,
        })
    }

    /// `<?xml version="1.x" encoding="..." standalone="yes|no"?>`, in that order.
    fn declaration(&self, pos: usize, after_target: usize) -> Result<Token, Out> {
        let end = self.find(after_target, b"?>", pos, 4096)?;
        let mut at = after_target;
        let mut encoding = None;
        let mut seen = 0; // 1 version, 2 encoding, 3 standalone
        loop {
            let spaced = self.skip_space(at);
            if spaced == end {
                break;
            }
            if spaced == at {
                return Err(Out::Err(err(
                    PARSE,
                    "the XML declaration needs space between its parts",
                    at,
                )));
            }
            at = spaced;
            let name_end = self.name_end(at)?;
            let name = &self.text[at..name_end];
            let order = match name {
                "version" => 1,
                "encoding" => 2,
                "standalone" => 3,
                _ => {
                    return Err(Out::Err(err(
                        PARSE,
                        format!("`{name}` does not belong in the XML declaration"),
                        at,
                    )))
                }
            };
            if order <= seen || (seen == 0 && order != 1) {
                return Err(Out::Err(err(
                    PARSE,
                    "the XML declaration must give version, then encoding, then standalone",
                    at,
                )));
            }
            seen = order;
            let mut cursor = self.skip_space(name_end);
            if cursor >= end || self.bytes[cursor] != b'=' {
                return Err(Out::Err(err(
                    PARSE,
                    "the XML declaration needs `=` after each name",
                    cursor,
                )));
            }
            cursor = self.skip_space(cursor + 1);
            let quote = self.bytes.get(cursor).copied().unwrap_or(0);
            if quote != b'"' && quote != b'\'' {
                return Err(Out::Err(err(
                    PARSE,
                    "the XML declaration's values must be quoted",
                    cursor,
                )));
            }
            let value_start = cursor + 1;
            let Some(close) = self.bytes[value_start..end]
                .iter()
                .position(|b| *b == quote)
            else {
                return Err(Out::Err(err(
                    PARSE,
                    "an unterminated value in the XML declaration",
                    cursor,
                )));
            };
            let value_end = value_start + close;
            let value = &self.text[value_start..value_end];
            let valid = match order {
                1 => {
                    value.len() > 2
                        && value.starts_with("1.")
                        && value[2..].bytes().all(|b| b.is_ascii_digit())
                }
                2 => {
                    let mut chars = value.chars();
                    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
                        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                }
                _ => value == "yes" || value == "no",
            };
            if !valid {
                return Err(Out::Err(err(
                    PARSE,
                    format!("`{value}` is not a valid {name} in the XML declaration"),
                    value_start,
                )));
            }
            if order == 2 {
                encoding = Some(value_start..value_end);
            }
            at = value_end + 1;
        }
        if seen == 0 {
            return Err(Out::Err(err(
                PARSE,
                "the XML declaration must give a version",
                pos,
            )));
        }
        Ok(Token::XmlDecl {
            span: pos..end + 2,
            encoding,
        })
    }

    fn quoted_literal(&self, at: usize, pubid: bool) -> Result<usize, Out> {
        let quote = match self.bytes.get(at) {
            Some(q @ (b'"' | b'\'')) => *q,
            Some(_) => return Err(Out::Err(err(PARSE, "a DOCTYPE literal must be quoted", at))),
            None => return Err(self.end(at)),
        };
        let Some(close) = self.bytes[at + 1..].iter().position(|b| *b == quote) else {
            if self.bytes.len() - at > self.limits.max_text_bytes {
                return Err(Out::Err(err(
                    LIMIT,
                    "max_text_bytes exceeded in a DOCTYPE",
                    at,
                )));
            }
            return Err(self.end(at));
        };
        let end = at + 1 + close;
        if pubid {
            for (offset, b) in self.bytes[at + 1..end].iter().enumerate() {
                let ok = b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b' ' | b'\r'
                            | b'\n'
                            | b'-'
                            | b'\''
                            | b'('
                            | b')'
                            | b'+'
                            | b','
                            | b'.'
                            | b'/'
                            | b':'
                            | b'='
                            | b'?'
                            | b';'
                            | b'!'
                            | b'*'
                            | b'#'
                            | b'@'
                            | b'$'
                            | b'_'
                            | b'%'
                    );
                if !ok {
                    return Err(Out::Err(err(
                        PARSE,
                        "a character not allowed in a public identifier",
                        at + 1 + offset,
                    )));
                }
            }
        } else {
            self.check_chars(at + 1..end)?;
        }
        Ok(end + 1)
    }

    /// `<!DOCTYPE name (SYSTEM "..." | PUBLIC "..." "...")? >`. An internal subset (`[`) is
    /// refused before it is read.
    fn doctype(&self, pos: usize) -> Result<Token, Out> {
        let mut at = pos + 9;
        let spaced = self.skip_space(at);
        if spaced >= self.bytes.len() {
            return Err(self.end(pos));
        }
        if spaced == at {
            return Err(Out::Err(err(
                PARSE,
                "`<!DOCTYPE` must be followed by space",
                at,
            )));
        }
        at = self.require_name(spaced, "the DOCTYPE's name")?;
        let spaced = self.skip_space(at);
        if spaced >= self.bytes.len() {
            return Err(self.end(pos));
        }
        if spaced > at {
            if self.starts(spaced, b"SYSTEM")? {
                at = spaced + 6;
                let literal = self.skip_space(at);
                if literal == at {
                    return Err(Out::Err(err(PARSE, "SYSTEM must be followed by space", at)));
                }
                at = self.quoted_literal(literal, false)?;
            } else if self.starts(spaced, b"PUBLIC")? {
                at = spaced + 6;
                let literal = self.skip_space(at);
                if literal == at {
                    return Err(Out::Err(err(PARSE, "PUBLIC must be followed by space", at)));
                }
                at = self.quoted_literal(literal, true)?;
                let system = self.skip_space(at);
                if system == at {
                    return Err(Out::Err(err(
                        PARSE,
                        "a public identifier must be followed by space and a system literal",
                        at,
                    )));
                }
                at = self.quoted_literal(system, false)?;
            } else {
                at = spaced;
            }
        }
        let at = self.skip_space(at);
        match self.bytes.get(at) {
            None => Err(self.end(pos)),
            Some(b'>') => Ok(Token::Doctype { span: pos..at + 1 }),
            Some(b'[') => Err(Out::Err(err(DOCTYPE, "a DOCTYPE with an internal subset is refused: entity and other declarations are never read", at))),
            Some(_) => Err(Out::Err(err(PARSE, "an unexpected character in the DOCTYPE", at))),
        }
    }

    fn start_tag(&self, pos: usize) -> Result<Token, Out> {
        let bytes = self.bytes;
        let name_start = pos + 1;
        let name_end = self.require_name(name_start, "an element's name")?;
        let mut attrs: Vec<RawAttr> = Vec::new();
        let mut at = name_end;
        loop {
            let spaced = self.skip_space(at);
            if spaced >= bytes.len() {
                return Err(self.end(pos));
            }
            match bytes[spaced] {
                b'>' => {
                    return Ok(Token::StartTag {
                        span: pos..spaced + 1,
                        name: name_start..name_end,
                        attrs,
                        tail: at..spaced + 1,
                        empty: false,
                    })
                }
                b'/' => {
                    if spaced + 1 >= bytes.len() {
                        return Err(self.end(pos));
                    }
                    if bytes[spaced + 1] != b'>' {
                        return Err(Out::Err(err(
                            PARSE,
                            "`/` in a start tag must be followed by `>`",
                            spaced,
                        )));
                    }
                    return Ok(Token::StartTag {
                        span: pos..spaced + 2,
                        name: name_start..name_end,
                        attrs,
                        tail: at..spaced + 2,
                        empty: true,
                    });
                }
                _ => {}
            }
            if spaced == at {
                return Err(Out::Err(err(
                    PARSE,
                    "attributes must be separated by space",
                    at,
                )));
            }
            if attrs.len() >= self.limits.max_attributes {
                return Err(Out::Err(err(
                    LIMIT,
                    format!("max_attributes ({}) exceeded", self.limits.max_attributes),
                    spaced,
                )));
            }
            let attr_name_end = self.require_name(spaced, "an attribute's name")?;
            let mut cursor = self.skip_space(attr_name_end);
            if cursor >= bytes.len() {
                return Err(self.end(pos));
            }
            if bytes[cursor] != b'=' {
                return Err(Out::Err(err(
                    PARSE,
                    "an attribute needs `=` and a quoted value",
                    cursor,
                )));
            }
            cursor = self.skip_space(cursor + 1);
            if cursor >= bytes.len() {
                return Err(self.end(pos));
            }
            let quote = bytes[cursor];
            if quote != b'"' && quote != b'\'' {
                return Err(Out::Err(err(
                    PARSE,
                    "an attribute value must be quoted",
                    cursor,
                )));
            }
            let value_start = cursor + 1;
            let mut index = value_start;
            let max = self.limits.max_text_bytes;
            loop {
                if index >= bytes.len() {
                    if index - value_start > max {
                        return Err(Out::Err(err(
                            LIMIT,
                            format!("max_text_bytes ({max}) exceeded by an attribute value"),
                            value_start,
                        )));
                    }
                    return Err(self.end(pos));
                }
                let b = bytes[index];
                if b == quote {
                    break;
                }
                match b {
                    b'<' => {
                        return Err(Out::Err(err(
                            PARSE,
                            "`<` is not allowed in an attribute value",
                            index,
                        )))
                    }
                    b'&' => {
                        index = self.reference(index)?;
                    }
                    0x20..=0x7F | b'\t' | b'\n' | b'\r' => index += 1,
                    0x00..=0x1F => {
                        return Err(Out::Err(err(
                            PARSE,
                            format!("character U+{b:04X} is not allowed in XML"),
                            index,
                        )));
                    }
                    _ => {
                        let c = self.char_at(index);
                        if !is_char(c) {
                            return Err(Out::Err(err(
                                PARSE,
                                format!("character U+{:04X} is not allowed in XML", c as u32),
                                index,
                            )));
                        }
                        index += c.len_utf8();
                    }
                }
                if index - value_start > max {
                    return Err(Out::Err(err(
                        LIMIT,
                        format!("max_text_bytes ({max}) exceeded by an attribute value"),
                        value_start,
                    )));
                }
            }
            attrs.push(RawAttr {
                whole: at..index + 1,
                name: spaced..attr_name_end,
                value: value_start..index,
                quote,
            });
            at = index + 1;
        }
    }
}

pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let first = needle[0];
    let mut start = 0;
    while start + needle.len() <= haystack.len() {
        let found = haystack[start..].iter().position(|b| *b == first)?;
        let at = start + found;
        if at + needle.len() > haystack.len() {
            return None;
        }
        if &haystack[at..at + needle.len()] == needle {
            return Some(at);
        }
        start = at + 1;
    }
    None
}

/// The value of character data: references expanded, line ends normalized (CRLF and CR to LF).
pub(crate) fn text_value(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains(['&', '\r']) {
        return std::borrow::Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    expand(raw, false, &mut out);
    std::borrow::Cow::Owned(out)
}

/// The normalized value of an attribute (no DTD, so every attribute is CDATA): references
/// expanded, each literal tab, newline or carriage return (CRLF as one) a space.
pub(crate) fn attribute_value(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains(['&', '\r', '\n', '\t']) {
        return std::borrow::Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    expand(raw, true, &mut out);
    std::borrow::Cow::Owned(out)
}

fn expand(raw: &str, attribute: bool, out: &mut String) {
    let bytes = raw.as_bytes();
    let mut index = 0;
    let mut run = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'&' => {
                out.push_str(&raw[run..index]);
                let end = index + raw[index..].find(';').unwrap();
                let body = &raw[index + 1..end];
                let c = match body {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => {
                        // The lexer checked the reference names a Char.
                        let (digits, radix) = match body.strip_prefix("#x") {
                            Some(hex) => (hex, 16),
                            None => (&body[1..], 10),
                        };
                        let value = digits.chars().fold(0u32, |v, d| {
                            v.saturating_mul(radix)
                                .saturating_add(d.to_digit(radix).unwrap_or(0))
                                .min(0x11_0000)
                        });
                        char::from_u32(value).unwrap_or('\u{FFFD}')
                    }
                };
                out.push(c);
                index = end + 1;
                run = index;
            }
            b'\r' => {
                out.push_str(&raw[run..index]);
                if bytes.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
                out.push(if attribute { ' ' } else { '\n' });
                index += 1;
                run = index;
            }
            b'\n' | b'\t' if attribute => {
                out.push_str(&raw[run..index]);
                out.push(' ');
                index += 1;
                run = index;
            }
            _ => index += 1,
        }
    }
    out.push_str(&raw[run..]);
}

/// 1-based line and column (in characters) of `offset` in `text`.
pub(crate) fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let mut boundary = offset;
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let prefix = &text[..boundary];
    let line = prefix.bytes().filter(|b| *b == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}
