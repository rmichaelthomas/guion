//! Batch timestamp parsing for `time_parse_timestamps`: the same reading `std:time`'s
//! `parse_timestamp_with` gives one value at a time (Python's `strptime` directives as pandas'
//! `to_datetime(format=...)` takes them), compiled once per format and run over a list of texts.
//!
//! Directives: `%Y` (four digits), `%y` (two digits; 69 to 99 are 1969 to 1999, 0 to 68 are 2000 to
//! 2068), `%m %d %e %H %I %M %S` (one or two digits, range checked), `%f` (one to nine digits, read
//! as the digits after a point and cut to microseconds), `%j`, `%U %W %w %u %G %V`, `%p` (AM/PM in
//! any case), `%b %B %a %A` (month and weekday names in any case), `%z` (`Z`, `+HH`, `+HHMM`,
//! `+HH:MM`, `+HH:MM:SS`), `%Z` (`UTC`, `GMT` or `Z`), `%%`, and `%c %x %X` in the C locale. A
//! space in the format matches one or more whitespace characters; any other character must match
//! exactly; the whole value must be used. A value with no `%z` is UTC.

use crate::data::parse_timestamp;

/// Why a value (or the format) was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeFault {
    pub code: &'static str,
    pub message: String,
}

fn fault(code: &'static str, message: impl Into<String>) -> TimeFault {
    TimeFault {
        code,
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Literal(char),
    Space,
    Directive(u8),
}

/// A format ready to read values.
#[derive(Clone, Debug)]
pub struct Format {
    /// `None` for the empty format, which reads RFC 3339 text.
    pieces: Option<Vec<Piece>>,
}

const SUPPORTED: &str =
    "%Y %y %m %d %e %H %I %M %S %f %j %U %W %w %u %G %V %p %b %B %a %A %z %Z %c %x %X %%";

fn expand(format: &str, out: &mut Vec<char>, depth: u8) -> Result<(), TimeFault> {
    let chars: Vec<char> = format.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] != '%' {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let Some(&directive) = chars.get(at + 1) else {
            return Err(fault("E_TIME_FORMAT", "the format ends with a lone `%`"));
        };
        match directive {
            'c' | 'x' | 'X' if depth == 0 => {
                let text = match directive {
                    'c' => "%a %b %e %H:%M:%S %Y",
                    'x' => "%m/%d/%y",
                    _ => "%H:%M:%S",
                };
                expand(text, out, 1)?;
            }
            'Y' | 'y' | 'm' | 'd' | 'e' | 'H' | 'I' | 'M' | 'S' | 'f' | 'j' | 'U' | 'W' | 'w'
            | 'u' | 'G' | 'V' | 'p' | 'b' | 'B' | 'a' | 'A' | 'z' | 'Z' | '%' => {
                out.push('%');
                out.push(directive);
            }
            _ => {
                return Err(fault(
                    "E_TIME_FORMAT",
                    format!(
                        "the format directive `%{directive}` at format position {at} is not supported (supported: {SUPPORTED})"
                    ),
                ));
            }
        }
        at += 2;
    }
    Ok(())
}

impl Format {
    /// Reads a format. The empty format means RFC 3339 text, as `parse_timestamp`.
    pub fn compile(format: &str) -> Result<Format, TimeFault> {
        if format.is_empty() {
            return Ok(Format { pieces: None });
        }
        let mut expanded = Vec::new();
        expand(format, &mut expanded, 0)?;
        let mut pieces = Vec::with_capacity(expanded.len());
        let mut at = 0;
        let (mut year, mut iso_year, mut iso_week, mut weekday) = (false, false, false, false);
        while at < expanded.len() {
            if expanded[at] == '%' {
                let directive = expanded[at + 1] as u8;
                match directive {
                    b'Y' | b'y' => year = true,
                    b'G' => iso_year = true,
                    b'V' => iso_week = true,
                    b'w' | b'u' | b'a' | b'A' => weekday = true,
                    _ => {}
                }
                pieces.push(Piece::Directive(directive));
                at += 2;
            } else {
                pieces.push(if expanded[at] == ' ' {
                    Piece::Space
                } else {
                    Piece::Literal(expanded[at])
                });
                at += 1;
            }
        }
        if iso_year != iso_week {
            return Err(fault(
                "E_TIME_FORMAT",
                "the ISO year `%G` and the ISO week `%V` go together",
            ));
        }
        if iso_year && !weekday {
            return Err(fault(
                "E_TIME_FORMAT",
                "an ISO week date needs a weekday directive (%u, %w, %a or %A)",
            ));
        }
        if !year && !iso_year {
            return Err(fault(
                "E_TIME_FORMAT",
                "the format has no year directive (%Y, %y or %G)",
            ));
        }
        Ok(Format {
            pieces: Some(pieces),
        })
    }

    /// Reads one value to microseconds since the epoch.
    pub fn parse(&self, value: &str) -> Result<i64, TimeFault> {
        let Some(pieces) = &self.pieces else {
            return parse_timestamp(value).map_err(|error| fault(error.code, error.message));
        };
        if value.is_ascii() {
            read_all(pieces, value.as_bytes())
        } else {
            let chars: Vec<char> = value.chars().collect();
            read_all(pieces, &chars)
        }
    }
}

/// How many digits each variable-width number directive of `pieces` may take, for the readings
/// that `read_all` tries after the greedy one fails.
fn ambiguous<T: Unit>(pieces: &[Piece]) -> Vec<usize> {
    let _ = std::marker::PhantomData::<T>;
    let mut out = Vec::new();
    for (at, piece) in pieces.iter().enumerate() {
        let Piece::Directive(d) = *piece else {
            continue;
        };
        if !matches!(
            d,
            b'm' | b'd' | b'e' | b'H' | b'I' | b'M' | b'S' | b'U' | b'W' | b'V' | b'j'
        ) {
            continue;
        }
        let digit_next = match pieces.get(at + 1) {
            Some(Piece::Directive(next)) => matches!(
                *next,
                b'Y' | b'y'
                    | b'm'
                    | b'd'
                    | b'e'
                    | b'H'
                    | b'I'
                    | b'M'
                    | b'S'
                    | b'f'
                    | b'j'
                    | b'U'
                    | b'W'
                    | b'w'
                    | b'u'
                    | b'G'
                    | b'V'
            ),
            Some(Piece::Literal(c)) => c.is_ascii_digit(),
            _ => false,
        };
        if digit_next {
            out.push(at);
        }
    }
    out
}

/// Reads a value as Python's regular expression for the format would: greedy first, as the error
/// messages are written for it, then, if that finds no match, every way the one- and two-digit
/// numbers can split (so that `%Y%m%d` reads `1940528` as 1940-5-28, as `strptime` does), in the
/// order a backtracking matcher tries them. A value that matches is then checked as one date, so a
/// day the month does not have is an error and not another reading.
fn read_all<T: Unit>(pieces: &[Piece], v: &[T]) -> Result<i64, TimeFault> {
    let greedy = match read(pieces, v, &[]) {
        Ok(done) => return done,
        Err(fault) => fault,
    };
    let places = ambiguous::<T>(pieces);
    if places.is_empty() || places.len() > 10 {
        return Err(greedy);
    }
    // Each place takes its full width or one digit less, the full width first.
    let combinations = 1usize << places.len();
    for mask in 1..combinations {
        let caps: Vec<(usize, usize)> = places
            .iter()
            .enumerate()
            .map(|(index, at)| {
                let Piece::Directive(d) = pieces[*at] else {
                    unreachable!("a place is a directive")
                };
                let full = if d == b'j' { 3 } else { 2 };
                // Bit set means one digit less; the first place varies slowest.
                let shorter = mask >> (places.len() - 1 - index) & 1 == 1;
                (*at, if shorter { full - 1 } else { full })
            })
            .collect();
        if let Ok(done) = read(pieces, v, &caps) {
            return done;
        }
    }
    Err(greedy)
}

/// One character of the value: a byte of an ASCII value or a `char`.
trait Unit: Copy {
    fn ch(self) -> char;
}
impl Unit for u8 {
    fn ch(self) -> char {
        self as char
    }
}
impl Unit for char {
    fn ch(self) -> char {
        self
    }
}

fn digits<T: Unit>(v: &[T], at: usize, most: usize) -> usize {
    let mut count = 0;
    while count < most && at + count < v.len() && v[at + count].ch().is_ascii_digit() {
        count += 1;
    }
    count
}

fn number<T: Unit>(v: &[T], at: usize, count: usize) -> i64 {
    let mut n = 0i64;
    for unit in &v[at..at + count] {
        n = n * 10 + i64::from(unit.ch() as u8 - b'0');
    }
    n
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// Matches one of `names` (or their first `short` letters) at `at`, in any case, longest first.
fn name_at<T: Unit>(v: &[T], at: usize, names: &[&str], full: bool) -> Option<(usize, usize)> {
    for (index, name) in names.iter().enumerate() {
        let want = if full { name.len() } else { 3 };
        if at + want > v.len() {
            continue;
        }
        let matches = name.as_bytes()[..want]
            .iter()
            .zip(&v[at..at + want])
            .all(|(a, b)| b.ch().to_ascii_lowercase() == *a as char);
        if matches {
            return Some((index, want));
        }
    }
    None
}

fn cap_of(caps: &[(usize, usize)], place: usize, full: usize) -> usize {
    caps.iter()
        .find(|(at, _)| *at == place)
        .map_or(full, |(_, cap)| *cap)
}

fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn month_days(year: i64, month: i64) -> i64 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    guion_tz::days_from_civil(year, month, day)
}

/// `Err` is a value the format does not match; `Ok` holds the match's reading, which may still be
/// refused as a date. `caps` names directives (by place in `pieces`) that take at most that many
/// digits.
fn read<T: Unit>(
    pieces: &[Piece],
    v: &[T],
    caps: &[(usize, usize)],
) -> Result<Result<i64, TimeFault>, TimeFault> {
    let position = |i: usize| i.to_string();
    let mut i = 0usize;
    let mut year = 0i64;
    let mut month = 1i64;
    let mut day = 1i64;
    let mut day_at = 0usize;
    let mut yday: i64 = -1;
    let (mut hour, mut minute, mut second, mut micro) = (0i64, 0i64, 0i64, 0i64);
    let mut offset = 0i64;
    let mut pm: Option<bool> = None;
    let mut twelve_hour = false;
    let mut iso_year: Option<i64> = None;
    let mut iso_week: Option<i64> = None;
    let mut week_u: Option<i64> = None;
    let mut week_w: Option<i64> = None;
    // Monday is 0, as Python's `weekday`.
    let mut weekday: Option<i64> = None;
    for (place, piece) in pieces.iter().enumerate() {
        match *piece {
            Piece::Space => {
                let mut spaces = 0;
                while i + spaces < v.len() && v[i + spaces].ch().is_whitespace() {
                    spaces += 1;
                }
                if spaces == 0 {
                    return Err(fault(
                        "E_TIME_PARSE",
                        format!("expected whitespace at position {}", position(i)),
                    ));
                }
                i += spaces;
            }
            Piece::Literal(c) => {
                if i >= v.len()
                    || (v[i].ch() != c && !v[i].ch().to_lowercase().eq(c.to_lowercase()))
                {
                    return Err(fault(
                        "E_TIME_PARSE",
                        format!("expected `{c}` at position {}", position(i)),
                    ));
                }
                i += 1;
            }
            Piece::Directive(d) => match d {
                b'%' => {
                    if i >= v.len() || v[i].ch() != '%' {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!("expected `%` at position {}", position(i)),
                        ));
                    }
                    i += 1;
                }
                b'b' | b'B' => {
                    let full = d == b'B';
                    match name_at(v, i, &MONTHS, full) {
                        Some((index, used)) => {
                            month = index as i64 + 1;
                            i += used;
                        }
                        None => {
                            return Err(fault(
                                "E_TIME_PARSE",
                                if full {
                                    format!(
                                        "expected a month name such as January at position {}",
                                        position(i)
                                    )
                                } else {
                                    format!(
                                        "expected a month name such as Jan at position {}",
                                        position(i)
                                    )
                                },
                            ));
                        }
                    }
                }
                b'a' | b'A' => {
                    let full = d == b'A';
                    match name_at(v, i, &DAYS, full) {
                        Some((index, used)) => {
                            weekday = Some(index as i64);
                            i += used;
                        }
                        None => {
                            return Err(fault(
                                "E_TIME_PARSE",
                                if full {
                                    format!(
                                        "expected a weekday name such as Monday at position {}",
                                        position(i)
                                    )
                                } else {
                                    format!(
                                        "expected a weekday name such as Mon at position {}",
                                        position(i)
                                    )
                                },
                            ));
                        }
                    }
                }
                b'p' => {
                    if i + 2 <= v.len() {
                        let a = v[i].ch().to_ascii_lowercase();
                        let b = v[i + 1].ch().to_ascii_lowercase();
                        if b == 'm' && (a == 'a' || a == 'p') {
                            pm = Some(a == 'p');
                            i += 2;
                            continue;
                        }
                    }
                    return Err(fault(
                        "E_TIME_PARSE",
                        format!("expected AM or PM at position {}", position(i)),
                    ));
                }
                b'z' => {
                    if i < v.len() && (v[i].ch() == 'Z' || v[i].ch() == 'z') {
                        offset = 0;
                        i += 1;
                    } else {
                        if i >= v.len() || (v[i].ch() != '+' && v[i].ch() != '-') {
                            return Err(fault(
                                "E_TIME_PARSE",
                                format!(
                                    "expected a UTC offset such as +0200, +02:00 or Z at position {}",
                                    position(i)
                                ),
                            ));
                        }
                        let negative = v[i].ch() == '-';
                        let mut p = i + 1;
                        if digits(v, p, 2) != 2 {
                            return Err(fault(
                                "E_TIME_PARSE",
                                format!(
                                    "expected two offset hour digits at position {}",
                                    position(p)
                                ),
                            ));
                        }
                        let off_hours = number(v, p, 2);
                        p += 2;
                        let mut off_minutes = 0;
                        let mut off_seconds = 0;
                        let colon = p < v.len() && v[p].ch() == ':';
                        let minutes_at = if colon { p + 1 } else { p };
                        if digits(v, minutes_at, 2) == 2 {
                            off_minutes = number(v, minutes_at, 2);
                            p = minutes_at + 2;
                            // Seconds, and a fraction of a second, only after a colon form.
                            if colon && p < v.len() && v[p].ch() == ':' && digits(v, p + 1, 2) == 2
                            {
                                off_seconds = number(v, p + 1, 2);
                                p += 3;
                                if p < v.len() && v[p].ch() == '.' && digits(v, p + 1, 6) >= 1 {
                                    p += 1 + digits(v, p + 1, 6);
                                }
                            }
                        } else if colon {
                            return Err(fault(
                                "E_TIME_PARSE",
                                format!(
                                    "expected two offset minute digits at position {}",
                                    position(minutes_at)
                                ),
                            ));
                        }
                        if off_hours > 23 || off_minutes > 59 || off_seconds > 59 {
                            return Err(fault(
                                "E_TIME",
                                format!(
                                    "the UTC offset at position {} is out of range",
                                    position(i)
                                ),
                            ));
                        }
                        offset = off_hours * 3600 + off_minutes * 60 + off_seconds;
                        if negative {
                            offset = -offset;
                        }
                        i = p;
                    }
                }
                b'Z' => {
                    let start = i;
                    while i < v.len() && v[i].ch().is_ascii_alphabetic() {
                        i += 1;
                    }
                    let name: String = v[start..i]
                        .iter()
                        .map(|u| u.ch().to_ascii_lowercase())
                        .collect();
                    if name != "utc" && name != "gmt" && name != "z" {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!(
                                "expected the time zone name UTC, GMT or Z at position {}",
                                position(start)
                            ),
                        ));
                    }
                    offset = 0;
                }
                b'Y' | b'G' => {
                    if digits(v, i, 4) != 4 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!("expected a four-digit year at position {}", position(i)),
                        ));
                    }
                    let value = number(v, i, 4);
                    if value < 1 {
                        return Err(fault(
                            "E_DATE",
                            format!("the year at position {} must be 0001 or later", position(i)),
                        ));
                    }
                    if d == b'Y' {
                        year = value;
                    } else {
                        iso_year = Some(value);
                    }
                    i += 4;
                }
                b'y' => {
                    if digits(v, i, 2) != 2 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!("expected a two-digit year at position {}", position(i)),
                        ));
                    }
                    let value = number(v, i, 2);
                    year = if value < 69 {
                        2000 + value
                    } else {
                        1900 + value
                    };
                    i += 2;
                }
                b'f' => {
                    let count = digits(v, i, 9);
                    if count == 0 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!("expected fraction digits at position {}", position(i)),
                        ));
                    }
                    let used = count.min(6);
                    let mut scaled = number(v, i, used);
                    for _ in used..6 {
                        scaled *= 10;
                    }
                    micro = scaled;
                    i += count;
                }
                b'j' => {
                    let count = digits(v, i, cap_of(caps, place, 3));
                    if count == 0 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!("expected a day of the year at position {}", position(i)),
                        ));
                    }
                    yday = number(v, i, count);
                    if !(1..=366).contains(&yday) {
                        return Err(fault(
                            "E_DATE",
                            format!(
                                "the day of the year at position {} must be 1 to 366",
                                position(i)
                            ),
                        ));
                    }
                    i += count;
                }
                b'w' | b'u' => {
                    if digits(v, i, 1) != 1 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!(
                                "expected a weekday number for `%{}` at position {}",
                                d as char,
                                position(i)
                            ),
                        ));
                    }
                    let value = number(v, i, 1);
                    if d == b'w' {
                        if value > 6 {
                            return Err(fault(
                                "E_DATE",
                                format!("the weekday at position {} must be 0 to 6", position(i)),
                            ));
                        }
                        weekday = Some(if value == 0 { 6 } else { value - 1 });
                    } else {
                        if !(1..=7).contains(&value) {
                            return Err(fault(
                                "E_DATE",
                                format!("the weekday at position {} must be 1 to 7", position(i)),
                            ));
                        }
                        weekday = Some(value - 1);
                    }
                    i += 1;
                }
                _ => {
                    // %m %d %e %H %I %M %S %U %W %V: one or two digits.
                    // `%e` is a space-padded day; Python's patterns for `%d`, `%H` and `%I` also
                    // take a space and one digit.
                    let mut width = cap_of(caps, place, 2);
                    if matches!(d, b'e' | b'd' | b'H' | b'I')
                        && i + 1 < v.len()
                        && v[i].ch() == ' '
                        && v[i + 1].ch().is_ascii_digit()
                    {
                        i += 1;
                        if d != b'e' {
                            width = 1;
                        }
                    }
                    let count = digits(v, i, width);
                    if count == 0 {
                        return Err(fault(
                            "E_TIME_PARSE",
                            format!(
                                "expected a number for `%{}` at position {}",
                                d as char,
                                position(i)
                            ),
                        ));
                    }
                    let value = number(v, i, count);
                    match d {
                        b'm' => {
                            if !(1..=12).contains(&value) {
                                return Err(fault(
                                    "E_DATE",
                                    format!(
                                        "the month at position {} must be 1 to 12",
                                        position(i)
                                    ),
                                ));
                            }
                            month = value;
                        }
                        b'd' | b'e' => {
                            if !(1..=31).contains(&value) {
                                return Err(fault(
                                    "E_DATE",
                                    format!("the day at position {} must be 1 to 31", position(i)),
                                ));
                            }
                            day = value;
                            day_at = i;
                        }
                        b'H' => {
                            if value > 23 {
                                return Err(fault(
                                    "E_TIME",
                                    format!("the hour at position {} must be 0 to 23", position(i)),
                                ));
                            }
                            hour = value;
                        }
                        b'I' => {
                            if !(1..=12).contains(&value) {
                                return Err(fault(
                                    "E_TIME",
                                    format!("the hour at position {} must be 1 to 12", position(i)),
                                ));
                            }
                            hour = value;
                            twelve_hour = true;
                        }
                        b'M' => {
                            if value > 59 {
                                return Err(fault(
                                    "E_TIME",
                                    format!(
                                        "the minute at position {} must be 0 to 59",
                                        position(i)
                                    ),
                                ));
                            }
                            minute = value;
                        }
                        b'S' => {
                            if value > 59 {
                                return Err(fault(
                                    "E_TIME",
                                    format!(
                                        "the second at position {} must be 0 to 59",
                                        position(i)
                                    ),
                                ));
                            }
                            second = value;
                        }
                        b'U' | b'W' => {
                            if value > 53 {
                                return Err(fault(
                                    "E_DATE",
                                    format!("the week at position {} must be 0 to 53", position(i)),
                                ));
                            }
                            if d == b'U' {
                                week_u = Some(value);
                            } else {
                                week_w = Some(value);
                            }
                        }
                        _ => {
                            // %V
                            if !(1..=53).contains(&value) {
                                return Err(fault(
                                    "E_DATE",
                                    format!(
                                        "the ISO week at position {} must be 1 to 53",
                                        position(i)
                                    ),
                                ));
                            }
                            iso_week = Some(value);
                        }
                    }
                    i += count;
                }
            },
        }
    }
    if i != v.len() {
        return Err(fault(
            "E_TIME_PARSE",
            format!("unexpected text at position {}", position(i)),
        ));
    }
    let mut finish = || -> Result<i64, TimeFault> {
        if twelve_hour {
            // As Python: with no AM/PM the hour is taken as AM.
            hour = match pm {
                Some(true) if hour != 12 => hour + 12,
                Some(true) => 12,
                _ if hour == 12 => 0,
                _ => hour,
            };
        }
        let days;
        if let (Some(iso_year), Some(iso_week)) = (iso_year, iso_week) {
            let wd = weekday.unwrap_or(0) + 1;
            let jan4 = days_from_civil(iso_year, 1, 4);
            // ISO weekday of January 4th, Monday 1.
            let jan4_weekday = (jan4 + 3).rem_euclid(7) + 1;
            let monday_of_week_one = jan4 - (jan4_weekday - 1);
            days = monday_of_week_one + (iso_week - 1) * 7 + (wd - 1);
        } else if yday >= 0 {
            let length = if leap(year) { 366 } else { 365 };
            if yday > length {
                return Err(fault(
                    "E_DATE",
                    format!("the year {year} has no day {yday}"),
                ));
            }
            days = days_from_civil(year, 1, 1) + yday - 1;
        } else if let (Some(week), Some(wd)) = (week_u.or(week_w), weekday) {
            let starts_monday = week_u.is_none();
            let mut first = (days_from_civil(year, 1, 1) + 3).rem_euclid(7);
            let mut day_of_week = wd;
            if !starts_monday {
                first = (first + 1) % 7;
                day_of_week = (day_of_week + 1) % 7;
            }
            let week_0_length = (7 - first) % 7;
            let julian = if week == 0 {
                1 + day_of_week - first
            } else {
                1 + week_0_length + 7 * (week - 1) + day_of_week
            };
            days = days_from_civil(year, 1, 1) + julian - 1;
        } else {
            if day > month_days(year, month) {
                return Err(fault(
                    "E_DATE",
                    format!(
                        "the day at position {} is not in that month",
                        position(day_at)
                    ),
                ));
            }
            days = days_from_civil(year, month, day);
        }
        let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
        seconds
            .checked_mul(1_000_000)
            .and_then(|value| value.checked_add(micro))
            .ok_or_else(|| fault("E_TIME_RANGE", "the instant is outside the supported range"))
    };
    Ok(finish())
}
