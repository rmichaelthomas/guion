//! Word 97-2003 (`.doc`, [MS-DOC]) and Word 6 and 95: the text of the piece table out of its
//! compound file ([MS-CFB]), with the formatting `docformat` reads. Cells and rows are told apart
//! by their marks alone: a mark with nothing since the mark before it ends the row.

use std::collections::{HashMap, HashSet};

use guion_encodings::{decode, Encoding};

use crate::docformat::{Format, InTable, Sheet};
use crate::docx::field_link;
use crate::{push_run, Block, Budget, Cell, Comment, Document, Error, Note, Run};

const END_OF_CHAIN: u32 = 0xFFFF_FFFE;

pub(crate) fn u16_at(data: &[u8], at: usize) -> u16 {
    data.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn damaged(what: &str) -> Error {
    Error::format(format!("the compound file {what}"))
}

struct Entry {
    start: u32,
    size: u64,
}

struct Compound<'a> {
    data: &'a [u8],
    sector: usize,
    table: Vec<u32>,
    small_table: Vec<u32>,
    small: Vec<u8>,
    /// The streams of the root storage.
    entries: HashMap<String, Entry>,
}

impl<'a> Compound<'a> {
    fn sector_at(&self, number: u32) -> Result<&'a [u8], Error> {
        let start = (number as usize)
            .checked_add(1)
            .and_then(|n| n.checked_mul(self.sector))
            .ok_or_else(|| damaged("names a sector that is not there"))?;
        if start >= self.data.len() {
            return Err(damaged("names a sector that is not there"));
        }
        // The last sector may be cut off.
        let end = (start + self.sector).min(self.data.len());
        Ok(&self.data[start..end])
    }

    /// The bytes of the chain that starts at `start`; a chain longer than the file has a loop.
    fn chain(&self, start: u32, limit: usize) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        let mut next = start;
        let mut steps = 0;
        while next != END_OF_CHAIN && out.len() < limit {
            steps += 1;
            if steps > self.data.len() / self.sector + 1 {
                return Err(damaged("has a chain that loops"));
            }
            out.extend_from_slice(self.sector_at(next)?);
            next = *self
                .table
                .get(next as usize)
                .ok_or_else(|| damaged("has a chain that does not end"))?;
        }
        out.truncate(limit);
        Ok(out)
    }

    fn open(data: &'a [u8]) -> Result<Compound<'a>, Error> {
        if data.len() < 512 || !data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
        {
            return Err(damaged("has no header"));
        }
        let shift = u16_at(data, 30);
        if shift != 9 && shift != 12 {
            return Err(damaged("has a sector size that is not used"));
        }
        let mut compound = Compound {
            data,
            sector: 1 << shift,
            table: Vec::new(),
            small_table: Vec::new(),
            small: Vec::new(),
            entries: HashMap::new(),
        };
        let sectors = data.len() / compound.sector + 1;
        let mut places: Vec<u32> = (0..109).map(|i| u32_at(data, 76 + i * 4)).collect();
        let mut next = u32_at(data, 68);
        let mut steps = 0;
        while next < 0xFFFF_FFFA {
            steps += 1;
            if steps > sectors {
                return Err(damaged("has a master table that loops"));
            }
            let sector = compound.sector_at(next)?;
            let last = sector.len().saturating_sub(4);
            places.extend((0..last / 4).map(|i| u32_at(sector, i * 4)));
            next = u32_at(sector, last);
        }
        let count = (u32_at(data, 44) as usize).min(sectors).min(places.len());
        for &place in &places[..count] {
            let sector = compound.sector_at(place)?;
            compound
                .table
                .extend((0..sector.len() / 4).map(|i| u32_at(sector, i * 4)));
        }
        let directory = compound.chain(u32_at(data, 48), data.len())?;
        let entry = |i: usize| directory.get(i * 128..i * 128 + 128);
        let root = entry(0).ok_or_else(|| damaged("has no root entry"))?;
        compound.small = compound.chain(
            u32_at(root, 116),
            (u32_at(root, 120) as usize).min(data.len()),
        )?;
        let small_table = compound.chain(u32_at(data, 60), data.len())?;
        compound.small_table = (0..small_table.len() / 4)
            .map(|i| u32_at(&small_table, i * 4))
            .collect();
        // The root's streams are a tree of siblings under its child.
        let mut waiting = vec![u32_at(root, 76)];
        let mut seen = HashSet::new();
        while let Some(at) = waiting.pop() {
            let Some(found) = entry(at as usize) else {
                continue;
            };
            if at == 0 || !seen.insert(at) {
                continue;
            }
            waiting.push(u32_at(found, 68));
            waiting.push(u32_at(found, 72));
            let length = (u16_at(found, 64) as usize).min(64).saturating_sub(2) / 2;
            let name: String = char::decode_utf16((0..length).map(|i| u16_at(found, i * 2)))
                .map(|c| c.unwrap_or('\u{fffd}'))
                .collect();
            compound.entries.insert(
                name,
                Entry {
                    start: u32_at(found, 116),
                    size: u64::from(u32_at(found, 120)),
                },
            );
        }
        Ok(compound)
    }

    fn stream(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.entries.get(name) else {
            return Ok(None);
        };
        let size = entry.size as usize;
        if size > self.data.len() {
            return Err(damaged("has a stream larger than the file"));
        }
        if size >= 4096 {
            return self.chain(entry.start, size).map(Some);
        }
        let mut out = Vec::new();
        let mut next = entry.start;
        while next != END_OF_CHAIN && out.len() < size {
            let at = next as usize * 64;
            let piece = self
                .small
                .get(at..(at + 64).min(self.small.len()))
                .ok_or_else(|| damaged("names a small sector that is not there"))?;
            out.extend_from_slice(piece);
            next = *self
                .small_table
                .get(next as usize)
                .ok_or_else(|| damaged("has a chain that does not end"))?;
        }
        out.truncate(size);
        Ok(Some(out))
    }
}

/// The characters of a document in order, and for each its format and place in the file.
struct Text {
    characters: Vec<char>,
    formats: Vec<u32>,
    places: Vec<u32>,
}

/// UTF-16 units as they come, before pairs are joined.
#[derive(Default)]
struct Units {
    units: Vec<u16>,
    formats: Vec<u32>,
    places: Vec<u32>,
}

impl Units {
    fn push(&mut self, unit: u16, format: u32, place: u32) {
        self.units.push(unit);
        self.formats.push(format);
        self.places.push(place);
    }

    /// The bytes of the file from `start` to `end`, as UTF-16 units or 8-bit characters.
    fn take(
        &mut self,
        word: &[u8],
        (start, end): (usize, usize),
        wide: bool,
        sheet: &mut Sheet,
        language: u16,
    ) {
        let mut at = start;
        while at < end {
            // One run of one format at a time.
            let stop = (sheet.run_end(at as u32) as usize).clamp(at + 1, end);
            let (format, special) = sheet.at(at as u32);
            let encoding = if wide {
                None
            } else if sheet.old {
                Some(sheet.encoding(at as u32, language))
            } else {
                Some(Encoding::for_label("windows-1252").expect("a known label"))
            };
            while at < stop {
                let mut size = if wide { 2 } else { 1 };
                let mut units = [0u16; 2];
                let count = match encoding {
                    None => {
                        units[0] = u16_at(word, at);
                        1
                    }
                    Some(encoding) => {
                        let lead = word[at];
                        let double = ["Shift_JIS", "GBK", "EUC-KR", "Big5"]
                            .contains(&encoding.name())
                            && lead >= 0x81
                            && !(encoding.name() == "Shift_JIS" && (0xA0..0xE0).contains(&lead));
                        if double && at + 1 < end {
                            size = 2;
                        }
                        let decoded = decode(&word[at..at + size], encoding);
                        let mut count = 0;
                        for unit in decoded.encode_utf16().take(2) {
                            units[count] = unit;
                            count += 1;
                        }
                        count
                    }
                };
                if let Some(symbol) = special.symbol {
                    self.push(symbol.encode_utf16(&mut [0; 2])[0], format, at as u32);
                } else {
                    for &unit in &units[..count] {
                        // A deleted character keeps its place in the counting.
                        let unit = if special.deleted { 0 } else { unit };
                        self.push(unit, format, at as u32);
                    }
                }
                at += size;
            }
        }
    }

    fn finish(self) -> Text {
        // Positions count UTF-16 units, so a character outside the basic plane keeps two places.
        let units = self.units;
        let mut characters = Vec::with_capacity(units.len());
        let mut i = 0;
        while i < units.len() {
            let unit = units[i];
            if (0xD800..0xDC00).contains(&unit)
                && units
                    .get(i + 1)
                    .is_some_and(|l| (0xDC00..0xE000).contains(l))
            {
                let scalar = 0x10000
                    + ((u32::from(unit) - 0xD800) << 10)
                    + (u32::from(units[i + 1]) - 0xDC00);
                characters.push('\0');
                characters.push(char::from_u32(scalar).unwrap_or('\u{fffd}'));
                i += 2;
            } else {
                characters.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
                i += 1;
            }
        }
        Text {
            characters,
            formats: self.formats,
            places: self.places,
        }
    }
}

/// The text out of its pieces.
fn pieces(
    word: &[u8],
    clx: &[u8],
    sheet: &mut Sheet,
    language: u16,
    limit: usize,
) -> Result<Text, Error> {
    let mut at = 0;
    while clx.get(at) == Some(&1) {
        at += 3 + u16_at(clx, at + 1) as usize;
    }
    if clx.get(at) != Some(&2) {
        return Err(Error::format("the document has no piece table"));
    }
    let length = (u32_at(clx, at + 1) as usize).min(clx.len().saturating_sub(at + 5));
    let table = &clx[at + 5..at + 5 + length];
    let count = length.saturating_sub(4) / 12;
    let mut out = Units::default();
    for i in 0..count {
        let (from, to) = (u32_at(table, i * 4), u32_at(table, i * 4 + 4));
        let size = to.saturating_sub(from) as usize;
        if out.units.len().saturating_add(size) > limit {
            return Err(Error::limit("text"));
        }
        let place = u32_at(table, (count + 1) * 4 + i * 8 + 2);
        // Word 6 gives the place as it is, to 8-bit text.
        let (place, wide) = if sheet.old {
            (place as usize, false)
        } else if place & 0x4000_0000 != 0 {
            ((place & 0x3FFF_FFFF) as usize / 2, false)
        } else {
            ((place & 0x3FFF_FFFF) as usize, true)
        };
        let start = place.min(word.len());
        let mut end = (start + size * if wide { 2 } else { 1 }).min(word.len());
        if wide {
            end -= (end - start) % 2;
        }
        let before = out.units.len();
        out.take(word, (start, end), wide, sheet, language);
        while out.units.len() < before + size {
            out.push(0x20, 0, 0);
        }
    }
    Ok(out.finish())
}

/// The blocks of a run of characters, which begin at `start` in the text.
fn blocks(
    text: &Text,
    start: usize,
    length: usize,
    sheet: &Sheet,
    budget: &mut Budget,
) -> Result<Vec<Block>, Error> {
    let mut out = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut said = String::new();
    let mut format = 0u32;
    let mut row: Vec<Cell> = Vec::new();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    // The paragraphs of the open cell before its last.
    let mut inside: Vec<Block> = Vec::new();
    // Each open field: its code, and whether its result is being read.
    let mut fields: Vec<(String, bool)> = Vec::new();
    let mut link = String::new();
    let mut just_ended_cell = false;

    fn flush(
        said: &mut String,
        link: &str,
        format: &Format,
        runs: &mut Vec<Run>,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if !said.is_empty() {
            budget.item(said.len() + link.len())?;
            let mut run = Run::plain(std::mem::take(said));
            run.link = link.to_owned();
            run.bold = format.bold;
            run.italic = format.italic;
            run.underline = format.underline;
            run.strike = format.strike;
            run.size = f64::from(format.half_points) / 2.0;
            run.font.clone_from(&format.font);
            run.color.clone_from(&format.color);
            push_run(runs, run);
        }
        Ok(())
    }
    let place = |at: usize| sheet.in_table(text.places.get(at).copied().unwrap_or(0));
    // A paragraph with the style of the mark that ends it.
    let paragraph = |runs: Vec<Run>, at: usize| {
        let mut block = Block::paragraph(runs);
        let place = text.places.get(at).copied().unwrap_or(0);
        let (name, level) = sheet.style(sheet.paragraph_style(place));
        if level > 0 {
            block.kind = "heading";
            block.level = level;
        }
        if name != "Normal" {
            block.style = name.to_owned();
        }
        block
    };
    macro_rules! flush {
        () => {
            flush(
                &mut said,
                &link,
                &sheet.formats[format as usize],
                &mut runs,
                budget,
            )?
        };
    }
    let end = start.saturating_add(length).min(text.characters.len());
    for at in start.min(end)..end {
        let c = text.characters[at];
        match c {
            '\u{13}' => {
                if fields.len() < 32 {
                    fields.push((String::new(), false));
                }
            }
            '\u{14}' => {
                if let Some(field) = fields.last_mut() {
                    field.1 = true;
                    let target = field_link(&field.0);
                    if !target.is_empty() {
                        flush!();
                        link = target;
                    }
                }
            }
            '\u{15}' => {
                if fields.pop().is_some_and(|f| !field_link(&f.0).is_empty()) {
                    flush!();
                    link.clear();
                }
            }
            _ if fields.iter().any(|f| !f.1) => {
                if let Some(field) = fields.last_mut() {
                    if field.0.len() < 8192 {
                        field.0.push(c);
                    }
                }
            }
            '\r' | '\u{c}' => {
                // A page break right after a paragraph's end is not a paragraph of its own.
                if c == '\u{c}' && said.is_empty() && runs.is_empty() {
                    continue;
                }
                flush!();
                budget.item(0)?;
                if place(at) == InTable::Cell {
                    inside.push(paragraph(std::mem::take(&mut runs), at));
                    just_ended_cell = false;
                    continue;
                }
                if !rows.is_empty() && row.is_empty() {
                    out.push(Block::table(std::mem::take(&mut rows)));
                }
                out.push(paragraph(std::mem::take(&mut runs), at));
                just_ended_cell = false;
            }
            '\u{7}' => {
                budget.item(0)?;
                // Word 6 does not say which mark ends a row: one right after a cell's does.
                let row_ends = match place(at) {
                    InTable::RowEnd => true,
                    InTable::Cell => false,
                    InTable::No => just_ended_cell && said.is_empty() && runs.is_empty(),
                };
                if row_ends {
                    rows.push(std::mem::take(&mut row));
                    just_ended_cell = false;
                } else {
                    flush!();
                    let mut blocks = std::mem::take(&mut inside);
                    blocks.push(paragraph(std::mem::take(&mut runs), at));
                    row.push(Cell {
                        blocks,
                        column_span: 1,
                        row_span: 1,
                    });
                    just_ended_cell = true;
                }
            }
            // Picture, note and comment marks, and the halves already joined.
            '\0'..='\u{8}' | '\u{e}'..='\u{1d}' => {}
            _ => {
                let c = match c {
                    '\u{b}' => '\n',
                    '\u{1e}' => '\u{2011}',
                    '\u{1f}' => '\u{ad}',
                    c if c < ' ' && c != '\t' => continue,
                    c => c,
                };
                let next = text.formats[at];
                if next != format {
                    flush!();
                    format = next;
                }
                said.push(c);
            }
        }
    }
    flush!();
    if !inside.is_empty() {
        row.push(Cell {
            blocks: inside,
            column_span: 1,
            row_span: 1,
        });
    }
    if !row.is_empty() {
        rows.push(row);
    }
    if !rows.is_empty() {
        out.push(Block::table(rows));
    }
    if !runs.is_empty() {
        out.push(paragraph(runs, end.saturating_sub(1)));
    }
    Ok(out)
}

/// The title, author and the like of the summary stream ([MS-OLEPS]).
fn summary(stream: &[u8], document: &mut Document) {
    let section = u32_at(stream, 44) as usize;
    if u16_at(stream, 0) != 0xFFFE || section >= stream.len() {
        return;
    }
    let section = &stream[section..];
    let count = (u32_at(section, 4) as usize).min(64);
    let entry = |i: usize| {
        (
            u32_at(section, 8 + i * 8),
            u32_at(section, 12 + i * 8) as usize,
        )
    };
    let mut encoding = Encoding::for_label("windows-1252").expect("a known label");
    for i in 0..count {
        let (id, at) = entry(i);
        if id == 1 && at < section.len() && u16_at(section, at + 4) == 65001 {
            encoding = Encoding::for_label("utf-8").expect("a known label");
        }
    }
    for i in 0..count {
        let (id, at) = entry(i);
        let name = match id {
            2 => "title",
            3 => "subject",
            4 => "creator",
            5 => "keywords",
            6 => "description",
            8 => "last_modified_by",
            18 => "application",
            _ => continue,
        };
        if at >= section.len() || u32_at(section, at) != 30 {
            continue;
        }
        let length = (u32_at(section, at + 4) as usize).min(4096);
        let Some(bytes) = section.get(at + 8..(at + 8 + length).min(section.len())) else {
            continue;
        };
        let text = decode(bytes, encoding);
        document.property(name, text.trim_end_matches('\0'));
    }
}

pub(crate) fn read(data: &[u8], budget: &mut Budget) -> Result<Document, Error> {
    let compound = Compound::open(data)?;
    if compound.entries.contains_key("EncryptedPackage") {
        return Err(Error::encrypted());
    }
    let word = compound
        .stream("WordDocument")?
        .ok_or_else(|| Error::unsupported("the compound file is not a Word document"))?;
    let old = match (u16_at(&word, 0), u16_at(&word, 2)) {
        (0xA5EC, 106..) => false,
        (0xA5DC | 0xA5EC, 101..=105) => true,
        _ => {
            return Err(Error::unsupported(
                "only Word 6 and later .doc files are read",
            ));
        }
    };
    let flags = u16_at(&word, 10);
    if flags & 0x0100 != 0 {
        return Err(Error::encrypted());
    }
    let table_name = if flags & 0x0200 != 0 {
        "1Table"
    } else {
        "0Table"
    };
    // Word 6 keeps its tables in the document's own stream.
    let own;
    let table: &[u8] = if old {
        &word
    } else {
        own = compound
            .stream(table_name)?
            .ok_or_else(|| Error::format("the document has no table stream"))?;
        &own
    };
    // Where each table is: by number in Word 97, at its own place before.
    let part = |index: usize| -> &[u8] {
        let field = if old {
            match index {
                1 => 0x60,
                3 => 0x70,
                5 => 0x80,
                11 => 0xB0,
                12 => 0xB8,
                13 => 0xC0,
                15 => 0xD0,
                33 => 0x160,
                47 => 0x1DA,
                _ => return &[],
            }
        } else {
            0x9A + index * 8
        };
        let at = u32_at(&word, field) as usize;
        let length = u32_at(&word, field + 4) as usize;
        table
            .get(at.min(table.len())..at.saturating_add(length).min(table.len()))
            .unwrap_or(&[])
    };
    let mut sheet = Sheet::read(&word, part(1), part(15), part(12), part(13), old);
    let language = u16_at(&word, 6);
    let limit = budget.limits.max_text_bytes;
    let text = if old && (flags & 0x0004 == 0 || part(33).is_empty()) {
        // Not saved in pieces: the text is in one run of the file.
        let start = (u32_at(&word, 0x18) as usize).min(word.len());
        let end = (u32_at(&word, 0x1C) as usize).clamp(start, word.len());
        if end - start > limit {
            return Err(Error::limit("text"));
        }
        let mut units = Units::default();
        units.take(&word, (start, end), false, &mut sheet, language);
        units.finish()
    } else {
        pieces(&word, part(33), &mut sheet, language, limit)?
    };
    // The stories follow one another: body, footnotes, headers, a macro story, comments,
    // endnotes, the body's text boxes, the headers' text boxes.
    let counts = if old { 0x34 } else { 0x4C };
    let mut start = 0usize;
    let stories: Vec<(usize, usize)> = (0..8)
        .map(|i| {
            let length = u32_at(&word, counts + i * 4) as usize;
            let from = start.min(text.characters.len());
            start = start.saturating_add(length);
            (from, start.min(text.characters.len()) - from)
        })
        .collect();
    let positions = |plc: &[u8], with: usize| -> Vec<usize> {
        // `with` bytes of data go with each position but the last.
        let count = if with == 0 {
            plc.len() / 4
        } else {
            plc.len().saturating_sub(4) / (4 + with) + 1
        };
        (0..count.min(100_000))
            .map(|i| u32_at(plc, i * 4) as usize)
            .collect()
    };
    // The parts of a story, as places in the whole text.
    let slices = |(from, length): (usize, usize), at: &[usize]| -> Vec<(usize, usize)> {
        at.windows(2)
            .map(|w| (w[0].min(length), w[1].min(length)))
            .filter(|(a, b)| a <= b)
            .map(|(a, b)| (from + a, b - a))
            .collect()
    };
    let mut document = Document {
        blocks: blocks(&text, stories[0].0, stories[0].1, &sheet, budget)?,
        ..Document::default()
    };
    for (story, plc, kind) in [(1, 3, "footnote"), (5, 47, "endnote")] {
        let story = stories[story];
        let mut spans = slices(story, &positions(part(plc), 0));
        // The last span is the story's closing paragraph.
        if spans.len() > 1 {
            spans.pop();
        }
        for (number, (from, length)) in spans.into_iter().enumerate() {
            document.notes.push(Note {
                id: format!("{kind}-{}", number + 1),
                kind,
                blocks: blocks(&text, from, length, &sheet, budget)?,
            });
        }
    }
    // Six stories of separators, then six for each section: two headers, two footers, and the
    // first page's header and footer.
    // Word 6 gives only the stories a document has, so which is a footer is not told there.
    let separators = if old { 0 } else { 6 };
    for (i, (from, length)) in slices(stories[2], &positions(part(11), 0))
        .into_iter()
        .enumerate()
        .skip(separators)
    {
        let mut found = blocks(&text, from, length, &sheet, budget)?;
        found.retain(|b| b.kind == "table" || !b.runs.is_empty());
        if !old && matches!(i % 6, 2 | 3 | 5) {
            document.footers.extend(found);
        } else {
            document.headers.extend(found);
        }
    }
    let mut spans = slices(stories[4], &positions(part(5), 0));
    if spans.len() > 1 {
        spans.pop();
    }
    for (number, (from, length)) in spans.into_iter().enumerate() {
        document.comments.push(Comment {
            id: (number + 1).to_string(),
            author: String::new(),
            date: String::new(),
            blocks: blocks(&text, from, length, &sheet, budget)?,
        });
    }
    // Text boxes come after the text they float over.
    for (story, header) in [(6, false), (7, true)] {
        let mut found = blocks(&text, stories[story].0, stories[story].1, &sheet, budget)?;
        found.retain(|b| b.kind == "table" || !b.runs.is_empty());
        if header {
            document.headers.extend(found);
        } else {
            document.blocks.extend(found);
        }
    }
    if let Some(stream) = compound.stream("\u{5}SummaryInformation")? {
        summary(&stream, &mut document);
    }
    Ok(document)
}
