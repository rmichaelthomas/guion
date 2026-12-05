//! Duplicate-key-aware JSON decoding, shared by the native host and the browser host so both
//! parse `json_parse` input identically.

use guion_json::{Code, Duplicates, Parser, ValueBuilder};
use guion_model::{SharedJson, SharedJsonBuilder};

/// The line and column (both 1-based) of byte `offset` in `source`.
pub fn source_position(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset.min(source.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").len() + 1;
    (line, column)
}

#[derive(Debug)]
pub enum JsonDecodeError {
    Parse(guion_json::Error),
    DuplicateKey {
        key: String,
        line: usize,
        column: usize,
    },
}

impl From<guion_json::Error> for JsonDecodeError {
    fn from(error: guion_json::Error) -> Self {
        match error.code() {
            Code::DuplicateKey(key) => JsonDecodeError::DuplicateKey {
                key: key.to_string(),
                line: error.line(),
                column: error.column(),
            },
            _ => JsonDecodeError::Parse(error),
        }
    }
}

/// Parses `source` as one JSON document, failing when an object repeats a key.
pub fn parse_unique_json(source: &str) -> Result<guion_json::Value, JsonDecodeError> {
    Parser::from_str(source)
        .duplicates(Duplicates::Reject)
        .parse_document(&mut ValueBuilder)
        .map_err(JsonDecodeError::from)
}

/// Parses `source` straight into the language's shared JSON tree, failing when an object repeats
/// a key.
pub fn parse_unique_shared_json(source: &str) -> Result<SharedJson, JsonDecodeError> {
    Parser::from_str(source)
        .duplicates(Duplicates::Reject)
        .parse_document(&mut SharedJsonBuilder)
        .map_err(JsonDecodeError::from)
}
