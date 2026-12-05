//! `json_project_columns`: reads the rows of a JSON document straight into columns, without
//! building the whole document, and with limits on items, nesting and integer size.

use std::{borrow::Cow, collections::HashMap, collections::HashSet};

use guion_json::{Code, Duplicates, Parser, Start, Value, ValueBuilder};
use guion_model::JsonErrorValue;

use crate::json_decode::source_position;

const INLINE_OBJECT_KEYS: usize = 4;
const MAX_DEPTH: usize = 64;

struct SeenKeys<'de> {
    inline: [Option<Cow<'de, str>>; INLINE_OBJECT_KEYS],
    inline_len: usize,
    overflow: Option<HashSet<Cow<'de, str>>>,
}

impl<'de> SeenKeys<'de> {
    fn new() -> Self {
        Self {
            inline: std::array::from_fn(|_| None),
            inline_len: 0,
            overflow: None,
        }
    }

    fn insert(&mut self, key: Cow<'de, str>) -> bool {
        if let Some(overflow) = &mut self.overflow {
            return overflow.insert(key);
        }
        if self.inline[..self.inline_len]
            .iter()
            .flatten()
            .any(|existing| existing.as_ref() == key.as_ref())
        {
            return false;
        }
        if self.inline_len < INLINE_OBJECT_KEYS {
            self.inline[self.inline_len] = Some(key);
            self.inline_len += 1;
            return true;
        }

        let mut overflow = HashSet::with_capacity(INLINE_OBJECT_KEYS * 2);
        for existing in &mut self.inline {
            if let Some(existing) = existing.take() {
                overflow.insert(existing);
            }
        }
        let inserted = overflow.insert(key);
        self.overflow = Some(overflow);
        inserted
    }
}

#[derive(Clone, Copy)]
enum Mode {
    SearchPath(usize),
    Rows,
    Row,
    Ignore,
}

/// Why reading stopped.
enum Failure {
    /// The parser's own error, with its position.
    Parse(guion_json::Error),
    /// A limit or shape error that is not positioned yet: its position is where the parser is when
    /// the enclosing array or object has been closed (or given up on).
    Unpositioned { code: &'static str, message: String },
    /// A limit or shape error with its position.
    Fault {
        code: &'static str,
        message: String,
        line: usize,
        column: usize,
    },
    /// An object repeated a key; `offset` is where the second copy starts.
    Duplicate { key: String, offset: usize },
}

impl From<guion_json::Error> for Failure {
    fn from(error: guion_json::Error) -> Self {
        Failure::Parse(error)
    }
}

type Outcome = Result<(), Failure>;

struct State<'f> {
    path: Vec<String>,
    fields: Vec<String>,
    field_indices: HashMap<String, usize>,
    columns: Vec<Vec<Value>>,
    row_values: Vec<Option<Value>>,
    found_rows: bool,
    items: usize,
    max_items: usize,
    max_integer_digits: usize,
    source: &'f str,
}

fn unpositioned(code: &'static str, message: &str) -> Failure {
    Failure::Unpositioned {
        code,
        message: message.to_owned(),
    }
}

fn positioned(parser: &Parser<'_>, code: &'static str, message: &str) -> Failure {
    let (line, column) = parser.position();
    Failure::Fault {
        code,
        message: message.to_owned(),
        line,
        column,
    }
}

impl State<'_> {
    fn add_items(&mut self, count: usize) -> Outcome {
        self.items = self.items.saturating_add(count);
        if self.items > self.max_items {
            return Err(unpositioned(
                "R_COLLECTION_LIMIT",
                "JSON collection exceeds the configured item limit",
            ));
        }
        Ok(())
    }

    fn check_depth(&self, depth: usize) -> Outcome {
        if depth > MAX_DEPTH {
            return Err(unpositioned(
                "R_JSON_DEPTH",
                "JSON nesting exceeds 64 levels",
            ));
        }
        Ok(())
    }

    fn check_integer(&self, digits: usize) -> Outcome {
        if digits > self.max_integer_digits {
            return Err(unpositioned(
                "R_INTEGER_LIMIT",
                "JSON integer exceeds the configured digit limit",
            ));
        }
        Ok(())
    }
}

pub fn project_columns(
    source: &str,
    path: Vec<String>,
    fields: Vec<String>,
    max_items: usize,
    max_integer_digits: usize,
) -> Result<Value, JsonErrorValue> {
    let mut field_indices = HashMap::with_capacity(fields.len());
    for (index, field) in fields.iter().enumerate() {
        if field_indices.insert(field.clone(), index).is_some() {
            return Err(json_error(
                "R_JSON_FIELD",
                format!("JSON projection repeats field {field:?}"),
                1,
                1,
            ));
        }
    }
    let columns = (0..fields.len()).map(|_| Vec::new()).collect();
    let row_values = std::iter::repeat_with(|| None).take(fields.len()).collect();
    let mut state = State {
        path: path.clone(),
        fields,
        field_indices,
        columns,
        row_values,
        found_rows: false,
        items: 0,
        max_items,
        max_integer_digits,
        source,
    };
    let mut parser = Parser::from_str(source).duplicates(Duplicates::Reject);
    let mode = if path.is_empty() {
        Mode::Rows
    } else {
        Mode::SearchPath(0)
    };
    let parsed = project_value(&mut parser, &mut state, mode, 1);
    if let Err(failure) = parsed {
        return Err(match failure {
            Failure::Parse(error) => parse_failure(&error),
            Failure::Duplicate { key, offset } => {
                let (line, column) = source_position(source, offset);
                duplicate_error(&key, line, column)
            }
            Failure::Fault {
                code,
                message,
                line,
                column,
            } => json_error(code, message, line, column),
            Failure::Unpositioned { code, message } => {
                let (line, column) = parser.position();
                json_error(code, message, line, column)
            }
        });
    }
    parser.end().map_err(|error| parse_failure(&error))?;
    if let Some(offset) = oversized_integer_offset(source, max_integer_digits) {
        let (line, column) = source_position(source, offset);
        return Err(json_error(
            "R_INTEGER_LIMIT",
            "JSON integer exceeds the configured digit limit",
            line,
            column,
        ));
    }

    if !state.found_rows {
        return Err(json_error(
            "R_JSON_FIELD",
            format!("JSON path {:?} was not found", path),
            1,
            1,
        ));
    }
    let mut columns = guion_json::Map::new();
    let fields = state.fields.clone();
    let values_by_column = std::mem::take(&mut state.columns);
    for (field, values) in fields.into_iter().zip(values_by_column) {
        columns.insert(field, Value::Array(values));
    }
    Ok(Value::Object(columns))
}

fn duplicate_error(key: &str, line: usize, column: usize) -> JsonErrorValue {
    json_error(
        "R_JSON_DUPLICATE_KEY",
        format!("JSON object contains duplicate key `{key}`"),
        line,
        column,
    )
}

fn parse_failure(error: &guion_json::Error) -> JsonErrorValue {
    if let Code::DuplicateKey(key) = error.code() {
        return duplicate_error(key, error.line(), error.column());
    }
    json_error(
        "R_JSON_PARSE",
        error.to_string(),
        error.line(),
        error.column(),
    )
}

fn json_error(
    code: &str,
    message: impl Into<String>,
    line: usize,
    column: usize,
) -> JsonErrorValue {
    JsonErrorValue {
        code: code.to_owned(),
        message: message.into(),
        line,
        column,
    }
}

const SCALAR_SHAPE: &str = "JSON projection expected an object or row array";

/// A scalar is fine only inside a value that is being ignored.
fn accept_scalar(parser: &Parser<'_>, mode: Mode) -> Outcome {
    if matches!(mode, Mode::Ignore) {
        Ok(())
    } else {
        Err(positioned(parser, "R_JSON_TYPE", SCALAR_SHAPE))
    }
}

/// Puts the position on a failure raised inside a number or other scalar.
fn position_scalar_failure(parser: &Parser<'_>, failure: Failure) -> Failure {
    match failure {
        Failure::Unpositioned { code, message } => {
            let (line, column) = parser.position();
            Failure::Fault {
                code,
                message,
                line,
                column,
            }
        }
        other => other,
    }
}

fn project_value(
    parser: &mut Parser<'_>,
    state: &mut State<'_>,
    mode: Mode,
    depth: usize,
) -> Outcome {
    match parser.start_value()? {
        Start::Null | Start::Bool(_) | Start::String => accept_scalar(parser, mode),
        Start::Number(number) => {
            project_number(state, mode, depth, &number)
                .map_err(|failure| position_scalar_failure(parser, failure))?;
            // The checks above passed; whether the number may appear here is the same question as
            // for any other scalar when it is an integer of 64 bits or fewer.
            Ok(())
        }
        Start::Array => {
            let body = project_array(parser, state, mode, depth);
            finish_container(parser, body, |parser| parser.end_array())
        }
        Start::Object => {
            let body = project_object(parser, state, mode, depth);
            finish_container(parser, body, |parser| parser.end_object())
        }
    }
}

/// Closes an array or object after its members were read, or after a failure. A failure that has
/// no position yet is positioned after the closing attempt, as the parser's own errors are.
fn finish_container(
    parser: &mut Parser<'_>,
    body: Outcome,
    end: impl FnOnce(&mut Parser<'_>) -> guion_json::Result<()>,
) -> Outcome {
    let closed = end(parser);
    match body {
        Ok(()) => closed.map_err(Failure::Parse),
        Err(Failure::Unpositioned { code, message }) => {
            let (line, column) = parser.position();
            Err(Failure::Fault {
                code,
                message,
                line,
                column,
            })
        }
        Err(other) => Err(other),
    }
}

/// A number token. Integers that fit 64 bits are checked against the digit limit; any other number
/// (a fraction, an exponent, or a larger integer) counts as a one-member object with a level of
/// its own, which is how it has always been counted.
fn project_number(
    state: &mut State<'_>,
    mode: Mode,
    depth: usize,
    number: &guion_json::Number,
) -> Outcome {
    let text = number.as_str();
    let integer_digits = text.strip_prefix('-').unwrap_or(text);
    if number.is_u64() || number.is_i64() {
        state.check_integer(integer_digits.len())?;
        return if matches!(mode, Mode::Ignore) {
            Ok(())
        } else {
            Err(unpositioned("R_JSON_TYPE", SCALAR_SHAPE))
        };
    }
    state.check_depth(depth)?;
    if matches!(mode, Mode::Rows) {
        return Err(unpositioned(
            "R_JSON_TYPE",
            "JSON projection path must identify an array of row objects",
        ));
    }
    if matches!(mode, Mode::Row) {
        state.row_values.fill(None);
    }
    if !matches!(mode, Mode::Ignore) {
        let digits = integer_digits
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        state.check_integer(digits)?;
        return Err(unpositioned("R_JSON_TYPE", SCALAR_SHAPE));
    }
    state.add_items(1)
}

fn project_array(
    parser: &mut Parser<'_>,
    state: &mut State<'_>,
    mode: Mode,
    depth: usize,
) -> Outcome {
    state.check_depth(depth)?;
    if !matches!(mode, Mode::Rows | Mode::Ignore) {
        return Err(unpositioned(
            "R_JSON_TYPE",
            "JSON projection path and rows must have the declared object/array shape",
        ));
    }
    if matches!(mode, Mode::Rows) {
        state.found_rows = true;
    }
    let rows = matches!(mode, Mode::Rows);
    let mut first = true;
    while parser.array_has_next(&mut first)? {
        project_value(
            parser,
            state,
            if rows { Mode::Row } else { Mode::Ignore },
            depth + 1,
        )?;
        state.add_items(1)?;
    }
    Ok(())
}

fn project_object(
    parser: &mut Parser<'_>,
    state: &mut State<'_>,
    mode: Mode,
    depth: usize,
) -> Outcome {
    state.check_depth(depth)?;
    if matches!(mode, Mode::Rows) {
        return Err(unpositioned(
            "R_JSON_TYPE",
            "JSON projection path must identify an array of row objects",
        ));
    }
    if matches!(mode, Mode::Row) {
        state.row_values.fill(None);
    }
    let mut first = true;
    let mut key = parser.object_next_key(&mut first)?;
    if key.is_none() {
        return if matches!(mode, Mode::Row) {
            Err(unpositioned(
                "R_JSON_FIELD",
                "JSON row is missing projected fields",
            ))
        } else {
            Ok(())
        };
    }
    let mut seen = SeenKeys::new();
    while let Some((current_key, key_start)) = key {
        state.add_items(1)?;
        if !seen.insert(current_key.clone()) {
            return Err(Failure::Duplicate {
                key: current_key.to_string(),
                offset: key_start,
            });
        }
        let child_mode = match mode {
            Mode::SearchPath(index) => {
                if state
                    .path
                    .get(index)
                    .is_some_and(|part| part == current_key.as_ref())
                {
                    if index + 1 == state.path.len() {
                        Mode::Rows
                    } else {
                        Mode::SearchPath(index + 1)
                    }
                } else {
                    Mode::Ignore
                }
            }
            Mode::Row => {
                if let Some(&index) = state.field_indices.get(current_key.as_ref()) {
                    parser.expect_colon()?;
                    let value = parser.parse_value(&mut ValueBuilder)?;
                    let value_metrics = metrics(&value);
                    if depth.saturating_add(value_metrics.depth) > MAX_DEPTH {
                        return Err(unpositioned(
                            "R_JSON_DEPTH",
                            "JSON nesting exceeds 64 levels",
                        ));
                    }
                    if value_metrics
                        .oversized_integer_digits
                        .is_some_and(|digits| digits > state.max_integer_digits)
                    {
                        return Err(unpositioned(
                            "R_INTEGER_LIMIT",
                            "JSON integer exceeds the configured digit limit",
                        ));
                    }
                    state.add_items(value_metrics.item_count)?;
                    state.row_values[index] = Some(value);
                    key = parser.object_next_key(&mut first)?;
                    continue;
                }
                Mode::Ignore
            }
            Mode::Ignore => Mode::Ignore,
            Mode::Rows => unreachable!("rows are read as an array"),
        };
        parser.expect_colon()?;
        project_value(parser, state, child_mode, depth + 1)?;
        key = parser.object_next_key(&mut first)?;
    }
    if matches!(mode, Mode::Row) {
        if let Some(missing) = state.row_values.iter().position(Option::is_none) {
            let field = state.fields[missing].clone();
            return Err(unpositioned(
                "R_JSON_FIELD",
                &format!("JSON row has no field {field:?}"),
            ));
        }
        for index in 0..state.row_values.len() {
            let value = state.row_values[index].take().expect("validated row field");
            state.columns[index].push(value);
        }
    }
    let _ = state.source;
    Ok(())
}

fn oversized_integer_offset(source: &str, max_digits: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut offset = 0;
    let mut in_string = false;
    let mut escaped = false;
    while offset < bytes.len() {
        let byte = bytes[offset];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            offset += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            offset += 1;
            continue;
        }
        if byte == b'-' || byte.is_ascii_digit() {
            let start = offset;
            if byte == b'-' {
                offset += 1;
            }
            let digit_start = offset;
            while offset < bytes.len() && bytes[offset].is_ascii_digit() {
                offset += 1;
            }
            let integer_end = offset;
            while offset < bytes.len()
                && !matches!(
                    bytes[offset],
                    b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t'
                )
            {
                offset += 1;
            }
            let token = &bytes[start..offset];
            if !token.iter().any(|byte| matches!(byte, b'.' | b'e' | b'E'))
                && integer_end.saturating_sub(digit_start) > max_digits
            {
                return Some(start);
            }
            continue;
        }
        offset += 1;
    }
    None
}

struct Metrics {
    depth: usize,
    item_count: usize,
    oversized_integer_digits: Option<usize>,
}

fn metrics(value: &guion_json::Value) -> Metrics {
    use guion_json::Value as V;
    match value {
        V::Null | V::Bool(_) | V::String(_) => Metrics {
            depth: 0,
            item_count: 0,
            oversized_integer_digits: None,
        },
        V::Number(number) => {
            let text = number.to_string();
            let digits = text.strip_prefix('-').unwrap_or(&text);
            let integer = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
            Metrics {
                depth: 0,
                item_count: 0,
                oversized_integer_digits: integer.then_some(digits.len()),
            }
        }
        V::Array(values) => {
            let mut result = Metrics {
                depth: 1,
                item_count: values.len(),
                oversized_integer_digits: None,
            };
            for value in values {
                let child = metrics(value);
                result.depth = result.depth.max(child.depth + 1);
                result.item_count = result.item_count.saturating_add(child.item_count);
                result.oversized_integer_digits = result
                    .oversized_integer_digits
                    .max(child.oversized_integer_digits);
            }
            result
        }
        V::Object(values) => {
            let mut result = Metrics {
                depth: 1,
                item_count: values.len(),
                oversized_integer_digits: None,
            };
            for value in values.values() {
                let child = metrics(value);
                result.depth = result.depth.max(child.depth + 1);
                result.item_count = result.item_count.saturating_add(child.item_count);
                result.oversized_integer_digits = result
                    .oversized_integer_digits
                    .max(child.oversized_integer_digits);
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{project_columns, SeenKeys};

    #[test]
    fn inline_and_spilled_object_key_sets_reject_duplicates() {
        let mut keys = SeenKeys::new();
        for key in ["id", "team", "priority", "status"] {
            assert!(keys.insert(Cow::Borrowed(key)));
        }
        assert!(!keys.insert(Cow::Borrowed("team")));

        assert!(keys.insert(Cow::Borrowed("created_at")));
        assert!(keys.insert(Cow::Borrowed("metadata")));
        assert!(!keys.insert(Cow::Borrowed("metadata")));
    }

    #[test]
    fn reused_row_buffer_keeps_column_values_aligned_when_keys_are_reordered() {
        let columns = project_columns(
            r#"{"rows":[{"n":1,"kind":"first"},{"kind":"second","n":2}]}"#,
            vec!["rows".to_owned()],
            vec!["n".to_owned(), "kind".to_owned()],
            100,
            100,
        )
        .unwrap();

        assert_eq!(
            columns,
            guion_json::json!({"n": [1, 2], "kind": ["first", "second"]})
        );
    }

    #[test]
    fn reused_row_buffer_does_not_hide_a_missing_field_in_a_later_row() {
        let error = project_columns(
            r#"{"rows":[{"n":1,"kind":"first"},{"kind":"second"}]}"#,
            vec!["rows".to_owned()],
            vec!["n".to_owned(), "kind".to_owned()],
            100,
            100,
        )
        .unwrap_err();

        assert_eq!(error.code, "R_JSON_FIELD");
    }
}
