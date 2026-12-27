//! Spreadsheet workbooks as workbooks: sheets of cells with values, formulas and styles, read from
//! `.xlsx`, `.xlsm` and `.ods` and written to `.xlsx` and `.ods`.
//!
//! A formula is text in and text out: nothing here works one out. The zip formats are read through
//! [`Parts`](guion_office::Parts), and written as a list of parts the caller packs.

pub mod dates;
mod extras;
mod formula;
mod markup;
mod ods;
mod ods_rules;
mod ods_write;
mod table;
pub mod value;
mod xlsx;
mod xlsx_rules;
mod xlsx_write;

use std::sync::Arc;

use guion_sort::ColdSort as _;

use guion_office::Parts;
use table::Names;

pub use extras::{LineLook, Note, Point, Rule, Span};
pub use formula::shift_formula;

/// The rows and columns a sheet has.
pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLUMNS: u32 = 16_384;
/// The most characters one cell holds.
pub const MAX_CELL_CHARS: usize = 32_767;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    pub fn format(message: impl Into<String>) -> Error {
        Error {
            code: "E_WORKBOOK_FORMAT",
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Error {
        Error {
            code: "E_WORKBOOK_UNSUPPORTED",
            message: message.into(),
        }
    }

    pub fn encrypted() -> Error {
        Error {
            code: "E_WORKBOOK_ENCRYPTED",
            message: "the workbook is encrypted with a password".to_owned(),
        }
    }

    pub fn limit(what: &str) -> Error {
        Error {
            code: "E_WORKBOOK_LIMIT",
            message: format!("the workbook needs more {what} than the limits allow"),
        }
    }

    /// A model that cannot be written.
    pub fn invalid(message: impl Into<String>) -> Error {
        Error {
            code: "E_WORKBOOK_INVALID",
            message: message.into(),
        }
    }
}

/// What the zip reader and the XML reader report, under this module's codes.
impl From<guion_office::Error> for Error {
    fn from(error: guion_office::Error) -> Error {
        let code = match error.code {
            "E_DOCUMENT_LIMIT" => "E_WORKBOOK_LIMIT",
            "E_DOCUMENT_ENCRYPTED" => "E_WORKBOOK_ENCRYPTED",
            "E_DOCUMENT_UNSUPPORTED" => "E_WORKBOOK_UNSUPPORTED",
            _ => "E_WORKBOOK_FORMAT",
        };
        Error {
            code,
            message: error.message.replace("the document", "the workbook"),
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
    /// Cells of all sheets, together.
    pub max_cells: usize,
    pub max_sheets: usize,
    /// Cell formats the file declares.
    pub max_styles: usize,
    /// The text of all cells and formulas, a shared string counted at every use.
    pub max_text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_bytes: 256 << 20,
            max_part_bytes: 512 << 20,
            max_cells: 2_000_000,
            max_sheets: 1_024,
            max_styles: 65_536,
            max_text_bytes: 128 << 20,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CellValue {
    #[default]
    Empty,
    Number(f64),
    Text(Arc<str>),
    Bool(bool),
    /// `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM:SS[.fff]` or `HH:MM:SS[.fff]`.
    Date(String),
    /// `#DIV/0!` and the like.
    Error(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Border {
    /// `thin`, `medium` and the other line styles, or "" for none.
    pub line: String,
    /// `#rrggbb`, or "".
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    /// An Excel number format code; "" is General.
    pub number_format: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// "" is the workbook's default font.
    pub font_name: String,
    /// In points; 0 is the workbook's default size.
    pub font_size: f64,
    pub font_color: String,
    pub fill_color: String,
    pub horizontal: String,
    pub vertical: String,
    pub wrap: bool,
    pub strike: bool,
    /// Steps in from the side the text is set to.
    pub indent: u32,
    /// Left, right, top, bottom.
    pub borders: [Border; 4],
}

impl Style {
    /// A text that two styles share only if they are the same.
    fn key(&self) -> String {
        let mut out = String::new();
        let mut text = |part: &str| {
            // Its length first, so that where one part ends is never in doubt.
            out.push(char::from_u32(part.len() as u32 % 0xd800).unwrap_or('\0'));
            out.push_str(part);
        };
        text(&self.number_format);
        text(&self.font_name);
        text(&self.font_color);
        text(&self.fill_color);
        text(&self.horizontal);
        text(&self.vertical);
        for border in &self.borders {
            text(&border.line);
            text(&border.color);
        }
        let flags = u32::from(self.bold)
            | u32::from(self.italic) << 1
            | u32::from(self.underline) << 2
            | u32::from(self.wrap) << 3
            | u32::from(self.strike) << 4
            | self.indent.min(250) << 5;
        out.push(char::from_u32(flags).unwrap_or('\0'));
        out.push_str(&self.font_size.to_bits().to_string());
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// From 0.
    pub row: u32,
    pub column: u32,
    pub value: CellValue,
    /// Without the leading `=`; "" when the cell has none.
    pub formula: String,
    /// An index into [`Workbook::styles`].
    pub style: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub first_row: u32,
    pub first_column: u32,
    pub last_row: u32,
    pub last_column: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// In row order, then column order.
    pub cells: Vec<Cell>,
    /// (column, width in characters), in column order.
    pub column_widths: Vec<(u32, f64)>,
    /// (row, height in points), in row order.
    pub row_heights: Vec<(u32, f64)>,
    pub frozen_rows: u32,
    pub frozen_columns: u32,
    pub merged: Vec<Range>,
    pub autofilter: Option<Range>,
    /// The cells that one formula fills, its first cell holding it.
    pub arrays: Vec<Range>,
    /// `visible`, `hidden` or `very-hidden`.
    pub visibility: String,
    pub notes: Vec<Note>,
    pub hidden_rows: Vec<Span>,
    pub hidden_columns: Vec<Span>,
    pub row_looks: Vec<LineLook>,
    pub column_looks: Vec<LineLook>,
    /// The first has the last word.
    pub rules: Vec<Rule>,
    /// The width of a column that has none of its own, in characters, or 0.
    pub usual_width: f64,
    /// The height of a row that has none of its own, in points, or 0.
    pub usual_height: f64,
    pub no_grid_lines: bool,
    pub tab_color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub name: String,
    pub refers_to: String,
    /// The sheet a local name belongs to, or "".
    pub sheet: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workbook {
    /// `xlsx`, `xlsm` or `ods` for a workbook that was read.
    pub format: String,
    pub sheets: Vec<Sheet>,
    pub names: Vec<Name>,
    pub date_1904: bool,
    /// title, subject, creator, keywords, description, created, modified, last_modified_by.
    pub properties: Vec<(String, String)>,
    /// The file holds macros, which are not read.
    pub has_macros: bool,
    /// The distinct styles; the first is the plain one.
    pub styles: Vec<Style>,
    /// The font of a style that names none, and its size in points; "" and 0 where unsaid.
    pub font_name: String,
    pub font_size: f64,
    /// Why what was given beside the workbook does not fit it.
    pub misfit: Option<String>,
}

/// Collects distinct styles.
#[derive(Default)]
pub struct StyleSet {
    pub styles: Vec<Style>,
    index: Names,
}

impl StyleSet {
    pub fn new() -> StyleSet {
        let mut set = StyleSet::default();
        set.insert(Style::default());
        set
    }

    pub fn insert(&mut self, style: Style) -> u32 {
        let (at, added) = self.index.add(&style.key());
        if added {
            self.styles.push(style);
        }
        at as u32
    }
}

/// Counts what a read takes against its limits.
pub(crate) struct Budget {
    pub limits: Limits,
    parts: usize,
    cells: usize,
    text: usize,
}

impl Budget {
    fn new(limits: Limits) -> Budget {
        Budget {
            limits,
            parts: 0,
            cells: 0,
            text: 0,
        }
    }

    pub fn cells(&mut self, count: usize) -> Result<(), Error> {
        self.cells = self.cells.saturating_add(count);
        if self.cells > self.limits.max_cells {
            return Err(Error::limit("cells (max_cells)"));
        }
        Ok(())
    }

    pub fn text(&mut self, bytes: usize) -> Result<(), Error> {
        self.text = self.text.saturating_add(bytes);
        if self.text > self.limits.max_text_bytes {
            return Err(Error::limit("text (max_text_bytes)"));
        }
        Ok(())
    }

    pub fn part(&mut self, parts: &mut dyn Parts, name: &str) -> Result<Option<Vec<u8>>, Error> {
        let left = self.limits.max_part_bytes.saturating_sub(self.parts);
        let found = parts.read(name, left)?;
        if let Some(data) = &found {
            self.parts = self.parts.saturating_add(data.len());
            if self.parts > self.limits.max_part_bytes {
                return Err(Error::limit("decompressed bytes (max_part_bytes)"));
            }
        }
        Ok(found)
    }
}

/// Reads an `.xlsx`, `.xlsm` or `.ods` package, told apart by its parts.
pub fn read(parts: &mut dyn Parts, limits: Limits) -> Result<Workbook, Error> {
    let mut budget = Budget::new(limits);
    if parts.has("xl/workbook.xml") {
        return xlsx::read(parts, &mut budget);
    }
    if parts.has("xl/workbook.bin") {
        return Err(Error::unsupported(
            "an .xlsb workbook is not read here; the frames package reads its values",
        ));
    }
    match budget.part(parts, "mimetype")?.as_deref() {
        Some(
            b"application/vnd.oasis.opendocument.spreadsheet"
            | b"application/vnd.oasis.opendocument.spreadsheet-template",
        ) => ods::read(parts, &mut budget),
        _ => Err(Error::unsupported(
            "the zip file is not a spreadsheet workbook",
        )),
    }
}

/// What to say of bytes that are not a zip package.
pub fn not_a_package(data: &[u8]) -> Error {
    if data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        let marker: Vec<u8> = "EncryptedPackage".bytes().flat_map(|b| [b, 0]).collect();
        if data.windows(marker.len()).any(|w| w == marker.as_slice()) {
            return Error::encrypted();
        }
        return Error::unsupported(
            "an .xls workbook is not read here; the frames package reads its values",
        );
    }
    Error::unsupported("the bytes are not a spreadsheet workbook")
}

/// The parts of the package `workbook` makes in `format` (`xlsx` or `ods`), in the order they are
/// packed. A part named `mimetype` is to be stored without compression.
pub fn write(workbook: &Workbook, format: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    check(workbook)?;
    match format {
        "xlsx" => xlsx_write::write(workbook),
        "ods" => ods_write::write(workbook),
        _ => Err(Error::unsupported(
            "a workbook is written as \"xlsx\" or \"ods\"",
        )),
    }
}

fn check_range(range: &Range, what: &str) -> Result<(), Error> {
    if range.first_row > range.last_row
        || range.first_column > range.last_column
        || range.last_row >= MAX_ROWS
        || range.last_column >= MAX_COLUMNS
    {
        return Err(Error::invalid(format!("{what} is not a range of cells")));
    }
    Ok(())
}

const LINES: [&str; 14] = [
    "",
    "thin",
    "medium",
    "thick",
    "dashed",
    "dotted",
    "double",
    "hair",
    "mediumDashed",
    "dashDot",
    "mediumDashDot",
    "dashDotDot",
    "mediumDashDotDot",
    "slantDashDot",
];
const HORIZONTAL: [&str; 7] = [
    "",
    "left",
    "center",
    "right",
    "fill",
    "justify",
    "centerContinuous",
];
const VERTICAL: [&str; 4] = ["", "top", "center", "justify"];

fn check_color(color: &str) -> Result<(), Error> {
    let good = color.is_empty()
        || color.len() == 7
            && color.starts_with('#')
            && color[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if good {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "the colour `{}` is not written #rrggbb",
            shorten(color)
        )))
    }
}

fn shorten(text: &str) -> String {
    text.chars().take(40).collect()
}

fn check_style(style: &Style) -> Result<(), Error> {
    check_color(&style.font_color)?;
    check_color(&style.fill_color)?;
    for border in &style.borders {
        check_color(&border.color)?;
        if !LINES.contains(&border.line.as_str()) {
            return Err(Error::invalid(format!(
                "`{}` is not a border line style",
                shorten(&border.line)
            )));
        }
    }
    if !HORIZONTAL.contains(&style.horizontal.as_str()) {
        return Err(Error::invalid(format!(
            "`{}` is not a horizontal alignment",
            shorten(&style.horizontal)
        )));
    }
    if !VERTICAL.contains(&style.vertical.as_str()) {
        return Err(Error::invalid(format!(
            "`{}` is not a vertical alignment",
            shorten(&style.vertical)
        )));
    }
    if style.indent > 250 {
        return Err(Error::invalid("an indent is from 0 to 250"));
    }
    if !(0.0..=409.0).contains(&style.font_size) {
        return Err(Error::invalid("a font size is from 0 to 409 points"));
    }
    if style.number_format.chars().count() > 255 {
        return Err(Error::invalid("a number format has at most 255 characters"));
    }
    Ok(())
}

/// Refuses a model a spreadsheet program would not open.
fn check(workbook: &Workbook) -> Result<(), Error> {
    if workbook.sheets.is_empty() {
        return Err(Error::invalid("a workbook needs at least one sheet"));
    }
    if !workbook
        .sheets
        .iter()
        .any(|s| s.visibility == "visible" || s.visibility.is_empty())
    {
        return Err(Error::invalid("a workbook needs a sheet that is visible"));
    }
    for style in &workbook.styles {
        check_style(style)?;
    }
    let mut names = Names::default();
    for sheet in &workbook.sheets {
        let name = &sheet.name;
        let length = name.chars().count();
        if length == 0
            || length > 31
            || name.contains(['[', ']', ':', '*', '?', '/', '\\'])
            || name.starts_with('\'')
            || name.ends_with('\'')
            || name.chars().any(|c| c < ' ')
        {
            return Err(Error::invalid(format!(
                "`{}` is not a sheet name: 1 to 31 characters without [ ] : * ? / \\",
                shorten(name)
            )));
        }
        if !names.add(&name.to_lowercase()).1 {
            return Err(Error::invalid(format!("two sheets are named `{name}`")));
        }
        if !matches!(
            sheet.visibility.as_str(),
            "" | "visible" | "hidden" | "very-hidden"
        ) {
            return Err(Error::invalid("a sheet is visible, hidden or very-hidden"));
        }
        let again = second_cell(&sheet.cells);
        for (at, cell) in sheet.cells.iter().enumerate() {
            if cell.row >= MAX_ROWS || cell.column >= MAX_COLUMNS {
                return Err(Error::invalid(format!(
                    "a cell of `{name}` is outside the sheet"
                )));
            }
            if again == Some(at) {
                return Err(Error::invalid(format!(
                    "`{name}` has two cells at {}",
                    cell_name(cell.row, cell.column)
                )));
            }
            let text = match &cell.value {
                CellValue::Text(text) => text,
                _ => "",
            };
            if text.chars().count() > MAX_CELL_CHARS || cell.formula.chars().count() > 8_192 {
                return Err(Error::invalid(format!(
                    "the text or formula at {} of `{name}` is too long",
                    cell_name(cell.row, cell.column)
                )));
            }
            if let CellValue::Error(code) = &cell.value {
                if !ERRORS.contains(&code.as_str()) {
                    return Err(Error::invalid(format!(
                        "`{}` is not an error a cell can hold",
                        shorten(code)
                    )));
                }
            }
        }
        for (column, width) in &sheet.column_widths {
            if *column >= MAX_COLUMNS || !(0.0..=255.0).contains(width) {
                return Err(Error::invalid("a column width is from 0 to 255"));
            }
        }
        for (row, height) in &sheet.row_heights {
            if *row >= MAX_ROWS || !(0.0..=409.0).contains(height) {
                return Err(Error::invalid("a row height is from 0 to 409 points"));
            }
        }
        if sheet.frozen_rows >= MAX_ROWS || sheet.frozen_columns >= MAX_COLUMNS {
            return Err(Error::invalid("more rows or columns are frozen than exist"));
        }
        for range in &sheet.merged {
            check_range(range, "a merged range")?;
        }
        check_overlaps(&sheet.merged, "merged ranges")?;
        if let Some(range) = &sheet.autofilter {
            check_range(range, "the autofilter")?;
        }
        if !sheet.arrays.is_empty() {
            let mut held: Vec<u64> = sheet
                .cells
                .iter()
                .filter(|c| !c.formula.is_empty())
                .map(|c| place(c.row, c.column))
                .collect();
            held.cold_sort();
            for range in &sheet.arrays {
                check_range(range, "an array")?;
                if held
                    .binary_search(&place(range.first_row, range.first_column))
                    .is_err()
                {
                    return Err(Error::invalid(format!(
                        "the array {} of `{name}` has no formula in its first cell",
                        range_name(range)
                    )));
                }
            }
        }
        check_overlaps(&sheet.arrays, "arrays")?;
        extras::check(sheet)?;
    }
    if let Some(misfit) = &workbook.misfit {
        return Err(Error::invalid(misfit.clone()));
    }
    if !(0.0..=409.0).contains(&workbook.font_size) {
        return Err(Error::invalid("a font size is from 0 to 409 points"));
    }
    let mut defined = Names::default();
    for entry in &workbook.names {
        let valid_start = entry
            .name
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '\\');
        if !valid_start
            || entry.name.chars().count() > 255
            || !entry
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '?'))
        {
            return Err(Error::invalid(format!(
                "`{}` is not a defined name",
                shorten(&entry.name)
            )));
        }
        if !entry.sheet.is_empty() && names.find(&entry.sheet.to_lowercase()).is_none() {
            return Err(Error::invalid(format!(
                "a defined name belongs to the sheet `{}`, which is not there",
                shorten(&entry.sheet)
            )));
        }
        // A defined name holds no control character, so the two parts cannot run together.
        let mut key = entry.name.to_lowercase();
        key.push('\0');
        key.push_str(&entry.sheet.to_lowercase());
        if !defined.add(&key).1 {
            return Err(Error::invalid(format!(
                "the name `{}` is defined twice",
                entry.name
            )));
        }
    }
    Ok(())
}

/// A cell's place as one number, in row order and then column order.
pub(crate) fn place(row: u32, column: u32) -> u64 {
    u64::from(row) << 32 | u64::from(column)
}

/// The arrays of a sheet by the place of their first cell.
pub(crate) fn array_starts(sheet: &Sheet) -> Vec<(u64, Range)> {
    let mut out: Vec<(u64, Range)> = sheet
        .arrays
        .iter()
        .map(|r| (place(r.first_row, r.first_column), *r))
        .collect();
    out.cold_sort_by_key(|a| a.0);
    out
}

pub(crate) fn array_at(arrays: &[(u64, Range)], cell: &Cell) -> Option<Range> {
    let at = arrays
        .binary_search_by_key(&place(cell.row, cell.column), |a| a.0)
        .ok()?;
    Some(arrays[at].1)
}

/// The first of the cells whose place an earlier one has.
fn second_cell(cells: &[Cell]) -> Option<usize> {
    let mut places: Vec<(u64, usize)> = cells
        .iter()
        .enumerate()
        .map(|(at, cell)| (place(cell.row, cell.column), at))
        .collect();
    places.cold_sort();
    places
        .windows(2)
        .filter(|w| w[0].0 == w[1].0)
        .map(|w| w[1].1)
        .min()
}

/// Ranges that share a cell, found by sweeping down the rows.
fn check_overlaps(ranges: &[Range], what: &str) -> Result<(), Error> {
    let mut sorted: Vec<&Range> = ranges.iter().collect();
    sorted.cold_sort_by_key(|r| place(r.first_row, r.first_column));
    let mut open: Vec<&Range> = Vec::new();
    let mut work = 0usize;
    for range in sorted {
        open.retain(|o| o.last_row >= range.first_row);
        work = work.saturating_add(open.len());
        if work > 20_000_000 {
            return Err(Error::invalid(format!("too many {what} lie side by side")));
        }
        if open
            .iter()
            .any(|o| o.first_column <= range.last_column && range.first_column <= o.last_column)
        {
            return Err(Error::invalid(format!("two {what} overlap")));
        }
        open.push(range);
    }
    Ok(())
}

pub(crate) const ERRORS: [&str; 8] = [
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
];

/// `A`, `B`, ..., `XFD` for a column from 0.
pub(crate) fn column_name(column: u32) -> String {
    let mut n = column + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

pub(crate) fn cell_name(row: u32, column: u32) -> String {
    format!("{}{}", column_name(column), u64::from(row) + 1)
}

/// The row and column of `B3`, with or without `$`.
pub(crate) fn parse_cell(text: &str) -> Option<(u32, u32)> {
    let bytes = text.as_bytes();
    let mut at = usize::from(bytes.first() == Some(&b'$'));
    let mut column = 0u32;
    let letters = at;
    while at < bytes.len() && bytes[at].is_ascii_alphabetic() && at - letters < 4 {
        column = column * 26 + u32::from(bytes[at].to_ascii_uppercase() - b'A') + 1;
        at += 1;
    }
    if at == letters || column > MAX_COLUMNS {
        return None;
    }
    at += usize::from(bytes.get(at) == Some(&b'$'));
    let digits = &text[at..];
    if digits.is_empty() || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row: u32 = digits.parse().ok()?;
    if row == 0 || row > MAX_ROWS {
        return None;
    }
    Some((row - 1, column - 1))
}

pub(crate) fn parse_range(text: &str) -> Option<Range> {
    let (a, b) = text.split_once(':').unwrap_or((text, text));
    let (r1, c1) = parse_cell(a)?;
    let (r2, c2) = parse_cell(b)?;
    Some(Range {
        first_row: r1.min(r2),
        first_column: c1.min(c2),
        last_row: r1.max(r2),
        last_column: c1.max(c2),
    })
}

pub(crate) fn range_name(range: &Range) -> String {
    format!(
        "{}:{}",
        cell_name(range.first_row, range.first_column),
        cell_name(range.last_row, range.last_column)
    )
}

/// Puts a sheet's cells in row order and drops those that say nothing.
pub(crate) fn finish_sheet(sheet: &mut Sheet) -> Result<(), Error> {
    sheet
        .cells
        .retain(|c| c.style != 0 || c.value != CellValue::Empty || !c.formula.is_empty());
    let ordered = sheet
        .cells
        .windows(2)
        .all(|w| (w[0].row, w[0].column) < (w[1].row, w[1].column));
    if !ordered {
        sheet.cells.cold_sort_by_key(|c| place(c.row, c.column));
        if sheet
            .cells
            .windows(2)
            .any(|w| (w[0].row, w[0].column) == (w[1].row, w[1].column))
        {
            return Err(Error::format("a sheet gives one cell twice"));
        }
    }
    Ok(())
}
