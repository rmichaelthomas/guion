//! The JSON parser: strict RFC 8259, with the error messages and positions the language reports.
//!
//! The parser is written against a [`Builder`], so one parser produces a [`Value`], the language's
//! shared JSON tree, or anything else that can be built bottom-up.

use crate::error::{Code, Error, Result};
use crate::number::Number;
use crate::value::Value;
use crate::Map;
use std::borrow::Cow;

/// The deepest nesting of arrays and objects the parser accepts.
pub const MAX_DEPTH: usize = 127;

/// What the parser builds. The parser calls these bottom-up: a container's members are built
/// first and handed to it.
pub trait Builder {
    type Value;
    type Array;
    type Object;
    /// A member's key as the object keeps it.
    type Key;

    fn null(&mut self) -> Self::Value;
    fn boolean(&mut self, value: bool) -> Self::Value;
    fn number(&mut self, number: Number) -> Self::Value;
    fn string(&mut self, text: &str) -> Self::Value;
    fn new_array(&mut self) -> Self::Array;
    fn push(&mut self, array: &mut Self::Array, value: Self::Value);
    fn finish_array(&mut self, array: Self::Array) -> Self::Value;
    fn new_object(&mut self) -> Self::Object;
    /// Whether `key` is already a member; asked only when the parser rejects duplicate keys.
    fn contains(&self, object: &Self::Object, key: &str) -> bool;
    /// The key to keep for a member whose key reads `text`.
    fn key(&mut self, text: &str) -> Self::Key;
    /// Adds a member. When the key is already present the later value replaces the earlier.
    fn insert(&mut self, object: &mut Self::Object, key: Self::Key, value: Self::Value);
    /// Where a member whose key reads `key` would be added, or `None` when the key is already
    /// a member; asked only when the parser rejects duplicate keys. The answer goes to
    /// [`Builder::insert_new`] with the member, so a builder that can use it searches once.
    fn vacancy(&self, object: &Self::Object, key: &str) -> Option<usize> {
        (!self.contains(object, key)).then_some(usize::MAX)
    }
    /// Adds a member that [`Builder::vacancy`] answered `place` for.
    fn insert_new(
        &mut self,
        object: &mut Self::Object,
        place: usize,
        key: Self::Key,
        value: Self::Value,
    ) {
        let _ = place;
        self.insert(object, key, value);
    }
    fn finish_object(&mut self, object: Self::Object) -> Self::Value;
}

/// Builds a [`Value`].
#[derive(Default)]
pub struct ValueBuilder;

impl Builder for ValueBuilder {
    type Value = Value;
    type Array = Vec<Value>;
    type Object = Map<String, Value>;
    type Key = String;

    fn null(&mut self) -> Value {
        Value::Null
    }

    fn boolean(&mut self, value: bool) -> Value {
        Value::Bool(value)
    }

    fn number(&mut self, number: Number) -> Value {
        Value::Number(number)
    }

    fn string(&mut self, text: &str) -> Value {
        Value::String(text.to_owned())
    }

    fn new_array(&mut self) -> Vec<Value> {
        Vec::new()
    }

    fn push(&mut self, array: &mut Vec<Value>, value: Value) {
        array.push(value);
    }

    fn finish_array(&mut self, array: Vec<Value>) -> Value {
        Value::Array(array)
    }

    fn new_object(&mut self) -> Map<String, Value> {
        Map::new()
    }

    fn contains(&self, object: &Map<String, Value>, key: &str) -> bool {
        object.contains_key(key)
    }

    fn key(&mut self, text: &str) -> String {
        text.to_owned()
    }

    fn insert(&mut self, object: &mut Map<String, Value>, key: String, value: Value) {
        object.insert(key, value);
    }

    fn finish_object(&mut self, object: Map<String, Value>) -> Value {
        Value::Object(object)
    }
}

/// What to do when an object repeats a key.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Duplicates {
    /// The last value wins.
    LastWins,
    /// Parsing fails with [`Code::DuplicateKey`], reported at the second occurrence of the key.
    Reject,
}

#[path = "de.rs"]
pub mod de;

/// A parser over one piece of text.
pub struct Parser<'a> {
    input: &'a [u8],
    /// The input as text, when it was given as text. A string or a number is then a slice of
    /// it and is not checked again.
    text: Option<&'a str>,
    index: usize,
    remaining_depth: usize,
    scratch: Vec<u8>,
    check_utf8: bool,
    duplicates: Duplicates,
    last_string: Option<Text>,
}

/// Where a parsed string is: a slice of the input, or the scratch buffer when it had escapes.
#[derive(Clone, Copy)]
enum Text {
    Input(usize, usize),
    Scratch,
}

impl<'a> Parser<'a> {
    /// A parser over text that is already valid UTF-8.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &'a str) -> Self {
        let mut parser = Parser::new(text.as_bytes(), false);
        parser.text = Some(text);
        parser
    }

    /// A parser over bytes. Strings that are not valid UTF-8 are errors.
    pub fn from_slice(bytes: &'a [u8]) -> Self {
        Parser::new(bytes, true)
    }

    fn new(input: &'a [u8], check_utf8: bool) -> Self {
        Parser {
            input,
            text: None,
            index: 0,
            remaining_depth: MAX_DEPTH + 1,
            scratch: Vec::new(),
            check_utf8,
            duplicates: Duplicates::LastWins,
            last_string: None,
        }
    }

    pub fn duplicates(mut self, policy: Duplicates) -> Self {
        self.duplicates = policy;
        self
    }

    /// The byte offset the parser has reached.
    pub fn byte_offset(&self) -> usize {
        self.index
    }

    // ------------------------------------------------------------ positions and errors

    /// The line (from 1) and the count of bytes before byte `index` on that line.
    fn position_of_index(&self, index: usize) -> (usize, usize) {
        let prefix = &self.input[..index.min(self.input.len())];
        let mut line = 1;
        let mut start_of_line = 0;
        for (offset, byte) in prefix.iter().enumerate() {
            if *byte == b'\n' {
                line += 1;
                start_of_line = offset + 1;
            }
        }
        (line, prefix.len() - start_of_line)
    }

    /// An error caused by a byte that was consumed.
    #[cold]
    fn error(&self, code: Code) -> Error {
        let (line, column) = self.position_of_index(self.index);
        Error::syntax(code, line, column)
    }

    /// An error caused by the next byte, which was only looked at.
    #[cold]
    fn peek_error(&self, code: Code) -> Error {
        let (line, column) = self.position_of_index((self.index + 1).min(self.input.len()));
        Error::syntax(code, line, column)
    }

    #[cold]
    fn duplicate_error(&self, key: String, key_start: usize) -> Error {
        let (line, column) = self.position_of_index(key_start);
        Error::syntax(Code::DuplicateKey(key.into_boxed_str()), line, column + 1)
    }

    // ------------------------------------------------------------ bytes

    #[inline]
    fn peek(&self) -> Option<u8> {
        self.input.get(self.index).copied()
    }

    #[inline]
    fn peek_or_null(&self) -> u8 {
        self.peek().unwrap_or(0)
    }

    #[inline]
    fn discard(&mut self) {
        self.index += 1;
    }

    #[inline]
    fn next(&mut self) -> Option<u8> {
        let byte = self.input.get(self.index).copied();
        if byte.is_some() {
            self.index += 1;
        }
        byte
    }

    #[inline]
    fn parse_whitespace(&mut self) -> Option<u8> {
        while let Some(&byte) = self.input.get(self.index) {
            if matches!(byte, b' ' | b'\n' | b'\t' | b'\r') {
                self.index += 1;
            } else {
                return Some(byte);
            }
        }
        None
    }

    /// Fails unless only whitespace is left.
    pub fn end(&mut self) -> Result<()> {
        match self.parse_whitespace() {
            Some(_) => Err(self.peek_error(Code::TrailingCharacters)),
            None => Ok(()),
        }
    }

    // ------------------------------------------------------------ values

    /// Parses one value (after any whitespace).
    pub fn parse_value<B: Builder>(&mut self, builder: &mut B) -> Result<B::Value> {
        let Some(peek) = self.parse_whitespace() else {
            return Err(self.peek_error(Code::EofWhileParsingValue));
        };
        match peek {
            b'n' => {
                self.discard();
                self.parse_ident(b"ull")?;
                Ok(builder.null())
            }
            b't' => {
                self.discard();
                self.parse_ident(b"rue")?;
                Ok(builder.boolean(true))
            }
            b'f' => {
                self.discard();
                self.parse_ident(b"alse")?;
                Ok(builder.boolean(false))
            }
            b'-' => {
                self.discard();
                let number = self.parse_number(false)?;
                Ok(builder.number(number))
            }
            b'0'..=b'9' => {
                let number = self.parse_number(true)?;
                Ok(builder.number(number))
            }
            b'"' => {
                self.discard();
                let text = self.parse_str()?;
                Ok(match text {
                    Text::Input(start, end) => builder.string(self.str_at(start, end)),
                    Text::Scratch => builder.string(self.scratch_str()),
                })
            }
            b'[' => {
                self.enter()?;
                self.discard();
                let array = self.parse_array(builder)?;
                self.remaining_depth += 1;
                Ok(array)
            }
            b'{' => {
                self.enter()?;
                self.discard();
                let object = self.parse_object(builder)?;
                self.remaining_depth += 1;
                Ok(object)
            }
            _ => Err(self.peek_error(Code::ExpectedSomeValue)),
        }
    }

    /// Parses one value and then requires that only whitespace follows.
    pub fn parse_document<B: Builder>(&mut self, builder: &mut B) -> Result<B::Value> {
        let value = self.parse_value(builder)?;
        self.end()?;
        Ok(value)
    }

    /// Parses one number and nothing else, for [`Number`]'s `FromStr`.
    pub(crate) fn parse_number_document(&mut self) -> Result<Number> {
        let Some(peek) = self.peek() else {
            return Err(self.peek_error(Code::EofWhileParsingValue));
        };
        let result = match peek {
            b'-' => {
                self.discard();
                self.parse_number(false)
            }
            b'0'..=b'9' => self.parse_number(true),
            _ => Err(self.peek_error(Code::InvalidNumber)),
        };
        match self.peek() {
            Some(_) => Err(self.peek_error(Code::InvalidNumber)),
            None => result,
        }
    }

    #[inline]
    fn enter(&mut self) -> Result<()> {
        self.remaining_depth -= 1;
        if self.remaining_depth == 0 {
            return Err(self.peek_error(Code::RecursionLimitExceeded));
        }
        Ok(())
    }

    fn parse_ident(&mut self, ident: &[u8]) -> Result<()> {
        for expected in ident {
            match self.next() {
                None => return Err(self.error(Code::EofWhileParsingValue)),
                Some(next) if next != *expected => {
                    return Err(self.error(Code::ExpectedSomeIdent));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    fn parse_array<B: Builder>(&mut self, builder: &mut B) -> Result<B::Value> {
        let mut array = builder.new_array();
        let mut first = true;
        loop {
            let Some(peek) = self.parse_whitespace() else {
                return Err(self.peek_error(Code::EofWhileParsingList));
            };
            if peek == b']' {
                self.discard();
                return Ok(builder.finish_array(array));
            }
            if first {
                first = false;
            } else if peek == b',' {
                self.discard();
                match self.parse_whitespace() {
                    Some(b']') => return Err(self.peek_error(Code::TrailingComma)),
                    Some(_) => {}
                    None => return Err(self.peek_error(Code::EofWhileParsingValue)),
                }
            } else {
                return Err(self.peek_error(Code::ExpectedListCommaOrEnd));
            }
            let value = self.parse_value(builder)?;
            builder.push(&mut array, value);
        }
    }

    fn parse_object<B: Builder>(&mut self, builder: &mut B) -> Result<B::Value> {
        let mut object = builder.new_object();
        let mut first = true;
        loop {
            let Some(peek) = self.parse_whitespace() else {
                return Err(self.peek_error(Code::EofWhileParsingObject));
            };
            if peek == b'}' {
                self.discard();
                return Ok(builder.finish_object(object));
            }
            if first {
                first = false;
                if peek != b'"' {
                    return Err(self.peek_error(Code::KeyMustBeAString));
                }
            } else if peek == b',' {
                self.discard();
                match self.parse_whitespace() {
                    Some(b'"') => {}
                    Some(b'}') => return Err(self.peek_error(Code::TrailingComma)),
                    Some(_) => return Err(self.peek_error(Code::KeyMustBeAString)),
                    None => return Err(self.peek_error(Code::EofWhileParsingValue)),
                }
            } else {
                return Err(self.peek_error(Code::ExpectedObjectCommaOrEnd));
            }
            let key_start = self.index;
            self.discard();
            let text = match self.parse_str()? {
                Text::Input(start, end) => self.str_at(start, end),
                Text::Scratch => self.scratch_str(),
            };
            let place = match self.duplicates {
                Duplicates::Reject => match builder.vacancy(&object, text) {
                    Some(place) => Some(place),
                    None => return Err(self.duplicate_error(text.to_owned(), key_start)),
                },
                _ => None,
            };
            let key = builder.key(text);
            match self.parse_whitespace() {
                Some(b':') => self.discard(),
                Some(_) => return Err(self.peek_error(Code::ExpectedColon)),
                None => return Err(self.peek_error(Code::EofWhileParsingObject)),
            }
            let value = self.parse_value(builder)?;
            match place {
                Some(place) => builder.insert_new(&mut object, place, key, value),
                None => builder.insert(&mut object, key, value),
            }
        }
    }

    // ------------------------------------------------------------ numbers

    /// Reads a number whose first digit is next (the `-` of a negative number is already read).
    /// The text keeps its digits; an exponent is written `e` with a sign, and an integer that fits
    /// `i64` or `u64` is written as that integer.
    fn parse_number(&mut self, positive: bool) -> Result<Number> {
        let start = if positive { self.index } else { self.index - 1 };
        // The integer part.
        match self.next() {
            None => return Err(self.error(Code::EofWhileParsingValue)),
            Some(b'0') => {
                if self.peek_or_null().is_ascii_digit() {
                    return Err(self.peek_error(Code::InvalidNumber));
                }
            }
            Some(b'1'..=b'9') => {
                while self.peek_or_null().is_ascii_digit() {
                    self.index += 1;
                }
            }
            Some(_) => return Err(self.error(Code::InvalidNumber)),
        }
        let integer_end = self.index;
        match self.peek_or_null() {
            b'.' => {
                self.scan_decimal()?;
                if matches!(self.peek_or_null(), b'e' | b'E') {
                    return Ok(Number::from_text(&self.scan_exponent(start)?));
                }
                return Ok(Number::from_text(self.text_between(start, self.index)));
            }
            b'e' | b'E' => return Ok(Number::from_text(&self.scan_exponent(start)?)),
            _ => {}
        }
        let text = self.text_between(start, integer_end);
        if text.len() <= 20 {
            if positive {
                if text.parse::<u64>().is_ok() {
                    return Ok(Number::from_text(text));
                }
            } else if let Ok(integer) = text.parse::<i64>() {
                return Ok(Number::from_text(&integer.to_string()));
            }
        }
        Ok(Number::from_text(text))
    }

    fn scan_decimal(&mut self) -> Result<()> {
        self.discard();
        let mut at_least_one_digit = false;
        while self.peek_or_null().is_ascii_digit() {
            self.index += 1;
            at_least_one_digit = true;
        }
        if !at_least_one_digit {
            return Err(match self.peek() {
                Some(_) => self.peek_error(Code::InvalidNumber),
                None => self.peek_error(Code::EofWhileParsingValue),
            });
        }
        Ok(())
    }

    /// Scans `e`, an optional sign and digits, and returns the whole number's normalised text.
    fn scan_exponent(&mut self, start: usize) -> Result<String> {
        let mantissa_end = self.index;
        self.discard();
        let sign = match self.peek_or_null() {
            b'+' => {
                self.discard();
                '+'
            }
            b'-' => {
                self.discard();
                '-'
            }
            _ => '+',
        };
        match self.next() {
            None => return Err(self.error(Code::EofWhileParsingValue)),
            Some(b'0'..=b'9') => {}
            Some(_) => return Err(self.error(Code::InvalidNumber)),
        }
        while self.peek_or_null().is_ascii_digit() {
            self.index += 1;
        }
        let digits_start = self.digits_start_after(mantissa_end);
        let mut text = String::with_capacity(self.index - start + 1);
        text.push_str(self.text_between(start, mantissa_end));
        text.push('e');
        text.push(sign);
        text.push_str(self.text_between(digits_start, self.index));
        Ok(text)
    }

    /// The offset of the first exponent digit after the `e` at `mantissa_end`.
    fn digits_start_after(&self, mantissa_end: usize) -> usize {
        let mut at = mantissa_end + 1;
        if matches!(self.input[at], b'+' | b'-') {
            at += 1;
        }
        at
    }

    fn text_between(&self, start: usize, end: usize) -> &str {
        // Only ASCII digits, signs, `.` and `e` are in these ranges.
        match self.text {
            Some(text) => text.get(start..end).expect("number text is ASCII"),
            None => std::str::from_utf8(&self.input[start..end]).expect("number text is ASCII"),
        }
    }

    // ------------------------------------------------------------ strings

    fn str_at(&self, start: usize, end: usize) -> &'a str {
        match self.text {
            // A string's bounds are at ASCII quotes, which are character boundaries.
            Some(text) => text
                .get(start..end)
                .expect("a string's bounds are character boundaries"),
            None => std::str::from_utf8(&self.input[start..end])
                .expect("checked when the string was parsed"),
        }
    }

    fn scratch_str(&self) -> &str {
        std::str::from_utf8(&self.scratch).expect("checked when the string was parsed")
    }

    /// Parses string contents; the opening quote has been read.
    fn parse_str(&mut self) -> Result<Text> {
        self.scratch.clear();
        let mut start = self.index;
        loop {
            self.skip_to_escape();
            if self.index == self.input.len() {
                return Err(self.error(Code::EofWhileParsingString));
            }
            match self.input[self.index] {
                b'"' => {
                    if self.scratch.is_empty() {
                        let end = self.index;
                        self.index += 1;
                        if self.check_utf8 && std::str::from_utf8(&self.input[start..end]).is_err()
                        {
                            return Err(self.error(Code::InvalidUnicodeCodePoint));
                        }
                        return Ok(Text::Input(start, end));
                    }
                    self.scratch
                        .extend_from_slice(&self.input[start..self.index]);
                    self.index += 1;
                    if self.check_utf8 && std::str::from_utf8(&self.scratch).is_err() {
                        return Err(self.error(Code::InvalidUnicodeCodePoint));
                    }
                    return Ok(Text::Scratch);
                }
                b'\\' => {
                    self.scratch
                        .extend_from_slice(&self.input[start..self.index]);
                    self.index += 1;
                    self.parse_escape()?;
                    start = self.index;
                }
                _ => {
                    self.index += 1;
                    return Err(self.error(Code::ControlCharacterWhileParsingString));
                }
            }
        }
    }

    /// Moves to the next `"`, `\` or control character, or to the end of the input.
    #[inline]
    fn skip_to_escape(&mut self) {
        let input = self.input;
        let mut index = self.index;
        const ONES: u64 = u64::MAX / 255;
        while index + 8 <= input.len() {
            let chunk = u64::from_le_bytes(input[index..index + 8].try_into().expect("8 bytes"));
            let control = chunk.wrapping_sub(ONES * 0x20) & !chunk;
            let quote_bits = chunk ^ (ONES * u64::from(b'"'));
            let quote = quote_bits.wrapping_sub(ONES) & !quote_bits;
            let backslash_bits = chunk ^ (ONES * u64::from(b'\\'));
            let backslash = backslash_bits.wrapping_sub(ONES) & !backslash_bits;
            let found = (control | quote | backslash) & (ONES << 7);
            if found != 0 {
                self.index = index + (found.trailing_zeros() / 8) as usize;
                return;
            }
            index += 8;
        }
        while index < input.len() && !matches!(input[index], b'"' | b'\\' | 0..=0x1f) {
            index += 1;
        }
        self.index = index;
    }

    fn next_or_eof_in_string(&mut self) -> Result<u8> {
        self.next()
            .ok_or_else(|| self.error(Code::EofWhileParsingString))
    }

    fn peek_or_eof_in_string(&self) -> Result<u8> {
        self.peek()
            .ok_or_else(|| self.error(Code::EofWhileParsingString))
    }

    /// Reads one escape and appends it to the scratch buffer; the backslash has been read.
    fn parse_escape(&mut self) -> Result<()> {
        let escape = self.next_or_eof_in_string()?;
        match escape {
            b'"' => self.scratch.push(b'"'),
            b'\\' => self.scratch.push(b'\\'),
            b'/' => self.scratch.push(b'/'),
            b'b' => self.scratch.push(0x08),
            b'f' => self.scratch.push(0x0c),
            b'n' => self.scratch.push(b'\n'),
            b'r' => self.scratch.push(b'\r'),
            b't' => self.scratch.push(b'\t'),
            b'u' => return self.parse_unicode_escape(),
            _ => return Err(self.error(Code::InvalidEscape)),
        }
        Ok(())
    }

    fn decode_hex_escape(&mut self) -> Result<u16> {
        if self.index + 4 > self.input.len() {
            self.index = self.input.len();
            return Err(self.error(Code::EofWhileParsingString));
        }
        let digits = &self.input[self.index..self.index + 4];
        self.index += 4;
        let mut code = 0u16;
        for digit in digits {
            let value = match digit {
                b'0'..=b'9' => digit - b'0',
                b'a'..=b'f' => digit - b'a' + 10,
                b'A'..=b'F' => digit - b'A' + 10,
                _ => return Err(self.error(Code::InvalidEscape)),
            };
            code = (code << 4) | u16::from(value);
        }
        Ok(code)
    }

    /// Reads the rest of a `\u` escape, joining a surrogate pair; `\u` has been read.
    #[cold]
    fn parse_unicode_escape(&mut self) -> Result<()> {
        let first = self.decode_hex_escape()?;
        // A trailing surrogate cannot start a character.
        if (0xdc00..=0xdfff).contains(&first) {
            return Err(self.error(Code::LoneLeadingSurrogateInHexEscape));
        }
        if !(0xd800..=0xdbff).contains(&first) {
            self.push_code_point(u32::from(first));
            return Ok(());
        }
        // A leading surrogate must be followed by `\u` and a trailing surrogate.
        if self.peek_or_eof_in_string()? == b'\\' {
            self.discard();
        } else {
            self.discard();
            return Err(self.error(Code::UnexpectedEndOfHexEscape));
        }
        if self.peek_or_eof_in_string()? == b'u' {
            self.discard();
        } else {
            self.discard();
            return Err(self.error(Code::UnexpectedEndOfHexEscape));
        }
        let second = self.decode_hex_escape()?;
        if !(0xdc00..=0xdfff).contains(&second) {
            return Err(self.error(Code::LoneLeadingSurrogateInHexEscape));
        }
        let code = ((u32::from(first - 0xd800) << 10) | u32::from(second - 0xdc00)) + 0x1_0000;
        self.push_code_point(code);
        Ok(())
    }

    fn push_code_point(&mut self, code: u32) {
        let character = char::from_u32(code).expect("surrogates were rejected");
        let mut buffer = [0u8; 4];
        self.scratch
            .extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
    }
}

/// The start of a value, as [`Parser::start_value`] reports it.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    Null,
    Bool(bool),
    Number(Number),
    /// A string, read completely; use [`Parser::last_string`] for its text.
    String,
    /// An array whose `[` was read.
    Array,
    /// An object whose `{` was read.
    Object,
}

/// Reading a document piece by piece, for callers that walk the structure themselves.
impl<'a> Parser<'a> {
    /// Skips whitespace and returns the next byte without reading it.
    pub fn skip_whitespace(&mut self) -> Option<u8> {
        self.parse_whitespace()
    }

    /// The line (from 1) and column the parser has reached, as errors report positions.
    pub fn position(&self) -> (usize, usize) {
        self.position_of_index(self.index)
    }

    /// Reads the start of the next value. Scalars are read completely. For an array or object the
    /// opening bracket is read and the nesting limit applied; read its members with
    /// [`array_has_next`](Self::array_has_next) or [`object_next_key`](Self::object_next_key) and
    /// finish it with [`end_array`](Self::end_array) or [`end_object`](Self::end_object).
    pub fn start_value(&mut self) -> Result<Start> {
        let Some(peek) = self.parse_whitespace() else {
            return Err(self.peek_error(Code::EofWhileParsingValue));
        };
        match peek {
            b'n' => {
                self.discard();
                self.parse_ident(b"ull")?;
                Ok(Start::Null)
            }
            b't' => {
                self.discard();
                self.parse_ident(b"rue")?;
                Ok(Start::Bool(true))
            }
            b'f' => {
                self.discard();
                self.parse_ident(b"alse")?;
                Ok(Start::Bool(false))
            }
            b'-' => {
                self.discard();
                Ok(Start::Number(self.parse_number(false)?))
            }
            b'0'..=b'9' => Ok(Start::Number(self.parse_number(true)?)),
            b'"' => {
                self.discard();
                self.last_string = Some(self.parse_str()?);
                Ok(Start::String)
            }
            b'[' => {
                self.enter()?;
                self.discard();
                Ok(Start::Array)
            }
            b'{' => {
                self.enter()?;
                self.discard();
                Ok(Start::Object)
            }
            _ => Err(self.peek_error(Code::ExpectedSomeValue)),
        }
    }

    /// The text of the string [`start_value`](Self::start_value) last read.
    pub fn last_string(&self) -> Cow<'a, str> {
        match self.last_string {
            Some(Text::Input(start, end)) => Cow::Borrowed(self.str_at(start, end)),
            Some(Text::Scratch) => Cow::Owned(self.scratch_str().to_owned()),
            None => Cow::Borrowed(""),
        }
    }

    /// Whether another element follows in the array being read. `first` starts as `true`.
    pub fn array_has_next(&mut self, first: &mut bool) -> Result<bool> {
        let Some(peek) = self.parse_whitespace() else {
            return Err(self.peek_error(Code::EofWhileParsingList));
        };
        if peek == b']' {
            Ok(false)
        } else if *first {
            *first = false;
            Ok(true)
        } else if peek == b',' {
            self.discard();
            match self.parse_whitespace() {
                Some(b']') => Err(self.peek_error(Code::TrailingComma)),
                Some(_) => Ok(true),
                None => Err(self.peek_error(Code::EofWhileParsingValue)),
            }
        } else {
            Err(self.peek_error(Code::ExpectedListCommaOrEnd))
        }
    }

    /// Finishes an array whose members were all read.
    pub fn end_array(&mut self) -> Result<()> {
        let result = match self.parse_whitespace() {
            Some(b']') => {
                self.discard();
                Ok(())
            }
            Some(b',') => {
                self.discard();
                match self.parse_whitespace() {
                    Some(b']') => Err(self.peek_error(Code::TrailingComma)),
                    _ => Err(self.peek_error(Code::TrailingCharacters)),
                }
            }
            Some(_) => Err(self.peek_error(Code::TrailingCharacters)),
            None => Err(self.peek_error(Code::EofWhileParsingList)),
        };
        self.remaining_depth += 1;
        result
    }

    /// The next key of the object being read, with the offset of its opening quote, or `None`
    /// when the closing brace is next. `first` starts as `true`. Read the colon with
    /// [`expect_colon`](Self::expect_colon) before the value.
    pub fn object_next_key(&mut self, first: &mut bool) -> Result<Option<(Cow<'a, str>, usize)>> {
        let Some(peek) = self.parse_whitespace() else {
            return Err(self.peek_error(Code::EofWhileParsingObject));
        };
        if peek == b'}' {
            return Ok(None);
        }
        if *first {
            *first = false;
            if peek != b'"' {
                return Err(self.peek_error(Code::KeyMustBeAString));
            }
        } else if peek == b',' {
            self.discard();
            match self.parse_whitespace() {
                Some(b'"') => {}
                Some(b'}') => return Err(self.peek_error(Code::TrailingComma)),
                Some(_) => return Err(self.peek_error(Code::KeyMustBeAString)),
                None => return Err(self.peek_error(Code::EofWhileParsingValue)),
            }
        } else {
            return Err(self.peek_error(Code::ExpectedObjectCommaOrEnd));
        }
        let start = self.index;
        self.discard();
        let text = self.parse_str()?;
        let key = match text {
            Text::Input(start, end) => Cow::Borrowed(self.str_at(start, end)),
            Text::Scratch => Cow::Owned(self.scratch_str().to_owned()),
        };
        Ok(Some((key, start)))
    }

    /// Reads the `:` between a key and its value.
    pub fn expect_colon(&mut self) -> Result<()> {
        match self.parse_whitespace() {
            Some(b':') => {
                self.discard();
                Ok(())
            }
            Some(_) => Err(self.peek_error(Code::ExpectedColon)),
            None => Err(self.peek_error(Code::EofWhileParsingObject)),
        }
    }

    /// Finishes an object whose members were all read.
    pub fn end_object(&mut self) -> Result<()> {
        let result = match self.parse_whitespace() {
            Some(b'}') => {
                self.discard();
                Ok(())
            }
            Some(b',') => Err(self.peek_error(Code::TrailingComma)),
            Some(_) => Err(self.peek_error(Code::TrailingCharacters)),
            None => Err(self.peek_error(Code::EofWhileParsingObject)),
        };
        self.remaining_depth += 1;
        result
    }
}

/// Parses `bytes` as one JSON document into a [`Value`].
pub fn parse_value_slice(bytes: &[u8]) -> Result<Value> {
    Parser::from_slice(bytes).parse_document(&mut ValueBuilder)
}

/// A sequence of JSON values in one piece of text, separated by optional whitespace, such as JSON
/// Lines. An error ends the sequence.
pub struct Stream<'a, B: Builder> {
    parser: Parser<'a>,
    builder: B,
    failed: bool,
}

impl<'a, B: Builder> Stream<'a, B> {
    pub fn new(parser: Parser<'a>, builder: B) -> Self {
        Stream {
            parser,
            builder,
            failed: false,
        }
    }

    /// The offset just past the last value read.
    pub fn byte_offset(&self) -> usize {
        self.parser.byte_offset()
    }
}

impl<B: Builder> Iterator for Stream<'_, B> {
    type Item = Result<B::Value>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let first = self.parser.parse_whitespace()?;
        let self_delimited = matches!(first, b'[' | b'"' | b'{');
        match self.parser.parse_value(&mut self.builder) {
            Err(error) => {
                self.failed = true;
                Some(Err(error))
            }
            Ok(value) => {
                if self_delimited {
                    return Some(Ok(value));
                }
                // A number or literal needs a delimiter after it.
                match self.parser.peek() {
                    Some(
                        b' ' | b'\n' | b'\t' | b'\r' | b'"' | b'[' | b']' | b'{' | b'}' | b','
                        | b':',
                    )
                    | None => Some(Ok(value)),
                    Some(_) => {
                        self.failed = true;
                        Some(Err(self.parser.peek_error(Code::TrailingCharacters)))
                    }
                }
            }
        }
    }
}

/// A builder that keeps nothing, for walking over values.
struct Discard;

impl Builder for Discard {
    type Value = ();
    type Array = ();
    type Object = ();
    type Key = ();

    fn null(&mut self) {}
    fn boolean(&mut self, _: bool) {}
    fn number(&mut self, _: Number) {}
    fn string(&mut self, _: &str) {}
    fn new_array(&mut self) {}
    fn push(&mut self, _: &mut (), _: ()) {}
    fn finish_array(&mut self, _: ()) {}
    fn new_object(&mut self) {}
    fn contains(&self, _: &(), _: &str) -> bool {
        false
    }
    fn key(&mut self, _: &str) {}
    fn insert(&mut self, _: &mut (), _: (), _: ()) {}
    fn finish_object(&mut self, _: ()) {}
}

/// The keys of the top-level object of `source` in the order the text writes them.
pub(crate) fn top_level_keys(source: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut parser = Parser::from_str(source);
    if parser.parse_whitespace() != Some(b'{') {
        return keys;
    }
    parser.discard();
    loop {
        match parser.parse_whitespace() {
            Some(b',') => parser.discard(),
            Some(b'"') => {}
            _ => return keys,
        }
        if parser.parse_whitespace() != Some(b'"') {
            return keys;
        }
        parser.discard();
        let Ok(text) = parser.parse_str() else {
            return keys;
        };
        keys.push(match text {
            Text::Input(start, end) => parser.str_at(start, end).to_owned(),
            Text::Scratch => parser.scratch_str().to_owned(),
        });
        if parser.parse_whitespace() != Some(b':') {
            return keys;
        }
        parser.discard();
        if parser.parse_value(&mut Discard).is_err() {
            return keys;
        }
    }
}
