//! JSON text for frames (artifact format 115): `read_json` and `to_json` over a million rows.
//!
//! `read_columns` turns a JSON array of objects, or JSON lines, into the columns of a table in
//! one pass: the keys are the columns in the order they are first seen, a number column is `i64`
//! or `f64`, a text column is dictionary coded, and a column the package has to look at again
//! (nested values, or values of more than one JSON type) comes back as kind `json` with the JSON
//! text of every value. `render_rows` writes rows of cells as text, the part of `to_json` and
//! `to_csv` that visited each cell in Guion: it writes integers, floats (as Python's `repr`, or
//! as pandas' JSON encoder with a number of decimals), booleans and dictionary-coded text from the
//! arrays of the columns.

use std::collections::HashMap;

use guion_model::{ArrayData, FramesFunction, RuntimeError, Span, Value};

use crate::csv_table::{
    hand_over_packed, settle_packed, ColumnData, CsvError, Kind, Meter, PackText,
};

/// A column and whether it is kind `json` (its dictionary holds each value's JSON text).
pub type JsonColumn = (ColumnData, bool);
use crate::{cancelled_error, charge_allocation, Budget};

/// Containers nest this deep at most; a document that goes deeper is an error, not a stack
/// overflow.
const MAX_DEPTH: usize = 128;

fn fault(code: &'static str, message: impl Into<String>, line: usize, column: usize) -> CsvError {
    CsvError::Fault {
        code,
        message: message.into(),
        line,
        column,
    }
}

// Cell tags.
const NULL: u8 = 0;
const INT: u8 = 1;
const FLOAT: u8 = 2;
const TRUE: u8 = 3;
const FALSE: u8 = 4;
const STRING: u8 = 5;
const ESCAPED: u8 = 6;
const NESTED: u8 = 7;
/// A nested value that holds a bare `NaN` (read as `null`).
const NESTED_NAN: u8 = 8;

/// The cells of one column: a tag and the span of the value's text for each row.
struct Cells {
    name: String,
    tags: Vec<u8>,
    spans: Vec<(usize, usize)>,
}

struct Scanner<'a> {
    bytes: &'a [u8],
    at: usize,
    /// Set when `skip_value` passed a bare `NaN`.
    nan: bool,
}

impl<'a> Scanner<'a> {
    fn position(&self, at: usize) -> (usize, usize) {
        let before = &self.bytes[..at.min(self.bytes.len())];
        let line = before.iter().filter(|b| **b == b'\n').count() + 1;
        let start = before
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |found| found + 1);
        (line, at - start + 1)
    }

    fn error(&self, code: &'static str, message: impl Into<String>) -> CsvError {
        // An error at the very end, after the last line break, belongs to the last line.
        let mut at = self.at.min(self.bytes.len());
        while at > 0 && at == self.bytes.len() && matches!(self.bytes[at - 1], b'\n' | b'\r') {
            at -= 1;
        }
        let (line, column) = self.position(at);
        fault(code, message, line, column)
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.bytes.get(self.at) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn expect(&mut self, byte: u8) -> Result<(), CsvError> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.error("E_JSON_SYNTAX", format!("expected `{}`", char::from(byte))))
        }
    }

    /// Scans a string from its opening quote; returns the span between the quotes and whether it
    /// holds an escape.
    fn string(&mut self) -> Result<((usize, usize), bool), CsvError> {
        self.expect(b'"')?;
        let start = self.at;
        let mut escaped = false;
        loop {
            let Some(byte) = self.bytes.get(self.at).copied() else {
                return Err(self.error("E_JSON_SYNTAX", "a string is not closed"));
            };
            match byte {
                b'"' => {
                    let end = self.at;
                    self.at += 1;
                    return Ok(((start, end), escaped));
                }
                b'\\' => {
                    escaped = true;
                    self.at += 1;
                    match self.bytes.get(self.at) {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.at += 1;
                        }
                        Some(b'u') => {
                            self.at += 1;
                            for _ in 0..4 {
                                match self.bytes.get(self.at) {
                                    Some(digit) if digit.is_ascii_hexdigit() => self.at += 1,
                                    _ => {
                                        return Err(self.error(
                                            "E_JSON_SYNTAX",
                                            "a `\\u` escape needs four hexadecimal digits",
                                        ))
                                    }
                                }
                            }
                        }
                        _ => return Err(self.error("E_JSON_SYNTAX", "an unknown escape")),
                    }
                }
                0..=0x1f => {
                    return Err(self.error("E_JSON_SYNTAX", "a control character in a string"))
                }
                _ => self.at += 1,
            }
        }
    }

    /// Scans a number; returns whether it has a fraction or an exponent.
    fn number(&mut self) -> Result<bool, CsvError> {
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
            }
            _ => return Err(self.error("E_JSON_SYNTAX", "a number was expected")),
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            float = true;
            self.at += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("E_JSON_SYNTAX", "a digit must follow the point"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            float = true;
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("E_JSON_SYNTAX", "a digit must follow the exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        Ok(float)
    }

    fn word(&mut self, word: &[u8]) -> Result<(), CsvError> {
        if self.bytes[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(())
        } else {
            Err(self.error("E_JSON_SYNTAX", "an unexpected word"))
        }
    }

    /// Skips one value of any type, to check it; `depth` counts the containers around it.
    fn skip_value(&mut self, depth: usize) -> Result<(), CsvError> {
        if depth > MAX_DEPTH {
            return Err(self.error("E_JSON_DEPTH", "the document nests too deeply"));
        }
        self.skip_space();
        match self.peek() {
            Some(b'{') => {
                self.at += 1;
                self.skip_space();
                if self.peek() == Some(b'}') {
                    self.at += 1;
                    return Ok(());
                }
                loop {
                    self.skip_space();
                    self.string()?;
                    self.skip_space();
                    self.expect(b':')?;
                    self.skip_value(depth + 1)?;
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(());
                        }
                        _ => return Err(self.error("E_JSON_SYNTAX", "expected `,` or `}`")),
                    }
                }
            }
            Some(b'[') => {
                self.at += 1;
                self.skip_space();
                if self.peek() == Some(b']') {
                    self.at += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(());
                        }
                        _ => return Err(self.error("E_JSON_SYNTAX", "expected `,` or `]`")),
                    }
                }
            }
            Some(b'"') => self.string().map(|_| ()),
            Some(b't') => self.word(b"true"),
            Some(b'f') => self.word(b"false"),
            Some(b'n') => self.word(b"null"),
            Some(b'N') => {
                self.word(b"NaN")?;
                self.nan = true;
                Ok(())
            }
            Some(b'I') => Err(self.infinity()),
            Some(b'-') if self.bytes.get(self.at + 1) == Some(&b'I') => Err(self.infinity()),
            Some(b'-' | b'0'..=b'9') => self.number().map(|_| ()),
            _ => Err(self.error("E_JSON_SYNTAX", "a value was expected")),
        }
    }

    /// The error for a bare `Infinity` or `-Infinity` (the reader gives it the column and row).
    fn infinity(&self) -> CsvError {
        let from = self.at + usize::from(self.peek() == Some(b'-'));
        if self.bytes[from..].starts_with(b"Infinity") {
            self.error("E_JSON_INFINITY", "an infinity")
        } else {
            self.error("E_JSON_SYNTAX", "a value was expected")
        }
    }
}

/// The text a JSON string holds, its escapes decoded.
fn unescape(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let mut code = 0u32;
                for _ in 0..4 {
                    code = code * 16 + chars.next()?.to_digit(16)?;
                }
                if (0xD800..0xDC00).contains(&code) {
                    if chars.next()? != '\\' || chars.next()? != 'u' {
                        return None;
                    }
                    let mut low = 0u32;
                    for _ in 0..4 {
                        low = low * 16 + chars.next()?.to_digit(16)?;
                    }
                    if !(0xDC00..0xE000).contains(&low) {
                        return None;
                    }
                    out.push(char::from_u32(
                        0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00),
                    )?);
                } else {
                    out.push(char::from_u32(code)?);
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Reads the rows of a JSON array of objects (`lines` false) or of JSON lines.
pub fn read_columns(
    bytes: &[u8],
    lines: bool,
    nrows: Option<usize>,
    pack: Option<PackText>,
    meter: &mut Meter<'_>,
) -> Result<Vec<JsonColumn>, CsvError> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|found| {
        fault(
            "E_JSON_ENCODING",
            format!("not UTF-8 at byte {}", found.valid_up_to()),
            0,
            0,
        )
    })?;
    let mut account = Account::default();
    let out = read_rows(bytes, text, lines, nrows, pack, meter, &mut account);
    // What was charged is given back whether the read worked or not (the columns are dropped
    // here, or were handed on; either way the caller charges what it keeps).
    (meter.release)(account.charged);
    out
}

/// What a read has charged to the budget and not yet given back, and the cost of what it holds
/// that is not charged yet.
#[derive(Default)]
struct Account {
    charged: usize,
    pending: usize,
}

/// Bytes of memory counted for one cell of a column (its tag, its span and the slack of a
/// growing vector).
const CELL_COST: usize = 32;
/// Cost is charged when this much has built up, and always before a new column is made.
const CHARGE_STEP: usize = 1 << 16;

impl Account {
    /// Counts `bytes` more held memory, charging the budget when enough has built up.
    fn spend(&mut self, meter: &mut Meter<'_>, bytes: usize) -> Result<(), CsvError> {
        self.pending = self.pending.saturating_add(bytes);
        if self.pending >= CHARGE_STEP {
            let more = self.pending;
            if !(meter.charge)(more) {
                return Err(CsvError::Allocation(more));
            }
            self.charged = self.charged.saturating_add(more);
            self.pending = 0;
        }
        Ok(())
    }
}

fn read_rows(
    bytes: &[u8],
    text: &str,
    lines: bool,
    nrows: Option<usize>,
    pack: Option<PackText>,
    meter: &mut Meter<'_>,
    account: &mut Account,
) -> Result<Vec<JsonColumn>, CsvError> {
    let mut scanner = Scanner {
        bytes,
        at: 0,
        nan: false,
    };
    let mut columns: Vec<Cells> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut rows = 0usize;
    let limit = nrows.unwrap_or(usize::MAX);

    if !lines {
        scanner.skip_space();
        if scanner.peek() != Some(b'[') {
            return Err(scanner.error("E_JSON_SHAPE", "a records document is an array of objects"));
        }
        scanner.at += 1;
        scanner.skip_space();
        if scanner.peek() == Some(b']') {
            scanner.at += 1;
        } else {
            loop {
                scanner.skip_space();
                if rows >= limit {
                    break;
                }
                read_row(
                    &mut scanner,
                    text,
                    &mut columns,
                    &mut index,
                    rows,
                    true,
                    (meter, account),
                )?;
                rows += 1;
                checkpoint(meter, rows)?;
                scanner.skip_space();
                match scanner.peek() {
                    Some(b',') => scanner.at += 1,
                    Some(b']') => {
                        scanner.at += 1;
                        break;
                    }
                    _ => return Err(scanner.error("E_JSON_SYNTAX", "expected `,` or `]`")),
                }
            }
        }
        scanner.skip_space();
        if rows < limit && scanner.at < bytes.len() {
            return Err(scanner.error("E_JSON_SYNTAX", "text after the document"));
        }
    } else {
        loop {
            scanner.skip_space();
            if scanner.at >= bytes.len() || rows >= limit {
                break;
            }
            read_row(
                &mut scanner,
                text,
                &mut columns,
                &mut index,
                rows,
                false,
                (meter, account),
            )?;
            rows += 1;
            checkpoint(meter, rows)?;
        }
    }
    columns
        .into_iter()
        .map(|cells| finish(cells, text, rows, pack))
        .collect::<Result<Vec<_>, _>>()
}

fn checkpoint(meter: &mut Meter<'_>, rows: usize) -> Result<(), CsvError> {
    if rows.is_multiple_of(4096) && (meter.cancelled)() {
        return Err(CsvError::Cancelled);
    }
    Ok(())
}

/// Reads one object into the columns as row `row`.
/// An infinity read at the scanner, named by its column and row.
fn infinity_in(scanner: &Scanner<'_>, column: &str, row: usize) -> CsvError {
    named_infinity(scanner.infinity(), column, row)
}

fn named_infinity(found: CsvError, column: &str, row: usize) -> CsvError {
    match found {
        CsvError::Fault {
            code: "E_JSON_INFINITY",
            line,
            column: at,
            ..
        } => fault(
            "E_JSON_INFINITY",
            format!("column `{column}` row {row} holds an infinity, which a frame cannot hold"),
            line,
            at,
        ),
        other => other,
    }
}

/// The text of a nested value with each bare `NaN` (outside its strings) written as `null`.
fn nan_to_null(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut at = 0;
    let mut start = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'N' if bytes[at..].starts_with(b"NaN") => {
                out.push_str(&raw[start..at]);
                out.push_str("null");
                at += 3;
                start = at;
            }
            _ => at += 1,
        }
    }
    out.push_str(&raw[start.min(raw.len())..]);
    out
}

fn read_row(
    scanner: &mut Scanner<'_>,
    text: &str,
    columns: &mut Vec<Cells>,
    index: &mut HashMap<String, usize>,
    row: usize,
    in_array: bool,
    (meter, account): (&mut Meter<'_>, &mut Account),
) -> Result<(), CsvError> {
    if scanner.peek() != Some(b'{') {
        let what = if in_array {
            "an item of the array"
        } else {
            "a line"
        };
        return Err(scanner.error("E_JSON_SHAPE", format!("{what} is not a JSON object")));
    }
    scanner.at += 1;
    scanner.skip_space();
    if scanner.peek() == Some(b'}') {
        scanner.at += 1;
    } else {
        loop {
            scanner.skip_space();
            let ((from, to), escaped) = scanner.string()?;
            let key = &text[from..to];
            let found = if escaped {
                match unescape(key) {
                    Some(decoded) => index.get(decoded.as_str()).copied().ok_or(decoded),
                    None => return Err(scanner.error("E_JSON_SYNTAX", "a bad escape in a key")),
                }
            } else {
                index.get(key).copied().ok_or_else(|| key.to_owned())
            };
            let column = match found {
                Ok(column) => column,
                Err(name) => {
                    let column = columns.len();
                    // A new column holds a missing value for every row before this one: counted
                    // before they are made, so one new key on every line (a triangle of cells)
                    // stops at the limit, not after it.
                    account.spend(meter, row.saturating_mul(CELL_COST).saturating_add(256))?;
                    columns.push(Cells {
                        name: name.clone(),
                        tags: vec![NULL; row],
                        spans: vec![(0, 0); row],
                    });
                    index.insert(name, column);
                    column
                }
            };
            if columns[column].tags.len() > row {
                return Err(scanner.error("E_JSON_DUPLICATE", "an object has a key twice"));
            }
            scanner.skip_space();
            scanner.expect(b':')?;
            scanner.skip_space();
            let start = scanner.at;
            let cells = &mut columns[column];
            let tag = match scanner.peek() {
                Some(b'"') => {
                    let ((from, to), escaped) = scanner.string()?;
                    cells.spans.push((from, to));
                    cells.tags.push(if escaped { ESCAPED } else { STRING });
                    scanner.skip_space();
                    match scanner.peek() {
                        Some(b',') => {
                            scanner.at += 1;
                            continue;
                        }
                        Some(b'}') => {
                            scanner.at += 1;
                            break;
                        }
                        _ => return Err(scanner.error("E_JSON_SYNTAX", "expected `,` or `}`")),
                    }
                }
                Some(b'N') => {
                    scanner.word(b"NaN")?;
                    NULL
                }
                Some(b'I') => return Err(infinity_in(scanner, &columns[column].name, row)),
                Some(b'-') if scanner.bytes.get(scanner.at + 1) == Some(&b'I') => {
                    return Err(infinity_in(scanner, &columns[column].name, row));
                }
                Some(b'-' | b'0'..=b'9') => {
                    if scanner.number()? {
                        FLOAT
                    } else {
                        INT
                    }
                }
                Some(b't') => {
                    scanner.word(b"true")?;
                    TRUE
                }
                Some(b'f') => {
                    scanner.word(b"false")?;
                    FALSE
                }
                Some(b'n') => {
                    scanner.word(b"null")?;
                    NULL
                }
                Some(b'{' | b'[') => {
                    scanner.nan = false;
                    if let Err(found) = scanner.skip_value(1) {
                        return Err(named_infinity(found, &columns[column].name, row));
                    }
                    if scanner.nan {
                        NESTED_NAN
                    } else {
                        NESTED
                    }
                }
                _ => return Err(scanner.error("E_JSON_SYNTAX", "a value was expected")),
            };
            let cells = &mut columns[column];
            cells.spans.push((start, scanner.at));
            cells.tags.push(tag);
            scanner.skip_space();
            match scanner.peek() {
                Some(b',') => scanner.at += 1,
                Some(b'}') => {
                    scanner.at += 1;
                    break;
                }
                _ => return Err(scanner.error("E_JSON_SYNTAX", "expected `,` or `}`")),
            }
        }
    }
    // Every column gets a cell for this row, a missing value where the row has no such key.
    account.spend(meter, columns.len().saturating_mul(CELL_COST))?;
    for cells in columns.iter_mut() {
        if cells.tags.len() == row {
            cells.tags.push(NULL);
            cells.spans.push((0, 0));
        }
    }
    Ok(())
}

/// A column's final kind and storage from its cells.
/// The 1-based line and column (in characters) of the byte `offset` of `text`.
fn position_in(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    (line, before[start..].chars().count() + 1)
}

fn finish(
    cells: Cells,
    text: &str,
    rows: usize,
    pack: Option<PackText>,
) -> Result<JsonColumn, CsvError> {
    let mut counts = [0usize; 9];
    for tag in &cells.tags {
        counts[*tag as usize] += 1;
    }
    let ints = counts[INT as usize];
    let floats = counts[FLOAT as usize];
    let bools = counts[TRUE as usize] + counts[FALSE as usize];
    let strings = counts[STRING as usize] + counts[ESCAPED as usize];
    let nested = counts[NESTED as usize] + counts[NESTED_NAN as usize];
    let kinds = usize::from(ints + floats > 0) + usize::from(bools > 0) + usize::from(strings > 0);
    let valid: Vec<bool> = cells.tags.iter().map(|tag| *tag != NULL).collect();
    let empty = |kind| ColumnData {
        name: cells.name.clone(),
        kind,
        ints: Vec::new(),
        floats: Vec::new(),
        flags: Vec::new(),
        codes: Vec::new(),
        dictionary: Vec::new(),
        valid: valid.clone(),
        offsets: Vec::new(),
        data: Vec::new(),
    };
    let span = |row: usize| &text[cells.spans[row].0..cells.spans[row].1];
    let bad = |row: usize| {
        let (line, column) = position_in(text, cells.spans[row].0);
        fault(
            "E_JSON_SYNTAX",
            "a number does not fit a float",
            line,
            column,
        )
    };
    if nested > 0 || kinds > 1 {
        // The package reads these again: the JSON text of every value.
        let mut column = empty(Kind::Text);
        let mut dictionary: HashMap<&str, i64> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut codes = Vec::with_capacity(rows);
        let mut cleaned_seen = false;
        for row in 0..rows {
            if cells.tags[row] == NULL {
                codes.push(0);
                continue;
            }
            let raw = match cells.tags[row] {
                STRING | ESCAPED => &text[cells.spans[row].0 - 1..cells.spans[row].1 + 1],
                _ => span(row),
            };
            let code = if cells.tags[row] == NESTED_NAN {
                cleaned_seen = true;
                let cleaned = nan_to_null(raw);
                match order.iter().position(|seen| *seen == cleaned) {
                    Some(found) => found as i64,
                    None => {
                        order.push(cleaned);
                        order.len() as i64 - 1
                    }
                }
            } else if let Some(found) = dictionary.get(raw) {
                *found
            } else if let Some(found) = cleaned_seen
                .then(|| order.iter().position(|seen| seen == raw))
                .flatten()
            {
                found as i64
            } else {
                order.push(raw.to_owned());
                dictionary.insert(raw, order.len() as i64 - 1);
                order.len() as i64 - 1
            };
            codes.push(code);
        }
        column.codes = codes;
        column.dictionary = order;
        return Ok((column, true));
    }
    let raw_of = |row: usize| -> &[u8] {
        if cells.tags[row] == NULL {
            b""
        } else {
            &text.as_bytes()[cells.spans[row].0..cells.spans[row].1]
        }
    };
    if strings > 0 {
        let mut column = empty(Kind::Text);
        if let Some(pack) = pack.filter(|pack| pack.begin(rows, raw_of)) {
            column.offsets.reserve(rows + 1);
            column.offsets.push(0);
            for row in 0..rows {
                match cells.tags[row] {
                    NULL => {}
                    STRING => column.data.extend_from_slice(span(row).as_bytes()),
                    _ => {
                        let decoded = unescape(span(row)).ok_or_else(|| {
                            let (line, column) = position_in(text, cells.spans[row].0);
                            fault("E_JSON_SYNTAX", "a bad escape in a string", line, column)
                        })?;
                        column.data.extend_from_slice(decoded.as_bytes());
                    }
                }
                column.offsets.push(column.data.len() as i64);
            }
            settle_packed(&mut column, pack);
            // A column of no present value still has one entry, as the dictionary reading gives.
            if column.offsets.is_empty() && column.dictionary.is_empty() {
                column.dictionary.push(String::new());
            }
            return Ok((column, false));
        }
        let mut dictionary: HashMap<String, i64> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut codes = Vec::with_capacity(rows);
        for row in 0..rows {
            let tag = cells.tags[row];
            if tag == NULL {
                codes.push(0);
                continue;
            }
            let raw = span(row);
            let code = if tag == STRING {
                match dictionary.get(raw) {
                    Some(code) => *code,
                    None => {
                        order.push(raw.to_owned());
                        dictionary.insert(raw.to_owned(), order.len() as i64 - 1);
                        order.len() as i64 - 1
                    }
                }
            } else {
                let decoded = unescape(raw).ok_or_else(|| {
                    let (line, column) = position_in(text, cells.spans[row].0);
                    fault("E_JSON_SYNTAX", "a bad escape in a string", line, column)
                })?;
                match dictionary.get(&decoded) {
                    Some(code) => *code,
                    None => {
                        order.push(decoded.clone());
                        dictionary.insert(decoded, order.len() as i64 - 1);
                        order.len() as i64 - 1
                    }
                }
            };
            codes.push(code);
        }
        if order.is_empty() {
            order.push(String::new());
        }
        column.codes = codes;
        column.dictionary = order;
        return Ok((column, false));
    }
    if bools > 0 {
        let mut column = empty(Kind::Bool);
        column.flags = cells.tags.iter().map(|tag| *tag == TRUE).collect();
        return Ok((column, false));
    }
    if floats > 0 {
        let mut column = empty(Kind::F64);
        let mut values = Vec::with_capacity(rows);
        for row in 0..rows {
            if cells.tags[row] == NULL {
                values.push(0.0);
                continue;
            }
            let value: f64 = span(row).parse().map_err(|_| bad(row))?;
            if !value.is_finite() {
                return Err(bad(row));
            }
            values.push(value);
        }
        column.floats = values;
        return Ok((column, false));
    }
    if rows > 0 && counts[NULL as usize] == rows {
        // Every cell is `null` or `NaN`: a column of missing numbers, which pandas reads as `float64`.
        let mut column = empty(Kind::F64);
        column.floats = vec![0.0; rows];
        return Ok((column, false));
    }
    let mut column = empty(Kind::I64);
    let mut values = Vec::with_capacity(rows);
    let mut wide = false;
    for row in 0..rows {
        if cells.tags[row] == NULL {
            values.push(0);
            continue;
        }
        match span(row).parse::<i64>() {
            Ok(value) => values.push(value),
            Err(_) => {
                wide = true;
                break;
            }
        }
    }
    if wide {
        // An integer beyond the 64-bit range makes the column floating point.
        let mut column = empty(Kind::F64);
        let mut values = Vec::with_capacity(rows);
        for row in 0..rows {
            if cells.tags[row] == NULL {
                values.push(0.0);
                continue;
            }
            let value: f64 = span(row).parse().map_err(|_| bad(row))?;
            if !value.is_finite() {
                return Err(bad(row));
            }
            values.push(value);
        }
        column.floats = values;
        return Ok((column, false));
    }
    column.ints = values;
    Ok((column, false))
}

// ---- writing rows ------------------------------------------------------------------------------

/// `repr` of a finite float as Python writes it: the shortest digits that read back, plain
/// between 1e-4 and 1e16, otherwise `d.ddde+XX`.
pub fn python_repr(value: f64, out: &mut String) {
    if value == 0.0 {
        out.push_str(if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        });
        return;
    }
    let shown = format!("{value:e}");
    let (mantissa, exponent) = shown.split_once('e').expect("exponent form");
    let exponent: i32 = exponent.parse().expect("exponent");
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if negative {
        out.push('-');
    }
    if (-4..16).contains(&exponent) {
        if exponent >= 0 {
            let whole = exponent as usize + 1;
            if digits.len() <= whole {
                out.push_str(&digits);
                for _ in digits.len()..whole {
                    out.push('0');
                }
                out.push_str(".0");
            } else {
                out.push_str(&digits[..whole]);
                out.push('.');
                out.push_str(&digits[whole..]);
            }
        } else {
            out.push_str("0.");
            for _ in 0..(-exponent - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            out.push('0');
        }
        out.push_str(&magnitude.to_string());
    }
}

/// C's `%.{precision}g` of a positive finite float.
fn general(value: f64, precision: usize, out: &mut String) {
    let precision = precision.max(1);
    let shown = format!("{:.*e}", precision - 1, value);
    let (mantissa, exponent) = shown.split_once('e').expect("exponent form");
    let exponent: i32 = exponent.parse().expect("exponent");
    if exponent < -4 || exponent >= precision as i32 {
        let mut mantissa = mantissa.to_owned();
        if mantissa.contains('.') {
            while mantissa.ends_with('0') {
                mantissa.pop();
            }
            if mantissa.ends_with('.') {
                mantissa.pop();
            }
        }
        out.push_str(&mantissa);
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            out.push('0');
        }
        out.push_str(&magnitude.to_string());
    } else {
        let places = (precision as i32 - 1 - exponent).max(0) as usize;
        let mut fixed = format!("{value:.places$}");
        if fixed.contains('.') {
            while fixed.ends_with('0') {
                fixed.pop();
            }
            if fixed.ends_with('.') {
                fixed.pop();
            }
        }
        out.push_str(&fixed);
    }
}

/// A finite float as pandas' JSON encoder writes it with `precision` decimals.
pub fn json_float(value: f64, precision: usize, out: &mut String) {
    let negative = value < 0.0;
    let x = value.abs();
    if x == 0.0 {
        out.push_str(if precision == 0 { "0" } else { "0.0" });
        return;
    }
    if negative {
        out.push('-');
    }
    if !(1.0e-15..=1.0e16).contains(&x) {
        general(x, precision, out);
        return;
    }
    let mut scale = 1.0f64;
    for _ in 0..precision {
        scale *= 10.0;
    }
    let mut whole = x.floor() as i64;
    let diff = x - whole as f64;
    let scaled = diff * scale;
    let mut frac = scaled.floor() as i64;
    let rest = scaled - frac as f64;
    if rest > 0.5 || (rest == 0.5 && (frac == 0 || frac % 2 == 1)) {
        frac += 1;
    }
    if frac >= scale as i64 {
        frac = 0;
        whole += 1;
    }
    out.push_str(&whole.to_string());
    if frac == 0 {
        if precision != 0 {
            out.push_str(".0");
        }
        return;
    }
    let digits = format!("{frac:0precision$}");
    out.push('.');
    out.push_str(digits.trim_end_matches('0'));
}

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

fn list_of<'v>(value: &'v Value, what: &str, span: Span) -> Result<&'v [Value], RuntimeError> {
    match value {
        Value::List(items) => Ok(items.as_slice()),
        _ => Err(invalid(what, span)),
    }
}

fn texts_of(value: &Value, span: Span) -> Result<Vec<&str>, RuntimeError> {
    list_of(value, "expected List[Text]", span)?
        .iter()
        .map(|item| match item {
            Value::Text(text) => Ok(text.as_ref()),
            _ => Err(invalid("expected List[Text]", span)),
        })
        .collect()
}

fn arrays_of<'v>(
    value: &'v Value,
    what: &str,
    span: Span,
) -> Result<Vec<&'v ArrayData>, RuntimeError> {
    list_of(value, what, span)?
        .iter()
        .map(|item| match item {
            Value::Array(array) => Ok(&array.data),
            _ => Err(invalid(what, span)),
        })
        .collect()
}

/// One column's storage, borrowed for the render.
struct Source<'v> {
    mode: i64,
    ints: &'v [i64],
    floats: &'v [f64],
    flags: &'v [bool],
    codes: &'v [i64],
    valid: &'v [bool],
    entries: Vec<&'v str>,
    prefix: &'v str,
}

/// The operand `at` of a list of arrays, or an empty slice for -1.
fn pick<'v, T>(
    list: &[&'v ArrayData],
    at: i64,
    take: impl Fn(&'v ArrayData) -> Option<&'v [T]>,
    what: &str,
    span: Span,
) -> Result<&'v [T], RuntimeError> {
    if at < 0 {
        return Ok(&[]);
    }
    let data = list
        .get(at as usize)
        .ok_or_else(|| invalid("a column index is outside its list", span))?;
    take(data).ok_or_else(|| invalid(what, span))
}

fn run_render(operands: &[Value], budget: &Budget, span: Span) -> Result<Value, RuntimeError> {
    let ints = arrays_of(&operands[0], "expected List[Array[i64]]", span)?;
    let floats = arrays_of(&operands[1], "expected List[Array[f64]]", span)?;
    let flags = arrays_of(&operands[2], "expected List[Array[bool]]", span)?;
    let entries = list_of(&operands[3], "expected List[List[Text]]", span)?;
    let texts = texts_of(&operands[4], span)?;
    // `ints[0]` is the control array: from, to, digits, the column count, then six numbers for each column (mode and the
    // positions in `ints`, `floats`, `flags`, `ints` (codes) and `flags` (mask) of its storage, -1 for none).
    let Some(ArrayData::I64(control)) = ints.first().copied() else {
        return Err(invalid("render_rows needs a control array", span));
    };
    if control.len() < 4 {
        return Err(invalid("render_rows control array is too short", span));
    }
    let (from, to, precision) = (control[0], control[1], control[2]);
    let n = usize::try_from(control[3]).map_err(|_| invalid("a negative column count", span))?;
    if control.len() != 4 + 6 * n || entries.len() != n || texts.len() != 5 + n {
        return Err(invalid(
            "render_rows operands disagree on the column count",
            span,
        ));
    }
    if from < 0 || to < from {
        return Err(invalid("render_rows rows are out of order", span));
    }
    let (from, to) = (from as usize, to as usize);
    let mut sources = Vec::with_capacity(n);
    for column in 0..n {
        let at = 4 + 6 * column;
        let mode = control[at];
        let int_data = pick(
            &ints,
            control[at + 1],
            |d| match d {
                ArrayData::I64(v) => Some(v.as_slice()),
                _ => None,
            },
            "expected Array[i64]",
            span,
        )?;
        let float_data = pick(
            &floats,
            control[at + 2],
            |d| match d {
                ArrayData::F64(v) => Some(v.as_slice()),
                _ => None,
            },
            "expected Array[f64]",
            span,
        )?;
        let flag_data = pick(
            &flags,
            control[at + 3],
            |d| match d {
                ArrayData::Bool(v) => Some(v.as_slice()),
                _ => None,
            },
            "expected Array[bool]",
            span,
        )?;
        let code_data = pick(
            &ints,
            control[at + 4],
            |d| match d {
                ArrayData::I64(v) => Some(v.as_slice()),
                _ => None,
            },
            "expected Array[i64]",
            span,
        )?;
        let valid_data = pick(
            &flags,
            control[at + 5],
            |d| match d {
                ArrayData::Bool(v) => Some(v.as_slice()),
                _ => None,
            },
            "expected Array[bool]",
            span,
        )?;
        let needs = match mode {
            0 => 0,
            1 => code_data.len(),
            2 => int_data.len(),
            3 | 4 => float_data.len(),
            5 => flag_data.len(),
            // text held as offsets and bytes: `ints` is the offsets, and the one entry is the
            // text of the rows asked for
            6 => int_data.len().saturating_sub(1),
            _ => return Err(invalid("an unknown render mode", span)),
        };
        let entry_texts = texts_of(&entries[column], span)?;
        if mode == 0 && entry_texts.len() < to - from {
            return Err(invalid(
                "a rendered column is shorter than the rows asked for",
                span,
            ));
        }
        if mode != 0 && needs < to {
            return Err(invalid("a column is shorter than the rows asked for", span));
        }
        if !valid_data.is_empty() && valid_data.len() < to {
            return Err(invalid("a mask is shorter than the rows asked for", span));
        }
        sources.push(Source {
            mode,
            ints: int_data,
            floats: float_data,
            flags: flag_data,
            codes: code_data,
            valid: valid_data,
            entries: entry_texts,
            prefix: texts[5 + column],
        });
    }
    let (open, close, separator, row_end, missing) =
        (texts[0], texts[1], texts[2], texts[3], texts[4]);
    let rows = to - from;
    // What the text will take, counted before any of it is made: the fixed parts of every row
    // (at least one byte, so that a row of nothing still counts), up to 24 characters for a
    // number, and the text of the entries (exactly for a column of ready text, at most the
    // longest entry for each row of a dictionary or flag column).
    let mut entry_bytes = 0usize;
    for source in &sources {
        entry_bytes = entry_bytes.saturating_add(match source.mode {
            0 => source.entries[..rows]
                .iter()
                .fold(0usize, |sum, text| sum.saturating_add(text.len())),
            6 => source.entries.iter().map(|t| t.len()).sum(),
            1 | 5 => rows.saturating_mul(source.entries.iter().map(|t| t.len()).max().unwrap_or(0)),
            _ => 0,
        });
    }
    let estimate = rows
        .saturating_mul(
            1 + open.len()
                + close.len()
                + row_end.len()
                + n.saturating_mul(24 + separator.len())
                + sources
                    .iter()
                    .map(|source| source.prefix.len())
                    .sum::<usize>(),
        )
        .saturating_add(entry_bytes);
    charge_allocation(budget, estimate.saturating_mul(2), span)?;
    let mut out = String::with_capacity(estimate);
    let mut buffer = itoa_buffer();
    for row in from..to {
        if (row - from) % 4096 == 0 && budget.is_cancelled() {
            budget.refund_allocation(estimate.saturating_mul(2));
            return Err(cancelled_error(budget, true, span));
        }
        out.push_str(open);
        for (at, source) in sources.iter().enumerate() {
            if at > 0 {
                out.push_str(separator);
            }
            out.push_str(source.prefix);
            if source.mode == 0 {
                out.push_str(source.entries[row - from]);
                continue;
            }
            if !source.valid.is_empty() && !source.valid[row] {
                out.push_str(missing);
                continue;
            }
            match source.mode {
                6 => {
                    let base = source.ints[from];
                    let cell = source.entries.first().and_then(|text| {
                        let at = usize::try_from(source.ints[row].checked_sub(base)?).ok()?;
                        let end = usize::try_from(source.ints[row + 1].checked_sub(base)?).ok()?;
                        text.get(at..end)
                    });
                    match cell {
                        Some(cell) => out.push_str(cell),
                        None => {
                            return Err(invalid("a text's bytes are outside the text given", span))
                        }
                    }
                }
                1 => match usize::try_from(source.codes[row])
                    .ok()
                    .and_then(|code| source.entries.get(code))
                {
                    Some(text) => out.push_str(text),
                    None => return Err(invalid("a text code is outside its dictionary", span)),
                },
                2 => push_int(&mut out, source.ints[row], &mut buffer),
                3 => {
                    let value = source.floats[row];
                    if value.is_nan() {
                        out.push_str(missing);
                    } else if value.is_infinite() {
                        out.push_str(if value < 0.0 { "-inf" } else { "inf" });
                    } else {
                        python_repr(value, &mut out);
                    }
                }
                4 => {
                    let value = source.floats[row];
                    if value.is_finite() {
                        json_float(value, precision.clamp(0, 15) as usize, &mut out);
                    } else {
                        out.push_str(missing);
                    }
                }
                _ => {
                    let at = usize::from(source.flags[row]);
                    out.push_str(source.entries.get(at).copied().unwrap_or(""));
                }
            }
        }
        out.push_str(close);
        out.push_str(row_end);
    }
    budget.refund_allocation(estimate.saturating_mul(2));
    charge_allocation(budget, out.len(), span)?;
    Ok(Value::Text(out.as_str().into()))
}

fn itoa_buffer() -> String {
    String::with_capacity(24)
}

fn push_int(out: &mut String, value: i64, buffer: &mut String) {
    use std::fmt::Write;
    buffer.clear();
    let _ = write!(buffer, "{value}");
    out.push_str(buffer);
}

// ---- the operations -----------------------------------------------------------------------------

/// Runs `JsonReadColumns` and `RenderRows`.
pub fn run_json(
    function: FramesFunction,
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    match function {
        FramesFunction::RenderRows => run_render(operands, budget, span),
        _ => Err(invalid("not a JSON function", span)),
    }
}

/// What `JsonReadColumns` is asked: `lines`, `nrows` and how to hold text.
pub type ReadOptions = (bool, Option<usize>, Option<PackText>);

/// The options of `JsonReadColumns`: `lines` (`true`), `nrows` (a count; absent for all) and
/// `frames.pack_text` (see [`PackText`]).
pub fn read_options(value: &Value, span: Span) -> Result<ReadOptions, RuntimeError> {
    let Value::Map(map) = value else {
        return Err(invalid("JSON options must be Map[Text, Text]", span));
    };
    let mut lines = false;
    let mut nrows = None;
    let mut pack = None;
    for (key, value) in map.iter() {
        let Value::Text(value) = value else {
            return Err(invalid("JSON options must be Map[Text, Text]", span));
        };
        match key.as_ref() {
            "lines" => lines = value.as_ref() == "true",
            "nrows" => nrows = value.parse::<usize>().ok(),
            "frames.pack_text" => pack = PackText::parse(value),
            _ => {}
        }
    }
    Ok((lines, nrows, pack))
}

/// The columns as the program sees them: a list of `CsvColumn` records.
pub fn columns_value(columns: Vec<JsonColumn>) -> Value {
    use guion_model::{ArrayValue, Shared};
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    Value::from_list_items(
        columns
            .into_iter()
            .map(|(mut column, raw)| {
                let kind = hand_over_packed(&mut column).unwrap_or(if raw {
                    "json"
                } else {
                    column.kind.name()
                });
                Value::Record(
                    "CsvColumn".into(),
                    Shared::new(vec![
                        Value::Text(column.name.into()),
                        Value::Text(kind.into()),
                        array(ArrayData::I64(column.ints)),
                        array(ArrayData::F64(column.floats)),
                        array(ArrayData::Bool(column.flags)),
                        array(ArrayData::I64(column.codes)),
                        Value::from_list_items(
                            column
                                .dictionary
                                .into_iter()
                                .map(|text| Value::Text(text.into()))
                                .collect(),
                        ),
                        array(ArrayData::Bool(column.valid)),
                    ]),
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, lines: bool) -> Result<Vec<JsonColumn>, CsvError> {
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        read_columns(text.as_bytes(), lines, None, None, &mut meter)
    }

    fn repr(value: f64) -> String {
        let mut out = String::new();
        python_repr(value, &mut out);
        out
    }

    fn json(value: f64, precision: usize) -> String {
        let mut out = String::new();
        json_float(value, precision, &mut out);
        out
    }

    #[test]
    fn python_repr_matches_python() {
        let cases = [
            (1.0, "1.0"),
            (0.1, "0.1"),
            (-2.5, "-2.5"),
            (100.0, "100.0"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.5e-7, "1.5e-07"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (123456789.125, "123456789.125"),
            (1e22, "1e+22"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (-0.0, "-0.0"),
        ];
        for (value, expected) in cases {
            assert_eq!(repr(value), expected, "{value}");
        }
    }

    #[test]
    fn json_floats_match_the_pandas_encoder() {
        let cases = [
            (0.1, 10, "0.1"),
            (1.0 / 3.0, 10, "0.3333333333"),
            (2.0 / 3.0, 10, "0.6666666667"),
            (1e-5, 10, "0.00001"),
            (1e-10, 10, "0.0000000001"),
            (1.5e-11, 10, "0.0"),
            (123_456_789.123_456_79, 10, "123456789.123456791"),
            (1e15, 10, "1000000000000000.0"),
            (1e16, 10, "10000000000000000.0"),
            (1e17, 10, "1e+17"),
            (1e20, 10, "1e+20"),
            (1e-300, 10, "1e-300"),
            (-1.5, 10, "-1.5"),
            (2.5, 0, "3"),
            (0.5, 0, "1"),
            (1.5, 0, "2"),
            (0.25, 1, "0.2"),
            (0.125, 2, "0.12"),
            (0.375, 2, "0.38"),
            (0.0, 10, "0.0"),
            (0.0, 0, "0"),
            (100.0, 0, "100"),
        ];
        for (value, precision, expected) in cases {
            assert_eq!(json(value, precision), expected, "{value} at {precision}");
        }
    }

    #[test]
    fn records_become_typed_columns() {
        let columns = read(
            r#"[{"a":1,"b":"x","c":1.5},{"a":2,"b":null,"c":2},{"b":"y\u00e9\n"}]"#,
            false,
        )
        .unwrap();
        let (a, raw) = &columns[0];
        assert!(!raw);
        assert_eq!((a.name.as_str(), a.kind), ("a", Kind::I64));
        assert_eq!(a.ints, vec![1, 2, 0]);
        assert_eq!(a.valid, vec![true, true, false]);
        let (b, _) = &columns[1];
        assert_eq!(b.kind, Kind::Text);
        assert_eq!(b.dictionary, vec!["x".to_owned(), "yé\n".to_owned()]);
        assert_eq!(b.valid, vec![true, false, true]);
        let (c, _) = &columns[2];
        assert_eq!(c.kind, Kind::F64);
        assert_eq!(c.floats, vec![1.5, 2.0, 0.0]);
    }

    #[test]
    fn keys_keep_the_order_they_are_first_seen_in() {
        let columns = read("{\"z\":1}\n{\"a\":2,\"z\":3}\n\n{\"m\":true}\n", true).unwrap();
        let names: Vec<&str> = columns.iter().map(|(c, _)| c.name.as_str()).collect();
        assert_eq!(names, vec!["z", "a", "m"]);
        assert_eq!(columns[2].0.kind, Kind::Bool);
        assert_eq!(columns[2].0.valid, vec![false, false, true]);
    }

    #[test]
    fn nested_and_mixed_values_come_back_as_json_text() {
        let columns = read(
            r#"[{"a":[1,2],"b":1},{"a":{"x":1},"b":"s"},{"a":null,"b":true}]"#,
            false,
        )
        .unwrap();
        let (a, raw) = &columns[0];
        assert!(raw);
        assert_eq!(
            a.dictionary,
            vec!["[1,2]".to_owned(), "{\"x\":1}".to_owned()]
        );
        assert_eq!(a.valid, vec![true, true, false]);
        let (b, raw) = &columns[1];
        assert!(raw);
        assert_eq!(
            b.dictionary,
            vec!["1".to_owned(), "\"s\"".to_owned(), "true".to_owned()]
        );
    }

    #[test]
    fn a_nan_is_missing_and_an_infinity_is_an_error_naming_column_and_row() {
        for lines in [false, true] {
            let join = |rows: &[&str]| {
                if lines {
                    rows.join("\n")
                } else {
                    format!("[{}]", rows.join(","))
                }
            };
            let columns = read(
                &join(&[r#"{"a":1.5,"b":NaN}"#, r#"{"a":NaN,"b":2}"#]),
                lines,
            )
            .unwrap();
            let (a, _) = &columns[0];
            assert_eq!(a.valid, vec![true, false]);
            assert_eq!(a.floats[0], 1.5);
            let (b, _) = &columns[1];
            assert_eq!(b.valid, vec![false, true]);
            assert_eq!(b.ints[1], 2);
            for token in ["Infinity", "-Infinity"] {
                let text = join(&[
                    r#"{"a":1}"#.to_owned().as_str(),
                    &format!(r#"{{"a":1,"b":{token}}}"#),
                ]);
                match read(&text, lines) {
                    Err(CsvError::Fault { code, message, .. }) => {
                        assert_eq!(code, "E_JSON_INFINITY");
                        assert!(message.contains("column `b` row 1"), "{message}");
                    }
                    other => panic!("{other:?}"),
                }
                let nested = join(&[&format!(r#"{{"a":[1,{token}]}}"#)]);
                match read(&nested, lines) {
                    Err(CsvError::Fault { code, message, .. }) => {
                        assert_eq!(code, "E_JSON_INFINITY");
                        assert!(message.contains("column `a` row 0"), "{message}");
                    }
                    other => panic!("{other:?}"),
                }
            }
            // a word that is not one of the three is a syntax error
            assert!(read(&join(&[r#"{"a":Infinit}"#]), lines).is_err());
            assert!(read(&join(&[r#"{"a":Nan}"#]), lines).is_err());
            // NaN inside a nested value is read as null, and a string that says NaN is left alone
            let columns = read(
                &join(&[
                    r#"{"a":[1,NaN,"NaN"],"b":{"c":NaN}}"#,
                    r#"{"a":[1,null,"NaN"],"b":null}"#,
                ]),
                lines,
            )
            .unwrap();
            let (a, _) = &columns[0];
            assert_eq!(a.dictionary, vec![r#"[1,null,"NaN"]"#.to_owned()]);
            assert_eq!(a.codes, vec![0, 0]);
            let (b, _) = &columns[1];
            assert_eq!(b.dictionary, vec![r#"{"c":null}"#.to_owned()]);
        }
    }

    #[test]
    fn big_integers_make_a_float_column() {
        let columns = read(r#"[{"a":1},{"a":18446744073709551616}]"#, false).unwrap();
        assert_eq!(columns[0].0.kind, Kind::F64);
        assert_eq!(columns[0].0.floats[0], 1.0);
    }

    #[test]
    fn bad_documents_are_errors_not_faults() {
        for text in [
            "",
            "[",
            "[1]",
            "{}",
            "[{\"a\":1,}]",
            "[{\"a\":1}",
            "[{\"a\":tru}]",
            "[{\"a\":01}]",
            "[{\"a\":\"\\q\"}]",
            "[{\"a\":\"\\ud800\"}]",
            "[{\"a\":1,\"a\":2}]",
            "[{\"a\":1}] x",
            "[{\"a\":\"line\nbreak\"}]",
            "[{\"a\":1e999}]",
        ] {
            assert!(read(text, false).is_err(), "{text:?}");
        }
        assert!(read("{\"a\":1}\nnot json\n", true).is_err());
        let deep = format!("[{{\"a\":{}{}}}]", "[".repeat(500), "]".repeat(500));
        assert!(matches!(
            read(&deep, false),
            Err(CsvError::Fault {
                code: "E_JSON_DEPTH",
                ..
            })
        ));
        assert!(read("\u{feff}[{\"a\":1}]", false).is_ok());
    }

    /// Reads with a budget of `limit` bytes; returns the answer and how many bytes were charged
    /// and not given back.
    fn read_limited(
        text: &[u8],
        lines: bool,
        limit: usize,
    ) -> (Result<Vec<JsonColumn>, CsvError>, usize, usize) {
        let held = std::cell::Cell::new(0usize);
        let peak = std::cell::Cell::new(0usize);
        let mut charge = |bytes: usize| {
            if held.get() + bytes > limit {
                return false;
            }
            held.set(held.get() + bytes);
            peak.set(peak.get().max(held.get()));
            true
        };
        let mut release = |bytes: usize| held.set(held.get() - bytes);
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        let out = read_columns(text, lines, None, None, &mut meter);
        (out, held.get(), peak.get())
    }

    /// One line with many keys and then many `{}` lines: every column grows by a missing value
    /// on every line, so the memory is lines times keys, from a small file (review H4).
    #[test]
    fn many_keys_then_empty_lines_stop_at_the_memory_limit() {
        let mut text = String::from("{");
        for key in 0..40_000 {
            if key > 0 {
                text.push(',');
            }
            text.push_str(&format!("\"k{key}\":1"));
        }
        text.push_str("}\n");
        for _ in 0..4000 {
            text.push_str("{}\n");
        }
        let (out, held, peak) = read_limited(text.as_bytes(), true, 64 << 20);
        assert!(matches!(out, Err(CsvError::Allocation(_))));
        assert_eq!(held, 0, "what a failed read charged is given back");
        assert!(peak <= 64 << 20);
    }

    /// One new key on every line makes the file's columns a triangle of missing values.
    #[test]
    fn a_new_key_on_every_line_stops_at_the_memory_limit() {
        let mut text = String::new();
        for key in 0..30_000 {
            text.push_str(&format!("{{\"k{key}\":1}}\n"));
        }
        let (out, held, _) = read_limited(text.as_bytes(), true, 64 << 20);
        assert!(matches!(out, Err(CsvError::Allocation(_))));
        assert_eq!(held, 0);
        // The same lines with room to spare read.
        let small: String = text
            .lines()
            .take(300)
            .map(|line| format!("{line}\n"))
            .collect();
        let (out, held, _) = read_limited(small.as_bytes(), true, 64 << 20);
        assert!(out.is_ok());
        assert_eq!(held, 0);
    }

    #[test]
    fn a_read_that_fails_part_way_gives_back_what_it_charged() {
        let mut text = String::from("[");
        for row in 0..9000 {
            text.push_str(&format!("{{\"a\":{row},\"b\":\"x\"}},"));
        }
        text.push_str("{\"a\":");
        let (out, held, peak) = read_limited(text.as_bytes(), false, 64 << 20);
        assert!(out.is_err());
        assert!(peak > 0);
        assert_eq!(held, 0);
    }

    #[test]
    fn nrows_stops_early() {
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        let columns = read_columns(
            b"{\"a\":1}\n{\"a\":2}\nnot json\n",
            true,
            Some(2),
            None,
            &mut meter,
        )
        .unwrap();
        assert_eq!(columns[0].0.ints, vec![1, 2]);
    }
}
