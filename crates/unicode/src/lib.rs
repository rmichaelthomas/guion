//! Guion's own Unicode.
//!
//! Properties, case mapping, normalization, text segmentation (UAX #29), line breaking (UAX #14), bidirectional text (UAX #9), display
//! width, character names, IDNA mapping and collation (UCA with the CLDR root and every CLDR tailoring), all from the
//! Unicode Character Database and CLDR at one pinned version, [`UNICODE_VERSION`]. The tables in
//! `generated/` are written by `cargo xtask unicode-data` and committed; nothing here depends on another
//! crate and nothing is `unsafe`.

#![forbid(unsafe_code)]

#[path = "generated/tables.rs"]
#[rustfmt::skip]
#[allow(dead_code, clippy::all)]
mod tables;

pub mod bidi;
mod blob;
pub use blob::unpack;
pub mod case;
pub mod collation;
mod compress;
pub mod idna;
pub mod linebreak;
pub mod names;
pub mod normalize;
pub mod props;
pub mod query;
pub mod segment;
mod trie;
pub mod width;

/// The Unicode version every function in this crate follows.
pub const UNICODE_VERSION: &str = "18.0.0";
/// The CLDR release whose root collation and tailorings are compiled in.
pub const CLDR_VERSION: &str = "49";
