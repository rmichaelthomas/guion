//! Errors with the line and column of the text that caused them.

use std::fmt;

/// A TOML problem: what is wrong and where, as a byte offset into the text and as a one-based line and
/// column (columns count characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
    offset: usize,
    line: usize,
    column: usize,
}

impl Error {
    pub(crate) fn at(source: &str, offset: usize, message: impl Into<String>) -> Self {
        // Input that ends where more was needed is reported at the end of its last line, not on a line of
        // its own after the final line break.
        let mut shown = offset;
        if offset >= source.len() && source.ends_with('\n') {
            shown = source.len() - 1;
            if source.ends_with("\r\n") {
                shown -= 1;
            }
        }
        let (line, column) = line_column(source, shown);
        Self {
            message: message.into(),
            offset,
            line,
            column,
        }
    }

    /// An error with no place in a text (a value that cannot be written, a path that cannot be edited).
    pub(crate) fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            offset: 0,
            line: 0,
            column: 0,
        }
    }

    /// What is wrong, without the place.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The byte offset of the problem in the text.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// The one-based line, or 0 when the problem has no place in a text.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The one-based column in characters, or 0 when the problem has no place in a text.
    pub fn column(&self) -> usize {
        self.column
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            formatter.write_str(&self.message)
        } else {
            write!(
                formatter,
                "TOML parse error at line {}, column {}: {}",
                self.line, self.column, self.message
            )
        }
    }
}

impl std::error::Error for Error {}

/// The one-based line and character column of a byte offset.
pub fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &source[..end];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}
