//! A JSON number that keeps the text it was written with.

use crate::error::{Code, Error};
use crate::float::f64_text;
use crate::parse::Parser;
use std::fmt::{self, Debug, Display};
use std::str::FromStr;

/// A JSON number. The number is stored as text, so `12345678901234567890123` and `1.10` are
/// written back exactly as they were read (an exponent is normalised to `e` with a sign, and `-0`
/// as an integer is `0`). The conversions read the text each time.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Number {
    text: Digits,
}

/// The text of a number. Most numbers are short enough to sit in the value itself, so parsing
/// one allocates nothing. A text has one form for its length, so the derived equality and hash
/// compare texts.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Digits {
    Inline { len: u8, bytes: [u8; INLINE_DIGITS] },
    Heap(Box<str>),
}

const INLINE_DIGITS: usize = 22;

impl Digits {
    #[inline]
    fn new(text: &str) -> Digits {
        if text.len() <= INLINE_DIGITS {
            let mut bytes = [0; INLINE_DIGITS];
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            Digits::Inline {
                len: text.len() as u8,
                bytes,
            }
        } else {
            Digits::Heap(text.into())
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Digits::Inline { len, bytes } => std::str::from_utf8(&bytes[..usize::from(*len)])
                .expect("inline digits are copied from text"),
            Digits::Heap(text) => text,
        }
    }
}

impl Number {
    /// An exact integer in `i64` range.
    pub fn is_i64(&self) -> bool {
        self.as_i64().is_some()
    }

    /// An exact integer in `u64` range.
    pub fn is_u64(&self) -> bool {
        self.as_u64().is_some()
    }

    /// Written with a fraction or an exponent, and finite as an `f64`.
    pub fn is_f64(&self) -> bool {
        if self
            .as_str()
            .bytes()
            .any(|byte| matches!(byte, b'.' | b'e' | b'E'))
        {
            return self.as_str().parse::<f64>().is_ok_and(f64::is_finite);
        }
        false
    }

    /// The value as an `i64` when the text is an integer in range.
    pub fn as_i64(&self) -> Option<i64> {
        self.as_str().parse().ok()
    }

    /// The value as a `u64` when the text is a non-negative integer in range.
    pub fn as_u64(&self) -> Option<u64> {
        self.as_str().parse().ok()
    }

    /// The value as an `i128` when the text is an integer in range.
    pub fn as_i128(&self) -> Option<i128> {
        self.as_str().parse().ok()
    }

    /// The value as a `u128` when the text is a non-negative integer in range.
    pub fn as_u128(&self) -> Option<u128> {
        self.as_str().parse().ok()
    }

    /// The nearest `f64`, or `None` when it overflows to infinity.
    pub fn as_f64(&self) -> Option<f64> {
        self.as_str()
            .parse::<f64>()
            .ok()
            .filter(|float| float.is_finite())
    }

    /// A number from a finite `f64`, written as the shortest text that reads back identically.
    /// NaN and the infinities are not JSON numbers.
    pub fn from_f64(value: f64) -> Option<Number> {
        value.is_finite().then(|| Number {
            text: Digits::new(&f64_text(value)),
        })
    }

    pub fn from_i128(value: i128) -> Option<Number> {
        Some(Number {
            text: Digits::new(&value.to_string()),
        })
    }

    pub fn from_u128(value: u128) -> Option<Number> {
        Some(Number {
            text: Digits::new(&value.to_string()),
        })
    }

    /// The text of the number.
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// A number from text that is already normalised JSON number text.
    pub(crate) fn from_text(text: &str) -> Number {
        Number {
            text: Digits::new(text),
        }
    }
}

impl Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Debug for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Number({})", self.as_str())
    }
}

impl FromStr for Number {
    type Err = Error;

    /// Reads one JSON number, with the same normalisation the parser applies.
    fn from_str(text: &str) -> Result<Number, Error> {
        match Parser::from_str(text).parse_number_document() {
            Ok(number) => Ok(number),
            Err(error) => Err(match error.code() {
                Code::ExpectedSomeValue | Code::TrailingCharacters => {
                    Error::syntax(Code::InvalidNumber, 0, 0)
                }
                _ => error,
            }),
        }
    }
}

macro_rules! number_from_integer {
    ($($ty:ty),*) => {
        $(
            impl From<$ty> for Number {
                fn from(value: $ty) -> Self {
                    Number {
                        text: Digits::new(&value.to_string()),
                    }
                }
            }
        )*
    };
}

number_from_integer!(u8, u16, u32, u64, usize, u128, i8, i16, i32, i64, isize, i128);
