//! The standard's percent-encode sets. Each set holds the one before it, and every set holds the
//! C0 controls and everything past `~`.

#[derive(Clone, Copy)]
pub(crate) enum Set {
    C0Control,
    Fragment,
    Query,
    SpecialQuery,
    Path,
    Userinfo,
}

fn in_set(byte: u8, set: Set) -> bool {
    if !(0x20..=0x7E).contains(&byte) {
        return true;
    }
    let query = matches!(byte, b' ' | b'"' | b'#' | b'<' | b'>');
    let path = query || matches!(byte, b'?' | b'^' | b'`' | b'{' | b'}');
    match set {
        Set::C0Control => false,
        Set::Fragment => matches!(byte, b' ' | b'"' | b'<' | b'>' | b'`'),
        Set::Query => query,
        Set::SpecialQuery => query || byte == b'\'',
        Set::Path => path,
        Set::Userinfo => {
            path || matches!(
                byte,
                b'/' | b':' | b';' | b'=' | b'@' | b'[' | b'\\' | b']' | b'|'
            )
        }
    }
}

/// Appends `c` to `out`, as `%XX` per UTF-8 byte when it is in `set`.
pub(crate) fn push_encoded(out: &mut String, c: char, set: Set) {
    let mut buffer = [0u8; 4];
    for &byte in c.encode_utf8(&mut buffer).as_bytes() {
        if in_set(byte, set) {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 15)] as char);
        } else {
            out.push(byte as char);
        }
    }
}

/// Undoes `%XX`; a `%` not followed by two hex digits stays.
pub(crate) fn decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |offset: usize| {
            bytes
                .get(at + offset)
                .and_then(|&byte| (byte as char).to_digit(16))
        };
        match (bytes[at], hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}
