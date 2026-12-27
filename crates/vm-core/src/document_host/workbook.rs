//! `WorkbookRead`, `WorkbookWrite` and the two with array formulas: `guion-office`'s workbooks, with the packages read and
//! written by this crate's zip. The records here are those of `std:workbook`.

use std::io::Cursor;

use super::office::Package;
use super::{failure, success, too_large, Operands};
use crate::zip::{Kind, Method, Writer};
use crate::{Budget, VmLimits};
use guion_model::{RuntimeError, Value};
use guion_workbook::{self as workbook, CellValue, Error, Limits};

/// Every entry's time: 1980-01-01, the first a zip file can hold, so a workbook's bytes do not
/// depend on when it was written.
const WHEN: i64 = 315_532_800;

/// What one cell weighs in memory, roughly: its record, its value's and the shares of its style.
const CELL_WEIGHT: usize = 320;

fn refused(error: Error) -> Value {
    failure(error.code, error.message)
}

pub(super) fn read(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
    record_of: fn(workbook::Workbook) -> Value,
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
    let mut size = found.styles.len() * 960;
    for sheet in &found.sheets {
        let longest = sheet
            .cells
            .len()
            .max(sheet.merged.len())
            .max(sheet.row_heights.len())
            .max(sheet.arrays.len())
            .max(sheet.notes.len())
            .max(sheet.rules.len())
            .max(sheet.hidden_rows.len())
            .max(sheet.row_looks.len());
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
            256 * (sheet.merged.len()
                + sheet.column_widths.len()
                + sheet.row_heights.len()
                + sheet.arrays.len()
                + sheet.hidden_rows.len()
                + sheet.hidden_columns.len()
                + sheet.row_looks.len()
                + sheet.column_looks.len()),
        );
        for note in &sheet.notes {
            if note.text.len().max(note.author.len()) > vm.max_text_bytes {
                return Ok(refused(Error::limit(
                    "bytes in one note than the runtime's largest text",
                )));
            }
            size = size.saturating_add(256 + note.text.len() + note.author.len());
        }
        for rule in &sheet.rules {
            size = size.saturating_add(
                512 + 256 * (rule.ranges.len() + rule.points.len())
                    + rule.first.len()
                    + rule.second.len(),
            );
        }
    }
    if !budget.allocate(size) {
        return Ok(too_large("E_WORKBOOK_LIMIT"));
    }
    Ok(success(record_of(found)))
}

// ---- Writing ------------------------------------------------------------------------------------

pub(super) fn pack(parts: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, Error> {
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
    workbook_of: fn(&Value) -> Result<workbook::Workbook, &'static str>,
) -> Result<Value, RuntimeError> {
    let format = operands.text(1)?;
    let found = workbook_of(&operands.values[0]).map_err(|what| operands.invalid(what))?;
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
