//! zstd, Snappy and LZ4 in `std:compress` (artifact format 96).
//!
//! Known vectors are written out as hex. Where a tool made them, it is named: `pyarrow` 26.0.1
//! (`pyarrow.Codec(...).compress`, which wraps the reference libsnappy, liblz4 and libzstd) and
//! the `zstd` command-line tool v1.5.7. Each vector decodes here to the text it came from.

use guion_compiler::compile_project_with_roots;
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_core::compress::{zstd_compress, zstd_decompress, CompressFailure};
use guion_vm_core::{lz4, snappy};

type Codec = (
    &'static str,
    fn(&[u8]) -> Vec<u8>,
    fn(&[u8], u64) -> Result<Vec<u8>, CompressFailure>,
);

const CODECS: [Codec; 3] = [
    ("zstd", zstd_compress, zstd_decompress),
    ("snappy", snappy::compress, snappy::decompress),
    ("lz4", lz4::compress, lz4::decompress),
];

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

/// Seeded bytes with no structure (xorshift64).
fn random_bytes(length: usize, mut seed: u64) -> Vec<u8> {
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect()
}

fn repetitive_text(length: usize) -> Vec<u8> {
    let words = [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "epsilon",
        "caf\u{e9}",
        "\u{1f600}",
        "the quick brown",
    ];
    let mut text = String::new();
    let mut index = 0usize;
    while text.len() < length {
        text.push_str(words[index % words.len()]);
        text.push(if index.is_multiple_of(7) { '\n' } else { ' ' });
        index += 1;
    }
    text.into_bytes().into_iter().take(length).collect()
}

const HELLO: &[u8] = b"hello hello hello hello, snappy and lz4 and zstd!";

#[test]
fn round_trips_every_codec_at_the_boundaries() {
    let inputs: Vec<(String, Vec<u8>)> = vec![
        ("empty".into(), Vec::new()),
        ("one byte".into(), vec![42]),
        ("64 KiB - 1".into(), random_bytes(65_535, 1)),
        ("64 KiB".into(), repetitive_text(65_536)),
        ("64 KiB + 1".into(), repetitive_text(65_537)),
        ("1 MiB random".into(), random_bytes(1 << 20, 7)),
        ("1 MiB text".into(), repetitive_text(1 << 20)),
        ("1 MiB zeros".into(), vec![0; 1 << 20]),
    ];
    for (name, compress, decompress) in CODECS {
        for (label, data) in &inputs {
            let packed = compress(data);
            let unpacked = decompress(&packed, data.len() as u64)
                .unwrap_or_else(|error| panic!("{name} {label}: {error}"));
            assert!(unpacked == *data, "{name} {label}: round trip differs");
            if label == "1 MiB text" || label == "1 MiB zeros" {
                assert!(
                    packed.len() < data.len() / 3,
                    "{name} {label}: {} of {} bytes",
                    packed.len(),
                    data.len()
                );
            }
        }
    }
}

#[test]
fn known_vectors_decode_to_their_text() {
    // pyarrow 26.0.1 Codec("snappy").compress(HELLO)
    let snappy_vector =
        unhex("311468656c6c6f20420600642c20736e6170707920616e64206c7a3420616e64207a73746421");
    assert_eq!(snappy::decompress(&snappy_vector, 1000).unwrap(), HELLO);
    // Written by hand from the format description: length 12, a four-byte literal "abcd", then a
    // copy with a one-byte offset of 4 and length 8.
    assert_eq!(
        snappy::decompress(&[0x0c, 0x0c, b'a', b'b', b'c', b'd', 0x11, 0x04], 100).unwrap(),
        b"abcdabcdabcd"
    );
    // A two-byte-offset copy that overlaps its own output: "a", then a copy of 9 from offset 1.
    assert_eq!(
        snappy::decompress(&[0x0a, 0x00, b'a', 0x22, 0x01, 0x00], 100).unwrap(),
        b"aaaaaaaaaa"
    );
    // A four-byte-offset copy: "abcd" then a copy of 4 from offset 4.
    assert_eq!(
        snappy::decompress(
            &[0x08, 0x0c, b'a', b'b', b'c', b'd', 0x0f, 0x04, 0, 0, 0],
            100
        )
        .unwrap(),
        b"abcdabcd"
    );
    // A literal whose length takes one extra byte (61 bytes).
    let mut long_literal = vec![61u8, 60 << 2, 60];
    long_literal.extend(std::iter::repeat_n(b'x', 61));
    assert_eq!(
        snappy::decompress(&long_literal, 100).unwrap(),
        vec![b'x'; 61]
    );

    // pyarrow 26.0.1 Codec("lz4_raw").compress(HELLO)
    let lz4_vector =
        unhex("6d68656c6c6f200600f00b2c20736e6170707920616e64206c7a3420616e64207a73746421");
    assert_eq!(lz4::decompress(&lz4_vector, 1000).unwrap(), HELLO);
    // Hand-written: literals "abcd", a match of 8 from offset 4, then the closing literals "wxyz!".
    let mut hand = vec![0x44, b'a', b'b', b'c', b'd', 0x04, 0x00];
    hand.push(0x50);
    hand.extend_from_slice(b"wxyz!");
    assert_eq!(lz4::decompress(&hand, 100).unwrap(), b"abcdabcdabcdwxyz!");

    // pyarrow 26.0.1 Codec("zstd").compress(HELLO), also what the zstd v1.5.7 tool writes with
    // a content checksum.
    let zstd_vector = unhex(
        "28b52ffd20313d0100040268656c6c6f202c20736e6170707920616e64206c7a3420616e64207a737464210100994b11",
    );
    assert_eq!(zstd_decompress(&zstd_vector, 1000).unwrap(), HELLO);
    // The same frame without the checksum, from `zstd -1 -c --no-check`.
    let unchecked = unhex(
        "28b52ffd00483d0100040268656c6c6f202c20736e6170707920616e64206c7a3420616e64207a737464210100994b11",
    );
    assert_eq!(zstd_decompress(&unchecked, 1000).unwrap(), HELLO);
}

#[test]
fn zstd_concatenates_frames_and_skips_skippable_frames() {
    let one = zstd_compress(b"first ");
    let two = zstd_compress(b"second");
    let mut joined = one.clone();
    joined.extend_from_slice(&two);
    assert_eq!(zstd_decompress(&joined, 100).unwrap(), b"first second");
    // A skippable frame (magic 0x184D2A50..5F, a size, then that many bytes) between and after.
    let mut skipped = one.clone();
    skipped.extend_from_slice(&[0x53, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, 9, 9, 9]);
    skipped.extend_from_slice(&two);
    skipped.extend_from_slice(&[0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0]);
    assert_eq!(zstd_decompress(&skipped, 100).unwrap(), b"first second");
    // The ceiling counts every frame together.
    assert_eq!(
        zstd_decompress(&joined, 11).unwrap_err().code,
        "E_COMPRESS_LIMIT"
    );
    assert!(zstd_decompress(&joined, 12).is_ok());
}

fn code<T: std::fmt::Debug>(result: Result<T, CompressFailure>) -> &'static str {
    result.expect_err("expected a typed error").code
}

#[test]
fn the_ceiling_trips_exactly_at_one_past_the_output() {
    for (name, compress, decompress) in CODECS {
        for data in [vec![9u8; 1], repetitive_text(5000), random_bytes(3000, 3)] {
            let packed = compress(&data);
            let size = data.len() as u64;
            assert!(decompress(&packed, size).is_ok(), "{name} at the size");
            assert_eq!(
                code(decompress(&packed, size - 1)),
                "E_COMPRESS_LIMIT",
                "{name} one under the size"
            );
        }
        // An output of nothing still needs a ceiling of 0 or more.
        assert!(decompress(&compress(b""), 0).is_ok(), "{name} empty at 0");
    }
}

#[test]
fn every_error_code_is_reachable() {
    for (name, _, decompress) in CODECS {
        assert_eq!(code(decompress(b"", 100)), "E_COMPRESS_TRUNCATED", "{name}");
    }
    // Snappy.
    assert_eq!(
        code(snappy::decompress(&[0x80], 100)),
        "E_COMPRESS_TRUNCATED"
    );
    assert_eq!(
        code(snappy::decompress(
            &[0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
            100
        )),
        "E_COMPRESS_CORRUPT",
        "a six-byte length"
    );
    assert_eq!(
        code(snappy::decompress(&[0x06, 0x14, b'a', b'b'], 100)),
        "E_COMPRESS_TRUNCATED",
        "a literal that runs past the input"
    );
    assert_eq!(
        code(snappy::decompress(
            &[0x08, 0x0c, b'a', b'b', b'c', b'd'],
            100
        )),
        "E_COMPRESS_TRUNCATED",
        "ends short of the declared length"
    );
    assert_eq!(
        code(snappy::decompress(
            &[0x08, 0x0c, b'a', b'b', b'c', b'd', 0x11, 0x00],
            100
        )),
        "E_COMPRESS_CORRUPT",
        "copy offset 0"
    );
    assert_eq!(
        code(snappy::decompress(
            &[0x08, 0x0c, b'a', b'b', b'c', b'd', 0x11, 0x09],
            100
        )),
        "E_COMPRESS_CORRUPT",
        "copy before the start"
    );
    assert_eq!(
        code(snappy::decompress(
            &[0x06, 0x0c, b'a', b'b', b'c', b'd', 0x11, 0x04],
            100
        )),
        "E_COMPRESS_CORRUPT",
        "output past the declared length"
    );
    assert_eq!(
        code(snappy::decompress(&[0xe8, 0x07], 100)),
        "E_COMPRESS_LIMIT",
        "a declared length of 1000 against a ceiling of 100, checked before any allocation"
    );
    assert_eq!(
        code(snappy::decompress(&[0xff, 0xff, 0xff, 0xff, 0x0f], 1 << 40)),
        "E_COMPRESS_TRUNCATED",
        "4 GiB declared, no data: no giant allocation"
    );
    // LZ4.
    assert_eq!(
        code(lz4::decompress(&[0x40, b'a', b'b'], 100)),
        "E_COMPRESS_TRUNCATED"
    );
    assert_eq!(
        code(lz4::decompress(&[0x14, b'a', 0x00, 0x00, 0x00], 100)),
        "E_COMPRESS_CORRUPT",
        "match offset 0"
    );
    assert_eq!(
        code(lz4::decompress(&[0x14, b'a', 0x05, 0x00, 0x00], 100)),
        "E_COMPRESS_CORRUPT",
        "match before the start"
    );
    assert_eq!(
        code(lz4::decompress(&[0xf0], 100)),
        "E_COMPRESS_TRUNCATED",
        "a literal length that needs an extension byte"
    );
    assert_eq!(
        code(lz4::decompress(&[0x14, b'a', 0x01], 100)),
        "E_COMPRESS_TRUNCATED",
        "half an offset"
    );
    assert_eq!(
        code(lz4::decompress(
            &[0x1f, b'a', 0x01, 0x00, 0xff, 0xff, 0xff, 0x01, 0x00],
            100
        )),
        "E_COMPRESS_LIMIT",
        "a match that would pass the ceiling"
    );
    // zstd.
    assert_eq!(
        code(zstd_decompress(&[0x28, 0xb5], 100)),
        "E_COMPRESS_TRUNCATED"
    );
    assert_eq!(
        code(zstd_decompress(b"not zstd at all", 100)),
        "E_COMPRESS_CORRUPT"
    );
    let frame = zstd_compress(HELLO);
    assert_eq!(
        code(zstd_decompress(&frame[..frame.len() - 3], 1000)),
        "E_COMPRESS_TRUNCATED"
    );
    let mut trailing = frame.clone();
    trailing.extend_from_slice(b"junk");
    assert_eq!(
        code(zstd_decompress(&trailing, 1000)),
        "E_COMPRESS_TRAILING_DATA"
    );
    let mut zeros = frame.clone();
    zeros.extend_from_slice(&[0, 0, 0, 0, 0]);
    assert_eq!(
        code(zstd_decompress(&zeros, 1000)),
        "E_COMPRESS_TRAILING_DATA"
    );
    let mut short = frame.clone();
    short.extend_from_slice(&[0x28, 0xb5]);
    assert_eq!(
        code(zstd_decompress(&short, 1000)),
        "E_COMPRESS_TRAILING_DATA"
    );
    // A flipped bit in the content checksum.
    let mut checksum = unhex(
        "28b52ffd20313d0100040268656c6c6f202c20736e6170707920616e64206c7a3420616e64207a737464210100994b11",
    );
    let last = checksum.len() - 1;
    checksum[last] ^= 1;
    assert_eq!(code(zstd_decompress(&checksum, 1000)), "E_COMPRESS_CORRUPT");
}

/// Every truncation and every single-byte mutation of a 4 KiB sample's compressed form comes
/// back as `Ok` or a typed error, and none panics.
#[test]
fn mutated_and_truncated_data_never_panics() {
    let mut sample = repetitive_text(2048);
    sample.extend(random_bytes(2048, 11));
    for (name, compress, decompress) in CODECS {
        let packed = compress(&sample);
        let known = [
            "E_COMPRESS_LIMIT",
            "E_COMPRESS_TRUNCATED",
            "E_COMPRESS_CORRUPT",
            "E_COMPRESS_TRAILING_DATA",
        ];
        let check = |data: &[u8]| {
            if let Err(error) = decompress(data, 1 << 20) {
                assert!(known.contains(&error.code), "{name}: {error}");
            }
        };
        for length in 0..packed.len() {
            check(&packed[..length]);
        }
        let mut work = packed.clone();
        for index in 0..packed.len() {
            let original = work[index];
            for value in 0..=255u8 {
                if value != original {
                    work[index] = value;
                    check(&work);
                }
            }
            work[index] = original;
        }
    }
}

fn run_guion(source: &str) -> String {
    let root = std::env::temp_dir().join(format!("guion-compress-codecs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    std::fs::write(&entry, source).unwrap();
    let stdlib = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(
        &entry,
        &root,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let mut outputs = Vec::new();
    for vm_only in [true, false] {
        let mut runtime = if vm_only {
            Runtime::vm_only()
        } else {
            Runtime::new()
        }
        .load(artifact.clone(), HostPolicy::default())
        .unwrap();
        if let Err(error) = runtime.invoke("main", vec![]) {
            panic!("{} {}", error.code, error.message);
        }
        outputs.push(runtime.take_output());
    }
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(outputs[0], outputs[1], "machine code changed the result");
    outputs.remove(0)
}

#[test]
fn guion_programs_round_trip_and_report_typed_errors() {
    let output = run_guion(
        r#"import "std:compress"
import "std:encoding"

fn failure(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return "ok"
        Err(problem):
            return problem.code

fn main() -> Unit:
    let data = bytes_from_text("hello hello hello hello, snappy and lz4 and zstd!")
    let z = zstd_compress(data)
    let s = snappy_compress(data)
    let l = lz4_compress(data)
    print(text_from_bytes_lossy(unwrap(zstd_decompress(z, 1000))))
    print(text_from_bytes_lossy(unwrap(snappy_decompress(s, 1000))))
    print(text_from_bytes_lossy(unwrap(lz4_decompress(l, 1000))))
    print(failure(zstd_decompress(z, 5)) + " " + failure(snappy_decompress(s, 5)) + " " + failure(lz4_decompress(l, 5)))
    print(failure(zstd_decompress(z, -1)) + " " + failure(snappy_decompress(s, -1)) + " " + failure(lz4_decompress(l, -1)))
    print(failure(zstd_decompress(bytes_from_text(""), 5)) + " " + failure(snappy_decompress(bytes_from_text(""), 5)) + " " + failure(lz4_decompress(bytes_from_text(""), 5)))
    print(failure(zstd_decompress(bytes_from_text("junk junk"), 50)))
"#,
    );
    assert_eq!(
        output,
        "hello hello hello hello, snappy and lz4 and zstd!\n\
         hello hello hello hello, snappy and lz4 and zstd!\n\
         hello hello hello hello, snappy and lz4 and zstd!\n\
         E_COMPRESS_LIMIT E_COMPRESS_LIMIT E_COMPRESS_LIMIT\n\
         E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT\n\
         E_COMPRESS_TRUNCATED E_COMPRESS_TRUNCATED E_COMPRESS_TRUNCATED\n\
         E_COMPRESS_CORRUPT\n"
    );
}

#[test]
fn the_runtime_ceiling_caps_a_larger_argument() {
    // `decompress_limit_bytes` is not raised by any argument: with it at 10, a 1000-byte
    // `max_output` still stops at 10.
    let root = std::env::temp_dir().join(format!("guion-compress-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    std::fs::write(
        &entry,
        r#"import "std:compress"
import "std:encoding"

fn code(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return "ok"
        Err(problem):
            return problem.code

fn main() -> Unit:
    let data = bytes_from_text("0123456789abcdef")
    print(code(zstd_decompress(zstd_compress(data), 1000)))
    print(code(snappy_decompress(snappy_compress(data), 1000)))
    print(code(lz4_decompress(lz4_compress(data), 1000)))
"#,
    )
    .unwrap();
    let stdlib = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(
        &entry,
        &root,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap();
    let policy = HostPolicy {
        decompress_limit_bytes: 10,
        ..HostPolicy::default()
    };
    let mut runtime = Runtime::new().load(artifact, policy).unwrap();
    runtime.invoke("main", vec![]).unwrap();
    assert_eq!(
        runtime.take_output(),
        "E_COMPRESS_LIMIT\nE_COMPRESS_LIMIT\nE_COMPRESS_LIMIT\n"
    );
    let _ = std::fs::remove_dir_all(&root);
}
