//! Office documents as structure: blocks of runs, tables, slides, notes, comments and pictures,
//! from `.docx`, `.pptx`, `.odt`, `.odp`, `.ods`, `.rtf` and `.doc`.
//!
//! The zip formats are read through [`Parts`], which the caller gives. A damaged or hostile file
//! is an error or a result bounded by [`Limits`].

mod check;
mod dates;
mod doc;
mod docformat;
mod docx;
mod docx_text;
mod docx_write;
mod flow;
mod looks;
mod losses;
#[doc(hidden)]
pub mod mathml;
mod odf;
mod odf_text;
mod odf_write;
mod pptx;
mod raw;
pub mod rtf;
pub mod text;
mod theme;
pub mod value;
#[doc(hidden)]
pub mod xml;

use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn format(message: impl Into<String>) -> Error {
        Error {
            code: "E_DOCUMENT_FORMAT",
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Error {
        Error {
            code: "E_DOCUMENT_UNSUPPORTED",
            message: message.into(),
        }
    }

    pub fn encrypted() -> Error {
        Error {
            code: "E_DOCUMENT_ENCRYPTED",
            message: "the document is encrypted with a password".to_owned(),
        }
    }

    pub fn limit(what: &str) -> Error {
        Error {
            code: "E_DOCUMENT_LIMIT",
            message: format!("the document needs more {what} than the limits allow"),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The file.
    pub max_bytes: usize,
    /// All parts decompressed, together.
    pub max_part_bytes: usize,
    /// Blocks, runs and cells, together.
    pub max_items: usize,
    /// All text.
    pub max_text_bytes: usize,
    /// All pictures.
    pub max_image_bytes: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_bytes: 256 << 20,
            max_part_bytes: 512 << 20,
            max_items: 4_000_000,
            max_text_bytes: 128 << 20,
            max_image_bytes: 256 << 20,
        }
    }
}

/// The parts of a zip package.
pub trait Parts {
    /// Whether there is an entry of this name.
    fn has(&self, name: &str) -> bool;
    /// The entry's bytes, or `None` when there is no such entry. No entry is larger than `limit`.
    fn read(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error>;
    /// The names of the entries.
    fn names(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// In points; 0 when the document does not say.
    pub size: f64,
    pub font: String,
    /// `#rrggbb`, or "".
    pub color: String,
    /// Where a hyperlink leads, or "".
    pub link: String,
    /// The id of the footnote or endnote this run marks, or "".
    pub note: String,
    /// The index of the picture this run shows, or -1.
    pub image: i64,
}

impl Run {
    pub fn plain(text: impl Into<String>) -> Run {
        Run {
            text: text.into(),
            image: -1,
            ..Run::default()
        }
    }

    fn same_format(&self, other: &Run) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
            && self.strike == other.strike
            && self.size == other.size
            && self.font == other.font
            && self.color == other.color
            && self.link == other.link
            && self.note.is_empty()
            && other.note.is_empty()
            && self.image < 0
            && other.image < 0
    }
}

/// Appends a run, joining it to the one before when they look the same.
pub(crate) fn push_run(runs: &mut Vec<Run>, run: Run) {
    if run.text.is_empty() && run.image < 0 && run.note.is_empty() {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.same_format(&run) => last.text.push_str(&run.text),
        _ => runs.push(run),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub column_span: usize,
    pub row_span: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// `paragraph`, `heading`, `list-item` or `table`.
    pub kind: &'static str,
    /// A heading's level, or a list item's depth, from 1.
    pub level: usize,
    /// A list item's number or bullet as written.
    pub marker: String,
    /// The paragraph style's name.
    pub style: String,
    pub runs: Vec<Run>,
    pub rows: Vec<Vec<Cell>>,
}

impl Block {
    pub(crate) fn paragraph(runs: Vec<Run>) -> Block {
        Block {
            kind: "paragraph",
            runs,
            ..Block::default()
        }
    }

    pub(crate) fn table(rows: Vec<Vec<Cell>>) -> Block {
        Block {
            kind: "table",
            rows,
            ..Block::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Image {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
    pub alt: String,
}

#[derive(Clone, Debug, Default)]
pub struct Note {
    pub id: String,
    /// `footnote` or `endnote`.
    pub kind: &'static str,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub date: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default)]
pub struct Change {
    /// `insert` or `delete`.
    pub kind: &'static str,
    pub author: String,
    pub date: String,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct Slide {
    pub title: String,
    pub blocks: Vec<Block>,
    pub notes: Vec<Block>,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub format: &'static str,
    pub blocks: Vec<Block>,
    pub slides: Vec<Slide>,
    pub notes: Vec<Note>,
    pub comments: Vec<Comment>,
    pub headers: Vec<Block>,
    pub footers: Vec<Block>,
    pub images: Vec<Image>,
    pub changes: Vec<Change>,
    pub properties: Vec<(String, String)>,
}

impl Document {
    pub(crate) fn property(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() && !self.properties.iter().any(|(k, _)| k == name) {
            self.properties.push((name.to_owned(), value));
        }
    }
}

/// What a reader has used of its limits.
#[derive(Debug)]
pub(crate) struct Budget {
    pub limits: Limits,
    items: usize,
    text: usize,
    parts: usize,
    images: usize,
}

impl Budget {
    fn new(limits: Limits) -> Budget {
        Budget {
            limits,
            items: 0,
            text: 0,
            parts: 0,
            images: 0,
        }
    }

    pub fn item(&mut self, text: usize) -> Result<(), Error> {
        self.items += 1;
        self.text = self.text.saturating_add(text);
        if self.items > self.limits.max_items {
            return Err(Error::limit("paragraphs and runs"));
        }
        if self.text > self.limits.max_text_bytes {
            return Err(Error::limit("text"));
        }
        Ok(())
    }

    pub fn image(&mut self, bytes: usize) -> Result<(), Error> {
        self.images = self.images.saturating_add(bytes);
        if self.images > self.limits.max_image_bytes {
            return Err(Error::limit("picture bytes"));
        }
        Ok(())
    }

    pub fn part(&mut self, parts: &mut dyn Parts, name: &str) -> Result<Option<Vec<u8>>, Error> {
        let left = self.limits.max_part_bytes.saturating_sub(self.parts);
        let data = parts.read(name, left)?;
        if let Some(data) = &data {
            self.parts = self.parts.saturating_add(data.len());
            if self.parts > self.limits.max_part_bytes {
                return Err(Error::limit("decompressed bytes"));
            }
        }
        Ok(data)
    }
}

/// Which format the bytes are, from their first bytes and, for a zip package, its entries.
pub fn detect(head: &[u8], parts: Option<&dyn Parts>) -> Option<&'static str> {
    if head.starts_with(b"{\\rtf") {
        return Some("rtf");
    }
    if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Some("doc");
    }
    let parts = parts?;
    if parts.has("word/document.xml") {
        return Some("docx");
    }
    if parts.has("ppt/presentation.xml") {
        return Some("pptx");
    }
    None
}

/// Reads a zip package: `format` is "docx", "pptx", "odt", "odp" or "ods", or "" to tell from the
/// entries. With `list_changes` the tracked changes are listed; the text is always the text with
/// them accepted.
pub fn read_package(
    parts: &mut dyn Parts,
    format: &str,
    list_changes: bool,
    limits: Limits,
) -> Result<Document, Error> {
    let mut budget = Budget::new(limits);
    let format = match format {
        "" => match detect(b"", Some(parts)) {
            Some(found) => found,
            None => match budget.part(parts, "mimetype")?.as_deref() {
                Some(b"application/vnd.oasis.opendocument.text") => "odt",
                Some(b"application/vnd.oasis.opendocument.presentation") => "odp",
                Some(b"application/vnd.oasis.opendocument.text-template") => "odt",
                Some(b"application/vnd.oasis.opendocument.spreadsheet") => "ods",
                Some(other) => {
                    return Err(Error::unsupported(format!(
                        "a package of type {} is not read",
                        String::from_utf8_lossy(&other[..other.len().min(100)])
                    )))
                }
                None => return Err(Error::format("the zip file is not an office document")),
            },
        },
        "docx" => "docx",
        "pptx" => "pptx",
        "odt" => "odt",
        "odp" => "odp",
        "ods" => "ods",
        _ => return Err(Error::unsupported("the format is not one that is read")),
    };
    let mut document = match format {
        "docx" => docx::read(parts, &mut budget, list_changes)?,
        "pptx" => pptx::read(parts, &mut budget)?,
        _ => odf::read(parts, &mut budget, list_changes)?,
    };
    document.format = format;
    Ok(document)
}

/// Reads a `.docx` or `.odt` package in detail; `format` is "docx", "odt" or "" to tell.
pub fn read_text(
    parts: &mut dyn Parts,
    format: &str,
    limits: Limits,
) -> Result<text::OfficeText, Error> {
    let mut budget = Budget::new(limits);
    let format = match format {
        "" => match detect(b"", Some(parts)) {
            Some(found) => found,
            None => match budget.part(parts, "mimetype")?.as_deref() {
                Some(
                    b"application/vnd.oasis.opendocument.text"
                    | b"application/vnd.oasis.opendocument.text-template",
                ) => "odt",
                Some(_) => "",
                None => return Err(Error::format("the zip file is not an office document")),
            },
        },
        other => other,
    };
    match format {
        "docx" => docx_text::read(parts, &mut budget),
        "odt" => odf_text::read(parts, &mut budget),
        _ => Err(Error::unsupported("the format is not one that is read")),
    }
}

/// The parts of a `.docx` or `.odt` package, in the order the zip file holds them.
pub fn write_text(text: &text::OfficeText, format: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    check::check(text)?;
    let mut text = text.clone();
    text.tidy();
    match format {
        "docx" => docx_write::write(&text),
        "odt" => odf_write::write(&text),
        _ => Err(Error::unsupported("the format is not one that is written")),
    }
}

pub use losses::losses as text_losses;

/// Reads an `.rtf` or `.doc` file.
pub fn read_flat(data: &[u8], format: &str, limits: Limits) -> Result<Document, Error> {
    if data.len() > limits.max_bytes {
        return Err(Error::limit("bytes (max_bytes)"));
    }
    let mut budget = Budget::new(limits);
    let mut document = match format {
        "rtf" => rtf::read(data, &mut budget)?,
        "doc" => doc::read(data, &mut budget)?,
        _ => return Err(Error::unsupported("the format is not one that is read")),
    };
    document.format = if format == "rtf" { "rtf" } else { "doc" };
    Ok(document)
}

/// What a character of the Symbol font stands for. Word stores them as `F0xx` or as the plain
/// code.
pub(crate) fn symbol(c: char) -> char {
    let code = u32::from(c);
    let code = if (0xF000..0xF100).contains(&code) {
        code - 0xF000
    } else {
        code
    };
    const UPPER: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
    const LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
    match code {
        0x41..=0x5A => UPPER.chars().nth(code as usize - 0x41).unwrap_or(c),
        0x61..=0x7A => LOWER.chars().nth(code as usize - 0x61).unwrap_or(c),
        0x20..=0x40 | 0x5B | 0x5D | 0x5F | 0x7B..=0x7D => char::from_u32(code).unwrap_or(c),
        0xA3 => '≤',
        0xA5 => '∞',
        0xAC => '←',
        0xAD => '↑',
        0xAE => '→',
        0xAF => '↓',
        0xB0 => '°',
        0xB1 => '±',
        0xB3 => '≥',
        0xB4 => '×',
        0xB5 => '∝',
        0xB6 => '∂',
        0xB7 => '•',
        0xB8 => '÷',
        0xB9 => '≠',
        0xBA => '≡',
        0xBB => '≈',
        0xBC => '…',
        0xD2 | 0xE2 => '®',
        0xD3 | 0xE3 => '©',
        0xD4 | 0xE4 => '™',
        0xD5 => '∏',
        0xD6 => '√',
        0xD7 => '⋅',
        0xDE => '⇒',
        0xE5 => '∑',
        0xF2 => '∫',
        _ => c,
    }
}

/// The part a relationship of the part `base` names; a name may not climb out of the package.
#[doc(hidden)]
pub fn resolve(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').collect()
    };
    // The base is a file: its folder is what relative targets start from.
    if !target.starts_with('/') {
        parts.pop();
    }
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// The media type of a picture by its name.
pub(crate) fn image_type(name: &str) -> &'static str {
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "emf" => "image/emf",
        "wmf" => "image/wmf",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Numbers used once: a loop in a chain of references ends.
pub(crate) type Seen = HashSet<String>;
