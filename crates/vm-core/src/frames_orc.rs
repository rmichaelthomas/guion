//! The run-length kernels of ORC files (Frames codes 36 to 46, artifact format 116): the integer run-length encodings of
//! versions 1 and 2, byte run-length encoding, the decimal varints, and their writers. The rules of the format that are not
//! speed-critical stay in the frames package.
//!
//! The decoders take untrusted bytes and an untrusted count: a stream cannot promise more values than its bytes can hold, every
//! run is checked against the bytes that are there, arithmetic wraps as Java's `long` does, and the result is charged to the
//! allocation budget before it is built.

use guion_model::{ArrayData, ArrayValue, RuntimeError, Shared, Span, Value};

use crate::Budget;

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

fn refusal(code: &str, message: impl Into<String>) -> Value {
    Value::ResultErr(Box::new(crate::entropy_error_value(code, message.into())))
}

fn int_arg(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        // A count from a file may not fit in 64 bits; it saturates, and every caller refuses a value that large.
        Value::Int(n) => {
            Ok(n.to_i64()
                .unwrap_or(if n.is_negative() { i64::MIN } else { i64::MAX }))
        }
        _ => Err(invalid("expected Int", span)),
    }
}

fn bytes_arg(value: &Value, span: Span) -> Result<&[u8], RuntimeError> {
    match value {
        Value::Bytes(data) => Ok(data.as_slice()),
        _ => Err(invalid("expected Bytes", span)),
    }
}

fn i64_items(value: &Value, span: Span) -> Result<&[i64], RuntimeError> {
    let Value::Array(array) = value else {
        return Err(invalid("expected Array[i64]", span));
    };
    match &array.data {
        ArrayData::I64(items) => Ok(items),
        _ => Err(invalid("expected Array[i64]", span)),
    }
}

fn bool_items(value: &Value, span: Span) -> Result<&[bool], RuntimeError> {
    let Value::Array(array) = value else {
        return Err(invalid("expected Array[bool]", span));
    };
    match &array.data {
        ArrayData::Bool(items) => Ok(items),
        _ => Err(invalid("expected Array[bool]", span)),
    }
}

fn ok_ints(items: Vec<i64>) -> Value {
    Value::ResultOk(Box::new(Value::Array(Shared::new(ArrayValue::vector(
        ArrayData::I64(items),
    )))))
}

fn ok_bytes(items: Vec<u8>) -> Value {
    Value::ResultOk(Box::new(Value::Bytes(Shared::new(items))))
}

const FORMAT: &str = "E_ORC_STREAM";
const LIMIT: &str = "E_BYTES_LIMIT";

/// A reader over the bytes of one stream.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self, what: &str) -> Result<u8, String> {
        match self.data.get(self.at) {
            Some(&b) => {
                self.at += 1;
                Ok(b)
            }
            None => Err(format!("{what} is cut short")),
        }
    }

    /// A base-128 varint (at most ten bytes).
    fn varint(&mut self, what: &str) -> Result<u64, String> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.byte(what)?;
            if shift < 64 {
                value |= ((b & 0x7f) as u64) << shift;
            }
            if b < 0x80 {
                return Ok(value);
            }
        }
        Err(format!("{what} is a varint of more than ten bytes"))
    }

    fn slice(&mut self, count: usize, what: &str) -> Result<&'a [u8], String> {
        if count > self.data.len() - self.at {
            return Err(format!("{what} is cut short"));
        }
        let out = &self.data[self.at..self.at + count];
        self.at += count;
        Ok(out)
    }
}

fn unzig(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

fn zig(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

/// The bit width the 5-bit code of run-length encoding version 2 stands for.
fn width_of(code: u8) -> usize {
    match code {
        0..=23 => code as usize + 1,
        24 => 26,
        25 => 28,
        26 => 30,
        27 => 32,
        28 => 40,
        29 => 48,
        30 => 56,
        _ => 64,
    }
}

fn code_of(width: usize) -> u8 {
    match width {
        1..=24 => (width - 1) as u8,
        26 => 24,
        28 => 25,
        30 => 26,
        32 => 27,
        40 => 28,
        48 => 29,
        56 => 30,
        _ => 31,
    }
}

/// The least width the format allows that holds `bits` bits.
fn closest_width(bits: usize) -> usize {
    match bits {
        0 => 1,
        1..=24 => bits,
        25 | 26 => 26,
        27 | 28 => 28,
        29 | 30 => 30,
        31 | 32 => 32,
        33..=40 => 40,
        41..=48 => 48,
        49..=56 => 56,
        _ => 64,
    }
}

/// `count` values of `width` bits each, most significant bit first, from the reader.
fn unpack(
    reader: &mut Reader,
    count: usize,
    width: usize,
    out: &mut Vec<u64>,
) -> Result<(), String> {
    let bits = count
        .checked_mul(width)
        .ok_or_else(|| "a packed run is too long".to_owned())?;
    let nbytes = bits.div_ceil(8);
    let bytes = reader.slice(nbytes, "a run of packed integers")?;
    if width.is_multiple_of(8) {
        let step = width / 8;
        for chunk in bytes.chunks_exact(step) {
            let mut v = 0u64;
            for &b in chunk {
                v = (v << 8) | b as u64;
            }
            out.push(v);
        }
        return Ok(());
    }
    let mut acc = 0u128;
    let mut have = 0usize;
    let mut next = 0usize;
    let mask = (1u128 << width) - 1;
    for _ in 0..count {
        while have < width {
            acc = (acc << 8) | bytes[next] as u128;
            next += 1;
            have += 8;
        }
        have -= width;
        out.push(((acc >> have) & mask) as u64);
        acc &= (1u128 << have) - 1;
    }
    Ok(())
}

fn decode_v2(data: &[u8], count: usize, signed: bool) -> Result<Vec<i64>, String> {
    let mut out: Vec<i64> = Vec::with_capacity(count);
    let mut r = Reader { data, at: 0 };
    let mut scratch: Vec<u64> = Vec::new();
    while out.len() < count {
        let first = r.byte("an integer stream (it ends before all its values)")?;
        match first >> 6 {
            0 => {
                let width = ((first >> 3) & 7) as usize + 1;
                let repeat = (first & 7) as usize + 3;
                let bytes = r.slice(width, "a short-repeat run")?;
                let mut v = 0u64;
                for &b in bytes {
                    v = (v << 8) | b as u64;
                }
                let v = if signed { unzig(v) } else { v as i64 };
                out.extend(std::iter::repeat_n(v, repeat));
            }
            1 => {
                let width = width_of((first >> 1) & 31);
                let length = (((first & 1) as usize) << 8 | r.byte("a direct run")? as usize) + 1;
                scratch.clear();
                unpack(&mut r, length, width, &mut scratch)?;
                for &v in &scratch {
                    out.push(if signed { unzig(v) } else { v as i64 });
                }
            }
            2 => {
                let width = width_of((first >> 1) & 31);
                let length =
                    (((first & 1) as usize) << 8 | r.byte("a patched-base run")? as usize) + 1;
                let third = r.byte("a patched-base run")?;
                let fourth = r.byte("a patched-base run")?;
                let base_bytes = (third >> 5) as usize + 1;
                let patch_width = width_of(third & 31);
                let gap_width = (fourth >> 5) as usize + 1;
                let patch_count = (fourth & 31) as usize;
                let raw = r.slice(base_bytes, "a patched-base run")?;
                let mut base = 0u64;
                for &b in raw {
                    base = (base << 8) | b as u64;
                }
                let sign_bit = 1u64 << (8 * base_bytes - 1);
                let base: i64 = if base & sign_bit != 0 {
                    (base & !sign_bit).wrapping_neg() as i64
                } else {
                    base as i64
                };
                let mut values: Vec<u64> = Vec::with_capacity(length);
                unpack(&mut r, length, width, &mut values)?;
                let entry_width = closest_width(gap_width + patch_width);
                let mut patches: Vec<u64> = Vec::with_capacity(patch_count);
                unpack(&mut r, patch_count, entry_width, &mut patches)?;
                let mut position = 0usize;
                let patch_mask = if patch_width >= 64 {
                    u64::MAX
                } else {
                    (1u64 << patch_width) - 1
                };
                for entry in patches {
                    let gap = if patch_width >= 64 {
                        0
                    } else {
                        entry >> patch_width
                    };
                    let patch = entry & patch_mask;
                    position = position.saturating_add(gap as usize);
                    if patch == 0 && gap == 255 {
                        continue;
                    }
                    if position >= values.len() {
                        return Err("a patch of a patched-base run lies outside the run".to_owned());
                    }
                    let shifted = if width >= 64 { 0 } else { patch << width };
                    values[position] |= shifted;
                }
                for v in values {
                    out.push(base.wrapping_add(v as i64));
                }
            }
            _ => {
                let code = (first >> 1) & 31;
                let length = (((first & 1) as usize) << 8 | r.byte("a delta run")? as usize) + 1;
                let first_value = {
                    let v = r.varint("a delta run")?;
                    if signed {
                        unzig(v)
                    } else {
                        v as i64
                    }
                };
                let step = unzig(r.varint("a delta run")?);
                out.push(first_value);
                if code == 0 {
                    let mut current = first_value;
                    for _ in 1..length {
                        current = current.wrapping_add(step);
                        out.push(current);
                    }
                } else {
                    let width = width_of(code);
                    let mut current = first_value.wrapping_add(step);
                    if length > 1 {
                        out.push(current);
                    }
                    if length > 2 {
                        scratch.clear();
                        unpack(&mut r, length - 2, width, &mut scratch)?;
                        for &d in &scratch {
                            current = if step < 0 {
                                current.wrapping_sub(d as i64)
                            } else {
                                current.wrapping_add(d as i64)
                            };
                            out.push(current);
                        }
                    }
                }
            }
        }
    }
    out.truncate(count);
    Ok(out)
}

fn decode_v1(data: &[u8], count: usize, signed: bool) -> Result<Vec<i64>, String> {
    let mut out: Vec<i64> = Vec::with_capacity(count);
    let mut r = Reader { data, at: 0 };
    let read = |r: &mut Reader| -> Result<i64, String> {
        let v = r.varint("an integer run")?;
        Ok(if signed { unzig(v) } else { v as i64 })
    };
    while out.len() < count {
        let control = r.byte("an integer stream (it ends before all its values)")?;
        if control < 128 {
            let length = control as usize + 3;
            let delta = r.byte("an integer run")? as i8 as i64;
            let base = read(&mut r)?;
            let mut v = base;
            for _ in 0..length {
                out.push(v);
                v = v.wrapping_add(delta);
            }
        } else {
            let length = 256 - control as usize;
            for _ in 0..length {
                if out.len() >= count {
                    break;
                }
                out.push(read(&mut r)?);
            }
        }
    }
    out.truncate(count);
    Ok(out)
}

/// `native_orc_rle_decode(data: Bytes, count: Int, mode: Int)`: `count` integers; `mode` bit 0 is run-length version 2, bit 1 is
/// signed.
pub(crate) fn rle_decode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    let count = int_arg(&operands[1], span)?;
    let mode = int_arg(&operands[2], span)?;
    let per_byte: u64 = if mode & 1 == 1 { 256 } else { 66 };
    if count < 0 || (count as u64) > (data.len() as u64) * per_byte + per_byte {
        return Ok(refusal(
            FORMAT,
            format!(
                "an integer stream of {} bytes cannot hold {count} values",
                data.len()
            ),
        ));
    }
    let count = count as usize;
    if !budget.allocate(count.saturating_mul(8)) {
        return Ok(refusal(
            LIMIT,
            "the values need more memory than the allocation limit allows",
        ));
    }
    let signed = mode & 2 == 2;
    let made = if mode & 1 == 1 {
        decode_v2(data, count, signed)
    } else {
        decode_v1(data, count, signed)
    };
    Ok(match made {
        Ok(values) => ok_ints(values),
        Err(message) => refusal(FORMAT, message),
    })
}

/// `native_orc_byte_rle_decode(data: Bytes, count: Int)`: `count` bytes of a byte run-length stream.
pub(crate) fn byte_rle_decode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    let count = int_arg(&operands[1], span)?;
    if count < 0 || (count as u64) > (data.len() as u64) * 65 + 65 {
        return Ok(refusal(
            FORMAT,
            format!(
                "a byte stream of {} bytes cannot hold {count} values",
                data.len()
            ),
        ));
    }
    let count = count as usize;
    if !budget.allocate(count) {
        return Ok(refusal(
            LIMIT,
            "the bytes need more memory than the allocation limit allows",
        ));
    }
    let mut out: Vec<u8> = Vec::with_capacity(count);
    let mut r = Reader { data, at: 0 };
    while out.len() < count {
        let control = match r.byte("a byte stream (it ends before all its values)") {
            Ok(c) => c,
            Err(m) => return Ok(refusal(FORMAT, m)),
        };
        if control < 128 {
            let length = control as usize + 3;
            let value = match r.byte("a byte run") {
                Ok(c) => c,
                Err(m) => return Ok(refusal(FORMAT, m)),
            };
            let take = length.min(count - out.len());
            out.extend(std::iter::repeat_n(value, take));
        } else {
            let length = 256 - control as usize;
            let take = length.min(count - out.len());
            match r.slice(take, "a literal byte run") {
                Ok(bytes) => out.extend_from_slice(bytes),
                Err(m) => return Ok(refusal(FORMAT, m)),
            }
            // the rest of a literal run that the count cut off is not read
            if take < length {
                break;
            }
        }
    }
    Ok(ok_bytes(out))
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn bits_needed(value: u64) -> usize {
    (64 - value.leading_zeros()) as usize
}

fn pack(out: &mut Vec<u8>, values: &[u64], width: usize) {
    if width.is_multiple_of(8) {
        let step = width / 8;
        for &v in values {
            for k in (0..step).rev() {
                out.push((v >> (8 * k)) as u8);
            }
        }
        return;
    }
    let mut acc = 0u128;
    let mut have = 0usize;
    for &v in values {
        acc = (acc << width) | v as u128;
        have += width;
        while have >= 8 {
            have -= 8;
            out.push((acc >> have) as u8);
        }
        acc &= (1u128 << have) - 1;
    }
    if have > 0 {
        out.push((acc << (8 - have)) as u8);
    }
}

fn header(kind: u8, code: u8, length: usize, out: &mut Vec<u8>) {
    let n = length - 1;
    out.push(kind << 6 | code << 1 | (n >> 8) as u8);
    out.push((n & 255) as u8);
}

fn encode_v2(values: &[i64], signed: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let n = values.len();
    let as_unsigned = |v: i64| -> u64 {
        if signed {
            zig(v)
        } else {
            v as u64
        }
    };
    let mut i = 0usize;
    while i < n {
        // a run of equal values
        let mut run = 1usize;
        while i + run < n && values[i + run] == values[i] && run < 512 {
            run += 1;
        }
        if run >= 3 {
            let u = as_unsigned(values[i]);
            if run <= 10 {
                let w = bits_needed(u).div_ceil(8).max(1);
                out.push(((w - 1) as u8) << 3 | (run - 3) as u8);
                for k in (0..w).rev() {
                    out.push((u >> (8 * k)) as u8);
                }
            } else {
                header(3, 0, run, &mut out);
                push_varint(&mut out, as_unsigned(values[i]));
                push_varint(&mut out, 0);
            }
            i += run;
            continue;
        }
        // an arithmetic progression of at least three values
        if i + 2 < n {
            let d = values[i + 1] as i128 - values[i] as i128;
            if d != 0
                && values[i + 2] as i128 - values[i + 1] as i128 == d
                && d >= i64::MIN as i128
                && d <= i64::MAX as i128
            {
                let mut len = 3usize;
                while i + len < n
                    && len < 512
                    && values[i + len] as i128 - values[i + len - 1] as i128 == d
                {
                    len += 1;
                }
                header(3, 0, len, &mut out);
                push_varint(&mut out, as_unsigned(values[i]));
                push_varint(&mut out, zig(d as i64));
                i += len;
                continue;
            }
        }
        // literals up to the next run or progression
        let mut len = 1usize;
        while i + len < n && len < 512 {
            let j = i + len;
            if j + 2 < n && values[j] == values[j + 1] && values[j + 1] == values[j + 2] {
                break;
            }
            if j + 2 < n {
                let d = values[j + 1] as i128 - values[j] as i128;
                if d != 0 && values[j + 2] as i128 - values[j + 1] as i128 == d {
                    break;
                }
            }
            len += 1;
        }
        let words: Vec<u64> = values[i..i + len].iter().map(|&v| as_unsigned(v)).collect();
        let top = words.iter().copied().max().unwrap_or(0);
        let width = closest_width(bits_needed(top));
        header(1, code_of(width), len, &mut out);
        pack(&mut out, &words, width);
        i += len;
    }
    out
}

/// `native_orc_rle_encode(values: Array[i64], mode: Int)`: run-length version 2 (`mode` bit 1 signed).
pub(crate) fn rle_encode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let values = i64_items(&operands[0], span)?;
    let mode = int_arg(&operands[1], span)?;
    if !budget.allocate(values.len().saturating_mul(2)) {
        return Err(invalid(
            "the encoded values need more memory than the allocation limit allows",
            span,
        ));
    }
    Ok(Value::Bytes(Shared::new(encode_v2(values, mode & 2 == 2))))
}

fn encode_bytes(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let n = data.len();
    let mut i = 0usize;
    let mut literal_start = 0usize;
    let flush = |out: &mut Vec<u8>, from: usize, to: usize| {
        let mut at = from;
        while at < to {
            let take = (to - at).min(128);
            out.push((256 - take) as u8);
            out.extend_from_slice(&data[at..at + take]);
            at += take;
        }
    };
    while i < n {
        let mut run = 1usize;
        while i + run < n && data[i + run] == data[i] && run < 130 {
            run += 1;
        }
        if run >= 3 {
            flush(&mut out, literal_start, i);
            out.push((run - 3) as u8);
            out.push(data[i]);
            i += run;
            literal_start = i;
        } else {
            i += 1;
        }
    }
    flush(&mut out, literal_start, n);
    out
}

/// `native_orc_byte_rle_encode(data: Bytes)`.
pub(crate) fn byte_rle_encode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    if !budget.allocate(data.len() + data.len() / 64 + 4) {
        return Err(invalid(
            "the encoded bytes need more memory than the allocation limit allows",
            span,
        ));
    }
    Ok(Value::Bytes(Shared::new(encode_bytes(data))))
}

/// `native_orc_bool_encode(flags: Array[bool])`: the flags packed most significant bit first, then byte run-length encoded.
pub(crate) fn bool_encode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let flags = bool_items(&operands[0], span)?;
    if !budget.allocate(flags.len() / 4 + 8) {
        return Err(invalid(
            "the encoded flags need more memory than the allocation limit allows",
            span,
        ));
    }
    let mut packed = vec![0u8; flags.len().div_ceil(8)];
    for (at, &flag) in flags.iter().enumerate() {
        if flag {
            packed[at / 8] |= 0x80 >> (at % 8);
        }
    }
    Ok(Value::Bytes(Shared::new(encode_bytes(&packed))))
}

fn f64_items(value: &Value, span: Span) -> Result<&[f64], RuntimeError> {
    let Value::Array(array) = value else {
        return Err(invalid("expected Array[f64]", span));
    };
    match &array.data {
        ArrayData::F64(items) => Ok(items),
        _ => Err(invalid("expected Array[f64]", span)),
    }
}

/// The values of a column that has missing entries, laid out over every row: each set flag takes the next value and an unset one
/// takes `zero`. `None` when the values are not as many as the set flags.
fn spread<T: Copy>(values: &[T], valid: &[bool], zero: T) -> Option<Vec<T>> {
    let present = valid.iter().filter(|&&flag| flag).count();
    if present != values.len() {
        return None;
    }
    let mut next = 0usize;
    let mut out = Vec::with_capacity(valid.len());
    for &flag in valid {
        if flag {
            out.push(values[next]);
            next += 1;
        } else {
            out.push(zero);
        }
    }
    Some(out)
}

fn spread_budget(rows: usize, budget: &Budget, span: Span) -> Result<(), RuntimeError> {
    if budget.allocate(rows.saturating_mul(8)) {
        Ok(())
    } else {
        Err(invalid(
            "the spread values need more memory than the allocation limit allows",
            span,
        ))
    }
}

fn spread_mismatch(values: usize, valid: &[bool]) -> Value {
    let present = valid.iter().filter(|&&flag| flag).count();
    refusal(
        FORMAT,
        format!("a column has {values} values for {present} present rows"),
    )
}

/// `native_orc_spread_i64(values: Array[i64], valid: Array[bool])`: the values laid out over the rows that are present; as many
/// values as set flags, or an `Err`.
pub(crate) fn spread_i64(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let values = i64_items(&operands[0], span)?;
    let valid = bool_items(&operands[1], span)?;
    spread_budget(valid.len(), budget, span)?;
    Ok(match spread(values, valid, 0) {
        Some(items) => ok_ints(items),
        None => spread_mismatch(values.len(), valid),
    })
}

/// `native_orc_spread_f64(values: Array[f64], valid: Array[bool])`: as `native_orc_spread_i64`, for floats.
pub(crate) fn spread_f64(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let values = f64_items(&operands[0], span)?;
    let valid = bool_items(&operands[1], span)?;
    spread_budget(valid.len(), budget, span)?;
    Ok(match spread(values, valid, 0.0) {
        Some(items) => Value::ResultOk(Box::new(Value::Array(Shared::new(ArrayValue::vector(
            ArrayData::F64(items),
        ))))),
        None => spread_mismatch(values.len(), valid),
    })
}

fn pow10(exp: u32) -> Option<i128> {
    10i128.checked_pow(exp)
}

/// `native_orc_decimals_decode(data: Bytes, scales: Array[i64], scale: Int, precision: Int)`: the zigzag varints of a decimal
/// column rescaled from each value's own scale to `scale` and checked against `precision`, as 16 little-endian two's-complement
/// bytes each.
pub(crate) fn decimals_decode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    let scales = i64_items(&operands[1], span)?;
    let scale = int_arg(&operands[2], span)?;
    let precision = int_arg(&operands[3], span)?;
    let count = scales.len();
    if count > data.len() {
        return Ok(refusal(
            FORMAT,
            format!(
                "a decimal stream of {} bytes cannot hold {count} values",
                data.len()
            ),
        ));
    }
    if !(0..=38).contains(&scale) || !(1..=38).contains(&precision) {
        return Ok(refusal(
            FORMAT,
            format!("a decimal of precision {precision} and scale {scale} is not supported"),
        ));
    }
    if !budget.allocate(count.saturating_mul(16)) {
        return Ok(refusal(
            LIMIT,
            "the decimals need more memory than the allocation limit allows",
        ));
    }
    let limit = pow10(precision as u32).unwrap_or(i128::MAX);
    let mut out: Vec<u8> = Vec::with_capacity(count * 16);
    let mut r = Reader { data, at: 0 };
    for (row, &own) in scales.iter().enumerate() {
        let mut value = 0u128;
        let mut shift = 0u32;
        loop {
            let b = match r.byte("a decimal stream (it ends before all its values)") {
                Ok(b) => b,
                Err(m) => return Ok(refusal(FORMAT, m)),
            };
            if shift >= 128 || (shift > 121 && (b & 0x7f) as u128 >> (128 - shift) != 0) {
                return Ok(refusal(
                    FORMAT,
                    format!("decimal value {row} has more than 127 bits"),
                ));
            }
            value |= ((b & 0x7f) as u128) << shift;
            shift += 7;
            if b < 0x80 {
                break;
            }
        }
        let mut v = ((value >> 1) as i128) ^ -((value & 1) as i128);
        if !(0..=76).contains(&own) {
            return Ok(refusal(
                FORMAT,
                format!("decimal value {row} has a scale of {own}"),
            ));
        }
        let own = own as i32;
        let target = scale as i32;
        if own < target {
            match pow10((target - own) as u32).and_then(|f| v.checked_mul(f)) {
                Some(x) => v = x,
                None => {
                    return Ok(refusal(
                        FORMAT,
                        format!("decimal value {row} has more than {precision} digits"),
                    ))
                }
            }
        } else if own > target {
            match pow10((own - target) as u32) {
                Some(f) if v % f == 0 => v /= f,
                _ => {
                    return Ok(refusal(
                        "E_ORC_DECIMAL",
                        format!("decimal value {row} has more than {scale} digits after the point"),
                    ))
                }
            }
        }
        if v <= -limit || v >= limit {
            return Ok(refusal(
                "E_ORC_DECIMAL",
                format!("decimal value {row} has more than {precision} digits"),
            ));
        }
        out.extend_from_slice(&v.to_le_bytes());
    }
    Ok(ok_bytes(out))
}

/// `native_orc_decimals_encode(data: Bytes)`: 16-byte little-endian two's-complement decimals as zigzag varints.
pub(crate) fn decimals_encode(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    if !data.len().is_multiple_of(16) {
        return Ok(refusal(
            FORMAT,
            "decimal bytes are not a whole number of values",
        ));
    }
    if !budget.allocate(data.len() + 16) {
        return Ok(refusal(
            LIMIT,
            "the decimals need more memory than the allocation limit allows",
        ));
    }
    let mut out: Vec<u8> = Vec::with_capacity(data.len() / 2 + 16);
    for chunk in data.chunks_exact(16) {
        let mut raw = [0u8; 16];
        raw.copy_from_slice(chunk);
        let v = i128::from_le_bytes(raw);
        let mut u = ((v << 1) ^ (v >> 127)) as u128;
        while u >= 0x80 {
            out.push((u & 0x7f) as u8 | 0x80);
            u >>= 7;
        }
        out.push(u as u8);
    }
    Ok(ok_bytes(out))
}

const BLOOM_SEED: u64 = 104729;

fn rotl(x: u64, r: u32) -> u64 {
    x.rotate_left(r)
}

fn fmix64(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51afd7ed558ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ceb9fe1a85ec53);
    k ^= k >> 33;
    k
}

/// ORC's 64-bit Murmur3 (`org.apache.orc.util.Murmur3.hash64`) with its default seed.
fn murmur64(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c37b91114253d5;
    const C2: u64 = 0x4cf5ad432745937f;
    let mut hash = BLOOM_SEED;
    let mut blocks = data.chunks_exact(8);
    for block in blocks.by_ref() {
        let mut k = u64::from_le_bytes(block.try_into().expect("eight bytes"));
        k = k.wrapping_mul(C1);
        k = rotl(k, 31);
        k = k.wrapping_mul(C2);
        hash ^= k;
        hash = rotl(hash, 27).wrapping_mul(5).wrapping_add(0x52dce729);
    }
    let tail = blocks.remainder();
    if !tail.is_empty() {
        let mut k = 0u64;
        for (at, &b) in tail.iter().enumerate() {
            k |= (b as u64) << (8 * at);
        }
        k = k.wrapping_mul(C1);
        k = rotl(k, 31);
        k = k.wrapping_mul(C2);
        hash ^= k;
    }
    hash ^= data.len() as u64;
    fmix64(hash)
}

/// The hash of a `long` as the bloom filters of ORC take it (Thomas Wang's 64-bit mix).
fn long_hash(value: i64) -> u64 {
    let mut key = value as u64;
    key = (!key).wrapping_add(key << 21);
    key ^= ((key as i64) >> 24) as u64;
    key = key.wrapping_add(key << 3).wrapping_add(key << 8);
    key ^= ((key as i64) >> 14) as u64;
    key = key.wrapping_add(key << 2).wrapping_add(key << 4);
    key ^= ((key as i64) >> 28) as u64;
    key = key.wrapping_add(key << 31);
    key
}

fn bloom_add(bits: &mut [u64], hash: u64, hashes: i32, num_bits: i32) {
    let hash1 = hash as i32;
    let hash2 = (hash >> 32) as i32;
    for i in 1..=hashes {
        let mut combined = hash1.wrapping_add(i.wrapping_mul(hash2));
        if combined < 0 {
            combined = !combined;
        }
        let at = (combined % num_bits) as usize;
        bits[at >> 6] |= 1u64 << (at & 63);
    }
}

/// `native_orc_bloom_build(mode: Int, ints: Array[i64], data: Bytes, offsets: Array[i64], bits: Int, hashes: Int)`: the bit
/// set (8 bytes for each 64 bits, little-endian) of an ORC bloom filter holding the values: `mode` 0 the integers
/// (and the bits of doubles), 1 the byte strings `data[offsets[i]..offsets[i + 1]]`.
pub(crate) fn bloom_build(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let mode = int_arg(&operands[0], span)?;
    let ints = i64_items(&operands[1], span)?;
    let data = bytes_arg(&operands[2], span)?;
    let offsets = i64_items(&operands[3], span)?;
    let bits = int_arg(&operands[4], span)?;
    let hashes = int_arg(&operands[5], span)?;
    if bits < 64 || bits > i32::MAX as i64 - 63 || bits % 64 != 0 {
        return Ok(refusal(
            FORMAT,
            "a bloom filter has a multiple of 64 bits, from 64 up to 2147483584 (the size asked for is outside that)",
        ));
    }
    if !(1..=64).contains(&hashes) {
        return Ok(refusal(FORMAT, "a bloom filter has 1 to 64 hash functions"));
    }
    if !budget.allocate((bits / 8) as usize) {
        return Ok(refusal(
            LIMIT,
            "the bloom filter needs more memory than the allocation limit allows",
        ));
    }
    let mut set = vec![0u64; (bits / 64) as usize];
    match mode {
        0 => {
            for &v in ints {
                bloom_add(&mut set, long_hash(v), hashes as i32, bits as i32);
            }
        }
        1 => {
            if offsets.windows(2).any(|w| w[0] > w[1])
                || offsets
                    .iter()
                    .any(|&o| o < 0 || o as u64 > data.len() as u64)
            {
                return Ok(refusal(
                    FORMAT,
                    "bloom filter offsets lie outside the bytes",
                ));
            }
            for w in offsets.windows(2) {
                let piece = &data[w[0] as usize..w[1] as usize];
                bloom_add(&mut set, murmur64(piece), hashes as i32, bits as i32);
            }
        }
        _ => {
            return Ok(refusal(
                FORMAT,
                "a bloom filter takes integers or byte strings",
            ))
        }
    }
    let mut out = Vec::with_capacity(set.len() * 8);
    for word in set {
        out.extend_from_slice(&word.to_le_bytes());
    }
    Ok(ok_bytes(out))
}

fn decimal_text(value: i128, scale: i64) -> String {
    let negative = value < 0;
    let mut digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if scale <= 0 {
        out.push_str(&digits);
        for _ in 0..(-scale) {
            out.push('0');
        }
        return out;
    }
    let scale = scale as usize;
    while digits.len() <= scale {
        digits.insert(0, '0');
    }
    out.push_str(&digits[..digits.len() - scale]);
    out.push('.');
    out.push_str(&digits[digits.len() - scale..]);
    out
}

/// `native_orc_decimals_range(data: Bytes, scale: Int)`: the smallest and the largest of the 16-byte little-endian
/// two's-complement decimals in `data`, as their texts with `scale` digits after the point, joined by a line feed.
pub(crate) fn decimals_range(
    operands: &[Value],
    _budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let data = bytes_arg(&operands[0], span)?;
    let scale = int_arg(&operands[1], span)?;
    if data.is_empty() || data.len() % 16 != 0 || !(-1000..=1000).contains(&scale) {
        return Ok(refusal(
            "E_ORC_DECIMAL",
            "decimals come as whole 16-byte values with a scale between -1000 and 1000",
        ));
    }
    let mut low = i128::MAX;
    let mut high = i128::MIN;
    for chunk in data.chunks_exact(16) {
        let v = i128::from_le_bytes(chunk.try_into().expect("sixteen bytes"));
        low = low.min(v);
        high = high.max(v);
    }
    let text = format!(
        "{}\n{}",
        decimal_text(low, scale),
        decimal_text(high, scale)
    );
    Ok(ok_bytes(text.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn sample(state: &mut u64, rows: usize) -> Vec<i64> {
        let mut out = Vec::new();
        while out.len() < rows {
            let kind = next(state) % 6;
            let run = (next(state) % 40) as usize + 1;
            let base = match next(state) % 4 {
                0 => (next(state) % 100) as i64,
                1 => next(state) as i64,
                2 => -((next(state) % 100_000) as i64),
                _ => i64::MIN + (next(state) % 3) as i64,
            };
            for k in 0..run {
                out.push(match kind {
                    0 => base,
                    1 => base.wrapping_add(k as i64 * 3),
                    2 => base.wrapping_sub(k as i64),
                    3 => next(state) as i64,
                    4 => (next(state) % 1000) as i64,
                    _ => base ^ (next(state) % 7) as i64,
                });
            }
        }
        out.truncate(rows);
        out
    }

    #[test]
    fn integers_round_trip_signed_and_unsigned() {
        let mut state = 0x9e3779b97f4a7c15u64;
        for round in 0..300 {
            let values = sample(&mut state, 1 + round * 7);
            let encoded = encode_v2(&values, true);
            assert_eq!(decode_v2(&encoded, values.len(), true).unwrap(), values);
            let positive: Vec<i64> = values.iter().map(|v| v & i64::MAX).collect();
            let encoded = encode_v2(&positive, false);
            assert_eq!(
                decode_v2(&encoded, positive.len(), false).unwrap(),
                positive
            );
        }
    }

    #[test]
    fn bytes_round_trip() {
        let mut state = 12345u64;
        for round in 0..200 {
            let data: Vec<u8> = sample(&mut state, round * 5 + 1)
                .iter()
                .map(|v| (*v & 0x7) as u8)
                .collect();
            let encoded = encode_bytes(&data);
            let mut r = Reader {
                data: &encoded,
                at: 0,
            };
            let mut out = Vec::new();
            while out.len() < data.len() {
                let c = r.byte("x").unwrap();
                if c < 128 {
                    let v = r.byte("x").unwrap();
                    out.extend(std::iter::repeat_n(v, c as usize + 3));
                } else {
                    out.extend_from_slice(r.slice(256 - c as usize, "x").unwrap());
                }
            }
            assert_eq!(out, data);
        }
    }

    #[test]
    fn version_one_runs() {
        // a run of 4 sevens with delta 0, then literals 1 and 2
        let stream = [1u8, 0, 14, 254, 2, 4];
        assert_eq!(decode_v1(&stream, 6, true).unwrap(), vec![7, 7, 7, 7, 1, 2]);
    }

    #[test]
    fn damaged_streams_are_refused_not_fatal() {
        let mut state = 99u64;
        let values = sample(&mut state, 500);
        let good = encode_v2(&values, true);
        for cut in 0..good.len() {
            let _ = decode_v2(&good[..cut], values.len(), true);
            let _ = decode_v1(&good[..cut], values.len(), true);
        }
        for _ in 0..2000 {
            let mut bad = good.clone();
            for _ in 0..3 {
                let at = (next(&mut state) as usize) % bad.len();
                bad[at] = next(&mut state) as u8;
            }
            let _ = decode_v2(&bad, values.len(), true);
            let _ = decode_v1(&bad, values.len(), false);
        }
        // a short-repeat run of five values cannot give ten
        assert!(decode_v2(&[0x0a, 0x27, 0x10], 10, true).is_err());
        assert_eq!(
            decode_v2(&[0x0a, 0x27, 0x10], 5, true).unwrap(),
            vec![5000; 5]
        );
    }

    #[test]
    fn bloom_hashes_match_the_independent_python_implementation() {
        // The values come from verify_orc_bloom.py, which agrees with the bloom filters pyorc writes.
        assert_eq!(murmur64(b"abc"), 14370731444029792462);
        assert_eq!(murmur64(b""), 8404154273843829576);
        assert_eq!(murmur64(b"abcdefghijk"), 1711350963320671459);
        assert_eq!(long_hash(1), 6614235796240398542);
        assert_eq!(long_hash(-5), 14624583751731636933);
        assert_eq!(long_hash(1 << 62), 2192665876042806619);
    }

    #[test]
    fn decimal_texts_have_their_scale() {
        assert_eq!(decimal_text(15, 2), "0.15");
        assert_eq!(decimal_text(-123456, 3), "-123.456");
        assert_eq!(decimal_text(7, 0), "7");
        assert_eq!(decimal_text(7, -2), "700");
        assert_eq!(decimal_text(0, 3), "0.000");
    }
}
