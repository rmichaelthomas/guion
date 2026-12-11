//! Escaping for text and attribute values written by an edit or the writer.

/// `&`, `<` and `>` as entity references; a carriage return as `&#13;` so it survives a reparse.
pub fn escape_text_into(text: &str, out: &mut Vec<u8>) {
    let bytes = text.as_bytes();
    let mut run = 0;
    for (index, b) in bytes.iter().enumerate() {
        let replacement: &[u8] = match b {
            b'&' => b"&amp;",
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'\r' => b"&#13;",
            _ => continue,
        };
        out.extend_from_slice(&bytes[run..index]);
        out.extend_from_slice(replacement);
        run = index + 1;
    }
    out.extend_from_slice(&bytes[run..]);
}

/// `&`, `<` and the quote as references; tab, line feed and carriage return as character
/// references, so attribute-value normalization gives them back.
pub fn escape_attribute_into(text: &str, quote: u8, out: &mut Vec<u8>) {
    let bytes = text.as_bytes();
    let mut run = 0;
    for (index, b) in bytes.iter().enumerate() {
        let replacement: &[u8] = match b {
            b'&' => b"&amp;",
            b'<' => b"&lt;",
            b'"' if quote == b'"' => b"&quot;",
            b'\'' if quote == b'\'' => b"&apos;",
            b'\t' => b"&#9;",
            b'\n' => b"&#10;",
            b'\r' => b"&#13;",
            _ => continue,
        };
        out.extend_from_slice(&bytes[run..index]);
        out.extend_from_slice(replacement);
        run = index + 1;
    }
    out.extend_from_slice(&bytes[run..]);
}

pub fn escape_text(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    escape_text_into(text, &mut out);
    String::from_utf8(out).expect("escaping keeps UTF-8")
}

pub fn escape_attribute(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    escape_attribute_into(text, b'"', &mut out);
    String::from_utf8(out).expect("escaping keeps UTF-8")
}
