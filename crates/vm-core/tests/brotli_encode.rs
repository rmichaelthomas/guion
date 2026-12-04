//! The Brotli encoder: every quality and window must produce a stream our decoder (and the
//! format) accepts and that restores the input.

use guion_vm_core::brotli;

fn lcg(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *seed >> 33
}

fn inputs() -> Vec<(&'static str, Vec<u8>)> {
    let mut seed = 7u64;
    let random: Vec<u8> = (0..70_000).map(|_| lcg(&mut seed) as u8).collect();
    let text: Vec<u8> = (0..60_000)
        .map(|_| b"the quick brown fox jumps over a lazy dog\n"[(lcg(&mut seed) % 41) as usize])
        .collect();
    let rep: Vec<u8> = b"abcdefgh".iter().cycle().take(150_000).copied().collect();
    let mut mixed = Vec::new();
    for i in 0..4000 {
        mixed.extend_from_slice(
            format!("row {i},{},{}\n", i * 7 % 13, lcg(&mut seed) % 1000).as_bytes(),
        );
    }
    vec![
        ("empty", Vec::new()),
        ("one", vec![b'a']),
        ("two", b"ab".to_vec()),
        ("sixteen", b"0123456789abcdef".to_vec()),
        ("random", random),
        ("text", text),
        ("repeat", rep),
        ("mixed", mixed),
    ]
}

#[test]
fn round_trip_every_quality_and_window() {
    for (name, data) in inputs() {
        for quality in 0..=11u32 {
            for window in [10u32, 16, 18, 22, 24] {
                if quality >= 10 && data.len() > 100_000 && window != 22 {
                    continue;
                }
                let packed = brotli::compress(&data, quality, window);
                let unpacked = brotli::decompress(&packed, u64::MAX)
                    .unwrap_or_else(|e| panic!("{name} q{quality} w{window}: {e}"));
                assert!(unpacked == data, "{name} q{quality} w{window} differs");
            }
        }
    }
}

#[test]
fn round_trip_large_window() {
    for (name, data) in inputs() {
        for quality in [3u32, 5, 9, 11] {
            for window in [25u32, 27, 30] {
                let packed = brotli::compress(&data, quality, window);
                let unpacked = brotli::decompress_window(&packed, u64::MAX, 30)
                    .unwrap_or_else(|e| panic!("{name} q{quality} w{window}: {e}"));
                assert!(unpacked == data, "{name} q{quality} w{window} differs");
            }
        }
    }
}

#[test]
fn compressible_data_shrinks() {
    let rep: Vec<u8> = b"abcdefgh".iter().cycle().take(150_000).copied().collect();
    for quality in 0..=11u32 {
        let packed = brotli::compress(&rep, quality, 22);
        assert!(packed.len() < 2_000, "q{quality}: {}", packed.len());
    }
}
