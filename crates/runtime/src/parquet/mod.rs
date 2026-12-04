//! Flat Parquet files, read and written natively (`std:parquet`).
//!
//! The reader decodes a file row group by row group straight into typed columns, the shape
//! `csv_read_columns` gives: `i64`, `f64`, `bool`, `text` (codes into one dictionary per
//! column, in first-seen order) and `timestamp` (microseconds). The writer produces the files
//! pyarrow writes by default: optional columns, data page v1, dictionary-encoded text and
//! Snappy compression.
//!
//! Everything here is written in this tree: the Thrift compact protocol, the metadata
//! structures, every encoding and the codecs (zstd, Snappy, LZ4 and gzip through `guion-vm-core`, Brotli through
//! `brotli-decompressor`).

pub mod encoding;
pub mod metadata;
pub mod read;
pub mod thrift;
pub mod write;

use std::io;

/// The kind a column is read as, which is the kind of the frames column it becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    I64,
    F64,
    Bool,
    Text,
    Timestamp,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::I64 => "i64",
            Kind::F64 => "f64",
            Kind::Bool => "bool",
            Kind::Text => "text",
            Kind::Timestamp => "timestamp",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "i64" => Some(Kind::I64),
            "f64" => Some(Kind::F64),
            "bool" => Some(Kind::Bool),
            "text" => Some(Kind::Text),
            "timestamp" => Some(Kind::Timestamp),
            _ => None,
        }
    }
}

/// One column. Only the storage for `kind` has the column's length (for text, `codes` and
/// `dictionary`; for timestamps, `ints` in microseconds); the others are empty. `valid` is true
/// where a value is present; a missing row holds 0, 0.0, false or code 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    pub ints: Vec<i64>,
    pub floats: Vec<f64>,
    pub flags: Vec<bool>,
    pub codes: Vec<i64>,
    pub dictionary: Vec<String>,
    pub valid: Vec<bool>,
}

impl Column {
    pub fn view(&self) -> ColumnView<'_> {
        ColumnView {
            name: &self.name,
            kind: self.kind,
            ints: &self.ints,
            floats: &self.floats,
            flags: &self.flags,
            codes: &self.codes,
            dictionary: self.dictionary.iter().map(String::as_str).collect(),
            valid: &self.valid,
        }
    }
}

/// A column borrowed from where it is held, for writing without copying its arrays.
pub struct ColumnView<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub ints: &'a [i64],
    pub floats: &'a [f64],
    pub flags: &'a [bool],
    pub codes: &'a [i64],
    pub dictionary: Vec<&'a str>,
    pub valid: &'a [bool],
}

/// One top-level field of a file's schema, as `parquet_schema` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub physical: String,
    pub logical: String,
    /// The frames kind the field reads as, or empty when it is unsupported.
    pub kind: String,
    pub optional: bool,
    pub nested: bool,
}

/// Why a Parquet call failed.
#[derive(Debug)]
pub enum Failure {
    /// A typed error: one of the `E_PARQUET_*` or `E_COMPRESS_*` codes.
    Code(&'static str, String),
    /// Opening, reading or writing a file failed.
    Io(io::Error, &'static str),
    /// The allocation budget refused this many more bytes.
    Allocation(usize),
    /// The invocation was cancelled.
    Cancelled,
}

impl Failure {
    pub fn format(message: impl Into<String>) -> Self {
        Failure::Code("E_PARQUET_FORMAT", message.into())
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Failure::Code("E_PARQUET_UNSUPPORTED", message.into())
    }

    pub fn value(message: impl Into<String>) -> Self {
        Failure::Code("E_PARQUET_VALUE", message.into())
    }

    /// Puts the name of the file in front of a typed error's message.
    pub fn labelled(self, label: &str) -> Self {
        match self {
            Failure::Code(code, message) if !label.is_empty() => {
                Failure::Code(code, format!("{label}: {message}"))
            }
            other => other,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Failure::Io(error, "read")
    }
}

/// What a read or write reports to and asks of its host.
pub struct Meter<'a> {
    /// Charges this many bytes to the allocation budget; false when it is exhausted.
    pub charge: &'a mut dyn FnMut(usize) -> bool,
    /// Gives back bytes that were charged for buffers since freed.
    pub release: &'a mut dyn FnMut(usize),
    /// Like `charge`, but a refusal is not the program's limit being reached (a read-ahead that
    /// does not fit is skipped).
    pub try_charge: &'a mut dyn FnMut(usize) -> bool,
    /// How many threads may decompress pages at once (`[runtime] max_parallelism`).
    pub workers: usize,
    pub cancelled: &'a dyn Fn() -> bool,
    /// The most bytes a page may decompress to (`[runtime] decompress_limit_bytes`).
    pub decompress_limit: u64,
}

impl Meter<'_> {
    pub fn take(&mut self, bytes: usize) -> Result<(), Failure> {
        if (self.charge)(bytes) {
            Ok(())
        } else {
            Err(Failure::Allocation(bytes))
        }
    }

    pub fn try_take(&mut self, bytes: usize) -> bool {
        (self.try_charge)(bytes)
    }

    pub fn give(&mut self, bytes: usize) {
        (self.release)(bytes);
    }

    pub fn check_cancelled(&self) -> Result<(), Failure> {
        if (self.cancelled)() {
            Err(Failure::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// The bytes a result of these columns holds beyond what was charged as they were built.
pub fn result_overhead(columns: &[Column]) -> usize {
    columns
        .iter()
        .map(|column| column.name.len().saturating_add(256))
        .sum()
}
