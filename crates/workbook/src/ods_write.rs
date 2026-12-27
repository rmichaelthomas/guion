//! Writing `.ods`. As with `.xlsx`, the same workbook gives the same bytes.
//!
//! What OpenDocument has no place for: the very-hidden state is written as hidden, the `fill` and
//! `centerContinuous` alignments as left out, a formula's value is written only when the model
//! gives one, and a number format is written as the nearest data style (its first section, without
//! colours or conditions).

use guion_sort::ColdSort as _;

use super::dates::{self, Shows};
use super::extras::{columns_of, joined, look_at, tidied, within, Note};
use super::formula::to_open_formula;
use super::markup::Markup;
use super::ods_rules::write_rules;
use super::table::{by_number, numbered, rows_to_write, Table};
use super::xlsx_write::{active_sheet, properties, usual_font, with_date_format, xml};
use super::{
    array_at, array_starts, column_name, place, Border, Cell, CellValue, Error, Range, Sheet,
    Style, StyleSet, Workbook, MAX_COLUMNS, MAX_ROWS,
};
use std::fmt::Write as _;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const SPACES: &str = concat!(
    " xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"",
    " xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\"",
    " xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\"",
    " xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\"",
    " xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\"",
    " xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\"",
    " xmlns:number=\"urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0\"",
    " xmlns:of=\"urn:oasis:names:tc:opendocument:xmlns:of:1.2\"",
    " xmlns:ooo=\"http://openoffice.org/2004/office\"",
    " xmlns:config=\"urn:oasis:names:tc:opendocument:xmlns:config:1.0\"",
    " xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\"",
    " xmlns:dc=\"http://purl.org/dc/elements/1.1/\"",
    " xmlns:calcext=\"urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0\"",
    " office:version=\"1.3\""
);

fn characters_to_inches(width: f64) -> f64 {
    ((width * 7.0 + 5.0) / 96.0 * 10_000.0).round() / 10_000.0
}

/// A number format's first section as the elements of a data style, and the element that holds
/// them.
fn data_style(name: &str, format: &str) -> Result<String, Error> {
    let shows = dates::shows(format);
    let mut body = String::new();
    let section = format.split(';').next().unwrap_or("");
    let chars: Vec<char> = section.chars().collect();
    let mut at = 0;
    let mut literal = String::new();
    let mut after_hour = false;
    let percent = section.contains('%');
    let mut numbered = false;
    let flush = |body: &mut String, literal: &mut String| -> Result<(), Error> {
        if !literal.is_empty() {
            body.s("<number:text>")
                .v(&xml(literal)?)
                .s("</number:text>");
            literal.clear();
        }
        Ok(())
    };
    while at < chars.len() {
        let c = chars[at];
        let lower = c.to_ascii_lowercase();
        let run = chars[at..]
            .iter()
            .take_while(|n| n.to_ascii_lowercase() == lower)
            .count();
        match c {
            '"' => {
                let end = chars[at + 1..]
                    .iter()
                    .position(|&n| n == '"')
                    .map_or(chars.len(), |p| at + 1 + p);
                literal.extend(&chars[at + 1..end]);
                at = end + 1;
                continue;
            }
            '\\' => {
                literal.extend(chars.get(at + 1));
                at += 2;
                continue;
            }
            '_' => {
                literal.push(' ');
                at += 2;
                continue;
            }
            '*' => {
                at += 2;
                continue;
            }
            '[' => {
                let end = chars[at..]
                    .iter()
                    .position(|&n| n == ']')
                    .map_or(chars.len(), |p| at + p);
                let inner: String = chars[at + 1..end.min(chars.len())].iter().collect();
                if let Some(symbol) = inner.strip_prefix('$') {
                    literal.push_str(symbol.split('-').next().unwrap_or(""));
                }
                at = end + 1;
                continue;
            }
            '@' => {
                flush(&mut body, &mut literal)?;
                body.push_str("<number:text-content/>");
                at += 1;
                continue;
            }
            _ => {}
        }
        if shows == Shows::Number {
            if matches!(c, '0' | '#' | '?' | '.' | ',') && !numbered {
                flush(&mut body, &mut literal)?;
                let digits: String = chars[at..]
                    .iter()
                    .take_while(|n| matches!(n, '0' | '#' | '?' | '.' | ',' | 'E' | 'e' | '+'))
                    .collect();
                let (mantissa, exponent) = match digits.split_once(['E', 'e']) {
                    Some((m, e)) => (m, Some(e.matches('0').count().max(1))),
                    None => (digits.as_str(), None),
                };
                let (whole, decimals) = mantissa.split_once('.').unwrap_or((mantissa, ""));
                let least = whole.matches('0').count();
                let places = decimals.matches(['0', '#', '?']).count();
                let element = if exponent.is_some() {
                    "number:scientific-number"
                } else {
                    "number:number"
                };
                body.s("<")
                    .v(element)
                    .attr("number:decimal-places", places)
                    .attr("number:min-decimal-places", decimals.matches('0').count())
                    .attr("number:min-integer-digits", least);
                if whole.contains(',') {
                    body.push_str(" number:grouping=\"true\"");
                }
                if let Some(exponent) = exponent {
                    body.attr("number:min-exponent-digits", exponent);
                }
                body.push_str("/>");
                numbered = true;
                at += digits.chars().count();
                continue;
            }
            literal.push(c);
            at += 1;
            continue;
        }
        let long = |needed: usize| {
            if run >= needed {
                " number:style=\"long\""
            } else {
                ""
            }
        };
        let rest: String = chars[at..]
            .iter()
            .take(5)
            .collect::<String>()
            .to_ascii_uppercase();
        if rest.starts_with("AM/PM") || rest.starts_with("A/P") {
            flush(&mut body, &mut literal)?;
            body.push_str("<number:am-pm/>");
            at += if rest.starts_with("AM/PM") { 5 } else { 3 };
            continue;
        }
        let element = match lower {
            'y' => Some(String::new().s("<number:year").v(long(3)).s("/>").take()),
            'd' if run >= 3 => Some(
                String::new()
                    .s("<number:day-of-week")
                    .v(long(4))
                    .s("/>")
                    .take(),
            ),
            'd' => Some(String::new().s("<number:day").v(long(2)).s("/>").take()),
            'h' => {
                after_hour = true;
                Some(String::new().s("<number:hours").v(long(2)).s("/>").take())
            }
            's' => Some(String::new().s("<number:seconds").v(long(2)).s("/>").take()),
            'm' => {
                let before_second = chars[at + run..]
                    .iter()
                    .find(|n| n.is_ascii_alphabetic())
                    .is_some_and(|n| n.eq_ignore_ascii_case(&'s'));
                if run < 3 && (after_hour || before_second) {
                    after_hour = false;
                    Some(String::new().s("<number:minutes").v(long(2)).s("/>").take())
                } else if run >= 3 {
                    Some(
                        String::new()
                            .s("<number:month number:textual=\"true\"")
                            .v(long(4))
                            .s("/>")
                            .take(),
                    )
                } else {
                    Some(String::new().s("<number:month").v(long(2)).s("/>").take())
                }
            }
            _ => None,
        };
        match element {
            Some(element) => {
                flush(&mut body, &mut literal)?;
                body.push_str(&element);
                at += run;
                // Fractions of a second: `ss.000`.
                if lower == 's' && chars.get(at) == Some(&'.') {
                    let places = chars[at + 1..].iter().take_while(|&&n| n == '0').count();
                    if places > 0 {
                        body.pop();
                        body.pop();
                        body.attr("number:decimal-places", places).s("/>");
                        at += places + 1;
                    }
                }
            }
            None => {
                literal.push(c);
                at += 1;
            }
        }
    }
    flush(&mut body, &mut literal)?;
    let element = match shows {
        Shows::Date | Shows::DateTime => "number:date-style",
        Shows::Time => "number:time-style",
        Shows::Number if format == "@" => "number:text-style",
        Shows::Number if percent => "number:percentage-style",
        Shows::Number => "number:number-style",
    };
    Ok(String::new()
        .s("<")
        .v(element)
        .attr("style:name", name)
        .s(">")
        .v(&body)
        .s("</")
        .v(element)
        .s(">")
        .take())
}

fn border_value(border: &Border) -> String {
    let (width, kind) = match border.line.as_str() {
        "hair" => ("0.06pt", "solid"),
        "medium" => ("1.75pt", "solid"),
        "thick" => ("2.5pt", "solid"),
        "double" => ("1.76pt", "double"),
        "dashed" => ("0.75pt", "dashed"),
        "mediumDashed" => ("1.75pt", "dashed"),
        "dotted" => ("0.75pt", "dotted"),
        "dashDot" | "mediumDashDot" | "slantDashDot" => ("0.75pt", "dash-dot"),
        "dashDotDot" | "mediumDashDotDot" => ("0.75pt", "dash-dot-dot"),
        _ => ("0.75pt", "solid"),
    };
    let color = if border.color.is_empty() {
        "#000000"
    } else {
        &border.color
    };
    format!("{width} {kind} {color}")
}

fn cell_style(name: &str, style: &Style, data: Option<&str>) -> Result<String, Error> {
    let mut out = String::new()
        .s("<style:style")
        .attr("style:name", name)
        .s(" style:family=\"table-cell\" style:parent-style-name=\"Default\"")
        .take();
    if let Some(data) = data {
        out.attr("style:data-style-name", data);
    }
    out.push('>');
    let mut cell = String::new();
    if !style.fill_color.is_empty() {
        cell.attr("fo:background-color", &style.fill_color);
    }
    if style.wrap {
        cell.push_str(" fo:wrap-option=\"wrap\"");
    }
    match style.vertical.as_str() {
        "top" => cell.push_str(" style:vertical-align=\"top\""),
        "center" => cell.push_str(" style:vertical-align=\"middle\""),
        _ => {}
    }
    for (side, border) in ["left", "right", "top", "bottom"]
        .iter()
        .zip(&style.borders)
    {
        if !border.line.is_empty() {
            cell.s(" fo:border-")
                .v(side)
                .s("=\"")
                .v(border_value(border))
                .s("\"");
            if border.line == "double" {
                // The inner line, the gap and the outer line, which a double line needs.
                cell.s(" style:border-line-width-")
                    .v(side)
                    .s("=\"0.0071in 0.0102in 0.0071in\"");
            }
        }
    }
    let align = match style.horizontal.as_str() {
        "left" => Some("start"),
        "center" => Some("center"),
        "right" => Some("end"),
        "justify" => Some("justify"),
        _ => None,
    };
    if align.is_some() {
        cell.push_str(" style:text-align-source=\"fix\"");
    }
    if !cell.is_empty() {
        out.s("<style:table-cell-properties").v(&cell).s("/>");
    }
    if align.is_some() || style.indent > 0 {
        out.push_str("<style:paragraph-properties");
        if let Some(align) = align {
            out.attr("fo:text-align", align);
        }
        if style.indent > 0 {
            out.s(" fo:margin-left=\"")
                .v(f64::from(style.indent) * 7.5)
                .s("pt\"");
        }
        out.push_str("/>");
    }
    let mut text = String::new();
    if style.bold {
        // Each of the three kinds of script has its own.
        text.push_str(" fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"");
    }
    if style.italic {
        text.push_str(" fo:font-style=\"italic\" style:font-style-asian=\"italic\" style:font-style-complex=\"italic\"");
    }
    if style.strike {
        text.push_str(
            " style:text-line-through-style=\"solid\" style:text-line-through-type=\"single\"",
        );
    }
    if style.underline {
        text.push_str(" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"");
    }
    if !style.font_name.is_empty() {
        let name = xml(&style.font_name)?;
        text.attr("style:font-name", &name)
            .attr("style:font-name-asian", &name)
            .attr("style:font-name-complex", &name);
    }
    if style.font_size > 0.0 {
        let size = style.font_size;
        text.s(" fo:font-size=\"")
            .v(size)
            .s("pt\" style:font-size-asian=\"")
            .v(size)
            .s("pt\" style:font-size-complex=\"")
            .v(size)
            .s("pt\"");
    }
    if !style.font_color.is_empty() {
        text.attr("fo:color", &style.font_color);
    }
    if !text.is_empty() {
        out.s("<style:text-properties").v(&text).s("/>");
    }
    out.push_str("</style:style>");
    Ok(out)
}

/// The paragraphs of a cell's text, with the spaces, tabs and line breaks XML would fold.
fn paragraphs(out: &mut String, text: &str) -> Result<(), Error> {
    for line in text.split('\n') {
        out.push_str("<text:p>");
        let mut chars = line.chars().peekable();
        let mut plain = String::new();
        let mut first = true;
        while let Some(c) = chars.next() {
            if c == ' ' {
                let mut count = 1usize;
                while chars.peek() == Some(&' ') {
                    chars.next();
                    count += 1;
                }
                let keep = usize::from(!first && chars.peek().is_some());
                out.push_str(&xml(&plain)?);
                plain.clear();
                if keep == 1 {
                    out.push(' ');
                }
                if count > keep {
                    out.s("<text:s").attr("text:c", count - keep).s("/>");
                }
            } else if c == '\t' {
                out.push_str(&xml(&plain)?);
                plain.clear();
                out.push_str("<text:tab/>");
            } else if c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}') {
                plain.push(c);
            } else {
                return Err(Error::invalid(
                    "an .ods cell cannot hold a control character other than a tab or newline",
                ));
            }
            first = false;
        }
        out.push_str(&xml(&plain)?);
        out.push_str("</text:p>");
    }
    Ok(())
}

/// Stands for the number format of a flag, which LibreOffice needs to show a flag as one.
const FLAG: &str = "\u{1}";

struct Writing<'a> {
    workbook: &'a Workbook,
    styles: StyleSet,
    /// The styles of the rules, in the order first used.
    rules: Vec<Style>,
    rule_places: Table<()>,
}

/// What a row says of itself, and the style of its cells that say nothing.
#[derive(Clone, Default, PartialEq)]
struct Line {
    height: Option<f64>,
    hidden: bool,
    style: u32,
}

impl Writing<'_> {
    /// The place among the styles written of one of the workbook's.
    fn style(&mut self, style: u32) -> u32 {
        let found = self.workbook.styles.get(style as usize);
        self.styles.insert(found.cloned().unwrap_or_default())
    }

    fn style_of(&mut self, cell: &Cell) -> Result<u32, Error> {
        let plain = Style::default();
        let style = self
            .workbook
            .styles
            .get(cell.style as usize)
            .unwrap_or(&plain);
        Ok(match &cell.value {
            CellValue::Date(text) => {
                let (_, kind) = dates::calendar(text)
                    .ok_or_else(|| Error::invalid("a date cell does not hold a date"))?;
                let style = with_date_format(kind, style)?;
                self.styles.insert(style)
            }
            CellValue::Bool(_) => {
                let mut style = style.clone();
                style.number_format = FLAG.to_owned();
                self.styles.insert(style)
            }
            _ => self.styles.insert(style.clone()),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn cell(
        &mut self,
        out: &mut String,
        cell: Option<&Cell>,
        span: Option<&Range>,
        covered: bool,
        array: Option<Range>,
        note: Option<&Note>,
        look: u32,
    ) -> Result<(), Error> {
        let element = if covered {
            "table:covered-table-cell"
        } else {
            "table:table-cell"
        };
        out.s("<").v(element);
        if let Some(range) = span {
            out.attr(
                "table:number-columns-spanned",
                range.last_column - range.first_column + 1,
            )
            .attr(
                "table:number-rows-spanned",
                range.last_row - range.first_row + 1,
            );
        }
        let Some(cell) = cell else {
            if look != 0 {
                out.s(" table:style-name=\"ce").v(look).s("\"");
            }
            if note.is_none() {
                out.push_str("/>");
                return Ok(());
            }
            out.push('>');
            annotation(out, note)?;
            out.s("</").v(element).s(">");
            return Ok(());
        };
        let style = self.style_of(cell)?;
        if style != 0 {
            out.s(" table:style-name=\"ce").v(style).s("\"");
        }
        if !cell.formula.is_empty() {
            out.attr("table:formula", &xml(&to_open_formula(&cell.formula))?);
            if let Some(range) = array {
                out.attr(
                    "table:number-matrix-columns-spanned",
                    range.last_column - range.first_column + 1,
                )
                .attr(
                    "table:number-matrix-rows-spanned",
                    range.last_row - range.first_row + 1,
                );
            }
        }
        let mut shown = None;
        match &cell.value {
            CellValue::Empty => {}
            CellValue::Number(n) => {
                out.s(" office:value-type=\"float\"")
                    .attr("office:value", n);
                shown = Some(n.to_string());
            }
            CellValue::Bool(b) => {
                out.s(" office:value-type=\"boolean\"")
                    .attr("office:boolean-value", b)
                    .s(" calcext:value-type=\"boolean\"");
                shown = Some(if *b { "TRUE" } else { "FALSE" }.to_owned());
            }
            CellValue::Text(text) => {
                out.push_str(" office:value-type=\"string\"");
                shown = Some(text.to_string());
            }
            CellValue::Error(code) => {
                out.push_str(" office:value-type=\"string\" calcext:value-type=\"error\"");
                shown = Some(code.clone());
            }
            CellValue::Date(text) => {
                let (said, kind) = dates::calendar(text)
                    .ok_or_else(|| Error::invalid("a date cell does not hold a date"))?;
                if kind == Shows::Time {
                    let millis = dates::serial_of(&said, false)
                        .map_or(0, |(serial, _)| (serial * 86_400_000.0).round() as u64);
                    let _ = write!(
                        out,
                        " office:value-type=\"time\" office:time-value=\"PT{:02}H{:02}M{:02}.{:03}S\"",
                        millis / 3_600_000,
                        millis / 60_000 % 60,
                        millis / 1000 % 60,
                        millis % 1000
                    );
                } else {
                    out.s(" office:value-type=\"date\"")
                        .attr("office:date-value", &said);
                }
                shown = Some(text.clone());
            }
        }
        match shown {
            None if note.is_some() => {
                out.push('>');
                annotation(out, note)?;
                out.s("</").v(element).s(">");
            }
            Some(text) => {
                out.push('>');
                annotation(out, note)?;
                paragraphs(out, &text)?;
                out.s("</").v(element).s(">");
            }
            None => out.push_str("/>"),
        }
        Ok(())
    }

    /// The cells of one row, with the gaps and the merged ranges that cross it.
    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        out: &mut String,
        row: u32,
        cells: &[&Cell],
        merged: &[&Range],
        arrays: &[(u64, Range)],
        notes: &[&Note],
        look: u32,
    ) -> Result<(), Error> {
        // Columns that must be written out one by one: cells, and everything a range covers. A
        // column is held with the order it was named in, so that a later word on it wins.
        let mut columns: Vec<(u32, Option<&Cell>, Option<&Range>, bool)> = cells
            .iter()
            .map(|c| (c.column, Some(*c), None, false))
            .collect();
        for range in merged {
            for column in range.first_column..=range.last_column {
                let first = row == range.first_row && column == range.first_column;
                columns.push((column, None, first.then_some(*range), !first));
            }
        }
        columns.extend(notes.iter().map(|n| (n.column, None, None, false)));
        columns.cold_sort_by_key(|c| c.0);
        let mut kept = 0;
        for at in 0..columns.len() {
            let found = columns[at];
            if kept > 0 && columns[kept - 1].0 == found.0 {
                let held = &mut columns[kept - 1];
                held.2 = found.2.or(held.2);
                held.3 |= found.3;
            } else {
                columns[kept] = found;
                kept += 1;
            }
        }
        columns.truncate(kept);
        let gap = |out: &mut String, count: u32| {
            out.push_str("<table:table-cell");
            if look != 0 {
                out.s(" table:style-name=\"ce").v(look).s("\"");
            }
            out.attr("table:number-columns-repeated", count).s("/>");
        };
        let mut next = 0;
        for (column, cell, span, covered) in columns {
            if column > next {
                gap(out, column - next);
            }
            let array = cell.and_then(|c| array_at(arrays, c));
            let note = notes.iter().find(|n| n.column == column).copied();
            self.cell(out, cell, span, covered, array, note, look)?;
            next = column + 1;
        }
        if look != 0 && next < MAX_COLUMNS {
            gap(out, MAX_COLUMNS - next);
            next = MAX_COLUMNS;
        }
        if next == 0 {
            out.push_str("<table:table-cell/>");
        }
        Ok(())
    }

    fn sheet(
        &mut self,
        out: &mut String,
        sheet: &Sheet,
        automatic: &mut Automatic,
    ) -> Result<(), Error> {
        let hidden = !matches!(sheet.visibility.as_str(), "" | "visible");
        out.s("<table:table")
            .attr("table:name", &xml(&sheet.name)?)
            .attr(
                "table:style-name",
                automatic.table(hidden, &sheet.tab_color),
            )
            .s(">");
        let mut next = 0;
        let usual = (sheet.usual_width > 0.0).then_some(sheet.usual_width);
        let gap = |out: &mut String, automatic: &mut Automatic, count: u32| {
            out.push_str("<table:table-column");
            if let Some(width) = usual {
                out.attr("table:style-name", automatic.column(width));
            }
            out.attr("table:number-columns-repeated", count).s("/>");
        };
        for found in columns_of(sheet) {
            if found.first > next {
                gap(out, automatic, found.first - next);
            }
            out.push_str("<table:table-column");
            if let Some(width) = found.width.or(usual) {
                out.attr("table:style-name", automatic.column(width));
            }
            if found.last > found.first {
                out.attr(
                    "table:number-columns-repeated",
                    found.last - found.first + 1,
                );
            }
            if found.hidden {
                out.push_str(" table:visibility=\"collapse\"");
            }
            if let Some(style) = found.style {
                out.s(" table:default-cell-style-name=\"ce")
                    .v(self.style(style))
                    .s("\"");
            }
            out.push_str("/>");
            next = found.last + 1;
        }
        if usual.is_some() && next < MAX_COLUMNS {
            gap(out, automatic, MAX_COLUMNS - next);
        } else if next == 0 {
            out.push_str("<table:table-column/>");
        }

        let heights = by_number(sheet.row_heights.clone());
        let mut cells: Vec<&Cell> = sheet.cells.iter().collect();
        cells.cold_sort_by_key(|c| place(c.row, c.column));
        let mut merged: Vec<&Range> = sheet
            .merged
            .iter()
            .filter(|r| r.first_row != r.last_row || r.first_column != r.last_column)
            .collect();
        merged.cold_sort_by_key(|r| r.first_row);
        // Every row a merged range covers is written out.
        let mut covered_cells = 0u64;
        let mut others: Vec<u32> = heights.iter().map(|h| h.0).collect();
        for range in &merged {
            let area = u64::from(range.last_row - range.first_row + 1)
                * u64::from(range.last_column - range.first_column + 1);
            covered_cells = covered_cells.saturating_add(area);
            if covered_cells > 2_000_000 {
                return Err(Error::invalid(
                    "the merged ranges cover too many cells for an .ods file",
                ));
            }
            others.extend(range.first_row..=range.last_row);
        }
        let arrays = array_starts(sheet);
        let mut notes: Vec<&Note> = sheet.notes.iter().collect();
        notes.cold_sort_by_key(|n| place(n.row, n.column));
        others.extend(notes.iter().map(|n| n.row));
        let hidden = joined(sheet.hidden_rows.clone());
        let looks = tidied(sheet.row_looks.clone());
        // Where what a row says of itself changes.
        let mut turns: Vec<u32> = vec![0, MAX_ROWS];
        turns.extend(hidden.iter().flat_map(|s| [s.first, s.last + 1]));
        turns.extend(looks.iter().flat_map(|l| [l.first, l.last + 1]));
        turns.cold_sort_unstable();
        turns.dedup();
        let mut lines: Vec<Line> = Vec::with_capacity(turns.len());
        for &row in &turns {
            let look = look_at(&looks, row).map_or(0, |style| self.style(style));
            lines.push(Line {
                height: (sheet.usual_height > 0.0).then_some(sheet.usual_height),
                hidden: within(&hidden, row),
                style: look,
            });
        }
        let line = |row: u32| &lines[turns.partition_point(|t| *t <= row) - 1];
        // The rows from one to another that hold nothing, as many together as are alike.
        let blank = |out: &mut String, automatic: &mut Automatic, from: u32, to: u32| {
            let mut from = from;
            while from < to {
                let at = turns.partition_point(|t| *t <= from);
                let end = turns.get(at).copied().unwrap_or(to).min(to);
                out.push_str("<table:table-row");
                line(from).attributes(out, automatic);
                out.attr("table:number-rows-repeated", end - from)
                    .s("><table:table-cell");
                if line(from).style != 0 {
                    out.s(" table:style-name=\"ce")
                        .v(line(from).style)
                        .s("\"")
                        .attr("table:number-columns-repeated", MAX_COLUMNS);
                }
                out.push_str("/></table:table-row>");
                from = end;
            }
        };
        let mut next = 0;
        let mut open: Vec<&Range> = Vec::new();
        let mut taken = 0;
        let mut noted = 0;
        for (row, start, end) in rows_to_write(&cells, others) {
            blank(out, automatic, next, row);
            out.push_str("<table:table-row");
            let mut said = line(row).clone();
            said.height = numbered(&heights, row).or(said.height);
            said.attributes(out, automatic);
            out.push('>');
            while taken < merged.len() && merged[taken].first_row <= row {
                open.push(merged[taken]);
                taken += 1;
            }
            open.retain(|r| r.last_row >= row);
            let first = noted;
            while noted < notes.len() && notes[noted].row == row {
                noted += 1;
            }
            let own = &notes[first..noted];
            self.row(
                out,
                row,
                &cells[start..end],
                &open,
                &arrays,
                own,
                said.style,
            )?;
            out.push_str("</table:table-row>");
            next = row + 1;
        }
        let last = if sheet.usual_height > 0.0 {
            MAX_ROWS
        } else {
            let ends = hidden.iter().map(|s| s.last + 1);
            ends.chain(looks.iter().map(|l| l.last + 1))
                .max()
                .unwrap_or(0)
        };
        if last > next {
            blank(out, automatic, next, last);
            next = last;
        }
        if next == 0 {
            out.push_str("<table:table-row><table:table-cell/></table:table-row>");
        }
        let (workbook, rules, places) = (self.workbook, &mut self.rules, &mut self.rule_places);
        let mut named = |style: u32| {
            let found = workbook.styles.get(style as usize);
            let found = found.cloned().unwrap_or_default();
            let at = places.place(&found.key(), |_| rules.push(found.clone()));
            format!("Rule{}", at + 1)
        };
        write_rules(sheet, &mut named, out)?;
        out.push_str("</table:table>");
        Ok(())
    }
}

impl Line {
    fn attributes(&self, out: &mut String, automatic: &mut Automatic) {
        if let Some(height) = self.height {
            out.attr("table:style-name", automatic.row(height));
        }
        if self.hidden {
            out.push_str(" table:visibility=\"collapse\"");
        }
    }
}

fn annotation(out: &mut String, note: Option<&Note>) -> Result<(), Error> {
    let Some(note) = note else {
        return Ok(());
    };
    out.push_str("<office:annotation>");
    if !note.author.is_empty() {
        out.s("<dc:creator>")
            .v(&xml(&note.author)?)
            .s("</dc:creator>");
    }
    paragraphs(out, &note.text)?;
    out.push_str("</office:annotation>");
    Ok(())
}

/// The table, column and row styles a sheet needs.
#[derive(Default)]
struct Automatic {
    text: String,
    columns: Table<String>,
    rows: Table<String>,
    tables: Table<String>,
}

impl Automatic {
    fn table(&mut self, hidden: bool, color: &str) -> String {
        let usual = if hidden { "taH" } else { "ta" };
        if color.is_empty() {
            return usual.to_owned();
        }
        let at = self.tables.place(&format!("{usual}{color}"), |at| {
            let name = format!("{usual}{at}");
            self.text
                .s("<style:style")
                .attr("style:name", &name)
                .s(" style:family=\"table\"><style:table-properties")
                .attr("table:display", !hidden)
                .attr("table:tab-color", color)
                .s("/></style:style>");
            name
        });
        self.tables.values()[at].clone()
    }

    fn column(&mut self, width: f64) -> String {
        let at = self.columns.place(&width.to_bits().to_string(), |at| {
            let name = String::new().s("co").v(at).take();
            self.text
                .s("<style:style")
                .attr("style:name", &name)
                .s(" style:family=\"table-column\"><style:table-column-properties style:column-width=\"")
                .v(characters_to_inches(width))
                .s("in\"/></style:style>");
            name
        });
        self.columns.values()[at].clone()
    }

    fn row(&mut self, height: f64) -> String {
        let at = self.rows.place(&height.to_bits().to_string(), |at| {
            let name = String::new().s("ro").v(at).take();
            self.text
                .s("<style:style")
                .attr("style:name", &name)
                .s(" style:family=\"table-row\"><style:table-row-properties style:row-height=\"")
                .v(height)
                .s("pt\" style:use-optimal-row-height=\"false\"/></style:style>");
            name
        });
        self.rows.values()[at].clone()
    }
}

/// A defined name: a range when it is one, otherwise an expression.
fn named(out: &mut String, name: &str, refers_to: &str, base: &str) -> Result<(), Error> {
    let open = to_open_formula(refers_to);
    let body = open.strip_prefix("of:=").unwrap_or(&open);
    let base = format!("$'{}'.$A$1", base.replace('\'', "''"));
    let one_reference =
        body.starts_with("[$") && body.ends_with(']') && body.matches('[').count() == 1;
    if one_reference {
        out.s("<table:named-range")
            .attr("table:name", &xml(name)?)
            .attr("table:base-cell-address", &xml(&base)?)
            .attr("table:cell-range-address", &xml(&body[1..body.len() - 1])?)
            .s("/>");
    } else {
        out.s("<table:named-expression")
            .attr("table:name", &xml(name)?)
            .attr("table:base-cell-address", &xml(&base)?)
            .attr("table:expression", &xml(&open)?)
            .s("/>");
    }
    Ok(())
}

fn settings(workbook: &Workbook) -> Result<String, Error> {
    let active = &workbook.sheets[active_sheet(workbook)].name;
    let mut out = String::new().v(HEAD).s("<office:document-settings").v(SPACES).s("><office:settings><config:config-item-set config:name=\"ooo:view-settings\"><config:config-item-map-indexed config:name=\"Views\"><config:config-item-map-entry><config:config-item config:name=\"ViewId\" config:type=\"string\">view1</config:config-item><config:config-item-map-named config:name=\"Tables\">").take();
    for sheet in &workbook.sheets {
        out.s("<config:config-item-map-entry")
            .attr("config:name", &xml(&sheet.name)?)
            .s(">");
        let mut item = |name: &str, kind: &str, value: u32| {
            out.s("<config:config-item")
                .attr("config:name", name)
                .attr("config:type", kind)
                .s(">")
                .v(value)
                .s("</config:config-item>");
        };
        let (rows, columns) = (sheet.frozen_rows, sheet.frozen_columns);
        item(
            "HorizontalSplitMode",
            "short",
            if columns > 0 { 2 } else { 0 },
        );
        item("VerticalSplitMode", "short", if rows > 0 { 2 } else { 0 });
        item("HorizontalSplitPosition", "int", columns);
        item("VerticalSplitPosition", "int", rows);
        item("PositionRight", "int", columns);
        item("PositionBottom", "int", rows);
        item("PositionLeft", "int", 0);
        item("PositionTop", "int", 0);
        if rows > 0 || columns > 0 {
            // The pane that scrolls: bottom right, bottom left or top right.
            let pane = match (rows > 0, columns > 0) {
                (true, true) => 3,
                (true, false) => 2,
                _ => 1,
            };
            item("ActiveSplitRange", "short", pane);
        }
        if sheet.no_grid_lines {
            out.push_str("<config:config-item config:name=\"ShowGrid\" config:type=\"boolean\">false</config:config-item>");
        }
        out.push_str("</config:config-item-map-entry>");
    }
    out.s("</config:config-item-map-named><config:config-item config:name=\"ActiveTable\" config:type=\"string\">").v(&xml(active)?).s("</config:config-item></config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set></office:settings></office:document-settings>");
    Ok(out)
}

fn meta(workbook: &Workbook) -> Result<String, Error> {
    let mut out = String::new()
        .v(HEAD)
        .s("<office:document-meta")
        .v(SPACES)
        .s("><office:meta><meta:generator>Guion</meta:generator>")
        .take();
    for (element, value) in properties(workbook)? {
        let element = match element {
            "dc:creator" => "meta:initial-creator",
            "cp:keywords" => "meta:keyword",
            "cp:lastModifiedBy" => "dc:creator",
            "dcterms:created" => "meta:creation-date",
            "dcterms:modified" => "dc:date",
            other => other,
        };
        out.s("<")
            .v(element)
            .s(">")
            .v(&value)
            .s("</")
            .v(element)
            .s(">");
    }
    out.push_str("</office:meta></office:document-meta>");
    Ok(out)
}

pub(super) fn write(workbook: &Workbook) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut writing = Writing {
        workbook,
        styles: StyleSet::new(),
        rules: Vec::new(),
        rule_places: Table::default(),
    };
    let mut automatic = Automatic::default();
    let mut tables = String::new();
    let mut filters = String::new();
    for (at, sheet) in workbook.sheets.iter().enumerate() {
        let started = tables.len();
        writing.sheet(&mut tables, sheet, &mut automatic)?;
        // A sheet's own names go inside its table.
        let mut own = String::new();
        for name in &workbook.names {
            if name.sheet.to_lowercase() == sheet.name.to_lowercase() {
                named(&mut own, &name.name, &name.refers_to, &sheet.name)?;
            }
        }
        if !own.is_empty() {
            // They come before the sheet's rules.
            let end = tables[started..]
                .find("<calcext:conditional-formats>")
                .map_or(tables.len() - "</table:table>".len(), |at| started + at);
            let rest = tables.split_off(end);
            tables
                .s("<table:named-expressions>")
                .v(&own)
                .s("</table:named-expressions>")
                .s(&rest);
        }
        if let Some(range) = &sheet.autofilter {
            debug_assert!(range.last_row < MAX_ROWS && range.last_column < MAX_COLUMNS);
            filters
                .s("<table:database-range table:name=\"__Anonymous_Sheet_DB__")
                .v(at)
                .s("\"")
                .attr(
                    "table:target-range-address",
                    &xml(&format!(
                        "'{}'.{}{}:'{}'.{}{}",
                        sheet.name.replace('\'', "''"),
                        column_name(range.first_column),
                        range.first_row + 1,
                        sheet.name.replace('\'', "''"),
                        column_name(range.last_column),
                        range.last_row + 1
                    ))?,
                )
                .s(" table:display-filter-buttons=\"true\"/>");
        }
    }

    // The rules' styles have names of their own, which only `styles.xml` can hold.
    let mut rules = String::new();
    for (at, style) in writing.rules.iter().enumerate() {
        let format = format!("rf{at}");
        let data = !style.number_format.is_empty();
        if data {
            rules.push_str(&data_style(&format, &style.number_format)?);
        }
        let name = format!("Rule{}", at + 1);
        rules.push_str(&cell_style(&name, style, data.then_some(format.as_str()))?);
    }
    let usual = usual_font(workbook);

    let mut styles = String::new();
    let mut formats: Table<String> = Table::default();
    let used = std::mem::take(&mut writing.styles.styles);
    for (at, style) in used.iter().enumerate().skip(1) {
        let data = if style.number_format.is_empty() {
            None
        } else {
            let made = formats.len();
            let name = match formats.get(style.number_format.as_str()) {
                Some(name) => name.clone(),
                None => {
                    let name = format!("nf{made}");
                    if style.number_format == FLAG {
                        styles
                            .s("<number:boolean-style")
                            .attr("style:name", &name)
                            .s("><number:boolean/></number:boolean-style>");
                    } else {
                        styles.push_str(&data_style(&name, &style.number_format)?);
                    }
                    formats.insert(&style.number_format, name.clone());
                    name
                }
            };
            Some(name)
        };
        styles.push_str(&cell_style(&format!("ce{at}"), style, data.as_deref())?);
    }

    // The default is what a spreadsheet file without a word about fonts is shown in.
    let mut faces = vec![usual.0];
    faces.extend(
        used.iter()
            .chain(&writing.rules)
            .map(|s| s.font_name.as_str())
            .filter(|n| !n.is_empty()),
    );
    faces.cold_sort_unstable();
    faces.dedup();
    let mut declared = String::from("<office:font-face-decls>");
    for name in faces {
        declared
            .s("<style:font-face")
            .attr("style:name", &xml(name)?)
            .s(" svg:font-family=\"&apos;")
            .v(&xml(name)?)
            .s("&apos;\"/>");
    }
    declared.push_str("</office:font-face-decls>");

    let mut content = String::new()
        .v(HEAD)
        .s("<office:document-content")
        .v(SPACES)
        .s(">")
        .v(&declared)
        .s("<office:automatic-styles>")
        .take();
    content.push_str(&automatic.text);
    content.push_str("<style:style style:name=\"ta\" style:family=\"table\"><style:table-properties table:display=\"true\"/></style:style><style:style style:name=\"taH\" style:family=\"table\"><style:table-properties table:display=\"false\"/></style:style>");
    content.push_str(&styles);
    content.push_str("</office:automatic-styles><office:body><office:spreadsheet>");
    if workbook.date_1904 {
        content.push_str("<table:calculation-settings><table:null-date table:date-value=\"1904-01-01\"/></table:calculation-settings>");
    }
    content.push_str(&tables);
    let mut global = String::new();
    for name in &workbook.names {
        if name.sheet.is_empty() {
            named(
                &mut global,
                &name.name,
                &name.refers_to,
                &workbook.sheets[0].name,
            )?;
        }
    }
    if !global.is_empty() {
        content
            .s("<table:named-expressions>")
            .v(&global)
            .s("</table:named-expressions>");
    }
    if !filters.is_empty() {
        content
            .s("<table:database-ranges>")
            .v(&filters)
            .s("</table:database-ranges>");
    }
    content.push_str("</office:spreadsheet></office:body></office:document-content>");

    let fonts = String::new().v(HEAD).s("<office:document-styles").v(SPACES).s(">").v(&declared).s("<office:styles><style:style style:name=\"Default\" style:family=\"table-cell\"><style:text-properties").attr("style:font-name", &xml(usual.0)?).s(" fo:font-size=\"").v(usual.1).s("pt\"/></style:style>").s(&rules).s("</office:styles></office:document-styles>").take();
    let mime = "application/vnd.oasis.opendocument.spreadsheet";
    let mut manifest = String::new().v(HEAD).s("<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\"><manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\"").attr("manifest:media-type", mime).s("/>").take();
    for part in ["content.xml", "styles.xml", "meta.xml", "settings.xml"] {
        manifest
            .s("<manifest:file-entry")
            .attr("manifest:full-path", part)
            .s(" manifest:media-type=\"text/xml\"/>");
    }
    manifest.push_str("</manifest:manifest>");
    Ok(vec![
        ("mimetype".to_owned(), mime.as_bytes().to_vec()),
        ("content.xml".to_owned(), content.into_bytes()),
        ("styles.xml".to_owned(), fonts.into_bytes()),
        ("meta.xml".to_owned(), meta(workbook)?.into_bytes()),
        ("settings.xml".to_owned(), settings(workbook)?.into_bytes()),
        ("META-INF/manifest.xml".to_owned(), manifest.into_bytes()),
    ])
}
