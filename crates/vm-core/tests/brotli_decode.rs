//! The Brotli decoder against google/brotli's test data (tag v1.2.1) and hostile input.

use guion_vm_core::brotli::decompress;
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/brotli")
}

fn read(name: &str) -> Vec<u8> {
    fs::read(fixtures().join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[test]
fn every_reference_stream_decodes_to_its_original() {
    let mut checked = 0;
    for entry in fs::read_dir(fixtures()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let Some(base) = name.strip_suffix(".compressed") else {
            continue;
        };
        let compressed = read(&name);
        let original = read(base);
        let output =
            decompress(&compressed, u64::MAX).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            output == original,
            "{name}: output differs from the original"
        );
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} streams");
}

#[test]
fn numbered_empty_and_x_streams_decode() {
    for entry in fs::read_dir(fixtures()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        for (prefix, original) in [("empty.compressed.", "empty"), ("x.compressed.", "x")] {
            if name.starts_with(prefix) {
                let output = decompress(&read(&name), u64::MAX)
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                assert!(output == read(original), "{name}");
            }
        }
    }
}
