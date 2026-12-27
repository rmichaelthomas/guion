//! The formatting of a `.doc`: the style sheet and the pages of character and paragraph
//! properties of Word 97 and later, and of Word 6 and 95.

use guion_sort::ColdSort as _;
use std::collections::{HashMap, HashSet};

use guion_encodings::{decode, Encoding};

use crate::doc::{u16_at, u32_at};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Format {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Half points; 0 when the document does not say.
    pub half_points: u16,
    pub font: String,
    pub color: String,
}

/// What a run of character properties says besides how the text looks.
#[derive(Clone, Default)]
pub(crate) struct Special {
    pub deleted: bool,
    pub symbol: Option<char>,
}

/// What a paragraph says of its place in a table. Word 6 and 95 are not asked.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum InTable {
    #[default]
    No,
    /// Part of a cell.
    Cell,
    /// The mark that ends a row.
    RowEnd,
}

struct Style {
    base: u16,
    /// The built-in number: 1 to 9 are the headings.
    sti: u16,
    name: String,
    characters: Vec<u8>,
}

/// A span of file positions with one run of character properties.
struct Span {
    from: u32,
    to: u32,
    /// The run's properties, in the WordDocument stream.
    at: usize,
    length: usize,
}

pub(crate) struct Sheet<'a> {
    word: &'a [u8],
    /// Word 6 and 95: one byte to a property's name, and 8-bit text.
    pub old: bool,
    styles: Vec<Option<Style>>,
    pub fonts: Vec<String>,
    /// Each font's Windows character set.
    charsets: Vec<u8>,
    characters: Vec<Span>,
    /// Spans of file positions, the paragraph style of each, and how it stands in a table.
    paragraphs: Vec<(u32, u32, u16, InTable)>,
    style_formats: HashMap<u16, Format>,
    pub formats: Vec<Format>,
    known: HashMap<Format, u32>,
}

const COLORS: [&str; 17] = [
    "", "#000000", "#0000ff", "#00ffff", "#00ff00", "#ff00ff", "#ff0000", "#ffff00", "#ffffff",
    "#000080", "#008080", "#008000", "#800080", "#800000", "#808000", "#808080", "#c0c0c0",
];

/// The pages a table of page numbers names, each once.
fn pages<'w>(word: &'w [u8], bins: &[u8], old: bool) -> Vec<&'w [u8]> {
    let each = if old { 2 } else { 4 };
    let count = bins.len().saturating_sub(4) / (4 + each);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for i in 0..count {
        let at = (count + 1) * 4 + i * each;
        let number = if old {
            u32::from(u16_at(bins, at))
        } else {
            u32_at(bins, at) & 0x3F_FFFF
        };
        if seen.insert(number) {
            let start = number as usize * 512;
            out.extend(word.get(start..start + 512));
        }
    }
    out
}

/// The property changes of a list, each with its operand.
fn sprms(mut list: &[u8], old: bool) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let (code, head, size) = if old {
            let code = u16::from(*list.first()?);
            let counted = || 1 + usize::from(list.get(1).copied().unwrap_or(0));
            let size = match code {
                65..=67 | 71 | 75 | 85..=92 | 94 | 98 | 100 | 101 | 102 | 104 | 117 | 118 => 1,
                69 | 72 | 80 | 93 | 96 | 97 | 99 | 105 | 106 => 2,
                73 | 95 => 3,
                70 => 4,
                83 => 0,
                68 | 74 | 79 | 81 | 82 | 103 | 108 | 109 => counted(),
                // A change this does not know the length of ends the list.
                _ => return None,
            };
            (code, 1, size)
        } else {
            if list.len() < 2 {
                return None;
            }
            let code = u16_at(list, 0);
            let size = match code >> 13 {
                0 | 1 => 1,
                2 | 4 | 5 => 2,
                3 => 4,
                7 => 3,
                _ => 1 + usize::from(list.get(2).copied().unwrap_or(0)),
            };
            (code, 2, size)
        };
        let operand = list.get(head..head + size)?;
        list = &list[head + size..];
        Some((code, operand))
    })
}

fn in_table(list: &[u8], old: bool) -> InTable {
    let mut place = InTable::No;
    if !old {
        for (code, operand) in sprms(list, old) {
            match (code, operand.first()) {
                (0x2417, Some(1..)) => return InTable::RowEnd,
                (0x2416, Some(1..)) => place = InTable::Cell,
                _ => {}
            }
        }
    }
    place
}

impl<'a> Sheet<'a> {
    pub fn read(
        word: &'a [u8],
        stylesheet: &[u8],
        font_table: &[u8],
        character_pages: &[u8],
        paragraph_pages: &[u8],
        old: bool,
    ) -> Sheet<'a> {
        let (fonts, charsets) = fonts(font_table, old);
        let mut sheet = Sheet {
            word,
            old,
            styles: styles(stylesheet, old),
            fonts,
            charsets,
            characters: Vec::new(),
            paragraphs: Vec::new(),
            style_formats: HashMap::new(),
            formats: vec![Format::default()],
            known: HashMap::from([(Format::default(), 0)]),
        };
        let base = |page: &[u8]| page.as_ptr() as usize - word.as_ptr() as usize;
        for page in pages(word, character_pages, old) {
            let runs = usize::from(page[511]).min(101);
            for run in 0..runs {
                let offset = usize::from(page[(runs + 1) * 4 + run]) * 2;
                let (at, length) = if offset == 0 || offset >= 511 {
                    (0, 0)
                } else {
                    let length = usize::from(page[offset]).min(510 - offset);
                    (base(page) + offset + 1, length)
                };
                sheet.characters.push(Span {
                    from: u32_at(page, run * 4),
                    to: u32_at(page, run * 4 + 4),
                    at,
                    length,
                });
            }
        }
        let entry = if old { 7 } else { 13 };
        for page in pages(word, paragraph_pages, old) {
            let runs = usize::from(page[511]).min(510 / (4 + entry));
            for run in 0..runs {
                let offset = usize::from(page[(runs + 1) * 4 + run * entry]) * 2;
                // The length is in words, after a zero when it needs the whole byte.
                let start = match page.get(offset) {
                    Some(0) if offset != 0 => offset + 2,
                    _ => offset + 1,
                };
                let (istd, place) = if offset == 0 || start + 2 > 511 {
                    (0, InTable::No)
                } else {
                    let end = match page[offset] {
                        0 => start + 2 * usize::from(page[offset + 1]),
                        words => offset + 2 * usize::from(words),
                    };
                    let list = page.get(start + 2..end.min(511)).unwrap_or(&[]);
                    (u16_at(page, start), in_table(list, old))
                };
                sheet.paragraphs.push((
                    u32_at(page, run * 4),
                    u32_at(page, run * 4 + 4),
                    istd,
                    place,
                ));
            }
        }
        sheet.characters.cold_sort_by_key(|s| s.from);
        sheet.paragraphs.cold_sort_by_key(|p| p.0);
        sheet
    }

    pub fn paragraph_style(&self, fc: u32) -> u16 {
        self.paragraph(fc).0
    }

    pub fn in_table(&self, fc: u32) -> InTable {
        self.paragraph(fc).1
    }

    fn paragraph(&self, fc: u32) -> (u16, InTable) {
        let at = self.paragraphs.partition_point(|p| p.0 <= fc);
        match at.checked_sub(1).map(|i| self.paragraphs[i]) {
            Some((_, to, istd, place)) if fc < to => (istd, place),
            _ => (0, InTable::No),
        }
    }

    /// A style's name and, for a heading, its level.
    pub fn style(&self, istd: u16) -> (&str, usize) {
        match self.styles.get(usize::from(istd)).and_then(Option::as_ref) {
            Some(style) => (
                &style.name,
                if (1..=9).contains(&style.sti) {
                    usize::from(style.sti)
                } else {
                    0
                },
            ),
            None => ("", 0),
        }
    }

    /// What a list of changes does to `format`. `style` is what "as the style" means.
    fn apply(&self, list: &[u8], format: &mut Format, style: &Format, special: &mut Special) {
        let toggle = |operand: &[u8], inherited: bool| match operand.first() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            Some(128) => Some(inherited),
            Some(129) => Some(!inherited),
            _ => None,
        };
        for (code, operand) in sprms(list, self.old) {
            let code = if self.old {
                // The names Word 97 gives the same changes.
                match code {
                    65 => 0x0800,
                    74 => 0x6A09,
                    85 => 0x0835,
                    86 => 0x0836,
                    87 => 0x0837,
                    93 => 0x4A4F,
                    94 => 0x2A3E,
                    98 => 0x2A42,
                    99 => 0x4A43,
                    _ => continue,
                }
            } else {
                code
            };
            match code {
                0x0800 => {
                    special.deleted = matches!(operand.first(), Some(1 | 129));
                }
                0x0835 => format.bold = toggle(operand, style.bold).unwrap_or(format.bold),
                0x0836 => format.italic = toggle(operand, style.italic).unwrap_or(format.italic),
                0x0837 => format.strike = toggle(operand, style.strike).unwrap_or(format.strike),
                0x2A3E => format.underline = operand.first().is_some_and(|&u| u != 0),
                0x2A42 => {
                    if let Some(color) = operand.first().and_then(|&i| COLORS.get(usize::from(i))) {
                        format.color = (*color).to_owned();
                    }
                }
                0x6870 if operand.len() == 4 => {
                    format.color = if operand[3] == 0xFF {
                        String::new()
                    } else {
                        format!("#{:02x}{:02x}{:02x}", operand[0], operand[1], operand[2])
                    };
                }
                0x4A43 if operand.len() == 2 => format.half_points = u16_at(operand, 0).min(3277),
                0x4A4F if operand.len() == 2 => {
                    if let Some(name) = self.fonts.get(usize::from(u16_at(operand, 0))) {
                        format.font.clone_from(name);
                    }
                }
                0x6A09 => {
                    // The font and the character: in Word 6 the character is one byte.
                    let operand = if self.old {
                        operand.get(1..).unwrap_or(&[])
                    } else {
                        operand
                    };
                    let character = if self.old {
                        operand.get(2).map(|&b| 0xF000 | u16::from(b))
                    } else {
                        (operand.len() == 4).then(|| u16_at(operand, 2))
                    };
                    let in_symbol_font = operand.len() >= 2
                        && self
                            .fonts
                            .get(usize::from(u16_at(operand, 0)))
                            .is_some_and(|name| name == "Symbol");
                    special.symbol = character
                        .and_then(|c| char::from_u32(u32::from(c)))
                        .map(|c| if in_symbol_font { crate::symbol(c) } else { c });
                }
                _ => {}
            }
        }
    }

    /// The format a style gives: its bases' changes, then its own.
    fn style_format(&mut self, istd: u16) -> Format {
        if let Some(found) = self.style_formats.get(&istd) {
            return found.clone();
        }
        let mut chain = Vec::new();
        let mut next = istd;
        while chain.len() < 20 {
            let Some(style) = self.styles.get(usize::from(next)).and_then(Option::as_ref) else {
                break;
            };
            chain.push(next);
            next = style.base;
        }
        let mut format = Format::default();
        for &i in chain.iter().rev() {
            if let Some(style) = &self.styles[usize::from(i)] {
                let parent = format.clone();
                self.apply(
                    &style.characters,
                    &mut format,
                    &parent,
                    &mut Special::default(),
                );
            }
        }
        self.style_formats.insert(istd, format.clone());
        format
    }

    fn span(&self, fc: u32) -> Option<&Span> {
        let at = self.characters.partition_point(|s| s.from <= fc);
        at.checked_sub(1)
            .map(|i| &self.characters[i])
            .filter(|s| fc < s.to)
    }

    fn list(&self, fc: u32) -> &'a [u8] {
        let word = self.word;
        self.span(fc)
            .and_then(|s| word.get(s.at..s.at + s.length))
            .unwrap_or(&[])
    }

    /// The number of the format of the character at `fc`, and what else its properties say.
    pub fn at(&mut self, fc: u32) -> (u32, Special) {
        let paragraph = self.paragraph_style(fc);
        let list = self.list(fc);
        let mut style = self.style_format(paragraph);
        // A character style lies between the paragraph's style and the run's own changes.
        let named = sprms(list, self.old)
            .find(|&(code, operand)| {
                code == if self.old { 80 } else { 0x4A30 } && operand.len() == 2
            })
            .map(|(_, operand)| u16_at(operand, 0));
        if let Some(istd) = named {
            let mut chain = Vec::new();
            let mut next = istd;
            while chain.len() < 20 {
                let Some(found) = self.styles.get(usize::from(next)).and_then(Option::as_ref)
                else {
                    break;
                };
                chain.push(next);
                next = found.base;
            }
            for &i in chain.iter().rev() {
                if let Some(found) = &self.styles[usize::from(i)] {
                    let parent = style.clone();
                    self.apply(
                        &found.characters,
                        &mut style,
                        &parent,
                        &mut Special::default(),
                    );
                }
            }
        }
        let mut format = style.clone();
        let mut special = Special::default();
        self.apply(list, &mut format, &style, &mut special);
        let number = match self.known.get(&format) {
            Some(&number) => number,
            None => {
                let number = self.formats.len() as u32;
                self.formats.push(format.clone());
                self.known.insert(format, number);
                number
            }
        };
        (number, special)
    }

    /// Where the run of one format that holds `fc` ends.
    pub fn run_end(&self, fc: u32) -> u32 {
        let characters = self.span(fc).map_or(fc + 1, |s| s.to);
        let at = self.paragraphs.partition_point(|p| p.0 <= fc);
        let paragraph = at
            .checked_sub(1)
            .map(|i| self.paragraphs[i])
            .filter(|p| fc < p.1)
            .map_or(fc + 1, |p| p.1);
        characters.min(paragraph)
    }

    /// The character set of the text at `fc` of a Word 6 or 95 document, whose language is
    /// `language`.
    pub fn encoding(&self, fc: u32, language: u16) -> Encoding {
        let font = sprms(self.list(fc), true)
            .find(|&(code, operand)| code == 93 && operand.len() == 2)
            .map(|(_, operand)| usize::from(u16_at(operand, 0)));
        let page = match font.and_then(|f| self.charsets.get(f)) {
            Some(128) => 932,
            Some(129) => 949,
            Some(134) => 936,
            Some(136) => 950,
            Some(161) => 1253,
            Some(162) => 1254,
            Some(163) => 1258,
            Some(177) => 1255,
            Some(178) => 1256,
            Some(186) => 1257,
            Some(204) => 1251,
            Some(222) => 874,
            Some(238) => 1250,
            _ => language_page(language),
        };
        let label = match page {
            932 => "shift_jis".to_owned(),
            936 => "gbk".to_owned(),
            949 => "euc-kr".to_owned(),
            950 => "big5".to_owned(),
            other => format!("windows-{other}"),
        };
        Encoding::for_label(&label).expect("a known label")
    }
}

/// The ANSI code page of a Windows language id.
fn language_page(language: u16) -> u16 {
    match language & 0x3FF {
        0x01 | 0x20 | 0x29 => 1256,
        0x02 | 0x19 | 0x22 | 0x23 | 0x2F => 1251,
        0x04 if matches!(language, 0x0404 | 0x0C04 | 0x1404) => 950,
        0x04 => 936,
        0x05 | 0x0E | 0x15 | 0x18 | 0x1B | 0x1C | 0x24 => 1250,
        0x1A if language == 0x0C1A => 1251,
        0x1A => 1250,
        0x08 => 1253,
        0x0D => 1255,
        0x11 => 932,
        0x12 => 949,
        0x1E => 874,
        0x1F => 1254,
        0x25..=0x27 => 1257,
        0x2A => 1258,
        _ => 1252,
    }
}

/// The names of the fonts and their character sets, by their number.
fn fonts(table: &[u8], old: bool) -> (Vec<String>, Vec<u8>) {
    let (mut names, mut charsets) = (Vec::new(), Vec::new());
    let count = if old {
        2000
    } else {
        usize::from(u16_at(table, 0)).min(2000)
    };
    let mut at = if old { 2 } else { 4 };
    let windows_1252 = Encoding::for_label("windows-1252").expect("a known label");
    while names.len() < count {
        let Some(&length) = table.get(at) else {
            break;
        };
        let entry = table
            .get(at + 1..at + 1 + usize::from(length))
            .unwrap_or(&[]);
        charsets.push(entry.get(3).copied().unwrap_or(0));
        if old {
            let name = entry.get(5..).unwrap_or(&[]);
            let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            names.push(decode(&name[..end], windows_1252));
        } else {
            let name = entry.get(39..).unwrap_or(&[]);
            names.push(
                char::decode_utf16((0..name.len() / 2).map(|i| u16_at(name, i * 2)))
                    .map(|c| c.unwrap_or('\u{fffd}'))
                    .take_while(|&c| c != '\0')
                    .collect(),
            );
        }
        at += 1 + usize::from(length);
    }
    (names, charsets)
}

/// The style sheet, by style number.
fn styles(sheet: &[u8], old: bool) -> Vec<Option<Style>> {
    let head = usize::from(u16_at(sheet, 0));
    let count = usize::from(u16_at(sheet, 2)).min(4096);
    let base_size = usize::from(u16_at(sheet, 4)).clamp(8, 64);
    let mut at = 2 + head;
    let mut out = Vec::new();
    let windows_1252 = Encoding::for_label("windows-1252").expect("a known label");
    while out.len() < count && at + 2 <= sheet.len() {
        let length = usize::from(u16_at(sheet, at));
        let std = sheet.get(at + 2..at + 2 + length).unwrap_or(&[]);
        at += 2 + length;
        if std.len() < base_size + 2 {
            out.push(None);
            continue;
        }
        let kind = u16_at(std, 2) & 0x000F;
        let base = u16_at(std, 2) >> 4;
        let changes = usize::from(u16_at(std, 4) & 0x000F);
        let (name, mut next) = if old {
            let size = usize::from(std[base_size]);
            let bytes = std.get(base_size + 1..base_size + 1 + size).unwrap_or(&[]);
            (decode(bytes, windows_1252), base_size + 2 + size)
        } else {
            let size = usize::from(u16_at(std, base_size)).min(256);
            (
                char::decode_utf16((0..size).map(|i| u16_at(std, base_size + 2 + i * 2)))
                    .map(|c| c.unwrap_or('\u{fffd}'))
                    .collect(),
                base_size + 4 + size * 2,
            )
        };
        // A paragraph style holds paragraph changes, then character changes.
        let mut characters = Vec::new();
        for change in 0..changes {
            next += next % 2;
            let size = usize::from(u16_at(std, next));
            let list = std.get(next + 2..next + 2 + size).unwrap_or(&[]);
            next += 2 + size;
            if (kind == 1 && change == 1) || (kind == 2 && change == 0) {
                characters = list.to_vec();
            }
        }
        out.push(Some(Style {
            base,
            sti: u16_at(std, 0) & 0x0FFF,
            name: name.split(',').next().unwrap_or("").to_owned(),
            characters,
        }));
    }
    out
}
