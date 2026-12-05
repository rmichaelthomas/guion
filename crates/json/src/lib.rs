//! Guion's own JSON engine.
//!
//! - A strict RFC 8259 parser ([`Parser`]) that builds any tree through a [`Builder`], with
//!   line-and-column errors, a nesting limit and streaming over a sequence of values.
//! - A [`Value`] type whose numbers keep the text they were written with, and whose objects keep
//!   their keys in order ([`Map`]).
//! - A serializer ([`to_string`], [`to_string_pretty`], [`TextEmitter`]) that writes the same
//!   bytes for the same value every time, with [`ToJson`] and [`FromJson`] for typed data.
//!
//! The crate has no dependencies.

mod convert;
mod emit;
mod error;
mod float;
mod macros;
mod map;
mod number;
mod parse;
mod value;

pub use convert::{describe, invalid_type, Fields, FromJson};
pub use emit::{
    to_string, to_string_in_source_order, to_string_pretty, to_string_with, to_value, to_vec,
    to_vec_pretty, to_writer, to_writer_pretty, write_json_str, write_json_str_ascii,
    write_json_string, write_json_string_ascii, Emitter, Format, InOrder, TextEmitter, ToJson,
    ValueEmitter,
};
pub use error::{Category, Code, Error, Result};
pub use map::{Map, Members};
pub use number::Number;
pub use parse::de;
pub use parse::{
    parse_value_slice, Builder, Duplicates, Parser, Start, Stream, ValueBuilder, MAX_DEPTH,
};
pub use value::{Value, ValueIndex};

#[doc(hidden)]
pub mod __private {
    pub use std::vec;
}

/// Parses `text` as one JSON document and reads it as `T`.
pub fn from_str<T: FromJson>(text: &str) -> Result<T> {
    let value = Parser::from_str(text).parse_document(&mut ValueBuilder)?;
    T::from_json(value)
}

/// Parses `bytes` as one JSON document and reads it as `T`.
pub fn from_slice<T: FromJson>(bytes: &[u8]) -> Result<T> {
    let value = parse_value_slice(bytes)?;
    T::from_json(value)
}

/// Reads everything from `reader`, parses it as one JSON document and reads it as `T`.
pub fn from_reader<R: std::io::Read, T: FromJson>(mut reader: R) -> Result<T> {
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(Error::custom)?;
    from_slice(&bytes)
}

/// Reads a [`Value`] as `T`.
pub fn from_value<T: FromJson>(value: Value) -> Result<T> {
    T::from_json(value)
}

/// The top-level keys of the JSON object in `source`, in the order the text writes them (a
/// repeated key appears each time). `source` must be valid JSON; the result is empty when it is
/// not an object.
pub fn top_level_keys_in_order(source: &str) -> Vec<String> {
    parse::top_level_keys(source)
}
