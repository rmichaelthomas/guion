//! LZO1X decompression for Parquet's `LZO` codec, written here.
//!
//! A page is either one raw LZO1X stream (the format of `lzo1x_1_compress` and its siblings,
//! ended by the marker `0x11 0x00 0x00`) or the Hadoop framing that parquet-mr's codec writes:
//! blocks that each begin with the big-endian size they decompress to, followed by chunks of
//! (big-endian compressed size, raw LZO1X stream) until the block's size is reached.
//! [`decompress_page`] reads either.

/// What went wrong, as a phrase for an error message.
pub type LzoError = &'static str;

const TRUNCATED: LzoError = "the stream ends early";
const OVERRUN: LzoError = "the stream decompresses to more bytes than expected";
const DISTANCE: LzoError = "a match reaches before the start of the output";
const UNDERRUN: LzoError = "the stream decompresses to fewer bytes than expected";

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Result<u8, LzoError> {
        let byte = *self.data.get(self.at).ok_or(TRUNCATED)?;
        self.at += 1;
        Ok(byte)
    }

    /// The length bonus of a zero length field: runs of zero bytes add 255 each, and the first
    /// non-zero byte ends the run.
    fn extended(&mut self) -> Result<usize, LzoError> {
        let mut total = 0usize;
        loop {
            let byte = self.byte()?;
            if byte == 0 {
                total = total.checked_add(255).ok_or(OVERRUN)?;
            } else {
                return total.checked_add(usize::from(byte)).ok_or(OVERRUN);
            }
        }
    }

    fn le16(&mut self) -> Result<usize, LzoError> {
        let low = self.byte()?;
        let high = self.byte()?;
        Ok(usize::from(low) | usize::from(high) << 8)
    }

    fn literals(&mut self, count: usize, out: &mut Vec<u8>, limit: usize) -> Result<(), LzoError> {
        let end = self.at.checked_add(count).ok_or(TRUNCATED)?;
        let run = self.data.get(self.at..end).ok_or(TRUNCATED)?;
        if out.len() + count > limit {
            return Err(OVERRUN);
        }
        out.extend_from_slice(run);
        self.at = end;
        Ok(())
    }
}

/// Copies `length` bytes from `distance` back, one byte at a time so a match may overlap what
/// it writes.
fn copy_match(
    out: &mut Vec<u8>,
    distance: usize,
    length: usize,
    limit: usize,
) -> Result<(), LzoError> {
    if distance == 0 || distance > out.len() {
        return Err(DISTANCE);
    }
    if out.len() + length > limit {
        return Err(OVERRUN);
    }
    let from = out.len() - distance;
    for at in from..from + length {
        let byte = out[at];
        out.push(byte);
    }
    Ok(())
}

/// Decompresses one raw LZO1X stream that holds exactly `expected` bytes.
pub fn decompress(data: &[u8], expected: usize) -> Result<Vec<u8>, LzoError> {
    run(data, expected, true)
}

/// Decodes a raw stream into at most `expected` bytes; with `exact` it must reach `expected`
/// and end the data, otherwise it stops at the end marker wherever that falls.
fn run(data: &[u8], expected: usize, exact: bool) -> Result<Vec<u8>, LzoError> {
    let mut out: Vec<u8> = Vec::with_capacity(expected.min(1 << 24));
    let mut input = Cursor { data, at: 0 };
    // `t` is the instruction byte being acted on; `state` says what the last instruction
    // left: 0 nothing, 1 to 3 that many trailing literals were copied, 4 a literal run.
    let mut t;
    let first = *data.first().ok_or(TRUNCATED)?;
    // After a literal run the next instruction below 16 is a three-byte match far back; after a
    // match with trailing literals it is a two-byte match nearby.
    let mut after_run = false;
    let mut in_matches = false;
    if first > 17 {
        input.at = 1;
        let run = usize::from(first) - 17;
        input.literals(run, &mut out, expected)?;
        if run < 4 {
            in_matches = true;
        } else {
            after_run = true;
        }
    }
    loop {
        if !in_matches {
            if !after_run {
                // The start of a stream or the instruction after a match with no trailing literals.
                t = usize::from(input.byte()?);
                if t < 16 {
                    if t == 0 {
                        t = 15 + input.extended()?;
                    }
                    input.literals(t + 3, &mut out, expected)?;
                    after_run = true;
                    continue;
                }
            } else {
                after_run = false;
                t = usize::from(input.byte()?);
                if t < 16 {
                    // Three bytes from 0x801 back and more.
                    let low = usize::from(input.byte()?);
                    let distance = 1 + 0x0800 + (t >> 2) + (low << 2);
                    copy_match(&mut out, distance, 3, expected)?;
                    let trailing = t & 3;
                    if trailing == 0 {
                        continue;
                    }
                    input.literals(trailing, &mut out, expected)?;
                    in_matches = true;
                    continue;
                }
            }
        } else {
            t = usize::from(input.byte()?);
        }
        // `t` is a match instruction here (or, in `in_matches`, possibly a short one).
        let (distance, length);
        if t >= 64 {
            let low = usize::from(input.byte()?);
            distance = 1 + ((t >> 2) & 7) + (low << 3);
            length = (t >> 5) + 1;
        } else if t >= 32 {
            let mut count = t & 31;
            if count == 0 {
                count = 31 + input.extended()?;
            }
            let field = input.le16()?;
            distance = 1 + (field >> 2);
            length = count + 2;
        } else if t >= 16 {
            let mut count = t & 7;
            if count == 0 {
                count = 7 + input.extended()?;
            }
            let field = input.le16()?;
            let high = (t & 8) << 11;
            if high == 0 && field >> 2 == 0 {
                // The end marker.
                if exact {
                    if input.at != data.len() {
                        return Err("data follows the end of the stream");
                    }
                    if out.len() != expected {
                        return Err(UNDERRUN);
                    }
                }
                return Ok(out);
            }
            distance = 0x4000 + high + (field >> 2);
            length = count + 2;
        } else {
            // A two-byte match right after trailing literals.
            let low = usize::from(input.byte()?);
            distance = 1 + (t >> 2) + (low << 2);
            length = 2;
        }
        copy_match(&mut out, distance, length, expected)?;
        // The two low bits of the byte before the last (the instruction or the 16-bit field)
        // say how many literals follow.
        let trailing = usize::from(data[input.at - 2]) & 3;
        if trailing == 0 {
            in_matches = false;
            after_run = false;
        } else {
            input.literals(trailing, &mut out, expected)?;
            in_matches = true;
        }
    }
}

/// A page body: the Hadoop framing when the data is framed that way, otherwise one raw stream.
pub fn decompress_page(data: &[u8], expected: usize) -> Result<Vec<u8>, LzoError> {
    if let Some(out) = hadoop(data, expected) {
        return Ok(out);
    }
    decompress(data, expected)
}

fn hadoop(data: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(expected.min(1 << 24));
    let mut rest = data;
    while !rest.is_empty() {
        if rest.len() < 4 {
            return None;
        }
        let block = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        rest = &rest[4..];
        if out.len().checked_add(block)? > expected {
            return None;
        }
        let mut have = 0usize;
        while have < block {
            if rest.len() < 4 {
                return None;
            }
            let compressed = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
            rest = &rest[4..];
            if compressed > rest.len() {
                return None;
            }
            // A chunk decompresses to some part of the block, up to what is left of it.
            let chunk = run(&rest[..compressed], block - have, false).ok()?;
            have += chunk.len();
            if have > block || chunk.is_empty() {
                return None;
            }
            out.extend_from_slice(&chunk);
            rest = &rest[compressed..];
        }
    }
    (out.len() == expected).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len() / 2)
            .map(|at| u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).unwrap())
            .collect()
    }

    // The first two streams were written by python-lzo 1.16 (LZO1X-1 as liblzo2 makes it): a
    // short literal run with a match that overlaps itself, and long and short matches. The third
    // is one long literal run, which no encoder would choose but the format allows.
    fn vectors() -> Vec<(Vec<u8>, Vec<u8>)> {
        let overlap: Vec<u8> = std::iter::repeat_n(b'a', 300)
            .chain(b"bcdefg".iter().cycle().take(240).copied())
            .collect();
        let literal: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let mut run = vec![0u8];
        let mut left = literal.len() - 18;
        while left > 255 {
            run.push(0);
            left -= 255;
        }
        run.push(left as u8);
        run.extend_from_slice(&literal);
        run.extend_from_slice(&[0x11, 0, 0]);
        vec![
            (
                b"hello hello hello hello hello".to_vec(),
                unhex("2e68656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f2068656c6c6f110000"),
            ),
            (
                overlap,
                unhex("02616161616120000710000362636465666720bb14000b6667626364656667626364656667110000"),
            ),
            (literal, run),
        ]
    }

    #[test]
    fn raw_streams_decompress() {
        for (plain, stream) in vectors() {
            assert_eq!(decompress(&stream, plain.len()).unwrap(), plain);
            assert_eq!(decompress_page(&stream, plain.len()).unwrap(), plain);
        }
    }

    #[test]
    fn hadoop_framing_reads_in_blocks_and_chunks() {
        for (plain, stream) in vectors() {
            let mut framed = (plain.len() as u32).to_be_bytes().to_vec();
            framed.extend((stream.len() as u32).to_be_bytes());
            framed.extend(&stream);
            assert_eq!(decompress_page(&framed, plain.len()).unwrap(), plain);
        }
        // Two blocks, each of two chunks.
        let (plain, stream) = vectors().remove(0);
        let mut framed = Vec::new();
        let mut expected: Vec<u8> = Vec::new();
        for _ in 0..2 {
            framed.extend(((plain.len() * 2) as u32).to_be_bytes());
            for _ in 0..2 {
                framed.extend((stream.len() as u32).to_be_bytes());
                framed.extend(&stream);
                expected.extend(&plain);
            }
        }
        assert_eq!(decompress_page(&framed, expected.len()).unwrap(), expected);
    }

    #[test]
    fn damaged_streams_are_errors() {
        let (plain, stream) = vectors().remove(1);
        // Cut short, a different size than the page says, and bytes flipped one at a time:
        // an error or the same bytes, never a panic and never a longer output.
        assert!(decompress(&stream[..stream.len() - 3], plain.len()).is_err());
        assert!(decompress(&stream, plain.len() + 1).is_err());
        assert!(decompress(&stream, plain.len() - 1).is_err());
        assert!(decompress(&[], 0).is_err());
        for at in 0..stream.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut damaged = stream.clone();
                damaged[at] ^= flip;
                if let Ok(out) = decompress(&damaged, plain.len()) {
                    assert_eq!(out.len(), plain.len());
                }
            }
        }
        // A match that reaches before the start of the output.
        assert!(decompress(&[0x11 + 5, b'a', 0x40, 0x10, 0x11, 0, 0], 100).is_err());
    }
}
