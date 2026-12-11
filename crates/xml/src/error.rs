//! Typed errors. Each carries one of the module's stable codes.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError {
    /// `E_XML_PARSE`, `E_XML_ENCODING`, `E_XML_DOCTYPE`, `E_XML_NAMESPACE`, `E_XML_LIMIT`,
    /// `E_XML_NODE`, `E_XML_EDIT` or `E_XML_WRITE`.
    pub code: &'static str,
    pub message: String,
    /// 1-based line and column (in characters) of a parse error, 0 when it has none.
    pub line: usize,
    pub column: usize,
}

impl XmlError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        XmlError {
            code,
            message: message.into(),
            line: 0,
            column: 0,
        }
    }
    pub fn at(mut self, line: usize, column: usize) -> Self {
        self.line = line;
        self.column = column;
        self
    }
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "{} at line {}, column {}: {}",
                self.code, self.line, self.column, self.message
            )
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

impl std::error::Error for XmlError {}

pub const PARSE: &str = "E_XML_PARSE";
pub const ENCODING: &str = "E_XML_ENCODING";
pub const DOCTYPE: &str = "E_XML_DOCTYPE";
pub const NAMESPACE: &str = "E_XML_NAMESPACE";
pub const LIMIT: &str = "E_XML_LIMIT";
pub const NODE: &str = "E_XML_NODE";
pub const EDIT: &str = "E_XML_EDIT";
pub const WRITE: &str = "E_XML_WRITE";

/// The limits a document or reader is held to. Every one is checked before the work it bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_depth: usize,
    pub max_attributes: usize,
    pub max_name_bytes: usize,
    pub max_text_bytes: usize,
    pub max_nodes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 1 << 30,
            max_depth: 512,
            max_attributes: 1024,
            max_name_bytes: 4096,
            max_text_bytes: 16 << 20,
            max_nodes: 10_000_000,
        }
    }
}

pub(crate) fn limit(name: &str, value: impl fmt::Display) -> XmlError {
    XmlError::new(LIMIT, format!("{name} ({value}) exceeded"))
}
