//! Guion's reader of the IANA tz source format (the `zic` input language, described in tzcode's
//! `zic.8`), and the computation of each zone's transitions. The transition logic follows the
//! reference compiler's `outzone` and the merge step of its `writezone` (tzcode 2026c, public
//! domain), with its default "slim" settings, so the transitions agree with the TZif files the
//! reference `zic` writes from the same source.

use std::collections::BTreeMap;

pub const SECS_PER_DAY: i64 = 86_400;
const EPOCH_YEAR: i64 = 1970;
const EPOCH_WDAY: i64 = 4; // Thursday
const YEARS_PER_REPEAT: i64 = 400;
const DAYS_PER_REPEAT: i64 = 146_097;
const YEAR_MAX: i64 = i64::MAX;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub fn month_len(year: i64, month: usize) -> i64 {
    const LEN: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if month == 1 && is_leap(year) {
        29
    } else {
        LEN[month]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayCode {
    /// A fixed day of the month.
    Dom,
    /// The given weekday on or after the day.
    DowGeq,
    /// The given weekday on or before the day (`lastSun` is `Sun<=31`).
    DowLeq,
}

/// The part of a rule (or of a zone's UNTIL) that names a time in a year.
#[derive(Clone, Debug)]
pub struct RuleTime {
    pub loyear: i64,
    pub hiyear: i64,
    pub hiwasnum: bool,
    pub month: usize,
    pub dycode: DayCode,
    pub dayofmonth: i64,
    pub wday: i64,
    pub tod: i64,
    pub todisstd: bool,
    pub todisut: bool,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub name: String,
    pub when: RuleTime,
    pub save: i64,
    pub isdst: bool,
    pub letters: String,
}

#[derive(Clone, Debug)]
pub struct ZoneLine {
    pub stdoff: i64,
    /// The RULES field: empty for none, a rule name, or a fixed amount of saved time.
    pub rule: String,
    pub format: String,
    pub format_specifier: Option<char>,
    pub until: Option<RuleTime>,
    pub untiltime: i64,
    /// Fixed saved time, when `rule` names no rules.
    pub save: i64,
    pub isdst: bool,
}

#[derive(Default)]
pub struct Source {
    pub rules: BTreeMap<String, Vec<Rule>>,
    /// Zone name to its lines, in the order the source gives them.
    pub zones: BTreeMap<String, Vec<ZoneLine>>,
    /// Link name to target.
    pub links: BTreeMap<String, String>,
}

fn lookup(word: &str, table: &[&str]) -> Option<usize> {
    let lower = word.to_ascii_lowercase();
    if let Some(index) = table
        .iter()
        .position(|entry| entry.to_ascii_lowercase() == lower)
    {
        return Some(index);
    }
    let mut found = None;
    for (index, entry) in table.iter().enumerate() {
        if entry.to_ascii_lowercase().starts_with(&lower) {
            if found.is_some() {
                return None;
            }
            found = Some(index);
        }
    }
    found
}

/// `h`, `-h`, `hh:mm`, `hh:mm:ss`, with optional fractional seconds rounded to even.
pub fn gethms(text: &str) -> Result<i64, String> {
    if text.is_empty() {
        return Ok(0);
    }
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text),
    };
    let mut parts = body.split(':');
    let parse = |part: Option<&str>| -> Result<Option<i64>, String> {
        match part {
            None => Ok(None),
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                Ok(Some(p.parse::<i64>().map_err(|e| e.to_string())?))
            }
            Some(_) => Err(format!("invalid time `{text}`")),
        }
    };
    let hh = parse(parts.next())?.ok_or_else(|| format!("invalid time `{text}`"))?;
    let mm = parse(parts.next())?.unwrap_or(0);
    let (ss, tenths, rest_digits) = match parts.next() {
        None => (0, 0, false),
        Some(seconds) => {
            let (whole, fraction) = match seconds.split_once('.') {
                Some((w, f)) => (w, Some(f)),
                None => (seconds, None),
            };
            let ss = parse(Some(whole))?.unwrap();
            match fraction {
                None => (ss, 0, false),
                Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
                    let first = i64::from(f.as_bytes()[0] - b'0');
                    let rest = f[1..].bytes().any(|b| b != b'0');
                    (ss, first, rest)
                }
                Some(_) => return Err(format!("invalid time `{text}`")),
            }
        }
    };
    if parts.next().is_some() || !(0..60).contains(&mm) || !(0..=60).contains(&ss) {
        return Err(format!("invalid time `{text}`"));
    }
    // Round to even, as zic does.
    let ss = ss + i64::from(5 + i64::from(((ss ^ 1) & i64::from(!rest_digits)) != 0) <= tenths);
    Ok(sign * (hh * 3600 + mm * 60 + ss))
}

fn getsave(field: &str) -> Result<(i64, bool), String> {
    let (body, dst) = match field.as_bytes().last() {
        Some(b'd') => (&field[..field.len() - 1], Some(true)),
        Some(b's') => (&field[..field.len() - 1], Some(false)),
        _ => (field, None),
    };
    let save = gethms(body)?;
    Ok((save, dst.unwrap_or(save != 0)))
}

fn rulesub(
    loyear: &str,
    hiyear: &str,
    kind: &str,
    month: &str,
    day: &str,
    time: &str,
) -> Result<RuleTime, String> {
    let month = lookup(month, &MONTHS).ok_or_else(|| format!("invalid month `{month}`"))?;
    let (mut todisstd, mut todisut) = (false, false);
    let mut time_body = time;
    if let Some(last) = time.chars().last() {
        match last.to_ascii_lowercase() {
            's' => {
                todisstd = true;
                time_body = &time[..time.len() - 1];
            }
            'w' => time_body = &time[..time.len() - 1],
            'g' | 'u' | 'z' => {
                todisstd = true;
                todisut = true;
                time_body = &time[..time.len() - 1];
            }
            _ => {}
        }
    }
    let tod = gethms(time_body)?;
    let loyear = if "minimum".starts_with(&loyear.to_ascii_lowercase()) && loyear.len() >= 2 {
        return Err("FROM year `min` is not supported".into());
    } else {
        loyear
            .parse::<i64>()
            .map_err(|_| format!("invalid starting year `{loyear}`"))?
    };
    let lower = hiyear.to_ascii_lowercase();
    let (hiyear, hiwasnum) = if !lower.is_empty() && "maximum".starts_with(&lower) {
        (YEAR_MAX, false)
    } else if !lower.is_empty() && "only".starts_with(&lower) {
        (loyear, false)
    } else {
        (
            hiyear
                .parse::<i64>()
                .map_err(|_| format!("invalid ending year `{hiyear}`"))?,
            true,
        )
    };
    if loyear > hiyear {
        return Err("starting year greater than ending year".into());
    }
    if !kind.is_empty() {
        return Err(format!("year type `{kind}` is unsupported"));
    }
    let (dycode, wday, dayofmonth);
    let lower_day = day.to_ascii_lowercase();
    if lower_day.starts_with("last") && day.len() > 4 && !day[4..].starts_with('-') {
        dycode = DayCode::DowLeq;
        wday = lookup(&day[4..], &WDAYS).ok_or_else(|| format!("invalid weekday `{day}`"))? as i64;
        dayofmonth = month_len(2000, month);
    } else if let Some((name, number)) = day.split_once("<=") {
        dycode = DayCode::DowLeq;
        wday = lookup(name, &WDAYS).ok_or_else(|| format!("invalid weekday `{day}`"))? as i64;
        dayofmonth = number.parse().map_err(|_| format!("invalid day `{day}`"))?;
    } else if let Some((name, number)) = day.split_once(">=") {
        dycode = DayCode::DowGeq;
        wday = lookup(name, &WDAYS).ok_or_else(|| format!("invalid weekday `{day}`"))? as i64;
        dayofmonth = number.parse().map_err(|_| format!("invalid day `{day}`"))?;
    } else {
        dycode = DayCode::Dom;
        wday = 0;
        dayofmonth = day.parse().map_err(|_| format!("invalid day `{day}`"))?;
    }
    if dayofmonth <= 0 || dayofmonth > month_len(2000, month) {
        return Err(format!("invalid day of month `{day}`"));
    }
    Ok(RuleTime {
        loyear,
        hiyear,
        hiwasnum,
        month,
        dycode,
        dayofmonth,
        wday,
        tod,
        todisstd,
        todisut,
    })
}

/// The local seconds (since 1970, as if UT) at which `rule` takes effect in `wanted`.
pub fn rpytime(rule: &RuleTime, wanted: i64) -> i64 {
    let mut y = EPOCH_YEAR;
    let yrem = wanted % YEARS_PER_REPEAT - y % YEARS_PER_REPEAT;
    let mut dayoff = (wanted / YEARS_PER_REPEAT - y / YEARS_PER_REPEAT + yrem / YEARS_PER_REPEAT
        - i64::from(yrem % YEARS_PER_REPEAT < 0))
        * DAYS_PER_REPEAT;
    let wanted = y + (yrem + 2 * YEARS_PER_REPEAT) % YEARS_PER_REPEAT;
    while wanted != y {
        dayoff += if is_leap(y) { 366 } else { 365 };
        y += 1;
    }
    for m in 0..rule.month {
        dayoff += month_len(y, m);
    }
    let mut i = rule.dayofmonth;
    if rule.month == 1 && i == 29 && !is_leap(y) {
        assert_eq!(rule.dycode, DayCode::DowLeq, "use of 2/29 in non leap-year");
        i -= 1;
    }
    i -= 1;
    dayoff += i;
    if rule.dycode != DayCode::Dom {
        let mut wday = (EPOCH_WDAY + dayoff % 7 + 7) % 7;
        while wday != rule.wday {
            if rule.dycode == DayCode::DowGeq {
                dayoff += 1;
                wday = (wday + 1) % 7;
            } else {
                dayoff -= 1;
                wday = (wday + 6) % 7;
            }
        }
    }
    dayoff * SECS_PER_DAY + rule.tod
}

/// Splits a line into fields as zic does: whitespace separated, `"` quoting, `#` comments, and a
/// lone `-` read as an empty field.
fn fields(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while matches!(chars.peek(), Some(c) if c.is_ascii_whitespace()) {
            chars.next();
        }
        match chars.peek() {
            None | Some('#') => break,
            _ => {}
        }
        let mut field = String::new();
        while let Some(&c) = chars.peek() {
            if c == '#' || c.is_ascii_whitespace() {
                break;
            }
            chars.next();
            if c == '"' {
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some(inner) => field.push(inner),
                        None => return Err("odd number of quotation marks".into()),
                    }
                }
            } else {
                field.push(c);
            }
        }
        out.push(if field == "-" { String::new() } else { field });
    }
    Ok(out)
}

impl Source {
    pub fn read(&mut self, file: &str, text: &str) -> Result<(), String> {
        let mut continuing: Option<String> = None;
        for (number, line) in text.lines().enumerate() {
            let at = || format!("{file}:{}", number + 1);
            let f = fields(line).map_err(|e| format!("{}: {e}", at()))?;
            if f.is_empty() {
                continue;
            }
            if let Some(name) = continuing.clone() {
                continuing = self
                    .zone_line(&name, &f, 0)
                    .map_err(|e| format!("{}: {e}", at()))?
                    .then_some(name);
                continue;
            }
            match lookup(&f[0], &["Rule", "Zone", "Link"]) {
                Some(0) => {
                    if f.len() != 10 {
                        return Err(format!("{}: wrong number of fields on Rule line", at()));
                    }
                    let (save, isdst) = getsave(&f[8]).map_err(|e| format!("{}: {e}", at()))?;
                    let when = rulesub(&f[2], &f[3], &f[4], &f[5], &f[6], &f[7])
                        .map_err(|e| format!("{}: {e}", at()))?;
                    self.rules.entry(f[1].clone()).or_default().push(Rule {
                        name: f[1].clone(),
                        when,
                        save,
                        isdst,
                        letters: f[9].clone(),
                    });
                }
                Some(1) => {
                    if !(5..=9).contains(&f.len()) {
                        return Err(format!("{}: wrong number of fields on Zone line", at()));
                    }
                    let name = f[1].clone();
                    if self.zones.contains_key(&name) {
                        return Err(format!("{}: duplicate zone {name}", at()));
                    }
                    self.zones.insert(name.clone(), Vec::new());
                    continuing = self
                        .zone_line(&name, &f, 2)
                        .map_err(|e| format!("{}: {e}", at()))?
                        .then_some(name);
                }
                Some(2) => {
                    if f.len() != 3 {
                        return Err(format!("{}: wrong number of fields on Link line", at()));
                    }
                    self.links.insert(f[2].clone(), f[1].clone());
                }
                _ => return Err(format!("{}: input line of unknown type", at())),
            }
        }
        if continuing.is_some() {
            return Err(format!("{file}: expected continuation line not found"));
        }
        Ok(())
    }

    /// Adds one zone line (fields from `first`); returns whether a continuation follows.
    fn zone_line(&mut self, name: &str, f: &[String], first: usize) -> Result<bool, String> {
        let f = &f[first..];
        if !(3..=7).contains(&f.len()) {
            return Err("wrong number of fields on Zone continuation line".into());
        }
        let stdoff = gethms(&f[0])?;
        let format = f[2].clone();
        let format_specifier = match format.find('%') {
            Some(at) => {
                let spec = format[at + 1..].chars().next();
                if !matches!(spec, Some('s') | Some('z'))
                    || format[at + 2..].contains('%')
                    || format.contains('/')
                {
                    return Err("invalid abbreviation format".into());
                }
                spec
            }
            None => None,
        };
        let has_until = f.len() > 3;
        let (until, untiltime) = if has_until {
            let rule = rulesub(
                &f[3],
                "only",
                "",
                f.get(4).map(String::as_str).unwrap_or("Jan"),
                f.get(5).map(String::as_str).unwrap_or("1"),
                f.get(6).map(String::as_str).unwrap_or("0"),
            )?;
            let time = rpytime(&rule, rule.loyear);
            (Some(rule), time)
        } else {
            (None, 0)
        };
        let lines = self.zones.get_mut(name).unwrap();
        if let Some(previous) = lines.last() {
            if previous.untiltime >= untiltime && has_until {
                return Err(
                    "Zone continuation line end time is not after end time of previous line".into(),
                );
            }
        }
        lines.push(ZoneLine {
            stdoff,
            rule: f[1].clone(),
            format,
            format_specifier,
            until,
            untiltime,
            save: 0,
            isdst: false,
        });
        Ok(has_until)
    }

    /// Resolves each zone line's fixed saved time where its RULES field names no rules.
    pub fn associate(&mut self) -> Result<(), String> {
        for lines in self.zones.values_mut() {
            for line in lines.iter_mut() {
                if !self.rules.contains_key(&line.rule) {
                    let (save, isdst) = getsave(&line.rule)?;
                    line.save = save;
                    line.isdst = isdst;
                    if line.format_specifier == Some('s') {
                        return Err("%s in ruleless zone".into());
                    }
                }
            }
        }
        Ok(())
    }
}

/// `%z` abbreviations: the offset as `+hh`, `+hhmm` or `+hhmmss`.
fn abbroffset(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let mut seconds = offset.abs();
    let minutes = seconds / 60 % 60;
    let hours = seconds / 3600;
    seconds %= 60;
    if seconds != 0 {
        format!("{sign}{hours:02}{minutes:02}{seconds:02}")
    } else if minutes != 0 {
        format!("{sign}{hours:02}{minutes:02}")
    } else {
        format!("{sign}{hours:02}")
    }
}

enum Letters<'a> {
    None,
    Disabled,
    Text(&'a str),
}

fn doabbr(zone: &ZoneLine, letters: Letters, isdst: bool, save: i64) -> String {
    let format = &zone.format;
    match format.find('/') {
        None => {
            let letters = if zone.format_specifier == Some('z') {
                abbroffset(zone.stdoff + save)
            } else {
                match letters {
                    Letters::None => "%s".to_owned(),
                    Letters::Disabled => return String::new(),
                    Letters::Text(text) => text.to_owned(),
                }
            };
            match format.find('%') {
                Some(at) => format!("{}{}{}", &format[..at], letters, &format[at + 2..]),
                None => format.clone(),
            }
        }
        Some(slash) => {
            if isdst {
                format[slash + 1..].to_owned()
            } else {
                format[..slash].to_owned()
            }
        }
    }
}

/// A local time type, as zic numbers them for one zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeType {
    pub utoff: i64,
    pub isdst: bool,
    pub abbr: String,
}

/// A zone's transitions as the reference zic computes them before writing its TZif file.
pub struct Compiled {
    pub types: Vec<TimeType>,
    pub default_type: usize,
    /// (UT seconds, type index), ascending.
    pub transitions: Vec<(i64, usize)>,
}

fn addtype(types: &mut Vec<TimeType>, utoff: i64, abbr: String, isdst: bool) -> usize {
    // With zic's default ("slim") output, ttisstd and ttisut are always false, so they do not
    // distinguish types.
    if let Some(index) = types
        .iter()
        .position(|t| t.utoff == utoff && t.isdst == isdst && t.abbr == abbr)
    {
        return index;
    }
    types.push(TimeType { utoff, isdst, abbr });
    types.len() - 1
}

/// The years a zone's data names, as zic's `updateminmax` collects them.
fn year_bounds(source: &Source, lines: &[ZoneLine]) -> (i64, i64) {
    let (mut min_year, mut max_year) = (EPOCH_YEAR, EPOCH_YEAR);
    let mut update = |year: i64| {
        min_year = min_year.min(year);
        max_year = max_year.max(year);
    };
    for (index, line) in lines.iter().enumerate() {
        if index + 1 < lines.len() {
            update(line.until.as_ref().unwrap().loyear);
        }
        if let Some(rules) = source.rules.get(&line.rule) {
            for rule in rules {
                update(rule.when.loyear);
                if rule.when.hiwasnum {
                    update(rule.when.hiyear);
                }
            }
        }
    }
    (min_year, max_year)
}

/// Computes a zone's transitions for the years through `last_year`, following zic's `outzone`
/// (without the trailing-transition trimming its slim output applies) and then the merge step of
/// its `writezone`.
pub fn outzone(source: &Source, lines: &[ZoneLine], last_year: i64) -> Compiled {
    let (min_year, max_year) = year_bounds(source, lines);
    let max_year = max_year.max(last_year);
    let mut types: Vec<TimeType> = Vec::new();
    let mut attypes: Vec<(i64, usize)> = Vec::new();
    let mut default_type: Option<usize> = None;
    let mut starttime = 0i64;
    let zonecount = lines.len();
    for (i, zp) in lines.iter().enumerate() {
        let mut save = 0i64;
        let mut usestart = i > 0;
        let useuntil = i + 1 < zonecount;
        let stdoff = zp.stdoff;
        let mut startoff = stdoff;
        let mut startbuf = String::new();
        let rules = source.rules.get(&zp.rule);
        match rules {
            None => {
                save = zp.save;
                startbuf = doabbr(zp, Letters::None, zp.isdst, save);
                let t = addtype(&mut types, zp.stdoff + save, startbuf.clone(), zp.isdst);
                if usestart {
                    attypes.push((starttime, t));
                    usestart = false;
                } else {
                    default_type = Some(t);
                }
            }
            Some(rules) => {
                let mut temp = vec![0i64; rules.len()];
                let mut todo = vec![false; rules.len()];
                let mut year = min_year;
                while year <= max_year {
                    if useuntil && year > zp.until.as_ref().unwrap().hiyear {
                        break;
                    }
                    for (j, rule) in rules.iter().enumerate() {
                        todo[j] = year >= rule.when.loyear && year <= rule.when.hiyear;
                        if todo[j] {
                            temp[j] = rpytime(&rule.when, year);
                        }
                    }
                    loop {
                        let mut untiltime = 0;
                        if useuntil {
                            let until = zp.until.as_ref().unwrap();
                            untiltime = zp.untiltime;
                            if !until.todisut {
                                untiltime -= stdoff;
                            }
                            if !until.todisstd {
                                untiltime -= save;
                            }
                        }
                        let mut k: Option<usize> = None;
                        let mut ktime = 0i64;
                        for (j, rule) in rules.iter().enumerate() {
                            if !todo[j] {
                                continue;
                            }
                            let mut offset = if rule.when.todisut { 0 } else { stdoff };
                            if !rule.when.todisstd {
                                offset += save;
                            }
                            let jtime = temp[j] - offset;
                            if k.is_none() || jtime < ktime {
                                k = Some(j);
                                ktime = jtime;
                            } else if jtime == ktime {
                                panic!("two rules for same instant in {}", rule.name);
                            }
                        }
                        let Some(k) = k else { break };
                        let rp = &rules[k];
                        todo[k] = false;
                        if useuntil && ktime >= untiltime {
                            if startbuf.is_empty() && zp.stdoff + rp.save == startoff {
                                startbuf =
                                    doabbr(zp, Letters::Text(&rp.letters), rp.isdst, rp.save);
                            }
                            break;
                        }
                        save = rp.save;
                        if usestart && ktime == starttime {
                            usestart = false;
                        }
                        if usestart {
                            if ktime < starttime {
                                startoff = zp.stdoff + save;
                                startbuf =
                                    doabbr(zp, Letters::Text(&rp.letters), rp.isdst, rp.save);
                                continue;
                            }
                            if startbuf.is_empty() && startoff == zp.stdoff + save {
                                startbuf =
                                    doabbr(zp, Letters::Text(&rp.letters), rp.isdst, rp.save);
                            }
                        }
                        let ab = doabbr(zp, Letters::Text(&rp.letters), rp.isdst, rp.save);
                        let t = addtype(&mut types, zp.stdoff + rp.save, ab, rp.isdst);
                        if default_type.is_none() && !rp.isdst {
                            default_type = Some(t);
                        }
                        attypes.push((ktime, t));
                    }
                    year += 1;
                }
            }
        }
        if usestart {
            let isdst = startoff != zp.stdoff;
            if startbuf.is_empty() {
                startbuf = doabbr(zp, Letters::Disabled, isdst, save);
            }
            assert!(
                !startbuf.is_empty(),
                "can't determine time zone abbreviation to use just after until time"
            );
            let t = addtype(&mut types, startoff, startbuf, isdst);
            if default_type.is_none() && !isdst {
                default_type = Some(t);
            }
            attypes.push((starttime, t));
        }
        if useuntil {
            let until = zp.until.as_ref().unwrap();
            starttime = zp.untiltime;
            if !until.todisstd {
                starttime -= save;
            }
            if !until.todisut {
                starttime -= stdoff;
            }
        }
    }
    let default_type = default_type.unwrap_or(0);
    // writezone: sort (stably, as the transitions are generated nearly in order), then merge.
    attypes.sort_by_key(|&(at, _)| at);
    let mut out: Vec<(i64, usize)> = Vec::with_capacity(attypes.len());
    for &(at, ty) in &attypes {
        if !out.is_empty() {
            let toi = out.len();
            let type_2 = if toi == 1 { 0 } else { out[toi - 2].1 };
            if at + types[out[toi - 1].1].utoff <= out[toi - 1].0 + types[type_2].utoff {
                if ty == type_2 {
                    out.pop();
                } else {
                    out[toi - 1].1 = ty;
                }
                continue;
            }
        }
        let keep = match out.last() {
            None => true,
            Some(&(_, last)) => {
                types[last].utoff != types[ty].utoff
                    || types[last].isdst != types[ty].isdst
                    || types[last].abbr != types[ty].abbr
            }
        };
        if keep {
            out.push((at, ty));
        }
    }
    Compiled {
        types,
        default_type,
        transitions: out,
    }
}

/// The two rules that govern a zone forever after its last stated year, or none when its last
/// line keeps one offset.
pub struct Standing {
    pub stdoff: i64,
    pub rules: Vec<Rule>,
}

/// The first year from which only the zone's standing rules apply, and those rules. `None` when the
/// zone's last line does not reduce to zero or two rules lasting forever.
pub fn standing(source: &Source, lines: &[ZoneLine]) -> Option<(i64, Standing)> {
    let last = lines.last()?;
    let mut first_free = EPOCH_YEAR + 1;
    for line in lines {
        if let Some(until) = &line.until {
            first_free = first_free.max(until.loyear + 1);
        }
    }
    let rules = match source.rules.get(&last.rule) {
        None => {
            return Some((
                first_free,
                Standing {
                    stdoff: last.stdoff,
                    rules: Vec::new(),
                },
            ))
        }
        Some(rules) => rules,
    };
    let mut forever = Vec::new();
    for rule in rules {
        first_free = first_free.max(rule.when.loyear + 1);
        if rule.when.hiwasnum || rule.when.hiyear != YEAR_MAX {
            first_free = first_free.max(rule.when.hiyear + 1);
        } else {
            forever.push(rule.clone());
        }
    }
    match forever.len() {
        0 | 2 => Some((
            first_free,
            Standing {
                stdoff: last.stdoff,
                rules: forever,
            },
        )),
        _ => None,
    }
}
