//! The zstd encoder, its dictionaries, its parallel and long modes and its streaming forms, all
//! checked by reading what they write with our decoder. (libzstd reads the same output in
//! `evaluation/development/compress/verify_zstd.py`.)

use guion_vm_core::compress::CompressFailure;
use guion_vm_core::zstd::{
    check_level, compress, compress_long, compress_parallel, compress_stream,
    compress_with_dictionary, decompress, decompress_stream, decompress_window,
    decompress_with_dictionary, run_sequential, run_threaded, train_dictionary, DEFAULT_LEVEL,
    MAX_LEVEL,
};

/// A small seeded generator (xorshift64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn words() -> [&'static str; 12] {
    [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "epsilon",
        "zeta",
        "eta",
        "theta",
        "iota",
        "kappa",
        "lambda",
        "the quick brown fox",
    ]
}

fn text(rng: &mut Rng, length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length + 32);
    while out.len() < length {
        let word = words()[rng.below(12) as usize];
        out.extend_from_slice(word.as_bytes());
        out.push(if rng.below(9) == 0 { b'\n' } else { b' ' });
        if rng.below(5) == 0 {
            out.extend_from_slice(rng.below(100_000).to_string().as_bytes());
            out.push(b',');
        }
    }
    out.truncate(length);
    out
}

fn noise(rng: &mut Rng, length: usize) -> Vec<u8> {
    (0..length).map(|_| (rng.next() >> 24) as u8).collect()
}

/// An input of varied shape: the shape and the size both come from `index`.
fn input(index: usize) -> Vec<u8> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (index as u64 + 1).wrapping_mul(0x1000_0000_01B3));
    let size = match index % 10 {
        0 => 0,
        1 => 1,
        2 => rng.below(40) as usize,
        3 => rng.below(2000) as usize,
        4 => rng.below(20_000) as usize,
        5 => (128 << 10) - 3 + rng.below(7) as usize,
        6 if index % 40 == 6 => (256 << 10) + rng.below(100_000) as usize,
        6 => rng.below(70_000) as usize,
        7 => rng.below(9000) as usize,
        8 => rng.below(300) as usize,
        _ => rng.below(30_000) as usize,
    };
    match index % 7 {
        0 => vec![(index % 251) as u8; size],
        1 => noise(&mut rng, size),
        2 | 3 => text(&mut rng, size),
        4 => {
            let mut mixed = noise(&mut rng, size / 3);
            mixed.extend(text(&mut rng, size - size / 3));
            mixed
        }
        5 => {
            let mut repeated = Vec::new();
            let unit_len = 1 + rng.below(300) as usize;
            let unit = noise(&mut rng, unit_len);
            while repeated.len() < size {
                repeated.extend_from_slice(&unit);
                if rng.below(4) == 0 {
                    repeated.push(rng.next() as u8);
                }
            }
            repeated.truncate(size);
            repeated
        }
        _ => (0..size).map(|n| ((n * n) % 253) as u8).collect(),
    }
}

fn round_trip(data: &[u8], level: i32, what: &str) {
    let packed = compress(data, level);
    let back = decompress(&packed, u64::MAX)
        .unwrap_or_else(|error| panic!("{what} at level {level}: {error}"));
    assert!(back == data, "{what} at level {level}: output differs");
}

#[test]
fn a_thousand_seeded_inputs_round_trip_at_every_level() {
    for index in 0..1000 {
        let data = input(index);
        let levels: Vec<i32> = if data.len() <= 40_000 {
            (1..=MAX_LEVEL).collect()
        } else {
            // Large inputs take a spread of levels; each level still sees many large ones.
            vec![(index % 19) as i32 + 1, ((index / 19) % 19) as i32 + 1]
        };
        for level in levels {
            round_trip(
                &data,
                level,
                &format!("input {index} ({} bytes)", data.len()),
            );
        }
    }
}

#[test]
fn the_same_input_and_level_give_the_same_bytes() {
    for index in [3, 14, 22, 35, 48, 100, 241, 366] {
        let data = input(index);
        for level in [1, 3, 9, 19] {
            assert_eq!(compress(&data, level), compress(&data, level));
        }
    }
}

#[test]
fn the_frame_carries_its_content_size_and_no_checksum() {
    let data = text(&mut Rng(5), 70_000);
    let packed = compress(&data, DEFAULT_LEVEL);
    assert_eq!(guion_vm_core::zstd::content_size(&packed), Some(70_000));
    // The descriptor's checksum bit (bit 2) is clear.
    assert_eq!(packed[4] & 0x04, 0);
}

#[test]
fn every_block_is_at_most_128_kib() {
    let data = text(&mut Rng(9), 1_000_000);
    for level in [1, 3, 19] {
        let packed = compress(&data, level);
        let mut at = 5;
        // Skip the header: window descriptor (when not single segment) and size field.
        let descriptor = packed[4];
        let single = descriptor & 0x20 != 0;
        at += usize::from(!single);
        at += match descriptor >> 6 {
            0 => usize::from(single),
            1 => 2,
            2 => 4,
            _ => 8,
        };
        loop {
            let header = u32::from(packed[at])
                | u32::from(packed[at + 1]) << 8
                | u32::from(packed[at + 2]) << 16;
            let size = (header >> 3) as usize;
            assert!(size <= 128 << 10, "level {level}: block of {size}");
            let last = header & 1 == 1;
            let kind = (header >> 1) & 3;
            at += 3 + if kind == 1 { 1 } else { size };
            if last {
                break;
            }
        }
        assert_eq!(at, packed.len(), "level {level}");
    }
}

#[test]
fn a_level_outside_one_to_nineteen_is_an_argument_error() {
    for level in [0, -1, 20, 100, i64::MIN, i64::MAX] {
        assert_eq!(check_level(level).unwrap_err().code, "E_COMPRESS_ARGUMENT");
    }
    for level in 1..=19 {
        assert_eq!(check_level(level).unwrap(), level as i32);
    }
}

fn code<T>(result: Result<T, CompressFailure>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(error) => error.code,
    }
}

#[test]
fn parallel_output_does_not_depend_on_the_worker_count() {
    // Big enough for several jobs at a small window: level 1's window is 512 KiB, so jobs are
    // 2 MiB; a few MiB of text gives at least three.
    let data = text(&mut Rng(77), 7_000_000);
    for level in [1, 3, 12] {
        let reference = compress_parallel(&data, level, &run_sequential_runner);
        assert!(decompress(&reference, u64::MAX).unwrap() == data);
        for workers in [1usize, 2, 3, 8, 16] {
            let threaded = compress_parallel(&data, level, &move |count, job| {
                run_threaded(workers, count, job)
            });
            assert!(threaded == reference, "level {level}, {workers} workers");
        }
    }
}

fn run_sequential_runner(
    count: usize,
    job: guion_vm_core::zstd::encode::JobFn<'_>,
) -> Vec<Vec<u8>> {
    run_sequential(count, job)
}

#[test]
fn long_mode_round_trips_and_finds_distant_repeats() {
    let mut rng = Rng(31);
    let block = noise(&mut rng, 200_000);
    let mut data = block.clone();
    data.extend(noise(&mut rng, 3_000_000));
    data.extend_from_slice(&block);
    let plain = compress(&data, 3);
    let long = compress_long(&data, 3, 24).unwrap();
    assert!(decompress(&long, u64::MAX).unwrap() == data);
    // The repeat lies 3.2 MB back, outside level 3's window and inside a 16 MiB one.
    assert!(
        long.len() + 150_000 < plain.len(),
        "{} vs {}",
        long.len(),
        plain.len()
    );
}

#[test]
fn a_window_above_the_limit_is_refused_until_the_limit_is_raised() {
    let mut rng = Rng(32);
    let block = noise(&mut rng, 100_000);
    let mut data = block.clone();
    data.extend(noise(&mut rng, 1_500_000));
    data.extend_from_slice(&block);
    // A window of 2^21 bytes fits the input; the frame says so in its header.
    let packed = compress_long(&data, 3, 21).unwrap();
    assert!(decompress(&packed, u64::MAX).unwrap() == data);
    assert!(decompress_window(&packed, u64::MAX, 21).unwrap() == data);
    let refused = decompress_window(&packed, u64::MAX, 20).unwrap_err();
    assert_eq!(refused.code, "E_COMPRESS_CORRUPT");
    assert!(refused.message.contains("window"), "{}", refused.message);
    // A window asked for above the input's size shrinks to it, so a huge request is harmless.
    let shrunk = compress_long(&data, 3, 31).unwrap();
    assert!(decompress(&shrunk, u64::MAX).unwrap() == data);
}

fn json_records(count: usize) -> Vec<Vec<u8>> {
    let mut rng = Rng(2024);
    (0..count)
        .map(|n| {
            format!(
                "{{\"id\":{n},\"name\":\"user{}\",\"email\":\"user{}@example.com\",\"active\":{},\"score\":{},\"tags\":[\"alpha\",\"beta\",\"gamma\"],\"city\":\"{}\"}}",
                rng.below(5000),
                rng.below(5000),
                rng.below(2) == 0,
                rng.below(1000),
                ["Paris", "Lima", "Oslo", "Kyoto", "Cairo"][rng.below(5) as usize]
            )
            .into_bytes()
        })
        .collect()
}

#[test]
fn a_trained_dictionary_makes_small_records_smaller() {
    let records = json_records(1000);
    let views: Vec<&[u8]> = records.iter().map(|record| record.as_slice()).collect();
    let dictionary = train_dictionary(&views, 4096).unwrap();
    assert!(dictionary.len() <= 4096);
    let (mut with, mut without) = (0usize, 0usize);
    for record in records.iter().take(200) {
        let packed = compress_with_dictionary(record, &dictionary, 3).unwrap();
        assert!(decompress_with_dictionary(&packed, &dictionary, u64::MAX).unwrap() == *record);
        with += packed.len();
        without += compress(record, 3).len();
    }
    assert!(with * 2 < without, "{with} with, {without} without");
}

#[test]
fn dictionary_errors_name_what_went_wrong() {
    let records = json_records(300);
    let views: Vec<&[u8]> = records.iter().map(|record| record.as_slice()).collect();
    let one = train_dictionary(&views, 2048).unwrap();
    let other = train_dictionary(&views[..150], 1024).unwrap();
    let packed = compress_with_dictionary(&records[0], &one, 5).unwrap();
    // Read without the dictionary.
    let missing = decompress(&packed, u64::MAX).unwrap_err();
    assert_eq!(missing.code, "E_COMPRESS_CORRUPT");
    assert!(
        missing.message.contains("zstd_decompress_with_dictionary"),
        "{}",
        missing.message
    );
    // Read with another dictionary.
    let wrong = decompress_with_dictionary(&packed, &other, u64::MAX).unwrap_err();
    assert_eq!(wrong.code, "E_COMPRESS_CORRUPT");
    assert!(wrong.message.contains("dictionary"), "{}", wrong.message);
    // Not enough samples, an empty dictionary, and a level out of range.
    assert_eq!(
        code(train_dictionary(&views[..3], 1024)),
        "E_COMPRESS_ARGUMENT"
    );
    assert_eq!(
        code(compress_with_dictionary(b"x", b"", 3)),
        "E_COMPRESS_ARGUMENT"
    );
    // Raw content dictionaries work in both directions.
    let raw = b"the quick brown fox jumps over the lazy dog".repeat(20);
    let packed =
        compress_with_dictionary(b"the lazy dog jumps over the quick brown fox", &raw, 9).unwrap();
    assert_eq!(
        decompress_with_dictionary(&packed, &raw, u64::MAX).unwrap(),
        b"the lazy dog jumps over the quick brown fox"
    );
}

#[test]
fn streaming_compression_writes_the_bytes_the_whole_input_does() {
    for (index, level) in [(3usize, 1), (35, 3), (48, 7), (100, 12), (241, 19)] {
        let data = input(index);
        let mut out = Vec::new();
        let written = compress_stream(&data[..], data.len() as u64, level, &mut out).unwrap();
        assert_eq!(written as usize, out.len());
        assert!(out == compress(&data, level), "input {index} level {level}");
    }
    let data = text(&mut Rng(4), 3_000_000);
    let packed = compress(&data, 3);
    let mut back = Vec::new();
    let (result, io) = decompress_stream(&packed[..], u64::MAX, &mut |chunk| {
        back.extend_from_slice(chunk);
        Ok(())
    });
    assert_eq!(result.unwrap() as usize, data.len());
    assert!(io.is_none());
    assert!(back == data);
}
