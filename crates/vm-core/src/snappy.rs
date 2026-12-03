//! Snappy, the raw block format (the one Parquet's `SNAPPY` codec and most databases use, not
//! the framing format). A block is a varint holding the uncompressed length followed by
//! literal and copy elements.
//!
//! The decoder checks the declared length against the caller's ceiling before it allocates and
//! never trusts it for more than the input could expand to; the encoder is a greedy matcher
//! over a hash table of four-byte sequences, run on blocks of 64 KiB as the reference
//! implementation does. Neither uses unsafe code.

use crate::compress::{failure, limit_failure, CompressFailure};

/// The reference encoder compresses 64 KiB at a time, so no copy reaches further back.
const BLOCK: usize = 1 << 16;
const HASH_BITS: u32 = 14;
/// A copy element expands at most this many bytes per input byte (a 64-byte copy in 3 bytes).
const MAX_EXPANSION: usize = 22;

/// Reads the varint length at the start of a Snappy block. Returns the length and the number
/// of bytes it occupied.
pub fn uncompressed_length(data: &[u8]) -> Result<(u64, usize), CompressFailure> {
    let mut value = 0u64;
    for (index, byte) in data.iter().take(5).enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            if value > u64::from(u32::MAX) {
                return Err(failure(
                    "E_COMPRESS_CORRUPT",
                    "the Snappy length preamble does not fit in 32 bits",
                ));
            }
            return Ok((value, index + 1));
        }
    }
    if data.len() < 5 {
        Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the Snappy data ends inside its length preamble",
        ))
    } else {
        Err(failure(
            "E_COMPRESS_CORRUPT",
            "the Snappy length preamble is longer than five bytes",
        ))
    }
}

/// Bytes past the end of the output that a fixed-size copy may write into.
const SLACK: usize = 16;

/// Decompresses one Snappy block, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the Snappy data is empty: a block has at least a length preamble",
        ));
    }
    let (declared, header) = uncompressed_length(data)?;
    if declared > limit {
        return Err(limit_failure(limit));
    }
    let declared = declared as usize;
    let input = &data[header..];
    // The declared size is not trusted for the allocation: no valid block expands more than
    // `MAX_EXPANSION` times, so a larger claim can only end in an error below.
    let cap = declared.min(input.len().saturating_mul(MAX_EXPANSION));
    let mut out = vec![0u8; cap + SLACK];
    let mut pos = 0usize;
    let mut at = 0usize;
    while at < input.len() {
        let tag = input[at];
        at += 1;
        match tag & 3 {
            0 => {
                let mut length = usize::from(tag >> 2);
                if length >= 60 {
                    let extra = length - 59;
                    if input.len() - at < extra {
                        return Err(truncated("a literal length"));
                    }
                    length = 0;
                    for (index, byte) in input[at..at + extra].iter().enumerate() {
                        length |= usize::from(*byte) << (8 * index);
                    }
                    at += extra;
                }
                let length = length.checked_add(1).ok_or_else(overrun)?;
                if input.len() - at < length {
                    return Err(truncated("a literal"));
                }
                if length > cap - pos {
                    return Err(overrun());
                }
                if length <= SLACK && input.len() - at >= SLACK {
                    out[pos..pos + SLACK].copy_from_slice(&input[at..at + SLACK]);
                } else {
                    out[pos..pos + length].copy_from_slice(&input[at..at + length]);
                }
                pos += length;
                at += length;
            }
            kind => {
                let (length, offset) = match kind {
                    1 => {
                        let Some(&low) = input.get(at) else {
                            return Err(truncated("a copy offset"));
                        };
                        at += 1;
                        (
                            4 + usize::from((tag >> 2) & 7),
                            (usize::from(tag >> 5) << 8) | usize::from(low),
                        )
                    }
                    2 => {
                        if input.len() - at < 2 {
                            return Err(truncated("a copy offset"));
                        }
                        let offset = usize::from(u16::from_le_bytes([input[at], input[at + 1]]));
                        at += 2;
                        (1 + usize::from(tag >> 2), offset)
                    }
                    _ => {
                        if input.len() - at < 4 {
                            return Err(truncated("a copy offset"));
                        }
                        let offset = u32::from_le_bytes([
                            input[at],
                            input[at + 1],
                            input[at + 2],
                            input[at + 3],
                        ]) as usize;
                        at += 4;
                        (1 + usize::from(tag >> 2), offset)
                    }
                };
                if offset == 0 || offset > pos {
                    return Err(failure(
                        "E_COMPRESS_CORRUPT",
                        format!(
                            "a Snappy copy reaches {offset} bytes back with {pos} bytes written"
                        ),
                    ));
                }
                if length > cap - pos {
                    return Err(overrun());
                }
                if length <= SLACK && offset >= SLACK {
                    out.copy_within(pos - offset..pos - offset + SLACK, pos);
                } else {
                    copy_match(&mut out, pos, offset, length);
                }
                pos += length;
            }
        }
    }
    if pos < declared {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            format!("the Snappy data ends after {pos} of the {declared} bytes it declares"),
        ));
    }
    out.truncate(pos);
    Ok(out)
}

/// Copies `length` bytes from `offset` back to `pos` in `out`, which has `SLACK` spare bytes
/// past `pos + length`. The caller has checked `0 < offset <= pos`.
#[inline(never)]
fn copy_match(out: &mut [u8], pos: usize, offset: usize, length: usize) {
    let start = pos - offset;
    if offset >= length {
        if length <= SLACK && offset >= SLACK {
            out.copy_within(start..start + SLACK, pos);
        } else {
            out.copy_within(start..start + length, pos);
        }
    } else if offset == 1 {
        let byte = out[start];
        out[pos..pos + length].fill(byte);
    } else {
        // The source overlaps the destination: each pass copies what is already written, so
        // the span doubles.
        let mut done = 0usize;
        while done < length {
            let chunk = (length - done).min(offset + done);
            out.copy_within(start..start + chunk, pos + done);
            done += chunk;
        }
    }
}

fn truncated(what: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        format!("the Snappy data ends inside {what}"),
    )
}

fn overrun() -> CompressFailure {
    failure(
        "E_COMPRESS_CORRUPT",
        "the Snappy elements produce more bytes than the preamble declares",
    )
}

fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn emit_literal(out: &mut Vec<u8>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let n = bytes.len() - 1;
    if n < 60 {
        out.push((n as u8) << 2);
    } else if n < 1 << 8 {
        out.push(60 << 2);
        out.push(n as u8);
    } else if n < 1 << 16 {
        out.push(61 << 2);
        out.extend_from_slice(&(n as u16).to_le_bytes());
    } else if n < 1 << 24 {
        out.push(62 << 2);
        out.extend_from_slice(&(n as u32).to_le_bytes()[..3]);
    } else {
        out.push(63 << 2);
        out.extend_from_slice(&(n as u32).to_le_bytes());
    }
    out.extend_from_slice(bytes);
}

/// One copy element, at most 64 bytes, of a length of at least 4.
fn emit_copy_at_most_64(out: &mut Vec<u8>, offset: usize, length: usize) {
    if length < 12 && offset < 2048 {
        out.push(1 | (((length - 4) as u8) << 2) | (((offset >> 8) as u8) << 5));
        out.push((offset & 0xff) as u8);
    } else {
        out.push(2 | (((length - 1) as u8) << 2));
        out.extend_from_slice(&(offset as u16).to_le_bytes());
    }
}

fn emit_copy(out: &mut Vec<u8>, offset: usize, mut length: usize) {
    while length >= 68 {
        emit_copy_at_most_64(out, offset, 64);
        length -= 64;
    }
    if length > 64 {
        emit_copy_at_most_64(out, offset, 60);
        length -= 60;
    }
    emit_copy_at_most_64(out, offset, length);
}

fn load32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn hash(value: u32) -> usize {
    (value.wrapping_mul(0x1e35_a7bd) >> (32 - HASH_BITS)) as usize
}

fn compress_block(block: &[u8], out: &mut Vec<u8>, table: &mut [u32]) {
    table.fill(0);
    // Positions are stored plus one so a zero entry means empty.
    let length = block.len();
    let mut literal_start = 0usize;
    let mut ip = 0usize;
    if length >= 8 {
        let limit = length - 4;
        let mut skip = 32u32;
        while ip < limit {
            let current = load32(block, ip);
            let slot = hash(current);
            let candidate = table[slot] as usize;
            table[slot] = (ip + 1) as u32;
            if candidate != 0 && load32(block, candidate - 1) == current {
                let candidate = candidate - 1;
                emit_literal(out, &block[literal_start..ip]);
                let mut matched = 4;
                while ip + matched < length && block[candidate + matched] == block[ip + matched] {
                    matched += 1;
                }
                emit_copy(out, ip - candidate, matched);
                ip += matched;
                literal_start = ip;
                skip = 32;
                if ip >= limit {
                    break;
                }
                // Index the byte before the new position so a following match can find it.
                let previous = load32(block, ip - 1);
                table[hash(previous)] = ip as u32;
            } else {
                ip += (skip >> 5) as usize;
                skip += 1;
            }
        }
    }
    emit_literal(out, &block[literal_start..]);
}

/// Compresses `data` as one Snappy block.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    write_varint(&mut out, data.len() as u32);
    let mut table = vec![0u32; 1 << HASH_BITS];
    for block in data.chunks(BLOCK) {
        compress_block(block, &mut out, &mut table);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_a_lone_zero_preamble() {
        assert_eq!(compress(b""), vec![0]);
        assert_eq!(decompress(&[0], 0).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn round_trips_repetitive_and_short_data() {
        for data in [
            b"a".to_vec(),
            b"abcabcabcabcabcabcabcabcabc".to_vec(),
            vec![7u8; 100_000],
            (0..70_000u32).flat_map(|n| n.to_le_bytes()).collect(),
        ] {
            let packed = compress(&data);
            assert_eq!(decompress(&packed, u64::MAX).unwrap(), data);
        }
    }
}
