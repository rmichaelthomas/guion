//! The two compression kernels of the HDF5 writer (Frames codes 40 and 41, artifact format 116): LZO1X, which PyTables reads as HDF5
//! filter 305, and a Blosc 1 chunk, which it reads as filter 32001. Both are greedy: a hash of four bytes finds the latest earlier
//! place with the same four, the match is taken and the bytes between matches are literals. What they write is a valid stream for
//! the library that reads it (the reader of `frames_hdf.rs` checks each of them), not the exact bytes that library would write.

use guion_model::{RuntimeError, Shared, Span, Value};

use crate::{charge_allocation, Budget};

const HASH_BITS: u32 = 14;

fn hash4(data: &[u8], at: usize) -> usize {
    let word = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    (word.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
}

/// The length of the run of equal bytes at `a` and `b` (`a < b`), at most `limit`.
fn common(data: &[u8], a: usize, b: usize, limit: usize) -> usize {
    let mut n = 0;
    while n < limit && data[a + n] == data[b + n] {
        n += 1;
    }
    n
}

/// The zero bytes and the last byte that give `value` (at least 1) in LZO's length extension.
fn lzo_extension(out: &mut Vec<u8>, value: usize) {
    let zeros = (value - 1) / 255;
    out.extend(std::iter::repeat_n(0u8, zeros));
    out.push((value - 255 * zeros) as u8);
}

/// A run of `literals` bytes before a match (or the end) of an LZO1X stream. `slot` is the byte of the previous match whose low two
/// bits count the literals that follow it directly.
fn lzo_literals(out: &mut Vec<u8>, literals: &[u8], slot: Option<usize>) {
    let count = literals.len();
    if count == 0 {
        return;
    }
    match slot {
        None => {
            if count <= 238 {
                out.push((17 + count) as u8);
            } else {
                out.push(0);
                lzo_extension(out, count - 18);
            }
        }
        Some(at) if count <= 3 => out[at] |= count as u8,
        Some(_) => {
            if count <= 18 {
                out.push((count - 3) as u8);
            } else {
                out.push(0);
                lzo_extension(out, count - 18);
            }
        }
    }
    out.extend_from_slice(literals);
}

/// One LZO1X stream for `data`.
pub(crate) fn lzo1x_compress(data: &[u8]) -> Vec<u8> {
    let n = data.len();
    let mut out: Vec<u8> = Vec::with_capacity(n + n / 16 + 64);
    let mut table = vec![0u32; 1 << HASH_BITS];
    let mut slot: Option<usize> = None;
    let mut literal_start = 0usize;
    let mut i = 0usize;
    while i + 4 <= n {
        let h = hash4(data, i);
        let candidate = table[h] as usize;
        table[h] = (i + 1) as u32;
        if candidate != 0 {
            let from = candidate - 1;
            let dist = i - from;
            if dist <= 16384 && data[from..from + 4] == data[i..i + 4] {
                let len = 4 + common(data, from + 4, i + 4, n - i - 4);
                lzo_literals(&mut out, &data[literal_start..i], slot);
                let d = dist - 1;
                if len <= 8 && dist <= 2048 {
                    slot = Some(out.len());
                    out.push((((len - 1) << 5) | ((d & 7) << 2)) as u8);
                    out.push((d >> 3) as u8);
                } else {
                    if len - 2 <= 31 {
                        out.push(32 | (len - 2) as u8);
                    } else {
                        out.push(32);
                        lzo_extension(&mut out, len - 2 - 31);
                    }
                    slot = Some(out.len());
                    out.push(((d & 63) << 2) as u8);
                    out.push((d >> 6) as u8);
                }
                i += len;
                literal_start = i;
                continue;
            }
        }
        i += 1;
    }
    lzo_literals(&mut out, &data[literal_start..], slot);
    out.extend_from_slice(&[17, 0, 0]);
    out
}

/// One BloscLZ stream for `data` (it begins with a literal run, as the reader expects).
fn blosclz_compress(data: &[u8]) -> Vec<u8> {
    let n = data.len();
    let mut out: Vec<u8> = Vec::with_capacity(n + n / 32 + 8);
    let mut table = vec![0u32; 1 << HASH_BITS];
    let mut literal_start = 0usize;
    let mut i = 0usize;
    // the last four bytes stay literals
    let end = n.saturating_sub(4);
    let flush = |out: &mut Vec<u8>, from: usize, to: usize| {
        let mut at = from;
        while at < to {
            let run = (to - at).min(32);
            out.push((run - 1) as u8);
            out.extend_from_slice(&data[at..at + run]);
            at += run;
        }
    };
    while i + 4 <= end {
        let h = hash4(data, i);
        let candidate = table[h] as usize;
        table[h] = (i + 1) as u32;
        if candidate != 0 && i > literal_start {
            let from = candidate - 1;
            let dist = i - from;
            if dist <= 8191 && data[from..from + 4] == data[i..i + 4] {
                let len = 4 + common(data, from + 4, i + 4, end - i - 4);
                flush(&mut out, literal_start, i);
                let d = dist - 1;
                let high = (d >> 8) as u8;
                if len <= 8 {
                    out.push((((len - 2) as u8) << 5) | high);
                } else {
                    out.push((7u8 << 5) | high);
                    let mut rest = len - 9;
                    while rest >= 255 {
                        out.push(255);
                        rest -= 255;
                    }
                    out.push(rest as u8);
                }
                out.push((d & 255) as u8);
                i += len;
                literal_start = i;
                continue;
            }
        }
        i += 1;
    }
    flush(&mut out, literal_start, n);
    out
}

fn byte_shuffle(data: &[u8], size: usize) -> Vec<u8> {
    let elements = data.len() / size;
    let mut out = vec![0u8; data.len()];
    for j in 0..size {
        for e in 0..elements {
            out[j * elements + e] = data[e * size + j];
        }
    }
    let used = elements * size;
    out[used..].copy_from_slice(&data[used..]);
    out
}

/// The Blosc format number of the compressor `codec` (Blosc's own code: 0 BloscLZ, 1 LZ4, 2 LZ4HC, 3 Snappy, 4 zlib, 5 Zstandard).
fn format_of(codec: i64) -> Option<u8> {
    match codec {
        0 => Some(0),
        1 | 2 => Some(1),
        3 => Some(2),
        4 => Some(3),
        5 => Some(4),
        _ => None,
    }
}

fn pack_block(format: u8, level: i64, block: &[u8]) -> Vec<u8> {
    match format {
        0 => blosclz_compress(block),
        1 => crate::lz4::compress(block),
        2 => crate::snappy::compress(block),
        3 => crate::deflate::zlib_compress(block, level as u32),
        _ => {
            let zstd_level = if level < 9 { level * 2 - 1 } else { 17 };
            crate::zstd::compress(block, zstd_level as i32)
        }
    }
}

/// One Blosc 1 chunk of `data`: blocks of up to 64 KiB, each shuffled by `typesize` when asked, compressed by `codec` in one piece
/// (a block that does not get smaller is kept as it is); a chunk that does not get smaller is stored whole.
pub(crate) fn blosc_chunk(
    data: &[u8],
    typesize: i64,
    level: i64,
    codec: i64,
    shuffle: bool,
) -> Result<Vec<u8>, String> {
    let format = format_of(codec).ok_or_else(|| format!("a Blosc compressor numbered {codec}"))?;
    if !(1..=9).contains(&level) {
        return Err(format!("a Blosc level of {level} (1 to 9)"));
    }
    if typesize < 1 {
        return Err("a Blosc type size below 1".to_owned());
    }
    let typesize = if typesize > 255 { 1 } else { typesize as usize };
    let nbytes = data.len();
    if nbytes > i32::MAX as usize {
        return Err("a Blosc chunk over 2 GiB".to_owned());
    }
    let shuffled = shuffle && typesize > 1;
    let mut flags: u8 = 0x10 | (format << 5);
    if shuffled {
        flags |= 1;
    }
    let header = |flags: u8, blocksize: usize, cbytes: usize| -> Vec<u8> {
        let mut h = vec![2u8, 1, flags, typesize as u8];
        h.extend_from_slice(&(nbytes as u32).to_le_bytes());
        h.extend_from_slice(&(blocksize as u32).to_le_bytes());
        h.extend_from_slice(&(cbytes as u32).to_le_bytes());
        h
    };
    if nbytes == 0 {
        return Ok(header(flags, 0, 16));
    }
    let mut blocksize = nbytes.min(65536);
    if blocksize > typesize {
        blocksize = blocksize / typesize * typesize;
    }
    let nblocks = nbytes.div_ceil(blocksize);
    let mut starts: Vec<u8> = Vec::with_capacity(nblocks * 4);
    let mut body: Vec<u8> = Vec::new();
    let table = 16 + nblocks * 4;
    for chunk in data.chunks(blocksize) {
        starts.extend_from_slice(&((table + body.len()) as u32).to_le_bytes());
        let moved;
        let block: &[u8] = if shuffled {
            moved = byte_shuffle(chunk, typesize);
            &moved
        } else {
            chunk
        };
        let packed = pack_block(format, level, block);
        if packed.len() < block.len() {
            body.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            body.extend_from_slice(&packed);
        } else {
            body.extend_from_slice(&(block.len() as u32).to_le_bytes());
            body.extend_from_slice(block);
        }
    }
    let total = table + body.len();
    if total >= nbytes + 16 {
        let mut out = header(flags | 2, blocksize, nbytes + 16);
        out.extend_from_slice(data);
        return Ok(out);
    }
    let mut out = header(flags, blocksize, total);
    out.extend_from_slice(&starts);
    out.extend_from_slice(&body);
    Ok(out)
}

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

fn refusal(code: &str, message: impl Into<String>) -> Value {
    crate::frames_hdf::refusal_value(code, message)
}

/// `native_lzo_compress`: one LZO1X stream.
pub(crate) fn lzo_compress(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let room = data.len() + data.len() / 16 + 64;
    if charge_allocation(budget, room, span).is_err() {
        return Ok(refusal(
            "E_BYTES_LIMIT",
            "the data needs more memory than the allocation limit allows",
        ));
    }
    let out = lzo1x_compress(data);
    budget.refund_allocation(room);
    charge_allocation(budget, out.len(), span)?;
    Ok(Value::ResultOk(Box::new(Value::Bytes(Shared::new(out)))))
}

/// `native_blosc_compress`: one Blosc 1 chunk.
pub(crate) fn blosc_compress(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let ints: Vec<i64> = operands[1..4]
        .iter()
        .map(|v| match v {
            Value::Int(n) => Ok(n.to_i64().unwrap_or(i64::MIN)),
            _ => Err(invalid("expected Int", span)),
        })
        .collect::<Result<_, _>>()?;
    let Value::Bool(shuffle) = &operands[4] else {
        return Err(invalid("expected Bool", span));
    };
    let room = data.len() * 2 + 4096;
    if charge_allocation(budget, room, span).is_err() {
        return Ok(refusal(
            "E_BYTES_LIMIT",
            "the data needs more memory than the allocation limit allows",
        ));
    }
    let result = blosc_chunk(data, ints[0], ints[1], ints[2], *shuffle);
    budget.refund_allocation(room);
    match result {
        Ok(out) => {
            charge_allocation(budget, out.len(), span)?;
            Ok(Value::ResultOk(Box::new(Value::Bytes(Shared::new(out)))))
        }
        Err(message) => Ok(refusal("E_BLOSC_ARGUMENT", message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Vec<u8>> {
        let mut out = vec![
            vec![],
            b"a".to_vec(),
            b"abcabcabcabcabcabcabcabcabc".to_vec(),
            vec![7u8; 100_000],
            (0..70_000u32).flat_map(|n| n.to_le_bytes()).collect(),
            (0..3000u32)
                .map(|n| (n.wrapping_mul(2_654_435_761u32) >> 13) as u8)
                .collect(),
            b"0123456789".repeat(3000),
        ];
        let mut noise = Vec::new();
        let mut x = 12345u32;
        for _ in 0..50_000 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noise.push((x >> 24) as u8);
        }
        out.push(noise);
        out
    }

    #[test]
    fn lzo_round_trips() {
        for data in samples() {
            let packed = lzo1x_compress(&data);
            assert_eq!(crate::frames_hdf::lzo1x(&packed, data.len()).unwrap(), data);
        }
    }

    #[test]
    fn blosc_round_trips() {
        for data in samples() {
            for codec in 0..=5 {
                for typesize in [1i64, 4, 8, 20] {
                    for shuffle in [false, true] {
                        let chunk = blosc_chunk(&data, typesize, 5, codec, shuffle).unwrap();
                        let back = crate::frames_hdf::blosc(&chunk, data.len()).unwrap();
                        assert_eq!(back, data, "codec {codec} typesize {typesize}");
                    }
                }
            }
        }
    }

    #[test]
    fn blosc_refuses_what_it_cannot_write() {
        assert!(blosc_chunk(b"abc", 1, 5, 9, false).is_err());
        assert!(blosc_chunk(b"abc", 1, 0, 1, false).is_err());
    }
}
