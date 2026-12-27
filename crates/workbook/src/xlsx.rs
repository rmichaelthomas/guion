//! Reading `.xlsx` and `.xlsm` (ECMA-376, SpreadsheetML). The sheets and the shared strings are
//! read as events, so a large sheet is never held as a tree.

use std::sync::Arc;

use guion_xml::{EventKind, Pull, Reader};

use super::dates::{self, Shows};
use super::extras::{joined, tidied, LineLook, Note, Rule, Span};
use super::table::{by_number, Table};
use super::xlsx_rules::{notes_of, rules_of, threads_into};
use super::{
    finish_sheet, parse_cell, parse_range, shift_formula, Border, Budget, Cell, CellValue, Error,
    Name, Range, Sheet, Style, StyleSet, Workbook, MAX_COLUMNS, MAX_ROWS,
};
use guion_office::xml::{parse, Node};
use guion_office::Parts;
use guion_sort::ColdSort as _;

/// The pieces of a part, one at a time.
pub(super) struct Events {
    reader: Reader,
}

pub(super) enum Piece {
    Start {
        name: String,
        namespace: String,
        attributes: Vec<(guion_xml::Name, String)>,
    },
    End,
    Text(String),
}

impl Events {
    pub fn new(source: &[u8]) -> Result<Events, Error> {
        let limits = guion_xml::Limits {
            max_bytes: source.len() as u64,
            max_depth: 256,
            max_nodes: source.len().max(1024),
            ..guion_xml::Limits::default()
        };
        Ok(Events {
            reader: Reader::from_bytes(source, limits).map_err(bad)?,
        })
    }

    pub fn next(&mut self) -> Result<Option<Piece>, Error> {
        loop {
            let event = match self.reader.pull().map_err(bad)? {
                Pull::Event(event) => event,
                Pull::NeedInput => return Err(Error::format("a part ends early")),
            };
            return Ok(Some(match event.kind {
                EventKind::Start => Piece::Start {
                    name: event.name.local,
                    namespace: event.name.namespace,
                    attributes: event.attributes,
                },
                EventKind::End => Piece::End,
                EventKind::Text | EventKind::CData => Piece::Text(event.text),
                EventKind::Comment | EventKind::Instruction => continue,
                EventKind::Eof => return Ok(None),
            }));
        }
    }
}

fn bad(error: guion_xml::XmlError) -> Error {
    Error::format(format!("a part is not XML: {}", error.message))
}

/// An attribute without a namespace of its own.
pub(super) fn attr<'a>(
    attributes: &'a [(guion_xml::Name, String)],
    local: &str,
) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(n, _)| n.local == local && n.namespace.is_empty())
        .map(|(_, v)| v.as_str())
}

fn flag(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "on"))
}

/// `_x000D_` stands for the character it numbers (ECMA-376 22.4.2.4).
pub(super) fn unescape(text: String) -> String {
    if !text.contains("_x") {
        return text;
    }
    let bytes = text.as_bytes();
    let code_at = |at: usize| -> Option<u32> {
        let found = bytes.get(at..at + 7)?;
        if found[0] != b'_' || found[1] != b'x' || found[6] != b'_' {
            return None;
        }
        if !found[2..6].iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(std::str::from_utf8(&found[2..6]).ok()?, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let (mut at, mut from) = (0, 0);
    while at < bytes.len() {
        let Some(code) = code_at(at) else {
            at += 1;
            continue;
        };
        let (decoded, length) = if (0xD800..0xDC00).contains(&code) {
            match code_at(at + 7) {
                Some(low) if (0xDC00..0xE000).contains(&low) => (
                    char::from_u32(0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00)),
                    14,
                ),
                _ => (None, 7),
            }
        } else {
            (char::from_u32(code), 7)
        };
        match decoded {
            Some(c) => {
                out.push_str(&text[from..at]);
                out.push(c);
                at += length;
                from = at;
            }
            None => at += length,
        }
    }
    out.push_str(&text[from..]);
    out
}

/// The relationships of a part: id to (last word of the type, target part).
fn relationships(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    part: &str,
) -> Result<Table<(String, String)>, Error> {
    let (folder, file) = match part.rsplit_once('/') {
        Some((folder, file)) => (format!("{folder}/"), file),
        None => (String::new(), part),
    };
    let mut out = Table::default();
    let Some(data) = budget.part(parts, &format!("{folder}_rels/{file}.rels"))? else {
        return Ok(out);
    };
    for rel in &parse(&data)?.children {
        let (Some(id), Some(target)) = (rel.attr("Id"), rel.attr("Target")) else {
            continue;
        };
        if rel.attr("TargetMode") == Some("External") {
            continue;
        }
        let kind = rel.attr("Type").unwrap_or("");
        let kind = kind.rsplit('/').next().unwrap_or(kind).to_owned();
        out.insert(id, (kind, guion_office::resolve(part, target)));
    }
    Ok(out)
}

/// The colours of `Indexed` references (ECMA-376 18.8.27), the first eight repeated.
const PALETTE: [u32; 64] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x000000,
    0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000, 0x008000,
    0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc,
    0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00, 0x00ffff,
    0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff,
    0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

/// Lightens (positive) or darkens a colour by changing its lightness, as tints do.
fn tinted(rgb: u32, tint: f64) -> u32 {
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    let (r, g, b) = (channel(16), channel(8), channel(0));
    let most = r.max(g).max(b);
    let least = r.min(g).min(b);
    let lightness = (most + least) / 2.0;
    let spread = most - least;
    let saturation = if spread == 0.0 {
        0.0
    } else {
        spread / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue = if spread == 0.0 {
        0.0
    } else if most == r {
        ((g - b) / spread).rem_euclid(6.0)
    } else if most == g {
        (b - r) / spread + 2.0
    } else {
        (r - g) / spread + 4.0
    };
    let tint = tint.clamp(-1.0, 1.0);
    let lightness = if tint < 0.0 {
        lightness * (1.0 + tint)
    } else {
        lightness * (1.0 - tint) + tint
    };
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let base = lightness - chroma / 2.0;
    let byte = |v: f64| (((v + base) * 255.0).round().clamp(0.0, 255.0)) as u32;
    byte(r) << 16 | byte(g) << 8 | byte(b)
}

fn color(node: Option<&Node>, theme: &[u32]) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let found = if let Some(rgb) = node.attr("rgb") {
        let digits = rgb.get(rgb.len().saturating_sub(6)..).unwrap_or("");
        u32::from_str_radix(digits, 16)
            .ok()
            .filter(|_| digits.len() == 6)
    } else if let Some(at) = node.attr("theme").and_then(|t| t.parse::<usize>().ok()) {
        // The first four are listed dark, light, dark, light but numbered light, dark, ...
        let at = if at < 4 { at ^ 1 } else { at };
        theme.get(at).copied()
    } else {
        node.attr("indexed")
            .and_then(|t| t.parse::<usize>().ok())
            .and_then(|at| PALETTE.get(at).copied())
    };
    let Some(mut rgb) = found else {
        return String::new();
    };
    if let Some(tint) = node.attr("tint").and_then(|t| t.parse::<f64>().ok()) {
        if tint.is_finite() {
            rgb = tinted(rgb, tint);
        }
    }
    format!("#{rgb:06x}")
}

fn theme_colors(theme: &Node) -> Vec<u32> {
    let Some(scheme) = theme.path(&["a:themeElements", "a:clrScheme"]) else {
        return Vec::new();
    };
    scheme
        .children
        .iter()
        .filter(|c| !c.name.is_empty())
        .map(|entry| {
            entry
                .children
                .iter()
                .find_map(|c| {
                    c.attr("val")
                        .filter(|_| c.name == "a:srgbClr")
                        .or(c.attr("lastClr"))
                })
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .unwrap_or(0)
        })
        .collect()
}

/// The format codes of the built-in number format ids (ECMA-376 18.8.30).
pub(super) const BUILTIN_FORMATS: [(u32, &str); 28] = [
    (0, ""),
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (14, "mm-dd-yy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yy h:mm"),
    (37, "#,##0 ;(#,##0)"),
    (38, "#,##0 ;[Red](#,##0)"),
    (39, "#,##0.00;(#,##0.00)"),
    (40, "#,##0.00;[Red](#,##0.00)"),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mmss.0"),
    (48, "##0.0E+0"),
    (49, "@"),
];

fn builtin_format(id: u32) -> &'static str {
    match id {
        // The East Asian date formats, whose codes depend on the language of the program.
        27..=36 | 50..=58 => "yyyy-mm-dd",
        _ => BUILTIN_FORMATS
            .iter()
            .find(|(n, _)| *n == id)
            .map_or("", |(_, code)| code),
    }
}

struct Font {
    strike: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    name: String,
    size: f64,
    color: String,
}

fn on(node: &Node, name: &str) -> bool {
    node.child(name)
        .is_some_and(|c| !matches!(c.attr("val"), Some("0" | "false" | "none")))
}

fn font(node: &Node, theme: &[u32]) -> Font {
    let value = |name: &str| node.child(name).and_then(|c| c.attr("val"));
    Font {
        strike: on(node, "strike"),
        bold: on(node, "b"),
        italic: on(node, "i"),
        underline: on(node, "u"),
        name: value("name").unwrap_or("").to_owned(),
        size: value("sz")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| (0.0..=409.0).contains(v))
            .unwrap_or(0.0),
        color: color(node.child("color"), theme),
    }
}

fn borders_of(node: &Node, theme: &[u32]) -> [Border; 4] {
    [
        ["left", "start"],
        ["right", "end"],
        ["top", "top"],
        ["bottom", "bottom"],
    ]
    .map(|[side, other]| {
        let Some(edge) = node.child(side).or_else(|| node.child(other)) else {
            return Border::default();
        };
        match edge.attr("style") {
            Some(line) if super::LINES.contains(&line) => Border {
                line: line.to_owned(),
                color: color(edge.child("color"), theme),
            },
            _ => Border::default(),
        }
    })
}

/// What a differential format changes: what it leaves alone reads as the plain style does.
fn differential(node: &Node, theme: &[u32]) -> Style {
    let mut style = Style::default();
    if let Some(inside) = node.child("font") {
        let found = font(inside, theme);
        style.bold = found.bold;
        style.italic = found.italic;
        style.underline = found.underline;
        style.strike = found.strike;
        style.font_color = found.color;
    }
    if let Some(inside) = node.path(&["fill", "patternFill"]) {
        if inside.attr("patternType") != Some("none") {
            // Here the background is what a solid fill is filled with.
            style.fill_color = color(inside.child("bgColor"), theme);
            if style.fill_color.is_empty() {
                style.fill_color = color(inside.child("fgColor"), theme);
            }
        }
    }
    if let Some(inside) = node.child("border") {
        style.borders = borders_of(inside, theme);
    }
    if let Some(code) = node.child("numFmt").and_then(|n| n.attr("formatCode")) {
        if !code.eq_ignore_ascii_case("general") && code.chars().count() <= 255 {
            style.number_format = code.to_owned();
        }
    }
    style
}

/// The style and what its format shows, for each cell format of `styles.xml`, with the styles of
/// its differential formats and the font everything is set in unless it says otherwise.
struct Formats {
    cells: Vec<(u32, Shows)>,
    differential: Vec<u32>,
    font_name: String,
    font_size: f64,
}

fn cell_formats(
    styles: &Node,
    theme: &[u32],
    set: &mut StyleSet,
    budget: &mut Budget,
) -> Result<Formats, Error> {
    fn items<'a>(styles: &'a Node, list: &str, item: &'a str) -> Vec<&'a Node> {
        match styles.child(list) {
            Some(node) => node.children.iter().filter(|c| c.name == item).collect(),
            None => Vec::new(),
        }
    }
    let mut formats: Table<&str> = Table::default();
    for node in items(styles, "numFmts", "numFmt") {
        let id = node.attr("numFmtId").and_then(|v| v.parse::<u32>().ok());
        if let (Some(id), Some(code)) = (id, node.attr("formatCode")) {
            formats.insert(&id.to_string(), code);
        }
    }
    let fonts: Vec<Font> = items(styles, "fonts", "font")
        .into_iter()
        .map(|n| font(n, theme))
        .collect();
    let fills: Vec<String> = items(styles, "fills", "fill")
        .into_iter()
        .map(|n| match n.child("patternFill") {
            Some(p) if p.attr("patternType") == Some("solid") => color(p.child("fgColor"), theme),
            _ => String::new(),
        })
        .collect();
    let borders: Vec<[Border; 4]> = items(styles, "borders", "border")
        .into_iter()
        .map(|n| borders_of(n, theme))
        .collect();
    let declared = items(styles, "cellXfs", "xf");
    if declared.len() > budget.limits.max_styles {
        return Err(Error::limit("styles (max_styles)"));
    }
    let plain = fonts.first();
    let mut out = Vec::with_capacity(declared.len());
    for xf in declared {
        let number = |name: &str| {
            xf.attr(name)
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0)
        };
        let id = number("numFmtId");
        let code = formats
            .get(&id.to_string())
            .copied()
            .unwrap_or_else(|| builtin_format(id));
        let code = if code.eq_ignore_ascii_case("general") || code.chars().count() > 255 {
            ""
        } else {
            code
        };
        let mut style = Style {
            number_format: code.to_owned(),
            ..Style::default()
        };
        if let Some(font) = fonts.get(number("fontId") as usize) {
            style.bold = font.bold;
            style.italic = font.italic;
            style.underline = font.underline;
            style.strike = font.strike;
            // What the workbook's default font says is left unsaid.
            if plain.is_none_or(|p| p.name != font.name) {
                style.font_name = font.name.clone();
            }
            if plain.is_none_or(|p| p.size != font.size) {
                style.font_size = font.size;
            }
            if plain.is_none_or(|p| p.color != font.color) {
                style.font_color = font.color.clone();
            }
        }
        if let Some(fill) = fills.get(number("fillId") as usize) {
            style.fill_color = fill.clone();
        }
        if let Some(found) = borders.get(number("borderId") as usize) {
            style.borders = found.clone();
        }
        if let Some(alignment) = xf.child("alignment") {
            let pick = |name: &str, allowed: &[&str]| {
                alignment
                    .attr(name)
                    .filter(|v| allowed.contains(v))
                    .unwrap_or("")
                    .to_owned()
            };
            style.horizontal = pick("horizontal", &super::HORIZONTAL);
            style.vertical = pick("vertical", &super::VERTICAL);
            style.wrap = flag(alignment.attr("wrapText"));
            style.indent = alignment
                .attr("indent")
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|n| *n <= 250)
                .unwrap_or(0);
        }
        out.push((set.insert(style), dates::shows(code)));
    }
    let changes = items(styles, "dxfs", "dxf");
    if changes.len() > budget.limits.max_styles {
        return Err(Error::limit("styles (max_styles)"));
    }
    let mut changed = Vec::with_capacity(changes.len());
    for node in changes {
        changed.push(set.insert(differential(node, theme)));
    }
    Ok(Formats {
        cells: out,
        differential: changed,
        font_name: plain.map_or_else(String::new, |p| p.name.clone()),
        font_size: plain.map_or(0.0, |p| p.size),
    })
}

/// The text of each `si` of the shared string table, its runs joined and phonetic hints left out.
fn shared_strings(data: &[u8], budget: &mut Budget) -> Result<Vec<Arc<str>>, Error> {
    let mut events = Events::new(data)?;
    let mut out: Vec<Arc<str>> = Vec::new();
    let mut current = String::new();
    let (mut in_text, mut skipped) = (false, 0usize);
    // The names of the open elements that matter.
    let mut open: Vec<u8> = Vec::new();
    let mut held = 0usize;
    while let Some(piece) = events.next()? {
        match piece {
            Piece::Start { name, .. } => {
                let kind = match name.as_str() {
                    "si" => b's',
                    "t" => b't',
                    "rPh" => b'p',
                    _ => 0,
                };
                skipped += usize::from(kind == b'p');
                in_text = kind == b't' && skipped == 0;
                open.push(kind);
            }
            Piece::End => match open.pop() {
                Some(b's') => {
                    let text = unescape(std::mem::take(&mut current));
                    held = held.saturating_add(text.len() + 16);
                    if held > budget.limits.max_text_bytes.saturating_add(16 << 20)
                        || out.len() > budget.limits.max_cells
                    {
                        return Err(Error::limit("shared strings"));
                    }
                    out.push(text.into());
                }
                Some(b't') => in_text = false,
                Some(b'p') => skipped -= 1,
                _ => {}
            },
            Piece::Text(text) => {
                if in_text {
                    if current.len() + text.len() > budget.limits.max_text_bytes {
                        return Err(Error::limit("text (max_text_bytes)"));
                    }
                    current.push_str(&text);
                }
            }
        }
    }
    Ok(out)
}

/// Spreadsheet programs keep a formula to this many characters.
const MAX_FORMULA: usize = 8_192;

struct Context<'a> {
    strings: &'a [Arc<str>],
    formats: &'a [(u32, Shows)],
    differential: &'a [u32],
    theme: &'a [u32],
    date_1904: bool,
}

/// The cell being read.
#[derive(Default)]
struct Pending {
    row: u32,
    column: u32,
    kind: String,
    style: usize,
    value: Option<String>,
    inline: Option<String>,
    formula: String,
    shared: Option<String>,
    array: Option<Range>,
    has_formula: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Within {
    Other,
    Sheet,
    Views,
    View,
    Columns,
    Data,
    Row,
    Cell,
    Inline,
    Value,
    Formula,
    Text,
    Phonetic,
    Merges,
    Sheets,
}

fn finish_cell(
    cell: Pending,
    context: &Context,
    shared: &mut Table<(String, u32, u32)>,
    budget: &mut Budget,
) -> Result<Cell, Error> {
    let (style, shows) = context
        .formats
        .get(cell.style)
        .copied()
        .unwrap_or((0, Shows::Number));
    let mut formula = String::new();
    if cell.has_formula {
        formula = cell.formula;
        if let Some(group) = cell.shared {
            if !formula.is_empty() && formula.len() <= 4 * MAX_FORMULA {
                shared.insert(&group, (formula.clone(), cell.row, cell.column));
            } else if let Some((master, row, column)) = shared.get(&group) {
                formula = shift_formula(
                    master,
                    i64::from(cell.row) - i64::from(*row),
                    i64::from(cell.column) - i64::from(*column),
                );
            }
        }
        if formula.len() > 4 * MAX_FORMULA {
            return Err(Error::limit("characters in one formula"));
        }
        budget.text(formula.len())?;
    }
    let value = match cell.kind.as_str() {
        "inlineStr" => match cell.inline {
            Some(text) => {
                let text = unescape(text);
                budget.text(text.len())?;
                CellValue::Text(text.into())
            }
            None => CellValue::Empty,
        },
        kind => match cell.value {
            None => CellValue::Empty,
            Some(raw) => match kind {
                "s" => {
                    let text = raw
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|at| context.strings.get(at))
                        .ok_or_else(|| {
                            Error::format("a cell names a shared string that is not there")
                        })?;
                    budget.text(text.len())?;
                    CellValue::Text(Arc::clone(text))
                }
                "str" => {
                    let text = unescape(raw);
                    budget.text(text.len())?;
                    CellValue::Text(text.into())
                }
                "b" => CellValue::Bool(flag(Some(raw.trim()))),
                "e" => {
                    let code = raw.trim();
                    CellValue::Error(
                        if super::ERRORS.contains(&code) {
                            code
                        } else {
                            "#VALUE!"
                        }
                        .to_owned(),
                    )
                }
                "d" => {
                    let text = raw.trim().trim_end_matches('Z');
                    match dates::serial_of(text, context.date_1904) {
                        Some((serial, _)) => {
                            let shows = if shows == Shows::Number {
                                Shows::DateTime
                            } else {
                                shows
                            };
                            match dates::text_of(serial, shows, context.date_1904) {
                                Some(text) => CellValue::Date(text),
                                None => CellValue::Number(serial),
                            }
                        }
                        None => return Err(Error::format("a date cell does not hold a date")),
                    }
                }
                _ if raw.trim().is_empty() => CellValue::Empty,
                _ => {
                    let number = raw
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| Error::format("a number cell does not hold a number"))?;
                    match dates::text_of(number, shows, context.date_1904) {
                        Some(text) => CellValue::Date(text),
                        None => CellValue::Number(number),
                    }
                }
            },
        },
    };
    Ok(Cell {
        row: cell.row,
        column: cell.column,
        value,
        formula,
        style,
    })
}

/// Elements held as a tree while the rest of a sheet is read as events.
const MAX_HELD: usize = 1_000_000;

fn node_of(name: String, attributes: Vec<(guion_xml::Name, String)>) -> Node {
    Node {
        name,
        attributes: attributes.into_iter().map(|(n, v)| (n.local, v)).collect(),
        ..Node::default()
    }
}

fn sheet(
    data: &[u8],
    sheet: &mut Sheet,
    context: &Context,
    set: &mut StyleSet,
    budget: &mut Budget,
) -> Result<(), Error> {
    let mut events = Events::new(data)?;
    let mut open: Vec<Within> = Vec::new();
    let mut shared: Table<(String, u32, u32)> = Table::default();
    let mut cell = Pending::default();
    let (mut row, mut next_row, mut next_column) = (0u32, 0u32, 0u32);
    let mut widths: Vec<(u32, f64)> = Vec::new();
    let mut heights: Vec<(u32, f64)> = Vec::new();
    let mut expanded = 0usize;
    // The rules, and an extension that may hold more of them, are read as trees.
    let mut held: Vec<Node> = Vec::new();
    let mut nodes = 0usize;
    let mut rules: Vec<(i64, Rule)> = Vec::new();
    let mut hides_rows = false;
    let mut rows_seen: Vec<Span> = Vec::new();
    let style_at = |at: Option<&str>| {
        at.and_then(|v| v.parse::<usize>().ok())
            .and_then(|at| context.formats.get(at))
            .map_or(0, |f| f.0)
    };
    while let Some(piece) = events.next()? {
        match piece {
            Piece::Start {
                name, attributes, ..
            } => {
                let parent = open.last().copied();
                let starts = parent == Some(Within::Sheet)
                    && matches!(name.as_str(), "conditionalFormatting" | "extLst");
                if starts || !held.is_empty() {
                    nodes += 1;
                    if nodes > MAX_HELD {
                        return Err(Error::limit("rules"));
                    }
                    held.push(node_of(name, attributes));
                    continue;
                }
                let get = |local: &str| attr(&attributes, local);
                let within = match (parent, name.as_str()) {
                    (None, "worksheet") => Within::Sheet,
                    (Some(Within::Sheet), "sheetViews") => Within::Views,
                    (Some(Within::Views), "sheetView") => {
                        sheet.no_grid_lines =
                            matches!(get("showGridLines"), Some("0" | "false" | "off"));
                        Within::View
                    }
                    (Some(Within::Sheet), "sheetPr") => Within::Sheets,
                    (Some(Within::Sheets), "tabColor") => {
                        let node = node_of(name.clone(), attributes.clone());
                        sheet.tab_color = color(Some(&node), context.theme);
                        Within::Other
                    }
                    (Some(Within::Sheet), "sheetFormatPr") => {
                        let size = |local: &str, most: f64| {
                            get(local)
                                .and_then(|v| v.parse::<f64>().ok())
                                .filter(|v| (0.0..=most).contains(v))
                                .unwrap_or(0.0)
                        };
                        sheet.usual_width = size("defaultColWidth", 255.0);
                        sheet.usual_height = size("defaultRowHeight", 409.0);
                        hides_rows = flag(get("zeroHeight"));
                        Within::Other
                    }
                    (Some(Within::View), "pane") => {
                        if matches!(get("state"), Some("frozen" | "frozenSplit")) {
                            let split = |local: &str, limit: u32| {
                                get(local)
                                    .and_then(|v| v.parse::<f64>().ok())
                                    .filter(|v| *v >= 0.0 && *v < f64::from(limit))
                                    .map_or(0, |v| v as u32)
                            };
                            sheet.frozen_columns = split("xSplit", MAX_COLUMNS);
                            sheet.frozen_rows = split("ySplit", MAX_ROWS);
                        }
                        Within::Other
                    }
                    (Some(Within::Sheet), "cols") => Within::Columns,
                    (Some(Within::Columns), "col") => {
                        let number = |local: &str| get(local).and_then(|v| v.parse::<u32>().ok());
                        let width = get("width")
                            .and_then(|v| v.parse::<f64>().ok())
                            .filter(|w| (0.0..=255.0).contains(w));
                        if let (Some(min), Some(max), Some(width), true) = (
                            number("min"),
                            number("max"),
                            width,
                            flag(get("customWidth")),
                        ) {
                            if min >= 1 && min <= max && min <= MAX_COLUMNS {
                                let max = max.min(MAX_COLUMNS);
                                expanded += (max - min) as usize + 1;
                                if expanded > 4 * MAX_COLUMNS as usize {
                                    return Err(Error::limit("column descriptions"));
                                }
                                widths.extend((min - 1..max).map(|column| (column, width)));
                            }
                        }
                        if let (Some(min), Some(max)) = (number("min"), number("max")) {
                            let max = max.min(MAX_COLUMNS);
                            if min >= 1 && min <= max {
                                if flag(get("hidden")) {
                                    budget.cells(1)?;
                                    sheet.hidden_columns.push(Span {
                                        first: min - 1,
                                        last: max - 1,
                                    });
                                }
                                let style = style_at(get("style"));
                                if style != 0 {
                                    budget.cells(1)?;
                                    sheet.column_looks.push(LineLook {
                                        first: min - 1,
                                        last: max - 1,
                                        style,
                                    });
                                }
                            }
                        }
                        Within::Other
                    }
                    (Some(Within::Sheet), "sheetData") => Within::Data,
                    (Some(Within::Data), "row") => {
                        row = match get("r").and_then(|v| v.parse::<u32>().ok()) {
                            Some(r) if (1..=MAX_ROWS).contains(&r) => r - 1,
                            None => next_row,
                            Some(_) => return Err(Error::format("a row is outside the sheet")),
                        };
                        next_row = row + 1;
                        next_column = 0;
                        let line = Span {
                            first: row,
                            last: row,
                        };
                        if flag(get("hidden")) {
                            budget.cells(1)?;
                            extend(&mut sheet.hidden_rows, line);
                        }
                        if hides_rows {
                            extend(&mut rows_seen, line);
                        }
                        let style = match get("customFormat") {
                            Some(said) if flag(Some(said)) => style_at(get("s")),
                            _ => 0,
                        };
                        if style != 0 {
                            budget.cells(1)?;
                            sheet.row_looks.push(LineLook {
                                first: row,
                                last: row,
                                style,
                            });
                        }
                        if flag(get("customHeight")) {
                            if let Some(height) = get("ht")
                                .and_then(|v| v.parse::<f64>().ok())
                                .filter(|h| (0.0..=409.0).contains(h))
                            {
                                budget.cells(1)?;
                                heights.push((row, height));
                            }
                        }
                        Within::Row
                    }
                    (Some(Within::Row), "c") => {
                        let (at_row, column) = match get("r") {
                            Some(name) => parse_cell(name)
                                .ok_or_else(|| Error::format("a cell is outside the sheet"))?,
                            None => (row, next_column),
                        };
                        if at_row >= MAX_ROWS || column >= MAX_COLUMNS {
                            return Err(Error::format("a cell is outside the sheet"));
                        }
                        next_column = column + 1;
                        budget.cells(1)?;
                        cell = Pending {
                            row: at_row,
                            column,
                            kind: get("t").unwrap_or("").to_owned(),
                            style: get("s").and_then(|v| v.parse().ok()).unwrap_or(0),
                            ..Pending::default()
                        };
                        Within::Cell
                    }
                    (Some(Within::Cell), "v") => {
                        cell.value = Some(String::new());
                        Within::Value
                    }
                    (Some(Within::Cell), "f") => {
                        cell.has_formula = get("t") != Some("dataTable");
                        if get("t") == Some("array") {
                            cell.array = get("ref").and_then(parse_range);
                        }
                        if get("t") == Some("shared") {
                            cell.shared = get("si").map(str::to_owned);
                        }
                        Within::Formula
                    }
                    (Some(Within::Cell), "is") => {
                        cell.inline = Some(String::new());
                        Within::Inline
                    }
                    (Some(Within::Inline), "r") => Within::Inline,
                    (Some(Within::Inline), "t") => Within::Text,
                    (Some(Within::Inline), "rPh") => Within::Phonetic,
                    (Some(Within::Sheet), "autoFilter") => {
                        sheet.autofilter = get("ref").and_then(parse_range);
                        Within::Other
                    }
                    (Some(Within::Sheet), "mergeCells") => Within::Merges,
                    (Some(Within::Merges), "mergeCell") => {
                        if let Some(range) = get("ref").and_then(parse_range) {
                            budget.cells(1)?;
                            sheet.merged.push(range);
                        }
                        Within::Other
                    }
                    _ => Within::Other,
                };
                open.push(within);
            }
            Piece::End => {
                if let Some(done) = held.pop() {
                    if let Some(parent) = held.last_mut() {
                        parent.children.push(done);
                        continue;
                    }
                    let paint = |node: Option<&Node>| color(node, context.theme);
                    let mut own =
                        |node: &Node| set.insert(differential(node, context.theme));
                    let mut found = Vec::new();
                    let extension = done.name == "extLst";
                    if extension {
                        done.find_all("conditionalFormatting", &mut found);
                    } else {
                        found.push(&done);
                    }
                    for holder in found {
                        rules_of(
                            holder,
                            context.differential,
                            &paint,
                            &mut own,
                            extension,
                            budget,
                            &mut rules,
                        )?;
                    }
                    continue;
                }
                if open.pop() == Some(Within::Cell) {
                    let array = cell.array.take();
                    let done =
                        finish_cell(std::mem::take(&mut cell), context, &mut shared, budget)?;
                    if let Some(range) = array.filter(|r| {
                        !done.formula.is_empty()
                            && (r.first_row, r.first_column) == (done.row, done.column)
                    }) {
                        sheet.arrays.push(range);
                    }
                    sheet.cells.push(done);
                }
            }
            Piece::Text(text) => {
                if let Some(parent) = held.last_mut() {
                    parent.children.push(Node {
                        text,
                        ..Node::default()
                    });
                    continue;
                }
                let target = match open.last() {
                    Some(Within::Value) => cell.value.as_mut(),
                    Some(Within::Text) => cell.inline.as_mut(),
                    Some(Within::Formula) => Some(&mut cell.formula),
                    _ => None,
                };
                if let Some(target) = target {
                    if target.len() + text.len() > budget.limits.max_text_bytes {
                        return Err(Error::limit("text (max_text_bytes)"));
                    }
                    target.push_str(&text);
                }
            }
        }
    }
    sheet.column_widths = by_number(widths);
    sheet.row_heights = by_number(heights);
    if hides_rows {
        // Every row the sheet does not speak of is hidden.
        let mut next = 0;
        for seen in joined(rows_seen) {
            if seen.first > next {
                sheet.hidden_rows.push(Span {
                    first: next,
                    last: seen.first - 1,
                });
            }
            next = seen.last + 1;
        }
        if next < MAX_ROWS {
            sheet.hidden_rows.push(Span {
                first: next,
                last: MAX_ROWS - 1,
            });
        }
    }
    sheet.hidden_rows = joined(std::mem::take(&mut sheet.hidden_rows));
    sheet.hidden_columns = joined(std::mem::take(&mut sheet.hidden_columns));
    sheet.row_looks = tidied(std::mem::take(&mut sheet.row_looks));
    sheet.column_looks = tidied(std::mem::take(&mut sheet.column_looks));
    rules.cold_sort_by_key(|rule| rule.0);
    sheet.rules = rules.into_iter().map(|rule| rule.1).collect();
    finish_sheet(sheet)
}

/// Adds a line to spans that mostly come in order.
fn extend(spans: &mut Vec<Span>, line: Span) {
    match spans.last_mut() {
        Some(last) if last.last + 1 == line.first => last.last = line.last,
        _ => spans.push(line),
    }
}

/// The notes of the sheet in `part`, and the threads of comments that replace some of them.
fn notes(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    part: &str,
    people: &Table<String>,
) -> Result<Vec<Note>, Error> {
    let rels = relationships(parts, budget, part)?;
    let mut out: Vec<Note> = Vec::new();
    for kind in ["comments", "threadedComment"] {
        let Some((_, target)) = rels.values().iter().find(|(k, _)| k == kind) else {
            continue;
        };
        let Some(data) = budget.part(parts, target)? else {
            continue;
        };
        let tree = parse(&data)?;
        if kind == "comments" {
            out = notes_of(&tree, budget)?;
        } else {
            threads_into(&mut out, &tree, people, budget)?;
        }
    }
    out.cold_sort_by_key(|n| super::place(n.row, n.column));
    out.dedup_by_key(|n| super::place(n.row, n.column));
    Ok(out)
}

/// `docProps/core.xml`.
fn properties(data: &[u8]) -> Result<Vec<(String, String)>, Error> {
    let mut out: Vec<(String, String)> = Vec::new();
    for node in &parse(data)?.children {
        let local = node.name.rsplit(':').next().unwrap_or("");
        let key = match local {
            "title" | "subject" | "creator" | "keywords" | "description" | "created"
            | "modified" => local,
            "lastModifiedBy" => "last_modified_by",
            _ => continue,
        };
        let value = node.text_content();
        if !value.is_empty() && value.len() <= 32_768 && out.iter().all(|(k, _)| k != key) {
            out.push((key.to_owned(), value));
        }
    }
    Ok(out)
}

pub(super) fn read(parts: &mut dyn Parts, budget: &mut Budget) -> Result<Workbook, Error> {
    let main = "xl/workbook.xml";
    let data = budget
        .part(parts, main)?
        .ok_or_else(|| Error::format("the package has no workbook"))?;
    let tree = parse(&data)?;
    let rels = relationships(parts, budget, main)?;
    let related = |kind: &str| {
        rels.values()
            .iter()
            .find(|(k, _)| k == kind)
            .map(|(_, t)| t.clone())
    };

    let mut out = Workbook {
        has_macros: parts.has("xl/vbaProject.bin"),
        ..Workbook::default()
    };
    out.format = if out.has_macros { "xlsm" } else { "xlsx" }.to_owned();
    out.date_1904 = flag(tree.child("workbookPr").and_then(|n| n.attr("date1904")));

    let theme = match related("theme") {
        Some(part) => match budget.part(parts, &part)? {
            Some(data) => theme_colors(&parse(&data)?),
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    let mut set = StyleSet::new();
    let formats = match related("styles") {
        Some(part) => match budget.part(parts, &part)? {
            Some(data) => Some(cell_formats(&parse(&data)?, &theme, &mut set, budget)?),
            None => None,
        },
        None => None,
    };
    let formats = formats.unwrap_or(Formats {
        cells: Vec::new(),
        differential: Vec::new(),
        font_name: String::new(),
        font_size: 0.0,
    });
    out.font_name = formats.font_name;
    out.font_size = formats.font_size;
    let mut people: Table<String> = Table::default();
    if let Some(part) = related("person") {
        if let Some(data) = budget.part(parts, &part)? {
            for person in parse(&data)?.all("person") {
                if let (Some(id), Some(name)) = (person.attr("id"), person.attr("displayName")) {
                    people.insert(id, name.to_owned());
                }
            }
        }
    }
    let strings = match related("sharedStrings") {
        Some(part) => match budget.part(parts, &part)? {
            Some(data) => shared_strings(&data, budget)?,
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    let context = Context {
        strings: &strings,
        formats: &formats.cells,
        differential: &formats.differential,
        theme: &theme,
        date_1904: out.date_1904,
    };

    let declared: Vec<&Node> = tree
        .child("sheets")
        .map(|s| s.all("sheet").collect())
        .unwrap_or_default();
    if declared.len() > budget.limits.max_sheets {
        return Err(Error::limit("sheets (max_sheets)"));
    }
    // The name of each declared sheet, for the names that belong to one; "" for one not read.
    let mut kept: Vec<String> = Vec::with_capacity(declared.len());
    for node in declared {
        let name = node.attr("name").unwrap_or("").to_owned();
        let target = node
            .attr("r:id")
            .and_then(|id| rels.get(id))
            .filter(|(kind, _)| kind == "worksheet");
        let Some((_, target)) = target else {
            // A chart sheet or a dialog sheet holds no cells.
            kept.push(String::new());
            continue;
        };
        let data = budget
            .part(parts, target)?
            .ok_or_else(|| Error::format(format!("the sheet `{name}` is missing")))?;
        let mut found = Sheet {
            name: name.clone(),
            visibility: match node.attr("state") {
                Some("hidden") => "hidden",
                Some("veryHidden") => "very-hidden",
                _ => "visible",
            }
            .to_owned(),
            ..Sheet::default()
        };
        sheet(&data, &mut found, &context, &mut set, budget)?;
        found.notes = notes(parts, budget, target, &people)?;
        out.sheets.push(found);
        kept.push(name);
    }
    if out.sheets.is_empty() {
        return Err(Error::format("the workbook has no worksheets"));
    }

    if let Some(names) = tree.child("definedNames") {
        for node in names.all("definedName") {
            let name = node.attr("name").unwrap_or("").to_owned();
            if name.is_empty() || name == "_xlnm._FilterDatabase" {
                continue;
            }
            let sheet = match node.attr("localSheetId") {
                Some(at) => match at.parse::<usize>().ok().and_then(|at| kept.get(at)) {
                    Some(sheet) if !sheet.is_empty() => sheet.clone(),
                    _ => continue,
                },
                None => String::new(),
            };
            budget.cells(1)?;
            let refers_to = node.text_content();
            budget.text(refers_to.len())?;
            out.names.push(Name {
                name,
                refers_to,
                sheet,
            });
        }
    }
    if let Some(data) = budget.part(parts, "docProps/core.xml")? {
        out.properties = properties(&data)?;
    }
    out.styles = set.styles;
    Ok(out)
}
