#![allow(dead_code)]
//! Finds the conformance files: the copies committed under `tests/data`, or the full files the generator
//! fetched under `inputs/`.

use std::path::PathBuf;

pub fn data_file(inputs: &str, committed: &str) -> Option<String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for candidate in [
        root.join("inputs").join(inputs),
        root.join("tests/data").join(committed),
    ] {
        if let Ok(text) = std::fs::read_to_string(&candidate) {
            return Some(text);
        }
    }
    None
}

pub fn require(inputs: &str, committed: &str) -> String {
    data_file(inputs, committed).unwrap_or_else(|| {
        panic!("missing {inputs}: run `cargo xtask unicode-data fetch` (the conformance files are not committed when large)")
    })
}

pub fn chars(hex: &str) -> String {
    hex.split_whitespace()
        .map(|part| char::from_u32(u32::from_str_radix(part, 16).unwrap()).unwrap())
        .collect()
}
