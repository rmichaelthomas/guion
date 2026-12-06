//! Records what the `regex` crate (1.13.1, regex-syntax 0.8.11, Unicode 16.0.0) does, as fixtures
//! for the guion-regex build, and times it on rebar's definitions.
//!
//! Subcommands:
//!   corpus  <out.tsv>                       10,000 seeded random patterns and subjects, with results
//!   suite   <testdata-dir> <out.tsv>        the regex crate's own test data, flattened
//!   classes <out.tsv>                       the class tables of every property the crate accepts
//!   folds   <out.tsv>                       the simple case-folding closure of every character
//!   speed   <defs-dir> <data-dir> <out.json> <runs>   rebar count lanes, best of N
//!
//! Strings in the tsv files escape backslash, tab, newline, carriage return and other control
//! characters as `\u{..}`.

mod bytes;
mod classes;
mod corpus;
mod speed;
mod suite;

use std::fmt::Write as _;

/// Escapes a string for one tsv field.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("bytes") => bytes::run(&args[2], &args[3], &args[4], args[5].parse().unwrap()),
        Some("corpus") => corpus::run(&args[2]),
        Some("suite") => suite::run(&args[2], &args[3]),
        Some("classes") => classes::run_classes(&args[2]),
        Some("folds") => classes::run_folds(&args[2]),
        Some("compare") => speed::compare(&args[2], &args[3], &args[4], args[5].parse().unwrap(), args.get(6).map_or("", String::as_str)),
        Some("speed") => speed::run(&args[2], &args[3], &args[4], args[5].parse().unwrap()),
        _ => {
            eprintln!("usage: regex-harness corpus|suite|classes|folds|speed ...");
            std::process::exit(2);
        }
    }
}
