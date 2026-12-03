//! The zstd decoder against frames libzstd 1.5.7 made (see
//! `evaluation/development/compress/generate_zstd_fixtures.py`), the zstd repository's golden
//! decompression files, and hostile input.

use guion_vm_core::zstd::{decompress, decompress_measured, Dictionary, DEFAULT_MAX_WINDOW_LOG};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/zstd")
}

fn read(name: &str) -> Vec<u8> {
    fs::read(fixtures().join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn manifest() -> Vec<serde_json::Value> {
    let text = fs::read_to_string(fixtures().join("manifest.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value["fixtures"].as_array().unwrap().clone()
}

fn code(result: Result<Vec<u8>, guion_vm_core::compress::CompressFailure>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(failure) => failure.code,
    }
}

#[test]
fn every_libzstd_fixture_decodes_to_its_source() {
    let entries = manifest();
    assert!(entries.len() > 40);
    for entry in &entries {
        let name = entry["name"].as_str().unwrap();
        let frame = read(&format!("{name}.zst"));
        let source = read(&format!("{name}.src"));
        let output = decompress(&frame, u64::MAX).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(output == source, "{name}: output differs from its source");
        // The ceiling is exact: the output's length passes and one byte less does not.
        assert!(decompress(&frame, source.len() as u64).is_ok(), "{name}");
        if !source.is_empty() {
            assert_eq!(
                code(decompress(&frame, source.len() as u64 - 1)),
                "E_COMPRESS_LIMIT",
                "{name}"
            );
        }
    }
}

#[test]
fn golden_decompression_files_decode_to_what_libzstd_gives() {
    let expected: serde_json::Value =
        serde_json::from_slice(&read("golden/expected.json")).unwrap();
    for (name, want) in expected.as_object().unwrap() {
        let frame = read(&format!("golden/{name}.zst"));
        let output = decompress(&frame, u64::MAX).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            output.len() as u64,
            want["bytes"].as_u64().unwrap(),
            "{name}"
        );
        let digest = Sha256::digest(&output);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, want["sha256"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn golden_error_files_are_refused_as_corrupt() {
    for name in [
        "off0.bin.zst",
        "truncated_huff_state.zst",
        "zeroSeq_extraneous.zst",
    ] {
        let frame = read(&format!("golden-errors/{name}"));
        assert_eq!(
            code(decompress(&frame, u64::MAX)),
            "E_COMPRESS_CORRUPT",
            "{name}"
        );
    }
}

#[test]
fn every_feature_the_format_has_is_in_the_fixtures() {
    let mut seen = std::collections::BTreeSet::new();
    for entry in manifest() {
        for feature in entry["features"].as_array().unwrap() {
            seen.insert(feature.as_str().unwrap().to_string());
        }
    }
    for want in [
        "block:raw",
        "block:rle",
        "block:compressed",
        "lit:raw",
        "lit:rle",
        "lit:huf-1x",
        "lit:huf-4x",
        "lit:treeless-1x",
        "seq:none",
        "ll:predefined",
        "ll:rle",
        "ll:fse",
        "ll:repeat",
        "of:predefined",
        "of:rle",
        "of:fse",
        "of:repeat",
        "ml:predefined",
        "ml:rle",
        "ml:fse",
        "ml:repeat",
        "checksum",
        "no-checksum",
        "content-size",
        "no-content-size",
        "single-segment",
        "window:10",
        "window:27",
    ] {
        assert!(seen.contains(want), "no fixture has {want}");
    }
}

#[test]
fn a_bad_checksum_is_corrupt_and_a_good_one_passes() {
    let frame = read("level-03-checksum.zst");
    let source = read("level-03-checksum.src");
    assert_eq!(decompress(&frame, u64::MAX).unwrap(), source);
    for index in 1..=4 {
        let mut broken = frame.clone();
        let at = broken.len() - index;
        broken[at] ^= 0x10;
        assert_eq!(code(decompress(&broken, u64::MAX)), "E_COMPRESS_CORRUPT");
    }
}

#[test]
fn a_window_over_the_limit_is_refused_and_names_it() {
    let frame = read("window-24.zst");
    assert!(decompress(&frame, u64::MAX).is_ok());
    // Raise the window descriptor to a window log of 28.
    let mut huge = frame.clone();
    assert_eq!(huge[4] & 0x20, 0, "the fixture has a window descriptor");
    huge[5] = (28 - 10) << 3;
    let error = decompress(&huge, u64::MAX).unwrap_err();
    assert_eq!(error.code, "E_COMPRESS_CORRUPT");
    assert!(error.message.contains("window"), "{}", error.message);
    assert!(error.message.contains("128 MiB"), "{}", error.message);
    // The limit is a parameter: log 28 is accepted when asked for, and 27 is the default.
    let mut at_limit = frame.clone();
    at_limit[5] = (27 - 10) << 3;
    assert!(decompress(&at_limit, u64::MAX).is_ok());
    let (result, _) = guion_vm_core::zstd::decode::decompress_measured(&huge, u64::MAX, None, 28);
    assert!(result.is_ok());
    let (result, _) = guion_vm_core::zstd::decode::decompress_measured(&frame, u64::MAX, None, 20);
    assert_eq!(code(result), "E_COMPRESS_CORRUPT");
    assert_eq!(DEFAULT_MAX_WINDOW_LOG, 27);
}

#[test]
fn a_frame_that_names_a_dictionary_is_refused_without_one() {
    let frame = read("window-16.zst");
    // Set the dictionary-id flag to one byte and insert an id after the window descriptor.
    let mut named = frame.clone();
    named[4] |= 1;
    named.insert(6, 77);
    let error = decompress(&named, u64::MAX).unwrap_err();
    assert_eq!(error.code, "E_COMPRESS_CORRUPT");
    assert!(error.message.contains("77"), "{}", error.message);
    assert!(
        error.message.contains("zstd_decompress_with_dictionary"),
        "{}",
        error.message
    );
}

#[test]
fn the_data_around_frames_is_checked() {
    let frame = read("level-03.zst");
    assert_eq!(code(decompress(&[], 100)), "E_COMPRESS_TRUNCATED");
    assert_eq!(code(decompress(&[0x28, 0xb5], 100)), "E_COMPRESS_TRUNCATED");
    assert_eq!(
        code(decompress(b"not zstd at all", 100)),
        "E_COMPRESS_CORRUPT"
    );
    let mut trailing = frame.clone();
    trailing.extend_from_slice(b"xyz");
    assert_eq!(
        code(decompress(&trailing, u64::MAX)),
        "E_COMPRESS_TRAILING_DATA"
    );
    let mut trailing = frame.clone();
    trailing.extend_from_slice(&[0; 9]);
    assert_eq!(
        code(decompress(&trailing, u64::MAX)),
        "E_COMPRESS_TRAILING_DATA"
    );
    assert_eq!(
        code(decompress(&frame[..frame.len() - 3], u64::MAX)),
        "E_COMPRESS_TRUNCATED"
    );
    // A skippable frame cut short.
    assert_eq!(
        code(decompress(
            &[0x50, 0x2a, 0x4d, 0x18, 9, 0, 0, 0, 1, 2],
            u64::MAX
        )),
        "E_COMPRESS_TRUNCATED"
    );
    // Reserved bits and block types.
    let mut reserved = frame.clone();
    reserved[4] |= 0x08;
    assert_eq!(code(decompress(&reserved, u64::MAX)), "E_COMPRESS_CORRUPT");
}

#[test]
fn a_header_that_lies_about_its_size_costs_nothing() {
    // Magic, a descriptor with an eight-byte size and a window descriptor, the size 2^50, and
    // one RLE block of 5000 bytes.
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0xC0, 0x38];
    frame.extend_from_slice(&(1u64 << 50).to_le_bytes());
    let header = (5000u32 << 3) | (1 << 1) | 1;
    frame.extend_from_slice(&header.to_le_bytes()[..3]);
    frame.push(7);
    let (result, capacity) = decompress_measured(&frame, u64::MAX, None, 27);
    assert_eq!(code(result), "E_COMPRESS_CORRUPT");
    assert!(capacity < 8 << 20, "{capacity}");
    // The same frame with the true size decodes.
    let mut honest = frame.clone();
    honest[6..14].copy_from_slice(&5000u64.to_le_bytes());
    assert_eq!(decompress(&honest, u64::MAX).unwrap(), vec![7u8; 5000]);
}

#[test]
fn raw_content_dictionaries_parse_and_formatted_ones_are_checked() {
    let raw = Dictionary::parse(b"just some bytes").unwrap();
    assert_eq!(raw.id, 0);
    assert_eq!(raw.content, b"just some bytes");
    // The magic with nothing behind it is a bad dictionary, an argument error.
    let magic = 0xEC30_A437u32.to_le_bytes();
    let error = Dictionary::parse(&magic).err().unwrap();
    assert_eq!(error.code, "E_COMPRESS_ARGUMENT");
    let mut truncated = magic.to_vec();
    truncated.extend_from_slice(&[1, 0, 0, 0, 0x30]);
    assert_eq!(
        Dictionary::parse(&truncated).err().unwrap().code,
        "E_COMPRESS_ARGUMENT"
    );
}

/// A small seeded generator for the mutation tests.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

const FUZZ_LIMIT: u64 = 1 << 20;
/// Memory a decode may hold: four times the limit plus a fixed overhead.
fn within_memory(capacity: usize) -> bool {
    capacity <= 4 * FUZZ_LIMIT as usize + (1 << 20)
}

fn fuzz_frames() -> Vec<(String, Vec<u8>)> {
    [
        "level-01.zst",
        "level-03-checksum.zst",
        "level-09.zst",
        "level-19.zst",
        "mode-l01-s020.zst",
        "multi-frame.zst",
    ]
    .iter()
    .map(|name| (name.to_string(), read(name)))
    .collect()
}

#[test]
fn every_truncation_is_a_typed_error() {
    for (name, frame) in fuzz_frames() {
        for cut in 0..frame.len() {
            let (result, capacity) = decompress_measured(&frame[..cut], FUZZ_LIMIT, None, 27);
            assert!(within_memory(capacity), "{name} cut at {cut}: {capacity}");
            if let Err(error) = result {
                assert!(
                    matches!(
                        error.code,
                        "E_COMPRESS_TRUNCATED"
                            | "E_COMPRESS_CORRUPT"
                            | "E_COMPRESS_LIMIT"
                            | "E_COMPRESS_TRAILING_DATA"
                    ),
                    "{name} cut at {cut}: {}",
                    error.code
                );
            }
        }
    }
}

#[test]
fn seeded_mutations_never_panic_or_balloon() {
    let frames = fuzz_frames();
    let mut rng = Rng(0x5eed_2026);
    let mut outcomes = [0usize; 2];
    for (name, frame) in &frames {
        for round in 0..900 {
            let mut mutated = frame.clone();
            let flips = 1 + rng.below(if round % 3 == 0 { 8 } else { 1 });
            for _ in 0..flips {
                let at = rng.below(mutated.len());
                match rng.below(3) {
                    0 => mutated[at] ^= 1 << rng.below(8),
                    1 => mutated[at] = rng.next() as u8,
                    _ => mutated[at] = mutated[at].wrapping_add(1),
                }
            }
            let (result, capacity) = decompress_measured(&mutated, FUZZ_LIMIT, None, 27);
            assert!(within_memory(capacity), "{name} round {round}: {capacity}");
            match result {
                Ok(_) => outcomes[0] += 1,
                Err(error) => {
                    outcomes[1] += 1;
                    assert!(
                        error.code.starts_with("E_COMPRESS_"),
                        "{name} round {round}: {}",
                        error.code
                    );
                }
            }
        }
    }
    // The point is that nothing panicked; most mutations of a checked frame are refused.
    assert!(outcomes[1] > 1000, "{outcomes:?}");
}

#[test]
fn zero_and_ones_inputs_do_not_panic() {
    for fill in [0x00u8, 0xff, 0x28, 0xb5] {
        for length in [0usize, 1, 3, 4, 5, 9, 17, 100, 5000] {
            let data = vec![fill; length];
            let _ = decompress(&data, 1 << 16);
        }
    }
}
