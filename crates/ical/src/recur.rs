//! RECUR values (RFC 5545 section 3.3.10): reading a rule, writing it back in the canonical order,
//! and listing the occurrences a VTIMEZONE observance needs.

use crate::scan::{atoi, strtol};
use crate::time::{days_in_month, parse_time, IcalTime};
use guion_sort::ColdSort as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frequency {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

const FREQUENCIES: [(Frequency, &str); 7] = [
    (Frequency::Secondly, "SECONDLY"),
    (Frequency::Minutely, "MINUTELY"),
    (Frequency::Hourly, "HOURLY"),
    (Frequency::Daily, "DAILY"),
    (Frequency::Weekly, "WEEKLY"),
    (Frequency::Monthly, "MONTHLY"),
    (Frequency::Yearly, "YEARLY"),
];

/// Weekdays numbered as the rule text orders them: 1 is Sunday, 7 is Saturday.
const WEEKDAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
const MONDAY: u8 = 2;

/// The BY parts, in the order they are written back.
const BY_PARTS: [(&str, usize, i32); 9] = [
    // (name, list size, least value: 1 = positive only, 0 = zero allowed, -1 = signed)
    ("BYMONTH", 14, 1),
    ("BYWEEKNO", 56, -1),
    ("BYYEARDAY", 386, -1),
    ("BYMONTHDAY", 32, -1),
    ("BYDAY", 386, 0),
    ("BYHOUR", 25, 0),
    ("BYMINUTE", 61, 0),
    ("BYSECOND", 62, 0),
    ("BYSETPOS", 386, -1),
];
const BY_MONTH: usize = 0;
const BY_WEEK_NO: usize = 1;
const BY_YEAR_DAY: usize = 2;
const BY_MONTH_DAY: usize = 3;
const BY_DAY: usize = 4;
const BY_HOUR: usize = 5;
const BY_MINUTE: usize = 6;
const BY_SECOND: usize = 7;
const BY_SET_POS: usize = 8;

/// A leap month in BYMONTH (`5L`) carries this bit.
const LEAP_MONTH: i32 = 0x1000;

/// Which BY parts each frequency may not use (RFC 5545 section 3.3.10, the table of BYxxx rule
/// parts): BYWEEKNO is for YEARLY only, BYYEARDAY not for DAILY, WEEKLY or MONTHLY, BYMONTHDAY
/// not for WEEKLY.
fn illegal(frequency: Frequency, part: usize) -> bool {
    match part {
        BY_WEEK_NO => frequency != Frequency::Yearly,
        BY_YEAR_DAY => matches!(
            frequency,
            Frequency::Daily | Frequency::Weekly | Frequency::Monthly
        ),
        BY_MONTH_DAY => frequency == Frequency::Weekly,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recur {
    pub frequency: Frequency,
    pub interval: i32,
    /// 1 (Sunday) to 7 (Saturday).
    pub week_start: u8,
    pub count: i32,
    pub until: Option<IcalTime>,
    pub rscale: Option<Vec<u8>>,
    pub skip: Option<&'static str>,
    /// The BY parts, in `BY_PARTS` order. BYDAY entries are `(8 * |ordinal| + weekday) * sign`.
    pub by: [Vec<i32>; 9],
}

fn eq_ignore_case(left: &[u8], right: &str) -> bool {
    left.eq_ignore_ascii_case(right.as_bytes())
}

fn weekday_number(text: &[u8]) -> Option<u8> {
    WEEKDAYS
        .iter()
        .position(|name| eq_ignore_case(text, name))
        .map(|at| at as u8 + 1)
}

fn day_of_week(encoded: i32) -> u8 {
    (encoded.unsigned_abs() % 8) as u8
}

fn day_position(encoded: i32) -> i32 {
    encoded / 8
}

/// Orders BYDAY by weekday counted from the week's first day, in the way calendar readers have
/// always done it (so that the written-back rule lists the days in the same order).
fn sort_by_day(days: &mut [i32], week_start: u8) {
    let key = |day: i32| {
        let mut value = i32::from(day_of_week(day)) - i32::from(week_start);
        if value < 0 {
            value += 7;
        }
        value
    };
    for i in 0..days.len() {
        for j in 0..i {
            if key(days[j]) > key(days[i]) {
                days.swap(j, i);
            }
        }
    }
}

fn sort_ascending(values: &mut [i32]) {
    for i in 1..values.len() {
        let mut j = i;
        while j > 0 && values[j - 1] > values[j] {
            values.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// BYSETPOS: ascending by magnitude, the positive values before the negative ones.
fn sort_set_positions(values: &mut [i32]) {
    for i in 1..values.len() {
        let mut j = i;
        while j > 0 && {
            let (a, b) = (values[j - 1], values[j]);
            ((a < 0) == (b < 0) && a.abs() > b.abs()) || (a < 0 && b > 0)
        } {
            values.swap(j - 1, j);
            j -= 1;
        }
    }
}

fn add_by_values(by: &mut Vec<i32>, part: usize, text: &[u8]) -> Result<(), ()> {
    let (_, size, least) = BY_PARTS[part];
    let max = size as i32 - i32::from(least == 0);
    let mut values = Vec::new();
    for item in text.split(|&byte| byte == b',') {
        if values.len() == size {
            return Err(());
        }
        if item.is_empty() {
            return Err(());
        }
        let (parsed, end) = strtol(item, 0);
        if end == 0 {
            return Err(());
        }
        let mut value = parsed as i32;
        if value < 0 {
            if least >= 0 || value <= -max {
                return Err(());
            }
        } else if value > 0 {
            if value >= max {
                return Err(());
            }
        } else if least != 0 {
            return Err(());
        }
        let rest = &item[end..];
        if !rest.is_empty() {
            if part == BY_MONTH && rest == b"L" {
                value |= LEAP_MONTH;
            } else {
                return Err(());
            }
        }
        values.push(value);
    }
    match part {
        BY_HOUR | BY_MINUTE | BY_SECOND => sort_ascending(&mut values),
        BY_SET_POS => sort_set_positions(&mut values),
        _ => {}
    }
    *by = values;
    Ok(())
}

fn add_by_days(recur: &mut Recur, text: &[u8]) -> Result<(), ()> {
    let mut days = Vec::new();
    for item in text.split(|&byte| byte == b',') {
        if days.len() >= BY_PARTS[BY_DAY].1 {
            return Err(());
        }
        if item.is_empty() {
            return Err(());
        }
        let (parsed, end) = strtol(item, 0);
        // The ordinal must fit in a signed byte.
        if parsed < i64::from(i8::MIN) || parsed > i64::from(i8::MAX) {
            return Err(());
        }
        let ordinal = parsed as i32;
        if ordinal == 0 && end != 0 {
            return Err(());
        }
        let mut rest = &item[end..];
        // "BYDAY=MO, FR" and "BYDAY=2 TH" are read too.
        if rest.first() == Some(&b' ') {
            rest = &rest[1..];
        }
        let weekday = weekday_number(rest).ok_or(())?;
        if ordinal.abs() >= BY_PARTS[BY_WEEK_NO].1 as i32 {
            return Err(());
        }
        let sign = if ordinal < 0 { -1 } else { 1 };
        days.push((ordinal.abs() * 8 + i32::from(weekday)) * sign);
    }
    sort_by_day(&mut days, recur.week_start);
    recur.by[BY_DAY] = days;
    Ok(())
}

/// Reads a RECUR value. `None` when the rule is not well formed (an unknown or repeated part, a
/// value out of range, COUNT with UNTIL, a BY part the frequency does not allow, or no FREQ).
pub fn parse_recur(text: &[u8]) -> Option<Recur> {
    let mut recur = Recur {
        frequency: Frequency::Yearly,
        interval: 1,
        week_start: MONDAY,
        count: 0,
        until: None,
        rscale: None,
        skip: None,
        by: Default::default(),
    };
    let mut frequency: Option<Frequency> = None;
    for clause in text.split(|&byte| byte == b';') {
        let Some(equals) = clause.iter().position(|&byte| byte == b'=') else {
            if clause.is_empty() {
                // An empty clause (a trailing or doubled semicolon) ends the rule.
                break;
            }
            return None;
        };
        let name = &clause[..equals];
        let value = &clause[equals + 1..];
        if eq_ignore_case(name, "FREQ") {
            if frequency.is_some() {
                return None;
            }
            frequency = Some(
                FREQUENCIES
                    .iter()
                    .find(|(_, text)| eq_ignore_case(value, text))?
                    .0,
            );
        } else if eq_ignore_case(name, "RSCALE") {
            if recur.rscale.is_some() {
                return None;
            }
            recur.rscale = Some(value.to_vec());
        } else if eq_ignore_case(name, "SKIP") {
            // OMIT is the default, so only a part other than OMIT counts as already given.
            if recur.skip.is_some_and(|skip| skip != "OMIT") {
                return None;
            }
            recur.skip = Some(
                ["BACKWARD", "FORWARD", "OMIT"]
                    .into_iter()
                    .find(|text| eq_ignore_case(value, text))?,
            );
        } else if eq_ignore_case(name, "COUNT") {
            if recur.count > 0 || recur.until.is_some() {
                return None;
            }
            recur.count = atoi(value);
            if recur.count < 1 {
                return None;
            }
        } else if eq_ignore_case(name, "UNTIL") {
            if recur.count > 0 || recur.until.is_some() {
                return None;
            }
            recur.until = Some(parse_time(value)?);
        } else if eq_ignore_case(name, "INTERVAL") {
            if recur.interval > 1 {
                return None;
            }
            let parsed = atoi(value);
            let interval = parsed as i16;
            if i32::from(interval) != parsed || interval < 1 {
                return None;
            }
            recur.interval = i32::from(interval);
        } else if eq_ignore_case(name, "WKST") {
            if recur.week_start != MONDAY {
                return None;
            }
            recur.week_start = weekday_number(value)?;
            let week_start = recur.week_start;
            sort_by_day(&mut recur.by[BY_DAY], week_start);
        } else if name.len() >= 2 && name[..2].eq_ignore_ascii_case(b"BY") {
            let part = BY_PARTS.iter().position(|(part_name, _, _)| {
                name[2..].eq_ignore_ascii_case(&part_name.as_bytes()[2..])
            })?;
            if part == BY_DAY {
                add_by_days(&mut recur, value).ok()?;
            } else {
                let mut values = std::mem::take(&mut recur.by[part]);
                add_by_values(&mut values, part, value).ok()?;
                recur.by[part] = values;
            }
        } else {
            return None;
        }
    }
    let frequency = frequency?;
    recur.frequency = frequency;
    for part in 0..BY_PARTS.len() {
        if !recur.by[part].is_empty() && illegal(frequency, part) {
            return None;
        }
    }
    Some(recur)
}

fn write_time(out: &mut String, time: &IcalTime) {
    use std::fmt::Write;
    let _ = write!(out, "{:04}{:02}{:02}", time.year, time.month, time.day);
    if !time.is_date {
        let _ = write!(out, "T{:02}{:02}{:02}", time.hour, time.minute, time.second);
        if time.utc {
            out.push('Z');
        }
    }
}

/// The rule written back in the canonical order: FREQ, INTERVAL (when not 1), WKST (when not
/// Monday), the BY parts, then UNTIL or COUNT.
pub fn render_recur(recur: &Recur) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    if let Some(rscale) = &recur.rscale {
        out.push_str("RSCALE=");
        out.push_str(&String::from_utf8_lossy(rscale));
        if let Some(skip) = recur.skip.filter(|skip| *skip != "OMIT") {
            out.push_str(";SKIP=");
            out.push_str(skip);
        }
        out.push(';');
    }
    out.push_str("FREQ=");
    out.push_str(
        FREQUENCIES
            .iter()
            .find(|(frequency, _)| *frequency == recur.frequency)
            .map(|(_, text)| *text)
            .unwrap_or(""),
    );
    if recur.interval != 1 {
        let _ = write!(out, ";INTERVAL={}", recur.interval);
    }
    if recur.week_start != MONDAY {
        let _ = write!(out, ";WKST={}", WEEKDAYS[usize::from(recur.week_start) - 1]);
    }
    for (part, values) in recur.by.iter().enumerate() {
        if values.is_empty() {
            continue;
        }
        let (name, size, _) = BY_PARTS[part];
        let _ = write!(out, ";{name}=");
        let limit = size - 1;
        for (index, value) in values.iter().take(limit).enumerate() {
            if index > 0 {
                out.push(',');
            }
            if part == BY_DAY {
                let position = day_position(*value);
                let weekday = WEEKDAYS[usize::from(day_of_week(*value)).max(1) - 1];
                if position == 0 {
                    out.push_str(weekday);
                } else {
                    let _ = write!(out, "{position}{weekday}");
                }
            } else if part == BY_MONTH && value & LEAP_MONTH != 0 {
                let _ = write!(out, "{}L", value & !LEAP_MONTH);
            } else {
                let _ = write!(out, "{value}");
            }
        }
    }
    if let Some(until) = &recur.until {
        if until.year != 0 {
            out.push_str(";UNTIL=");
            write_time(&mut out, until);
        }
    } else if recur.count != 0 {
        let _ = write!(out, ";COUNT={}", recur.count);
    }
    out
}

/// A local date and time, compared field by field.
pub type Local = (i64, i64, i64, i64, i64, i64);

fn weekday_of(year: i64, month: i64, day: i64) -> u8 {
    // 1970-01-01 was a Thursday (5 in Sunday-first numbering).
    ((guion_tz::days_from_civil(year, month, day) + 4).rem_euclid(7) + 1) as u8
}

/// The days of one month the rule selects, before BYSETPOS.
fn month_days(recur: &Recur, year: i64, month: i64, by_day_in_month: bool) -> Vec<i64> {
    let length = days_in_month(year, month);
    let mut days: Vec<i64> = Vec::new();
    let month_days = &recur.by[BY_MONTH_DAY];
    let by_day = &recur.by[BY_DAY];
    if !month_days.is_empty() {
        for &value in month_days {
            let day = if value > 0 {
                i64::from(value)
            } else {
                length + 1 + i64::from(value)
            };
            if (1..=length).contains(&day) {
                days.push(day);
            }
        }
        if !by_day.is_empty() {
            days.retain(|&day| {
                let weekday = weekday_of(year, month, day);
                by_day.iter().any(|&entry| day_of_week(entry) == weekday)
            });
        }
    } else if !by_day.is_empty() && by_day_in_month {
        for &entry in by_day {
            let weekday = day_of_week(entry);
            let matching: Vec<i64> = (1..=length)
                .filter(|&day| weekday_of(year, month, day) == weekday)
                .collect();
            let position = day_position(entry);
            if position == 0 {
                days.extend(&matching);
            } else if position > 0 {
                if let Some(day) = matching.get(position as usize - 1) {
                    days.push(*day);
                }
            } else if let Some(at) = matching.len().checked_sub(position.unsigned_abs() as usize) {
                days.push(matching[at]);
            }
        }
    }
    days.cold_sort_unstable();
    days.dedup();
    days
}

/// The dates (year, month, day) of one period of the rule, ascending.
fn period_dates(
    recur: &Recur,
    dtstart: &Local,
    year: i64,
    month: Option<i64>,
) -> Vec<(i64, i64, i64)> {
    let months: Vec<i64> = match month {
        Some(month) => vec![month],
        None if !recur.by[BY_MONTH].is_empty() => recur.by[BY_MONTH]
            .iter()
            .filter(|value| *value & LEAP_MONTH == 0)
            .map(|value| i64::from(*value))
            .filter(|month| (1..=12).contains(month))
            .collect(),
        // BYMONTHDAY alone applies to every month; with no day parts, the month of DTSTART.
        None if !recur.by[BY_MONTH_DAY].is_empty() => (1..=12).collect(),
        None => vec![dtstart.1],
    };
    let mut dates: Vec<(i64, i64, i64)> = Vec::new();
    let has_month_days = !recur.by[BY_MONTH_DAY].is_empty();
    let has_days = !recur.by[BY_DAY].is_empty();
    let has_year_days = !recur.by[BY_YEAR_DAY].is_empty();
    if month.is_none() && has_year_days {
        let length = if crate::time::is_leap_year(year) {
            366
        } else {
            365
        };
        for &value in &recur.by[BY_YEAR_DAY] {
            let ordinal = if value > 0 {
                i64::from(value)
            } else {
                length + 1 + i64::from(value)
            };
            if (1..=length).contains(&ordinal) {
                let days = guion_tz::days_from_civil(year, 1, 1) + ordinal - 1;
                let (y, m, d) = guion_tz::civil_from_days(days);
                let (m, d) = (i64::from(m), i64::from(d));
                if !recur.by[BY_MONTH].is_empty() && !months.contains(&m) {
                    continue;
                }
                if has_month_days {
                    let length = days_in_month(y, m);
                    if !recur.by[BY_MONTH_DAY].iter().any(|&v| {
                        (if v > 0 {
                            i64::from(v)
                        } else {
                            length + 1 + i64::from(v)
                        }) == d
                    }) {
                        continue;
                    }
                }
                if has_days
                    && !recur.by[BY_DAY]
                        .iter()
                        .any(|&e| day_of_week(e) == weekday_of(y, m, d))
                {
                    continue;
                }
                dates.push((y, m, d));
            }
        }
    } else if month.is_none() && has_days && !has_month_days && recur.by[BY_MONTH].is_empty() {
        // BYDAY across the whole year: ordinals count within the year.
        let length = if crate::time::is_leap_year(year) {
            366
        } else {
            365
        };
        let first = guion_tz::days_from_civil(year, 1, 1);
        for &entry in &recur.by[BY_DAY] {
            let weekday = day_of_week(entry);
            let matching: Vec<i64> = (0..length)
                .filter(|offset| ((first + offset + 4).rem_euclid(7) + 1) as u8 == weekday)
                .collect();
            let position = day_position(entry);
            let chosen: Vec<i64> = if position == 0 {
                matching
            } else if position > 0 {
                matching
                    .get(position as usize - 1)
                    .copied()
                    .into_iter()
                    .collect()
            } else {
                matching
                    .len()
                    .checked_sub(position.unsigned_abs() as usize)
                    .map(|at| matching[at])
                    .into_iter()
                    .collect()
            };
            for offset in chosen {
                let (y, m, d) = guion_tz::civil_from_days(first + offset);
                dates.push((y, i64::from(m), i64::from(d)));
            }
        }
    } else if has_month_days || has_days {
        for &m in &months {
            for day in month_days(recur, year, m, true) {
                dates.push((year, m, day));
            }
        }
    } else {
        // Neither BYMONTHDAY nor BYDAY: the day of DTSTART in each selected month.
        for &m in &months {
            if dtstart.2 <= days_in_month(year, m) {
                dates.push((year, m, dtstart.2));
            }
        }
    }
    dates.cold_sort_unstable();
    dates.dedup();
    if !recur.by[BY_SET_POS].is_empty() {
        let all = dates.clone();
        let mut chosen = Vec::new();
        for &position in &recur.by[BY_SET_POS] {
            let at = if position > 0 {
                (position as usize).checked_sub(1)
            } else {
                all.len().checked_sub(position.unsigned_abs() as usize)
            };
            if let Some(date) = at.and_then(|at| all.get(at)) {
                chosen.push(*date);
            }
        }
        chosen.cold_sort_unstable();
        chosen.dedup();
        dates = chosen;
    }
    dates
}

/// The occurrences of `recur` from `dtstart` (local time) through the end of `end_year`, in
/// order. `until` is the rule's UNTIL already read as local time. Only YEARLY and MONTHLY rules
/// have occurrences here; a time-zone observance uses no other. Each year or month examined spends
/// one unit of `budget`; `None` when it runs out.
pub fn occurrences(
    recur: &Recur,
    dtstart: Local,
    until: Option<Local>,
    end_year: i64,
    budget: &mut u64,
) -> Option<Vec<Local>> {
    let mut out = Vec::new();
    let mut produced: i64 = 0;
    let interval = i64::from(recur.interval.max(1));
    let time = (dtstart.3, dtstart.4, dtstart.5);
    let mut emit = |date: (i64, i64, i64), out: &mut Vec<Local>| -> bool {
        let occurrence = (date.0, date.1, date.2, time.0, time.1, time.2);
        if occurrence < dtstart {
            return true;
        }
        if let Some(until) = until {
            if occurrence > until {
                return false;
            }
        }
        if recur.count > 0 && produced >= i64::from(recur.count) {
            return false;
        }
        produced += 1;
        out.push(occurrence);
        true
    };
    match recur.frequency {
        Frequency::Yearly => {
            let mut year = dtstart.0;
            while year <= end_year {
                *budget = budget.checked_sub(1)?;
                for date in period_dates(recur, &dtstart, year, None) {
                    if !emit(date, &mut out) {
                        return Some(out);
                    }
                }
                year += interval;
            }
        }
        Frequency::Monthly => {
            let mut index = dtstart.0 * 12 + dtstart.1 - 1;
            loop {
                let year = index.div_euclid(12);
                let month = index.rem_euclid(12) + 1;
                if year > end_year {
                    break;
                }
                let selected = recur.by[BY_MONTH].is_empty()
                    || recur.by[BY_MONTH]
                        .iter()
                        .any(|&value| i64::from(value) == month);
                *budget = budget.checked_sub(1)?;
                if selected {
                    for date in period_dates(recur, &dtstart, year, Some(month)) {
                        if !emit(date, &mut out) {
                            return Some(out);
                        }
                    }
                }
                index += interval;
            }
        }
        _ => {}
    }
    Some(out)
}
