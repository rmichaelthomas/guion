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

/// A reader that gives its bytes and then fails, as a file that cannot be read to the end does.
struct Failing<'a> {
    data: &'a [u8],
}

impl std::io::Read for Failing<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.data.is_empty() {
            return Err(std::io::Error::other("the disk went away"));
        }
        let size = buffer.len().min(self.data.len());
        buffer[..size].copy_from_slice(&self.data[..size]);
        self.data = &self.data[size..];
        Ok(size)
    }
}

#[test]
fn a_failing_reader_is_e_compress_io_and_keeps_its_error() {
    let packed = read("alice29.txt.compressed");
    let (result, io) = guion_vm_core::brotli::decompress_stream(
        Failing {
            data: &packed[..packed.len() / 2],
        },
        u64::MAX,
        24,
        &mut |_| Ok(()),
    );
    assert_eq!(result.unwrap_err().code, "E_COMPRESS_IO");
    assert!(io.is_some());
}

/// Gives its bytes a few at a time, as a connection does.
struct Trickle<'a> {
    data: &'a [u8],
    step: usize,
}

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let size = buffer.len().min(self.step).min(self.data.len());
        buffer[..size].copy_from_slice(&self.data[..size]);
        self.data = &self.data[size..];
        Ok(size)
    }
}

fn arriving(data: &[u8], step: usize, limit: u64) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    guion_vm_core::brotli::decompress_arriving(Trickle { data, step }, limit, 24, &mut |bytes| {
        out.extend_from_slice(bytes);
        Ok(())
    })
    .0
    .map(|_| out)
    .map_err(|error| error.code)
}

#[test]
fn a_stream_that_arrives_in_pieces_decodes_the_same() {
    let mut checked = 0;
    for entry in fs::read_dir(fixtures()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.contains(".compressed") {
            continue;
        }
        let packed = read(&name);
        let whole = decompress(&packed, u64::MAX).unwrap();
        for step in [997, 1 << 17] {
            assert!(
                arriving(&packed, step, u64::MAX).as_ref() == Ok(&whole),
                "{name} by {step}"
            );
        }
        if packed.len() < 2_000 {
            assert!(arriving(&packed, 1, u64::MAX).as_ref() == Ok(&whole));
            for end in 0..packed.len() {
                assert_eq!(
                    arriving(&packed[..end], 7, u64::MAX).err(),
                    decompress(&packed[..end], u64::MAX)
                        .err()
                        .map(|error| error.code),
                    "{name} cut at {end}"
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 20);
}

#[test]
fn damaged_streams_that_arrive_in_pieces_are_judged_the_same() {
    let packed = guion_vm_core::brotli::compress(&read("alice29.txt")[..20_000], 5, 18);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut refused = 0;
    for _ in 0..400 {
        let mut damaged = packed.clone();
        for _ in 0..1 + next() % 3 {
            let at = next() % damaged.len();
            damaged[at] ^= 1 << (next() % 8);
        }
        let whole = decompress(&damaged, 1 << 20);
        refused += usize::from(whole.is_err());
        let pieces = arriving(&damaged, 1 + next() % 5_000, 1 << 20);
        assert_eq!(pieces.is_ok(), whole.is_ok());
        if let (Ok(pieces), Ok(whole)) = (pieces, whole) {
            assert!(pieces == whole);
        }
    }
    assert!(refused > 100);
}

#[test]
fn each_meta_block_is_handed_over_before_more_is_read() {
    // Uncompressed meta-blocks, each written as a sender that flushes writes it.
    let block = |text: &str, first: bool| {
        let bits = ((text.len() as u32 - 1) << 3) | 1 << 19;
        let bits = if first { bits << 1 } else { bits };
        let mut bytes = bits.to_le_bytes()[..3].to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };
    let sent = [
        block("one ", true),
        block("two ", false),
        block("three", false),
        vec![3],
    ];
    assert_eq!(decompress(&sent.concat(), 100).unwrap(), b"one two three");
    check_prompt(
        &sent,
        &["", "one ", "one two ", "one two three", "one two three"],
        |reader, sink| guion_vm_core::brotli::decompress_arriving(reader, 100, 24, sink).0,
    );
}

type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), guion_vm_core::compress::CompressFailure>;

/// Decodes `sent` a piece at a time and checks what had been given out when each was asked for.
fn check_prompt(
    sent: &[Vec<u8>],
    expected: &[&str],
    decode: impl Fn(
        &mut dyn std::io::Read,
        Sink<'_>,
    ) -> Result<u64, guion_vm_core::compress::CompressFailure>,
) {
    struct Pieces<'a> {
        left: std::slice::Iter<'a, Vec<u8>>,
        out: &'a std::cell::RefCell<Vec<u8>>,
        seen: Vec<String>,
    }
    impl std::io::Read for Pieces<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.seen
                .push(String::from_utf8(self.out.borrow().clone()).unwrap());
            let Some(piece) = self.left.next() else {
                return Ok(0);
            };
            buffer[..piece.len()].copy_from_slice(piece);
            Ok(piece.len())
        }
    }
    let out = std::cell::RefCell::new(Vec::new());
    let mut reader = Pieces {
        left: sent.iter(),
        out: &out,
        seen: Vec::new(),
    };
    decode(&mut reader, &mut |bytes| {
        out.borrow_mut().extend_from_slice(bytes);
        Ok(())
    })
    .unwrap();
    assert_eq!(reader.seen, expected);
}

#[test]
fn each_zstd_block_is_handed_over_before_more_is_read() {
    // Raw blocks in a frame of unknown size with a 1 KiB window.
    let block = |text: &str, last: bool| {
        let header = ((text.len() as u32) << 3) | u32::from(last);
        let mut bytes = header.to_le_bytes()[..3].to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };
    let mut first = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x00];
    first.extend(block("one ", false));
    let sent = [first, block("two ", false), block("three", true)];
    check_prompt(
        &sent,
        &["", "one ", "one two ", "one two three"],
        |reader, sink| guion_vm_core::zstd::decompress_arriving(reader, 100, sink).0,
    );
}
