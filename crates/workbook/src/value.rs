//! A workbook as the records of `std:workbook`, and back. It is here, not in the runtime, so
//! that the browser VM builds it for size with the rest of the workbook code.

use guion_model::{BigInt, Float64, Shared, TextMap, Value};

use guion_sort::ColdSort as _;

use crate::{
    Border, Cell, CellValue, LineLook, Name, Note, Point, Range, Rule, Sheet, Span, Style,
    StyleSet, Workbook,
};

/// What was looked for and not found in the records given.
pub type Wrong = &'static str;

fn int(n: usize) -> Value {
    Value::Int(BigInt::from_i64(i64::try_from(n).unwrap_or(i64::MAX)))
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into().into())
}

fn exact(n: f64) -> Value {
    Value::Float64(Float64::new(n).unwrap_or_else(|| Float64::new(0.0).unwrap()))
}

fn list(items: Vec<Value>) -> Value {
    Value::from_list_items(items)
}

fn record(name: &'static str, fields: Vec<Value>) -> Value {
    Value::Record(name.into(), Shared::new(fields))
}

fn border(found: &Border) -> Value {
    record(
        "CellBorder",
        vec![text(found.line.as_str()), text(found.color.as_str())],
    )
}

fn style(found: &Style) -> Value {
    record(
        "CellStyle",
        vec![
            text(found.number_format.as_str()),
            Value::Bool(found.bold),
            Value::Bool(found.italic),
            Value::Bool(found.underline),
            text(found.font_name.as_str()),
            exact(found.font_size),
            text(found.font_color.as_str()),
            text(found.fill_color.as_str()),
            text(found.horizontal.as_str()),
            text(found.vertical.as_str()),
            Value::Bool(found.wrap),
            border(&found.borders[0]),
            border(&found.borders[1]),
            border(&found.borders[2]),
            border(&found.borders[3]),
        ],
    )
}

fn value(found: CellValue) -> Value {
    let (mut number, mut said, mut flag, mut date, mut error) =
        (0.0, std::sync::Arc::from(""), false, None, None);
    let tag = match found {
        CellValue::Empty => 0,
        CellValue::Number(n) => {
            number = n;
            1
        }
        CellValue::Text(t) => {
            said = t;
            2
        }
        CellValue::Bool(b) => {
            flag = b;
            3
        }
        CellValue::Date(d) => {
            date = Some(d);
            4
        }
        CellValue::Error(e) => {
            error = Some(e);
            5
        }
    };
    record(
        "CellValue",
        vec![
            int(tag),
            exact(number),
            text(&*said),
            Value::Bool(flag),
            text(date.unwrap_or_default()),
            text(error.unwrap_or_default()),
        ],
    )
}

fn range(found: &Range) -> Value {
    record(
        "CellRange",
        vec![
            int(found.first_row as usize),
            int(found.first_column as usize),
            int(found.last_row as usize),
            int(found.last_column as usize),
        ],
    )
}

/// `ColumnWidth` and `RowHeight` records.
fn sizes(name: &'static str, found: &[(u32, f64)]) -> Value {
    let mut out = Vec::with_capacity(found.len());
    for &(at, size) in found {
        out.push(record(name, vec![int(at as usize), exact(size)]));
    }
    list(out)
}

fn sheet(found: Sheet, styles: &[Value]) -> Value {
    let mut cells = Vec::with_capacity(found.cells.len());
    for cell in found.cells {
        cells.push(record(
            "Cell",
            vec![
                int(cell.row as usize),
                int(cell.column as usize),
                value(cell.value),
                text(cell.formula),
                styles[cell.style as usize].clone(),
            ],
        ));
    }
    let mut merged = Vec::with_capacity(found.merged.len());
    for found in &found.merged {
        merged.push(range(found));
    }
    let autofilter = match &found.autofilter {
        Some(found) => Value::OptionSome(Box::new(range(found))),
        None => Value::OptionNone,
    };
    record(
        "Sheet",
        vec![
            text(found.name),
            list(cells),
            sizes("ColumnWidth", &found.column_widths),
            sizes("RowHeight", &found.row_heights),
            int(found.frozen_rows as usize),
            int(found.frozen_columns as usize),
            list(merged),
            autofilter,
            text(found.visibility),
        ],
    )
}

/// A style and what `CellStyle` has no place for.
fn look(found: &Style) -> Value {
    record(
        "CellLook",
        vec![
            style(found),
            Value::Bool(found.strike),
            int(found.indent as usize),
        ],
    )
}

fn spans(found: &[Span]) -> Value {
    let mut out = Vec::with_capacity(found.len());
    for span in found {
        out.push(record(
            "LineSpan",
            vec![int(span.first as usize), int(span.last as usize)],
        ));
    }
    list(out)
}

fn lines(found: &[LineLook], looks: &[Value]) -> Value {
    let mut out = Vec::with_capacity(found.len());
    for line in found {
        out.push(record(
            "LineLook",
            vec![
                int(line.first as usize),
                int(line.last as usize),
                looks[line.style as usize].clone(),
            ],
        ));
    }
    list(out)
}

/// The cells that are struck through or set in, those side by side together.
fn marks(sheet: &Sheet, styles: &[Style]) -> Value {
    let mut out: Vec<(Range, bool, u32)> = Vec::new();
    for cell in &sheet.cells {
        let style = &styles[cell.style as usize];
        if !style.strike && style.indent == 0 {
            continue;
        }
        match out.last_mut() {
            Some((range, strike, indent))
                if range.first_row == cell.row
                    && range.last_column + 1 == cell.column
                    && (*strike, *indent) == (style.strike, style.indent) =>
            {
                range.last_column = cell.column;
            }
            _ => out.push((
                Range {
                    first_row: cell.row,
                    first_column: cell.column,
                    last_row: cell.row,
                    last_column: cell.column,
                },
                style.strike,
                style.indent,
            )),
        }
    }
    let mut held = Vec::with_capacity(out.len());
    for (found, strike, indent) in &out {
        held.push(record(
            "CellMark",
            vec![range(found), Value::Bool(*strike), int(*indent as usize)],
        ));
    }
    list(held)
}

fn rule(found: &Rule, looks: &[Value]) -> Value {
    let mut ranges = Vec::with_capacity(found.ranges.len());
    for found in &found.ranges {
        ranges.push(range(found));
    }
    let mut points = Vec::with_capacity(found.points.len());
    for point in &found.points {
        points.push(record(
            "RulePoint",
            vec![
                text(point.kind.as_str()),
                text(point.value.as_str()),
                text(point.color.as_str()),
            ],
        ));
    }
    record(
        "CellRule",
        vec![
            list(ranges),
            text(found.kind.as_str()),
            text(found.first.as_str()),
            text(found.second.as_str()),
            int(found.rank as usize),
            looks[found.style as usize].clone(),
            Value::Bool(found.stop),
            Value::Bool(found.hides_value),
            list(points),
        ],
    )
}

fn detail(sheet: &Sheet, styles: &[Style], looks: &[Value]) -> Value {
    let mut notes = Vec::with_capacity(sheet.notes.len());
    for note in &sheet.notes {
        notes.push(record(
            "CellNote",
            vec![
                int(note.row as usize),
                int(note.column as usize),
                text(note.author.as_str()),
                text(note.text.as_str()),
            ],
        ));
    }
    let mut rules = Vec::with_capacity(sheet.rules.len());
    for found in &sheet.rules {
        rules.push(rule(found, looks));
    }
    record(
        "SheetDetail",
        vec![
            text(sheet.name.as_str()),
            list(notes),
            spans(&sheet.hidden_rows),
            spans(&sheet.hidden_columns),
            lines(&sheet.row_looks, looks),
            lines(&sheet.column_looks, looks),
            marks(sheet, styles),
            list(rules),
            exact(sheet.usual_width),
            exact(sheet.usual_height),
            Value::Bool(!sheet.no_grid_lines),
            text(sheet.tab_color.as_str()),
        ],
    )
}

/// The `WorkbookFile` record of `found`: its `Workbook`, its array formulas and what its sheets
/// hold beside their cells.
pub fn file_record_of(found: Workbook) -> Value {
    let mut arrays = Vec::new();
    for sheet in &found.sheets {
        for filled in &sheet.arrays {
            arrays.push(record(
                "ArrayFormula",
                vec![text(sheet.name.as_str()), range(filled)],
            ));
        }
    }
    let mut looks = Vec::with_capacity(found.styles.len());
    for style in &found.styles {
        looks.push(look(style));
    }
    let mut details = Vec::with_capacity(found.sheets.len());
    for sheet in &found.sheets {
        details.push(detail(sheet, &found.styles, &looks));
    }
    let font = (text(found.font_name.as_str()), exact(found.font_size));
    record(
        "WorkbookFile",
        vec![
            record_of(found),
            list(arrays),
            list(details),
            font.0,
            font.1,
        ],
    )
}

/// The `Workbook` record of `found`.
pub fn record_of(found: Workbook) -> Value {
    let mut styles = Vec::with_capacity(found.styles.len());
    for found in &found.styles {
        styles.push(style(found));
    }
    let mut sheets = Vec::with_capacity(found.sheets.len());
    for found in found.sheets {
        sheets.push(sheet(found, &styles));
    }
    let mut names = Vec::with_capacity(found.names.len());
    for n in found.names {
        names.push(record(
            "DefinedName",
            vec![text(n.name), text(n.refers_to), text(n.sheet)],
        ));
    }
    let mut properties = TextMap::default();
    for (key, value) in found.properties {
        properties.insert(key, text(value));
    }
    record(
        "Workbook",
        vec![
            text(found.format),
            list(sheets),
            list(names),
            Value::Bool(found.date_1904),
            Value::Map(Shared::new(properties)),
            Value::Bool(found.has_macros),
        ],
    )
}

/// A formula may be given with its "=".
fn without_equals(formula: &str) -> String {
    formula.strip_prefix('=').unwrap_or(formula).to_owned()
}

fn fields(value: &Value, count: usize) -> Result<&[Value], Wrong> {
    match value {
        Value::Record(_, fields) if fields.len() == count => Ok(fields),
        _ => Err("the records of std:workbook"),
    }
}

struct Taking;

impl<'v> Taking {
    fn items(&self, value: &'v Value) -> Result<&'v [Value], Wrong> {
        match value {
            Value::List(items) => Ok(items),
            _ => Err("a list"),
        }
    }

    fn text(&self, value: &'v Value) -> Result<&'v str, Wrong> {
        match value {
            Value::Text(t) => Ok(t),
            _ => Err("Text"),
        }
    }

    fn flag(&self, value: &Value) -> Result<bool, Wrong> {
        match value {
            Value::Bool(b) => Ok(*b),
            _ => Err("Bool"),
        }
    }

    fn number(&self, value: &Value) -> Result<f64, Wrong> {
        match value {
            Value::Float64(f) => Ok(f.get()),
            _ => Err("Float64"),
        }
    }

    /// A row, column or count; one that does not fit is far outside any sheet.
    fn place(&self, value: &Value) -> Result<u32, Wrong> {
        match value {
            Value::Int(n) => Ok(n
                .to_i64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(u32::MAX)),
            _ => Err("Int"),
        }
    }

    fn range(&self, value: &'v Value) -> Result<Range, Wrong> {
        let f = fields(value, 4)?;
        Ok(Range {
            first_row: self.place(&f[0])?,
            first_column: self.place(&f[1])?,
            last_row: self.place(&f[2])?,
            last_column: self.place(&f[3])?,
        })
    }

    fn border(&self, value: &'v Value) -> Result<Border, Wrong> {
        let f = fields(value, 2)?;
        Ok(Border {
            line: self.text(&f[0])?.to_owned(),
            color: self.text(&f[1])?.to_owned(),
        })
    }

    fn style(&self, value: &'v Value) -> Result<Style, Wrong> {
        let f = fields(value, 15)?;
        Ok(Style {
            number_format: match self.text(&f[0])? {
                said if said.eq_ignore_ascii_case("general") => String::new(),
                said => said.to_owned(),
            },
            strike: false,
            indent: 0,
            bold: self.flag(&f[1])?,
            italic: self.flag(&f[2])?,
            underline: self.flag(&f[3])?,
            font_name: self.text(&f[4])?.to_owned(),
            font_size: self.number(&f[5])?,
            font_color: self.text(&f[6])?.to_owned(),
            fill_color: self.text(&f[7])?.to_owned(),
            horizontal: self.text(&f[8])?.to_owned(),
            vertical: self.text(&f[9])?.to_owned(),
            wrap: self.flag(&f[10])?,
            borders: [
                self.border(&f[11])?,
                self.border(&f[12])?,
                self.border(&f[13])?,
                self.border(&f[14])?,
            ],
        })
    }

    fn value(&self, value: &'v Value) -> Result<CellValue, Wrong> {
        let f = fields(value, 6)?;
        Ok(match self.place(&f[0])? {
            1 => CellValue::Number(self.number(&f[1])?),
            2 => CellValue::Text(self.text(&f[2])?.into()),
            3 => CellValue::Bool(self.flag(&f[3])?),
            4 => CellValue::Date(self.text(&f[4])?.to_owned()),
            5 => CellValue::Error(self.text(&f[5])?.to_owned()),
            _ => CellValue::Empty,
        })
    }

    fn sizes(&self, value: &'v Value) -> Result<Vec<(u32, f64)>, Wrong> {
        let mut out = Vec::new();
        for item in self.items(value)? {
            let pair = fields(item, 2)?;
            out.push((self.place(&pair[0])?, self.number(&pair[1])?));
        }
        Ok(out)
    }

    fn sheet(&self, value: &'v Value, styles: &mut StyleSet) -> Result<Sheet, Wrong> {
        let f = fields(value, 9)?;
        let items = self.items(&f[1])?;
        let mut cells = Vec::with_capacity(items.len());
        // Cells that share a style's record are styled alike without reading it again.
        let mut last: Option<(*const Value, u32)> = None;
        for item in items {
            let c = fields(item, 5)?;
            let shared = match &c[4] {
                Value::Record(_, fields) => fields.as_ptr(),
                _ => return Err("CellStyle"),
            };
            let style = match last {
                Some((held, at)) if held == shared => at,
                _ => styles.insert(self.style(&c[4])?),
            };
            last = Some((shared, style));
            cells.push(Cell {
                row: self.place(&c[0])?,
                column: self.place(&c[1])?,
                value: self.value(&c[2])?,
                formula: without_equals(self.text(&c[3])?),
                style,
            });
        }
        let mut merged = Vec::new();
        for found in self.items(&f[6])? {
            merged.push(self.range(found)?);
        }
        Ok(Sheet {
            name: self.text(&f[0])?.to_owned(),
            cells,
            column_widths: self.sizes(&f[2])?,
            row_heights: self.sizes(&f[3])?,
            frozen_rows: self.place(&f[4])?,
            frozen_columns: self.place(&f[5])?,
            merged,
            autofilter: match &f[7] {
                Value::OptionNone => None,
                Value::OptionSome(found) => Some(self.range(found)?),
                _ => return Err("Option[CellRange]"),
            },
            visibility: self.text(&f[8])?.to_owned(),
            ..Sheet::default()
        })
    }

    fn workbook(&self, value: &'v Value) -> Result<Workbook, Wrong> {
        let f = fields(value, 6)?;
        let mut styles = StyleSet::new();
        let mut sheets = Vec::new();
        for found in self.items(&f[1])? {
            sheets.push(self.sheet(found, &mut styles)?);
        }
        let mut names = Vec::new();
        for found in self.items(&f[2])? {
            let f = fields(found, 3)?;
            names.push(Name {
                name: self.text(&f[0])?.to_owned(),
                refers_to: without_equals(self.text(&f[1])?),
                sheet: self.text(&f[2])?.to_owned(),
            });
        }
        let Value::Map(entries) = &f[4] else {
            return Err("Map[Text, Text]");
        };
        let mut properties = Vec::new();
        for (key, value) in entries.iter() {
            properties.push((key.to_string(), self.text(value)?.to_owned()));
        }
        Ok(Workbook {
            format: String::new(),
            sheets,
            names,
            date_1904: self.flag(&f[3])?,
            properties,
            has_macros: false,
            styles: styles.styles,
            ..Workbook::default()
        })
    }

    fn look(&self, value: &'v Value) -> Result<Style, Wrong> {
        let f = fields(value, 3)?;
        let mut style = self.style(&f[0])?;
        style.strike = self.flag(&f[1])?;
        style.indent = self.place(&f[2])?;
        Ok(style)
    }

    fn spans(&self, value: &'v Value) -> Result<Vec<Span>, Wrong> {
        let mut out = Vec::new();
        for item in self.items(value)? {
            let f = fields(item, 2)?;
            out.push(Span {
                first: self.place(&f[0])?,
                last: self.place(&f[1])?,
            });
        }
        Ok(out)
    }

    fn lines(&self, value: &'v Value, styles: &mut StyleSet) -> Result<Vec<LineLook>, Wrong> {
        let mut out = Vec::new();
        for item in self.items(value)? {
            let f = fields(item, 3)?;
            out.push(LineLook {
                first: self.place(&f[0])?,
                last: self.place(&f[1])?,
                style: styles.insert(self.look(&f[2])?),
            });
        }
        Ok(out)
    }

    fn rule(&self, value: &'v Value, styles: &mut StyleSet) -> Result<Rule, Wrong> {
        let f = fields(value, 9)?;
        let mut ranges = Vec::new();
        for item in self.items(&f[0])? {
            ranges.push(self.range(item)?);
        }
        let mut points = Vec::new();
        for item in self.items(&f[8])? {
            let f = fields(item, 3)?;
            points.push(Point {
                kind: self.text(&f[0])?.to_owned(),
                value: without_equals(self.text(&f[1])?),
                color: self.text(&f[2])?.to_owned(),
            });
        }
        let kind = self.text(&f[1])?.to_owned();
        let first = self.text(&f[2])?;
        Ok(Rule {
            ranges,
            // Words are looked for as they are given, a formula may come with its "=".
            first: match kind.as_str() {
                "contains" | "not-contains" | "begins" | "ends" => first.to_owned(),
                _ => without_equals(first),
            },
            kind,
            second: without_equals(self.text(&f[3])?),
            rank: self.place(&f[4])?,
            style: styles.insert(self.look(&f[5])?),
            stop: self.flag(&f[6])?,
            hides_value: self.flag(&f[7])?,
            points,
        })
    }

    /// Puts what `CellMark`s say on the styles of the cells they cover.
    fn mark(
        &self,
        value: &'v Value,
        sheet: &mut Sheet,
        styles: &mut StyleSet,
    ) -> Result<Option<String>, Wrong> {
        let mut found = Vec::new();
        for item in self.items(value)? {
            let f = fields(item, 3)?;
            found.push((self.range(&f[0])?, self.flag(&f[1])?, self.place(&f[2])?));
        }
        let ranges: Vec<Range> = found.iter().map(|m| m.0).collect();
        for range in &ranges {
            if let Err(error) = crate::check_range(range, "a mark's range") {
                return Ok(Some(error.message));
            }
        }
        // Apart from one another, so that each cell is met once.
        if let Err(error) = crate::check_overlaps(&ranges, "marks") {
            return Ok(Some(error.message));
        }
        let mut places: Vec<(u64, usize)> = sheet
            .cells
            .iter()
            .enumerate()
            .map(|(at, c)| (crate::place(c.row, c.column), at))
            .collect();
        places.cold_sort_unstable();
        for (range, strike, indent) in found {
            let mut row = range.first_row;
            while row <= range.last_row {
                let from = crate::place(row, range.first_column);
                let mut at = places.partition_point(|p| p.0 < from);
                while let Some(&(_, cell)) = places.get(at) {
                    let cell = &mut sheet.cells[cell];
                    if cell.row != row || cell.column > range.last_column {
                        break;
                    }
                    let mut style = styles.styles[cell.style as usize].clone();
                    (style.strike, style.indent) = (strike, indent);
                    cell.style = styles.insert(style);
                    at += 1;
                }
                // On to the next row that has a cell.
                row = match places.get(at) {
                    Some(&(_, cell)) => sheet.cells[cell].row.max(row + 1),
                    None => break,
                };
            }
        }
        Ok(None)
    }

    fn detail(
        &self,
        value: &'v Value,
        workbook: &mut Workbook,
        styles: &mut StyleSet,
    ) -> Result<(), Wrong> {
        let f = fields(value, 12)?;
        let named = self.text(&f[0])?;
        let Some(sheet) = workbook.sheets.iter_mut().find(|s| s.name == named) else {
            workbook.misfit = Some(format!(
                "a detail belongs to the sheet `{}`, which is not there",
                crate::shorten(named)
            ));
            return Ok(());
        };
        for item in self.items(&f[1])? {
            let f = fields(item, 4)?;
            sheet.notes.push(Note {
                row: self.place(&f[0])?,
                column: self.place(&f[1])?,
                author: self.text(&f[2])?.to_owned(),
                text: self.text(&f[3])?.to_owned(),
            });
        }
        sheet.hidden_rows.extend(self.spans(&f[2])?);
        sheet.hidden_columns.extend(self.spans(&f[3])?);
        sheet.row_looks.extend(self.lines(&f[4], styles)?);
        sheet.column_looks.extend(self.lines(&f[5], styles)?);
        let misfit = self.mark(&f[6], sheet, styles)?;
        for item in self.items(&f[7])? {
            let rule = self.rule(item, styles)?;
            sheet.rules.push(rule);
        }
        sheet.usual_width = self.number(&f[8])?;
        sheet.usual_height = self.number(&f[9])?;
        sheet.no_grid_lines = !self.flag(&f[10])?;
        sheet.tab_color = self.text(&f[11])?.to_owned();
        if misfit.is_some() {
            workbook.misfit = misfit;
        }
        Ok(())
    }

    fn file(&self, value: &'v Value) -> Result<Workbook, Wrong> {
        let f = fields(value, 5)?;
        let mut workbook = self.workbook(&f[0])?;
        for found in self.items(&f[1])? {
            let f = fields(found, 2)?;
            let named = self.text(&f[0])?;
            match workbook.sheets.iter_mut().find(|s| s.name == named) {
                Some(sheet) => sheet.arrays.push(self.range(&f[1])?),
                None => {
                    workbook.misfit = Some(format!(
                        "an array belongs to the sheet `{}`, which is not there",
                        crate::shorten(named)
                    ));
                }
            }
        }
        let mut styles = StyleSet::new();
        // The same places as before: they are distinct and the plain one is first.
        for style in &workbook.styles {
            styles.insert(style.clone());
        }
        for found in self.items(&f[2])? {
            self.detail(found, &mut workbook, &mut styles)?;
        }
        workbook.styles = styles.styles;
        workbook.font_name = self.text(&f[3])?.to_owned();
        workbook.font_size = self.number(&f[4])?;
        Ok(workbook)
    }
}

/// The workbook a `Workbook` record describes.
pub fn workbook_of(value: &Value) -> Result<Workbook, Wrong> {
    Taking.workbook(value)
}

/// The workbook a `WorkbookFile` record describes.
pub fn workbook_of_file(value: &Value) -> Result<Workbook, Wrong> {
    Taking.file(value)
}
