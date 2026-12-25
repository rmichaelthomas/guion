//! Fonts as text extraction sees them (ISO 32000 9.5 to 9.10): how a string splits into codes,
//! what text each code stands for, and how far it moves the pen.

use guion_sort::ColdSort as _;
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::cmap::{next_code, CMap};
use crate::file::File;
use crate::metrics;
use crate::object::{Dict, Object};
use crate::truetype::{type1_encoding, Cff, TrueType};

fn glyph_list() -> &'static HashMap<&'static str, String> {
    static LIST: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut map = HashMap::new();
        // ZapfDingbats first, so the Adobe Glyph List's meaning stands where both name a glyph.
        static ADOBE: OnceLock<String> = OnceLock::new();
        let adobe = ADOBE.get_or_init(|| {
            String::from_utf8(guion_unicode::unpack(include_bytes!(
                "../data/glyphlist.txt.zst"
            )))
            .expect("the glyph list is text")
        });
        for data in [include_str!("../data/zapfdingbats.txt"), adobe.as_str()] {
            for line in data.lines().filter(|l| !l.starts_with('#')) {
                if let Some((name, codes)) = line.split_once(';') {
                    let text: String = codes
                        .split(' ')
                        .filter_map(|c| u32::from_str_radix(c, 16).ok())
                        .filter_map(char::from_u32)
                        .collect();
                    map.insert(name, text);
                }
            }
        }
        map
    })
}

/// The text of a glyph name, by the Adobe Glyph List specification.
pub fn glyph_text(name: &str) -> Option<String> {
    let name = name.split('.').next().unwrap_or("");
    if name.is_empty() {
        return None;
    }
    if let Some(text) = glyph_list().get(name) {
        return Some(text.clone());
    }
    if name.contains('_') {
        let parts: Option<Vec<String>> = name.split('_').map(glyph_text).collect();
        return parts.map(|p| p.concat());
    }
    let hex = |digits: &str| {
        digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
            .then(|| u32::from_str_radix(digits, 16).ok())
            .flatten()
            .and_then(char::from_u32)
    };
    if let Some(digits) = name.strip_prefix("uni") {
        if digits.len() >= 4 && digits.len() % 4 == 0 && digits.is_ascii() {
            return (0..digits.len() / 4)
                .map(|i| hex(&digits[i * 4..i * 4 + 4]))
                .collect();
        }
    }
    if let Some(digits) = name.strip_prefix('u') {
        if (4..=6).contains(&digits.len()) {
            return hex(digits).map(String::from);
        }
    }
    None
}

/// How a predefined CJK CMap's codes read without a `ToUnicode`.
#[derive(Clone, Copy)]
enum Charset {
    Utf16,
    Legacy(guion_encodings::Encoding),
}

fn charset_of(cmap: &str) -> Option<Charset> {
    if cmap.contains("UCS2") || cmap.contains("UTF16") {
        return Some(Charset::Utf16);
    }
    let label = if cmap.contains("RKSJ") {
        "shift_jis"
    } else if cmap.starts_with("EUC-") {
        "euc-jp"
    } else if cmap.starts_with("GB") {
        "gb18030"
    } else if cmap.starts_with("B5") || cmap.starts_with("ETen") || cmap.starts_with("HK") {
        "big5"
    } else if cmap.starts_with("KSC") {
        "euc-kr"
    } else {
        return None;
    };
    guion_encodings::Encoding::for_label(label).map(Charset::Legacy)
}

/// The table of a predefined CMap; a vertical one differs from its horizontal form only in
/// punctuation.
fn predefined(name: &str) -> Option<crate::cidmaps::Ranges> {
    let name = name.replace("-UTF16-", "-UCS2-");
    let name = match name.strip_suffix("-V") {
        Some(stem) => format!("{stem}-H"),
        None => name,
    };
    let at = crate::cidmaps::CMAPS
        .binary_search_by(|entry| entry.0.cmp(&name))
        .ok()?;
    Some(crate::cidmaps::CMAPS[at].1)
}

fn cid_of(ranges: crate::cidmaps::Ranges, code: u32) -> Option<u32> {
    let code = u16::try_from(code).ok()?;
    ranges
        .iter()
        .find(|&&(low, high, _)| (low..=high).contains(&code))
        .map(|&(low, _, first)| u32::from(first) + u32::from(code - low))
}

// One per font of a file, held behind an `Rc`.
#[allow(clippy::large_enum_variant)]
enum Kind {
    Simple {
        text: Box<[Option<String>]>,
        widths: Box<[f64; 256]>,
    },
    Composite {
        encoding: Option<CMap>,
        charset: Option<Charset>,
        /// The CIDs of the narrow codes of a predefined CMap.
        cids: Option<crate::cidmaps::Ranges>,
        space: Vec<(usize, u32, u32)>,
        widths: Vec<(u32, u32, f64)>,
        default_width: f64,
        /// Glyph to text from the embedded program, and CID to glyph.
        program: HashMap<u16, char>,
        gids: Option<Vec<u16>>,
    },
}

pub struct Font {
    pub name: String,
    kind: Kind,
    to_unicode: Option<CMap>,
    pub vertical: bool,
}

/// One code of a shown string.
pub struct Glyph {
    pub text: String,
    /// Advance in text space units for a font size of 1.
    pub width: f64,
    /// Word spacing applies (a single-byte code 32).
    pub space: bool,
}

type Widths = &'static [(u16, u16)];
type Codes = &'static [u16; 256];

fn standard_widths(name: &str) -> Option<(Widths, Option<Codes>)> {
    let plain = name.split('+').next_back().unwrap_or(name);
    let lower = plain.to_ascii_lowercase();
    let bold = lower.contains("bold");
    let italic = lower.contains("italic") || lower.contains("oblique");
    Some(if lower.starts_with("courier") {
        (&[][..], None)
    } else if lower.starts_with("helvetica") || lower.starts_with("arial") {
        (
            if bold {
                metrics::HELVETICA_BOLD
            } else {
                metrics::HELVETICA
            },
            None,
        )
    } else if lower.starts_with("times") {
        let table = match (bold, italic) {
            (false, false) => metrics::TIMES_ROMAN,
            (true, false) => metrics::TIMES_BOLD,
            (false, true) => metrics::TIMES_ITALIC,
            (true, true) => metrics::TIMES_BOLDITALIC,
        };
        (table, None)
    } else if lower == "symbol" {
        (metrics::SYMBOL, Some(&metrics::SYMBOL_ENCODING))
    } else if lower == "zapfdingbats" {
        (metrics::ZAPFDINGBATS, Some(&metrics::DINGBATS_ENCODING))
    } else {
        return None;
    })
}

fn base_encoding(name: &str) -> Vec<Option<String>> {
    let single = |label: &str| -> Vec<Option<String>> {
        let encoding = guion_encodings::Encoding::for_label(label);
        (0..=255u8)
            .map(|b| {
                let c = guion_encodings::decode(&[b], encoding?).chars().next()?;
                (b >= 32 && c != '\u{FFFD}' && !c.is_control()).then(|| c.to_string())
            })
            .collect()
    };
    match name {
        "WinAnsiEncoding" => {
            let mut table = single("windows-1252");
            // Undefined WinAnsi codes above 32 are bullets (ISO 32000 D.2).
            for code in [0x7F, 0x81, 0x8D, 0x8F, 0x90, 0x9D] {
                table[code] = Some("\u{2022}".to_owned());
            }
            table
        }
        "MacRomanEncoding" | "MacExpertEncoding" => single("macintosh"),
        _ => metrics::STANDARD_ENCODING
            .iter()
            .map(|&c| {
                (c != 0)
                    .then(|| char::from_u32(u32::from(c)).map(String::from))
                    .flatten()
            })
            .collect(),
    }
}

/// The font descriptor's embedded program.
struct Program {
    truetype: Option<TrueType>,
    cff: Option<Cff>,
    type1: HashMap<u8, String>,
}

fn program(file: &File, descriptor: &Dict) -> Program {
    let mut out = Program {
        truetype: None,
        cff: None,
        type1: HashMap::new(),
    };
    if let Some(data) = file.data_of(descriptor.get("FontFile2")) {
        out.truetype = Some(TrueType::parse(&data));
    } else if let Some(data) = file.data_of(descriptor.get("FontFile3")) {
        if data.starts_with(b"OTTO") || data.starts_with(&[0, 1, 0, 0]) {
            out.truetype = Some(TrueType::parse(&data));
        } else {
            out.cff = Cff::parse(&data);
        }
    } else if let Some(data) = file.data_of(descriptor.get("FontFile")) {
        out.type1 = type1_encoding(&data);
    }
    if out.cff.is_none() {
        out.cff = out
            .truetype
            .as_ref()
            .and_then(|t| t.cff.as_deref())
            .and_then(Cff::parse);
    }
    out
}

impl Font {
    /// A stand-in for a font the resources do not name.
    pub fn missing() -> Font {
        Font {
            name: String::new(),
            kind: Kind::Simple {
                text: base_encoding("WinAnsiEncoding").into_boxed_slice(),
                widths: Box::new([0.5; 256]),
            },
            to_unicode: None,
            vertical: false,
        }
    }

    pub fn load(file: &File, dict: &Dict) -> Font {
        let subtype = file.resolve_key(dict, "Subtype");
        let subtype = subtype.as_name().unwrap_or("");
        let name = file
            .resolve_key(dict, "BaseFont")
            .as_name()
            .unwrap_or("")
            .to_owned();
        let to_unicode = file
            .data_of(dict.get("ToUnicode"))
            .map(|data| CMap::parse(&data))
            .filter(CMap::has_unicode);
        let mut font = if subtype == "Type0" {
            Self::composite(file, dict, to_unicode.is_some())
        } else {
            Self::simple(file, dict, subtype, &name)
        };
        font.name = name.split_once('+').map_or(name.clone(), |(tag, rest)| {
            if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) {
                rest.to_owned()
            } else {
                name.clone()
            }
        });
        font.to_unicode = to_unicode;
        font
    }

    fn simple(file: &File, dict: &Dict, subtype: &str, name: &str) -> Font {
        let descriptor = file.resolve_key(dict, "FontDescriptor");
        let descriptor = descriptor.as_dict().cloned().unwrap_or_default();
        let flags = file.resolve_key(&descriptor, "Flags").as_int().unwrap_or(0);
        let symbolic = flags & 4 != 0;
        let standard = standard_widths(name);
        let encoding = file.resolve_key(dict, "Encoding");
        let embedded = program(file, &descriptor);
        let base_name = match &encoding {
            Object::Name(n) => Some(n.to_string()),
            Object::Dict(d) => file
                .resolve_key(d, "BaseEncoding")
                .as_name()
                .map(str::to_owned),
            _ => None,
        };
        let mut text: Vec<Option<String>> = match &base_name {
            Some(n) => base_encoding(n),
            None => {
                if let Some(table) = standard.and_then(|s| s.1) {
                    table
                        .iter()
                        .map(|&c| {
                            (c != 0)
                                .then(|| char::from_u32(u32::from(c)).map(String::from))
                                .flatten()
                        })
                        .collect()
                } else if subtype == "TrueType" && !symbolic {
                    base_encoding("WinAnsiEncoding")
                } else if symbolic && standard.is_none() {
                    // The font's own encoding decides; Latin is a last resort.
                    vec![None; 256]
                } else {
                    base_encoding("StandardEncoding")
                }
            }
        };
        // The program's built-in encoding, where the font dictionary names none.
        if base_name.is_none() {
            let builtin = embedded
                .cff
                .as_ref()
                .map(|c| &c.encoding)
                .unwrap_or(&embedded.type1);
            for (&code, glyph) in builtin {
                if let Some(t) = glyph_text(glyph) {
                    text[usize::from(code)] = Some(t);
                }
            }
            if let Some(truetype) = &embedded.truetype {
                let reverse = truetype.reverse();
                for code in 0..256u32 {
                    let glyph = truetype
                        .symbol
                        .get(&code)
                        .or_else(|| truetype.mac.get(&code));
                    let Some(&glyph) = glyph else {
                        continue;
                    };
                    let found = reverse
                        .get(&glyph)
                        .map(|c| c.to_string())
                        .or_else(|| truetype.names.get(&glyph).and_then(|n| glyph_text(n)));
                    if let Some(found) = found {
                        text[code as usize] = Some(found);
                    }
                }
            }
        }
        let mut glyph_names: Vec<Option<String>> = vec![None; 256];
        if let Object::Dict(d) = &encoding {
            if let Some(differences) = file.resolve_key(d, "Differences").as_array() {
                let mut code = 0i64;
                for item in differences {
                    match file.resolve(item) {
                        Object::Int(n) => code = n,
                        Object::Name(glyph) => {
                            if let Ok(at @ 0..=255) = usize::try_from(code) {
                                text[at] = glyph_text(&glyph);
                                glyph_names[at] = Some(glyph.to_string());
                            }
                            code = code.saturating_add(1);
                        }
                        _ => {}
                    }
                }
            }
        }
        // A glyph named by its number in the program (`g12`, `a12`, `C12`) says nothing.
        if embedded.truetype.is_some() {
            let truetype = embedded.truetype.as_ref().map(TrueType::reverse);
            for (at, glyph) in glyph_names.iter().enumerate() {
                if let (Some(glyph), None, Some(reverse)) = (glyph, &text[at], &truetype) {
                    let index = glyph
                        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                        .parse::<u16>();
                    if let Some(c) = index.ok().and_then(|i| reverse.get(&i)) {
                        text[at] = Some(c.to_string());
                    }
                }
            }
        }
        // Widths: in thousandths, or for Type 3 in the units of its font matrix.
        let scale = if subtype == "Type3" {
            file.resolve_key(dict, "FontMatrix")
                .as_array()
                .and_then(|m| m.first())
                .and_then(Object::as_number)
                .unwrap_or(0.001)
        } else {
            0.001
        };
        let missing = file
            .resolve_key(&descriptor, "MissingWidth")
            .as_number()
            .unwrap_or(0.0);
        let mut widths = Box::new([missing * scale; 256]);
        let given = file.resolve_key(dict, "Widths");
        match given.as_array() {
            Some(given) => {
                let first = file.resolve_key(dict, "FirstChar").as_int().unwrap_or(0);
                for (i, width) in given.iter().take(256).enumerate() {
                    let code = first.saturating_add(i as i64);
                    if let Ok(at @ 0..=255) = usize::try_from(code) {
                        widths[at] = file.resolve(width).as_number().unwrap_or(0.0) * scale;
                    }
                }
            }
            None => {
                let table = standard.map(|s| s.0);
                for (at, width) in widths.iter_mut().enumerate() {
                    let found = table.and_then(|table| {
                        let c = text[at].as_ref()?.chars().next()? as u32;
                        let c = u16::try_from(c).ok()?;
                        let i = table.binary_search_by_key(&c, |&(u, _)| u).ok()?;
                        Some(f64::from(table[i].1))
                    });
                    *width = match (found, table) {
                        (Some(w), _) => w / 1000.0,
                        // Courier, and a font nothing is known of.
                        (None, Some([])) => 0.6,
                        (None, _) => 0.5,
                    };
                }
            }
        }
        Font {
            name: String::new(),
            kind: Kind::Simple {
                text: text.into_boxed_slice(),
                widths,
            },
            to_unicode: None,
            vertical: false,
        }
    }

    fn composite(file: &File, dict: &Dict, has_unicode: bool) -> Font {
        let entry = file.resolve_key(dict, "Encoding");
        let mut encoding = None;
        let mut charset = None;
        let mut cids = None;
        let mut space = vec![(2, 0, 0xFFFF)];
        let mut vertical = false;
        match &entry {
            Object::Name(name) => {
                vertical = name.ends_with("-V");
                if !name.starts_with("Identity") {
                    charset = charset_of(name);
                    cids = predefined(name);
                    if matches!(charset, Some(Charset::Legacy(_))) {
                        // One byte below 0x80, else two.
                        space = vec![(1, 0, 0x80), (1, 0xA0, 0xDF), (2, 0x8140, 0xFEFE)];
                        if !name.contains("RKSJ") {
                            space = vec![(1, 0, 0x80), (2, 0x8140, 0xFEFE)];
                        }
                    }
                }
            }
            Object::Stream(stream) => {
                let cmap = CMap::parse(&file.stream_data(stream));
                vertical = cmap.vertical;
                if !cmap.space.is_empty() {
                    space = cmap.space.clone();
                }
                encoding = Some(cmap);
            }
            _ => {}
        }
        let descendants = file.resolve_key(dict, "DescendantFonts");
        let descendant = descendants
            .as_array()
            .and_then(|a| a.first())
            .map(|d| file.resolve(d));
        let descendant = descendant
            .as_ref()
            .and_then(Object::as_dict)
            .cloned()
            .unwrap_or_default();
        let default_width = file
            .resolve_key(&descendant, "DW")
            .as_number()
            .unwrap_or(1000.0)
            * 0.001;
        let mut widths = Vec::new();
        if let Some(items) = file.resolve_key(&descendant, "W").as_array() {
            let mut i = 0;
            while i + 1 < items.len() && widths.len() < 100_000 {
                let first = file.resolve(&items[i]).as_int().unwrap_or(0).max(0) as u32;
                match file.resolve(&items[i + 1]) {
                    Object::Array(list) => {
                        for (k, w) in list.iter().take(65_536).enumerate() {
                            let w = file.resolve(w).as_number().unwrap_or(0.0) * 0.001;
                            let at = first.saturating_add(k as u32);
                            widths.push((at, at, w));
                        }
                        i += 2;
                    }
                    other => {
                        let last = other.as_int().unwrap_or(0).max(0) as u32;
                        let w = items
                            .get(i + 2)
                            .map(|w| file.resolve(w))
                            .and_then(|w| w.as_number())
                            .unwrap_or(0.0)
                            * 0.001;
                        widths.push((first, last, w));
                        i += 3;
                    }
                }
            }
        }
        widths.cold_sort_by_key(|w| w.0);
        let mut program_text = HashMap::new();
        let mut gids = None;
        if !has_unicode && charset.is_none() {
            let descriptor = file.resolve_key(&descendant, "FontDescriptor");
            let descriptor = descriptor.as_dict().cloned().unwrap_or_default();
            let embedded = program(file, &descriptor);
            if let Some(truetype) = &embedded.truetype {
                program_text = truetype.reverse();
                for (&glyph, name) in &truetype.names {
                    if let Some(c) = glyph_text(name).and_then(|t| t.chars().next()) {
                        program_text.entry(glyph).or_insert(c);
                    }
                }
            }
            if let Some(cff) = embedded.cff.filter(|c| !c.cid) {
                for (glyph, name) in cff.names.iter().enumerate() {
                    if let (Ok(glyph), Some(c)) = (
                        u16::try_from(glyph),
                        glyph_text(name).and_then(|t| t.chars().next()),
                    ) {
                        program_text.entry(glyph).or_insert(c);
                    }
                }
            }
            gids = file.data_of(descendant.get("CIDToGIDMap")).map(|data| {
                data.chunks_exact(2)
                    .take(65_536)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect()
            });
        }
        Font {
            name: String::new(),
            kind: Kind::Composite {
                encoding,
                charset,
                cids,
                space,
                widths,
                default_width,
                program: program_text,
                gids,
            },
            to_unicode: None,
            vertical,
        }
    }

    /// The first glyph of `bytes` and how many bytes it takes. `bytes` is not empty.
    pub fn next(&self, bytes: &[u8]) -> (Glyph, usize) {
        match &self.kind {
            Kind::Simple { text, widths } => {
                let code = bytes[0];
                let found = self
                    .to_unicode
                    .as_ref()
                    .and_then(|m| m.unicode(u32::from(code)))
                    .map(str::to_owned)
                    .or_else(|| text[usize::from(code)].clone())
                    .unwrap_or_else(|| {
                        if (32..127).contains(&code) {
                            char::from(code).to_string()
                        } else {
                            String::new()
                        }
                    });
                let glyph = Glyph {
                    text: found,
                    width: widths[usize::from(code)],
                    space: code == 32,
                };
                (glyph, 1)
            }
            Kind::Composite {
                encoding,
                charset,
                cids,
                space,
                widths,
                default_width,
                program,
                gids,
            } => {
                // UTF-16 codes are two bytes, or four for a surrogate pair.
                let (code, length) = match charset {
                    Some(Charset::Utf16)
                        if (0xD8..0xDC).contains(&bytes[0]) && bytes.len() >= 4 =>
                    {
                        (
                            bytes[..4]
                                .iter()
                                .fold(0u32, |v, &b| (v << 8) | u32::from(b)),
                            4,
                        )
                    }
                    _ => next_code(space, bytes, 2),
                };
                let length = length.clamp(1, bytes.len());
                let cid = match cids {
                    // A code the table leaves out is a full-width character.
                    Some(ranges) => cid_of(ranges, code).unwrap_or(u32::MAX),
                    None => encoding.as_ref().and_then(|m| m.cid(code)).unwrap_or(code),
                };
                let mut found = self
                    .to_unicode
                    .as_ref()
                    .and_then(|m| m.unicode(code))
                    .map(str::to_owned);
                if found.is_none() {
                    found = match charset {
                        Some(Charset::Utf16) => {
                            let units = bytes[..length]
                                .chunks_exact(2)
                                .map(|c| u16::from_be_bytes([c[0], c[1]]));
                            Some(
                                char::decode_utf16(units)
                                    .map(|c| c.unwrap_or('\u{FFFD}'))
                                    .collect(),
                            )
                        }
                        Some(Charset::Legacy(e)) => {
                            Some(guion_encodings::decode(&bytes[..length], *e))
                        }
                        None => {
                            let glyph = match gids {
                                Some(map) => map.get(cid as usize).copied(),
                                None => u16::try_from(cid).ok(),
                            };
                            glyph.and_then(|g| program.get(&g)).map(|c| c.to_string())
                        }
                    };
                }
                let at = widths.partition_point(|w| w.0 <= cid);
                let width = at
                    .checked_sub(1)
                    .map(|i| widths[i])
                    .filter(|w| cid <= w.1)
                    .map_or(*default_width, |w| w.2);
                // A CID known only by number in an unknown collection: legacy CMaps give no
                // CID, so their one-byte codes are half width.
                let width = if matches!(charset, Some(Charset::Legacy(_))) && length == 1 {
                    0.5
                } else {
                    width
                };
                let glyph = Glyph {
                    text: found.unwrap_or_else(|| "\u{FFFD}".to_owned()),
                    width,
                    space: length == 1 && code == 32,
                };
                (glyph, length)
            }
        }
    }
}
