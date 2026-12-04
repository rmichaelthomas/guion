//! Our own bzip2: a decoder for every stream the format allows (including randomised blocks
//! and several streams in a row) and an encoder for block sizes 1 to 9. Everything here is
//! safe Rust with no outside library; the same code serves `std:compress`, zip method 12 and
//! `.tar.bz2` archives.

pub mod crc;
mod decode;
mod encode;
mod rand_table;
mod sais;

use crate::compress::{failure, CompressFailure};

pub use decode::{decompress, decompress_stream};
pub use encode::Encoder;

/// The block size `bzip2_compress` uses: 9, bzip2's default.
pub const DEFAULT_LEVEL: u32 = 9;

/// Checks a level argument: 1 to 9, or -1 for the default 9.
pub fn check_level(level: i64) -> Result<u32, CompressFailure> {
    if level == -1 {
        return Ok(DEFAULT_LEVEL);
    }
    if (1..=9).contains(&level) {
        Ok(level as u32)
    } else {
        Err(failure(
            "E_COMPRESS_ARGUMENT",
            format!("the bzip2 level must be 1 to 9, not {level}"),
        ))
    }
}

/// Compresses `data` as one bzip2 stream with blocks of `level` times 100,000 bytes.
pub fn compress(data: &[u8], level: u32) -> Vec<u8> {
    let mut encoder = encode::Encoder::new(level);
    let mut out = Vec::with_capacity(data.len() / 3 + 64);
    encoder.write(data, &mut out);
    encoder.finish(&mut out);
    out
}

/// Why a streamed compression stopped.
#[derive(Debug)]
pub enum StreamError {
    Read(std::io::Error),
    Write(std::io::Error),
    /// The input ended before the size it was announced with.
    Shrank,
}

/// Compresses `size` bytes read from `reader` into `writer` as one stream; memory stays bounded
/// by the block, not the size. Returns the number of bytes written.
pub fn compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    level: u32,
    mut writer: W,
) -> Result<u64, StreamError> {
    let mut encoder = encode::Encoder::new(level);
    let mut piece = vec![0u8; 1 << 20];
    let mut out = Vec::new();
    let mut remaining = size;
    let mut written = 0u64;
    while remaining > 0 {
        let want = remaining.min(piece.len() as u64) as usize;
        let mut filled = 0;
        while filled < want {
            match reader.read(&mut piece[filled..want]) {
                Ok(0) => return Err(StreamError::Shrank),
                Ok(count) => filled += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(StreamError::Read(error)),
            }
        }
        remaining -= want as u64;
        out.clear();
        encoder.write(&piece[..want], &mut out);
        writer.write_all(&out).map_err(StreamError::Write)?;
        written += out.len() as u64;
    }
    out.clear();
    encoder.finish(&mut out);
    writer.write_all(&out).map_err(StreamError::Write)?;
    written += out.len() as u64;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed;
        let words = [
            "alpha", "beta", "gamma", "delta", ",", "\n", "1234567", "aaaaaaaa",
        ];
        let mut data = Vec::new();
        while data.len() < len {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            if (state >> 24).is_multiple_of(5) {
                data.push((state >> 16) as u8);
            } else {
                data.extend_from_slice(words[((state >> 20) % 8) as usize].as_bytes());
            }
        }
        data.truncate(len);
        data
    }

    #[test]
    fn round_trips_every_level() {
        for len in [0usize, 1, 2, 5, 100, 5000, 40_000, 250_000, 1_200_000] {
            let data = sample(len, len as u32 + 3);
            for level in [1u32, 2, 5, 9] {
                let packed = compress(&data, level);
                assert_eq!(
                    decompress(&packed, u64::MAX).unwrap(),
                    data,
                    "{len} {level}"
                );
            }
        }
    }

    #[test]
    fn degenerate_inputs() {
        for data in [
            vec![0u8; 3_000_000],
            vec![b'a'; 100_001],
            (0..400_000u32).map(|n| (n % 251) as u8).collect::<Vec<_>>(),
            b"ab".repeat(300_000),
            (0..=255u8).cycle().take(50_000).collect::<Vec<_>>(),
        ] {
            let packed = compress(&data, 9);
            assert_eq!(decompress(&packed, u64::MAX).unwrap(), data);
        }
    }

    #[test]
    fn empty_stream_is_fourteen_bytes() {
        let packed = compress(b"", 9);
        assert_eq!(
            packed,
            [0x42, 0x5a, 0x68, 0x39, 0x17, 0x72, 0x45, 0x38, 0x50, 0x90, 0, 0, 0, 0]
        );
        assert_eq!(decompress(&packed, 0).unwrap(), b"");
    }

    #[test]
    fn multiple_streams_and_trailing_data() {
        let a = sample(10_000, 1);
        let b = sample(20_000, 2);
        let mut packed = compress(&a, 3);
        packed.extend(compress(&b, 9));
        let both = [a.clone(), b.clone()].concat();
        assert_eq!(decompress(&packed, u64::MAX).unwrap(), both);
        packed.extend_from_slice(b"junk");
        assert_eq!(
            decompress(&packed, u64::MAX).unwrap_err().code,
            "E_COMPRESS_TRAILING_DATA"
        );
    }

    #[test]
    fn the_limit_and_truncation() {
        let data = vec![9u8; 100_000];
        let packed = compress(&data, 9);
        assert_eq!(decompress(&packed, 100_000).unwrap().len(), 100_000);
        assert_eq!(
            decompress(&packed, 99_999).unwrap_err().code,
            "E_COMPRESS_LIMIT"
        );
        for cut in 0..packed.len() {
            let error = decompress(&packed[..cut], u64::MAX).unwrap_err();
            assert!(
                error.code == "E_COMPRESS_TRUNCATED" || error.code == "E_COMPRESS_CORRUPT",
                "{cut}: {}",
                error.code
            );
        }
    }

    #[test]
    fn streamed_matches_in_memory() {
        let data = sample(2_500_000, 9);
        let whole = compress(&data, 4);
        let mut out = Vec::new();
        let written = compress_stream(&data[..], data.len() as u64, 4, &mut out).unwrap();
        assert_eq!(out, whole);
        assert_eq!(written, whole.len() as u64);
        let mut back = Vec::new();
        let (result, _) = decompress_stream(&whole[..], u64::MAX, &mut |chunk| {
            back.extend_from_slice(chunk);
            Ok(())
        });
        assert_eq!(result.unwrap(), data.len() as u64);
        assert_eq!(back, data);
    }
}
