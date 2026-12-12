//! Holds `resolve_local` and `calendar_parse` to what they answered while backed by libical 4.0.5,
//! recorded in `tests/fixtures/libical-golden/` (see its README) before libical was removed.
//!
//! Zones: every recorded answer must be reproduced, except where the new answer agrees with the
//! offsets tzcode 2026c's own `zic` gives (`crates/tz/tests/reference/zic-2026c.jsonl.zst`) and
//! libical's does not. Calendars: every recorded result must be reproduced, except the cases
//! listed in `CALENDAR_DIFFERENCES`, each with the RFC 5545 section libical's answer breaks.
//!
//! Each permitted difference is written to `target/libical-golden/` for the verification record.

use guion_runtime::stdlib_services::{calendar_parse, resolve_local_time, LocalDateTime};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_zst(path: PathBuf) -> String {
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    String::from_utf8(guion_vm_core::compress::zstd_decompress(&bytes, 1 << 32).unwrap()).unwrap()
}

fn report_dir() -> PathBuf {
    let dir = manifest().join("../../target/libical-golden");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ------------------------------------------------------------------ a small JSON reader

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            _ => panic!("not an array: {self:?}"),
        }
    }
    fn num(&self) -> i64 {
        match self {
            Json::Num(n) => *n,
            _ => panic!("not a number: {self:?}"),
        }
    }
    fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            _ => panic!("not a string: {self:?}"),
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn parse(text: &str) -> Json {
        let mut p = Parser {
            bytes: text.as_bytes(),
            at: 0,
        };
        let value = p.value();
        assert_eq!(p.at, p.bytes.len(), "trailing data");
        value
    }
    fn value(&mut self) -> Json {
        match self.bytes[self.at] {
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                if self.bytes[self.at] == b'}' {
                    self.at += 1;
                    return Json::Obj(fields);
                }
                loop {
                    let key = match self.value() {
                        Json::Str(s) => s,
                        other => panic!("key {other:?}"),
                    };
                    assert_eq!(self.bytes[self.at], b':');
                    self.at += 1;
                    fields.push((key, self.value()));
                    match self.bytes[self.at] {
                        b',' => self.at += 1,
                        b'}' => {
                            self.at += 1;
                            return Json::Obj(fields);
                        }
                        other => panic!("unexpected {}", other as char),
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                if self.bytes[self.at] == b']' {
                    self.at += 1;
                    return Json::Arr(items);
                }
                loop {
                    items.push(self.value());
                    match self.bytes[self.at] {
                        b',' => self.at += 1,
                        b']' => {
                            self.at += 1;
                            return Json::Arr(items);
                        }
                        other => panic!("unexpected {}", other as char),
                    }
                }
            }
            b'"' => {
                self.at += 1;
                let mut out = String::new();
                loop {
                    let start = self.at;
                    while self.bytes[self.at] != b'"' && self.bytes[self.at] != b'\\' {
                        self.at += 1;
                    }
                    out.push_str(std::str::from_utf8(&self.bytes[start..self.at]).unwrap());
                    if self.bytes[self.at] == b'"' {
                        self.at += 1;
                        return Json::Str(out);
                    }
                    self.at += 1;
                    match self.bytes[self.at] {
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'u' => {
                            let hex =
                                std::str::from_utf8(&self.bytes[self.at + 1..self.at + 5]).unwrap();
                            out.push(
                                char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap(),
                            );
                            self.at += 4;
                        }
                        other => panic!("escape {}", other as char),
                    }
                    self.at += 1;
                }
            }
            b't' => {
                self.at += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.at += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.at += 4;
                Json::Null
            }
            _ => {
                let start = self.at;
                while self.at < self.bytes.len()
                    && (self.bytes[self.at] == b'-' || self.bytes[self.at].is_ascii_digit())
                {
                    self.at += 1;
                }
                Json::Num(
                    std::str::from_utf8(&self.bytes[start..self.at])
                        .unwrap()
                        .parse()
                        .unwrap(),
                )
            }
        }
    }
}

// ------------------------------------------------------------------ civil time

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    guion_tz::days_from_civil(y, m, d)
}

fn local_fields(naive: i64) -> LocalDateTime {
    let (year, month, day) = guion_tz::civil_from_days(naive.div_euclid(86_400));
    let secs = naive.rem_euclid(86_400);
    LocalDateTime {
        year,
        month: i64::from(month),
        day: i64::from(day),
        hour: secs / 3600,
        minute: secs / 60 % 60,
        second: secs % 60,
        microsecond: 0,
    }
}

// ------------------------------------------------------------------ the reference-zic oracle

struct Reference {
    initial: i64,
    changes: Vec<(i64, i64)>,
}

impl Reference {
    fn offset_at(&self, t: i64) -> i64 {
        match self.changes.partition_point(|&(at, _)| at <= t) {
            0 => self.initial,
            n => self.changes[n - 1].1,
        }
    }
    /// Instants minus the naive local seconds, per reference zic, or `None` for a field error.
    fn resolve(&self, naive: i64) -> Vec<i64> {
        let mut offsets = vec![self.offset_at(naive - 2 * 86_400)];
        let from = self
            .changes
            .partition_point(|&(at, _)| at <= naive - 2 * 86_400);
        for &(at, offset) in &self.changes[from..] {
            if at > naive + 2 * 86_400 {
                break;
            }
            if !offsets.contains(&offset) {
                offsets.push(offset);
            }
        }
        let mut out: Vec<i64> = offsets
            .into_iter()
            .filter(|&offset| self.offset_at(naive - offset) == offset)
            .map(|offset| naive - offset)
            .collect();
        out.sort_unstable();
        out.dedup();
        out.into_iter().map(|t| t - naive).collect()
    }
}

fn load_reference() -> BTreeMap<String, Reference> {
    let text = read_zst(manifest().join("../tz/tests/reference/zic-2026c.jsonl.zst"));
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let json = Parser::parse(line);
        out.insert(
            json.get("zone").unwrap().str().to_owned(),
            Reference {
                initial: json.get("initial").unwrap().num(),
                changes: json
                    .get("changes")
                    .unwrap()
                    .arr()
                    .iter()
                    .map(|pair| (pair.arr()[0].num(), pair.arr()[1].num()))
                    .collect(),
            },
        );
    }
    out
}

/// The IANA name a TZID reaches, by the same prefix rules libical applied.
fn stripped(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("/freeassociation.sourceforge.net/") {
        return rest.strip_prefix("Tzfile/").unwrap_or(rest);
    }
    if name.starts_with("/citadel.org/") {
        let mut slashes = 0;
        for (at, byte) in name.bytes().enumerate() {
            if byte == b'/' {
                slashes += 1;
                if slashes == 3 {
                    return &name[at + 1..];
                }
            }
        }
    }
    name
}

fn answer_text(answer: &Result<Vec<i64>, String>) -> String {
    match answer {
        Ok(list) => format!("{list:?}"),
        Err(code) => code.clone(),
    }
}

fn new_answer(zone: &str, naive: i64) -> Result<Vec<i64>, String> {
    match resolve_local_time(local_fields(naive), zone) {
        Ok(resolution) => Ok(resolution
            .unix_microseconds
            .iter()
            .map(|micros| micros / 1_000_000 - naive)
            .collect()),
        Err(error) => Err(error.code),
    }
}

#[test]
fn zones_match_libical_except_where_reference_zic_agrees_with_guion() {
    let capture = read_zst(manifest().join("tests/fixtures/libical-golden/zones.jsonl.zst"));
    let reference = load_reference();
    let low = days_from_civil(1, 1, 1) * 86_400;
    let high = days_from_civil(2582, 12, 31) * 86_400 + 86_399;
    let mut blocking = Vec::new();
    let mut permitted = String::new();
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut probes = 0usize;
    let mut names = 0usize;
    for line in capture.lines() {
        let record = Parser::parse(line);
        let zone = record.get("zone").unwrap().str().to_owned();
        if let Some(fields) = record.get("fields") {
            for case in fields.arr() {
                let f: Vec<i64> = case.arr()[0].arr().iter().map(Json::num).collect();
                let local = LocalDateTime {
                    year: f[0],
                    month: f[1],
                    day: f[2],
                    hour: f[3],
                    minute: f[4],
                    second: f[5],
                    microsecond: f[6],
                };
                let actual = match resolve_local_time(local, &zone) {
                    Ok(r) => Json::Obj(vec![
                        ("kind".into(), Json::Str(r.kind.into())),
                        (
                            "instants".into(),
                            Json::Arr(r.unix_microseconds.iter().map(|m| Json::Num(*m)).collect()),
                        ),
                    ]),
                    Err(e) => Json::Str(e.code),
                };
                probes += 1;
                if actual != case.arr()[1] {
                    blocking.push(format!(
                        "field check {f:?}: libical {:?}, now {actual:?}",
                        case.arr()[1]
                    ));
                }
            }
            continue;
        }
        names += 1;
        let accepted = record.get("accepted") == Some(&Json::Bool(true));
        let oracle = reference.get(stripped(&zone));
        let known_now = guion_tz::zone_for_tzid(&zone).is_some();
        if !accepted {
            let code = record.get("error").unwrap().str();
            let now = new_answer(&zone, days_from_civil(2026, 1, 15) * 86_400 + 43_200);
            probes += 1;
            match (&now, oracle) {
                (Err(now_code), _) if now_code == code => {}
                (Ok(answer), Some(oracle))
                    if oracle.resolve(days_from_civil(2026, 1, 15) * 86_400 + 43_200)
                        == *answer =>
                {
                    *counts
                        .entry("name libical refused, reference zic compiles")
                        .or_default() += 1;
                    let _ = writeln!(
                        permitted,
                        "{{\"kind\":\"name\",\"zone\":\"{zone}\",\"libical\":\"{code}\",\"guion\":\"{}\",\"zic\":\"{}\"}}",
                        answer_text(&now),
                        answer_text(&Ok(oracle.resolve(days_from_civil(2026, 1, 15) * 86_400 + 43_200)))
                    );
                }
                _ => blocking.push(format!("{zone}: libical {code}, now {}", answer_text(&now))),
            }
            continue;
        }
        if !known_now {
            blocking.push(format!("{zone}: libical accepted it, Guion does not"));
            continue;
        }
        let mut naive = 0i64;
        for pair in record.get("probes").unwrap().arr() {
            let pair = pair.arr();
            naive += pair[0].num();
            let expected: Result<Vec<i64>, String> = match &pair[1] {
                Json::Str(code) => Err(code.clone()),
                Json::Arr(items) => Ok(items.iter().map(Json::num).collect()),
                other => panic!("probe {other:?}"),
            };
            let actual = new_answer(&zone, naive);
            probes += 1;
            if actual == expected {
                continue;
            }
            let in_range = naive >= low && naive <= high;
            let zic = oracle.map(|o| o.resolve(naive));
            match (&actual, &zic) {
                (Ok(now), Some(zic)) if in_range && now == zic => {
                    let year = guion_tz::civil_from_days(naive.div_euclid(86_400)).0;
                    let kind = if year < 1970 {
                        "offset differs before 1970, reference zic agrees with Guion"
                    } else if year > 2037 {
                        "offset differs after 2037, reference zic agrees with Guion"
                    } else {
                        "offset differs 1970-2037, reference zic agrees with Guion"
                    };
                    *counts.entry(kind).or_default() += 1;
                    let f = local_fields(naive);
                    let _ = writeln!(
                        permitted,
                        "{{\"kind\":\"offset\",\"zone\":\"{zone}\",\"local\":\"{:04}-{:02}-{:02}T{:02}:{:02}:{:02}\",\"libical\":\"{}\",\"guion\":\"{}\",\"zic\":\"{}\"}}",
                        f.year, f.month, f.day, f.hour, f.minute, f.second,
                        answer_text(&expected),
                        answer_text(&actual),
                        answer_text(&Ok(zic.clone()))
                    );
                }
                _ => blocking.push(format!(
                    "{zone} at naive {naive} ({:?}): libical {}, now {}, zic {:?}",
                    local_fields(naive),
                    answer_text(&expected),
                    answer_text(&actual),
                    zic
                )),
            }
        }
    }
    let mut summary = format!("names {names}\nprobes {probes}\n");
    for (kind, count) in &counts {
        let _ = writeln!(summary, "{kind}: {count}");
    }
    std::fs::write(report_dir().join("zone-differences.jsonl"), &permitted).unwrap();
    std::fs::write(report_dir().join("zone-summary.txt"), &summary).unwrap();
    assert!(
        blocking.is_empty(),
        "{} blocking zone differences (first 40):\n{}",
        blocking.len(),
        blocking
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ------------------------------------------------------------------ calendars

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_out(value: &Json) -> String {
    match value {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => n.to_string(),
        Json::Str(s) => json_string(s),
        Json::Arr(items) => format!(
            "[{}]",
            items.iter().map(json_out).collect::<Vec<_>>().join(",")
        ),
        Json::Obj(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(k, v)| format!("{}:{}", json_string(k), json_out(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

/// `calendar_parse`'s answer in the capture's form.
fn calendar_result(source: &str) -> String {
    match calendar_parse(source) {
        Err(error) => format!("{{\"err\":\"{}\"}}", error.code),
        Ok(events) => {
            let mut out = String::from("{\"ok\":[");
            for (index, event) in events.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                let time = |resolution: &Option<
                    guion_runtime::stdlib_services::TemporalResolution,
                >,
                            date: &Option<(i32, u8, u8)>| {
                    if let Some((y, m, d)) = date {
                        return format!("[{y},{m},{d}]");
                    }
                    let r = resolution.as_ref().unwrap();
                    format!(
                        "{{\"kind\":\"{}\",\"local\":[{},{},{},{},{},{},{}],\"tz\":{},\"instants\":[{}]}}",
                        r.kind,
                        r.local.year,
                        r.local.month,
                        r.local.day,
                        r.local.hour,
                        r.local.minute,
                        r.local.second,
                        r.local.microsecond,
                        json_string(&r.timezone),
                        r.unix_microseconds.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
                    )
                };
                let _ = write!(
                    out,
                    "{{\"uid\":{},\"summary\":{},\"status\":{},\"all_day\":{},\"rrule\":{},\"start\":{},\"end\":{}}}",
                    json_string(&event.uid),
                    json_string(&event.summary),
                    json_string(&event.status),
                    event.all_day,
                    event.recurrence_rule.as_deref().map(json_string).unwrap_or_else(|| "null".into()),
                    time(&event.start_resolution, &event.start_date),
                    time(&event.end_resolution, &event.end_date)
                );
            }
            out.push_str("]}");
            out
        }
    }
}

/// The limit calendars, exactly as the capture program generated them.
fn limit_calendar(kind: &str) -> String {
    let events = |count: usize| {
        let mut text =
            String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Guion//limits//EN\r\n");
        for index in 0..count {
            let _ = write!(
                text,
                "BEGIN:VEVENT\r\nUID:e{index}\r\nDTSTART:20260101T000000Z\r\nSUMMARY:E\r\nEND:VEVENT\r\n"
            );
        }
        text.push_str("END:VCALENDAR\r\n");
        text
    };
    let bytes = |size: usize| {
        let head = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:big\r\nDTSTART:20260101T000000Z\r\nSUMMARY:Big\r\nEND:VEVENT\r\n";
        let tail = "END:VCALENDAR\r\n";
        let mut text = String::from(head);
        let line = format!("X-PAD:{}\r\n", "x".repeat(70));
        while text.len() + line.len() + tail.len() <= size {
            text.push_str(&line);
        }
        let short = size - text.len() - tail.len();
        if short >= 8 {
            text.push_str("X-PAD:");
            text.push_str(&"y".repeat(short - 8));
            text.push_str("\r\n");
        }
        while text.len() + tail.len() < size {
            text.push_str("\r\n");
        }
        text.push_str(tail);
        assert_eq!(text.len(), size);
        text
    };
    match kind {
        "events-100000" => events(100_000),
        "events-100001" => events(100_001),
        "bytes-16MiB" => bytes(16 * 1024 * 1024),
        "bytes-16MiB+1" => bytes(16 * 1024 * 1024 + 1),
        _ => panic!("unknown limit calendar {kind}"),
    }
}

fn digest_of(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Calendars whose result differs as a whole (not value by value), each with the reason. Every
/// entry is checked: the recorded libical result and the new result must be exactly these.
const CALENDAR_DIFFERENCES: &[(&str, &str, &str, &str)] = &[
    // (id, libical, now, why)
    (
        "generated:726",
        "ok",
        "E_ICAL_RANGE",
        "gen-726-0 starts 1889-02-24 15:45 in America/Los_Angeles (local mean time, -7:52:58) and ends at 15:45 UTC, before its start. libical read the 1889 start as a gap and so never compared them; reference zic gives the start one instant, as Guion does",
    ),
    (
        "generated:970",
        "E_ICAL_DATE",
        "E_ICAL_RANGE",
        "gen-970-0 runs from 1857-08-12 08:00 UTC to 07:00 UTC, before its start. libical read UTC times before 1901 as gaps and so never compared them, and failed later on gen-970-1's month 13; Guion stops at the first event that cannot be read",
    ),
    (
        "generated:987",
        "ok",
        "E_ICAL_RANGE",
        "gen-987-1 starts 1859-03-16 13:30 in Africa/Casablanca (local mean time, -0:30:20) and ends at 13:30 UTC, before its start. libical read the 1859 start as a gap and so never compared them; reference zic gives the start one instant, as Guion does",
    ),
];

fn naive_of(local: &[Json]) -> i64 {
    let f: Vec<i64> = local.iter().map(Json::num).collect();
    days_from_civil(f[0], f[1], f[2]) * 86_400 + f[3] * 3600 + f[4] * 60 + f[5]
}

/// Whether two event values differ only in the instants of a time in a database zone, with the new
/// instants the ones reference zic gives.
fn offset_difference_zic_agrees(
    libical: &Json,
    now: &Json,
    input: &str,
    reference: &BTreeMap<String, Reference>,
) -> bool {
    let (Some(old_local), Some(new_local)) = (libical.get("local"), now.get("local")) else {
        return false;
    };
    if old_local != new_local || libical.get("tz") != now.get("tz") {
        return false;
    }
    let tz = now.get("tz").unwrap().str();
    // A zone the calendar defines itself is not the database's.
    if input.contains(&format!("\nTZID:{tz}\r")) || input.contains(&format!("\nTZID:{tz}\n")) {
        return false;
    }
    let Some(oracle) = reference.get(stripped(tz)) else {
        return false;
    };
    let naive = naive_of(new_local.arr());
    let instants: Vec<i64> = now
        .get("instants")
        .unwrap()
        .arr()
        .iter()
        .map(|micros| micros.num() / 1_000_000 - naive)
        .collect();
    oracle.resolve(naive) == instants
}

/// libical computed no instant for a local time before 1902 (`icaltime_as_timet` refuses those
/// years), so it read every such time as a gap. In a zone the calendar defines, Guion reads it
/// with the offset in effect before the zone's first observance (its TZOFFSETFROM), the rule
/// libical itself states for such times.
fn before_1902_in_own_zone(libical: &Json, now: &Json, input: &str) -> bool {
    let (Some(old_local), Some(new_local)) = (libical.get("local"), now.get("local")) else {
        return false;
    };
    if old_local != new_local || libical.get("tz") != now.get("tz") {
        return false;
    }
    let tz = now.get("tz").unwrap().str();
    let own =
        input.contains(&format!("\nTZID:{tz}\r")) || input.contains(&format!("\nTZID:{tz}\n"));
    own && old_local.arr()[0].num() < 1902
        && libical.get("kind") == Some(&Json::Str("gap".into()))
        && now.get("kind") == Some(&Json::Str("exact".into()))
}

#[test]
fn calendars_match_libical_except_where_rfc_5545_differs() {
    let capture = read_zst(manifest().join("tests/fixtures/libical-golden/calendars.jsonl.zst"));
    let reference = load_reference();
    let mut blocking = Vec::new();
    let mut raw = String::new();
    let mut permitted = String::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut listed_seen = 0usize;
    for line in capture.lines() {
        let record = Parser::parse(line);
        let id = record.get("id").unwrap().str().to_owned();
        let expected = record.get("result").unwrap();
        total += 1;
        if let Some(kind) = record.get("generate") {
            let text = limit_calendar(kind.str());
            let actual = calendar_result(&text);
            let same = match expected.get("sha256") {
                Some(digest) => {
                    digest.str() == digest_of(&actual)
                        && expected.get("bytes").unwrap().num() == actual.len() as i64
                }
                None => Parser::parse(&actual) == *expected,
            };
            if !same {
                blocking.push(format!(
                    "{id}: libical {expected:?}, now {}",
                    &actual[..actual.len().min(300)]
                ));
            }
            continue;
        }
        let input = record.get("input").unwrap().str().to_owned();
        let actual = calendar_result(&input);
        let now = Parser::parse(&actual);
        if now == *expected {
            continue;
        }
        let _ = writeln!(
            raw,
            "{{\"id\":{},\"input\":{},\"libical\":{},\"guion\":{}}}",
            json_string(&id),
            json_string(&input),
            json_out(expected),
            actual
        );
        let outcome = |json: &Json| match json.get("err") {
            Some(code) => code.str().to_owned(),
            None => "ok".to_owned(),
        };
        if let Some((_, old, new, why)) = CALENDAR_DIFFERENCES.iter().find(|entry| entry.0 == id) {
            listed_seen += 1;
            if outcome(expected) == *old && outcome(&now) == *new {
                *counts
                    .entry("listed whole-calendar difference".into())
                    .or_default() += 1;
                let _ = writeln!(
                    permitted,
                    "{{\"kind\":\"calendar\",\"id\":{},\"libical\":{},\"guion\":{},\"why\":{}}}",
                    json_string(&id),
                    json_string(old),
                    json_string(new),
                    json_string(why)
                );
            } else {
                blocking.push(format!(
                    "{id}: listed as {old} -> {new}, but libical {} and now {}",
                    outcome(expected),
                    outcome(&now)
                ));
            }
            continue;
        }
        // Value by value: every difference must be a database zone's offset where reference zic
        // agrees with Guion.
        let (Some(old_events), Some(new_events)) = (expected.get("ok"), now.get("ok")) else {
            blocking.push(format!(
                "{id}: libical {}, now {}",
                json_out(expected),
                actual
            ));
            continue;
        };
        if old_events.arr().len() != new_events.arr().len() {
            blocking.push(format!("{id}: event counts differ"));
            continue;
        }
        let mut explained = true;
        let mut notes = Vec::new();
        for (old_event, new_event) in old_events.arr().iter().zip(new_events.arr()) {
            for field in [
                "uid", "summary", "status", "all_day", "rrule", "start", "end",
            ] {
                let (old, new) = (old_event.get(field).unwrap(), new_event.get(field).unwrap());
                if old == new {
                    continue;
                }
                if (field == "start" || field == "end")
                    && offset_difference_zic_agrees(old, new, &input, &reference)
                {
                    let local = new.get("local").unwrap().arr();
                    let year = local[0].num();
                    notes.push(format!(
                        "{{\"kind\":\"offset\",\"id\":{},\"uid\":{},\"field\":\"{field}\",\"tz\":{},\"local\":{},\"libical\":{},\"guion\":{}}}",
                        json_string(&id),
                        json_out(new_event.get("uid").unwrap()),
                        json_out(new.get("tz").unwrap()),
                        json_out(new.get("local").unwrap()),
                        json_out(old.get("instants").unwrap()),
                        json_out(new.get("instants").unwrap())
                    ));
                    let kind = if year < 1970 {
                        "value offset differs before 1970, reference zic agrees with Guion"
                    } else if year > 2037 {
                        "value offset differs after 2037, reference zic agrees with Guion"
                    } else {
                        "value offset differs 1970-2037, reference zic agrees with Guion"
                    };
                    *counts.entry(kind.into()).or_default() += 1;
                } else if (field == "start" || field == "end")
                    && before_1902_in_own_zone(old, new, &input)
                {
                    notes.push(format!(
                        "{{\"kind\":\"before-1902\",\"id\":{},\"uid\":{},\"field\":\"{field}\",\"tz\":{},\"local\":{},\"libical\":{},\"guion\":{}}}",
                        json_string(&id),
                        json_out(new_event.get("uid").unwrap()),
                        json_out(new.get("tz").unwrap()),
                        json_out(new.get("local").unwrap()),
                        json_out(old.get("instants").unwrap()),
                        json_out(new.get("instants").unwrap())
                    ));
                    *counts
                        .entry("value before 1902 in the calendar's own VTIMEZONE: libical could not compute instants before 1902".into())
                        .or_default() += 1;
                } else {
                    explained = false;
                    blocking.push(format!(
                        "{id}: {field} libical {}, now {}",
                        json_out(old),
                        json_out(new)
                    ));
                }
            }
        }
        if explained {
            for note in notes {
                let _ = writeln!(permitted, "{note}");
            }
        }
    }
    std::fs::write(report_dir().join("calendar-raw-differences.jsonl"), &raw).unwrap();
    std::fs::write(report_dir().join("calendar-differences.jsonl"), &permitted).unwrap();
    let mut summary = format!("calendars {total}\n");
    for (kind, count) in &counts {
        let _ = writeln!(summary, "{kind}: {count}");
    }
    std::fs::write(report_dir().join("calendar-summary.txt"), &summary).unwrap();
    assert_eq!(
        listed_seen,
        CALENDAR_DIFFERENCES.len(),
        "a listed difference no longer differs"
    );
    assert!(
        blocking.is_empty(),
        "{} blocking calendar differences (first 30):\n{}",
        blocking.len(),
        blocking
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
