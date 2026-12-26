//! What an embedded font program says about its glyphs when a PDF has no `ToUnicode`: the
//! `cmap` and `post` tables of TrueType and OpenType, the charset and encoding of CFF, and the
//! encoding array of Type 1.

use guion_sort::ColdSort as _;
use std::collections::HashMap;

/// Glyphs one font may map.
const MAX_GLYPHS: usize = 70_000;

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

#[derive(Default)]
pub struct TrueType {
    /// Unicode to glyph, from a Unicode `cmap` subtable.
    pub unicode: HashMap<u32, u16>,
    /// `(3, 0)` symbol subtable: code (with its `0xF000` removed) to glyph.
    pub symbol: HashMap<u32, u16>,
    /// `(1, 0)` Macintosh subtable.
    pub mac: HashMap<u32, u16>,
    /// Glyph names of a version 2 `post` table.
    pub names: HashMap<u16, String>,
    /// The CFF table of an OpenType font.
    pub cff: Option<Vec<u8>>,
}

fn table<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let base = if data.starts_with(b"ttcf") {
        u32_at(data, 12)? as usize
    } else {
        0
    };
    let count = u16_at(data, base + 4)? as usize;
    for i in 0..count.min(512) {
        let record = base + 12 + i * 16;
        if data.get(record..record + 4)? == tag {
            let offset = u32_at(data, record + 8)? as usize;
            let length = u32_at(data, record + 12)? as usize;
            return data.get(offset..offset.saturating_add(length).min(data.len()));
        }
    }
    None
}

fn subtable(data: &[u8]) -> HashMap<u32, u16> {
    let mut map = HashMap::new();
    let put = |map: &mut HashMap<u32, u16>, code: u32, glyph: u16| {
        if glyph != 0 && map.len() < MAX_GLYPHS {
            map.entry(code).or_insert(glyph);
        }
    };
    match u16_at(data, 0) {
        Some(0) => {
            for code in 0..256usize {
                if let Some(&g) = data.get(6 + code) {
                    put(&mut map, code as u32, u16::from(g));
                }
            }
        }
        Some(4) => {
            let segments = usize::from(u16_at(data, 6).unwrap_or(0) / 2);
            let mut budget = MAX_GLYPHS;
            for i in 0..segments {
                let end = u16_at(data, 14 + i * 2);
                let start = u16_at(data, 16 + segments * 2 + i * 2);
                let delta = u16_at(data, 16 + segments * 4 + i * 2);
                let range_at = 16 + segments * 6 + i * 2;
                let (Some(end), Some(start), Some(delta), Some(range)) =
                    (end, start, delta, u16_at(data, range_at))
                else {
                    break;
                };
                if start == 0xFFFF {
                    continue;
                }
                for code in start..=end {
                    if budget == 0 {
                        return map;
                    }
                    budget -= 1;
                    let glyph = if range == 0 {
                        code.wrapping_add(delta)
                    } else {
                        let at = range_at + usize::from(range) + usize::from(code - start) * 2;
                        match u16_at(data, at) {
                            Some(0) | None => 0,
                            Some(g) => g.wrapping_add(delta),
                        }
                    };
                    put(&mut map, u32::from(code), glyph);
                }
            }
        }
        Some(6) => {
            let first = u32::from(u16_at(data, 6).unwrap_or(0));
            for i in 0..usize::from(u16_at(data, 8).unwrap_or(0)) {
                if let Some(g) = u16_at(data, 10 + i * 2) {
                    put(&mut map, first + i as u32, g);
                }
            }
        }
        Some(12) => {
            let groups = u32_at(data, 12).unwrap_or(0).min(10_000) as usize;
            let mut budget = MAX_GLYPHS;
            for i in 0..groups {
                let at = 16 + i * 12;
                let (Some(start), Some(end), Some(glyph)) =
                    (u32_at(data, at), u32_at(data, at + 4), u32_at(data, at + 8))
                else {
                    break;
                };
                for code in start..=end.min(0x10_FFFF) {
                    if budget == 0 {
                        return map;
                    }
                    budget -= 1;
                    put(&mut map, code, glyph.wrapping_add(code - start) as u16);
                }
            }
        }
        _ => {}
    }
    map
}

impl TrueType {
    pub fn parse(data: &[u8]) -> TrueType {
        let mut font = TrueType::default();
        if let Some(cmap) = table(data, b"cmap") {
            let count = usize::from(u16_at(cmap, 2).unwrap_or(0));
            let mut best = 0;
            for i in 0..count.min(64) {
                let record = 4 + i * 8;
                let (Some(platform), Some(encoding), Some(offset)) = (
                    u16_at(cmap, record),
                    u16_at(cmap, record + 2),
                    u32_at(cmap, record + 4),
                ) else {
                    break;
                };
                let Some(sub) = cmap.get(offset as usize..) else {
                    continue;
                };
                match (platform, encoding) {
                    (3, 10) | (0, 4 | 6) if best < 3 => {
                        font.unicode = subtable(sub);
                        best = 3;
                    }
                    (3, 1) | (0, _) if best < 2 => {
                        font.unicode = subtable(sub);
                        best = 2;
                    }
                    (3, 0) => {
                        font.symbol = subtable(sub)
                            .into_iter()
                            .map(|(c, g)| {
                                if (0xF000..=0xF0FF).contains(&c) {
                                    (c - 0xF000, g)
                                } else {
                                    (c, g)
                                }
                            })
                            .collect();
                    }
                    (1, 0) => font.mac = subtable(sub),
                    _ => {}
                }
            }
        }
        if let Some(post) = table(data, b"post") {
            if u32_at(post, 0) == Some(0x0002_0000) {
                let count = usize::from(u16_at(post, 32).unwrap_or(0));
                let mut extra = Vec::new();
                let mut at = 34 + count * 2;
                while let Some(&length) = post.get(at) {
                    let Some(name) = post.get(at + 1..at + 1 + usize::from(length)) else {
                        break;
                    };
                    extra.push(String::from_utf8_lossy(name).into_owned());
                    at += 1 + usize::from(length);
                }
                for glyph in 0..count {
                    let Some(index) = u16_at(post, 34 + glyph * 2) else {
                        break;
                    };
                    let index = usize::from(index);
                    // The first 258 are the Macintosh names; they follow Unicode closely enough
                    // that the font's `cmap` answers for them.
                    if index >= 258 {
                        if let Some(name) = extra.get(index - 258) {
                            font.names.insert(glyph as u16, name.clone());
                        }
                    }
                }
            }
        }
        font.cff = table(data, b"CFF ").map(<[u8]>::to_vec);
        font
    }

    /// Glyph to the lowest Unicode character that maps to it.
    pub fn reverse(&self) -> HashMap<u16, char> {
        let mut codes: Vec<(u32, u16)> = self.unicode.iter().map(|(&c, &g)| (c, g)).collect();
        codes.cold_sort_unstable();
        let mut out = HashMap::new();
        for (code, glyph) in codes {
            if let Some(c) = char::from_u32(code) {
                // A private-use code says nothing about the text.
                if !(0xE000..=0xF8FF).contains(&code) {
                    out.entry(glyph).or_insert(c);
                }
            }
        }
        out
    }
}

/// The glyph names a CFF font gives: by code (its built-in encoding), and by glyph.
#[derive(Default)]
pub struct Cff {
    pub encoding: HashMap<u8, String>,
    pub names: Vec<String>,
    /// For a CID-keyed font: CID to glyph is not needed for text, so only the flag.
    pub cid: bool,
}

/// An INDEX: the slices it holds, and where it ends.
fn index(data: &[u8], at: usize) -> Option<(Vec<&[u8]>, usize)> {
    let count = usize::from(u16_at(data, at)?);
    if count == 0 {
        return Some((Vec::new(), at + 2));
    }
    let size = usize::from(*data.get(at + 2)?);
    if !(1..=4).contains(&size) {
        return None;
    }
    let offset = |i: usize| -> Option<usize> {
        let p = at + 3 + i * size;
        Some(
            data.get(p..p + size)?
                .iter()
                .fold(0, |v, &b| (v << 8) | usize::from(b)),
        )
    };
    let base = at + 3 + (count + 1) * size - 1;
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let (from, to) = (offset(i)?, offset(i + 1)?);
        items.push(data.get(base + from..base + to)?);
    }
    Some((items, base + offset(count)?))
}

/// The operands of one DICT operator.
fn dict_value(dict: &[u8], wanted: u16) -> Option<Vec<i64>> {
    let mut operands = Vec::new();
    let mut i = 0;
    while i < dict.len() {
        let b = dict[i];
        match b {
            0..=21 => {
                let op = if b == 12 {
                    i += 1;
                    1200 + u16::from(*dict.get(i)?)
                } else {
                    u16::from(b)
                };
                if op == wanted {
                    return Some(operands);
                }
                operands.clear();
                i += 1;
            }
            28 => {
                operands.push(i64::from(u16_at(dict, i + 1)? as i16));
                i += 3;
            }
            29 => {
                operands.push(i64::from(u32_at(dict, i + 1)? as i32));
                i += 5;
            }
            30 => {
                // A real number: skip its nibbles.
                i += 1;
                while i < dict.len() && dict[i] & 0x0F != 0x0F && dict[i] >> 4 != 0x0F {
                    i += 1;
                }
                i += 1;
                operands.push(0);
            }
            32..=246 => {
                operands.push(i64::from(b) - 139);
                i += 1;
            }
            247..=250 => {
                operands.push((i64::from(b) - 247) * 256 + i64::from(*dict.get(i + 1)?) + 108);
                i += 2;
            }
            251..=254 => {
                operands.push(-(i64::from(b) - 251) * 256 - i64::from(*dict.get(i + 1)?) - 108);
                i += 2;
            }
            _ => i += 1,
        }
    }
    None
}

impl Cff {
    pub fn parse(data: &[u8]) -> Option<Cff> {
        let header = usize::from(*data.get(2)?);
        let (_, at) = index(data, header)?;
        let (tops, at) = index(data, at)?;
        let (strings, _) = index(data, at)?;
        let top = *tops.first()?;
        let cid = dict_value(top, 1230).is_some();
        let number = |op: u16, default: i64| {
            dict_value(top, op)
                .and_then(|v| v.last().copied())
                .unwrap_or(default)
        };
        let chars = usize::try_from(number(17, 0)).ok()?;
        let glyphs = usize::from(u16_at(data, chars)?);
        let charset = usize::try_from(number(15, 0)).ok()?;
        let mut sids: Vec<u16> = vec![0];
        if charset > 2 {
            let format = *data.get(charset)?;
            let mut p = charset + 1;
            while sids.len() < glyphs {
                if format == 0 {
                    sids.push(u16_at(data, p)?);
                    p += 2;
                } else {
                    let first = u16_at(data, p)?;
                    let left = if format == 1 {
                        p += 3;
                        usize::from(*data.get(p - 1)?)
                    } else {
                        p += 4;
                        usize::from(u16_at(data, p - 2)?)
                    };
                    for i in 0..=left {
                        if sids.len() >= glyphs {
                            break;
                        }
                        sids.push(first.wrapping_add(i as u16));
                    }
                }
            }
        }
        let name = |sid: u16| -> String {
            match STANDARD_STRINGS.split(' ').nth(usize::from(sid)) {
                Some(name) => name.to_owned(),
                None => strings
                    .get(usize::from(sid).wrapping_sub(391))
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .unwrap_or_default(),
            }
        };
        let names: Vec<String> = sids.iter().map(|&s| name(s)).collect();
        let mut encoding = HashMap::new();
        let at = usize::try_from(number(16, 0)).ok()?;
        if !cid && at > 1 {
            let format = *data.get(at)?;
            let mut p = at + 2;
            let count = usize::from(*data.get(at + 1)?);
            let mut glyph = 1;
            if format & 0x7F == 0 {
                for _ in 0..count {
                    let code = *data.get(p)?;
                    if let Some(n) = names.get(glyph) {
                        encoding.insert(code, n.clone());
                    }
                    glyph += 1;
                    p += 1;
                }
            } else {
                for _ in 0..count {
                    let first = *data.get(p)?;
                    let left = *data.get(p + 1)?;
                    p += 2;
                    for i in 0..=left {
                        if let Some(n) = names.get(glyph) {
                            encoding.insert(first.wrapping_add(i), n.clone());
                        }
                        glyph += 1;
                    }
                }
            }
        }
        Some(Cff {
            encoding,
            names,
            cid,
        })
    }
}

/// The `dup code /name put` entries of a Type 1 font program: of its clear text, or, when that
/// names no encoding at all, of the part `eexec` encrypts.
pub fn type1_encoding(data: &[u8]) -> HashMap<u8, String> {
    let end = data.windows(5).position(|w| w == b"eexec");
    let clear = &data[..end.unwrap_or(data.len().min(65_536))];
    let mut out = dup_entries(clear);
    if out.is_empty() && !clear.windows(16).any(|w| w == b"StandardEncoding") {
        if let Some(end) = end {
            out = dup_entries(&decrypt_eexec(&data[end + 5..]));
        }
    }
    out
}

/// The eexec encryption of the Type 1 font format, in binary or written in hexadecimal. Only
/// the dictionary before the glyph outlines is wanted, so no more than 64 KiB is read.
fn decrypt_eexec(data: &[u8]) -> Vec<u8> {
    let start = data
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(data.len());
    let data = &data[start..(start + 131_072).min(data.len())];
    let hexadecimal = data.len() >= 4 && data[..4].iter().all(u8::is_ascii_hexdigit);
    let cipher: Vec<u8> = if hexadecimal {
        let digits: Vec<u8> = data
            .iter()
            .filter_map(|&b| char::from(b).to_digit(16).map(|d| d as u8))
            .collect();
        digits.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect()
    } else {
        data.to_vec()
    };
    let mut key = 55_665u16;
    let mut plain: Vec<u8> = cipher
        .iter()
        .map(|&c| {
            let p = c ^ (key >> 8) as u8;
            key = u16::from(c)
                .wrapping_add(key)
                .wrapping_mul(52_845)
                .wrapping_add(22_719);
            p
        })
        .collect();
    plain.drain(..plain.len().min(4));
    let end = plain
        .windows(12)
        .position(|w| w == b"/CharStrings")
        .unwrap_or(plain.len());
    plain.truncate(end);
    plain
}

fn dup_entries(data: &[u8]) -> HashMap<u8, String> {
    let text = String::from_utf8_lossy(data);
    let mut out = HashMap::new();
    let mut words = text.split_ascii_whitespace();
    while let Some(word) = words.next() {
        if word == "dup" {
            let (Some(code), Some(name)) = (words.next(), words.next()) else {
                break;
            };
            if let (Ok(code), Some(name)) = (code.parse::<u8>(), name.strip_prefix('/')) {
                out.insert(code, name.to_owned());
            }
        }
    }
    out
}

/// The first 229 standard strings of CFF (Appendix A); the rest name expert glyphs and weights.
const STANDARD_STRINGS: &str = ".notdef space exclam quotedbl numbersign dollar percent ampersand quoteright parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde exclamdown cent sterling fraction yen florin section currency quotesingle quotedblleft guillemotleft guilsinglleft guilsinglright fi fl endash dagger daggerdbl periodcentered paragraph bullet quotesinglbase quotedblbase quotedblright guillemotright ellipsis perthousand questiondown grave acute circumflex tilde macron breve dotaccent dieresis ring cedilla hungarumlaut ogonek caron emdash AE ordfeminine Lslash Oslash OE ordmasculine ae dotlessi lslash oslash oe germandbls onesuperior logicalnot mu trademark Eth onehalf plusminus Thorn onequarter divide brokenbar degree thorn threequarters twosuperior registered minus eth multiply threesuperior copyright Aacute Acircumflex Adieresis Agrave Aring Atilde Ccedilla Eacute Ecircumflex Edieresis Egrave Iacute Icircumflex Idieresis Igrave Ntilde Oacute Ocircumflex Odieresis Ograve Otilde Scaron Uacute Ucircumflex Udieresis Ugrave Yacute Ydieresis Zcaron aacute acircumflex adieresis agrave aring atilde ccedilla eacute ecircumflex edieresis egrave iacute icircumflex idieresis igrave ntilde oacute ocircumflex odieresis ograve otilde scaron uacute ucircumflex udieresis ugrave yacute ydieresis zcaron";

#[cfg(test)]
mod type1_tests {
    use super::type1_encoding;

    fn encrypt(plain: &[u8]) -> Vec<u8> {
        let mut key = 55_665u16;
        [b"abcd".as_slice(), plain]
            .concat()
            .iter()
            .map(|&p| {
                let c = p ^ (key >> 8) as u8;
                key = u16::from(c)
                    .wrapping_add(key)
                    .wrapping_mul(52_845)
                    .wrapping_add(22_719);
                c
            })
            .collect()
    }

    #[test]
    fn an_encoding_held_only_in_the_encrypted_part_is_read() {
        let secret = encrypt(b"/Encoding 256 array dup 65 /alpha put dup 66 /beta put def");
        let mut binary = b"%!PS-AdobeFont currentfile eexec\n".to_vec();
        binary.extend_from_slice(&secret);
        let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let written = format!("%!PS-AdobeFont currentfile eexec\n{hex}");
        for program in [binary, written.into_bytes()] {
            let found = type1_encoding(&program);
            assert_eq!(found.get(&65).map(String::as_str), Some("alpha"));
            assert_eq!(found.get(&66).map(String::as_str), Some("beta"));
        }
    }
}
