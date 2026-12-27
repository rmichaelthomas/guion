//! Rich Text Format, and the HTML that Outlook wraps in it ([MS-OXRTFEX]).

use std::collections::HashMap;

use guion_encodings::{decode, Encoding};

use crate::docx::field_link;
use crate::{push_run, Block, Budget, Cell, Comment, Document, Error, Image, Note, Run};

/// Nobody writes groups this deep: what follows is not a text.
const MAX_GROUPS: usize = 5000;

enum Token<'a> {
    Open,
    Close,
    /// A control word and its number.
    Word(&'a str, Option<i64>),
    Symbol(u8),
    /// `\'hh`.
    Byte(u8),
    Text(&'a [u8]),
    /// The bytes after `\binN`.
    Binary(&'a [u8]),
}

struct Tokens<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let data = self.data;
        loop {
            let &first = data.get(self.at)?;
            match first {
                b'\r' | b'\n' => self.at += 1,
                b'{' => {
                    self.at += 1;
                    return Some(Token::Open);
                }
                b'}' => {
                    self.at += 1;
                    return Some(Token::Close);
                }
                b'\\' => break,
                _ => {
                    let start = self.at;
                    while data
                        .get(self.at)
                        .is_some_and(|c| !matches!(c, b'\\' | b'{' | b'}' | b'\r' | b'\n'))
                    {
                        self.at += 1;
                    }
                    return Some(Token::Text(&data[start..self.at]));
                }
            }
        }
        let &next = data.get(self.at + 1)?;
        if next == b'\'' {
            let code = data
                .get(self.at + 2..self.at + 4)
                .and_then(|pair| std::str::from_utf8(pair).ok())
                .filter(|pair| pair.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|pair| u8::from_str_radix(pair, 16).ok());
            self.at = (self.at + 4).min(data.len());
            return match code {
                Some(code) => Some(Token::Byte(code)),
                None => Some(Token::Symbol(b'\'')),
            };
        }
        if !next.is_ascii_alphabetic() {
            self.at += 2;
            return Some(Token::Symbol(next));
        }
        let start = self.at + 1;
        let mut end = start;
        while data.get(end).is_some_and(u8::is_ascii_alphabetic) && end - start < 64 {
            end += 1;
        }
        let word = std::str::from_utf8(&data[start..end]).unwrap_or("");
        let mut after = end;
        let negative = data.get(after) == Some(&b'-');
        if negative {
            after += 1;
        }
        let mut number: Option<i64> = None;
        while let Some(digit) = data.get(after).filter(|b| b.is_ascii_digit()) {
            number = Some(
                number
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(i64::from(digit - b'0')),
            );
            after += 1;
        }
        let number = number.map(|n| if negative { -n } else { n });
        if number.is_none() {
            after = end;
        }
        if data.get(after) == Some(&b' ') {
            after += 1;
        }
        self.at = after;
        if word == "bin" {
            let length = number
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0)
                .min(data.len() - after);
            self.at = after + length;
            return Some(Token::Binary(&data[after..after + length]));
        }
        Some(Token::Word(word, number))
    }
}

fn code_page(page: i64) -> Option<Encoding> {
    let label = match page {
        65001 => "utf-8".to_owned(),
        1200 => "utf-16le".to_owned(),
        874 | 1250..=1258 => format!("windows-{page}"),
        932 => "shift_jis".to_owned(),
        936 | 54936 => "gb18030".to_owned(),
        949 | 51949 => "euc-kr".to_owned(),
        950 => "big5".to_owned(),
        51932 | 20932 => "euc-jp".to_owned(),
        50220..=50222 => "iso-2022-jp".to_owned(),
        20866 => "koi8-r".to_owned(),
        21866 => "koi8-u".to_owned(),
        10000 => "macintosh".to_owned(),
        28592..=28606 => format!("iso-8859-{}", page - 28590),
        _ => return None,
    };
    Encoding::for_label(&label)
}

fn charset_page(charset: i64) -> Option<i64> {
    Some(match charset {
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        _ => return None,
    })
}

/// Text being gathered: bytes wait to be decoded together, since a character may take two, and
/// half a surrogate pair waits for the other half.
struct Gather {
    out: String,
    bytes: Vec<u8>,
    charset: Encoding,
    high: Option<u32>,
}

impl Gather {
    fn new(charset: Encoding) -> Gather {
        Gather {
            out: String::new(),
            bytes: Vec::new(),
            charset,
            high: None,
        }
    }

    fn lone(&mut self) {
        if self.high.take().is_some() {
            self.out.push('\u{fffd}');
        }
    }

    fn bytes(&mut self, bytes: &[u8], charset: Encoding) {
        if charset != self.charset {
            self.decode();
            self.charset = charset;
        }
        self.lone();
        self.bytes.extend_from_slice(bytes);
    }

    fn decode(&mut self) {
        if !self.bytes.is_empty() {
            let text = decode(&self.bytes, self.charset);
            self.out.push_str(&text);
            self.bytes.clear();
        }
    }

    fn said(&mut self, text: &str) {
        self.decode();
        self.lone();
        self.out.push_str(text);
    }

    /// A UTF-16 unit, as `\u` gives it.
    fn unit(&mut self, number: i64) {
        self.decode();
        let unit = (number.rem_euclid(65536)) as u32;
        match unit {
            0xD800..=0xDBFF => {
                self.lone();
                self.high = Some(unit);
            }
            0xDC00..=0xDFFF => match self.high.take() {
                Some(high) => {
                    let scalar = 0x10000 + ((high - 0xD800) << 10) + (unit - 0xDC00);
                    self.out.push(char::from_u32(scalar).unwrap_or('\u{fffd}'));
                }
                None => self.out.push('\u{fffd}'),
            },
            _ => {
                self.lone();
                self.out.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
            }
        }
    }

    fn take(&mut self) -> String {
        self.decode();
        std::mem::take(&mut self.out)
    }
}

/// What a control word or symbol says in running text.
fn said(word: &str) -> Option<&'static str> {
    Some(match word {
        "par" | "line" | "row" | "sect" => "\n",
        "tab" | "cell" => "\t",
        "lquote" => "\u{2018}",
        "rquote" => "\u{2019}",
        "ldblquote" => "\u{201c}",
        "rdblquote" => "\u{201d}",
        "bullet" => "\u{2022}",
        "endash" => "\u{2013}",
        "emdash" => "\u{2014}",
        "emspace" => "\u{2003}",
        "enspace" => "\u{2002}",
        _ => return None,
    })
}

fn symbol(mark: u8) -> Option<&'static str> {
    Some(match mark {
        b'~' => "\u{a0}",
        b'_' => "-",
        b'\n' | b'\r' => "\n",
        b'{' => "{",
        b'}' => "}",
        b'\\' => "\\",
        _ => return None,
    })
}

/// The words of an RTF text; for one Outlook made from HTML, the HTML itself: `(plain, html)`,
/// one of which is empty.
pub fn text(data: &[u8]) -> (String, String) {
    let from_html = data.windows(9).any(|w| w == b"\\fromhtml");
    let ignored = [
        "fonttbl",
        "colortbl",
        "stylesheet",
        "info",
        "pict",
        "object",
        "header",
        "footer",
        "pntext",
        "mhtmltag",
        "generator",
        "listtable",
        "listoverridetable",
        "themedata",
        "datastore",
    ];
    #[derive(Clone, Copy)]
    struct State {
        skip: bool,
        /// Inside `\*\htmltag`.
        tag: bool,
        /// Inside `\htmlrtf ... \htmlrtf0`.
        hidden: bool,
        /// Characters written after `\uN` for programs that cannot read it.
        fallback: usize,
    }
    let mut state = State {
        skip: false,
        tag: false,
        hidden: false,
        fallback: 1,
    };
    let windows_1252 = Encoding::for_label("windows-1252").expect("a known label");
    let mut charset = windows_1252;
    let mut gather = Gather::new(charset);
    let mut stack = Vec::new();
    let mut passing = 0usize;
    let mut opening = false;
    for token in (Tokens { data, at: 0 }) {
        let shown = !state.skip && (!from_html || state.tag || !state.hidden);
        let first = std::mem::replace(&mut opening, matches!(token, Token::Open));
        match token {
            Token::Open => {
                if stack.len() >= MAX_GROUPS {
                    break;
                }
                stack.push(state);
                passing = 0;
            }
            Token::Close => {
                state = stack.pop().unwrap_or(state);
                passing = 0;
            }
            Token::Text(bytes) => {
                let drop = passing.min(bytes.len());
                passing -= drop;
                if shown && drop < bytes.len() {
                    gather.bytes(&bytes[drop..], charset);
                }
            }
            Token::Byte(code) => {
                if passing > 0 {
                    passing -= 1;
                } else if shown {
                    gather.bytes(&[code], charset);
                }
            }
            // `\*` marks a destination only where a group begins.
            Token::Symbol(b'*') => state.skip = state.skip || first,
            Token::Symbol(mark) => {
                if passing > 0 {
                    passing -= 1;
                } else if let (true, Some(said)) = (shown, symbol(mark)) {
                    gather.said(said);
                }
            }
            Token::Binary(_) => passing = passing.saturating_sub(1),
            Token::Word(word, number) => match word {
                "ansicpg" => {
                    gather.decode();
                    charset = number.and_then(code_page).unwrap_or(charset);
                }
                "uc" => {
                    if let Some(n @ 0..=9) = number {
                        state.fallback = n as usize;
                    }
                }
                "htmltag" => {
                    state.skip = false;
                    state.tag = true;
                }
                "htmlrtf" => state.hidden = number != Some(0),
                _ if ignored.contains(&word) => state.skip = true,
                "u" if shown => {
                    if let Some(number) = number {
                        gather.unit(number);
                        passing = state.fallback;
                    }
                }
                _ if shown => {
                    if let Some(said) = said(word) {
                        gather.said(if from_html && said == "\n" {
                            "\r\n"
                        } else {
                            said
                        });
                    }
                }
                _ => {}
            },
        }
    }
    let read = gather.take();
    let read = read.split('\0').next().unwrap_or("");
    if from_html {
        (String::new(), read.to_owned())
    } else {
        (read.trim().to_owned(), String::new())
    }
}

/// Where the text of a group goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sink {
    /// The story being read: the body, a header, a note.
    Story,
    Skip,
    FontTable,
    ColorTable,
    Styles,
    Info,
    /// One field of the information group.
    Property(&'static str),
    Picture,
    /// The written-out marker of a list item.
    Marker,
    Instruction,
    CommentAuthor,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Chars {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    hidden: bool,
    deleted: bool,
    /// Half points; 0 when not said.
    size: i64,
    font: Option<i64>,
    color: usize,
}

const PLAIN: Chars = Chars {
    bold: false,
    italic: false,
    underline: false,
    strike: false,
    hidden: false,
    deleted: false,
    size: 0,
    font: None,
    color: 0,
};

#[derive(Clone, Copy, Default, Debug)]
struct Paragraph {
    style: Option<i64>,
    outline: Option<i64>,
    list: bool,
    level: i64,
    in_table: bool,
}

#[derive(Clone)]
struct State {
    sink: Sink,
    chars: Chars,
    paragraph: Paragraph,
    fallback: usize,
    link: String,
    /// What ends with this group.
    closes: Option<Closes>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Closes {
    Header,
    Footer,
    Note,
    Comment,
    Field,
    Picture,
    Property,
    Instruction,
    Author,
}

#[derive(Clone, Copy, Default)]
struct CellDefinition {
    first: bool,
    merged: bool,
    down_first: bool,
    down: bool,
}

/// The blocks of one story as they are gathered.
#[derive(Default)]
struct Story {
    blocks: Vec<Block>,
    runs: Vec<Run>,
    marker: String,
    cell: Vec<Block>,
    cells: Vec<Vec<Block>>,
    rows: Vec<Vec<Cell>>,
    definitions: Vec<CellDefinition>,
    pending: CellDefinition,
    /// Column to the row and cell that began a vertical merge.
    merges: HashMap<usize, (usize, usize)>,
}

impl Story {
    fn end_table(&mut self) {
        if !self.cells.is_empty() {
            self.end_row();
        }
        if !self.rows.is_empty() {
            self.merges.clear();
            self.blocks
                .push(Block::table(std::mem::take(&mut self.rows)));
        }
    }

    fn end_row(&mut self) {
        let mut row: Vec<Cell> = Vec::new();
        for (column, blocks) in std::mem::take(&mut self.cells).into_iter().enumerate() {
            let definition = self.definitions.get(column).copied().unwrap_or_default();
            if definition.merged && !definition.first {
                if let Some(last) = row.last_mut() {
                    last.column_span += 1;
                    continue;
                }
            }
            if definition.down && !definition.down_first {
                if let Some(&(r, c)) = self.merges.get(&column) {
                    if let Some(cell) = self.rows.get_mut(r).and_then(|row| row.get_mut(c)) {
                        cell.row_span += 1;
                        continue;
                    }
                }
            }
            if definition.down_first {
                self.merges.insert(column, (self.rows.len(), row.len()));
            } else {
                self.merges.remove(&column);
            }
            row.push(Cell {
                blocks,
                column_span: 1,
                row_span: 1,
            });
        }
        self.rows.push(row);
    }

    fn finish(mut self) -> Vec<Block> {
        self.end_table();
        self.blocks
    }
}

fn opens(state: &mut State, sink: Sink, closes: Closes) {
    state.sink = sink;
    state.closes = Some(closes);
}

struct Picture {
    content_type: &'static str,
    data: Vec<u8>,
    high: Option<u8>,
}

struct Reader<'b> {
    budget: &'b mut Budget,
    document: Document,
    fonts: HashMap<i64, (String, Option<Encoding>)>,
    colors: Vec<String>,
    styles: HashMap<i64, String>,
    charset: Encoding,
    default_font: Option<i64>,
    gather: Gather,
    /// The body, then any header, footer, note or comment being read inside it.
    stories: Vec<Story>,
    picture: Option<Picture>,
    /// The character format of the bytes waiting in `gather`, and their link.
    waiting: (Chars, String),
    /// The open font, style or colour table entry.
    entry_font: i64,
    entry_style: i64,
    entry_name: String,
    color: (Option<i64>, Option<i64>, Option<i64>),
    instruction: String,
    author: String,
    note_kind: &'static str,
    date: [i64; 5],
}

impl Reader<'_> {
    fn story(&mut self) -> &mut Story {
        self.stories.last_mut().expect("the body stays")
    }

    fn encoding(&self, chars: &Chars) -> Encoding {
        chars
            .font
            .or(self.default_font)
            .and_then(|font| self.fonts.get(&font))
            .and_then(|font| font.1)
            .unwrap_or(self.charset)
    }

    /// Makes a run of the text that waits.
    fn flush(&mut self) -> Result<(), Error> {
        let text = self.gather.take();
        if text.is_empty() {
            return Ok(());
        }
        let (chars, link) = self.waiting.clone();
        self.budget.item(text.len() + link.len())?;
        let mut run = Run::plain(text);
        run.bold = chars.bold;
        run.italic = chars.italic;
        run.underline = chars.underline;
        run.strike = chars.strike;
        run.size = chars.size as f64 / 2.0;
        run.font = chars
            .font
            .or(self.default_font)
            .and_then(|font| self.fonts.get(&font))
            .map(|font| font.0.clone())
            .unwrap_or_default();
        run.color = self.colors.get(chars.color).cloned().unwrap_or_default();
        run.link = link;
        push_run(&mut self.story().runs, run);
        Ok(())
    }

    fn prepare(&mut self, state: &State) -> Result<(), Error> {
        if self.waiting.0 != state.chars || self.waiting.1 != state.link {
            self.flush()?;
            self.waiting = (state.chars, state.link.clone());
        }
        Ok(())
    }

    fn end_paragraph(&mut self, state: &State) -> Result<(), Error> {
        self.flush()?;
        self.budget.item(0)?;
        let style = state
            .paragraph
            .style
            .and_then(|s| self.styles.get(&s))
            .cloned()
            .unwrap_or_default();
        let story = self.story();
        let mut block = Block::paragraph(std::mem::take(&mut story.runs));
        let marker = std::mem::take(&mut story.marker).trim().to_owned();
        let level = style
            .to_ascii_lowercase()
            .strip_prefix("heading ")
            .and_then(|n| n.parse::<i64>().ok())
            .or(state.paragraph.outline.map(|l| l.saturating_add(1)))
            .filter(|l| (1..=9).contains(l));
        block.style = style;
        if let Some(level) = level {
            block.kind = "heading";
            block.level = level as usize;
            block.marker = marker;
        } else if state.paragraph.list || !marker.is_empty() {
            block.kind = "list-item";
            block.level = state.paragraph.level.clamp(0, 8) as usize + 1;
            block.marker = if marker.is_empty() {
                "•".to_owned()
            } else {
                marker
            };
        }
        if state.paragraph.in_table {
            story.cell.push(block);
        } else {
            story.end_table();
            story.blocks.push(block);
        }
        Ok(())
    }

    fn end_cell(&mut self, state: &State) -> Result<(), Error> {
        let mut state = state.clone();
        state.paragraph.in_table = true;
        self.end_paragraph(&state)?;
        self.budget.item(0)?;
        let story = self.story();
        let cell = std::mem::take(&mut story.cell);
        story.cells.push(cell);
        Ok(())
    }

    fn close(&mut self, closes: Closes, state: &State) -> Result<(), Error> {
        match closes {
            Closes::Header | Closes::Footer | Closes::Note | Closes::Comment => {
                self.flush()?;
                if !self.story().runs.is_empty() {
                    self.end_paragraph(state)?;
                }
                let blocks = match self.stories.pop() {
                    Some(story) => story.finish(),
                    None => return Ok(()),
                };
                match closes {
                    Closes::Header => self.document.headers.extend(blocks),
                    Closes::Footer => self.document.footers.extend(blocks),
                    Closes::Note => {
                        let id = format!("{}-{}", self.note_kind, self.document.notes.len() + 1);
                        self.budget.item(id.len())?;
                        let mut run = Run::plain("");
                        run.note.clone_from(&id);
                        push_run(&mut self.story().runs, run);
                        self.document.notes.push(Note {
                            id,
                            kind: self.note_kind,
                            blocks,
                        });
                    }
                    _ => {
                        let number = self.document.comments.len() + 1;
                        self.document.comments.push(Comment {
                            id: number.to_string(),
                            author: std::mem::take(&mut self.author),
                            date: String::new(),
                            blocks,
                        });
                    }
                }
            }
            Closes::Field => {}
            Closes::Picture => {
                if let Some(picture) = self.picture.take() {
                    if !picture.data.is_empty() {
                        self.budget.image(picture.data.len())?;
                        self.document.images.push(Image {
                            name: String::new(),
                            content_type: picture.content_type.to_owned(),
                            data: picture.data,
                            alt: String::new(),
                        });
                        let mut run = Run::plain("");
                        run.image = self.document.images.len() as i64 - 1;
                        self.budget.item(0)?;
                        self.story().runs.push(run);
                    }
                }
            }
            Closes::Property => {
                let text = self.gather.take();
                if let Sink::Property(name) = state.sink {
                    let value = if name == "created" || name == "modified" {
                        let [year, month, day, hour, minute] = self.date;
                        self.date = [0; 5];
                        if year == 0 {
                            String::new()
                        } else {
                            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:00")
                        }
                    } else {
                        text.trim().to_owned()
                    };
                    self.budget.item(value.len())?;
                    self.document.property(name, value);
                }
            }
            Closes::Instruction => {
                self.instruction = self.gather.take();
            }
            Closes::Author => self.author = self.gather.take().trim().to_owned(),
        }
        Ok(())
    }

    /// Text in a destination other than the story.
    fn aside(&mut self, state: &State, bytes: &[u8]) -> Result<(), Error> {
        let encoding = self.charset;
        match state.sink {
            Sink::Skip | Sink::Story => {}
            Sink::FontTable | Sink::Styles => {
                for part in bytes.split_inclusive(|&b| b == b';') {
                    let (name, ends) = match part.strip_suffix(b";") {
                        Some(name) => (name, true),
                        None => (part, false),
                    };
                    if self.entry_name.len() < 256 {
                        self.entry_name.push_str(&decode(name, encoding));
                    }
                    if ends {
                        let name = std::mem::take(&mut self.entry_name).trim().to_owned();
                        self.budget.item(name.len())?;
                        if state.sink == Sink::FontTable {
                            self.fonts.entry(self.entry_font).or_default().0 = name;
                        } else {
                            self.styles.insert(self.entry_style, name);
                            self.entry_style = 0;
                        }
                    }
                }
            }
            Sink::ColorTable => {
                for _ in bytes.iter().filter(|&&b| b == b';') {
                    let (r, g, b) = std::mem::take(&mut self.color);
                    let color = match (r, g, b) {
                        (None, None, None) => String::new(),
                        _ => {
                            let part = |v: Option<i64>| v.unwrap_or(0).clamp(0, 255);
                            format!("#{:02x}{:02x}{:02x}", part(r), part(g), part(b))
                        }
                    };
                    self.budget.item(color.len())?;
                    self.colors.push(color);
                }
            }
            Sink::Info => {}
            Sink::Property(_) | Sink::Instruction | Sink::CommentAuthor => {
                if self.gather.out.len() + self.gather.bytes.len() < 1 << 16 {
                    self.gather.bytes(bytes, encoding);
                }
            }
            Sink::Marker => {
                if self.story().marker.len() < 64 {
                    let text = decode(bytes, encoding);
                    self.story().marker.push_str(&text);
                }
            }
            Sink::Picture => {
                if let Some(picture) = &mut self.picture {
                    for &b in bytes {
                        let Some(digit) = (b as char).to_digit(16) else {
                            continue;
                        };
                        match picture.high.take() {
                            Some(high) => picture.data.push(high * 16 + digit as u8),
                            None => picture.high = Some(digit as u8),
                        }
                    }
                    if picture.data.len() > self.budget.limits.max_image_bytes {
                        return Err(Error::limit("picture bytes"));
                    }
                }
            }
        }
        Ok(())
    }

    /// A control word that names a destination. Answers whether it was one.
    fn destination(&mut self, word: &str, state: &mut State) -> Result<bool, Error> {
        match word {
            "fonttbl" => state.sink = Sink::FontTable,
            "colortbl" => state.sink = Sink::ColorTable,
            "stylesheet" => state.sink = Sink::Styles,
            "info" => state.sink = Sink::Info,
            "title" => opens(state, Sink::Property("title"), Closes::Property),
            "subject" => opens(state, Sink::Property("subject"), Closes::Property),
            "author" => opens(state, Sink::Property("creator"), Closes::Property),
            "keywords" => opens(state, Sink::Property("keywords"), Closes::Property),
            "doccomm" => opens(state, Sink::Property("description"), Closes::Property),
            "operator" => opens(state, Sink::Property("last_modified_by"), Closes::Property),
            "company" => opens(state, Sink::Property("company"), Closes::Property),
            "creatim" => opens(state, Sink::Property("created"), Closes::Property),
            "revtim" => opens(state, Sink::Property("modified"), Closes::Property),
            "header" | "headerl" | "headerr" | "headerf" => {
                self.flush()?;
                self.stories.push(Story::default());
                state.sink = Sink::Story;
                state.closes = Some(Closes::Header);
            }
            "footer" | "footerl" | "footerr" | "footerf" => {
                self.flush()?;
                self.stories.push(Story::default());
                state.sink = Sink::Story;
                state.closes = Some(Closes::Footer);
            }
            "footnote" | "annotation" => {
                self.flush()?;
                if self.stories.len() >= 8 {
                    state.sink = Sink::Skip;
                    return Ok(true);
                }
                self.stories.push(Story::default());
                self.note_kind = "footnote";
                state.sink = Sink::Story;
                state.paragraph = Paragraph::default();
                state.closes = Some(if word == "footnote" {
                    Closes::Note
                } else {
                    Closes::Comment
                });
            }
            "ftnalt" => self.note_kind = "endnote",
            "atnauthor" => {
                // The words before a comment are the text's, not its author's name.
                self.flush()?;
                opens(state, Sink::CommentAuthor, Closes::Author);
            }
            "pict" => {
                self.flush()?;
                self.picture = Some(Picture {
                    content_type: "application/octet-stream",
                    data: Vec::new(),
                    high: None,
                });
                opens(state, Sink::Picture, Closes::Picture);
            }
            "listtext" | "pntext" => state.sink = Sink::Marker,
            "field" => {
                self.flush()?;
                self.instruction.clear();
                state.closes = Some(Closes::Field);
            }
            "fldinst" => opens(state, Sink::Instruction, Closes::Instruction),
            "fldrslt" => {
                self.flush()?;
                let link = field_link(&self.instruction);
                if !link.is_empty() {
                    state.link = link;
                }
                state.sink = Sink::Story;
            }
            // Destinations marked as ignorable that hold text or pictures that are shown.
            "shppict" | "shpinst" | "shptxt" => state.sink = Sink::Story,
            "nonshppict" | "object" | "objdata" | "listtable" | "listoverridetable"
            | "themedata" | "datastore" | "generator" | "revtbl" | "rsidtbl" | "pn" | "sp"
            | "xe" | "tc" | "txe" | "rxe" | "bkmkstart" | "bkmkend" | "private" | "mmathPr"
            | "colorschememapping" | "latentstyles" | "atnid" | "atnref" | "atndate"
            | "atrfstart" | "atrfend" | "ftnsep" | "ftnsepc" | "aftnsep" | "aftnsepc"
            | "printim" | "buptim" => state.sink = Sink::Skip,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn word(&mut self, word: &str, number: Option<i64>, state: &mut State) -> Result<(), Error> {
        let on = number != Some(0);
        let n = number.unwrap_or(0);
        match word {
            "ansicpg" => {
                self.flush()?;
                if let Some(charset) = number.and_then(code_page) {
                    self.charset = charset;
                }
            }
            "mac" => {
                if let Some(charset) = code_page(10000) {
                    self.charset = charset;
                }
            }
            "deff" => self.default_font = number,
            "uc" => {
                if let Some(n @ 0..=9) = number {
                    state.fallback = n as usize;
                }
            }
            "f" => match state.sink {
                Sink::FontTable => {
                    self.entry_font = n;
                    self.entry_name.clear();
                }
                _ => state.chars.font = number,
            },
            "fcharset" if state.sink == Sink::FontTable => {
                let encoding = charset_page(n).and_then(code_page);
                if encoding.is_some() {
                    self.fonts.entry(self.entry_font).or_default().1 = encoding;
                }
            }
            "cpg" if state.sink == Sink::FontTable => {
                self.fonts.entry(self.entry_font).or_default().1 = code_page(n);
            }
            "red" => self.color.0 = number,
            "green" => self.color.1 = number,
            "blue" => self.color.2 = number,
            "s" if state.sink == Sink::Styles => self.entry_style = n,
            "yr" => self.date[0] = n.clamp(0, 9999),
            "mo" => self.date[1] = n.clamp(0, 99),
            "dy" => self.date[2] = n.clamp(0, 99),
            "hr" => self.date[3] = n.clamp(0, 99),
            "min" => self.date[4] = n.clamp(0, 99),
            "pngblip" | "jpegblip" | "emfblip" | "wmetafile" => {
                if let Some(picture) = &mut self.picture {
                    picture.content_type = match word {
                        "pngblip" => "image/png",
                        "jpegblip" => "image/jpeg",
                        "emfblip" => "image/emf",
                        _ => "image/wmf",
                    };
                }
            }
            _ => {}
        }
        if state.sink != Sink::Story {
            return Ok(());
        }
        match word {
            "plain" => state.chars = PLAIN,
            "pard" => state.paragraph = Paragraph::default(),
            "b" => state.chars.bold = on,
            "i" => state.chars.italic = on,
            "ul" | "uld" | "uldb" | "ulw" => state.chars.underline = on,
            "ulnone" => state.chars.underline = false,
            "strike" | "striked" => state.chars.strike = on,
            "v" => state.chars.hidden = on,
            "deleted" => state.chars.deleted = on,
            "fs" => state.chars.size = n.clamp(0, 8000),
            "cf" => state.chars.color = usize::try_from(n).unwrap_or(0),
            "s" => state.paragraph.style = number,
            "outlinelevel" => state.paragraph.outline = number.filter(|l| (0..9).contains(l)),
            "ls" => state.paragraph.list = n != 0,
            "ilvl" => state.paragraph.level = n,
            "intbl" => state.paragraph.in_table = true,
            "par" => self.end_paragraph(state)?,
            "sect" => {}
            "cell" => self.end_cell(state)?,
            "row" => {
                self.flush()?;
                let story = self.story();
                story.end_row();
            }
            // A table inside a table is read as text of the cell around it.
            "nestcell" => {
                self.prepare(state)?;
                self.gather.said("\t");
            }
            "nestrow" => {
                self.prepare(state)?;
                self.gather.said("\n");
            }
            "trowd" => {
                let story = self.story();
                story.definitions.clear();
                story.pending = CellDefinition::default();
            }
            "clmgf" => self.story().pending.first = true,
            "clmrg" => self.story().pending.merged = true,
            "clvmgf" => self.story().pending.down_first = true,
            "clvmrg" => self.story().pending.down = true,
            "cellx" => {
                let story = self.story();
                if story.definitions.len() < 1024 {
                    let pending = std::mem::take(&mut story.pending);
                    story.definitions.push(pending);
                }
            }
            _ => {
                if let Some(said) = said(word) {
                    if !state.chars.hidden && !state.chars.deleted {
                        self.prepare(state)?;
                        self.gather.said(said);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn read(data: &[u8], budget: &mut Budget) -> Result<Document, Error> {
    if !data.starts_with(b"{\\rtf") {
        return Err(Error::format("the file does not begin as RTF does"));
    }
    let charset = code_page(1252).expect("a known code page");
    let mut reader = Reader {
        budget,
        document: Document::default(),
        fonts: HashMap::new(),
        colors: Vec::new(),
        styles: HashMap::new(),
        charset,
        default_font: None,
        gather: Gather::new(charset),
        stories: vec![Story::default()],
        picture: None,
        waiting: (PLAIN, String::new()),
        entry_font: 0,
        entry_style: 0,
        entry_name: String::new(),
        color: (None, None, None),
        instruction: String::new(),
        author: String::new(),
        note_kind: "footnote",
        date: [0; 5],
    };
    let mut state = State {
        sink: Sink::Story,
        chars: PLAIN,
        paragraph: Paragraph::default(),
        fallback: 1,
        link: String::new(),
        closes: None,
    };
    let mut stack: Vec<State> = Vec::new();
    let mut passing = 0usize;
    let mut opening = false;
    // `\*` was just read: the group is ignored unless its word is known.
    let mut ignorable = false;
    for token in (Tokens { data, at: 0 }) {
        let shown = !state.chars.hidden && !state.chars.deleted;
        let first = std::mem::replace(&mut opening, matches!(token, Token::Open));
        match token {
            Token::Open => {
                if stack.len() >= MAX_GROUPS {
                    break;
                }
                stack.push(state.clone());
                state.closes = None;
                passing = 0;
            }
            Token::Close => {
                passing = 0;
                if let Some(closes) = state.closes {
                    reader.close(closes, &state)?;
                }
                if let Some(before) = stack.pop() {
                    state = before;
                }
                // The text before a group and after it may look different.
                if state.sink == Sink::Story {
                    reader.prepare(&state)?;
                }
            }
            Token::Text(bytes) => {
                let drop = passing.min(bytes.len());
                passing -= drop;
                let bytes = &bytes[drop..];
                if bytes.is_empty() {
                } else if state.sink != Sink::Story {
                    reader.aside(&state, bytes)?;
                } else if shown {
                    reader.prepare(&state)?;
                    let encoding = reader.encoding(&state.chars);
                    reader.gather.bytes(bytes, encoding);
                    if reader.gather.out.len() + reader.gather.bytes.len() > 1 << 16 {
                        reader.flush()?;
                    }
                }
            }
            Token::Byte(code) => {
                if passing > 0 {
                    passing -= 1;
                } else if state.sink != Sink::Story {
                    reader.aside(&state, &[code])?;
                } else if shown {
                    reader.prepare(&state)?;
                    let encoding = reader.encoding(&state.chars);
                    reader.gather.bytes(&[code], encoding);
                    if reader.gather.bytes.len() > 1 << 16 {
                        reader.flush()?;
                    }
                }
            }
            Token::Symbol(b'*') => ignorable = first,
            Token::Symbol(mark) => {
                if passing > 0 {
                    passing -= 1;
                } else if let Some(said) = symbol(mark) {
                    if matches!(mark, b'\n' | b'\r') && state.sink == Sink::Story {
                        reader.end_paragraph(&state)?;
                    } else if state.sink != Sink::Story {
                        reader.aside(&state, said.as_bytes())?;
                    } else if shown {
                        reader.prepare(&state)?;
                        reader.gather.said(said);
                    }
                }
            }
            Token::Binary(bytes) => {
                if passing > 0 {
                    passing -= 1;
                } else if state.sink == Sink::Picture {
                    if let Some(picture) = &mut reader.picture {
                        if picture.data.len() + bytes.len() > reader.budget.limits.max_image_bytes {
                            return Err(Error::limit("picture bytes"));
                        }
                        picture.data.extend_from_slice(bytes);
                    }
                }
            }
            Token::Word(word, number) => {
                if state.sink == Sink::Skip {
                    ignorable = false;
                    continue;
                }
                let known = reader.destination(word, &mut state)?;
                if std::mem::take(&mut ignorable) && !known {
                    state.sink = Sink::Skip;
                    continue;
                }
                if known {
                    continue;
                }
                if word == "u" {
                    if let Some(number) = number {
                        passing = state.fallback;
                        if state.sink == Sink::Story {
                            if shown {
                                reader.prepare(&state)?;
                                reader.gather.unit(number);
                            }
                        } else if let Some(c) = char::from_u32(number.rem_euclid(65536) as u32) {
                            match state.sink {
                                Sink::Marker => {
                                    if reader.story().marker.len() < 64 {
                                        reader.story().marker.push(c);
                                    }
                                }
                                Sink::Property(_) | Sink::Instruction | Sink::CommentAuthor => {
                                    let mut buffer = [0; 4];
                                    reader.gather.said(c.encode_utf8(&mut buffer));
                                }
                                Sink::FontTable | Sink::Styles if reader.entry_name.len() < 256 => {
                                    reader.entry_name.push(c);
                                }
                                _ => {}
                            }
                        }
                    }
                } else {
                    reader.word(word, number, &mut state)?;
                }
            }
        }
    }
    // Groups left open end here.
    while reader.stories.len() > 1 {
        reader.close(Closes::Header, &state)?;
    }
    reader.flush()?;
    if !reader.story().runs.is_empty() || !reader.story().cell.is_empty() {
        reader.end_paragraph(&state)?;
    }
    let body = reader.stories.pop().expect("the body stays");
    let cell = body.cell.clone();
    reader.document.blocks = body.finish();
    reader.document.blocks.extend(cell);
    Ok(reader.document)
}
