//! The two compression kernels of the HDF5 reader (Frames codes 36 and 37, artifact format 116): LZO1X, which PyTables
//! writes as HDF5 filter 305, and Blosc (filters 32001 and 32026: a Blosc 1 chunk, or the Blosc 2 frame that PyTables
//! stores), with its codecs (BloscLZ, LZ4, zlib, Zstandard) and its byte and bit shuffles. The rules of the file format
//! stay in the frames package; these are the loops that are too slow to run one byte at a time.
//!
//! The input is untrusted: every length, offset and distance is checked against the bytes there before it is used, a
//! result is never longer than the size the caller says it must be, and that size is charged to the allocation budget.

use guion_model::{RuntimeError, Shared, Span, Value};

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

const SHORT: &str = "the compressed data ends early";

fn at(src: &[u8], i: usize) -> Result<u8, String> {
    src.get(i).copied().ok_or_else(|| SHORT.to_owned())
}

/// Copies `len` bytes from `dist` bytes back in `out`, which may overlap what it is writing.
fn copy_back(out: &mut Vec<u8>, dist: usize, len: usize, limit: usize) -> Result<(), String> {
    if dist == 0 || dist > out.len() {
        return Err("a match points before the start of the output".to_owned());
    }
    if out.len().saturating_add(len) > limit {
        return Err("the data is longer than its stated size".to_owned());
    }
    let start = out.len() - dist;
    if dist >= len {
        out.extend_from_within(start..start + len);
    } else {
        for k in 0..len {
            let byte = out[start + k];
            out.push(byte);
        }
    }
    Ok(())
}

fn copy_literals(
    out: &mut Vec<u8>,
    src: &[u8],
    ip: &mut usize,
    count: usize,
    limit: usize,
) -> Result<(), String> {
    let end = ip.checked_add(count).ok_or_else(|| SHORT.to_owned())?;
    let piece = src.get(*ip..end).ok_or_else(|| SHORT.to_owned())?;
    if out.len().saturating_add(count) > limit {
        return Err("the data is longer than its stated size".to_owned());
    }
    out.extend_from_slice(piece);
    *ip = end;
    Ok(())
}

/// The length extension of LZO: zero bytes each add 255, the first other byte is added too.
fn lzo_extend(src: &[u8], ip: &mut usize, base: usize) -> Result<usize, String> {
    let mut t = 0usize;
    while at(src, *ip)? == 0 {
        t = t.saturating_add(255);
        *ip += 1;
        if t > (1 << 31) {
            return Err("an LZO run is absurdly long".to_owned());
        }
    }
    t += base + at(src, *ip)? as usize;
    *ip += 1;
    Ok(t)
}

#[derive(Clone, Copy, PartialEq)]
enum Lzo {
    Top,
    First,
    Match,
    Done,
}

/// LZO1X-decompress `src` into exactly `expected` bytes.
pub(crate) fn lzo1x(src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut ip = 0usize;
    let mut t = at(src, 0)? as usize;
    let mut mode;
    if t > 17 {
        ip = 1;
        t -= 17;
        if t < 4 {
            copy_literals(&mut out, src, &mut ip, t, expected)?;
            t = at(src, ip)? as usize;
            ip += 1;
            mode = Lzo::Match;
        } else {
            copy_literals(&mut out, src, &mut ip, t, expected)?;
            mode = Lzo::First;
        }
    } else {
        mode = Lzo::Top;
    }
    loop {
        if mode == Lzo::Top {
            t = at(src, ip)? as usize;
            ip += 1;
            if t >= 16 {
                mode = Lzo::Match;
            } else {
                if t == 0 {
                    t = lzo_extend(src, &mut ip, 15)?;
                }
                copy_literals(&mut out, src, &mut ip, t + 3, expected)?;
                mode = Lzo::First;
            }
        }
        if mode == Lzo::First {
            t = at(src, ip)? as usize;
            ip += 1;
            if t >= 16 {
                mode = Lzo::Match;
            } else {
                let dist = 1 + 0x0800 + (t >> 2) + ((at(src, ip)? as usize) << 2);
                ip += 1;
                copy_back(&mut out, dist, 3, expected)?;
                mode = Lzo::Done;
            }
        }
        if mode == Lzo::Match {
            if t >= 64 {
                let dist = 1 + ((t >> 2) & 7) + ((at(src, ip)? as usize) << 3);
                ip += 1;
                copy_back(&mut out, dist, (t >> 5) - 1 + 2, expected)?;
            } else if t >= 32 {
                let mut len = t & 31;
                if len == 0 {
                    len = lzo_extend(src, &mut ip, 31)?;
                }
                let dist = 1 + ((at(src, ip)? as usize) >> 2) + ((at(src, ip + 1)? as usize) << 6);
                ip += 2;
                copy_back(&mut out, dist, len + 2, expected)?;
            } else if t >= 16 {
                let base = (t & 8) << 11;
                let mut len = t & 7;
                if len == 0 {
                    len = lzo_extend(src, &mut ip, 7)?;
                }
                let dist = ((at(src, ip)? as usize) >> 2) + ((at(src, ip + 1)? as usize) << 6);
                ip += 2;
                let dist = dist + base;
                if dist == 0 {
                    break;
                }
                copy_back(&mut out, dist + 0x4000, len + 2, expected)?;
            } else {
                let dist = 1 + (t >> 2) + ((at(src, ip)? as usize) << 2);
                ip += 1;
                copy_back(&mut out, dist, 2, expected)?;
            }
            mode = Lzo::Done;
        }
        if mode == Lzo::Done {
            let trailing = (at(src, ip.wrapping_sub(2))? & 3) as usize;
            if trailing == 0 {
                mode = Lzo::Top;
                continue;
            }
            copy_literals(&mut out, src, &mut ip, trailing, expected)?;
            t = at(src, ip)? as usize;
            ip += 1;
            mode = Lzo::Match;
        }
    }
    if out.len() != expected {
        return Err(format!(
            "the data is {} bytes where {} were stated",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

/// BloscLZ-decompress `src` into exactly `expected` bytes.
fn blosclz(src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let n = src.len();
    let mut ip = 0usize;
    let mut ctrl = (at(src, 0)? & 31) as usize;
    ip += 1;
    loop {
        if ctrl >= 32 {
            let mut len = (ctrl >> 5) - 1;
            let mut ofs = (ctrl & 31) << 8;
            if len == 6 {
                loop {
                    let code = at(src, ip)? as usize;
                    ip += 1;
                    len += code;
                    if code != 255 {
                        break;
                    }
                }
            }
            let code = at(src, ip)? as usize;
            ip += 1;
            len += 3;
            let mut dist = ofs + code + 1;
            if code == 255 && ofs == (31 << 8) {
                ofs = ((at(src, ip)? as usize) << 8) + at(src, ip + 1)? as usize;
                ip += 2;
                dist = ofs + 8191 + 1;
            }
            copy_back(&mut out, dist, len, expected)?;
            if ip < n {
                ctrl = src[ip] as usize;
                ip += 1;
            } else {
                break;
            }
        } else {
            ctrl += 1;
            copy_literals(&mut out, src, &mut ip, ctrl, expected)?;
            if ip < n {
                ctrl = src[ip] as usize;
                ip += 1;
            } else {
                break;
            }
        }
    }
    if out.len() != expected {
        return Err(format!(
            "a BloscLZ stream is {} bytes where {} were stated",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

/// LZ4 block-decompress `src` into exactly `expected` bytes.
fn lz4_block(src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut ip = 0usize;
    while ip < src.len() {
        let token = src[ip] as usize;
        ip += 1;
        let mut literals = token >> 4;
        if literals == 15 {
            loop {
                let b = at(src, ip)? as usize;
                ip += 1;
                literals += b;
                if b != 255 {
                    break;
                }
            }
        }
        copy_literals(&mut out, src, &mut ip, literals, expected)?;
        if ip >= src.len() {
            break;
        }
        let dist = at(src, ip)? as usize | ((at(src, ip + 1)? as usize) << 8);
        ip += 2;
        let mut len = token & 15;
        if len == 15 {
            loop {
                let b = at(src, ip)? as usize;
                ip += 1;
                len += b;
                if b != 255 {
                    break;
                }
            }
        }
        copy_back(&mut out, dist, len + 4, expected)?;
    }
    if out.len() != expected {
        return Err(format!(
            "an LZ4 block is {} bytes where {} were stated",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

fn byte_unshuffle(data: &[u8], size: usize) -> Vec<u8> {
    let elements = data.len() / size;
    let mut out = vec![0u8; data.len()];
    for j in 0..size {
        for e in 0..elements {
            out[e * size + j] = data[j * elements + e];
        }
    }
    let used = elements * size;
    out[used..].copy_from_slice(&data[used..]);
    out
}

fn bit_unshuffle(data: &[u8], size: usize) -> Vec<u8> {
    let elements = data.len() / size;
    let groups = elements / 8;
    let used = groups * 8;
    let mut out = data.to_vec();
    if groups == 0 {
        return out;
    }
    // plane p (0 .. size * 8) holds bit p % 8 of byte p / 8 of every element, 8 elements to a byte
    for p in 0..size * 8 {
        let plane = &data[p * groups..(p + 1) * groups];
        let (byte, bit) = (p / 8, p % 8);
        for e in 0..used {
            let v = (plane[e / 8] >> (e % 8)) & 1;
            if bit == 0 {
                out[e * size + byte] = v;
            } else {
                out[e * size + byte] |= v << bit;
            }
        }
    }
    out
}

fn codec(format: u8, src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    match format {
        0 => blosclz(src, expected),
        1 => lz4_block(src, expected),
        3 => crate::deflate::inflate_zlib(src, expected as u64)
            .map_err(|e| e.message)
            .and_then(|v| {
                if v.len() == expected {
                    Ok(v)
                } else {
                    Err("a zlib block has the wrong size".to_owned())
                }
            }),
        4 => crate::compress::zstd_decompress(src, expected as u64)
            .map_err(|e| e.message)
            .and_then(|v| {
                if v.len() == expected {
                    Ok(v)
                } else {
                    Err("a Zstandard block has the wrong size".to_owned())
                }
            }),
        2 => Err("the Snappy codec of Blosc is not read".to_owned()),
        other => Err(format!("a Blosc codec numbered {other}")),
    }
}

fn le32(src: &[u8], i: usize) -> Result<u32, String> {
    let piece = src.get(i..i + 4).ok_or_else(|| SHORT.to_owned())?;
    Ok(u32::from_le_bytes([piece[0], piece[1], piece[2], piece[3]]))
}

/// One Blosc chunk at `start` of `buf`: its bytes and its stored size.
fn blosc_chunk(buf: &[u8], start: usize, want: usize) -> Result<(Vec<u8>, usize), String> {
    let chunk = buf.get(start..).ok_or_else(|| SHORT.to_owned())?;
    if chunk.len() < 16 {
        return Err(SHORT.to_owned());
    }
    let version = chunk[0];
    let flags = chunk[2];
    let typesize = chunk[3] as usize;
    let nbytes = le32(chunk, 4)? as usize;
    let blocksize = le32(chunk, 8)? as usize;
    let cbytes = le32(chunk, 12)? as usize;
    if version == 0 || version > 6 {
        return Err(format!("a Blosc chunk of version {version}"));
    }
    if nbytes > want {
        return Err("a Blosc chunk is longer than its stated size".to_owned());
    }
    if cbytes > chunk.len() || cbytes < 16 {
        return Err("a Blosc chunk is longer than the data".to_owned());
    }
    let extended = flags & 5 == 5;
    let header = if extended { 32 } else { 16 };
    if chunk.len() < header {
        return Err(SHORT.to_owned());
    }
    let mut filters = [0u8; 6];
    if extended {
        filters.copy_from_slice(&chunk[16..22]);
    } else if flags & 1 != 0 {
        filters[5] = 1;
    } else if flags & 4 != 0 {
        filters[5] = 2;
    }
    if nbytes == 0 {
        return Ok((Vec::new(), cbytes));
    }
    if flags & 2 != 0 {
        let body = chunk
            .get(header..header + nbytes)
            .ok_or_else(|| SHORT.to_owned())?;
        return Ok((body.to_vec(), cbytes));
    }
    if typesize == 0 || blocksize == 0 || blocksize > nbytes.max(1) {
        return Err("a Blosc chunk has a block size that does not fit".to_owned());
    }
    let nblocks = nbytes.div_ceil(blocksize);
    if header + nblocks * 4 > cbytes {
        return Err("a Blosc chunk's block table is longer than the chunk".to_owned());
    }
    let format = (flags >> 5) & 7;
    let dont_split = flags & 0x10 != 0;
    let mut out: Vec<u8> = Vec::with_capacity(nbytes);
    for i in 0..nblocks {
        let leftover = i == nblocks - 1 && !nbytes.is_multiple_of(blocksize);
        let bsize = if leftover {
            nbytes % blocksize
        } else {
            blocksize
        };
        let splits = if dont_split || leftover || typesize > 16 || bsize / typesize < 128 {
            1
        } else {
            typesize
        };
        let each = bsize / splits;
        let mut p = le32(chunk, header + i * 4)? as usize;
        if p < header + nblocks * 4 || p > cbytes {
            return Err("a Blosc block starts outside its chunk".to_owned());
        }
        let mut block: Vec<u8> = Vec::with_capacity(bsize);
        for _ in 0..splits {
            let size = le32(chunk, p)? as i32;
            p += 4;
            if size == 0 && extended {
                block.resize(block.len() + each, 0);
                continue;
            }
            if size <= 0 {
                return Err(
                    "a Blosc block holds a special value this reader does not have".to_owned(),
                );
            }
            let size = size as usize;
            let piece = chunk
                .get(p..p.checked_add(size).ok_or_else(|| SHORT.to_owned())?)
                .ok_or_else(|| SHORT.to_owned())?;
            if p + size > cbytes {
                return Err("a Blosc split runs past its chunk".to_owned());
            }
            p += size;
            if size == each {
                block.extend_from_slice(piece);
            } else {
                block.extend_from_slice(&codec(format, piece, each)?);
            }
        }
        for f in filters.iter().rev() {
            match f {
                0 => {}
                1 => block = byte_unshuffle(&block, typesize),
                2 => block = bit_unshuffle(&block, typesize),
                other => return Err(format!("a Blosc filter numbered {other}")),
            }
        }
        out.extend_from_slice(&block);
    }
    Ok((out, cbytes))
}

fn be(src: &[u8], i: usize, n: usize) -> Result<u64, String> {
    let piece = src.get(i..i + n).ok_or_else(|| SHORT.to_owned())?;
    Ok(piece.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
}

/// Blosc-decompress `buf` (a chunk, or a Blosc 2 frame of chunks) into exactly `expected` bytes.
pub(crate) fn blosc(buf: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let framed = buf.len() > 10 && buf[1] == 0xa8 && &buf[2..10] == b"b2frame\0";
    let out = if framed {
        if buf[10] != 0xd2 || buf.len() < 53 || buf[29] != 0xd3 {
            return Err("a Blosc 2 frame header that is not the one PyTables writes".to_owned());
        }
        let header = be(buf, 11, 4)? as usize;
        let total = be(buf, 30, 8)? as usize;
        if total != expected {
            return Err(format!(
                "a Blosc 2 frame holds {total} bytes where {expected} were stated"
            ));
        }
        let mut out: Vec<u8> = Vec::with_capacity(total);
        let mut pos = header;
        while out.len() < total {
            let (piece, used) = blosc_chunk(buf, pos, total - out.len())?;
            if piece.is_empty() || used == 0 {
                return Err("a Blosc 2 frame holds an empty chunk".to_owned());
            }
            out.extend_from_slice(&piece);
            pos += used;
        }
        out
    } else {
        blosc_chunk(buf, 0, expected)?.0
    };
    if out.len() != expected {
        return Err(format!(
            "a Blosc chunk is {} bytes where {} were stated",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

fn run(
    operands: &[Value],
    budget: &Budget,
    span: Span,
    code: &str,
    kernel: fn(&[u8], usize) -> Result<Vec<u8>, String>,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let expected = int_arg(&operands[1], span)?;
    if expected < 0 {
        return Ok(refusal(code, "the stated size is negative"));
    }
    if expected as u64 > usize::MAX as u64 / 4
        || charge_allocation(budget, expected as usize, span).is_err()
    {
        return Ok(refusal(
            "E_BYTES_LIMIT",
            "the data needs more memory than the allocation limit allows",
        ));
    }
    let result = kernel(data, expected as usize);
    budget.refund_allocation(expected as usize);
    match result {
        Ok(out) => {
            charge_allocation(budget, out.len(), span)?;
            Ok(Value::ResultOk(Box::new(Value::Bytes(Shared::new(out)))))
        }
        Err(message) => Ok(refusal(code, message)),
    }
}

/// LZF-decompress `src` (liblzf's format, the HDF5 filter 32000 that h5py writes) into exactly `expected` bytes.
pub(crate) fn lzf(src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut ip = 0usize;
    while ip < src.len() {
        let ctrl = src[ip] as usize;
        ip += 1;
        if ctrl < 32 {
            let run = ctrl + 1;
            if run > src.len() - ip {
                return Err("an LZF literal run goes past the end of the data".to_string());
            }
            if run > expected - out.len() {
                return Err("an LZF literal run is longer than the result".to_string());
            }
            out.extend_from_slice(&src[ip..ip + run]);
            ip += run;
        } else {
            let mut len = ctrl >> 5;
            if len == 7 {
                len += at(src, ip)? as usize;
                ip += 1;
            }
            let back = ((ctrl & 0x1f) << 8) + at(src, ip)? as usize + 1;
            ip += 1;
            len += 2;
            if back > out.len() {
                return Err("an LZF match points before the start of the result".to_string());
            }
            if len > expected - out.len() {
                return Err("an LZF match is longer than the result".to_string());
            }
            let from = out.len() - back;
            for k in 0..len {
                let b = out[from + k];
                out.push(b);
            }
        }
    }
    if out.len() != expected {
        return Err(format!(
            "the LZF data gives {} bytes, not the {} stated",
            out.len(),
            expected
        ));
    }
    Ok(out)
}

/// `native_lzf_decompress`: LZF data into exactly the stated number of bytes.
pub(crate) fn lzf_decompress(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    run(operands, budget, span, "E_LZF_DATA", lzf)
}

/// `native_lzo_decompress`: LZO1X data into exactly the stated number of bytes.
pub(crate) fn lzo_decompress(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    run(operands, budget, span, "E_LZO_DATA", lzo1x)
}

/// `native_blosc_decompress`: a Blosc 1 chunk or a Blosc 2 frame into exactly the stated number of bytes.
pub(crate) fn blosc_decompress(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    run(operands, budget, span, "E_BLOSC_DATA", blosc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lz4_literals_and_a_match() {
        // 4 literals "abcd", then a match of length 4 at distance 4
        let src = [0x40, b'a', b'b', b'c', b'd', 4, 0];
        assert_eq!(lz4_block(&src, 8).unwrap(), b"abcdabcd");
        assert!(lz4_block(&src, 7).is_err());
    }

    #[test]
    fn byte_shuffle_round() {
        let data: Vec<u8> = (0..22u8).collect();
        // shuffle by hand: 5 elements of 4 bytes and 2 leftover bytes
        let mut shuffled = vec![0u8; 22];
        for j in 0..4 {
            for e in 0..5 {
                shuffled[j * 5 + e] = data[e * 4 + j];
            }
        }
        shuffled[20..].copy_from_slice(&data[20..]);
        assert_eq!(byte_unshuffle(&shuffled, 4), data);
    }

    #[test]
    fn lzf_literals_and_matches() {
        // 3 literals "abc", then a match of length 5 at distance 3 ("abcab"), then 1 literal "!"
        let src = [2u8, b'a', b'b', b'c', 3 << 5, 2, 0, b'!'];
        assert_eq!(lzf(&src, 9).unwrap(), b"abcabcab!".to_vec());
        assert!(lzf(&src, 8).is_err());
        // a match before the start, a long length byte, a cut stream
        assert!(lzf(&[1 << 5, 5], 3).is_err());
        assert!(lzf(&[0, b'a', 7 << 5], 10).is_err());
        let long = [0u8, b'z', 7 << 5, 3, 0];
        assert_eq!(lzf(&long, 13).unwrap(), vec![b'z'; 13]);
    }

    #[test]
    fn damaged_streams_are_errors() {
        for n in 0..40usize {
            let junk: Vec<u8> = (0..n as u8).map(|b| b.wrapping_mul(37)).collect();
            let _ = lzo1x(&junk, 100);
            let _ = blosclz(&junk, 100);
            let _ = lz4_block(&junk, 100);
            let _ = blosc(&junk, 100);
            let _ = lzf(&junk, 100);
        }
        assert!(lzo1x(&[], 1).is_err());
    }
}
