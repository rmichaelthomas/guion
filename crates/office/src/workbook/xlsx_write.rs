//! Writing `.xlsx`. The same workbook gives the same bytes: nothing is taken from the clock or
//! from the order of a hash table.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use super::dates::{self, Shows};
use super::xlsx::BUILTIN_FORMATS;
use super::{
    cell_name, column_name, range_name, Border, Cell, CellValue, Error, Sheet, Style, StyleSet,
    Workbook,
};

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Characters XML 1.0 cannot hold at all.
fn forbidden(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

/// Text for an attribute or an element, refusing what XML cannot hold.
pub(super) fn xml(text: &str) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if forbidden(c) => {
                return Err(Error::invalid(
                    "a name, formula or property holds a control character",
                ))
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

/// The text of a cell, with what XML cannot hold written as `_xHHHH_`.
fn cell_text(text: &str) -> String {
    let looks_escaped = |rest: &str| {
        let bytes = rest.as_bytes();
        bytes.len() >= 7
            && bytes[1] == b'x'
            && bytes[2..6].iter().all(u8::is_ascii_hexdigit)
            && bytes[6] == b'_'
    };
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '_' if looks_escaped(&text[at..]) => out.push_str("_x005F_"),
            c if forbidden(c) || c == '\r' => {
                let _ = write!(out, "_x{:04X}_", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

fn text_element(out: &mut String, text: &str) {
    let spaced = text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace);
    out.push_str(if spaced {
        "<t xml:space=\"preserve\">"
    } else {
        "<t>"
    });
    out.push_str(&cell_text(text));
    out.push_str("</t>");
}

/// A table of distinct pieces of `styles.xml`, in the order first used.
#[derive(Default)]
struct Pieces {
    list: Vec<String>,
    index: HashMap<String, usize>,
}

impl Pieces {
    fn add(&mut self, piece: String) -> usize {
        if let Some(&at) = self.index.get(&piece) {
            return at;
        }
        self.index.insert(piece.clone(), self.list.len());
        self.list.push(piece);
        self.list.len() - 1
    }

    fn write(&self, out: &mut String, name: &str) {
        let _ = write!(out, "<{name} count=\"{}\">", self.list.len());
        for piece in &self.list {
            out.push_str(piece);
        }
        let _ = write!(out, "</{name}>");
    }
}

fn argb(color: &str) -> String {
    format!("FF{}", color.trim_start_matches('#').to_ascii_uppercase())
}

fn font(style: &Style) -> Result<String, Error> {
    let mut out = String::from("<font>");
    if style.bold {
        out.push_str("<b/>");
    }
    if style.italic {
        out.push_str("<i/>");
    }
    if style.underline {
        out.push_str("<u/>");
    }
    let size = if style.font_size > 0.0 {
        style.font_size
    } else {
        11.0
    };
    let _ = write!(out, "<sz val=\"{size}\"/>");
    if !style.font_color.is_empty() {
        let _ = write!(out, "<color rgb=\"{}\"/>", argb(&style.font_color));
    }
    let name = if style.font_name.is_empty() {
        "Calibri"
    } else {
        &style.font_name
    };
    let _ = write!(out, "<name val=\"{}\"/></font>", xml(name)?);
    Ok(out)
}

fn border(borders: &[Border; 4]) -> String {
    let mut out = String::from("<border>");
    for (side, edge) in ["left", "right", "top", "bottom"].iter().zip(borders) {
        if edge.line.is_empty() {
            let _ = write!(out, "<{side}/>");
        } else if edge.color.is_empty() {
            let _ = write!(out, "<{side} style=\"{}\"/>", edge.line);
        } else {
            let _ = write!(
                out,
                "<{side} style=\"{}\"><color rgb=\"{}\"/></{side}>",
                edge.line,
                argb(&edge.color)
            );
        }
    }
    out.push_str("<diagonal/></border>");
    out
}

fn styles_part(styles: &[Style]) -> Result<String, Error> {
    let mut fonts = Pieces::default();
    let mut fills = Pieces::default();
    let mut borders = Pieces::default();
    let mut formats: Vec<(u32, String)> = Vec::new();
    let mut format_ids: HashMap<String, u32> = BUILTIN_FORMATS
        .iter()
        .map(|(id, code)| ((*code).to_owned(), *id))
        .collect();
    fonts.add(font(&Style::default())?);
    fills.add("<fill><patternFill patternType=\"none\"/></fill>".to_owned());
    fills.add("<fill><patternFill patternType=\"gray125\"/></fill>".to_owned());
    borders.add(border(&Default::default()));
    let mut xfs = String::new();
    for style in styles {
        let format = match format_ids.get(&style.number_format) {
            Some(&id) => id,
            None => {
                let id = 164 + formats.len() as u32;
                format_ids.insert(style.number_format.clone(), id);
                formats.push((id, xml(&style.number_format)?));
                id
            }
        };
        let font_id = fonts.add(font(style)?);
        let fill_id = if style.fill_color.is_empty() {
            0
        } else {
            fills.add(format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"{}\"/><bgColor indexed=\"64\"/></patternFill></fill>",
                argb(&style.fill_color)
            ))
        };
        let border_id = borders.add(border(&style.borders));
        let _ = write!(
            xfs,
            "<xf numFmtId=\"{format}\" fontId=\"{font_id}\" fillId=\"{fill_id}\" borderId=\"{border_id}\" xfId=\"0\""
        );
        for (applies, name) in [
            (format != 0, "applyNumberFormat"),
            (font_id != 0, "applyFont"),
            (fill_id != 0, "applyFill"),
            (border_id != 0, "applyBorder"),
        ] {
            if applies {
                let _ = write!(xfs, " {name}=\"1\"");
            }
        }
        if style.horizontal.is_empty() && style.vertical.is_empty() && !style.wrap {
            xfs.push_str("/>");
            continue;
        }
        xfs.push_str(" applyAlignment=\"1\"><alignment");
        if !style.horizontal.is_empty() {
            let _ = write!(xfs, " horizontal=\"{}\"", style.horizontal);
        }
        if !style.vertical.is_empty() {
            let _ = write!(xfs, " vertical=\"{}\"", style.vertical);
        }
        if style.wrap {
            xfs.push_str(" wrapText=\"1\"");
        }
        xfs.push_str("/></xf>");
    }
    let mut out = format!("{HEAD}<styleSheet xmlns=\"{MAIN}\">");
    if !formats.is_empty() {
        let _ = write!(out, "<numFmts count=\"{}\">", formats.len());
        for (id, code) in &formats {
            let _ = write!(out, "<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>");
        }
        out.push_str("</numFmts>");
    }
    fonts.write(&mut out, "fonts");
    fills.write(&mut out, "fills");
    borders.write(&mut out, "borders");
    out.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
    let _ = write!(out, "<cellXfs count=\"{}\">{xfs}</cellXfs>", styles.len());
    out.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>");
    Ok(out)
}

/// What a cell is written as: its value's number (for a date, the serial) and the style it takes.
pub(super) fn date_cell(
    text: &str,
    style: &Style,
    date_1904: bool,
) -> Result<(f64, Shows, Style), Error> {
    let (serial, kind) = dates::serial_of(text, date_1904).ok_or_else(|| {
        Error::invalid(format!(
            "`{}` is not a date (YYYY-MM-DD), a time (HH:MM:SS) or both in the workbook's date system",
            text.chars().take(40).collect::<String>()
        ))
    })?;
    Ok((serial, kind, with_date_format(kind, style)?))
}

/// The style a date or time takes: its own format if that shows one, else the usual.
pub(super) fn with_date_format(kind: Shows, style: &Style) -> Result<Style, Error> {
    let mut style = style.clone();
    if style.number_format.is_empty() {
        style.number_format = dates::default_format(kind).to_owned();
    } else if dates::shows(&style.number_format) == Shows::Number {
        return Err(Error::invalid(
            "a date cell needs a number format that shows a date or a time",
        ));
    }
    Ok(style)
}

struct Writing<'a> {
    workbook: &'a Workbook,
    strings: Pieces,
    used: usize,
    styles: StyleSet,
}

impl Writing<'_> {
    fn cell(&mut self, out: &mut String, cell: &Cell) -> Result<(), Error> {
        let plain = Style::default();
        let style = self
            .workbook
            .styles
            .get(cell.style as usize)
            .unwrap_or(&plain);
        let mut serial = None;
        let style = match &cell.value {
            CellValue::Date(text) => {
                let (found, _, style) = date_cell(text, style, self.workbook.date_1904)?;
                serial = Some(found);
                self.styles.insert(style)
            }
            _ => self.styles.insert(style.clone()),
        };
        let _ = write!(out, "<c r=\"{}\"", cell_name(cell.row, cell.column));
        if style != 0 {
            let _ = write!(out, " s=\"{style}\"");
        }
        let formula = if cell.formula.is_empty() {
            None
        } else {
            Some(xml(&cell.formula)?)
        };
        let (kind, value) = match &cell.value {
            CellValue::Empty => ("", None),
            CellValue::Number(n) => ("", Some(n.to_string())),
            CellValue::Date(_) => ("", serial.map(|n| n.to_string())),
            CellValue::Bool(b) => ("b", Some(u8::from(*b).to_string())),
            CellValue::Error(code) => ("e", Some(code.clone())),
            CellValue::Text(text) if formula.is_some() => ("str", Some(cell_text(text))),
            CellValue::Text(text) => {
                self.used += 1;
                let mut item = String::from("<si>");
                text_element(&mut item, text);
                item.push_str("</si>");
                ("s", Some(self.strings.add(item).to_string()))
            }
        };
        if !kind.is_empty() {
            let _ = write!(out, " t=\"{kind}\"");
        }
        if formula.is_none() && value.is_none() {
            out.push_str("/>");
            return Ok(());
        }
        out.push('>');
        if let Some(formula) = formula {
            let _ = write!(out, "<f>{formula}</f>");
        }
        if let Some(value) = value {
            let _ = write!(out, "<v>{value}</v>");
        }
        out.push_str("</c>");
        Ok(())
    }

    fn sheet(&mut self, sheet: &Sheet, active: bool) -> Result<String, Error> {
        let mut cells: Vec<&Cell> = sheet.cells.iter().collect();
        cells.sort_by_key(|c| (c.row, c.column));
        let mut out = format!("{HEAD}<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONS}\">");
        out.push_str("<sheetViews><sheetView workbookViewId=\"0\"");
        if active {
            out.push_str(" tabSelected=\"1\"");
        }
        let (rows, columns) = (sheet.frozen_rows, sheet.frozen_columns);
        if rows == 0 && columns == 0 {
            out.push_str("/></sheetViews>");
        } else {
            out.push_str("><pane");
            if columns > 0 {
                let _ = write!(out, " xSplit=\"{columns}\"");
            }
            if rows > 0 {
                let _ = write!(out, " ySplit=\"{rows}\"");
            }
            let pane = match (rows > 0, columns > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            let _ = write!(
                out,
                " topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/><selection pane=\"{pane}\"/></sheetView></sheetViews>",
                cell_name(rows, columns)
            );
        }
        out.push_str("<sheetFormatPr defaultRowHeight=\"15\"/>");
        if !sheet.column_widths.is_empty() {
            out.push_str("<cols>");
            let widths: BTreeMap<u32, f64> = sheet.column_widths.iter().copied().collect();
            for (column, width) in widths {
                let n = column + 1;
                let _ = write!(
                    out,
                    "<col min=\"{n}\" max=\"{n}\" width=\"{width}\" customWidth=\"1\"/>"
                );
            }
            out.push_str("</cols>");
        }
        out.push_str("<sheetData>");
        let heights: BTreeMap<u32, f64> = sheet.row_heights.iter().copied().collect();
        let mut rows: BTreeMap<u32, (usize, usize)> =
            heights.keys().map(|&r| (r, (0, 0))).collect();
        let mut start = 0;
        while start < cells.len() {
            let row = cells[start].row;
            let end = start + cells[start..].iter().take_while(|c| c.row == row).count();
            rows.insert(row, (start, end));
            start = end;
        }
        for (row, (start, end)) in rows {
            let _ = write!(out, "<row r=\"{}\"", row + 1);
            if let Some(height) = heights.get(&row) {
                let _ = write!(out, " ht=\"{height}\" customHeight=\"1\"");
            }
            out.push('>');
            for cell in &cells[start..end] {
                self.cell(&mut out, cell)?;
            }
            out.push_str("</row>");
        }
        out.push_str("</sheetData>");
        if let Some(range) = &sheet.autofilter {
            let _ = write!(out, "<autoFilter ref=\"{}\"/>", range_name(range));
        }
        if !sheet.merged.is_empty() {
            let _ = write!(out, "<mergeCells count=\"{}\">", sheet.merged.len());
            for range in &sheet.merged {
                let _ = write!(out, "<mergeCell ref=\"{}\"/>", range_name(range));
            }
            out.push_str("</mergeCells>");
        }
        out.push_str("<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/></worksheet>");
        Ok(out)
    }
}

/// A sheet's name as a reference writes it, always quoted.
fn quoted_sheet(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

fn workbook_part(workbook: &Workbook) -> Result<String, Error> {
    let mut out = format!("{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONS}\"><workbookPr");
    if workbook.date_1904 {
        out.push_str(" date1904=\"1\"");
    }
    let active = active_sheet(workbook);
    let _ = write!(
        out,
        "/><bookViews><workbookView activeTab=\"{active}\"/></bookViews><sheets>"
    );
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        let n = at + 1;
        let _ = write!(out, "<sheet name=\"{}\" sheetId=\"{n}\"", xml(&sheet.name)?);
        match sheet.visibility.as_str() {
            "hidden" => out.push_str(" state=\"hidden\""),
            "very-hidden" => out.push_str(" state=\"veryHidden\""),
            _ => {}
        }
        let _ = write!(out, " r:id=\"rId{n}\"/>");
    }
    out.push_str("</sheets>");
    let mut names = String::new();
    let index = |name: &str| {
        workbook
            .sheets
            .iter()
            .position(|s| s.name.to_lowercase() == name.to_lowercase())
    };
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        if let Some(range) = &sheet.autofilter {
            let _ = write!(
                names,
                "<definedName name=\"_xlnm._FilterDatabase\" localSheetId=\"{at}\" hidden=\"1\">{}!${}${}:${}${}</definedName>",
                xml(&quoted_sheet(&sheet.name))?,
                column_name(range.first_column),
                range.first_row + 1,
                column_name(range.last_column),
                range.last_row + 1
            );
        }
    }
    for name in &workbook.names {
        let _ = write!(names, "<definedName name=\"{}\"", xml(&name.name)?);
        if let Some(at) = index(&name.sheet) {
            let _ = write!(names, " localSheetId=\"{at}\"");
        }
        let _ = write!(names, ">{}</definedName>", xml(&name.refers_to)?);
    }
    if !names.is_empty() {
        let _ = write!(out, "<definedNames>{names}</definedNames>");
    }
    // Formulas are written without their values, so the program that opens the file works them out.
    out.push_str("<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>");
    Ok(out)
}

pub(super) fn active_sheet(workbook: &Workbook) -> usize {
    workbook
        .sheets
        .iter()
        .position(|s| s.visibility.is_empty() || s.visibility == "visible")
        .unwrap_or(0)
}

/// The properties a workbook may set, in the order written, with their element names.
const PROPERTIES: [(&str, &str); 8] = [
    ("title", "dc:title"),
    ("subject", "dc:subject"),
    ("creator", "dc:creator"),
    ("keywords", "cp:keywords"),
    ("description", "dc:description"),
    ("last_modified_by", "cp:lastModifiedBy"),
    ("created", "dcterms:created"),
    ("modified", "dcterms:modified"),
];

/// The properties as (element, value), refusing keys that are not written and times that are not
/// times.
pub(super) fn properties(workbook: &Workbook) -> Result<Vec<(&'static str, String)>, Error> {
    if let Some((key, _)) = workbook
        .properties
        .iter()
        .find(|(k, _)| !PROPERTIES.iter().any(|(name, _)| name == k))
    {
        return Err(Error::invalid(format!(
            "`{}` is not a document property: title, subject, creator, keywords, description, last_modified_by, created and modified are",
            key.chars().take(40).collect::<String>()
        )));
    }
    let mut out = Vec::new();
    for (key, element) in PROPERTIES {
        let Some((_, value)) = workbook.properties.iter().find(|(k, _)| k == key) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if element.starts_with("dcterms:")
            && dates::serial_of(value.trim_end_matches('Z'), false).is_none()
        {
            return Err(Error::invalid(format!(
                "the property {key} is a time such as 2026-01-31T12:00:00Z"
            )));
        }
        out.push((element, xml(value)?));
    }
    Ok(out)
}

fn core_part(workbook: &Workbook) -> Result<String, Error> {
    let mut out = format!(
        "{HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">"
    );
    for (element, value) in properties(workbook)? {
        if element.starts_with("dcterms:") {
            let _ = write!(
                out,
                "<{element} xsi:type=\"dcterms:W3CDTF\">{value}</{element}>"
            );
        } else {
            let _ = write!(out, "<{element}>{value}</{element}>");
        }
    }
    out.push_str("</cp:coreProperties>");
    Ok(out)
}

pub(super) fn write(workbook: &Workbook) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut writing = Writing {
        workbook,
        strings: Pieces::default(),
        used: 0,
        styles: StyleSet::new(),
    };
    let active = active_sheet(workbook);
    let mut sheets = Vec::with_capacity(workbook.sheets.len());
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        sheets.push(writing.sheet(sheet, at == active)?);
    }
    let count = workbook.sheets.len();
    let shared = !writing.strings.list.is_empty();
    let kind = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let mut types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{kind}.sheet.main+xml\"/>"
    );
    let mut relations = format!(
        "{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
    );
    for n in 1..=count {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"{kind}.worksheet+xml\"/>"
        );
        let _ = write!(
            relations,
            "<Relationship Id=\"rId{n}\" Type=\"{RELATIONS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        );
    }
    let _ = write!(
        types,
        "<Override PartName=\"/xl/styles.xml\" ContentType=\"{kind}.styles+xml\"/>"
    );
    let _ = write!(
        relations,
        "<Relationship Id=\"rId{}\" Type=\"{RELATIONS}/styles\" Target=\"styles.xml\"/>",
        count + 1
    );
    if shared {
        let _ = write!(
            types,
            "<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"{kind}.sharedStrings+xml\"/>"
        );
        let _ = write!(
            relations,
            "<Relationship Id=\"rId{}\" Type=\"{RELATIONS}/sharedStrings\" Target=\"sharedStrings.xml\"/>",
            count + 2
        );
    }
    types.push_str("<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>");
    relations.push_str("</Relationships>");
    let root = format!(
        "{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONS}/officeDocument\" Target=\"xl/workbook.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"{RELATIONS}/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>"
    );
    let app = format!(
        "{HEAD}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Guion</Application></Properties>"
    );
    let mut out: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), types.into_bytes()),
        ("_rels/.rels".to_owned(), root.into_bytes()),
        (
            "docProps/core.xml".to_owned(),
            core_part(workbook)?.into_bytes(),
        ),
        ("docProps/app.xml".to_owned(), app.into_bytes()),
        (
            "xl/workbook.xml".to_owned(),
            workbook_part(workbook)?.into_bytes(),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            relations.into_bytes(),
        ),
        (
            "xl/styles.xml".to_owned(),
            styles_part(&writing.styles.styles)?.into_bytes(),
        ),
    ];
    for (at, sheet) in sheets.into_iter().enumerate() {
        out.push((
            format!("xl/worksheets/sheet{}.xml", at + 1),
            sheet.into_bytes(),
        ));
    }
    if shared {
        let mut table = format!(
            "{HEAD}<sst xmlns=\"{MAIN}\" count=\"{}\" uniqueCount=\"{}\">",
            writing.used,
            writing.strings.list.len()
        );
        for item in &writing.strings.list {
            table.push_str(item);
        }
        table.push_str("</sst>");
        out.push(("xl/sharedStrings.xml".to_owned(), table.into_bytes()));
    }
    Ok(out)
}
