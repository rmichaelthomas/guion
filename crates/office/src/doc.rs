//! Word 97-2003 (`.doc`): the text of the piece table ([MS-DOC]) out of its compound file
//! ([MS-CFB]). Character formatting is not read. Cells and rows are told apart by their marks
//! alone: a mark with nothing since the mark before it ends the row.

use std::collections::{HashMap, HashSet};

use guion_encodings::{decode, Encoding};

use crate::docx::field_link;
use crate::{push_run, Block, Budget, Cell, Comment, Document, Error, Note, Run};

const END_OF_CHAIN: u32 = 0xFFFF_FFFE;

fn u16_at(data: &[u8], at: usize) -> u16 {
    data.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], at: usize) -> u32 {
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

/// A span of file positions whose characters are not what the pieces hold: deleted by a tracked
/// change, or standing for a character of a symbol font.
struct Marked {
    from: u32,
    to: u32,
    symbol: Option<char>,
}

/// The marked spans, out of the pages of character properties.
fn marked(word: &[u8], bins: &[u8], fonts: &[String]) -> Vec<Marked> {
    let mut out = Vec::new();
    let count = bins.len().saturating_sub(4) / 8;
    let mut pages = HashSet::new();
    for i in 0..count {
        let page = u32_at(bins, (count + 1) * 4 + i * 4) & 0x3F_FFFF;
        if !pages.insert(page) {
            continue;
        }
        let at = page as usize * 512;
        let Some(page) = word.get(at..at + 512) else {
            continue;
        };
        let runs = usize::from(page[511]).min(101);
        for run in 0..runs {
            let offset = usize::from(page[(runs + 1) * 4 + run]) * 2;
            if offset == 0 || offset >= 511 {
                continue;
            }
            let end = (offset + 1 + usize::from(page[offset])).min(511);
            let mut properties = &page[offset + 1..end];
            let (mut deleted, mut symbol) = (false, None);
            while properties.len() >= 2 {
                let code = u16_at(properties, 0);
                let size = match code >> 13 {
                    0 | 1 => 1,
                    2 | 4 | 5 => 2,
                    3 => 4,
                    7 => 3,
                    _ => 1 + usize::from(properties.get(2).copied().unwrap_or(0)),
                };
                if code == 0x0800 {
                    // 129 is "the opposite of the style", and no style deletes.
                    deleted = matches!(properties.get(2), Some(1 | 129));
                }
                if code == 0x6A09 {
                    let in_symbol_font = fonts
                        .get(usize::from(u16_at(properties, 2)))
                        .is_some_and(|name| name == "Symbol");
                    symbol = char::from_u32(u32::from(u16_at(properties, 4))).map(|c| {
                        if in_symbol_font {
                            crate::symbol(c)
                        } else {
                            c
                        }
                    });
                }
                properties = properties.get(2 + size..).unwrap_or(&[]);
            }
            if deleted || symbol.is_some() {
                out.push(Marked {
                    from: u32_at(page, run * 4),
                    to: u32_at(page, run * 4 + 4),
                    symbol: if deleted { None } else { symbol },
                });
            }
        }
    }
    out.sort_by_key(|m| m.from);
    out
}

/// The names of the fonts, by their number.
fn font_names(table: &[u8]) -> Vec<String> {
    let count = usize::from(u16_at(table, 0)).min(2000);
    let mut at = 4;
    let mut out = Vec::new();
    while out.len() < count {
        let Some(&length) = table.get(at) else {
            break;
        };
        let entry = table
            .get(at + 1..at + 1 + usize::from(length))
            .unwrap_or(&[]);
        let name = entry.get(39..).unwrap_or(&[]);
        out.push(
            char::decode_utf16((0..name.len() / 2).map(|i| u16_at(name, i * 2)))
                .map(|c| c.unwrap_or('\u{fffd}'))
                .take_while(|&c| c != '\0')
                .collect(),
        );
        at += 1 + usize::from(length);
    }
    out
}

/// The characters of a document in order, out of its pieces.
fn characters(word: &[u8], clx: &[u8], marks: &[Marked], limit: usize) -> Result<Vec<char>, Error> {
    let changed = |unit: u16, fc: usize| -> u16 {
        let at = marks.partition_point(|m| m.from as usize <= fc);
        match at.checked_sub(1).map(|i| &marks[i]) {
            Some(mark) if fc < mark.to as usize => {
                mark.symbol.map_or(0, |c| c.encode_utf16(&mut [0; 2])[0])
            }
            _ => unit,
        }
    };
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
    let windows_1252 = Encoding::for_label("windows-1252").expect("a known label");
    let mut units: Vec<u16> = Vec::new();
    for i in 0..count {
        let (from, to) = (u32_at(table, i * 4), u32_at(table, i * 4 + 4));
        let size = to.saturating_sub(from) as usize;
        if units.len().saturating_add(size) > limit {
            return Err(Error::limit("text"));
        }
        let place = u32_at(table, (count + 1) * 4 + i * 8 + 2);
        let compressed = place & 0x4000_0000 != 0;
        let place = (place & 0x3FFF_FFFF) as usize;
        if compressed {
            let start = (place / 2).min(word.len());
            let bytes = &word[start..(start + size).min(word.len())];
            let text = decode(bytes, windows_1252);
            units.extend(
                text.encode_utf16()
                    .enumerate()
                    .map(|(i, unit)| changed(unit, start + i)),
            );
            units.resize(units.len() + size - bytes.len(), 0x20);
        } else {
            let start = place.min(word.len());
            let bytes = &word[start..(start + size * 2).min(word.len())];
            let mut piece: Vec<u16> = (0..bytes.len() / 2)
                .map(|i| changed(u16_at(bytes, i * 2), start + i * 2))
                .collect();
            piece.resize(size, 0x20);
            units.extend(piece);
        }
    }
    // Positions count UTF-16 units, so a character outside the basic plane keeps two places.
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let unit = units[i];
        if (0xD800..0xDC00).contains(&unit)
            && units
                .get(i + 1)
                .is_some_and(|l| (0xDC00..0xE000).contains(l))
        {
            let scalar =
                0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(units[i + 1]) - 0xDC00);
            out.push('\0');
            out.push(char::from_u32(scalar).unwrap_or('\u{fffd}'));
            i += 2;
        } else {
            out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
            i += 1;
        }
    }
    Ok(out)
}

/// The blocks of a run of characters.
fn blocks(text: &[char], budget: &mut Budget) -> Result<Vec<Block>, Error> {
    let mut out = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut said = String::new();
    let mut row: Vec<Cell> = Vec::new();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    // Each open field: its code, and whether its result is being read.
    let mut fields: Vec<(String, bool)> = Vec::new();
    let mut link = String::new();
    let mut just_ended_cell = false;

    fn flush(
        said: &mut String,
        link: &str,
        runs: &mut Vec<Run>,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if !said.is_empty() {
            budget.item(said.len() + link.len())?;
            let mut run = Run::plain(std::mem::take(said));
            run.link = link.to_owned();
            push_run(runs, run);
        }
        Ok(())
    }
    for &c in text {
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
                        flush(&mut said, &link, &mut runs, budget)?;
                        link = target;
                    }
                }
            }
            '\u{15}' => {
                if fields.pop().is_some_and(|f| !field_link(&f.0).is_empty()) {
                    flush(&mut said, &link, &mut runs, budget)?;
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
                flush(&mut said, &link, &mut runs, budget)?;
                budget.item(0)?;
                if !rows.is_empty() && row.is_empty() {
                    out.push(Block::table(std::mem::take(&mut rows)));
                }
                out.push(Block::paragraph(std::mem::take(&mut runs)));
                just_ended_cell = false;
            }
            '\u{7}' => {
                budget.item(0)?;
                if just_ended_cell && said.is_empty() && runs.is_empty() {
                    rows.push(std::mem::take(&mut row));
                    just_ended_cell = false;
                } else {
                    flush(&mut said, &link, &mut runs, budget)?;
                    row.push(Cell {
                        blocks: vec![Block::paragraph(std::mem::take(&mut runs))],
                        column_span: 1,
                        row_span: 1,
                    });
                    just_ended_cell = true;
                }
            }
            '\u{b}' => said.push('\n'),
            '\t' => said.push('\t'),
            '\u{1e}' => said.push('\u{2011}'),
            '\u{1f}' => said.push('\u{ad}'),
            // Picture, note and comment marks, and the halves already joined.
            '\0'..='\u{1f}' => {}
            _ => said.push(c),
        }
    }
    flush(&mut said, &link, &mut runs, budget)?;
    if !row.is_empty() {
        rows.push(row);
    }
    if !rows.is_empty() {
        out.push(Block::table(rows));
    }
    if !runs.is_empty() {
        out.push(Block::paragraph(runs));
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
    if u16_at(&word, 0) != 0xA5EC || u16_at(&word, 2) < 101 {
        return Err(Error::unsupported(
            "only Word 97 and later .doc files are read",
        ));
    }
    let flags = u16_at(&word, 10);
    if flags & 0x0100 != 0 {
        return Err(Error::encrypted());
    }
    let table_name = if flags & 0x0200 != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let table = compound
        .stream(table_name)?
        .ok_or_else(|| Error::format("the document has no table stream"))?;
    let part = |index: usize| -> &[u8] {
        let at = u32_at(&word, 0x9A + index * 8) as usize;
        let length = u32_at(&word, 0x9E + index * 8) as usize;
        table
            .get(at.min(table.len())..at.saturating_add(length).min(table.len()))
            .unwrap_or(&[])
    };
    let marks = marked(&word, part(12), &font_names(part(15)));
    let text = characters(&word, part(33), &marks, budget.limits.max_text_bytes)?;
    // The stories follow one another: body, footnotes, headers, a macro story, comments,
    // endnotes, the body's text boxes, the headers' text boxes.
    let lengths: Vec<usize> = (0..8)
        .map(|i| u32_at(&word, 0x4C + i * 4) as usize)
        .collect();
    let mut start = 0usize;
    let stories: Vec<&[char]> = lengths
        .iter()
        .map(|&length| {
            let from = start.min(text.len());
            start = start.saturating_add(length);
            &text[from..start.min(text.len())]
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
    let slices = |story: &'_ [char], at: &[usize]| -> Vec<(usize, usize)> {
        at.windows(2)
            .map(|w| (w[0].min(story.len()), w[1].min(story.len())))
            .filter(|(from, to)| from <= to)
            .collect()
    };
    let mut document = Document {
        blocks: blocks(stories[0], budget)?,
        ..Document::default()
    };
    for (story, plc, kind) in [(1, 3, "footnote"), (5, 47, "endnote")] {
        let story = stories[story];
        let mut spans = slices(story, &positions(part(plc), 0));
        // The last span is the story's closing paragraph.
        if spans.len() > 1 {
            spans.pop();
        }
        for (number, (from, to)) in spans.into_iter().enumerate() {
            document.notes.push(Note {
                id: format!("{kind}-{}", number + 1),
                kind,
                blocks: blocks(&story[from..to], budget)?,
            });
        }
    }
    // Six stories of separators, then six for each section: two headers, two footers, and the
    // first page's header and footer.
    let headers = stories[2];
    for (i, (from, to)) in slices(headers, &positions(part(11), 0))
        .into_iter()
        .enumerate()
        .skip(6)
    {
        let mut found = blocks(&headers[from..to], budget)?;
        found.retain(|b| b.kind == "table" || !b.runs.is_empty());
        if matches!(i % 6, 2 | 3 | 5) {
            document.footers.extend(found);
        } else {
            document.headers.extend(found);
        }
    }
    let comments = stories[4];
    let mut spans = slices(comments, &positions(part(5), 0));
    if spans.len() > 1 {
        spans.pop();
    }
    for (number, (from, to)) in spans.into_iter().enumerate() {
        document.comments.push(Comment {
            id: (number + 1).to_string(),
            author: String::new(),
            date: String::new(),
            blocks: blocks(&comments[from..to], budget)?,
        });
    }
    // Text boxes come after the text they float over.
    for (story, header) in [(6, false), (7, true)] {
        let mut found = blocks(stories[story], budget)?;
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
