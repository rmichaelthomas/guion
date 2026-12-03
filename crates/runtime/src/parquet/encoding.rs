//! Parquet's value and level encodings, written by hand: PLAIN, the RLE and bit-packed hybrid
//! (levels and dictionary indices), DELTA_BINARY_PACKED, DELTA_LENGTH_BYTE_ARRAY,
//! DELTA_BYTE_ARRAY and BYTE_STREAM_SPLIT, plus the deprecated BIT_PACKED level encoding on
//! read. Every decoder checks a length against the bytes it has before it allocates, and
//! every failure is a message, never a panic.

pub type Result<T> = std::result::Result<T, String>;

fn short<T>(what: &str) -> Result<T> {
    Err(format!("the {what} ends early"))
}

/// A run of byte-array values: `offsets` has one more entry than there are values.
#[derive(Clone, Debug, Default)]
pub struct ByteValues {
    pub data: Vec<u8>,
    pub offsets: Vec<usize>,
}

impl ByteValues {
    pub fn new() -> Self {
        Self {
            data: Vec::new(),
            offsets: vec![0],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub fn get(&self, index: usize) -> &[u8] {
        &self.data[self.offsets[index]..self.offsets[index + 1]]
    }

    pub fn push(&mut self, value: &[u8]) {
        self.data.extend_from_slice(value);
        self.offsets.push(self.data.len());
    }
}

/// Decoded physical values.
#[derive(Clone, Debug)]
pub enum Values {
    Bool(Vec<bool>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
    /// BYTE_ARRAY, FIXED_LEN_BYTE_ARRAY and INT96 values.
    Bytes(ByteValues),
}

impl Values {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        match self {
            Values::Bool(values) => values.len(),
            Values::I32(values) => values.len(),
            Values::I64(values) => values.len(),
            Values::F32(values) => values.len(),
            Values::F64(values) => values.len(),
            Values::Bytes(values) => values.len(),
        }
    }
}

/// How many bytes a value of a fixed-width physical type takes.
fn fixed_width(count: usize, width: usize, data: &[u8], what: &str) -> Result<usize> {
    let bytes = count
        .checked_mul(width)
        .ok_or_else(|| format!("the {what} length overflows"))?;
    if data.len() < bytes {
        return short(what);
    }
    Ok(bytes)
}

pub fn plain_i32(data: &[u8], count: usize) -> Result<Vec<i32>> {
    let bytes = fixed_width(count, 4, data, "PLAIN INT32 values")?;
    Ok(data[..bytes]
        .chunks_exact(4)
        .map(|chunk| i32::from_le_bytes(chunk.try_into().expect("four bytes")))
        .collect())
}

pub fn plain_i64(data: &[u8], count: usize) -> Result<Vec<i64>> {
    let bytes = fixed_width(count, 8, data, "PLAIN INT64 values")?;
    Ok(data[..bytes]
        .chunks_exact(8)
        .map(|chunk| i64::from_le_bytes(chunk.try_into().expect("eight bytes")))
        .collect())
}

pub fn plain_f32(data: &[u8], count: usize) -> Result<Vec<f32>> {
    let bytes = fixed_width(count, 4, data, "PLAIN FLOAT values")?;
    Ok(data[..bytes]
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes(chunk.try_into().expect("four bytes")))
        .collect())
}

pub fn plain_f64(data: &[u8], count: usize) -> Result<Vec<f64>> {
    let bytes = fixed_width(count, 8, data, "PLAIN DOUBLE values")?;
    Ok(data[..bytes]
        .chunks_exact(8)
        .map(|chunk| f64::from_le_bytes(chunk.try_into().expect("eight bytes")))
        .collect())
}

pub fn plain_bool(data: &[u8], count: usize) -> Result<Vec<bool>> {
    if data.len() < count.div_ceil(8) {
        return short("PLAIN BOOLEAN values");
    }
    Ok((0..count)
        .map(|index| data[index / 8] >> (index % 8) & 1 == 1)
        .collect())
}

pub fn plain_byte_array(data: &[u8], count: usize) -> Result<ByteValues> {
    // Each value takes at least its four-byte length, which bounds `count` by the data.
    if count > data.len() / 4 {
        return short("PLAIN BYTE_ARRAY values");
    }
    let mut values = ByteValues {
        data: Vec::with_capacity(data.len()),
        offsets: Vec::with_capacity(count + 1),
    };
    values.offsets.push(0);
    let mut position = 0usize;
    for _ in 0..count {
        let Some(prefix) = data.get(position..position + 4) else {
            return short("PLAIN BYTE_ARRAY values");
        };
        let length = u32::from_le_bytes(prefix.try_into().expect("four bytes")) as usize;
        position += 4;
        let Some(bytes) = data.get(position..position.saturating_add(length)) else {
            return short("PLAIN BYTE_ARRAY values");
        };
        values.push(bytes);
        position += length;
    }
    Ok(values)
}

pub fn plain_fixed(data: &[u8], count: usize, width: usize) -> Result<ByteValues> {
    let bytes = fixed_width(count, width, data, "PLAIN FIXED_LEN_BYTE_ARRAY values")?;
    let mut values = ByteValues {
        data: data[..bytes].to_vec(),
        offsets: Vec::with_capacity(count + 1),
    };
    values
        .offsets
        .extend((0..=count).map(|index| index * width));
    Ok(values)
}

pub fn byte_stream_split(data: &[u8], count: usize, width: usize) -> Result<Vec<u8>> {
    let bytes = fixed_width(count, width, data, "BYTE_STREAM_SPLIT values")?;
    let mut joined = vec![0u8; bytes];
    for stream in 0..width {
        let source = &data[stream * count..(stream + 1) * count];
        for (index, byte) in source.iter().enumerate() {
            joined[index * width + stream] = *byte;
        }
    }
    Ok(joined)
}

// ---- the RLE and bit-packed hybrid ------------------------------------------------------

fn read_uleb(data: &[u8], position: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let Some(&byte) = data.get(*position) else {
            return short("varint");
        };
        *position += 1;
        if shift == 63 && byte > 1 {
            return Err("a varint is longer than 64 bits".into());
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err("a varint is longer than ten bytes".into())
}

/// Unpacks `count` values of `width` bits (least significant bits first) from `data`.
fn unpack(data: &[u8], width: u32, count: usize, out: &mut Vec<u32>) {
    if width == 0 {
        out.extend(std::iter::repeat_n(0, count));
        return;
    }
    let mask = if width == 32 {
        u64::from(u32::MAX)
    } else {
        (1u64 << width) - 1
    };
    let mut bit = 0usize;
    for _ in 0..count {
        let byte = bit / 8;
        let shift = (bit % 8) as u32;
        let word = if byte + 8 <= data.len() {
            u64::from_le_bytes(data[byte..byte + 8].try_into().expect("eight bytes"))
        } else {
            let mut padded = [0u8; 8];
            padded[..data.len() - byte].copy_from_slice(&data[byte..]);
            u64::from_le_bytes(padded)
        };
        out.push(((word >> shift) & mask) as u32);
        bit += width as usize;
    }
}

/// Decodes `count` values of the RLE and bit-packed hybrid. Returns the values and the bytes
/// consumed. Runs that overshoot `count` are cut off.
pub fn rle_hybrid(data: &[u8], width: u32, count: usize) -> Result<(Vec<u32>, usize)> {
    if width > 32 {
        return Err(format!("a bit width of {width} is not valid"));
    }
    let value_bytes = width.div_ceil(8) as usize;
    let mut out = Vec::new();
    let mut position = 0usize;
    // The caller has bounded `count`; reserving it is safe, and a lying page fails below.
    out.reserve(count);
    while out.len() < count {
        let header = read_uleb(data, &mut position)?;
        let need = count - out.len();
        if header & 1 == 0 {
            let run = usize::try_from(header >> 1).unwrap_or(usize::MAX);
            let Some(bytes) = data.get(position..position + value_bytes) else {
                return short("RLE run");
            };
            position += value_bytes;
            let mut value = 0u32;
            for (index, byte) in bytes.iter().enumerate() {
                value |= u32::from(*byte) << (8 * index);
            }
            if width < 32 && value >> width != 0 {
                return Err("an RLE run value does not fit its bit width".into());
            }
            out.extend(std::iter::repeat_n(value, run.min(need)));
        } else {
            let groups = usize::try_from(header >> 1).unwrap_or(usize::MAX);
            let values = groups.saturating_mul(8);
            let bytes = groups.saturating_mul(width as usize);
            let take = values.min(need);
            let needed_bytes = (take * width as usize).div_ceil(8);
            if position
                .checked_add(needed_bytes)
                .is_none_or(|end| end > data.len())
            {
                return short("bit-packed run");
            }
            let end = position.saturating_add(bytes).min(data.len());
            unpack(&data[position..end], width, take, &mut out);
            position = end;
        }
    }
    Ok((out, position))
}

/// Decodes `count` definition levels of the RLE and bit-packed hybrid straight to "has a value"
/// flags (a level equal to `max` has one; a level above it is an error). Returns the flags, the
/// number of present values and the bytes consumed.
pub fn rle_hybrid_valid(data: &[u8], max: u32, count: usize) -> Result<(Vec<bool>, usize, usize)> {
    let width = bit_width(max);
    let value_bytes = width.div_ceil(8) as usize;
    let mut out: Vec<bool> = Vec::with_capacity(count);
    let mut present = 0usize;
    let mut position = 0usize;
    let mut scratch: Vec<u32> = Vec::new();
    while out.len() < count {
        let header = read_uleb(data, &mut position)?;
        let need = count - out.len();
        if header & 1 == 0 {
            let run = usize::try_from(header >> 1).unwrap_or(usize::MAX);
            let Some(bytes) = data.get(position..position + value_bytes) else {
                return short("RLE run");
            };
            position += value_bytes;
            let mut value = 0u32;
            for (index, byte) in bytes.iter().enumerate() {
                value |= u32::from(*byte) << (8 * index);
            }
            if value > max {
                return Err(format!(
                    "a definition level of {value} is above the maximum {max}"
                ));
            }
            let take = run.min(need);
            let has = value == max;
            out.extend(std::iter::repeat_n(has, take));
            if has {
                present += take;
            }
        } else {
            let groups = usize::try_from(header >> 1).unwrap_or(usize::MAX);
            let values = groups.saturating_mul(8);
            let bytes = groups.saturating_mul(width as usize);
            let take = values.min(need);
            let needed_bytes = (take * width as usize).div_ceil(8);
            if position
                .checked_add(needed_bytes)
                .is_none_or(|end| end > data.len())
            {
                return short("bit-packed run");
            }
            let end = position.saturating_add(bytes).min(data.len());
            scratch.clear();
            unpack(&data[position..end], width, take, &mut scratch);
            for &level in &scratch {
                if level > max {
                    return Err(format!(
                        "a definition level of {level} is above the maximum {max}"
                    ));
                }
                let has = level == max;
                present += usize::from(has);
                out.push(has);
            }
            position = end;
        }
    }
    Ok((out, present, position))
}

/// The deprecated BIT_PACKED encoding of levels: values packed most significant bit first.
pub fn bit_packed_msb(data: &[u8], width: u32, count: usize) -> Result<(Vec<u32>, usize)> {
    let bytes = (count * width as usize).div_ceil(8);
    if data.len() < bytes {
        return short("BIT_PACKED levels");
    }
    let mut out = Vec::with_capacity(count);
    let mut bit = 0usize;
    for _ in 0..count {
        let mut value = 0u32;
        for _ in 0..width {
            let byte = data[bit / 8];
            value = (value << 1) | u32::from((byte >> (7 - bit % 8)) & 1);
            bit += 1;
        }
        out.push(value);
    }
    Ok((out, bytes))
}

/// Bits needed to hold `max` (zero for zero).
pub fn bit_width(max: u32) -> u32 {
    32 - max.leading_zeros()
}

// ---- DELTA_BINARY_PACKED and the encodings built on it ----------------------------------

/// Decodes `count` values of DELTA_BINARY_PACKED. Arithmetic wraps at 64 bits, which is the
/// same as wrapping at 32 for INT32 once the result is narrowed. Returns the values and the
/// bytes consumed.
pub fn delta_binary_packed(data: &[u8], count: usize) -> Result<(Vec<i64>, usize)> {
    let mut position = 0usize;
    let block_size = read_uleb(data, &mut position)? as usize;
    let miniblocks = read_uleb(data, &mut position)? as usize;
    let total = read_uleb(data, &mut position)? as usize;
    let first = {
        let raw = read_uleb(data, &mut position)?;
        ((raw >> 1) as i64) ^ -((raw & 1) as i64)
    };
    if block_size == 0
        || !block_size.is_multiple_of(128)
        || miniblocks == 0
        || !block_size.is_multiple_of(miniblocks)
    {
        return Err("a DELTA_BINARY_PACKED header has an invalid block size".into());
    }
    let per_miniblock = block_size / miniblocks;
    if !per_miniblock.is_multiple_of(32) {
        return Err("a DELTA_BINARY_PACKED miniblock is not a multiple of 32 values".into());
    }
    if total < count {
        return Err(format!(
            "a DELTA_BINARY_PACKED page holds {total} values, {count} are needed"
        ));
    }
    let mut out = Vec::with_capacity(count);
    if count == 0 {
        return Ok((out, position));
    }
    out.push(first);
    let mut last = first;
    let mut scratch: Vec<u32> = Vec::new();
    while out.len() < count {
        let raw = read_uleb(data, &mut position)?;
        let min_delta = ((raw >> 1) as i64) ^ -((raw & 1) as i64);
        let Some(widths) = data.get(position..position + miniblocks) else {
            return short("DELTA_BINARY_PACKED block header");
        };
        let widths = widths.to_vec();
        position += miniblocks;
        for &width in &widths {
            if out.len() >= count {
                break;
            }
            if width > 64 {
                return Err("a DELTA_BINARY_PACKED miniblock has a bit width over 64".into());
            }
            let needed = per_miniblock.min(count - out.len());
            let bytes = (needed * width as usize).div_ceil(8);
            let full = per_miniblock * width as usize / 8;
            let Some(slice) = data.get(position..position.saturating_add(bytes)) else {
                return short("DELTA_BINARY_PACKED miniblock");
            };
            if width <= 32 {
                scratch.clear();
                unpack(slice, u32::from(width), needed, &mut scratch);
                for &delta in &scratch {
                    last = last.wrapping_add(min_delta).wrapping_add(i64::from(delta));
                    out.push(last);
                }
            } else {
                for index in 0..needed {
                    let mut delta = 0u64;
                    for bit in 0..width as usize {
                        let at = index * width as usize + bit;
                        delta |= u64::from(slice[at / 8] >> (at % 8) & 1) << bit;
                    }
                    last = last.wrapping_add(min_delta).wrapping_add(delta as i64);
                    out.push(last);
                }
            }
            // A miniblock holds a full set of values on disk: the last one is padded with zeros.
            position += full;
        }
    }
    Ok((out, position.min(data.len())))
}

pub fn delta_length_byte_array(data: &[u8], count: usize) -> Result<(ByteValues, usize)> {
    let (lengths, mut position) = delta_binary_packed(data, count)?;
    let mut values = ByteValues {
        data: Vec::new(),
        offsets: Vec::with_capacity(count + 1),
    };
    values.offsets.push(0);
    let mut total = 0usize;
    for length in &lengths {
        let length = usize::try_from(*length)
            .map_err(|_| "a DELTA_LENGTH_BYTE_ARRAY length is negative".to_string())?;
        total = total
            .checked_add(length)
            .filter(|total| *total <= data.len())
            .ok_or_else(|| "DELTA_LENGTH_BYTE_ARRAY lengths run past the data".to_string())?;
    }
    let Some(bytes) = data.get(position..position + total) else {
        return short("DELTA_LENGTH_BYTE_ARRAY values");
    };
    values.data.extend_from_slice(bytes);
    let mut end = 0usize;
    for length in &lengths {
        end += *length as usize;
        values.offsets.push(end);
    }
    position += total;
    Ok((values, position))
}

pub fn delta_byte_array(data: &[u8], count: usize) -> Result<ByteValues> {
    let (prefixes, used) = delta_binary_packed(data, count)?;
    let (suffixes, _) = delta_length_byte_array(&data[used..], count)?;
    let mut values = ByteValues::new();
    let mut previous: Vec<u8> = Vec::new();
    for (index, prefix) in prefixes.iter().enumerate() {
        let prefix = usize::try_from(*prefix)
            .ok()
            .filter(|prefix| *prefix <= previous.len())
            .ok_or_else(|| {
                "a DELTA_BYTE_ARRAY prefix is longer than the previous value".to_string()
            })?;
        let mut value = previous[..prefix].to_vec();
        value.extend_from_slice(suffixes.get(index));
        values.push(&value);
        previous = value;
    }
    Ok(values)
}

// ---- encoders (used by the writer) ------------------------------------------------------

pub fn write_uleb(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn pack_group(out: &mut Vec<u8>, group: &[u32; 8], width: u32) {
    let mut accumulator = 0u64;
    let mut bits = 0u32;
    for value in group {
        accumulator |= u64::from(*value) << bits;
        bits += width;
        while bits >= 8 {
            out.push(accumulator as u8);
            accumulator >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        out.push(accumulator as u8);
    }
}

/// Encodes `values` (each under `1 << width`) as the RLE and bit-packed hybrid, with an RLE run
/// for every aligned group of eight equal values.
pub fn rle_hybrid_encode(values: &[u32], width: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let value_bytes = width.div_ceil(8) as usize;
    let mut literal: Vec<[u32; 8]> = Vec::new();
    let mut run: Option<(u32, usize)> = None;
    let flush_literal = |out: &mut Vec<u8>, literal: &mut Vec<[u32; 8]>| {
        if literal.is_empty() {
            return;
        }
        write_uleb(out, ((literal.len() as u64) << 1) | 1);
        for group in literal.iter() {
            pack_group(out, group, width);
        }
        literal.clear();
    };
    let flush_run = |out: &mut Vec<u8>, run: &mut Option<(u32, usize)>| {
        if let Some((value, count)) = run.take() {
            write_uleb(out, (count as u64) << 1);
            out.extend_from_slice(&value.to_le_bytes()[..value_bytes]);
        }
    };
    let mut chunks = values.chunks_exact(8);
    for chunk in &mut chunks {
        let group: [u32; 8] = chunk.try_into().expect("eight values");
        let uniform = group.iter().all(|value| *value == group[0]);
        match (&mut run, uniform) {
            (Some((value, count)), true) if *value == group[0] => *count += 8,
            (_, true) => {
                flush_run(&mut out, &mut run);
                flush_literal(&mut out, &mut literal);
                run = Some((group[0], 8));
            }
            (_, false) => {
                flush_run(&mut out, &mut run);
                literal.push(group);
            }
        }
    }
    let tail = chunks.remainder();
    if !tail.is_empty() {
        match &mut run {
            Some((value, count)) if tail.iter().all(|item| item == value) => {
                *count += tail.len();
            }
            _ => {
                flush_run(&mut out, &mut run);
                let mut group = [0u32; 8];
                group[..tail.len()].copy_from_slice(tail);
                literal.push(group);
            }
        }
    }
    flush_run(&mut out, &mut run);
    flush_literal(&mut out, &mut literal);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rle_hybrid_round_trips_mixed_runs() {
        let mut values: Vec<u32> = Vec::new();
        values.extend(std::iter::repeat_n(1, 37));
        values.extend([0, 1, 1, 0, 1, 0, 0, 1, 1, 1, 0]);
        values.extend(std::iter::repeat_n(0, 100));
        values.push(1);
        for width in [1u32, 2, 3, 8, 13] {
            let encoded = rle_hybrid_encode(&values, width);
            let (decoded, used) = rle_hybrid(&encoded, width, values.len()).unwrap();
            assert_eq!(decoded, values, "width {width}");
            assert_eq!(used, encoded.len(), "width {width}");
        }
    }

    #[test]
    fn rle_hybrid_rejects_short_and_hostile_input() {
        assert!(rle_hybrid(&[], 1, 5).is_err());
        assert!(rle_hybrid(&[0x03], 1, 8).is_err());
        // An RLE run of 2^62 values is cut off at the count, not allocated.
        let mut hostile = Vec::new();
        write_uleb(&mut hostile, (1u64 << 62) << 1);
        hostile.push(1);
        assert_eq!(rle_hybrid(&hostile, 1, 3).unwrap().0, vec![1, 1, 1]);
    }

    #[test]
    fn delta_binary_packed_decodes_a_known_block() {
        // Written by hand for 1, 2, 3, 4, 5 (block 128, 4 miniblocks): first value 1, min delta 1,
        // every miniblock width 0.
        let data = [0x80, 0x01, 0x04, 0x05, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00];
        let (values, used) = delta_binary_packed(&data, 5).unwrap();
        assert_eq!(values, vec![1, 2, 3, 4, 5]);
        assert_eq!(used, data.len());
    }
}
