//! Writing `.xlsx`. The same workbook gives the same bytes: nothing is taken from the clock or
//! from the order of a hash table.

use guion_sort::ColdSort as _;

use super::dates::{self, Shows};
use super::extras::{columns_of, joined, look_at, tidied, within};
use super::markup::Markup;
use super::table::{by_number, numbered, rows_to_write, Table};
use super::xlsx::BUILTIN_FORMATS;
use super::xlsx_rules::{note_relations, write_notes, write_rules};
use super::{
    array_at, array_starts, cell_name, column_name, place, range_name, Border, Cell, CellValue,
    Error, Range, Sheet, Style, StyleSet, Workbook, MAX_ROWS,
};
use std::fmt::Write as _;

pub(super) const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
pub(super) const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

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
pub(super) fn cell_text(text: &str) -> String {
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

/// Distinct pieces of XML, in the order first used.
type Pieces = Table<String>;

fn add(pieces: &mut Pieces, piece: String) -> usize {
    pieces.place(&piece, |_| piece.clone())
}

fn write_pieces(pieces: &Pieces, out: &mut String, name: &str) {
    out.s("<").s(name).attr("count", pieces.len()).s(">");
    for piece in pieces.values() {
        out.push_str(piece);
    }
    out.s("</").s(name).s(">");
}

pub(super) fn argb(color: &str) -> String {
    format!("FF{}", color.trim_start_matches('#').to_ascii_uppercase())
}

/// The font of a workbook that says nothing of its own.
pub(super) fn usual_font(workbook: &Workbook) -> (&str, f64) {
    (
        if workbook.font_name.is_empty() {
            "Calibri"
        } else {
            &workbook.font_name
        },
        if workbook.font_size > 0.0 {
            workbook.font_size
        } else {
            11.0
        },
    )
}

fn font(style: &Style, usual: (&str, f64)) -> Result<String, Error> {
    let mut out = String::from("<font>");
    if style.bold {
        out.push_str("<b/>");
    }
    if style.italic {
        out.push_str("<i/>");
    }
    if style.strike {
        out.push_str("<strike/>");
    }
    if style.underline {
        out.push_str("<u/>");
    }
    let size = if style.font_size > 0.0 {
        style.font_size
    } else {
        usual.1
    };
    out.s("<sz").attr("val", size).s("/>");
    if !style.font_color.is_empty() {
        out.s("<color").attr("rgb", argb(&style.font_color)).s("/>");
    }
    let name = if style.font_name.is_empty() {
        usual.0
    } else {
        &style.font_name
    };
    out.s("<name").attr("val", &xml(name)?).s("/></font>");
    Ok(out)
}

fn border(borders: &[Border; 4]) -> String {
    let mut out = String::from("<border>");
    for (side, edge) in ["left", "right", "top", "bottom"].iter().zip(borders) {
        if edge.line.is_empty() {
            out.s("<").v(side).s("/>");
        } else if edge.color.is_empty() {
            out.s("<").v(side).attr("style", &edge.line).s("/>");
        } else {
            out.s("<")
                .v(side)
                .attr("style", &edge.line)
                .s("><color")
                .attr("rgb", argb(&edge.color))
                .s("/></")
                .v(side)
                .s(">");
        }
    }
    out.push_str("<diagonal/></border>");
    out
}

/// What a rule changes about the cells it holds for.
fn differential(style: &Style, format: u32) -> Result<String, Error> {
    let mut out = String::from("<dxf>");
    let mut font = String::new();
    for (on, piece) in [
        (style.bold, "<b/>"),
        (style.italic, "<i/>"),
        (style.strike, "<strike/>"),
        (style.underline, "<u/>"),
    ] {
        if on {
            font.push_str(piece);
        }
    }
    if !style.font_color.is_empty() {
        font.s("<color").attr("rgb", argb(&style.font_color)).s("/>");
    }
    if !font.is_empty() {
        out.s("<font>").v(&font).s("</font>");
    }
    if !style.number_format.is_empty() {
        out.s("<numFmt")
            .attr("numFmtId", format)
            .attr("formatCode", &xml(&style.number_format)?)
            .s("/>");
    }
    if !style.fill_color.is_empty() {
        out.s("<fill><patternFill patternType=\"solid\"><fgColor")
            .attr("rgb", argb(&style.fill_color))
            .s("/><bgColor")
            .attr("rgb", argb(&style.fill_color))
            .s("/></patternFill></fill>");
    }
    if style.borders.iter().any(|b| !b.line.is_empty()) {
        out.push_str(&border(&style.borders).replace("<diagonal/>", ""));
    }
    out.push_str("</dxf>");
    Ok(out)
}

/// `rules` are the styles of the rules, which are numbered apart from the cells'.
fn styles_part(
    styles: &[Style],
    rules: &[Style],
    usual: (&str, f64),
) -> Result<String, Error> {
    let mut fonts = Pieces::default();
    let mut fills = Pieces::default();
    let mut borders = Pieces::default();
    let mut formats: Vec<(u32, String)> = Vec::new();
    let mut format_ids: Table<u32> = Table::default();
    for (id, code) in BUILTIN_FORMATS {
        format_ids.insert(code, id);
    }
    add(&mut fonts, font(&Style::default(), usual)?);
    add(
        &mut fills,
        "<fill><patternFill patternType=\"none\"/></fill>".to_owned(),
    );
    add(
        &mut fills,
        "<fill><patternFill patternType=\"gray125\"/></fill>".to_owned(),
    );
    add(&mut borders, border(&Default::default()));
    let mut xfs = String::new();
    let mut dxfs = String::new();
    for (at, style) in styles.iter().chain(rules).enumerate() {
        let format = match format_ids.get(&style.number_format) {
            Some(&id) => id,
            None => {
                let id = 164 + formats.len() as u32;
                format_ids.insert(&style.number_format, id);
                formats.push((id, xml(&style.number_format)?));
                id
            }
        };
        if at >= styles.len() {
            dxfs.push_str(&differential(style, format)?);
            continue;
        }
        let font_id = add(&mut fonts, font(style, usual)?);
        let fill_id = if style.fill_color.is_empty() {
            0
        } else {
            add(
                &mut fills,
                String::new()
                    .s("<fill><patternFill patternType=\"solid\"><fgColor")
                    .attr("rgb", argb(&style.fill_color))
                    .s("/><bgColor indexed=\"64\"/></patternFill></fill>")
                    .take(),
            )
        };
        let border_id = add(&mut borders, border(&style.borders));
        xfs.s("<xf")
            .attr("numFmtId", format)
            .attr("fontId", font_id)
            .attr("fillId", fill_id)
            .attr("borderId", border_id)
            .s(" xfId=\"0\"");
        for (applies, name) in [
            (format != 0, "applyNumberFormat"),
            (font_id != 0, "applyFont"),
            (fill_id != 0, "applyFill"),
            (border_id != 0, "applyBorder"),
        ] {
            if applies {
                xfs.s(" ").v(name).s("=\"1\"");
            }
        }
        if style.horizontal.is_empty()
            && style.vertical.is_empty()
            && !style.wrap
            && style.indent == 0
        {
            xfs.push_str("/>");
            continue;
        }
        xfs.push_str(" applyAlignment=\"1\"><alignment");
        if !style.horizontal.is_empty() {
            xfs.attr("horizontal", &style.horizontal);
        }
        if !style.vertical.is_empty() {
            xfs.attr("vertical", &style.vertical);
        }
        if style.wrap {
            xfs.push_str(" wrapText=\"1\"");
        }
        if style.indent > 0 {
            xfs.attr("indent", style.indent);
        }
        xfs.push_str("/></xf>");
    }
    let mut out = String::new()
        .v(HEAD)
        .s("<styleSheet")
        .attr("xmlns", MAIN)
        .s(">")
        .take();
    if !formats.is_empty() {
        out.s("<numFmts").attr("count", formats.len()).s(">");
        for (id, code) in &formats {
            out.s("<numFmt")
                .attr("numFmtId", id)
                .attr("formatCode", code)
                .s("/>");
        }
        out.push_str("</numFmts>");
    }
    write_pieces(&fonts, &mut out, "fonts");
    write_pieces(&fills, &mut out, "fills");
    write_pieces(&borders, &mut out, "borders");
    out.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
    out.s("<cellXfs")
        .attr("count", styles.len())
        .s(">")
        .v(&xfs)
        .s("</cellXfs>");
    out.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
    if !rules.is_empty() {
        out.s("<dxfs")
            .attr("count", rules.len())
            .s(">")
            .v(&dxfs)
            .s("</dxfs>");
    }
    out.push_str("</styleSheet>");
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
    /// The styles of the rules, in the order first used.
    rules: Vec<Style>,
    rule_places: Table<()>,
}

impl Writing<'_> {
    /// The place among the styles written of one of the workbook's.
    fn style(&mut self, style: u32) -> u32 {
        let found = self.workbook.styles.get(style as usize);
        self.styles.insert(found.cloned().unwrap_or_default())
    }

    fn cell(&mut self, out: &mut String, cell: &Cell, array: Option<Range>) -> Result<(), Error> {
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
        out.s("<c").attr("r", cell_name(cell.row, cell.column));
        if style != 0 {
            out.attr("s", style);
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
                ("s", Some(add(&mut self.strings, item).to_string()))
            }
        };
        if !kind.is_empty() {
            out.attr("t", kind);
        }
        if formula.is_none() && value.is_none() {
            out.push_str("/>");
            return Ok(());
        }
        out.push('>');
        if let Some(formula) = formula {
            out.s("<f");
            if let Some(range) = array {
                out.s(" t=\"array\"").attr("ref", range_name(&range));
            }
            out.s(">").v(&formula).s("</f>");
        }
        if let Some(value) = value {
            out.s("<v>").v(&value).s("</v>");
        }
        out.push_str("</c>");
        Ok(())
    }

    fn sheet(&mut self, sheet: &Sheet, active: bool) -> Result<String, Error> {
        let mut cells: Vec<&Cell> = sheet.cells.iter().collect();
        cells.cold_sort_by_key(|c| place(c.row, c.column));
        let mut out = String::new()
            .v(HEAD)
            .s("<worksheet")
            .attr("xmlns", MAIN)
            .attr("xmlns:r", RELATIONS)
            .s(">")
            .take();
        if !sheet.tab_color.is_empty() {
            out.s("<sheetPr><tabColor")
                .attr("rgb", argb(&sheet.tab_color))
                .s("/></sheetPr>");
        }
        out.push_str("<sheetViews><sheetView workbookViewId=\"0\"");
        if sheet.no_grid_lines {
            out.push_str(" showGridLines=\"0\"");
        }
        if active {
            out.push_str(" tabSelected=\"1\"");
        }
        let (rows, columns) = (sheet.frozen_rows, sheet.frozen_columns);
        if rows == 0 && columns == 0 {
            out.push_str("/></sheetViews>");
        } else {
            out.push_str("><pane");
            if columns > 0 {
                out.attr("xSplit", columns);
            }
            if rows > 0 {
                out.attr("ySplit", rows);
            }
            let pane = match (rows > 0, columns > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            out.attr("topLeftCell", cell_name(rows, columns))
                .attr("activePane", pane)
                .s(" state=\"frozen\"/><selection")
                .attr("pane", pane)
                .s("/></sheetView></sheetViews>");
        }
        let hidden = joined(sheet.hidden_rows.clone());
        // Rows hidden to the end of the sheet are the usual, and the rows above say otherwise.
        let tail = hidden
            .last()
            .filter(|s| s.last == MAX_ROWS - 1 && s.last - s.first > 1000)
            .map(|s| s.first);
        out.push_str("<sheetFormatPr");
        if sheet.usual_width > 0.0 {
            out.attr("defaultColWidth", sheet.usual_width);
        }
        if sheet.usual_height > 0.0 {
            out.attr("defaultRowHeight", sheet.usual_height)
                .s(" customHeight=\"1\"");
        } else {
            out.push_str(" defaultRowHeight=\"15\"");
        }
        if tail.is_some() {
            out.push_str(" zeroHeight=\"1\"");
        }
        out.push_str("/>");
        let columns = columns_of(sheet);
        if !columns.is_empty() {
            out.push_str("<cols>");
            for found in columns {
                out.s("<col")
                    .attr("min", found.first + 1)
                    .attr("max", found.last + 1);
                match found.width {
                    Some(width) => out.attr("width", width).s(" customWidth=\"1\""),
                    None if sheet.usual_width > 0.0 => out.attr("width", sheet.usual_width),
                    None => out.s(" width=\"9.140625\""),
                };
                if found.hidden {
                    out.push_str(" hidden=\"1\"");
                }
                if let Some(style) = found.style {
                    out.attr("style", self.style(style));
                }
                out.push_str("/>");
            }
            out.push_str("</cols>");
        }
        let arrays = array_starts(sheet);
        out.push_str("<sheetData>");
        let heights = by_number(sheet.row_heights.clone());
        let looks = tidied(sheet.row_looks.clone());
        let mut sized: Vec<u32> = heights.iter().map(|h| h.0).collect();
        let mut lines = 0u64;
        let spans = hidden
            .iter()
            .map(|s| (s.first, s.last))
            .filter(|s| Some(s.0) != tail)
            .chain(looks.iter().map(|l| (l.first, l.last)))
            .chain(tail.filter(|t| *t > 0).map(|t| (0, t - 1)));
        for (first, last) in spans {
            lines += u64::from(last - first) + 1;
            if lines > 2 * u64::from(MAX_ROWS) {
                return Err(Error::invalid("the hidden and styled rows are too many"));
            }
            sized.extend(first..=last);
        }
        for (row, start, end) in rows_to_write(&cells, sized) {
            out.s("<row").attr("r", &row + 1);
            if let Some(style) = look_at(&looks, row) {
                out.attr("s", self.style(style)).s(" customFormat=\"1\"");
            }
            if let Some(height) = numbered(&heights, row) {
                out.attr("ht", height).s(" customHeight=\"1\"");
            }
            if within(&hidden, row) {
                out.push_str(" hidden=\"1\"");
            }
            out.push('>');
            for cell in &cells[start..end] {
                self.cell(&mut out, cell, array_at(&arrays, cell))?;
            }
            out.push_str("</row>");
        }
        out.push_str("</sheetData>");
        if let Some(range) = &sheet.autofilter {
            out.s("<autoFilter").attr("ref", range_name(range)).s("/>");
        }
        if !sheet.merged.is_empty() {
            out.s("<mergeCells")
                .attr("count", sheet.merged.len())
                .s(">");
            for range in &sheet.merged {
                out.s("<mergeCell").attr("ref", range_name(range)).s("/>");
            }
            out.push_str("</mergeCells>");
        }
        let (workbook, rules, places) = (self.workbook, &mut self.rules, &mut self.rule_places);
        let mut dxf = |style: u32| {
            let found = workbook.styles.get(style as usize);
            let found = found.cloned().unwrap_or_default();
            places.place(&found.key(), |_| rules.push(found.clone()))
        };
        write_rules(sheet, &mut dxf, &mut out)?;
        out.push_str("<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>");
        if !sheet.notes.is_empty() {
            out.push_str("<legacyDrawing r:id=\"rId1\"/>");
        }
        out.push_str("</worksheet>");
        Ok(out)
    }
}

/// A sheet's name as a reference writes it, always quoted.
fn quoted_sheet(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

fn workbook_part(workbook: &Workbook) -> Result<String, Error> {
    let mut out = String::new()
        .v(HEAD)
        .s("<workbook")
        .attr("xmlns", MAIN)
        .attr("xmlns:r", RELATIONS)
        .s("><workbookPr")
        .take();
    if workbook.date_1904 {
        out.push_str(" date1904=\"1\"");
    }
    let active = active_sheet(workbook);
    out.s("/><bookViews><workbookView")
        .attr("activeTab", active)
        .s("/></bookViews><sheets>");
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        let n = at + 1;
        out.s("<sheet")
            .attr("name", &xml(&sheet.name)?)
            .attr("sheetId", n);
        match sheet.visibility.as_str() {
            "hidden" => out.push_str(" state=\"hidden\""),
            "very-hidden" => out.push_str(" state=\"veryHidden\""),
            _ => {}
        }
        out.s(" r:id=\"rId").v(n).s("\"/>");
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
            names
                .s("<definedName name=\"_xlnm._FilterDatabase\"")
                .attr("localSheetId", at)
                .s(" hidden=\"1\">")
                .v(&xml(&quoted_sheet(&sheet.name))?)
                .s("!$")
                .v(column_name(range.first_column))
                .s("$")
                .v(&range.first_row + 1)
                .s(":$")
                .v(column_name(range.last_column))
                .s("$")
                .v(&range.last_row + 1)
                .s("</definedName>");
        }
    }
    for name in &workbook.names {
        names.s("<definedName").attr("name", &xml(&name.name)?);
        if let Some(at) = index(&name.sheet) {
            names.attr("localSheetId", at);
        }
        names.s(">").v(&xml(&name.refers_to)?).s("</definedName>");
    }
    if !names.is_empty() {
        out.s("<definedNames>").v(&names).s("</definedNames>");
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
    let mut out = String::new().v(HEAD).s("<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">").take();
    for (element, value) in properties(workbook)? {
        if element.starts_with("dcterms:") {
            out.s("<")
                .v(element)
                .s(" xsi:type=\"dcterms:W3CDTF\">")
                .v(&value)
                .s("</")
                .v(element)
                .s(">");
        } else {
            out.s("<")
                .v(element)
                .s(">")
                .v(&value)
                .s("</")
                .v(element)
                .s(">");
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
        rules: Vec::new(),
        rule_places: Table::default(),
    };
    let active = active_sheet(workbook);
    let mut sheets = Vec::with_capacity(workbook.sheets.len());
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        sheets.push(writing.sheet(sheet, at == active)?);
    }
    let count = workbook.sheets.len();
    let shared = writing.strings.len() > 0;
    let kind = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let noted: Vec<usize> = (0..count)
        .filter(|&at| !workbook.sheets[at].notes.is_empty())
        .collect();
    let drawings = if noted.is_empty() {
        ""
    } else {
        "<Default Extension=\"vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/>"
    };
    let mut types = String::new().v(HEAD).s("<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>").s(drawings).s("<Override PartName=\"/xl/workbook.xml\" ContentType=\"").v(kind).s(".sheet.main+xml\"/>").take();
    let mut relations = String::new().v(HEAD).s("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">").take();
    for n in 1..=count {
        types
            .s("<Override PartName=\"/xl/worksheets/sheet")
            .v(n)
            .s(".xml\" ContentType=\"")
            .v(kind)
            .s(".worksheet+xml\"/>");
        relations
            .s("<Relationship Id=\"rId")
            .v(n)
            .s("\" Type=\"")
            .v(RELATIONS)
            .s("/worksheet\" Target=\"worksheets/sheet")
            .v(n)
            .s(".xml\"/>");
    }
    types
        .s("<Override PartName=\"/xl/styles.xml\" ContentType=\"")
        .v(kind)
        .s(".styles+xml\"/>");
    relations
        .s("<Relationship Id=\"rId")
        .v(&count + 1)
        .s("\" Type=\"")
        .v(RELATIONS)
        .s("/styles\" Target=\"styles.xml\"/>");
    if shared {
        types
            .s("<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"")
            .v(kind)
            .s(".sharedStrings+xml\"/>");
        relations
            .s("<Relationship Id=\"rId")
            .v(&count + 2)
            .s("\" Type=\"")
            .v(RELATIONS)
            .s("/sharedStrings\" Target=\"sharedStrings.xml\"/>");
    }
    for at in &noted {
        types
            .s("<Override PartName=\"/xl/comments")
            .v(at + 1)
            .s(".xml\" ContentType=\"")
            .v(kind)
            .s(".comments+xml\"/>");
    }
    types.push_str("<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>");
    relations.push_str("</Relationships>");
    let root = String::new().v(HEAD).s("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"").v(RELATIONS).s("/officeDocument\" Target=\"xl/workbook.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/><Relationship Id=\"rId3\" Type=\"").v(RELATIONS).s("/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>").take();
    let app = String::new().v(HEAD).s("<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Guion</Application></Properties>").take();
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
            styles_part(
                &writing.styles.styles,
                &writing.rules,
                usual_font(workbook),
            )?
            .into_bytes(),
        ),
    ];
    for (at, sheet) in sheets.into_iter().enumerate() {
        out.push((
            format!("xl/worksheets/sheet{}.xml", at + 1),
            sheet.into_bytes(),
        ));
    }
    let mut block = 1;
    for at in noted {
        let (comments, drawing) = write_notes(&workbook.sheets[at], &mut block)?;
        let n = at + 1;
        out.push((format!("xl/comments{n}.xml"), comments.into_bytes()));
        out.push((
            format!("xl/drawings/vmlDrawing{n}.vml"),
            drawing.into_bytes(),
        ));
        out.push((
            format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
            note_relations(n).into_bytes(),
        ));
    }
    if shared {
        let mut table = String::new()
            .v(HEAD)
            .s("<sst")
            .attr("xmlns", MAIN)
            .attr("count", writing.used)
            .attr("uniqueCount", writing.strings.len())
            .s(">")
            .take();
        for item in writing.strings.values() {
            table.push_str(item);
        }
        table.push_str("</sst>");
        out.push(("xl/sharedStrings.xml".to_owned(), table.into_bytes()));
    }
    Ok(out)
}
