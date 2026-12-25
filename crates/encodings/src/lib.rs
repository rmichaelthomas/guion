//! Guion's own text decoders.
//!
//! Every encoding the WHATWG Encoding Standard names is decoded by the standard's own decoder
//! algorithm, over tables generated at build time from the standard's index files (vendored in
//! `data/`). Labels are matched as the standard says: ASCII whitespace stripped at both ends,
//! ASCII case ignored. Decoding is lenient (an undefined sequence becomes U+FFFD) or strict (the
//! first undefined sequence is an error naming its byte offset). Only decoding: Guion writes
//! UTF-8.
//!
//! The [`Decoder`] is incremental: bytes may arrive in pieces of any size, which is how
//! `guion-xml` decodes a file as it reads it.
//!
//! Quoted-printable (RFC 2045 section 6.7) is in [`qp`].

#![forbid(unsafe_code)]

pub mod qp;

#[allow(clippy::unreadable_literal, dead_code)]
mod tables {
    include!(concat!(env!("OUT_DIR"), "/tables.rs"));
}

pub use tables::{LABELS, NAMES};

/// The CJK indexes, by pointer (zero where a pointer has no code point). Each is stored compressed,
/// as differences with their bytes gathered by position, and read on first use.
mod cjk {
    use std::sync::OnceLock;

    /// Undoes the packing for a table of `N`-byte code points.
    #[inline(never)]
    fn unpack(frame: &[u8], width: usize) -> Vec<u32> {
        let planes = guion_unicode::unpack(frame);
        let length = planes.len() / width;
        let mut code = 0u32;
        (0..length)
            .map(|at| {
                let mut bytes = [0u8; 4];
                for (plane, byte) in bytes.iter_mut().enumerate().take(width) {
                    *byte = planes[plane * length + at];
                }
                code = code.wrapping_add(u32::from_le_bytes(bytes));
                if width == 2 {
                    code &= 0xFFFF;
                }
                code
            })
            .collect()
    }

    macro_rules! narrow {
        ($name:ident, $file:literal) => {
            pub fn $name() -> &'static [u16] {
                static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
                TABLE.get_or_init(|| {
                    unpack(include_bytes!($file), 2)
                        .into_iter()
                        .map(|code| code as u16)
                        .collect()
                })
            }
        };
    }

    narrow!(jis0208, "generated/jis0208.zst");
    narrow!(jis0212, "generated/jis0212.zst");
    narrow!(euc_kr, "generated/euc_kr.zst");
    narrow!(gb18030, "generated/gb18030.zst");

    pub fn big5() -> &'static [u32] {
        static TABLE: OnceLock<Vec<u32>> = OnceLock::new();
        TABLE.get_or_init(|| unpack(include_bytes!("generated/big5.zst"), 4))
    }
}

/// One encoding of the standard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Be,
    Utf16Le,
    /// A legacy single-byte encoding: its position in [`single_byte_names`].
    SingleByte(u8),
    /// ISO-8859-8-I decodes as ISO-8859-8 (the standard differs only in its name).
    Iso8859_8I,
    Gbk,
    Gb18030,
    Big5,
    EucJp,
    Iso2022Jp,
    ShiftJis,
    EucKr,
    Replacement,
    XUserDefined,
}

/// The single-byte encodings, by index name (`windows-1252`, ...), in [`Encoding::SingleByte`] order.
pub fn single_byte_names() -> &'static [&'static str] {
    &tables::SINGLE_BYTE_NAMES
}

impl Encoding {
    /// The encoding a label names, matched as the standard says, or `None`.
    pub fn for_label(label: &str) -> Option<Encoding> {
        let trimmed = label.trim_matches(|c| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' '));
        let lower = trimmed.to_ascii_lowercase();
        let found = tables::LABELS
            .binary_search_by(|(candidate, _)| (*candidate).cmp(lower.as_str()))
            .ok()?;
        Encoding::for_name(tables::LABELS[found].1)
    }

    /// The encoding with this exact standard name (`UTF-8`, `Shift_JIS`, ...).
    pub fn for_name(name: &str) -> Option<Encoding> {
        Some(match name {
            "UTF-8" => Encoding::Utf8,
            "UTF-16BE" => Encoding::Utf16Be,
            "UTF-16LE" => Encoding::Utf16Le,
            "ISO-8859-8-I" => Encoding::Iso8859_8I,
            "GBK" => Encoding::Gbk,
            "gb18030" => Encoding::Gb18030,
            "Big5" => Encoding::Big5,
            "EUC-JP" => Encoding::EucJp,
            "ISO-2022-JP" => Encoding::Iso2022Jp,
            "Shift_JIS" => Encoding::ShiftJis,
            "EUC-KR" => Encoding::EucKr,
            "replacement" => Encoding::Replacement,
            "x-user-defined" => Encoding::XUserDefined,
            other => {
                let lower = other.to_ascii_lowercase();
                let index = tables::SINGLE_BYTE_NAMES
                    .iter()
                    .position(|candidate| *candidate == lower)?;
                Encoding::SingleByte(index as u8)
            }
        })
    }

    /// The standard's name for the encoding.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Be => "UTF-16BE",
            Encoding::Utf16Le => "UTF-16LE",
            Encoding::Iso8859_8I => "ISO-8859-8-I",
            Encoding::Gbk => "GBK",
            Encoding::Gb18030 => "gb18030",
            Encoding::Big5 => "Big5",
            Encoding::EucJp => "EUC-JP",
            Encoding::Iso2022Jp => "ISO-2022-JP",
            Encoding::ShiftJis => "Shift_JIS",
            Encoding::EucKr => "EUC-KR",
            Encoding::Replacement => "replacement",
            Encoding::XUserDefined => "x-user-defined",
            Encoding::SingleByte(index) => {
                let lower = tables::SINGLE_BYTE_NAMES[index as usize];
                tables::NAMES
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(lower))
                    .copied()
                    .unwrap_or(lower)
            }
        }
    }

    /// Whether every byte below 0x80 decodes to itself and nothing else does (so an ASCII
    /// document declaring this encoding reads the same under it as under UTF-8).
    pub fn is_ascii_compatible(self) -> bool {
        !matches!(
            self,
            Encoding::Utf16Be | Encoding::Utf16Le | Encoding::Iso2022Jp | Encoding::Replacement
        )
    }
}

/// A sequence the encoding does not define, at `offset` bytes into the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError {
    pub offset: u64,
}

/// Decodes all of `data`. Lenient: an undefined sequence becomes U+FFFD. A byte order mark that
/// matches the encoding (UTF-8, UTF-16BE, UTF-16LE) is dropped; one that does not is decoded as text.
pub fn decode(data: &[u8], encoding: Encoding) -> String {
    let mut out = String::with_capacity(data.len());
    let mut decoder = Decoder::new(encoding);
    // Lenient decoding cannot fail.
    let _ = decoder.decode(data, true, &mut out, false);
    out
}

/// Decodes all of `data`, failing at the first undefined sequence.
pub fn decode_strict(data: &[u8], encoding: Encoding) -> Result<String, DecodeError> {
    let mut out = String::with_capacity(data.len());
    let mut decoder = Decoder::new(encoding);
    decoder.decode(data, true, &mut out, true)?;
    Ok(out)
}

enum Step {
    Continue,
    Emit(u32),
    Emit2(u32, u32),
    Error,
    Finished,
}

/// An incremental decoder: the standard's decoder state for one encoding, fed bytes in pieces.
#[derive(Clone, Debug)]
pub struct Decoder {
    encoding: Encoding,
    /// Bytes the algorithm put back ("prepend to the stream"), read before new input.
    pushback: Vec<(u8, u64)>,
    /// Offset of the next new input byte.
    offset: u64,
    /// Offset of the first byte of the sequence being decoded.
    sequence_start: u64,
    /// Offset of the byte being decoded.
    current: u64,
    idle: bool,
    bom_checked: bool,
    bom_pending: Vec<u8>,
    // UTF-8
    utf8_code_point: u32,
    utf8_seen: u8,
    utf8_needed: u8,
    utf8_lower: u8,
    utf8_upper: u8,
    // UTF-16
    utf16_lead_byte: Option<u8>,
    utf16_lead_surrogate: Option<u16>,
    // gb18030 / Big5 / EUC-JP / Shift_JIS / EUC-KR
    first: u8,
    second: u8,
    third: u8,
    lead: u8,
    jis0212: bool,
    // ISO-2022-JP
    iso_state: IsoState,
    iso_output_state: IsoState,
    iso_output: bool,
    // replacement
    replacement_done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IsoState {
    Ascii,
    Roman,
    Katakana,
    LeadByte,
    TrailByte,
    EscapeStart,
    Escape,
}

fn is_ascii(byte: u8) -> bool {
    byte < 0x80
}

impl Decoder {
    pub fn new(encoding: Encoding) -> Self {
        Decoder {
            encoding,
            pushback: Vec::new(),
            offset: 0,
            sequence_start: 0,
            current: 0,
            idle: true,
            bom_checked: !matches!(
                encoding,
                Encoding::Utf8 | Encoding::Utf16Be | Encoding::Utf16Le
            ),
            bom_pending: Vec::new(),
            utf8_code_point: 0,
            utf8_seen: 0,
            utf8_needed: 0,
            utf8_lower: 0x80,
            utf8_upper: 0xBF,
            utf16_lead_byte: None,
            utf16_lead_surrogate: None,
            first: 0,
            second: 0,
            third: 0,
            lead: 0,
            jis0212: false,
            iso_state: IsoState::Ascii,
            iso_output_state: IsoState::Ascii,
            iso_output: false,
            replacement_done: false,
        }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Bytes read so far.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Decodes `input` onto `out`. `last` says no more input follows, so a sequence left open is an
    /// error. With `strict`, the first error stops decoding and is returned; otherwise each error
    /// writes U+FFFD.
    pub fn decode(
        &mut self,
        input: &[u8],
        last: bool,
        out: &mut String,
        strict: bool,
    ) -> Result<(), DecodeError> {
        let mut input = input;
        if !self.bom_checked {
            let bom: &[u8] = match self.encoding {
                Encoding::Utf8 => &[0xEF, 0xBB, 0xBF],
                Encoding::Utf16Be => &[0xFE, 0xFF],
                _ => &[0xFF, 0xFE],
            };
            while self.bom_pending.len() < bom.len() && !input.is_empty() {
                self.bom_pending.push(input[0]);
                input = &input[1..];
            }
            if self.bom_pending.len() < bom.len() && !last && bom.starts_with(&self.bom_pending) {
                return Ok(());
            }
            self.bom_checked = true;
            let pending = std::mem::take(&mut self.bom_pending);
            let start = self.offset;
            self.offset += pending.len() as u64;
            if pending != bom {
                self.pushback = pending
                    .into_iter()
                    .enumerate()
                    .map(|(index, byte)| (byte, start + index as u64))
                    .collect();
            }
        }
        // A fast path for long ASCII runs and UTF-8 text.
        if self.encoding == Encoding::Utf8 && self.pushback.is_empty() && self.utf8_needed == 0 {
            match std::str::from_utf8(input) {
                Ok(text) => {
                    out.push_str(text);
                    self.offset += input.len() as u64;
                    return Ok(());
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    // Safe: from_utf8 validated this prefix.
                    out.push_str(std::str::from_utf8(&input[..valid]).unwrap());
                    self.offset += valid as u64;
                    input = &input[valid..];
                }
            }
        }
        // Single-byte encodings and x-user-defined keep ASCII as it is and hold no state between
        // bytes, so a run of ASCII is copied whole.
        let stateless = matches!(
            self.encoding,
            Encoding::SingleByte(_) | Encoding::Iso8859_8I | Encoding::XUserDefined
        );
        let mut position = 0usize;
        loop {
            if stateless && self.pushback.is_empty() && position < input.len() {
                let run = input[position..]
                    .iter()
                    .position(|byte| *byte >= 0x80)
                    .unwrap_or(input.len() - position);
                if run > 0 {
                    // Safe to unwrap: every byte of the run is ASCII.
                    out.push_str(std::str::from_utf8(&input[position..position + run]).unwrap());
                    position += run;
                    self.offset += run as u64;
                    self.idle = true;
                    continue;
                }
            }
            let (byte, at) = if !self.pushback.is_empty() {
                let (byte, at) = self.pushback.remove(0);
                (Some(byte), at)
            } else if position < input.len() {
                let byte = input[position];
                position += 1;
                let at = self.offset;
                self.offset += 1;
                (Some(byte), at)
            } else if last {
                (None, self.offset)
            } else {
                return Ok(());
            };
            self.current = at;
            if self.idle {
                self.sequence_start = at;
            }
            let step = self.step(byte);
            match step {
                Step::Continue => {
                    self.idle = false;
                }
                Step::Emit(code) => {
                    self.idle = true;
                    push_code(out, code);
                }
                Step::Emit2(a, b) => {
                    self.idle = true;
                    push_code(out, a);
                    push_code(out, b);
                }
                Step::Error => {
                    let error_at = self.sequence_start;
                    self.idle = true;
                    if strict {
                        return Err(DecodeError { offset: error_at });
                    }
                    out.push('\u{FFFD}');
                }
                Step::Finished => return Ok(()),
            }
        }
    }

    /// Puts bytes back in stream order before anything already put back; the last of them is the
    /// byte just read.
    fn prepend(&mut self, bytes: &[u8], _at: u64) {
        let last = self.current;
        let count = bytes.len() as u64;
        let mut items: Vec<(u8, u64)> = bytes
            .iter()
            .enumerate()
            .map(|(index, byte)| (*byte, (last + index as u64 + 1).saturating_sub(count)))
            .collect();
        items.append(&mut self.pushback);
        self.pushback = items;
    }

    fn step(&mut self, byte: Option<u8>) -> Step {
        match self.encoding {
            Encoding::Utf8 => self.utf8(byte),
            Encoding::Utf16Be => self.utf16(byte, true),
            Encoding::Utf16Le => self.utf16(byte, false),
            Encoding::SingleByte(index) => {
                single_byte(tables::SINGLE_BYTE_TABLES[index as usize], byte)
            }
            Encoding::Iso8859_8I => single_byte(&tables::SB_ISO_8859_8, byte),
            Encoding::Gbk | Encoding::Gb18030 => self.gb18030(byte),
            Encoding::Big5 => self.big5(byte),
            Encoding::EucJp => self.euc_jp(byte),
            Encoding::Iso2022Jp => self.iso_2022_jp(byte),
            Encoding::ShiftJis => self.shift_jis(byte),
            Encoding::EucKr => self.euc_kr(byte),
            Encoding::Replacement => match byte {
                None => Step::Finished,
                Some(_) if !self.replacement_done => {
                    self.replacement_done = true;
                    Step::Error
                }
                Some(_) => Step::Continue,
            },
            Encoding::XUserDefined => match byte {
                None => Step::Finished,
                Some(b) if is_ascii(b) => Step::Emit(b as u32),
                Some(b) => Step::Emit(0xF780 + b as u32 - 0x80),
            },
        }
    }

    fn utf8(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.utf8_needed != 0 {
                self.utf8_needed = 0;
                self.utf8_seen = 0;
                self.utf8_code_point = 0;
                return Step::Error;
            }
            return Step::Finished;
        };
        if self.utf8_needed == 0 {
            match b {
                0x00..=0x7F => return Step::Emit(b as u32),
                0xC2..=0xDF => {
                    self.utf8_needed = 1;
                    self.utf8_code_point = (b & 0x1F) as u32;
                }
                0xE0..=0xEF => {
                    if b == 0xE0 {
                        self.utf8_lower = 0xA0;
                    }
                    if b == 0xED {
                        self.utf8_upper = 0x9F;
                    }
                    self.utf8_needed = 2;
                    self.utf8_code_point = (b & 0xF) as u32;
                }
                0xF0..=0xF4 => {
                    if b == 0xF0 {
                        self.utf8_lower = 0x90;
                    }
                    if b == 0xF4 {
                        self.utf8_upper = 0x8F;
                    }
                    self.utf8_needed = 3;
                    self.utf8_code_point = (b & 0x7) as u32;
                }
                _ => return Step::Error,
            }
            return Step::Continue;
        }
        if b < self.utf8_lower || b > self.utf8_upper {
            self.utf8_code_point = 0;
            self.utf8_needed = 0;
            self.utf8_seen = 0;
            self.utf8_lower = 0x80;
            self.utf8_upper = 0xBF;
            let at = self.offset.saturating_sub(1);
            self.prepend(&[b], at);
            return Step::Error;
        }
        self.utf8_lower = 0x80;
        self.utf8_upper = 0xBF;
        self.utf8_code_point = (self.utf8_code_point << 6) | (b & 0x3F) as u32;
        self.utf8_seen += 1;
        if self.utf8_seen != self.utf8_needed {
            return Step::Continue;
        }
        let code = self.utf8_code_point;
        self.utf8_code_point = 0;
        self.utf8_needed = 0;
        self.utf8_seen = 0;
        Step::Emit(code)
    }

    fn utf16(&mut self, byte: Option<u8>, big_endian: bool) -> Step {
        let Some(b) = byte else {
            if self.utf16_lead_byte.is_some() || self.utf16_lead_surrogate.is_some() {
                self.utf16_lead_byte = None;
                self.utf16_lead_surrogate = None;
                return Step::Error;
            }
            return Step::Finished;
        };
        let Some(lead) = self.utf16_lead_byte else {
            self.utf16_lead_byte = Some(b);
            return Step::Continue;
        };
        self.utf16_lead_byte = None;
        let unit: u16 = if big_endian {
            ((lead as u16) << 8) | b as u16
        } else {
            ((b as u16) << 8) | lead as u16
        };
        if let Some(surrogate) = self.utf16_lead_surrogate.take() {
            if (0xDC00..=0xDFFF).contains(&unit) {
                return Step::Emit(
                    0x10000 + (((surrogate as u32) - 0xD800) << 10) + (unit as u32 - 0xDC00),
                );
            }
            let byte1 = (unit >> 8) as u8;
            let byte2 = (unit & 0xFF) as u8;
            let at = self.offset.saturating_sub(2);
            if big_endian {
                self.prepend(&[byte1, byte2], at);
            } else {
                self.prepend(&[byte2, byte1], at);
            }
            return Step::Error;
        }
        if (0xD800..=0xDBFF).contains(&unit) {
            self.utf16_lead_surrogate = Some(unit);
            return Step::Continue;
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            return Step::Error;
        }
        Step::Emit(unit as u32)
    }

    fn gb18030(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.first == 0 && self.second == 0 && self.third == 0 {
                return Step::Finished;
            }
            self.first = 0;
            self.second = 0;
            self.third = 0;
            return Step::Error;
        };
        let at = self.offset.saturating_sub(1);
        if self.third != 0 {
            if !(0x30..=0x39).contains(&b) {
                let (second, third) = (self.second, self.third);
                self.prepend(&[second, third, b], at);
                self.first = 0;
                self.second = 0;
                self.third = 0;
                return Step::Error;
            }
            let pointer = (self.first as u32 - 0x81) * (10 * 126 * 10)
                + (self.second as u32 - 0x30) * (10 * 126)
                + (self.third as u32 - 0x81) * 10
                + b as u32
                - 0x30;
            self.first = 0;
            self.second = 0;
            self.third = 0;
            return match gb18030_ranges_code_point(pointer) {
                Some(code) => Step::Emit(code),
                None => Step::Error,
            };
        }
        if self.second != 0 {
            if (0x81..=0xFE).contains(&b) {
                self.third = b;
                return Step::Continue;
            }
            let second = self.second;
            self.prepend(&[second, b], at);
            self.first = 0;
            self.second = 0;
            return Step::Error;
        }
        if self.first != 0 {
            if (0x30..=0x39).contains(&b) {
                self.second = b;
                return Step::Continue;
            }
            let lead = self.first as u32;
            self.first = 0;
            let offset = if b < 0x7F { 0x40 } else { 0x41 };
            let pointer = if (0x40..=0x7E).contains(&b) || (0x80..=0xFE).contains(&b) {
                Some((lead - 0x81) * 190 + (b as u32 - offset))
            } else {
                None
            };
            let code = pointer.and_then(|p| lookup_u16(cjk::gb18030(), p));
            if let Some(code) = code {
                return Step::Emit(code);
            }
            if is_ascii(b) {
                self.prepend(&[b], at);
            }
            return Step::Error;
        }
        if is_ascii(b) {
            return Step::Emit(b as u32);
        }
        if b == 0x80 {
            return Step::Emit(0x20AC);
        }
        if (0x81..=0xFE).contains(&b) {
            self.first = b;
            return Step::Continue;
        }
        Step::Error
    }

    fn big5(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.lead != 0 {
                self.lead = 0;
                return Step::Error;
            }
            return Step::Finished;
        };
        if self.lead != 0 {
            let lead = self.lead as u32;
            self.lead = 0;
            let offset = if b < 0x7F { 0x40 } else { 0x62 };
            let pointer = if (0x40..=0x7E).contains(&b) || (0xA1..=0xFE).contains(&b) {
                Some((lead - 0x81) * 157 + (b as u32 - offset))
            } else {
                None
            };
            match pointer {
                Some(1133) => return Step::Emit2(0x00CA, 0x0304),
                Some(1135) => return Step::Emit2(0x00CA, 0x030C),
                Some(1164) => return Step::Emit2(0x00EA, 0x0304),
                Some(1166) => return Step::Emit2(0x00EA, 0x030C),
                _ => {}
            }
            let code = pointer.and_then(|p| {
                let value = *cjk::big5().get(p as usize)?;
                (value != 0).then_some(value)
            });
            if let Some(code) = code {
                return Step::Emit(code);
            }
            if is_ascii(b) {
                let at = self.offset.saturating_sub(1);
                self.prepend(&[b], at);
            }
            return Step::Error;
        }
        if is_ascii(b) {
            return Step::Emit(b as u32);
        }
        if (0x81..=0xFE).contains(&b) {
            self.lead = b;
            return Step::Continue;
        }
        Step::Error
    }

    fn euc_jp(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.lead != 0 {
                self.lead = 0;
                return Step::Error;
            }
            return Step::Finished;
        };
        if self.lead == 0x8E && (0xA1..=0xDF).contains(&b) {
            self.lead = 0;
            return Step::Emit(0xFF61 - 0xA1 + b as u32);
        }
        if self.lead == 0x8F && (0xA1..=0xFE).contains(&b) {
            self.jis0212 = true;
            self.lead = b;
            return Step::Continue;
        }
        if self.lead != 0 {
            let lead = self.lead as u32;
            self.lead = 0;
            let mut code = None;
            if (0xA1..=0xFE).contains(&lead) && (0xA1..=0xFE).contains(&b) {
                let pointer = (lead - 0xA1) * 94 + b as u32 - 0xA1;
                code = if self.jis0212 {
                    lookup_u16(cjk::jis0212(), pointer)
                } else {
                    lookup_u16(cjk::jis0208(), pointer)
                };
            }
            self.jis0212 = false;
            if let Some(code) = code {
                return Step::Emit(code);
            }
            if is_ascii(b) {
                let at = self.offset.saturating_sub(1);
                self.prepend(&[b], at);
            }
            return Step::Error;
        }
        if is_ascii(b) {
            return Step::Emit(b as u32);
        }
        if b == 0x8E || b == 0x8F || (0xA1..=0xFE).contains(&b) {
            self.lead = b;
            return Step::Continue;
        }
        Step::Error
    }

    fn iso_2022_jp(&mut self, byte: Option<u8>) -> Step {
        let at = self.offset.saturating_sub(1);
        match self.iso_state {
            IsoState::Ascii => match byte {
                Some(0x1B) => {
                    self.iso_state = IsoState::EscapeStart;
                    Step::Continue
                }
                Some(b) if b <= 0x7F && b != 0x0E && b != 0x0F => {
                    self.iso_output = false;
                    Step::Emit(b as u32)
                }
                None => Step::Finished,
                Some(_) => {
                    self.iso_output = false;
                    Step::Error
                }
            },
            IsoState::Roman => match byte {
                Some(0x1B) => {
                    self.iso_state = IsoState::EscapeStart;
                    Step::Continue
                }
                Some(0x5C) => {
                    self.iso_output = false;
                    Step::Emit(0xA5)
                }
                Some(0x7E) => {
                    self.iso_output = false;
                    Step::Emit(0x203E)
                }
                Some(b) if b <= 0x7F && b != 0x0E && b != 0x0F => {
                    self.iso_output = false;
                    Step::Emit(b as u32)
                }
                None => Step::Finished,
                Some(_) => {
                    self.iso_output = false;
                    Step::Error
                }
            },
            IsoState::Katakana => match byte {
                Some(0x1B) => {
                    self.iso_state = IsoState::EscapeStart;
                    Step::Continue
                }
                Some(b) if (0x21..=0x5F).contains(&b) => {
                    self.iso_output = false;
                    Step::Emit(0xFF61 - 0x21 + b as u32)
                }
                None => Step::Finished,
                Some(_) => {
                    self.iso_output = false;
                    Step::Error
                }
            },
            IsoState::LeadByte => match byte {
                Some(0x1B) => {
                    self.iso_state = IsoState::EscapeStart;
                    Step::Continue
                }
                Some(b) if (0x21..=0x7E).contains(&b) => {
                    self.iso_output = false;
                    self.lead = b;
                    self.iso_state = IsoState::TrailByte;
                    Step::Continue
                }
                None => Step::Finished,
                Some(_) => {
                    self.iso_output = false;
                    Step::Error
                }
            },
            IsoState::TrailByte => match byte {
                Some(0x1B) => {
                    self.iso_state = IsoState::EscapeStart;
                    self.lead = 0;
                    Step::Error
                }
                Some(b) if (0x21..=0x7E).contains(&b) => {
                    self.iso_state = IsoState::LeadByte;
                    let pointer = (self.lead as u32 - 0x21) * 94 + b as u32 - 0x21;
                    self.lead = 0;
                    match lookup_u16(cjk::jis0208(), pointer) {
                        Some(code) => Step::Emit(code),
                        None => Step::Error,
                    }
                }
                None => {
                    self.iso_state = IsoState::LeadByte;
                    self.lead = 0;
                    Step::Error
                }
                Some(_) => {
                    self.iso_state = IsoState::LeadByte;
                    self.lead = 0;
                    Step::Error
                }
            },
            IsoState::EscapeStart => match byte {
                Some(b) if b == 0x24 || b == 0x28 => {
                    self.lead = b;
                    self.iso_state = IsoState::Escape;
                    Step::Continue
                }
                other => {
                    if let Some(b) = other {
                        self.prepend(&[b], at);
                    }
                    self.iso_output = false;
                    self.iso_state = self.iso_output_state;
                    Step::Error
                }
            },
            IsoState::Escape => {
                let lead = self.lead;
                self.lead = 0;
                let state = match (lead, byte) {
                    (0x28, Some(0x42)) => Some(IsoState::Ascii),
                    (0x28, Some(0x4A)) => Some(IsoState::Roman),
                    (0x28, Some(0x49)) => Some(IsoState::Katakana),
                    (0x24, Some(0x40 | 0x42)) => Some(IsoState::LeadByte),
                    _ => None,
                };
                if let Some(state) = state {
                    self.iso_state = state;
                    self.iso_output_state = state;
                    let output = self.iso_output;
                    self.iso_output = true;
                    return if output { Step::Error } else { Step::Continue };
                }
                match byte {
                    None => self.prepend(&[lead], at),
                    Some(b) => self.prepend(&[lead, b], at),
                }
                self.iso_output = false;
                self.iso_state = self.iso_output_state;
                Step::Error
            }
        }
    }

    fn shift_jis(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.lead != 0 {
                self.lead = 0;
                return Step::Error;
            }
            return Step::Finished;
        };
        if self.lead != 0 {
            let lead = self.lead as u32;
            self.lead = 0;
            let offset = if b < 0x7F { 0x40 } else { 0x41 };
            let lead_offset = if lead < 0xA0 { 0x81 } else { 0xC1 };
            let pointer = if (0x40..=0x7E).contains(&b) || (0x80..=0xFC).contains(&b) {
                Some((lead - lead_offset) * 188 + b as u32 - offset)
            } else {
                None
            };
            if let Some(pointer) = pointer {
                if (8836..=10715).contains(&pointer) {
                    return Step::Emit(0xE000 - 8836 + pointer);
                }
            }
            if let Some(code) = pointer.and_then(|p| lookup_u16(cjk::jis0208(), p)) {
                return Step::Emit(code);
            }
            if is_ascii(b) {
                let at = self.offset.saturating_sub(1);
                self.prepend(&[b], at);
            }
            return Step::Error;
        }
        if is_ascii(b) || b == 0x80 {
            return Step::Emit(b as u32);
        }
        if (0xA1..=0xDF).contains(&b) {
            return Step::Emit(0xFF61 - 0xA1 + b as u32);
        }
        if (0x81..=0x9F).contains(&b) || (0xE0..=0xFC).contains(&b) {
            self.lead = b;
            return Step::Continue;
        }
        Step::Error
    }

    fn euc_kr(&mut self, byte: Option<u8>) -> Step {
        let Some(b) = byte else {
            if self.lead != 0 {
                self.lead = 0;
                return Step::Error;
            }
            return Step::Finished;
        };
        if self.lead != 0 {
            let lead = self.lead as u32;
            self.lead = 0;
            let pointer = if (0x41..=0xFE).contains(&b) {
                Some((lead - 0x81) * 190 + (b as u32 - 0x41))
            } else {
                None
            };
            if let Some(code) = pointer.and_then(|p| lookup_u16(cjk::euc_kr(), p)) {
                return Step::Emit(code);
            }
            if is_ascii(b) {
                let at = self.offset.saturating_sub(1);
                self.prepend(&[b], at);
            }
            return Step::Error;
        }
        if is_ascii(b) {
            return Step::Emit(b as u32);
        }
        if (0x81..=0xFE).contains(&b) {
            self.lead = b;
            return Step::Continue;
        }
        Step::Error
    }
}

fn single_byte(table: &[u16; 128], byte: Option<u8>) -> Step {
    match byte {
        None => Step::Finished,
        Some(b) if is_ascii(b) => Step::Emit(b as u32),
        Some(b) => match table[(b - 0x80) as usize] {
            0 => Step::Error,
            code => Step::Emit(code as u32),
        },
    }
}

fn lookup_u16(table: &[u16], pointer: u32) -> Option<u32> {
    match table.get(pointer as usize) {
        Some(0) | None => None,
        Some(value) => Some(*value as u32),
    }
}

/// The standard's "index gb18030 ranges code point".
fn gb18030_ranges_code_point(pointer: u32) -> Option<u32> {
    if (pointer > 39419 && pointer < 189000) || pointer > 1237575 {
        return None;
    }
    if pointer == 7457 {
        return Some(0xE7C7);
    }
    let ranges = &tables::GB18030_RANGES;
    let index = match ranges.binary_search_by(|(start, _)| start.cmp(&pointer)) {
        Ok(index) => index,
        Err(0) => return None,
        Err(index) => index - 1,
    };
    let (offset, code_offset) = ranges[index];
    Some(code_offset + pointer - offset)
}

fn push_code(out: &mut String, code: u32) {
    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_resolve_as_the_standard_says() {
        assert_eq!(
            Encoding::for_label(" Latin1\n").unwrap().name(),
            "windows-1252"
        );
        assert_eq!(Encoding::for_label("sjis").unwrap(), Encoding::ShiftJis);
        assert_eq!(Encoding::for_label("utf8").unwrap(), Encoding::Utf8);
        assert!(Encoding::for_label("utf-7").is_none());
    }

    #[test]
    fn strict_reports_the_offset() {
        assert_eq!(
            decode_strict(b"ab\xFFc", Encoding::Utf8),
            Err(DecodeError { offset: 2 })
        );
        assert_eq!(decode(b"ab\xFFc", Encoding::Utf8), "ab\u{FFFD}c");
    }
}
