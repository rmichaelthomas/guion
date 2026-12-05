//! JSON errors: a code, and the line and column the parser had reached.

use std::fmt::{self, Debug, Display};

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    Message(Box<str>),
    EofWhileParsingList,
    EofWhileParsingObject,
    EofWhileParsingString,
    EofWhileParsingValue,
    ExpectedColon,
    ExpectedListCommaOrEnd,
    ExpectedObjectCommaOrEnd,
    ExpectedSomeIdent,
    ExpectedSomeValue,
    InvalidEscape,
    InvalidNumber,
    NumberOutOfRange,
    InvalidUnicodeCodePoint,
    ControlCharacterWhileParsingString,
    KeyMustBeAString,
    LoneLeadingSurrogateInHexEscape,
    TrailingComma,
    TrailingCharacters,
    UnexpectedEndOfHexEscape,
    RecursionLimitExceeded,
    /// An object repeated a key. Only parsers asked to reject duplicates report this.
    DuplicateKey(Box<str>),
}

/// The broad kind of an [`Error`].
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Category {
    /// The input ended in the middle of a value.
    Eof,
    /// The input is not valid JSON.
    Syntax,
    /// The JSON is valid but does not have the expected shape.
    Data,
}

/// A JSON error. The line and column are 1-based for the line and count the bytes before the
/// error on that line; both are 0 for errors that do not come from a position in text.
pub struct Error {
    inner: Box<Inner>,
}

struct Inner {
    code: Code,
    line: usize,
    column: usize,
}

impl Error {
    pub(crate) fn syntax(code: Code, line: usize, column: usize) -> Self {
        Error {
            inner: Box::new(Inner { code, line, column }),
        }
    }

    /// An error with a message and no position, for values that do not have the expected shape.
    pub fn custom(message: impl Display) -> Self {
        Error::syntax(Code::Message(message.to_string().into_boxed_str()), 0, 0)
    }

    /// The line of the error, counting from 1, or 0 when it has no position.
    pub fn line(&self) -> usize {
        self.inner.line
    }

    /// The column of the error, or 0 when it has no position.
    pub fn column(&self) -> usize {
        self.inner.column
    }

    pub fn code(&self) -> &Code {
        &self.inner.code
    }

    pub fn classify(&self) -> Category {
        match self.inner.code {
            Code::Message(_) => Category::Data,
            Code::EofWhileParsingList
            | Code::EofWhileParsingObject
            | Code::EofWhileParsingString
            | Code::EofWhileParsingValue => Category::Eof,
            _ => Category::Syntax,
        }
    }

    pub fn is_syntax(&self) -> bool {
        self.classify() == Category::Syntax
    }

    pub fn is_eof(&self) -> bool {
        self.classify() == Category::Eof
    }

    pub fn is_data(&self) -> bool {
        self.classify() == Category::Data
    }
}

impl Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Message(message) => f.write_str(message),
            Code::EofWhileParsingList => f.write_str("EOF while parsing a list"),
            Code::EofWhileParsingObject => f.write_str("EOF while parsing an object"),
            Code::EofWhileParsingString => f.write_str("EOF while parsing a string"),
            Code::EofWhileParsingValue => f.write_str("EOF while parsing a value"),
            Code::ExpectedColon => f.write_str("expected `:`"),
            Code::ExpectedListCommaOrEnd => f.write_str("expected `,` or `]`"),
            Code::ExpectedObjectCommaOrEnd => f.write_str("expected `,` or `}`"),
            Code::ExpectedSomeIdent => f.write_str("expected ident"),
            Code::ExpectedSomeValue => f.write_str("expected value"),
            Code::InvalidEscape => f.write_str("invalid escape"),
            Code::InvalidNumber => f.write_str("invalid number"),
            Code::NumberOutOfRange => f.write_str("number out of range"),
            Code::InvalidUnicodeCodePoint => f.write_str("invalid unicode code point"),
            Code::ControlCharacterWhileParsingString => {
                f.write_str("control character (\\u0000-\\u001F) found while parsing a string")
            }
            Code::KeyMustBeAString => f.write_str("key must be a string"),
            Code::LoneLeadingSurrogateInHexEscape => {
                f.write_str("lone leading surrogate in hex escape")
            }
            Code::TrailingComma => f.write_str("trailing comma"),
            Code::TrailingCharacters => f.write_str("trailing characters"),
            Code::UnexpectedEndOfHexEscape => f.write_str("unexpected end of hex escape"),
            Code::RecursionLimitExceeded => f.write_str("recursion limit exceeded"),
            Code::DuplicateKey(key) => write!(f, "duplicate key `{key}`"),
        }
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.inner.line == 0 {
            Display::fmt(&self.inner.code, f)
        } else {
            write!(
                f,
                "{} at line {} column {}",
                self.inner.code, self.inner.line, self.inner.column
            )
        }
    }
}

impl Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Error({:?}, line: {}, column: {})",
            self.inner.code.to_string(),
            self.inner.line,
            self.inner.column
        )
    }
}

impl std::error::Error for Error {}

impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        let kind = match error.classify() {
            Category::Eof => std::io::ErrorKind::UnexpectedEof,
            Category::Syntax | Category::Data => std::io::ErrorKind::InvalidData,
        };
        std::io::Error::new(kind, error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
