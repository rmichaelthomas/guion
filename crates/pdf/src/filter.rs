//! Stream filters (ISO 32000 7.4) that text extraction needs. Image-only filters (DCT, JPX,
//! CCITT, JBIG2) are not decoded here: a stream that uses one has no text.

use crate::object::{hex, Dict, Object};
use crate::Error;

/// Applies the filters named in `dict`, keeping the output under `limit` bytes.
pub fn decode(data: &[u8], filters: &[(String, Dict)], limit: usize) -> Result<Vec<u8>, Error> {
    let mut current = data.to_vec();
    if filters.len() > 8 {
        return Err(Error::format("a stream names more than eight filters"));
    }
    for (name, params) in filters {
        current = match name.as_str() {
            "FlateDecode" | "Fl" => predict(flate(&current, limit)?, params, limit)?,
            "LZWDecode" | "LZW" => {
                let early = params.get("EarlyChange").as_int() != Some(0);
                predict(lzw(&current, early, limit)?, params, limit)?
            }
            "ASCII85Decode" | "A85" => ascii85(&current, limit)?,
            "ASCIIHexDecode" | "AHx" => ascii_hex(&current),
            "RunLengthDecode" | "RL" => run_length(&current, limit)?,
            "Crypt" => current,
            // An image codec: nothing here is text.
            _ => return Ok(Vec::new()),
        };
    }
    if current.len() > limit {
        return Err(Error::limit("decoded streams"));
    }
    Ok(current)
}

/// The filter names and their parameter dictionaries, from resolved `/Filter` and
/// `/DecodeParms` values.
pub fn chain(filter: &Object, params: &Object) -> Vec<(String, Dict)> {
    let one = |p: &Object| p.as_dict().cloned().unwrap_or_default();
    match filter {
        Object::Name(name) => {
            let p = match params {
                Object::Array(items) => items.first().map(one).unwrap_or_default(),
                other => one(other),
            };
            vec![(name.to_string(), p)]
        }
        Object::Array(names) => names
            .iter()
            .enumerate()
            .filter_map(|(at, name)| {
                let p = match params {
                    Object::Array(items) => items.get(at).map(one).unwrap_or_default(),
                    other if at == 0 => one(other),
                    _ => Dict::default(),
                };
                Some((name.as_name()?.to_owned(), p))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn flate(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    // Files in the wild have bytes after the stream, bad checksums and cut-off ends; what can be
    // inflated is used, as other readers do.
    let (out, over) = guion_deflate::inflate_lenient(data, limit as u64);
    if over {
        return Err(Error::limit("decoded streams"));
    }
    Ok(out)
}

fn predict(data: Vec<u8>, params: &Dict, limit: usize) -> Result<Vec<u8>, Error> {
    let predictor = params.get("Predictor").as_int().unwrap_or(1);
    if predictor <= 1 {
        return Ok(data);
    }
    let number = |key: &str, default: i64| params.get(key).as_int().unwrap_or(default);
    let colors = number("Colors", 1).clamp(1, 64) as usize;
    let bits = number("BitsPerComponent", 8).clamp(1, 16) as usize;
    let columns = number("Columns", 1).clamp(1, 1 << 24) as usize;
    let pixel = (colors * bits).div_ceil(8);
    let row = (colors * bits * columns).div_ceil(8);
    if row > limit {
        return Err(Error::limit("decoded streams"));
    }
    if predictor == 2 {
        let mut out = data;
        if bits == 8 {
            for line in out.chunks_mut(row) {
                for i in colors..line.len() {
                    line[i] = line[i].wrapping_add(line[i - colors]);
                }
            }
        } else if bits == 16 {
            for line in out.chunks_mut(row) {
                let mut i = colors * 2;
                while i + 1 < line.len() {
                    let left = u16::from_be_bytes([line[i - colors * 2], line[i - colors * 2 + 1]]);
                    let here = u16::from_be_bytes([line[i], line[i + 1]]);
                    line[i..i + 2].copy_from_slice(&here.wrapping_add(left).to_be_bytes());
                    i += 2;
                }
            }
        }
        return Ok(out);
    }
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut previous = vec![0u8; row];
    for chunk in data.chunks(row + 1) {
        let kind = chunk[0];
        let mut line = chunk[1..].to_vec();
        for i in 0..line.len() {
            let left = if i >= pixel { line[i - pixel] } else { 0 };
            let up = previous[i];
            let corner = if i >= pixel { previous[i - pixel] } else { 0 };
            line[i] = line[i].wrapping_add(match kind {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => 0,
            });
        }
        previous[..line.len()].copy_from_slice(&line);
        out.extend_from_slice(&line);
    }
    Ok(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn lzw(data: &[u8], early: bool, limit: usize) -> Result<Vec<u8>, Error> {
    let mut out: Vec<u8> = Vec::new();
    // Each entry is a slice of the output: (start, length). Codes below 256 are literals.
    let mut table: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let (mut buffer, mut bits, mut width) = (0u32, 0u32, 9u32);
    let mut previous: Option<(usize, usize)> = None;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= width {
            let code = (buffer >> (bits - width)) & ((1 << width) - 1);
            bits -= width;
            if code == 256 {
                table.clear();
                width = 9;
                previous = None;
                continue;
            }
            if code == 257 {
                return Ok(out);
            }
            let start = out.len();
            let next = 258 + table.len() as u32;
            if code < 256 {
                out.push(code as u8);
            } else if code < next {
                let (from, length) = table[code as usize - 258];
                for i in 0..length {
                    let b = out[from + i];
                    out.push(b);
                }
            } else if let Some((from, length)) = previous.filter(|_| code == next) {
                for i in 0..length {
                    let b = out[from + i];
                    out.push(b);
                }
                out.push(out[from]);
            } else {
                return Ok(out);
            }
            if let Some((from, length)) = previous {
                if table.len() < 3838 {
                    // The entry is the previous string and the first byte of this one, which
                    // lie together in the output.
                    table.push((from, length + 1));
                }
            }
            previous = Some((start, out.len() - start));
            let size = 258 + table.len() as u32 + u32::from(early);
            width = match size {
                0..=511 => 9,
                512..=1023 => 10,
                1024..=2047 => 11,
                _ => 12,
            };
            if out.len() > limit {
                return Err(Error::limit("decoded streams"));
            }
        }
    }
    Ok(out)
}

fn ascii85(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    let mut group = [0u8; 5];
    let mut count = 0;
    for &byte in data {
        match byte {
            b'~' => break,
            b'z' if count == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group[count] = byte - b'!';
                count += 1;
                if count == 5 {
                    let value = group
                        .iter()
                        .fold(0u32, |v, &d| v.wrapping_mul(85).wrapping_add(u32::from(d)));
                    out.extend_from_slice(&value.to_be_bytes());
                    count = 0;
                }
            }
            _ => {}
        }
        if out.len() > limit {
            return Err(Error::limit("decoded streams"));
        }
    }
    if count > 1 {
        for slot in group.iter_mut().skip(count) {
            *slot = 84;
        }
        let value = group
            .iter()
            .fold(0u32, |v, &d| v.wrapping_mul(85).wrapping_add(u32::from(d)));
        out.extend_from_slice(&value.to_be_bytes()[..count - 1]);
    }
    Ok(out)
}

fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2);
    let mut high = None;
    for &byte in data {
        if byte == b'>' {
            break;
        }
        if let Some(value) = hex(byte) {
            match high.take() {
                Some(h) => out.push(h * 16 + value),
                None => high = Some(value),
            }
        }
    }
    if let Some(h) = high {
        out.push(h * 16);
    }
    out
}

fn run_length(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let n = data[at];
        at += 1;
        match n {
            0..=127 => {
                let end = (at + usize::from(n) + 1).min(data.len());
                out.extend_from_slice(&data[at..end]);
                at = end;
            }
            128 => break,
            _ => {
                if let Some(&byte) = data.get(at) {
                    out.resize(out.len() + 257 - usize::from(n), byte);
                }
                at += 1;
            }
        }
        if out.len() > limit {
            return Err(Error::limit("decoded streams"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_filters_decode() {
        assert_eq!(ascii_hex(b"48 65 6C 6C 6F>"), b"Hello");
        assert_eq!(
            ascii85(b"<~87cURD]j7BEbo80~>", 100).unwrap(),
            b"Hello world!"
        );
        assert_eq!(
            run_length(&[1, b'a', b'b', 254, b'c', 128], 100).unwrap(),
            b"abccc"
        );
        // The example of ISO 32000 7.4.4.
        let coded = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        assert_eq!(lzw(&coded, true, 100).unwrap(), b"-----A---B");
    }
}
