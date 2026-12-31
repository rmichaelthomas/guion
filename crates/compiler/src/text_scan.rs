//! Where a text literal ends, and where the expression in each hole of f-text lies.
//!
//! A hole holds any expression, text literals and f-text included, so the `"` that ends an f-text
//! is not simply the next one. The lexer and the tools that read source a line at a time (the
//! formatter, the linter, the statement joiner) all ask here, so they agree.

use std::ops::Range;

/// How many f-texts may stand inside one another.
const DEPTH: usize = 32;

/// Why a text literal has no end, or a hole in it no closing `}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProblem {
    /// The literal's closing quote is missing.
    Unclosed,
    /// A `{` has no `}` before the text ends.
    HoleUnclosed,
    /// A text literal that begins inside a hole is not closed.
    StringInHoleUnclosed,
    /// f-texts inside one another past the limit.
    TooDeep,
}

#[derive(Clone, Debug)]
pub struct TextLiteral {
    /// The byte after the closing quote; the length of the source when there is none.
    pub end: usize,
    pub problem: Option<TextProblem>,
    /// The expression of each hole, without its braces and format.
    pub holes: Vec<Range<usize>>,
}

/// The text literal whose opening quote is at `quote`. It is f-text when an `f` that begins a word
/// touches the quote.
pub fn scan_text(source: &[u8], quote: usize) -> TextLiteral {
    scan(source, quote, 0)
}

fn is_format(source: &[u8], quote: usize) -> bool {
    quote > 0
        && source[quote - 1] == b'f'
        && (quote < 2 || !(source[quote - 2].is_ascii_alphanumeric() || source[quote - 2] == b'_'))
}

/// The byte after the escape whose `\` is at `at`.
fn after_escape(source: &[u8], at: usize) -> usize {
    if source.get(at + 1) == Some(&b'u') && source.get(at + 2) == Some(&b'{') {
        if let Some(close) = source[at + 3..].iter().position(|byte| *byte == b'}') {
            return at + 3 + close + 1;
        }
    }
    (at + 2).min(source.len())
}

fn scan(source: &[u8], quote: usize, depth: usize) -> TextLiteral {
    let format = is_format(source, quote);
    let mut holes = Vec::new();
    let failed = |problem, holes| TextLiteral {
        end: source.len(),
        problem: Some(problem),
        holes,
    };
    if depth >= DEPTH {
        return failed(TextProblem::TooDeep, holes);
    }
    // A `{` written `\u{7b}` pairs with the `{` after it, as two braces do.
    let mut lone_brace = false;
    let mut at = quote + 1;
    while at < source.len() {
        match source[at] {
            b'"' => {
                return TextLiteral {
                    end: at + 1,
                    problem: None,
                    holes,
                }
            }
            b'\\' => {
                let next = after_escape(source, at);
                if source[at..next].eq_ignore_ascii_case(b"\\u{7b}") {
                    lone_brace = !lone_brace;
                }
                at = next;
            }
            b'{' if format => {
                if lone_brace {
                    lone_brace = false;
                    at += 1;
                } else if source.get(at + 1) == Some(&b'{') {
                    at += 2;
                } else {
                    let end = match walk(source, at + 1, depth) {
                        Ok(end) => end,
                        Err(problem) => return failed(problem, holes),
                    };
                    holes.push(at + 1..end);
                    at = end;
                    // What follows the `:` says how to show the value; it ends at the `}`.
                    while at < source.len() && !matches!(source[at], b'}' | b'"') {
                        at = if source[at] == b'\\' {
                            after_escape(source, at)
                        } else {
                            at + 1
                        };
                    }
                    if source.get(at) == Some(&b'}') {
                        at += 1;
                    }
                }
            }
            _ => at += 1,
        }
    }
    failed(TextProblem::Unclosed, holes)
}

/// Where the expression of the hole that begins at `from` ends: at its `}`, or at the `:` that
/// begins its format.
pub(crate) fn hole_end(source: &[u8], from: usize) -> Result<usize, TextProblem> {
    walk(source, from, 0)
}

fn walk(source: &[u8], from: usize, depth: usize) -> Result<usize, TextProblem> {
    let (mut braces, mut brackets) = (0usize, 0usize);
    let mut at = from;
    while at < source.len() {
        match source[at] {
            b'\\' => {
                at = after_escape(source, at);
                continue;
            }
            b'"' => {
                let inner = scan(source, at, depth + 1);
                match inner.problem {
                    None => at = inner.end,
                    Some(TextProblem::TooDeep) => return Err(TextProblem::TooDeep),
                    // A `}` further on says the hole was meant to close after the text.
                    Some(_) if source[at + 1..].contains(&b'}') => {
                        return Err(TextProblem::StringInHoleUnclosed)
                    }
                    Some(_) => return Err(TextProblem::HoleUnclosed),
                }
                continue;
            }
            b'{' => braces += 1,
            b'}' if braces == 0 => return Ok(at),
            b'}' => braces -= 1,
            b'(' | b'[' => brackets += 1,
            b')' | b']' => brackets = brackets.saturating_sub(1),
            b':' if braces == 0 && brackets == 0 => return Ok(at),
            // A comment: nothing after it is read, up to the hole's end.
            b'#' => {
                return source[at..]
                    .iter()
                    .position(|byte| *byte == b'}')
                    .map(|found| at + found)
                    .ok_or(TextProblem::HoleUnclosed)
            }
            _ => {}
        }
        at += 1;
    }
    Err(TextProblem::HoleUnclosed)
}
