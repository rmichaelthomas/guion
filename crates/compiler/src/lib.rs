pub use guion_model::Diagnostic;
use guion_model::{
    Artifact, BigInt, CodecFunction, ExternalFunction, ExternalKind, Float64, Function,
    HigherOrderKind, Instruction, Op, RecordDefinition, RecordField, Shared, Span, TextMap, Type,
    Value,
};
use guion_vm_core::{new_vm_frame, run_frames, Budget, CancellationToken, ConstantHost, VmLimits};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

mod builtin_catalog;
mod collections;
pub mod keywords;
mod missing_imports;
mod paths;
mod sets;
mod text_scan;
mod tuples;
mod type_forms;
use collections::SLICE;
use missing_imports::std_import_hint;
use paths::{indexed_container, ON_STACK, SET_PATH};
use sets::{is_instance_name, set_item};
pub use text_scan::{scan_text, TextLiteral, TextProblem};
use tuples::{FOR_UNPACKED, TUPLE, UNIT_VALUE};

/// Opt-in timings for source-module loading and function lowering.
#[derive(Clone, Debug, Default)]
pub struct CompileProfile {
    /// Timing data for each unique module in the resolved source graph.
    pub modules: Vec<ModuleLoadProfile>,
    /// Time spent type-checking and lowering the combined program.
    pub compile_program_ns: u128,
}

/// Timings and source size for one resolved module.
#[derive(Clone, Debug, Default)]
pub struct ModuleLoadProfile {
    /// Stable logical source identity, such as `main.gu` or `std:time`.
    pub source_name: String,
    /// UTF-8 source size in bytes.
    pub source_bytes: usize,
    /// Number of direct imports declared by this module.
    pub import_count: usize,
    /// Time spent canonicalizing, validating, and stat'ing the module path.
    pub path_validation_ns: u128,
    /// Time spent reading the module source.
    pub source_read_ns: u128,
    /// Time spent lexing and parsing the module source.
    pub parse_ns: u128,
    /// Time spent resolving the module's direct import paths, excluding child loads.
    pub import_resolution_ns: u128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Name,
    Number,
    Text,
    /// `f"..."`: text whose `{...}` holes are expressions.
    FormatText,
    Symbol,
    Newline,
    Indent,
    Dedent,
    Eof,
}
#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    text: String,
    span: Span,
}

impl Token {
    /// Whether this token is the punctuation or keyword `s`. A text literal holds its decoded
    /// content in `text`, so `")"` must not be taken for a closing parenthesis.
    fn is(&self, s: &str) -> bool {
        self.kind != Kind::Text && self.kind != Kind::FormatText && self.text == s
    }
}

/// Suggestion rule for an unknown call name (B9). A candidate qualifies when its Levenshtein
/// distance over Unicode scalar values is at most `max(2, len(name) / 3)`, or when it is the
/// name followed by `_list` (the list-taking builtin of that name: `map` finds `map_list`,
/// `filter` finds `filter_list`) and the name has at least three characters. A candidate that
/// qualifies only by the `_list` rule counts as exactly the threshold away. Candidates are
/// sorted by distance, then by name, and at most three are kept.
fn suggest_names(name: &str, candidates: &[&str]) -> Vec<String> {
    let name_chars: Vec<char> = name.chars().collect();
    let threshold = std::cmp::max(2, name_chars.len() / 3);
    let list_form = (name_chars.len() >= 3).then(|| format!("{name}_list"));
    let mut scored: Vec<(usize, &str)> = candidates
        .iter()
        .copied()
        .filter(|candidate| *candidate != name)
        .filter_map(|candidate| {
            let distance = edit_distance(&name_chars, candidate);
            if distance <= threshold {
                Some((distance, candidate))
            } else if list_form.as_deref() == Some(candidate) {
                Some((threshold, candidate))
            } else {
                None
            }
        })
        .collect();
    scored.sort();
    scored.dedup();
    scored
        .into_iter()
        .take(3)
        .map(|(_, candidate)| candidate.to_string())
        .collect()
}

/// The built-in error values are not records, but their parts are read as fields, as a
/// `StdError`'s are: the same as calling `file_error_message` and the rest of that family.
fn error_field(ty: &Type, field: &str) -> Option<(Op, Type)> {
    Some(match (ty, field) {
        (Type::FileError, "code") => (Op::FileErrorCode, Type::Text),
        (Type::FileError, "message") => (Op::FileErrorMessage, Type::Text),
        (Type::FileError, "line") => (Op::FileErrorLine, Type::Int),
        (Type::FileError, "column") => (Op::FileErrorColumn, Type::Int),
        (Type::JsonError, "code") => (Op::JsonErrorCode, Type::Text),
        (Type::JsonError, "message") => (Op::JsonErrorMessage, Type::Text),
        (Type::JsonError, "line") => (Op::JsonErrorLine, Type::Int),
        (Type::JsonError, "column") => (Op::JsonErrorColumn, Type::Int),
        (Type::HttpError, "code") => (Op::HttpErrorCode, Type::Text),
        (Type::HttpError, "message") => (Op::HttpErrorMessage, Type::Text),
        (Type::TaskError, "code") => (Op::TaskCode, Type::Text),
        (Type::TaskError, "message") => (Op::TaskMessage, Type::Text),
        (Type::TaskError, "index") => (Op::TaskIndex, Type::Int),
        _ => return None,
    })
}

/// Why a value that is not a record has no field `field`, and what to write instead.
fn no_field(ty: &Type, field: &str) -> String {
    let length = matches!(field, "len" | "length" | "size" | "count");
    let advice = match ty {
        Type::FileError | Type::JsonError => {
            "it has `.code`, `.message`, `.line` and `.column`".to_owned()
        }
        Type::HttpError => "it has `.code` and `.message`".to_owned(),
        Type::TaskError => "it has `.code`, `.message` and `.index`".to_owned(),
        Type::Option(_) => format!(
            "take the value out first with `match` (`Some(x):` and `None:`), then read `x.{field}`"
        ),
        Type::Result(_, _) => format!(
            "take the value out first with `match` (`Ok(x):` and `Err(problem):`) or `?`, then read `x.{field}`"
        ),
        Type::Json => format!(
            "read a member with `json_get(value, \"{field}\")`, or `json_try_get(value, \"{field}\")` for input you do not control"
        ),
        Type::List(_) | Type::Text | Type::Bytes | Type::Map(_) | Type::IntMap(_) if length => {
            "write `len(value)`".to_owned()
        }
        Type::Map(_) => format!("read an entry with `value[\"{field}\"]` or `map_get(value, \"{field}\")`"),
        Type::List(_) => "take an element with `value[0]` or `for item in value:`, then read its field".to_owned(),
        Type::Text => "a Text has no fields; call a function such as `text_trim(value)`".to_owned(),
        _ => "only a record has fields".to_owned(),
    };
    format!(
        "field access requires a record value, and this is {}: {advice}",
        type_label(ty)
    )
}

/// Reading `field` of a record that does not have it: names what it has, and for the record an
/// `enum` lowers to, says that it is read with `match`.
fn unknown_field(record: &RecordAst, field: &str, span: Span) -> Diagnostic {
    const SHOWN: usize = 12;
    let list = |names: &[&str]| {
        let more = names.len().saturating_sub(SHOWN);
        let mut text = names[..names.len() - more].join(", ");
        if more > 0 {
            text.push_str(&format!(" and {more} more"));
        }
        text
    };
    if !record.variants.is_empty() {
        let variants: Vec<&str> = record.variants.iter().map(String::as_str).collect();
        return diagnostic(
            "E_FIELD_UNKNOWN",
            format!(
                "`{}` is an enum and has no field `{field}`; read it with `match`, whose arms are {}",
                record.name,
                list(&variants)
            ),
            span,
        );
    }
    if guion_model::is_set_name(&record.name) || guion_model::is_tuple_name(&record.name) {
        return diagnostic(
            "E_FIELD_UNKNOWN",
            format!("record `{}` has no field `{field}`", record.name),
            span,
        );
    }
    let fields: Vec<&str> = record
        .fields
        .iter()
        .map(|(name, _, _)| name.as_str())
        .filter(|name| !record.private_fields.iter().any(|hidden| hidden == name))
        .collect();
    diagnostic(
        "E_FIELD_UNKNOWN",
        format!(
            "record `{}` has no field `{field}`; its fields are {}",
            record.name,
            list(&fields)
        ),
        span,
    )
    .with_suggestions(suggest_names(field, &fields))
}

/// What other languages call a function, and the Guion functions that do that work.
const FAMILIAR_NAMES: &[(&str, &[&str])] = &[
    ("abs", &["math_abs"]),
    ("append", &["list_push"]),
    ("float", &["int_to_float", "text_parse_float"]),
    ("int", &["text_parse_int", "float_to_int"]),
    ("length", &["len"]),
    ("lowercase", &["text_lower"]),
    ("open", &["read_text", "read_bytes"]),
    ("parse_float", &["text_parse_float"]),
    ("parse_int", &["text_parse_int"]),
    ("push", &["list_push"]),
    ("size", &["len"]),
    ("sorted", &["sort", "sort_by"]),
    ("str", &["to_text"]),
    ("string", &["to_text"]),
    ("strip", &["text_trim"]),
    ("to_string", &["to_text"]),
    ("uppercase", &["text_upper"]),
];

/// The families a Guion function name starts with.
const NAME_FAMILIES: &[&str] = &["text", "list", "map", "bytes", "json", "math"];

/// Functions that do what `name` asks for under another name: what another language calls it, the
/// same name with its family in front (`trim`, `text_trim`), or a conversion written the other way
/// round (`text_to_bytes`, `bytes_from_text`).
fn familiar_names(name: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut found: Vec<String> = FAMILIAR_NAMES
        .iter()
        .filter(|(foreign, _)| *foreign == name)
        .flat_map(|(_, ours)| ours.iter().map(|name| (*name).to_owned()))
        .collect();
    let foreign = !found.is_empty();
    let mut offer = |candidate: String| {
        if exists(&candidate) && !found.contains(&candidate) {
            found.push(candidate);
        }
    };
    for (from, to) in [("_to_", "_from_"), ("_from_", "_to_")] {
        if let Some((left, right)) = name.split_once(from) {
            offer(format!("{right}{to}{left}"));
        }
    }
    // `int` is a conversion here, not `json_int`.
    if !foreign {
        for family in NAME_FAMILIES {
            offer(format!("{family}_{name}"));
        }
    }
    found.truncate(3);
    found
}

fn edit_distance(left: &[char], right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    for (row, left_char) in left.iter().enumerate() {
        let mut current = vec![row + 1];
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != right_char);
            current.push(
                substitution
                    .min(previous[column + 1] + 1)
                    .min(current[column] + 1),
            );
        }
        previous = current;
    }
    previous[right.len()]
}

fn diagnostic(code: &str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// The end of the number literal that starts at `start` in `line`. Integer literals may carry a
/// `0x`, `0o` or `0b` prefix (any case) and `_` between digits in any base; floats take `_`
/// between digits too. A separator that is not between two digits, a prefix without digits and a
/// digit outside the base are `E_NUMBER_LITERAL` at the offending character.
fn lex_number(
    line: &str,
    start: usize,
    source_id: u32,
    offset: usize,
    row: usize,
) -> Result<usize, Diagnostic> {
    let bytes = line.as_bytes();
    let error = |at: usize, message: String| {
        diagnostic(
            "E_NUMBER_LITERAL",
            message,
            Span {
                source_id,
                start: offset + at,
                end: offset + (at + 1).min(bytes.len()),
                line: row + 1,
                column: line[..at].chars().count() + 1,
            },
        )
    };
    // One run of digits and separators starting at `at`; the run must start and end on a digit.
    let digit_run = |at: usize, is_digit: &dyn Fn(u8) -> bool| -> Result<usize, Diagnostic> {
        let mut end = at;
        while end < bytes.len() && (is_digit(bytes[end]) || bytes[end] == b'_') {
            if bytes[end] == b'_' && (end == at || bytes.get(end + 1).is_none_or(|b| !is_digit(*b)))
            {
                return Err(error(
                    end,
                    "a digit separator `_` must sit between two digits".to_owned(),
                ));
            }
            end += 1;
        }
        Ok(end)
    };
    let decimal = |byte: u8| byte.is_ascii_digit();
    if bytes[start] == b'0' {
        let base = match bytes.get(start + 1) {
            Some(b'x' | b'X') => Some(("hexadecimal", 16)),
            Some(b'o' | b'O') => Some(("octal", 8)),
            Some(b'b' | b'B') => Some(("binary", 2)),
            _ => None,
        };
        if let Some((name, radix)) = base {
            let first = start + 2;
            let mut end = first;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if end == first {
                return Err(error(
                    start,
                    format!("a {name} literal needs digits after its prefix"),
                ));
            }
            let in_base = |byte: u8| (byte as char).is_digit(radix);
            for (at, byte) in bytes.iter().enumerate().take(end).skip(first) {
                if *byte != b'_' && !in_base(*byte) {
                    return Err(error(
                        at,
                        format!("`{}` is not a {name} digit", *byte as char),
                    ));
                }
            }
            digit_run(first, &in_base)?;
            return Ok(end);
        }
    }
    let mut i = digit_run(start, &decimal)?;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let fractional_start = i;
        i = digit_run(i, &decimal)?;
        if i == fractional_start {
            return Err(diagnostic(
                "E_FLOAT_LITERAL",
                "a decimal point must be followed by digits",
                Span {
                    source_id,
                    start: offset + start,
                    end: offset + i,
                    line: row + 1,
                    column: start + 1,
                },
            ));
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exponent_start = i;
        i = digit_run(i, &decimal)?;
        if i == exponent_start {
            return Err(diagnostic(
                "E_FLOAT_LITERAL",
                "a floating-point exponent must contain digits",
                Span {
                    source_id,
                    start: offset + start,
                    end: offset + i,
                    line: row + 1,
                    column: start + 1,
                },
            ));
        }
    }
    Ok(i)
}

/// Whether a number token is a float literal: a decimal point or exponent, and not a prefixed
/// integer (`0xE` is an integer whose last digit is E).
fn is_float_literal(text: &str) -> bool {
    !has_radix_prefix(text) && text.contains(['.', 'e', 'E'])
}

fn has_radix_prefix(text: &str) -> bool {
    matches!(
        text.as_bytes(),
        [b'0', b'x' | b'X' | b'o' | b'O' | b'b' | b'B', ..]
    )
}

/// The value of an integer literal token as the lexer accepted it: decimal, or `0x`, `0o` or `0b`
/// prefixed, with `_` separators.
fn parse_int_literal(text: &str) -> Option<BigInt> {
    let digits = text.replace('_', "");
    if has_radix_prefix(&digits) {
        let radix = match digits.as_bytes()[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            _ => 2,
        };
        return BigInt::parse_radix(&digits[2..], radix, false).ok();
    }
    BigInt::parse(&digits).ok()
}

fn lex(source: &str, source_id: u32) -> Result<Vec<Token>, Diagnostic> {
    let mut tokens = Vec::new();
    let mut indent = vec![0usize];
    // Brackets open at this point. Inside them a line break is only space: no `Newline`, no
    // indentation. `bracket_diagnostic` says what is wrong when they do not pair up.
    let mut open = 0usize;
    let mut offset = 0;
    for (row, raw) in source.split_inclusive('\n').enumerate() {
        let line = raw
            .strip_suffix('\n')
            .unwrap_or(raw)
            .strip_suffix('\r')
            .unwrap_or(raw.strip_suffix('\n').unwrap_or(raw));
        let bytes = line.as_bytes();
        let mut pos = 0;
        while bytes.get(pos) == Some(&b' ') || (open > 0 && bytes.get(pos) == Some(&b'\t')) {
            pos += 1;
        }
        if open == 0 && bytes.get(pos) == Some(&b'\t') {
            return Err(diagnostic(
                "E_INDENT_TAB",
                "tabs are not allowed for indentation",
                Span {
                    source_id,
                    start: offset + pos,
                    end: offset + pos + 1,
                    line: row + 1,
                    column: pos + 1,
                },
            ));
        }
        if pos == bytes.len() || bytes.get(pos) == Some(&b'#') {
            offset += raw.len();
            continue;
        }
        if open == 0 && pos % 4 != 0 {
            return Err(diagnostic(
                "E_INDENT_WIDTH",
                "indentation must use multiples of four spaces",
                Span {
                    source_id,
                    start: offset,
                    end: offset + pos,
                    line: row + 1,
                    column: 1,
                },
            ));
        }
        let current = if open == 0 {
            *indent.last().unwrap()
        } else {
            pos
        };
        if pos > current {
            if pos != current + 4 {
                return Err(diagnostic(
                    "E_INDENT_WIDTH",
                    "indentation may increase by one level at a time",
                    Span {
                        source_id,
                        start: offset,
                        end: offset + pos,
                        line: row + 1,
                        column: 1,
                    },
                ));
            }
            indent.push(pos);
            tokens.push(Token {
                kind: Kind::Indent,
                text: String::new(),
                span: Span {
                    source_id,
                    start: offset,
                    end: offset + pos,
                    line: row + 1,
                    column: 1,
                },
            });
        } else if pos < current {
            while pos < *indent.last().unwrap() {
                indent.pop();
                tokens.push(Token {
                    kind: Kind::Dedent,
                    text: String::new(),
                    span: Span {
                        source_id,
                        start: offset,
                        end: offset + pos,
                        line: row + 1,
                        column: pos + 1,
                    },
                });
            }
            if pos != *indent.last().unwrap() {
                return Err(diagnostic(
                    "E_INDENT_WIDTH",
                    "indentation does not match an outer block",
                    Span {
                        source_id,
                        start: offset,
                        end: offset + pos,
                        line: row + 1,
                        column: 1,
                    },
                ));
            }
        }
        let mut i = pos;
        // The characters before `counted`, kept as tokens are read: counting each token's column
        // from the start of the line would take the square of its length.
        let (mut counted, mut characters) = (0, 0);
        while i < bytes.len() {
            let c = bytes[i] as char;
            if c == ' ' {
                i += 1;
                continue;
            }
            if c == '#' {
                break;
            }
            let start = i;
            let kind;
            let text;
            let format_literal = c == 'f' && bytes.get(i + 1) == Some(&b'"');
            if format_literal {
                i += 1;
            }
            if let Some(prefix_len) = python_fstring_prefix(bytes, i).filter(|_| !format_literal) {
                return Err(diagnostic(
                    "E_PYTHON_FSTRING",
                    "Guion text with values inside is written f\"... {name} ...\" with a double quote and no other prefix; for other text use concatenation with `+`.",
                    Span {
                        source_id,
                        start: offset + i,
                        end: offset + i + prefix_len,
                        line: row + 1,
                        column: line[..i].chars().count() + 1,
                    },
                ));
            } else if (c.is_ascii_alphabetic() || c == '_') && !format_literal {
                i += 1;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                kind = Kind::Name;
                text = line[start..i].to_owned();
            } else if c.is_ascii_digit() {
                i = lex_number(line, start, source_id, offset, row)?;
                kind = Kind::Number;
                text = line[start..i].to_owned();
            } else if c == '"' || format_literal {
                let holes = if format_literal {
                    let found = scan_text(bytes, i);
                    if let Some(problem) = found.problem.filter(|p| *p != TextProblem::Unclosed) {
                        return Err(diagnostic(
                            "E_FSTRING_HOLE",
                            match problem {
                                TextProblem::StringInHoleUnclosed => {
                                    "a string inside this f-text hole is not closed"
                                }
                                TextProblem::TooDeep => "f-text is nested too deeply",
                                _ => UNCLOSED_HOLE,
                            },
                            Span {
                                source_id,
                                start: offset + start,
                                end: offset + bytes.len(),
                                line: row + 1,
                                column: line[..start].chars().count() + 1,
                            },
                        ));
                    }
                    found.holes
                } else {
                    Vec::new()
                };
                i += 1;
                let mut value = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let ch = line[i..].chars().next().unwrap();
                    let in_hole = holes.iter().any(|hole| hole.contains(&i));
                    // A text literal inside a hole is kept as written, for the hole's parser.
                    if ch == '"' && in_hole {
                        let end = scan_text(bytes, i).end;
                        value.push_str(&line[i..end]);
                        i = end;
                        continue;
                    }
                    // Outside its text literals a hole has no use for a quote or a `\`.
                    if ch == '\\' && in_hole && matches!(bytes.get(i + 1), Some(b'"' | b'\\')) {
                        return Err(diagnostic(
                            "E_FSTRING_HOLE",
                            "a text literal inside a hole is written with a plain `\"`, without a `\\`",
                            Span {
                                source_id,
                                start: offset + i,
                                end: offset + i + 2,
                                line: row + 1,
                                column: line[..i].chars().count() + 1,
                            },
                        ));
                    }
                    if ch == '"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if ch == '\\' {
                        i += 1;
                        if i >= bytes.len() {
                            break;
                        }
                        let escaped = bytes[i] as char;
                        let escape_start = i - 1;
                        match escaped {
                            'n' => value.push('\n'),
                            'r' => value.push('\r'),
                            't' => value.push('\t'),
                            '"' => value.push('"'),
                            '\\' => value.push('\\'),
                            'u' => {
                                let digits_start = i + 2;
                                if bytes.get(i + 1) != Some(&b'{') {
                                    return Err(diagnostic(
                                        "E_STRING_ESCAPE",
                                        "Unicode escapes must use braces with hexadecimal digits, such as `\\u{00e9}`; for a backslash and a `u` in the text itself, write `\\\\u`",
                                        Span {
                                            source_id,
                                            start: offset + escape_start,
                                            end: offset + i + 1,
                                            line: row + 1,
                                            column: line[..escape_start].chars().count() + 1,
                                        },
                                    ));
                                }
                                let mut digits_end = digits_start;
                                while bytes.get(digits_end).is_some_and(u8::is_ascii_hexdigit) {
                                    digits_end += 1;
                                }
                                let Some(close) =
                                    bytes.get(digits_end).filter(|byte| **byte == b'}')
                                else {
                                    return Err(diagnostic(
                                        "E_STRING_ESCAPE",
                                        "Unicode escape must contain hexadecimal digits and a closing brace",
                                        Span {
                                            source_id,
                                            start: offset + escape_start,
                                            end: offset + digits_end.min(bytes.len()),
                                            line: row + 1,
                                            column: line[..escape_start].chars().count() + 1,
                                        },
                                    ));
                                };
                                let digits = &line[digits_start..digits_end];
                                let scalar = (1..=6).contains(&digits.len())
                                    .then(|| u32::from_str_radix(digits, 16).ok())
                                    .flatten()
                                    .and_then(char::from_u32)
                                    .ok_or_else(|| {
                                        diagnostic(
                                            "E_STRING_ESCAPE",
                                            "Unicode escape must identify a valid Unicode scalar value",
                                            Span {
                                                source_id,
                                                start: offset + escape_start,
                                                end: offset + digits_end + 1,
                                                line: row + 1,
                                                column: line[..escape_start].chars().count() + 1,
                                            },
                                        )
                                    })?;
                                value.push(scalar);
                                let _ = close;
                                i = digits_end + 1;
                                continue;
                            }
                            _ => {
                                return Err(diagnostic(
                                    "E_STRING_ESCAPE",
                                    if matches!(escaped, '{' | '}') {
                                        "unsupported string escape: a brace is written as it is in \"...\" and doubled (`{{`, `}}`) in f\"...\"".to_owned()
                                    } else {
                                        format!("unsupported string escape `\\{escaped}`; the escapes are `\\n`, `\\r`, `\\t`, `\\\"`, `\\\\` and `\\u{{...}}`")
                                    },
                                    Span {
                                        source_id,
                                        start: offset + escape_start,
                                        end: offset + i + 1,
                                        line: row + 1,
                                        column: line[..escape_start].chars().count() + 1,
                                    },
                                ))
                            }
                        }
                        i += 1;
                    } else {
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(diagnostic(
                        "E_STRING_UNCLOSED",
                        "string literal is missing its closing quote",
                        Span {
                            source_id,
                            start: offset + start,
                            end: offset + bytes.len(),
                            line: row + 1,
                            column: line[..start].chars().count() + 1,
                        },
                    ));
                }
                kind = if format_literal {
                    Kind::FormatText
                } else {
                    Kind::Text
                };
                text = value;
            } else {
                let pair = bytes
                    .get(i..i + 2)
                    .and_then(|s| std::str::from_utf8(s).ok())
                    .unwrap_or("");
                if ["->", "==", "!=", "<=", ">=", "//"].contains(&pair) {
                    text = pair.to_owned();
                    i += 2;
                } else if "+-*/%() :,<>[]=?{}.".contains(c) {
                    text = c.to_string();
                    i += 1;
                    match c {
                        '(' | '[' | '{' => open += 1,
                        ')' | ']' | '}' => open = open.saturating_sub(1),
                        _ => {}
                    }
                } else {
                    // `c` is the byte; the message names the whole character.
                    let c = line[i..].chars().next().unwrap_or(c);
                    return Err(diagnostic(
                        "E_SYNTAX",
                        format!("unexpected character `{c}`"),
                        Span {
                            source_id,
                            start: offset + i,
                            end: offset + i + c.len_utf8(),
                            line: row + 1,
                            column: line[..i].chars().count() + 1,
                        },
                    ));
                }
                kind = Kind::Symbol;
            }
            characters += line[counted..start].chars().count();
            counted = start;
            tokens.push(Token {
                kind,
                text,
                span: Span {
                    source_id,
                    start: offset + start,
                    end: offset + i,
                    line: row + 1,
                    column: characters + 1,
                },
            });
        }
        // A bracket still open at the end of the file gets its line end all the same.
        if open == 0 || offset + raw.len() == source.len() {
            tokens.push(Token {
                kind: Kind::Newline,
                text: String::new(),
                span: Span {
                    source_id,
                    start: offset + line.len(),
                    end: offset + line.len(),
                    line: row + 1,
                    column: line.len() + 1,
                },
            });
        }
        offset += raw.len();
    }
    while indent.len() > 1 {
        indent.pop();
        tokens.push(Token {
            kind: Kind::Dedent,
            text: String::new(),
            span: Span {
                source_id,
                start: source.len(),
                end: source.len(),
                line: source.lines().count().max(1),
                column: 1,
            },
        });
    }
    tokens.push(Token {
        kind: Kind::Eof,
        text: String::new(),
        span: Span {
            source_id,
            start: source.len(),
            end: source.len(),
            line: source.lines().count().max(1),
            column: 1,
        },
    });
    Ok(tokens)
}

fn python_fstring_prefix(bytes: &[u8], start: usize) -> Option<usize> {
    let first = bytes.get(start).copied()?;
    let has_quote = |index: usize| {
        bytes
            .get(index)
            .is_some_and(|byte| *byte == b'\'' || *byte == b'"')
    };
    if matches!(first, b'f' | b'F') && has_quote(start + 1) {
        return Some(1);
    }
    if matches!(first, b'r' | b'R')
        && bytes
            .get(start + 1)
            .is_some_and(|byte| *byte == b'f' || *byte == b'F')
        && has_quote(start + 2)
    {
        return Some(2);
    }
    if matches!(first, b'f' | b'F')
        && bytes
            .get(start + 1)
            .is_some_and(|byte| *byte == b'r' || *byte == b'R')
        && has_quote(start + 2)
    {
        return Some(2);
    }
    None
}

fn starts_statement(tokens: &[Token], index: usize) -> bool {
    tokens[..index]
        .iter()
        .rev()
        .find(|token| !matches!(token.kind, Kind::Indent | Kind::Dedent))
        .is_none_or(|token| token.kind == Kind::Newline)
}

/// The closing bracket that pairs with an opening one.
fn closer_of(open: &str) -> &'static str {
    match open {
        "(" => ")",
        "[" => "]",
        _ => "}",
    }
}

/// Whether the token at `index` begins a line that can only be a statement: a word such as `let`
/// followed on the same line by a name or a value, which no expression allows.
fn begins_statement_line(tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    let first_on_line = index == 0 || tokens[index - 1].span.line < token.span.line;
    first_on_line
        && token.kind == Kind::Name
        && matches!(
            token.text.as_str(),
            "let"
                | "var"
                | "set"
                | "return"
                | "while"
                | "record"
                | "enum"
                | "pub"
                | "fn"
                | "import"
        )
        && tokens.get(index + 1).is_some_and(|next| {
            next.span.line == token.span.line
                && matches!(next.kind, Kind::Name | Kind::Number | Kind::Text)
        })
}

/// Brackets that do not pair up, reported at the one that opens. A closing bracket with none open
/// is left to the parser, which reports it where it stands.
fn bracket_diagnostic(tokens: &[Token]) -> Option<Diagnostic> {
    let mut open: Vec<&Token> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Symbol && matches!(token.text.as_str(), "(" | "[" | "{") {
            open.push(token);
        } else if token.kind == Kind::Symbol && matches!(token.text.as_str(), ")" | "]" | "}") {
            let opener = open.pop()?;
            if closer_of(&opener.text) != token.text {
                return Some(diagnostic(
                    "E_BRACKET_MISMATCH",
                    format!(
                        "this `{}` is closed by `{}` on line {}; it needs `{}`",
                        opener.text,
                        token.text,
                        token.span.line,
                        closer_of(&opener.text)
                    ),
                    opener.span,
                ));
            }
        } else if let Some(opener) = open.last() {
            if begins_statement_line(tokens, index) {
                return Some(diagnostic(
                    "E_BRACKET_UNCLOSED",
                    format!(
                        "this `{}` is not closed: line {} starts a new statement while it is still open; close it with `{}`",
                        opener.text,
                        token.span.line,
                        closer_of(&opener.text)
                    ),
                    opener.span,
                ));
            }
        }
    }
    open.last().map(|opener| {
        diagnostic(
            "E_BRACKET_UNCLOSED",
            format!(
                "this `{}` is never closed; close it with `{}`",
                opener.text,
                closer_of(&opener.text)
            ),
            opener.span,
        )
    })
}

fn python_recovery_diagnostic(tokens: &[Token]) -> Option<Diagnostic> {
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Name {
            continue;
        }
        let (code, message) = match token.text.as_str() {
            "def" if starts_statement(tokens, index) => (
                "E_PYTHON_DEF",
                "Python `def` is not Guion syntax; use `fn` declarations such as `fn name(parameters) -> Type:` and indent the body.",
            ),
            "elif" if starts_statement(tokens, index) => (
                "E_PYTHON_ELIF",
                "Python `elif` is not Guion syntax; write `else if condition:` (or a nested `if` inside `else`).",
            ),
            "class" if starts_statement(tokens, index) => (
                "E_PYTHON_CLASS",
                "Python classes are not Guion syntax; use `record` for data fields and top-level `fn` functions for behavior. Inheritance is not supported.",
            ),
            "try" | "except" if starts_statement(tokens, index) => (
                "E_PYTHON_TRY",
                "Python `try`/`except` is not Guion syntax; return `Result[T, E]` and use an exhaustive `match` with `Ok` and `Err` arms.",
            ),
            // `case` begins a statement only as a call or an assignment to something of that name.
            "case"
                if starts_statement(tokens, index)
                    && tokens.get(index + 1).is_some_and(|next| {
                        matches!(next.kind, Kind::Name | Kind::Number | Kind::Text)
                    }) =>
            {
                (
                    "E_PYTHON_CASE",
                    "The arms of a Guion `match` have no `case`; write the pattern alone, such as `Some(value):`, and `_:` for the rest.",
                )
            }
            "if" if !starts_statement(tokens, index)
                && !tokens[index - 1].is("else") =>
            {
                (
                    "E_PYTHON_CONDITIONAL",
                    "Guion has no `value if condition else other`; use an `if` statement that sets a `var`, or a small function that returns one or the other.",
                )
            }
            "True" | "False" => (
                "E_PYTHON_BOOL",
                "Python boolean spellings differ; use Guion `true` and `false`.",
            ),
            "from" if starts_statement(tokens, index) => (
                "E_PYTHON_IMPORT",
                "Guion imports modules by quoted relative path; selective imports are not supported. Use `import \"relative-path.gu\"` and call exported names directly.",
            ),
            "import"
                if starts_statement(tokens, index)
                    && tokens.get(index + 1).is_some_and(|next| next.kind == Kind::Name) =>
            {
                (
                    "E_PYTHON_IMPORT",
                    "Guion imports modules by quoted relative path; use `import \"relative-path.gu\"` and call exported names directly.",
                )
            }
            _ => continue,
        };
        return Some(diagnostic(code, message, token.span));
    }

    let mut bracket_depth = 0usize;
    for token in tokens {
        if token.kind == Kind::Symbol && token.text == "[" {
            bracket_depth += 1;
        } else if token.kind == Kind::Symbol && token.text == "]" {
            bracket_depth = bracket_depth.saturating_sub(1);
        } else if bracket_depth > 0 && token.kind == Kind::Name && token.text == "for" {
            return Some(diagnostic(
                "E_PYTHON_COMPREHENSION",
                "Python list comprehensions are not supported; use an explicit loop with `list_push` to build a list.",
                token.span,
            ));
        }
    }
    None
}

#[derive(Clone, Debug)]
struct Program {
    functions: Vec<FunctionAst>,
    /// `let NAME = value` at the top level, each after the constants it may use: those of
    /// imported modules first, then in source order.
    constants: Vec<ConstantAst>,
    externals: Vec<ExternalAst>,
    records: Vec<RecordAst>,
    imports: Vec<ImportAst>,
    array_elements: Vec<(usize, String, Span)>,
    enums: Vec<EnumAst>,
    /// `label NAME` declarations (artifact format 106), in source order.
    labels: Vec<(String, Span)>,
}
/// `let NAME = value` or `pub let NAME: Type = value` at the top level of a module.
#[derive(Clone, Debug)]
struct ConstantAst {
    name: String,
    ty: Option<Type>,
    value: Expr,
    span: Span,
    public: bool,
    module_id: usize,
}
/// A checked constant: what a use of its name builds.
struct Constant {
    ty: Type,
    value: Value,
}
/// `enum Name:` with variants that may carry fields. It lowers to a record named `Name` with an
/// Int `tag` field and one `Variant_field` field per variant field, before type checking.
#[derive(Clone, Debug)]
struct EnumAst {
    name: String,
    variants: Vec<VariantAst>,
}
#[derive(Clone, Debug)]
struct VariantAst {
    name: String,
    fields: Vec<(String, Type, Span)>,
    span: Span,
}
#[derive(Clone, Debug)]
struct ImportAst {
    path: String,
    span: Span,
    reexport: bool,
}
#[derive(Clone, Debug)]
struct RecordAst {
    name: String,
    /// `record Pair[A, B]:`: the type parameters; empty for an ordinary record.
    type_params: Vec<String>,
    fields: Vec<(String, Type, Span)>,
    /// Fields written `priv name: Type`: read, assigned and constructed only in the module that
    /// declares the record.
    private_fields: Vec<String>,
    /// The data labels of each field, parallel to `fields` (`name: Text labelled youth_record`).
    field_labels: Vec<Vec<(String, Span)>>,
    /// For the record an `enum` lowers to, its variants as a `match` arm writes them; else empty.
    variants: Vec<String>,
    span: Span,
    public: bool,
    module_id: usize,
}
#[derive(Clone, Debug)]
struct ExternalAst {
    kind: ExternalKind,
    name: String,
    module: String,
    callable: String,
    params: Vec<(String, Type, Span)>,
    result: Type,
    span: Span,
    module_id: usize,
}
#[derive(Clone, Debug)]
struct FunctionAst {
    name: String,
    /// `fn first[T](...)`: the type parameter names; empty for an ordinary function.
    type_params: Vec<String>,
    params: Vec<(String, Type, Span)>,
    /// The default value of each parameter, parallel to `params`; empty when none has one.
    /// Only a function declared at the top level has any.
    defaults: Vec<Option<Expr>>,
    result: Type,
    body: Vec<Stmt>,
    span: Span,
    public: bool,
    module_id: usize,
}
#[derive(Clone, Debug)]
enum Stmt {
    Let(String, bool, Option<Type>, Expr, Span),
    Set(String, Expr, Span),
    /// `return value`, or a bare `return` (no value) in a function that returns `Unit`.
    Return(Option<Expr>, Span),
    If(Expr, Vec<Stmt>, Vec<Stmt>, Span),
    While(Expr, Vec<Stmt>, Span),
    For(String, Expr, Vec<Stmt>, Span),
    /// `together:` and its indented body: background tasks started inside end with the block.
    Together(Vec<Stmt>, Span),
    Match(Expr, Vec<MatchArm>, Span),
    Break(Span),
    Continue(Span),
    Expr(Expr, Span),
}
#[derive(Clone, Debug)]
struct MatchArm {
    pattern: MatchPattern,
    body: Vec<Stmt>,
    span: Span,
}
#[derive(Clone, Debug)]
enum MatchPattern {
    Some(String, Span),
    None(Span),
    Ok(String, Span),
    Err(String, Span),
    /// A user enum variant with its positional bindings (`_` binds nothing).
    Variant(String, Vec<(String, Span)>, Span),
    /// A pattern with a constructor inside a constructor (`Ok(Some(x))`, `Ok(None)`,
    /// `Some(Red)`); `desugar_block` lowers it to nested single-level matches.
    Nested(Pattern),
}

/// One node of a match pattern: a constructor with its sub-patterns, or a name that binds the
/// value (`_` binds nothing). A bare name inside a constructor that is a declared enum variant is
/// that variant, not a binding.
#[derive(Clone, Debug)]
enum Pattern {
    Constructor(String, Vec<Pattern>, Span),
    Name(String, Span),
    /// An `Int`, `Text` or `Bool` literal: the value matches when it is equal.
    Literal(PatternLiteral, Span),
}

#[derive(Clone, Debug, PartialEq)]
enum PatternLiteral {
    Int(BigInt),
    Text(String),
    Bool(bool),
}

impl PatternLiteral {
    /// The type the literal has, as the words of a message.
    fn kind(&self) -> &'static str {
        match self {
            PatternLiteral::Int(_) => "Int",
            PatternLiteral::Text(_) => "Text",
            PatternLiteral::Bool(_) => "Bool",
        }
    }
    /// The literal as written, for a message.
    fn spelled(&self) -> String {
        match self {
            PatternLiteral::Int(value) => value.to_string(),
            PatternLiteral::Text(value) => format!("{value:?}"),
            PatternLiteral::Bool(value) => value.to_string(),
        }
    }
}

impl Pattern {
    fn span(&self) -> Span {
        match self {
            Pattern::Constructor(_, _, span)
            | Pattern::Name(_, span)
            | Pattern::Literal(_, span) => *span,
        }
    }
}
#[derive(Clone, Debug)]
enum Expr {
    Int(BigInt, Span),
    Float(Float64, Span),
    Bool(bool, Span),
    Text(String, Span),
    Name(String, Span),
    Unary(String, Box<Expr>, Span),
    Binary(String, Box<Expr>, Box<Expr>, Span),
    Call(String, Vec<Expr>, Vec<(String, Expr, Span)>, Span),
    /// `fn(a: Int) -> Int: expression`: a function value that may capture variables in scope.
    Lambda(Vec<(String, Type, Span)>, Type, Vec<Stmt>, Span, LambdaKind),
    /// `name[Type, ...](args)`: a call to a generic function with its type arguments written.
    GenericCall(
        String,
        Vec<Type>,
        Vec<Expr>,
        Vec<(String, Expr, Span)>,
        Span,
    ),
    Try(Box<Expr>, Span),
    List(Vec<Expr>, Span),
    Map(Vec<(Expr, Expr)>, Span),
    Index(Box<Expr>, Box<Expr>, Span),
    Field(Box<Expr>, String, Span),
    /// `f"text {expression} text"`.
    Interpolated(Vec<FormatPart>, Span),
}
/// Where a function literal came from.
#[derive(Clone, Debug)]
enum LambdaKind {
    /// Written as an expression: `fn(x: Int) -> Int: x + 1`.
    Plain,
    /// A nested `fn name(...) -> T:` declaration. When the function it declares calls itself, or
    /// is called by a sibling that it calls, the checker finds the group it belongs to.
    Nested,
    /// One member of a group of nested functions that call each other, made inside another
    /// member of the group (or at its declaration): the group, which member this is, the
    /// outside values every member takes before its own parameters, and the function that
    /// held the declarations.
    Member(Rc<LocalFnGroup>, usize, Rc<Vec<GroupCapture>>, String),
}

/// A nested function of a group, with the names its body mentions.
#[derive(Clone, Debug)]
struct LocalFnDef {
    name: String,
    params: Vec<(String, Type, Span)>,
    result: Type,
    body: Vec<Stmt>,
    span: Span,
    /// The names the body mentions, and the names it binds itself (parameters, `let`, loop
    /// variables, match bindings).
    mentioned: Vec<String>,
    bound: Vec<String>,
}

/// Nested functions that reach each other by name: each one is lifted with the same outside values
/// in front of its parameters, so a call from one to another passes them along.
#[derive(Clone, Debug)]
struct LocalFnGroup {
    defs: Vec<LocalFnDef>,
}

/// An outside value a group of nested functions holds: its name where the group is declared, its
/// type, and the name of the parameter that carries it inside the lifted functions (the same name
/// unless some member binds that name itself).
#[derive(Clone, Debug)]
struct GroupCapture {
    name: String,
    ty: Type,
    param: String,
}

#[derive(Clone, Debug)]
enum FormatPart {
    Literal(String),
    Hole(Expr),
}
impl Expr {
    fn span(&self) -> Span {
        match self {
            Expr::Int(_, s)
            | Expr::Float(_, s)
            | Expr::Bool(_, s)
            | Expr::Text(_, s)
            | Expr::Name(_, s)
            | Expr::Unary(_, _, s)
            | Expr::Binary(_, _, _, s)
            | Expr::Call(_, _, _, s)
            | Expr::GenericCall(_, _, _, _, s)
            | Expr::Lambda(_, _, _, s, _) => *s,
            Expr::Try(_, s) => *s,
            Expr::List(_, s) | Expr::Map(_, s) | Expr::Index(_, _, s) | Expr::Field(_, _, s) => *s,
            Expr::Interpolated(_, s) => *s,
        }
    }
}

/// The synthetic calls an f-text hole lowers to; no source can write these names.
const FORMAT_CALL: &str = "%format";
const TO_TEXT_CALL: &str = "%to_text";

/// Library names a function of the same name replaces.
const OWN_FIRST_BUILTINS: [&str; 5] = [
    "to_text",
    "format_float",
    "text_repeat",
    "text_pad_left",
    "text_pad_right",
];

fn is_comparison(op: &str) -> bool {
    matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=")
}

/// Whether a failed `assert` with these arguments reports values or a message.
fn assert_says_more(args: &[Expr]) -> bool {
    args.len() > 1 || matches!(args, [Expr::Binary(op, ..)] if is_comparison(op))
}

/// `set s = s + a + b` parses as `(s + a) + b`, whose first addition copies `s`. Text
/// concatenation is associative, so this regroups it as `s + (a + b)`: the operands still
/// evaluate in source order, and the final addition is followed by the store into `s`, which
/// the VM turns into an in-place append. Callers apply it only to Text locals.
fn regroup_local_text_append(value: &Expr, name: &str) -> Option<Expr> {
    let mut spine = Vec::new();
    let mut cursor = value;
    while let Expr::Binary(op, left, _, _) = cursor {
        if op != "+" {
            break;
        }
        spine.push(cursor);
        cursor = left;
    }
    if spine.len() < 2 || !matches!(cursor, Expr::Name(source, _) if source == name) {
        return None;
    }
    let Some(Expr::Binary(op, head, first, span)) = spine.pop() else {
        unreachable!("the spine holds only additions");
    };
    let mut rest = (**first).clone();
    while let Some(Expr::Binary(op, _, right, span)) = spine.pop() {
        rest = Expr::Binary(op.clone(), Box::new(rest), right.clone(), *span);
    }
    Some(Expr::Binary(
        op.clone(),
        head.clone(),
        Box::new(rest),
        *span,
    ))
}

const UNCLOSED_HOLE: &str = "a `{` in f-text is not closed; write `{{` for a literal brace";

const ARRAY_ELEMENT_TYPES_MESSAGE: &str =
    "Array element type must be one of i8, i16, i32, i64, u8, u16, u32, u64, f32, f64, bool";

/// What `_` alone becomes where it names a `let` or a `for`: a name of its own, which no source can
/// write (`%` starts none), so it can be written again and never read.
fn discard_or(name: String, span: Span) -> String {
    if name == "_" {
        format!("%discard_{}", span.start)
    } else {
        name
    }
}

/// A name as the source wrote it, for a message.
fn written(name: &str) -> &str {
    if name.starts_with("%discard_") {
        "_"
    } else {
        name
    }
}

fn unknown_name(name: &str) -> String {
    if name == "_" {
        "`_` throws a value away and cannot be read; give the value a name to use it".to_owned()
    } else if matches!(name, "unit" | "Unit") {
        format!("unknown name `{name}`; the value of type `Unit` is written `()`, as in `Ok(())`")
    } else if matches!(name, "null" | "nil" | "NULL") {
        format!("unknown name `{name}`; there is no null: a value that may be missing is an `Option`, `Some(x)` or `None`")
    } else {
        format!("unknown name `{name}`")
    }
}

/// What to write for `left.name(...)`: a function takes the value as its first argument.
fn no_methods(left: &Expr, name: &str) -> String {
    let receiver = match left {
        Expr::Name(receiver, _) => receiver.as_str(),
        _ => "value",
    };
    let written = match name {
        "len" | "length" | "size" | "count" => format!("`len({receiver})`"),
        "append" | "push" | "add" => format!("`set {receiver} = list_push({receiver}, item)`"),
        "trim" | "strip" => format!("`text_trim({receiver})` with `import \"std:text\"`"),
        "split" => format!("`text_split({receiver}, separator)` with `import \"std:text\"`"),
        "join" => "`text_join(items, separator)` with `import \"std:text\"`".to_owned(),
        "replace" => format!("`text_replace({receiver}, old, new)`"),
        "keys" => format!("`map_keys({receiver})`"),
        "contains" => format!("`item in {receiver}`"),
        _ => format!("`{name}({receiver}, ...)`, or `{receiver}_{name}(...)` when `{receiver}` names a module"),
    };
    format!(
        "Guion has no methods: a function takes the value as its first argument; write {written}"
    )
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    module_id: usize,
    /// Names written where an `Array[...]` element type belongs, with the module that wrote
    /// them: a record name or an unknown one, told apart after every module is loaded.
    array_elements: Vec<(usize, String, Span)>,
    /// Statements that follow the one `statement` returns, as `let a, b = t` makes several.
    queued: Vec<Stmt>,
}
impl Parser {
    fn cur(&self) -> &Token {
        &self.tokens[self.at.min(self.tokens.len() - 1)]
    }
    fn advance(&mut self) -> Token {
        let t = self.cur().clone();
        if t.kind != Kind::Eof {
            self.at += 1;
        }
        t
    }
    fn eat(&mut self, s: &str) -> Option<Token> {
        if self.cur().is(s) {
            Some(self.advance())
        } else {
            None
        }
    }
    /// After an item of a list in brackets: whether another follows. A comma may end the list.
    fn another(&mut self, close: &str) -> bool {
        self.eat(",").is_some() && !self.cur().is(close)
    }
    fn expect(&mut self, s: &str) -> Result<Token, Diagnostic> {
        self.eat(s)
            .ok_or_else(|| diagnostic("E_SYNTAX", format!("expected `{s}`"), self.cur().span))
    }
    /// Splits `f"..."` text into literal pieces and `{expression}` holes. `{{` and `}}` are
    /// literal braces. A hole holds any expression (see `text_scan`).
    fn format_text(&self, token: &Token) -> Result<Expr, Diagnostic> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut chars = token.text.chars().peekable();
        while let Some(character) = chars.next() {
            match character {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    literal.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    literal.push('}');
                }
                '}' => {
                    return Err(diagnostic(
                        "E_FSTRING_HOLE",
                        "a lone `}` in f-text; write `}}` for a literal brace",
                        token.span,
                    ));
                }
                '{' => {
                    // `chars` borrows the token's text, so what is left of it says where it is.
                    let rest: String = chars.clone().collect();
                    let unclosed = || diagnostic("E_FSTRING_HOLE", UNCLOSED_HOLE, token.span);
                    let end = text_scan::hole_end(rest.as_bytes(), 0).map_err(|_| unclosed())?;
                    let (hole, format) = if rest.as_bytes()[end] == b':' {
                        let close = rest[end..].find('}').ok_or_else(unclosed)? + end;
                        (&rest[..end], Some(rest[end + 1..close].to_owned()))
                    } else {
                        (&rest[..end], None)
                    };
                    let taken = end + format.as_ref().map_or(0, |format| format.len() + 1) + 1;
                    for _ in rest[..taken].chars() {
                        chars.next();
                    }
                    let hole = hole.trim();
                    if hole.is_empty() {
                        return Err(diagnostic(
                            "E_FSTRING_HOLE",
                            "a hole in f-text holds one expression, such as {count} or {point.x + 1}",
                            token.span,
                        ));
                    }
                    // Positions within the hole mean nothing in the file: report the f-text's.
                    let at_token = |mut error: Diagnostic| {
                        error.span = token.span;
                        error
                    };
                    let mut tokens = lex(hole, token.span.source_id).map_err(at_token)?;
                    for hole_token in &mut tokens {
                        hole_token.span = token.span;
                    }
                    let mut sub = Parser {
                        tokens,
                        at: 0,
                        module_id: self.module_id,
                        array_elements: Vec::new(),
                        queued: Vec::new(),
                    };
                    let expression = sub.expr(0)?;
                    if !matches!(sub.cur().kind, Kind::Newline | Kind::Eof | Kind::Dedent) {
                        return Err(diagnostic(
                            "E_FSTRING_HOLE",
                            "a hole in f-text holds one expression",
                            token.span,
                        ));
                    }
                    if !literal.is_empty() {
                        parts.push(FormatPart::Literal(std::mem::take(&mut literal)));
                    }
                    let expression = match format {
                        None => expression,
                        Some(format) => {
                            guion_model::FormatSpec::parse(&format).map_err(|message| {
                                diagnostic(
                                    "E_FSTRING_FORMAT",
                                    format!("bad format `:{format}` in f-text: {message}"),
                                    token.span,
                                )
                            })?;
                            Expr::Call(
                                FORMAT_CALL.to_owned(),
                                vec![expression, Expr::Text(format, token.span)],
                                Vec::new(),
                                token.span,
                            )
                        }
                    };
                    parts.push(FormatPart::Hole(expression));
                }
                other => literal.push(other),
            }
        }
        if !literal.is_empty() || parts.is_empty() {
            parts.push(FormatPart::Literal(literal));
        }
        Ok(Expr::Interpolated(parts, token.span))
    }
    /// `Some(p)`, `Ok(p)`, `Err(p)`, `None`, `Variant`, `Variant(p, ...)` or a binding name.
    /// `Some`, `Ok` and `Err` take exactly one pattern; `None` takes none.
    fn match_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        if let Some(literal) = self.literal_pattern()? {
            return Ok(literal);
        }
        if self.cur().is("(") {
            return self.tuple_pattern();
        }
        let head = self.name()?;
        match head.text.as_str() {
            "None" => Ok(Pattern::Constructor(head.text, Vec::new(), head.span)),
            "Some" | "Ok" | "Err" => {
                self.expect("(")?;
                let inner = self.match_pattern()?;
                self.expect(")")?;
                Ok(Pattern::Constructor(head.text, vec![inner], head.span))
            }
            _ => {
                if self.eat("(").is_none() {
                    return Ok(Pattern::Name(head.text, head.span));
                }
                let mut parts = Vec::new();
                if !self.cur().is(")") {
                    loop {
                        parts.push(self.match_pattern()?);
                        if !self.another(")") {
                            break;
                        }
                    }
                }
                self.expect(")")?;
                Ok(Pattern::Constructor(head.text, parts, head.span))
            }
        }
    }
    /// An `Int`, `Text` or `Bool` literal where a pattern is expected, if one starts here. A
    /// leading `-` makes an `Int` negative; a `Float64` literal is refused.
    fn literal_pattern(&mut self) -> Result<Option<Pattern>, Diagnostic> {
        let token = self.cur().clone();
        let negative = token.kind == Kind::Symbol
            && token.text == "-"
            && self
                .tokens
                .get(self.at + 1)
                .is_some_and(|next| next.kind == Kind::Number);
        let number = if negative {
            self.tokens[self.at + 1].clone()
        } else {
            token.clone()
        };
        match token.kind {
            Kind::Symbol if negative => {}
            Kind::Number => {}
            Kind::Text => {
                self.advance();
                return Ok(Some(Pattern::Literal(
                    PatternLiteral::Text(token.text),
                    token.span,
                )));
            }
            Kind::Name if token.text == "true" || token.text == "false" => {
                self.advance();
                return Ok(Some(Pattern::Literal(
                    PatternLiteral::Bool(token.text == "true"),
                    token.span,
                )));
            }
            _ => return Ok(None),
        }
        if is_float_literal(&number.text) {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                "a Float64 cannot be matched against a literal; compare it with `==` or `<` in an `if`",
                number.span,
            ));
        }
        let mut value = parse_int_literal(&number.text)
            .ok_or_else(|| diagnostic("E_INT_LITERAL", "invalid integer literal", number.span))?;
        self.advance();
        if negative {
            self.advance();
            value = &BigInt::zero() - &value;
        }
        Ok(Some(Pattern::Literal(
            PatternLiteral::Int(value),
            token.span,
        )))
    }
    fn name(&mut self) -> Result<Token, Diagnostic> {
        if self.cur().kind == Kind::Name {
            Ok(self.advance())
        } else {
            Err(diagnostic("E_SYNTAX", "expected a name", self.cur().span))
        }
    }
    fn ty(&mut self) -> Result<Type, Diagnostic> {
        if self.cur().is("(") {
            let span = self.advance().span;
            return self.tuple_type(span);
        }
        let t = self.name()?;
        match t.text.as_str() {
            "Int" => Ok(Type::Int),
            "Float64" => Ok(Type::Float64),
            "Bool" => Ok(Type::Bool),
            "Text" => Ok(Type::Text),
            "Bytes" => Ok(Type::Bytes),
            "Unit" => Ok(Type::Unit),
            "TaskError" => Ok(Type::TaskError),
            "JsonError" => Ok(Type::JsonError),
            "FileError" => Ok(Type::FileError),
            "HttpError" => Ok(Type::HttpError),
            "FileReader" | "FileWriter" | "Db" | "Transaction" | "TomlDocument" | "XmlDocument"
            | "XmlReader" | "XmlWriter" => Ok(Type::NativeResource(t.text)),
            "Json" => Ok(Type::Json),
            "fn" => {
                self.expect("(")?;
                let mut parameters = Vec::new();
                if !self.cur().is(")") {
                    loop {
                        parameters.push(self.ty()?);
                        if !self.another(")") {
                            break;
                        }
                    }
                }
                self.expect(")")?;
                self.expect("->")?;
                let result = self.ty()?;
                Ok(Type::Fn(parameters, Box::new(result)))
            }
            "Array" => {
                self.expect("[")?;
                if self.cur().kind == Kind::Name {
                    if let Some(element) = guion_model::ElementType::from_name(&self.cur().text) {
                        self.advance();
                        self.eat(",");
                        self.expect("]")?;
                        return Ok(Type::Array(element));
                    }
                }
                let inner_span = self.cur().span;
                let inner = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                match inner {
                    // Whether the name is a record is only known once every module is
                    // loaded; `compile_program` reports it with the right code.
                    Type::Record(name) => {
                        self.array_elements.push((self.module_id, name, inner_span));
                        // A placeholder: `Array[Bool]` is not a type a program can write, and
                        // every name recorded above is checked after parsing, which always
                        // fails (`E_TYPE_UNKNOWN` or `E_TYPE_ANNOTATION`). A parse path that
                        // skipped that check would accept the program with this type, so
                        // every route to a finished program must go through
                        // `compile_program`.
                        Ok(Type::Array(guion_model::ElementType::Bool))
                    }
                    _ => Err(diagnostic(
                        "E_TYPE_ANNOTATION",
                        ARRAY_ELEMENT_TYPES_MESSAGE,
                        inner_span,
                    )),
                }
            }
            "List" => {
                self.expect("[")?;
                let item = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                Ok(Type::List(Box::new(item)))
            }
            "Map" => {
                self.expect("[")?;
                let key = self.ty()?;
                self.expect(",")?;
                let item = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                match key {
                    Type::Text => Ok(Type::Map(Box::new(item))),
                    Type::Int => Ok(Type::IntMap(Box::new(item))),
                    _ => Err(diagnostic(
                        "E_TYPE_MAP_KEY",
                        "Map keys must have type Text or Int",
                        t.span,
                    )),
                }
            }
            "Option" => {
                self.expect("[")?;
                let item = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                Ok(Type::Option(Box::new(item)))
            }
            "Channel" => {
                self.expect("[")?;
                let item = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                Ok(Type::Channel(Box::new(item)))
            }
            "Result" => {
                self.expect("[")?;
                let ok = self.ty()?;
                self.expect(",")?;
                let error = self.ty()?;
                self.eat(",");
                self.expect("]")?;
                Ok(Type::Result(Box::new(ok), Box::new(error)))
            }
            _ => {
                if guion_model::ElementType::from_name(&t.text).is_some() {
                    return Err(diagnostic(
                        "E_TYPE_UNKNOWN",
                        format!(
                            "unknown type `{}`; element types are only valid inside Array[...]",
                            t.text
                        ),
                        t.span,
                    ));
                }
                if self.cur().is("[") {
                    self.advance();
                    let mut arguments = vec![self.ty()?];
                    while self.another("]") {
                        arguments.push(self.ty()?);
                    }
                    self.expect("]")?;
                    return Ok(Type::RecordApp(t.text, arguments));
                }
                Ok(Type::Record(t.text))
            }
        }
    }
    fn enum_declaration(&mut self, public: bool) -> Result<(EnumAst, RecordAst), Diagnostic> {
        let start = self.expect("enum")?.span;
        let name = self.name()?;
        self.expect(":")?;
        self.expect_newline()?;
        if self.cur().kind != Kind::Indent {
            return Err(diagnostic(
                "E_ENUM_EMPTY",
                "an enum must declare at least one variant",
                self.cur().span,
            ));
        }
        self.advance();
        let mut variants: Vec<VariantAst> = Vec::new();
        while self.cur().kind != Kind::Dedent && self.cur().kind != Kind::Eof {
            if self.cur().kind == Kind::Newline {
                self.advance();
                continue;
            }
            let variant = self.name()?;
            let mut fields = Vec::new();
            if self.eat("(").is_some() {
                fields = self.parameters_after_open()?;
            }
            self.expect_newline()?;
            if variants
                .iter()
                .any(|existing| existing.name == variant.text)
            {
                return Err(diagnostic(
                    "E_ENUM_VARIANT_DUPLICATE",
                    format!(
                        "enum `{}` declares `{}` more than once",
                        name.text, variant.text
                    ),
                    variant.span,
                ));
            }
            variants.push(VariantAst {
                name: variant.text,
                fields,
                span: variant.span,
            });
        }
        if self.cur().kind != Kind::Dedent {
            return Err(diagnostic(
                "E_ENUM_UNCLOSED",
                "enum declaration is not closed",
                self.cur().span,
            ));
        }
        self.advance();
        if variants.is_empty() {
            return Err(diagnostic(
                "E_ENUM_EMPTY",
                "an enum must declare at least one variant",
                start,
            ));
        }
        let mut fields = vec![("tag".to_owned(), Type::Int, start)];
        for variant in &variants {
            for (field, ty, span) in &variant.fields {
                fields.push((format!("{}_{field}", variant.name), ty.clone(), *span));
            }
        }
        let record = RecordAst {
            name: name.text.clone(),
            type_params: Vec::new(),
            field_labels: vec![Vec::new(); fields.len()],
            fields,
            private_fields: Vec::new(),
            variants: variants
                .iter()
                .map(|variant| {
                    let fields: Vec<&str> = variant
                        .fields
                        .iter()
                        .map(|(field, _, _)| field.as_str())
                        .collect();
                    if fields.is_empty() {
                        variant.name.clone()
                    } else {
                        format!("{}({})", variant.name, fields.join(", "))
                    }
                })
                .collect(),
            span: start,
            public,
            module_id: self.module_id,
        };
        Ok((
            EnumAst {
                name: name.text,
                variants,
            },
            record,
        ))
    }
    fn record(&mut self, public: bool) -> Result<RecordAst, Diagnostic> {
        let start = self.expect("record")?.span;
        let name = self.name()?;
        let mut type_params: Vec<String> = Vec::new();
        if self.eat("[").is_some() {
            loop {
                let parameter = self.name()?;
                if type_params.contains(&parameter.text) {
                    return Err(diagnostic(
                        "E_GENERIC_PARAMETER",
                        format!("type parameter `{}` is declared twice", parameter.text),
                        parameter.span,
                    ));
                }
                type_params.push(parameter.text);
                if !self.another("]") {
                    break;
                }
            }
            self.expect("]")?;
        }
        self.expect(":")?;
        self.expect_newline()?;
        if self.cur().kind != Kind::Indent {
            return Err(diagnostic(
                "E_RECORD_EMPTY",
                "records must declare at least one field",
                self.cur().span,
            ));
        }
        self.advance();
        let mut fields = Vec::new();
        let mut field_labels = Vec::new();
        let mut private_fields = Vec::new();
        let mut names = std::collections::HashSet::new();
        while self.cur().kind != Kind::Dedent && self.cur().kind != Kind::Eof {
            if self.cur().kind == Kind::Newline {
                self.advance();
                continue;
            }
            let private = self.cur().is("priv")
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.kind == Kind::Name);
            if private {
                self.advance();
            }
            let field = self.name()?;
            self.expect(":")?;
            let ty = self.ty()?;
            // `labelled NAME[, NAME]` after the type: contextual, so `labelled` stays an
            // ordinary name everywhere else.
            let mut labels = Vec::new();
            if self.cur().is("labelled")
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.kind == Kind::Name)
            {
                self.advance();
                loop {
                    let label = self.name()?;
                    if labels
                        .iter()
                        .any(|(name, _): &(String, Span)| *name == label.text)
                    {
                        return Err(diagnostic(
                            "E_LABEL_DUPLICATE",
                            format!(
                                "field `{}` is labelled `{}` more than once",
                                field.text, label.text
                            ),
                            label.span,
                        ));
                    }
                    labels.push((label.text, label.span));
                    if self.eat(",").is_none() {
                        break;
                    }
                }
            }
            self.expect_newline()?;
            field_labels.push(labels);
            if private {
                private_fields.push(field.text.clone());
            }
            if !names.insert(field.text.clone()) {
                return Err(diagnostic(
                    "E_RECORD_FIELD_DUPLICATE",
                    format!(
                        "record `{}` declares field `{}` more than once",
                        name.text, field.text
                    ),
                    field.span,
                ));
            }
            fields.push((field.text, ty, field.span));
        }
        if self.cur().kind != Kind::Dedent {
            return Err(diagnostic(
                "E_RECORD_UNCLOSED",
                "record declaration is not closed",
                self.cur().span,
            ));
        }
        self.advance();
        Ok(RecordAst {
            name: name.text,
            type_params,
            fields,
            field_labels,
            private_fields,
            variants: Vec::new(),
            span: start,
            public,
            module_id: self.module_id,
        })
    }
    fn program(&mut self) -> Result<Program, Diagnostic> {
        let mut functions = Vec::new();
        let mut constants = Vec::new();
        let mut externals = Vec::new();
        let mut records = Vec::new();
        let mut enums = Vec::new();
        let mut imports = Vec::new();
        let mut labels: Vec<(String, Span)> = Vec::new();
        while self.cur().kind != Kind::Eof {
            while self.cur().kind == Kind::Newline {
                self.advance();
            }
            if self.cur().kind == Kind::Eof {
                break;
            }
            let reexport = self.cur().is("pub")
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|token| token.is("import"));
            if self.cur().is("import") || reexport {
                if reexport {
                    self.advance();
                }
                let start = self.advance().span;
                let path = self.advance();
                if path.kind != Kind::Text || path.text.is_empty() {
                    return Err(diagnostic(
                        "E_IMPORT_PATH",
                        "import requires a nonempty quoted relative path",
                        path.span,
                    ));
                }
                self.expect_newline()?;
                if imports
                    .iter()
                    .any(|import: &ImportAst| import.path == path.text)
                {
                    return Err(diagnostic(
                        "E_IMPORT_DUPLICATE",
                        format!("module `{}` is imported more than once", path.text),
                        start,
                    ));
                }
                imports.push(ImportAst {
                    path: path.text,
                    span: start,
                    reexport,
                });
                continue;
            }
            // `label NAME` on a line of its own declares a data label. `label` is contextual: a
            // top-level line cannot otherwise start with a bare name.
            if self.cur().is("label")
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.kind == Kind::Name)
                && self
                    .tokens
                    .get(self.at + 2)
                    .is_some_and(|next| matches!(next.kind, Kind::Newline | Kind::Eof))
            {
                self.advance();
                let label = self.name()?;
                if labels.iter().any(|(name, _)| *name == label.text) {
                    return Err(diagnostic(
                        "E_LABEL_DUPLICATE",
                        format!("label `{}` is declared more than once", label.text),
                        label.span,
                    ));
                }
                labels.push((label.text, label.span));
                self.expect_newline()?;
                continue;
            }
            let public = self.eat("pub").is_some();
            if self.cur().is("let") {
                let start = self.advance().span;
                let name = self.name()?;
                if self.cur().is(",") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        "a constant has one name; name the tuple and take it apart inside a function",
                        self.cur().span,
                    ));
                }
                let ty = if self.eat(":").is_some() {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.expect("=")?;
                let value = self.expr(0)?;
                self.expect_newline()?;
                constants.push(ConstantAst {
                    name: name.text,
                    ty,
                    value,
                    span: start,
                    public,
                    module_id: self.module_id,
                });
                continue;
            }
            if self.cur().is("var") {
                return Err(diagnostic(
                    "E_VAR_TOP_LEVEL",
                    "there are no top-level variables: functions share no changing state; write `let` for a constant, or declare `var` inside a function and pass it on",
                    self.cur().span,
                ));
            }
            if self.cur().is("record") {
                records.push(self.record(public)?);
                continue;
            }
            if self.cur().is("enum") {
                let (enum_ast, record) = self.enum_declaration(public)?;
                enums.push(enum_ast);
                records.push(record);
                continue;
            }
            if self.cur().is("extern") {
                if public {
                    return Err(diagnostic(
                        "E_EXTERN_PUBLIC",
                        "external declarations cannot be exported yet",
                        self.cur().span,
                    ));
                }
                let start = self.advance().span;
                let language = self.name()?;
                let kind = match language.text.as_str() {
                    "python" => ExternalKind::Python,
                    "host" => ExternalKind::Host,
                    _ => {
                        return Err(diagnostic(
                            "E_EXTERN_LANGUAGE",
                            "only `extern python` and `extern host` declarations are supported",
                            language.span,
                        ));
                    }
                };
                let target = self.advance();
                if target.kind != Kind::Text {
                    return Err(diagnostic(
                        "E_EXTERN_TARGET",
                        match kind {
                            ExternalKind::Python => "expected a quoted Python module and callable",
                            ExternalKind::Host => {
                                "expected a quoted host target, `\"namespace:function\"`"
                            }
                        },
                        target.span,
                    ));
                }
                let (module, callable) = target.text.split_once(':').ok_or_else(|| {
                    diagnostic(
                        "E_EXTERN_TARGET",
                        match kind {
                            ExternalKind::Python => "Python target must use `module:callable`",
                            ExternalKind::Host => "host target must use `namespace:function`",
                        },
                        target.span,
                    )
                })?;
                match kind {
                    ExternalKind::Python => {
                        if module.is_empty()
                            || callable.is_empty()
                            || callable.split('.').any(str::is_empty)
                        {
                            return Err(diagnostic(
                                "E_EXTERN_TARGET",
                                "Python module and callable must be nonempty",
                                target.span,
                            ));
                        }
                    }
                    ExternalKind::Host => {
                        if !host_namespace_is_valid(module) || !host_function_is_valid(callable) {
                            return Err(diagnostic(
                                "E_EXTERN_TARGET",
                                "host namespace and function must each match `[a-z][a-z0-9_]*` (a namespace may join such parts with `.`), as in `namespace:function`",
                                target.span,
                            ));
                        }
                    }
                }
                self.expect("fn")?;
                let name = self.name()?;
                let params = self.parameters()?;
                self.expect("->")?;
                let result = self.ty()?;
                self.expect_newline()?;
                externals.push(ExternalAst {
                    kind,
                    name: name.text,
                    module: module.to_owned(),
                    callable: callable.to_owned(),
                    params,
                    result,
                    span: start,
                    module_id: self.module_id,
                });
                continue;
            }
            let start = self.expect("fn")?.span;
            let name = self.name()?;
            let mut type_params = Vec::new();
            if self.eat("[").is_some() {
                loop {
                    let parameter = self.name()?;
                    if type_params.contains(&parameter.text) {
                        return Err(diagnostic(
                            "E_GENERIC_PARAMETER",
                            format!("type parameter `{}` is declared twice", parameter.text),
                            parameter.span,
                        ));
                    }
                    type_params.push(parameter.text);
                    if !self.another("]") {
                        break;
                    }
                }
                self.expect("]")?;
            }
            self.expect("(")?;
            let (params, defaults) = self.parameter_list(true)?;
            self.expect("->")?;
            let result = self.ty()?;
            self.expect(":")?;
            self.expect_newline()?;
            let body = self.block()?;
            functions.push(FunctionAst {
                name: name.text,
                type_params,
                params,
                defaults,
                result,
                body,
                span: start,
                public,
                module_id: self.module_id,
            });
        }
        if functions.is_empty()
            && constants.is_empty()
            && externals.is_empty()
            && records.is_empty()
            && enums.is_empty()
            && labels.is_empty()
        {
            return Err(diagnostic(
                "E_MODULE_EMPTY",
                "module must define at least one function, constant, external, or record",
                self.cur().span,
            ));
        }
        Ok(Program {
            functions,
            constants,
            externals,
            records,
            imports,
            array_elements: std::mem::take(&mut self.array_elements),
            enums,
            labels,
        })
    }
    fn parameters(&mut self) -> Result<Vec<(String, Type, Span)>, Diagnostic> {
        self.expect("(")?;
        self.parameters_after_open()
    }
    fn parameters_after_open(&mut self) -> Result<Vec<(String, Type, Span)>, Diagnostic> {
        Ok(self.parameter_list(false)?.0)
    }
    /// The parameters up to `)`, and their default values when any has one.
    #[allow(clippy::type_complexity)]
    fn parameter_list(
        &mut self,
        may_default: bool,
    ) -> Result<(Vec<(String, Type, Span)>, Vec<Option<Expr>>), Diagnostic> {
        let mut params: Vec<(String, Type, Span)> = Vec::new();
        let mut defaults: Vec<Option<Expr>> = Vec::new();
        if !self.cur().is(")") {
            loop {
                let parameter = self.name()?;
                self.expect(":")?;
                let ty = self.ty()?;
                if self.cur().is("=") {
                    if !may_default {
                        return Err(diagnostic(
                            "E_DEFAULT_ARGUMENT",
                            "only a function declared at the top level of a module takes default values",
                            self.cur().span,
                        ));
                    }
                    self.advance();
                    defaults.push(Some(self.expr(0)?));
                } else {
                    if let Some(position) = defaults.iter().position(Option::is_some) {
                        return Err(diagnostic(
                            "E_DEFAULT_ORDER",
                            format!(
                                "parameter `{}` has no default value but follows `{}`, which has one; parameters with defaults come last",
                                parameter.text, params[position].0
                            ),
                            parameter.span,
                        ));
                    }
                    defaults.push(None);
                }
                params.push((parameter.text, ty, parameter.span));
                if !self.another(")") {
                    break;
                }
            }
        }
        self.expect(")")?;
        if defaults.iter().all(Option::is_none) {
            defaults.clear();
        }
        Ok((params, defaults))
    }
    fn expect_newline(&mut self) -> Result<(), Diagnostic> {
        if self.cur().kind == Kind::Newline {
            self.advance();
            Ok(())
        } else {
            Err(diagnostic(
                "E_SYNTAX",
                "expected end of line",
                self.cur().span,
            ))
        }
    }
    fn block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        if self.cur().kind != Kind::Indent {
            return Err(diagnostic(
                "E_BLOCK_EMPTY",
                "expected an indented block; write `pass` on its own line for a block that does nothing",
                self.cur().span,
            ));
        }
        self.advance();
        let mut body = Vec::new();
        let mut saw_pass = false;
        while self.cur().kind != Kind::Dedent && self.cur().kind != Kind::Eof {
            if self.cur().kind == Kind::Newline {
                self.advance();
                continue;
            }
            // `pass` on a line of its own is a statement that does nothing, so a block (a
            // `match` arm most often) can be empty on purpose. It is contextual: `pass` followed
            // by anything else is still an ordinary name.
            if self.cur().is("pass")
                && self.cur().kind == Kind::Name
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.kind == Kind::Newline)
            {
                self.advance();
                self.advance();
                saw_pass = true;
                continue;
            }
            body.push(self.statement()?);
            body.append(&mut self.queued);
        }
        if self.cur().kind != Kind::Dedent {
            return Err(diagnostic(
                "E_BLOCK_UNCLOSED",
                "block is not closed",
                self.cur().span,
            ));
        }
        self.advance();
        if body.is_empty() && !saw_pass {
            return Err(diagnostic(
                "E_BLOCK_EMPTY",
                "blocks must contain a statement; write `pass` for one that does nothing",
                self.cur().span,
            ));
        }
        Ok(body)
    }
    fn statement(&mut self) -> Result<Stmt, Diagnostic> {
        let t = self.cur().clone();
        match t.text.as_str() {
            "fn" if self
                .tokens
                .get(self.at + 1)
                .is_some_and(|next| next.kind == Kind::Name) =>
            {
                // `fn name(params) -> Type:` inside a function: a local function value that
                // captures what it uses, the same as `let name = fn(params) -> Type: ...`.
                self.advance();
                let name = self.name()?;
                self.expect("(")?;
                let params = self.parameters_after_open()?;
                self.expect("->")?;
                let result = self.ty()?;
                self.expect(":")?;
                self.expect_newline()?;
                let body = self.block()?;
                Ok(Stmt::Let(
                    name.text,
                    false,
                    None,
                    Expr::Lambda(params, result, body, t.span, LambdaKind::Nested),
                    t.span,
                ))
            }
            "let" | "var" => {
                let mutable = self.advance().text == "var";
                if self.cur().is("(") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        "take a tuple apart without brackets: `let a, b = ...`",
                        self.cur().span,
                    ));
                }
                let n = self.name()?;
                if self.cur().is(",") {
                    let names = self.more_names((n.text, n.span))?;
                    return self.unpacking_let(names, mutable, t.span);
                }
                let annotation = if self.eat(":").is_some() {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.expect("=")?;
                let e = self.expr(0)?;
                self.expect_newline()?;
                let name = discard_or(n.text, n.span);
                Ok(Stmt::Let(name, mutable, annotation, e, t.span))
            }
            "set" => {
                self.advance();
                let n = self.name()?;
                // `set record.field = value` and `set record.field.inner = value`: the target is
                // the dotted path, which the compiler resolves to a hidden local per field.
                let mut target = n.text.clone();
                while self.eat(".").is_some() {
                    let field = self.name()?;
                    target.push('.');
                    target.push_str(&field.text);
                }
                if self.cur().is(",") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        "`set` assigns one name; take a tuple apart with `let a, b = ...`",
                        self.cur().span,
                    ));
                }
                // `set xs[i] = e`, `set m[k].count += 1`: a path with an index in it.
                if self.cur().is("[") {
                    return self.indexed_assignment(&target, n.span, t.span);
                }
                // `set x += e` (also `-=`, `*=`, `/=`, `//=`, `%=`) is `set x = x + e`. The two
                // characters must touch, so `set x + = e` stays an error.
                if let Some(operator) = self.compound_operator() {
                    let operator_span = self.advance().span;
                    self.expect("=")?;
                    let operand = self.expr(0)?;
                    self.expect_newline()?;
                    let mut read: Expr = Expr::Name(n.text.clone(), n.span);
                    for field in target[n.text.len()..]
                        .split('.')
                        .filter(|part| !part.is_empty())
                    {
                        read = Expr::Field(Box::new(read), field.to_owned(), n.span);
                    }
                    let combined = Expr::Binary(
                        operator.to_owned(),
                        Box::new(read),
                        Box::new(operand),
                        operator_span,
                    );
                    return Ok(Stmt::Set(target, combined, t.span));
                }
                self.expect("=")?;
                let e = self.expr(0)?;
                self.expect_newline()?;
                Ok(Stmt::Set(target, e, t.span))
            }
            "return" => {
                self.advance();
                if matches!(self.cur().kind, Kind::Newline | Kind::Dedent | Kind::Eof) {
                    self.expect_newline()?;
                    return Ok(Stmt::Return(None, t.span));
                }
                let e = self.expr(0)?;
                if self.cur().is(",") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        "to return several values, return a tuple: `return (a, b)`",
                        self.cur().span,
                    ));
                }
                self.expect_newline()?;
                Ok(Stmt::Return(Some(e), t.span))
            }
            "if" => {
                self.advance();
                let c = self.expr(0)?;
                self.expect(":")?;
                self.expect_newline()?;
                let yes = self.block()?;
                let no = if self.eat("else").is_some() {
                    if self.cur().is("if") {
                        // `else if condition:` is an `if` that is the whole `else` branch; it
                        // reads its own `else if` / `else` chain.
                        vec![self.statement()?]
                    } else {
                        self.expect(":")?;
                        self.expect_newline()?;
                        self.block()?
                    }
                } else {
                    Vec::new()
                };
                Ok(Stmt::If(c, yes, no, t.span))
            }
            "break" | "continue" => {
                self.advance();
                self.expect_newline()?;
                Ok(if t.text == "break" {
                    Stmt::Break(t.span)
                } else {
                    Stmt::Continue(t.span)
                })
            }
            "while" => {
                self.advance();
                let c = self.expr(0)?;
                self.expect(":")?;
                self.expect_newline()?;
                let body = self.block()?;
                Ok(Stmt::While(c, body, t.span))
            }
            "together"
                if self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.is(":")) =>
            {
                self.advance();
                self.expect(":")?;
                self.expect_newline()?;
                let body = self.block()?;
                Ok(Stmt::Together(body, t.span))
            }
            "for" => {
                self.advance();
                if self.cur().is("(") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        "take a tuple apart without brackets: `for a, b in ...`",
                        self.cur().span,
                    ));
                }
                let name = self.name()?;
                if self.cur().is(",") {
                    let names = self.more_names((name.text, name.span))?;
                    return self.unpacking_for(names, t.span);
                }
                self.expect("in")?;
                let values = self.expr(0)?;
                self.expect(":")?;
                self.expect_newline()?;
                let body = self.block()?;
                let name = discard_or(name.text, name.span);
                Ok(Stmt::For(name, values, body, t.span))
            }
            "match" => {
                self.advance();
                let value = self.expr(0)?;
                self.expect(":")?;
                self.expect_newline()?;
                if self.cur().kind != Kind::Indent {
                    return Err(diagnostic(
                        "E_MATCH_EMPTY",
                        "match requires indented variant arms",
                        self.cur().span,
                    ));
                }
                self.advance();
                let mut arms = Vec::new();
                while self.cur().kind != Kind::Dedent && self.cur().kind != Kind::Eof {
                    if self.cur().kind == Kind::Newline {
                        self.advance();
                        continue;
                    }
                    let variant = self.cur().clone();
                    let pattern = match self.match_pattern()? {
                        // A bare name at the top of an arm is a variant without values.
                        Pattern::Name(name, span) => MatchPattern::Variant(name, Vec::new(), span),
                        literal @ Pattern::Literal(..) => MatchPattern::Nested(literal),
                        Pattern::Constructor(name, parts, span) if name == TUPLE => {
                            MatchPattern::Nested(Pattern::Constructor(name, parts, span))
                        }
                        Pattern::Constructor(name, parts, span) => {
                            let names: Option<Vec<(String, Span)>> = parts
                                .iter()
                                .map(|part| match part {
                                    Pattern::Name(name, span) => Some((name.clone(), *span)),
                                    Pattern::Constructor(..) | Pattern::Literal(..) => None,
                                })
                                .collect();
                            match (name.as_str(), names) {
                                ("None", _) => MatchPattern::None(span),
                                ("Some", Some(mut names)) => {
                                    let (name, span) = names.remove(0);
                                    MatchPattern::Some(name, span)
                                }
                                ("Ok", Some(mut names)) => {
                                    let (name, span) = names.remove(0);
                                    MatchPattern::Ok(name, span)
                                }
                                ("Err", Some(mut names)) => {
                                    let (name, span) = names.remove(0);
                                    MatchPattern::Err(name, span)
                                }
                                (_, Some(names))
                                    if !matches!(name.as_str(), "Some" | "Ok" | "Err") =>
                                {
                                    MatchPattern::Variant(name, names, span)
                                }
                                _ => MatchPattern::Nested(Pattern::Constructor(name, parts, span)),
                            }
                        }
                    };
                    self.expect(":")?;
                    self.expect_newline()?;
                    let body = self.block()?;
                    arms.push(MatchArm {
                        pattern,
                        body,
                        span: variant.span,
                    });
                }
                if self.cur().kind != Kind::Dedent {
                    return Err(diagnostic(
                        "E_MATCH_UNCLOSED",
                        "match block is not closed",
                        self.cur().span,
                    ));
                }
                self.advance();
                if arms.is_empty() {
                    return Err(diagnostic(
                        "E_MATCH_EMPTY",
                        "match requires at least one variant arm",
                        t.span,
                    ));
                }
                Ok(Stmt::Match(value, arms, t.span))
            }
            _ => {
                self.refuse_unpacking_without_let()?;
                self.refuse_assignment_without_set()?;
                let e = self.expr(0)?;
                // A tuple, a slice and `in` are calls inside the compiler, not in the source.
                // `f(x)?` is a call too: it keeps the failure and drops the value.
                let called = match &e {
                    Expr::Try(inner, _) => inner.as_ref(),
                    other => other,
                };
                let call = match called {
                    Expr::Call(name, _, _, _) => !name.starts_with('%'),
                    Expr::GenericCall(..) => true,
                    _ => false,
                };
                if !call {
                    return Err(diagnostic(
                        "E_STMT_EXPR",
                        "only a function call may be used as a statement",
                        e.span(),
                    ));
                }
                self.expect_newline()?;
                Ok(Stmt::Expr(e, t.span))
            }
        }
    }
    fn expr(&mut self, min: u8) -> Result<Expr, Diagnostic> {
        let t = self.advance();
        let mut left = match t.kind {
            Kind::Number if is_float_literal(&t.text) => {
                let value = t
                    .text
                    .replace('_', "")
                    .parse::<f64>()
                    .ok()
                    .and_then(Float64::new)
                    .ok_or_else(|| {
                        diagnostic(
                            "E_FLOAT_LITERAL",
                            "Float64 literal must be finite and in range",
                            t.span,
                        )
                    })?;
                Expr::Float(value, t.span)
            }
            Kind::Number => Expr::Int(
                parse_int_literal(&t.text).ok_or_else(|| {
                    diagnostic("E_INT_LITERAL", "invalid integer literal", t.span)
                })?,
                t.span,
            ),
            Kind::Text => Expr::Text(t.text, t.span),
            Kind::FormatText => self.format_text(&t)?,
            Kind::Name if t.text == "true" => Expr::Bool(true, t.span),
            Kind::Name if t.text == "false" => Expr::Bool(false, t.span),
            Kind::Name if t.text == "fn" => {
                self.expect("(")?;
                let params = self.parameters_after_open()?;
                self.expect("->")?;
                let result = self.ty()?;
                self.expect(":")?;
                let body = self.expr(0)?;
                Expr::Lambda(
                    params,
                    result,
                    vec![Stmt::Return(Some(body), t.span)],
                    t.span,
                    LambdaKind::Plain,
                )
            }
            Kind::Name if t.text == "not" || t.text == "-" => {
                Expr::Unary(t.text, Box::new(self.expr(6)?), t.span)
            }
            Kind::Name => {
                let mut type_arguments = None;
                if self.cur().is("[") {
                    // `name[Type, ...](`: only a call can follow a name and a bracket group.
                    let mut depth = 0usize;
                    let mut close = None;
                    for (offset, token) in self.tokens[self.at..].iter().enumerate() {
                        match token.text.as_str() {
                            "[" => depth += 1,
                            "]" => {
                                depth -= 1;
                                if depth == 0 {
                                    close = Some(self.at + offset);
                                    break;
                                }
                            }
                            _ if token.kind == Kind::Newline || token.kind == Kind::Eof => break,
                            _ => {}
                        }
                    }
                    if close
                        .is_some_and(|at| self.tokens.get(at + 1).is_some_and(|next| next.is("(")))
                    {
                        self.advance();
                        let mut types = Vec::new();
                        loop {
                            types.push(self.ty()?);
                            if !self.another("]") {
                                break;
                            }
                        }
                        self.expect("]")?;
                        type_arguments = Some(types);
                    }
                }
                if self.eat("(").is_some() {
                    let mut args = Vec::new();
                    let mut keywords = Vec::new();
                    let mut saw_keyword = false;
                    if !self.cur().is(")") {
                        loop {
                            let is_keyword = self.cur().kind == Kind::Name
                                && self
                                    .tokens
                                    .get(self.at + 1)
                                    .is_some_and(|next| next.is("="));
                            if is_keyword {
                                let name = self.advance();
                                self.expect("=")?;
                                keywords.push((name.text, self.expr(0)?, name.span));
                                saw_keyword = true;
                            } else {
                                if saw_keyword {
                                    return Err(diagnostic(
                                        "E_PYTHON_ARGUMENT_ORDER",
                                        "positional arguments must come before keyword arguments",
                                        self.cur().span,
                                    ));
                                }
                                args.push(self.expr(0)?);
                            }
                            if !self.another(")") {
                                break;
                            }
                        }
                    }
                    self.expect(")")?;
                    if let Some(types) = type_arguments {
                        Expr::GenericCall(t.text, types, args, keywords, t.span)
                    } else {
                        Expr::Call(t.text, args, keywords, t.span)
                    }
                } else {
                    Expr::Name(t.text, t.span)
                }
            }
            Kind::Symbol if t.text == "-" => Expr::Unary(t.text, Box::new(self.expr(6)?), t.span),
            Kind::Symbol if t.text == "(" => self.group_or_tuple(t.span)?,
            Kind::Symbol if t.text == "[" => {
                let mut values = Vec::new();
                if !self.cur().is("]") {
                    loop {
                        values.push(self.expr(0)?);
                        if !self.another("]") {
                            break;
                        }
                    }
                }
                self.expect("]")?;
                Expr::List(values, t.span)
            }
            Kind::Symbol if t.text == "{" => {
                let mut values = Vec::new();
                if !self.cur().is("}") {
                    loop {
                        let key = self.expr(0)?;
                        self.expect(":")?;
                        let value = self.expr(0)?;
                        values.push((key, value));
                        if !self.another("}") {
                            break;
                        }
                    }
                }
                self.expect("}")?;
                Expr::Map(values, t.span)
            }
            _ => return Err(diagnostic("E_SYNTAX", "expected an expression", t.span)),
        };
        loop {
            if min <= 6 && self.eat("[").is_some() {
                left = self.index_or_slice(left)?;
                continue;
            }
            if min <= 6 && self.eat(".").is_some() {
                if self.cur().kind == Kind::Number {
                    return Err(diagnostic(
                        "E_FIELD_UNKNOWN",
                        "a tuple has no fields; take it apart with `let a, b = ...`",
                        self.cur().span,
                    ));
                }
                let field = self.name()?;
                if self.cur().is("(") {
                    return Err(diagnostic(
                        "E_SYNTAX",
                        no_methods(&left, &field.text),
                        field.span,
                    ));
                }
                let span = left.span();
                left = Expr::Field(Box::new(left), field.text, span);
                continue;
            }
            if min <= 6 && self.eat("?").is_some() {
                let span = left.span();
                left = Expr::Try(Box::new(left), span);
                continue;
            }
            // `x not in xs` is `not (x in xs)` and binds as the comparisons do.
            let not_in = self.cur().is("not")
                && self
                    .tokens
                    .get(self.at + 1)
                    .is_some_and(|next| next.is("in"));
            let op = if not_in {
                "in"
            } else {
                self.cur().text.as_str()
            };
            let precedence = match op {
                "or" => 1,
                "and" => 2,
                "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" => 3,
                "+" | "-" => 4,
                "*" | "/" | "//" | "%" => 5,
                _ => 0,
            };
            if precedence == 0 || precedence < min {
                break;
            }
            if not_in {
                self.advance();
            }
            let tok = self.advance();
            let right = self.expr(precedence + 1)?;
            let span = tok.span;
            left = Expr::Binary(tok.text, Box::new(left), Box::new(right), span);
            if not_in {
                left = Expr::Unary("not".to_owned(), Box::new(left), span);
            }
        }
        Ok(left)
    }
}

/// The function argument of a higher-order builtin: a named function the compiler resolves to
/// an index, or an expression of function type whose value is on the stack.
enum FunctionArgument {
    Named {
        index: usize,
        parameters: Vec<Type>,
        result: Type,
        span: Span,
    },
    Value {
        parameters: Vec<Type>,
        result: Type,
        span: Span,
    },
}

impl FunctionArgument {
    fn span(&self) -> Span {
        match self {
            FunctionArgument::Named { span, .. } | FunctionArgument::Value { span, .. } => *span,
        }
    }
    fn signature(&self) -> (Vec<Type>, Type) {
        match self {
            FunctionArgument::Named {
                parameters, result, ..
            }
            | FunctionArgument::Value {
                parameters, result, ..
            } => (parameters.clone(), result.clone()),
        }
    }
    fn index(&self) -> Option<usize> {
        match self {
            FunctionArgument::Named { index, .. } => Some(*index),
            FunctionArgument::Value { .. } => None,
        }
    }
}

/// Every dotted prefix, including the root name, of the target of each `set record.field = ...`
/// statement in `body` (nested blocks included): `set a.b.c = x` yields `a` and `a.b`.
/// The records along `target`, such as `a` and `a.b` of `a.b.c`, whose fields are assigned.
fn split_prefixes(target: &str, out: &mut HashSet<String>) {
    let mut end = 0;
    for part in target.split('.') {
        end += part.len();
        if end < target.len() {
            out.insert(target[..end].to_owned());
        }
        end += 1;
    }
}

fn split_targets_of(body: &[Stmt]) -> HashSet<String> {
    fn walk(body: &[Stmt], out: &mut HashSet<String>) {
        for statement in body {
            match statement {
                // `set b = Bag(list_push(b.items, x), ...)` also profits from the split.
                Stmt::Set(target, Expr::Call(_, arguments, _, _), _)
                    if !target.contains('.')
                        && arguments.iter().any(|argument| {
                            matches!(argument, Expr::Call(call, inner, _, _)
                            if call == "list_push"
                                && inner.first().and_then(dotted_path).is_some_and(|path| {
                                    path.starts_with(&format!("{target}."))
                                }))
                        }) =>
                {
                    out.insert(target.clone());
                }
                Stmt::Set(target, _, _) if target.contains('.') => split_prefixes(target, out),
                // `set r.items[i] = v` updates the field `r.items` as `set r.items = ...` would.
                Stmt::Expr(Expr::Call(call, arguments, _, _), _) if call == SET_PATH => {
                    if let Some(container) = arguments.first().and_then(indexed_container) {
                        split_prefixes(&container, out);
                    }
                }
                Stmt::If(_, yes, no, _) => {
                    walk(yes, out);
                    walk(no, out);
                }
                Stmt::While(_, inner, _) | Stmt::For(_, _, inner, _) | Stmt::Together(inner, _) => {
                    walk(inner, out)
                }
                Stmt::Match(_, arms, _) => {
                    for arm in arms {
                        walk(&arm.body, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    walk(body, &mut out);
    out
}

/// Lowers every `enum` to its record and rewrites variant constructors and variant `match`
/// statements, so the type checker only ever sees records, `if` and field reads.
fn desugar_enums(program: &mut Program) -> Result<(), Diagnostic> {
    // variant name -> (enum index, variant index)
    let mut variants: HashMap<String, (usize, usize)> = HashMap::new();
    for (enum_index, declared) in program.enums.iter().enumerate() {
        for (variant_index, variant) in declared.variants.iter().enumerate() {
            if matches!(variant.name.as_str(), "Some" | "None" | "Ok" | "Err") {
                return Err(diagnostic(
                    "E_ENUM_VARIANT_NAME",
                    format!(
                        "`{}` is already a built-in name; pick another variant name",
                        variant.name
                    ),
                    variant.span,
                ));
            }
            if let Some((other, _)) =
                variants.insert(variant.name.clone(), (enum_index, variant_index))
            {
                return Err(diagnostic(
                    "E_ENUM_VARIANT_DUPLICATE",
                    format!(
                        "variant `{}` is declared by enums `{}` and `{}`; variant names are shared across the program, so rename one",
                        variant.name, program.enums[other].name, declared.name
                    ),
                    variant.span,
                ));
            }
            if program.functions.iter().any(|f| f.name == variant.name)
                || program.records.iter().any(|r| r.name == variant.name)
                || program.constants.iter().any(|c| c.name == variant.name)
            {
                return Err(diagnostic(
                    "E_ENUM_VARIANT_NAME",
                    format!(
                        "variant `{}` has the same name as a function, record or constant",
                        variant.name
                    ),
                    variant.span,
                ));
            }
            for (_, ty, span) in &variant.fields {
                if enum_field_default(ty, *span).is_none() {
                    return Err(diagnostic(
                        "E_ENUM_FIELD_TYPE",
                        "enum variant fields must be Int, Float64, Bool, Text or a List of those",
                        *span,
                    ));
                }
            }
        }
    }
    let enums = program.enums.clone();
    let mut counter = 0usize;
    for constant in &mut program.constants {
        desugar_expr(&mut constant.value, &enums, &variants, &mut counter)?;
    }
    for function in &mut program.functions {
        for default in function.defaults.iter_mut().flatten() {
            desugar_expr(default, &enums, &variants, &mut counter)?;
        }
        desugar_block(&mut function.body, &enums, &variants, &mut counter)?;
    }
    Ok(())
}

fn enum_field_default(ty: &Type, span: Span) -> Option<Expr> {
    match ty {
        Type::Int => Some(Expr::Int(BigInt::from_i64(0), span)),
        Type::Float64 => Some(Expr::Float(Float64::new(0.0)?, span)),
        Type::Bool => Some(Expr::Bool(false, span)),
        Type::Text => Some(Expr::Text(String::new(), span)),
        Type::List(item) if enum_field_default(item, span).is_some() => {
            Some(Expr::List(Vec::new(), span))
        }
        _ => None,
    }
}

fn desugar_variant_call(
    enums: &[EnumAst],
    position: (usize, usize),
    args: Vec<Expr>,
    span: Span,
) -> Result<Expr, Diagnostic> {
    let declared = &enums[position.0];
    let variant = &declared.variants[position.1];
    if args.len() != variant.fields.len() {
        return Err(diagnostic(
            "E_ENUM_ARITY",
            format!(
                "variant `{}` takes {} value(s), got {}",
                variant.name,
                variant.fields.len(),
                args.len()
            ),
            span,
        ));
    }
    let mut values = vec![Expr::Int(BigInt::from_i64(position.1 as i64), span)];
    for (variant_index, other) in declared.variants.iter().enumerate() {
        for (field_index, (_, ty, field_span)) in other.fields.iter().enumerate() {
            if variant_index == position.1 {
                values.push(args[field_index].clone());
            } else {
                values.push(enum_field_default(ty, *field_span).expect("checked field type"));
            }
        }
    }
    Ok(Expr::Call(declared.name.clone(), values, Vec::new(), span))
}

fn desugar_expr(
    expression: &mut Expr,
    enums: &[EnumAst],
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    match expression {
        Expr::Unary(_, inner, _) | Expr::Try(inner, _) | Expr::Field(inner, _, _) => {
            desugar_expr(inner, enums, variants, counter)?
        }
        Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
            desugar_expr(left, enums, variants, counter)?;
            desugar_expr(right, enums, variants, counter)?;
        }
        Expr::List(items, _) => {
            for item in items {
                desugar_expr(item, enums, variants, counter)?;
            }
        }
        Expr::Map(pairs, _) => {
            for (key, value) in pairs {
                desugar_expr(key, enums, variants, counter)?;
                desugar_expr(value, enums, variants, counter)?;
            }
        }
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let FormatPart::Hole(inner) = part {
                    desugar_expr(inner, enums, variants, counter)?;
                }
            }
        }
        Expr::GenericCall(_, _, args, keywords, _) => {
            for arg in args.iter_mut() {
                desugar_expr(arg, enums, variants, counter)?;
            }
            for (_, value, _) in keywords.iter_mut() {
                desugar_expr(value, enums, variants, counter)?;
            }
        }
        Expr::Lambda(_, _, body, _, _) => desugar_block(body, enums, variants, counter)?,
        Expr::Call(name, args, keywords, span) => {
            for arg in args.iter_mut() {
                desugar_expr(arg, enums, variants, counter)?;
            }
            for (_, value, _) in keywords.iter_mut() {
                desugar_expr(value, enums, variants, counter)?;
            }
            if let Some(position) = variants.get(name.as_str()).copied() {
                if let Some((_, _, keyword_span)) = keywords.first() {
                    return Err(diagnostic(
                        "E_ENUM_ARITY",
                        "enum variants take positional values",
                        *keyword_span,
                    ));
                }
                let lowered = desugar_variant_call(enums, position, std::mem::take(args), *span)?;
                *expression = lowered;
            }
        }
        Expr::Name(name, span) => {
            if let Some(position) = variants.get(name.as_str()).copied() {
                *expression = desugar_variant_call(enums, position, Vec::new(), *span)?;
            }
        }
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => {}
    }
    Ok(())
}

fn desugar_block(
    body: &mut Vec<Stmt>,
    enums: &[EnumAst],
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    let statements = std::mem::take(body);
    for statement in statements {
        match statement {
            Stmt::Let(name, mutable, ty, mut value, span) => {
                desugar_expr(&mut value, enums, variants, counter)?;
                body.push(Stmt::Let(name, mutable, ty, value, span));
            }
            Stmt::Set(name, mut value, span) => {
                desugar_expr(&mut value, enums, variants, counter)?;
                body.push(Stmt::Set(name, value, span));
            }
            Stmt::Return(mut value, span) => {
                if let Some(value) = &mut value {
                    desugar_expr(value, enums, variants, counter)?;
                }
                body.push(Stmt::Return(value, span));
            }
            Stmt::Expr(mut value, span) => {
                desugar_expr(&mut value, enums, variants, counter)?;
                body.push(Stmt::Expr(value, span));
            }
            Stmt::If(mut condition, mut yes, mut no, span) => {
                desugar_expr(&mut condition, enums, variants, counter)?;
                desugar_block(&mut yes, enums, variants, counter)?;
                desugar_block(&mut no, enums, variants, counter)?;
                body.push(Stmt::If(condition, yes, no, span));
            }
            Stmt::While(mut condition, mut inner, span) => {
                desugar_expr(&mut condition, enums, variants, counter)?;
                desugar_block(&mut inner, enums, variants, counter)?;
                body.push(Stmt::While(condition, inner, span));
            }
            Stmt::Together(mut inner, span) => {
                desugar_block(&mut inner, enums, variants, counter)?;
                body.push(Stmt::Together(inner, span));
            }
            Stmt::For(name, mut iterable, mut inner, span) => {
                desugar_expr(&mut iterable, enums, variants, counter)?;
                desugar_block(&mut inner, enums, variants, counter)?;
                body.push(Stmt::For(name, iterable, inner, span));
            }
            Stmt::Match(mut value, mut arms, span) => {
                desugar_expr(&mut value, enums, variants, counter)?;
                for arm in &mut arms {
                    desugar_block(&mut arm.body, enums, variants, counter)?;
                }
                let names_variant = |name: &str| variants.contains_key(name);
                let nested = arms.iter().any(|arm| match &arm.pattern {
                    MatchPattern::Nested(_) => true,
                    MatchPattern::Some(name, _)
                    | MatchPattern::Ok(name, _)
                    | MatchPattern::Err(name, _) => names_variant(name),
                    MatchPattern::Variant(_, names, _) => {
                        names.iter().any(|(name, _)| names_variant(name))
                    }
                    MatchPattern::None(_) => false,
                });
                if nested {
                    let rows: Vec<(Pattern, Vec<Stmt>, Span)> = arms
                        .into_iter()
                        .map(|arm| (arm_pattern(arm.pattern, variants), arm.body, arm.span))
                        .collect();
                    if rows
                        .iter()
                        .any(|(pattern, _, _)| tuples::has_tuple(pattern))
                    {
                        tuples::lower_tuple_match(
                            body, value, rows, span, enums, variants, counter,
                        )?;
                        continue;
                    }
                    lower_pattern_rows(body, value, rows, span, "{}", enums, variants, counter)?;
                    continue;
                }
                let has_variant = arms
                    .iter()
                    .any(|arm| matches!(arm.pattern, MatchPattern::Variant(..)));
                // Without enums a variant arm is left for the type checker to reject.
                if !has_variant || variants.is_empty() {
                    body.push(Stmt::Match(value, arms, span));
                    continue;
                }
                lower_enum_match(body, value, arms, span, enums, variants, counter)?;
            }
            other => body.push(other),
        }
    }
    Ok(())
}

/// An arm's pattern as a [`Pattern`] tree, with every bare name inside a constructor that is a
/// declared enum variant read as that variant.
fn arm_pattern(pattern: MatchPattern, variants: &HashMap<String, (usize, usize)>) -> Pattern {
    fn resolve(pattern: Pattern, variants: &HashMap<String, (usize, usize)>) -> Pattern {
        match pattern {
            Pattern::Name(name, span) if variants.contains_key(&name) => {
                Pattern::Constructor(name, Vec::new(), span)
            }
            Pattern::Constructor(name, parts, span) => Pattern::Constructor(
                name,
                parts
                    .into_iter()
                    .map(|part| resolve(part, variants))
                    .collect(),
                span,
            ),
            other => other,
        }
    }
    let tree = match pattern {
        // A bare `_` arm takes every other value; it is not a variant.
        MatchPattern::Variant(name, names, span) if name == "_" && names.is_empty() => {
            Pattern::Name(name, span)
        }
        MatchPattern::Some(name, span) => {
            Pattern::Constructor("Some".into(), vec![Pattern::Name(name, span)], span)
        }
        MatchPattern::Ok(name, span) => {
            Pattern::Constructor("Ok".into(), vec![Pattern::Name(name, span)], span)
        }
        MatchPattern::Err(name, span) => {
            Pattern::Constructor("Err".into(), vec![Pattern::Name(name, span)], span)
        }
        MatchPattern::None(span) => Pattern::Constructor("None".into(), Vec::new(), span),
        MatchPattern::Variant(name, names, span) => Pattern::Constructor(
            name,
            names
                .into_iter()
                .map(|(name, span)| Pattern::Name(name, span))
                .collect(),
            span,
        ),
        MatchPattern::Nested(tree) => tree,
    };
    resolve(tree, variants)
}

/// Lowers the arms of a match with nested patterns to single-level matches, one per constructor
/// position, so the type checker sees only `Some`/`None`, `Ok`/`Err` and enum matches. Every value
/// must be matched by exactly one arm: two arms that overlap (including a name beside a
/// constructor at the same position) are `E_MATCH_DUPLICATE`, and a constructor no arm covers is
/// `E_MATCH_NONEXHAUSTIVE` (or `E_MATCH_MISSING_VARIANT` for an enum). `context` is the pattern
/// that leads here, with `{}` for this position, for the messages.
#[allow(clippy::too_many_arguments)]
fn lower_pattern_rows(
    out: &mut Vec<Stmt>,
    scrutinee: Expr,
    rows: Vec<(Pattern, Vec<Stmt>, Span)>,
    span: Span,
    context: &str,
    enums: &[EnumAst],
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    let at = |inner: &str| format!("`{}`", context.replace("{}", inner));
    if rows
        .iter()
        .any(|(pattern, _, _)| matches!(pattern, Pattern::Literal(..)))
    {
        return lower_literal_rows(out, scrutinee, rows, span, context, variants, counter);
    }
    if rows
        .iter()
        .all(|(pattern, _, _)| matches!(pattern, Pattern::Name(..)))
    {
        let mut rows = rows.into_iter();
        let (pattern, arm_body, _) = rows.next().expect("a match has at least one arm");
        if let Some((_, _, arm_span)) = rows.next() {
            return Err(diagnostic(
                "E_MATCH_DUPLICATE",
                format!("two arms match the same values ({})", at("_")),
                arm_span,
            ));
        }
        let Pattern::Name(name, name_span) = pattern else {
            unreachable!("checked above")
        };
        if name != "_" {
            out.push(Stmt::Let(name, false, None, scrutinee, name_span));
        }
        out.extend(arm_body);
        return Ok(());
    }
    // A last `_` arm beside enum variants is the enum's catch-all, which
    // `lower_enum_match` takes.
    let enum_catch_all = matches!(rows.last(), Some((Pattern::Name(name, _), _, _)) if name == "_")
        && matches!(&rows[0].0, Pattern::Constructor(name, _, _) if variants.contains_key(name));
    let named_rows = rows.len() - usize::from(enum_catch_all);
    if let Some((Pattern::Name(name, name_span), _, _)) = rows[..named_rows]
        .iter()
        .find(|(pattern, _, _)| matches!(pattern, Pattern::Name(..)))
    {
        return Err(diagnostic(
            "E_MATCH_DUPLICATE",
            format!(
                "`{name}` at {} overlaps the arms that name a variant there; name a variant in every arm",
                at("_")
            ),
            *name_span,
        ));
    }
    let constructor = |pattern: &Pattern| match pattern {
        Pattern::Constructor(name, _, _) => name.clone(),
        Pattern::Name(..) | Pattern::Literal(..) => unreachable!("checked above"),
    };
    let first = constructor(&rows[0].0);
    let family: &[(&str, usize)] = match first.as_str() {
        "Some" | "None" => &[("Some", 1), ("None", 0)],
        "Ok" | "Err" => &[("Ok", 1), ("Err", 1)],
        other if variants.contains_key(other) => &[],
        other => {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                format!("`{other}` is not a variant of any enum; expected Some, None, Ok, Err or an enum variant"),
                rows[0].0.span(),
            ))
        }
    };
    if family.is_empty() {
        // An enum: its variants hold Int, Float64, Bool, Text or lists, so they take names only,
        // and `lower_enum_match` checks the rest.
        let mut arms = Vec::new();
        for (pattern, arm_body, arm_span) in rows {
            let (name, parts, name_span) = match pattern {
                Pattern::Constructor(name, parts, name_span) => (name, parts, name_span),
                Pattern::Name(name, name_span) => (name, Vec::new(), name_span),
                Pattern::Literal(..) => unreachable!("checked above"),
            };
            if matches!(name.as_str(), "Some" | "None" | "Ok" | "Err") {
                return Err(diagnostic(
                    "E_MATCH_PATTERN",
                    format!("`{name}` and `{first}` cannot match the same value"),
                    name_span,
                ));
            }
            let mut names = Vec::new();
            for part in parts {
                match part {
                    Pattern::Name(name, span) => names.push((name, span)),
                    Pattern::Constructor(_, _, span) | Pattern::Literal(_, span) => {
                        return Err(diagnostic(
                            "E_MATCH_PATTERN",
                            "enum variant values are Int, Float64, Bool, Text or lists of those; bind them to names",
                            span,
                        ))
                    }
                }
            }
            arms.push(MatchArm {
                pattern: MatchPattern::Variant(name, names, name_span),
                body: arm_body,
                span: arm_span,
            });
        }
        return lower_enum_match(out, scrutinee, arms, span, enums, variants, counter);
    }
    for (pattern, _, _) in &rows {
        let name = constructor(pattern);
        if !family.iter().any(|(member, _)| *member == name) {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                format!("`{name}` and `{first}` cannot match the same value"),
                pattern.span(),
            ));
        }
    }
    let mut arms = Vec::new();
    for (member, arity) in family {
        let mut matching = Vec::new();
        let mut arm_span = None;
        for (pattern, arm_body, row_span) in &rows {
            if let Pattern::Constructor(name, parts, _) = pattern {
                if name == member {
                    arm_span.get_or_insert(*row_span);
                    matching.push((parts.first().cloned(), arm_body.clone(), *row_span));
                }
            }
        }
        let Some(arm_span) = arm_span else {
            let missing = if *arity == 1 {
                format!("{member}(_)")
            } else {
                (*member).to_owned()
            };
            return Err(diagnostic(
                "E_MATCH_NONEXHAUSTIVE",
                format!("match does not handle {}", at(&missing)),
                span,
            ));
        };
        if *arity == 0 {
            if let Some((_, _, duplicate)) = matching.get(1) {
                return Err(diagnostic(
                    "E_MATCH_DUPLICATE",
                    format!("two arms match {}", at(member)),
                    *duplicate,
                ));
            }
            arms.push(MatchArm {
                pattern: MatchPattern::None(arm_span),
                body: matching.remove(0).1,
                span: arm_span,
            });
            continue;
        }
        let (binding, binding_span, arm_body) = match matching.as_slice() {
            [(Some(Pattern::Name(name, name_span)), arm_body, _)] if name != "_" => {
                (name.clone(), *name_span, arm_body.clone())
            }
            _ => {
                *counter += 1;
                let temp = format!("%match_part_{counter}");
                let mut inner = Vec::new();
                let sub_rows = matching
                    .into_iter()
                    .map(|(part, arm_body, row_span)| (part.expect("arity 1"), arm_body, row_span))
                    .collect();
                lower_pattern_rows(
                    &mut inner,
                    Expr::Name(temp.clone(), arm_span),
                    sub_rows,
                    arm_span,
                    &context.replace("{}", &format!("{member}({{}})")),
                    enums,
                    variants,
                    counter,
                )?;
                (temp, arm_span, inner)
            }
        };
        arms.push(MatchArm {
            pattern: match *member {
                "Some" => MatchPattern::Some(binding, binding_span),
                "Ok" => MatchPattern::Ok(binding, binding_span),
                _ => MatchPattern::Err(binding, binding_span),
            },
            body: arm_body,
            span: arm_span,
        });
    }
    out.push(Stmt::Match(scrutinee, arms, span));
    Ok(())
}

/// A hidden statement `lower_literal_rows` emits after binding the matched value: its arguments are
/// the value, the type its literal arms have (`Int`, `Text` or `Bool`) and the first literal as
/// written. The compiler checks the value has that type, reporting `E_MATCH_TYPE` if not; it emits
/// no code.
const LITERAL_MATCH_CHECK: &str = "%literal_match_check";

/// Lowers the arms of a match on `Int`, `Text` or `Bool` literals to an `if` / `else` chain on
/// equality, so the rest of the compiler, the VM and the machine-code backend see ordinary
/// comparisons. The arms are tried in order; a name or `_` takes every other value and must come
/// last. Two arms with the same literal, or an arm after the catch-all, are `E_MATCH_DUPLICATE`; an
/// `Int` or `Text` match without a catch-all is `E_MATCH_NONEXHAUSTIVE` naming `_`; a `Bool` match
/// is complete with both `true` and `false`.
fn lower_literal_rows(
    out: &mut Vec<Stmt>,
    scrutinee: Expr,
    rows: Vec<(Pattern, Vec<Stmt>, Span)>,
    span: Span,
    context: &str,
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    let at = |inner: &str| format!("`{}`", context.replace("{}", inner));
    let mut literals: Vec<(PatternLiteral, Span, Vec<Stmt>)> = Vec::new();
    let mut catch_all: Option<(String, Span, Vec<Stmt>)> = None;
    for (pattern, body, row_span) in rows {
        if let Some((_, caught, _)) = &catch_all {
            return Err(diagnostic(
                "E_MATCH_DUPLICATE",
                format!(
                    "this arm can never match: the arm at line {} already takes every other value of {}",
                    caught.line,
                    at("_")
                ),
                row_span,
            ));
        }
        match pattern {
            Pattern::Literal(literal, literal_span) => {
                if let Some((first, _, _)) = literals.first() {
                    if first.kind() != literal.kind() {
                        return Err(diagnostic(
                            "E_MATCH_TYPE",
                            format!(
                                "the arms match a {} (`{}`), but this arm is a {} literal (`{}`)",
                                first.kind(),
                                first.spelled(),
                                literal.kind(),
                                literal.spelled()
                            ),
                            literal_span,
                        ));
                    }
                }
                if literals.iter().any(|(seen, _, _)| *seen == literal) {
                    return Err(diagnostic(
                        "E_MATCH_DUPLICATE",
                        format!("two arms match {} at {}", literal.spelled(), at("_")),
                        literal_span,
                    ));
                }
                literals.push((literal, literal_span, body));
            }
            Pattern::Name(name, name_span) => catch_all = Some((name, name_span, body)),
            Pattern::Constructor(name, parts, name_span)
                if parts.is_empty()
                    && !variants.contains_key(&name)
                    && !matches!(name.as_str(), "None" | "Some" | "Ok" | "Err") =>
            {
                catch_all = Some((name, name_span, body))
            }
            Pattern::Constructor(name, _, name_span) => {
                return Err(diagnostic(
                    "E_MATCH_PATTERN",
                    format!(
                        "`{name}` and the literal `{}` cannot match the same value",
                        literals[0].0.spelled()
                    ),
                    name_span,
                ))
            }
        }
    }
    let kind = literals[0].0.kind();
    let is_bool = kind == "Bool";
    let has = |wanted: bool| {
        literals
            .iter()
            .any(|(literal, _, _)| *literal == PatternLiteral::Bool(wanted))
    };
    if is_bool && has(true) && has(false) {
        if let Some((_, caught, _)) = &catch_all {
            return Err(diagnostic(
                "E_MATCH_DUPLICATE",
                format!(
                    "this arm can never match: `true` and `false` are both handled at {}",
                    at("_")
                ),
                *caught,
            ));
        }
    }
    if catch_all.is_none() {
        if is_bool && !(has(true) && has(false)) {
            let missing = if has(true) { "false" } else { "true" };
            return Err(diagnostic(
                "E_MATCH_NONEXHAUSTIVE",
                format!(
                    "match does not handle {}: add a `{missing}` arm or a `_` arm",
                    at(missing)
                ),
                span,
            ));
        }
        if !is_bool {
            return Err(diagnostic(
                "E_MATCH_NONEXHAUSTIVE",
                format!(
                    "match does not handle {}: a match on {kind} literals needs a `_` arm for the other values",
                    at("_")
                ),
                span,
            ));
        }
    }
    *counter += 1;
    // `%` cannot start a name in source, so the program cannot read this temporary.
    let temp = format!("%match_literal_{counter}");
    let first_span = literals[0].1;
    out.push(Stmt::Let(temp.clone(), false, None, scrutinee, span));
    out.push(Stmt::Expr(
        Expr::Call(
            LITERAL_MATCH_CHECK.to_owned(),
            vec![
                Expr::Name(temp.clone(), first_span),
                Expr::Text(kind.to_owned(), first_span),
                Expr::Text(literals[0].0.spelled(), first_span),
            ],
            Vec::new(),
            span,
        ),
        span,
    ));
    let catch_block = catch_all.map(|(name, name_span, body)| {
        let mut block = Vec::new();
        if name != "_" {
            block.push(Stmt::Let(
                name,
                false,
                None,
                Expr::Name(temp.clone(), name_span),
                name_span,
            ));
        }
        block.extend(body);
        block
    });
    if is_bool {
        let mut yes = None;
        let mut no = None;
        for (literal, _, body) in literals {
            match literal {
                PatternLiteral::Bool(true) => yes = Some(body),
                _ => no = Some(body),
            }
        }
        let yes = yes
            .or_else(|| catch_block.clone())
            .expect("a Bool arm is complete");
        let no = no.or(catch_block).expect("a Bool arm is complete");
        out.push(Stmt::If(Expr::Name(temp, first_span), yes, no, span));
        return Ok(());
    }
    let mut chain = catch_block.expect("checked above");
    for (literal, literal_span, body) in literals.into_iter().rev() {
        let value = match literal {
            PatternLiteral::Int(value) => Expr::Int(value, literal_span),
            PatternLiteral::Text(value) => Expr::Text(value, literal_span),
            PatternLiteral::Bool(_) => unreachable!("handled above"),
        };
        chain = vec![Stmt::If(
            Expr::Binary(
                "==".to_owned(),
                Box::new(Expr::Name(temp.clone(), literal_span)),
                Box::new(value),
                literal_span,
            ),
            body,
            chain,
            literal_span,
        )];
    }
    out.extend(chain);
    Ok(())
}

/// A hidden statement `lower_enum_match` emits after binding the matched value: its arguments are
/// the value, the enum the arms name, the first arm's variant and the missing-variant message (empty
/// when every variant is handled). The compiler checks the value is that enum, reporting
/// `E_MATCH_TYPE` if not, and then reports a missing variant; it emits no code.
const ENUM_MATCH_CHECK: &str = "%enum_match_check";

fn lower_enum_match(
    out: &mut Vec<Stmt>,
    value: Expr,
    arms: Vec<MatchArm>,
    span: Span,
    enums: &[EnumAst],
    variants: &HashMap<String, (usize, usize)>,
    counter: &mut usize,
) -> Result<(), Diagnostic> {
    let mut arms = arms;
    let is_catch_all = |arm: &MatchArm| matches!(&arm.pattern, MatchPattern::Variant(name, bindings, _) if name == "_" && bindings.is_empty());
    let catch_all = match arms.iter().position(is_catch_all) {
        Some(position) if position + 1 < arms.len() => {
            return Err(diagnostic(
                "E_MATCH_DUPLICATE",
                "this arm can never match: the `_` arm before it takes every other value",
                arms[position + 1].span,
            ));
        }
        Some(0) => {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                "`_` takes the variants the other arms leave; name at least one variant before it",
                arms[0].span,
            ));
        }
        Some(_) => arms.pop(),
        None => None,
    };
    let mut enum_index = None;
    let mut covered: Vec<Option<usize>> = Vec::new();
    for (arm_index, arm) in arms.iter().enumerate() {
        let MatchPattern::Variant(name, _, arm_span) = &arm.pattern else {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                "a match on an enum uses only that enum's variants",
                arm.span,
            ));
        };
        let Some(&(owner, variant_index)) = variants.get(name.as_str()) else {
            return Err(diagnostic(
                "E_MATCH_PATTERN",
                format!("`{name}` is not a variant of any enum; expected Some(name), None, Ok(name), Err(name) or an enum variant"),
                *arm_span,
            ));
        };
        match enum_index {
            None => {
                enum_index = Some(owner);
                covered = vec![None; enums[owner].variants.len()];
            }
            Some(existing) if existing != owner => {
                return Err(diagnostic(
                    "E_MATCH_PATTERN",
                    format!(
                        "`{name}` belongs to enum `{}`, but this match is on `{}`",
                        enums[owner].name, enums[existing].name
                    ),
                    *arm_span,
                ));
            }
            _ => {}
        }
        if covered[variant_index].is_some() {
            return Err(diagnostic(
                "E_MATCH_DUPLICATE",
                format!("variant `{name}` is matched more than once"),
                *arm_span,
            ));
        }
        covered[variant_index] = Some(arm_index);
    }
    let owner = enum_index.expect("at least one arm");
    let declared = &enums[owner];
    let missing: Vec<&str> = declared
        .variants
        .iter()
        .zip(&covered)
        .filter(|(_, arm)| arm.is_none())
        .map(|(variant, _)| variant.name.as_str())
        .collect();
    if let (Some(arm), true) = (&catch_all, missing.is_empty()) {
        note_redundant_catch_all(arm.span, &declared.name);
    }
    let missing = if missing.is_empty() || catch_all.is_some() {
        String::new()
    } else {
        format!(
            "match on `{}` does not handle {}",
            declared.name,
            missing
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let MatchPattern::Variant(first_variant, _, first_span) = &arms[0].pattern else {
        unreachable!("checked above")
    };
    let (first_variant, first_span) = (first_variant.clone(), *first_span);
    *counter += 1;
    // `%` cannot start a name in source, so the program cannot read this temporary.
    let temp = format!("%enum_match_{counter}");
    out.push(Stmt::Let(temp.clone(), false, None, value, span));
    // Desugaring runs before types are known, so the value's type, and then a missing variant,
    // are checked when this is compiled: see `ENUM_MATCH_CHECK`.
    out.push(Stmt::Expr(
        Expr::Call(
            ENUM_MATCH_CHECK.to_owned(),
            vec![
                Expr::Name(temp.clone(), first_span),
                Expr::Text(declared.name.clone(), first_span),
                Expr::Text(first_variant, first_span),
                Expr::Text(missing, span),
            ],
            Vec::new(),
            span,
        ),
        span,
    ));
    // Build the arms into a nested if / else chain, last arm as the final else.
    let mut chain: Option<Vec<Stmt>> = catch_all.map(|arm| arm.body);
    for arm in arms.into_iter().rev() {
        let MatchPattern::Variant(name, bindings, arm_span) = arm.pattern else {
            unreachable!("checked above")
        };
        let (_, variant_index) = variants[name.as_str()];
        let variant = &declared.variants[variant_index];
        if bindings.len() != variant.fields.len() {
            return Err(diagnostic(
                "E_ENUM_ARITY",
                format!(
                    "variant `{name}` has {} value(s); the pattern binds {}",
                    variant.fields.len(),
                    bindings.len()
                ),
                arm_span,
            ));
        }
        let mut block = Vec::new();
        for ((binding, binding_span), (field, _, _)) in bindings.iter().zip(&variant.fields) {
            if binding == "_" {
                continue;
            }
            block.push(Stmt::Let(
                binding.clone(),
                false,
                None,
                Expr::Field(
                    Box::new(Expr::Name(temp.clone(), *binding_span)),
                    format!("{name}_{field}"),
                    *binding_span,
                ),
                *binding_span,
            ));
        }
        block.extend(arm.body);
        chain = Some(match chain {
            None => block,
            Some(rest) => vec![Stmt::If(
                Expr::Binary(
                    "==".to_owned(),
                    Box::new(Expr::Field(
                        Box::new(Expr::Name(temp.clone(), arm_span)),
                        "tag".to_owned(),
                        arm_span,
                    )),
                    Box::new(Expr::Int(BigInt::from_i64(variant_index as i64), arm_span)),
                    arm_span,
                ),
                block,
                rest,
                arm_span,
            )],
        });
    }
    out.extend(chain.expect("at least one arm"));
    Ok(())
}

/// A `_` arm on an enum match whose other arms already name every variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedundantCatchAll {
    pub span: Span,
    pub enum_name: String,
}

thread_local! {
    static REDUNDANT_CATCH_ALLS: std::cell::RefCell<Vec<RedundantCatchAll>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The most this thread keeps between calls of [`take_redundant_catch_alls`].
const REDUNDANT_CATCH_ALL_LIMIT: usize = 256;

fn note_redundant_catch_all(span: Span, enum_name: &str) {
    REDUNDANT_CATCH_ALLS.with(|noted| {
        let mut noted = noted.borrow_mut();
        if noted.len() < REDUNDANT_CATCH_ALL_LIMIT {
            noted.push(RedundantCatchAll {
                span,
                enum_name: enum_name.to_owned(),
            });
        }
    });
}

/// The redundant `_` arms found by the compilations on this thread since the last call. A warning,
/// not an error: `guion lint` reports the ones in the file it lints.
pub fn take_redundant_catch_alls() -> Vec<RedundantCatchAll> {
    REDUNDANT_CATCH_ALLS.with(|noted| std::mem::take(&mut *noted.borrow_mut()))
}

/// The dotted path an expression of names and field reads spells (`a`, `a.b`), if it is one.
fn dotted_path(expression: &Expr) -> Option<String> {
    match expression {
        Expr::Name(name, _) => Some(name.clone()),
        Expr::Field(inner, field, _) => Some(format!("{}.{field}", dotted_path(inner)?)),
        _ => None,
    }
}

/// Whether `expression` might read the variable or field at `path` (the variable itself, or any
/// field path that starts with it or is a prefix of it). Unknown shapes say yes.
fn expression_reads_path(expression: &Expr, path: &str) -> bool {
    let overlaps = |other: &str| {
        other == path
            || other.starts_with(&format!("{path}."))
            || path.starts_with(&format!("{other}."))
    };
    if let Some(spelled) = dotted_path(expression) {
        return overlaps(&spelled);
    }
    match expression {
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => false,
        Expr::Unary(_, inner, _) | Expr::Try(inner, _) => expression_reads_path(inner, path),
        Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
            expression_reads_path(left, path) || expression_reads_path(right, path)
        }
        Expr::GenericCall(_, _, arguments, keywords, _) => {
            arguments
                .iter()
                .any(|argument| expression_reads_path(argument, path))
                || keywords
                    .iter()
                    .any(|(_, value, _)| expression_reads_path(value, path))
        }
        Expr::Lambda(..) => true,
        Expr::Call(_, arguments, keywords, _) => {
            arguments
                .iter()
                .any(|argument| expression_reads_path(argument, path))
                || keywords
                    .iter()
                    .any(|(_, value, _)| expression_reads_path(value, path))
        }
        Expr::List(items, _) => items.iter().any(|item| expression_reads_path(item, path)),
        Expr::Map(pairs, _) => pairs.iter().any(|(key, value)| {
            expression_reads_path(key, path) || expression_reads_path(value, path)
        }),
        Expr::Field(inner, _, _) => expression_reads_path(inner, path),
        Expr::Interpolated(parts, _) => parts.iter().any(|part| match part {
            FormatPart::Literal(_) => false,
            FormatPart::Hole(inner) => expression_reads_path(inner, path),
        }),
        Expr::Name(..) => true,
    }
}

#[derive(Clone)]
struct Local {
    slot: usize,
    ty: Type,
    mutable: bool,
    /// For a record variable the program assigns fields of: the record's index. Its fields then
    /// live in hidden locals named `name.field`, and the whole record is built from them where
    /// the program uses it as a value.
    split: Option<usize>,
}
type ExternalSignature = (usize, Vec<(String, Type)>, Type, ExternalKind);

#[derive(Clone, Debug)]
struct PendingInstance {
    key: String,
    symbol: String,
    types: Vec<Type>,
    /// A lifted lambda: the hidden function, instead of an instance of a generic one.
    lambda: Option<FunctionAst>,
}

/// Names a block mentions, and the names it binds itself (`let`, `for`, match bindings).
fn mentioned_in_block(body: &[Stmt], out: &mut Vec<String>, bound: &mut Vec<String>) {
    for statement in body {
        match statement {
            Stmt::Let(name, _, _, value, _) => {
                mentioned_names(value, out);
                bound.push(name.clone());
            }
            Stmt::Set(target, value, _) => {
                let root = target.split('.').next().unwrap_or(target).to_owned();
                if !out.contains(&root) {
                    out.push(root);
                }
                mentioned_names(value, out);
            }
            Stmt::Return(Some(value), _) | Stmt::Expr(value, _) => mentioned_names(value, out),
            Stmt::Return(None, _) => {}
            Stmt::If(condition, yes, no, _) => {
                mentioned_names(condition, out);
                mentioned_in_block(yes, out, bound);
                mentioned_in_block(no, out, bound);
            }
            Stmt::While(condition, inner, _) => {
                mentioned_names(condition, out);
                mentioned_in_block(inner, out, bound);
            }
            Stmt::Together(inner, _) => mentioned_in_block(inner, out, bound),
            Stmt::For(name, iterable, inner, _) => {
                mentioned_names(iterable, out);
                bound.push(name.clone());
                mentioned_in_block(inner, out, bound);
            }
            Stmt::Match(value, arms, _) => {
                mentioned_names(value, out);
                for arm in arms {
                    match &arm.pattern {
                        MatchPattern::Some(name, _)
                        | MatchPattern::Ok(name, _)
                        | MatchPattern::Err(name, _) => bound.push(name.clone()),
                        MatchPattern::Variant(_, names, _) => {
                            bound.extend(names.iter().map(|(name, _)| name.clone()))
                        }
                        MatchPattern::Nested(tree) => {
                            fn names(pattern: &Pattern, bound: &mut Vec<String>) {
                                match pattern {
                                    Pattern::Name(name, _) => bound.push(name.clone()),
                                    Pattern::Constructor(_, parts, _) => {
                                        parts.iter().for_each(|part| names(part, bound))
                                    }
                                    Pattern::Literal(..) => {}
                                }
                            }
                            names(tree, bound);
                        }
                        MatchPattern::None(_) => {}
                    }
                    mentioned_in_block(&arm.body, out, bound);
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
}

/// Names a lambda body mentions, in first-use order; the caller keeps the ones that are
/// variables of the enclosing function.
fn mentioned_names(expression: &Expr, out: &mut Vec<String>) {
    let add = |name: &str, out: &mut Vec<String>| {
        if !out.iter().any(|seen| seen == name) {
            out.push(name.to_owned());
        }
    };
    match expression {
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => {}
        Expr::Name(name, _) => add(name, out),
        Expr::Unary(_, inner, _) | Expr::Try(inner, _) | Expr::Field(inner, _, _) => {
            mentioned_names(inner, out)
        }
        Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
            mentioned_names(left, out);
            mentioned_names(right, out);
        }
        Expr::Call(name, args, keywords, _) => {
            add(name, out);
            for arg in args {
                mentioned_names(arg, out);
            }
            for (_, value, _) in keywords {
                mentioned_names(value, out);
            }
        }
        Expr::GenericCall(_, _, args, keywords, _) => {
            for arg in args {
                mentioned_names(arg, out);
            }
            for (_, value, _) in keywords {
                mentioned_names(value, out);
            }
        }
        Expr::List(items, _) => {
            for item in items {
                mentioned_names(item, out);
            }
        }
        Expr::Map(pairs, _) => {
            for (key, value) in pairs {
                mentioned_names(key, out);
                mentioned_names(value, out);
            }
        }
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let FormatPart::Hole(inner) = part {
                    mentioned_names(inner, out);
                }
            }
        }
        Expr::Lambda(params, _, body, _, _) => {
            let mut inner = Vec::new();
            let mut bound: Vec<String> = params.iter().map(|(name, _, _)| name.clone()).collect();
            mentioned_in_block(body, &mut inner, &mut bound);
            for name in inner {
                if !bound.contains(&name) {
                    add(&name, out);
                }
            }
        }
    }
}

/// The arguments of a record constructor in field order. Positional arguments fill the first
/// fields; `field=value` arguments fill the rest by name, in any order. Values are evaluated in
/// field order, not in the order written.
fn order_record_arguments<'a>(
    name: &str,
    fields: &[&str],
    args: &'a [Expr],
    keywords: &'a [(String, Expr, Span)],
    span: Span,
) -> Result<Vec<&'a Expr>, Diagnostic> {
    // The standard library's own error record, which has a helper for the two fields most
    // programs have to give.
    let help = if name == "StdError" && fields == ["code", "message", "path", "line", "column"] {
        "\nhelp: `std_error(code, message)` makes one from a code and a message; it needs `import \"std:types\"`"
    } else {
        ""
    };
    if keywords.is_empty() {
        if args.len() != fields.len() {
            return Err(diagnostic(
                "E_CALL_ARITY",
                format!(
                    "record `{name}` expects {} fields, got {}{help}",
                    fields.len(),
                    args.len()
                ),
                span,
            ));
        }
        return Ok(args.iter().collect());
    }
    if args.len() > fields.len() {
        return Err(diagnostic(
            "E_CALL_ARITY",
            format!(
                "record `{name}` has {} fields, got {} positional arguments{help}",
                fields.len(),
                args.len()
            ),
            span,
        ));
    }
    let mut slots: Vec<Option<&Expr>> = vec![None; fields.len()];
    for (slot, argument) in slots.iter_mut().zip(args) {
        *slot = Some(argument);
    }
    for (keyword, value, keyword_span) in keywords {
        let Some(position) = fields.iter().position(|field| field == keyword) else {
            return Err(diagnostic(
                "E_CALL_KEYWORD",
                format!(
                    "record `{name}` has no field `{keyword}`; its fields are {}",
                    fields.join(", ")
                ),
                *keyword_span,
            ));
        };
        if slots[position].is_some() {
            return Err(diagnostic(
                "E_CALL_KEYWORD",
                format!("field `{keyword}` of `{name}` is given twice"),
                *keyword_span,
            ));
        }
        slots[position] = Some(value);
    }
    let missing: Vec<&str> = fields
        .iter()
        .zip(&slots)
        .filter(|(_, slot)| slot.is_none())
        .map(|(field, _)| *field)
        .collect();
    if !missing.is_empty() {
        return Err(diagnostic(
            "E_CALL_ARITY",
            format!("record `{name}` is missing {}", missing.join(", ")),
            span,
        ));
    }
    Ok(slots.into_iter().flatten().collect())
}

/// The arguments given to a call of `function`, in the order written, each with the position of
/// the parameter it fills: positional ones first, then `name=value` ones. Every parameter left
/// out must have a default.
fn plan_arguments<'a>(
    name: &str,
    function: &FunctionAst,
    args: &'a [Expr],
    keywords: &'a [(String, Expr, Span)],
    span: Span,
) -> Result<Vec<(usize, &'a Expr)>, Diagnostic> {
    let params = &function.params;
    if args.len() > params.len() {
        return Err(diagnostic(
            "E_CALL_ARITY",
            format!(
                "function `{name}` expects {}{} arguments, got {}",
                if function.defaults.is_empty() {
                    ""
                } else {
                    "at most "
                },
                params.len(),
                args.len()
            ),
            span,
        ));
    }
    let mut given: Vec<(usize, &Expr)> = args.iter().enumerate().collect();
    for (keyword, value, keyword_span) in keywords {
        let Some(position) = params
            .iter()
            .position(|(parameter, _, _)| parameter == keyword)
        else {
            let names: Vec<&str> = params.iter().map(|(name, _, _)| name.as_str()).collect();
            return Err(diagnostic(
                "E_CALL_KEYWORD",
                if names.is_empty() {
                    format!("function `{name}` takes no arguments")
                } else {
                    format!(
                        "function `{name}` has no parameter `{keyword}`; its parameters are {}",
                        names.join(", ")
                    )
                },
                *keyword_span,
            ));
        };
        if given.iter().any(|(filled, _)| *filled == position) {
            return Err(diagnostic(
                "E_CALL_KEYWORD",
                format!("argument `{keyword}` to `{name}` is given twice"),
                *keyword_span,
            ));
        }
        given.push((position, value));
    }
    let missing: Vec<String> = params
        .iter()
        .enumerate()
        .filter(|(position, _)| {
            !given.iter().any(|(filled, _)| filled == position)
                && function.defaults.get(*position).is_none_or(Option::is_none)
        })
        .map(|(_, (parameter, _, _))| format!("`{parameter}`"))
        .collect();
    if !missing.is_empty() {
        return Err(diagnostic(
            "E_CALL_ARITY",
            if keywords.is_empty() && function.defaults.is_empty() {
                format!(
                    "function `{name}` expects {} arguments, got {}",
                    params.len(),
                    args.len()
                )
            } else {
                format!(
                    "function `{name}` is missing an argument for {}",
                    missing.join(", ")
                )
            },
            span,
        ));
    }
    Ok(given)
}

/// Whether the arguments, as written, fill the first parameters in order, so that each value can
/// stay on the stack where it is made.
fn arguments_in_place(given: &[(usize, &Expr)]) -> bool {
    given
        .iter()
        .enumerate()
        .all(|(written, (position, _))| written == *position)
}

fn substitute_type(ty: &Type, bindings: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Record(name) => bindings.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Type::List(item) => Type::List(Box::new(substitute_type(item, bindings))),
        Type::Map(item) => Type::Map(Box::new(substitute_type(item, bindings))),
        Type::IntMap(item) => Type::IntMap(Box::new(substitute_type(item, bindings))),
        Type::RecordApp(name, arguments) => Type::RecordApp(
            name.clone(),
            arguments
                .iter()
                .map(|argument| substitute_type(argument, bindings))
                .collect(),
        ),
        Type::Option(item) => Type::Option(Box::new(substitute_type(item, bindings))),
        Type::Result(ok, err) => Type::Result(
            Box::new(substitute_type(ok, bindings)),
            Box::new(substitute_type(err, bindings)),
        ),
        Type::Fn(parameters, result) => Type::Fn(
            parameters
                .iter()
                .map(|parameter| substitute_type(parameter, bindings))
                .collect(),
            Box::new(substitute_type(result, bindings)),
        ),
        _ => ty.clone(),
    }
}

/// Puts the types of one instance in place of the type parameters, wherever a generic body
/// writes a type: annotations, the types of a function written in place, and type arguments.
fn substitute_block(body: &mut [Stmt], bindings: &HashMap<String, Type>) {
    for statement in body {
        match statement {
            Stmt::Let(_, _, annotation, value, _) => {
                if let Some(annotation) = annotation {
                    *annotation = substitute_type(annotation, bindings);
                }
                substitute_expr(value, bindings);
            }
            Stmt::Set(_, value, _) | Stmt::Return(Some(value), _) | Stmt::Expr(value, _) => {
                substitute_expr(value, bindings)
            }
            Stmt::Return(None, _) => {}
            Stmt::If(condition, yes, no, _) => {
                substitute_expr(condition, bindings);
                substitute_block(yes, bindings);
                substitute_block(no, bindings);
            }
            Stmt::While(value, inner, _) | Stmt::For(_, value, inner, _) => {
                substitute_expr(value, bindings);
                substitute_block(inner, bindings);
            }
            Stmt::Together(inner, _) => substitute_block(inner, bindings),
            Stmt::Match(value, arms, _) => {
                substitute_expr(value, bindings);
                for arm in arms {
                    substitute_block(&mut arm.body, bindings);
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
        }
    }
}

fn substitute_expr(expression: &mut Expr, bindings: &HashMap<String, Type>) {
    match expression {
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) | Expr::Name(..) => {}
        Expr::Unary(_, inner, _) | Expr::Try(inner, _) | Expr::Field(inner, _, _) => {
            substitute_expr(inner, bindings)
        }
        Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
            substitute_expr(left, bindings);
            substitute_expr(right, bindings);
        }
        Expr::Call(_, args, keywords, _) => {
            for arg in args {
                substitute_expr(arg, bindings);
            }
            for (_, value, _) in keywords {
                substitute_expr(value, bindings);
            }
        }
        Expr::GenericCall(_, types, args, keywords, _) => {
            for ty in types {
                *ty = substitute_type(ty, bindings);
            }
            for arg in args {
                substitute_expr(arg, bindings);
            }
            for (_, value, _) in keywords {
                substitute_expr(value, bindings);
            }
        }
        Expr::List(items, _) => {
            for item in items {
                substitute_expr(item, bindings);
            }
        }
        Expr::Map(pairs, _) => {
            for (key, value) in pairs {
                substitute_expr(key, bindings);
                substitute_expr(value, bindings);
            }
        }
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let FormatPart::Hole(inner) = part {
                    substitute_expr(inner, bindings);
                }
            }
        }
        Expr::Lambda(params, result, body, _, _) => {
            for (_, ty, _) in params {
                *ty = substitute_type(ty, bindings);
            }
            *result = substitute_type(result, bindings);
            substitute_block(body, bindings);
        }
    }
}

/// Binds the type parameters in `pattern` to the parts of `actual` they line up with.
fn unify_type(
    pattern: &Type,
    actual: &Type,
    parameters: &[String],
    bindings: &mut HashMap<String, Type>,
    apps: &HashMap<String, (String, Vec<Type>)>,
) -> bool {
    match (pattern, actual) {
        (Type::RecordApp(base, pattern_arguments), Type::Record(instance)) => {
            match apps.get(instance) {
                Some((actual_base, actual_arguments))
                    if actual_base == base && actual_arguments.len() == pattern_arguments.len() =>
                {
                    pattern_arguments
                        .iter()
                        .zip(actual_arguments)
                        .all(|(left, right)| unify_type(left, right, parameters, bindings, apps))
                }
                _ => false,
            }
        }
        (Type::Record(name), _) if parameters.contains(name) => match bindings.get(name) {
            Some(bound) => bound == actual,
            None => {
                bindings.insert(name.clone(), actual.clone());
                true
            }
        },
        (Type::List(left), Type::List(right))
        | (Type::Map(left), Type::Map(right))
        | (Type::IntMap(left), Type::IntMap(right))
        | (Type::Option(left), Type::Option(right)) => {
            unify_type(left, right, parameters, bindings, apps)
        }
        (Type::Result(left_ok, left_err), Type::Result(right_ok, right_err)) => {
            unify_type(left_ok, right_ok, parameters, bindings, apps)
                && unify_type(left_err, right_err, parameters, bindings, apps)
        }
        (Type::Fn(left, left_result), Type::Fn(right, right_result)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(l, r)| unify_type(l, r, parameters, bindings, apps))
                && unify_type(left_result, right_result, parameters, bindings, apps)
        }
        _ => pattern == actual,
    }
}

/// How a type reads in the name of a generic record's instance: `Pair<Int, List[Text]>`.
fn type_label(ty: &Type) -> String {
    match ty {
        Type::Int => "Int".into(),
        Type::Float64 => "Float64".into(),
        Type::Bool => "Bool".into(),
        Type::Text => "Text".into(),
        Type::Bytes => "Bytes".into(),
        Type::Unit => "Unit".into(),
        Type::Json => "Json".into(),
        Type::JsonError => "JsonError".into(),
        Type::FileError => "FileError".into(),
        Type::HttpError => "HttpError".into(),
        Type::TaskError => "TaskError".into(),
        Type::Task(item) => format!("Task[{}]", type_label(item)),
        Type::Channel(item) => format!("Channel[{}]", type_label(item)),
        Type::Record(name) | Type::NativeResource(name) => name.clone(),
        Type::Array(element) => format!("Array[{}]", element.name()),
        Type::List(item) => format!("List[{}]", type_label(item)),
        Type::Map(item) => format!("Map[Text, {}]", type_label(item)),
        Type::IntMap(item) => format!("Map[Int, {}]", type_label(item)),
        Type::Option(item) => format!("Option[{}]", type_label(item)),
        Type::Result(ok, err) => format!("Result[{}, {}]", type_label(ok), type_label(err)),
        Type::Fn(parameters, result) => format!(
            "fn({}) -> {}",
            parameters
                .iter()
                .map(type_label)
                .collect::<Vec<_>>()
                .join(", "),
            type_label(result)
        ),
        Type::RecordApp(name, arguments) => format!(
            "{name}[{}]",
            arguments
                .iter()
                .map(type_label)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The name of the record a generic record becomes for one set of type arguments.
fn record_instance_name(base: &str, arguments: &[Type]) -> String {
    let labels: Vec<String> = arguments.iter().map(type_label).collect();
    sets::instance_name(base, &labels)
}

/// `RecordApp` replaced by the plain record it names, everywhere in `ty`. The record itself is
/// made by `RecordResolver`; this only spells the name.
fn mangle_applied(ty: &Type) -> Type {
    match ty {
        Type::RecordApp(base, arguments) => {
            let arguments: Vec<Type> = arguments.iter().map(mangle_applied).collect();
            Type::Record(record_instance_name(base, &arguments))
        }
        Type::List(item) => Type::List(Box::new(mangle_applied(item))),
        Type::Map(item) => Type::Map(Box::new(mangle_applied(item))),
        Type::IntMap(item) => Type::IntMap(Box::new(mangle_applied(item))),
        Type::Option(item) => Type::Option(Box::new(mangle_applied(item))),
        Type::Result(ok, err) => {
            Type::Result(Box::new(mangle_applied(ok)), Box::new(mangle_applied(err)))
        }
        Type::Fn(parameters, result) => Type::Fn(
            parameters.iter().map(mangle_applied).collect(),
            Box::new(mangle_applied(result)),
        ),
        other => other.clone(),
    }
}

/// One generic record made concrete for one set of type arguments.
#[derive(Clone, Debug)]
struct RecordInstance {
    base: String,
    arguments: Vec<Type>,
    record: RecordAst,
}

/// Turns every `Pair[Int, Text]` written in a program into the ordinary record `Pair<Int, Text>`,
/// making that record the first time it is needed. A generic record is therefore an ordinary
/// record by the time the artifact is built: there is nothing new to run.
struct RecordResolver<'a> {
    generics: &'a HashMap<String, RecordAst>,
    instances: &'a mut Vec<RecordInstance>,
    error: Option<Diagnostic>,
}

const MAX_RECORD_INSTANCES: usize = 256;

impl RecordResolver<'_> {
    fn fail(&mut self, code: &str, message: String, span: Span) {
        if self.error.is_none() {
            self.error = Some(diagnostic(code, message, span));
        }
    }

    /// Make the instance of `base` for `arguments` (already resolved) if it does not exist.
    fn instantiate(&mut self, base: &str, arguments: &[Type], span: Span) -> String {
        let name = record_instance_name(base, arguments);
        if self
            .instances
            .iter()
            .any(|instance| instance.record.name == name)
        {
            return name;
        }
        let template = match sets::builtin_template(base, arguments) {
            Some(Ok(template)) => template,
            Some(Err((code, message))) => {
                self.fail(code, message, span);
                return name;
            }
            None => match self.generics.get(base) {
                Some(template) => template.clone(),
                None => {
                    self.fail(
                        "E_TYPE_UNKNOWN",
                        format!("`{base}` is not a generic record"),
                        span,
                    );
                    return name;
                }
            },
        };
        if template.type_params.len() != arguments.len() {
            self.fail(
                "E_GENERIC_ARITY",
                format!(
                    "record `{base}` has {} type parameter(s), got {} type argument(s)",
                    template.type_params.len(),
                    arguments.len()
                ),
                span,
            );
            return name;
        }
        if self.instances.len() >= MAX_RECORD_INSTANCES {
            self.fail(
                "E_GENERIC_LIMIT",
                format!("generic records created more than {MAX_RECORD_INSTANCES} instances"),
                span,
            );
            return name;
        }
        let bindings: HashMap<String, Type> = template
            .type_params
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        let mut record = template;
        record.type_params = Vec::new();
        record.name = name.clone();
        // Register the name before resolving the fields, so a record that mentions itself ends.
        self.instances.push(RecordInstance {
            base: base.to_owned(),
            arguments: arguments.to_vec(),
            record: record.clone(),
        });
        let slot = self.instances.len() - 1;
        for (_, ty, field_span) in &mut record.fields {
            let substituted = substitute_type(ty, &bindings);
            *ty = self.ty(&substituted, *field_span);
        }
        self.instances[slot].record = record;
        name
    }

    fn ty(&mut self, ty: &Type, span: Span) -> Type {
        match ty {
            Type::RecordApp(base, arguments) => {
                let arguments: Vec<Type> = arguments.iter().map(|a| self.ty(a, span)).collect();
                Type::Record(self.instantiate(base, &arguments, span))
            }
            Type::Record(name) if self.generics.contains_key(name) => {
                self.fail(
                    "E_GENERIC_ARITY",
                    format!("record `{name}` is generic; write its type arguments, `{name}[...]`"),
                    span,
                );
                ty.clone()
            }
            Type::List(item) => Type::List(Box::new(self.ty(item, span))),
            Type::Map(item) => Type::Map(Box::new(self.ty(item, span))),
            Type::IntMap(item) => Type::IntMap(Box::new(self.ty(item, span))),
            Type::Option(item) => Type::Option(Box::new(self.ty(item, span))),
            Type::Channel(item) => Type::Channel(Box::new(self.ty(item, span))),
            Type::Result(ok, err) => {
                Type::Result(Box::new(self.ty(ok, span)), Box::new(self.ty(err, span)))
            }
            Type::Fn(parameters, result) => Type::Fn(
                parameters.iter().map(|p| self.ty(p, span)).collect(),
                Box::new(self.ty(result, span)),
            ),
            other => other.clone(),
        }
    }

    fn function(&mut self, function: &mut FunctionAst) {
        let span = function.span;
        for (_, ty, param_span) in &mut function.params {
            *ty = self.ty(ty, *param_span);
        }
        function.result = self.ty(&function.result, span);
        self.block(&mut function.body);
    }

    fn block(&mut self, body: &mut [Stmt]) {
        for statement in body {
            match statement {
                Stmt::Let(_, _, annotation, value, span) => {
                    if let Some(annotation) = annotation {
                        *annotation = self.ty(annotation, *span);
                    }
                    self.expr(value);
                }
                Stmt::Set(_, value, _) | Stmt::Return(Some(value), _) | Stmt::Expr(value, _) => {
                    self.expr(value)
                }
                Stmt::Return(None, _) => {}
                Stmt::If(condition, yes, no, _) => {
                    self.expr(condition);
                    self.block(yes);
                    self.block(no);
                }
                Stmt::While(condition, inner, _) => {
                    self.expr(condition);
                    self.block(inner);
                }
                Stmt::Together(inner, _) => self.block(inner),
                Stmt::For(_, values, inner, _) => {
                    self.expr(values);
                    self.block(inner);
                }
                Stmt::Match(scrutinee, arms, _) => {
                    self.expr(scrutinee);
                    for arm in arms {
                        self.block(&mut arm.body);
                    }
                }
                Stmt::Break(_) | Stmt::Continue(_) => {}
            }
        }
    }

    fn expr(&mut self, expression: &mut Expr) {
        match expression {
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) | Expr::Name(..) => {}
            Expr::Unary(_, inner, _) | Expr::Try(inner, _) | Expr::Field(inner, _, _) => {
                self.expr(inner)
            }
            Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Call(_, args, keywords, _) => {
                for arg in args {
                    self.expr(arg);
                }
                for (_, value, _) in keywords {
                    self.expr(value);
                }
            }
            Expr::List(items, _) => {
                for item in items {
                    self.expr(item);
                }
            }
            Expr::Map(pairs, _) => {
                for (key, value) in pairs {
                    self.expr(key);
                    self.expr(value);
                }
            }
            Expr::Interpolated(parts, _) => {
                for part in parts {
                    if let FormatPart::Hole(inner) = part {
                        self.expr(inner);
                    }
                }
            }
            Expr::Lambda(params, result, body, span, _) => {
                for (_, ty, param_span) in params.iter_mut() {
                    *ty = self.ty(ty, *param_span);
                }
                *result = self.ty(result, *span);
                self.block(body);
            }
            Expr::GenericCall(name, types, args, keywords, span) => {
                for arg in args.iter_mut() {
                    self.expr(arg);
                }
                if self.generics.contains_key(name.as_str()) {
                    // `Pair[Int, Text](1, "a")` builds the instance directly.
                    let arguments: Vec<Type> = types.iter().map(|t| self.ty(t, *span)).collect();
                    let instance = self.instantiate(name, &arguments, *span);
                    let args = std::mem::take(args);
                    let keywords = std::mem::take(keywords);
                    *expression = Expr::Call(instance, args, keywords, *span);
                } else {
                    for ty in types.iter_mut() {
                        *ty = self.ty(ty, *span);
                    }
                }
            }
        }
    }
}

fn instance_function(generic: &FunctionAst, types: &[Type]) -> FunctionAst {
    let bindings: HashMap<String, Type> = generic
        .type_params
        .iter()
        .cloned()
        .zip(types.iter().cloned())
        .collect();
    let mut instance = generic.clone();
    instance.type_params = Vec::new();
    instance.public = false;
    instance.name = format!(
        "{}<{}>",
        generic.name,
        types
            .iter()
            .map(|ty| format!("{ty:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (_, ty, _) in &mut instance.params {
        *ty = substitute_type(ty, &bindings);
    }
    instance.result = substitute_type(&instance.result, &bindings);
    substitute_block(&mut instance.body, &bindings);
    instance
}
/// The names in scope. A block notes where it starts with `mark` and undoes what it added with
/// `restore`, so that leaving a block costs what the block did, not what the function holds.
#[derive(Default)]
struct Locals {
    names: HashMap<String, Local>,
    /// What each change replaced, oldest first.
    undo: Vec<(String, Option<Local>)>,
}

impl Locals {
    fn get(&self, name: &str) -> Option<&Local> {
        self.names.get(name)
    }

    fn contains_key(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }

    fn insert(&mut self, name: String, local: Local) -> Option<Local> {
        let previous = self.names.insert(name.clone(), local);
        self.undo.push((name, previous.clone()));
        previous
    }

    fn iter(&self) -> impl Iterator<Item = (&String, &Local)> {
        self.names.iter()
    }

    fn mark(&self) -> usize {
        self.undo.len()
    }

    fn restore(&mut self, mark: usize) {
        while self.undo.len() > mark {
            match self.undo.pop() {
                Some((name, Some(local))) => {
                    self.names.insert(name, local);
                }
                Some((name, None)) => {
                    self.names.remove(&name);
                }
                None => break,
            }
        }
    }
}

impl std::ops::Index<&str> for Locals {
    type Output = Local;

    fn index(&self, name: &str) -> &Local {
        &self.names[name]
    }
}

struct FnCompiler<'a> {
    ast: &'a FunctionAst,
    signatures: &'a HashMap<String, (usize, Vec<Type>, Type)>,
    external_signatures: &'a HashMap<String, ExternalSignature>,
    records: &'a [RecordAst],
    visible_functions: &'a HashMap<String, String>,
    visible_externals: &'a HashMap<String, String>,
    /// The constants this module sees, by name, and those checked so far.
    visible_constants: &'a HashMap<String, String>,
    constants: &'a HashMap<String, Constant>,
    /// What each module sees, for values built where they are declared.
    views: &'a ModuleViews<'a>,
    /// Set while compiling a constant expression to run at compile time.
    folding: bool,
    /// Every function that is not generic, by symbol, for the names and defaults of its
    /// parameters.
    declarations: &'a HashMap<String, &'a FunctionAst>,
    visible_records: &'a HashSet<String>,
    /// Symbols of functions declared in standard-library modules.
    standard_functions: &'a HashSet<String>,
    /// Generic functions by symbol, and the function index of each instance already built.
    generics: &'a HashMap<String, FunctionAst>,
    instance_index: &'a HashMap<String, usize>,
    /// Instances this pass needed that do not exist yet; the driver adds them and recompiles.
    pending_instances: &'a std::cell::RefCell<Vec<PendingInstance>>,
    /// Generic records by name, each instance's base record and type arguments by the instance's
    /// name, and the instances this pass needed that do not exist yet.
    record_generics: &'a HashMap<String, RecordAst>,
    record_apps: &'a HashMap<String, (String, Vec<Type>)>,
    pending_records: &'a std::cell::RefCell<Vec<(String, Vec<Type>)>>,
    locals: Locals,
    next_local: usize,
    code: Vec<Instruction>,
    loops: Vec<LoopFrame>,
    /// Arguments of a builtin call that sit on a serialization boundary, by identity, with the
    /// boundary's name: a type holding a function value may not reach them.
    boundary_args: Vec<(*const Expr, String)>,
    /// The next free local slot at each enclosing `together:` block's start: a local below the
    /// innermost one was declared outside it.
    together_floors: Vec<usize>,
    /// Dotted names (`record`, `record.inner`) that some `set` statement assigns a field of; a
    /// record variable with such a name is split into one hidden local per field.
    split_targets: HashSet<String>,
    /// The type of the value `ON_STACK` stands for.
    on_stack: Option<Type>,
    /// Nested functions that call each other, by the place each is declared: the group, and which
    /// member the declaration is.
    local_groups: HashMap<(usize, usize), (Rc<LocalFnGroup>, usize)>,
}
struct ModuleViews<'a> {
    functions: &'a HashMap<usize, HashMap<String, String>>,
    externals: &'a HashMap<usize, HashMap<String, String>>,
    constants: &'a HashMap<usize, HashMap<String, String>>,
    scopes: &'a HashMap<usize, ModuleScope>,
    record_definitions: Vec<RecordDefinition>,
    /// Default values worked out so far, by function, parameter and type.
    defaults: std::cell::RefCell<HashMap<String, Value>>,
}
/// More than any constant needs: an expression runs no loops.
const CONSTANT_STEPS: u64 = 100_000_000;
/// The most values, and bytes of text, one constant may hold.
const CONSTANT_VALUES: usize = 1_000_000;
const CONSTANT_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// A constant keeps within the collection and text limits, nests no deeper than an artifact
/// holds, and is bounded as a whole: it may hold the same list many times over.
fn constant_size(value: &Value, limits: &VmLimits, span: Span) -> Result<(), Diagnostic> {
    fn walk(value: &Value, depth: usize, values: &mut usize, bytes: &mut usize) -> bool {
        *values = values.saturating_add(1);
        if depth > 60 || *values > CONSTANT_VALUES || *bytes > CONSTANT_TEXT_BYTES {
            return false;
        }
        match value {
            Value::Text(text) => {
                *bytes = bytes.saturating_add(text.len());
                *bytes <= CONSTANT_TEXT_BYTES
            }
            Value::List(items) => items
                .iter()
                .all(|item| walk(item, depth + 1, values, bytes)),
            Value::Float64List(items) => {
                *values = values.saturating_add(items.len());
                *values <= CONSTANT_VALUES
            }
            Value::Map(items) => items.iter().all(|(key, item)| {
                *bytes = bytes.saturating_add(key.len());
                walk(item, depth + 1, values, bytes)
            }),
            Value::Record(_, fields) => fields
                .iter()
                .all(|field| walk(field, depth + 1, values, bytes)),
            Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
                walk(inner, depth + 1, values, bytes)
            }
            _ => true,
        }
    }
    let (mut values, mut bytes) = (0, 0);
    if !walk(value, 0, &mut values, &mut bytes) {
        return Err(diagnostic(
            "E_CONST_SIZE",
            format!("this constant is too large: it may hold at most {CONSTANT_VALUES} values and {CONSTANT_TEXT_BYTES} bytes of text, nested at most 60 deep"),
            span,
        ));
    }
    let extent = guion_model::Constant::new(Type::Unit, value.clone()).extent;
    if extent.collection_items > limits.max_collection_items {
        return Err(diagnostic(
            "R_COLLECTION_LIMIT",
            format!(
                "a list or map in a constant has {} items; the limit is {}",
                extent.collection_items, limits.max_collection_items
            ),
            span,
        ));
    }
    Ok(())
}

/// The form an artifact's reader builds, so that a program runs alike before and after it is
/// written: lists of Float64 packed, and no spare room in any list.
fn shared_form(value: &Value) -> Value {
    match value {
        Value::List(items) => Value::from_list_items(items.iter().map(shared_form).collect()),
        Value::Float64List(items) => {
            Value::Float64List(Shared::new(items.iter().copied().collect()))
        }
        Value::Map(items) => {
            let mut map = TextMap::new();
            for (key, item) in items.iter() {
                map.insert(key.clone(), shared_form(item));
            }
            Value::Map(Shared::new(map))
        }
        Value::Record(name, fields) => Value::Record(
            name.clone(),
            Shared::new(fields.iter().map(shared_form).collect()),
        ),
        Value::OptionSome(inner) => Value::OptionSome(Box::new(shared_form(inner))),
        Value::ResultOk(inner) => Value::ResultOk(Box::new(shared_form(inner))),
        Value::ResultErr(inner) => Value::ResultErr(Box::new(shared_form(inner))),
        other => other.clone(),
    }
}

fn default_type_error(parameter: &str, actual: &Type, expected: &Type, span: Span) -> Diagnostic {
    diagnostic(
        "E_TYPE_ARGUMENT",
        format!(
            "default value of `{parameter}` has type {}, but the parameter is {}",
            type_label(actual),
            type_label(expected)
        ),
        span,
    )
}

/// Jumps emitted by `break` and `continue` inside one loop, patched when the loop ends.
#[derive(Default)]
struct LoopFrame {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    /// How many `together:` blocks enclosed the loop; leaving one with `break` or `continue` is
    /// refused.
    together_depth: usize,
}
impl<'a> FnCompiler<'a> {
    fn emit(&mut self, op: Op, span: Span) -> usize {
        let i = self.code.len();
        self.code.push(Instruction { op, span });
        i
    }
    /// Refuses a private field of a record declared in another module.
    fn check_private_field(
        &self,
        record_name: &str,
        field_name: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if guion_model::is_set_name(record_name) {
            return Err(diagnostic(
                "E_FIELD_UNKNOWN",
                format!("a {record_name} has no fields"),
                span,
            ));
        }
        if guion_model::is_tuple_name(record_name) {
            return Err(diagnostic(
                "E_FIELD_UNKNOWN",
                "a tuple has no fields; take it apart with `let a, b = ...`",
                span,
            ));
        }
        if let Some(record) = self
            .records
            .iter()
            .find(|record| record.name == record_name)
        {
            if record.module_id != self.ast.module_id
                && record
                    .private_fields
                    .iter()
                    .any(|field| field == field_name)
            {
                return Err(diagnostic(
                    "E_FIELD_PRIVATE",
                    format!("field `{field_name}` of `{record_name}` is private to the module that declares it"),
                    span,
                ));
            }
        }
        Ok(())
    }
    fn record_index_of(&self, record_name: &str) -> Option<usize> {
        self.records
            .iter()
            .position(|record| record.name == record_name)
    }
    /// Spreads the record held in local `whole_slot` over the hidden field locals of `name`,
    /// creating them on first use, and recurses into field records that are assigned too.
    fn split_record(&mut self, name: &str, record_index: usize, whole_slot: usize, span: Span) {
        let fields = self.records[record_index].fields.clone();
        for (field_index, (field_name, field_type, _)) in fields.iter().enumerate() {
            let hidden = format!("{name}.{field_name}");
            let field_slot = match self.locals.get(&hidden) {
                Some(existing) => existing.slot,
                None => {
                    let slot = self.next_local;
                    self.next_local += 1;
                    slot
                }
            };
            self.emit(Op::Load(whole_slot), span);
            self.emit(Op::GetField(record_index, field_index), span);
            self.emit(Op::Store(field_slot), span);
            let nested = match field_type {
                Type::Record(inner) if self.split_targets.contains(&hidden) => {
                    self.record_index_of(inner)
                }
                _ => None,
            };
            self.locals.insert(
                hidden.clone(),
                Local {
                    slot: field_slot,
                    ty: field_type.clone(),
                    mutable: true,
                    split: nested,
                },
            );
            if let Some(inner_index) = nested {
                self.split_record(&hidden, inner_index, field_slot, span);
                self.clear_local(field_slot, span);
            }
        }
    }
    /// Drops the value a local holds so a list inside it is no longer shared with the hidden
    /// field locals that took it over.
    fn clear_local(&mut self, slot: usize, span: Span) {
        self.emit(Op::Const(Value::Unit), span);
        self.emit(Op::Store(slot), span);
    }
    /// Pushes the record variable `name` as a value, built from its hidden field locals.
    fn materialize_record(&mut self, name: &str, record_index: usize, span: Span) {
        let fields = self.records[record_index].fields.clone();
        for (field_name, _, _) in &fields {
            let hidden = format!("{name}.{field_name}");
            let local = self
                .locals
                .get(&hidden)
                .cloned()
                .expect("hidden field local");
            match local.split {
                Some(inner) => self.materialize_record(&hidden, inner, span),
                None => {
                    self.emit(Op::Load(local.slot), span);
                }
            }
        }
        self.emit(Op::MakeRecord(record_index, fields.len()), span);
    }
    /// `set name = value` for a record variable that is split into field locals. A record
    /// constructor is assigned field by field, so `Bag(list_push(b.items, x), ...)` appends in
    /// place; any other value is spread over the field locals.
    fn assign_split_record(
        &mut self,
        name: &str,
        record_index: usize,
        value: &Expr,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let record = self.records[record_index].clone();
        if let Expr::Call(constructor, args, keywords, _) = value {
            if *constructor == record.name
                && keywords.is_empty()
                && args.len() == record.fields.len()
            {
                // An argument `list_push(name.field, x)` for its own field is applied in place
                // when no other argument reads that field or the whole record.
                let in_place = |index: usize, argument: &Expr| -> Option<Expr> {
                    let (field_name, _, _) = &record.fields[index];
                    let hidden = format!("{name}.{field_name}");
                    let Expr::Call(call, call_args, call_keywords, _) = argument else {
                        return None;
                    };
                    if call != "list_push"
                        || !call_keywords.is_empty()
                        || call_args.len() != 2
                        || dotted_path(&call_args[0]).as_deref() != Some(hidden.as_str())
                        || expression_reads_path(&call_args[1], &hidden)
                        || args.iter().enumerate().any(|(other, other_argument)| {
                            other != index && expression_reads_path(other_argument, &hidden)
                        })
                    {
                        return None;
                    }
                    Some(call_args[1].clone())
                };
                let mut pending = Vec::new();
                for (index, (argument, (_, expected, _))) in
                    args.iter().zip(&record.fields).enumerate()
                {
                    let (field_name, _, _) = &record.fields[index];
                    let hidden = format!("{name}.{field_name}");
                    let local = self
                        .locals
                        .get(&hidden)
                        .cloned()
                        .expect("hidden field local");
                    if local.split.is_none() {
                        if let (Some(pushed), Type::List(item)) =
                            (in_place(index, argument), expected)
                        {
                            let actual = self.expr_with_expected(&pushed, Some(item.as_ref()))?;
                            if actual != **item {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "list_push value must match the List item type",
                                    pushed.span(),
                                ));
                            }
                            self.emit(Op::ListPushLocal(local.slot), span);
                            continue;
                        }
                    }
                    let actual = self.expr_with_expected(argument, Some(expected))?;
                    if actual != *expected {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!(
                                "field of `{}` expects {expected:?}, got {actual:?}",
                                record.name
                            ),
                            argument.span(),
                        ));
                    }
                    pending.push((index, local));
                }
                for (_, local) in pending.into_iter().rev() {
                    match local.split {
                        Some(inner) => {
                            // A field record that is itself split: spread the new value.
                            let temporary = self.next_local;
                            self.next_local += 1;
                            self.emit(Op::Store(temporary), span);
                            let hidden = self
                                .locals
                                .iter()
                                .find(|(_, candidate)| candidate.slot == local.slot)
                                .map(|(key, _)| key.clone())
                                .expect("hidden field name");
                            self.split_record(&hidden, inner, temporary, span);
                            self.clear_local(temporary, span);
                        }
                        None => {
                            self.emit(Op::Store(local.slot), span);
                        }
                    }
                }
                return Ok(());
            }
        }
        let ty = self.expr_with_expected(value, Some(&Type::Record(record.name.clone())))?;
        if ty != Type::Record(record.name.clone()) {
            return Err(diagnostic(
                "E_TYPE_ASSIGN",
                format!(
                    "`{name}` holds {:?}, but this expression is {ty:?}",
                    Type::Record(record.name.clone())
                ),
                span,
            ));
        }
        let temporary = self.next_local;
        self.next_local += 1;
        self.emit(Op::Store(temporary), span);
        self.split_record(name, record_index, temporary, span);
        self.clear_local(temporary, span);
        Ok(())
    }
    fn patch(&mut self, i: usize, target: usize) {
        match &mut self.code[i].op {
            Op::Jump(x) | Op::JumpIfFalse(x) => *x = target,
            _ => unreachable!(),
        }
    }
    fn expr(&mut self, e: &Expr) -> Result<Type, Diagnostic> {
        self.expr_with_expected(e, None)
    }

    /// The type of a value about to be shown, left on the stack: any that `print` takes.
    fn shown_operand(&mut self, value: &Expr) -> Result<Type, Diagnostic> {
        let ty = self.expr(value)?;
        if self.type_has_task(&ty) {
            return Err(diagnostic(
                "E_SCOPE_ESCAPE",
                "a task belongs to its `together:` block and cannot be turned into text",
                value.span(),
            ));
        }
        if self.type_has_fn(&ty) {
            return Err(diagnostic(
                "E_FN_NOT_SERIALIZABLE",
                "a type that holds a function value cannot be turned into text",
                value.span(),
            ));
        }
        Ok(ty)
    }

    fn text_of(&mut self, value: &Expr, span: Span) -> Result<Type, Diagnostic> {
        self.shown_operand(value)?;
        self.emit(Op::Show(guion_model::ShowFunction::ToText), span);
        Ok(Type::Text)
    }

    /// `{value:format}` in f-text.
    fn format_hole(&mut self, args: &[Expr], span: Span) -> Result<Type, Diagnostic> {
        use guion_model::FormatOperand;
        let [value, Expr::Text(format, _)] = args else {
            unreachable!("format_text emits a value and its format")
        };
        let operand = match self.shown_operand(value)? {
            Type::Int => FormatOperand::Int,
            Type::Float64 => FormatOperand::Float64,
            Type::Text => FormatOperand::Text,
            _ => FormatOperand::Other,
        };
        guion_model::FormatSpec::parse(format)
            .and_then(|spec| spec.check(operand))
            .map_err(|message| {
                diagnostic(
                    "E_FSTRING_FORMAT",
                    format!("bad format `:{format}` in f-text: {message}"),
                    span,
                )
            })?;
        self.emit(Op::Format(format.clone()), span);
        Ok(Type::Text)
    }

    /// Whether evaluating `expr` can do nothing but give its value: it cannot fail or print, so
    /// a failed `assert` may evaluate it again to report it.
    fn is_plain_value(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) | Expr::Name(..) => {
                true
            }
            Expr::Field(inner, _, _) => self.is_plain_value(inner),
            Expr::Unary(_, inner, _) => {
                matches!(**inner, Expr::Int(..) | Expr::Float(..) | Expr::Bool(..))
            }
            Expr::List(items, _) => items.iter().all(|item| self.is_plain_value(item)),
            Expr::Map(pairs, _) => pairs
                .iter()
                .all(|(key, value)| matches!(key, Expr::Text(..)) && self.is_plain_value(value)),
            Expr::Call(name, args, keywords, _) => {
                keywords.is_empty()
                    && (matches!(name.as_str(), "Some" | "None" | "Ok" | "Err" | UNIT_VALUE)
                        || self.records.iter().any(|record| record.name == *name))
                    && args.iter().all(|arg| self.is_plain_value(arg))
            }
            _ => false,
        }
    }

    /// What `?` says when the error of its value is not the error the function returns.
    fn convert_error(&self, found: &Type, wanted: &Type) -> String {
        let has_message = |ty: &Type| {
            matches!(
                ty,
                Type::FileError | Type::JsonError | Type::HttpError | Type::TaskError
            ) || matches!(ty, Type::Record(name) if name == "StdError")
        };
        let (from, to) = (type_label(found), type_label(wanted));
        let made = if has_message(found) {
            "std_error(problem.code, problem.message)"
        } else if *found == Type::Text {
            "std_error(\"MY_CODE\", problem)"
        } else {
            "std_error(\"MY_CODE\", to_text(problem))"
        };
        let (converted, note) = match wanted {
            Type::Record(name) if name == "StdError" => (
                made.to_owned(),
                "`std_error` needs `import \"std:types\"`".to_owned(),
            ),
            Type::Text if has_message(found) => ("problem.message".to_owned(), String::new()),
            Type::Text => ("to_text(problem)".to_owned(), String::new()),
            // A program cannot make one of these, so the function's own error has to change.
            Type::FileError | Type::JsonError | Type::HttpError | Type::TaskError => (
                made.to_owned(),
                format!(
                    "a program cannot make {} `{to}`: let the function return `Result[{}, StdError]` and convert both errors; `std_error` and `StdError` need `import \"std:types\"`",
                    if matches!(wanted, Type::HttpError) { "an" } else { "a" },
                    match &self.ast.result {
                        Type::Result(ok, _) => type_label(ok),
                        other => type_label(other),
                    }
                ),
            ),
            _ => (
                "converted".to_owned(),
                format!("`converted` stands for the `{to}` you make from `problem`"),
            ),
        };
        let mut message = format!(
            "the error type must match the enclosing function's Result error type: this is `{from}`, and the function returns `{to}`\nhelp: convert it with a `match` statement, which takes the place of `?`:\n    match ...:\n        Ok(value):\n            ...    # go on here with `value`\n        Err(problem):\n            return Err({converted})"
        );
        if !note.is_empty() {
            message.push_str("\nhelp: ");
            message.push_str(&note);
        }
        message
    }

    /// Whether a literal says too little to give its type alone: `[]`, `{}`, `set_new()`, `None`,
    /// `Ok(x)`, `Err(x)`, or a list, map, tuple or `Some` with one of those in it.
    fn needs_a_type(&self, expr: &Expr) -> bool {
        match expr {
            Expr::List(items, _) => {
                items.is_empty() || items.iter().any(|item| self.needs_a_type(item))
            }
            Expr::Map(pairs, _) => {
                pairs.is_empty() || pairs.iter().any(|(_, value)| self.needs_a_type(value))
            }
            Expr::Name(name, _) => name == "None",
            Expr::Call(name, args, keywords, _) if keywords.is_empty() => match name.as_str() {
                "Ok" | "Err" => true,
                // In a function that returns an Option, a bare `Some` is taken for one of those.
                "Some" => {
                    matches!(self.ast.result, Type::Option(_))
                        || args.iter().any(|arg| self.needs_a_type(arg))
                }
                TUPLE => args.iter().any(|arg| self.needs_a_type(arg)),
                "set_new" => args.is_empty() && !self.has_own(name),
                "set_of" => args.iter().any(|arg| self.needs_a_type(arg)) && !self.has_own(name),
                _ => false,
            },
            _ => false,
        }
    }

    /// Whether a literal has the form of a value of type `ty`, as far as its own brackets and
    /// constructors say. When it has not, it is compiled without `ty` and the comparison fails as
    /// one of two different types.
    fn has_form_of(&self, expr: &Expr, ty: &Type) -> bool {
        match (expr, ty) {
            (Expr::List(items, _), Type::List(item)) => {
                items.iter().all(|value| self.has_form_of(value, item))
            }
            (Expr::Map(pairs, _), Type::Map(item) | Type::IntMap(item)) => {
                pairs.iter().all(|(_, value)| self.has_form_of(value, item))
            }
            (Expr::List(..) | Expr::Map(..), _) => false,
            (Expr::Name(name, _), _) if name == "None" => matches!(ty, Type::Option(_)),
            (Expr::Call(name, args, _, _), _) => match (name.as_str(), ty, args.as_slice()) {
                ("Some", Type::Option(item), [value]) => self.has_form_of(value, item),
                ("Ok", Type::Result(item, _), [value]) => self.has_form_of(value, item),
                ("Err", Type::Result(_, item), [value]) => self.has_form_of(value, item),
                ("Some" | "Ok" | "Err", _, _) => false,
                (TUPLE, _, _) => self.tuple_items(ty).is_some_and(|items| {
                    items.len() == args.len()
                        && args
                            .iter()
                            .zip(&items)
                            .all(|(value, item)| self.has_form_of(value, item))
                }),
                ("set_new" | "set_of", _, _) if !self.has_own(name) => set_item(ty).is_some(),
                _ => true,
            },
            _ => true,
        }
    }

    /// The type the other side of `==` or `!=` gives to `expr`, when `expr` needs one.
    fn type_from_other_side<'t>(&self, expr: &Expr, other: &'t Type) -> Option<&'t Type> {
        (self.needs_a_type(expr) && self.has_form_of(expr, other)).then_some(other)
    }

    /// The type the left side of `left == right` takes from the right one, when it needs one.
    fn left_of_equality(&mut self, left: &Expr, right: &Expr) -> Result<Option<Type>, Diagnostic> {
        if !self.needs_a_type(left) || self.needs_a_type(right) {
            return Ok(None);
        }
        // Type the right side, then drop the code: the left side still runs first.
        let mark = self.code.len();
        let ty = self.expr(right)?;
        self.code.truncate(mark);
        Ok(self.type_from_other_side(left, &ty).cloned())
    }

    /// The enum variants in scope whose name holds `name`, for a constructor written under a
    /// shorter name (`Number` for `NumberCell`). Only for a capitalised name.
    fn variants_holding(&self, name: &str) -> Vec<String> {
        if !name.starts_with(|first: char| first.is_ascii_uppercase()) || name.len() < 3 {
            return Vec::new();
        }
        let mut found: Vec<String> = self
            .records
            .iter()
            .filter(|record| self.visible_records.contains(&record.name))
            .flat_map(|record| &record.variants)
            .filter_map(|variant| variant.split('(').next())
            .filter(|variant| *variant != name && variant.contains(name))
            .map(str::to_owned)
            .collect();
        found.sort();
        found.dedup();
        found.truncate(3);
        found
    }

    /// Keeps the value of an `assert` operand that must not run twice in a hidden local, and
    /// returns what to read it by.
    fn assert_operand(&mut self, expr: &Expr, expected: Option<&Type>) -> Result<Expr, Diagnostic> {
        if self.is_plain_value(expr) {
            return Ok(expr.clone());
        }
        let span = expr.span();
        let ty = self.expr_with_expected(expr, expected)?;
        let slot = self.next_local;
        self.next_local += 1;
        self.emit(Op::Store(slot), span);
        let name = format!("%assert{slot}");
        self.locals.insert(
            name.clone(),
            Local {
                slot,
                ty,
                mutable: false,
                split: None,
            },
        );
        Ok(Expr::Name(name, span))
    }

    /// `assert(a == b)` (or another comparison) ends in `AssertValues`. With a message,
    /// `assert(condition, message)`, the failure path, which alone builds the message, ends in
    /// `AssertFail`.
    fn assert_with_values(&mut self, args: &[Expr], span: Span) -> Result<(), Diagnostic> {
        let (condition, message) = match args {
            [condition] => (condition, None),
            [condition, message] => (condition, Some(message)),
            _ => {
                return Err(diagnostic(
                    "E_CALL_ARITY",
                    format!(
                        "`assert` expects a condition and perhaps a message, got {}",
                        args.len()
                    ),
                    span,
                ))
            }
        };
        let mut condition = condition.clone();
        let mut operands = None;
        // `[]` and its kin on the left take their type from the right operand.
        let mut wanted = None;
        if let Expr::Binary(op, left, right, at) = &condition {
            if is_comparison(op) {
                wanted = if op == "==" || op == "!=" {
                    self.left_of_equality(left, right)?
                } else {
                    None
                };
                let left = self.assert_operand(left, wanted.as_ref())?;
                // A right operand kept aside is typed against the left, as `==` types it.
                let expected = if self.is_plain_value(right) {
                    None
                } else {
                    let mark = self.code.len();
                    let ty = self.expr_with_expected(&left, wanted.as_ref())?;
                    self.code.truncate(mark);
                    Some(ty)
                };
                let right = self.assert_operand(right, expected.as_ref())?;
                condition = Expr::Binary(
                    op.clone(),
                    Box::new(left.clone()),
                    Box::new(right.clone()),
                    *at,
                );
                operands = Some((left, right));
            }
        }
        // A comparison without a message takes no branch: its operands, then its `Bool`, then
        // one instruction that checks it. Each operand is a name, a constant or a hidden local
        // here, so loading it twice does its work once.
        if let (Some((left, right)), None) = (&operands, message) {
            let ty = self.expr_with_expected(left, wanted.as_ref())?;
            self.expr_with_expected(right, Some(&ty))?;
        }
        if self.expr(&condition)? != Type::Bool {
            return Err(diagnostic(
                "E_TYPE_ARGUMENT",
                "`assert` expects a Bool condition",
                condition.span(),
            ));
        }
        if operands.is_some() && message.is_none() {
            self.emit(Op::AssertValues, span);
            return Ok(());
        }
        let failed = self.emit(Op::JumpIfFalse(0), span);
        let passed = self.emit(Op::Jump(0), span);
        let start = self.code.len();
        self.patch(failed, start);
        if let Some((left, right)) = &operands {
            // `None`, `Ok(..)` and `[]` take their type from the left operand.
            let ty = self.expr_with_expected(left, wanted.as_ref())?;
            self.expr_with_expected(right, Some(&ty))?;
        }
        if let Some(message) = message {
            let ty = self.expr_with_expected(message, Some(&Type::Text))?;
            if ty != Type::Text {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("the message of `assert` is Text, not {ty:?}"),
                    message.span(),
                ));
            }
        }
        self.emit(
            Op::AssertFail {
                operands: operands.is_some(),
                message: message.is_some(),
            },
            span,
        );
        let end = self.code.len();
        self.patch(passed, end);
        Ok(())
    }

    /// Resolve the function argument of a higher-order builtin. A bare name that is not a local
    /// is a named function and emits nothing (the operation carries its index); anything else
    /// must have a function type, and its value is left on the stack.
    /// Check that `key` is an `Int` and leave its canonical decimal text, the key a
    /// `Map[Int, T]` stores it under, on the stack.
    fn int_map_key(&mut self, key: &Expr, code: &str, message: &str) -> Result<(), Diagnostic> {
        let mark = self.code.len();
        if self.expr_with_expected(key, Some(&Type::Int))? != Type::Int {
            return Err(diagnostic(code, message, key.span()));
        }
        self.code.truncate(mark);
        let converted = Expr::Call(
            "int_to_text".to_owned(),
            vec![key.clone()],
            Vec::new(),
            key.span(),
        );
        self.expr(&converted)?;
        Ok(())
    }

    /// A `Map[Int, T]` literal: every key is an `Int` expression, every value has one type.
    fn int_map_literal(
        &mut self,
        values: &[(Expr, Expr)],
        expected_item: Option<&Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut item_type: Option<Type> = None;
        for (key, value) in values {
            if let Expr::Int(number, key_span) = key {
                if !seen.insert(number.to_string()) {
                    return Err(diagnostic(
                        "E_MAP_DUPLICATE_KEY",
                        format!("duplicate map key `{number}`"),
                        *key_span,
                    ));
                }
            }
            self.int_map_key(key, "E_TYPE_MAP_KEY", "map literal keys must be Int")?;
            let actual = self.expr_with_expected(value, expected_item)?;
            if item_type.as_ref().is_some_and(|first| first != &actual) {
                return Err(diagnostic(
                    "E_TYPE_MAP_VALUE",
                    "all map values must have the same type",
                    value.span(),
                ));
            }
            item_type = Some(actual);
        }
        self.emit(Op::MakeMap(values.len()), span);
        Ok(Type::IntMap(Box::new(
            item_type.expect("a non-empty literal"),
        )))
    }

    /// With a `Map[Int, T]` on the stack, leave its keys as a `List[Int]` in ascending order.
    fn int_map_keys(&mut self, span: Span) {
        self.emit(
            Op::Collection(guion_model::CollectionFunction::IntMapKeys),
            span,
        );
    }

    /// The outside variables a function literal written in the argument uses, with the literal's
    /// span; empty for anything else.
    fn literal_captures(&self, arg: &Expr) -> (Vec<String>, Span) {
        let Expr::Lambda(params, _, body, span, _) = arg else {
            return (Vec::new(), arg.span());
        };
        let mut mentioned = Vec::new();
        let mut bound: Vec<String> = params.iter().map(|(name, _, _)| name.clone()).collect();
        mentioned_in_block(body, &mut mentioned, &mut bound);
        let captured = mentioned
            .into_iter()
            .filter(|name| !bound.contains(name) && self.locals.contains_key(name))
            .collect();
        (captured, *span)
    }

    /// `parallel_map`, `try_parallel_map` and `start` send what a function literal captures to
    /// another thread, so a captured native resource, task or channel is refused here. (A
    /// closure passed through a variable is checked when the call runs.)
    fn reject_unsendable_captures(&self, arg: &Expr, operation: &str) -> Result<(), Diagnostic> {
        let (captured, span) = self.literal_captures(arg);
        for name in &captured {
            let ty = &self.locals[name].ty;
            if type_contains_native_resource(ty) || self.type_has_task(ty) {
                return Err(diagnostic(
                    "E_FN_CLOSURE",
                    format!(
                        "{operation} sends what its function captures to another thread; `{name}` has type {ty:?}, which cannot be sent"
                    ),
                    span,
                ));
            }
        }
        Ok(())
    }

    /// `channel`, `send`, `receive`, `close`, `first_ready` and `first_value` (and their `_within`
    /// forms), which work on the tasks and channels of a `together:` block.
    fn channel_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        match name {
            "channel" => {
                if self.together_floors.is_empty() {
                    return Err(diagnostic(
                        "E_CHANNEL_OUTSIDE_TOGETHER",
                        "channel can only be made inside a `together:` block, which closes it",
                        span,
                    ));
                }
                let Some(Type::Channel(item)) = expected else {
                    return Err(diagnostic(
                        "E_TYPE_ANNOTATION",
                        "a channel needs its element type from context: write `let results: Channel[Int] = channel(8)`",
                        span,
                    ));
                };
                let item = (**item).clone();
                if self.type_has_task(&item) {
                    return Err(diagnostic(
                        "E_SCOPE_ESCAPE",
                        "a channel cannot carry a task or another channel",
                        span,
                    ));
                }
                if self.expr(&args[0])? != Type::Int {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        "channel capacity must be Int",
                        args[0].span(),
                    ));
                }
                self.emit(Op::ChannelNew(item.clone()), span);
                Ok(Type::Channel(Box::new(item)))
            }
            "send" => {
                let Type::Channel(item) = self.expr(&args[0])? else {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        "send needs a channel and a value for it",
                        args[0].span(),
                    ));
                };
                if self.expr_with_expected(&args[1], Some(&item))? != *item {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("send value must have type {item:?}"),
                        args[1].span(),
                    ));
                }
                self.emit(Op::ChannelSend, span);
                Ok(Type::Result(
                    Box::new(Type::Unit),
                    Box::new(Type::TaskError),
                ))
            }
            "receive" | "close" => {
                let Type::Channel(item) = self.expr(&args[0])? else {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("{name} needs a channel"),
                        args[0].span(),
                    ));
                };
                if name == "receive" {
                    self.emit(Op::ChannelReceive, span);
                    Ok(Type::Option(item))
                } else {
                    self.emit(Op::ChannelClose, span);
                    Ok(Type::Unit)
                }
            }
            _ => {
                let tasks = name.starts_with("first_ready");
                let within = name.ends_with("_within");
                let matches_kind = |ty: &Type| match ty {
                    Type::List(item) if tasks => matches!(**item, Type::Task(_)),
                    Type::List(item) => matches!(**item, Type::Channel(_)),
                    _ => false,
                };
                if !(self.record_generics.contains_key("Ready")
                    && self.visible_records.contains("Ready"))
                {
                    return Err(diagnostic(
                        "E_IMPORT_REQUIRED",
                        format!(
                            "{name} gives a `Ready` record from std:process; add `import \"std:process\"`"
                        ),
                        span,
                    ));
                }
                let listed = self.expr(&args[0])?;
                if !matches_kind(&listed) {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        if tasks {
                            "first_ready needs a list of tasks"
                        } else {
                            "first_value needs a list of channels"
                        },
                        args[0].span(),
                    ));
                }
                if within {
                    if self.expr(&args[1])? != Type::Int {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "the time limit must be Int milliseconds",
                            args[1].span(),
                        ));
                    }
                } else {
                    self.emit(Op::Const(Value::Int(BigInt::from_i64(-1))), span);
                }
                let Type::List(item) = listed else {
                    unreachable!("checked above to be a list")
                };
                let payload = match *item {
                    Type::Task(result) => Type::Result(result, Box::new(Type::TaskError)),
                    Type::Channel(value) => Type::Option(value),
                    _ => unreachable!("checked above to be tasks or channels"),
                };
                let (instance, record) = self.generic_record_instance("Ready", vec![payload]);
                self.emit(
                    if tasks {
                        Op::FirstReady(record)
                    } else {
                        Op::FirstValue(record)
                    },
                    span,
                );
                let ready = Type::Record(instance);
                if within {
                    Ok(Type::Option(Box::new(ready)))
                } else {
                    self.emit(Op::Unwrap, span);
                    Ok(ready)
                }
            }
        }
    }

    fn function_argument(
        &mut self,
        arg: &Expr,
        not_a_function: (&str, &str),
        label: &str,
    ) -> Result<FunctionArgument, Diagnostic> {
        if let Expr::Name(name, span) = arg {
            if !self.locals.contains_key(name) && !self.visible_constants.contains_key(name) {
                let Some((index, parameters, result)) = self
                    .visible_functions
                    .get(name)
                    .and_then(|symbol| self.signatures.get(symbol))
                    .cloned()
                else {
                    return Err(diagnostic(
                        "E_NAME_UNKNOWN",
                        format!("unknown {label} `{name}`"),
                        *span,
                    ));
                };
                return Ok(FunctionArgument::Named {
                    index,
                    parameters,
                    result,
                    span: *span,
                });
            }
        }
        match self.expr(arg)? {
            Type::Fn(parameters, result) => Ok(FunctionArgument::Value {
                parameters,
                result: *result,
                span: arg.span(),
            }),
            _ => Err(diagnostic(not_a_function.0, not_a_function.1, arg.span())),
        }
    }

    /// The list toolkit whose element type comes from the list (`list_slice`, `list_concat`,
    /// `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_sum`, `list_min`,
    /// `list_max`, `list_argsort` and `list_take`). `list_range` and `list_range_step` have
    /// fixed types and come from the catalog.
    fn list_toolkit_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        use guion_model::ListFunction as L;
        let function = match name {
            "list_slice" => L::Slice,
            "list_concat" => L::Concat,
            "list_reverse" => L::Reverse,
            "list_contains" => L::Contains,
            "list_index_of" => L::IndexOf,
            "list_count" => L::Count,
            "list_sum" => L::Sum,
            "list_min" => L::Min,
            "list_max" => L::Max,
            "list_argsort" => L::Argsort,
            "list_take" => L::Take,
            _ => return Ok(None),
        };
        if args.len() != function.arity() {
            return Err(diagnostic(
                "E_CALL_ARITY",
                format!(
                    "builtin `{name}` expects {} arguments, got {}",
                    function.arity(),
                    args.len()
                ),
                span,
            ));
        }
        let list_type = self.expr(&args[0])?;
        let Type::List(item) = &list_type else {
            return Err(diagnostic(
                "E_TYPE_ARGUMENT",
                format!("{name} first argument must be a List"),
                args[0].span(),
            ));
        };
        let item = item.as_ref().clone();
        let mut function = function;
        let result = match function {
            L::Slice => {
                for bound in &args[1..] {
                    if self.expr_with_expected(bound, Some(&Type::Int))? != Type::Int {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_slice bounds must be Int",
                            bound.span(),
                        ));
                    }
                }
                list_type.clone()
            }
            L::Concat => {
                if self.expr_with_expected(&args[1], Some(&list_type))? != list_type {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        "list_concat requires two lists of the same type",
                        args[1].span(),
                    ));
                }
                list_type.clone()
            }
            L::Reverse => list_type.clone(),
            L::Contains | L::IndexOf | L::Count => {
                if self.type_has_fn(&item) {
                    return Err(diagnostic(
                        "E_FN_COMPARE",
                        "function values cannot be compared",
                        args[0].span(),
                    ));
                }
                if self.expr_with_expected(&args[1], Some(&item))? != item {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("{name} value must match the List item type"),
                        args[1].span(),
                    ));
                }
                match function {
                    L::Contains => Type::Bool,
                    L::IndexOf => Type::Option(Box::new(Type::Int)),
                    _ => Type::Int,
                }
            }
            L::Sum | L::Min | L::Max => {
                if !matches!(item, Type::Int | Type::Float64) {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("{name} requires a List of Int or Float64"),
                        args[0].span(),
                    ));
                }
                if function == L::Sum {
                    if item == Type::Float64 {
                        function = L::SumFloat;
                    }
                    item
                } else {
                    Type::Option(Box::new(item))
                }
            }
            L::Argsort => {
                if !matches!(item, Type::Text | Type::Int | Type::Float64) {
                    return Err(diagnostic(
                        "E_SORT_KEY",
                        "list_argsort requires a List of Text, Int or Float64, as sort does",
                        args[0].span(),
                    ));
                }
                Type::List(Box::new(Type::Int))
            }
            L::Take => {
                let indices = Type::List(Box::new(Type::Int));
                if self.expr_with_expected(&args[1], Some(&indices))? != indices {
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        "list_take indices must be a List[Int]",
                        args[1].span(),
                    ));
                }
                list_type.clone()
            }
            L::Range | L::RangeStep | L::SumFloat => unreachable!("not chosen by name here"),
        };
        self.emit(Op::List(function), span);
        Ok(Some(result))
    }

    fn catalog_fixed_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        let Some(signature) = builtin_catalog::get(name) else {
            return Ok(None);
        };
        let Some(op) = builtin_catalog::operation(&signature.operation) else {
            return Ok(None);
        };
        let Some(parameters) = signature
            .parameters
            .iter()
            .map(|spec| builtin_catalog::concrete_type(spec))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(None);
        };
        let Some(result) = builtin_catalog::concrete_type(&signature.result) else {
            return Ok(None);
        };
        if args.len() != parameters.len() {
            return Err(diagnostic(
                "E_CALL_ARITY",
                format!(
                    "builtin `{name}` expects {} arguments, got {}",
                    parameters.len(),
                    args.len()
                ),
                span,
            ));
        }
        for (argument, expected) in args.iter().zip(parameters.iter()) {
            let actual = self.expr_with_expected(argument, Some(expected))?;
            if actual != *expected {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("argument to `{name}` expects {expected:?}, got {actual:?}"),
                    argument.span(),
                ));
            }
        }
        self.emit(op, span);
        Ok(Some(result))
    }

    /// Types a generic array builtin from its catalog signature. The first parameter that
    /// mentions an element variable binds it from the argument's `Array[e]` type; later
    /// parameters and the result are checked after substitution.
    fn catalog_array_builtin(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        let Some(signature) = builtin_catalog::get(name) else {
            return Ok(None);
        };
        let Some((function, fixed)) = builtin_catalog::array_operation(&signature.operation) else {
            return Ok(None);
        };
        let variable = ["$A", "$N", "$F"].into_iter().find(|variable| {
            signature
                .parameters
                .iter()
                .any(|spec| spec.contains(variable))
        });
        // Every type this signature can produce must resolve before any argument is compiled:
        // returning `Ok(None)` after emitting argument code would leave that code behind.
        if (variable.is_none() && fixed.is_none()) || args.len() != signature.parameters.len() {
            return Ok(None);
        }
        let candidates: Vec<Option<guion_model::ElementType>> = match variable {
            Some(variable) => guion_model::ElementType::ALL
                .into_iter()
                .filter(|element| {
                    builtin_catalog::element_variable_accepts(variable, *element) == Some(true)
                })
                .map(Some)
                .collect(),
            None => vec![None],
        };
        for candidate in candidates {
            let resolves = signature
                .parameters
                .iter()
                .chain([&signature.result])
                .all(|spec| {
                    let spec = match (variable, candidate) {
                        (Some(variable), Some(element)) => {
                            builtin_catalog::substitute_element(spec, variable, element)
                        }
                        _ => spec.clone(),
                    };
                    builtin_catalog::concrete_type(&spec).is_some()
                });
            if !resolves {
                return Ok(None);
            }
        }
        let mut bound: Option<guion_model::ElementType> = None;
        for (argument, spec) in args.iter().zip(&signature.parameters) {
            let expected = match (variable, bound) {
                (Some(variable), Some(element)) => {
                    Some(builtin_catalog::substitute_element(spec, variable, element))
                }
                (Some(variable), None) if spec.contains(variable) => None,
                _ => Some(spec.clone()),
            };
            let Some(expected) = expected else {
                let actual = self.expr_with_expected(argument, None)?;
                let element = match (&actual, spec.starts_with("List[")) {
                    (Type::Array(element), false) => Some(*element),
                    (Type::List(item), true) => match item.as_ref() {
                        Type::Array(element) => Some(*element),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(element) = element else {
                    let wanted = if spec.starts_with("List[") {
                        "a List of arrays"
                    } else {
                        "an array"
                    };
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!("argument to `{name}` must be {wanted}, got {actual:?}"),
                        argument.span(),
                    ));
                };
                let variable = variable.expect("a binding parameter names its variable");
                if builtin_catalog::element_variable_accepts(variable, element) != Some(true) {
                    let class = if variable == "$F" {
                        "a float (f32 or f64)"
                    } else {
                        "a numeric"
                    };
                    return Err(diagnostic(
                        "E_TYPE_ARGUMENT",
                        format!(
                            "`{name}` requires {class} array, got Array[{}]",
                            element.name()
                        ),
                        argument.span(),
                    ));
                }
                bound = Some(element);
                continue;
            };
            let expected = builtin_catalog::concrete_type(&expected)
                .expect("signature types were resolved before compiling arguments");
            let actual = self.expr_with_expected(argument, Some(&expected))?;
            if actual != expected {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("argument to `{name}` expects {expected:?}, got {actual:?}"),
                    argument.span(),
                ));
            }
        }
        let element = fixed
            .or(bound)
            .expect("an array builtin has a fixed element or binds one from an argument");
        let result = match (variable, bound) {
            (Some(variable), Some(bound)) => {
                builtin_catalog::substitute_element(&signature.result, variable, bound)
            }
            _ => signature.result.clone(),
        };
        let result = builtin_catalog::concrete_type(&result)
            .expect("signature types were resolved before compiling arguments");
        self.emit(Op::Array(function, element), span);
        Ok(Some(result))
    }

    /// Whether a type is, or holds, a task of a `together:` block, looking through record fields.
    fn type_has_task(&self, ty: &Type) -> bool {
        // The standard library builds and hands out `Process` values itself; programs may not
        // let one leave the block that started it.
        let process_is_scoped = !self
            .standard_functions
            .contains(&function_symbol(self.ast.module_id, &self.ast.name));
        fn walk(
            ty: &Type,
            records: &[RecordAst],
            seen: &mut Vec<String>,
            process_is_scoped: bool,
        ) -> bool {
            match ty {
                Type::Task(_) | Type::Channel(_) => true,
                Type::Record(name) if process_is_scoped && name == "Process" => true,
                Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                    walk(item, records, seen, process_is_scoped)
                }
                Type::Result(ok, err) => {
                    walk(ok, records, seen, process_is_scoped)
                        || walk(err, records, seen, process_is_scoped)
                }
                Type::Record(name) => {
                    if seen.contains(name) {
                        return false;
                    }
                    seen.push(name.clone());
                    records
                        .iter()
                        .find(|record| record.name == *name)
                        .is_some_and(|record| {
                            record
                                .fields
                                .iter()
                                .any(|(_, field, _)| walk(field, records, seen, process_is_scoped))
                        })
                }
                _ => false,
            }
        }
        walk(ty, self.records, &mut Vec::new(), process_is_scoped)
    }

    /// Whether a type is, or holds, a function value, looking through record fields.
    fn type_has_fn(&self, ty: &Type) -> bool {
        fn walk(ty: &Type, records: &[RecordAst], seen: &mut Vec<String>) -> bool {
            match ty {
                Type::Fn(_, _) => true,
                Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                    walk(item, records, seen)
                }
                Type::Result(ok, err) => walk(ok, records, seen) || walk(err, records, seen),
                Type::Record(name) => {
                    if seen.contains(name) {
                        return false;
                    }
                    seen.push(name.clone());
                    records
                        .iter()
                        .find(|record| record.name == *name)
                        .is_some_and(|record| {
                            record
                                .fields
                                .iter()
                                .any(|(_, field, _)| walk(field, records, seen))
                        })
                }
                _ => false,
            }
        }
        walk(ty, self.records, &mut Vec::new())
    }

    fn expr_with_expected(
        &mut self,
        e: &Expr,
        expected: Option<&Type>,
    ) -> Result<Type, Diagnostic> {
        let mark = self.boundary_args.len();
        let result = self.expr_with_expected_inner(e, expected);
        self.boundary_args.truncate(mark);
        let ty = result?;
        if mark > 0 {
            let key = e as *const Expr;
            if let Some((_, boundary)) = self.boundary_args[..mark]
                .iter()
                .find(|(pointer, _)| *pointer == key)
            {
                if self.type_has_fn(&ty) {
                    return Err(diagnostic(
                        "E_FN_NOT_SERIALIZABLE",
                        format!("a type that holds a function value cannot cross {boundary}"),
                        e.span(),
                    ));
                }
                if self.type_has_task(&ty) {
                    return Err(diagnostic(
                        "E_SCOPE_ESCAPE",
                        format!(
                            "a task belongs to its `together:` block and cannot cross {boundary}"
                        ),
                        e.span(),
                    ));
                }
            }
        }
        Ok(ty)
    }

    fn expr_with_expected_inner(
        &mut self,
        e: &Expr,
        expected: Option<&Type>,
    ) -> Result<Type, Diagnostic> {
        match e {
            Expr::Int(i, s) => {
                self.emit(Op::Const(Value::Int(i.clone())), *s);
                Ok(Type::Int)
            }
            Expr::Float(value, s) => {
                self.emit(Op::Const(Value::Float64(*value)), *s);
                Ok(Type::Float64)
            }
            Expr::Bool(b, s) => {
                self.emit(Op::Const(Value::Bool(*b)), *s);
                Ok(Type::Bool)
            }
            Expr::Text(v, s) => {
                self.emit(Op::Const(Value::Text(v.clone().into())), *s);
                Ok(Type::Text)
            }
            Expr::List(values, span) => {
                let expected_item = match expected {
                    Some(Type::List(item)) => Some(item.as_ref()),
                    _ => None,
                };
                let Some(first) = values.first() else {
                    let Some(item_type) = expected_item else {
                        return Err(diagnostic(
                            "E_TYPE_LIST_EMPTY",
                            "an empty list needs an explicit List[T] type",
                            *span,
                        ));
                    };
                    self.emit(Op::MakeTypedList(item_type.clone()), *span);
                    return Ok(Type::List(Box::new(item_type.clone())));
                };
                let item_type = self.expr_with_expected(first, expected_item)?;
                for value in values.iter().skip(1) {
                    let actual = self.expr_with_expected(value, expected_item)?;
                    if actual != item_type {
                        return Err(diagnostic(
                            "E_TYPE_LIST_ITEM",
                            "all list items must have the same type",
                            value.span(),
                        ));
                    }
                }
                self.emit(Op::MakeList(values.len()), *span);
                Ok(Type::List(Box::new(item_type)))
            }
            Expr::Map(values, span) => {
                let int_keys = match expected {
                    Some(Type::IntMap(_)) => true,
                    Some(Type::Map(_)) => false,
                    _ => matches!(values.first(), Some((Expr::Int(..), _)))
                        || matches!(values.first(), Some((Expr::Unary(op, inner, _), _)) if op == "-" && matches!(**inner, Expr::Int(..))),
                };
                let expected_item = match expected {
                    Some(Type::Map(item)) | Some(Type::IntMap(item)) => Some(item.as_ref()),
                    _ => None,
                };
                if values.is_empty() {
                    let Some(item_type) = expected_item else {
                        return Err(diagnostic(
                            "E_TYPE_MAP_EMPTY",
                            "an empty map needs an explicit Map[Text, T] or Map[Int, T] type",
                            *span,
                        ));
                    };
                    self.emit(Op::MakeTypedMap(item_type.clone()), *span);
                    return Ok(if int_keys {
                        Type::IntMap(Box::new(item_type.clone()))
                    } else {
                        Type::Map(Box::new(item_type.clone()))
                    });
                }
                if int_keys {
                    return self.int_map_literal(values, expected_item, *span);
                }
                let mut seen_keys = std::collections::HashSet::new();
                let mut item_type = None;
                for (key, value) in values {
                    let Expr::Text(key_text, key_span) = key else {
                        return Err(diagnostic(
                            "E_TYPE_MAP_KEY",
                            "map literal keys must be Text literals",
                            key.span(),
                        ));
                    };
                    if !seen_keys.insert(key_text) {
                        return Err(diagnostic(
                            "E_MAP_DUPLICATE_KEY",
                            format!("duplicate map key `{key_text}`"),
                            *key_span,
                        ));
                    }
                    self.emit(Op::Const(Value::Text(key_text.clone().into())), *key_span);
                    let actual = self.expr_with_expected(value, expected_item)?;
                    if item_type
                        .as_ref()
                        .is_some_and(|expected| expected != &actual)
                    {
                        return Err(diagnostic(
                            "E_TYPE_MAP_VALUE",
                            "all map values must have the same type",
                            value.span(),
                        ));
                    }
                    item_type = Some(actual);
                }
                self.emit(Op::MakeMap(values.len()), *span);
                Ok(Type::Map(Box::new(item_type.unwrap())))
            }
            Expr::Try(result, span) => {
                let Type::Result(ok, err) = self.expr(result)? else {
                    return Err(diagnostic(
                        "E_RESULT_TRY_TYPE",
                        "`?` requires a Result expression",
                        *span,
                    ));
                };
                let Type::Result(_, function_error) = &self.ast.result else {
                    return Err(diagnostic(
                        "E_RESULT_TRY_FUNCTION",
                        "`?` can only be used in a function that returns Result",
                        *span,
                    ));
                };
                if err != *function_error {
                    return Err(diagnostic(
                        "E_RESULT_TRY_ERROR",
                        self.convert_error(&err, function_error),
                        *span,
                    ));
                }
                if !self.together_floors.is_empty() {
                    return Err(diagnostic(
                        "E_TOGETHER_EXIT",
                        "`?` cannot leave a `together:` block; handle the Result inside it",
                        *span,
                    ));
                }
                self.emit(Op::TryResult, *span);
                Ok(*ok)
            }
            Expr::Index(values, index, span) => {
                let item_type = match self.expr(values)? {
                    Type::List(item) => {
                        if self.expr(index)? != Type::Int {
                            return Err(diagnostic(
                                "E_TYPE_INDEX",
                                "list index must be Int",
                                index.span(),
                            ));
                        }
                        *item
                    }
                    Type::Map(item) => {
                        if self.expr(index)? != Type::Text {
                            return Err(diagnostic(
                                "E_TYPE_INDEX",
                                "map index must be Text",
                                index.span(),
                            ));
                        }
                        *item
                    }
                    Type::IntMap(item) => {
                        self.int_map_key(index, "E_TYPE_INDEX", "map index must be Int")?;
                        *item
                    }
                    Type::Text => {
                        if self.expr(index)? != Type::Int {
                            return Err(diagnostic(
                                "E_TYPE_INDEX",
                                "text index must be Int",
                                index.span(),
                            ));
                        }
                        Type::Text
                    }
                    Type::Bytes => {
                        if self.expr(index)? != Type::Int {
                            return Err(diagnostic(
                                "E_TYPE_INDEX",
                                "bytes index must be Int",
                                index.span(),
                            ));
                        }
                        // The byte as an Int from 0 to 255 (artifact format 89).
                        self.emit(Op::Codec(CodecFunction::BytesAt), *span);
                        return Ok(Type::Int);
                    }
                    other => {
                        let advice = match &other {
                            Type::Option(_) | Type::Result(_, _) => {
                                "; take the value out first, with `match` or `unwrap`"
                            }
                            Type::Json => "; use `json_get(value, name)` or `json_index(value, at)`",
                            Type::Array(_) => "; copy it out with `array_to_list(value)` or read one element with `array_get_at`",
                            _ => "",
                        };
                        return Err(diagnostic(
                            "E_TYPE_INDEX",
                            format!(
                                "indexing requires a List, Map, Text or Bytes, and this is {}{advice}",
                                type_label(&other)
                            ),
                            values.span(),
                        ));
                    }
                };
                self.emit(Op::Index, *span);
                Ok(item_type)
            }
            Expr::Field(value, field_name, span) => {
                if let Some(path) = dotted_path(value) {
                    let hidden = format!("{path}.{field_name}");
                    if self.locals.get(&path).is_some_and(|local| local.split.is_some()) {
                        if let Some(Local { ty: Type::Record(record_name), .. }) =
                            self.locals.get(&path)
                        {
                            self.check_private_field(record_name, field_name, *span)?;
                        }
                        if let Some(local) = self.locals.get(&hidden).cloned() {
                            match local.split {
                                Some(inner) => self.materialize_record(&hidden, inner, *span),
                                None => {
                                    self.emit(Op::Load(local.slot), *span);
                                }
                            }
                            return Ok(local.ty);
                        }
                    }
                }
                let record_name = match self.expr(value)? {
                    Type::Record(record_name) => record_name,
                    other => {
                        if let Some((op, ty)) = error_field(&other, field_name) {
                            self.emit(op, *span);
                            return Ok(ty);
                        }
                        return Err(diagnostic(
                            "E_TYPE_FIELD",
                            no_field(&other, field_name),
                            value.span(),
                        ));
                    }
                };
                if !self.visible_records.contains(&record_name) && !is_instance_name(&record_name) {
                    return Err(diagnostic(
                        "E_NAME_UNKNOWN",
                        format!("record type `{record_name}` is not imported into this module"),
                        *span,
                    ));
                }
                let Some((record_index, record)) = self
                    .records
                    .iter()
                    .enumerate()
                    .find(|(_, record)| record.name == record_name)
                else {
                    return Err(diagnostic(
                        "E_TYPE_UNKNOWN",
                        format!("unknown record type `{record_name}`"),
                        *span,
                    ));
                };
                let Some((field_index, (_, field_type, _))) = record
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, (name, _, _))| name == field_name)
                else {
                    return Err(unknown_field(record, field_name, *span));
                };
                self.check_private_field(&record_name, field_name, *span)?;
                self.emit(Op::GetField(record_index, field_index), *span);
                Ok(field_type.clone())
            }
            Expr::Name(n, s) => {
                if n == "None" {
                    let option_type = match expected {
                        Some(option @ Type::Option(_)) => option.clone(),
                        None if matches!(self.ast.result, Type::Option(_)) => {
                            self.ast.result.clone()
                        }
                        Some(other) => {
                            return Err(diagnostic(
                                "E_OPTION_CONSTRUCTOR_CONTEXT",
                                format!(
                                    "`None` is an Option, but this position expects {}",
                                    type_label(other)
                                ),
                                *s,
                            ));
                        }
                        None => {
                            return Err(diagnostic(
                                "E_OPTION_CONSTRUCTOR_CONTEXT",
                                "cannot tell which Option type `None` is here; write the type where it is bound, for example `let value: Option[Int] = None`",
                                *s,
                            ));
                        }
                    };
                    if option_type == self.ast.result {
                        self.emit(Op::MakeNone, *s);
                    } else {
                        self.call_constructor_helper("None", &option_type, None, *s)?;
                    }
                    return Ok(option_type);
                }
                let Some(l) = self.locals.get(n).cloned() else {
                    if let Some(symbol) = self.visible_constants.get(n) {
                        return self.constant(n, symbol, *s);
                    }
                    // A bare function name denotes the function value; a local of the same
                    // name wins.
                    if let Some((index, parameters, result)) = self
                        .visible_functions
                        .get(n)
                        .and_then(|symbol| self.signatures.get(symbol))
                        .cloned()
                    {
                        self.emit(Op::MakeFn(index), *s);
                        return Ok(Type::Fn(parameters, Box::new(result)));
                    }
                    // `Unit` names a type; there is no value to write for it.
                    let message = if n == "Unit" {
                        "`Unit` is a type, not a value: a `-> Unit` function ends with a bare `return`, and `Ok` of a `Unit` takes a call to such a function, as in `Ok(done())`".to_owned()
                    } else {
                        unknown_name(n)
                    };
                    return Err(diagnostic("E_NAME_UNKNOWN", message, *s));
                };
                if let Some(record_index) = l.split {
                    self.materialize_record(n, record_index, *s);
                    return Ok(l.ty);
                }
                self.emit(Op::Load(l.slot), *s);
                Ok(l.ty)
            }
            Expr::Unary(op, v, s) => {
                let ty = self.expr(v)?;
                match (op.as_str(), ty) {
                    ("-", Type::Int) => {
                        self.emit(Op::Negate, *s);
                        Ok(Type::Int)
                    }
                    ("-", Type::Float64) => {
                        self.emit(Op::Negate, *s);
                        Ok(Type::Float64)
                    }
                    ("not", Type::Bool) => {
                        self.emit(Op::Not, *s);
                        Ok(Type::Bool)
                    }
                    _ => Err(diagnostic(
                        "E_TYPE_OPERATOR",
                        format!("operator `{op}` does not accept this value"),
                        *s,
                    )),
                }
            }
            Expr::Binary(op, a, b, s) => {
                if op == "and" || op == "or" {
                    let lt = self.expr(a)?;
                    if lt != Type::Bool {
                        return Err(diagnostic(
                            "E_TYPE_OPERATOR",
                            "logical operators require Bool values",
                            a.span(),
                        ));
                    }
                    let jump = self.emit(Op::JumpIfFalse(0), *s);
                    if op == "or" {
                        self.emit(Op::Const(Value::Bool(true)), *s);
                        let end = self.emit(Op::Jump(0), *s);
                        let rhs = self.code.len();
                        self.patch(jump, rhs);
                        let rt = self.expr(b)?;
                        if rt != Type::Bool {
                            return Err(diagnostic(
                                "E_TYPE_OPERATOR",
                                "logical operators require Bool values",
                                b.span(),
                            ));
                        }
                        let end_pc = self.code.len();
                        self.patch(end, end_pc);
                    } else {
                        let rt = self.expr(b)?;
                        if rt != Type::Bool {
                            return Err(diagnostic(
                                "E_TYPE_OPERATOR",
                                "logical operators require Bool values",
                                b.span(),
                            ));
                        }
                        let end = self.emit(Op::Jump(0), *s);
                        let false_pc = self.code.len();
                        self.patch(jump, false_pc);
                        self.emit(Op::Const(Value::Bool(false)), *s);
                        let end_pc = self.code.len();
                        self.patch(end, end_pc);
                    }
                    return Ok(Type::Bool);
                }
                if op == "in" {
                    return self.membership(a, b, *s);
                }
                let (lt, rt) = if op == "==" || op == "!=" {
                    let left = self.left_of_equality(a, b)?;
                    let lt = self.expr_with_expected(a, left.as_ref())?;
                    let right = self.type_from_other_side(b, &lt);
                    let rt = self.expr_with_expected(b, right)?;
                    (lt, rt)
                } else {
                    (self.expr(a)?, self.expr(b)?)
                };
                if (op == "==" || op == "!=") && (self.type_has_fn(&lt) || self.type_has_fn(&rt)) {
                    return Err(diagnostic(
                        "E_FN_COMPARE",
                        "function values cannot be compared",
                        *s,
                    ));
                }
                let op_code = match op.as_str() {
                    "+" if lt == Type::Int && rt == Type::Int => Some(Op::Add),
                    "+" if lt == Type::Text && rt == Type::Text => Some(Op::Add),
                    "+" if lt == Type::Float64 && rt == Type::Float64 => Some(Op::Add),
                    "+" if lt == rt && matches!(lt, Type::List(_)) => {
                        Some(Op::List(guion_model::ListFunction::Concat))
                    }
                    "-" if lt == Type::Int && rt == Type::Int => Some(Op::Subtract),
                    "-" if lt == Type::Float64 && rt == Type::Float64 => Some(Op::Subtract),
                    "*" if lt == Type::Int && rt == Type::Int => Some(Op::Multiply),
                    "*" if lt == Type::Float64 && rt == Type::Float64 => Some(Op::Multiply),
                    "/" if lt == Type::Float64 && rt == Type::Float64 => Some(Op::Divide),
                    "/" if lt == Type::Int && rt == Type::Int => Some(Op::IntegerDivide),
                    "//" if lt == Type::Int && rt == Type::Int => Some(Op::FloorDivide),
                    "%" if lt == Type::Int && rt == Type::Int => Some(Op::Remainder),
                    "==" if lt == rt => Some(Op::Equal),
                    "!=" if lt == rt => Some(Op::NotEqual),
                    "<" if lt == rt && matches!(lt, Type::Int | Type::Text | Type::Float64 | Type::Bool) => {
                        Some(Op::Less)
                    }
                    "<=" if lt == rt && matches!(lt, Type::Int | Type::Text | Type::Float64 | Type::Bool) => {
                        Some(Op::LessEqual)
                    }
                    ">" if lt == rt && matches!(lt, Type::Int | Type::Text | Type::Float64 | Type::Bool) => {
                        Some(Op::Greater)
                    }
                    ">=" if lt == rt && matches!(lt, Type::Int | Type::Text | Type::Float64 | Type::Bool) => {
                        Some(Op::GreaterEqual)
                    }
                    _ => None,
                };
                let Some(code) = op_code else {
                    return Err(diagnostic(
                        "E_TYPE_OPERATOR",
                        format!("operator `{op}` does not accept these operand types"),
                        *s,
                    ));
                };
                self.emit(code, *s);
                if ["==", "!=", "<", "<=", ">", ">="].contains(&op.as_str()) {
                    Ok(Type::Bool)
                } else {
                    Ok(lt)
                }
            }
            Expr::Interpolated(parts, span) => {
                let mut converted: Vec<Expr> = Vec::new();
                for part in parts {
                    match part {
                        FormatPart::Literal(text) => converted.push(Expr::Text(text.clone(), *span)),
                        // A hole with a format is already Text.
                        FormatPart::Hole(hole @ Expr::Call(name, ..)) if name == FORMAT_CALL => {
                            converted.push(hole.clone())
                        }
                        FormatPart::Hole(hole) => {
                            // Type the hole, then drop the code: the converted call below is
                            // what gets compiled.
                            let mark = self.code.len();
                            let ty = self.expr(hole)?;
                            self.code.truncate(mark);
                            converted.push(match ty {
                                Type::Text => hole.clone(),
                                Type::Int => Expr::Call(
                                    "int_to_text".to_owned(),
                                    vec![hole.clone()],
                                    Vec::new(),
                                    *span,
                                ),
                                Type::Float64 => Expr::Call(
                                    "float_to_text".to_owned(),
                                    vec![hole.clone()],
                                    Vec::new(),
                                    *span,
                                ),
                                _ => Expr::Call(
                                    TO_TEXT_CALL.to_owned(),
                                    vec![hole.clone()],
                                    Vec::new(),
                                    *span,
                                ),
                            });
                        }
                    }
                }
                let mut chain = converted.remove(0);
                for next in converted {
                    chain = Expr::Binary("+".to_owned(), Box::new(chain), Box::new(next), *span);
                }
                self.expr_with_expected(&chain, expected)
            }
            // The value a path update has just read, already on the stack.
            Expr::Call(name, _, _, _) if name == ON_STACK => {
                Ok(self.on_stack.take().expect("set_path set the type"))
            }
            Expr::Call(name, _, _, s) if name == "range" && !self.visible_functions.contains_key(name) => {
                Err(diagnostic(
                    "E_RANGE_CONTEXT",
                    "`range(...)` is only valid as the sequence of a `for` loop: `for i in range(3):`; to get a list of Ints use `list_range(start, end)` or `list_range_step(start, end, step)`",
                    *s,
                ))
            }
            Expr::Lambda(params, result, body, s, kind) => {
                if let LambdaKind::Member(group, member, captures, owner) = kind {
                    return self.group_member_value(group, *member, captures, owner, true, *s);
                }
                if matches!(kind, LambdaKind::Nested) {
                    if let Some((group, member)) = self.local_groups.get(&(s.line, s.column)).cloned()
                    {
                        let captures = self.group_captures(&group)?;
                        let owner = self.ast.name.clone();
                        return self.group_member_value(
                            &group,
                            member,
                            &Rc::new(captures),
                            &owner,
                            false,
                            *s,
                        );
                    }
                }
          let mut mentioned = Vec::new();
                let mut bound: Vec<String> =
                    params.iter().map(|(name, _, _)| name.clone()).collect();
                mentioned_in_block(body, &mut mentioned, &mut bound);
                let mut captured: Vec<(String, Type)> = Vec::new();
                for name in mentioned {
                    if bound.contains(&name) {
                        continue;
                    }
                    if let Some(local) = self.locals.get(&name) {
                        // A task belongs to the `together:` block that started it; a function
                        // that held one would carry it out of the block (and a function
                        // parameter of task type is not a valid artifact).
                        if self.type_has_task(&local.ty) {
                            return Err(diagnostic(
                                "E_FN_CLOSURE",
                                format!(
                                    "a function value cannot capture a task; `{name}` has type {:?}",
                                    local.ty
                                ),
                                *s,
                            ));
                        }
                        captured.push((name, local.ty.clone()));
                    }
                }
                let mut lifted_params: Vec<(String, Type, Span)> = captured
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.clone(), *s))
                    .collect();
                lifted_params.extend(params.iter().cloned());
                let lifted = FunctionAst {
                    name: format!("lambda@{}:{}", s.line, s.column),
                    type_params: Vec::new(),
                    params: lifted_params,
                    defaults: Vec::new(),
                    result: result.clone(),
                    body: body.clone(),
                    span: *s,
                    public: false,
                    module_id: self.ast.module_id,
                };
                let key = format!(
                    "lambda|{}|{}:{}|{}|{:?}",
                    self.ast.module_id, s.line, s.column, self.ast.name, captured
                );
                let index = match self.instance_index.get(&key) {
                    Some(index) => *index,
                    None => {
                        let mut pending = self.pending_instances.borrow_mut();
                        if !pending.iter().any(|instance| instance.key == key) {
                            pending.push(PendingInstance {
                                key,
                                symbol: String::new(),
                                types: Vec::new(),
                                lambda: Some(lifted),
                            });
                        }
                        0
                    }
                };
                for (name, _) in &captured {
                    self.expr(&Expr::Name(name.clone(), *s))?;
                }
                if captured.is_empty() {
                    self.emit(Op::MakeFn(index), *s);
                } else {
                    self.emit(Op::MakeClosure(index, captured.len()), *s);
                }
                Ok(Type::Fn(
                    params.iter().map(|(_, ty, _)| ty.clone()).collect(),
                    Box::new(result.clone()),
                ))
            }
            Expr::GenericCall(name, types, args, keywords, s) => {
                if let Some(set) =
                    self.set_builtin(name, args, keywords, Some(types), expected, *s)?
                {
                    return Ok(set);
                }
                let Some(symbol) = self
                    .visible_functions
                    .get(name)
                    .filter(|symbol| self.generics.contains_key(*symbol))
                else {
                    return Err(diagnostic(
                        "E_GENERIC_CALL",
                        format!("`{name}` is not a generic function"),
                        *s,
                    ));
                };
                let symbol = symbol.clone();
                self.generic_call(name, &symbol, Some(types), args, keywords, *s)
            }
            Expr::Call(name, args, keywords, s)
                if !self.locals.contains_key(name)
                    && self
                        .visible_functions
                        .get(name)
                        .is_some_and(|symbol| self.generics.contains_key(symbol)) =>
            {
                let symbol = self.visible_functions[name].clone();
                self.generic_call(name, &symbol, None, args, keywords, *s)
            }
            Expr::Call(name, args, keywords, s) => {
                // A local of function type is called through its value; a local of any other
                // type leaves the name to the functions and builtins as before.
                if let Some(local) = self.locals.get(name).cloned() {
                    if let Type::Fn(parameters, result) = &local.ty {
                        if !keywords.is_empty() {
                            return Err(diagnostic(
                                "E_CALL_KEYWORD",
                                format!("`{name}` is a function value, which takes its arguments by position: it has no parameter names or defaults"),
                                keywords[0].2,
                            ));
                        }
                        if args.len() != parameters.len() {
                            return Err(diagnostic(
                                "E_CALL_ARITY",
                                format!(
                                    "function value `{name}` expects {} arguments, got {}",
                                    parameters.len(),
                                    args.len()
                                ),
                                *s,
                            ));
                        }
                        for (arg, expected) in args.iter().zip(parameters.iter()) {
                            let actual = self.expr_with_expected(arg, Some(expected))?;
                            if actual != *expected {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    format!(
                                        "argument to `{name}` expects {expected:?}, got {actual:?}"
                                    ),
                                    arg.span(),
                                ));
                            }
                        }
                        self.emit(Op::Load(local.slot), *s);
                        self.emit(Op::CallFn(args.len()), *s);
                        return Ok(result.as_ref().clone());
                    }
                }
                if name == FORMAT_CALL {
                    return self.format_hole(args, *s);
                }
                if name == TO_TEXT_CALL {
                    return self.text_of(&args[0], *s);
                }
                // `assert` with a comparison or a message says more when it fails.
                if name == "assert" && keywords.is_empty() && assert_says_more(args) {
                    self.assert_with_values(args, *s)?;
                    self.emit(Op::Const(Value::Unit), *s);
                    return Ok(Type::Unit);
                }
                // These library names came after programs that declare their own.
                let yields = OWN_FIRST_BUILTINS.contains(&name.as_str())
                    && (self.visible_functions.contains_key(name)
                        || self.visible_externals.contains_key(name));
                if let Some(signature) = builtin_catalog::get(name).filter(|_| !yields) {
                    for (position, arg) in args.iter().enumerate() {
                        if let Some(parameter) = signature.parameters.get(position) {
                            if !(parameter.contains('$')
                                || parameter.contains("fn(")
                                || parameter.contains("Named")
                                || parameter == "Sized")
                            {
                                self.boundary_args
                                    .push((arg as *const Expr, boundary_label(name)));
                            }
                        }
                    }
                    if !keywords.is_empty() {
                        return Err(diagnostic(
                            "E_CALL_KEYWORD",
                            format!("builtin `{name}` takes its arguments by position"),
                            keywords[0].2,
                        ));
                    }
                    if args.len() != signature.parameters.len() {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!(
                                "builtin `{name}` expects {} arguments, got {}",
                                signature.parameters.len(),
                                args.len()
                            ),
                            *s,
                        ));
                    }
                    if let Some(result) = self.catalog_fixed_builtin(name, args, *s)? {
                        return Ok(result);
                    }
                    if let Some(result) = self.catalog_array_builtin(name, args, *s)? {
                        return Ok(result);
                    }
                    if name == "to_text" {
                        return self.text_of(&args[0], *s);
                    }
                }
                if !keywords.is_empty()
                    && [
                        "Some",
                        "Ok",
                        "Err",
                        "read_text",
                        "write_text",
                        "read_bytes",
                        "write_bytes",
                        "len",
                        "map_set",
                        "map_record_get",
                        "map_record_set",
                        "map_has",
                        "map_get",
                        "list_push",
                        "list_set",
                        "list_get",
                        "sqrt",
                        "print",
                        "eprint",
                        "http_request_with_timeout",
                    ]
                    .contains(&name.as_str())
                {
                    return Err(diagnostic(
                        "E_CALL_KEYWORD",
                        format!("builtin `{name}` takes its arguments by position"),
                        keywords[0].2,
                    ));
                }
                if name == "Some" {
                    if args.len() != 1 {
                        return Err(diagnostic("E_CALL_ARITY", "Some expects one value", *s));
                    }
                    let option_type = match expected {
                        Some(option @ Type::Option(_)) => option.clone(),
                        None if matches!(self.ast.result, Type::Option(_)) => {
                            self.ast.result.clone()
                        }
                        // With nothing else to go on, the value says which Option it is.
                        None => Type::Option(Box::new(self.expr(&args[0])?)),
                        Some(other) => {
                            return Err(diagnostic(
                                "E_OPTION_CONSTRUCTOR_CONTEXT",
                                format!(
                                    "`Some` makes an Option, but this position expects {}",
                                    type_label(other)
                                ),
                                *s,
                            ));
                        }
                    };
                    let Type::Option(item) = &option_type else {
                        unreachable!("option_type is an Option");
                    };
                    let inferred = expected.is_none() && !matches!(self.ast.result, Type::Option(_));
                    if !inferred && self.expr_with_expected(&args[0], Some(item))? != **item {
                        return Err(diagnostic(
                            "E_OPTION_CONSTRUCTOR_TYPE",
                            format!("Some value must have type {item:?}"),
                            args[0].span(),
                        ));
                    }
                    if option_type == self.ast.result {
                        self.emit(Op::MakeSome, *s);
                    } else {
                        self.call_constructor_helper("Some", &option_type, Some(item), *s)?;
                    }
                    return Ok(option_type);
                }
                if name == "Ok" || name == "Err" {
                    if args.len() != 1 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects one value"),
                            *s,
                        ));
                    }
                    let result_type = match expected {
                        Some(result @ Type::Result(_, _)) => result.clone(),
                        None if matches!(self.ast.result, Type::Result(_, _)) => {
                            self.ast.result.clone()
                        }
                        Some(other) => {
                            return Err(diagnostic(
                                "E_RESULT_CONSTRUCTOR_CONTEXT",
                                format!(
                                    "`{name}` makes a Result, but this position expects {}",
                                    type_label(other)
                                ),
                                *s,
                            ));
                        }
                        None => {
                            return Err(diagnostic(
                                "E_RESULT_CONSTRUCTOR_CONTEXT",
                                format!("cannot tell which Result type `{name}` makes here; write the type where it is bound, for example `let value: Result[Int, Text] = {name}(...)`"),
                                *s,
                            ));
                        }
                    };
                    let Type::Result(ok, err) = &result_type else {
                        unreachable!("result_type is a Result");
                    };
                    let payload_type = if name == "Ok" {
                        ok.as_ref()
                    } else {
                        err.as_ref()
                    };
                    if self.expr_with_expected(&args[0], Some(payload_type))? != *payload_type {
                        return Err(diagnostic(
                            "E_RESULT_CONSTRUCTOR_TYPE",
                            format!("{name} value must have type {payload_type:?}"),
                            args[0].span(),
                        ));
                    }
                    if result_type == self.ast.result {
                        self.emit(
                            if name == "Ok" {
                                Op::MakeOk
                            } else {
                                Op::MakeErr
                            },
                            *s,
                        );
                    } else {
                        let payload_type = payload_type.clone();
                        self.call_constructor_helper(name, &result_type, Some(&payload_type), *s)?;
                    }
                    return Ok(result_type);
                }
                if name == "parallel_map" {
                    if args.len() != 3 {
                        return Err(diagnostic("E_CALL_ARITY", "parallel_map expects a list, a unary function name, and a worker limit", *s));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "parallel_map first argument must be a List",
                                args[0].span(),
                            ))
                        }
                    };
                    self.reject_unsendable_captures(&args[1], "parallel_map")?;
                    let worker = self.function_argument(
                        &args[1],
                        (
                            "E_TYPE_ARGUMENT",
                            "parallel_map worker must be a named function or a function value",
                        ),
                        "worker function",
                    )?;
                    let worker_span = worker.span();
                    let (worker_params, worker_result) = worker.signature();
                    if worker_params.iter().any(type_contains_native_resource)
                        || type_contains_native_resource(&worker_result)
                    {
                        return Err(diagnostic(
                            "E_PARALLEL_RESOURCE",
                            "parallel workers cannot accept or return native resources",
                            worker_span,
                        ));
                    }
                    if worker_params != vec![item_type] {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "parallel_map worker must accept one item of the list's item type",
                            worker_span,
                        ));
                    }
                    if self.expr(&args[2])? != Type::Int {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "parallel_map worker limit must be Int",
                            args[2].span(),
                        ));
                    }
                    match worker.index() {
                        Some(worker_index) => self.emit(Op::ParallelMap(worker_index), *s),
                        None => self.emit(Op::HigherOrder(HigherOrderKind::ParallelMap), *s),
                    };
                    return Ok(Type::Result(
                        Box::new(Type::List(Box::new(worker_result))),
                        Box::new(Type::TaskError),
                    ));
                }
                if keywords::CHANNEL_CALLS.contains(&name.as_str())
                    && !self.visible_functions.contains_key(name)
                    && !self.locals.contains_key(name)
                {
                    if !keywords.is_empty() {
                        return Err(diagnostic(
                            "E_CALL_KEYWORD",
                            format!("{name} accepts positional arguments only"),
                            keywords[0].2,
                        ));
                    }
                    let arity = match name.as_str() {
                        "channel" | "receive" | "close" | "first_ready" | "first_value" => 1,
                        _ => 2,
                    };
                    if args.len() != arity {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects {arity} argument(s)"),
                            *s,
                        ));
                    }
                    return self.channel_builtin(name, args, expected, *s);
                }
                if keywords::TASK_CALLS.contains(&name.as_str())
                    && !self.visible_functions.contains_key(name)
                    && !self.locals.contains_key(name)
                {
                    if !keywords.is_empty() {
                        return Err(diagnostic(
                            "E_CALL_KEYWORD",
                            format!("{name} accepts positional arguments only"),
                            keywords[0].2,
                        ));
                    }
                    if name == "start" {
                        if args.len() != 2 {
                            return Err(diagnostic(
                                "E_CALL_ARITY",
                                "start expects a function name and one argument for it",
                                *s,
                            ));
                        }
                        if self.together_floors.is_empty() {
                            return Err(diagnostic(
                                "E_START_OUTSIDE_TOGETHER",
                                "start can only be used inside a `together:` block, which ends every task it starts",
                                *s,
                            ));
                        }
                        let argument_type = self.expr(&args[1])?;
                        self.reject_unsendable_captures(&args[0], "start")?;
                        let worker = self.function_argument(
                            &args[0],
                            (
                                "E_TYPE_ARGUMENT",
                                "start needs a named function or a function value to run",
                            ),
                            "task function",
                        )?;
                        let worker_span = worker.span();
                        let (worker_params, worker_result) = worker.signature();
                        if worker_params.iter().any(type_contains_native_resource)
                            || type_contains_native_resource(&worker_result)
                        {
                            return Err(diagnostic(
                                "E_PARALLEL_RESOURCE",
                                "tasks cannot accept or return native resources",
                                worker_span,
                            ));
                        }
                        if worker_params != vec![argument_type] {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "the function given to start must accept exactly the argument that follows it",
                                worker_span,
                            ));
                        }
                        if self.type_has_task(&worker_result) {
                            return Err(diagnostic(
                                "E_SCOPE_ESCAPE",
                                "a task cannot return another task",
                                worker_span,
                            ));
                        }
                        if let Some(index) = worker.index() {
                            self.emit(Op::MakeFn(index), worker_span);
                        }
                        self.emit(Op::HigherOrder(HigherOrderKind::StartTask), *s);
                        return Ok(Type::Task(Box::new(worker_result)));
                    }
                    let expected_arguments = if name == "wait" { 1 } else { 2 };
                    if args.len() != expected_arguments {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            if name == "wait" {
                                "wait expects one task"
                            } else {
                                "wait_within expects a task and a number of milliseconds"
                            },
                            *s,
                        ));
                    }
                    let Type::Task(item) = self.expr(&args[0])? else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} needs a task made by start"),
                            args[0].span(),
                        ));
                    };
                    if name == "wait_within" {
                        if self.expr(&args[1])? != Type::Int {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "wait_within milliseconds must be Int",
                                args[1].span(),
                            ));
                        }
                        self.emit(Op::TaskWaitWithin, *s);
                    } else {
                        self.emit(Op::TaskWait, *s);
                    }
                    return Ok(Type::Result(item, Box::new(Type::TaskError)));
                }
                if name == keywords::FAN_OUT_CALL {
                    if args.len() != 3 {
                        return Err(diagnostic("E_CALL_ARITY", "try_parallel_map expects a list, a unary function name, and Workers limits", *s));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "try_parallel_map first argument must be a List",
                                args[0].span(),
                            ))
                        }
                    };
                    self.reject_unsendable_captures(&args[1], "try_parallel_map")?;
                    let worker = self.function_argument(
                        &args[1],
                        (
                            "E_TYPE_ARGUMENT",
                            "try_parallel_map worker must be a named function or a function value",
                        ),
                        "worker function",
                    )?;
                    let worker_span = worker.span();
                    let (worker_params, worker_result) = worker.signature();
                    if worker_params.iter().any(type_contains_native_resource)
                        || type_contains_native_resource(&worker_result)
                    {
                        return Err(diagnostic(
                            "E_PARALLEL_RESOURCE",
                            "parallel workers cannot accept or return native resources",
                            worker_span,
                        ));
                    }
                    if worker_params != vec![item_type] {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "try_parallel_map worker must accept one item of the list's item type",
                            worker_span,
                        ));
                    }
                    if let Some(index) = worker.index() {
                        self.emit(Op::MakeFn(index), worker_span);
                    }
                    if self.expr(&args[2])? != Type::Record("Workers".into()) {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "try_parallel_map limits must be Workers(at_once, each_ms, all_ms) from std:process",
                            args[2].span(),
                        ));
                    }
                    self.emit(Op::HigherOrder(HigherOrderKind::TryParallelMap), *s);
                    return Ok(Type::List(Box::new(Type::Result(
                        Box::new(worker_result),
                        Box::new(Type::TaskError),
                    ))));
                }
                if name == "sort_by" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "sort_by expects a list and a named key function or comparator",
                            *s,
                        ));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "sort_by first argument must be a List",
                                args[0].span(),
                            ))
                        }
                    };
                    let comparator = self.function_argument(
                        &args[1],
                        (
                            "E_SORT_COMPARATOR",
                            "sort_by comparator must be a named function or a function value",
                        ),
                        "comparator",
                    )?;
                    let comparator_span = &comparator.span();
                    let (parameters, result) = comparator.signature();
                    // A named function with one parameter is a key function `(T) -> K`
                    // (artifact format 65); with two it is the comparator `(T, T) -> Int`
                    // that format 36 introduced and that keeps compiling to `SortBy`.
                    if parameters.len() == 1 {
                        if parameters != vec![item_type.clone()] {
                            return Err(diagnostic(
                                "E_SORT_KEY",
                                "sort_by key function must have type (T) -> K for the list item type",
                                *comparator_span,
                            ));
                        }
                        if !matches!(result, Type::Text | Type::Int | Type::Float64) {
                            return Err(diagnostic(
                                "E_SORT_KEY",
                                "sort_by key function must return Text, Int or Float64",
                                *comparator_span,
                            ));
                        }
                        match comparator.index() {
                            Some(index) => self.emit(Op::SortByKey(index), *s),
                            None => self.emit(Op::HigherOrder(HigherOrderKind::SortByKey), *s),
                        };
                        return Ok(Type::List(Box::new(item_type)));
                    }
                    if parameters != vec![item_type.clone(), item_type.clone()]
                        || result != Type::Int
                    {
                        return Err(diagnostic("E_SORT_COMPARATOR", "sort_by comparator must have type (T, T) -> Int for the list item type", *comparator_span));
                    }
                    match comparator.index() {
                        Some(index) => self.emit(Op::SortBy(index), *s),
                        None => self.emit(Op::HigherOrder(HigherOrderKind::SortBy), *s),
                    };
                    return Ok(Type::List(Box::new(item_type)));
                }
                if name == "sort" {
                    if args.len() != 1 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "sort expects one list of Text, Int or Float64",
                            *s,
                        ));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "sort argument must be a List",
                                args[0].span(),
                            ))
                        }
                    };
                    if !matches!(item_type, Type::Text | Type::Int | Type::Float64) {
                        return Err(diagnostic(
                            "E_SORT_KEY",
                            "sort requires a List of Text, Int or Float64; use sort_by with a key function for other items",
                            args[0].span(),
                        ));
                    }
                    self.emit(Op::SortNatural, *s);
                    return Ok(Type::List(Box::new(item_type)));
                }
                if matches!(
                    name.as_str(),
                    "map_list" | "filter_list" | "fold_list" | "any_list" | "all_list" | "try_map_list"
                ) {
                    let fold = name == "fold_list";
                    let expected_arguments = if fold { 3 } else { 2 };
                    if args.len() != expected_arguments {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects {expected_arguments} arguments"),
                            *s,
                        ));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                format!("{name} first argument must be a List"),
                                args[0].span(),
                            ))
                        }
                    };
                    let accumulator = if fold {
                        Some(self.expr(&args[1])?)
                    } else {
                        None
                    };
                    let function_position = expected_arguments - 1;
                    let function = self.function_argument(
                        &args[function_position],
                        (
                            "E_TYPE_ARGUMENT",
                            "the last argument must be a named function or a function value",
                        ),
                        "function",
                    )?;
                    let function_span = function.span();
                    let (parameters, result) = function.signature();
                    let (expected_parameters, expected_result) = match name.as_str() {
                        "map_list" | "try_map_list" => (vec![item_type.clone()], None),
                        "filter_list" | "any_list" | "all_list" => {
                            (vec![item_type.clone()], Some(Type::Bool))
                        }
                        _ => {
                            let accumulator =
                                accumulator.clone().expect("fold has an initial value");
                            (
                                vec![accumulator.clone(), item_type.clone()],
                                Some(accumulator),
                            )
                        }
                    };
                    if parameters != expected_parameters
                        || expected_result
                            .as_ref()
                            .is_some_and(|expected| *expected != result)
                    {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!(
                                "{name} function must have type {expected_parameters:?} -> {:?}",
                                expected_result.as_ref().unwrap_or(&result)
                            ),
                            function_span,
                        ));
                    }
                    if let Some(index) = function.index() {
                        self.emit(Op::MakeFn(index), function_span);
                    }
                    let (kind, result_type) = match name.as_str() {
                        "map_list" => (HigherOrderKind::MapList, Type::List(Box::new(result))),
                        "try_map_list" => (
                            HigherOrderKind::TryMapList,
                            Type::List(Box::new(Type::Result(
                                Box::new(result),
                                Box::new(Type::TaskError),
                            ))),
                        ),
                        "filter_list" => {
                            (HigherOrderKind::FilterList, Type::List(Box::new(item_type)))
                        }
                        "fold_list" => (HigherOrderKind::FoldList, result),
                        "any_list" => (HigherOrderKind::AnyList, Type::Bool),
                        _ => (HigherOrderKind::AllList, Type::Bool),
                    };
                    self.emit(Op::HigherOrder(kind), *s);
                    return Ok(result_type);
                }
                if name == "sort_by_int_key" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "sort_by_int_key expects a list and a named key function",
                            *s,
                        ));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(item) => *item,
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "sort_by_int_key first argument must be a List",
                                args[0].span(),
                            ))
                        }
                    };
                    let key = self.function_argument(
                        &args[1],
                        (
                            "E_SORT_KEY",
                            "sort_by_int_key key function must be a named function or a function value",
                        ),
                        "key function",
                    )?;
                    let key_span = &key.span();
                    let (parameters, result) = key.signature();
                    if parameters != vec![item_type.clone()] || result != Type::Int {
                        return Err(diagnostic(
                            "E_SORT_KEY",
                            "sort_by_int_key key function must have type (T) -> Int for the list item type",
                            *key_span,
                        ));
                    }
                    match key.index() {
                        Some(key_index) => self.emit(Op::SortByIntKey(key_index), *s),
                        None => self.emit(Op::HigherOrder(HigherOrderKind::SortByIntKey), *s),
                    };
                    return Ok(Type::List(Box::new(item_type)));
                }
                if name == "merge_sorted_by_int_key" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "merge_sorted_by_int_key expects sorted feeds and a named key function",
                            *s,
                        ));
                    }
                    let item_type = match self.expr(&args[0])? {
                        Type::List(feed) => match *feed {
                            Type::List(item) => *item,
                            _ => return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "merge_sorted_by_int_key first argument must be a List of Lists",
                                args[0].span(),
                            )),
                        },
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "merge_sorted_by_int_key first argument must be a List of Lists",
                                args[0].span(),
                            ))
                        }
                    };
                    let key = self.function_argument(
                        &args[1],
                        (
                            "E_SORT_KEY",
                            "merge_sorted_by_int_key key function must be a named function or a function value",
                        ),
                        "key function",
                    )?;
                    let key_span = &key.span();
                    let (parameters, result) = key.signature();
                    if parameters != vec![item_type.clone()] || result != Type::Int {
                        return Err(diagnostic(
                            "E_SORT_KEY",
                            "merge_sorted_by_int_key key function must have type (T) -> Int for the feed item type",
                            *key_span,
                        ));
                    }
                    match key.index() {
                        Some(key_index) => self.emit(Op::MergeSortedByIntKey(key_index), *s),
                        None => {
                            self.emit(Op::HigherOrder(HigherOrderKind::MergeSortedByIntKey), *s)
                        }
                    };
                    return Ok(Type::List(Box::new(item_type)));
                }
                if let Some(result) = self.list_toolkit_call(name, args, *s)? {
                    return Ok(result);
                }
                if let Some(result) =
                    self.collection_builtin(name, args, keywords, expected, *s)?
                {
                    return Ok(result);
                }
                if name == "list_get" || name == "map_get" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects a collection and a key or index"),
                            *s,
                        ));
                    }
                    let collection = self.expr(&args[0])?;
                    let item = match (&collection, name.as_str()) {
                        (Type::List(item), "list_get") => item.as_ref().clone(),
                        (Type::Map(item), "map_get") => item.as_ref().clone(),
                        (Type::IntMap(item), "map_get") => {
                            self.int_map_key(&args[1], "E_TYPE_ARGUMENT", "map_get key must be Int")?;
                            self.emit(Op::MapGetOption, *s);
                            return Ok(Type::Option(item.clone()));
                        }
                        (Type::List(_), "map_get") => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "map_get requires a Map",
                                args[0].span(),
                            ))
                        }
                        (Type::Map(_), "list_get") => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "list_get requires a List",
                                args[0].span(),
                            ))
                        }
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                format!("{name} requires a List or Map as its first argument"),
                                args[0].span(),
                            ))
                        }
                    };
                    let expected_key = if name == "list_get" {
                        Type::Int
                    } else {
                        Type::Text
                    };
                    if self.expr_with_expected(&args[1], Some(&expected_key))? != expected_key {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} key or index has an incompatible type"),
                            args[1].span(),
                        ));
                    }
                    self.emit(
                        if name == "list_get" {
                            Op::ListGetOption
                        } else {
                            Op::MapGetOption
                        },
                        *s,
                    );
                    return Ok(Type::Option(Box::new(item)));
                }
                if ["is_ok", "is_some", "unwrap", "error"].contains(&name.as_str()) {
                    if args.len() != 1 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects one Result or Option argument"),
                            *s,
                        ));
                    }
                    let argument_type = self.expr(&args[0])?;
                    return match (name.as_str(), argument_type) {
                        ("is_ok", Type::Result(_, _)) => {
                            self.emit(Op::IsOk, *s);
                            Ok(Type::Bool)
                        }
                        ("is_some", Type::Option(_)) => {
                            self.emit(Op::IsSome, *s);
                            Ok(Type::Bool)
                        }
                        ("unwrap", Type::Result(ok, _)) | ("unwrap", Type::Option(ok)) => {
                            self.emit(Op::Unwrap, *s);
                            Ok(*ok)
                        }
                        ("error", Type::Result(_, err)) => {
                            self.emit(Op::GetError, *s);
                            Ok(*err)
                        }
                        _ => Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} does not accept this value"),
                            args[0].span(),
                        )),
                    };
                }
                if name == "len" {
                    if args.len() != 1 {
                        return Err(diagnostic("E_CALL_ARITY", "len expects one argument", *s));
                    }
                    let counted = self.expr(&args[0])?;
                    if set_item(&counted).is_some() {
                        self.set_keys(&counted, *s);
                    } else if !matches!(
                        counted,
                        Type::List(_) | Type::Map(_) | Type::IntMap(_) | Type::Bytes | Type::Text
                    ) {
                        let help = if matches!(counted, Type::Array(_)) {
                            "\nhelp: for an Array, `array_shape(value)` gives the length of each dimension and `array_to_list(value)` gives a List"
                        } else {
                            ""
                        };
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("len expects a List, Map, Bytes, or Text{help}"),
                            args[0].span(),
                        ));
                    }
                    self.emit(Op::Length, *s);
                    return Ok(Type::Int);
                }
                if name == "map_set" {
                    if args.len() != 3 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "map_set expects a Map, Text key, and value",
                            *s,
                        ));
                    }
                    let map_type = self.expr(&args[0])?;
                    if let Type::IntMap(item) = map_type {
                        self.int_map_key(&args[1], "E_TYPE_ARGUMENT", "map_set key must be Int")?;
                        if self.expr_with_expected(&args[2], Some(item.as_ref()))? != *item {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                "map_set value must match the Map value type",
                                args[2].span(),
                            ));
                        }
                        self.emit(Op::MapSet, *s);
                        return Ok(Type::IntMap(item));
                    }
                    let Type::Map(item) = map_type else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "map_set first argument must be a Map",
                            args[0].span(),
                        ));
                    };
                    if self.expr(&args[1])? != Type::Text {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "map_set key must be Text",
                            args[1].span(),
                        ));
                    }
                    if self.expr_with_expected(&args[2], Some(item.as_ref()))? != *item {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "map_set value must match the Map value type",
                            args[2].span(),
                        ));
                    }
                    self.emit(Op::MapSet, *s);
                    return Ok(Type::Map(item));
                }
                if name == "map_record_get" || name == "map_record_set" {
                    let is_get = name == "map_record_get";
                    if !(if is_get {
                        [3, 4].contains(&args.len())
                    } else {
                        [4, 5].contains(&args.len())
                    }) {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            if name == "map_record_get" {
                                "map_record_get expects a Map, one or two Text keys, and a literal field name"
                            } else {
                                "map_record_set expects a Map, one or two Text keys, a literal field name, and a value"
                            },
                            *s,
                        ));
                    }
                    let nested = if is_get {
                        args.len() == 4
                    } else {
                        args.len() == 5
                    };
                    let map_type = self.expr(&args[0])?;
                    let Type::Map(item_type) = map_type else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} first argument must be a Map of records"),
                            args[0].span(),
                        ));
                    };
                    let record_type = if nested {
                        let Type::Map(record_type) = item_type.as_ref() else {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                format!("{name} nested key form requires a Map of Maps of records"),
                                args[0].span(),
                            ));
                        };
                        record_type.as_ref()
                    } else {
                        item_type.as_ref()
                    };
                    let Type::Record(record_name) = record_type else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} requires a Map of records or a nested Map of records"),
                            args[0].span(),
                        ));
                    };
                    if self.expr_with_expected(&args[1], Some(&Type::Text))? != Type::Text {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} key must be Text"),
                            args[1].span(),
                        ));
                    }
                    if nested && self.expr_with_expected(&args[2], Some(&Type::Text))? != Type::Text
                    {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("{name} nested key must be Text"),
                            args[2].span(),
                        ));
                    }
                    let field_arg = if nested { 3 } else { 2 };
                    let Expr::Text(field_name, field_span) = &args[field_arg] else {
                        return Err(diagnostic(
                            "E_FIELD_LITERAL",
                            format!("{name} field name must be a Text literal"),
                            args[field_arg].span(),
                        ));
                    };
                    let Some((record_index, record)) = self
                        .records
                        .iter()
                        .enumerate()
                        .find(|(_, record)| record.name == *record_name)
                    else {
                        return Err(diagnostic(
                            "E_TYPE_UNKNOWN",
                            format!("unknown record type `{record_name}`"),
                            *field_span,
                        ));
                    };
                    let Some((field_index, (_, field_type, _))) = record
                        .fields
                        .iter()
                        .enumerate()
                        .find(|(_, (name, _, _))| name == field_name)
                    else {
                        return Err(unknown_field(record, field_name, *field_span));
                    };
                    if is_get {
                        self.emit(Op::MapRecordGet(record_index, field_index, nested), *s);
                        return Ok(field_type.clone());
                    }
                    let value_arg = field_arg + 1;
                    if self.expr_with_expected(&args[value_arg], Some(field_type))? != *field_type {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("map_record_set value must match `{record_name}.{field_name}`"),
                            args[value_arg].span(),
                        ));
                    }
                    self.emit(Op::MapRecordSet(record_index, field_index, nested), *s);
                    return Ok(Type::Map(item_type));
                }
                if name == "list_push" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "list_push expects a List and a value",
                            *s,
                        ));
                    }
                    let list_type = self.expr(&args[0])?;
                    let Type::List(item) = list_type else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_push first argument must be a List",
                            args[0].span(),
                        ));
                    };
                    if self.expr_with_expected(&args[1], Some(item.as_ref()))? != *item {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_push value must match the List item type",
                            args[1].span(),
                        ));
                    }
                    self.emit(Op::ListPush, *s);
                    return Ok(Type::List(item));
                }
                if name == "list_set" {
                    if args.len() != 3 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "list_set expects a List, Int index, and value",
                            *s,
                        ));
                    }
                    let list_type = self.expr(&args[0])?;
                    let Type::List(item) = list_type else {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_set first argument must be a List",
                            args[0].span(),
                        ));
                    };
                    if self.expr(&args[1])? != Type::Int {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_set index must be Int",
                            args[1].span(),
                        ));
                    }
                    if self.expr_with_expected(&args[2], Some(item.as_ref()))? != *item {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "list_set value must match the List item type",
                            args[2].span(),
                        ));
                    }
                    self.emit(Op::ListSet, *s);
                    return Ok(Type::List(item));
                }
                if name == "map_has" {
                    if args.len() != 2 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "map_has expects a Map and Text key",
                            *s,
                        ));
                    }
                    let has_type = self.expr(&args[0])?;
                    if matches!(has_type, Type::IntMap(_)) {
                        self.int_map_key(&args[1], "E_TYPE_ARGUMENT", "map_has key must be Int")?;
                        self.emit(Op::MapHas, *s);
                        return Ok(Type::Bool);
                    }
                    if !matches!(has_type, Type::Map(_)) {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "map_has first argument must be a Map",
                            args[0].span(),
                        ));
                    }
                    if self.expr(&args[1])? != Type::Text {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "map_has key must be Text",
                            args[1].span(),
                        ));
                    }
                    self.emit(Op::MapHas, *s);
                    return Ok(Type::Bool);
                }
                if name == "print" {
                    return Err(diagnostic(
                        "E_PRINT_VALUE",
                        "print is a statement and cannot be used as a value",
                        *s,
                    ));
                }
                if self.record_generics.contains_key(name.as_str()) && self.visible_records.contains(name) {
                    return self.generic_record_call(name, args, keywords, *s);
                }
                if let Some((record_index, record)) =
                    self.records.iter().enumerate().find(|(_, record)| {
                        record.name == *name
                            && (self.visible_records.contains(name) || is_instance_name(name))
                    })
                {
                    if record.module_id != self.ast.module_id && !record.private_fields.is_empty() {
                        return Err(diagnostic(
                            "E_FIELD_PRIVATE",
                            format!("record `{name}` has private fields, so it is built only by functions in the module that declares it"),
                            *s,
                        ));
                    }
                    let field_names: Vec<&str> =
                        record.fields.iter().map(|(field, _, _)| field.as_str()).collect();
                    let ordered = order_record_arguments(name, &field_names, args, keywords, *s)?;
                    for (argument, (_, expected, _)) in ordered.iter().copied().zip(&record.fields) {
                        let actual = self.expr_with_expected(argument, Some(expected))?;
                        if actual != *expected {
                            return Err(diagnostic(
                                "E_TYPE_ARGUMENT",
                                format!("field of `{name}` expects {expected:?}, got {actual:?}"),
                                argument.span(),
                            ));
                        }
                    }
                    self.emit(Op::MakeRecord(record_index, ordered.len()), *s);
                    return Ok(Type::Record(name.clone()));
                }
                let (index, params, parameter_names, result, external, host) = if let Some(symbol) =
                    self.visible_functions.get(name)
                {
                    let Some((index, params, result)) = self.signatures.get(symbol).cloned() else {
                        return Err(diagnostic(
                            "E_NAME_UNKNOWN",
                            format!("unknown function `{name}`"),
                            *s,
                        ));
                    };
                    (index, params, None, result, false, false)
                } else if let Some(symbol) = self.visible_externals.get(name) {
                    let Some((index, params, result, kind)) =
                        self.external_signatures.get(symbol).cloned()
                    else {
                        return Err(diagnostic(
                            "E_NAME_UNKNOWN",
                            format!("unknown external function `{name}`"),
                            *s,
                        ));
                    };
                    let (names, types): (Vec<_>, Vec<_>) = params.into_iter().unzip();
                    (
                        index,
                        types,
                        Some(names),
                        result,
                        true,
                        kind == ExternalKind::Host,
                    )
                } else if self.visible_constants.contains_key(name) {
                    return Err(diagnostic(
                        "E_NAME_UNKNOWN",
                        format!("`{name}` is a constant, not a function"),
                        *s,
                    ));
                } else if let Some(error) = type_forms::type_called(name, *s) {
                    return Err(error);
                } else {
                    let mut candidates: Vec<&str> = builtin_catalog::names()
                        .filter(|builtin| {
                            !builtin.starts_with("native_") || name.starts_with("native_")
                        })
                        .collect();
                    candidates.extend(["map_record_get", "map_record_set"]);
                    let own: Vec<&str> = self
                        .visible_functions
                        .keys()
                        .chain(self.visible_externals.keys())
                        .map(String::as_str)
                        .collect();
                    candidates.extend(own);
                    return Err(diagnostic(
                        "E_NAME_UNKNOWN",
                        format!("unknown function `{name}`"),
                        *s,
                    )
                    .with_suggestions({
                        let familiar =
                            familiar_names(name, &|wanted| candidates.contains(&wanted));
                        let variants = self.variants_holding(name);
                        if !variants.is_empty() {
                            variants
                        } else if familiar.is_empty() {
                            suggest_names(name, &candidates)
                        } else {
                            familiar
                        }
                    }));
                };
                if host && !keywords.is_empty() {
                    return Err(diagnostic(
                        "E_EXTERN_HOST_KEYWORD",
                        format!(
                            "host function `{name}` takes positional arguments only; remove `{}=`",
                            keywords[0].0
                        ),
                        keywords[0].2,
                    ));
                }
                if !external {
                    return self.user_call(name, index, &params, result, args, keywords, *s);
                }
                if host && args.len() != params.len() {
                    return Err(diagnostic(
                        "E_CALL_ARITY",
                        format!(
                            "function `{name}` expects {} arguments, got {}",
                            params.len(),
                            args.len()
                        ),
                        *s,
                    ));
                }
                if external && !host && args.len() > params.len() {
                    return Err(diagnostic(
                        "E_CALL_ARITY",
                        format!(
                            "Python function `{name}` accepts at most {} declared arguments",
                            params.len()
                        ),
                        *s,
                    ));
                }
                for (position, arg) in args.iter().enumerate() {
                    let expected = &params[position];
                    let actual = self.expr_with_expected(arg, Some(expected))?;
                    if actual != *expected {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("argument to `{name}` expects {expected:?}, got {actual:?}"),
                            arg.span(),
                        ));
                    }
                }
                let mut keyword_names = std::collections::HashSet::new();
                for (keyword, value, span) in keywords {
                    let parameter_index = parameter_names
                        .as_ref()
                        .and_then(|names| names.iter().position(|name| name == keyword))
                        .ok_or_else(|| diagnostic(
                            "E_PYTHON_KEYWORD",
                            format!("`{keyword}` is not a declared parameter of Python function `{name}`"),
                            *span,
                        ))?;
                    if !keyword_names.insert(keyword.as_str()) {
                        return Err(diagnostic(
                            "E_PYTHON_KEYWORD_DUPLICATE",
                            format!("Python parameter `{keyword}` is supplied more than once"),
                            *span,
                        ));
                    }
                    if parameter_index < args.len() {
                        return Err(diagnostic(
                            "E_PYTHON_KEYWORD_DUPLICATE",
                            format!(
                                "Python parameter `{keyword}` is supplied positionally and by name"
                            ),
                            *span,
                        ));
                    }
                    let expected = &params[parameter_index];
                    let actual = self.expr_with_expected(value, Some(expected))?;
                    if actual != *expected {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            format!("argument `{keyword}` to `{name}` expects {expected:?}, got {actual:?}"),
                            value.span(),
                        ));
                    }
                }
                let op = if host {
                    Op::HostCall(index, args.len())
                } else {
                    if keywords.is_empty() && args.len() == params.len() {
                        Op::PythonCall(index, args.len())
                    } else {
                        Op::PythonCallKw(
                            index,
                            args.len(),
                            keywords.iter().map(|(name, _, _)| name.clone()).collect(),
                        )
                    }
                };
                self.emit(op, *s);
                Ok(result)
            }
        }
    }
    /// Refuses what a constant's value may not hold: anything that is not a literal, an earlier
    /// constant, or an operation, list, map, record or variant made of those.
    fn constant_value(&self, expression: &Expr) -> Result<(), Diagnostic> {
        let refuse = |what: String, span: Span| {
            Err(diagnostic(
                "E_CONST_VALUE",
                format!("{what}; a constant or default value is built from literals and constants, with no function calls"),
                span,
            ))
        };
        match expression {
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::Text(..) => Ok(()),
            Expr::Name(name, span) => {
                if name != "None"
                    && !self.visible_constants.contains_key(name)
                    && (self.visible_functions.contains_key(name)
                        || self.visible_externals.contains_key(name))
                {
                    return refuse(format!("`{name}` is a function"), *span);
                }
                Ok(())
            }
            Expr::Unary(_, inner, _) | Expr::Field(inner, _, _) => self.constant_value(inner),
            Expr::Binary(_, left, right, _) | Expr::Index(left, right, _) => {
                self.constant_value(left)?;
                self.constant_value(right)
            }
            Expr::List(items, _) => items.iter().try_for_each(|item| self.constant_value(item)),
            Expr::Map(pairs, _) => pairs.iter().try_for_each(|(key, value)| {
                self.constant_value(key)?;
                self.constant_value(value)
            }),
            Expr::Interpolated(parts, _) => parts.iter().try_for_each(|part| match part {
                FormatPart::Hole(inner) => self.constant_value(inner),
                FormatPart::Literal(_) => Ok(()),
            }),
            Expr::Call(name, args, keywords, span) => {
                let constructor = matches!(
                    name.as_str(),
                    "Some" | "Ok" | "Err" | SLICE | TUPLE | UNIT_VALUE | FORMAT_CALL
                ) || (matches!(name.as_str(), "set_of" | "set_new")
                    && !self.has_own(name))
                    || self.record_generics.contains_key(name.as_str())
                    || self.records.iter().any(|record| record.name == *name);
                if !constructor {
                    return refuse(format!("`{name}` is a function call"), *span);
                }
                args.iter().try_for_each(|arg| self.constant_value(arg))?;
                keywords
                    .iter()
                    .try_for_each(|(_, value, _)| self.constant_value(value))
            }
            Expr::GenericCall(name, _, args, keywords, _)
                if matches!(name.as_str(), "set_of" | "set_new") && !self.has_own(name) =>
            {
                args.iter().try_for_each(|arg| self.constant_value(arg))?;
                keywords
                    .iter()
                    .try_for_each(|(_, value, _)| self.constant_value(value))
            }
            Expr::GenericCall(name, _, _, _, span) => {
                refuse(format!("`{name}` is a function call"), *span)
            }
            Expr::Lambda(_, _, _, span, _) => refuse("this is a function".to_owned(), *span),
            Expr::Try(_, span) => refuse("`?` returns from a function".to_owned(), *span),
        }
    }

    /// The literal a constant is, when it is one: a number, text or `Bool`, a negated number, or
    /// another constant that is one.
    fn constant(&mut self, name: &str, symbol: &str, span: Span) -> Result<Type, Diagnostic> {
        let constants = self.constants;
        let Some(constant) = constants.get(symbol) else {
            return Err(diagnostic(
                "E_CONST_ORDER",
                format!("`{name}` is used before it is declared; a constant may use the constants declared above it"),
                span,
            ));
        };
        self.emit_value(&constant.ty, &constant.value, span);
        Ok(constant.ty.clone())
    }

    /// Puts a value built at compile time on the stack. Scalars and short texts are written
    /// into the instruction; anything larger is one shared constant.
    fn emit_value(&mut self, ty: &Type, value: &Value, span: Span) {
        let inline = match value {
            Value::Int(_) | Value::Float64(_) | Value::Bool(_) | Value::Unit => true,
            Value::Text(text) => text.len() <= 64,
            _ => false,
        };
        if inline {
            self.emit(Op::Const(value.clone()), span);
        } else {
            self.emit(
                Op::Constant(Box::new(guion_model::Constant::new(
                    ty.clone(),
                    value.clone(),
                ))),
                span,
            );
        }
    }

    /// Works out a constant or default value as the module `module_id` sees it: compiles the
    /// expression and runs it in the interpreter, so that its results and errors are the
    /// runtime's own. Answers its type, and its value when the type is `expected`.
    fn fold(
        &self,
        module_id: usize,
        value: &Expr,
        expected: Option<&Type>,
    ) -> Result<(Type, Option<Value>), Diagnostic> {
        let probe = FunctionAst {
            name: "constant".into(),
            type_params: Vec::new(),
            params: Vec::new(),
            defaults: Vec::new(),
            result: Type::Unit,
            body: Vec::new(),
            span: value.span(),
            public: false,
            module_id,
        };
        let mut folder = FnCompiler {
            ast: &probe,
            visible_functions: &self.views.functions[&module_id],
            visible_externals: &self.views.externals[&module_id],
            visible_constants: &self.views.constants[&module_id],
            visible_records: &self.views.scopes[&module_id].records,
            folding: true,
            signatures: self.signatures,
            external_signatures: self.external_signatures,
            records: self.records,
            constants: self.constants,
            views: self.views,
            declarations: self.declarations,
            standard_functions: self.standard_functions,
            generics: self.generics,
            instance_index: self.instance_index,
            pending_instances: self.pending_instances,
            record_generics: self.record_generics,
            record_apps: self.record_apps,
            pending_records: self.pending_records,
            locals: Locals::default(),
            next_local: 0,
            code: Vec::new(),
            loops: Vec::new(),
            boundary_args: Vec::new(),
            together_floors: Vec::new(),
            split_targets: HashSet::new(),
            on_stack: None,
            local_groups: HashMap::new(),
        };
        folder.constant_value(value)?;
        let actual = folder.expr_with_expected(value, expected)?;
        if expected.is_some_and(|expected| *expected != actual) {
            return Ok((actual, None));
        }
        folder.emit(Op::Return, value.span());
        // A record this value needs is still to be made: this pass is thrown away.
        if !self.pending_records.borrow().is_empty() {
            return Ok((actual, Some(Value::Unit)));
        }
        let result =
            self.run_constant(actual.clone(), folder.next_local, folder.code, value.span())?;
        Ok((actual, Some(result)))
    }

    fn run_constant(
        &self,
        ty: Type,
        local_count: usize,
        code: Vec<Instruction>,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: String::new(),
            sources: Vec::new(),
            entry: "constant".into(),
            functions: vec![Function {
                name: "constant".into(),
                parameters: Vec::new(),
                result: ty,
                local_count,
                code,
            }],
            externals: Vec::new(),
            records: self.views.record_definitions.to_vec(),
        });
        let limits = VmLimits::default();
        let mut host = ConstantHost::new(Arc::clone(&artifact), limits);
        let budget = Arc::new(Budget::new(
            CONSTANT_STEPS,
            limits.allocation_limit_bytes,
            CancellationToken::new(),
            None,
        ));
        let value = run_frames(
            &mut host,
            new_vm_frame(&artifact, 0, Vec::new(), 0, None),
            budget,
        )
        .map_err(|error| {
            diagnostic(
                &error.code,
                format!("{} in a constant", error.message),
                error.trace.first().copied().unwrap_or(span),
            )
        })?;
        constant_size(&value, &limits, span)?;
        Ok(shared_form(&value))
    }

    /// `Some`, `None`, `Ok` and `Err` build a value of the enclosing function's result type
    /// directly: the bytecode verifier types `MakeSome` and the rest by that result. Anywhere
    /// else, such as `Ok(None)` in a function returning `Result[Option[T], E]` or `Some(1)` as a
    /// record field, the value comes from a hidden helper the compiler makes once per type:
    /// `fn() -> Option[T]: return None`, `fn(value: T) -> Option[T]: return Some(value)`, and so
    /// on. The payload, if any, is already on the stack; this emits the call.
    fn call_constructor_helper(
        &mut self,
        constructor: &str,
        ty: &Type,
        payload: Option<&Type>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        // A constant is run by itself, where the value is built directly.
        if self.folding {
            let op = match constructor {
                "None" => Op::MakeNone,
                "Some" => Op::MakeSome,
                "Ok" => Op::MakeOk,
                _ => Op::MakeErr,
            };
            self.emit(op, span);
            return Ok(());
        }
        if self.type_has_task(ty) {
            return Err(diagnostic(
                "E_SCOPE_ESCAPE",
                format!("a task belongs to its `together:` block and cannot be wrapped in `{constructor}`"),
                span,
            ));
        }
        let module_id = self.ast.module_id;
        let key = format!("constructor|{module_id}|{constructor}|{ty:?}");
        let index = match self.instance_index.get(&key) {
            Some(index) => *index,
            None => {
                let mut pending = self.pending_instances.borrow_mut();
                if !pending.iter().any(|instance| instance.key == key) {
                    let (params, value) = match payload {
                        None => (Vec::new(), Expr::Name(constructor.to_owned(), span)),
                        Some(payload) => (
                            vec![("value".to_owned(), payload.clone(), span)],
                            Expr::Call(
                                constructor.to_owned(),
                                vec![Expr::Name("value".to_owned(), span)],
                                Vec::new(),
                                span,
                            ),
                        ),
                    };
                    pending.push(PendingInstance {
                        key,
                        symbol: String::new(),
                        types: Vec::new(),
                        // `lambda@` marks it as hidden, like a lifted closure.
                        lambda: Some(FunctionAst {
                            name: format!("lambda@{constructor}/{}", type_label(ty)),
                            type_params: Vec::new(),
                            params,
                            defaults: Vec::new(),
                            result: ty.clone(),
                            body: vec![Stmt::Return(Some(value), span)],
                            span,
                            public: false,
                            module_id,
                        }),
                    });
                }
                0
            }
        };
        self.emit(Op::Call(index, usize::from(payload.is_some())), span);
        Ok(())
    }
    /// A call by name to a function that is not generic: arguments by position and by name,
    /// defaults for the rest.
    #[allow(clippy::too_many_arguments)]
    fn user_call(
        &mut self,
        name: &str,
        index: usize,
        params: &[Type],
        result: Type,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let symbol = self.visible_functions[name].clone();
        let declarations = self.declarations;
        let function = declarations[&symbol];
        let given = plan_arguments(name, function, args, keywords, span)?;
        let in_place = arguments_in_place(&given);
        let mut temporaries = vec![None; params.len()];
        let standard = self.standard_functions.contains(&symbol);
        for &(position, argument) in &given {
            let expected = &params[position];
            let actual = self.expr_with_expected(argument, Some(expected))?;
            if actual != *expected {
                if standard && self.type_has_task(&actual) {
                    return Err(diagnostic(
                        "E_SCOPE_ESCAPE",
                        format!(
                            "a task belongs to its `together:` block and cannot cross the standard-library function `{name}`"
                        ),
                        argument.span(),
                    ));
                }
                if standard && self.type_has_fn(&actual) && !self.type_has_fn(expected) {
                    return Err(diagnostic(
                        "E_FN_NOT_SERIALIZABLE",
                        format!(
                            "a type that holds a function value cannot cross the standard-library function `{name}`"
                        ),
                        argument.span(),
                    ));
                }
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("argument to `{name}` expects {expected:?}, got {actual:?}"),
                    argument.span(),
                ));
            }
            if !in_place {
                temporaries[position] = Some(self.set_aside(argument.span()));
            }
        }
        self.finish_arguments(&symbol, function, params, &temporaries, &given, span)?;
        self.emit(Op::Call(index, params.len()), span);
        Ok(result)
    }

    /// Moves the value on the stack to a hidden local of its own.
    fn set_aside(&mut self, span: Span) -> usize {
        let slot = self.next_local;
        self.next_local += 1;
        self.emit(Op::Store(slot), span);
        slot
    }

    /// Completes the arguments of a call in parameter order. Given arguments that are not yet on
    /// the stack come from their hidden locals; a parameter that was not given gets its default.
    fn finish_arguments(
        &mut self,
        symbol: &str,
        function: &FunctionAst,
        params: &[Type],
        temporaries: &[Option<usize>],
        given: &[(usize, &Expr)],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let in_place = arguments_in_place(given);
        for position in 0..params.len() {
            if let Some(slot) = temporaries[position] {
                self.emit(Op::Load(slot), span);
                self.clear_local(slot, span);
            } else if !(in_place && position < given.len()) {
                self.default_value(symbol, function, position, &params[position], span)?;
            }
        }
        Ok(())
    }

    /// Puts the default value of a parameter on the stack, as the module that declares the
    /// function sees it.
    fn default_value(
        &mut self,
        symbol: &str,
        function: &FunctionAst,
        position: usize,
        ty: &Type,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let key = format!("{symbol}|{position}|{ty:?}");
        let cached = self.views.defaults.borrow().get(&key).cloned();
        let value = match cached {
            Some(value) => value,
            None => {
                let written = function.defaults[position]
                    .as_ref()
                    .expect("the plan requires a default");
                let (actual, value) = self.fold(function.module_id, written, Some(ty))?;
                let Some(value) = value else {
                    return Err(default_type_error(
                        &function.params[position].0,
                        &actual,
                        ty,
                        written.span(),
                    ));
                };
                self.views.defaults.borrow_mut().insert(key, value.clone());
                value
            }
        };
        self.emit_value(ty, &value, span);
        Ok(())
    }

    /// Checks each default value of the function being compiled against its parameter's type.
    fn check_defaults(&mut self) -> Result<(), Diagnostic> {
        let function = self.ast;
        for (default, (parameter, expected, _)) in function.defaults.iter().zip(&function.params) {
            let Some(value) = default else { continue };
            let mut names = Vec::new();
            mentioned_names(value, &mut names);
            if let Some(used) = names.iter().find(|name| {
                !self.visible_constants.contains_key(name.as_str())
                    && function.params.iter().any(|(other, _, _)| other == *name)
            }) {
                return Err(diagnostic(
                    "E_CONST_VALUE",
                    format!("a default value cannot use parameter `{used}`: it is built from literals and constants"),
                    value.span(),
                ));
            }
            let (actual, folded) = self.fold(function.module_id, value, Some(expected))?;
            if folded.is_none() {
                return Err(default_type_error(
                    parameter,
                    &actual,
                    expected,
                    value.span(),
                ));
            }
        }
        Ok(())
    }

    /// Compiles a call to a generic function: binds its type parameters from the written type
    /// arguments or from the argument types, and calls the instance for those types.
    fn generic_call(
        &mut self,
        name: &str,
        symbol: &str,
        explicit: Option<&[Type]>,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let generics = self.generics;
        let generic = &generics[symbol];
        let given = plan_arguments(name, generic, args, keywords, span)?;
        let in_place = arguments_in_place(&given);
        let mut temporaries = vec![None; generic.params.len()];
        let mut bindings: HashMap<String, Type> = HashMap::new();
        if let Some(types) = explicit {
            if types.len() != generic.type_params.len() {
                return Err(diagnostic(
                    "E_GENERIC_ARITY",
                    format!(
                        "`{name}` has {} type parameter(s), got {} type argument(s)",
                        generic.type_params.len(),
                        types.len()
                    ),
                    span,
                ));
            }
            for (parameter, ty) in generic.type_params.iter().zip(types) {
                bindings.insert(parameter.clone(), ty.clone());
            }
        }
        for &(position, argument) in &given {
            let (parameter_name, parameter_type, _) = &generic.params[position];
            let expected =
                explicit.map(|_| mangle_applied(&substitute_type(parameter_type, &bindings)));
            let actual = self.expr_with_expected(argument, expected.as_ref())?;
            if explicit.is_none()
                && !unify_type(
                    parameter_type,
                    &actual,
                    &generic.type_params,
                    &mut bindings,
                    self.record_apps,
                )
            {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!(
                        "argument `{parameter_name}` to `{name}` has type {actual:?}, which does not fit {parameter_type:?} with the other arguments"
                    ),
                    argument.span(),
                ));
            }
            let wanted = mangle_applied(&substitute_type(parameter_type, &bindings));
            if wanted != actual {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!("argument to `{name}` expects {wanted:?}, got {actual:?}"),
                    argument.span(),
                ));
            }
            if !in_place {
                temporaries[position] = Some(self.set_aside(argument.span()));
            }
        }
        let mut types = Vec::new();
        for parameter in &generic.type_params {
            let Some(ty) = bindings.get(parameter) else {
                return Err(diagnostic(
                    "E_GENERIC_INFER",
                    format!(
                        "cannot tell what `{parameter}` is in this call to `{name}`; write it: `{name}[Int](...)`"
                    ),
                    span,
                ));
            };
            types.push(ty.clone());
        }
        let parameters: Vec<Type> = generic
            .params
            .iter()
            .map(|(_, ty, _)| mangle_applied(&substitute_type(ty, &bindings)))
            .collect();
        self.finish_arguments(symbol, generic, &parameters, &temporaries, &given, span)?;
        let key = format!("{symbol}|{types:?}");
        let index = match self.instance_index.get(&key) {
            Some(index) => *index,
            None => {
                let mut pending = self.pending_instances.borrow_mut();
                if !pending.iter().any(|instance| instance.key == key) {
                    pending.push(PendingInstance {
                        key,
                        symbol: symbol.to_owned(),
                        types: types.clone(),
                        lambda: None,
                    });
                }
                0
            }
        };
        self.emit(Op::Call(index, generic.params.len()), span);
        Ok(mangle_applied(&substitute_type(&generic.result, &bindings)))
    }
    /// `Pair(1, "a")`: a call to a generic record names no type arguments, so they come from
    /// the arguments, the way a generic function's do.
    fn generic_record_call(
        &mut self,
        name: &str,
        args: &[Expr],
        keywords: &[(String, Expr, Span)],
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let template = &self.record_generics[name];
        if template.module_id != self.ast.module_id && !template.private_fields.is_empty() {
            return Err(diagnostic(
                "E_FIELD_PRIVATE",
                format!("record `{name}` has private fields, so it is built only by functions in the module that declares it"),
                span,
            ));
        }
        let field_names: Vec<&str> = template
            .fields
            .iter()
            .map(|(field, _, _)| field.as_str())
            .collect();
        let ordered = order_record_arguments(name, &field_names, args, keywords, span)?;
        let mut bindings: HashMap<String, Type> = HashMap::new();
        for (argument, (field, field_type, _)) in ordered.iter().copied().zip(&template.fields) {
            let actual = self.expr(argument)?;
            if !unify_type(
                field_type,
                &actual,
                &template.type_params,
                &mut bindings,
                self.record_apps,
            ) || mangle_applied(&substitute_type(field_type, &bindings)) != actual
            {
                return Err(diagnostic(
                    "E_TYPE_ARGUMENT",
                    format!(
                        "field `{field}` of `{name}` has type {actual:?}, which does not fit {field_type:?} with the other fields; write the type arguments, `{name}[...](...)`"
                    ),
                    argument.span(),
                ));
            }
        }
        let mut types = Vec::new();
        for parameter in &template.type_params {
            let Some(ty) = bindings.get(parameter) else {
                return Err(diagnostic(
                    "E_GENERIC_INFER",
                    format!(
                        "cannot tell what `{parameter}` is in this call to `{name}`; write it: `{name}[Int](...)`"
                    ),
                    span,
                ));
            };
            types.push(ty.clone());
        }
        let (instance, index) = self.generic_record_instance(name, types);
        self.emit(Op::MakeRecord(index, ordered.len()), span);
        Ok(Type::Record(instance))
    }

    /// The name of `Name[types]` and its record index, or index 0 while the instance is still to be
    /// made: the pass that finds it missing reports it and the compile runs again.
    fn generic_record_instance(&self, name: &str, types: Vec<Type>) -> (String, usize) {
        let instance = record_instance_name(name, &types);
        let index = match self.record_index_of(&instance) {
            Some(index) => index,
            None => {
                let mut pending = self.pending_records.borrow_mut();
                if !pending.iter().any(|(base, arguments)| {
                    base == name && record_instance_name(base, arguments) == instance
                }) {
                    pending.push((name.to_owned(), types));
                }
                0
            }
        };
        (instance, index)
    }

    /// Finds the nested functions of one block that reach themselves by name: a function that
    /// mentions its own name, or functions declared next to each other that mention one another.
    /// Each such set is a group (see `LambdaKind::Member`); a nested function that does not
    /// is an ordinary closure.
    fn register_local_groups(&mut self, body: &[Stmt]) {
        let definition = |statement: &Stmt| match statement {
            Stmt::Let(
                name,
                _,
                None,
                Expr::Lambda(params, result, fn_body, span, LambdaKind::Nested),
                _,
            ) => {
                let mut mentioned = Vec::new();
                let mut bound: Vec<String> =
                    params.iter().map(|(name, _, _)| name.clone()).collect();
                mentioned_in_block(fn_body, &mut mentioned, &mut bound);
                Some(LocalFnDef {
                    name: name.clone(),
                    params: params.clone(),
                    result: result.clone(),
                    body: fn_body.clone(),
                    span: *span,
                    mentioned,
                    bound,
                })
            }
            _ => None,
        };
        let mut at = 0;
        while at < body.len() {
            let mut run: Vec<LocalFnDef> = Vec::new();
            while let Some(def) = body.get(at).and_then(definition) {
                run.push(def);
                at += 1;
            }
            if run.is_empty() {
                at += 1;
                continue;
            }
            let count = run.len();
            let mut reach = vec![vec![false; count]; count];
            for (from, def) in run.iter().enumerate() {
                for (to, other) in run.iter().enumerate() {
                    reach[from][to] =
                        def.mentioned.contains(&other.name) && !def.bound.contains(&other.name);
                }
            }
            for through in 0..count {
                for from in 0..count {
                    for to in 0..count {
                        if reach[from][through] && reach[through][to] {
                            reach[from][to] = true;
                        }
                    }
                }
            }
            // A function that mentions itself or a sibling declared after it needs the group, as
            // does every function on a cycle; a call back to an earlier sibling that does not
            // come back is an ordinary closure capture.
            let mut component: Vec<usize> = (0..count).collect();
            fn root(component: &mut [usize], mut at: usize) -> usize {
                while component[at] != at {
                    component[at] = component[component[at]];
                    at = component[at];
                }
                at
            }
            let mut in_group = vec![false; count];
            for from in 0..count {
                for to in 0..count {
                    let forward = from <= to
                        && run[from].mentioned.contains(&run[to].name)
                        && !run[from].bound.contains(&run[to].name);
                    if forward || (reach[from][to] && reach[to][from]) {
                        in_group[from] = true;
                        in_group[to] = true;
                        let (a, b) = (root(&mut component, from), root(&mut component, to));
                        component[a.max(b)] = a.min(b);
                    }
                }
            }
            for first in 0..count {
                if !in_group[first] || root(&mut component, first) != first {
                    continue;
                }
                let members: Vec<usize> = (first..count)
                    .filter(|other| in_group[*other] && root(&mut component, *other) == first)
                    .collect();
                let group = Rc::new(LocalFnGroup {
                    defs: members.iter().map(|member| run[*member].clone()).collect(),
                });
                for (position, member) in members.iter().enumerate() {
                    let span = run[*member].span;
                    self.local_groups
                        .insert((span.line, span.column), (group.clone(), position));
                }
            }
        }
    }

    /// The outside variables a group of nested functions holds, in the order they are first
    /// mentioned: every member takes all of them before its own parameters.
    fn group_captures(&self, group: &LocalFnGroup) -> Result<Vec<GroupCapture>, Diagnostic> {
        let names: Vec<&String> = group.defs.iter().map(|def| &def.name).collect();
        let mut captures: Vec<GroupCapture> = Vec::new();
        for def in &group.defs {
            for name in &def.mentioned {
                if def.bound.contains(name)
                    || names.contains(&name)
                    || captures.iter().any(|capture| capture.name == *name)
                {
                    continue;
                }
                let Some(local) = self.locals.get(name) else {
                    continue;
                };
                if self.type_has_task(&local.ty) {
                    return Err(diagnostic(
                        "E_FN_CLOSURE",
                        format!(
                            "a function value cannot capture a task; `{name}` has type {:?}",
                            local.ty
                        ),
                        def.span,
                    ));
                }
                let param = if group.defs.iter().any(|other| other.bound.contains(name)) {
                    format!("$cap:{name}")
                } else {
                    name.clone()
                };
                captures.push(GroupCapture {
                    name: name.clone(),
                    ty: local.ty.clone(),
                    param,
                });
            }
        }
        Ok(captures)
    }

    /// The value of one member of a group of nested functions: its lifted function, with the
    /// group's outside values. `inside` is whether the code runs in a member (which holds the
    /// values as parameters) or where the group is declared.
    fn group_member_value(
        &mut self,
        group: &Rc<LocalFnGroup>,
        member: usize,
        captures: &Rc<Vec<GroupCapture>>,
        owner: &str,
        inside: bool,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let def = &group.defs[member];
        let key = format!(
            "lambda|{}|{}:{}|{}|{:?}",
            self.ast.module_id,
            def.span.line,
            def.span.column,
            owner,
            captures
                .iter()
                .map(|capture| (&capture.name, &capture.ty))
                .collect::<Vec<_>>()
        );
        let index = match self.instance_index.get(&key) {
            Some(index) => *index,
            None => {
                let mut pending = self.pending_instances.borrow_mut();
                if !pending.iter().any(|instance| instance.key == key) {
                    let mut params: Vec<(String, Type, Span)> = captures
                        .iter()
                        .map(|capture| (capture.param.clone(), capture.ty.clone(), def.span))
                        .collect();
                    params.extend(def.params.iter().cloned());
                    let mut body = Vec::new();
                    for capture in captures.iter() {
                        if capture.param != capture.name
                            && def.mentioned.contains(&capture.name)
                            && !def.bound.contains(&capture.name)
                        {
                            body.push(Stmt::Let(
                                capture.name.clone(),
                                false,
                                None,
                                Expr::Name(capture.param.clone(), def.span),
                                def.span,
                            ));
                        }
                    }
                    for (position, other) in group.defs.iter().enumerate() {
                        if def.mentioned.contains(&other.name) && !def.bound.contains(&other.name) {
                            body.push(Stmt::Let(
                                other.name.clone(),
                                false,
                                None,
                                Expr::Lambda(
                                    other.params.clone(),
                                    other.result.clone(),
                                    other.body.clone(),
                                    other.span,
                                    LambdaKind::Member(
                                        group.clone(),
                                        position,
                                        captures.clone(),
                                        owner.to_owned(),
                                    ),
                                ),
                                def.span,
                            ));
                        }
                    }
                    body.extend(def.body.iter().cloned());
                    pending.push(PendingInstance {
                        key,
                        symbol: String::new(),
                        types: Vec::new(),
                        lambda: Some(FunctionAst {
                            name: format!("lambda@{}:{}", def.span.line, def.span.column),
                            type_params: Vec::new(),
                            params,
                            defaults: Vec::new(),
                            result: def.result.clone(),
                            body,
                            span: def.span,
                            public: false,
                            module_id: self.ast.module_id,
                        }),
                    });
                }
                0
            }
        };
        let parameters: Vec<Type> = def.params.iter().map(|(_, ty, _)| ty.clone()).collect();
        let result = def.result.clone();
        for capture in captures.iter() {
            let load = if inside {
                &capture.param
            } else {
                &capture.name
            };
            self.expr(&Expr::Name(load.clone(), span))?;
        }
        if captures.is_empty() {
            self.emit(Op::MakeFn(index), span);
        } else {
            self.emit(Op::MakeClosure(index, captures.len()), span);
        }
        Ok(Type::Fn(parameters, Box::new(result)))
    }

    fn stmts(&mut self, body: &[Stmt]) -> Result<(), Diagnostic> {
        self.register_local_groups(body);
        for s in body {
            match s {
                Stmt::Let(name, mutable, annotation, value, span) => {
                    if self.locals.contains_key(name) {
                        return Err(diagnostic(
                            "E_NAME_DUPLICATE",
                            format!("`{name}` is already defined in this function"),
                            *span,
                        ));
                    }
                    let ty = self.expr_with_expected(value, annotation.as_ref())?;
                    if let Some(expected) = annotation {
                        if ty != *expected {
                            return Err(diagnostic(
                                "E_TYPE_ANNOTATION",
                                format!(
                                    "annotation for `{}` expects {expected:?}, got {ty:?}",
                                    written(name)
                                ),
                                *span,
                            ));
                        }
                    }
                    let slot = self.next_local;
                    self.next_local += 1;
                    self.emit(Op::Store(slot), *span);
                    let split = match &ty {
                        Type::Record(record_name)
                            if *mutable && self.split_targets.contains(name) =>
                        {
                            self.record_index_of(record_name)
                        }
                        _ => None,
                    };
                    self.locals.insert(
                        name.clone(),
                        Local {
                            slot,
                            ty,
                            mutable: *mutable,
                            split,
                        },
                    );
                    if let Some(record_index) = split {
                        self.split_record(name, record_index, slot, *span);
                        self.clear_local(slot, *span);
                    }
                }
                Stmt::Set(name, value, span) => {
                    let root = name.split('.').next().unwrap_or(name);
                    if !self.locals.contains_key(root) && self.visible_constants.contains_key(root)
                    {
                        return Err(diagnostic(
                            "E_ASSIGN_IMMUTABLE",
                            format!("`{root}` is a constant and cannot be assigned; assign a `var` of your own"),
                            *span,
                        ));
                    }
                    if name.contains('.') && !self.locals.contains_key(name) {
                        let root = name.split('.').next().unwrap_or(name);
                        let root_local = self.locals.get(root).ok_or_else(|| {
                            diagnostic("E_NAME_UNKNOWN", format!("unknown name `{root}`"), *span)
                        })?;
                        return Err(if !root_local.mutable {
                            diagnostic(
                                "E_ASSIGN_IMMUTABLE",
                                format!("`{root}` is immutable; declare it with `var` to assign its fields"),
                                *span,
                            )
                        } else {
                            diagnostic(
                                "E_FIELD_UNKNOWN",
                                format!("`{name}` is not a field you can assign: `{root}` must be a record variable and each name after a dot a field of it"),
                                *span,
                            )
                        });
                    }
                    // `set record.field = list_push(record.field, x)` and the like: the call's
                    // first argument names the hidden local being assigned.
                    let normalized;
                    let value = match value {
                        Expr::Call(call, args, keywords, call_span)
                            if name.contains('.')
                                && !args.is_empty()
                                && dotted_path(&args[0]).as_deref() == Some(name.as_str()) =>
                        {
                            let mut args = args.clone();
                            args[0] = Expr::Name(name.clone(), args[0].span());
                            normalized =
                                Expr::Call(call.clone(), args, keywords.clone(), *call_span);
                            &normalized
                        }
                        other => other,
                    };
                    if name.contains('.') {
                        // Every record along `a.b.c` must allow its field to be assigned here.
                        let mut parts = name.split('.');
                        let root = parts.next().unwrap_or(name);
                        let mut current = self.locals.get(root).map(|local| local.ty.clone());
                        for field in parts {
                            let Some(Type::Record(record_name)) = current.clone() else {
                                break;
                            };
                            self.check_private_field(&record_name, field, *span)?;
                            current = self
                                .records
                                .iter()
                                .find(|record| record.name == record_name)
                                .and_then(|record| {
                                    record
                                        .fields
                                        .iter()
                                        .find(|(field_name, _, _)| field_name == field)
                                        .map(|(_, ty, _)| ty.clone())
                                });
                        }
                    }
                    let local =
                        self.locals.get(name).cloned().ok_or_else(|| {
                            diagnostic("E_NAME_UNKNOWN", unknown_name(name), *span)
                        })?;
                    if let (Some(record_index), true) = (local.split, local.mutable) {
                        self.assign_split_record(name, record_index, value, *span)?;
                        continue;
                    }
                    if !local.mutable {
                        return Err(diagnostic(
                            "E_ASSIGN_IMMUTABLE",
                            format!("`{name}` is immutable; declare it with `var` to assign it"),
                            *span,
                        ));
                    }
                    if self.type_has_task(&local.ty)
                        && self
                            .together_floors
                            .last()
                            .is_some_and(|floor| local.slot < *floor)
                    {
                        return Err(diagnostic(
                            "E_SCOPE_ESCAPE",
                            "a task cannot be stored in a variable declared outside its `together:` block",
                            *span,
                        ));
                    }
                    let optimized_list_push = match value {
                        Expr::Call(call, args, keywords, _)
                            if call == "list_push"
                                && keywords.is_empty()
                                && args.len() == 2
                                && matches!(&args[0], Expr::Name(source, _) if source == name) =>
                        {
                            let Type::List(item) = &local.ty else {
                                return Err(diagnostic(
                                    "E_TYPE_ASSIGN",
                                    "list_push assignment requires a List local",
                                    *span,
                                ));
                            };
                            if self.expr_with_expected(&args[1], Some(item.as_ref()))? != **item {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "list_push value must match the List item type",
                                    args[1].span(),
                                ));
                            }
                            Some(Op::ListPushLocal(local.slot))
                        }
                        _ => None,
                    };
                    let optimized_json_push = match value {
                        Expr::Call(call, args, keywords, _)
                            if call == "json_push"
                                && keywords.is_empty()
                                && args.len() == 2
                                && matches!(&args[0], Expr::Name(source, _) if source == name) =>
                        {
                            if local.ty != Type::Json {
                                return Err(diagnostic(
                                    "E_TYPE_ASSIGN",
                                    "json_push assignment requires a Json local",
                                    *span,
                                ));
                            }
                            if self.expr_with_expected(&args[1], Some(&Type::Json))? != Type::Json {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "json_push value must be Json",
                                    args[1].span(),
                                ));
                            }
                            Some(Op::JsonPushLocal(local.slot))
                        }
                        _ => None,
                    };
                    let optimized_json_set = match value {
                        Expr::Call(call, args, keywords, _)
                            if call == "json_set"
                                && keywords.is_empty()
                                && args.len() == 3
                                && matches!(&args[0], Expr::Name(source, _) if source == name) =>
                        {
                            if local.ty != Type::Json {
                                return Err(diagnostic(
                                    "E_TYPE_ASSIGN",
                                    "json_set assignment requires a Json local",
                                    *span,
                                ));
                            }
                            if self.expr_with_expected(&args[1], Some(&Type::Text))? != Type::Text {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "json_set key must be Text",
                                    args[1].span(),
                                ));
                            }
                            if self.expr_with_expected(&args[2], Some(&Type::Json))? != Type::Json {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "json_set value must be Json",
                                    args[2].span(),
                                ));
                            }
                            Some(Op::JsonSetLocal(local.slot))
                        }
                        _ => None,
                    };
                    let optimized_list_set = match value {
                        Expr::Call(call, args, keywords, _)
                            if call == "list_set"
                                && keywords.is_empty()
                                && args.len() == 3
                                && matches!(&args[0], Expr::Name(source, _) if source == name) =>
                        {
                            let Type::List(item) = &local.ty else {
                                return Err(diagnostic(
                                    "E_TYPE_ASSIGN",
                                    "list_set assignment requires a List local",
                                    *span,
                                ));
                            };
                            if self.expr(&args[1])? != Type::Int {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "list_set index must be Int",
                                    args[1].span(),
                                ));
                            }
                            if self.expr_with_expected(&args[2], Some(item.as_ref()))? != **item {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "list_set value must match the List item type",
                                    args[2].span(),
                                ));
                            }
                            Some(Op::ListSetLocal(local.slot))
                        }
                        _ => None,
                    };
                    let optimized_array_set = match value {
                        Expr::Call(call, args, keywords, _)
                            if call == "array_set"
                                && keywords.is_empty()
                                && args.len() == 3
                                && matches!(&local.ty, Type::Array(_))
                                && matches!(&args[0], Expr::Name(source, _) if source == name) =>
                        {
                            let Type::Array(element) = &local.ty else {
                                unreachable!("guarded above")
                            };
                            if self.expr(&args[1])? != Type::Int {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "array_set index must be Int",
                                    args[1].span(),
                                ));
                            }
                            let scalar = element.scalar_type();
                            if self.expr_with_expected(&args[2], Some(&scalar))? != scalar {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    format!(
                                        "array_set value must be {scalar:?} for Array[{}]",
                                        element.name()
                                    ),
                                    args[2].span(),
                                ));
                            }
                            Some(Op::ArraySetLocal(local.slot))
                        }
                        _ => None,
                    };
                    let optimized_local_list_update = optimized_list_push.is_some()
                        || optimized_list_set.is_some()
                        || optimized_array_set.is_some();
                    let optimized_collection = self.update_in_place(name, &local, value)?;
                    let optimized_local_update = optimized_local_list_update
                        || optimized_json_push.is_some()
                        || optimized_json_set.is_some()
                        || optimized_collection.is_some();
                    let ty = if optimized_local_update {
                        local.ty.clone()
                    } else if let Some(regrouped) = (local.ty == Type::Text)
                        .then(|| regroup_local_text_append(value, name))
                        .flatten()
                    {
                        let start = self.code.len();
                        match self.expr_with_expected(&regrouped, Some(&local.ty)) {
                            Ok(ty) => ty,
                            // Report errors against the expression as written.
                            Err(_) => {
                                self.code.truncate(start);
                                self.expr_with_expected(value, Some(&local.ty))?
                            }
                        }
                    } else {
                        self.expr_with_expected(value, Some(&local.ty))?
                    };
                    if ty != local.ty {
                        return Err(diagnostic(
                            "E_TYPE_ASSIGN",
                            format!("cannot assign {ty:?} to {name}: {:?}", local.ty),
                            *span,
                        ));
                    }
                    self.emit(
                        optimized_json_set
                            .or(optimized_json_push)
                            .or(optimized_list_push)
                            .or(optimized_list_set)
                            .or(optimized_array_set)
                            .or(optimized_collection)
                            .unwrap_or(Op::Store(local.slot)),
                        *span,
                    );
                }
                Stmt::Return(value, span) => {
                    if !self.together_floors.is_empty() {
                        return Err(diagnostic(
                            "E_TOGETHER_EXIT",
                            "`return` cannot leave a `together:` block; let the block finish, then return after it",
                            *span,
                        ));
                    }
                    let Some(value) = value else {
                        if self.ast.result != Type::Unit {
                            return Err(diagnostic(
                                "E_TYPE_RETURN",
                                format!(
                                    "function returns {}, so `return` needs a value",
                                    type_label(&self.ast.result)
                                ),
                                *span,
                            ));
                        }
                        self.emit(Op::Const(Value::Unit), *span);
                        self.emit(Op::Return, *span);
                        continue;
                    };
                    let ty = self.expr_with_expected(value, Some(&self.ast.result))?;
                    if self.type_has_task(&ty) {
                        return Err(diagnostic(
                            "E_SCOPE_ESCAPE",
                            "a task belongs to its `together:` block and cannot be returned",
                            *span,
                        ));
                    }
                    if ty != self.ast.result {
                        return Err(diagnostic(
                            "E_TYPE_RETURN",
                            format!(
                                "function returns {:?}, but this expression is {ty:?}",
                                self.ast.result
                            ),
                            *span,
                        ));
                    }
                    self.emit(Op::Return, *span);
                }
                Stmt::Expr(Expr::Call(name, args, keywords, span), _)
                    if name == "print" || name == "eprint" =>
                {
                    if !keywords.is_empty() {
                        return Err(diagnostic(
                            "E_CALL_KEYWORD",
                            format!("{name} accepts positional arguments only"),
                            keywords[0].2,
                        ));
                    }
                    if args.len() != 1 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            format!("{name} expects one argument"),
                            *span,
                        ));
                    }
                    let printed = self.expr(&args[0])?;
                    if self.type_has_task(&printed) {
                        return Err(diagnostic(
                            "E_SCOPE_ESCAPE",
                            "a task belongs to its `together:` block and cannot cross program output",
                            args[0].span(),
                        ));
                    }
                    if self.type_has_fn(&printed) {
                        return Err(diagnostic(
                            "E_FN_NOT_SERIALIZABLE",
                            "a type that holds a function value cannot cross program output",
                            args[0].span(),
                        ));
                    }
                    self.emit(
                        if name == "eprint" {
                            Op::PrintErr
                        } else {
                            Op::Print
                        },
                        *span,
                    );
                }
                // As a statement nothing wants the Unit, so none is made.
                Stmt::Expr(Expr::Call(name, args, keywords, span), _)
                    if name == "assert" && keywords.is_empty() && assert_says_more(args) =>
                {
                    self.assert_with_values(args, *span)?;
                }
                Stmt::Expr(Expr::Call(name, args, _, _), span) if name == SET_PATH => {
                    self.set_path(args, *span)?;
                }
                Stmt::Expr(Expr::Call(name, args, _, _), _) if name == LITERAL_MATCH_CHECK => {
                    let [value, Expr::Text(kind, _), Expr::Text(example, _)] = args.as_slice()
                    else {
                        unreachable!("lower_literal_rows emits three arguments")
                    };
                    let mark = self.code.len();
                    let found = self.expr(value)?;
                    self.code.truncate(mark);
                    let expected = match kind.as_str() {
                        "Int" => Type::Int,
                        "Text" => Type::Text,
                        _ => Type::Bool,
                    };
                    if found != expected {
                        return Err(diagnostic(
                            "E_MATCH_TYPE",
                            format!(
                                "the arms match a {kind} (`{example}`), but this value is {}",
                                type_label(&found)
                            ),
                            value.span(),
                        ));
                    }
                }
                Stmt::Expr(Expr::Call(name, args, _, span), _) if name == ENUM_MATCH_CHECK => {
                    let [value, Expr::Text(enum_name, _), Expr::Text(variant, _), Expr::Text(missing, _)] =
                        args.as_slice()
                    else {
                        unreachable!("lower_enum_match emits four arguments")
                    };
                    let mark = self.code.len();
                    let found = self.expr(value)?;
                    self.code.truncate(mark);
                    if found != Type::Record(enum_name.clone()) {
                        return Err(diagnostic(
                            "E_MATCH_TYPE",
                            format!(
                                "`{variant}` is a `{enum_name}` variant, but this value is {}",
                                type_label(&found)
                            ),
                            value.span(),
                        ));
                    }
                    if !missing.is_empty() {
                        return Err(diagnostic(
                            "E_MATCH_MISSING_VARIANT",
                            missing.clone(),
                            *span,
                        ));
                    }
                }
                Stmt::Expr(e, span) => {
                    self.expr(e)?;
                    self.emit(Op::Pop, *span);
                }
                Stmt::If(cond, yes, no, span) => {
                    let ty = self.expr(cond)?;
                    if ty != Type::Bool {
                        return Err(diagnostic(
                            "E_TYPE_CONDITION",
                            "if condition must be Bool",
                            cond.span(),
                        ));
                    }
                    let branch = self.emit(Op::JumpIfFalse(0), *span);
                    let before = self.locals.mark();
                    self.stmts(yes)?;
                    let jump = self.emit(Op::Jump(0), *span);
                    self.patch(branch, self.code.len());
                    self.locals.restore(before);
                    if !no.is_empty() {
                        self.stmts(no)?;
                    }
                    self.patch(jump, self.code.len());
                    self.locals.restore(before);
                }
                Stmt::While(cond, body, span) => {
                    let start = self.code.len();
                    let ty = self.expr(cond)?;
                    if ty != Type::Bool {
                        return Err(diagnostic(
                            "E_TYPE_CONDITION",
                            "while condition must be Bool",
                            cond.span(),
                        ));
                    }
                    let exit = self.emit(Op::JumpIfFalse(0), *span);
                    let before = self.locals.mark();
                    self.loops.push(LoopFrame {
                        together_depth: self.together_floors.len(),
                        ..LoopFrame::default()
                    });
                    self.stmts(body)?;
                    let frame = self.loops.pop().expect("loop frame was pushed above");
                    self.locals.restore(before);
                    self.emit(Op::Jump(start), *span);
                    let end = self.code.len();
                    self.patch(exit, end);
                    for jump in frame.breaks {
                        self.patch(jump, end);
                    }
                    for jump in frame.continues {
                        self.patch(jump, start);
                    }
                }
                Stmt::Together(body, span) => {
                    self.emit(Op::TogetherEnter, *span);
                    let before = self.locals.mark();
                    self.together_floors.push(self.next_local);
                    self.stmts(body)?;
                    self.together_floors.pop();
                    self.locals.restore(before);
                    self.emit(Op::TogetherExit, *span);
                }
                Stmt::For(
                    name,
                    Expr::Call(callee, range_args, range_keywords, call_span),
                    body,
                    span,
                ) if callee == "range" => {
                    if !range_keywords.is_empty() || range_args.is_empty() || range_args.len() > 3 {
                        return Err(diagnostic(
                            "E_CALL_ARITY",
                            "range takes one to three integers: range(end), range(start, end) or range(start, end, step)",
                            *call_span,
                        ));
                    }
                    if self.locals.contains_key(name) {
                        return Err(diagnostic(
                            "E_NAME_DUPLICATE",
                            format!("`{name}` is already defined in this function"),
                            *span,
                        ));
                    }
                    let step = match range_args.get(2) {
                        None => 1i64,
                        Some(Expr::Int(value, _)) => value.to_string().parse::<i64>().unwrap_or(0),
                        Some(Expr::Unary(op, inner, _)) if op == "-" => match inner.as_ref() {
                            Expr::Int(value, _) => -value.to_string().parse::<i64>().unwrap_or(0),
                            _ => 0,
                        },
                        Some(_) => 0,
                    };
                    if step == 0 {
                        return Err(diagnostic(
                            "E_RANGE_STEP",
                            "the step of range must be a non-zero whole number written in the source, such as 2 or -1",
                            range_args.get(2).map_or(*call_span, Expr::span),
                        ));
                    }
                    let current_slot = self.next_local;
                    let end_slot = current_slot + 1;
                    self.next_local += 2;
                    let (start_expr, end_expr) = if range_args.len() == 1 {
                        (None, &range_args[0])
                    } else {
                        (Some(&range_args[0]), &range_args[1])
                    };
                    match start_expr {
                        Some(start) => {
                            if self.expr_with_expected(start, Some(&Type::Int))? != Type::Int {
                                return Err(diagnostic(
                                    "E_TYPE_ARGUMENT",
                                    "range bounds must be Int",
                                    start.span(),
                                ));
                            }
                        }
                        None => {
                            self.emit(Op::Const(Value::Int(BigInt::zero())), *span);
                        }
                    }
                    self.emit(Op::Store(current_slot), *span);
                    if self.expr_with_expected(end_expr, Some(&Type::Int))? != Type::Int {
                        return Err(diagnostic(
                            "E_TYPE_ARGUMENT",
                            "range bounds must be Int",
                            end_expr.span(),
                        ));
                    }
                    self.emit(Op::Store(end_slot), *span);
                    let start_ip = self.code.len();
                    self.emit(Op::Load(current_slot), *span);
                    self.emit(Op::Load(end_slot), *span);
                    self.emit(if step > 0 { Op::Less } else { Op::Greater }, *span);
                    let exit = self.emit(Op::JumpIfFalse(0), *span);
                    let old_locals = self.locals.mark();
                    let item_slot = self.next_local;
                    self.next_local += 1;
                    self.emit(Op::Load(current_slot), *span);
                    self.emit(Op::Store(item_slot), *span);
                    self.locals.insert(
                        name.clone(),
                        Local {
                            slot: item_slot,
                            ty: Type::Int,
                            mutable: false,
                            split: None,
                        },
                    );
                    self.loops.push(LoopFrame {
                        together_depth: self.together_floors.len(),
                        ..LoopFrame::default()
                    });
                    self.stmts(body)?;
                    let frame = self.loops.pop().expect("loop frame was pushed above");
                    self.locals.restore(old_locals);
                    let advance = self.code.len();
                    self.emit(Op::Load(current_slot), *span);
                    self.emit(Op::Const(Value::Int(BigInt::from_i64(step))), *span);
                    self.emit(Op::Add, *span);
                    self.emit(Op::Store(current_slot), *span);
                    self.emit(Op::Jump(start_ip), *span);
                    let end = self.code.len();
                    self.patch(exit, end);
                    for jump in frame.breaks {
                        self.patch(jump, end);
                    }
                    for jump in frame.continues {
                        self.patch(jump, advance);
                    }
                }
                Stmt::For(_, Expr::Call(call, arguments, _, _), body, span)
                    if call == FOR_UNPACKED =>
                {
                    self.for_unpacked(arguments, body, *span)?;
                }
                Stmt::For(name, values, body, span) => {
                    let iterated = self.expr(values)?;
                    let item_type = match iterated {
                        set if set_item(&set).is_some() => {
                            let item = set_item(&set).expect("checked by the guard");
                            self.set_list(&set, &item, values.span())?;
                            item
                        }
                        Type::List(item) => *item,
                        Type::Map(_) => {
                            self.emit(Op::MapKeys, values.span());
                            Type::Text
                        }
                        Type::IntMap(_) => {
                            self.int_map_keys(values.span());
                            Type::Int
                        }
                        _ => {
                            return Err(diagnostic(
                                "E_TYPE_ITERATION",
                                "for loops iterate over a List",
                                values.span(),
                            ))
                        }
                    };
                    let list_slot = self.next_local;
                    let index_slot = list_slot + 1;
                    self.next_local += 2;
                    self.emit(Op::Store(list_slot), *span);
                    self.emit(Op::Const(Value::Int(BigInt::zero())), *span);
                    self.emit(Op::Store(index_slot), *span);
                    let start = self.code.len();
                    self.emit(Op::Load(index_slot), *span);
                    self.emit(Op::Load(list_slot), *span);
                    self.emit(Op::Length, *span);
                    self.emit(Op::Less, *span);
                    let exit = self.emit(Op::JumpIfFalse(0), *span);
                    self.emit(Op::Load(list_slot), *span);
                    self.emit(Op::Load(index_slot), *span);
                    self.emit(Op::Index, *span);
                    let old_locals = self.locals.mark();
                    if self.locals.contains_key(name) {
                        return Err(diagnostic(
                            "E_NAME_DUPLICATE",
                            format!("`{name}` is already defined in this function"),
                            *span,
                        ));
                    }
                    let item_slot = self.next_local;
                    self.next_local += 1;
                    self.emit(Op::Store(item_slot), *span);
                    self.locals.insert(
                        name.clone(),
                        Local {
                            slot: item_slot,
                            ty: item_type,
                            mutable: false,
                            split: None,
                        },
                    );
                    self.loops.push(LoopFrame {
                        together_depth: self.together_floors.len(),
                        ..LoopFrame::default()
                    });
                    self.stmts(body)?;
                    let frame = self.loops.pop().expect("loop frame was pushed above");
                    self.locals.restore(old_locals);
                    let advance = self.code.len();
                    self.emit(Op::Load(index_slot), *span);
                    self.emit(Op::Const(Value::Int(BigInt::one())), *span);
                    self.emit(Op::Add, *span);
                    self.emit(Op::Store(index_slot), *span);
                    self.emit(Op::Jump(start), *span);
                    let end = self.code.len();
                    self.patch(exit, end);
                    for jump in frame.breaks {
                        self.patch(jump, end);
                    }
                    for jump in frame.continues {
                        self.patch(jump, advance);
                    }
                }
                Stmt::Break(span) | Stmt::Continue(span) => {
                    let is_break = matches!(s, Stmt::Break(_));
                    if self.loops.is_empty() {
                        let word = if is_break { "break" } else { "continue" };
                        return Err(diagnostic(
                            "E_NO_LOOP",
                            format!("`{word}` outside a loop"),
                            *span,
                        ));
                    }
                    if self
                        .loops
                        .last()
                        .is_some_and(|frame| frame.together_depth != self.together_floors.len())
                    {
                        let word = if is_break { "break" } else { "continue" };
                        return Err(diagnostic(
                            "E_TOGETHER_EXIT",
                            format!("`{word}` cannot leave a `together:` block; let the block finish first"),
                            *span,
                        ));
                    }
                    let jump = self.emit(Op::Jump(0), *span);
                    let frame = self.loops.last_mut().expect("checked above");
                    if is_break {
                        frame.breaks.push(jump);
                    } else {
                        frame.continues.push(jump);
                    }
                }
                Stmt::Match(value, arms, span) => {
                    let value_type = self.expr(value)?;
                    if !matches!(value_type, Type::Option(_) | Type::Result(_, _)) {
                        let arms_name = match arms.first().map(|arm| &arm.pattern) {
                            Some(MatchPattern::Some(..) | MatchPattern::None(_)) => {
                                "the arms match an Option (`Some`, `None`)"
                            }
                            Some(MatchPattern::Ok(..) | MatchPattern::Err(..)) => {
                                "the arms match a Result (`Ok`, `Err`)"
                            }
                            _ => "match supports Option, Result and enum values",
                        };
                        return Err(diagnostic(
                            "E_MATCH_TYPE",
                            format!("{arms_name}, but this value is {}", type_label(&value_type)),
                            value.span(),
                        ));
                    }
                    let mut true_arm = None;
                    let mut false_arm = None;
                    for (index, arm) in arms.iter().enumerate() {
                        let is_true = match (&value_type, &arm.pattern) {
                            (Type::Option(_), MatchPattern::Some(_, _))
                            | (Type::Result(_, _), MatchPattern::Ok(_, _)) => true,
                            (Type::Option(_), MatchPattern::None(_))
                            | (Type::Result(_, _), MatchPattern::Err(_, _)) => false,
                            _ => {
                                return Err(diagnostic(
                                    "E_MATCH_VARIANT",
                                    "match arm variant does not belong to the matched Option or Result",
                                    arm.span,
                                ));
                            }
                        };
                        let slot = if is_true {
                            &mut true_arm
                        } else {
                            &mut false_arm
                        };
                        if slot.replace(index).is_some() {
                            return Err(diagnostic(
                                "E_MATCH_DUPLICATE",
                                "match contains the same variant more than once",
                                arm.span,
                            ));
                        }
                    }
                    let Some(false_index) = false_arm else {
                        return Err(diagnostic(
                            "E_MATCH_NONEXHAUSTIVE",
                            "Option matches require Some and None; Result matches require Ok and Err",
                            *span,
                        ));
                    };
                    if true_arm.is_none() || arms.len() != 2 {
                        return Err(diagnostic(
                            "E_MATCH_NONEXHAUSTIVE",
                            "match must contain exactly one arm for each variant",
                            *span,
                        ));
                    }

                    let value_slot = self.next_local;
                    self.next_local += 1;
                    self.emit(Op::Store(value_slot), *span);
                    self.emit(Op::Load(value_slot), *span);
                    self.emit(
                        if matches!(value_type, Type::Option(_)) {
                            Op::IsSome
                        } else {
                            Op::IsOk
                        },
                        *span,
                    );
                    if false_index == 0 {
                        self.emit(Op::Not, *span);
                    }
                    let branch = self.emit(Op::JumpIfFalse(0), *span);
                    let before = self.locals.mark();
                    self.match_arm(&arms[0], value_slot, &value_type)?;
                    self.locals.restore(before);
                    let skip_false = self.emit(Op::Jump(0), *span);
                    self.patch(branch, self.code.len());
                    self.match_arm(&arms[1], value_slot, &value_type)?;
                    self.patch(skip_false, self.code.len());
                    self.locals.restore(before);
                }
            }
        }
        Ok(())
    }

    fn match_arm(
        &mut self,
        arm: &MatchArm,
        value_slot: usize,
        value_type: &Type,
    ) -> Result<(), Diagnostic> {
        let binding = match (&arm.pattern, value_type) {
            (MatchPattern::Some(name, span), Type::Option(item)) => {
                Some((name, *span, item.as_ref().clone(), Op::Unwrap))
            }
            (MatchPattern::Ok(name, span), Type::Result(ok, _)) => {
                Some((name, *span, ok.as_ref().clone(), Op::Unwrap))
            }
            (MatchPattern::Err(name, span), Type::Result(_, err)) => {
                Some((name, *span, err.as_ref().clone(), Op::GetError))
            }
            (MatchPattern::None(_), Type::Option(_)) => None,
            _ => unreachable!("match arms are type-checked before lowering"),
        };
        let before = self.locals.mark();
        if let Some((name, binding_span, ty, extract)) = binding {
            if self.locals.contains_key(name) {
                return Err(diagnostic(
                    "E_NAME_DUPLICATE",
                    format!("match binding `{name}` shadows an existing local"),
                    binding_span,
                ));
            }
            let slot = self.next_local;
            self.next_local += 1;
            self.emit(Op::Load(value_slot), binding_span);
            self.emit(extract, binding_span);
            self.emit(Op::Store(slot), binding_span);
            self.locals.insert(
                name.clone(),
                Local {
                    slot,
                    ty,
                    mutable: false,
                    split: None,
                },
            );
        }
        self.stmts(&arm.body)?;
        self.locals.restore(before);
        Ok(())
    }
}

pub fn compile(source_name: &str, source: &str) -> Result<Artifact, Diagnostic> {
    let mut program =
        parse_program(source, 0).map_err(|error| error.with_source_name(source_name))?;
    if !program.imports.is_empty() {
        return Err(diagnostic(
            "E_IMPORT_PROJECT_REQUIRED",
            "imports require compiling from a project entry file",
            Span::default(),
        )
        .with_source_name(source_name));
    }
    check_module_labels(
        &program,
        &program
            .labels
            .iter()
            .map(|(name, _)| name.clone())
            .collect(),
    )
    .map_err(|error| error.with_source_name(source_name))?;
    desugar_enums(&mut program).map_err(|error| error.with_source_name(source_name))?;
    let scope = module_scope(&program);
    let mut artifact = compile_program(
        source_name,
        vec![source_name.to_owned()],
        program,
        &HashMap::from([(0, scope)]),
    )
    .map_err(|error| error.with_source_name(source_name))?;
    artifact.compiled_source_sha256 = Some(digest_sources(vec![(source_name.to_owned(), source)]));
    Ok(artifact)
}

/// Every `labelled` name must be a label the module declares or imports. A module exports every
/// label it declares, and those it re-exports with `pub import`.
fn check_labels(nodes: &[ModuleNode], sources: &[String]) -> Result<(), Diagnostic> {
    fn exported(
        module_id: usize,
        nodes: &[ModuleNode],
        memo: &mut HashMap<usize, HashSet<String>>,
    ) -> HashSet<String> {
        if let Some(found) = memo.get(&module_id) {
            return found.clone();
        }
        let node = &nodes[module_id];
        let mut labels = node
            .program
            .labels
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<HashSet<_>>();
        for (imported, _, reexport) in &node.imports {
            if *reexport {
                labels.extend(exported(*imported, nodes, memo));
            }
        }
        memo.insert(module_id, labels.clone());
        labels
    }
    let mut memo = HashMap::new();
    for (module_id, node) in nodes.iter().enumerate() {
        let mut visible = node
            .program
            .labels
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<HashSet<_>>();
        for (imported, _, _) in &node.imports {
            visible.extend(exported(*imported, nodes, &mut memo));
        }
        check_module_labels(&node.program, &visible)
            .map_err(|error| error.with_source_name(sources[module_id].clone()))?;
    }
    Ok(())
}

fn check_module_labels(program: &Program, visible: &HashSet<String>) -> Result<(), Diagnostic> {
    for record in &program.records {
        for (index, labels) in record.field_labels.iter().enumerate() {
            for (label, span) in labels {
                if !visible.contains(label) {
                    return Err(diagnostic(
                        "E_LABEL_UNKNOWN",
                        format!(
                            "field `{}` of `{}` is labelled `{label}`, which is not a declared label; write `label {label}` at the top of this module, or import the module that declares it",
                            record.fields[index].0, record.name
                        ),
                        *span,
                    ));
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct ModuleScope {
    functions: HashMap<String, usize>,
    constants: HashMap<String, usize>,
    externals: HashMap<String, usize>,
    records: HashSet<String>,
}

#[derive(Clone, Default)]
struct ModuleExports {
    functions: HashMap<String, usize>,
    constants: HashMap<String, usize>,
    records: HashMap<String, usize>,
}

fn public_module_exports(
    module_id: usize,
    nodes: &[ModuleNode],
    sources: &[String],
    memo: &mut HashMap<usize, ModuleExports>,
) -> Result<ModuleExports, Diagnostic> {
    if let Some(exports) = memo.get(&module_id) {
        return Ok(exports.clone());
    }

    let node = &nodes[module_id];
    let local_functions = node
        .program
        .functions
        .iter()
        .filter(|function| function.public)
        .map(|function| function.name.clone())
        .collect::<HashSet<_>>();
    let local_constants = node
        .program
        .constants
        .iter()
        .filter(|constant| constant.public)
        .map(|constant| constant.name.clone())
        .collect::<HashSet<_>>();
    let mut exports = ModuleExports {
        constants: node
            .program
            .constants
            .iter()
            .filter(|constant| constant.public)
            .map(|constant| (constant.name.clone(), constant.module_id))
            .collect(),
        functions: node
            .program
            .functions
            .iter()
            .filter(|function| function.public)
            .map(|function| (function.name.clone(), function.module_id))
            .collect(),
        records: node
            .program
            .records
            .iter()
            .filter(|record| record.public)
            .map(|record| (record.name.clone(), record.module_id))
            .collect(),
    };

    for (imported_id, import_span, reexport) in &node.imports {
        if !reexport {
            continue;
        }
        let imported = public_module_exports(*imported_id, nodes, sources, memo)?;
        let clash = |name: &str| {
            diagnostic(
                "E_NAME_AMBIGUOUS",
                format!("public name {name} is exported by more than one public import"),
                *import_span,
            )
            .with_source_name(sources[module_id].clone())
        };
        for (name, owner) in imported.constants {
            if local_functions.contains(&name) || local_constants.contains(&name) {
                continue;
            }
            if exports.functions.contains_key(&name)
                || exports
                    .constants
                    .insert(name.clone(), owner)
                    .is_some_and(|previous| previous != owner)
            {
                return Err(clash(&name));
            }
        }
        for (name, owner) in imported.functions {
            if local_functions.contains(&name) || local_constants.contains(&name) {
                continue;
            }
            if exports.constants.contains_key(&name) {
                return Err(clash(&name));
            }
            if let Some(previous_owner) = exports.functions.get(&name) {
                if *previous_owner != owner {
                    return Err(diagnostic(
                        "E_NAME_AMBIGUOUS",
                        format!(
                            "public function {name} is exported by more than one public import"
                        ),
                        *import_span,
                    )
                    .with_source_name(sources[module_id].clone()));
                }
            } else {
                exports.functions.insert(name, owner);
            }
        }
        for (name, owner) in imported.records {
            if let Some(previous_owner) = exports.records.get(&name) {
                if *previous_owner != owner {
                    return Err(diagnostic(
                        "E_RECORD_NAME",
                        format!("record name `{name}` is exported by multiple modules"),
                        *import_span,
                    )
                    .with_source_name(sources[module_id].clone()));
                }
            } else {
                exports.records.insert(name, owner);
            }
        }
    }

    memo.insert(module_id, exports.clone());
    Ok(exports)
}

fn function_symbol(module_id: usize, name: &str) -> String {
    format!("$module{module_id}::{name}")
}

fn module_scope(program: &Program) -> ModuleScope {
    ModuleScope {
        functions: program
            .functions
            .iter()
            .map(|f| (f.name.clone(), f.module_id))
            .collect(),
        externals: program
            .externals
            .iter()
            .map(|f| (f.name.clone(), f.module_id))
            .collect(),
        constants: program
            .constants
            .iter()
            .map(|c| (c.name.clone(), c.module_id))
            .collect(),
        records: program.records.iter().map(|r| r.name.clone()).collect(),
    }
}

fn parse_program(source: &str, source_id: u32) -> Result<Program, Diagnostic> {
    parse_tokens(source, source_id).map_err(|error| type_forms::one_line_declaration(source, error))
}

fn parse_tokens(source: &str, source_id: u32) -> Result<Program, Diagnostic> {
    let tokens = lex(source, source_id)?;
    if let Some(error) = bracket_diagnostic(&tokens) {
        return Err(error);
    }
    if let Some(error) = python_recovery_diagnostic(&tokens) {
        return Err(error);
    }
    let mut parser = Parser {
        tokens,
        at: 0,
        module_id: source_id as usize,
        array_elements: Vec::new(),
        queued: Vec::new(),
    };
    parser
        .program()
        .map_err(|error| match_as_value(&parser.tokens, error))
}

/// `let x = match value:`: a `match` gives no value. Called once parsing has failed, so a variable
/// of that name is not in question; the error keeps its place and says what to write.
fn match_as_value(tokens: &[Token], mut error: Diagnostic) -> Diagnostic {
    let ends = |token: &Token| matches!(token.kind, Kind::Newline | Kind::Indent | Kind::Dedent);
    if error.code != "E_SYNTAX" {
        return error;
    }
    let Some(at) = tokens
        .iter()
        .position(|token| token.span.start == error.span.start && !ends(token))
    else {
        return error;
    };
    let start = tokens[..at].iter().rposition(ends).map_or(0, |end| end + 1);
    let line_ends = tokens[at..]
        .iter()
        .position(|token| ends(token) || token.kind == Kind::Eof)
        .map_or(tokens.len(), |length| at + length);
    let is_match = |index: usize| tokens[index].kind == Kind::Name && tokens[index].is("match");
    if !(start + 1..at).any(is_match) || !tokens[line_ends - 1].is(":") {
        return error;
    }
    // The name the value was for, when the statement gives one.
    let name = match &tokens[start..at] {
        [word, name, ..]
            if (word.is("let") || word.is("var") || word.is("set")) && name.kind == Kind::Name =>
        {
            name.text.as_str()
        }
        _ => "found",
    };
    error.message = format!(
        "{}; `match` is a statement and gives no value\nhelp: set a variable in each arm:\n    var {name} = 0\n    match text_parse_int(text):\n        Ok(value):\n            set {name} = value\n        Err(_):\n            set {name} = 1\nhelp: or put the `match` in a function of its own and `return` from each arm",
        error.message
    );
    error
}

struct ModuleNode {
    path: PathBuf,
    module_root: PathBuf,
    root_label: String,
    source_name: String,
    source: String,
    program: Program,
    imports: Vec<(usize, Span, bool)>,
}

const MAX_MODULE_COUNT: usize = 512;
const MAX_MODULE_DEPTH: usize = 128;
const MAX_MODULE_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_GRAPH_SOURCE_BYTES: usize = 64 * 1024 * 1024;

struct ModuleLoader {
    stdlib_root: Option<PathBuf>,
    package_roots: HashMap<String, PathBuf>,
    nodes: Vec<ModuleNode>,
    by_path: HashMap<PathBuf, usize>,
    active: HashSet<PathBuf>,
    total_source_bytes: usize,
    profile_enabled: bool,
    module_profiles: Vec<ModuleLoadProfile>,
}

/// The name a source file has in diagnostics and in the artifact: its path below the project with
/// `/` on every system, so that the same project compiles to the same artifact everywhere.
fn module_name(relative: &Path) -> String {
    let name = relative.to_string_lossy();
    if cfg!(windows) {
        name.replace('\\', "/")
    } else {
        name.into_owned()
    }
}

impl ModuleLoader {
    fn load(
        &mut self,
        path: &Path,
        module_root: &Path,
        root_label: &str,
        source_name: String,
        importer: Option<(u32, String)>,
        depth: usize,
    ) -> Result<usize, Diagnostic> {
        let path_started = self.profile_enabled.then(Instant::now);
        let canonical = path.canonicalize().map_err(|error| {
            diagnostic(
                "E_IMPORT_READ",
                format!("cannot resolve imported module {}: {error}", path.display()),
                Span {
                    source_id: importer.as_ref().map_or(0, |(source_id, _)| *source_id),
                    ..Span::default()
                },
            )
            .with_source_name(
                importer
                    .as_ref()
                    .map_or_else(|| path.display().to_string(), |(_, name)| name.clone()),
            )
        })?;
        if !canonical.starts_with(module_root) || !canonical.is_file() {
            return Err(diagnostic(
                "E_IMPORT_ESCAPE",
                "imported module must be a file inside its permitted module root",
                Span {
                    source_id: importer.as_ref().map_or(0, |(source_id, _)| *source_id),
                    ..Span::default()
                },
            )
            .with_source_name(
                importer
                    .as_ref()
                    .map_or_else(|| path.display().to_string(), |(_, name)| name.clone()),
            ));
        }
        if self.active.contains(&canonical) {
            return Err(diagnostic(
                "E_MODULE_CYCLE",
                format!("module import cycle includes {}", canonical.display()),
                Span {
                    source_id: importer.as_ref().map_or(0, |(source_id, _)| *source_id),
                    ..Span::default()
                },
            )
            .with_source_name(
                importer
                    .as_ref()
                    .map_or_else(|| canonical.display().to_string(), |(_, name)| name.clone()),
            ));
        }
        if let Some(index) = self.by_path.get(&canonical) {
            return Ok(*index);
        }

        let source_id = importer.as_ref().map_or(0, |(source_id, _)| *source_id);
        let diagnostic_source_name = importer
            .as_ref()
            .map_or_else(|| canonical.display().to_string(), |(_, name)| name.clone());
        if depth > MAX_MODULE_DEPTH {
            return Err(diagnostic(
                "E_MODULE_DEPTH",
                format!("module import depth exceeds {MAX_MODULE_DEPTH}"),
                Span {
                    source_id,
                    ..Span::default()
                },
            )
            .with_source_name(diagnostic_source_name.clone()));
        }
        if self.nodes.len() >= MAX_MODULE_COUNT {
            return Err(diagnostic(
                "E_MODULE_COUNT",
                format!("module graph exceeds {MAX_MODULE_COUNT} files"),
                Span {
                    source_id,
                    ..Span::default()
                },
            )
            .with_source_name(diagnostic_source_name.clone()));
        }
        let file_bytes = fs::metadata(&canonical)
            .map_err(|error| {
                diagnostic(
                    "E_IMPORT_READ",
                    format!("cannot inspect module {}: {error}", canonical.display()),
                    Span {
                        source_id,
                        ..Span::default()
                    },
                )
                .with_source_name(diagnostic_source_name.clone())
            })?
            .len();
        if file_bytes > MAX_MODULE_SOURCE_BYTES {
            return Err(diagnostic(
                "E_MODULE_SIZE",
                format!("module exceeds the {MAX_MODULE_SOURCE_BYTES}-byte source limit"),
                Span {
                    source_id,
                    ..Span::default()
                },
            )
            .with_source_name(diagnostic_source_name.clone()));
        }
        self.total_source_bytes = self
            .total_source_bytes
            .checked_add(file_bytes as usize)
            .ok_or_else(|| {
                diagnostic(
                    "E_MODULE_SIZE",
                    "module graph source size overflow",
                    Span::default(),
                )
            })?;
        if self.total_source_bytes > MAX_GRAPH_SOURCE_BYTES {
            return Err(diagnostic(
                "E_MODULE_SIZE",
                format!("module graph exceeds the {MAX_GRAPH_SOURCE_BYTES}-byte source limit"),
                Span {
                    source_id,
                    ..Span::default()
                },
            )
            .with_source_name(diagnostic_source_name));
        }

        let path_validation_ns = path_started
            .map(|started| started.elapsed().as_nanos())
            .unwrap_or_default();
        let read_started = self.profile_enabled.then(Instant::now);
        let source = fs::read_to_string(&canonical).map_err(|error| {
            diagnostic(
                "E_IMPORT_READ",
                format!("cannot read module {}: {error}", canonical.display()),
                Span::default(),
            )
        })?;
        let source_read_ns = read_started
            .map(|started| started.elapsed().as_nanos())
            .unwrap_or_default();
        let index = self.nodes.len();
        let parse_started = self.profile_enabled.then(Instant::now);
        let mut program = parse_program(&source, index as u32)
            .map_err(|error| error.with_source_name(source_name.clone()))?;
        let parse_ns = parse_started
            .map(|started| started.elapsed().as_nanos())
            .unwrap_or_default();
        let import_paths = std::mem::take(&mut program.imports);
        let import_count = import_paths.len();
        let profile_source_name = source_name.clone();
        self.by_path.insert(canonical.clone(), index);
        self.nodes.push(ModuleNode {
            path: canonical.clone(),
            module_root: module_root.to_path_buf(),
            root_label: root_label.to_string(),
            source_name,
            source: source.clone(),
            program,
            imports: Vec::new(),
        });
        self.active.insert(canonical.clone());
        let mut imports = Vec::new();
        let mut import_resolution_ns = 0u128;
        for import in import_paths {
            let resolve_started = self.profile_enabled.then(Instant::now);
            let (imported, child_root, child_label, child_name) =
                self.resolve_import(index, &import.path, import.span)?;
            if let Some(started) = resolve_started {
                import_resolution_ns =
                    import_resolution_ns.saturating_add(started.elapsed().as_nanos());
            }
            let importer_name = self.nodes[index].source_name.clone();
            let child_index = self.load(
                &imported,
                &child_root,
                &child_label,
                child_name,
                Some((index as u32, importer_name)),
                depth + 1,
            )?;
            imports.push((child_index, import.span, import.reexport));
        }
        self.active.remove(&canonical);
        self.nodes[index].imports = imports;
        if self.profile_enabled {
            self.module_profiles.push(ModuleLoadProfile {
                source_name: profile_source_name,
                source_bytes: source.len(),
                import_count,
                path_validation_ns,
                source_read_ns,
                parse_ns,
                import_resolution_ns,
            });
        }
        Ok(index)
    }

    fn resolve_import(
        &self,
        importer_index: usize,
        value: &str,
        span: Span,
    ) -> Result<(PathBuf, PathBuf, String, String), Diagnostic> {
        let importer = &self.nodes[importer_index];
        let fail = |code: &str, message: String| {
            diagnostic(code, message, span).with_source_name(importer.source_name.clone())
        };
        if let Some(module) = value.strip_prefix("std:") {
            if module.is_empty()
                || module.starts_with('/')
                || module
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
                || module.contains('\\')
            {
                return Err(fail("E_IMPORT_PATH", "standard-library import must name a module inside the shipped standard library".into()));
            }
            let root = self.stdlib_root.as_ref().ok_or_else(|| {
                fail(
                    "E_IMPORT_ROOT",
                    "no verified standard-library root was supplied".into(),
                )
            })?;
            let path = if module.ends_with(".gu") || module.ends_with(".vr") {
                root.join(module)
            } else {
                root.join(format!("{module}.gu"))
            };
            return Ok((path, root.clone(), "std".into(), format!("std:{module}")));
        }
        if let Some(package_path) = value.strip_prefix("pkg:") {
            let Some((package, relative)) = package_path.split_once('/') else {
                return Err(fail(
                    "E_IMPORT_PATH",
                    "package import must use `pkg:name/path.gu`".into(),
                ));
            };
            if package.starts_with('@') {
                return Err(fail(
                    "E_PACKAGE_SCOPE_RESERVED",
                    "scoped package names (`@owner/name`) are reserved and not available yet"
                        .into(),
                ));
            }
            let requested = Path::new(relative);
            if package.is_empty()
                || requested.is_absolute()
                || requested
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_)))
            {
                return Err(fail(
                    "E_IMPORT_PATH",
                    "package import path must stay inside the named package root".into(),
                ));
            }
            let root = self.package_roots.get(package).ok_or_else(|| {
                fail(
                    "E_PACKAGE_NOT_LOCKED",
                    format!("package `{package}` is not present in the resolved dependency roots"),
                )
            })?;
            return Ok((
                root.join(requested),
                root.clone(),
                format!("pkg:{package}"),
                value.to_string(),
            ));
        }
        let requested = Path::new(value);
        if requested.is_absolute()
            || requested
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(fail(
                "E_IMPORT_PATH",
                "import paths must be relative and cannot contain `.` or `..` components".into(),
            ));
        }
        let path = importer
            .path
            .parent()
            .unwrap_or(&importer.module_root)
            .join(requested);
        let relative = path.strip_prefix(&importer.module_root).unwrap_or(&path);
        let relative = module_name(relative);
        let source_name = if importer.root_label.is_empty() {
            relative
        } else if importer.root_label == "std" {
            format!("std:{relative}")
        } else {
            format!("{}/{relative}", importer.root_label)
        };
        Ok((
            path,
            importer.module_root.clone(),
            importer.root_label.clone(),
            source_name,
        ))
    }
}

/// Compile a project entry point and every explicit relative import beneath `project_root`.
/// Imported functions and records must be declared `pub`; their dependencies remain scoped to
/// their own module and direct imports.
pub fn compile_project(entry: &Path, project_root: &Path) -> Result<Artifact, Diagnostic> {
    compile_project_with_roots(entry, project_root, None, &HashMap::new())
}

/// Compile a project with explicit, independently supplied standard-library and package roots.
/// All imported paths are canonicalized and confined to their selected root before parsing.
pub fn compile_project_with_roots(
    entry: &Path,
    project_root: &Path,
    stdlib_root: Option<&Path>,
    package_roots: &HashMap<String, PathBuf>,
) -> Result<Artifact, Diagnostic> {
    compile_project_with_roots_inner(
        entry,
        project_root,
        stdlib_root,
        package_roots,
        false,
        false,
    )
    .map(|(artifact, _)| artifact)
}

/// [`compile_project_with_roots`] for a file whose tests are to run. Such a file needs no `main`:
/// one without gets a `main` that does nothing.
pub fn compile_tests_with_roots(
    entry: &Path,
    project_root: &Path,
    stdlib_root: Option<&Path>,
    package_roots: &HashMap<String, PathBuf>,
) -> Result<Artifact, Diagnostic> {
    compile_project_with_roots_inner(entry, project_root, stdlib_root, package_roots, false, true)
        .map(|(artifact, _)| artifact)
}

/// Compile a project and return opt-in timings for the resolved source modules.
///
/// The ordinary [`compile_project_with_roots`] path does not read the clock or collect profiles.
pub fn compile_project_with_roots_profiled(
    entry: &Path,
    project_root: &Path,
    stdlib_root: Option<&Path>,
    package_roots: &HashMap<String, PathBuf>,
) -> Result<(Artifact, CompileProfile), Diagnostic> {
    compile_project_with_roots_inner(entry, project_root, stdlib_root, package_roots, true, false)
}

fn compile_project_with_roots_inner(
    entry: &Path,
    project_root: &Path,
    stdlib_root: Option<&Path>,
    package_roots: &HashMap<String, PathBuf>,
    profile_enabled: bool,
    for_tests: bool,
) -> Result<(Artifact, CompileProfile), Diagnostic> {
    let root = project_root.canonicalize().map_err(|error| {
        diagnostic(
            "E_PROJECT_ROOT",
            format!("cannot resolve project root: {error}"),
            Span::default(),
        )
    })?;
    if !root.is_dir() {
        return Err(diagnostic(
            "E_PROJECT_ROOT",
            "project root must be a directory",
            Span::default(),
        ));
    }
    let entry = entry.canonicalize().map_err(|error| {
        diagnostic(
            "E_PROJECT_ENTRY",
            format!("cannot resolve project entry: {error}"),
            Span::default(),
        )
    })?;
    if !entry.starts_with(&root) || !entry.is_file() {
        return Err(diagnostic(
            "E_PROJECT_ENTRY",
            "project entry must be a file inside its root",
            Span::default(),
        ));
    }
    let stdlib_root = stdlib_root
        .map(Path::canonicalize)
        .transpose()
        .map_err(|error| {
            diagnostic(
                "E_IMPORT_ROOT",
                format!("cannot resolve standard-library root: {error}"),
                Span::default(),
            )
        })?;
    let mut canonical_packages = HashMap::new();
    for (name, path) in package_roots {
        if name.is_empty() || name.contains('/') || name.contains('\\') {
            return Err(diagnostic(
                "E_IMPORT_ROOT",
                format!("invalid package root name `{name}`"),
                Span::default(),
            ));
        }
        let canonical = path.canonicalize().map_err(|error| {
            diagnostic(
                "E_IMPORT_ROOT",
                format!("cannot resolve package root `{name}`: {error}"),
                Span::default(),
            )
        })?;
        if !canonical.is_dir() {
            return Err(diagnostic(
                "E_IMPORT_ROOT",
                format!("package root `{name}` is not a directory"),
                Span::default(),
            ));
        }
        canonical_packages.insert(name.clone(), canonical);
    }
    let mut loader = ModuleLoader {
        stdlib_root: stdlib_root.clone(),
        package_roots: canonical_packages,
        nodes: Vec::new(),
        by_path: HashMap::new(),
        active: HashSet::new(),
        total_source_bytes: 0,
        profile_enabled,
        module_profiles: Vec::new(),
    };
    let entry_name = module_name(entry.strip_prefix(&root).unwrap_or(&entry));
    loader.load(&entry, &root, "", entry_name, None, 0)?;
    let mut module_profiles = loader.module_profiles;
    module_profiles.sort_by(|left, right| left.source_name.cmp(&right.source_name));
    let compiled_source_sha256 = digest_sources(
        loader
            .nodes
            .iter()
            .map(|node| (node.source_name.clone(), node.source.as_str()))
            .collect(),
    );
    let nodes = loader.nodes;

    let sources = nodes
        .iter()
        .map(|node| node.source_name.clone())
        .collect::<Vec<_>>();
    let mut program = Program {
        functions: Vec::new(),
        constants: Vec::new(),
        externals: Vec::new(),
        records: Vec::new(),
        imports: Vec::new(),
        array_elements: Vec::new(),
        enums: Vec::new(),
        labels: Vec::new(),
    };
    check_labels(&nodes, &sources)?;
    for node in &nodes {
        program.enums.extend(node.program.enums.clone());
        program.functions.extend(node.program.functions.clone());
        program.externals.extend(node.program.externals.clone());
        program.records.extend(node.program.records.clone());
        program
            .array_elements
            .extend(node.program.array_elements.clone());
    }
    // Constants may use those of the modules they import, so imported modules come first.
    fn imports_first(
        module_id: usize,
        nodes: &[ModuleNode],
        seen: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) {
        if seen.insert(module_id) {
            for (imported, _, _) in &nodes[module_id].imports {
                imports_first(*imported, nodes, seen, order);
            }
            order.push(module_id);
        }
    }
    let mut order = Vec::new();
    imports_first(0, &nodes, &mut HashSet::new(), &mut order);
    for module_id in order {
        program
            .constants
            .extend(nodes[module_id].program.constants.clone());
    }
    let has_main = nodes[0]
        .program
        .functions
        .iter()
        .any(|function| function.name == "main");
    if for_tests && !has_main {
        let idle = parse_program("fn main() -> Unit:\n    pass\n", 0)?;
        program.functions.extend(idle.functions);
    }
    desugar_enums(&mut program)?;
    let mut public_exports = HashMap::new();
    for module_id in 0..nodes.len() {
        public_module_exports(module_id, &nodes, &sources, &mut public_exports)?;
    }

    let mut scopes = HashMap::new();
    for (module_id, node) in nodes.iter().enumerate() {
        let mut scope = module_scope(&node.program);
        let own = module_scope(&node.program);
        let declared_here =
            |name: &str| own.functions.contains_key(name) || own.constants.contains_key(name);
        let mut imported_functions = HashMap::<String, usize>::new();
        let mut imported_constants = HashMap::<String, usize>::new();
        for (imported_id, import_span, _) in &node.imports {
            let imported = &public_exports[imported_id];
            let clash = |name: &str| {
                diagnostic(
                    "E_NAME_AMBIGUOUS",
                    format!("public name {name} is exported by more than one direct import"),
                    *import_span,
                )
                .with_source_name(sources[module_id].clone())
            };
            for (name, owner) in &imported.constants {
                if declared_here(name) {
                    continue;
                }
                if imported_functions.contains_key(name)
                    || imported_constants
                        .insert(name.clone(), *owner)
                        .is_some_and(|previous| previous != *owner)
                {
                    return Err(clash(name));
                }
                scope.constants.insert(name.clone(), *owner);
            }
            for (name, owner) in &imported.functions {
                if own.constants.contains_key(name) {
                    continue;
                }
                if imported_constants.contains_key(name) {
                    return Err(clash(name));
                }
                if let Some(previous_owner) = imported_functions.get(name) {
                    if *previous_owner != *owner && !own.functions.contains_key(name) {
                        return Err(diagnostic(
                            "E_NAME_AMBIGUOUS",
                            format!(
                                "public function {name} is exported by more than one direct import"
                            ),
                            *import_span,
                        )
                        .with_source_name(sources[module_id].clone()));
                    }
                } else {
                    imported_functions.insert(name.clone(), *owner);
                }
                if !scope.functions.contains_key(name) {
                    scope.functions.insert(name.clone(), *owner);
                }
            }
            scope.records.extend(imported.records.keys().cloned());
        }
        scopes.insert(module_id, scope);
    }
    let compile_program_started = profile_enabled.then(Instant::now);
    let mut artifact =
        compile_program(&sources[0], sources.clone(), program, &scopes).map_err(|error| {
            let name = sources
                .get(error.span.source_id as usize)
                .cloned()
                .unwrap_or_else(|| sources[0].clone());
            let error = std_import_hint(error, stdlib_root.as_deref(), &nodes, &scopes);
            error.with_source_name(name)
        })?;
    let compile_program_ns = compile_program_started
        .map(|started| started.elapsed().as_nanos())
        .unwrap_or_default();
    artifact.compiled_source_sha256 = Some(compiled_source_sha256);
    Ok((
        artifact,
        CompileProfile {
            modules: module_profiles,
            compile_program_ns,
        },
    ))
}

fn digest_sources(mut sources: Vec<(String, &str)>) -> String {
    sources.sort_by(|left, right| left.0.cmp(&right.0));
    let mut digest = Sha256::new();
    digest.update((sources.len() as u64).to_be_bytes());
    for (name, source) in sources {
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name.as_bytes());
        digest.update((source.len() as u64).to_be_bytes());
        digest.update(source.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn compile_program(
    source_name: &str,
    sources: Vec<String>,
    program: Program,
    scopes: &HashMap<usize, ModuleScope>,
) -> Result<Artifact, Diagnostic> {
    compile_program_instances(source_name, sources, program, scopes).map_err(|mut error| {
        error.message = sets::spell_instances(&error.message);
        error
    })
}

fn compile_program_instances(
    source_name: &str,
    sources: Vec<String>,
    mut program: Program,
    scopes: &HashMap<usize, ModuleScope>,
) -> Result<Artifact, Diagnostic> {
    let mut generics: HashMap<String, FunctionAst> = HashMap::new();
    let mut ordinary = Vec::new();
    for function in std::mem::take(&mut program.functions) {
        if function.type_params.is_empty() {
            ordinary.push(function);
        } else {
            generics.insert(
                function_symbol(function.module_id, &function.name),
                function,
            );
        }
    }
    program.functions = ordinary;
    // Generic records are templates: only the records they become are compiled.
    let mut record_generics: HashMap<String, RecordAst> = HashMap::new();
    let mut ordinary_records = Vec::new();
    for record in std::mem::take(&mut program.records) {
        if record.type_params.is_empty() {
            ordinary_records.push(record);
        } else if let Some(previous) = record_generics.insert(record.name.clone(), record) {
            return Err(diagnostic(
                "E_NAME_DUPLICATE",
                format!("record name `{}` is already declared", previous.name),
                previous.span,
            ));
        }
    }
    if let Some(clash) = ordinary_records
        .iter()
        .find(|record| record_generics.contains_key(&record.name))
    {
        return Err(diagnostic(
            "E_NAME_DUPLICATE",
            format!("record name `{}` is already declared", clash.name),
            clash.span,
        ));
    }
    program.records = ordinary_records;
    sets::declare_own_set(
        record_generics.contains_key("Set")
            || program.records.iter().any(|record| record.name == "Set"),
    );
    let mut record_instances: Vec<RecordInstance> = Vec::new();
    {
        let mut resolver = RecordResolver {
            generics: &record_generics,
            instances: &mut record_instances,
            error: None,
        };
        for function in &mut program.functions {
            resolver.function(function);
            for default in function.defaults.iter_mut().flatten() {
                resolver.expr(default);
            }
        }
        for constant in &mut program.constants {
            if let Some(ty) = &mut constant.ty {
                *ty = resolver.ty(ty, constant.span);
            }
            resolver.expr(&mut constant.value);
        }
        for external in &mut program.externals {
            let span = external.span;
            for (_, ty, _) in &mut external.params {
                *ty = resolver.ty(ty, span);
            }
            external.result = resolver.ty(&external.result, span);
        }
        for record in &mut program.records {
            for (_, ty, span) in &mut record.fields {
                *ty = resolver.ty(ty, *span);
            }
        }
        if let Some(error) = resolver.error.take() {
            return Err(error);
        }
    }
    let base = program.functions.len();
    let mut instances: Vec<PendingInstance> = Vec::new();
    loop {
        let instance_index: HashMap<String, usize> = instances
            .iter()
            .enumerate()
            .map(|(offset, instance)| (instance.key.clone(), base + offset))
            .collect();
        let mut with_instances = program.clone();
        let record_apps: HashMap<String, (String, Vec<Type>)> = record_instances
            .iter()
            .map(|instance| {
                (
                    instance.record.name.clone(),
                    (instance.base.clone(), instance.arguments.clone()),
                )
            })
            .collect();
        for (offset, instance) in instances.iter().enumerate() {
            match &instance.lambda {
                Some(lambda) => {
                    let mut lifted = lambda.clone();
                    lifted.name = format!("{}#{offset}", lifted.name);
                    with_instances.functions.push(lifted);
                }
                None => {
                    let generic = &generics[&instance.symbol];
                    let mut made = instance_function(generic, &instance.types);
                    {
                        let mut resolver = RecordResolver {
                            generics: &record_generics,
                            instances: &mut record_instances,
                            error: None,
                        };
                        resolver.function(&mut made);
                        if let Some(error) = resolver.error.take() {
                            return Err(error);
                        }
                    }
                    with_instances.functions.push(made);
                }
            }
        }
        with_instances.records.extend(
            record_instances
                .iter()
                .map(|instance| instance.record.clone()),
        );
        let pending = std::cell::RefCell::new(Vec::new());
        let pending_records = std::cell::RefCell::new(Vec::new());
        let result = compile_program_pass(
            source_name,
            sources.clone(),
            &with_instances,
            scopes,
            &instance_index,
            &pending,
            &GenericRecords {
                functions: &generics,
                generics: &record_generics,
                apps: &record_apps,
                pending: &pending_records,
            },
        );
        let discovered = pending.into_inner();
        let discovered_records = pending_records.into_inner();
        if discovered.is_empty() && discovered_records.is_empty() {
            return result;
        }
        if !discovered_records.is_empty() {
            let mut resolver = RecordResolver {
                generics: &record_generics,
                instances: &mut record_instances,
                error: None,
            };
            for (base, arguments) in &discovered_records {
                resolver.instantiate(base, arguments, Span::default());
            }
            if let Some(error) = resolver.error.take() {
                return Err(error);
            }
        }
        instances.extend(discovered);
        if instances.len() > 512 {
            return Err(diagnostic(
                "E_GENERIC_LIMIT",
                "generic functions created more than 512 instances; a generic function that calls itself with a growing type never ends",
                Span::default(),
            ));
        }
    }
}

/// What one compile pass needs to know about generic records: the templates, the type arguments
/// of each instance by its name, and a place to report an instance the pass found missing.
struct GenericRecords<'a> {
    functions: &'a HashMap<String, FunctionAst>,
    generics: &'a HashMap<String, RecordAst>,
    apps: &'a HashMap<String, (String, Vec<Type>)>,
    pending: &'a std::cell::RefCell<Vec<(String, Vec<Type>)>>,
}

fn compile_program_pass(
    source_name: &str,
    sources: Vec<String>,
    program: &Program,
    scopes: &HashMap<usize, ModuleScope>,
    instance_index: &HashMap<String, usize>,
    pending_instances: &std::cell::RefCell<Vec<PendingInstance>>,
    records_state: &GenericRecords,
) -> Result<Artifact, Diagnostic> {
    let reserved = [
        "Int",
        "Float64",
        "Bool",
        "Text",
        "Bytes",
        "Unit",
        "Json",
        "JsonError",
        "FileError",
        "TaskError",
        "List",
        "Map",
        "Option",
        "Result",
    ];
    let mut record_names = std::collections::HashSet::new();
    for record in &program.records {
        if reserved.contains(&record.name.as_str()) || !record_names.insert(record.name.clone()) {
            return Err(diagnostic(
                "E_RECORD_NAME",
                format!(
                    "record name `{}` is reserved or already declared",
                    record.name
                ),
                record.span,
            ));
        }
    }
    if let Some((module_id, name, span)) = program.array_elements.first() {
        return Err(if scopes[module_id].records.contains(name) {
            diagnostic("E_TYPE_ANNOTATION", ARRAY_ELEMENT_TYPES_MESSAGE, *span)
        } else {
            diagnostic("E_TYPE_UNKNOWN", format!("unknown type `{name}`"), *span)
        });
    }
    for record in &program.records {
        let visible = &scopes[&record.module_id].records;
        for (_, ty, span) in &record.fields {
            if !type_is_known(ty, &record_names) || !type_is_visible(ty, visible) {
                return Err(diagnostic(
                    "E_TYPE_UNKNOWN",
                    format!("unknown type `{}`", type_label(ty)),
                    *span,
                ));
            }
        }
    }
    let mut signatures: HashMap<String, (usize, Vec<Type>, Type)> = HashMap::new();
    let mut declared_function_names = HashSet::new();
    for (idx, f) in program.functions.iter().enumerate() {
        let scope = &scopes[&f.module_id];
        if record_names.contains(&f.name) {
            return Err(diagnostic(
                "E_NAME_DUPLICATE",
                format!("`{}` is both a function and a record", f.name),
                f.span,
            ));
        }
        for (_, ty, span) in &f.params {
            if !type_is_known(ty, &record_names) || !type_is_visible(ty, &scope.records) {
                return Err(diagnostic(
                    "E_TYPE_UNKNOWN",
                    format!("unknown type `{}`", type_label(ty)),
                    *span,
                ));
            }
        }
        if !type_is_known(&f.result, &record_names) || !type_is_visible(&f.result, &scope.records) {
            return Err(diagnostic(
                "E_TYPE_UNKNOWN",
                format!("unknown type `{}`", type_label(&f.result)),
                f.span,
            ));
        }
        if !declared_function_names.insert((f.module_id, f.name.clone())) {
            return Err(diagnostic(
                "E_NAME_DUPLICATE",
                format!(
                    "function {} is declared more than once in this module",
                    f.name
                ),
                f.span,
            ));
        }
        signatures.insert(
            function_symbol(f.module_id, &f.name),
            (
                idx,
                f.params.iter().map(|p| p.1.clone()).collect(),
                f.result.clone(),
            ),
        );
    }
    let mut external_signatures: HashMap<String, ExternalSignature> = HashMap::new();
    let mut declared_external_names = HashSet::new();
    for (idx, external) in program.externals.iter().enumerate() {
        let name = &external.name;
        let module_scope = &scopes[&external.module_id];
        if declared_function_names.contains(&(external.module_id, name.clone()))
            || record_names.contains(name)
            || !declared_external_names.insert((external.module_id, name.clone()))
        {
            return Err(diagnostic(
                "E_NAME_DUPLICATE",
                format!(
                    "function {} is declared more than once in this module",
                    name
                ),
                external.span,
            ));
        }
        if module_scope
            .functions
            .get(name)
            .or_else(|| module_scope.constants.get(name))
            .is_some_and(|owner| *owner != external.module_id)
        {
            return Err(diagnostic(
                "E_NAME_AMBIGUOUS",
                format!(
                    "external function {} conflicts with an imported function",
                    name
                ),
                external.span,
            ));
        }
        external_signatures.insert(
            function_symbol(external.module_id, name),
            (
                idx,
                external
                    .params
                    .iter()
                    .map(|p| (p.0.clone(), p.1.clone()))
                    .collect(),
                external.result.clone(),
                external.kind,
            ),
        );
        let mut names = HashMap::new();
        if external
            .params
            .iter()
            .any(|(_, ty, _)| !type_is_known(ty, &record_names))
            || !type_is_known(&external.result, &record_names)
        {
            return Err(diagnostic(
                "E_TYPE_UNKNOWN",
                "external declaration refers to an unknown type",
                external.span,
            ));
        }
        match external.kind {
            ExternalKind::Python => {
                if !external
                    .params
                    .iter()
                    .all(|parameter| python_bridge_type(&parameter.1))
                    || !python_bridge_type(&external.result)
                {
                    return Err(diagnostic(
                        "E_EXTERN_TYPE",
                        "current Python declarations support scalar values, Json, and nested List/Map values",
                        external.span,
                    ));
                }
            }
            ExternalKind::Host => {
                for (parameter, ty, span) in &external.params {
                    if let Some(reason) = host_wire_type_problem(ty, &program.records) {
                        return Err(diagnostic(
                            "E_EXTERN_HOST_TYPE",
                            format!(
                                "parameter `{parameter}` of host function `{name}` has type {ty:?}, which cannot cross the host boundary ({reason}); host signatures allow Int, Float64, Bool, Text, Bytes, Unit, List, Map, records, Option, Result and Json"
                            ),
                            *span,
                        ));
                    }
                }
                if let Some(reason) = host_wire_type_problem(&external.result, &program.records) {
                    return Err(diagnostic(
                        "E_EXTERN_HOST_TYPE",
                        format!(
                            "the result of host function `{name}` has type {:?}, which cannot cross the host boundary ({reason}); host signatures allow Int, Float64, Bool, Text, Bytes, Unit, List, Map, records, Option, Result and Json",
                            external.result
                        ),
                        external.span,
                    ));
                }
            }
        }
        for (parameter, _, span) in &external.params {
            if names.insert(parameter, ()).is_some() {
                return Err(diagnostic(
                    "E_NAME_DUPLICATE",
                    format!("duplicate external parameter `{parameter}`"),
                    *span,
                ));
            }
        }
    }
    let Some(entry) = program
        .functions
        .iter()
        .position(|function| function.module_id == 0 && function.name == "main")
    else {
        return Err(diagnostic(
            "E_ENTRY_MISSING",
            "module must define main",
            Span {
                line: 1,
                column: 1,
                ..Span::default()
            },
        ));
    };
    let entry_function = &program.functions[entry];
    if !entry_function.params.is_empty() || !matches!(entry_function.result, Type::Int | Type::Unit)
    {
        return Err(diagnostic(
            "E_ENTRY_SIGNATURE",
            "main must have no parameters and return Int or Unit",
            entry_function.span,
        ));
    }
    let visible_functions_by_module: HashMap<usize, HashMap<String, String>> = scopes
        .iter()
        .map(|(module_id, scope)| {
            (
                *module_id,
                scope
                    .functions
                    .iter()
                    .map(|(name, owner)| (name.clone(), function_symbol(*owner, name)))
                    .collect(),
            )
        })
        .collect();
    let visible_externals_by_module: HashMap<usize, HashMap<String, String>> = scopes
        .iter()
        .map(|(module_id, scope)| {
            (
                *module_id,
                scope
                    .externals
                    .iter()
                    .map(|(name, owner)| (name.clone(), function_symbol(*owner, name)))
                    .collect(),
            )
        })
        .collect();
    let mut global_name_counts = HashMap::<&str, usize>::new();
    for function in &program.functions {
        *global_name_counts.entry(&function.name).or_default() += 1;
    }
    let standard_functions: HashSet<String> = program
        .functions
        .iter()
        .filter(|function| {
            sources
                .get(function.module_id)
                .is_some_and(|identity| identity.starts_with("std:"))
        })
        .map(|function| function_symbol(function.module_id, &function.name))
        .collect();
    check_constant_names(program, &record_names, records_state.generics)?;
    let visible_constants_by_module: HashMap<usize, HashMap<String, String>> = scopes
        .iter()
        .map(|(module_id, scope)| {
            (
                *module_id,
                scope
                    .constants
                    .iter()
                    .map(|(name, owner)| (name.clone(), function_symbol(*owner, name)))
                    .collect(),
            )
        })
        .collect();
    let mut constants: HashMap<String, Constant> = HashMap::new();
    // Each constant is checked as the one `let` of a function of its own, whose code is thrown
    // away: a use builds the value where it stands.
    let checks: Vec<FunctionAst> = program
        .constants
        .iter()
        .map(|constant| FunctionAst {
            name: constant.name.clone(),
            type_params: Vec::new(),
            params: Vec::new(),
            defaults: Vec::new(),
            result: Type::Unit,
            body: vec![Stmt::Let(
                constant.name.clone(),
                false,
                constant.ty.clone(),
                constant.value.clone(),
                constant.span,
            )],
            span: constant.span,
            public: constant.public,
            module_id: constant.module_id,
        })
        .collect();
    let record_definitions: Vec<RecordDefinition> = program
        .records
        .iter()
        .map(|record| RecordDefinition {
            name: record_name(&record.name, &program.enums),
            fields: record
                .fields
                .iter()
                .enumerate()
                .map(|(index, (name, ty, _))| RecordField {
                    name: name.clone(),
                    ty: ty.clone(),
                    labels: record
                        .field_labels
                        .get(index)
                        .map(|labels| labels.iter().map(|(label, _)| label.clone()).collect())
                        .unwrap_or_default(),
                })
                .collect(),
        })
        .collect();
    let views = ModuleViews {
        functions: &visible_functions_by_module,
        externals: &visible_externals_by_module,
        constants: &visible_constants_by_module,
        scopes,
        record_definitions,
        defaults: Default::default(),
    };
    let declarations: HashMap<String, &FunctionAst> = program
        .functions
        .iter()
        .map(|function| {
            (
                function_symbol(function.module_id, &function.name),
                function,
            )
        })
        .collect();
    let mut functions = Vec::new();
    for (position, f) in checks.iter().chain(&program.functions).enumerate() {
        let constant = program.constants.get(position);
        let mut compiler = FnCompiler {
            ast: f,
            signatures: &signatures,
            external_signatures: &external_signatures,
            records: &program.records,
            visible_functions: &visible_functions_by_module[&f.module_id],
            visible_externals: &visible_externals_by_module[&f.module_id],
            visible_constants: &visible_constants_by_module[&f.module_id],
            constants: &constants,
            views: &views,
            folding: false,
            declarations: &declarations,
            visible_records: &scopes[&f.module_id].records,
            standard_functions: &standard_functions,
            generics: records_state.functions,
            instance_index,
            pending_instances,
            record_generics: records_state.generics,
            record_apps: records_state.apps,
            pending_records: records_state.pending,
            locals: Locals::default(),
            next_local: 0,
            code: Vec::new(),
            loops: Vec::new(),
            boundary_args: Vec::new(),
            together_floors: Vec::new(),
            split_targets: split_targets_of(&f.body),
            on_stack: None,
            local_groups: HashMap::new(),
        };
        compiler.check_defaults()?;
        let discards = f.params.iter().filter(|(name, _, _)| name == "_").count();
        for (name, ty, span) in &f.params {
            let slot = compiler.next_local;
            compiler.next_local += 1;
            // Several `_` parameters take their arguments and bind nothing. A single one is a
            // name like any other, as it has always been.
            if name == "_" && discards > 1 {
                continue;
            }
            if compiler
                .locals
                .insert(
                    name.clone(),
                    Local {
                        slot,
                        ty: ty.clone(),
                        mutable: false,
                        split: None,
                    },
                )
                .is_some()
            {
                return Err(diagnostic(
                    "E_NAME_DUPLICATE",
                    format!("duplicate parameter `{name}`"),
                    *span,
                ));
            }
        }
        if compiler.type_has_task(&f.result) {
            return Err(diagnostic(
                "E_SCOPE_ESCAPE",
                "a function cannot return a task or a channel: they belong to their `together:` block",
                f.span,
            ));
        }
        if let Some(constant) = constant {
            if let Some(ty) = &constant.ty {
                if !type_is_known(ty, &record_names)
                    || !type_is_visible(ty, &scopes[&constant.module_id].records)
                {
                    return Err(diagnostic(
                        "E_TYPE_UNKNOWN",
                        format!("unknown type `{}`", type_label(ty)),
                        constant.span,
                    ));
                }
            }
            compiler.constant_value(&constant.value)?;
            // The statement is the type check; the value comes from running the expression.
            compiler.folding = true;
            compiler.stmts(&f.body)?;
            let ty = compiler.locals[&constant.name].ty.clone();
            let (_, value) = compiler.fold(constant.module_id, &constant.value, Some(&ty))?;
            let value = value.ok_or_else(|| {
                diagnostic(
                    "E_TYPE_MISMATCH",
                    "constant has another type",
                    constant.span,
                )
            })?;
            constants.insert(
                function_symbol(constant.module_id, &constant.name),
                Constant { ty, value },
            );
            continue;
        }
        compiler.stmts(&f.body)?;
        if f.result == Type::Unit {
            compiler.emit(Op::Const(Value::Unit), f.span);
            compiler.emit(Op::Return, f.span);
        } else if !block_returns(&f.body) {
            return Err(diagnostic(
                "E_RETURN_MISSING",
                format!("function `{}` must return a value on every path", f.name),
                f.span,
            ));
        }
        let display_name = if global_name_counts
            .get(f.name.as_str())
            .copied()
            .unwrap_or(0)
            > 1
            && !(f.module_id == 0 && f.name == "main")
        {
            format!("@module/{}/{}", f.module_id, f.name)
        } else {
            f.name.clone()
        };
        functions.push(Function {
            name: display_name,
            parameters: f.params.iter().map(|p| p.1.clone()).collect(),
            result: f.result.clone(),
            local_count: compiler.next_local,
            code: compiler.code,
        });
    }
    let artifact = Artifact {
        format_version: Artifact::CURRENT_VERSION,
        build_metadata: None,
        compiled_source_sha256: None,
        source_name: source_name.into(),
        sources,
        entry: "main".into(),
        functions,
        externals: program
            .externals
            .iter()
            .map(|external| ExternalFunction {
                kind: external.kind,
                name: external.name.clone(),
                module: external.module.clone(),
                callable: external.callable.clone(),
                parameter_names: external
                    .params
                    .iter()
                    .map(|parameter| parameter.0.clone())
                    .collect(),
                parameters: external
                    .params
                    .iter()
                    .map(|parameter| parameter.1.clone())
                    .collect(),
                result: external.result.clone(),
            })
            .collect(),
        records: views.record_definitions,
    };
    guion_model::validate_sort_comparator_effects(&artifact)
        .map_err(|message| diagnostic("E_SORT_EFFECT", message, Span::default()))?;
    Ok(artifact)
}

/// A constant's name is its own: no other constant, function or external of the module has it,
/// and no record or built-in value of the program does.
fn check_constant_names(
    program: &Program,
    records: &HashSet<String>,
    generics: &HashMap<String, RecordAst>,
) -> Result<(), Diagnostic> {
    let mut declared = HashSet::new();
    for constant in &program.constants {
        let name = constant.name.as_str();
        let duplicate =
            |message: String| Err(diagnostic("E_NAME_DUPLICATE", message, constant.span));
        if matches!(name, "None" | "Some" | "Ok" | "Err" | "true" | "false") {
            return duplicate(format!("`{name}` is already a built-in name"));
        }
        if records.contains(name) || generics.contains_key(name) {
            return duplicate(format!("`{name}` is both a constant and a record"));
        }
        let here = |module_id: usize, other: &str| module_id == constant.module_id && other == name;
        if program.functions.iter().any(|f| here(f.module_id, &f.name))
            || program.externals.iter().any(|f| here(f.module_id, &f.name))
        {
            return duplicate(format!("`{name}` is both a constant and a function"));
        }
        if !declared.insert((constant.module_id, name)) {
            return duplicate(format!(
                "constant {name} is declared more than once in this module"
            ));
        }
    }
    Ok(())
}

/// The artifact name of a record; the record an `enum` lowered to carries its variants.
fn record_name(name: &str, enums: &[EnumAst]) -> guion_model::RecordName {
    let variants = enums
        .iter()
        .find(|declared| declared.name == name)
        .map(|declared| {
            declared
                .variants
                .iter()
                .map(|variant| (variant.name.clone(), variant.fields.len()))
                .collect()
        })
        .unwrap_or_default();
    guion_model::RecordName::of_enum(name, variants)
}

/// What a builtin's non-generic argument is, for the `E_FN_NOT_SERIALIZABLE` message.
fn boundary_label(name: &str) -> String {
    let label = if name.starts_with("json_") {
        "a JSON conversion"
    } else if name.starts_with("csv_") {
        "a CSV conversion"
    } else if name.starts_with("native_toml_") {
        "a TOML conversion"
    } else if name.starts_with("native_sqlite_") {
        "a SQLite parameter or result"
    } else if name.starts_with("native_process_") || name == "args" || name == "env" {
        "process arguments or the environment"
    } else if name.starts_with("http_") {
        "an HTTP request or response"
    } else if name == "print" || name == "eprint" {
        "program output"
    } else if name.starts_with("read_") || name.starts_with("write_") {
        "a file"
    } else {
        return format!("the builtin `{name}`");
    };
    label.to_owned()
}

fn type_is_known(ty: &Type, records: &std::collections::HashSet<String>) -> bool {
    match ty {
        Type::Record(name) => records.contains(name),
        Type::NativeResource(name) => matches!(
            name.as_str(),
            "FileReader"
                | "FileWriter"
                | "Db"
                | "Transaction"
                | "TomlDocument"
                | "XmlDocument"
                | "XmlReader"
                | "XmlWriter"
        ),
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_is_known(item, records)
        }
        Type::Result(ok, err) => type_is_known(ok, records) && type_is_known(err, records),
        Type::Fn(parameters, result) => {
            parameters
                .iter()
                .all(|parameter| type_is_known(parameter, records))
                && type_is_known(result, records)
        }
        _ => true,
    }
}

fn type_is_visible(ty: &Type, records: &HashSet<String>) -> bool {
    match ty {
        Type::Record(name) => records.contains(name) || is_instance_name(name),
        Type::NativeResource(name) => matches!(
            name.as_str(),
            "FileReader"
                | "FileWriter"
                | "Db"
                | "Transaction"
                | "TomlDocument"
                | "XmlDocument"
                | "XmlReader"
                | "XmlWriter"
        ),
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_is_visible(item, records)
        }
        Type::Result(ok, err) => type_is_visible(ok, records) && type_is_visible(err, records),
        Type::Fn(parameters, result) => {
            parameters
                .iter()
                .all(|parameter| type_is_visible(parameter, records))
                && type_is_visible(result, records)
        }
        _ => true,
    }
}

/// `namespace` of an `extern host` target: parts of `[a-z][a-z0-9_]*` joined by `.`.
fn host_namespace_is_valid(namespace: &str) -> bool {
    !namespace.is_empty() && namespace.split('.').all(host_function_is_valid)
}

/// `function` of an `extern host` target: `[a-z][a-z0-9_]*`.
fn host_function_is_valid(part: &str) -> bool {
    let mut chars = part.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Why `ty` cannot appear in a host function signature, or `None` if the browser ABI can carry it
/// (`Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `List`, `Map`, records, `Option`, `Result`,
/// `Json`). A record is checked field by field.
fn host_wire_type_problem(ty: &Type, records: &[RecordAst]) -> Option<String> {
    fn walk(ty: &Type, records: &[RecordAst], seen: &mut Vec<String>) -> Option<String> {
        match ty {
            Type::Int
            | Type::Float64
            | Type::Bool
            | Type::Text
            | Type::Bytes
            | Type::Unit
            | Type::Json => None,
            Type::List(item) | Type::Map(item) | Type::Option(item) => walk(item, records, seen),
            Type::Result(ok, err) => walk(ok, records, seen).or_else(|| walk(err, records, seen)),
            Type::Record(name) if guion_model::is_set_name(name) => Some("a Set".into()),
            Type::Record(name) if guion_model::is_tuple_name(name) => Some("a tuple".into()),
            Type::Record(name) => {
                if seen.contains(name) {
                    return None;
                }
                seen.push(name.clone());
                let found = records.iter().find(|record| &record.name == name);
                let problem = found.and_then(|record| {
                    record.fields.iter().find_map(|(field, field_ty, _)| {
                        walk(field_ty, records, seen)
                            .map(|reason| format!("field `{field}` of record `{name}`: {reason}"))
                    })
                });
                seen.pop();
                problem
            }
            Type::RecordApp(_, arguments) => arguments
                .iter()
                .find_map(|argument| walk(argument, records, seen)),
            Type::IntMap(_) => Some("a Map with Int keys is not a wire type".into()),
            Type::TaskError | Type::JsonError | Type::FileError | Type::HttpError => {
                Some("a host-error type".into())
            }
            Type::NativeResource(_) => Some("a native resource type".into()),
            Type::Task(_) | Type::Channel(_) => Some("a task or channel type".into()),
            Type::Fn(_, _) => Some("a function type".into()),
            Type::Array(_) => Some("an array type".into()),
        }
    }
    walk(ty, records, &mut Vec::new())
}

fn python_bridge_type(ty: &Type) -> bool {
    match ty {
        Type::Int
        | Type::Float64
        | Type::Bool
        | Type::Text
        | Type::Bytes
        | Type::Unit
        | Type::Json => true,
        Type::List(item) => python_bridge_type(item),
        Type::Map(item) => python_bridge_type(item),
        Type::Record(_) => false,
        Type::NativeResource(_)
        | Type::Array(_)
        | Type::Fn(_, _)
        | Type::Task(_)
        | Type::Channel(_)
        | Type::IntMap(_)
        | Type::RecordApp(_, _) => false,
        Type::Option(_)
        | Type::Result(_, _)
        | Type::TaskError
        | Type::JsonError
        | Type::FileError
        | Type::HttpError => false,
    }
}

fn type_contains_native_resource(ty: &Type) -> bool {
    match ty {
        Type::NativeResource(_) => true,
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_contains_native_resource(item)
        }
        Type::Result(ok, err) => {
            type_contains_native_resource(ok) || type_contains_native_resource(err)
        }
        Type::Fn(parameters, result) => {
            parameters.iter().any(type_contains_native_resource)
                || type_contains_native_resource(result)
        }
        _ => false,
    }
}

fn block_returns(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(_, _)) => true,
        Some(Stmt::If(_, yes, no, _)) => !no.is_empty() && block_returns(yes) && block_returns(no),
        Some(Stmt::Match(_, arms, _)) => {
            arms.len() == 2 && arms.iter().all(|arm| block_returns(&arm.body))
        }
        _ => false,
    }
}
