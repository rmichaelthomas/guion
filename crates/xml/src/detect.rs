//! Which encoding a document is in (XML 1.0 appendix F): a byte order mark, the first bytes of
//! `<?xml` in UTF-16 without one, then the encoding declaration of an ASCII-compatible document.

use crate::error::{XmlError, ENCODING};
use guion_encodings::Encoding;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Detected {
    pub encoding: Encoding,
    /// Bytes of byte order mark at the start.
    pub bom: usize,
}

/// `Ok(None)` when more bytes are needed to decide (and `eof` is false).
pub(crate) fn detect(head: &[u8], eof: bool) -> Result<Option<Detected>, XmlError> {
    if head.len() < 4 && !eof {
        return Ok(None);
    }
    let starts = |prefix: &[u8]| head.starts_with(prefix);
    if starts(&[0x00, 0x00, 0xFE, 0xFF])
        || starts(&[0xFF, 0xFE, 0x00, 0x00])
        || starts(&[0x00, 0x00, 0x00, 0x3C])
        || starts(&[0x3C, 0x00, 0x00, 0x00])
    {
        return Err(XmlError::new(ENCODING, "UCS-4 documents are not read"));
    }
    if starts(&[0x4C, 0x6F, 0xA7, 0x94]) {
        return Err(XmlError::new(ENCODING, "EBCDIC documents are not read"));
    }
    let utf16 = if starts(&[0xFE, 0xFF]) {
        Some((Encoding::Utf16Be, 2))
    } else if starts(&[0xFF, 0xFE]) {
        Some((Encoding::Utf16Le, 2))
    } else if starts(&[0x00, 0x3C, 0x00, 0x3F]) {
        Some((Encoding::Utf16Be, 0))
    } else if starts(&[0x3C, 0x00, 0x3F, 0x00]) {
        Some((Encoding::Utf16Le, 0))
    } else {
        None
    };
    if let Some((encoding, bom)) = utf16 {
        // A declaration, if any, must name UTF-16; read it as UTF-16 text.
        let text = guion_encodings::decode(&head[bom..head.len().min(bom + 1024)], encoding);
        if let Some(label) = declared_encoding(&text, eof || head.len() >= 1024)? {
            match Encoding::for_label(&label) {
                Some(Encoding::Utf16Le | Encoding::Utf16Be) => {}
                _ if label.eq_ignore_ascii_case("iso-10646-ucs-2") => {}
                _ => {
                    return Err(XmlError::new(
                        ENCODING,
                        format!("a UTF-16 document declares the encoding `{label}`"),
                    ))
                }
            }
        } else if !eof && head.len() < 1024 && text.starts_with("<?xml") && !text.contains("?>") {
            return Ok(None);
        }
        return Ok(Some(Detected { encoding, bom }));
    }
    let bom = if starts(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let rest = &head[bom..];
    if !rest.starts_with(b"<?xml") {
        if !eof && rest.len() < 5 && b"<?xml".starts_with(rest) {
            return Ok(None);
        }
        return Ok(Some(Detected {
            encoding: Encoding::Utf8,
            bom,
        }));
    }
    let Some(end) = rest.windows(2).position(|pair| pair == b"?>") else {
        if !eof && rest.len() < 1024 {
            return Ok(None);
        }
        // The lexer reports the broken declaration.
        return Ok(Some(Detected {
            encoding: Encoding::Utf8,
            bom,
        }));
    };
    let declaration = String::from_utf8_lossy(&rest[..end + 2]);
    let Some(label) = declared_encoding(&declaration, true)? else {
        return Ok(Some(Detected {
            encoding: Encoding::Utf8,
            bom,
        }));
    };
    let encoding = match Encoding::for_label(&label) {
        Some(Encoding::Replacement) | None => {
            return Err(XmlError::new(
                ENCODING,
                format!("the encoding `{label}` is not known"),
            ));
        }
        Some(Encoding::Utf16Le | Encoding::Utf16Be) => {
            return Err(XmlError::new(
                ENCODING,
                format!("the document declares `{label}` but does not begin with a UTF-16 byte order mark"),
            ));
        }
        Some(encoding) => encoding,
    };
    if bom == 3 && encoding != Encoding::Utf8 {
        return Err(XmlError::new(
            ENCODING,
            format!("a document with a UTF-8 byte order mark declares `{label}`"),
        ));
    }
    Ok(Some(Detected { encoding, bom }))
}

/// The value of `encoding="..."` in an XML declaration at the start of `text`.
fn declared_encoding(text: &str, complete: bool) -> Result<Option<String>, XmlError> {
    if !text.starts_with("<?xml") {
        return Ok(None);
    }
    let Some(end) = text.find("?>") else {
        let _ = complete;
        return Ok(None);
    };
    let declaration = &text[..end];
    let Some(at) = declaration.find("encoding") else {
        return Ok(None);
    };
    let after = declaration[at + 8..].trim_start();
    let Some(after) = after.strip_prefix('=') else {
        return Ok(None);
    };
    let after = after.trim_start();
    let quote = match after.chars().next() {
        Some(q @ ('"' | '\'')) => q,
        _ => return Ok(None),
    };
    let body = &after[1..];
    let Some(close) = body.find(quote) else {
        return Ok(None);
    };
    Ok(Some(body[..close].to_owned()))
}
