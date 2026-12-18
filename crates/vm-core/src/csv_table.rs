//! CSV into typed columns with pandas' `read_csv` options (`csv_read_columns_with`,
//! `csv_read_columns_bytes`, `csv_open_columns`, `csv_next_columns`).
//!
//! One reader serves the native runtime (over a file) and the browser VM (over bytes), so the two
//! cannot drift. The text is split into records by a state machine that follows pandas' C tokenizer
//! (separator, quote character with doubled quotes or an escape character, comment character, line
//! terminator, initial spaces, blank lines); the fields of up to `rows` records are held in one
//! arena, and each column is then read from the arena as a whole: it takes the first of `i64`,
//! `f64`, `bool` and `text` that holds every value that is not missing, as `read_csv` does with its
//! `int64`, `float64`, `bool` and `object`, unless `kind.NAME` fixes it. Options arrive as a map of
//! text to text (see [`Options::from_pairs`]); a list-valued option separates its items with U+001F.

use guion_encodings::Encoding;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;

/// Separates the items of a list-valued option.
pub const LIST_SEPARATOR: char = '\u{1f}';

/// The strings `read_csv` reads as missing when `keep_default_na` is true.
pub const DEFAULT_NA: [&str; 19] = [
    "", "#N/A", "#N/A N/A", "#NA", "-1.#IND", "-1.#QNAN", "-NaN", "-nan", "1.#IND", "1.#QNAN",
    "<NA>", "N/A", "NA", "NULL", "NaN", "None", "n/a", "nan", "null",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    I64,
    F64,
    Bool,
    Text,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::I64 => "i64",
            Kind::F64 => "f64",
            Kind::Bool => "bool",
            Kind::Text => "text",
        }
    }

    fn from_name(name: &str) -> Option<Kind> {
        match name {
            "i64" => Some(Kind::I64),
            "f64" => Some(Kind::F64),
            "bool" => Some(Kind::Bool),
            "text" => Some(Kind::Text),
            _ => None,
        }
    }
}

/// One column. Only the storage for `kind` has the column's length (for text, `codes` and
/// `dictionary`); the others are empty. `valid` is true where a value is present.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnData {
    pub name: String,
    pub kind: Kind,
    pub ints: Vec<i64>,
    pub floats: Vec<f64>,
    pub flags: Vec<bool>,
    pub codes: Vec<i64>,
    pub dictionary: Vec<String>,
    pub valid: Vec<bool>,
}

/// What can go wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvError {
    /// A typed error for the program: code, message and the 1-based line and column (0 for none).
    Fault {
        code: &'static str,
        message: String,
        line: usize,
        column: usize,
    },
    /// Reading the source failed.
    Io(String),
    /// The allocation budget refused this many more bytes.
    Allocation(usize),
    /// The invocation was cancelled while reading.
    Cancelled,
}

fn fault(code: &'static str, message: impl Into<String>, line: usize, column: usize) -> CsvError {
    CsvError::Fault {
        code,
        message: message.into(),
        line,
        column,
    }
}

fn option_error(message: impl Into<String>) -> CsvError {
    fault("E_CSV_OPTION", message, 0, 0)
}

/// What the read asks of its host.
pub struct Meter<'a> {
    /// Charges this many bytes to the allocation budget; false when it is exhausted.
    pub charge: &'a mut dyn FnMut(usize) -> bool,
    /// Gives back bytes charged for buffers since freed.
    pub release: &'a mut dyn FnMut(usize),
    pub cancelled: &'a dyn Fn() -> bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quoting {
    Minimal,
    All,
    NonNumeric,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Separator {
    Byte(u8),
    Whitespace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadLines {
    Error,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Header {
    Row(usize),
    NoHeader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodingErrors {
    Strict,
    Replace,
    Ignore,
}

/// The parsed options.
#[derive(Clone, Debug)]
pub struct Options {
    sep: Separator,
    quote: Option<u8>,
    doublequote: bool,
    escape: Option<u8>,
    quoting: Quoting,
    comment: Option<u8>,
    /// `None`: `\n`, `\r\n` and `\r` all end a record.
    terminator: Option<u8>,
    skipinitialspace: bool,
    skip_blank_lines: bool,
    header: Header,
    names: Option<Vec<String>>,
    skiprows: usize,
    skip_lines: HashSet<usize>,
    skipfooter: usize,
    nrows: Option<usize>,
    na_filter: bool,
    na_global: Vec<Vec<u8>>,
    na_by_column: HashMap<String, Vec<Vec<u8>>>,
    true_values: Vec<Vec<u8>>,
    false_values: Vec<Vec<u8>>,
    user_bool_values: bool,
    thousands: Option<u8>,
    decimal: u8,
    pub encoding: String,
    pub encoding_errors: EncodingErrors,
    usecols_names: Option<Vec<String>>,
    usecols_index: Option<Vec<usize>>,
    kinds: HashMap<String, Kind>,
    default_kind: Option<Kind>,
    bad_lines: BadLines,
}

fn list(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split(LIST_SEPARATOR).map(str::to_owned).collect()
    }
}

fn boolean(key: &str, value: &str) -> Result<bool, CsvError> {
    match value {
        "true" | "True" => Ok(true),
        "false" | "False" => Ok(false),
        _ => Err(option_error(format!(
            "option `{key}` is `{value}`, not true or false"
        ))),
    }
}

fn ascii_char(key: &str, value: &str) -> Result<u8, CsvError> {
    let mut chars = value.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii() => Ok(c as u8),
        _ => Err(option_error(format!(
            "option `{key}` is `{value}`; it must be one ASCII character"
        ))),
    }
}

fn count(key: &str, value: &str) -> Result<usize, CsvError> {
    value.parse::<usize>().map_err(|_| {
        option_error(format!(
            "option `{key}` is `{value}`; it must be a whole number of zero or more"
        ))
    })
}

impl Options {
    /// Reads the options. Unknown keys are refused so that a misspelled option is not ignored.
    pub fn from_pairs<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Options, CsvError> {
        let mut options = Options {
            sep: Separator::Byte(b','),
            quote: Some(b'"'),
            doublequote: true,
            escape: None,
            quoting: Quoting::Minimal,
            comment: None,
            terminator: None,
            skipinitialspace: false,
            skip_blank_lines: true,
            header: Header::Row(0),
            names: None,
            skiprows: 0,
            skip_lines: HashSet::new(),
            skipfooter: 0,
            nrows: None,
            na_filter: true,
            na_global: Vec::new(),
            na_by_column: HashMap::new(),
            true_values: vec![b"True".to_vec(), b"TRUE".to_vec(), b"true".to_vec()],
            false_values: vec![b"False".to_vec(), b"FALSE".to_vec(), b"false".to_vec()],
            user_bool_values: false,
            thousands: None,
            decimal: b'.',
            encoding: "utf-8".to_owned(),
            encoding_errors: EncodingErrors::Strict,
            usecols_names: None,
            usecols_index: None,
            kinds: HashMap::new(),
            default_kind: None,
            bad_lines: BadLines::Error,
        };
        let mut keep_default_na = true;
        let mut header_set = false;
        let mut na_values: Vec<Vec<u8>> = Vec::new();
        let mut extra_true: Vec<Vec<u8>> = Vec::new();
        let mut extra_false: Vec<Vec<u8>> = Vec::new();
        for (key, value) in pairs {
            match key {
                "sep" => {
                    options.sep = if value == "\\s+" {
                        Separator::Whitespace
                    } else {
                        Separator::Byte(ascii_char(key, value)?)
                    }
                }
                "quotechar" => {
                    options.quote = if value.is_empty() {
                        None
                    } else {
                        Some(ascii_char(key, value)?)
                    }
                }
                "doublequote" => options.doublequote = boolean(key, value)?,
                "escapechar" => {
                    options.escape = if value.is_empty() {
                        None
                    } else {
                        Some(ascii_char(key, value)?)
                    }
                }
                "quoting" => {
                    options.quoting = match value {
                        "minimal" => Quoting::Minimal,
                        "all" => Quoting::All,
                        "nonnumeric" => Quoting::NonNumeric,
                        "none" => Quoting::None,
                        _ => {
                            return Err(option_error(format!(
                                "option `quoting` is `{value}`, not minimal, all, nonnumeric or none"
                            )));
                        }
                    }
                }
                "comment" => {
                    options.comment = if value.is_empty() {
                        None
                    } else {
                        Some(ascii_char(key, value)?)
                    }
                }
                "lineterminator" => {
                    options.terminator = if value.is_empty() {
                        None
                    } else {
                        Some(ascii_char(key, value)?)
                    }
                }
                "skipinitialspace" => options.skipinitialspace = boolean(key, value)?,
                "skip_blank_lines" => options.skip_blank_lines = boolean(key, value)?,
                "header" => {
                    header_set = true;
                    options.header = if value == "none" {
                        Header::NoHeader
                    } else {
                        Header::Row(count(key, value)?)
                    }
                }
                "names" => options.names = Some(list(value)),
                "skiprows" => options.skiprows = count(key, value)?,
                "skiprows_lines" => {
                    for item in list(value) {
                        options.skip_lines.insert(count(key, &item)?);
                    }
                }
                "skipfooter" => options.skipfooter = count(key, value)?,
                "nrows" => options.nrows = Some(count(key, value)?),
                "na_filter" => options.na_filter = boolean(key, value)?,
                "keep_default_na" => keep_default_na = boolean(key, value)?,
                "na_values" => {
                    na_values = list(value).into_iter().map(String::into_bytes).collect()
                }
                "true_values" => {
                    extra_true = list(value).into_iter().map(String::into_bytes).collect()
                }
                "false_values" => {
                    extra_false = list(value).into_iter().map(String::into_bytes).collect()
                }
                "thousands" => {
                    options.thousands = if value.is_empty() {
                        None
                    } else {
                        Some(ascii_char(key, value)?)
                    }
                }
                "decimal" => options.decimal = ascii_char(key, value)?,
                "encoding" => options.encoding = value.to_owned(),
                "encoding_errors" => {
                    options.encoding_errors = match value {
                        "strict" => EncodingErrors::Strict,
                        "replace" => EncodingErrors::Replace,
                        "ignore" => EncodingErrors::Ignore,
                        _ => {
                            return Err(option_error(format!(
                                "option `encoding_errors` is `{value}`, not strict, replace or ignore"
                            )));
                        }
                    }
                }
                "usecols" => options.usecols_names = Some(list(value)),
                "usecols_index" => {
                    let mut indexes = Vec::new();
                    for item in list(value) {
                        indexes.push(count(key, &item)?);
                    }
                    options.usecols_index = Some(indexes);
                }
                "default_kind" => {
                    options.default_kind = Some(Kind::from_name(value).ok_or_else(|| {
                        option_error(format!(
                            "option `default_kind` is `{value}`, not i64, f64, bool or text"
                        ))
                    })?)
                }
                "on_bad_lines" => {
                    options.bad_lines = match value {
                        "error" => BadLines::Error,
                        "skip" | "warn" => BadLines::Skip,
                        _ => {
                            return Err(option_error(format!(
                                "option `on_bad_lines` is `{value}`, not error or skip"
                            )));
                        }
                    }
                }
                other => {
                    if let Some(column) = other.strip_prefix("kind.") {
                        let kind = Kind::from_name(value).ok_or_else(|| {
                            option_error(format!(
                                "option `{other}` is `{value}`, not i64, f64, bool or text"
                            ))
                        })?;
                        options.kinds.insert(column.to_owned(), kind);
                    } else if let Some(column) = other.strip_prefix("na_values.") {
                        options.na_by_column.insert(
                            column.to_owned(),
                            list(value).into_iter().map(String::into_bytes).collect(),
                        );
                    } else {
                        return Err(option_error(format!("`{other}` is not a CSV option")));
                    }
                }
            }
        }
        if !header_set && options.names.is_some() {
            options.header = Header::NoHeader;
        }
        if options.quoting == Quoting::None {
            options.quote = None;
        }
        if let Separator::Byte(sep) = options.sep {
            if Some(sep) == options.quote || Some(sep) == options.terminator {
                return Err(option_error(
                    "the separator is also the quote character or the line terminator",
                ));
            }
        }
        options.user_bool_values = !extra_true.is_empty() || !extra_false.is_empty();
        options.true_values.extend(extra_true);
        options.false_values.extend(extra_false);
        let mut na: Vec<Vec<u8>> = if keep_default_na {
            DEFAULT_NA
                .iter()
                .map(|text| text.as_bytes().to_vec())
                .collect()
        } else {
            Vec::new()
        };
        na.extend(na_values);
        options.na_global = na;
        if !keep_default_na {
            // A per-column list replaces nothing: it adds to what the column already reads as missing.
        }
        if let Some(names) = &options.names {
            let mut seen = HashSet::new();
            for name in names {
                if !seen.insert(name) {
                    return Err(option_error(format!("the name `{name}` is given twice")));
                }
            }
        }
        Ok(options)
    }

    /// The same options for text that is already UTF-8 (after `decode`).
    pub fn decoded(mut self) -> Options {
        self.encoding = "utf-8".to_owned();
        self.encoding_errors = EncodingErrors::Strict;
        self
    }

    pub fn skipfooter(&self) -> usize {
        self.skipfooter
    }
}

/// Reads the text of `bytes` in `encoding`, as Python's `bytes.decode(encoding, errors)`.
pub fn decode(bytes: &[u8], encoding: &str, errors: EncodingErrors) -> Result<Vec<u8>, CsvError> {
    let normal = encoding.trim().to_ascii_lowercase().replace('_', "-");
    let strict_fail = |at: usize| {
        fault(
            "R_FILE_UTF8",
            format!("the data is not valid {encoding} at byte {at}"),
            0,
            0,
        )
    };
    match normal.as_str() {
        "utf-8" | "utf8" | "u8" | "utf-8-sig" | "utf8-sig" | "cp65001" => {
            let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
            return match errors {
                EncodingErrors::Strict => match std::str::from_utf8(bytes) {
                    Ok(_) => Ok(bytes.to_vec()),
                    Err(error) => Err(strict_fail(error.valid_up_to())),
                },
                EncodingErrors::Replace => {
                    Ok(String::from_utf8_lossy(bytes).into_owned().into_bytes())
                }
                EncodingErrors::Ignore => Ok(String::from_utf8_lossy(bytes)
                    .replace('\u{fffd}', "")
                    .into_bytes()),
            };
        }
        "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" | "l1" | "8859" | "cp819" => {
            let text: String = bytes.iter().map(|&byte| byte as char).collect();
            return Ok(text.into_bytes());
        }
        "ascii" | "us-ascii" | "646" => {
            return match bytes.iter().position(|byte| *byte > 127) {
                None => Ok(bytes.to_vec()),
                Some(at) => match errors {
                    EncodingErrors::Strict => Err(strict_fail(at)),
                    EncodingErrors::Replace => Ok(bytes
                        .iter()
                        .map(|&byte| if byte > 127 { '\u{fffd}' } else { byte as char })
                        .collect::<String>()
                        .into_bytes()),
                    EncodingErrors::Ignore => {
                        Ok(bytes.iter().filter(|byte| **byte <= 127).copied().collect())
                    }
                },
            };
        }
        _ => {}
    }
    let label = match normal.as_str() {
        "utf-16" | "utf16" => "utf-16le",
        "cp1252" | "windows-1252" => "windows-1252",
        other => other,
    };
    let Some(found) = Encoding::for_label(label) else {
        return Err(option_error(format!(
            "`{encoding}` is not a label of the Encoding Standard"
        )));
    };
    let text = match errors {
        EncodingErrors::Strict => guion_encodings::decode_strict(bytes, found)
            .map_err(|error| strict_fail(error.offset as usize))?,
        EncodingErrors::Replace => guion_encodings::decode(bytes, found),
        EncodingErrors::Ignore => guion_encodings::decode(bytes, found).replace('\u{fffd}', ""),
    };
    Ok(text.into_bytes())
}

/// Whether `encoding` is UTF-8 (its bytes can be read as they are).
pub fn is_utf8(encoding: &str) -> bool {
    matches!(
        encoding
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-")
            .as_str(),
        "utf-8" | "utf8" | "u8" | "utf-8-sig" | "utf8-sig" | "cp65001"
    )
}

// ---- The tokenizer ------------------------------------------------------------------------

const NO_FIELD: u32 = u32::MAX;
/// The top bit of a span's start says the field was written in quotes.
const QUOTED: u32 = 1 << 31;
/// Rows between checks of the cancel flag and the allocation budget.
const CHECK_ROWS: usize = 2048;

const SEP: u8 = 1;
const TERM: u8 = 2;
const CR: u8 = 3;
const ESC: u8 = 4;
const COMMENT: u8 = 5;
const QUOTE: u8 = 6;
const SPACE: u8 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Before the first byte of a record.
    Start,
    /// Before the first byte of a field after a separator.
    StartField,
    InField,
    InFieldEscape,
    InQuoted,
    InQuotedEscape,
    AfterQuote,
    /// After a comment character inside a record: ignore the rest of the line.
    Comment,
    /// A comment character began the record: the whole record is dropped.
    DropLine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordKind {
    Data,
    /// Only a terminator.
    Blank,
    /// Began with the comment character.
    Dropped,
}

struct Tokenizer {
    class: [u8; 256],
    whitespace: bool,
    skip_space: bool,
    quote: Option<u8>,
    escape: Option<u8>,
    doublequote: bool,
    state: State,
    /// A `\r` ended a record: a `\n` right after it belongs to it.
    skip_lf: bool,
    /// The 1-based physical line the next byte is on.
    line: usize,
    field_start: usize,
    field_quoted: bool,
    spans: Vec<(u32, u32)>,
    record_line: usize,
    eof: bool,
}

impl Tokenizer {
    fn new(options: &Options) -> Self {
        let mut class = [0u8; 256];
        let term = options.terminator.unwrap_or(b'\n');
        let whitespace = options.sep == Separator::Whitespace;
        if let Some(quote) = options.quote {
            class[quote as usize] = QUOTE;
        }
        if let Some(escape) = options.escape {
            class[escape as usize] = ESC;
        }
        if let Some(comment) = options.comment {
            class[comment as usize] = COMMENT;
        }
        match options.sep {
            Separator::Byte(sep) => class[sep as usize] = SEP,
            Separator::Whitespace => {
                class[b' ' as usize] = SPACE;
                class[b'\t' as usize] = SPACE;
            }
        }
        if options.terminator.is_none() {
            class[b'\r' as usize] = CR;
        }
        class[term as usize] = TERM;
        Tokenizer {
            class,
            whitespace,
            skip_space: options.skipinitialspace,
            quote: options.quote,
            escape: options.escape,
            doublequote: options.doublequote,
            state: State::Start,
            skip_lf: false,
            line: 1,
            field_start: 0,
            field_quoted: false,
            spans: Vec::new(),
            record_line: 1,
            eof: false,
        }
    }

    fn end_field(&mut self, arena: &[u8]) {
        let start = self.field_start as u32 | if self.field_quoted { QUOTED } else { 0 };
        self.spans.push((start, arena.len() as u32));
        self.field_quoted = false;
        self.field_start = arena.len();
    }

    fn empty_field(&mut self, arena: &[u8]) {
        self.field_start = arena.len();
        self.end_field(arena);
    }

    /// Reads from `buffer` until a record ends or the buffer does. Returns the bytes used and, when a
    /// record ended, its kind.
    fn feed(&mut self, buffer: &[u8], arena: &mut Vec<u8>) -> (usize, Option<RecordKind>) {
        let mut at = 0usize;
        let length = buffer.len();
        if self.state == State::Start && !self.skip_lf {
            self.record_line = self.line;
        }
        while at < length {
            let byte = buffer[at];
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    at += 1;
                    self.record_line = self.line;
                    continue;
                }
                self.record_line = self.line;
            }
            match self.state {
                State::Start | State::StartField => {
                    let first = self.state == State::Start;
                    match self.class[byte as usize] {
                        class @ (TERM | CR) => {
                            at += 1;
                            self.line += 1;
                            self.skip_lf = class == CR;
                            if first {
                                self.spans.clear();
                                return (at, Some(RecordKind::Blank));
                            }
                            if !self.whitespace {
                                self.empty_field(arena);
                            }
                            self.state = State::Start;
                            return (at, Some(RecordKind::Data));
                        }
                        COMMENT => {
                            at += 1;
                            if first {
                                self.state = State::DropLine;
                            } else {
                                if !self.whitespace {
                                    self.empty_field(arena);
                                }
                                self.state = State::Comment;
                            }
                        }
                        SPACE => at += 1,
                        SEP => {
                            at += 1;
                            self.empty_field(arena);
                            self.state = State::StartField;
                        }
                        QUOTE => {
                            at += 1;
                            self.field_start = arena.len();
                            self.field_quoted = true;
                            self.state = State::InQuoted;
                        }
                        ESC => {
                            at += 1;
                            self.field_start = arena.len();
                            self.state = State::InFieldEscape;
                        }
                        _ => {
                            if self.skip_space && byte == b' ' {
                                at += 1;
                            } else {
                                self.field_start = arena.len();
                                self.state = State::InField;
                            }
                        }
                    }
                }
                State::InField => {
                    let mut end = at;
                    while end < length && self.class[buffer[end] as usize] == 0 {
                        end += 1;
                    }
                    if end > at {
                        arena.extend_from_slice(&buffer[at..end]);
                        at = end;
                        continue;
                    }
                    at += 1;
                    match self.class[byte as usize] {
                        SEP | SPACE => {
                            self.end_field(arena);
                            self.state = State::StartField;
                        }
                        class @ (TERM | CR) => {
                            self.skip_lf = class == CR;
                            self.line += 1;
                            self.end_field(arena);
                            self.state = State::Start;
                            return (at, Some(RecordKind::Data));
                        }
                        COMMENT => {
                            self.end_field(arena);
                            self.state = State::Comment;
                        }
                        ESC => self.state = State::InFieldEscape,
                        _ => arena.push(byte),
                    }
                }
                State::InFieldEscape => {
                    at += 1;
                    if byte == b'\n' {
                        self.line += 1;
                    }
                    arena.push(byte);
                    self.state = State::InField;
                }
                State::InQuoted => {
                    let mut end = at;
                    while end < length {
                        let b = buffer[end];
                        if Some(b) == self.quote || Some(b) == self.escape || b == b'\n' {
                            break;
                        }
                        end += 1;
                    }
                    if end > at {
                        arena.extend_from_slice(&buffer[at..end]);
                        at = end;
                        continue;
                    }
                    at += 1;
                    if Some(byte) == self.quote {
                        self.state = State::AfterQuote;
                    } else if Some(byte) == self.escape {
                        self.state = State::InQuotedEscape;
                    } else {
                        self.line += 1;
                        arena.push(byte);
                    }
                }
                State::InQuotedEscape => {
                    at += 1;
                    if byte == b'\n' {
                        self.line += 1;
                    }
                    arena.push(byte);
                    self.state = State::InQuoted;
                }
                State::AfterQuote => {
                    at += 1;
                    if Some(byte) == self.quote && self.doublequote {
                        arena.push(byte);
                        self.state = State::InQuoted;
                        continue;
                    }
                    match self.class[byte as usize] {
                        SEP | SPACE => {
                            self.end_field(arena);
                            self.state = State::StartField;
                        }
                        class @ (TERM | CR) => {
                            self.skip_lf = class == CR;
                            self.line += 1;
                            self.end_field(arena);
                            self.state = State::Start;
                            return (at, Some(RecordKind::Data));
                        }
                        _ => {
                            // As pandas outside strict mode: the quote has ended and the rest of
                            // the text belongs to the field.
                            arena.push(byte);
                            self.state = State::InField;
                        }
                    }
                }
                State::Comment | State::DropLine => {
                    let mut end = at;
                    while end < length {
                        let class = self.class[buffer[end] as usize];
                        if class == TERM || class == CR {
                            break;
                        }
                        end += 1;
                    }
                    if end > at {
                        at = end;
                        continue;
                    }
                    let class = self.class[byte as usize];
                    at += 1;
                    self.skip_lf = class == CR;
                    self.line += 1;
                    let kind = if self.state == State::DropLine {
                        self.spans.clear();
                        RecordKind::Dropped
                    } else {
                        RecordKind::Data
                    };
                    self.state = State::Start;
                    return (at, Some(kind));
                }
            }
        }
        (at, None)
    }

    /// What the end of the data leaves: a final record, nothing, or an error.
    fn finish(&mut self, arena: &[u8]) -> Result<Option<RecordKind>, CsvError> {
        self.eof = true;
        let state = self.state;
        self.state = State::Start;
        match state {
            State::Start => Ok(None),
            State::DropLine => {
                self.spans.clear();
                Ok(Some(RecordKind::Dropped))
            }
            State::InQuoted | State::InQuotedEscape => Err(fault(
                "R_CSV_MALFORMED",
                "the data ends inside a quoted field",
                self.record_line,
                1,
            )),
            State::StartField => {
                if !self.whitespace {
                    self.empty_field(arena);
                }
                Ok(Some(RecordKind::Data))
            }
            State::Comment => Ok(Some(RecordKind::Data)),
            State::InField | State::InFieldEscape | State::AfterQuote => {
                self.end_field(arena);
                Ok(Some(RecordKind::Data))
            }
        }
    }
}

// ---- Rows held for one read -----------------------------------------------------------------

#[derive(Default)]
struct Store {
    arena: Vec<u8>,
    /// Row-major: `used.len()` spans for each row.
    spans: Vec<(u32, u32)>,
    lines: Vec<u32>,
    rows: usize,
}

impl Store {
    fn accounted(&self) -> usize {
        self.arena.capacity() + self.spans.capacity() * 8 + self.lines.capacity() * 4
    }
    fn clear(&mut self) {
        self.arena.clear();
        self.spans.clear();
        self.lines.clear();
        self.rows = 0;
    }
}

// ---- Numbers --------------------------------------------------------------------------------

fn trim_blanks(mut bytes: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = bytes {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = bytes {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

/// An integer as `read_csv` reads one: blanks around it, an optional sign, digits, and the
/// thousands separator between digits. Returns the value and whether it was written with a minus sign.
fn parse_int(bytes: &[u8], thousands: Option<u8>) -> Option<(i64, bool)> {
    let token = trim_blanks(bytes);
    let (negative, digits) = match token.first()? {
        b'-' => (true, &token[1..]),
        b'+' => (false, &token[1..]),
        _ => (false, token),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    let mut seen = false;
    for &byte in digits {
        if byte.is_ascii_digit() {
            seen = true;
            let digit = i64::from(byte - b'0');
            value = value.checked_mul(10)?;
            value = if negative {
                value.checked_sub(digit)?
            } else {
                value.checked_add(digit)?
            };
        } else if Some(byte) == thousands && seen {
            continue;
        } else {
            return None;
        }
    }
    Some((value, negative))
}

/// Plain decimals of at most 15 digits (`-12.375`, `.5`, `7.`), by the exact fast path: the digits
/// are an integer below 2^53 and a power of ten up to 10^15 is exact, so one division rounds
/// correctly, as `str::parse` does. Anything else (an exponent, a thousands separator, more
/// digits) is left to the general reader.
fn parse_float_short(token: &[u8], decimal: u8) -> Option<f64> {
    const POWERS: [f64; 16] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    let (negative, body) = match token.first()? {
        b'-' => (true, &token[1..]),
        b'+' => (false, &token[1..]),
        _ => (false, token),
    };
    let mut mantissa = 0u64;
    let mut digits = 0usize;
    let mut fraction = 0usize;
    let mut point = false;
    for &byte in body {
        if byte.is_ascii_digit() {
            mantissa = mantissa * 10 + u64::from(byte - b'0');
            digits += 1;
            if point {
                fraction += 1;
            }
            if digits > 15 {
                return None;
            }
        } else if byte == decimal && !point && byte != b'e' {
            point = true;
        } else {
            return None;
        }
    }
    if digits == 0 {
        return None;
    }
    let value = mantissa as f64 / POWERS[fraction];
    Some(if negative { -value } else { value })
}

fn parse_float(bytes: &[u8], decimal: u8, thousands: Option<u8>) -> Option<f64> {
    let token = trim_blanks(bytes);
    if token.is_empty() || token.len() > 64 {
        return None;
    }
    if let Some(value) = parse_float_short(token, decimal) {
        return Some(value);
    }
    let mut text = String::with_capacity(token.len());
    let mut digit = false;
    for &byte in token {
        match byte {
            b'0'..=b'9' => {
                digit = true;
                text.push(byte as char);
            }
            b'+' | b'-' | b'e' | b'E' => text.push(byte as char),
            _ if byte == decimal => text.push('.'),
            _ if Some(byte) == thousands => {}
            b'.' => return None,
            _ => return None,
        }
    }
    if !digit {
        return None;
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

// ---- The reader -----------------------------------------------------------------------------

/// Reads CSV from `R` into columns, a chunk of rows at a time.
pub struct ColumnsReader<R: BufRead> {
    source: R,
    options: Options,
    tokenizer: Tokenizer,
    store: Store,
    /// Records read, of every kind, to apply `skiprows`.
    raw_index: usize,
    /// All the columns' names, from the header or `names`; empty until known.
    names: Vec<String>,
    /// Indexes of the columns kept, in file order.
    used: Vec<usize>,
    na_sets: Vec<NaSet>,
    fixed: Vec<Option<Kind>>,
    /// The data is UTF-8 that must be valid, so each record is checked as it is read.
    strict_utf8: bool,
    data_rows: usize,
    exhausted: bool,
    handed_out: bool,
    charged: usize,
}

impl<R: BufRead> std::fmt::Debug for ColumnsReader<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ColumnsReader")
            .field("columns", &self.names)
            .field("rows_read", &self.data_rows)
            .finish()
    }
}

/// A fast hash for the dictionary of a text column: the keys are the file's own fields, so there
/// is no one to choose them against the hash.
#[derive(Default)]
struct FieldHasher(u64);

impl std::hash::Hasher for FieldHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut hash = self.0 ^ 0xcbf2_9ce4_8422_2325;
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            hash = (hash.rotate_left(5) ^ u64::from_le_bytes(word))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        self.0 = hash ^ (hash >> 32);
    }
}

struct NaSet {
    values: Vec<Vec<u8>>,
    longest: usize,
    /// Whether any value starts with this byte, so that most fields are cleared by one look.
    starts: [bool; 256],
    has_empty: bool,
}

impl NaSet {
    fn new(values: Vec<Vec<u8>>) -> NaSet {
        let longest = values.iter().map(Vec::len).max().unwrap_or(0);
        let mut starts = [false; 256];
        for value in &values {
            if let Some(&first) = value.first() {
                starts[first as usize] = true;
            }
        }
        let has_empty = values.iter().any(Vec::is_empty);
        NaSet {
            values,
            longest,
            starts,
            has_empty,
        }
    }
    #[inline]
    fn contains(&self, field: &[u8]) -> bool {
        match field.first() {
            None => self.has_empty,
            Some(&first) => {
                self.starts[first as usize]
                    && field.len() <= self.longest
                    && self.values.iter().any(|value| value.as_slice() == field)
            }
        }
    }
}

impl<R: BufRead> ColumnsReader<R> {
    /// Opens the reader and reads up to the first data row (the header, if there is one).
    pub fn open(mut source: R, options: Options, meter: &mut Meter<'_>) -> Result<Self, CsvError> {
        if is_utf8(&options.encoding) {
            // A UTF-8 byte-order mark is not text.
            let buffer = source.fill_buf().map_err(|e| CsvError::Io(e.to_string()))?;
            if buffer.starts_with(&[0xEF, 0xBB, 0xBF]) {
                source.consume(3);
            }
        }
        let tokenizer = Tokenizer::new(&options);
        let strict_utf8 =
            is_utf8(&options.encoding) && options.encoding_errors == EncodingErrors::Strict;
        let mut reader = ColumnsReader {
            source,
            options,
            tokenizer,
            store: Store::default(),
            raw_index: 0,
            names: Vec::new(),
            used: Vec::new(),
            na_sets: Vec::new(),
            fixed: Vec::new(),
            strict_utf8,
            data_rows: 0,
            exhausted: false,
            handed_out: false,
            charged: 0,
        };
        reader.read_header(meter)?;
        Ok(reader)
    }

    /// The names of the columns that are read.
    pub fn names(&self) -> Vec<String> {
        self.used.iter().map(|&i| self.names[i].clone()).collect()
    }

    /// The next content record (not skipped, blank or commented), or `None` at the end.
    fn next_content_record(&mut self) -> Result<Option<(usize, usize)>, CsvError> {
        // Returns the span of the record's fields in `tokenizer.spans` and its line.
        loop {
            if self.tokenizer.eof {
                return Ok(None);
            }
            let record_start = self.store.arena.len();
            let kind = loop {
                let buffer = self
                    .source
                    .fill_buf()
                    .map_err(|e| CsvError::Io(e.to_string()))?;
                if buffer.is_empty() {
                    match self.tokenizer.finish(&self.store.arena)? {
                        Some(kind) => break kind,
                        None => return Ok(None),
                    }
                }
                let (used, done) = self.tokenizer.feed(buffer, &mut self.store.arena);
                self.source.consume(used);
                if let Some(kind) = done {
                    break kind;
                }
            };
            let index = self.raw_index;
            self.raw_index += 1;
            let line = self.tokenizer.record_line;
            let skipped = index < self.options.skiprows || self.options.skip_lines.contains(&index);
            let drop = skipped
                || kind == RecordKind::Dropped
                || (kind == RecordKind::Blank && self.options.skip_blank_lines);
            if drop {
                self.store.arena.truncate(record_start);
                self.tokenizer.spans.clear();
                self.tokenizer.field_start = self.store.arena.len();
                continue;
            }
            return Ok(Some((record_start, line)));
        }
    }

    fn decode_names(&self, fields: &[(u32, u32)], arena: &[u8]) -> Vec<String> {
        fields
            .iter()
            .map(|&(start, end)| {
                String::from_utf8_lossy(&arena[(start & !QUOTED) as usize..end as usize])
                    .into_owned()
            })
            .collect()
    }

    fn read_header(&mut self, meter: &mut Meter<'_>) -> Result<(), CsvError> {
        let mut header: Option<Vec<String>> = None;
        match self.options.header {
            Header::Row(wanted) => {
                let mut seen = 0usize;
                while let Some((record_start, _line)) = self.next_content_record()? {
                    if seen == wanted {
                        let fields = std::mem::take(&mut self.tokenizer.spans);
                        let names = self.decode_names(&fields, &self.store.arena);
                        self.store.arena.truncate(record_start);
                        self.tokenizer.field_start = self.store.arena.len();
                        header = Some(names);
                        break;
                    }
                    self.store.arena.truncate(record_start);
                    self.tokenizer.spans.clear();
                    self.tokenizer.field_start = self.store.arena.len();
                    seen += 1;
                }
                if header.is_none() && self.options.names.is_none() {
                    return Err(fault(
                        "E_CSV_EMPTY",
                        "there are no columns to read: the data has no header row",
                        0,
                        0,
                    ));
                }
            }
            Header::NoHeader => {}
        }
        let mut names: Vec<String> = match (&self.options.names, header) {
            (Some(names), _) => names.clone(),
            (None, Some(header)) => unique_names(header),
            (None, None) => Vec::new(),
        };
        if names.is_empty() && matches!(self.options.header, Header::NoHeader) {
            // The first record says how many columns there are.
            match self.next_content_record()? {
                None => {
                    return Err(fault(
                        "E_CSV_EMPTY",
                        "there are no columns to read: the data is empty",
                        0,
                        0,
                    ));
                }
                Some((record_start, line)) => {
                    let width = self.tokenizer.spans.len();
                    names = (0..width).map(|i| i.to_string()).collect();
                    self.names = names.clone();
                    self.choose_columns()?;
                    self.push_record(record_start, line)?;
                }
            }
        } else {
            self.names = names;
            self.choose_columns()?;
        }
        self.na_sets = self
            .used
            .iter()
            .map(|&i| {
                let mut values = if self.options.na_filter {
                    self.options.na_global.clone()
                } else {
                    Vec::new()
                };
                if self.options.na_filter {
                    if let Some(extra) = self.options.na_by_column.get(&self.names[i]) {
                        values.extend(extra.iter().cloned());
                    }
                }
                NaSet::new(values)
            })
            .collect();
        self.fixed = self
            .used
            .iter()
            .map(|&i| {
                self.options
                    .kinds
                    .get(&self.names[i])
                    .copied()
                    .or(self.options.default_kind)
            })
            .collect();
        let _ = meter;
        Ok(())
    }

    fn choose_columns(&mut self) -> Result<(), CsvError> {
        let width = self.names.len();
        let mut keep: Vec<bool> = vec![true; width];
        if self.options.usecols_names.is_some() || self.options.usecols_index.is_some() {
            keep = vec![false; width];
            if let Some(wanted) = &self.options.usecols_names {
                for name in wanted {
                    match self.names.iter().position(|candidate| candidate == name) {
                        Some(i) => keep[i] = true,
                        None => {
                            return Err(option_error(format!(
                                "usecols names `{name}`, which is not a column of the data"
                            )));
                        }
                    }
                }
            }
            if let Some(wanted) = &self.options.usecols_index {
                for &i in wanted {
                    if i >= width {
                        return Err(option_error(format!(
                            "usecols_index names column {i}, but the data has {width}"
                        )));
                    }
                    keep[i] = true;
                }
            }
        }
        self.used = (0..width).filter(|&i| keep[i]).collect();
        Ok(())
    }

    /// Files the record whose fields are in `tokenizer.spans` as a data row, or drops it.
    fn push_record(&mut self, record_start: usize, line: usize) -> Result<bool, CsvError> {
        let fields = std::mem::take(&mut self.tokenizer.spans);
        let width = self.names.len();
        if fields.len() > width {
            self.store.arena.truncate(record_start);
            self.tokenizer.field_start = self.store.arena.len();
            return match self.options.bad_lines {
                BadLines::Skip => Ok(false),
                BadLines::Error => Err(fault(
                    "R_CSV_MALFORMED",
                    format!("expected {width} fields, saw {}", fields.len()),
                    line,
                    1,
                )),
            };
        }
        if self.strict_utf8 {
            if let Err(error) = std::str::from_utf8(&self.store.arena[record_start..]) {
                return Err(fault(
                    "R_FILE_UTF8",
                    "CSV data is not valid UTF-8",
                    line,
                    error.valid_up_to() + 1,
                ));
            }
        }
        if self.store.arena.len() >= (QUOTED - 1) as usize {
            // Field offsets are 31 bits: a read this large goes in chunks.
            return Err(CsvError::Allocation(self.store.arena.len()));
        }
        for &i in &self.used {
            self.store.spans.push(match fields.get(i) {
                Some(&span) => span,
                None => (NO_FIELD, NO_FIELD),
            });
        }
        self.store.lines.push(line.min(u32::MAX as usize) as u32);
        self.store.rows += 1;
        self.tokenizer.spans = fields;
        self.tokenizer.spans.clear();
        self.tokenizer.field_start = self.store.arena.len();
        Ok(true)
    }

    fn account(&mut self, meter: &mut Meter<'_>) -> Result<(), CsvError> {
        if (meter.cancelled)() {
            return Err(CsvError::Cancelled);
        }
        let now = self.store.accounted();
        if now > self.charged {
            let more = now - self.charged;
            if !(meter.charge)(more) {
                return Err(CsvError::Allocation(more));
            }
            self.charged = now;
        }
        if self.store.arena.len() >= u32::MAX as usize - (1 << 20) {
            return Err(fault(
                "R_FILE_LIMIT",
                "the rows of one read hold more than 4 GiB of text; read fewer rows at a time",
                0,
                0,
            ));
        }
        Ok(())
    }

    /// Reads data rows into the store until it holds `limit` or the data ends.
    fn fill(&mut self, limit: usize, meter: &mut Meter<'_>) -> Result<(), CsvError> {
        let mut since_check = 0usize;
        while self.store.rows < limit && !self.exhausted {
            if since_check == 0 {
                self.account(meter)?;
                since_check = CHECK_ROWS;
            }
            since_check -= 1;
            let Some((record_start, line)) = self.next_content_record()? else {
                self.exhausted = true;
                break;
            };
            self.push_record(record_start, line)?;
        }
        Ok(())
    }

    fn drop_rows_after(&mut self, keep: usize) {
        if keep < self.store.rows {
            self.store.rows = keep;
            self.store.spans.truncate(keep * self.used.len());
            self.store.lines.truncate(keep);
        }
    }

    /// Reads up to `rows` more data rows into columns. `None` once the data is used up and a
    /// call has already handed out columns, so a loop of calls ends. A call on data that has a
    /// header and no rows gives the columns, empty.
    pub fn next_chunk(
        &mut self,
        rows: usize,
        meter: &mut Meter<'_>,
    ) -> Result<Option<Vec<ColumnData>>, CsvError> {
        let limit = match self.options.nrows {
            Some(total) => rows.min(total.saturating_sub(self.data_rows)),
            None => rows,
        };
        self.fill(limit, meter)?;
        if self.store.rows == 0 && self.handed_out {
            (meter.release)(self.charged);
            self.charged = 0;
            return Ok(None);
        }
        self.handed_out = true;
        self.finish_chunk(meter).map(Some)
    }

    fn finish_chunk(&mut self, meter: &mut Meter<'_>) -> Result<Vec<ColumnData>, CsvError> {
        self.data_rows += self.store.rows;
        self.account(meter)?;
        let columns = self.convert(meter);
        self.store.clear();
        (meter.release)(self.charged);
        self.charged = 0;
        columns
    }

    /// Reads every remaining row as one set of columns, with `skipfooter` and `nrows` applied.
    pub fn read_all(&mut self, meter: &mut Meter<'_>) -> Result<Vec<ColumnData>, CsvError> {
        self.handed_out = true;
        let footer = self.options.skipfooter;
        let nrows = self.options.nrows;
        if footer == 0 {
            self.fill(nrows.unwrap_or(usize::MAX), meter)?;
        } else {
            self.fill(usize::MAX, meter)?;
            let keep = self.store.rows.saturating_sub(footer);
            self.drop_rows_after(keep);
            if let Some(total) = nrows {
                self.drop_rows_after(total);
            }
        }
        self.finish_chunk(meter)
    }

    fn convert(&self, meter: &mut Meter<'_>) -> Result<Vec<ColumnData>, CsvError> {
        let converter = Converter {
            store: &self.store,
            options: &self.options,
            used: &self.used,
            na_sets: &self.na_sets,
            fixed: &self.fixed,
            names: &self.names,
        };
        let count = self.used.len();
        let mut built: Vec<Option<Result<ColumnData, CsvError>>> = Vec::with_capacity(count);
        let threads = convert_threads(count, self.store.rows);
        if threads > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let slots: Vec<std::sync::Mutex<Option<Result<ColumnData, CsvError>>>> =
                (0..count).map(|_| std::sync::Mutex::new(None)).collect();
            crate::parallel::run_on_pool(threads, &|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if at >= count {
                    break;
                }
                let column = converter.convert_column(at, converter.used[at]);
                *slots[at].lock().unwrap_or_else(|e| e.into_inner()) = Some(column);
            });
            for slot in slots {
                built.push(slot.into_inner().unwrap_or_else(|e| e.into_inner()));
            }
        } else {
            for (j, &index) in self.used.iter().enumerate() {
                if (meter.cancelled)() {
                    return Err(CsvError::Cancelled);
                }
                built.push(Some(converter.convert_column(j, index)));
            }
        }
        if (meter.cancelled)() {
            return Err(CsvError::Cancelled);
        }
        let mut columns = Vec::with_capacity(count);
        for column in built {
            // The first column, in file order, that fails is the one reported.
            let column = column.ok_or_else(|| CsvError::Io("a column was not built".into()))??;
            let size = column.ints.len() * 8
                + column.floats.len() * 8
                + column.flags.len()
                + column.codes.len() * 8
                + column.valid.len()
                + column
                    .dictionary
                    .iter()
                    .map(|text| text.len() + 24)
                    .sum::<usize>();
            if !(meter.charge)(size) {
                return Err(CsvError::Allocation(size));
            }
            // The columns outlive the read; the caller owns their charge from here.
            columns.push(column);
        }
        Ok(columns)
    }
}

/// How many threads build the columns of a chunk: one in the browser VM and for small chunks.
fn convert_threads(columns: usize, rows: usize) -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (columns, rows);
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if columns < 2 || columns * rows < 100_000 {
            return 1;
        }
        std::thread::available_parallelism()
            .map_or(1, |count| count.get())
            .min(columns)
            .min(8)
    }
}

/// The parts of a reader that turning rows into columns needs, so that columns can be built on
/// several threads at once (they share the rows and nothing else).
struct Converter<'a> {
    store: &'a Store,
    options: &'a Options,
    used: &'a [usize],
    na_sets: &'a [NaSet],
    fixed: &'a [Option<Kind>],
    names: &'a [String],
}

impl Converter<'_> {
    #[inline]
    fn field(&self, row: usize, j: usize) -> Option<&[u8]> {
        let (start, end) = self.store.spans[row * self.used.len() + j];
        if start == NO_FIELD {
            None
        } else {
            Some(&self.store.arena[(start & !QUOTED) as usize..end as usize])
        }
    }

    /// Whether the field was written in quotes.
    fn field_quoted(&self, row: usize, j: usize) -> bool {
        let (start, _) = self.store.spans[row * self.used.len() + j];
        start != NO_FIELD && start & QUOTED != 0
    }

    fn convert_column(&self, j: usize, index: usize) -> Result<ColumnData, CsvError> {
        let rows = self.store.rows;
        let name = self.names[index].clone();
        let na = &self.na_sets[j];
        let thousands = self.options.thousands;
        let decimal = self.options.decimal;
        let missing = |field: Option<&[u8]>| match field {
            None => true,
            Some(bytes) => self.options.na_filter && na.contains(bytes),
        };
        let mut column = ColumnData {
            name: name.clone(),
            kind: Kind::Text,
            ints: Vec::new(),
            floats: Vec::new(),
            flags: Vec::new(),
            codes: Vec::new(),
            dictionary: Vec::new(),
            valid: Vec::with_capacity(rows),
        };
        let does_not_fit = |row: usize, bytes: &[u8], kind: Kind| {
            fault(
                "E_CSV_VALUE",
                format!(
                    "column `{name}`: `{}` is not {}",
                    String::from_utf8_lossy(bytes),
                    kind.name()
                ),
                self.store.lines[row] as usize,
                index + 1,
            )
        };
        let bool_value = |bytes: &[u8]| -> Option<bool> {
            if self.options.true_values.iter().any(|v| v == bytes) {
                Some(true)
            } else if self.options.false_values.iter().any(|v| v == bytes) {
                Some(false)
            } else {
                None
            }
        };
        let fixed = self.fixed[j];
        // Numbers first (as `int64`, then `float64`), then bool, then text; with true_values or
        // false_values given, bool is tried before the numbers.
        let mut order: Vec<Kind> = match fixed {
            Some(kind) => vec![kind],
            None if self.options.user_bool_values => {
                vec![Kind::Bool, Kind::I64, Kind::F64, Kind::Text]
            }
            None => vec![Kind::I64, Kind::F64, Kind::Bool, Kind::Text],
        };
        let mut all_missing = true;
        for r in 0..rows {
            if !missing(self.field(r, j)) {
                all_missing = false;
                break;
            }
        }
        if all_missing && fixed.is_none() {
            order = vec![Kind::F64];
        }
        if fixed.is_none() && rows == 0 {
            // No value to read a kind from: pandas has an object column, here text.
            order = vec![Kind::Text];
        }
        if fixed.is_none() && self.options.quoting == Quoting::NonNumeric && !all_missing {
            // As QUOTE_NONNUMERIC: a field in quotes is text and one outside them is a number
            // (a float, as pandas has it); a column with any quoted value is text.
            let quoted = (0..rows).any(|r| self.field_quoted(r, j) && !missing(self.field(r, j)));
            order = vec![if quoted { Kind::Text } else { Kind::F64 }];
        }
        'kinds: for kind in order {
            let last = fixed.is_some();
            column.valid.clear();
            column.ints.clear();
            column.floats.clear();
            column.flags.clear();
            column.codes.clear();
            column.dictionary.clear();
            column.kind = kind;
            match kind {
                Kind::I64 => {
                    column.ints.reserve(rows);
                    for r in 0..rows {
                        let field = self.field(r, j);
                        if missing(field) {
                            column.valid.push(false);
                            column.ints.push(0);
                            continue;
                        }
                        let bytes = field.unwrap_or_default();
                        match parse_int(bytes, thousands) {
                            Some((value, _)) => {
                                column.valid.push(true);
                                column.ints.push(value);
                            }
                            None if last => return Err(does_not_fit(r, bytes, kind)),
                            None => continue 'kinds,
                        }
                    }
                }
                Kind::F64 => {
                    column.floats.reserve(rows);
                    for r in 0..rows {
                        let field = self.field(r, j);
                        if missing(field) {
                            column.valid.push(false);
                            column.floats.push(0.0);
                            continue;
                        }
                        let bytes = field.unwrap_or_default();
                        let value = parse_float(bytes, decimal, thousands);
                        match value {
                            Some(value) => {
                                column.valid.push(true);
                                column.floats.push(value);
                            }
                            None if last => return Err(does_not_fit(r, bytes, kind)),
                            None => continue 'kinds,
                        }
                    }
                }
                Kind::Bool => {
                    column.flags.reserve(rows);
                    for r in 0..rows {
                        let field = self.field(r, j);
                        if missing(field) {
                            column.valid.push(false);
                            column.flags.push(false);
                            continue;
                        }
                        let bytes = field.unwrap_or_default();
                        match bool_value(bytes) {
                            Some(value) => {
                                column.valid.push(true);
                                column.flags.push(value);
                            }
                            None if last => return Err(does_not_fit(r, bytes, kind)),
                            None => continue 'kinds,
                        }
                    }
                }
                Kind::Text => {
                    column.codes.reserve(rows);
                    let mut seen: HashMap<&[u8], i64, std::hash::BuildHasherDefault<FieldHasher>> =
                        HashMap::default();
                    for r in 0..rows {
                        let field = self.field(r, j);
                        if missing(field) {
                            column.valid.push(false);
                            column.codes.push(0);
                            continue;
                        }
                        let bytes = field.unwrap_or_default();
                        let next = seen.len() as i64;
                        let code = *seen.entry(bytes).or_insert_with(|| {
                            column
                                .dictionary
                                .push(String::from_utf8_lossy(bytes).into_owned());
                            next
                        });
                        column.valid.push(true);
                        column.codes.push(code);
                    }
                }
            }
            return Ok(column);
        }
        unreachable!("text holds every value")
    }
}

/// Header names as pandas makes them: an empty name is `Unnamed: N`, a repeated name `NAME.1`, `NAME.2`...
fn unique_names(header: Vec<String>) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut names = Vec::with_capacity(header.len());
    for (index, name) in header.into_iter().enumerate() {
        let base = if name.is_empty() {
            format!("Unnamed: {index}")
        } else {
            name
        };
        let mut candidate = base.clone();
        if taken.contains(&candidate) {
            let counter = seen.entry(base.clone()).or_insert(0);
            loop {
                *counter += 1;
                candidate = format!("{base}.{counter}");
                if !taken.contains(&candidate) {
                    break;
                }
            }
        }
        taken.insert(candidate.clone());
        names.push(candidate);
    }
    names
}

/// Reads CSV text in memory (decoded from `options.encoding`) into columns.
pub fn read_bytes(
    bytes: &[u8],
    options: Options,
    meter: &mut Meter<'_>,
) -> Result<Vec<ColumnData>, CsvError> {
    let decoded = decode(bytes, &options.encoding, options.encoding_errors)?;
    let options = options.decoded();
    let mut reader = ColumnsReader::open(std::io::Cursor::new(decoded), options, meter)?;
    reader.read_all(meter)
}

/// The columns as the program sees them: a list of `CsvColumn` records.
pub fn columns_value(columns: Vec<ColumnData>) -> guion_model::Value {
    use guion_model::{ArrayData, ArrayValue, Shared, Value};
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    Value::from_list_items(
        columns
            .into_iter()
            .map(|column| {
                Value::Record(
                    "CsvColumn".into(),
                    Shared::new(vec![
                        Value::Text(column.name.into()),
                        Value::Text(column.kind.name().into()),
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
