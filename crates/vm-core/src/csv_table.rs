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
    /// A text column read for `frames` as offsets and bytes (`rows + 1` offsets; `codes` and
    /// `dictionary` are then empty). Empty otherwise.
    pub offsets: Vec<i64>,
    pub data: Vec<u8>,
}

/// Asked for by `frames` (the option `frames.pack_text`, not part of `std:csv`): mostly
/// distinct text columns are read as offsets and bytes, with no dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackText {
    /// Every text column, not only a mostly distinct one.
    pub always: bool,
    /// The most bytes of text one column may hold in this form.
    pub max: usize,
}

impl PackText {
    pub fn parse(value: &str) -> Option<Self> {
        let (mode, max) = value.split_once(':')?;
        let always = match mode {
            "rule" => false,
            "always" => true,
            _ => return None,
        };
        Some(PackText {
            always,
            max: max.parse().ok()?,
        })
    }
}

/// The rows of a column that the form is chosen from, and the fewest a column in the packed
/// form has (`frames`' own rule).
const PACK_ROWS: usize = 65_536;
/// The rows looked at before any are copied: a column that repeats there is left to the
/// dictionary at once.
const PACK_GLANCE: usize = 4096;

/// Whether at least half of the first `limit` cells are distinct (a missing cell is empty).
pub fn mostly_distinct<'a>(rows: usize, limit: usize, cell: impl Fn(usize) -> &'a [u8]) -> bool {
    let sampled = rows.min(limit);
    let mut seen: HashSet<&[u8], FieldBuild> = HashSet::default();
    let mut repeats = 0;
    for row in 0..sampled {
        if !seen.insert(cell(row)) {
            repeats += 1;
            if repeats > sampled / 2 {
                return false;
            }
        }
    }
    true
}

impl PackText {
    /// Whether to start reading a column of `rows` cells into offsets and bytes.
    pub fn begin<'a>(&self, rows: usize, cell: impl Fn(usize) -> &'a [u8]) -> bool {
        self.always || (rows >= PACK_GLANCE && mostly_distinct(rows, PACK_GLANCE, cell))
    }
}

/// Appends the rows of a text column, in either form, to offsets and bytes.
fn push_packed(out: &mut ColumnData, part: &ColumnData) {
    if part.offsets.is_empty() {
        for (&code, &present) in part.codes.iter().zip(&part.valid) {
            if present {
                if let Some(word) = part.dictionary.get(code as usize) {
                    out.data.extend_from_slice(word.as_bytes());
                }
            }
            out.offsets.push(out.data.len() as i64);
        }
    } else {
        let base = out.data.len() as i64;
        out.data.extend_from_slice(&part.data);
        out.offsets
            .extend(part.offsets[1..].iter().map(|&end| base + end));
    }
}

/// Keeps a column read as offsets and bytes in that form, or numbers it into a dictionary when
/// the whole column does not call for it.
pub fn settle_packed(column: &mut ColumnData, pack: PackText) {
    if column.offsets.is_empty() {
        return;
    }
    let rows = column.offsets.len() - 1;
    let offsets = &column.offsets;
    let data = &column.data;
    let cell = |row: usize| &data[offsets[row] as usize..offsets[row + 1] as usize];
    let keep = rows > 0
        && data.len() <= pack.max
        && (pack.always || (rows >= PACK_ROWS && mostly_distinct(rows, PACK_ROWS, cell)));
    if keep {
        return;
    }
    let mut seen: HashMap<&[u8], i64, FieldBuild> = HashMap::default();
    let mut codes = Vec::with_capacity(rows);
    let mut dictionary = Vec::new();
    for row in 0..rows {
        if !column.valid[row] {
            codes.push(0);
            continue;
        }
        let bytes = cell(row);
        let next = seen.len() as i64;
        codes.push(*seen.entry(bytes).or_insert_with(|| {
            dictionary.push(String::from_utf8_lossy(bytes).into_owned());
            next
        }));
    }
    drop(seen);
    column.codes = codes;
    column.dictionary = dictionary;
    column.offsets = Vec::new();
    column.data = Vec::new();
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

/// A file that can be read at any offset, from several threads at once (a native file: the
/// browser VM has none). The reader's own source reads it from the front; `position` says how far
/// that has got, so a read of all that is left can fetch it in parallel instead.
pub trait InputFile: Send + Sync {
    fn size(&self) -> u64;
    /// How many bytes the source reading this file has taken from it so far.
    fn position(&self) -> u64;
    /// Reads from `offset`, as `std::os::unix::fs::FileExt::read_at` does.
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize>;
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
    /// `index_col=False`: a data row with more fields than the header is cut to the header's width
    /// (instead of its leading fields becoming the index).
    index_false: bool,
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
    pack_text: Option<PackText>,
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
            index_false: false,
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
            pack_text: None,
            bad_lines: BadLines::Error,
        };
        let mut keep_default_na = true;
        let mut header_set = false;
        let mut na_values: Vec<Vec<u8>> = Vec::new();
        let mut extra_true: Vec<Vec<u8>> = Vec::new();
        let mut extra_false: Vec<Vec<u8>> = Vec::new();
        for (key, value) in pairs {
            match key {
                "frames.pack_text" => {
                    options.pack_text = Some(
                        PackText::parse(value)
                            .ok_or_else(|| option_error("`frames.pack_text` is not understood"))?,
                    );
                }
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
                "index_false" => options.index_false = boolean(key, value)?,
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

#[derive(Clone)]
struct Tokenizer {
    class: [u8; 256],
    /// One past the largest byte that has a class: a byte at or above it is plain text.
    special_below: u8,
    whitespace: bool,
    skip_space: bool,
    /// Plain separated lines (no initial-space skipping, whitespace separator or custom
    /// terminator) can be cut at their separators in one pass.
    plain: bool,
    /// Plain lines are left in the input (spans point into it) rather than copied.
    in_place: bool,
    /// The offset of the arena in the store's address space.
    bias: u32,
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
    /// Blank lines are skipped, and so a line of nothing but spaces and tabs is too (as the C reader skips it).
    skip_blank: bool,
}

/// The first position from `at` that may hold a byte with a class: eight bytes at a time are
/// compared with `below`, so a run of letters and digits is passed over in one step. A byte at
/// or after the returned position is looked up as any other; near the end of `bytes`, and when
/// `below` is over 128, `at` comes back as it was.
#[inline]
fn skip_plain(bytes: &[u8], mut at: usize, below: u8) -> usize {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const ONES: u64 = 0x0101_0101_0101_0101;
    if below > 128 {
        return at;
    }
    let limit = ONES * u64::from(below);
    while let Some(chunk) = bytes.get(at..at + 8) {
        let word = u64::from_le_bytes(chunk.try_into().expect("eight bytes"));
        // The high bit of each byte that is less than `below`; no borrow crosses bytes.
        let low = !(((word | HIGH) - limit) | word) & HIGH;
        if low != 0 {
            return at + (low.trailing_zeros() / 8) as usize;
        }
        at += 8;
    }
    at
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
        let special_below = (0..=u8::MAX)
            .rev()
            .find(|&byte| class[usize::from(byte)] != 0)
            .map_or(0, |byte| byte.saturating_add(1));
        Tokenizer {
            class,
            special_below,
            whitespace,
            skip_space: options.skipinitialspace,
            plain: !whitespace && !options.skipinitialspace && options.terminator.is_none(),
            in_place: false,
            bias: 0,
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
            skip_blank: options.skip_blank_lines && !whitespace,
        }
    }

    fn end_field(&mut self, arena: &[u8]) {
        let start =
            (self.field_start as u32 + self.bias) | if self.field_quoted { QUOTED } else { 0 };
        self.spans.push((start, arena.len() as u32 + self.bias));
        self.field_quoted = false;
        self.field_start = arena.len();
    }

    fn empty_field(&mut self, arena: &[u8]) {
        self.field_start = arena.len();
        self.end_field(arena);
    }

    /// Reads from `buffer` until a record ends or the buffer does. Returns the bytes used and, when a
    /// record ended, its kind.
    fn feed(
        &mut self,
        buffer: &[u8],
        arena: &mut Vec<u8>,
        origin: usize,
    ) -> (usize, Option<RecordKind>) {
        let (used, kind) = self.feed_bytes(buffer, arena, origin);
        if kind == Some(RecordKind::Data) && self.is_white_record(arena) {
            self.spans.clear();
            return (used, Some(RecordKind::Blank));
        }
        (used, kind)
    }

    /// The record in `spans` is one unquoted field of nothing but spaces and tabs: a blank line, which is skipped.
    fn is_white_record(&self, arena: &[u8]) -> bool {
        if !self.skip_blank || self.spans.len() != 1 {
            return false;
        }
        let (start, end) = self.spans[0];
        if start & QUOTED != 0 {
            return false;
        }
        let from = (start as usize).saturating_sub(self.bias as usize);
        let to = (end as usize).saturating_sub(self.bias as usize);
        arena
            .get(from..to)
            .is_some_and(|text| text.iter().all(|&byte| byte == b' ' || byte == b'\t'))
    }

    fn feed_bytes(
        &mut self,
        buffer: &[u8],
        arena: &mut Vec<u8>,
        origin: usize,
    ) -> (usize, Option<RecordKind>) {
        let mut at = 0usize;
        let length = buffer.len();
        if self.state == State::Start && !self.skip_lf {
            self.record_line = self.line;
        }
        if self.plain && self.state == State::Start && !self.skip_lf {
            if let Some(used) = self.plain_record(buffer, arena, origin) {
                return (used, Some(RecordKind::Data));
            }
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

    /// Files the plain lines that begin at `at` in `bytes` as rows, until a line that is not plain
    /// (or not whole, or too wide): the offset of that line. The text stays in `bytes`, which the
    /// store keeps as its input.
    fn plain_rows(
        &mut self,
        bytes: &[u8],
        mut at: usize,
        store: &mut Store<'_>,
        context: &RowContext<'_>,
    ) -> usize {
        let class = self.class;
        let width = context.width;
        let below = self.special_below;
        loop {
            self.spans.clear();
            let mut i = at;
            let mut from = at;
            let (end, next) = loop {
                i = skip_plain(bytes, i, below);
                let Some(&byte) = bytes.get(i) else {
                    self.spans.clear();
                    return at;
                };
                match class[byte as usize] {
                    0 => i += 1,
                    SEP => {
                        self.spans.push((from as u32, i as u32));
                        i += 1;
                        from = i;
                    }
                    TERM => break (i, i + 1),
                    CR if bytes.get(i + 1) == Some(&b'\n') => break (i, i + 2),
                    _ => {
                        self.spans.clear();
                        return at;
                    }
                }
            };
            if end == at
                || self.spans.len() >= width
                || (self.skip_blank
                    && self.spans.is_empty()
                    && bytes[from..end]
                        .iter()
                        .all(|&byte| byte == b' ' || byte == b'\t'))
            {
                // A blank line (spaces and tabs count), or one with more fields than the data has columns.
                self.spans.clear();
                return at;
            }
            self.spans.push((from as u32, end as u32));
            let found = self.spans.len();
            if context.identity {
                store.spans.extend_from_slice(&self.spans);
                for _ in found..width {
                    store.spans.push((NO_FIELD, NO_FIELD));
                }
            } else {
                for &column in context.used {
                    store.spans.push(match self.spans.get(column) {
                        Some(&span) => span,
                        None => (NO_FIELD, NO_FIELD),
                    });
                }
            }
            store.lines.push(self.line.min(u32::MAX as usize) as u32);
            store.rows += 1;
            self.line += 1;
            at = next;
        }
    }

    /// A record that is a whole line of plain text: no quote, escape or comment character, and
    /// ended by a line end that is in `buffer`. The fields are cut at the separators; the text is
    /// left where it is, or copied once (separators and all, the spans skip them). Anything else is left
    /// for the state machine (`None`, nothing changed).
    fn plain_record(&mut self, buffer: &[u8], arena: &mut Vec<u8>, origin: usize) -> Option<usize> {
        // Where the line's text is in the store's address space.
        let base = if self.in_place {
            origin
        } else {
            arena.len() + self.bias as usize
        };
        let mark = self.spans.len();
        let mut from = 0usize;
        let mut at = 0usize;
        let end;
        let used;
        loop {
            at = skip_plain(buffer, at, self.special_below);
            let Some(&byte) = buffer.get(at) else {
                self.spans.truncate(mark);
                return None;
            };
            match self.class[byte as usize] {
                0 => at += 1,
                SEP => {
                    self.spans.push(((base + from) as u32, (base + at) as u32));
                    at += 1;
                    from = at;
                }
                TERM => {
                    end = at;
                    used = at + 1;
                    break;
                }
                CR if buffer.get(at + 1) == Some(&b'\n') => {
                    end = at;
                    used = at + 2;
                    break;
                }
                _ => {
                    self.spans.truncate(mark);
                    return None;
                }
            }
        }
        if end == 0 {
            // A blank line.
            self.spans.truncate(mark);
            return None;
        }
        if self.skip_blank
            && self.spans.len() == mark
            && buffer[from..end]
                .iter()
                .all(|&byte| byte == b' ' || byte == b'\t')
        {
            // A line of spaces and tabs: the state machine reads it as the blank line it is.
            self.spans.truncate(mark);
            return None;
        }
        self.spans.push(((base + from) as u32, (base + end) as u32));
        if !self.in_place {
            arena.extend_from_slice(&buffer[..end]);
            self.field_start = arena.len();
        }
        self.line += 1;
        Some(used)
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
                if self.is_white_record(arena) {
                    self.spans.clear();
                    return Ok(Some(RecordKind::Blank));
                }
                Ok(Some(RecordKind::Data))
            }
        }
    }
}

// ---- Rows held for one read -----------------------------------------------------------------

/// The fields of the rows, as spans of one address space: an offset below `input.len()` is in
/// `input` (text a read left where it was, when it is plain), one at or above it is in `arena` (text
/// that had to be unquoted or unescaped), `input.len()` further on.
#[derive(Default, Clone)]
struct Store<'i> {
    input: &'i [u8],
    arena: Vec<u8>,
    /// Row-major: `used.len()` spans for each row.
    spans: Vec<(u32, u32)>,
    lines: Vec<u32>,
    rows: usize,
}

impl Store<'_> {
    /// The bytes of a field from its span.
    #[inline]
    fn bytes(&self, start: u32, end: u32) -> &[u8] {
        let (start, end) = (start as usize, end as usize);
        if start < self.input.len() {
            &self.input[start..end]
        } else {
            let shift = self.input.len();
            &self.arena[start - shift..end - shift]
        }
    }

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

/// What filing a record as a row depends on.
struct RowContext<'a> {
    width: usize,
    used: &'a [usize],
    /// Every column of the data is kept, in order.
    identity: bool,
    bad_lines: BadLines,
    strict_utf8: bool,
}

/// Files the record whose fields are in `tokenizer.spans` (its text begins at `record_start` in the
/// store's arena) as a data row, or drops it.
fn file_row(
    tokenizer: &mut Tokenizer,
    store: &mut Store<'_>,
    context: &RowContext<'_>,
    record_start: usize,
    line: usize,
) -> Result<bool, CsvError> {
    let fields = std::mem::take(&mut tokenizer.spans);
    let width = context.width;
    if fields.len() > width {
        store.arena.truncate(record_start);
        tokenizer.field_start = store.arena.len();
        return match context.bad_lines {
            BadLines::Skip => Ok(false),
            BadLines::Error => Err(fault(
                "R_CSV_MALFORMED",
                format!("expected {width} fields, saw {}", fields.len()),
                line,
                1,
            )),
        };
    }
    if context.strict_utf8 {
        if let Err(error) = std::str::from_utf8(&store.arena[record_start..]) {
            return Err(fault(
                "R_FILE_UTF8",
                "CSV data is not valid UTF-8",
                line,
                error.valid_up_to() + 1,
            ));
        }
    }
    if store.arena.len() >= (QUOTED - 1) as usize {
        // Field offsets are 31 bits: a read this large goes in chunks.
        return Err(CsvError::Allocation(store.arena.len()));
    }
    for &i in context.used {
        store.spans.push(match fields.get(i) {
            Some(&span) => span,
            None => (NO_FIELD, NO_FIELD),
        });
    }
    store.lines.push(line.min(u32::MAX as usize) as u32);
    store.rows += 1;
    tokenizer.spans = fields;
    tokenizer.spans.clear();
    tokenizer.field_start = store.arena.len();
    Ok(true)
}

// ---- Reading in pieces on several threads ---------------------------------------------------

/// Input below this many bytes is read by one thread.
const PARALLEL_READ_MIN: usize = 4 << 20;
/// The smallest piece of input one thread is given.
const PARALLEL_PIECE_MIN: usize = 256 << 10;

/// The two sizes above; a test can make them small enough for a short text to be cut up.
#[cfg(not(test))]
fn parallel_sizes() -> (usize, usize) {
    (PARALLEL_READ_MIN, PARALLEL_PIECE_MIN)
}

#[cfg(test)]
thread_local! {
    static PARALLEL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FORCED_SIZES: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn parallel_sizes() -> (usize, usize) {
    FORCED_SIZES
        .with(|forced| forced.get())
        .unwrap_or((PARALLEL_READ_MIN, PARALLEL_PIECE_MIN))
}
/// Input above this many bytes is read as it comes, by one thread.
const PARALLEL_READ_MAX: usize = 1 << 30;

/// How many threads split a read into records: one in the browser VM.
fn parallel_read_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::available_parallelism()
            .map_or(1, |count| count.get())
            .min(16)
    }
}

/// Where the pieces of `data` begin and end (the first is 0, the last the length): each cut is
/// just after a line end, and where the quote character is in use, at a place with an even number
/// of quote characters before it, so that no quoted field is likely to run across it.
fn piece_cuts(data: &[u8], options: &Options, threads: usize, balanced: bool) -> Vec<usize> {
    let pieces = (threads * 2)
        .min(data.len() / parallel_sizes().1.max(1))
        .max(1);
    let mut cuts = vec![0usize];
    // At first a cut is the next line end; if one of those fell inside a quoted field, the cuts
    // are made again where an even number of quote characters comes before them.
    let quote = match options.quoting {
        Quoting::None => None,
        _ if !balanced => None,
        _ => options.quote,
    };
    let mut quotes_before = 0usize;
    let mut counted_to = 0usize;
    for k in 1..pieces {
        let target = (data.len() / pieces * k).max(*cuts.last().unwrap_or(&0));
        let mut at = target;
        let cut = loop {
            let Some(found) = data[at..].iter().position(|&byte| byte == b'\n') else {
                break None;
            };
            let end = at + found + 1;
            if let Some(quote) = quote {
                quotes_before += data[counted_to..end]
                    .iter()
                    .filter(|&&b| b == quote)
                    .count();
                counted_to = end;
                if quotes_before % 2 == 1 {
                    // Inside a quoted field, if every quote character opens or closes one.
                    at = end;
                    continue;
                }
            }
            break Some(end);
        };
        match cut {
            Some(end) if end < data.len() && end > *cuts.last().unwrap_or(&0) => cuts.push(end),
            _ => break,
        }
    }
    cuts.push(data.len());
    cuts
}

/// The rows of one piece of the input, read from a record boundary, and each column of them.
/// What a chunk read in pieces must come to: its rows, the records (of every kind) and the
/// physical lines it spans.
#[derive(Clone, Copy)]
struct ChunkSpan {
    rows: usize,
    records: usize,
    lines: usize,
}

struct Piece<'i> {
    store: Store<'i>,
    /// The tokenizer's line counter when the piece ended.
    end_line: usize,
    /// The piece ended between records, so the next piece began where a record begins.
    clean_end: bool,
    error: Option<CsvError>,
    partials: Vec<Result<Partial, CsvError>>,
}

/// One column of one piece, read on its own.
struct Partial {
    rows: usize,
    /// False when no value of the column is present in the piece (any kind takes it).
    present: bool,
    /// Where, in the column's order of kinds, the kind is that holds every value of the piece.
    accepted: usize,
    column: Option<ColumnData>,
}

/// Splits `bytes` into records from the state `tokenizer` is in and files them as rows.
fn read_piece<'i>(
    mut tokenizer: Tokenizer,
    bytes: &'i [u8],
    last: bool,
    skip_blank_lines: bool,
    context: &RowContext<'_>,
) -> Piece<'i> {
    let mut store = Store {
        input: bytes,
        ..Store::default()
    };
    let lines_here = bytes.iter().filter(|&&byte| byte == b'\n').count() + 1;
    store.spans.reserve(lines_here * context.used.len());
    store.lines.reserve(lines_here);
    tokenizer.field_start = 0;
    // Plain lines stay in the input, which then has to be valid UTF-8 as a whole when it must be.
    tokenizer.in_place = !context.strict_utf8 || std::str::from_utf8(bytes).is_ok();
    tokenizer.bias = if bytes.len() < (QUOTED >> 1) as usize {
        bytes.len() as u32
    } else {
        0
    };
    if tokenizer.bias == 0 && !bytes.is_empty() {
        tokenizer.in_place = false;
        store.input = &[];
    }
    let mut error = None;
    let mut at = 0usize;
    loop {
        if tokenizer.plain
            && tokenizer.in_place
            && tokenizer.state == State::Start
            && !tokenizer.skip_lf
        {
            at = tokenizer.plain_rows(bytes, at, &mut store, context);
        }
        let record_start = store.arena.len();
        let (used, done) = tokenizer.feed(&bytes[at..], &mut store.arena, at);
        at += used;
        let kind = match done {
            Some(kind) => kind,
            None if last => match tokenizer.finish(&store.arena) {
                Ok(Some(kind)) => kind,
                Ok(None) => break,
                Err(fault) => {
                    error = Some(fault);
                    break;
                }
            },
            None => break,
        };
        let line = tokenizer.record_line;
        if kind == RecordKind::Dropped || (kind == RecordKind::Blank && skip_blank_lines) {
            store.arena.truncate(record_start);
            tokenizer.spans.clear();
            tokenizer.field_start = store.arena.len();
        } else if let Err(fault) = file_row(&mut tokenizer, &mut store, context, record_start, line)
        {
            error = Some(fault);
            break;
        }
        if tokenizer.eof {
            break;
        }
    }
    let clean_end = tokenizer.state == State::Start && !tokenizer.skip_lf;
    Piece {
        store,
        end_line: tokenizer.line,
        clean_end,
        error,
        partials: Vec::new(),
    }
}

/// An error with its line moved by `delta` lines (a piece counts its lines from where it began).
fn shift_line(error: CsvError, delta: i64) -> CsvError {
    match error {
        CsvError::Fault {
            code,
            message,
            line,
            column,
        } if line > 0 => CsvError::Fault {
            code,
            message,
            line: (line as i64 + delta).max(1) as usize,
            column,
        },
        other => other,
    }
}

/// Column `j` (file column `index`) from its parts in `pieces`, in order. Every part took the
/// first kind that held its own values; the column takes the first kind that holds all of them,
/// and a part that took an earlier kind is read again as that one.
fn join_column(
    j: usize,
    index: usize,
    pieces: &[Piece],
    deltas: &[i64],
    shell: &Converter<'_>,
) -> Result<ColumnData, CsvError> {
    use std::borrow::Cow;
    for (piece, &delta) in pieces.iter().zip(deltas) {
        if let Err(error) = &piece.partials[j] {
            return Err(shift_line(error.clone(), delta));
        }
    }
    let parts: Vec<&Partial> = pieces
        .iter()
        .map(|piece| match &piece.partials[j] {
            Ok(partial) => partial,
            Err(_) => unreachable!("errors returned above"),
        })
        .collect();
    let order = shell.column_order(j);
    let fixed = shell.fixed[j];
    let total: usize = parts.iter().map(|part| part.rows).sum();
    let mut position = parts
        .iter()
        .filter(|part| part.present)
        .map(|part| part.accepted)
        .max();
    let mut chosen: Vec<Option<Cow<'_, ColumnData>>> = Vec::new();
    let kind = match position {
        None => {
            // Nothing present anywhere: no kind to read, which `read_csv` calls float.
            for _ in &parts {
                chosen.push(None);
            }
            Kind::F64
        }
        Some(_) => 'search: loop {
            let at = position.unwrap_or(0);
            let candidate = order[at];
            chosen.clear();
            for (part, piece) in parts.iter().zip(pieces) {
                if !part.present {
                    chosen.push(None);
                } else if part.accepted == at || fixed.is_some() {
                    chosen.push(part.column.as_ref().map(Cow::Borrowed));
                } else {
                    match shell
                        .over(&piece.store)
                        .run_order(j, index, &[candidate], true)
                    {
                        Ok((column, _)) => chosen.push(Some(Cow::Owned(column))),
                        Err(_) => {
                            position = Some(at + 1);
                            continue 'search;
                        }
                    }
                }
            }
            break candidate;
        },
    };
    let mut column = ColumnData {
        name: shell.names[index].clone(),
        kind,
        ints: Vec::new(),
        floats: Vec::new(),
        flags: Vec::new(),
        codes: Vec::new(),
        dictionary: Vec::new(),
        valid: Vec::with_capacity(total),
        offsets: Vec::new(),
        data: Vec::new(),
    };
    let packed = kind == Kind::Text && chosen.iter().flatten().any(|part| !part.offsets.is_empty());
    if packed {
        column.offsets.reserve(total + 1);
        column.offsets.push(0);
        for (part, piece) in chosen.iter().zip(&parts) {
            match part {
                Some(part) => {
                    column.valid.extend_from_slice(&part.valid);
                    push_packed(&mut column, part);
                }
                None => {
                    column.valid.resize(column.valid.len() + piece.rows, false);
                    let end = column.data.len() as i64;
                    column
                        .offsets
                        .resize(column.offsets.len() + piece.rows, end);
                }
            }
        }
        if let Some(pack) = shell.options.pack_text {
            settle_packed(&mut column, pack);
        }
        return Ok(column);
    }
    match kind {
        Kind::I64 => column.ints.reserve(total),
        Kind::F64 => column.floats.reserve(total),
        Kind::Bool => column.flags.reserve(total),
        Kind::Text => column.codes.reserve(total),
    }
    let mut seen: HashMap<&str, i64, FieldBuild> = HashMap::default();
    for (part, piece) in chosen.iter().zip(&parts) {
        let rows = piece.rows;
        let Some(part) = part else {
            column.valid.resize(column.valid.len() + rows, false);
            match kind {
                Kind::I64 => column.ints.resize(column.ints.len() + rows, 0),
                Kind::F64 => column.floats.resize(column.floats.len() + rows, 0.0),
                Kind::Bool => column.flags.resize(column.flags.len() + rows, false),
                Kind::Text => column.codes.resize(column.codes.len() + rows, 0),
            }
            continue;
        };
        column.valid.extend_from_slice(&part.valid);
        match kind {
            Kind::I64 => column.ints.extend_from_slice(&part.ints),
            Kind::F64 => column.floats.extend_from_slice(&part.floats),
            Kind::Bool => column.flags.extend_from_slice(&part.flags),
            Kind::Text => {
                let mut local: Vec<i64> = Vec::with_capacity(part.dictionary.len());
                for word in &part.dictionary {
                    let next = seen.len() as i64;
                    let code = *seen.entry(word.as_str()).or_insert_with(|| {
                        column.dictionary.push(word.clone());
                        next
                    });
                    local.push(code);
                }
                // A missing value has code 0, whatever the dictionary holds.
                column
                    .codes
                    .extend(part.codes.iter().zip(&part.valid).map(|(&code, &present)| {
                        if present {
                            local.get(code as usize).copied().unwrap_or(0)
                        } else {
                            0
                        }
                    }));
            }
        }
    }
    Ok(column)
}

// ---- Numbers --------------------------------------------------------------------------------

/// A line of spaces and tabs only, with its line end: the C reader skips it as it skips an empty line.
fn is_white_line(line: &[u8]) -> bool {
    let body = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    body.iter().all(|&byte| byte == b' ' || byte == b'\t')
}

/// The bytes a number may be padded with: the ASCII white space, vertical tab included, as the C reader skips them.
/// A non-breaking space or any other Unicode space is part of the text, so the cell is text.
#[inline]
fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn trim_blanks(mut bytes: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = bytes {
        if is_blank(*first) {
            bytes = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = bytes {
        if is_blank(*last) {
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
    if token.is_empty() {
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
            // A thousands mark counts between and after digits, not before the first one (`,1` is text).
            _ if Some(byte) == thousands && digit => {}
            b'.' => return None,
            _ => return None,
        }
    }
    if !digit {
        return None;
    }
    // Whole numbers too long for any integer column (below i64's least or above u64's greatest) stay text, as pandas
    // keeps them; up to u64's greatest they are read as f64, since Frames has no unsigned column.
    if text.bytes().skip(1).all(|byte| byte.is_ascii_digit())
        && text
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_digit() || byte == b'+' || byte == b'-')
    {
        let negative = text.starts_with('-');
        let digits = text.trim_start_matches(['+', '-']);
        let digits = digits.trim_start_matches('0');
        let fits = if negative {
            digits.len() < 19 || (digits.len() == 19 && digits <= "9223372036854775808")
        } else {
            digits.len() < 20 || (digits.len() == 20 && digits <= "18446744073709551615")
        };
        if !fits {
            return None;
        }
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

// ---- The reader -----------------------------------------------------------------------------

/// Reads CSV from `R` into columns, a chunk of rows at a time.
pub struct ColumnsReader<R: BufRead> {
    source: R,
    options: Options,
    tokenizer: Tokenizer,
    store: Store<'static>,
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
    /// Input read ahead of `source` (by the parallel read, or handed over whole): it is used
    /// before `source` is.
    ahead: Vec<u8>,
    ahead_at: usize,
    /// About how many bytes the source holds (0 when not known).
    size_hint: usize,
    /// The file the source reads, when it can be read at any offset.
    input_file: Option<std::sync::Arc<dyn InputFile>>,
    /// `ahead` holds everything the source had left.
    ended: bool,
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

/// A fast hash for the dictionary of a text column. The keys are the file's own fields, and a file can be chosen to
/// make a fixed hash collide, so the hash starts from a seed that is different in each run (from the operating system's
/// random source through `RandomState`) and ends with a full mix of the bits. The dictionary's order and the codes come
/// from the order the values first appear, never from the hash, so the seed changes nothing that can be seen. Where the
/// platform has no random source (the browser build's `RandomState` has fixed keys) the seed is fixed and the mix alone
/// has to hold.
#[derive(Clone, Copy)]
struct FieldBuild(u64);

impl Default for FieldBuild {
    fn default() -> FieldBuild {
        FieldBuild(run_seed())
    }
}

fn run_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SEED.get_or_init(|| {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(0x6a09_e667_f3bc_c908);
        hasher.finish()
    })
}

impl std::hash::BuildHasher for FieldBuild {
    type Hasher = FieldHasher;
    fn build_hasher(&self) -> FieldHasher {
        FieldHasher(self.0 ^ 0x243f_6a88_85a3_08d3)
    }
}

struct FieldHasher(u64);

impl std::hash::Hasher for FieldHasher {
    fn finish(&self) -> u64 {
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut hash = self.0 ^ (bytes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            let word = u64::from_le_bytes(word);
            // A multiply that keeps the high half as well, so two words that differ in one bit cannot cancel.
            let wide =
                u128::from(hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835);
            hash = (wide as u64) ^ ((wide >> 64) as u64);
        }
        self.0 = hash;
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
    pub fn open(source: R, options: Options, meter: &mut Meter<'_>) -> Result<Self, CsvError> {
        Self::open_after(Vec::new(), source, options, meter)
    }

    /// Opens a reader whose input is `ahead` and then whatever `source` holds.
    pub fn open_after(
        ahead: Vec<u8>,
        mut source: R,
        options: Options,
        meter: &mut Meter<'_>,
    ) -> Result<Self, CsvError> {
        let mut ahead_at = 0;
        if is_utf8(&options.encoding) {
            // A UTF-8 byte-order mark is not text.
            if ahead.is_empty() {
                let buffer = source.fill_buf().map_err(|e| CsvError::Io(e.to_string()))?;
                if buffer.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    source.consume(3);
                }
            } else if ahead.starts_with(&[0xEF, 0xBB, 0xBF]) {
                ahead_at = 3;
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
            ahead,
            ahead_at,
            size_hint: 0,
            input_file: None,
            ended: false,
        };
        reader.read_header(meter)?;
        Ok(reader)
    }

    /// Says the source reads `file`, so that the rest of it can be read in parallel.
    pub fn use_input_file(&mut self, file: std::sync::Arc<dyn InputFile>) {
        self.size_hint = usize::try_from(file.size()).unwrap_or(usize::MAX);
        self.input_file = Some(file);
    }

    /// Says about how many bytes the source holds, so a read of all of them can make room once.
    pub fn expect_input(&mut self, bytes: u64) {
        self.size_hint = usize::try_from(bytes).unwrap_or(usize::MAX);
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
                let from_ahead = self.ahead_at < self.ahead.len();
                let buffer: &[u8] = if from_ahead {
                    &self.ahead[self.ahead_at..]
                } else if self.ended {
                    &[]
                } else {
                    self.source
                        .fill_buf()
                        .map_err(|e| CsvError::Io(e.to_string()))?
                };
                if buffer.is_empty() {
                    match self.tokenizer.finish(&self.store.arena)? {
                        Some(kind) => break kind,
                        None => return Ok(None),
                    }
                }
                let (used, done) = self.tokenizer.feed(buffer, &mut self.store.arena, 0);
                if from_ahead {
                    self.ahead_at += used;
                    if self.ahead_at >= self.ahead.len() {
                        self.ahead = Vec::new();
                        self.ahead_at = 0;
                    }
                } else {
                    self.source.consume(used);
                }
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
            self.read_first_row()?;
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

    /// The first data row says how wide the data is: a row with more fields than the header makes
    /// its leading fields the index (one column for each field more, named `\u{1}0`, `\u{1}1`...,
    /// which the caller turns into the index), as pandas reads it, or, with `index_col=False`, is
    /// cut to the header's width. The row is filed here; a later row longer than this one is a
    /// bad line.
    fn read_first_row(&mut self) -> Result<(), CsvError> {
        if self.options.nrows == Some(0) {
            return Ok(());
        }
        let Some((record_start, line)) = self.next_content_record()? else {
            return Ok(());
        };
        let extra = self.tokenizer.spans.len().saturating_sub(self.names.len());
        if extra > 0 {
            if self.options.index_false {
                // The fields past the header's are read as columns that are never kept.
                self.names.extend((0..extra).map(|_| String::new()));
            } else {
                let mut names: Vec<String> = (0..extra).map(|k| format!("\u{1}{k}")).collect();
                names.append(&mut self.names);
                self.names = names;
                let kept: Vec<usize> = self.used.iter().map(|&i| i + extra).collect();
                self.used = (0..extra).chain(kept).collect();
            }
        }
        self.push_record(record_start, line)?;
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
        let context = RowContext {
            width: self.names.len(),
            used: &self.used,
            identity: self.used.len() == self.names.len()
                && self
                    .used
                    .iter()
                    .enumerate()
                    .all(|(at, &column)| at == column),
            bad_lines: self.options.bad_lines,
            strict_utf8: self.strict_utf8,
        };
        file_row(
            &mut self.tokenizer,
            &mut self.store,
            &context,
            record_start,
            line,
        )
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

    /// Reads every remaining row, as columns, on several threads, when that gives the columns a
    /// single thread would. The input is cut at line ends into pieces; each is split into
    /// records and read into columns of its own at once, and the columns are joined in order. A
    /// cut is only right where no quoted field (or escaped line end) runs across it, which is
    /// known from the piece before it ending between records; when one does not, nothing has
    /// been changed and the single-threaded read goes on (`None`).
    fn read_all_parallel(
        &mut self,
        meter: &mut Meter<'_>,
    ) -> Result<Option<Vec<ColumnData>>, CsvError> {
        let threads = parallel_read_threads();
        if threads < 2
            || self.options.terminator.is_some()
            || self.options.quoting == Quoting::NonNumeric
            || self.exhausted
            || self.tokenizer.eof
            || self.tokenizer.state != State::Start
            || self.tokenizer.skip_lf
            || !self.tokenizer.spans.is_empty()
            || self.raw_index < self.options.skiprows
            || self.options.skip_lines.iter().any(|&i| i >= self.raw_index)
        {
            return Ok(None);
        }
        // The rest of the input, in one piece (up to a limit): what was read ahead, then the source.
        let mut data = if self.ahead_at < self.ahead.len() {
            self.ahead.split_off(self.ahead_at)
        } else {
            Vec::new()
        };
        self.ahead = Vec::new();
        self.ahead_at = 0;
        let (minimum, _) = parallel_sizes();
        let mut complete = false;
        if data.is_empty() {
            if let Some(read) = self.read_rest_in_parallel(threads, minimum)? {
                data = read;
                complete = true;
            }
        }
        if !complete && data.len() <= PARALLEL_READ_MAX {
            use std::io::Read;
            let room = (PARALLEL_READ_MAX + 1 - data.len()) as u64;
            data.reserve_exact(self.size_hint.min(PARALLEL_READ_MAX).saturating_add(1));
            (&mut self.source)
                .take(room)
                .read_to_end(&mut data)
                .map_err(|e| CsvError::Io(e.to_string()))?;
            complete = data.len() <= PARALLEL_READ_MAX;
        }
        // Whatever happens next, the single-threaded read can start from `data`.
        let viable = complete && data.len() >= minimum;
        self.ahead = data;
        if !viable {
            return Ok(None);
        }
        for balanced in [false, true] {
            let cuts = piece_cuts(&self.ahead, &self.options, threads, balanced);
            if cuts.len() < 3 {
                return Ok(None);
            }
            if let Some(columns) = self.read_pieces(&cuts, threads, None, meter)? {
                self.ahead = Vec::new();
                return Ok(Some(columns));
            }
        }
        Ok(None)
    }

    /// The rest of the input, read from the file at once by several threads: `None` when the
    /// source does not read a file like that, or what is left is not worth it.
    fn read_rest_in_parallel(
        &mut self,
        threads: usize,
        minimum: usize,
    ) -> Result<Option<Vec<u8>>, CsvError> {
        let Some(file) = self.input_file.clone() else {
            return Ok(None);
        };
        let buffered = self
            .source
            .fill_buf()
            .map_err(|e| CsvError::Io(e.to_string()))?
            .len() as u64;
        let (size, position) = (file.size(), file.position());
        if buffered == 0 || position < buffered || position > size {
            return Ok(None);
        }
        let offset = position - buffered;
        let length = size - offset;
        if length < minimum as u64 || length > PARALLEL_READ_MAX as u64 {
            return Ok(None);
        }
        let mut data = vec![0u8; length as usize];
        let block = 4 << 20;
        type Block<'a> = std::sync::Mutex<Option<(usize, &'a mut [u8])>>;
        let blocks: Vec<Block<'_>> = data
            .chunks_mut(block)
            .enumerate()
            .map(|(index, chunk)| std::sync::Mutex::new(Some((index * block, chunk))))
            .collect();
        let filled: Vec<std::sync::atomic::AtomicUsize> = (0..blocks.len())
            .map(|_| std::sync::atomic::AtomicUsize::new(0))
            .collect();
        let failure: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let next = std::sync::atomic::AtomicUsize::new(0);
        crate::parallel::run_on_pool(threads, &|| loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(slot) = blocks.get(at) else {
                break;
            };
            let Some((start, chunk)) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                continue;
            };
            let mut have = 0usize;
            while have < chunk.len() {
                match file.read_at(offset + (start + have) as u64, &mut chunk[have..]) {
                    Ok(0) => break,
                    Ok(count) => have += count,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        *failure.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(error.to_string());
                        break;
                    }
                }
            }
            filled[at].store(have, std::sync::atomic::Ordering::Relaxed);
        });
        drop(blocks);
        if let Some(message) = failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return Err(CsvError::Io(message));
        }
        // A file that shrank while it was read ends at the first block that came up short.
        let mut total = 0usize;
        for (index, have) in filled.iter().enumerate() {
            let have = have.load(std::sync::atomic::Ordering::Relaxed);
            total = index * block + have;
            if have < block.min(length as usize - index * block) {
                break;
            }
        }
        data.truncate(total);
        self.ended = true;
        Ok(Some(data))
    }

    /// Reads the pieces between `cuts` (see [`Self::read_all_parallel`]); `None` when a cut fell
    /// inside a record.
    ///
    /// With `chunk` the pieces are the rows of one chunk of a read that goes on afterwards: the
    /// read is `None` unless they hold exactly that many rows, and it ends where the pieces end
    /// (not at the end of the data).
    fn read_pieces(
        &mut self,
        cuts: &[usize],
        threads: usize,
        chunk: Option<ChunkSpan>,
        meter: &mut Meter<'_>,
    ) -> Result<Option<Vec<ColumnData>>, CsvError> {
        let count = cuts.len() - 1;
        let context = RowContext {
            width: self.names.len(),
            used: &self.used,
            identity: self.used.len() == self.names.len()
                && self
                    .used
                    .iter()
                    .enumerate()
                    .all(|(at, &column)| at == column),
            bad_lines: self.options.bad_lines,
            strict_utf8: self.strict_utf8,
        };
        let empty = Store::default();
        let shell = Converter {
            store: &empty,
            options: &self.options,
            used: &self.used,
            na_sets: &self.na_sets,
            fixed: &self.fixed,
            names: &self.names,
        };
        // Task 0 is the rows already read (the first row when there is no header); the others
        // are the pieces of the input.
        let slots: Vec<std::sync::Mutex<Option<Piece>>> =
            (0..=count).map(|_| std::sync::Mutex::new(None)).collect();
        // (A copy: the rows already read are small, and a read that goes on single-threaded
        // needs them where they are.)
        let first_cell = std::sync::Mutex::new(Some(self.store.clone()));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let bytes: &[u8] = &self.ahead;
        let first_tokenizer = &self.tokenizer;
        let options = &self.options;
        let width = self.used.len();
        let used = &self.used;
        crate::parallel::run_on_pool(threads, &|| loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if at > count {
                break;
            }
            let mut piece = if at == 0 {
                let store = first_cell
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .unwrap_or_default();
                Piece {
                    store,
                    end_line: 0,
                    clean_end: true,
                    error: None,
                    partials: Vec::new(),
                }
            } else {
                let tokenizer = if at == 1 {
                    first_tokenizer.clone()
                } else {
                    Tokenizer::new(options)
                };
                read_piece(
                    tokenizer,
                    &bytes[cuts[at - 1]..cuts[at]],
                    at == count,
                    options.skip_blank_lines,
                    &context,
                )
            };
            if piece.error.is_none() {
                let converter = shell.over(&piece.store);
                piece.partials = (0..width).map(|j| converter.convert_piece(j)).collect();
            }
            *slots[at].lock().unwrap_or_else(|e| e.into_inner()) = Some(piece);
        });
        let mut pieces: Vec<Piece> = Vec::with_capacity(count + 1);
        for slot in slots {
            match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
                Some(piece) => pieces.push(piece),
                None => return Ok(None),
            }
        }
        if (meter.cancelled)() {
            drop(pieces);
            return Err(CsvError::Cancelled);
        }
        // Where each piece's lines begin, and whether every cut fell between records.
        let mut deltas: Vec<i64> = Vec::with_capacity(count + 1);
        deltas.push(0);
        let mut delta = 0i64;
        for index in 1..=count {
            deltas.push(delta);
            if let Some(error) = pieces[index].error.clone() {
                drop(pieces);
                return Err(shift_line(error, delta));
            }
            if (index < count || chunk.is_some()) && !pieces[index].clean_end {
                drop(pieces);
                return Ok(None);
            }
            // The next piece counts its lines from 1, and its first line is the one this ended on.
            delta += pieces[index].end_line as i64 - 1;
        }
        let rows: usize = pieces.iter().map(|piece| piece.store.rows).sum();
        if chunk.is_some_and(|span| span.rows != rows) {
            drop(pieces);
            return Ok(None);
        }
        let arena_bytes: usize = pieces.iter().map(|piece| piece.store.arena.len()).sum();
        if rows == 0 || arena_bytes >= (QUOTED - 1) as usize {
            drop(pieces);
            return Ok(None);
        }
        // Charge the rows, as the single-threaded read does as it goes (the input is the host's
        // own, short-lived buffer).
        let held: usize = pieces.iter().map(|piece| piece.store.accounted()).sum();
        let more = held.saturating_sub(self.charged);
        if more > 0 && !(meter.charge)(more) {
            drop(pieces);
            return Ok(None);
        }
        self.charged = self.charged.max(held);
        // Join the columns, one thread to a column.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let built: Vec<std::sync::Mutex<Option<Result<ColumnData, CsvError>>>> =
            (0..width).map(|_| std::sync::Mutex::new(None)).collect();
        {
            let pieces = &pieces;
            let deltas = &deltas;
            let shell = &shell;
            crate::parallel::run_on_pool(threads.min(width), &|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if at >= width {
                    break;
                }
                let column = join_column(at, used[at], pieces, deltas, shell);
                *built[at].lock().unwrap_or_else(|e| e.into_inner()) = Some(column);
            });
        }
        let mut columns = Vec::with_capacity(width);
        let mut failure = None;
        for slot in built {
            match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
                Some(Ok(column)) => columns.push(column),
                Some(Err(error)) => {
                    failure = Some(error);
                    break;
                }
                None => {
                    failure = Some(CsvError::Io("a column was not built".into()));
                    break;
                }
            }
        }
        if let Some(error) = failure {
            drop(columns);
            drop(pieces);
            return Err(error);
        }
        drop(pieces);
        self.data_rows += rows;
        if let Some(span) = chunk {
            // The next chunk begins on the line after the chunk's last, with the next record.
            self.raw_index += span.records;
            self.tokenizer.line += span.lines;
        } else {
            self.tokenizer.eof = true;
            self.exhausted = true;
        }
        self.store = Store::default();
        for column in &columns {
            let size = column_bytes(column);
            if !(meter.charge)(size) {
                (meter.release)(self.charged);
                self.charged = 0;
                return Err(CsvError::Allocation(size));
            }
        }
        (meter.release)(self.charged);
        self.charged = 0;
        #[cfg(test)]
        PARALLEL_READS.with(|reads| reads.set(reads.get() + 1));
        Ok(Some(columns))
    }

    /// The next `rows` rows, read like [`Self::read_all_parallel`] reads the whole input: the
    /// bytes of the chunk are found by a scan that follows the quotes (a line end inside a quoted
    /// field does not end a row; a blank line, and a line that begins with the comment character,
    /// are not rows), cut at line ends and read on several threads. The scan does not make the
    /// columns: where it is wrong (a quote in the middle of an unquoted field, say) the pieces do
    /// not come to exactly `rows` rows ending between records, and the answer is `None`, as it is
    /// when an escape character, a custom terminator or a bare `\r` is in play, when fewer than
    /// `rows` rows are left, or when the chunk is small. Nothing has changed then, and the
    /// single-threaded read reads the chunk and gives the same columns. Cells and missing values
    /// are read by the pieces' own readers, as for the whole input.
    fn next_chunk_parallel(
        &mut self,
        rows: usize,
        meter: &mut Meter<'_>,
    ) -> Result<Option<Vec<ColumnData>>, CsvError> {
        let threads = parallel_read_threads();
        // The first data row is read when the reader opens: the chunk's other rows are scanned for.
        let held = self.store.rows;
        if threads < 2
            || rows == 0
            || self.options.terminator.is_some()
            || self.options.quoting == Quoting::NonNumeric
            || self.options.escape.is_some()
            || !matches!(self.options.sep, Separator::Byte(_))
            || self.options.skipfooter != 0
            || self.exhausted
            || self.tokenizer.eof
            || self.tokenizer.state != State::Start
            || self.tokenizer.skip_lf
            || !self.tokenizer.spans.is_empty()
            || self.store.rows >= rows
            || self.names.is_empty()
            || self.raw_index < self.options.skiprows
            || self.options.skip_lines.iter().any(|&i| i >= self.raw_index)
        {
            return Ok(None);
        }
        let (minimum, _) = parallel_sizes();
        let minimum = minimum / 4;
        if self.ahead_at > 0 {
            self.ahead.drain(..self.ahead_at);
            self.ahead_at = 0;
        }
        let quote = match (self.options.quoting, self.options.quote) {
            (Quoting::None, _) | (_, None) => None,
            (_, Some(quote)) => Some(quote),
        };
        let comment = self.options.comment;
        let skip_blank = self.options.skip_blank_lines;
        let separator = match self.options.sep {
            Separator::Byte(sep) => Some(sep),
            Separator::Whitespace => None,
        };
        // The scan reads whole lines, from `at`, and goes on where it stopped when more is read.
        let mut at = 0usize;
        let mut in_quote = false;
        let (mut content, mut records, mut lines) = (0usize, 0usize, 0usize);
        let end = loop {
            let mut done = None;
            while done.is_none() {
                let Some(found) = self.ahead[at..].iter().position(|&byte| byte == b'\n') else {
                    break;
                };
                let line = &self.ahead[at..at + found + 1];
                at += found + 1;
                lines += 1;
                let quotes = quote.map_or(0, |q| line.iter().filter(|&&b| b == q).count());
                if in_quote {
                    if quotes % 2 == 1 {
                        in_quote = false;
                        records += 1;
                        content += 1;
                    }
                } else if line == b"\n"
                    || line == b"\r\n"
                    || (skip_blank
                        && separator.is_some_and(|sep| sep != b' ' && sep != b'\t')
                        && is_white_line(line))
                {
                    records += 1;
                    if !skip_blank {
                        content += 1;
                    }
                } else if comment.is_some_and(|c| line[0] == c) {
                    records += 1;
                } else if comment.is_some_and(|c| line.contains(&c)) {
                    // A comment may end the line early: leave it to the single-threaded read.
                    return Ok(None);
                } else if quotes % 2 == 1 {
                    in_quote = true;
                } else {
                    records += 1;
                    content += 1;
                }
                if content == rows - held && !in_quote {
                    done = Some(at);
                }
            }
            if let Some(end) = done {
                break end;
            }
            if self.ended || self.ahead.len() > PARALLEL_READ_MAX {
                return Ok(None);
            }
            use std::io::Read;
            let before = self.ahead.len();
            (&mut self.source)
                .take(1 << 20)
                .read_to_end(&mut self.ahead)
                .map_err(|e| CsvError::Io(e.to_string()))?;
            if self.ahead.len() == before {
                self.ended = true;
                return Ok(None);
            }
        };
        if end < minimum {
            return Ok(None);
        }
        // A `\r` that does not end a line ends a record on its own.
        let span = &self.ahead[..end];
        if span.contains(&b'\r')
            && span
                .iter()
                .enumerate()
                .any(|(index, &byte)| byte == b'\r' && span.get(index + 1) != Some(&b'\n'))
        {
            return Ok(None);
        }
        let chunk = ChunkSpan {
            rows,
            records,
            lines,
        };
        let rest = self.ahead.split_off(end);
        for balanced in [false, true] {
            let cuts = piece_cuts(&self.ahead, &self.options, threads, balanced);
            if cuts.len() < 3 {
                break;
            }
            match self.read_pieces(&cuts, threads, Some(chunk), meter) {
                Ok(Some(columns)) => {
                    self.ahead = rest;
                    return Ok(Some(columns));
                }
                Ok(None) => {}
                // The scan took the end of the chunk inside a quoted field (a stray quote in an
                // unquoted field, say) or the data is malformed: one thread reads the chunk and
                // says what is wrong, after the chunks before it, as it always did. Only a
                // budget or cancellation answer is final here.
                Err(CsvError::Fault { .. }) => {}
                Err(error) => {
                    self.ahead.extend_from_slice(&rest);
                    return Err(error);
                }
            }
        }
        self.ahead.extend_from_slice(&rest);
        Ok(None)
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
        if self.options.nrows.is_none() {
            if let Some(columns) = self.next_chunk_parallel(rows, meter)? {
                self.handed_out = true;
                return Ok(Some(columns));
            }
        }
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
        if nrows.is_none() && footer == 0 {
            if let Some(columns) = self.read_all_parallel(meter)? {
                return Ok(columns);
            }
        }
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
            let size = column_bytes(&column);
            if !(meter.charge)(size) {
                return Err(CsvError::Allocation(size));
            }
            // The columns outlive the read; the caller owns their charge from here.
            columns.push(column);
        }
        Ok(columns)
    }
}

/// The bytes a column holds, as charged.
fn column_bytes(column: &ColumnData) -> usize {
    column.ints.len() * 8
        + column.floats.len() * 8
        + column.flags.len()
        + column.codes.len() * 8
        + column.valid.len()
        + column.offsets.len() * 8
        + column.data.len()
        + column
            .dictionary
            .iter()
            .map(|text| text.len() + 24)
            .sum::<usize>()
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
#[derive(Clone, Copy)]
struct Converter<'a> {
    store: &'a Store<'a>,
    options: &'a Options,
    used: &'a [usize],
    na_sets: &'a [NaSet],
    fixed: &'a [Option<Kind>],
    names: &'a [String],
}

impl<'a> Converter<'a> {
    /// The same reading of rows held in another store.
    fn over<'b>(&self, store: &'b Store<'b>) -> Converter<'b>
    where
        'a: 'b,
    {
        Converter { store, ..*self }
    }

    #[inline]
    fn field(&self, row: usize, j: usize) -> Option<&[u8]> {
        let (start, end) = self.store.spans[row * self.used.len() + j];
        if start == NO_FIELD {
            None
        } else {
            Some(self.store.bytes(start & !QUOTED, end))
        }
    }

    /// Whether the field was written in quotes.
    fn field_quoted(&self, row: usize, j: usize) -> bool {
        let (start, _) = self.store.spans[row * self.used.len() + j];
        start != NO_FIELD && start & QUOTED != 0
    }

    /// The kinds tried for column `j`, in order: the first that holds every value that is present.
    fn column_order(&self, j: usize) -> Vec<Kind> {
        match self.fixed[j] {
            Some(kind) => vec![kind],
            None if self.options.user_bool_values => {
                vec![Kind::Bool, Kind::I64, Kind::F64, Kind::Text]
            }
            None => vec![Kind::I64, Kind::F64, Kind::Bool, Kind::Text],
        }
    }

    /// Column `j` of this store alone, as one piece of a column read in pieces (not for
    /// `QUOTE_NONNUMERIC`, whose kind depends on every value).
    fn convert_piece(&self, j: usize) -> Result<Partial, CsvError> {
        let rows = self.store.rows;
        let index = self.used[j];
        let fixed = self.fixed[j];
        let na = &self.na_sets[j];
        let present = (0..rows).any(|r| match self.field(r, j) {
            None => false,
            Some(bytes) => !(self.options.na_filter && na.contains(bytes)),
        });
        if !present && fixed.is_none() {
            return Ok(Partial {
                rows,
                present: false,
                accepted: 0,
                column: None,
            });
        }
        let order = self.column_order(j);
        let (column, accepted) = self.run_order(j, index, &order, fixed.is_some())?;
        Ok(Partial {
            rows,
            present: true,
            accepted,
            column: Some(column),
        })
    }

    fn convert_column(&self, j: usize, index: usize) -> Result<ColumnData, CsvError> {
        let rows = self.store.rows;
        let na = &self.na_sets[j];
        let missing = |field: Option<&[u8]>| match field {
            None => true,
            Some(bytes) => self.options.na_filter && na.contains(bytes),
        };
        let fixed = self.fixed[j];
        // Numbers first (as `int64`, then `float64`), then bool, then text; with true_values or
        // false_values given, bool is tried before the numbers.
        let mut order = self.column_order(j);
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
        // A value outside quotes that is not a number is an error there (pandas: it cannot be
        // converted to float), where it would otherwise move on to the next kind.
        let strict = fixed.is_some()
            || (self.options.quoting == Quoting::NonNumeric && order == [Kind::F64]);
        self.run_order(j, index, &order, strict)
            .map(|(mut column, _)| {
                if let Some(pack) = self.options.pack_text {
                    settle_packed(&mut column, pack);
                }
                column
            })
    }

    /// Reads column `j` as the first of `order` that holds every value that is present, and says
    /// which that was. With `strict`, a value that does not fit the one kind is an error.
    fn run_order(
        &self,
        j: usize,
        index: usize,
        order: &[Kind],
        strict: bool,
    ) -> Result<(ColumnData, usize), CsvError> {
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
            offsets: Vec::new(),
            data: Vec::new(),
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
        'kinds: for (position, &kind) in order.iter().enumerate() {
            let last = strict;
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
                Kind::Text
                    if self.options.pack_text.is_some_and(|pack| {
                        pack.begin(rows, |r| self.field(r, j).unwrap_or_default())
                    }) =>
                {
                    column.offsets.reserve(rows + 1);
                    column.offsets.push(0);
                    // The bytes are reserved at once, so they are not moved as they grow.
                    let width = self.used.len();
                    let held: usize = self
                        .store
                        .spans
                        .iter()
                        .skip(j)
                        .step_by(width.max(1))
                        .take(rows)
                        .map(|&(start, end)| {
                            if start == NO_FIELD {
                                0
                            } else {
                                (end - (start & !QUOTED)) as usize
                            }
                        })
                        .sum();
                    column.data.reserve(held);
                    for r in 0..rows {
                        let field = self.field(r, j);
                        let present = !missing(field);
                        if present {
                            let bytes = field.unwrap_or_default();
                            // Most fields are ASCII, which is seen without a call.
                            if bytes.is_ascii() || std::str::from_utf8(bytes).is_ok() {
                                column.data.extend_from_slice(bytes);
                            } else {
                                column
                                    .data
                                    .extend_from_slice(String::from_utf8_lossy(bytes).as_bytes());
                            }
                        }
                        column.valid.push(present);
                        column.offsets.push(column.data.len() as i64);
                    }
                }
                Kind::Text => {
                    column.codes.reserve(rows);
                    let mut seen: HashMap<&[u8], i64, FieldBuild> = HashMap::default();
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
            return Ok((column, position));
        }
        unreachable!("text holds every value")
    }
}

/// Header names as pandas makes them: an empty name is `Unnamed: N`, and a repeated name takes the next free `NAME.1`,
/// `NAME.2`... counting from the number of times the name has been used. Named columns are made unique before unnamed ones,
/// and a candidate that is a name anywhere in the header, as it stands so far, is passed over (`a,a,a.1` is `a`, `a.2`, `a.1`).
fn unique_names(header: Vec<String>) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(header.len());
    let mut unnamed: Vec<usize> = Vec::new();
    for (index, name) in header.into_iter().enumerate() {
        if name.is_empty() {
            unnamed.push(index);
            names.push(format!("Unnamed: {index}"));
        } else {
            names.push(name);
        }
    }
    // How many columns hold each name now, so that "is this a name in the header" is one lookup.
    let mut present: HashMap<String, usize> = HashMap::new();
    for name in &names {
        *present.entry(name.clone()).or_insert(0) += 1;
    }
    let order: Vec<usize> = (0..names.len())
        .filter(|index| !unnamed.contains(index))
        .chain(unnamed.iter().copied())
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for index in order {
        let old = names[index].clone();
        let mut column = old.clone();
        let mut count = counts.get(&column).copied().unwrap_or(0);
        while count > 0 {
            counts.insert(old.clone(), count + 1);
            column = format!("{old}.{count}");
            if present.get(&column).copied().unwrap_or(0) > 0 {
                count += 1;
            } else {
                count = counts.get(&column).copied().unwrap_or(0);
            }
        }
        counts.insert(column.clone(), count + 1);
        if column != old {
            if let Some(held) = present.get_mut(&old) {
                *held -= 1;
            }
            *present.entry(column.clone()).or_insert(0) += 1;
            names[index] = column;
        }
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
    let mut reader =
        ColumnsReader::open_after(decoded, std::io::Cursor::new(Vec::new()), options, meter)?;
    reader.read_all(meter)
}

/// One column from text cells held in memory, read with the delimited-file reader's own rules:
/// the same missing values, number forms and bool texts, and the same order of kinds. The cells
/// are the field texts as they are (nothing is unquoted). `options` is read as for a file; the
/// separator, quote and header options do not apply.
pub fn text_column(name: &str, cells: &[&str], options: &Options) -> Result<ColumnData, CsvError> {
    let total: usize = cells.iter().map(|cell| cell.len()).sum();
    if total >= QUOTED as usize - 1 {
        return Err(option_error("the cells hold more than 2 GiB of text"));
    }
    let mut input = Vec::with_capacity(total);
    let mut spans = Vec::with_capacity(cells.len());
    for cell in cells {
        let start = input.len() as u32;
        input.extend_from_slice(cell.as_bytes());
        spans.push((start, input.len() as u32));
    }
    let store = Store {
        input: &input,
        arena: Vec::new(),
        spans,
        lines: (1..=cells.len() as u32).collect(),
        rows: cells.len(),
    };
    let mut values = if options.na_filter {
        options.na_global.clone()
    } else {
        Vec::new()
    };
    if options.na_filter {
        if let Some(extra) = options.na_by_column.get(name) {
            values.extend(extra.iter().cloned());
        }
    }
    let na_sets = [NaSet::new(values)];
    let used = [0usize];
    let fixed = [None];
    let names = [name.to_owned()];
    let converter = Converter {
        store: &store,
        options,
        used: &used,
        na_sets: &na_sets,
        fixed: &fixed,
        names: &names,
    };
    converter.convert_column(0, 0)
}

/// The bytes of text in one entry of the list a packed column is handed over in, so that no
/// text passes the limit on one value.
const PIECE_BYTES: usize = 1 << 20;

/// The rows' bytes as texts of about [`PIECE_BYTES`], each ending where a row ends
/// (`offsets` has one more entry than there are rows, the first 0), so that no text passes the
/// limit on one value.
pub fn text_pieces(offsets: &[i64], data: &[u8]) -> Vec<String> {
    let mut from = 0;
    let mut cuts = Vec::new();
    for (row, &end) in offsets.iter().enumerate() {
        let end = end as usize;
        if end - from >= PIECE_BYTES || (row + 1 == offsets.len() && end > from) {
            cuts.push(from..end);
            from = end;
        }
    }
    // Each piece is checked and copied by itself, so the pieces are shared out over the threads.
    let slots: Vec<std::sync::Mutex<String>> = cuts.iter().map(|_| Default::default()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = crate::parallel::threads_for_elements(data.len()).clamp(1, cuts.len().max(1));
    crate::parallel::run_on_pool(threads, &|| loop {
        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(cut) = cuts.get(at) else {
            return;
        };
        let bytes = &data[cut.clone()];
        let piece = std::str::from_utf8(bytes).map_or_else(
            |_| String::from_utf8_lossy(bytes).into_owned(),
            str::to_owned,
        );
        *slots[at].lock().unwrap_or_else(|e| e.into_inner()) = piece;
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().unwrap_or_else(|e| e.into_inner()))
        .collect()
}

/// A column in the packed form is handed to `frames` in the record's own fields: the kind
/// `packed_text`, the offsets in `ints` and all the text in `dictionary`, in pieces that end
/// where a row ends.
pub fn hand_over_packed(column: &mut ColumnData) -> Option<&'static str> {
    if column.offsets.is_empty() {
        return None;
    }
    column.ints = std::mem::take(&mut column.offsets);
    let data = std::mem::take(&mut column.data);
    column.dictionary = text_pieces(&column.ints, &data);
    Some("packed_text")
}

/// The columns as the program sees them: a list of `CsvColumn` records.
pub fn columns_value(columns: Vec<ColumnData>) -> guion_model::Value {
    use guion_model::{ArrayData, ArrayValue, Shared, Value};
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    Value::from_list_items(
        columns
            .into_iter()
            .map(|mut column| {
                let kind = hand_over_packed(&mut column).unwrap_or(column.kind.name());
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

    #[test]
    fn plain_bytes_are_skipped_up_to_the_first_that_may_have_a_class() {
        let alphabet = *b"abz09 ,;|\t\n\r\"#.-_\x00\x7f\x80\xc3\xff";
        let mut seed = 7u64;
        for length in 0..200 {
            let bytes: Vec<u8> = (0..length)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    // Mostly letters, so that there are runs longer than a word.
                    if (seed >> 60) < 12 {
                        b'q'
                    } else {
                        alphabet[(seed >> 33) as usize % alphabet.len()]
                    }
                })
                .collect();
            for below in [0u8, 1, 11, 45, 60, 125, 128, 129, 255] {
                for from in 0..=bytes.len() {
                    let found = super::skip_plain(&bytes, from, below);
                    assert!(found >= from && found <= bytes.len());
                    assert!(bytes[from..found].iter().all(|&byte| byte >= below));
                    if below <= 128 && found + 8 <= bytes.len() {
                        assert!(bytes[found] < below);
                    }
                }
            }
        }
    }

    fn read(
        bytes: &[u8],
        pairs: &[(&str, &str)],
        pieces: Option<usize>,
    ) -> (Result<Vec<ColumnData>, CsvError>, usize) {
        FORCED_SIZES.with(|forced| forced.set(pieces.map(|size| (0, size))));
        let before = PARALLEL_READS.with(|reads| reads.get());
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        let result = Options::from_pairs(pairs.iter().copied())
            .and_then(|options| read_bytes(bytes, options, &mut meter));
        FORCED_SIZES.with(|forced| forced.set(None));
        let reads = PARALLEL_READS.with(|reads| reads.get()) - before;
        (result, reads)
    }

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    /// A table with every awkward thing a cut could land in.
    fn table(rows: usize, seed: u64, awkward: bool) -> Vec<u8> {
        let mut random = Lcg(seed);
        let mut out = String::from("id,price,name,note,flag\n");
        for row in 0..rows {
            let name = match random.next() % 5 {
                0 => format!("\"quoted, name {row}\""),
                1 if awkward => format!("\"two\nlines {row}\""),
                2 if awkward => format!("\"say \"\"hi\"\" {row}\""),
                3 => String::new(),
                _ => format!("n{}", random.next() % 100),
            };
            let note = if awkward && random.next().is_multiple_of(7) {
                format!("\"a\r\nb\nc{row}\"")
            } else {
                format!("note {}", random.next() % 1000)
            };
            let ending = if awkward && row % 3 == 0 {
                "\r\n"
            } else {
                "\n"
            };
            out.push_str(&format!(
                "{row},{}.{},{name},{note},{}{ending}",
                random.next() % 1000,
                random.next() % 100,
                if random.next().is_multiple_of(2) {
                    "true"
                } else {
                    "false"
                }
            ));
            if awkward && row % 11 == 0 {
                out.push('\n');
            }
        }
        out.into_bytes()
    }

    fn describe_difference(
        split: &Result<Vec<ColumnData>, CsvError>,
        single: &Result<Vec<ColumnData>, CsvError>,
    ) -> String {
        match (split, single) {
            (Ok(split), Ok(single)) => {
                if split.len() != single.len() {
                    return format!("{} columns against {}", split.len(), single.len());
                }
                for (a, b) in split.iter().zip(single) {
                    if a.name != b.name || a.kind != b.kind {
                        return format!(
                            "column {}: {:?} against {} {:?}",
                            a.name, a.kind, b.name, b.kind
                        );
                    }
                    for (field, same) in [
                        ("ints", a.ints == b.ints),
                        ("floats", a.floats == b.floats),
                        ("flags", a.flags == b.flags),
                        ("codes", a.codes == b.codes),
                        ("dictionary", a.dictionary == b.dictionary),
                        ("valid", a.valid == b.valid),
                    ] {
                        if !same {
                            let at = a.valid.iter().zip(&b.valid).position(|(x, y)| x != y);
                            return format!("column {} differs in {field} (first valid difference {at:?}; lengths {} {})", a.name, a.valid.len(), b.valid.len());
                        }
                    }
                }
                "no difference found".into()
            }
            (split, single) => format!(
                "{:?} against {:?}",
                split.as_ref().err(),
                single.as_ref().err()
            ),
        }
    }

    fn same(bytes: &[u8], pairs: &[(&str, &str)]) -> usize {
        let (single, none) = read(bytes, pairs, None);
        assert_eq!(none, 0);
        let mut most = 0;
        for piece in [64usize, 200, 1000] {
            let (split, reads) = read(bytes, pairs, Some(piece));
            assert!(
                split == single,
                "piece size {piece}, options {pairs:?}: {}",
                describe_difference(&split, &single)
            );
            most = most.max(reads);
        }
        most
    }

    /// Every chunk of `bytes` read `rows` at a time, and the number of chunks read in pieces.
    fn chunks(
        bytes: &[u8],
        pairs: &[(&str, &str)],
        rows: usize,
        pieces: Option<usize>,
    ) -> (Vec<Result<Vec<ColumnData>, CsvError>>, usize) {
        FORCED_SIZES.with(|forced| forced.set(pieces.map(|size| (0, size))));
        let before = PARALLEL_READS.with(|reads| reads.get());
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        let mut out = Vec::new();
        let opened = Options::from_pairs(pairs.iter().copied()).and_then(|options| {
            let decoded = decode(bytes, &options.encoding, options.encoding_errors)?;
            let options = options.decoded();
            ColumnsReader::open_after(
                decoded,
                std::io::Cursor::new(Vec::new()),
                options,
                &mut meter,
            )
        });
        match opened {
            Err(error) => out.push(Err(error)),
            Ok(mut reader) => loop {
                match reader.next_chunk(rows, &mut meter) {
                    Ok(Some(columns)) => out.push(Ok(columns)),
                    Ok(None) => break,
                    Err(error) => {
                        out.push(Err(error));
                        break;
                    }
                }
            },
        }
        FORCED_SIZES.with(|forced| forced.set(None));
        let reads = PARALLEL_READS.with(|reads| reads.get()) - before;
        (out, reads)
    }

    /// Lines with no quote, `\r` or blank line, whose columns change kind part way.
    fn plain_table(rows: usize, seed: u64) -> Vec<u8> {
        let mut random = Lcg(seed);
        let mut out = String::from("id,price,name,flag,late\n");
        for row in 0..rows {
            let price = if row < rows / 3 {
                format!("{}", random.next() % 1000)
            } else {
                format!("{}.{}", random.next() % 1000, random.next() % 100)
            };
            let name = match random.next() % 6 {
                0 => String::new(),
                _ => format!("n{}", random.next() % 50),
            };
            let late = if row < rows / 2 {
                String::new()
            } else if row % 9 == 0 {
                "x".to_string()
            } else {
                format!("{row}")
            };
            out.push_str(&format!(
                "{row},{price},{name},{},{late}\n",
                if random.next().is_multiple_of(2) {
                    "true"
                } else {
                    "false"
                }
            ));
        }
        out.into_bytes()
    }

    fn same_chunks(bytes: &[u8], pairs: &[(&str, &str)], rows: usize) -> usize {
        let (single, none) = chunks(bytes, pairs, rows, None);
        assert_eq!(none, 0);
        let mut most = 0;
        for piece in [64usize, 500] {
            let (split, reads) = chunks(bytes, pairs, rows, Some(piece));
            assert_eq!(
                split.len(),
                single.len(),
                "chunk size {rows}, piece {piece}, options {pairs:?}"
            );
            if let [Ok(only)] = split.as_slice() {
                // One chunk holds everything: it is what the one-shot read gives.
                let (whole, _) = read(bytes, pairs, None);
                assert!(
                    whole.as_ref().is_ok_and(|whole| whole == only),
                    "chunk size {rows}, options {pairs:?}: not the one-shot read"
                );
            }
            for (at, (a, b)) in split.iter().zip(&single).enumerate() {
                assert!(
                    a == b,
                    "chunk {at} of size {rows}, piece {piece}, options {pairs:?}: {}",
                    describe_difference(a, b)
                );
            }
            most = most.max(reads);
        }
        most
    }

    #[test]
    fn chunks_read_in_pieces_are_the_chunks_a_single_thread_reads() {
        if parallel_read_threads() < 2 {
            return;
        }
        let plain = plain_table(5000, 11);
        for rows in [
            1usize, 7, 100, 999, 1000, 1001, 2500, 4999, 5000, 6000, 10000,
        ] {
            let pieces = same_chunks(&plain, &[], rows);
            if (100..=2500).contains(&rows) {
                assert!(pieces > 0, "chunks of {rows} rows were read in pieces");
            }
        }
        for options in [
            vec![("header", "none")],
            vec![("skiprows", "3")],
            vec![("usecols", "name\u{1f}id")],
            vec![("kind.id", "text")],
            vec![("na_values", "n1\u{1f}x")],
            vec![("on_bad_lines", "skip")],
        ] {
            same_chunks(&plain, &options, 700);
        }
        // Quotes, quoted line ends (across chunk boundaries too), `\r\n` and blank lines: the chunks
        // are the same, and they are read in pieces.
        let awkward = table(3000, 12, true);
        let quoted = table(3000, 13, false);
        let mut blank = plain_table(3000, 14);
        blank.extend_from_slice(b"\n\n7,1.5,x,true,3\n");
        blank.extend_from_slice(&plain_table(1000, 15)[24..]);
        let mut commented = String::new();
        for (index, line) in String::from_utf8(plain_table(3000, 16))
            .unwrap()
            .lines()
            .enumerate()
        {
            if index > 0 && index % 17 == 0 {
                commented.push_str("# a comment, \"with a quote\n");
            }
            commented.push_str(line);
            commented.push('\n');
        }
        for (name, data, options) in [
            ("awkward", &awkward, vec![]),
            ("quoted", &quoted, vec![]),
            ("blank", &blank, vec![]),
            (
                "blank rows kept",
                &blank,
                vec![("skip_blank_lines", "false")],
            ),
            (
                "comments",
                &commented.clone().into_bytes(),
                vec![("comment", "#")],
            ),
        ] {
            for rows in [10usize, 333, 1000, 3000] {
                let pieces = same_chunks(data, &options, rows);
                if rows <= 1000 {
                    assert!(
                        pieces > 0,
                        "{name}: chunks of {rows} rows were read in pieces"
                    );
                }
            }
        }
        // A chunk boundary that falls inside a quoted field with line ends in it.
        let mut multi = String::from("id,note\n");
        for row in 0..2000 {
            multi.push_str(&format!("{row},\"line one\nline two {row}\nline three\"\n"));
        }
        for rows in [1usize, 2, 3, 99, 100, 101, 500, 1999, 2000] {
            same_chunks(multi.as_bytes(), &[], rows);
        }
        assert!(same_chunks(multi.as_bytes(), &[], 250) > 0);
    }

    /// A stray quote in an unquoted field (`6" pipe`) puts the scan for the end of a chunk inside
    /// a quoted field, so the pieces fail where one thread reads the chunk fine: the chunk must
    /// then be read by one thread, not refused (review H1).
    #[test]
    fn a_stray_quote_in_an_unquoted_field_does_not_refuse_a_chunk() {
        if parallel_read_threads() < 2 {
            return;
        }
        for (rows, stray) in [(3000usize, 1999usize), (3000, 2000), (2500, 1000)] {
            let mut text = String::from("id,note\n");
            for row in 0..rows {
                if row == stray {
                    text.push_str(&format!("{row},6\" pipe\n"));
                } else if row == stray + 1 {
                    text.push_str(&format!("{row},\"first line\nsecond line\"\n"));
                } else {
                    text.push_str(&format!("{row},plain text {row}\n"));
                }
            }
            for size in [1usize, 7, 1000, 2000, 2001, 5000] {
                same_chunks(text.as_bytes(), &[], size);
            }
        }
        // Rows that cannot be read at all: the error is the one a single thread gives, after the
        // chunks before it.
        let mut broken = plain_table(3000, 21);
        broken.extend_from_slice(b"1,2,\"never closed\n");
        for size in [100usize, 1000, 2999] {
            same_chunks(&broken, &[], size);
        }
    }

    /// A line of spaces and tabs is a blank line and is skipped (review Low 2), as the C reader skips it; a line holding
    /// the separator, or a quoted blank, is a row. The chunked and parallel reads agree with the one-shot read.
    #[test]
    fn lines_of_spaces_and_tabs_are_blank_lines() {
        let rows = |bytes: &[u8], pairs: &[(&str, &str)]| -> usize {
            let (columns, _) = read(bytes, pairs, None);
            columns.expect("reads")[0].valid.len()
        };
        assert_eq!(rows(b"a,b\n  \n1,2\n", &[]), 1);
        assert_eq!(rows(b"a,b\n\t\n1,2\n", &[]), 1);
        assert_eq!(rows(b"a,b\n \r\n1,2\n", &[]), 1);
        assert_eq!(rows(b"a,b\n1,2\n   \n3,4\n", &[]), 2);
        assert_eq!(rows(b"a,b\n1,2\n   ", &[]), 1);
        assert_eq!(rows(b" \na,b\n1,2\n", &[]), 1);
        assert_eq!(rows(b"a,b\n  ,\n1,2\n", &[]), 2);
        assert_eq!(rows(b"a,b\n\" \"\n1,2\n", &[]), 2);
        assert_eq!(rows(b"a,b\n\xc2\xa0\n1,2\n", &[]), 2);
        assert_eq!(rows(b"a,b\n  \n1,2\n", &[("skip_blank_lines", "false")]), 2);
        assert_eq!(rows(b"a,b\n  \n1,2\n", &[("skipinitialspace", "true")]), 1);
        assert_eq!(rows(b"a\tb\n\t\n1\t2\n", &[("sep", "\t")]), 2);
        let mut text = plain_table(3000, 31);
        text.extend_from_slice(b"  \n\t\n7,1.5,x,true,3\n   \r\n");
        text.extend_from_slice(&plain_table(1000, 32)[24..]);
        for size in [1usize, 7, 1000, 2999, 3000, 3001, 5000] {
            same_chunks(&text, &[], size);
        }
    }

    /// Header names against what pandas gives for the same header (review Low 7).
    #[test]
    fn repeated_header_names_are_made_unique_as_pandas_does() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["a.2", "", "c", "b.1", "a", "b"],
                &["a.2", "Unnamed: 1", "c", "b.1", "a", "b"],
            ),
            (&["c", "a", "a"], &["c", "a", "a.1"]),
            (&["", "b"], &["Unnamed: 0", "b"]),
            (&["", "b.1", "a"], &["Unnamed: 0", "b.1", "a"]),
            (
                &["a.1", "a", "a.1", "", "a.2", "a"],
                &["a.1", "a", "a.1.1", "Unnamed: 3", "a.2", "a.3"],
            ),
            (
                &["a", "a", "a", "a.1.1", "a.1.1"],
                &["a", "a.1", "a.2", "a.1.1", "a.1.1.1"],
            ),
            (
                &["a", "a", "a", "a", "a.1"],
                &["a", "a.2", "a.3", "a.4", "a.1"],
            ),
            (&["a", "a", "a.2"], &["a", "a.1", "a.2"]),
            (&["a.1", "b.1", "c", "c"], &["a.1", "b.1", "c", "c.1"]),
            (&["a", "a.1", ""], &["a", "a.1", "Unnamed: 2"]),
            (
                &["a", "", "", "a"],
                &["a", "Unnamed: 1", "Unnamed: 2", "a.1"],
            ),
            (&["a.2", "a", ""], &["a.2", "a", "Unnamed: 2"]),
            (
                &["a.1.1", "a.1.1", "a", "a.1.1"],
                &["a.1.1", "a.1.1.1", "a", "a.1.1.2"],
            ),
            (
                &["", "a", "a.2", "", "a.2", "b", ""],
                &[
                    "Unnamed: 0",
                    "a",
                    "a.2",
                    "Unnamed: 3",
                    "a.2.1",
                    "b",
                    "Unnamed: 6",
                ],
            ),
            (&["b", "b", "a"], &["b", "b.1", "a"]),
            (&["a.2", "a"], &["a.2", "a"]),
            (
                &["", "", "a", "b.1", "", "", ""],
                &[
                    "Unnamed: 0",
                    "Unnamed: 1",
                    "a",
                    "b.1",
                    "Unnamed: 4",
                    "Unnamed: 5",
                    "Unnamed: 6",
                ],
            ),
            (
                &["a", "b", "a", "a", "a.1.1", "a.1"],
                &["a", "b", "a.2", "a.3", "a.1.1", "a.1"],
            ),
            (&["a.1", "b"], &["a.1", "b"]),
            (
                &["b.1", "", "b.1", "a.2"],
                &["b.1", "Unnamed: 1", "b.1.1", "a.2"],
            ),
            (
                &["a", "a.1.1", "", "a.2", "a"],
                &["a", "a.1.1", "Unnamed: 2", "a.2", "a.1"],
            ),
            (
                &["a", "a.1", "", "b.1", "a.1.1"],
                &["a", "a.1", "Unnamed: 2", "b.1", "a.1.1"],
            ),
            (&["a", "", "a.2", "b.1"], &["a", "Unnamed: 1", "a.2", "b.1"]),
            (&["a.2", "c"], &["a.2", "c"]),
            (&["a.2", "a", "a", "c"], &["a.2", "a", "a.1", "c"]),
            (&["a.2", "b", "a"], &["a.2", "b", "a"]),
            (
                &["a", "a", "a.1.1", "b.1", "", "a", "a.1"],
                &["a", "a.2", "a.1.1", "b.1", "Unnamed: 4", "a.3", "a.1"],
            ),
            (
                &["a.1.1", "", "a.2", "b", "c", "", "a"],
                &["a.1.1", "Unnamed: 1", "a.2", "b", "c", "Unnamed: 5", "a"],
            ),
            (&["c", "a"], &["c", "a"]),
            (
                &["", "a.1", "a", "a.1.1", "a"],
                &["Unnamed: 0", "a.1", "a", "a.1.1", "a.2"],
            ),
            (
                &["", "a", "a", "", "", "a", "a"],
                &[
                    "Unnamed: 0",
                    "a",
                    "a.1",
                    "Unnamed: 3",
                    "Unnamed: 4",
                    "a.2",
                    "a.3",
                ],
            ),
            (
                &["a.2", "a", "b", "a.1.1", "a"],
                &["a.2", "a", "b", "a.1.1", "a.1"],
            ),
            (
                &["b", "b", "", "b", "a.2", "a.2"],
                &["b", "b.1", "Unnamed: 2", "b.2", "a.2", "a.2.1"],
            ),
            (
                &["", "a", "a", "", "b.1"],
                &["Unnamed: 0", "a", "a.1", "Unnamed: 3", "b.1"],
            ),
            (&["c", "b", ""], &["c", "b", "Unnamed: 2"]),
            (&["a", "b", "a.2"], &["a", "b", "a.2"]),
            (
                &["b.1", "b.1", "", "a", "", "a.1.1"],
                &["b.1", "b.1.1", "Unnamed: 2", "a", "Unnamed: 4", "a.1.1"],
            ),
            (
                &["a", "a.2", "", "b.1", "c", "a.2", "b"],
                &["a", "a.2", "Unnamed: 2", "b.1", "c", "a.2.1", "b"],
            ),
            (&["a.2", "", "c", "a"], &["a.2", "Unnamed: 1", "c", "a"]),
            (
                &["a", "b", "b.1", "a.2", "", "c"],
                &["a", "b", "b.1", "a.2", "Unnamed: 4", "c"],
            ),
            (&["b", "a.2", "b.1", "c"], &["b", "a.2", "b.1", "c"]),
            (
                &["", "", "a.2", "c", "", "", ""],
                &[
                    "Unnamed: 0",
                    "Unnamed: 1",
                    "a.2",
                    "c",
                    "Unnamed: 4",
                    "Unnamed: 5",
                    "Unnamed: 6",
                ],
            ),
            (&["b", "", ""], &["b", "Unnamed: 1", "Unnamed: 2"]),
            (
                &["a", "b.1", "a", "a.1", "", "b"],
                &["a", "b.1", "a.2", "a.1", "Unnamed: 4", "b"],
            ),
            (&["a", "c", "", "a"], &["a", "c", "Unnamed: 2", "a.1"]),
            (
                &["a.1.1", "b.1", "c", "", "a.2", "a.1.1"],
                &["a.1.1", "b.1", "c", "Unnamed: 3", "a.2", "a.1.1.1"],
            ),
            (
                &["c", "a.2", "a", "a.1", "a", "a.1.1"],
                &["c", "a.2", "a", "a.1", "a.3", "a.1.1"],
            ),
            (
                &["a.1.1", "c", "a", "a.1", "c"],
                &["a.1.1", "c", "a", "a.1", "c.1"],
            ),
            (&["c", "a", "b"], &["c", "a", "b"]),
            (&["a", "a", "a"], &["a", "a.1", "a.2"]),
            (&["", "a"], &["Unnamed: 0", "a"]),
            (
                &["a.1", "b.1", "a", "", "b"],
                &["a.1", "b.1", "a", "Unnamed: 3", "b"],
            ),
            (&["", "c", "a.1.1", "a"], &["Unnamed: 0", "c", "a.1.1", "a"]),
            (
                &["a.1", "a.1", "", "a", "", ""],
                &[
                    "a.1",
                    "a.1.1",
                    "Unnamed: 2",
                    "a",
                    "Unnamed: 4",
                    "Unnamed: 5",
                ],
            ),
            (
                &["", "a", "b.1", ""],
                &["Unnamed: 0", "a", "b.1", "Unnamed: 3"],
            ),
            (&["b.1", "a.1.1"], &["b.1", "a.1.1"]),
            (&["a", "a.2", "b.1", "b.1"], &["a", "a.2", "b.1", "b.1.1"]),
            (
                &["a.1.1", "a.2", "", "a"],
                &["a.1.1", "a.2", "Unnamed: 2", "a"],
            ),
            (
                &["", "a.1.1", "c", "b.1", ""],
                &["Unnamed: 0", "a.1.1", "c", "b.1", "Unnamed: 4"],
            ),
            (
                &["a", "a", "a.1.1", "", "a.1.1"],
                &["a", "a.1", "a.1.1", "Unnamed: 3", "a.1.1.1"],
            ),
        ];
        for (header, expected) in cases {
            let made = unique_names(header.iter().map(|name| name.to_string()).collect());
            assert_eq!(&made, expected, "header {header:?}");
        }
    }

    /// Text fields chosen to collide under the hash this reader used before it had a seed made one dictionary build take
    /// quadratic time (review M5). With a seed they cost what ordinary fields of the same size cost, and the dictionary
    /// is the same whatever the seed.
    #[test]
    fn crafted_colliding_fields_build_a_dictionary_in_ordinary_time() {
        let flood = include_bytes!("../tests/fixtures/colliding_fields.csv");
        let mut ordinary = String::from("a\n");
        let mut state = 12345u64;
        let text = std::str::from_utf8(flood).unwrap();
        for _ in text.lines().skip(1) {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ordinary.push_str(&format!("{:016x}\n", state));
        }
        let start = std::time::Instant::now();
        let (crafted, _) = read(flood, &[], None);
        let crafted_time = start.elapsed();
        let start = std::time::Instant::now();
        let (plain, _) = read(ordinary.as_bytes(), &[], None);
        let plain_time = start.elapsed();
        let crafted = crafted.expect("the crafted file reads");
        plain.expect("the ordinary file reads");
        assert_eq!(crafted[0].codes.len(), 30000);
        // Quadratic building takes some forty times as long as this; a small constant of noise is allowed for.
        assert!(
            crafted_time < plain_time * 6 + std::time::Duration::from_millis(200),
            "crafted fields took {crafted_time:?}, ordinary fields {plain_time:?}"
        );
    }

    #[test]
    fn chunks_in_pieces_report_errors_where_a_single_thread_does() {
        if parallel_read_threads() < 2 {
            return;
        }
        let mut ragged = plain_table(2000, 16);
        ragged.extend_from_slice(b"1,2,3,4,5,6,7\n");
        ragged.extend_from_slice(&plain_table(500, 17)[24..]);
        for rows in [100usize, 700, 2500] {
            same_chunks(&ragged, &[], rows);
        }
        let mut text_in_numbers = plain_table(2000, 18);
        text_in_numbers.extend_from_slice(b"oops,1.5,x,true,\n");
        for rows in [100usize, 700] {
            same_chunks(&text_in_numbers, &[("kind.id", "i64")], rows);
        }
        let mut bad_utf8 = plain_table(1500, 19);
        bad_utf8.extend_from_slice(b"1,2.0,\xff\xfe,true,\n");
        for rows in [100usize, 700] {
            same_chunks(&bad_utf8, &[], rows);
        }
    }

    #[test]
    fn pieces_read_the_rows_a_single_thread_reads() {
        if parallel_read_threads() < 2 {
            return;
        }
        let plain = table(3000, 1, false);
        assert!(same(&plain, &[]) > 0, "the plain table was read in pieces");
        let awkward = table(3000, 2, true);
        // Quoted line ends make some cuts wrong; the answer is the same either way.
        same(&awkward, &[]);
        for options in [
            vec![("header", "none")],
            vec![("skiprows", "3")],
            vec![("skipfooter", "5")],
            vec![("usecols", "name\u{1f}id")],
            vec![("skip_blank_lines", "false")],
            vec![("quoting", "none")],
            vec![("kind.id", "text")],
            vec![("na_values", "note 1")],
        ] {
            same(&plain, &options);
            same(&awkward, &options);
        }
    }

    #[test]
    fn pieces_report_errors_where_a_single_thread_does() {
        if parallel_read_threads() < 2 {
            return;
        }
        let mut ragged = table(2000, 3, false);
        ragged.extend_from_slice(b"1,2,3,4,5,6,7\n");
        ragged.extend_from_slice(&table(500, 4, false));
        assert!(same(&ragged, &[("on_bad_lines", "skip")]) > 0);
        same(&ragged, &[]);
        let mut text_in_numbers = table(2000, 5, false);
        text_in_numbers.extend_from_slice(b"oops,1.5,x,y,true\n");
        text_in_numbers.extend_from_slice(&table(800, 6, false));
        same(&text_in_numbers, &[("kind.id", "i64")]);
        let mut open_quote = table(1500, 7, false);
        open_quote.extend_from_slice(b"9,9.9,\"never closed,x,true\n");
        same(&open_quote, &[]);
        let mut bad_utf8 = table(1500, 8, false);
        bad_utf8.extend_from_slice(b"1,2.0,\xff\xfe,x,true\n");
        bad_utf8.extend_from_slice(&table(900, 9, false));
        same(&bad_utf8, &[]);
        let escaped = b"a,b\n1,x\\\ny\n2,z\n3,w\n".repeat(400);
        same(&escaped, &[("escapechar", "\\")]);
    }

    #[test]
    fn a_kind_that_changes_part_way_is_the_kind_of_the_whole_column() {
        if parallel_read_threads() < 2 {
            return;
        }
        // Integers, then a float, then text, in different pieces; a column that is empty for a
        // stretch; a column of flags with one stray value; one of integers and flag words.
        let mut data = String::from("a,b,c,d,e\n");
        for row in 0..3000 {
            let a = if row < 1000 {
                format!("{row}")
            } else if row < 2000 {
                format!("{row}.5")
            } else {
                format!("t{row}")
            };
            let b = if (1000..2000).contains(&row) {
                String::new()
            } else {
                format!("{row}")
            };
            let c = if row == 2500 {
                "maybe".to_string()
            } else if row % 2 == 0 {
                "true".into()
            } else {
                "false".into()
            };
            let d = if row < 1500 {
                String::new()
            } else {
                format!("{}", row * 2)
            };
            let e = if row < 1500 {
                format!("{row}")
            } else {
                "true".to_string()
            };
            data.push_str(&format!("{a},{b},{c},{d},{e}\n"));
        }
        assert!(same(data.as_bytes(), &[]) > 0);
        same(data.as_bytes(), &[("na_values", "t2001\u{1f}maybe")]);
        same(
            data.as_bytes(),
            &[
                ("true_values", "1\u{1f}true"),
                ("false_values", "0\u{1f}false"),
            ],
        );
        same(data.as_bytes(), &[("kind.a", "text"), ("kind.b", "f64")]);
        // A fixed kind that one late value does not fit is an error on that value's line.
        same(data.as_bytes(), &[("kind.a", "i64")]);
        let empty_middle: String = std::iter::once("a,b\n".to_string())
            .chain((0..3000).map(|row| {
                if (900..2100).contains(&row) {
                    ",\n".to_string()
                } else {
                    format!("{row},x{}\n", row % 7)
                }
            }))
            .collect();
        same(empty_middle.as_bytes(), &[]);
        let all_empty: String = std::iter::once("a,b\n".to_string())
            .chain((0..3000).map(|_| ",\n".to_string()))
            .collect();
        same(all_empty.as_bytes(), &[]);
    }

    #[test]
    fn an_unquoted_word_under_quote_nonnumeric_is_an_error_not_a_panic() {
        let (result, _) = read(b"a,b\n1,foo\n2,bar\n", &[("quoting", "nonnumeric")], None);
        match result {
            Err(CsvError::Fault { code, line, .. }) => {
                assert_eq!(code, "E_CSV_VALUE");
                assert_eq!(line, 2);
            }
            other => panic!("{other:?}"),
        }
        let (quoted, _) = read(
            b"a,b\n1,\"foo\"\n2,\"bar\"\n",
            &[("quoting", "nonnumeric")],
            None,
        );
        let columns = quoted.expect("quoted words are text");
        assert_eq!(columns[0].kind, Kind::F64);
        assert_eq!(columns[1].kind, Kind::Text);
    }

    #[test]
    fn comments_and_other_separators_split_the_same_way() {
        if parallel_read_threads() < 2 {
            return;
        }
        let mut data = String::from("a;b;c\n");
        for row in 0..2500 {
            if row % 9 == 0 {
                data.push_str("# a comment line\n");
            }
            data.push_str(&format!("{row};{}.5;t{}\n", row % 17, row % 13));
        }
        same(data.as_bytes(), &[("sep", ";"), ("comment", "#")]);
        let spaced: String = (0..2500)
            .map(|row| format!("{row}  {}\t x{}\n", row * 2, row % 5))
            .collect();
        same(spaced.as_bytes(), &[("sep", "\\s+"), ("header", "none")]);
        let carriage: String = (0..2500)
            .map(|row| format!("{row},{}\r", row % 7))
            .collect();
        same(carriage.as_bytes(), &[("header", "none")]);
    }

    /// A table whose header has `header` columns and whose first data row has `extra` fields more:
    /// the later rows are as long as the first, or shorter, with now and then a quoted field, a
    /// blank line, a trailing separator or (`bad`) a row longer than the first.
    fn lead_table(seed: u64, rows: usize, header: usize, extra: usize, bad: bool) -> Vec<u8> {
        let mut random = Lcg(seed);
        let names: Vec<String> = (0..header).map(|c| format!("c{c}")).collect();
        let mut out = names.join(",");
        out.push('\n');
        let total = header + extra;
        for row in 0..rows {
            let mut count = total;
            if row > 0 {
                match random.next() % 12 {
                    0 => count = 1 + (random.next() as usize) % total,
                    1 if bad => count = total + 1,
                    _ => {}
                }
            }
            let mut fields: Vec<String> = Vec::new();
            for column in 0..count {
                fields.push(match random.next() % 9 {
                    0 => String::new(),
                    1 => format!("\"q,{column}\""),
                    2 => format!("{}.{}", random.next() % 100, random.next() % 10),
                    3 if column + 1 == count => String::new(),
                    4 => format!("t{}", random.next() % 5),
                    _ => format!("{}", random.next() % 1000),
                });
            }
            out.push_str(&fields.join(","));
            out.push('\n');
            if random.next().is_multiple_of(40) {
                out.push('\n');
            }
        }
        out.into_bytes()
    }

    /// A first data row with more fields than the header makes its leading fields the index, in
    /// one piece or in many, in one read or in chunks.
    #[test]
    fn leading_fields_of_a_long_first_row_are_the_same_columns_however_they_are_read() {
        // The plain rule.
        let (columns, _) = read(b"a,b\n1,2,3\n4,5,6\n", &[], None);
        let columns = columns.expect("read");
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["\u{1}0", "a", "b"]);
        assert_eq!(columns[0].ints, [1, 4]);
        assert_eq!(columns[1].ints, [2, 5]);
        assert_eq!(columns[2].ints, [3, 6]);
        let (columns, _) = read(b"a,b\n1,2,3,4\n5,6,7,8\n", &[], None);
        let names: Vec<String> = columns.expect("read").into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["\u{1}0", "\u{1}1", "a", "b"]);
        // The first row decides: a later long row is a bad line.
        let (columns, _) = read(b"a,b\n1,2\n3,4,5\n", &[], None);
        assert!(columns.is_err());
        let (columns, _) = read(b"a,b\n1,2,3\n4,5,6,7\n", &[], None);
        assert!(columns.is_err());
        let (columns, _) = read(b"a,b\n1,2,3\n4,5,6,7\n", &[("on_bad_lines", "skip")], None);
        assert_eq!(columns.expect("skip").len(), 3);
        // A shorter later row is padded, not an error.
        let (columns, _) = read(b"a,b\n1,2,3\n4,5\n", &[], None);
        let columns = columns.expect("short row");
        assert_eq!(columns[0].valid, [true, true]);
        assert_eq!(columns[2].valid, [true, false]);
        // `index_col=False` cuts every row to the header's width.
        let (columns, _) = read(b"a,b\n1,2,3\n4,5,6\n", &[("index_false", "true")], None);
        let columns = columns.expect("index_false");
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].ints, [1, 4]);
        assert_eq!(columns[1].ints, [2, 5]);
        // `usecols` keeps the index and chooses among the header's columns.
        let (columns, _) = read(
            b"a,b,c\n1,2,3,4\n5,6,7,8\n",
            &[("usecols", "a\u{1f}c")],
            None,
        );
        let columns = columns.expect("usecols");
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[1].ints, [2, 6]);
        assert_eq!(columns[2].ints, [4, 8]);
        let (columns, _) = read(
            b"a,b,c\n1,2,3,4\n5,6,7,8\n",
            &[("usecols_index", "0")],
            None,
        );
        assert_eq!(columns.expect("usecols_index").len(), 2);
        // No header: the first row is the width, with `names` it is the names'.
        let (columns, _) = read(b"1,2,3\n4,5,6\n", &[("names", "x\u{1f}y")], None);
        let columns = columns.expect("names");
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[1].name, "x");
        // A header and no rows has no index.
        let (columns, _) = read(b"a,b\n", &[], None);
        assert_eq!(columns.expect("empty").len(), 2);

        if parallel_read_threads() < 2 {
            return;
        }
        let mut in_pieces = 0;
        for (seed, header, extra, bad) in [
            (1u64, 3usize, 1usize, false),
            (2, 1, 1, false),
            (3, 4, 2, false),
            (4, 5, 3, false),
            (5, 3, 1, true),
            (6, 2, 2, true),
            (7, 6, 1, false),
        ] {
            let table = lead_table(seed, 4000, header, extra, bad);
            for pairs in [
                vec![],
                vec![("on_bad_lines", "skip")],
                vec![("index_false", "true")],
                vec![("usecols_index", "0")],
                vec![("header", "none"), ("names", "n0\u{1f}n1\u{1f}n2")],
            ] {
                let (single, none) = read(&table, &pairs, None);
                assert_eq!(none, 0);
                for piece in [64usize, 500, 4000] {
                    let (split, reads) = read(&table, &pairs, Some(piece));
                    assert!(
                        split == single
                            || matches!((&split, &single), (Err(a), Err(b)) if format!("{a:?}") == format!("{b:?}")),
                        "seed {seed}, piece {piece}, options {pairs:?}: {}",
                        describe_difference(&split, &single)
                    );
                    in_pieces += reads;
                }
                if let Ok(columns) = &single {
                    let wanted = if pairs.contains(&("index_false", "true")) {
                        header
                    } else if pairs.contains(&("usecols_index", "0")) {
                        extra + 1
                    } else if pairs.iter().any(|pair| pair.0 == "names") {
                        // Three names, the first row's width in all.
                        header + extra
                    } else {
                        header + extra
                    };
                    let wanted = if pairs.iter().any(|pair| pair.0 == "names") {
                        (header + extra).max(3)
                    } else {
                        wanted
                    };
                    assert_eq!(columns.len(), wanted, "seed {seed}, options {pairs:?}");
                }
                for rows in [1usize, 7, 100, 999, 4000] {
                    in_pieces += same_chunks(&table, &pairs, rows);
                }
            }
        }
        assert!(in_pieces > 0, "some of the reads were made in pieces");
    }
}
