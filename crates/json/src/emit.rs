//! Writing JSON: the [`ToJson`] trait, the [`Emitter`] it writes to, and the compact and pretty
//! text writers.

use crate::error::{Error, Result};
use crate::float::write_f64;
use crate::map::Map;
use crate::number::Number;
use crate::value::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

/// Where a value writes itself. A value calls these in document order: scalars directly, and for a
/// container `begin_*`, then `array_item` or `object_key` before each member, then `end_*`.
pub trait Emitter {
    fn null(&mut self);
    fn boolean(&mut self, value: bool);
    /// A number whose text is already valid JSON number text.
    fn number_text(&mut self, text: &str);
    fn string(&mut self, text: &str);
    fn begin_array(&mut self);
    fn array_item(&mut self);
    fn end_array(&mut self);
    fn begin_object(&mut self);
    fn object_key(&mut self, key: &str);
    fn end_object(&mut self);

    /// Writes a whole [`Value`] in one call and returns `true`, for emitters that can do it faster
    /// than member by member. The default writes nothing and returns `false`.
    fn write_value(&mut self, _value: &Value) -> bool {
        false
    }

    fn i64(&mut self, value: i64) {
        self.number_text(&value.to_string());
    }

    fn u64(&mut self, value: u64) {
        self.number_text(&value.to_string());
    }

    fn i128(&mut self, value: i128) {
        self.number_text(&value.to_string());
    }

    fn u128(&mut self, value: u128) {
        self.number_text(&value.to_string());
    }

    /// A finite float as its shortest round-trip text; NaN and the infinities as `null`.
    fn f64(&mut self, value: f64) {
        if value.is_finite() {
            let mut text = String::with_capacity(24);
            write_f64(&mut text, value);
            self.number_text(&text);
        } else {
            self.null();
        }
    }
}

/// A type that can write itself as JSON.
pub trait ToJson {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()>;
}

// ---------------------------------------------------------------- text output

const ESCAPE: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut byte = 0;
    while byte < 0x20 {
        table[byte] = b'u';
        byte += 1;
    }
    table[0x08] = b'b';
    table[0x09] = b't';
    table[0x0a] = b'n';
    table[0x0c] = b'f';
    table[0x0d] = b'r';
    table[b'"' as usize] = b'"';
    table[b'\\' as usize] = b'\\';
    table
};

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Appends `text` as a quoted JSON string. Only `"`, `\` and the control characters below U+0020
/// are escaped; everything else, including `/`, DEL and non-ASCII text, is written as it is.
#[inline]
pub fn write_json_string(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    let bytes = text.as_bytes();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        let escape = ESCAPE[byte as usize];
        if escape == 0 {
            continue;
        }
        if start < index {
            out.extend_from_slice(&bytes[start..index]);
        }
        start = index + 1;
        out.push(b'\\');
        if escape == b'u' {
            out.extend_from_slice(b"u00");
            out.push(HEX[(byte >> 4) as usize]);
            out.push(HEX[(byte & 0xf) as usize]);
        } else {
            out.push(escape);
        }
    }
    if start < bytes.len() {
        out.extend_from_slice(&bytes[start..]);
    }
    out.push(b'"');
}

/// [`write_json_string`] onto a `String`.
#[inline]
pub fn write_json_str(out: &mut String, text: &str) {
    out.reserve(text.len() + 2);
    out.push('"');
    let mut rest = text;
    loop {
        let Some(index) = rest.bytes().position(|byte| ESCAPE[byte as usize] != 0) else {
            out.push_str(rest);
            break;
        };
        // The escaped byte is ASCII, so both sides of it are character boundaries.
        out.push_str(&rest[..index]);
        let byte = rest.as_bytes()[index];
        let escape = ESCAPE[byte as usize];
        out.push('\\');
        if escape == b'u' {
            out.push_str("u00");
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0xf) as usize] as char);
        } else {
            out.push(escape as char);
        }
        rest = &rest[index + 1..];
    }
    out.push('"');
}

/// [`write_json_string_ascii`] onto a `String`.
pub fn write_json_str_ascii(out: &mut String, text: &str) {
    let mut bytes = Vec::with_capacity(text.len() + 2);
    write_json_string_ascii(&mut bytes, text);
    // The writer emits ASCII only.
    out.push_str(std::str::from_utf8(&bytes).unwrap_or(""));
}

/// Like [`write_json_string`] but writes every non-ASCII character as `\uXXXX` (a surrogate pair
/// above U+FFFF), so the output is pure ASCII. The hex digits are lowercase.
pub fn write_json_string_ascii(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    let mut buffer = [0u16; 2];
    for character in text.chars() {
        let code = character as u32;
        if code < 0x80 {
            let byte = code as u8;
            let escape = ESCAPE[byte as usize];
            if escape == 0 {
                out.push(byte);
            } else {
                out.push(b'\\');
                if escape == b'u' {
                    out.extend_from_slice(b"u00");
                    out.push(HEX[(byte >> 4) as usize]);
                    out.push(HEX[(byte & 0xf) as usize]);
                } else {
                    out.push(escape);
                }
            }
        } else {
            for unit in character.encode_utf16(&mut buffer) {
                out.extend_from_slice(b"\\u");
                for shift in [12, 8, 4, 0] {
                    out.push(HEX[((*unit >> shift) & 0xf) as usize]);
                }
            }
        }
    }
    out.push(b'"');
}

/// How [`TextEmitter`] lays text out.
#[derive(Clone, Debug)]
pub struct Format {
    /// `None` writes compact text; `Some` writes one member per line, indented by this text per
    /// level (`Some("")` still starts a new line for each member).
    pub indent: Option<String>,
    /// Escape every non-ASCII character as `\uXXXX`.
    pub ensure_ascii: bool,
    /// Written after a comma between members, and (for compact text) nothing else is added.
    pub item_separator: Option<String>,
    /// Written between a key and its value.
    pub key_separator: Option<String>,
}

impl Format {
    pub fn compact() -> Self {
        Format {
            indent: None,
            ensure_ascii: false,
            item_separator: None,
            key_separator: None,
        }
    }

    pub fn pretty(width: usize) -> Self {
        Format {
            indent: Some(" ".repeat(width)),
            ..Format::compact()
        }
    }
}

/// Writes JSON text into a byte buffer.
pub struct TextEmitter {
    out: String,
    format: Format,
    /// One entry per open container: how many members it has so far.
    open: Vec<usize>,
    /// No indent and the default separators and escapes: the fast path.
    plain: bool,
    /// No indent.
    compact: bool,
    /// A newline followed by the indent repeated, as far as any level has needed.
    lines: String,
}

impl TextEmitter {
    pub fn new(format: Format) -> Self {
        TextEmitter::with_capacity(format, 4096)
    }

    pub fn with_capacity(format: Format, capacity: usize) -> Self {
        let compact = format.indent.is_none();
        let plain = compact
            && format.item_separator.is_none()
            && format.key_separator.is_none()
            && !format.ensure_ascii;
        TextEmitter {
            out: String::with_capacity(capacity),
            format,
            open: Vec::new(),
            plain,
            compact,
            lines: String::from("\n"),
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.out.into_bytes()
    }

    pub fn into_string(self) -> String {
        self.out
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.out.as_bytes()
    }

    /// A newline and the indent for `level`.
    fn write_line(&mut self, level: usize) {
        let Some(indent) = &self.format.indent else {
            return;
        };
        let wanted = 1 + level * indent.len();
        while self.lines.len() < wanted {
            self.lines.push_str(indent);
            if indent.is_empty() {
                break;
            }
        }
        self.out
            .push_str(&self.lines[..wanted.min(self.lines.len())]);
    }

    #[inline]
    fn member_start(&mut self) {
        let level = self.open.len();
        let Some(count) = self.open.last_mut() else {
            return;
        };
        let first = *count == 0;
        *count += 1;
        if !first {
            if self.plain {
                self.out.push(',');
            } else {
                match &self.format.item_separator {
                    Some(separator) => self.out.push_str(separator),
                    None => self.out.push(','),
                }
            }
        }
        if !self.compact {
            self.write_line(level);
        }
    }

    #[inline]
    fn close(&mut self, bracket: u8) {
        let count = self.open.pop().expect("a container is open");
        if self.format.indent.is_some() && count > 0 {
            let level = self.open.len();
            self.write_line(level);
        }
        self.out.push(bracket as char);
    }
}

/// Compact text for a value with the default separators.
fn write_compact(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(number.as_str()),
        Value::String(text) => write_json_str(out, text),
        Value::Array(items) => {
            out.push('[');
            let mut items = items.iter();
            if let Some(first) = items.next() {
                write_compact(out, first);
                for item in items {
                    out.push(',');
                    write_compact(out, item);
                }
            }
            out.push(']');
        }
        Value::Object(members) => {
            out.push('{');
            let mut first = true;
            for (key, item) in members {
                if !first {
                    out.push(',');
                }
                first = false;
                write_json_str(out, key);
                out.push(':');
                write_compact(out, item);
            }
            out.push('}');
        }
    }
}

impl Emitter for TextEmitter {
    fn write_value(&mut self, value: &Value) -> bool {
        // Only at the top level of the plain format: nothing is open and no separators are special.
        if !self.plain || !self.open.is_empty() {
            return false;
        }
        write_compact(&mut self.out, value);
        true
    }

    #[inline]
    fn null(&mut self) {
        self.out.push_str("null");
    }

    #[inline]
    fn boolean(&mut self, value: bool) {
        self.out.push_str(if value { "true" } else { "false" });
    }

    #[inline]
    fn number_text(&mut self, text: &str) {
        self.out.push_str(text);
    }

    #[inline]
    fn string(&mut self, text: &str) {
        if self.format.ensure_ascii {
            write_json_str_ascii(&mut self.out, text);
        } else {
            write_json_str(&mut self.out, text);
        }
    }

    #[inline]
    fn begin_array(&mut self) {
        self.out.push('[');
        self.open.push(0);
    }

    #[inline]
    fn array_item(&mut self) {
        self.member_start();
    }

    #[inline]
    fn end_array(&mut self) {
        self.close(b']');
    }

    #[inline]
    fn begin_object(&mut self) {
        self.out.push('{');
        self.open.push(0);
    }

    #[inline]
    fn object_key(&mut self, key: &str) {
        self.member_start();
        self.string(key);
        if self.plain {
            self.out.push(':');
            return;
        }
        match &self.format.key_separator {
            Some(separator) => self.out.push_str(separator),
            None if self.format.indent.is_some() => self.out.push_str(": "),
            None => self.out.push(':'),
        }
    }

    #[inline]
    fn end_object(&mut self) {
        self.close(b'}');
    }
}

// ---------------------------------------------------------------- building a Value

enum Frame {
    Array(Vec<Value>),
    Object(Map<String, Value>, Option<String>),
}

/// An [`Emitter`] that builds a [`Value`].
#[derive(Default)]
pub struct ValueEmitter {
    stack: Vec<Frame>,
    result: Option<Value>,
}

impl ValueEmitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finish(self) -> Value {
        self.result.unwrap_or(Value::Null)
    }

    fn push(&mut self, value: Value) {
        match self.stack.last_mut() {
            None => self.result = Some(value),
            Some(Frame::Array(items)) => items.push(value),
            Some(Frame::Object(members, key)) => {
                let key = key.take().unwrap_or_default();
                members.insert(key, value);
            }
        }
    }

    fn pop_frame(&mut self) {
        match self.stack.pop() {
            Some(Frame::Array(items)) => self.push(Value::Array(items)),
            Some(Frame::Object(members, _)) => self.push(Value::Object(members)),
            None => {}
        }
    }
}

impl Emitter for ValueEmitter {
    fn null(&mut self) {
        self.push(Value::Null);
    }

    fn boolean(&mut self, value: bool) {
        self.push(Value::Bool(value));
    }

    fn number_text(&mut self, text: &str) {
        self.push(Value::Number(Number::from_text(text.to_owned())));
    }

    fn string(&mut self, text: &str) {
        self.push(Value::String(text.to_owned()));
    }

    fn begin_array(&mut self) {
        self.stack.push(Frame::Array(Vec::new()));
    }

    fn array_item(&mut self) {}

    fn end_array(&mut self) {
        self.pop_frame();
    }

    fn begin_object(&mut self) {
        self.stack.push(Frame::Object(Map::new(), None));
    }

    fn object_key(&mut self, key: &str) {
        if let Some(Frame::Object(_, pending)) = self.stack.last_mut() {
            *pending = Some(key.to_owned());
        }
    }

    fn end_object(&mut self) {
        self.pop_frame();
    }
}

// ---------------------------------------------------------------- entry points

/// Compact JSON text for `value`.
pub fn to_string<T: ToJson + ?Sized>(value: &T) -> Result<String> {
    let mut out = TextEmitter::new(Format::compact());
    value.to_json(&mut out)?;
    Ok(out.into_string())
}

/// Compact JSON bytes for `value`.
pub fn to_vec<T: ToJson + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut out = TextEmitter::new(Format::compact());
    value.to_json(&mut out)?;
    Ok(out.into_bytes())
}

/// JSON text for `value`, one member per line and two spaces per level.
pub fn to_string_pretty<T: ToJson + ?Sized>(value: &T) -> Result<String> {
    to_string_with(value, Format::pretty(2))
}

/// JSON bytes for `value`, one member per line and two spaces per level.
pub fn to_vec_pretty<T: ToJson + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut out = TextEmitter::new(Format::pretty(2));
    value.to_json(&mut out)?;
    Ok(out.into_bytes())
}

/// JSON text for `value` in the given [`Format`].
pub fn to_string_with<T: ToJson + ?Sized>(value: &T, format: Format) -> Result<String> {
    let mut out = TextEmitter::new(format);
    value.to_json(&mut out)?;
    Ok(out.into_string())
}

/// Writes compact JSON for `value` to `writer`.
pub fn to_writer<W: std::io::Write, T: ToJson + ?Sized>(mut writer: W, value: &T) -> Result<()> {
    let bytes = to_vec(value)?;
    writer.write_all(&bytes).map_err(Error::custom)
}

/// Writes pretty JSON for `value` to `writer`.
pub fn to_writer_pretty<W: std::io::Write, T: ToJson + ?Sized>(
    mut writer: W,
    value: &T,
) -> Result<()> {
    let bytes = to_vec_pretty(value)?;
    writer.write_all(&bytes).map_err(Error::custom)
}

/// Converts any [`ToJson`] value into a [`Value`].
pub fn to_value<T: ToJson + ?Sized>(value: &T) -> Result<Value> {
    let mut out = ValueEmitter::new();
    value.to_json(&mut out)?;
    Ok(out.finish())
}

// ---------------------------------------------------------------- implementations

impl<T: ToJson + ?Sized> ToJson for &T {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        (**self).to_json(out)
    }
}

impl<T: ToJson + ?Sized> ToJson for &mut T {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        (**self).to_json(out)
    }
}

impl<T: ToJson + ?Sized> ToJson for Box<T> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        (**self).to_json(out)
    }
}

impl<T: ToJson + ToOwned + ?Sized> ToJson for Cow<'_, T> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        (**self).to_json(out)
    }
}

impl ToJson for bool {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.boolean(*self);
        Ok(())
    }
}

macro_rules! to_json_signed {
    ($($ty:ty),*) => {
        $(impl ToJson for $ty {
            fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
                out.i64(*self as i64);
                Ok(())
            }
        })*
    };
}

macro_rules! to_json_unsigned {
    ($($ty:ty),*) => {
        $(impl ToJson for $ty {
            fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
                out.u64(*self as u64);
                Ok(())
            }
        })*
    };
}

to_json_signed!(i8, i16, i32, i64, isize);
to_json_unsigned!(u8, u16, u32, u64, usize);

impl ToJson for i128 {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.i128(*self);
        Ok(())
    }
}

impl ToJson for u128 {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.u128(*self);
        Ok(())
    }
}

impl ToJson for f64 {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.f64(*self);
        Ok(())
    }
}

impl ToJson for str {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.string(self);
        Ok(())
    }
}

impl ToJson for String {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.string(self);
        Ok(())
    }
}

impl ToJson for std::path::Path {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        match self.to_str() {
            Some(text) => {
                out.string(text);
                Ok(())
            }
            None => Err(Error::custom("path contains invalid UTF-8 characters")),
        }
    }
}

impl ToJson for std::path::PathBuf {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        self.as_path().to_json(out)
    }
}

impl<T: ToJson> ToJson for std::collections::BTreeSet<T> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_array();
        for item in self {
            out.array_item();
            item.to_json(out)?;
        }
        out.end_array();
        Ok(())
    }
}

impl ToJson for char {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        let mut buffer = [0u8; 4];
        out.string(self.encode_utf8(&mut buffer));
        Ok(())
    }
}

impl ToJson for () {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.null();
        Ok(())
    }
}

impl<T: ToJson> ToJson for Option<T> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        match self {
            Some(value) => value.to_json(out),
            None => {
                out.null();
                Ok(())
            }
        }
    }
}

impl<T: ToJson> ToJson for [T] {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_array();
        for item in self {
            out.array_item();
            item.to_json(out)?;
        }
        out.end_array();
        Ok(())
    }
}

impl<T: ToJson> ToJson for Vec<T> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        self.as_slice().to_json(out)
    }
}

impl<T: ToJson, const N: usize> ToJson for [T; N] {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        self.as_slice().to_json(out)
    }
}

impl<A: ToJson, B: ToJson> ToJson for (A, B) {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_array();
        out.array_item();
        self.0.to_json(out)?;
        out.array_item();
        self.1.to_json(out)?;
        out.end_array();
        Ok(())
    }
}

impl<A: ToJson, B: ToJson, C: ToJson> ToJson for (A, B, C) {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_array();
        out.array_item();
        self.0.to_json(out)?;
        out.array_item();
        self.1.to_json(out)?;
        out.array_item();
        self.2.to_json(out)?;
        out.end_array();
        Ok(())
    }
}

impl<K: AsRef<str>, V: ToJson> ToJson for BTreeMap<K, V> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_object();
        for (key, value) in self {
            out.object_key(key.as_ref());
            value.to_json(out)?;
        }
        out.end_object();
        Ok(())
    }
}

impl<K: AsRef<str>, V: ToJson, S> ToJson for HashMap<K, V, S> {
    /// Members are written in key order so the output does not depend on hashing.
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        let mut members: Vec<(&K, &V)> = self.iter().collect();
        members.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
        out.begin_object();
        for (key, value) in members {
            out.object_key(key.as_ref());
            value.to_json(out)?;
        }
        out.end_object();
        Ok(())
    }
}

impl ToJson for Number {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.number_text(self.as_str());
        Ok(())
    }
}

impl ToJson for Map<String, Value> {
    fn to_json<E: Emitter>(&self, out: &mut E) -> Result<()> {
        out.begin_object();
        for (key, value) in self {
            out.object_key(key);
            value.to_json(out)?;
        }
        out.end_object();
        Ok(())
    }
}
