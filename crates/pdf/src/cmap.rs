//! CMaps (ISO 32000 9.7.5 and 9.10.3): the code space of a font's strings, the map from codes to
//! CIDs, and `ToUnicode`.

use guion_sort::ColdSort as _;
use std::collections::HashMap;

use crate::object::{Object, Parser, Token};

/// Mappings one CMap may hold.
const MAX_ENTRIES: usize = 200_000;

#[derive(Default)]
pub struct CMap {
    /// `(bytes, low, high)` of each code space range.
    pub space: Vec<(usize, u32, u32)>,
    unicode: HashMap<u32, String>,
    /// `(low, high, first CID)`.
    cids: Vec<(u32, u32, u32)>,
    pub vertical: bool,
    /// Names another CMap this one builds on.
    pub uses: Option<String>,
}

fn code_of(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |v, &b| (v << 8) | u32::from(b))
}

fn utf16(bytes: &[u8]) -> String {
    if bytes.len() == 1 {
        return char::from(bytes[0]).to_string();
    }
    let units = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or('\u{FFFD}'))
        .filter(|&c| c != '\0')
        .collect()
}

impl CMap {
    pub fn parse(data: &[u8]) -> CMap {
        let mut map = CMap::default();
        let mut parser = Parser::new(data, 0);
        parser.references = false;
        let mut operands: Vec<Object> = Vec::new();
        let mut total = 0usize;
        loop {
            match parser.token(0) {
                Token::End => break,
                Token::Value(value) => {
                    if operands.len() < 4096 {
                        operands.push(value);
                    }
                }
                Token::Word(word) => {
                    match word {
                        b"endcodespacerange" => {
                            for pair in operands.chunks_exact(2) {
                                if let (Some(low), Some(high)) =
                                    (pair[0].as_string(), pair[1].as_string())
                                {
                                    if map.space.len() < 64 && (1..=4).contains(&low.len()) {
                                        map.space.push((low.len(), code_of(low), code_of(high)));
                                    }
                                }
                            }
                        }
                        b"endbfchar" => {
                            for pair in operands.chunks_exact(2) {
                                let Some(source) = pair[0].as_string() else {
                                    continue;
                                };
                                let text = match &pair[1] {
                                    Object::String(s) => utf16(s),
                                    Object::Name(n) => match crate::font::glyph_text(n) {
                                        Some(t) => t,
                                        None => continue,
                                    },
                                    _ => continue,
                                };
                                if total < MAX_ENTRIES {
                                    total += 1;
                                    map.unicode.insert(code_of(source), text);
                                }
                            }
                        }
                        b"endbfrange" => {
                            for triple in operands.chunks_exact(3) {
                                let (Some(low), Some(high)) =
                                    (triple[0].as_string(), triple[1].as_string())
                                else {
                                    continue;
                                };
                                let (low, high) = (code_of(low), code_of(high));
                                if high < low || high - low > 65_535 {
                                    continue;
                                }
                                for (i, code) in (low..=high).enumerate() {
                                    if total >= MAX_ENTRIES {
                                        break;
                                    }
                                    let text = match &triple[2] {
                                        Object::String(s) if !s.is_empty() => {
                                            // The last byte counts up through the range.
                                            let mut s = s.to_vec();
                                            let at = s.len() - 1;
                                            let last = u32::from(s[at]) + i as u32;
                                            s[at] = (last & 255) as u8;
                                            if at > 0 {
                                                s[at - 1] =
                                                    s[at - 1].wrapping_add((last >> 8) as u8);
                                            }
                                            utf16(&s)
                                        }
                                        Object::Array(items) => {
                                            match items.get(i).and_then(Object::as_string) {
                                                Some(s) => utf16(s),
                                                None => continue,
                                            }
                                        }
                                        _ => continue,
                                    };
                                    total += 1;
                                    map.unicode.insert(code, text);
                                }
                            }
                        }
                        b"endcidrange" => {
                            for triple in operands.chunks_exact(3) {
                                if let (Some(low), Some(high), Some(cid)) = (
                                    triple[0].as_string(),
                                    triple[1].as_string(),
                                    triple[2].as_int(),
                                ) {
                                    if map.cids.len() < MAX_ENTRIES {
                                        map.cids.push((
                                            code_of(low),
                                            code_of(high),
                                            cid.max(0) as u32,
                                        ));
                                    }
                                }
                            }
                        }
                        b"endcidchar" => {
                            for pair in operands.chunks_exact(2) {
                                if let (Some(code), Some(cid)) =
                                    (pair[0].as_string(), pair[1].as_int())
                                {
                                    if map.cids.len() < MAX_ENTRIES {
                                        let code = code_of(code);
                                        map.cids.push((code, code, cid.max(0) as u32));
                                    }
                                }
                            }
                        }
                        b"usecmap" => {
                            map.uses = operands.last().and_then(Object::as_name).map(str::to_owned);
                        }
                        b"def" => {
                            if let [.., Object::Name(key), Object::Int(mode)] = operands.as_slice()
                            {
                                if &**key == "WMode" {
                                    map.vertical = *mode == 1;
                                }
                            }
                        }
                        _ => {}
                    }
                    operands.clear();
                }
            }
        }
        map.cids.cold_sort_unstable();
        map
    }

    pub fn unicode(&self, code: u32) -> Option<&str> {
        self.unicode.get(&code).map(String::as_str)
    }

    pub fn has_unicode(&self) -> bool {
        !self.unicode.is_empty()
    }

    pub fn cid(&self, code: u32) -> Option<u32> {
        let at = self.cids.partition_point(|&(low, _, _)| low <= code);
        let &(low, high, first) = self.cids.get(at.checked_sub(1)?)?;
        (code <= high).then(|| first.saturating_add(code - low))
    }
}

/// The next code of `bytes` under a code space: `(code, length)`.
pub fn next_code(space: &[(usize, u32, u32)], bytes: &[u8], default: usize) -> (u32, usize) {
    for length in 1..=4usize.min(bytes.len()) {
        let code = code_of(&bytes[..length]);
        if space
            .iter()
            .any(|&(n, low, high)| n == length && code >= low && code <= high)
        {
            return (code, length);
        }
    }
    let length = default.clamp(1, 4).min(bytes.len().max(1));
    (code_of(&bytes[..length.min(bytes.len())]), length)
}
