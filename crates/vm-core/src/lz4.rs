//! LZ4, the raw block format (Parquet's `LZ4_RAW` codec): a run of sequences, each a token,
//! literals, a two-byte offset and a match length, the last sequence holding literals only.
//!
//! The block does not carry its uncompressed size, so the decoder stops at the caller's
//! ceiling. The encoder is a greedy matcher over a hash table of four-byte sequences that
//! keeps the format's end-of-block rules: the last five bytes are literals and the last match
//! starts at least twelve bytes before the end. No unsafe code.

use crate::compress::{failure, limit_failure, CompressFailure};

const HASH_BITS: u32 = 16;
const MIN_MATCH: usize = 4;
/// The last match may not start within this many bytes of the end.
const MF_LIMIT: usize = 12;
/// The last bytes of a block are always literals.
const LAST_LITERALS: usize = 5;
const MAX_OFFSET: usize = 65_535;

fn truncated(what: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        format!("the LZ4 data ends inside {what}"),
    )
}

/// Reads the extension bytes of a length (each 255 adds to the total, a smaller byte ends it).
fn read_length(input: &mut &[u8], mut length: usize, what: &str) -> Result<usize, CompressFailure> {
    loop {
        let Some((&byte, rest)) = input.split_first() else {
            return Err(truncated(what));
        };
        *input = rest;
        length = length.saturating_add(usize::from(byte));
        if byte != 255 {
            return Ok(length);
        }
    }
}

/// Decompresses one LZ4 block, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    if data.is_empty() {
        return Err(failure(
            "E_COMPRESS_TRUNCATED",
            "the LZ4 data is empty: a block has at least a token",
        ));
    }
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut input = data;
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(data.len().saturating_mul(4)));
    loop {
        let token = input[0];
        input = &input[1..];
        let mut literals = usize::from(token >> 4);
        if literals == 15 {
            literals = read_length(&mut input, literals, "a literal length")?;
        }
        if input.len() < literals {
            return Err(truncated("a literal run"));
        }
        if out.len().saturating_add(literals) > limit {
            return Err(limit_failure(limit as u64));
        }
        out.extend_from_slice(&input[..literals]);
        input = &input[literals..];
        if input.is_empty() {
            return Ok(out);
        }
        if input.len() < 2 {
            return Err(truncated("a match offset"));
        }
        let offset = usize::from(u16::from_le_bytes([input[0], input[1]]));
        input = &input[2..];
        let mut length = usize::from(token & 15);
        if length == 15 {
            length = read_length(&mut input, length, "a match length")?;
        }
        length = length.saturating_add(MIN_MATCH);
        if offset == 0 || offset > out.len() {
            return Err(failure(
                "E_COMPRESS_CORRUPT",
                format!(
                    "an LZ4 match reaches {offset} bytes back with {} bytes written",
                    out.len()
                ),
            ));
        }
        if out.len().saturating_add(length) > limit {
            return Err(limit_failure(limit as u64));
        }
        let start = out.len() - offset;
        if offset >= length {
            out.extend_from_within(start..start + length);
        } else {
            for index in 0..length {
                let byte = out[start + index];
                out.push(byte);
            }
        }
        if input.is_empty() {
            return Err(truncated(
                "the block's last sequence, which has no literal token",
            ));
        }
    }
}

fn write_length(out: &mut Vec<u8>, mut length: usize) {
    while length >= 255 {
        out.push(255);
        length -= 255;
    }
    out.push(length as u8);
}

fn emit_sequence(out: &mut Vec<u8>, literals: &[u8], matched: Option<(usize, usize)>) {
    let literal_nibble = literals.len().min(15) as u8;
    let match_nibble = matched.map_or(0, |(_, length)| (length - MIN_MATCH).min(15) as u8);
    out.push((literal_nibble << 4) | match_nibble);
    if literals.len() >= 15 {
        write_length(out, literals.len() - 15);
    }
    out.extend_from_slice(literals);
    if let Some((offset, length)) = matched {
        out.extend_from_slice(&(offset as u16).to_le_bytes());
        if length - MIN_MATCH >= 15 {
            write_length(out, length - MIN_MATCH - 15);
        }
    }
}

fn load32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn hash(value: u32) -> usize {
    (value.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
}

/// Compresses `data` as one LZ4 block.
pub fn compress(data: &[u8]) -> Vec<u8> {
    let length = data.len();
    let mut out = Vec::with_capacity(length / 2 + 16);
    let mut literal_start = 0usize;
    if length > MF_LIMIT {
        let mut table = vec![0u32; 1 << HASH_BITS];
        // A match may start at any position up to this one and must end by `match_end`.
        let last_start = length - MF_LIMIT;
        let match_end = length - LAST_LITERALS;
        let mut ip = 0usize;
        let mut skip = 32u32;
        while ip <= last_start {
            let current = load32(data, ip);
            let slot = hash(current);
            let candidate = table[slot] as usize;
            table[slot] = (ip + 1) as u32;
            if candidate != 0
                && ip - (candidate - 1) <= MAX_OFFSET
                && load32(data, candidate - 1) == current
            {
                let candidate = candidate - 1;
                let mut matched = MIN_MATCH;
                while ip + matched < match_end && data[candidate + matched] == data[ip + matched] {
                    matched += 1;
                }
                emit_sequence(
                    &mut out,
                    &data[literal_start..ip],
                    Some((ip - candidate, matched)),
                );
                ip += matched;
                literal_start = ip;
                skip = 32;
            } else {
                ip += (skip >> 5) as usize;
                skip += 1;
            }
        }
    }
    emit_sequence(&mut out, &data[literal_start..], None);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_one_zero_token() {
        assert_eq!(compress(b""), vec![0]);
        assert_eq!(decompress(&[0], 0).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn round_trips() {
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
