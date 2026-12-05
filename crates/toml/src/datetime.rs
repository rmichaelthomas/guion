//! TOML's four date and time values: offset date-time, local date-time, local date and local time.

use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
    /// `None` when the text left the seconds out (TOML 1.1).
    pub second: Option<u8>,
    pub nanosecond: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Offset {
    Z,
    Custom { minutes: i16 },
}

/// A date and time as TOML writes them. Which of the three parts are present says which of the four kinds it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Datetime {
    pub date: Option<Date>,
    pub time: Option<Time>,
    pub offset: Option<Offset>,
}

/// What kind of date and time a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatetimeKind {
    Offset,
    LocalDateTime,
    LocalDate,
    LocalTime,
}

impl Datetime {
    /// Microseconds since 1970-01-01T00:00:00Z of an offset date-time (fractions finer than a microsecond
    /// are cut off); `None` for the three kinds that name no instant.
    pub fn unix_microseconds(&self) -> Option<i64> {
        let (Some(date), Some(time), Some(offset)) = (self.date, self.time, self.offset) else {
            return None;
        };
        // Days from the civil date (proleptic Gregorian), as in Howard Hinnant's algorithm.
        let year = i64::from(date.year) - i64::from(date.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month = i64::from(date.month);
        let shifted = if month > 2 { month - 3 } else { month + 9 };
        let day_of_year = (153 * shifted + 2) / 5 + i64::from(date.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = era * 146_097 + day_of_era - 719_468;
        let minutes = match offset {
            Offset::Z => 0,
            Offset::Custom { minutes } => i64::from(minutes),
        };
        let seconds = days * 86_400
            + i64::from(time.hour) * 3_600
            + i64::from(time.minute) * 60
            + i64::from(time.second.unwrap_or(0))
            - minutes * 60;
        Some(seconds * 1_000_000 + i64::from(time.nanosecond.unwrap_or(0) / 1_000))
    }

    pub fn kind(&self) -> DatetimeKind {
        match (
            self.date.is_some(),
            self.time.is_some(),
            self.offset.is_some(),
        ) {
            (true, true, true) => DatetimeKind::Offset,
            (true, true, false) => DatetimeKind::LocalDateTime,
            (true, false, _) => DatetimeKind::LocalDate,
            _ => DatetimeKind::LocalTime,
        }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

impl fmt::Display for Time {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:02}:{:02}", self.hour, self.minute)?;
        if let Some(second) = self
            .second
            .or_else(|| self.nanosecond.is_some().then_some(0))
        {
            write!(formatter, ":{second:02}")?;
        }
        if let Some(nanosecond) = self.nanosecond {
            let digits = format!("{nanosecond:09}");
            let mut digits = digits.trim_end_matches('0');
            if digits.is_empty() {
                digits = "0";
            }
            write!(formatter, ".{digits}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Offset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Z => formatter.write_str("Z"),
            Self::Custom { mut minutes } => {
                let mut sign = '+';
                if minutes < 0 {
                    minutes = -minutes;
                    sign = '-';
                }
                write!(formatter, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)
            }
        }
    }
}

impl fmt::Display for Datetime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(date) = &self.date {
            write!(formatter, "{date}")?;
        }
        if let Some(time) = &self.time {
            if self.date.is_some() {
                formatter.write_str("T")?;
            }
            write!(formatter, "{time}")?;
        }
        if let Some(offset) = &self.offset {
            write!(formatter, "{offset}")?;
        }
        Ok(())
    }
}

/// Why a date and time did not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatetimeError {
    pub message: &'static str,
    /// Where in the text, as a byte offset.
    pub at: usize,
}

impl fmt::Display for DatetimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for DatetimeError {}

impl FromStr for Datetime {
    type Err = DatetimeError;

    /// Reads exactly one TOML date or time (TOML 1.1: the seconds may be left out).
    fn from_str(text: &str) -> Result<Self, DatetimeError> {
        Datetime::parse(text, true)
    }
}

impl Datetime {
    /// Reads exactly one date or time. `optional_seconds` is TOML 1.1; TOML 1.0 requires the seconds.
    pub fn parse(text: &str, optional_seconds: bool) -> Result<Datetime, DatetimeError> {
        let (value, end) = scan(text.as_bytes(), 0, optional_seconds)?;
        if end != text.len() {
            return Err(DatetimeError {
                message: "unexpected characters after the date or time",
                at: end,
            });
        }
        Ok(value)
    }
}

fn digit(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at)
        .and_then(|byte| byte.is_ascii_digit().then(|| u32::from(byte - b'0')))
}

fn two(bytes: &[u8], at: usize, what: &'static str) -> Result<u8, DatetimeError> {
    match (digit(bytes, at), digit(bytes, at + 1)) {
        (Some(high), Some(low)) => Ok((high * 10 + low) as u8),
        _ => Err(DatetimeError { message: what, at }),
    }
}

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Whether the text at `at` starts a date (`dddd-`) or a time (`dd:`).
pub(crate) fn starts_datetime(bytes: &[u8], at: usize) -> bool {
    (0..4).all(|index| digit(bytes, at + index).is_some()) && bytes.get(at + 4) == Some(&b'-')
        || (digit(bytes, at).is_some()
            && digit(bytes, at + 1).is_some()
            && bytes.get(at + 2) == Some(&b':'))
}

/// Reads a date and time that starts at `start`; returns the value and the offset just after it.
pub(crate) fn scan(
    bytes: &[u8],
    start: usize,
    optional_seconds: bool,
) -> Result<(Datetime, usize), DatetimeError> {
    let mut at = start;
    let mut date = None;
    if (0..4).all(|index| digit(bytes, at + index).is_some()) && bytes.get(at + 4) == Some(&b'-') {
        let year = (0..4).fold(0u32, |sum, index| {
            sum * 10 + digit(bytes, at + index).unwrap_or(0)
        }) as u16;
        let month = two(bytes, at + 5, "invalid month")?;
        if bytes.get(at + 7) != Some(&b'-') {
            return Err(DatetimeError {
                message: "expected a '-' between the month and the day",
                at: at + 7,
            });
        }
        let day = two(bytes, at + 8, "invalid day")?;
        if !(1..=12).contains(&month) {
            return Err(DatetimeError {
                message: "the month must be 1 to 12",
                at: at + 5,
            });
        }
        if day < 1 || day > days_in(year, month) {
            return Err(DatetimeError {
                message: "the day is not in the month",
                at: at + 8,
            });
        }
        date = Some(Date { year, month, day });
        at += 10;
        // A time follows after `T`, `t` or one space and a digit.
        let separated = match bytes.get(at) {
            Some(b'T' | b't') => true,
            Some(b' ') => {
                digit(bytes, at + 1).is_some()
                    && digit(bytes, at + 2).is_some()
                    && bytes.get(at + 3) == Some(&b':')
            }
            _ => false,
        };
        if !separated {
            return Ok((
                Datetime {
                    date,
                    time: None,
                    offset: None,
                },
                at,
            ));
        }
        at += 1;
    }
    let hour = two(bytes, at, "invalid hour")?;
    if bytes.get(at + 2) != Some(&b':') {
        return Err(DatetimeError {
            message: "expected a ':' after the hour",
            at: at + 2,
        });
    }
    let minute = two(bytes, at + 3, "invalid minute")?;
    if hour > 23 {
        return Err(DatetimeError {
            message: "the hour must be 0 to 23",
            at,
        });
    }
    if minute > 59 {
        return Err(DatetimeError {
            message: "the minute must be 0 to 59",
            at: at + 3,
        });
    }
    at += 5;
    let mut second = None;
    let mut nanosecond = None;
    if bytes.get(at) == Some(&b':') {
        let value = two(bytes, at + 1, "invalid second")?;
        if value > 60 {
            return Err(DatetimeError {
                message: "the second must be 0 to 60",
                at: at + 1,
            });
        }
        second = Some(value);
        at += 3;
        if bytes.get(at) == Some(&b'.') {
            let first = at + 1;
            let mut end = first;
            let mut nanos: u32 = 0;
            let mut count = 0;
            while let Some(value) = digit(bytes, end) {
                if count < 9 {
                    nanos = nanos * 10 + value;
                    count += 1;
                }
                end += 1;
            }
            if end == first {
                return Err(DatetimeError {
                    message: "a fraction needs at least one digit",
                    at: first,
                });
            }
            while count < 9 {
                nanos *= 10;
                count += 1;
            }
            nanosecond = Some(nanos);
            at = end;
        }
    } else if !optional_seconds {
        return Err(DatetimeError {
            message: "the seconds are required in TOML 1.0",
            at,
        });
    }
    let time = Time {
        hour,
        minute,
        second,
        nanosecond,
    };
    let mut offset = None;
    if date.is_some() {
        match bytes.get(at) {
            Some(b'Z' | b'z') => {
                offset = Some(Offset::Z);
                at += 1;
            }
            Some(sign @ (b'+' | b'-')) => {
                let hours = two(bytes, at + 1, "invalid offset hour")?;
                if bytes.get(at + 3) != Some(&b':') {
                    return Err(DatetimeError {
                        message: "expected a ':' in the offset",
                        at: at + 3,
                    });
                }
                let minutes = two(bytes, at + 4, "invalid offset minute")?;
                if hours > 23 || minutes > 59 {
                    return Err(DatetimeError {
                        message: "the offset is out of range",
                        at: at + 1,
                    });
                }
                let total = i16::from(hours) * 60 + i16::from(minutes);
                offset = Some(Offset::Custom {
                    minutes: if *sign == b'-' { -total } else { total },
                });
                at += 6;
            }
            _ => {}
        }
    }
    Ok((
        Datetime {
            date,
            time: Some(time),
            offset,
        },
        at,
    ))
}
