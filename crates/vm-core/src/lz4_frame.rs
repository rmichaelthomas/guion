//! The LZ4 frame format (`lz4_frame_compress`, `lz4_frame_decompress`): what the `lz4` command and
//! Arrow IPC and Feather files hold, as opposed to the raw block format of `lz4.rs`.
//!
//! A frame is the magic number `0x184D2204`, a descriptor (flags, maximum block size, an optional
//! content size and dictionary id, and a one-byte checksum of the descriptor), blocks (a four-byte
//! size whose top bit means "stored uncompressed", the data, an optional four-byte checksum), a zero
//! size that ends the blocks, and an optional four-byte checksum of the whole content. Checksums are
//! xxHash32. The writer emits 64 KiB independent blocks, the content size and a content checksum.
//! The reader takes any frame the format allows, with independent or linked blocks, block and
//! content checksums and a content size; frames may follow one another and skippable frames
//! (`0x184D2A50` to `0x184D2A5F`) are skipped. A dictionary id is refused: no dictionary can be given.

use crate::compress::{failure, limit_failure, CompressFailure};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

const MAGIC: u32 = 0x184D_2204;
const SKIPPABLE_LOW: u32 = 0x184D_2A50;
const SKIPPABLE_HIGH: u32 = 0x184D_2A5F;
/// The block size the writer uses (block size id 4).
const WRITE_BLOCK: usize = 64 * 1024;
const WINDOW: usize = 64 * 1024;

const P1: u32 = 2_654_435_761;
const P2: u32 = 2_246_822_519;
const P3: u32 = 3_266_489_917;
const P4: u32 = 668_265_263;
const P5: u32 = 374_761_393;

/// xxHash32 of `data` with `seed`.
pub fn xxh32(data: &[u8], seed: u32) -> u32 {
    let mut rest = data;
    let mut hash;
    if data.len() >= 16 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        let round = |acc: u32, lane: u32| {
            acc.wrapping_add(lane.wrapping_mul(P2))
                .rotate_left(13)
                .wrapping_mul(P1)
        };
        while rest.len() >= 16 {
            let lane = |at: usize| u32::from_le_bytes(rest[at..at + 4].try_into().unwrap());
            v1 = round(v1, lane(0));
            v2 = round(v2, lane(4));
            v3 = round(v3, lane(8));
            v4 = round(v4, lane(12));
            rest = &rest[16..];
        }
        hash = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
    } else {
        hash = seed.wrapping_add(P5);
    }
    hash = hash.wrapping_add(data.len() as u32);
    while rest.len() >= 4 {
        let lane = u32::from_le_bytes(rest[..4].try_into().unwrap());
        hash = hash
            .wrapping_add(lane.wrapping_mul(P3))
            .rotate_left(17)
            .wrapping_mul(P4);
        rest = &rest[4..];
    }
    for &byte in rest {
        hash = hash
            .wrapping_add(u32::from(byte).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
    }
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(P3);
    hash ^ (hash >> 16)
}

/// Compresses `data` to one LZ4 frame.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 32);
    out.extend_from_slice(&MAGIC.to_le_bytes());
    // Version 01, independent blocks, no block checksum, content size, content checksum.
    let descriptor_start = out.len();
    out.push(0b0110_1100);
    // Maximum block size 64 KiB.
    out.push(4 << 4);
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    let header_check = (xxh32(&out[descriptor_start..], 0) >> 8) as u8;
    out.push(header_check);
    // The blocks are independent, so a long input is packed on several threads; the frame is the
    // same whatever the number.
    let blocks = data.len().div_ceil(WRITE_BLOCK);
    let threads = crate::parallel::threads_for_elements(data.len()).min(blocks.max(1));
    // The content checksum reads the input from end to end, so one of the threads makes it
    // while the others pack.
    let checksum = OnceLock::new();
    let packed: Vec<Vec<u8>> = if threads <= 1 {
        data.chunks(WRITE_BLOCK).map(crate::lz4::compress).collect()
    } else {
        let slots: Vec<OnceLock<Vec<u8>>> = (0..blocks).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        crate::parallel::run_on_pool(threads, &|| loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at == 0 {
                let first = checksum.set(xxh32(data, 0));
                debug_assert!(first.is_ok(), "the checksum is made once");
                continue;
            }
            let Some(block) = data.chunks(WRITE_BLOCK).nth(at - 1) else {
                return;
            };
            let filled = slots[at - 1].set(crate::lz4::compress(block));
            debug_assert!(filled.is_ok(), "each block is taken once");
        });
        slots
            .into_iter()
            .map(|slot| slot.into_inner().expect("every block was packed"))
            .collect()
    };
    for (block, packed) in data.chunks(WRITE_BLOCK).zip(packed) {
        if packed.len() < block.len() {
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&packed);
        } else {
            out.extend_from_slice(&(block.len() as u32 | 0x8000_0000).to_le_bytes());
            out.extend_from_slice(block);
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    let checksum = checksum.into_inner().unwrap_or_else(|| xxh32(data, 0));
    out.extend_from_slice(&checksum.to_le_bytes());
    out
}

fn truncated(what: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        format!("the LZ4 frame ends inside {what}"),
    )
}

fn corrupt(what: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_CORRUPT", what)
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize, what: &str) -> Result<&'a [u8], CompressFailure> {
        if self.data.len() - self.at < count {
            return Err(truncated(what));
        }
        let slice = &self.data[self.at..self.at + count];
        self.at += count;
        Ok(slice)
    }
    fn u32(&mut self, what: &str) -> Result<u32, CompressFailure> {
        Ok(u32::from_le_bytes(self.take(4, what)?.try_into().unwrap()))
    }
}

/// One linked block: decodes with the last `WINDOW` bytes of earlier output as the dictionary.
fn linked_block(data: &[u8], history: &[u8], limit: usize) -> Result<Vec<u8>, CompressFailure> {
    let mut out: Vec<u8> = Vec::with_capacity(history.len() + limit.min(data.len() * 8));
    out.extend_from_slice(history);
    let start = out.len();
    let mut input = data;
    loop {
        let Some((&token, rest)) = input.split_first() else {
            return Err(truncated("a block's sequence"));
        };
        input = rest;
        let mut literals = usize::from(token >> 4);
        if literals == 15 {
            loop {
                let Some((&byte, rest)) = input.split_first() else {
                    return Err(truncated("a literal length"));
                };
                input = rest;
                literals = literals.saturating_add(usize::from(byte));
                if byte != 255 {
                    break;
                }
            }
        }
        if input.len() < literals {
            return Err(truncated("a literal run"));
        }
        if out.len() - start + literals > limit {
            return Err(corrupt("a block holds more than the frame's block size"));
        }
        out.extend_from_slice(&input[..literals]);
        input = &input[literals..];
        if input.is_empty() {
            break;
        }
        if input.len() < 2 {
            return Err(truncated("a match offset"));
        }
        let offset = usize::from(u16::from_le_bytes([input[0], input[1]]));
        input = &input[2..];
        let mut length = usize::from(token & 15);
        if length == 15 {
            loop {
                let Some((&byte, rest)) = input.split_first() else {
                    return Err(truncated("a match length"));
                };
                input = rest;
                length = length.saturating_add(usize::from(byte));
                if byte != 255 {
                    break;
                }
            }
        }
        length = length.saturating_add(4);
        if offset == 0 || offset > out.len() {
            return Err(corrupt(format!(
                "an LZ4 match reaches {offset} bytes back past the start of the window"
            )));
        }
        if out.len() - start + length > limit {
            return Err(corrupt("a block holds more than the frame's block size"));
        }
        for _ in 0..length {
            let byte = out[out.len() - offset];
            out.push(byte);
        }
    }
    out.drain(..history.len());
    Ok(out)
}

/// Decompresses every frame in `data` (and skips the skippable ones), producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the LZ4 data is empty: a frame has at least a magic number",
        ));
    }
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut out: Vec<u8> = Vec::new();
    let mut cursor = Cursor { data, at: 0 };
    let mut frames = 0usize;
    while cursor.at < data.len() {
        if data.len() - cursor.at < 4 {
            return Err(if frames == 0 {
                truncated("the magic number")
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "bytes after the last LZ4 frame begin no frame",
                )
            });
        }
        let magic = cursor.u32("the magic number")?;
        if (SKIPPABLE_LOW..=SKIPPABLE_HIGH).contains(&magic) {
            let size = cursor.u32("a skippable frame's size")? as usize;
            cursor.take(size, "a skippable frame")?;
            frames += 1;
            continue;
        }
        if magic != MAGIC {
            return Err(if frames == 0 {
                corrupt(format!(
                    "the data does not begin an LZ4 frame (magic number {magic:#010x})"
                ))
            } else {
                failure(
                    "E_COMPRESS_TRAILING_DATA",
                    "bytes after the last LZ4 frame begin no frame",
                )
            });
        }
        frames += 1;
        let descriptor_start = cursor.at;
        let flags = cursor.take(1, "the frame descriptor")?[0];
        let block_descriptor = cursor.take(1, "the frame descriptor")?[0];
        if flags >> 6 != 1 {
            return Err(corrupt(format!(
                "the LZ4 frame has version {}, not 1",
                flags >> 6
            )));
        }
        if flags & 0b10 != 0 || block_descriptor & 0b1000_1111 != 0 {
            return Err(corrupt("a reserved bit of the LZ4 frame descriptor is set"));
        }
        let independent = flags & 0b0010_0000 != 0;
        let block_checksum = flags & 0b0001_0000 != 0;
        let has_size = flags & 0b0000_1000 != 0;
        let content_checksum = flags & 0b0000_0100 != 0;
        let has_dictionary = flags & 0b0000_0001 != 0;
        let block_max = match (block_descriptor >> 4) & 7 {
            4 => 64 * 1024,
            5 => 256 * 1024,
            6 => 1024 * 1024,
            7 => 4 * 1024 * 1024,
            other => {
                return Err(corrupt(format!(
                    "the LZ4 frame has the block size id {other}, which is not 4 to 7"
                )));
            }
        };
        let declared = if has_size {
            Some(u64::from_le_bytes(
                cursor.take(8, "the content size")?.try_into().unwrap(),
            ))
        } else {
            None
        };
        let dictionary = if has_dictionary {
            Some(cursor.u32("the dictionary id")?)
        } else {
            None
        };
        let stored_check = cursor.take(1, "the frame descriptor")?[0];
        let want = (xxh32(&data[descriptor_start..cursor.at - 1], 0) >> 8) as u8;
        if stored_check != want {
            return Err(corrupt(
                "the LZ4 frame descriptor's checksum does not match",
            ));
        }
        if let Some(id) = dictionary {
            return Err(corrupt(format!(
                "the LZ4 frame needs the dictionary {id}, and no dictionary can be given"
            )));
        }
        let frame_start = out.len();
        loop {
            let size_word = cursor.u32("a block size")?;
            if size_word == 0 {
                break;
            }
            let stored = size_word & 0x8000_0000 != 0;
            let size = (size_word & 0x7FFF_FFFF) as usize;
            if size > block_max {
                return Err(corrupt(format!(
                    "a block of {size} bytes is larger than the frame's block size of {block_max}"
                )));
            }
            let block = cursor.take(size, "a block")?;
            if block_checksum {
                let want = cursor.u32("a block checksum")?;
                if xxh32(block, 0) != want {
                    return Err(corrupt("a block's checksum does not match"));
                }
            }
            let remaining = limit - out.len();
            if stored {
                if block.len() > remaining {
                    return Err(limit_failure(limit as u64));
                }
                out.extend_from_slice(block);
            } else if independent {
                let allowed = block_max.min(remaining);
                match crate::lz4::decompress(block, allowed as u64) {
                    Ok(decoded) => out.extend_from_slice(&decoded),
                    Err(error) if error.code == "E_COMPRESS_LIMIT" && allowed == block_max => {
                        return Err(corrupt("a block holds more than the frame's block size"));
                    }
                    // The failure names the ceiling of the whole call, not what was left of
                    // it: a caller tells its own size from the run's limit by that number.
                    Err(error) if error.code == "E_COMPRESS_LIMIT" => {
                        return Err(limit_failure(limit as u64));
                    }
                    Err(error) => return Err(error),
                }
            } else {
                let history_start = out.len().saturating_sub(WINDOW).max(frame_start);
                let decoded = linked_block(block, &out[history_start..], block_max)?;
                if decoded.len() > remaining {
                    return Err(limit_failure(limit as u64));
                }
                out.extend_from_slice(&decoded);
            }
        }
        let produced = out.len() - frame_start;
        if content_checksum {
            let want = cursor.u32("the content checksum")?;
            if xxh32(&out[frame_start..], 0) != want {
                return Err(corrupt("the LZ4 frame's content checksum does not match"));
            }
        }
        if let Some(size) = declared {
            if size != produced as u64 {
                return Err(corrupt(format!(
                    "the LZ4 frame declares {size} bytes of content and holds {produced}"
                )));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxh32_known_values() {
        assert_eq!(xxh32(b"", 0), 0x02CC_5D05);
        assert_eq!(xxh32(b"a", 0), 0x550D_7456);
        assert_eq!(xxh32(b"abc", 0), 0x32D1_53FF);
        assert_eq!(
            xxh32(b"Nobody inspects the spammish repetition", 0),
            0xE229_3B2F
        );
    }

    #[test]
    fn round_trips() {
        for data in [
            Vec::new(),
            b"a".to_vec(),
            vec![7u8; 200_000],
            (0..300_000u32)
                .flat_map(|n| (n % 977).to_le_bytes())
                .collect(),
        ] {
            let packed = compress(&data);
            assert_eq!(decompress(&packed, u64::MAX).unwrap(), data);
        }
    }

    #[test]
    fn two_frames_and_a_skippable_frame_concatenate() {
        let mut bytes = compress(b"hello ");
        bytes.extend_from_slice(&0x184D_2A55u32.to_le_bytes());
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(b"xyz");
        bytes.extend(compress(b"world"));
        assert_eq!(decompress(&bytes, 100).unwrap(), b"hello world");
        assert_eq!(decompress(&bytes, 5).unwrap_err().code, "E_COMPRESS_LIMIT");
    }

    #[test]
    fn a_ceiling_passed_in_a_later_block_is_named_whole() {
        // Three blocks of 64 KiB and more; one byte short of the whole.
        let data = vec![7u8; 200_000];
        let failed = decompress(&compress(&data), 199_999).unwrap_err();
        assert_eq!(failed.code, "E_COMPRESS_LIMIT");
        assert!(
            failed.message.contains(" 199999 bytes"),
            "{}",
            failed.message
        );
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::compress;

    /// A frame packed on several threads is the frame one thread packs.
    #[test]
    fn threads_do_not_change_the_frame() {
        let data: Vec<u8> = (0..3_000_000u32)
            .map(|i| (i.wrapping_mul(i >> 7) >> 3) as u8)
            .collect();
        for length in [0, 1, 65_536, 65_537, 1_048_576, data.len()] {
            let one = crate::parallel::with_forced_threads(1, || compress(&data[..length]));
            let many = crate::parallel::with_forced_threads(5, || compress(&data[..length]));
            assert_eq!(one, many, "{length} bytes");
        }
    }
}
