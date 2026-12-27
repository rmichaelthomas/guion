//! Reading `.ods` (OpenDocument 1.3): values, formulas in the spreadsheet notation, basic cell
//! styles, sizes, frozen panes, merged ranges, names and the autofilter. `content.xml` is read as
//! events.

use std::sync::Arc;

use super::dates::{self, Shows};
use super::extras::{joined, tidied, LineLook, Note, Span};
use super::formula::from_open_formula;
use super::ods_rules::rules_of;
use super::table::{by_number, Table};
use super::xlsx::{Events, Piece};
use super::{
    finish_sheet, Border, Budget, Cell, CellValue, Error, Name, Range, Sheet, Style, StyleSet,
    Workbook, MAX_COLUMNS, MAX_ROWS,
};
use guion_office::xml::{parse, Node};
use guion_office::Parts;
use guion_sort::ColdSort as _;

/// A run of styled blank cells longer than this is the padding programs write. One that goes on to
/// where no one works is the look of its whole row.
const BLANK_RUN: u32 = 256;
const FAR_COLUMN: u32 = 1_000;
/// As many styled blank rows that are alike are padding too.
const BLANK_ROWS: u32 = 4_096;
/// The look of more rows than this is the look of the sheet, which its columns give as well.
const LOOK_ROWS: u32 = 65_536;

/// A length such as `2.5cm` in points.
fn points(value: &str) -> Option<f64> {
    let at = value.find(|c: char| c.is_ascii_alphabetic())?;
    let number: f64 = value[..at].parse().ok().filter(|n: &f64| n.is_finite())?;
    let per = match &value[at..] {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pc" => 12.0,
        "px" => 0.75,
        _ => return None,
    };
    Some(number * per)
}

fn hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// A column width in characters from its length: a width of `w` characters is `7w + 5` pixels of
/// which there are 96 to the inch.
pub(super) fn characters(points: f64) -> f64 {
    hundredths(((points / 72.0 * 96.0 - 5.0) / 7.0).clamp(0.0, 255.0))
}

pub(super) fn color(value: Option<&str>) -> String {
    match value {
        Some(v)
            if v.len() == 7
                && v.starts_with('#')
                && v[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            v.to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

fn border(value: &str) -> Border {
    if value == "none" || value == "hidden" {
        return Border::default();
    }
    let mut width = 0.75;
    let mut kind = "solid";
    let mut found = String::new();
    for word in value.split_whitespace() {
        if word.starts_with('#') {
            found = color(Some(word));
        } else if let Some(length) = points(word) {
            width = length;
        } else {
            kind = word;
        }
    }
    let line = match kind {
        "double" | "double-thin" => "double",
        "dashed" | "fine-dashed" if width >= 1.5 => "mediumDashed",
        "dashed" | "fine-dashed" => "dashed",
        "dotted" => "dotted",
        "dash-dot" => "dashDot",
        "dash-dot-dot" => "dashDotDot",
        _ if width < 0.3 => "hair",
        _ if width <= 1.1 => "thin",
        _ if width <= 2.1 => "medium",
        _ => "thick",
    };
    // Black is what a line without a colour is drawn in.
    if found == "#000000" {
        found.clear();
    }
    Border {
        line: line.to_owned(),
        color: found,
    }
}

/// The format code that shows a number as a data style does.
fn format_code(style: &Node) -> String {
    let mut out = String::new();
    let long = |n: &Node| n.attr("number:style") == Some("long");
    for part in &style.children {
        match part.name.as_str() {
            "number:number" | "number:scientific-number" | "number:fraction" => {
                let count = |name: &str| {
                    part.attr(name)
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0)
                        .min(30)
                };
                if part.attr("number:grouping") == Some("true") {
                    out.push_str("#,##");
                }
                let whole = count("number:min-integer-digits");
                if whole == 0 {
                    out.push('#');
                }
                out.push_str(&"0".repeat(whole));
                let decimals = count("number:decimal-places");
                if decimals > 0 {
                    out.push('.');
                    out.push_str(&"0".repeat(decimals));
                }
                if part.name == "number:scientific-number" {
                    out.push_str("E+");
                    out.push_str(&"0".repeat(count("number:min-exponent-digits").max(1)));
                }
            }
            "number:text" => {
                let text = part.text_content();
                for c in text.chars() {
                    if matches!(c, '-' | '/' | ':' | ' ' | '.' | ',' | '%' | '(' | ')' | '$') {
                        out.push(c);
                    } else if c != '"' {
                        out.push('\\');
                        out.push(c);
                    }
                }
            }
            "number:currency-symbol" => {
                out.push('"');
                out.push_str(&part.text_content().replace('"', ""));
                out.push('"');
            }
            "number:year" => out.push_str(if long(part) { "yyyy" } else { "yy" }),
            "number:month" => {
                let textual = part.attr("number:textual") == Some("true");
                out.push_str(match (textual, long(part)) {
                    (true, true) => "mmmm",
                    (true, false) => "mmm",
                    (false, true) => "mm",
                    (false, false) => "m",
                });
            }
            "number:day" => out.push_str(if long(part) { "dd" } else { "d" }),
            "number:day-of-week" => out.push_str(if long(part) { "dddd" } else { "ddd" }),
            "number:hours" => out.push_str(if long(part) { "hh" } else { "h" }),
            "number:minutes" => out.push_str(if long(part) { "mm" } else { "m" }),
            "number:seconds" => {
                out.push_str(if long(part) { "ss" } else { "s" });
                let places = part
                    .attr("number:decimal-places")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0)
                    .min(3);
                if places > 0 {
                    out.push('.');
                    out.push_str(&"0".repeat(places));
                }
            }
            "number:am-pm" => out.push_str("AM/PM"),
            "number:text-content" => out.push('@'),
            _ => {}
        }
        if out.len() > 200 {
            break;
        }
    }
    out
}

#[derive(Clone, Default)]
struct CellStyleSource {
    data_style: String,
    parent: String,
    /// Attributes of the three property elements, by name.
    attributes: Vec<(String, String)>,
}

#[derive(Default)]
struct Styles {
    formats: Table<String>,
    cells: Table<CellStyleSource>,
    /// The name a cell style goes by in the file, by the name people see.
    shown: Table<String>,
    columns: Table<f64>,
    rows: Table<f64>,
    /// The heights that follow from what the rows hold, too.
    any_rows: Table<f64>,
    hidden_tables: Table<bool>,
    tab_colors: Table<String>,
    /// The family each font face stands for.
    faces: Table<String>,
    /// What a cell style that says nothing is shown in.
    usual: Vec<(String, String)>,
    made: Table<u32>,
}

impl Styles {
    fn take_faces(&mut self, holder: &Node) {
        for face in holder.all("style:font-face") {
            let family = face.attr("svg:font-family").unwrap_or("");
            let family = family.split(',').next().unwrap_or("").trim();
            let family = family.trim_matches(['\'', '"']);
            if let (Some(name), false) = (face.attr("style:name"), family.is_empty()) {
                self.faces.insert(name, family.to_owned());
            }
        }
    }

    fn face(&self, name: Option<&str>) -> String {
        let name = name.unwrap_or("");
        self.faces
            .get(name)
            .map_or_else(|| name.to_owned(), String::clone)
    }

    /// The font of the cells that name none, and its size.
    fn usual_font(&self) -> (String, f64) {
        let own = self.cells.get("Default").map(|s| s.attributes.as_slice());
        let find = |key: &str| {
            own.unwrap_or(&[])
                .iter()
                .chain(&self.usual)
                .find(|(n, _)| n == key)
                .map(|(_, v)| v.as_str())
        };
        let size = find("fo:font-size").and_then(points);
        (
            self.face(find("style:font-name")),
            size.filter(|p| (0.0..=409.0).contains(p))
                .map_or(0.0, hundredths),
        )
    }

    /// Takes the styles under an element that holds `style:style` and data styles.
    fn take(&mut self, holder: &Node, budget: &Budget) -> Result<(), Error> {
        for node in &holder.children {
            if node.name == "style:default-style" && node.attr("style:family") == Some("table-cell")
            {
                for properties in &node.children {
                    let said = properties.attributes.iter().take(64).cloned();
                    self.usual.extend(said);
                }
            }
            let Some(name) = node.attr("style:name") else {
                continue;
            };
            if node.name.starts_with("number:") {
                self.formats.insert(name, format_code(node));
                continue;
            }
            if node.name != "style:style" {
                continue;
            }
            match node.attr("style:family") {
                Some("table-cell") => {
                    let mut source = CellStyleSource {
                        data_style: node.attr("style:data-style-name").unwrap_or("").to_owned(),
                        parent: node
                            .attr("style:parent-style-name")
                            .unwrap_or("")
                            .to_owned(),
                        attributes: Vec::new(),
                    };
                    for properties in &node.children {
                        source
                            .attributes
                            .extend(properties.attributes.iter().take(64).cloned());
                    }
                    // A rule names a style as people see it, which LibreOffice writes apart from the
                    // name the file uses when that one had to be spelled out.
                    if let Some(shown) = node.attr("style:display-name") {
                        self.shown.insert(shown, name.to_owned());
                    }
                    self.cells.insert(name, source);
                }
                Some("table-column") => {
                    if let Some(width) = node
                        .child("style:table-column-properties")
                        .and_then(|p| p.attr("style:column-width"))
                        .and_then(points)
                    {
                        self.columns.insert(name, characters(width));
                    }
                }
                Some("table-row") => {
                    let properties = node.child("style:table-row-properties");
                    let fixed = properties.and_then(|p| p.attr("style:use-optimal-row-height"))
                        != Some("true");
                    if let Some(height) = properties
                        .and_then(|p| p.attr("style:row-height"))
                        .and_then(points)
                        .filter(|h| (0.0..=409.0).contains(h))
                    {
                        self.any_rows.insert(name, hundredths(height));
                        if fixed {
                            self.rows.insert(name, hundredths(height));
                        }
                    }
                }
                Some("table") => {
                    let properties = node.child("style:table-properties");
                    let hidden = properties.and_then(|p| p.attr("table:display")) == Some("false");
                    self.hidden_tables.insert(name, hidden);
                    let tab = properties
                        .and_then(|p| p.attr("table:tab-color").or_else(|| p.attr("tab-color")));
                    self.tab_colors.insert(name, color(tab));
                }
                _ => {}
            }
        }
        if self.cells.len() > budget.limits.max_styles {
            return Err(Error::limit("styles (max_styles)"));
        }
        Ok(())
    }

    fn style(&mut self, name: &str, set: &mut StyleSet) -> u32 {
        if name.is_empty() {
            return 0;
        }
        if let Some(&made) = self.made.get(name) {
            return made;
        }
        // The style, then what it inherits from.
        let mut chain = Vec::new();
        let mut next = name;
        while let Some(source) = self.cells.get(next) {
            chain.push(source);
            next = &source.parent;
            if chain.len() >= 8 || next.is_empty() {
                break;
            }
        }
        let attribute = |key: &str| {
            chain.iter().find_map(|s| {
                s.attributes
                    .iter()
                    .find(|(n, _)| n == key)
                    .map(|(_, v)| v.as_str())
            })
        };
        let data_style = chain
            .iter()
            .map(|s| s.data_style.as_str())
            .find(|s| !s.is_empty())
            .unwrap_or("");
        // What the default cell style says of fonts is left unsaid.
        let default = |key: &str| {
            self.cells.get("Default").and_then(|s| {
                s.attributes
                    .iter()
                    .find(|(n, _)| n == key)
                    .map(|(_, v)| v.as_str())
            })
        };
        let own = |key: &str| attribute(key).filter(|v| default(key) != Some(v));
        let mut style = Style {
            number_format: self.formats.get(data_style).cloned().unwrap_or_default(),
            bold: attribute("fo:font-weight") == Some("bold"),
            italic: attribute("fo:font-style") == Some("italic"),
            underline: attribute("style:text-underline-style").is_some_and(|v| v != "none"),
            strike: attribute("style:text-line-through-style").is_some_and(|v| v != "none"),
            // LibreOffice takes one step of a spreadsheet for 7.5 points.
            indent: attribute("fo:margin-left")
                .and_then(points)
                .map_or(0, |p| (p / 7.5).round().clamp(0.0, 250.0) as u32),
            font_name: self.face(own("style:font-name").or_else(|| own("fo:font-family"))),
            font_size: own("fo:font-size")
                .and_then(points)
                .filter(|p| (0.0..=409.0).contains(p))
                .map_or(0.0, hundredths),
            font_color: color(own("fo:color")),
            fill_color: color(attribute("fo:background-color")),
            wrap: attribute("fo:wrap-option") == Some("wrap"),
            ..Style::default()
        };
        if style.number_format == "0" && data_style == "N0" {
            style.number_format.clear();
        }
        style.horizontal = match attribute("fo:text-align") {
            Some("start" | "left") => "left",
            Some("center") => "center",
            Some("end" | "right") => "right",
            Some("justify") => "justify",
            _ => "",
        }
        .to_owned();
        style.vertical = match attribute("style:vertical-align") {
            Some("top") => "top",
            Some("middle") => "center",
            _ => "",
        }
        .to_owned();
        for (at, side) in ["left", "right", "top", "bottom"].iter().enumerate() {
            let value = attribute(&format!("fo:border-{side}")).or_else(|| attribute("fo:border"));
            if let Some(value) = value {
                style.borders[at] = border(value);
            }
        }
        let made = set.insert(style);
        self.made.insert(name, made);
        made
    }
}

/// `PT12H30M05.5S` in milliseconds.
fn duration(value: &str) -> Option<i64> {
    let (sign, value) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value),
    };
    let mut rest = value.strip_prefix("PT")?;
    let mut millis = 0f64;
    for (mark, size) in [('H', 3_600_000.0), ('M', 60_000.0), ('S', 1000.0)] {
        if let Some(at) = rest.find(mark) {
            let number: f64 = rest[..at].parse().ok()?;
            millis += number * size;
            rest = &rest[at + 1..];
        }
    }
    (rest.is_empty() && (0.0..1e13).contains(&millis)).then(|| sign * millis.round() as i64)
}

/// What a cell's time-value is under its number format: a time of day or a date and time where
/// the format shows one, as in `.xlsx`; a number of days for an elapsed-time format or none.
fn time_value(serial: f64, format: &str, date_1904: bool) -> CellValue {
    let elapsed = !format.is_empty() && dates::shows(format) == Shows::Number;
    if elapsed || format.is_empty() && serial >= 1.0 {
        return CellValue::Number(serial);
    }
    dates::text_of(serial, Shows::Time, date_1904)
        .map_or(CellValue::Number(serial), CellValue::Date)
}

/// A date as ISO 8601 writes it, as this module writes it.
fn date_value(value: &str, date_1904: bool) -> Option<CellValue> {
    let value = value.trim_end_matches('Z');
    // LibreOffice's day 0, which it writes for the number 0 shown as a date.
    if !date_1904 && value == "1899-12-30" {
        return Some(CellValue::Number(0.0));
    }
    dates::calendar(value).map(|(text, _)| CellValue::Date(text))
}

#[derive(Default)]
struct Pending {
    kind: String,
    value: String,
    formula: String,
    style: String,
    repeat: u32,
    columns_spanned: u32,
    /// The rows and columns the cell's formula fills, or 0.
    matrix: (u32, u32),
    rows_spanned: u32,
    text: String,
    paragraphs: usize,
    covered: bool,
    note: Option<Note>,
}

struct RowCell {
    column: u32,
    repeat: u32,
    value: CellValue,
    formula: String,
    style: u32,
}

/// A cell's address in OpenDocument (`$Sheet1.$A$1:.$C$4`) as the spreadsheet notation.
fn address(value: &str) -> String {
    from_open_formula(&format!("[{value}]"))
}

/// The `Sheet1.A1:Sheet1.D9` of a database range as (sheet, range).
fn database_range(value: &str) -> Option<(String, Range)> {
    let (first, last) = value.rsplit_once(':')?;
    let (sheet, first) = first.rsplit_once('.')?;
    let (_, last) = last.rsplit_once('.')?;
    let sheet = sheet.trim_start_matches('$');
    let sheet = sheet
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .map_or_else(|| sheet.to_owned(), |s| s.replace("''", "'"));
    let range = super::parse_range(&format!("{first}:{last}"))?;
    Some((sheet, range))
}

/// The rows and columns frozen for each sheet, and whether its grid is not drawn, from
/// `settings.xml`.
fn frozen(settings: &Node) -> Table<(u32, u32, bool)> {
    let mut out = Table::default();
    let mut maps = Vec::new();
    settings.find_all("config:config-item-map-named", &mut maps);
    for map in maps {
        if map.attr("config:name") != Some("Tables") {
            continue;
        }
        for entry in &map.children {
            let Some(sheet) = entry.attr("config:name") else {
                continue;
            };
            let item = |name: &str| {
                entry
                    .children
                    .iter()
                    .find(|c| c.attr("config:name") == Some(name))
                    .and_then(|c| c.text_content().parse::<u32>().ok())
                    .unwrap_or(0)
            };
            let columns = if item("HorizontalSplitMode") == 2 {
                item("HorizontalSplitPosition").min(MAX_COLUMNS - 1)
            } else {
                0
            };
            let rows = if item("VerticalSplitMode") == 2 {
                item("VerticalSplitPosition").min(MAX_ROWS - 1)
            } else {
                0
            };
            let grid = entry
                .children
                .iter()
                .find(|c| c.attr("config:name") == Some("ShowGrid"));
            let bare = grid.is_some_and(|c| c.text_content() == "false");
            out.insert(sheet, (rows, columns, bare));
        }
    }
    out
}

fn properties(meta: &Node) -> Vec<(String, String)> {
    let mut found: Vec<(&str, String)> = Vec::new();
    if let Some(holder) = meta.child("office:meta") {
        for node in &holder.children {
            let key = match node.name.as_str() {
                "dc:title" => "title",
                "dc:subject" => "subject",
                "meta:initial-creator" => "creator",
                "dc:creator" => "last_modified_by",
                "dc:description" => "description",
                "meta:creation-date" | "creation-date" => "created",
                "dc:date" => "modified",
                "meta:keyword" | "keyword" => "keywords",
                _ => continue,
            };
            let value = node.text_content();
            if value.is_empty() || value.len() > 32_768 {
                continue;
            }
            match found.iter_mut().find(|(k, _)| *k == key) {
                Some((_, held)) if key == "keywords" && held.len() < 32_768 => {
                    held.push_str(", ");
                    held.push_str(&value);
                }
                Some(_) => {}
                None => found.push((key, value)),
            }
        }
    }
    found.cold_sort_unstable_by_key(|(key, _)| *key);
    found.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// The part of `content.xml` under `element`, parsed as a tree: from its start to its end.
fn subtree(source: &[u8], element: &str) -> Result<Option<Node>, Error> {
    let find = |needle: &str| {
        source
            .windows(needle.len())
            .position(|w| w == needle.as_bytes())
    };
    let open = format!("<{element}");
    let close = format!("</{element}>");
    let (Some(start), Some(end)) = (find(&open), find(&close)) else {
        return Ok(None);
    };
    if end < start {
        return Ok(None);
    }
    // The namespaces are declared on the root, so it is kept around the part.
    let Some(root) = find("<office:document-content") else {
        return Ok(None);
    };
    let Some(root_end) = source[root..].iter().position(|&b| b == b'>') else {
        return Ok(None);
    };
    let mut document = source[root..=root + root_end].to_vec();
    document.extend_from_slice(&source[start..end + close.len()]);
    document.extend_from_slice(b"</office:document-content>");
    Ok(parse(&document)?.children.into_iter().next())
}

fn short_name(namespace: &str, local: &str) -> String {
    let prefix = match namespace.strip_prefix("urn:oasis:names:tc:opendocument:xmlns:") {
        Some(rest) => match rest.split(':').next().unwrap_or("") {
            "table" => "table",
            "text" => "text",
            "office" => "office",
            "drawing" => "draw",
            _ => "",
        },
        None if namespace.contains("calcext") => "calcext",
        None => "",
    };
    format!("{prefix}:{local}")
}

pub(super) fn read(parts: &mut dyn Parts, budget: &mut Budget) -> Result<Workbook, Error> {
    if let Some(manifest) = budget.part(parts, "META-INF/manifest.xml")? {
        if manifest
            .windows(16)
            .any(|w| w == b"encryption-data ".as_slice() || w == b"encryption-data>".as_slice())
        {
            return Err(Error::encrypted());
        }
    }
    let content = budget
        .part(parts, "content.xml")?
        .ok_or_else(|| Error::format("the package has no content"))?;
    let mut styles = Styles::default();
    if let Some(data) = budget.part(parts, "styles.xml")? {
        let tree = parse(&data)?;
        if let Some(holder) = tree.child("office:font-face-decls") {
            styles.take_faces(holder);
        }
        for holder in ["office:styles", "office:automatic-styles"] {
            if let Some(holder) = tree.child(holder) {
                styles.take(holder, budget)?;
            }
        }
    }
    if let Some(holder) = subtree(&content, "office:font-face-decls")? {
        styles.take_faces(&holder);
    }
    if let Some(holder) = subtree(&content, "office:automatic-styles")? {
        styles.take(&holder, budget)?;
    }

    let (font_name, font_size) = styles.usual_font();
    let mut out = Workbook {
        format: "ods".to_owned(),
        font_name,
        font_size,
        ..Workbook::default()
    };
    if let Some(settings) = subtree(&content, "table:calculation-settings")? {
        out.date_1904 = settings
            .child("table:null-date")
            .and_then(|n| n.attr("table:date-value"))
            == Some("1904-01-01");
    }
    let mut set = StyleSet::new();
    let mut events = Events::new(&content)?;

    let mut open: Vec<String> = Vec::new();
    let mut sheet: Option<Sheet> = None;
    let mut row = 0u32;
    let mut column_at = 0u32;
    let mut row_repeat = 1u32;
    let mut row_style = String::new();
    let mut row_cells: Vec<RowCell> = Vec::new();
    let mut column_defaults: Vec<(u32, u32, String)> = Vec::new();
    let mut described = 0u32;
    let mut widths: Vec<(u32, f64)> = Vec::new();
    let mut heights: Vec<(u32, f64)> = Vec::new();
    let mut cell: Option<Pending> = None;
    let mut annotation = 0usize;
    let mut author = false;
    let mut row_look = 0u32;
    let mut row_hidden = false;
    // The rules are read as trees.
    let mut held: Vec<Node> = Vec::new();
    let mut nodes = 0usize;
    let mut filters: Vec<(String, Range)> = Vec::new();
    while let Some(piece) = events.next()? {
        match piece {
            Piece::Start {
                name,
                namespace,
                attributes,
            } => {
                if !held.is_empty() || name == "conditional-format" && namespace.contains("calcext")
                {
                    nodes += 1;
                    if nodes > 1_000_000 {
                        return Err(Error::limit("rules"));
                    }
                    held.push(Node {
                        name,
                        attributes: attributes.into_iter().map(|(n, v)| (n.local, v)).collect(),
                        ..Node::default()
                    });
                    continue;
                }
                author = annotation > 0 && name == "creator" && namespace.contains("purl.org/dc/");
                let name = short_name(&namespace, &name);
                let get = |local: &str| {
                    attributes
                        .iter()
                        .find(|(n, _)| n.local == local)
                        .map(|(_, v)| v.as_str())
                };
                let count = |local: &str| {
                    get(local)
                        .and_then(|v| v.parse::<u32>().ok())
                        .filter(|&n| n >= 1)
                        .unwrap_or(1)
                        .min(MAX_ROWS)
                };
                match name.as_str() {
                    "table:table" => {
                        if out.sheets.len() >= budget.limits.max_sheets {
                            return Err(Error::limit("sheets (max_sheets)"));
                        }
                        let hidden = get("style-name")
                            .and_then(|s| styles.hidden_tables.get(s))
                            .copied()
                            .unwrap_or(false);
                        sheet = Some(Sheet {
                            name: get("name").unwrap_or("").to_owned(),
                            visibility: if hidden { "hidden" } else { "visible" }.to_owned(),
                            tab_color: get("style-name")
                                .and_then(|s| styles.tab_colors.get(s))
                                .cloned()
                                .unwrap_or_default(),
                            ..Sheet::default()
                        });
                        row = 0;
                        described = 0;
                        column_defaults.clear();
                        widths.clear();
                        heights.clear();
                    }
                    "table:table-column" => {
                        let Some(sheet) = sheet.as_mut() else {
                            open.push(name);
                            continue;
                        };
                        let repeat = count("number-columns-repeated");
                        let end = described.saturating_add(repeat).min(MAX_COLUMNS);
                        if end > described && get("visibility").is_some_and(|v| v != "visible") {
                            budget.cells(1)?;
                            sheet.hidden_columns.push(Span {
                                first: described,
                                last: end - 1,
                            });
                        }
                        if let Some(&width) = get("style-name").and_then(|s| styles.columns.get(s))
                        {
                            // The padding to the last column of the sheet says nothing.
                            if repeat <= 1024 && widths.len() < MAX_COLUMNS as usize {
                                widths.extend((described..end).map(|column| (column, width)));
                            } else if repeat > 1024 {
                                sheet.usual_width = width;
                            }
                        }
                        if let Some(default) = get("default-cell-style-name") {
                            if default != "Default" && column_defaults.len() < MAX_COLUMNS as usize
                            {
                                column_defaults.push((described, end, default.to_owned()));
                                let style = styles.style(default, &mut set);
                                if style != 0 && end > described {
                                    sheet.column_looks.push(LineLook {
                                        first: described,
                                        last: end - 1,
                                        style,
                                    });
                                }
                            }
                        }
                        described = end;
                    }
                    "table:table-row" if sheet.is_some() => {
                        row_repeat = count("number-rows-repeated");
                        row_style = get("style-name").unwrap_or("").to_owned();
                        column_at = 0;
                        row_look = match get("default-cell-style-name") {
                            Some(name) if name != "Default" => styles.style(name, &mut set),
                            _ => 0,
                        };
                        row_hidden = get("visibility").is_some_and(|v| v != "visible");
                        row_cells.clear();
                    }
                    "table:table-cell" | "table:covered-table-cell" if sheet.is_some() => {
                        cell = Some(Pending {
                            kind: attributes
                                .iter()
                                .find(|(n, _)| {
                                    n.local == "value-type" && n.namespace.contains("calcext")
                                })
                                .filter(|(_, v)| v == "error")
                                .map(|(_, v)| v.as_str())
                                .or_else(|| {
                                    attributes
                                        .iter()
                                        .find(|(n, _)| {
                                            n.local == "value-type"
                                                && !n.namespace.contains("calcext")
                                        })
                                        .map(|(_, v)| v.as_str())
                                })
                                .unwrap_or("")
                                .to_owned(),
                            value: [
                                "value",
                                "date-value",
                                "time-value",
                                "boolean-value",
                                "string-value",
                            ]
                            .iter()
                            .find_map(|k| get(k))
                            .unwrap_or("")
                            .to_owned(),
                            formula: get("formula").unwrap_or("").to_owned(),
                            style: get("style-name").unwrap_or("").to_owned(),
                            repeat: count("number-columns-repeated"),
                            columns_spanned: count("number-columns-spanned"),
                            matrix: if get("number-matrix-rows-spanned").is_some()
                                || get("number-matrix-columns-spanned").is_some()
                            {
                                (
                                    count("number-matrix-rows-spanned"),
                                    count("number-matrix-columns-spanned"),
                                )
                            } else {
                                (0, 0)
                            },
                            rows_spanned: count("number-rows-spanned"),
                            text: String::new(),
                            paragraphs: 0,
                            covered: name == "table:covered-table-cell",
                            note: None,
                        });
                    }
                    "table:named-range" | "table:named-expression" => {
                        let refers_to = match name.as_str() {
                            "table:named-range" => get("cell-range-address").map(address),
                            _ => get("expression").map(from_open_formula),
                        };
                        if let (Some(name), Some(refers_to)) = (get("name"), refers_to) {
                            budget.cells(1)?;
                            budget.text(refers_to.len())?;
                            out.names.push(Name {
                                name: name.to_owned(),
                                refers_to,
                                sheet: sheet.as_ref().map_or_else(String::new, |s| s.name.clone()),
                            });
                        }
                    }
                    "table:database-range" => {
                        if get("display-filter-buttons") == Some("true") {
                            if let Some(found) =
                                get("target-range-address").and_then(database_range)
                            {
                                budget.cells(1)?;
                                filters.push(found);
                            }
                        }
                    }
                    "office:annotation" => {
                        annotation += 1;
                        if let Some(cell) = cell.as_mut() {
                            cell.note = Some(Note::default());
                        }
                    }
                    // A paragraph of a note, or the space, tab or line break inside one.
                    "text:p" | "text:s" | "text:tab" | "text:line-break" if annotation > 0 => {
                        if let Some(note) = cell.as_mut().and_then(|c| c.note.as_mut()) {
                            let (c, times) = match name.as_str() {
                                "text:s" => (' ', count("c")),
                                "text:tab" => ('\t', 1),
                                "text:p" => ('\n', u32::from(!note.text.is_empty())),
                                _ => ('\n', 1),
                            };
                            if note.text.len() + times as usize > super::MAX_CELL_CHARS * 4 {
                                return Err(Error::limit("text (max_text_bytes)"));
                            }
                            note.text.extend(std::iter::repeat_n(c, times as usize));
                        }
                    }
                    "text:p" if annotation == 0 => {
                        if let Some(cell) = cell.as_mut() {
                            if cell.paragraphs > 0 {
                                cell.text.push('\n');
                            }
                            cell.paragraphs += 1;
                        }
                    }
                    "text:s" | "text:tab" | "text:line-break" if annotation == 0 => {
                        if let Some(cell) = cell.as_mut() {
                            let (c, times) = match name.as_str() {
                                "text:s" => (' ', count("c")),
                                "text:tab" => ('\t', 1),
                                _ => ('\n', 1),
                            };
                            if cell.text.len() + times as usize > super::MAX_CELL_CHARS * 4 {
                                return Err(Error::limit("text (max_text_bytes)"));
                            }
                            cell.text.extend(std::iter::repeat_n(c, times as usize));
                        }
                    }
                    _ => {}
                }
                open.push(name);
            }
            Piece::Text(text) => {
                if !held.is_empty() {
                    continue;
                }
                if annotation > 0 {
                    if let Some(note) = cell.as_mut().and_then(|c| c.note.as_mut()) {
                        let words = open
                            .iter()
                            .rev()
                            .take_while(|n| *n != "office:annotation")
                            .any(|n| n == "text:p");
                        let target = if author {
                            &mut note.author
                        } else if words {
                            &mut note.text
                        } else {
                            continue;
                        };
                        if target.len() + text.len() > budget.limits.max_text_bytes {
                            return Err(Error::limit("text (max_text_bytes)"));
                        }
                        target.push_str(&text);
                    }
                    continue;
                }
                let in_text = annotation == 0
                    && open
                        .iter()
                        .rev()
                        .take_while(|n| n.starts_with("text:"))
                        .any(|n| n == "text:p");
                if let (true, Some(cell)) = (in_text, cell.as_mut()) {
                    if cell.text.len() + text.len() > budget.limits.max_text_bytes {
                        return Err(Error::limit("text (max_text_bytes)"));
                    }
                    cell.text.push_str(&text);
                }
            }
            Piece::End => {
                author = false;
                if let Some(done) = held.pop() {
                    if let Some(parent) = held.last_mut() {
                        parent.children.push(done);
                    } else if let Some(sheet) = sheet.as_mut() {
                        let mut style = |name: &str| {
                            // The name in the file, the one people see, or as an XML name must be.
                            if styles.cells.get(name).is_some() {
                                styles.style(name, &mut set)
                            } else if let Some(name) = styles.shown.get(name).cloned() {
                                styles.style(&name, &mut set)
                            } else {
                                styles.style(&name.replace(' ', "_20_"), &mut set)
                            }
                        };
                        rules_of(&done, &mut style, budget, &mut sheet.rules)?;
                    }
                    continue;
                }
                let Some(name) = open.pop() else {
                    continue;
                };
                match name.as_str() {
                    "office:annotation" => annotation = annotation.saturating_sub(1),
                    "table:table-cell" | "table:covered-table-cell" => {
                        let (Some(found), Some(sheet)) = (cell.take(), sheet.as_mut()) else {
                            continue;
                        };
                        let column = column_at;
                        column_at = column_at.saturating_add(found.repeat).min(MAX_COLUMNS);
                        if !found.covered
                            && (found.columns_spanned > 1 || found.rows_spanned > 1)
                            && column < MAX_COLUMNS
                            && row < MAX_ROWS
                        {
                            budget.cells(1)?;
                            sheet.merged.push(Range {
                                first_row: row,
                                first_column: column,
                                last_row: (row + found.rows_spanned - 1).min(MAX_ROWS - 1),
                                last_column: (column + found.columns_spanned - 1)
                                    .min(MAX_COLUMNS - 1),
                            });
                        }
                        if found.matrix.0 > 0
                            && !found.formula.is_empty()
                            && column < MAX_COLUMNS
                            && row < MAX_ROWS
                        {
                            sheet.arrays.push(Range {
                                first_row: row,
                                first_column: column,
                                last_row: (row + found.matrix.0 - 1).min(MAX_ROWS - 1),
                                last_column: (column + found.matrix.1 - 1).min(MAX_COLUMNS - 1),
                            });
                        }
                        if let Some(mut note) = found.note {
                            if column < MAX_COLUMNS && row < MAX_ROWS {
                                budget.cells(1)?;
                                budget.text(note.text.len() + note.author.len())?;
                                note.text = note.text.chars().take(super::MAX_CELL_CHARS).collect();
                                note.author = note.author.chars().take(255).collect();
                                (note.row, note.column) = (row, column);
                                sheet.notes.push(note);
                            }
                        }
                        let mut timed = false;
                        let value = match found.kind.as_str() {
                            "float" | "percentage" | "currency" => found
                                .value
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite())
                                .map(CellValue::Number)
                                .ok_or_else(|| {
                                    Error::format("a number cell does not hold a number")
                                })?,
                            "date" => date_value(&found.value, out.date_1904)
                                .ok_or_else(|| Error::format("a date cell does not hold a date"))?,
                            // A time, or a length of time: told apart below by its format.
                            "time" => {
                                let millis = duration(&found.value).ok_or_else(|| {
                                    Error::format("a time cell does not hold a time")
                                })?;
                                timed = true;
                                CellValue::Number(millis as f64 / 86_400_000.0)
                            }
                            "boolean" => CellValue::Bool(found.value == "true"),
                            "error" => {
                                CellValue::Error(if super::ERRORS.contains(&found.text.as_str()) {
                                    found.text.clone()
                                } else {
                                    "#VALUE!".to_owned()
                                })
                            }
                            "string" => CellValue::Text(Arc::from(if found.paragraphs == 0 {
                                found.value.as_str()
                            } else {
                                found.text.as_str()
                            })),
                            _ => CellValue::Empty,
                        };
                        let formula = if found.formula.is_empty() {
                            String::new()
                        } else {
                            from_open_formula(&found.formula)
                        };
                        let blank = value == CellValue::Empty && formula.is_empty();
                        let own = !found.style.is_empty() && found.style != "Default";
                        if blank && (!own || found.repeat > BLANK_RUN) {
                            if own && row_look == 0 && column_at >= FAR_COLUMN {
                                row_look = styles.style(&found.style, &mut set);
                            }
                            continue;
                        }
                        let style = if own {
                            found.style
                        } else {
                            column_defaults
                                .iter()
                                .find(|(a, b, _)| (*a..*b).contains(&column))
                                .map(|(_, _, s)| s.clone())
                                .unwrap_or_default()
                        };
                        let style = styles.style(&style, &mut set);
                        let value = match value {
                            CellValue::Number(serial) if timed => time_value(
                                serial,
                                &set.styles[style as usize].number_format,
                                out.date_1904,
                            ),
                            other => other,
                        };
                        if blank && style == 0 {
                            continue;
                        }
                        let repeat = found.repeat.min(column_at.saturating_sub(column));
                        if row_cells.len() >= MAX_COLUMNS as usize {
                            return Err(Error::format("a row has more cells than a sheet"));
                        }
                        row_cells.push(RowCell {
                            column,
                            repeat,
                            value,
                            formula,
                            style,
                        });
                    }
                    "table:table-row" => {
                        let Some(sheet) = sheet.as_mut() else {
                            continue;
                        };
                        let end = row.saturating_add(row_repeat).min(MAX_ROWS);
                        if let Some(&height) = styles.rows.get(&row_style) {
                            if row_repeat <= BLANK_ROWS {
                                budget.cells(row_repeat as usize)?;
                                heights.extend((row..end).map(|r| (r, height)));
                            }
                        }
                        if row_repeat > BLANK_ROWS {
                            if let Some(&height) = styles.any_rows.get(&row_style) {
                                sheet.usual_height = height;
                            }
                        }
                        if end > row {
                            if row_hidden {
                                budget.cells(1)?;
                                sheet.hidden_rows.push(Span {
                                    first: row,
                                    last: end - 1,
                                });
                            }
                            if row_look != 0 && row_repeat <= LOOK_ROWS {
                                budget.cells(1)?;
                                sheet.row_looks.push(LineLook {
                                    first: row,
                                    last: end - 1,
                                    style: row_look,
                                });
                            }
                        }
                        if row_look != 0 {
                            // What the look of the row says already.
                            row_cells.retain(|c| {
                                c.style != row_look
                                    || c.value != CellValue::Empty
                                    || !c.formula.is_empty()
                            });
                        }
                        let blank = row_cells
                            .iter()
                            .all(|c| c.value == CellValue::Empty && c.formula.is_empty());
                        if !row_cells.is_empty() && !(blank && row_repeat > BLANK_ROWS) {
                            let per_row: usize = row_cells.iter().map(|c| c.repeat as usize).sum();
                            let text: usize = row_cells
                                .iter()
                                .map(|c| {
                                    let held = match &c.value {
                                        CellValue::Text(t) => t.len(),
                                        _ => 0,
                                    };
                                    (held + c.formula.len()) * c.repeat as usize
                                })
                                .sum();
                            let rows = (end - row) as usize;
                            budget.cells(per_row.saturating_mul(rows))?;
                            budget.text(text.saturating_mul(rows))?;
                            for r in row..end {
                                for found in &row_cells {
                                    for n in 0..found.repeat {
                                        sheet.cells.push(Cell {
                                            row: r,
                                            column: found.column + n,
                                            value: found.value.clone(),
                                            formula: found.formula.clone(),
                                            style: found.style,
                                        });
                                    }
                                }
                            }
                        }
                        row = end;
                    }
                    "table:table" => {
                        let Some(mut done) = sheet.take() else {
                            continue;
                        };
                        done.column_widths = by_number(std::mem::take(&mut widths));
                        done.row_heights = by_number(std::mem::take(&mut heights));
                        done.hidden_rows = joined(std::mem::take(&mut done.hidden_rows));
                        done.hidden_columns = joined(std::mem::take(&mut done.hidden_columns));
                        done.row_looks = tidied(std::mem::take(&mut done.row_looks));
                        done.column_looks = tidied(std::mem::take(&mut done.column_looks));
                        finish_sheet(&mut done)?;
                        out.sheets.push(done);
                    }
                    _ => {}
                }
            }
        }
    }
    if out.sheets.is_empty() {
        return Err(Error::format("the workbook has no sheets"));
    }

    for (sheet, range) in filters {
        if let Some(sheet) = out.sheets.iter_mut().find(|s| s.name == sheet) {
            sheet.autofilter = Some(range);
        }
    }
    if let Some(data) = budget.part(parts, "settings.xml")? {
        let found = frozen(&parse(&data)?);
        for sheet in &mut out.sheets {
            if let Some(&(rows, columns, bare)) = found.get(&sheet.name) {
                sheet.no_grid_lines = bare;
                sheet.frozen_rows = rows;
                sheet.frozen_columns = columns;
            }
        }
    }
    if let Some(data) = budget.part(parts, "meta.xml")? {
        out.properties = properties(&parse(&data)?);
    }
    out.styles = set.styles;
    Ok(out)
}
