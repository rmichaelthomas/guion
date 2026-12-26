//! The worksheet scan behind `native_xlsx_sheet` (artifact format 118): the cells of one sheet
//! part of an `.xlsx` workbook, read with `guion-xml`'s stream reader. It is the loop of
//! `xl_sheet_events` in the frames package's `excel.gu`, step for step, and gives the same cells,
//! the same errors and the same faults at the runtime's limits.

use crate::data::{text_parse_float, text_parse_int};
use crate::services::ServiceError;
use crate::{charge_allocation, Budget, VmLimits};
use guion_model::{ArrayData, ArrayValue, BigInt, RuntimeError, Shared, SharedText, Span, Value};
use guion_xml::{Event, EventKind, Pull, Reader};

const MAX_ROWS: i64 = 1_048_576;
const MAX_COLS: i64 = 16_384;
/// Cells to a block of the Guion reading.
const CHUNK: usize = 200_000;
/// Events between looks at the cancellation flag.
const CANCEL_EVERY: u32 = 4096;

/// Why the scan stopped: an `Err` value the program reads, or a fault of the run.
enum Stop {
    Value(ServiceError),
    Fault(RuntimeError),
}

impl From<RuntimeError> for Stop {
    fn from(error: RuntimeError) -> Self {
        Stop::Fault(error)
    }
}

fn format(message: impl Into<String>) -> Stop {
    Stop::Value(ServiceError::new(
        "E_FRAME_FORMAT",
        format!("xlsx: {}", message.into()),
    ))
}

/// A cell that holds something, at its row and column (both from 1).
struct Found {
    row: u32,
    col: u16,
    kind: u8,
    value: f64,
}

#[derive(Default)]
struct Cells {
    found: Vec<Found>,
    max_row: i64,
    max_col: i64,
}

impl Cells {
    /// The dense grid, a column at a time (`xl_sheet_grid`), within the limits of a used range.
    fn grid(&self, scan: &Limited) -> Result<(Vec<u8>, Vec<f64>), Stop> {
        let size = self.max_row * self.max_col;
        if size > scan.max_cells {
            return Err(format(format!(
                "the used range of the sheet holds more than {} cells",
                scan.max_cells
            )));
        }
        if self.max_row as u64 > scan.limits.max_collection_items as u64 {
            return Err(format(
                "the sheet has more rows than `max_collection_items` allows",
            ));
        }
        let size = size as usize;
        charge_allocation(scan.budget, size.saturating_mul(9), scan.span)?;
        let mut kinds = vec![0u8; size];
        let mut values = vec![0.0f64; size];
        for cell in &self.found {
            let slot = (cell.col as usize - 1) * self.max_row as usize + (cell.row as usize - 1);
            kinds[slot] = cell.kind;
            values[slot] = cell.value;
        }
        Ok((kinds, values))
    }
}

/// What the run allows the scan and the grid it makes.
struct Limited<'a> {
    max_cells: i64,
    limits: &'a VmLimits,
    budget: &'a Budget,
    span: Span,
}

/// The cell the scan is inside.
#[derive(Default)]
struct Cell {
    t: String,
    s: i64,
    v: String,
    inline: String,
}

struct Scan<'a> {
    classes: Vec<i64>,
    shared: &'a [Value],
    max_cells: i64,
    limits: &'a VmLimits,
    budget: &'a Budget,
    span: Span,
    /// The strings the sheet adds after the shared ones.
    added: Vec<Value>,
    cells: Cells,
}

impl Scan<'_> {
    /// `text_parse_int` as a program sees it: `None` for text that is not an integer, a fault for
    /// one with more digits than the limit. A number beyond `i64` is pinned to its end, which is
    /// outside every range checked here.
    fn int(&self, text: &str) -> Result<Option<i64>, RuntimeError> {
        match text_parse_int(text) {
            Ok(value) => {
                if value.digit_count() > self.limits.max_integer_digits {
                    return Err(RuntimeError::new(
                        "R_INTEGER_LIMIT",
                        "parsed integer exceeds the configured digit limit",
                        self.span,
                    ));
                }
                Ok(Some(value.to_i64().unwrap_or_else(|| {
                    if text.starts_with('-') {
                        i64::MIN
                    } else {
                        i64::MAX
                    }
                })))
            }
            Err(_) => Ok(None),
        }
    }

    /// Adds a string to the table and answers its index.
    fn add_string(&mut self, text: &str) -> Result<usize, RuntimeError> {
        let index = self.shared.len() + self.added.len();
        list_room(index, self.limits, self.span)?;
        charge_allocation(self.budget, text.len() + 24, self.span)?;
        self.added.push(Value::Text(SharedText::from(text)));
        Ok(index)
    }

    /// The end of a `c` element: what the cell holds, and where.
    fn finish(&mut self, cell: &Cell, row: i64, col: i64) -> Result<(), Stop> {
        let mut kind = 0u8;
        let mut value = 0.0f64;
        // Whether the cell is a string of no characters, which is no cell.
        let mut empty = false;
        match cell.t.as_str() {
            "s" => match self.int(cell.v.trim())? {
                Some(index) => {
                    if index < 0 || index as u64 >= self.shared.len() as u64 {
                        return Err(format("a shared string index is outside the string table"));
                    }
                    kind = 2;
                    value = index as f64;
                    empty = matches!(&self.shared[index as usize], Value::Text(t) if t.is_empty());
                }
                None => return Err(format("a shared string index is not a number")),
            },
            "inlineStr" | "str" => {
                let shown = if cell.t == "str" {
                    &cell.v
                } else {
                    &cell.inline
                };
                kind = 2;
                value = self.add_string(shown)? as f64;
                empty = shown.is_empty();
            }
            "b" => {
                kind = 3;
                let held = cell.v.trim();
                if held == "1" || held == "true" {
                    value = 1.0;
                }
            }
            "d" => {
                // An ISO 8601 date or date-time written as text.
                let held = cell.v.trim();
                match self.iso_instant(held)? {
                    Some(days) => {
                        kind = 9;
                        value = days;
                    }
                    None => return Err(format(format!("a date cell holds `{held}`"))),
                }
            }
            "e" => {}
            _ => {
                let held = cell.v.trim();
                if !held.is_empty() {
                    let Ok(number) = text_parse_float(held) else {
                        return Err(format("a cell holds a number that is not a number"));
                    };
                    kind = 1;
                    value = number;
                    let class = if cell.s >= 0 && (cell.s as u64) < self.classes.len() as u64 {
                        self.classes[cell.s as usize]
                    } else {
                        0
                    };
                    if class == 1 {
                        kind = 4;
                    } else if class == 2 {
                        kind = 5;
                    } else if !(-9_007_199_254_740_992.0 < number
                        && number < 9_007_199_254_740_992.0)
                        && self.int(held)?.is_some()
                    {
                        // An integer a float cannot hold keeps its digits: the cell is the
                        // text in the string table.
                        kind = 6;
                        value = self.add_string(held)? as f64;
                    }
                }
            }
        }
        if kind == 0 {
            return Ok(());
        }
        if self.cells.found.len() as i64 >= self.max_cells {
            return Err(format(format!(
                "a sheet holds more than {} cells",
                self.max_cells
            )));
        }
        if empty {
            return Ok(());
        }
        // The Guion reading gathers cells in lists of at most `CHUNK`, so a limit below that
        // is met here too.
        let in_block = self.cells.found.len() % CHUNK;
        list_room(in_block, self.limits, self.span)?;
        if in_block == 0 {
            charge_allocation(
                self.budget,
                CHUNK.min(self.limits.max_collection_items) * std::mem::size_of::<Found>(),
                self.span,
            )?;
        }
        // Both are in range: the scan refuses a row or a column outside the sheet.
        self.cells.found.push(Found {
            row: row as u32,
            col: col as u16,
            kind,
            value,
        });
        self.cells.max_row = self.cells.max_row.max(row);
        self.cells.max_col = self.cells.max_col.max(col);
        Ok(())
    }

    /// `docio_iso_instant`: days since 1970-01-01 with the time as a fraction of the day.
    fn iso_instant(&self, text: &str) -> Result<Option<f64>, RuntimeError> {
        let (day, clock) = match text.split_once('T') {
            Some((day, clock)) => (day, clock),
            None => (text, ""),
        };
        let parts: Vec<&str> = day.split('-').collect();
        let [year, month, dom] = parts[..] else {
            return Ok(None);
        };
        let Some(year) = self.int(year)? else {
            return Ok(None);
        };
        let Some(month) = self.int(month)? else {
            return Ok(None);
        };
        let Some(dom) = self.int(dom)? else {
            return Ok(None);
        };
        if !(1..=12).contains(&month)
            || !(1..=9999).contains(&year)
            || dom < 1
            || dom > month_days(year, month)
        {
            return Ok(None);
        }
        let mut fraction = 0.0;
        if !clock.is_empty() {
            match self.clock_seconds(clock)? {
                Some(seconds) => fraction = seconds / 86400.0,
                None => return Ok(None),
            }
        }
        Ok(Some(days_from_civil(year, month, dom) as f64 + fraction))
    }

    /// `docio_clock_seconds`: seconds in `HH:MM:SS(.fff)`, a `Z` suffix ignored.
    fn clock_seconds(&self, text: &str) -> Result<Option<f64>, RuntimeError> {
        let clock = text.strip_suffix('Z').unwrap_or(text);
        let parts: Vec<&str> = clock.split(':').collect();
        let [hours, minutes, seconds] = parts[..] else {
            return Ok(None);
        };
        let Some(hours) = self.int(hours)? else {
            return Ok(None);
        };
        let Some(minutes) = self.int(minutes)? else {
            return Ok(None);
        };
        let Ok(seconds) = text_parse_float(seconds) else {
            return Ok(None);
        };
        if !(0..=24).contains(&hours)
            || !(0..=59).contains(&minutes)
            || !(0.0..61.0).contains(&seconds)
        {
            return Ok(None);
        }
        Ok(Some((hours * 3600 + minutes * 60) as f64 + seconds))
    }

    /// `xl_parse_ref`: `B12` is column 2 and row 12, with 0 for a row that is not there and -1
    /// for letters that name no column.
    fn cell_ref(&self, text: &str) -> Result<(i64, i64), RuntimeError> {
        let split = text
            .bytes()
            .position(|b| !b.is_ascii_alphabetic())
            .unwrap_or(text.len());
        let mut column = 0i64;
        for letter in text[..split].bytes() {
            column = column * 26 + i64::from(letter.to_ascii_uppercase() - b'A') + 1;
            if column > 100_000 {
                column = -1;
                break;
            }
        }
        let row = self.int(&text[split..])?.unwrap_or(0);
        Ok((column, row))
    }

    fn run(&mut self, reader: &mut Reader) -> Result<(), Stop> {
        let mut row_no = 0i64;
        let mut col_no = 0i64;
        let mut cell = Cell::default();
        let (mut in_v, mut in_t, mut in_is, mut in_cell) = (false, false, false, false);
        let mut phonetic = 0i64;
        let mut events = 0u32;
        loop {
            let event = next_event(reader, &mut events, self.limits, self.budget, self.span)?;
            match event.kind {
                EventKind::Eof => return Ok(()),
                EventKind::Start => match event.name.local.as_str() {
                    "row" => {
                        row_no = row_no.saturating_add(1);
                        col_no = 0;
                        for (name, value) in &event.attributes {
                            if name.local == "r" {
                                match self.int(value)? {
                                    Some(found) => row_no = found,
                                    None => return Err(format("a row number is not a number")),
                                }
                            }
                        }
                        if !(1..=MAX_ROWS).contains(&row_no) {
                            return Err(format("a row number is outside 1 to 1048576"));
                        }
                    }
                    "c" => {
                        in_cell = true;
                        col_no = col_no.saturating_add(1);
                        cell.t.clear();
                        cell.s = 0;
                        cell.v.clear();
                        cell.inline.clear();
                        for (name, value) in &event.attributes {
                            match name.local.as_str() {
                                "r" => {
                                    let (column, row) = self.cell_ref(value)?;
                                    if !(1..=MAX_COLS).contains(&column) {
                                        return Err(format(
                                            "a cell reference is outside columns A to XFD",
                                        ));
                                    }
                                    col_no = column;
                                    if row >= 1 {
                                        if row > MAX_ROWS {
                                            return Err(format(
                                                "a cell reference is outside rows 1 to 1048576",
                                            ));
                                        }
                                        row_no = row;
                                    }
                                }
                                "t" => {
                                    cell.t.clear();
                                    cell.t.push_str(value);
                                }
                                "s" => cell.s = self.int(value)?.unwrap_or(0),
                                _ => {}
                            }
                        }
                        if col_no > MAX_COLS {
                            return Err(format("a cell is beyond column XFD"));
                        }
                    }
                    "v" if in_cell => in_v = true,
                    "is" if in_cell => in_is = true,
                    "rPh" => phonetic += 1,
                    "t" if in_is && phonetic == 0 => in_t = true,
                    _ => {}
                },
                EventKind::End => match event.name.local.as_str() {
                    "c" if in_cell => {
                        in_cell = false;
                        self.finish(&cell, row_no, col_no)?;
                    }
                    "v" => in_v = false,
                    "is" => in_is = false,
                    "rPh" => phonetic -= 1,
                    "t" => in_t = false,
                    _ => {}
                },
                EventKind::Text | EventKind::CData => {
                    if in_v {
                        append(&mut cell.v, &event.text, self.limits, self.span)?;
                    } else if in_t {
                        append(&mut cell.inline, &event.text, self.limits, self.span)?;
                    }
                }
                EventKind::Comment | EventKind::Instruction => {}
            }
        }
    }
}

/// The limits `xml_next` puts on one event.
fn check_event(event: &Event, limits: &VmLimits, span: Span) -> Result<(), RuntimeError> {
    if event.text.len() > limits.max_text_bytes {
        return Err(RuntimeError::new(
            "R_TEXT_LIMIT",
            "XML text exceeds the configured text byte limit",
            span,
        ));
    }
    if 6 + event.attributes.len() * 4 > limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "an XML list exceeds the configured item limit",
            span,
        ));
    }
    Ok(())
}

/// The next event of a part, within the limits of the run.
fn next_event(
    reader: &mut Reader,
    events: &mut u32,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Event, Stop> {
    *events = events.wrapping_add(1);
    if events.is_multiple_of(CANCEL_EVERY) && budget.is_cancelled() {
        return Err(Stop::Fault(RuntimeError::new(
            "R_CANCELLED",
            "the invocation was stopped while it read the workbook",
            span,
        )));
    }
    let event = match reader.pull() {
        Ok(Pull::Event(event)) => event,
        // A reader over bytes held in memory has all its input.
        Ok(Pull::NeedInput) => {
            return Err(Stop::Value(ServiceError::new(
                "E_XML_PARSE",
                "this reader reads bytes held in memory and takes no more input",
            )))
        }
        Err(error) => return Err(Stop::Value(crate::xml_host::xml_error(error))),
    };
    check_event(&event, limits, span)?;
    Ok(event)
}

/// `current = current + more`, within the text limit.
fn append(
    held: &mut String,
    more: &str,
    limits: &VmLimits,
    span: Span,
) -> Result<(), RuntimeError> {
    if held.len().saturating_add(more.len()) > limits.max_text_bytes {
        return Err(RuntimeError::new(
            "R_TEXT_LIMIT",
            "text value exceeds the configured byte limit",
            span,
        ));
    }
    held.push_str(more);
    Ok(())
}

fn list_room(held: usize, limits: &VmLimits, span: Span) -> Result<(), RuntimeError> {
    if held >= limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "list exceeds the configured item limit",
            span,
        ));
    }
    Ok(())
}

fn month_days(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let shifted = if month <= 2 { month + 9 } else { month - 3 };
    let doy = (153 * shifted + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn int_value(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn invalid(message: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", message, span)
}

/// A reader over one part under the program's six XML limits, or the `Err` value it gets.
fn open_reader(
    data: &Value,
    xml_limits: &Value,
    limits: &VmLimits,
    decompress_ceiling: u64,
    budget: &Budget,
    span: Span,
) -> Result<Result<Reader, Value>, RuntimeError> {
    let Value::Bytes(data) = data else {
        return Err(invalid("expected Bytes", span));
    };
    let failed = |error| Ok(Err(crate::service_result_value(Err(error))));
    let xml_limits = match crate::xml_host::limits(xml_limits, limits, decompress_ceiling, span)? {
        Ok(xml_limits) => xml_limits,
        Err(error) => return failed(error),
    };
    // The reader holds the part's text again.
    charge_allocation(budget, data.len(), span)?;
    match Reader::from_bytes(data, xml_limits) {
        Ok(reader) => Ok(Ok(reader)),
        Err(error) => failed(crate::xml_host::xml_error(error)),
    }
}

/// The loop of `xl_shared_strings`: the text of each `si`, phonetic runs left out.
fn strings_of(
    reader: &mut Reader,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Vec<Value>, Stop> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut inside, mut in_text) = (false, false);
    let mut phonetic = 0i64;
    let mut events = 0u32;
    loop {
        let event = next_event(reader, &mut events, limits, budget, span)?;
        match event.kind {
            EventKind::Eof => return Ok(out),
            EventKind::Start => match event.name.local.as_str() {
                "si" => {
                    inside = true;
                    current.clear();
                }
                "rPh" => phonetic += 1,
                "t" if inside && phonetic == 0 => in_text = true,
                _ => {}
            },
            EventKind::End => match event.name.local.as_str() {
                "si" => {
                    list_room(out.len(), limits, span)?;
                    charge_allocation(budget, current.len() + 24, span)?;
                    out.push(Value::Text(SharedText::from(current.as_str())));
                    inside = false;
                }
                "rPh" => phonetic -= 1,
                "t" => in_text = false,
                _ => {}
            },
            EventKind::Text | EventKind::CData if in_text => {
                append(&mut current, &event.text, limits, span)?;
            }
            _ => {}
        }
    }
}

/// `(data: Bytes, limits: List[Int])` -> `Result[List[Text], StdError]`.
pub(crate) fn xlsx_shared_strings(
    operands: &[Value],
    limits: &VmLimits,
    decompress_ceiling: u64,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let mut reader = match open_reader(
        &operands[0],
        &operands[1],
        limits,
        decompress_ceiling,
        budget,
        span,
    )? {
        Ok(reader) => reader,
        Err(value) => return Ok(value),
    };
    match strings_of(&mut reader, limits, budget, span) {
        Ok(strings) => Ok(Value::ResultOk(Box::new(Value::List(Shared::new(strings))))),
        Err(Stop::Value(error)) => Ok(crate::service_result_value(Err(error))),
        Err(Stop::Fault(error)) => Err(error),
    }
}

/// `(data: Bytes, limits: List[Int], classes: List[Int], shared: List[Text], max_cells: Int)` ->
/// `Result[XlsxCells, StdError]`.
pub(crate) fn xlsx_sheet(
    operands: &[Value],
    limits: &VmLimits,
    decompress_ceiling: u64,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::List(classes) = &operands[2] else {
        return Err(invalid("expected List[Int]", span));
    };
    let classes = classes
        .iter()
        .map(|class| match class {
            Value::Int(class) => Ok(class.to_i64().unwrap_or(0)),
            _ => Err(invalid("expected List[Int]", span)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let Value::List(shared) = &operands[3] else {
        return Err(invalid("expected List[Text]", span));
    };
    let Value::Int(max_cells) = &operands[4] else {
        return Err(invalid("expected Int", span));
    };
    let mut reader = match open_reader(
        &operands[0],
        &operands[1],
        limits,
        decompress_ceiling,
        budget,
        span,
    )? {
        Ok(reader) => reader,
        Err(value) => return Ok(value),
    };
    let mut scan = Scan {
        classes,
        shared,
        max_cells: max_cells.to_i64().unwrap_or(i64::MAX),
        limits,
        budget,
        span,
        added: Vec::new(),
        cells: Cells::default(),
    };
    match scan.run(&mut reader) {
        Ok(()) => {}
        Err(Stop::Value(error)) => return Ok(crate::service_result_value(Err(error))),
        Err(Stop::Fault(error)) => return Err(error),
    }
    let Scan { added, cells, .. } = scan;
    let allowed = Limited {
        max_cells: max_cells.to_i64().unwrap_or(i64::MAX),
        limits,
        budget,
        span,
    };
    let (kinds, values) = match cells.grid(&allowed) {
        Ok(grid) => grid,
        Err(Stop::Value(error)) => return Ok(crate::service_result_value(Err(error))),
        Err(Stop::Fault(error)) => return Err(error),
    };
    let array = |data| Value::Array(Shared::new(ArrayValue::vector(data)));
    Ok(Value::ResultOk(Box::new(Value::Record(
        "XlsxCells".into(),
        Shared::new(vec![
            int_value(cells.max_row),
            int_value(cells.max_col),
            array(ArrayData::U8(kinds)),
            array(ArrayData::F64(values)),
            Value::List(Shared::new(added)),
        ]),
    ))))
}
