//! Writing TOML: whole documents from values, and the text of one value, key or table for the editor.
//!
//! The layout is what the `toml` crate wrote for `guion.toml` and `guion.lock`, so files written before and
//! after the change are byte-identical: keys in ascending order, plain values first and then each table under
//! its own header, a blank line before every header, and `to_string_pretty` putting arrays of two or more
//! items on one line each.

use crate::error::Error;
use crate::value::{Table, Value};
use std::fmt::Write as _;

/// A document, written compactly.
pub fn to_string(value: &Value) -> Result<String, Error> {
    write_document(value, false)
}

/// A document, written with the items of an array of two or more on lines of their own.
pub fn to_string_pretty(value: &Value) -> Result<String, Error> {
    write_document(value, true)
}

fn write_document(value: &Value, pretty: bool) -> Result<String, Error> {
    let Value::Table(table) = value else {
        return Err(Error::plain("a TOML document must be a table"));
    };
    Ok(sections(&[], false, table, pretty))
}

/// The text of `table` as the sections of a document: its own key-value lines and every table below it, each
/// under a header. `path` holds the keys of the header that names `table` (empty for the document itself).
pub(crate) fn sections(
    path: &[String],
    array_element: bool,
    table: &Table,
    pretty: bool,
) -> String {
    let encoded: Vec<String> = path.iter().map(|key| key_text(key)).collect();
    sections_encoded(&encoded, array_element, table, pretty)
}

/// Like `sections`, with the keys of the header path already written as TOML key text.
pub(crate) fn sections_encoded(
    encoded: &[String],
    array_element: bool,
    table: &Table,
    pretty: bool,
) -> String {
    let mut writer = Writer {
        sections: Vec::new(),
        pretty,
    };
    writer.table(
        if encoded.is_empty() {
            None
        } else {
            Some(encoded.to_vec())
        },
        array_element,
        table,
    );
    let mut out = String::new();
    let mut first = true;
    for section in writer.sections.iter().flatten() {
        if !section.required() {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        section.write(&mut out);
    }
    out
}

struct Section {
    path: Option<Vec<String>>,
    body: String,
    has_children: bool,
    array: bool,
}

impl Section {
    fn required(&self) -> bool {
        if self.path.is_none() {
            !self.body.is_empty()
        } else {
            self.array || !self.body.is_empty() || !self.has_children
        }
    }

    fn write(&self, out: &mut String) {
        if let Some(path) = &self.path {
            out.push_str(if self.array { "[[" } else { "[" });
            out.push_str(&path.join("."));
            out.push_str(if self.array { "]]" } else { "]" });
            out.push('\n');
        }
        out.push_str(&self.body);
    }
}

struct Writer {
    sections: Vec<Option<Section>>,
    pretty: bool,
}

impl Writer {
    fn table(&mut self, path: Option<Vec<String>>, array: bool, table: &Table) {
        let position = self.sections.len();
        self.sections.push(None);
        let mut section = Section {
            path: path.clone(),
            body: String::new(),
            has_children: false,
            array,
        };
        for (key, value) in table {
            let encoded = key_text(key);
            match strategy(value) {
                Strategy::Value => {
                    section.body.push_str(&encoded);
                    section.body.push_str(" = ");
                    value_text_into(value, self.pretty, &mut section.body);
                    section.body.push('\n');
                }
                Strategy::ArrayOfTables => {
                    section.has_children = true;
                    let Value::Array(items) = value else { continue };
                    for item in items {
                        let Value::Table(inner) = item else { continue };
                        let mut child = path.clone().unwrap_or_default();
                        child.push(encoded.clone());
                        self.table(Some(child), true, inner);
                    }
                }
                Strategy::Table => {
                    section.has_children = true;
                    let Value::Table(inner) = value else { continue };
                    let mut child = path.clone().unwrap_or_default();
                    child.push(encoded);
                    self.table(Some(child), false, inner);
                }
            }
        }
        self.sections[position] = Some(section);
    }
}

enum Strategy {
    Value,
    Table,
    ArrayOfTables,
}

fn strategy(value: &Value) -> Strategy {
    match value {
        Value::Table(_) => Strategy::Table,
        Value::Array(items)
            if !items.is_empty() && items.iter().all(|item| matches!(item, Value::Table(_))) =>
        {
            Strategy::ArrayOfTables
        }
        _ => Strategy::Value,
    }
}

/// A value as it follows `key =`: arrays on one line, tables as inline tables.
pub(crate) fn value_text(value: &Value) -> String {
    let mut out = String::new();
    value_text_into(value, false, &mut out);
    out
}

fn value_text_into(value: &Value, pretty: bool, out: &mut String) {
    match value {
        Value::String(text) => string_text(text, out),
        Value::Integer(number) => {
            let _ = write!(out, "{number}");
        }
        Value::Float(number) => float_text(*number, true, out),
        Value::Boolean(flag) => {
            let _ = write!(out, "{flag}");
        }
        Value::Datetime(moment) => {
            let _ = write!(out, "{moment}");
        }
        Value::Array(items) => {
            let multiline = pretty && items.len() >= 2;
            out.push('[');
            let mut seen = false;
            for item in items {
                if multiline {
                    out.push_str("\n    ");
                } else if seen {
                    out.push_str(", ");
                }
                seen = true;
                value_text_into(item, pretty, out);
                if multiline {
                    out.push(',');
                }
            }
            if multiline && seen {
                out.push('\n');
            }
            out.push(']');
        }
        Value::Table(table) => {
            out.push('{');
            let mut seen = false;
            for (key, item) in table {
                if seen {
                    out.push(',');
                }
                seen = true;
                out.push(' ');
                out.push_str(&key_text(key));
                out.push_str(" = ");
                value_text_into(item, pretty, out);
            }
            if seen {
                out.push(' ');
            }
            out.push('}');
        }
    }
}

/// A float as TOML writes it. `drop_nan_sign` is what the document writer does; the editor keeps the sign.
pub(crate) fn float_text(number: f64, drop_nan_sign: bool, out: &mut String) {
    let negative = number.is_sign_negative();
    if number.is_nan() {
        out.push_str(if negative && !drop_nan_sign {
            "-nan"
        } else {
            "nan"
        });
    } else if number == 0.0 {
        out.push_str(if negative { "-0.0" } else { "0.0" });
    } else if number % 1.0 == 0.0 {
        let _ = write!(out, "{number}.0");
    } else {
        let _ = write!(out, "{number}");
    }
}

// ---------------------------------------------------------------- strings and keys

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Literal,
    Basic,
    MlLiteral,
    MlBasic,
}

struct Metrics {
    max_single: u8,
    max_double: u8,
    escape_codes: bool,
    escape: bool,
    newline: bool,
}

fn metrics(text: &str) -> Metrics {
    let mut result = Metrics {
        max_single: 0,
        max_double: 0,
        escape_codes: false,
        escape: false,
        newline: false,
    };
    let mut single = 0u8;
    let mut double = 0u8;
    for byte in text.bytes() {
        if byte == b'\'' {
            single = single.saturating_add(1);
            result.max_single = result.max_single.max(single);
        } else {
            single = 0;
        }
        if byte == b'"' {
            double = double.saturating_add(1);
            result.max_double = result.max_double.max(double);
        } else {
            double = 0;
        }
        match byte {
            b'\\' => result.escape = true,
            b'\t' => {}
            b'\n' => result.newline = true,
            byte if byte <= 0x1f || byte == 0x7f => result.escape_codes = true,
            _ => {}
        }
    }
    result
}

/// How a string is written: a plain basic string when it can be, then a literal one, then multi-line forms.
fn string_encoding(text: &str) -> Encoding {
    let metrics = metrics(text);
    if !(metrics.escape_codes || metrics.escape || metrics.max_double > 0 || metrics.newline) {
        return Encoding::Basic;
    }
    if !(metrics.escape_codes || metrics.max_single > 0 || metrics.newline) {
        return Encoding::Literal;
    }
    if !(metrics.escape_codes || metrics.escape || metrics.max_double > 2) {
        return Encoding::MlBasic;
    }
    if !(metrics.escape_codes || metrics.max_single > 2) {
        return Encoding::MlLiteral;
    }
    if metrics.newline {
        Encoding::MlBasic
    } else {
        Encoding::Basic
    }
}

pub(crate) fn string_text(text: &str, out: &mut String) {
    let encoding = string_encoding(text);
    let newline = text.contains('\n');
    write_string(text, Some(encoding), newline, out);
}

/// A key as it is written before `=`: bare when it can be, otherwise quoted.
pub(crate) fn key_text(key: &str) -> String {
    let mut unquoted = !key.is_empty();
    let mut single = false;
    let mut double = false;
    let mut escape_codes = false;
    let mut escape = false;
    for byte in key.bytes() {
        if !(byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') {
            unquoted = false;
        }
        match byte {
            b'\'' => single = true,
            b'"' => double = true,
            b'\\' => escape = true,
            b'\t' => {}
            byte if byte <= 0x1f || byte == 0x7f => escape_codes = true,
            _ => {}
        }
    }
    let encoding = if unquoted {
        None
    } else if !(escape_codes || escape || double) {
        Some(Encoding::Basic)
    } else if !(escape_codes || single) {
        Some(Encoding::Literal)
    } else {
        Some(Encoding::Basic)
    };
    let mut out = String::new();
    write_string(key, encoding, false, &mut out);
    out
}

fn write_string(decoded: &str, encoding: Option<Encoding>, newline: bool, out: &mut String) {
    let delimiter = match encoding {
        Some(Encoding::Literal) => "'",
        Some(Encoding::Basic) => "\"",
        Some(Encoding::MlLiteral) => "'''",
        Some(Encoding::MlBasic) => "\"\"\"",
        None => "",
    };
    let escaped = matches!(encoding, Some(Encoding::Basic | Encoding::MlBasic));
    let multiline = matches!(encoding, Some(Encoding::MlLiteral | Encoding::MlBasic));
    out.push_str(delimiter);
    if newline && multiline {
        out.push('\n');
    }
    if escaped {
        let max_double = if multiline { 2 } else { 0 };
        let mut stream = decoded;
        while !stream.is_empty() {
            let mut unescaped_end = 0;
            let mut escape: Option<&str> = None;
            let mut double = 0;
            for (index, byte) in stream.as_bytes().iter().enumerate() {
                if *byte == b'"' {
                    double += 1;
                    if max_double < double {
                        escape = Some("\\\"");
                        break;
                    }
                } else {
                    double = 0;
                }
                match *byte {
                    0x8 => {
                        escape = Some("\\b");
                        break;
                    }
                    0x9 => {
                        escape = Some("\\t");
                        break;
                    }
                    0xa => {
                        if !multiline {
                            escape = Some("\\n");
                            break;
                        }
                    }
                    0xc => {
                        escape = Some("\\f");
                        break;
                    }
                    0xd => {
                        escape = Some("\\r");
                        break;
                    }
                    0x22 => {}
                    0x5c => {
                        escape = Some("\\\\");
                        break;
                    }
                    byte if byte <= 0x1f || byte == 0x7f => break,
                    _ => {}
                }
                unescaped_end = index + 1;
            }
            out.push_str(&stream[..unescaped_end]);
            if let Some(escape) = escape {
                out.push_str(escape);
            }
            let end = unescaped_end + usize::from(escape.is_some());
            stream = &stream[end..];
            if escape.is_none() && !stream.is_empty() {
                let byte = stream.as_bytes()[0];
                let _ = write!(out, "\\u{:04X}", u32::from(byte));
                stream = &stream[1..];
            }
        }
    } else {
        out.push_str(decoded);
    }
    out.push_str(delimiter);
}
