//! `WorkbookRead` and `WorkbookWrite`: `guion-office`'s workbooks, with the packages read and
//! written by this crate's zip. The records here are those of `std:workbook`.

use std::io::Cursor;

use super::office::Package;
use super::{failure, int, list, map, record, success, text, too_large, Operands};
use crate::zip::{Kind, Method, Writer};
use crate::{Budget, VmLimits};
use guion_model::{Float64, RuntimeError, Value};
use guion_workbook::{
    self as workbook, Border, Cell, CellValue, Error, Limits, Name, Range, Sheet, Style, StyleSet,
    Workbook,
};

/// Every entry's time: 1980-01-01, the first a zip file can hold, so a workbook's bytes do not
/// depend on when it was written.
const WHEN: i64 = 315_532_800;

/// What one cell weighs in memory, roughly: its record, its value's and the shares of its style.
const CELL_WEIGHT: usize = 320;

fn refused(error: Error) -> Value {
    failure(error.code, error.message)
}

// ---- Reading ------------------------------------------------------------------------------------

fn exact(n: f64) -> Value {
    Value::Float64(Float64::new(n).unwrap_or_else(|| Float64::new(0.0).unwrap()))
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

fn sheet(found: Sheet, styles: &[Value]) -> Value {
    let cells = found
        .cells
        .into_iter()
        .map(|cell| {
            record(
                "Cell",
                vec![
                    int(cell.row as usize),
                    int(cell.column as usize),
                    value(cell.value),
                    text(cell.formula),
                    styles[cell.style as usize].clone(),
                ],
            )
        })
        .collect();
    let widths = found
        .column_widths
        .iter()
        .map(|&(column, width)| record("ColumnWidth", vec![int(column as usize), exact(width)]))
        .collect();
    let heights = found
        .row_heights
        .iter()
        .map(|&(row, height)| record("RowHeight", vec![int(row as usize), exact(height)]))
        .collect();
    let autofilter = match &found.autofilter {
        Some(found) => Value::OptionSome(Box::new(range(found))),
        None => Value::OptionNone,
    };
    record(
        "Sheet",
        vec![
            text(found.name),
            list(cells),
            list(widths),
            list(heights),
            int(found.frozen_rows as usize),
            int(found.frozen_columns as usize),
            list(found.merged.iter().map(range).collect()),
            autofilter,
            text(found.visibility),
        ],
    )
}

pub(super) fn read(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    let [max_bytes, max_parts, max_cells, max_sheets, max_styles, max_text] = operands.sizes(1)?;
    let limits = Limits {
        max_bytes,
        max_part_bytes: max_parts.min(vm.allocation_limit_bytes),
        max_cells: max_cells.min(vm.allocation_limit_bytes / CELL_WEIGHT),
        max_sheets: max_sheets.min(vm.max_collection_items),
        max_styles: max_styles.min(vm.max_collection_items),
        max_text_bytes: max_text.min(vm.allocation_limit_bytes),
    };
    if data.len() > limits.max_bytes {
        return Ok(refused(Error::limit("bytes (max_bytes)")));
    }
    if !data.starts_with(b"PK") {
        return Ok(refused(workbook::not_a_package(data)));
    }
    let found = Package::open(data)
        .map_err(Error::from)
        .and_then(|mut package| workbook::read(&mut package, limits));
    let found = match found {
        Ok(found) => found,
        Err(error) => return Ok(refused(error)),
    };
    let mut size = found.styles.len() * 640;
    for sheet in &found.sheets {
        let longest = sheet
            .cells
            .len()
            .max(sheet.merged.len())
            .max(sheet.row_heights.len());
        if longest > vm.max_collection_items {
            return Ok(refused(Error::limit(
                "cells in one sheet than the runtime's largest list",
            )));
        }
        for cell in &sheet.cells {
            let said = match &cell.value {
                CellValue::Text(t) => t.len(),
                _ => 0,
            };
            if said > vm.max_text_bytes {
                return Ok(refused(Error::limit(
                    "bytes in one cell than the runtime's largest text",
                )));
            }
            size = size.saturating_add(CELL_WEIGHT + said + cell.formula.len());
        }
        size = size.saturating_add(
            256 * (sheet.merged.len() + sheet.column_widths.len() + sheet.row_heights.len()),
        );
    }
    if !budget.allocate(size) {
        return Ok(too_large("E_WORKBOOK_LIMIT"));
    }
    let styles: Vec<Value> = found.styles.iter().map(style).collect();
    let sheets = found
        .sheets
        .into_iter()
        .map(|found| sheet(found, &styles))
        .collect();
    let names = found
        .names
        .into_iter()
        .map(|n| {
            record(
                "DefinedName",
                vec![text(n.name), text(n.refers_to), text(n.sheet)],
            )
        })
        .collect();
    Ok(success(record(
        "Workbook",
        vec![
            text(found.format),
            list(sheets),
            list(names),
            Value::Bool(found.date_1904),
            map(found.properties),
            Value::Bool(found.has_macros),
        ],
    )))
}

// ---- Writing ------------------------------------------------------------------------------------

/// A formula may be given with its "=".
fn without_equals(formula: &str) -> String {
    formula.strip_prefix('=').unwrap_or(formula).to_owned()
}

struct Taking<'a, 'b> {
    operands: &'a Operands<'b>,
}

impl<'v> Taking<'_, '_> {
    fn fields(&self, value: &'v Value, count: usize) -> Result<&'v [Value], RuntimeError> {
        match value {
            Value::Record(_, fields) if fields.len() == count => Ok(fields),
            _ => Err(self.operands.invalid("the records of std:workbook")),
        }
    }

    fn items(&self, value: &'v Value) -> Result<&'v [Value], RuntimeError> {
        match value {
            Value::List(items) => Ok(items),
            _ => Err(self.operands.invalid("a list")),
        }
    }

    fn text(&self, value: &'v Value) -> Result<&'v str, RuntimeError> {
        match value {
            Value::Text(t) => Ok(t),
            _ => Err(self.operands.invalid("Text")),
        }
    }

    fn flag(&self, value: &Value) -> Result<bool, RuntimeError> {
        match value {
            Value::Bool(b) => Ok(*b),
            _ => Err(self.operands.invalid("Bool")),
        }
    }

    fn number(&self, value: &Value) -> Result<f64, RuntimeError> {
        match value {
            Value::Float64(f) => Ok(f.get()),
            _ => Err(self.operands.invalid("Float64")),
        }
    }

    /// A row, column or count; one that does not fit is far outside any sheet.
    fn place(&self, value: &Value) -> Result<u32, RuntimeError> {
        match value {
            Value::Int(n) => Ok(n
                .to_i64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(u32::MAX)),
            _ => Err(self.operands.invalid("Int")),
        }
    }

    fn range(&self, value: &'v Value) -> Result<Range, RuntimeError> {
        let f = self.fields(value, 4)?;
        Ok(Range {
            first_row: self.place(&f[0])?,
            first_column: self.place(&f[1])?,
            last_row: self.place(&f[2])?,
            last_column: self.place(&f[3])?,
        })
    }

    fn border(&self, value: &'v Value) -> Result<Border, RuntimeError> {
        let f = self.fields(value, 2)?;
        Ok(Border {
            line: self.text(&f[0])?.to_owned(),
            color: self.text(&f[1])?.to_owned(),
        })
    }

    fn style(&self, value: &'v Value) -> Result<Style, RuntimeError> {
        let f = self.fields(value, 15)?;
        Ok(Style {
            number_format: match self.text(&f[0])? {
                said if said.eq_ignore_ascii_case("general") => String::new(),
                said => said.to_owned(),
            },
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

    fn value(&self, value: &'v Value) -> Result<CellValue, RuntimeError> {
        let f = self.fields(value, 6)?;
        Ok(match self.place(&f[0])? {
            1 => CellValue::Number(self.number(&f[1])?),
            2 => CellValue::Text(self.text(&f[2])?.into()),
            3 => CellValue::Bool(self.flag(&f[3])?),
            4 => CellValue::Date(self.text(&f[4])?.to_owned()),
            5 => CellValue::Error(self.text(&f[5])?.to_owned()),
            _ => CellValue::Empty,
        })
    }

    fn sheet(&self, value: &'v Value, styles: &mut StyleSet) -> Result<Sheet, RuntimeError> {
        let f = self.fields(value, 9)?;
        let items = self.items(&f[1])?;
        let mut cells = Vec::with_capacity(items.len());
        // Cells that share a style's record are styled alike without reading it again.
        let mut last: Option<(*const Value, u32)> = None;
        for item in items {
            let c = self.fields(item, 5)?;
            let shared = match &c[4] {
                Value::Record(_, fields) => fields.as_ptr(),
                _ => return Err(self.operands.invalid("CellStyle")),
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
        let pairs = |value: &'v Value| -> Result<Vec<(u32, f64)>, RuntimeError> {
            self.items(value)?
                .iter()
                .map(|item| {
                    let p = self.fields(item, 2)?;
                    Ok((self.place(&p[0])?, self.number(&p[1])?))
                })
                .collect()
        };
        Ok(Sheet {
            name: self.text(&f[0])?.to_owned(),
            cells,
            column_widths: pairs(&f[2])?,
            row_heights: pairs(&f[3])?,
            frozen_rows: self.place(&f[4])?,
            frozen_columns: self.place(&f[5])?,
            merged: self
                .items(&f[6])?
                .iter()
                .map(|r| self.range(r))
                .collect::<Result<_, _>>()?,
            autofilter: match &f[7] {
                Value::OptionNone => None,
                Value::OptionSome(found) => Some(self.range(found)?),
                _ => return Err(self.operands.invalid("Option[CellRange]")),
            },
            visibility: self.text(&f[8])?.to_owned(),
        })
    }

    fn workbook(&self, value: &'v Value) -> Result<Workbook, RuntimeError> {
        let f = self.fields(value, 6)?;
        let mut styles = StyleSet::new();
        let sheets = self
            .items(&f[1])?
            .iter()
            .map(|s| self.sheet(s, &mut styles))
            .collect::<Result<_, _>>()?;
        let names = self
            .items(&f[2])?
            .iter()
            .map(|n| {
                let f = self.fields(n, 3)?;
                Ok(Name {
                    name: self.text(&f[0])?.to_owned(),
                    refers_to: without_equals(self.text(&f[1])?),
                    sheet: self.text(&f[2])?.to_owned(),
                })
            })
            .collect::<Result<_, RuntimeError>>()?;
        let Value::Map(entries) = &f[4] else {
            return Err(self.operands.invalid("Map[Text, Text]"));
        };
        let properties = entries
            .iter()
            .map(|(k, v)| Ok((k.to_string(), self.text(v)?.to_owned())))
            .collect::<Result<_, RuntimeError>>()?;
        Ok(Workbook {
            format: String::new(),
            sheets,
            names,
            date_1904: self.flag(&f[3])?,
            properties,
            has_macros: false,
            styles: styles.styles,
        })
    }
}

fn pack(parts: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, Error> {
    let failed = |_| Error::limit("bytes than a zip file of this kind holds");
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    writer.method = Method::Deflate;
    for (name, data) in parts {
        // An OpenDocument file starts with its type, readable without unpacking.
        let level = if name == "mimetype" { 0 } else { 6 };
        writer.plain_next = level == 0;
        writer
            .add(
                &name,
                Kind::File,
                0o644,
                WHEN,
                data.len() as u64,
                &mut data.as_slice(),
                level,
            )
            .map_err(failed)?;
    }
    Ok(writer.finish().map_err(failed)?.into_inner())
}

pub(super) fn write(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let format = operands.text(1)?;
    let found = Taking { operands }.workbook(&operands.values[0])?;
    let parts = match workbook::write(&found, format) {
        Ok(parts) => parts,
        Err(error) => return Ok(refused(error)),
    };
    let size: usize = parts.iter().map(|(_, data)| data.len()).sum();
    if size > vm.allocation_limit_bytes || !budget.allocate(size) {
        return Ok(too_large("E_WORKBOOK_LIMIT"));
    }
    Ok(match pack(parts) {
        Ok(data) => success(Value::Bytes(data.into())),
        Err(error) => refused(error),
    })
}
