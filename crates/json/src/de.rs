//! Typed reading: a document read straight into typed values, with wrong shapes reported at the
//! position a streaming reader has reached.
//!
//! [`Deserializer`] reads one value at a time. A type reads itself by calling the methods below in
//! the order its text is written: [`string`](Deserializer::string),
//! [`unsigned`](Deserializer::unsigned), [`option`](Deserializer::option),
//! [`sequence`](Deserializer::sequence) and [`read_struct`](Deserializer::read_struct) with a
//! [`MapReader`] for objects and a [`SeqReader`] for arrays. Errors that the text itself does not
//! cause (a missing, repeated or unknown field, a value of the wrong kind) have no position when
//! they are made and get the position the reader has reached once the value they belong to has
//! been read, which is where the reader reports them.

use super::{Code, Discard, Parser, Text};
use crate::error::{Error, Result};
use crate::value::Value;
use crate::ValueBuilder;

/// What a struct is called and the fields it has, in the order they are declared.
pub struct Struct {
    pub name: &'static str,
    pub fields: &'static [&'static str],
    /// What errors say was wanted when the value is neither an object nor an array: the
    /// description of the type, such as `struct Point`.
    pub expecting: &'static str,
}

/// A reader of typed values over one document.
pub struct Deserializer<'a> {
    parser: Parser<'a>,
    /// Reading text that was set aside earlier: errors keep no position of their own and a number
    /// that is not an integer is described as a map.
    buffered: bool,
}

/// A number as the integer readers see it.
enum Scanned {
    Float(f64),
    Unsigned(u64),
    Signed(i64),
}

/// A value of the wrong kind, described the way "invalid type" errors name it.
fn describe_float(value: f64) -> String {
    format!("floating point `{}`", crate::float::f64_text(value))
}

fn one_of(names: &[&str]) -> String {
    match names.len() {
        1 => format!("`{}`", names[0]),
        2 => format!("`{}` or `{}`", names[0], names[1]),
        _ => {
            let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
            format!("one of {}", quoted.join(", "))
        }
    }
}

/// `unknown field `x`, expected one of `a`, `b``.
pub fn unknown_field(field: &str, expected: &[&str]) -> Error {
    if expected.is_empty() {
        Error::custom(format!("unknown field `{field}`, there are no fields"))
    } else {
        Error::custom(format!(
            "unknown field `{field}`, expected {}",
            one_of(expected)
        ))
    }
}

/// `missing field `x``.
pub fn missing_field(field: &str) -> Error {
    Error::custom(format!("missing field `{field}`"))
}

/// `duplicate field `x``.
pub fn duplicate_field(field: &str) -> Error {
    Error::custom(format!("duplicate field `{field}`"))
}

/// `invalid length 1, expected struct S with 2 elements`.
pub fn invalid_length(length: usize, expected: &str) -> Error {
    Error::custom(format!("invalid length {length}, expected {expected}"))
}

/// `invalid value: string "x", expected "a" or "b"`.
pub fn invalid_string_value(found: &str, first: &str, second: &str) -> Error {
    Error::custom(format!(
        "invalid value: string {found:?}, expected {first:?} or {second:?}"
    ))
}

impl<'a> Deserializer<'a> {
    pub fn from_slice(bytes: &'a [u8]) -> Self {
        Deserializer {
            parser: Parser::from_slice(bytes),
            buffered: false,
        }
    }

    /// Fails unless only whitespace is left.
    pub fn end(&mut self) -> Result<()> {
        self.parser.end()
    }

    /// Gives an error that has no position the position the reader has reached.
    pub fn fix_position(&self, error: Error) -> Error {
        if error.line() != 0 || self.buffered {
            return error;
        }
        let (line, column) = self.parser.position();
        Error::syntax(error.code().clone(), line, column)
    }

    fn peek_value(&mut self) -> Result<u8> {
        match self.parser.parse_whitespace() {
            Some(byte) => Ok(byte),
            None => Err(self.parser.peek_error(Code::EofWhileParsingValue)),
        }
    }

    fn text_of(&self, text: Text) -> String {
        match text {
            Text::Input(start, end) => self.parser.str_at(start, end).to_owned(),
            Text::Scratch => self.parser.scratch_str().to_owned(),
        }
    }

    // ------------------------------------------------------------ numbers

    /// An integer the way a streaming reader scans it: whole numbers that fit 64 bits stay
    /// integers; anything else is a float.
    fn scan_integer(&mut self, positive: bool) -> Result<Scanned> {
        let parser = &mut self.parser;
        let Some(next) = parser.next() else {
            return Err(parser.error(Code::EofWhileParsingValue));
        };
        match next {
            b'0' => {
                if parser.peek_or_null().is_ascii_digit() {
                    Err(parser.peek_error(Code::InvalidNumber))
                } else {
                    self.finish_number(positive, 0)
                }
            }
            c @ b'1'..=b'9' => {
                let mut significand = u64::from(c - b'0');
                loop {
                    let c = self.parser.peek_or_null();
                    if !c.is_ascii_digit() {
                        return self.finish_number(positive, significand);
                    }
                    let digit = u64::from(c - b'0');
                    match significand
                        .checked_mul(10)
                        .and_then(|value| value.checked_add(digit))
                    {
                        Some(next) => {
                            self.parser.discard();
                            significand = next;
                        }
                        None => {
                            return Ok(Scanned::Float(self.long_integer(positive, significand)?));
                        }
                    }
                }
            }
            _ => Err(self.parser.error(Code::InvalidNumber)),
        }
    }

    fn finish_number(&mut self, positive: bool, significand: u64) -> Result<Scanned> {
        Ok(match self.parser.peek_or_null() {
            b'.' => Scanned::Float(self.decimal(positive, significand, 0)?),
            b'e' | b'E' => Scanned::Float(self.exponent(positive, significand, 0)?),
            _ => {
                if positive {
                    Scanned::Unsigned(significand)
                } else {
                    let negated = (significand as i64).wrapping_neg();
                    if negated >= 0 {
                        Scanned::Float(-(significand as f64))
                    } else {
                        Scanned::Signed(negated)
                    }
                }
            }
        })
    }

    fn decimal(&mut self, positive: bool, mut significand: u64, before: i32) -> Result<f64> {
        self.parser.discard();
        let mut after = 0i32;
        loop {
            let c = self.parser.peek_or_null();
            if !c.is_ascii_digit() {
                break;
            }
            let digit = u64::from(c - b'0');
            match significand
                .checked_mul(10)
                .and_then(|value| value.checked_add(digit))
            {
                Some(next) => {
                    self.parser.discard();
                    significand = next;
                    after -= 1;
                }
                None => return self.decimal_overflow(positive, significand, before + after),
            }
        }
        if after == 0 {
            return match self.parser.peek() {
                Some(_) => Err(self.parser.peek_error(Code::InvalidNumber)),
                None => Err(self.parser.peek_error(Code::EofWhileParsingValue)),
            };
        }
        let exponent = before + after;
        match self.parser.peek_or_null() {
            b'e' | b'E' => self.exponent(positive, significand, exponent),
            _ => self.float_from_parts(positive, significand, exponent),
        }
    }

    fn decimal_overflow(&mut self, positive: bool, significand: u64, exponent: i32) -> Result<f64> {
        while self.parser.peek_or_null().is_ascii_digit() {
            self.parser.discard();
        }
        match self.parser.peek_or_null() {
            b'e' | b'E' => self.exponent(positive, significand, exponent),
            _ => self.float_from_parts(positive, significand, exponent),
        }
    }

    fn long_integer(&mut self, positive: bool, significand: u64) -> Result<f64> {
        let mut exponent = 0i32;
        loop {
            match self.parser.peek_or_null() {
                b'0'..=b'9' => {
                    self.parser.discard();
                    exponent += 1;
                }
                b'.' => return self.decimal(positive, significand, exponent),
                b'e' | b'E' => return self.exponent(positive, significand, exponent),
                _ => return self.float_from_parts(positive, significand, exponent),
            }
        }
    }

    fn exponent(&mut self, positive: bool, significand: u64, starting: i32) -> Result<f64> {
        self.parser.discard();
        let positive_exponent = match self.parser.peek_or_null() {
            b'+' => {
                self.parser.discard();
                true
            }
            b'-' => {
                self.parser.discard();
                false
            }
            _ => true,
        };
        let Some(next) = self.parser.next() else {
            return Err(self.parser.error(Code::EofWhileParsingValue));
        };
        if !next.is_ascii_digit() {
            return Err(self.parser.error(Code::InvalidNumber));
        }
        let mut exponent = i32::from(next - b'0');
        while self.parser.peek_or_null().is_ascii_digit() {
            let digit = i32::from(self.parser.peek_or_null() - b'0');
            self.parser.discard();
            match exponent
                .checked_mul(10)
                .and_then(|value| value.checked_add(digit))
            {
                Some(next) => exponent = next,
                None => {
                    if significand != 0 && positive_exponent {
                        return Err(self.parser.error(Code::NumberOutOfRange));
                    }
                    while self.parser.peek_or_null().is_ascii_digit() {
                        self.parser.discard();
                    }
                    return Ok(if positive { 0.0 } else { -0.0 });
                }
            }
        }
        let total = if positive_exponent {
            starting.saturating_add(exponent)
        } else {
            starting.saturating_sub(exponent)
        };
        self.float_from_parts(positive, significand, total)
    }

    fn float_from_parts(
        &mut self,
        positive: bool,
        significand: u64,
        mut exponent: i32,
    ) -> Result<f64> {
        let mut value = significand as f64;
        loop {
            match POW10.get(exponent.wrapping_abs() as usize) {
                Some(&power) => {
                    if exponent >= 0 {
                        value *= power;
                        if value.is_infinite() {
                            return Err(self.parser.error(Code::NumberOutOfRange));
                        }
                    } else {
                        value /= power;
                    }
                    break;
                }
                None => {
                    if value == 0.0 {
                        break;
                    }
                    if exponent >= 0 {
                        return Err(self.parser.error(Code::NumberOutOfRange));
                    }
                    value /= 1e308;
                    exponent += 308;
                }
            }
        }
        Ok(if positive { value } else { -value })
    }

    /// The error for the value that is next being of another kind than `expected`; reads the
    /// value to describe it.
    fn invalid_type(&mut self, expected: &str) -> Error {
        let described = match self.parser.peek_or_null() {
            b'n' => {
                self.parser.discard();
                if let Err(error) = self.parser.parse_ident(b"ull") {
                    return error;
                }
                "null".to_owned()
            }
            b't' => {
                self.parser.discard();
                if let Err(error) = self.parser.parse_ident(b"rue") {
                    return error;
                }
                "boolean `true`".to_owned()
            }
            b'f' => {
                self.parser.discard();
                if let Err(error) = self.parser.parse_ident(b"alse") {
                    return error;
                }
                "boolean `false`".to_owned()
            }
            c @ (b'-' | b'0'..=b'9') => {
                let positive = c != b'-';
                if !positive {
                    self.parser.discard();
                }
                match self.parser.parse_number(positive) {
                    Ok(number) => self.describe_number(number.as_str(), positive),
                    Err(error) => return error,
                }
            }
            b'"' => {
                self.parser.discard();
                match self.parser.parse_str() {
                    Ok(text) => format!("string {:?}", self.text_of(text)),
                    Err(error) => return error,
                }
            }
            b'[' => "sequence".to_owned(),
            b'{' => "map".to_owned(),
            _ => return self.parser.peek_error(Code::ExpectedSomeValue),
        };
        self.fix_position(Error::custom(format!(
            "invalid type: {described}, expected {expected}"
        )))
    }

    fn describe_number(&self, text: &str, positive: bool) -> String {
        if positive {
            if let Ok(value) = text.parse::<u64>() {
                return format!("integer `{value}`");
            }
        } else if let Ok(value) = text.parse::<i64>() {
            return format!("integer `{value}`");
        }
        if self.buffered { "map" } else { "number" }.to_owned()
    }

    // ------------------------------------------------------------ scalars

    /// A whole number of at most `max`, called `name` in errors.
    pub fn unsigned(&mut self, name: &str, max: u64) -> Result<u64> {
        let peek = self.peek_value()?;
        let value = match peek {
            b'-' => {
                self.parser.discard();
                let scanned = self.scan_integer(false)?;
                Self::visit_integer(scanned, name, max)
            }
            b'0'..=b'9' => {
                let scanned = self.scan_integer(true)?;
                Self::visit_integer(scanned, name, max)
            }
            _ => Err(self.invalid_type(name)),
        };
        value.map_err(|error| self.fix_position(error))
    }

    fn visit_integer(scanned: Scanned, name: &str, max: u64) -> Result<u64> {
        match scanned {
            Scanned::Float(value) => Err(Error::custom(format!(
                "invalid type: {}, expected {name}",
                describe_float(value)
            ))),
            Scanned::Unsigned(value) if value <= max => Ok(value),
            Scanned::Unsigned(value) => Err(Error::custom(format!(
                "invalid value: integer `{value}`, expected {name}"
            ))),
            Scanned::Signed(value) => Err(Error::custom(format!(
                "invalid value: integer `{value}`, expected {name}"
            ))),
        }
    }

    pub fn u16(&mut self) -> Result<u16> {
        self.unsigned("u16", u64::from(u16::MAX))
            .map(|value| value as u16)
    }

    pub fn u32(&mut self) -> Result<u32> {
        self.unsigned("u32", u64::from(u32::MAX))
            .map(|value| value as u32)
    }

    pub fn u64(&mut self) -> Result<u64> {
        self.unsigned("u64", u64::MAX)
    }

    pub fn string(&mut self) -> Result<String> {
        let peek = self.peek_value()?;
        let value = if peek == b'"' {
            self.parser.discard();
            let text = self.parser.parse_str()?;
            Ok(self.text_of(text))
        } else {
            Err(self.invalid_type("a string"))
        };
        value.map_err(|error| self.fix_position(error))
    }

    pub fn boolean(&mut self) -> Result<bool> {
        let peek = self.peek_value()?;
        let value = match peek {
            b't' => {
                self.parser.discard();
                self.parser.parse_ident(b"rue")?;
                Ok(true)
            }
            b'f' => {
                self.parser.discard();
                self.parser.parse_ident(b"alse")?;
                Ok(false)
            }
            _ => Err(self.invalid_type("a boolean")),
        };
        value.map_err(|error| self.fix_position(error))
    }

    /// `null` is `None`; anything else is read by `read`.
    pub fn option<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        if self.parser.parse_whitespace() == Some(b'n') {
            self.parser.discard();
            self.parser.parse_ident(b"ull")?;
            return Ok(None);
        }
        read(self).map(Some)
    }

    /// Any value, as a [`Value`].
    pub fn value(&mut self) -> Result<Value> {
        self.parser.parse_value(&mut ValueBuilder)
    }

    /// A value that must be `null` (a unit variant's content); `expected` names what was wanted.
    pub fn unit(&mut self, expected: &str) -> Result<()> {
        let peek = self.peek_value()?;
        let value = match peek {
            b'n' => {
                self.parser.discard();
                self.parser.parse_ident(b"ull")?;
                Ok(())
            }
            b't' => {
                self.parser.discard();
                self.parser.parse_ident(b"rue")?;
                Err(Error::custom(format!(
                    "invalid type: boolean `true`, expected {expected}"
                )))
            }
            b'f' => {
                self.parser.discard();
                self.parser.parse_ident(b"alse")?;
                Err(Error::custom(format!(
                    "invalid type: boolean `false`, expected {expected}"
                )))
            }
            c @ (b'-' | b'0'..=b'9') => {
                let positive = c != b'-';
                if !positive {
                    self.parser.discard();
                }
                let number = self.parser.parse_number(positive)?;
                let text = number.as_str();
                let integer = if positive {
                    text.parse::<u64>().map(|value| value.to_string()).ok()
                } else {
                    text.parse::<i64>().map(|value| value.to_string()).ok()
                };
                Err(Error::custom(match integer {
                    Some(value) => format!("invalid type: integer `{value}`, expected {expected}"),
                    None => format!("invalid type: map, expected {expected}"),
                }))
            }
            b'"' => {
                self.parser.discard();
                let text = self.parser.parse_str()?;
                Err(Error::custom(format!(
                    "invalid type: string {:?}, expected {expected}",
                    self.text_of(text)
                )))
            }
            b'[' => {
                self.parser.enter()?;
                self.parser.discard();
                let found = Error::custom(format!("invalid type: sequence, expected {expected}"));
                let _ = self.parser.end_array();
                Err(found)
            }
            b'{' => {
                self.parser.enter()?;
                self.parser.discard();
                let found = Error::custom(format!("invalid type: map, expected {expected}"));
                let _ = self.parser.end_object();
                Err(found)
            }
            _ => Err(self.parser.peek_error(Code::ExpectedSomeValue)),
        };
        value.map_err(|error| self.fix_position(error))
    }

    /// An array whose elements `read` reads.
    pub fn sequence<T>(&mut self, mut read: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let peek = self.peek_value()?;
        let value = if peek == b'[' {
            self.parser.enter()?;
            self.parser.discard();
            let mut items = Vec::new();
            let mut first = true;
            let ret = loop {
                match self.parser.array_has_next(&mut first) {
                    Ok(true) => match read(self) {
                        Ok(item) => items.push(item),
                        Err(error) => break Err(error),
                    },
                    Ok(false) => break Ok(items),
                    Err(error) => break Err(error),
                }
            };
            match (ret, self.parser.end_array()) {
                (Ok(items), Ok(())) => Ok(items),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        } else {
            Err(self.invalid_type("a sequence"))
        };
        value.map_err(|error| self.fix_position(error))
    }

    /// The name of a variant written as a string, found in `variants`; `Err` for any other name.
    pub fn variant_name(&mut self, variants: &'static [&'static str]) -> Result<usize> {
        let peek = self.peek_value()?;
        let value = if peek == b'"' {
            self.parser.discard();
            let text = self.parser.parse_str()?;
            let name = self.text_of(text);
            match variants.iter().position(|variant| *variant == name) {
                Some(index) => Ok(index),
                None => Err(Error::custom(format!(
                    "unknown variant `{name}`, expected {}",
                    one_of(variants)
                ))),
            }
        } else {
            Err(self.invalid_type("variant identifier"))
        };
        value.map_err(|error| self.fix_position(error))
    }

    /// An enum value naming a unit variant: the name as a string, or an object with the name as
    /// its only key and `null` as its value.
    pub fn unit_variant(&mut self, variants: &'static [&'static str]) -> Result<usize> {
        match self.parser.parse_whitespace() {
            Some(b'{') => {
                self.parser.enter()?;
                self.parser.discard();
                let ret = self.variant_name(variants).and_then(|index| {
                    self.colon()?;
                    self.unit("unit")?;
                    Ok(index)
                });
                let index = ret?;
                match self.parser.parse_whitespace() {
                    Some(b'}') => {
                        self.parser.discard();
                        self.parser.remaining_depth += 1;
                        Ok(index)
                    }
                    Some(_) => Err(self.parser.error(Code::ExpectedSomeValue)),
                    None => Err(self.parser.error(Code::EofWhileParsingObject)),
                }
            }
            Some(b'"') => self.variant_name(variants),
            Some(_) => Err(self.parser.peek_error(Code::ExpectedSomeValue)),
            None => Err(self.parser.peek_error(Code::EofWhileParsingValue)),
        }
    }

    /// Reads the `:` that follows a key.
    pub fn colon(&mut self) -> Result<()> {
        self.parser.expect_colon()
    }

    /// Reads a value and keeps only where it is, to read it later with [`read_buffered`].
    ///
    /// [`read_buffered`]: Deserializer::read_buffered
    pub fn buffer_value(&mut self) -> Result<Buffered> {
        self.parser.parse_whitespace();
        let start = self.parser.index;
        self.parser.parse_value(&mut Discard)?;
        Ok(Buffered {
            start,
            end: self.parser.index,
        })
    }

    /// Reads a value that was set aside by [`buffer_value`]. Errors keep no position of their
    /// own: they get the position of the value they are part of.
    ///
    /// [`buffer_value`]: Deserializer::buffer_value
    pub fn read_buffered<T>(
        &self,
        buffered: Buffered,
        read: impl FnOnce(&mut Deserializer<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut inner = Deserializer {
            parser: Parser::from_slice(&self.parser.input[buffered.start..buffered.end]),
            buffered: true,
        };
        read(&mut inner)
    }

    // ------------------------------------------------------------ structs

    /// An object or an array read as the struct `spec`. `from_map` reads the members of an
    /// object; `from_seq` reads the elements of an array.
    pub fn read_struct<T>(
        &mut self,
        spec: &'static Struct,
        from_map: impl FnOnce(&mut Self, &mut MapReader) -> Result<T>,
        from_seq: impl FnOnce(&mut Self, &mut SeqReader) -> Result<T>,
    ) -> Result<T> {
        let peek = self.peek_value()?;
        let value = match peek {
            b'[' => {
                self.parser.enter()?;
                self.parser.discard();
                let mut reader = SeqReader {
                    spec,
                    index: 0,
                    first: true,
                };
                let ret = from_seq(self, &mut reader);
                match (ret, self.parser.end_array()) {
                    (Ok(value), Ok(())) => Ok(value),
                    (Err(error), _) | (_, Err(error)) => Err(error),
                }
            }
            b'{' => {
                self.parser.enter()?;
                self.parser.discard();
                let mut reader = MapReader {
                    spec,
                    first: true,
                    seen: vec![false; spec.fields.len()],
                };
                let ret = from_map(self, &mut reader);
                match (ret, self.parser.end_object()) {
                    (Ok(value), Ok(())) => Ok(value),
                    (Err(error), _) | (_, Err(error)) => Err(error),
                }
            }
            _ => Err(self.invalid_type(spec.expecting)),
        };
        value.map_err(|error| self.fix_position(error))
    }
}

/// Where a value that was set aside is in the input.
#[derive(Clone, Copy, Debug)]
pub struct Buffered {
    start: usize,
    end: usize,
}

/// The members of an object being read as a struct.
pub struct MapReader {
    spec: &'static Struct,
    first: bool,
    seen: Vec<bool>,
}

impl MapReader {
    /// The next key as written, or `None` when the object ends.
    pub fn next_key(&mut self, de: &mut Deserializer<'_>) -> Result<Option<String>> {
        Ok(de
            .parser
            .object_next_key(&mut self.first)?
            .map(|(key, _)| key.into_owned()))
    }

    /// The index of the next field, with the `:` already read, or `None` when the object ends.
    /// A key that is not a field of the struct, or that repeats one, is an error.
    pub fn next_field(&mut self, de: &mut Deserializer<'_>) -> Result<Option<usize>> {
        let Some(key) = self.next_key(de)? else {
            return Ok(None);
        };
        let Some(index) = self.spec.fields.iter().position(|field| *field == key) else {
            return Err(unknown_field(&key, self.spec.fields));
        };
        if self.seen[index] {
            return Err(duplicate_field(self.spec.fields[index]));
        }
        self.seen[index] = true;
        de.colon()?;
        Ok(Some(index))
    }

    /// A field that has to be there.
    pub fn required<T>(&self, index: usize, value: Option<T>) -> Result<T> {
        value.ok_or_else(|| missing_field(self.spec.fields[index]))
    }
}

/// The elements of an array being read as a struct.
pub struct SeqReader {
    spec: &'static Struct,
    index: usize,
    first: bool,
}

impl SeqReader {
    fn expecting(&self) -> String {
        let count = self.spec.fields.len();
        format!(
            "{} with {count} element{}",
            self.spec.expecting,
            if count == 1 { "" } else { "s" }
        )
    }

    /// The next element, or `None` when the array has ended.
    pub fn next<'a, T>(
        &mut self,
        de: &mut Deserializer<'a>,
        read: impl FnOnce(&mut Deserializer<'a>) -> Result<T>,
    ) -> Result<Option<T>> {
        if !de.parser.array_has_next(&mut self.first)? {
            return Ok(None);
        }
        self.index += 1;
        read(de).map(Some)
    }

    /// An element that has to be there.
    pub fn required<'a, T>(
        &mut self,
        de: &mut Deserializer<'a>,
        read: impl FnOnce(&mut Deserializer<'a>) -> Result<T>,
    ) -> Result<T> {
        let position = self.index;
        match self.next(de, read)? {
            Some(value) => Ok(value),
            None => Err(invalid_length(position, &self.expecting())),
        }
    }

    /// An element that is `T::default()` when the array ends before it.
    pub fn defaulted<'a, T: Default>(
        &mut self,
        de: &mut Deserializer<'a>,
        read: impl FnOnce(&mut Deserializer<'a>) -> Result<T>,
    ) -> Result<T> {
        Ok(self.next(de, read)?.unwrap_or_default())
    }
}

static POW10: [f64; 309] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22, 1e23, 1e24, 1e25, 1e26, 1e27, 1e28, 1e29, 1e30, 1e31, 1e32,
    1e33, 1e34, 1e35, 1e36, 1e37, 1e38, 1e39, 1e40, 1e41, 1e42, 1e43, 1e44, 1e45, 1e46, 1e47, 1e48,
    1e49, 1e50, 1e51, 1e52, 1e53, 1e54, 1e55, 1e56, 1e57, 1e58, 1e59, 1e60, 1e61, 1e62, 1e63, 1e64,
    1e65, 1e66, 1e67, 1e68, 1e69, 1e70, 1e71, 1e72, 1e73, 1e74, 1e75, 1e76, 1e77, 1e78, 1e79, 1e80,
    1e81, 1e82, 1e83, 1e84, 1e85, 1e86, 1e87, 1e88, 1e89, 1e90, 1e91, 1e92, 1e93, 1e94, 1e95, 1e96,
    1e97, 1e98, 1e99, 1e100, 1e101, 1e102, 1e103, 1e104, 1e105, 1e106, 1e107, 1e108, 1e109, 1e110,
    1e111, 1e112, 1e113, 1e114, 1e115, 1e116, 1e117, 1e118, 1e119, 1e120, 1e121, 1e122, 1e123,
    1e124, 1e125, 1e126, 1e127, 1e128, 1e129, 1e130, 1e131, 1e132, 1e133, 1e134, 1e135, 1e136,
    1e137, 1e138, 1e139, 1e140, 1e141, 1e142, 1e143, 1e144, 1e145, 1e146, 1e147, 1e148, 1e149,
    1e150, 1e151, 1e152, 1e153, 1e154, 1e155, 1e156, 1e157, 1e158, 1e159, 1e160, 1e161, 1e162,
    1e163, 1e164, 1e165, 1e166, 1e167, 1e168, 1e169, 1e170, 1e171, 1e172, 1e173, 1e174, 1e175,
    1e176, 1e177, 1e178, 1e179, 1e180, 1e181, 1e182, 1e183, 1e184, 1e185, 1e186, 1e187, 1e188,
    1e189, 1e190, 1e191, 1e192, 1e193, 1e194, 1e195, 1e196, 1e197, 1e198, 1e199, 1e200, 1e201,
    1e202, 1e203, 1e204, 1e205, 1e206, 1e207, 1e208, 1e209, 1e210, 1e211, 1e212, 1e213, 1e214,
    1e215, 1e216, 1e217, 1e218, 1e219, 1e220, 1e221, 1e222, 1e223, 1e224, 1e225, 1e226, 1e227,
    1e228, 1e229, 1e230, 1e231, 1e232, 1e233, 1e234, 1e235, 1e236, 1e237, 1e238, 1e239, 1e240,
    1e241, 1e242, 1e243, 1e244, 1e245, 1e246, 1e247, 1e248, 1e249, 1e250, 1e251, 1e252, 1e253,
    1e254, 1e255, 1e256, 1e257, 1e258, 1e259, 1e260, 1e261, 1e262, 1e263, 1e264, 1e265, 1e266,
    1e267, 1e268, 1e269, 1e270, 1e271, 1e272, 1e273, 1e274, 1e275, 1e276, 1e277, 1e278, 1e279,
    1e280, 1e281, 1e282, 1e283, 1e284, 1e285, 1e286, 1e287, 1e288, 1e289, 1e290, 1e291, 1e292,
    1e293, 1e294, 1e295, 1e296, 1e297, 1e298, 1e299, 1e300, 1e301, 1e302, 1e303, 1e304, 1e305,
    1e306, 1e307, 1e308,
];
