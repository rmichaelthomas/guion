//! DATE, DATE-TIME and UTC-OFFSET values (RFC 5545 sections 3.3.4, 3.3.5 and 3.3.14).

use crate::scan::{scan_char, scan_int, strtol};

/// A DATE or DATE-TIME as written: its fields are not yet checked against the calendar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IcalTime {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    /// A DATE (no time of day).
    pub is_date: bool,
    /// Written with a trailing `Z`: a UTC time.
    pub utc: bool,
}

impl IcalTime {
    /// Every field zero: the value that stands for "no time".
    pub fn is_null(&self) -> bool {
        self.second + self.minute + self.hour + self.day + self.month + self.year == 0
    }

    /// The loose check calendar readers apply before using a value: year 0 to 9999, month 0 to
    /// 12, day 0 to 31.
    pub fn is_plausible(&self) -> bool {
        (0..=9999).contains(&self.year)
            && (0..=12).contains(&self.month)
            && (0..=31).contains(&self.day)
    }
}

/// Reads a DATE (`YYYYMMDD`, or `YYYY-MM-DD`) or DATE-TIME (`YYYYMMDDTHHMMSS`, or with `-` and
/// `:` separators, optionally ending in `Z`). Which one it is follows from the length. `None` when
/// the text is neither.
pub fn parse_time(text: &[u8]) -> Option<IcalTime> {
    let size = text.len();
    let mut time = IcalTime::default();
    match size {
        15 | 19 => {}
        16 | 20 => {
            if text[size - 1] != b'Z' {
                return None;
            }
            time.utc = true;
        }
        8 | 10 => time.is_date = true,
        _ => return None,
    }
    let mut at = 0;
    if time.is_date {
        if size == 10 {
            time.year = scan_int(text, &mut at, 4)?;
            let first = scan_char(text, &mut at)?;
            time.month = scan_int(text, &mut at, 2)?;
            let second = scan_char(text, &mut at)?;
            time.day = scan_int(text, &mut at, 2)?;
            if first != b'-' || second != b'-' {
                return None;
            }
        } else {
            time.year = scan_int(text, &mut at, 4)?;
            time.month = scan_int(text, &mut at, 2)?;
            time.day = scan_int(text, &mut at, 2)?;
        }
    } else if size > 16 {
        time.year = scan_int(text, &mut at, 4)?;
        let date_first = scan_char(text, &mut at)?;
        time.month = scan_int(text, &mut at, 2)?;
        let date_second = scan_char(text, &mut at)?;
        time.day = scan_int(text, &mut at, 2)?;
        let separator = scan_char(text, &mut at)?;
        time.hour = scan_int(text, &mut at, 2)?;
        let time_first = scan_char(text, &mut at)?;
        time.minute = scan_int(text, &mut at, 2)?;
        let time_second = scan_char(text, &mut at)?;
        time.second = scan_int(text, &mut at, 2)?;
        if separator != b'T'
            || date_first != b'-'
            || date_second != b'-'
            || time_first != b':'
            || time_second != b':'
        {
            return None;
        }
    } else {
        time.year = scan_int(text, &mut at, 4)?;
        time.month = scan_int(text, &mut at, 2)?;
        time.day = scan_int(text, &mut at, 2)?;
        let separator = scan_char(text, &mut at)?;
        time.hour = scan_int(text, &mut at, 2)?;
        time.minute = scan_int(text, &mut at, 2)?;
        time.second = scan_int(text, &mut at, 2)?;
        if separator != b'T' {
            return None;
        }
    }
    // A value whose fields are all zero names no time.
    if time.is_null() {
        None
    } else {
        Some(time)
    }
}

/// Reads a UTC-OFFSET (`+HHMM` or `+HHMMSS`) as seconds east of UTC. Text that is not a number
/// reads as zero, as calendar programs have always read it.
pub fn parse_utc_offset(text: &[u8]) -> i32 {
    let mut value = strtol(text, 0).0 as i32;
    if text.len() < 7 {
        value = value.wrapping_mul(100);
    }
    let hours = value / 10_000;
    let minutes = (value - hours * 10_000) / 100;
    let seconds = value - hours * 10_000 - minutes * 100;
    hours
        .wrapping_mul(3600)
        .wrapping_add(minutes * 60)
        .wrapping_add(seconds)
}

pub fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Seconds from 1970-01-01T00:00:00 to the given civil time, read as UTC. Fields out of their
/// usual ranges carry over (31 April is 1 May).
pub fn civil_seconds(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    // Bring the month into 1..=12 first, carrying whole years.
    let month0 = month - 1;
    let year = year + month0.div_euclid(12);
    let month = month0.rem_euclid(12) + 1;
    (guion_tz::days_from_civil(year, month, 1) + day - 1) * 86_400
        + hour * 3600
        + minute * 60
        + second
}

/// The civil time (year, month, day, hour, minute, second) of seconds since 1970 read as UTC.
pub fn civil_from_seconds(seconds: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = guion_tz::civil_from_days(days);
    (
        year,
        i64::from(month),
        i64::from(day),
        rest / 3600,
        rest / 60 % 60,
        rest % 60,
    )
}
