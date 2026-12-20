//! The two SAS data set kernels of `Op::Frames` (Frames codes 27 and 28, artifact format 115): the walk over a
//! `.sas7bdat` file's pages and the expansion of its compressed rows (SASYZCRL run-length and SASYZCR2 Ross Data
//! Compression). The rules of the format that are not speed-critical stay in the frames package.
//!
//! Both take untrusted numbers: every page, pointer, offset and length is checked against the bytes there before
//! anything is allocated, a copy never reaches outside its row, and the result is charged to the allocation budget.

use guion_model::{ArrayData, ArrayValue, RuntimeError, Shared, Span, Value};

use crate::{charge_allocation, Budget};

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

fn refusal(code: &str, message: impl Into<String>) -> Value {
    Value::ResultErr(Box::new(crate::entropy_error_value(code, message.into())))
}

fn int_arg(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        Value::Int(n) => n
            .to_i64()
            .ok_or_else(|| invalid("the integer is out of range", span)),
        _ => Err(invalid("expected Int", span)),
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

/// Expands one compressed row into `out` (which is cleared first), exactly `row_length` bytes or an error.
fn expand_row(src: &[u8], row_length: usize, how: i64, out: &mut Vec<u8>) -> Result<(), String> {
    out.clear();
    let n = src.len();
    let mut ip = 0usize;
    if how == 1 {
        while ip < n {
            let head = src[ip];
            ip += 1;
            let command = head >> 4;
            let length = (head & 15) as usize;
            let need = |ip: usize, count: usize| -> Result<(), String> {
                if ip + count > n {
                    Err("a compressed row ends in the middle of a command".to_owned())
                } else {
                    Ok(())
                }
            };
            let (mut copy, mut repeat, mut fill) = (0usize, 0usize, 0u8);
            match command {
                0 | 1 => {
                    need(ip, 1)?;
                    copy =
                        src[ip] as usize + 64 + length * 256 + if command == 1 { 4096 } else { 0 };
                    ip += 1;
                }
                2 => copy = length + 96,
                3 => return Err("a compressed row has the unused command 3".to_owned()),
                4 => {
                    need(ip, 2)?;
                    repeat = src[ip] as usize + 18 + length * 256;
                    fill = src[ip + 1];
                    ip += 2;
                }
                5..=7 => {
                    need(ip, 1)?;
                    repeat = src[ip] as usize + 17 + length * 256;
                    fill = match command {
                        5 => b'@',
                        6 => b' ',
                        _ => 0,
                    };
                    ip += 1;
                }
                8 => copy = length + 1,
                9 => copy = length + 17,
                10 => copy = length + 33,
                11 => copy = length + 49,
                12 => {
                    need(ip, 1)?;
                    repeat = length + 3;
                    fill = src[ip];
                    ip += 1;
                }
                _ => {
                    repeat = length + 2;
                    fill = match command {
                        13 => b'@',
                        14 => b' ',
                        _ => 0,
                    };
                }
            }
            if copy > 0 {
                need(ip, copy)?;
                if out.len() + copy > row_length {
                    return Err("a compressed row expands to more than a row".to_owned());
                }
                out.extend_from_slice(&src[ip..ip + copy]);
                ip += copy;
            }
            if repeat > 0 {
                if out.len() + repeat > row_length {
                    return Err("a compressed row expands to more than a row".to_owned());
                }
                out.resize(out.len() + repeat, fill);
            }
        }
    } else {
        let (mut bits, mut mask) = (0u32, 0u32);
        while ip < n {
            mask >>= 1;
            if mask == 0 {
                if ip + 2 > n {
                    return Err("a compressed row ends in the middle of a control word".to_owned());
                }
                bits = ((src[ip] as u32) << 8) | src[ip + 1] as u32;
                ip += 2;
                mask = 0x8000;
                if ip >= n {
                    break;
                }
            }
            if bits & mask == 0 {
                if out.len() >= row_length {
                    return Err("a compressed row expands to more than a row".to_owned());
                }
                out.push(src[ip]);
                ip += 1;
                continue;
            }
            let head = src[ip];
            ip += 1;
            let command = head >> 4;
            let count = (head & 15) as usize;
            let need = |ip: usize, c: usize| -> Result<(), String> {
                if ip + c > n {
                    Err("a compressed row ends in the middle of a command".to_owned())
                } else {
                    Ok(())
                }
            };
            match command {
                0 | 1 => {
                    let (repeat, fill) = if command == 0 {
                        need(ip, 1)?;
                        let r = (count + 3, src[ip]);
                        ip += 1;
                        r
                    } else {
                        need(ip, 2)?;
                        let r = (count + src[ip] as usize * 16 + 19, src[ip + 1]);
                        ip += 2;
                        r
                    };
                    if out.len() + repeat > row_length {
                        return Err("a compressed row expands to more than a row".to_owned());
                    }
                    out.resize(out.len() + repeat, fill);
                }
                _ => {
                    let (back, length) = if command == 2 {
                        need(ip, 2)?;
                        let r = (count + 3 + src[ip] as usize * 16, src[ip + 1] as usize + 16);
                        ip += 2;
                        r
                    } else {
                        need(ip, 1)?;
                        let r = (count + 3 + src[ip] as usize * 16, command as usize);
                        ip += 1;
                        r
                    };
                    if back > out.len() {
                        return Err("a compressed row copies from before its start".to_owned());
                    }
                    if out.len() + length > row_length {
                        return Err("a compressed row expands to more than a row".to_owned());
                    }
                    for _ in 0..length {
                        let byte = out[out.len() - back];
                        out.push(byte);
                    }
                }
            }
        }
    }
    if out.len() != row_length {
        return Err(format!(
            "a compressed row expands to {} bytes, not the {row_length} of a row",
            out.len()
        ));
    }
    Ok(())
}

/// The rows held in data subheaders: subheader `i` is `sls[i]` bytes at `ats[i]`; one as long as a row is the row.
pub(crate) fn expand_rows(
    data: &[u8],
    ats: &[i64],
    sls: &[i64],
    row_length: usize,
    how: i64,
) -> Result<Vec<u8>, String> {
    if ats.len() != sls.len() {
        return Err("the places and lengths of the rows are not the same number".to_owned());
    }
    if how != 1 && how != 2 {
        return Err(format!("the compression {how} is not 1 (RLE) or 2 (RDC)"));
    }
    for (&at, &len) in ats.iter().zip(sls) {
        if at < 0 || len < 0 || (at as u64).saturating_add(len as u64) > data.len() as u64 {
            return Err("a row lies outside the bytes".to_owned());
        }
    }
    let total = row_length
        .checked_mul(ats.len())
        .ok_or_else(|| "the rows are too many".to_owned())?;
    let mut out = Vec::with_capacity(total);
    let mut row = Vec::with_capacity(row_length);
    for (&at, &len) in ats.iter().zip(sls) {
        let src = &data[at as usize..at as usize + len as usize];
        if src.len() == row_length {
            out.extend_from_slice(src);
        } else {
            expand_row(src, row_length, how, &mut row)?;
            out.extend_from_slice(&row);
        }
    }
    Ok(out)
}

/// `native_sas_expand(data, ats, sls, row_length, how) -> Result[Bytes, StdError]`.
pub(crate) fn sas_expand(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let ats = i64_items(&operands[1], span)?;
    let sls = i64_items(&operands[2], span)?;
    let row_length = int_arg(&operands[3], span)?;
    let how = int_arg(&operands[4], span)?;
    if row_length < 0 {
        return Ok(refusal("E_SAS_ROW", "the row length is negative"));
    }
    let total = (row_length as u64).saturating_mul(ats.len() as u64);
    if total > usize::MAX as u64 / 2 || charge_allocation(budget, total as usize, span).is_err() {
        return Ok(refusal(
            "E_BYTES_LIMIT",
            "the rows need more memory than the allocation limit allows",
        ));
    }
    let result = expand_rows(data, ats, sls, row_length as usize, how);
    budget.refund_allocation(total as usize);
    match result {
        Ok(out) => {
            charge_allocation(budget, out.len(), span)?;
            Ok(Value::ResultOk(Box::new(Value::Bytes(Shared::new(out)))))
        }
        Err(message) => Ok(refusal("E_SAS_ROW", message)),
    }
}

fn uint(data: &[u8], at: usize, n: usize, little: bool) -> Option<u64> {
    let piece = data.get(at..at.checked_add(n)?)?;
    let mut v = 0u64;
    for k in 0..n {
        let b = if little { piece[n - 1 - k] } else { piece[k] } as u64;
        v = v.checked_mul(256)?.checked_add(b)?;
    }
    Some(v)
}

/// Which kind of subheader a signature stands for: 0 row size, 1 column size, 2 counts, 3 column text, 4 names,
/// 5 attributes, 6 formats and labels, 7 column list; -1 when it is none of them.
fn signature(a: u32, b: u32, wide: bool) -> i64 {
    if !wide {
        return match a {
            0xF7F7F7F7 => 0,
            0xF6F6F6F6 => 1,
            0x00FCFFFF | 0xFFFFFC00 => 2,
            0xFDFFFFFF | 0xFFFFFFFD => 3,
            0xFFFFFFFF => 4,
            0xFCFFFFFF | 0xFFFFFFFC => 5,
            0xFEFBFFFF | 0xFFFFFBFE => 6,
            0xFEFFFFFF | 0xFFFFFFFE => 7,
            _ => -1,
        };
    }
    match (a, b) {
        (0xF7F7F7F7, 0) | (0, 0xF7F7F7F7) | (0xF7F7F7F7, 0xFEFBFFFF) => 0,
        (0xF6F6F6F6, 0) | (0, 0xF6F6F6F6) | (0xF6F6F6F6, 0xFEFBFFFF) => 1,
        (0xFFFFFC00, 0xFFFFFFFF) | (0xFFFFFFFF, 0x00FCFFFF) => 2,
        (0xFFFFFFFD, 0xFFFFFFFF) | (0xFFFFFFFF, 0xFDFFFFFF) => 3,
        (0xFFFFFFFF, 0xFFFFFFFF) => 4,
        (0xFFFFFFFC, 0xFFFFFFFF) | (0xFFFFFFFF, 0xFCFFFFFF) => 5,
        (0xFFFFFBFE, 0xFFFFFFFF) | (0xFFFFFFFF, 0xFEFBFFFF) => 6,
        (0xFFFFFFFE, 0xFFFFFFFF) | (0xFFFFFFFF, 0xFEFFFFFF) => 7,
        _ => -1,
    }
}

/// Parameters of the page walk.
pub(crate) struct Layout {
    pub header: usize,
    pub page: usize,
    pub bit_offset: usize,
    pub int_len: usize,
    pub ptr_len: usize,
    pub little: bool,
    pub wide: bool,
}

/// Walks every whole page after the header. For each page the result has five numbers (the page's type word, its block
/// count, its subheader count, how many metadata subheaders and how many data subheaders it has); after those for
/// every page come, page after page, the metadata subheaders (place in the file, length, kind: 0..7, three numbers each)
/// and then the places of the data subheaders of that page and then their lengths. Only pages of the metadata, mixed and AMD types (and 0x4000) are read for
/// subheaders. A subheader of length 0 or marked truncated is skipped; one that is neither of a known kind nor a row of
/// data (a compression of 0 or 4 and type 1) is an error, as is one outside its page.
pub(crate) fn scan_pages(data: &[u8], layout: &Layout) -> Result<Vec<i64>, String> {
    let Layout {
        header,
        page,
        bit_offset,
        int_len,
        ptr_len,
        little,
        wide,
    } = *layout;
    if page == 0 || header > data.len() {
        return Err("the header or page size is not usable".to_owned());
    }
    let pages = (data.len() - header) / page;
    let mut heads: Vec<i64> = Vec::with_capacity(pages.saturating_mul(5));
    let mut body: Vec<i64> = Vec::new();
    for p in 0..pages {
        let start = header + p * page;
        let raw = uint(data, start + bit_offset, 2, little).unwrap_or(0);
        let blocks = uint(data, start + bit_offset + 2, 2, little).unwrap_or(0);
        let subs = uint(data, start + bit_offset + 4, 2, little).unwrap_or(0);
        let kind = raw - raw % 256;
        let mut metas: Vec<i64> = Vec::new();
        let mut data_at: Vec<i64> = Vec::new();
        let mut data_sl: Vec<i64> = Vec::new();
        let (mut meta_n, mut data_n) = (0i64, 0i64);
        if matches!(kind, 0 | 0x4000 | 0x400 | 0x200) {
            if bit_offset as u64 + 8 + subs * ptr_len as u64 > page as u64 {
                return Err(format!(
                    "a page says it has {subs} subheaders, more than fit in it"
                ));
            }
            for i in 0..subs as usize {
                let ptr = start + bit_offset + 8 + i * ptr_len;
                let so = uint(data, ptr, int_len, little);
                let sl = uint(data, ptr + int_len, int_len, little);
                let comp = uint(data, ptr + 2 * int_len, 1, little);
                let styp = uint(data, ptr + 2 * int_len + 1, 1, little);
                let (Some(so), Some(sl), Some(comp), Some(styp)) = (so, sl, comp, styp) else {
                    return Err("a subheader pointer is outside the file".to_owned());
                };
                if sl == 0 || comp == 1 {
                    continue;
                }
                if so.checked_add(sl).is_none_or(|end| end > page as u64) {
                    return Err("a subheader lies outside its page".to_owned());
                }
                let at = start + so as usize;
                let a = uint(data, at, 4, true).unwrap_or(0) as u32;
                let b = uint(data, at + 4, 4, true).unwrap_or(0) as u32;
                let idx = signature(a, b, wide);
                if idx < 0 {
                    if (comp == 4 || comp == 0) && styp == 1 {
                        data_at.push(at as i64);
                        data_sl.push(sl as i64);
                        data_n += 1;
                        continue;
                    }
                    return Err("a subheader has a signature this reader does not know".to_owned());
                }
                metas.push(at as i64);
                metas.push(sl as i64);
                metas.push(idx);
                meta_n += 1;
            }
        }
        heads.extend_from_slice(&[raw as i64, blocks as i64, subs as i64, meta_n, data_n]);
        body.extend_from_slice(&metas);
        body.extend_from_slice(&data_at);
        body.extend_from_slice(&data_sl);
    }
    heads.extend_from_slice(&body);
    Ok(heads)
}

/// `native_sas_pages(data, header_length, page_length, bit_offset, int_len, ptr_len, flags) -> Result[Array[i64], StdError]`
/// (`flags` bit 0: little-endian, bit 1: 64-bit file).
pub(crate) fn sas_pages(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let mut numbers = [0i64; 6];
    for (slot, value) in numbers.iter_mut().zip(&operands[1..]) {
        *slot = int_arg(value, span)?;
    }
    let [header, page, bit_offset, int_len, ptr_len, flags] = numbers;
    if header < 0
        || page < 8
        || bit_offset < 0
        || !(int_len == 4 || int_len == 8)
        || ptr_len < 1
        || bit_offset > page
        || ptr_len > page
    {
        return Ok(refusal("E_SAS_PAGE", "a page layout number is not usable"));
    }
    let layout = Layout {
        header: header as usize,
        page: page as usize,
        bit_offset: bit_offset as usize,
        int_len: int_len as usize,
        ptr_len: ptr_len as usize,
        little: flags & 1 == 1,
        wide: flags & 2 == 2,
    };
    // At most the pages' five numbers and one pointer's worth for every ptr_len bytes of the file.
    let bound = (data.len() / layout.page + 1) * 5 + (data.len() / layout.ptr_len + 1) * 3;
    charge_allocation(budget, bound.saturating_mul(8), span)?;
    let result = scan_pages(data, &layout);
    budget.refund_allocation(bound.saturating_mul(8));
    match result {
        Ok(items) => {
            charge_allocation(budget, items.len() * 8, span)?;
            Ok(Value::ResultOk(Box::new(Value::Array(Shared::new(
                ArrayValue::vector(ArrayData::I64(items)),
            )))))
        }
        Err(message) => Ok(refusal("E_SAS_PAGE", message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rle_row() -> Vec<u8> {
        // 0x84 copies 5 bytes, 0xC2 + b repeats b 5 times, 0xE3 is 5 blanks
        let mut v = vec![0x84, 1, 2, 3, 4, 5, 0xC2, 9, 0xE3];
        v.shrink_to_fit();
        v
    }

    #[test]
    fn rle_expands() {
        let mut out = Vec::new();
        expand_row(&rle_row(), 15, 1, &mut out).unwrap();
        assert_eq!(&out[..5], &[1, 2, 3, 4, 5]);
        assert_eq!(&out[5..10], &[9; 5]);
        assert_eq!(&out[10..], &[b' '; 5]);
    }

    #[test]
    fn rdc_expands_a_back_reference() {
        let mut out = Vec::new();
        // three literals, then a short pattern of 4 bytes from 3 back (control word 0b0001...)
        expand_row(&[0x10, 0x00, b'a', b'b', b'c', 0x40, 0x00], 7, 2, &mut out).unwrap();
        assert_eq!(out, b"abcabca");
        // a run: 3 + 5 copies of 'x' (command 0, count 5)
        expand_row(&[0x80, 0x00, 0x05, b'x'], 8, 2, &mut out).unwrap();
        assert_eq!(out, b"xxxxxxxx");
        // two literals and then a copy from 3 back reaches before the row's start
        assert!(expand_row(&[0x20, 0x00, b'a', b'b', 0x40, 0x00], 6, 2, &mut out).is_err());
    }

    #[test]
    fn refuses_a_copy_outside_the_row() {
        let mut out = Vec::new();
        // a copy of 5 with a row of 3
        assert!(expand_row(&[0x84, 1, 2, 3, 4, 5], 3, 1, &mut out).is_err());
        // a copy that runs past the source
        assert!(expand_row(&[0x84, 1, 2], 5, 1, &mut out).is_err());
        // not enough output
        assert!(expand_row(&[0x80, 1], 5, 1, &mut out).is_err());
    }

    /// A small linear congruential generator, so the random inputs are the same each run.
    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 33
    }

    #[test]
    fn random_rows_never_panic_or_overrun() {
        let mut seed = 42u64;
        for round in 0..20000 {
            let len = (next(&mut seed) % 64) as usize;
            let src: Vec<u8> = (0..len).map(|_| next(&mut seed) as u8).collect();
            let row_length = (next(&mut seed) % 80) as usize;
            let how = 1 + (round % 2) as i64;
            let mut out = Vec::new();
            if expand_row(&src, row_length, how, &mut out).is_ok() {
                assert_eq!(out.len(), row_length);
            }
            assert!(out.len() <= row_length);
        }
    }

    #[test]
    fn random_rows_in_random_places_are_checked() {
        let mut seed = 7u64;
        let data: Vec<u8> = (0..512).map(|_| next(&mut seed) as u8).collect();
        for _ in 0..5000 {
            let n = (next(&mut seed) % 5) as usize;
            let ats: Vec<i64> = (0..n)
                .map(|_| (next(&mut seed) % 700) as i64 - 20)
                .collect();
            let sls: Vec<i64> = (0..n).map(|_| (next(&mut seed) % 100) as i64 - 5).collect();
            let rl = (next(&mut seed) % 60) as usize;
            let how = (next(&mut seed) % 4) as i64;
            if let Ok(out) = expand_rows(&data, &ats, &sls, rl, how) {
                assert_eq!(out.len(), rl * n);
            }
        }
    }

    #[test]
    fn random_files_never_panic_in_the_page_walk() {
        let mut seed = 99u64;
        for round in 0..3000 {
            let len = (next(&mut seed) % 600) as usize;
            let mut data: Vec<u8> = (0..len).map(|_| next(&mut seed) as u8).collect();
            // plant plausible page words so the walk goes deeper than the first check
            if round % 2 == 0 && data.len() > 40 {
                data[16] = 0;
                data[17] = 0;
                data[20] = (next(&mut seed) % 6) as u8;
                data[21] = 0;
            }
            let layout = Layout {
                header: (next(&mut seed) % 64) as usize,
                page: 8 + (next(&mut seed) % 120) as usize,
                bit_offset: (next(&mut seed) % 20) as usize,
                int_len: if round % 3 == 0 { 8 } else { 4 },
                ptr_len: 1 + (next(&mut seed) % 24) as usize,
                little: round % 2 == 0,
                wide: round % 3 == 0,
            };
            if let Ok(items) = scan_pages(&data, &layout) {
                let pages = items
                    .len()
                    .min((data.len().saturating_sub(layout.header)) / layout.page * 5);
                assert!(pages <= items.len());
            }
        }
    }

    #[test]
    fn a_pointer_outside_its_page_is_an_error() {
        // one 64-byte page, 32-bit layout: page type 0 at 16, 1 subheader at 20, pointer at 24: offset 60, length 20
        let mut data = vec![0u8; 8 + 64];
        let page = 8;
        data[page + 20] = 1;
        data[page + 24] = 60;
        data[page + 28] = 20;
        let layout = Layout {
            header: 8,
            page: 64,
            bit_offset: 16,
            int_len: 4,
            ptr_len: 12,
            little: true,
            wide: false,
        };
        assert!(scan_pages(&data, &layout).is_err());
    }
}
