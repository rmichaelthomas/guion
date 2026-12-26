//! Serial numbers and calendar dates, and which number formats show them.
//!
//! In the 1900 date system day 1 is 1900-01-01 and day 60 is 1900-02-29, a day that did not
//! exist, which spreadsheets have counted ever since Lotus 1-2-3 did. In the 1904 system day 0 is
//! 1904-01-01.

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let of_year = (153 * shifted + 2) / 5 + day - 1;
    let days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + days - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z - era * 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

const MILLIS: i64 = 86_400_000;
/// The serial of 9999-12-31 in the 1900 system.
const LAST_1900: i64 = 2_958_465;
/// The 1904 system's day 0 is this day of the 1900 system.
const OFFSET_1904: i64 = 1_462;

fn date_of(day: i64, date_1904: bool) -> Option<(i64, i64, i64)> {
    let last = if date_1904 {
        LAST_1900 - OFFSET_1904
    } else {
        LAST_1900
    };
    if day < 0 || day > last {
        return None;
    }
    if date_1904 {
        return Some(civil_from_days(days_from_civil(1904, 1, 1) + day));
    }
    match day {
        0 => None,
        60 => Some((1900, 2, 29)),
        1..=59 => Some(civil_from_days(days_from_civil(1899, 12, 31) + day)),
        _ => Some(civil_from_days(days_from_civil(1899, 12, 30) + day)),
    }
}

fn time_text(millis: i64) -> String {
    let seconds = millis / 1000;
    let mut out = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if millis % 1000 != 0 {
        out.push_str(&format!(".{:03}", millis % 1000));
    }
    out
}

/// What a number format shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    Number,
    Date,
    Time,
    DateTime,
}

/// Whether a format code shows its number as a date, a time or both. Elapsed time (`[h]:mm`) is a
/// length of time, so its number is read as a number.
pub fn shows(format: &str) -> Shows {
    let mut chars = format.chars().peekable();
    let (mut year_or_day, mut month_or_minute, mut hour_or_second) = (false, false, false);
    let mut month_alone = false;
    let mut previous = ' ';
    while let Some(c) = chars.next() {
        match c {
            ';' => break,
            '"' => {
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let mut inner = String::new();
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                    inner.push(c.to_ascii_lowercase());
                }
                if !inner.is_empty() && inner.chars().all(|c| matches!(c, 'h' | 'm' | 's')) {
                    return Shows::Number;
                }
            }
            _ => match c.to_ascii_lowercase() {
                'y' | 'd' => {
                    year_or_day = true;
                    previous = 'y';
                }
                'h' => {
                    hour_or_second = true;
                    previous = 'h';
                }
                's' => {
                    hour_or_second = true;
                    // `mm:ss`: the m before this was a minute.
                    if previous == 'm' {
                        month_alone = false;
                    }
                    previous = 's';
                }
                'm' => {
                    month_or_minute = true;
                    // After an hour it is a minute; otherwise a month unless seconds follow.
                    if previous != 'h' && previous != 'm' {
                        month_alone = true;
                    }
                    previous = 'm';
                }
                'g' if chars.peek().is_some_and(|n| n.eq_ignore_ascii_case(&'e')) => {
                    // `General`
                    return Shows::Number;
                }
                _ => {}
            },
        }
    }
    let date = year_or_day || month_alone;
    let time = hour_or_second || (month_or_minute && !month_alone && !year_or_day);
    match (date, time) {
        (true, true) => Shows::DateTime,
        (true, false) => Shows::Date,
        (false, true) => Shows::Time,
        (false, false) => Shows::Number,
    }
}

/// The text of a serial shown by a format that shows `shows`; `None` when the number is not a date
/// of the calendar (it is then read as a number).
pub fn text_of(serial: f64, shows: Shows, date_1904: bool) -> Option<String> {
    if shows == Shows::Number || !(0.0..3_000_000.0).contains(&serial) {
        return None;
    }
    let total = (serial * MILLIS as f64).round() as i64;
    let (day, millis) = (total / MILLIS, total % MILLIS);
    if shows == Shows::Time && day == 0 {
        return Some(time_text(millis));
    }
    let (year, month, of_month) = date_of(day, date_1904)?;
    let date = format!("{year:04}-{month:02}-{of_month:02}");
    if shows == Shows::Date && millis == 0 {
        Some(date)
    } else {
        Some(format!("{date}T{}", time_text(millis)))
    }
}

fn number(text: &str, width: usize) -> Option<i64> {
    if text.len() != width || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_time(text: &str) -> Option<i64> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (text, None),
    };
    let mut parts = clock.split(':');
    let hour = number(parts.next()?, 2)?;
    let minute = number(parts.next()?, 2)?;
    let second = match parts.next() {
        Some(second) => number(second, 2)?,
        None => 0,
    };
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let millis = match fraction {
        Some(digits) => {
            if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let padded = format!("{digits:0<3}");
            padded[..3].parse::<i64>().ok()?
        }
        None => 0,
    };
    Some((hour * 3600 + minute * 60 + second) * 1000 + millis)
}

fn parse_day(text: &str, date_1904: bool) -> Option<i64> {
    let mut parts = text.split('-');
    let year = number(parts.next()?, 4)?;
    let month = number(parts.next()?, 2)?;
    let day = number(parts.next()?, 2)?;
    if parts.next().is_some() {
        return None;
    }
    if !date_1904 && (year, month, day) == (1900, 2, 29) {
        return Some(60);
    }
    let days = days_from_civil(year, month, day);
    if !(1..=12).contains(&month) || civil_from_days(days) != (year, month, day) {
        return None;
    }
    let serial = if date_1904 {
        days - days_from_civil(1904, 1, 1)
    } else if days >= days_from_civil(1900, 3, 1) {
        days - days_from_civil(1899, 12, 30)
    } else {
        days - days_from_civil(1899, 12, 31)
    };
    let first = i64::from(!date_1904);
    (serial >= first).then_some(serial)
}

/// A day of the calendar, with or without a time, or a time, as this module writes it, whatever
/// the year. OpenDocument holds dates from before the first serial number.
pub fn calendar(text: &str) -> Option<(String, Shows)> {
    let (date, time) = match text.split_once(['T', ' ']) {
        Some((date, time)) => (Some(date), Some(time)),
        None if text.contains(':') => (None, Some(text)),
        None => (Some(text), None),
    };
    let time = match time {
        Some(time) => Some(time_text(parse_time(time)?)),
        None => None,
    };
    let Some(date) = date else {
        return Some((time?, Shows::Time));
    };
    let mut parts = date.split('-');
    let year = number(parts.next()?, 4)?;
    let month = number(parts.next()?, 2)?;
    let day = number(parts.next()?, 2)?;
    let real = (1..=12).contains(&month)
        && civil_from_days(days_from_civil(year, month, day)) == (year, month, day)
        || (year, month, day) == (1900, 2, 29);
    if parts.next().is_some() || !real {
        return None;
    }
    Some(match time {
        Some(time) => (format!("{date}T{time}"), Shows::DateTime),
        None => (date.to_owned(), Shows::Date),
    })
}

/// The serial of `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM[:SS[.fff]]` or `HH:MM[:SS[.fff]]`, and which of
/// the three it was.
pub fn serial_of(text: &str, date_1904: bool) -> Option<(f64, Shows)> {
    let (day, millis, shows) = if let Some((date, time)) = text.split_once(['T', ' ']) {
        (
            parse_day(date, date_1904)?,
            parse_time(time)?,
            Shows::DateTime,
        )
    } else if text.contains(':') {
        (0, parse_time(text)?, Shows::Time)
    } else {
        (parse_day(text, date_1904)?, 0, Shows::Date)
    };
    Some((day as f64 + millis as f64 / MILLIS as f64, shows))
}

/// The format a date cell without one is written with.
pub fn default_format(shows: Shows) -> &'static str {
    match shows {
        Shows::Date => "yyyy-mm-dd",
        Shows::Time => "hh:mm:ss",
        Shows::DateTime => "yyyy-mm-dd hh:mm:ss",
        Shows::Number => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leap_year_that_never_was() {
        for (serial, text) in [
            (1.0, "1900-01-01"),
            (59.0, "1900-02-28"),
            (60.0, "1900-02-29"),
            (61.0, "1900-03-01"),
            (45292.0, "2024-01-01"),
            (2_958_465.0, "9999-12-31"),
        ] {
            assert_eq!(text_of(serial, Shows::Date, false).as_deref(), Some(text));
            assert_eq!(serial_of(text, false), Some((serial, Shows::Date)));
        }
        assert_eq!(serial_of("1904-01-01", true), Some((0.0, Shows::Date)));
        assert_eq!(serial_of("2024-01-01", true), Some((43830.0, Shows::Date)));
        assert_eq!(serial_of("1903-12-31", true), None);
        assert_eq!(serial_of("2023-02-29", false), None);
    }

    #[test]
    fn every_day_and_millisecond_comes_back() {
        for day in (1..2_958_465).step_by(977) {
            for date_1904 in [false, true] {
                let serial = f64::from(day) + 45_296_789.0 / MILLIS as f64;
                if let Some(text) = text_of(serial, Shows::DateTime, date_1904) {
                    let (back, shows) = serial_of(&text, date_1904).unwrap();
                    assert_eq!(shows, Shows::DateTime);
                    assert_eq!(text_of(back, shows, date_1904), Some(text));
                }
            }
        }
    }

    #[test]
    fn formats_that_show_dates() {
        for (format, expected) in [
            ("yyyy-mm-dd", Shows::Date),
            ("mmm-yy", Shows::Date),
            ("d/m", Shows::Date),
            ("mm-dd-yy", Shows::Date),
            ("mmmm", Shows::Date),
            ("h:mm AM/PM", Shows::Time),
            ("mm:ss", Shows::Time),
            ("m/d/yy h:mm", Shows::DateTime),
            ("yyyy-mm-dd\\ hh:mm:ss.000", Shows::DateTime),
            ("[$-409]dddd, mmmm dd, yyyy", Shows::Date),
            ("[h]:mm:ss", Shows::Number),
            ("General", Shows::Number),
            ("0.00", Shows::Number),
            ("#,##0 \"days\"", Shows::Number),
            ("0.00E+00", Shows::Number),
            ("[Red]0;(0)", Shows::Number),
            ("_($* #,##0.00_);_($* (#,##0.00)", Shows::Number),
        ] {
            assert_eq!(shows(format), expected, "{format}");
        }
    }
}
