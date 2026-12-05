//! Guion's own TOML: reads TOML 1.1 (and strict TOML 1.0), keeps the text of a document while it is edited,
//! and writes fresh documents. It has no dependencies.
//!
//! * [`from_str`] and [`from_str_with`] read a document into a [`Value`].
//! * [`Document`] reads a document and remembers every byte of it: comments, blank lines, key order, quote
//!   styles, number formats, and whether a table is written with a header, with dotted keys or inline. Its
//!   edits change only the lines they are about.
//! * [`to_string`] and [`to_string_pretty`] write a [`Value`] as a document.
//!
//! TOML 1.1 is the default. [`Version::V1_0`] rejects what only 1.1 allows: newlines and a trailing comma in
//! an inline table, the `\e` and `\xHH` escapes, and seconds left out of a time.

mod datetime;
mod document;
mod edit;
mod error;
mod parse;
mod ser;
mod tree;
mod value;

pub use datetime::{Date, Datetime, DatetimeError, DatetimeKind, Offset, Time};
pub use document::{Document, Kind, Paths, View};
pub use error::{line_column, Error};
pub use ser::{to_string, to_string_pretty};
pub use value::{map, Table, Value, ValueIndex};

/// A version of the TOML language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Version {
    /// TOML 1.0.0.
    V1_0,
    /// TOML 1.1.0, which reads everything 1.0 does and a little more.
    #[default]
    V1_1,
}

impl Version {
    /// `"1.0"` or `"1.1"`.
    pub fn name(self) -> &'static str {
        match self {
            Version::V1_0 => "1.0",
            Version::V1_1 => "1.1",
        }
    }

    /// The version a name such as `"1.0"` or `"1.1"` stands for.
    pub fn from_name(name: &str) -> Option<Version> {
        match name {
            "1.0" | "1.0.0" => Some(Version::V1_0),
            "1.1" | "1.1.0" => Some(Version::V1_1),
            _ => None,
        }
    }
}

/// Reads a document as TOML 1.1.
pub fn from_str(text: &str) -> Result<Value, Error> {
    from_str_with(text, Version::V1_1)
}

pub fn from_str_with(text: &str, version: Version) -> Result<Value, Error> {
    let parsed = parse::parse(text, version)?;
    Ok(Value::Table(document::table_value(&parsed.root)))
}

/// Reads a document from bytes, which must be UTF-8.
pub fn from_slice(bytes: &[u8]) -> Result<Value, Error> {
    from_slice_with(bytes, Version::V1_1)
}

pub fn from_slice_with(bytes: &[u8], version: Version) -> Result<Value, Error> {
    match std::str::from_utf8(bytes) {
        Ok(text) => from_str_with(text, version),
        Err(problem) => {
            let valid = &bytes[..problem.valid_up_to()];
            let text = String::from_utf8_lossy(valid);
            Err(Error::at(&text, valid.len(), "the text is not valid UTF-8"))
        }
    }
}
