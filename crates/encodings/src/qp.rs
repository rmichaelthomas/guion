//! Quoted-printable (RFC 2045 section 6.7).
//!
//! Decoding is lenient, as section 6.7 advises a decoder to be: `=` with two hex digits (either
//! case) is the byte; `=` followed by optional spaces or tabs and a line break (or the end of the
//! input) is a soft line break and vanishes; any other `=` stays as it is; spaces and tabs at the
//! end of a line are dropped. Line breaks (CRLF or a bare LF) are kept as written.
//!
//! Encoding writes lines of at most 76 characters with CRLF line breaks. A CRLF pair in the data is
//! written as a hard line break; every other byte outside printable ASCII, `=`, a lone CR or LF,
//! and a space or tab before a line break or at the end are written as `=XX`, so any bytes
//! round-trip.

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// Decodes quoted-printable text.
pub fn decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        // One line, without its break.
        let mut end = index;
        while end < input.len() && input[end] != b'\n' {
            end += 1;
        }
        let has_break = end < input.len();
        let mut content_end = end;
        let crlf = has_break && content_end > index && input[content_end - 1] == b'\r';
        if crlf {
            content_end -= 1;
        }
        // Trailing whitespace on the line is not part of the data.
        let mut trimmed = content_end;
        while trimmed > index && matches!(input[trimmed - 1], b' ' | b'\t') {
            trimmed -= 1;
        }
        let line = &input[index..trimmed];
        let soft = line.last() == Some(&b'=');
        let body = if soft { &line[..line.len() - 1] } else { line };
        let mut at = 0;
        while at < body.len() {
            let byte = body[at];
            if byte == b'=' && at + 2 < body.len() {
                if let (Some(high), Some(low)) = (hex_value(body[at + 1]), hex_value(body[at + 2]))
                {
                    out.push(high << 4 | low);
                    at += 3;
                    continue;
                }
            }
            out.push(byte);
            at += 1;
        }
        if has_break && !soft {
            if crlf {
                out.extend_from_slice(b"\r\n");
            } else {
                out.push(b'\n');
            }
        }
        index = if has_break { end + 1 } else { end };
    }
    out
}

/// Encodes bytes as quoted-printable with CRLF line breaks and lines of at most 76 characters.
pub fn encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 2);
    let mut line_len = 0usize;
    let mut index = 0;
    while index < data.len() {
        let byte = data[index];
        if byte == b'\r' && data.get(index + 1) == Some(&b'\n') {
            out.extend_from_slice(b"\r\n");
            line_len = 0;
            index += 2;
            continue;
        }
        let at_line_end = index + 1 == data.len()
            || (data[index + 1] == b'\r' && data.get(index + 2) == Some(&b'\n'));
        let literal = match byte {
            b'=' => false,
            b' ' | b'\t' => !at_line_end,
            33..=126 => true,
            _ => false,
        };
        let width = if literal { 1 } else { 3 };
        // Room for the token, plus a soft break `=` unless this token ends the line.
        let limit = if at_line_end { 76 } else { 75 };
        if line_len + width > limit {
            out.extend_from_slice(b"=\r\n");
            line_len = 0;
        }
        if literal {
            out.push(byte);
        } else {
            out.push(b'=');
            out.push(HEX[(byte >> 4) as usize]);
            out.push(HEX[(byte & 0xF) as usize]);
        }
        line_len += width;
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_breaks_lower_case_hex_and_trailing_whitespace() {
        assert_eq!(decode(b"a=\r\nb"), b"ab");
        assert_eq!(decode(b"a=  \r\nb"), b"ab");
        assert_eq!(decode(b"=c3=a9"), "é".as_bytes());
        assert_eq!(decode(b"x  \r\ny"), b"x\r\ny");
        assert_eq!(decode(b"a=\nb"), b"ab");
        assert_eq!(decode(b"=zz= 1=4"), b"=zz= 1=4");
        assert_eq!(decode(b"end="), b"end");
    }

    #[test]
    fn encode_keeps_lines_short_and_round_trips() {
        let data: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        let encoded = encode(&data);
        for line in encoded.split(|b| *b == b'\n') {
            assert!(line.len() <= 77, "{}", line.len());
        }
        assert_eq!(decode(&encoded), data);
        assert_eq!(encode(b"a b \r\nc\t"), b"a b=20\r\nc=09");
    }

    #[test]
    fn random_bytes_round_trip() {
        // A fixed xorshift sequence: 2,000 inputs of 0 to 400 bytes, half drawn from a small
        // alphabet heavy in CR, LF, space, tab and `=` so line breaks and padding meet often.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let alphabet = b"\r\n \t=aZ.";
        for round in 0..2000 {
            let size = (next() % 401) as usize;
            let data: Vec<u8> = (0..size)
                .map(|_| {
                    let value = next();
                    if round % 2 == 0 {
                        value as u8
                    } else {
                        alphabet[(value % alphabet.len() as u64) as usize]
                    }
                })
                .collect();
            let encoded = encode(&data);
            for line in encoded.split(|b| *b == b'\n') {
                assert!(line.len() <= 77, "round {round}: a line of {}", line.len());
            }
            assert_eq!(decode(&encoded), data, "round {round}");
        }
    }
}
