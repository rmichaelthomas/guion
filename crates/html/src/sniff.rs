//! The encoding of a page's bytes: a byte order mark, then the encoding a `meta` in the first 1,024 bytes
//! declares, then UTF-8 when the bytes are UTF-8, else windows-1252.

use guion_encodings::Encoding;

fn declared(head: &[u8]) -> Option<Encoding> {
    let text: String = head
        .iter()
        .map(|&b| b.to_ascii_lowercase() as char)
        .collect();
    let mut at = 0;
    while let Some(found) = text[at..].find("<meta") {
        let start = at + found;
        let end = text[start..].find('>').map_or(text.len(), |e| start + e);
        let tag = &text[start..end];
        if let Some(c) = tag.find("charset") {
            let rest = tag[c + 7..].trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start().trim_start_matches(['"', '\'']);
                let label = rest
                    .split(|c: char| matches!(c, '"' | '\'' | ';' | '/') || c.is_ascii_whitespace())
                    .next()
                    .unwrap_or("");
                if let Some(encoding) = Encoding::for_label(label) {
                    // A page that could be read this far as ASCII is not UTF-16.
                    return Some(match encoding {
                        Encoding::Utf16Be | Encoding::Utf16Le => Encoding::Utf8,
                        other => other,
                    });
                }
            }
        }
        at = end;
    }
    None
}

/// The page's bytes as text.
pub fn decode(data: &[u8]) -> String {
    let marked = if data.starts_with(&[0xef, 0xbb, 0xbf]) {
        Some(Encoding::Utf8)
    } else if data.starts_with(&[0xfe, 0xff]) {
        Some(Encoding::Utf16Be)
    } else if data.starts_with(&[0xff, 0xfe]) {
        Some(Encoding::Utf16Le)
    } else {
        None
    };
    if let Some(encoding) = marked.or_else(|| declared(&data[..data.len().min(1024)])) {
        return guion_encodings::decode(data, encoding);
    }
    match std::str::from_utf8(data) {
        Ok(text) => text.to_owned(),
        Err(_) => Encoding::for_label("windows-1252").map_or_else(
            || String::from_utf8_lossy(data).into_owned(),
            |encoding| guion_encodings::decode(data, encoding),
        ),
    }
}
