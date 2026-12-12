//! Records what libical 4.0.5 answers through Guion's `resolve_local` and `calendar_parse`, so the
//! replacements can be held to it once libical is gone. Run through `cargo xtask libical-golden`,
//! which supplies the IANA tz source directory, the extracted libical archive and the output
//! directory.
//!
//! Output (`crates/runtime/tests/fixtures/libical-golden/`):
//! - `zones.jsonl.zst`: one JSON line per zone name, see `README.md` for the fields.
//! - `calendars.jsonl.zst`: one JSON line per calendar: its input and `calendar_parse`'s result.
use guion_runtime::stdlib_services::{calendar_parse, resolve_local_time, LocalDateTime};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

unsafe extern "C" {
    fn guion_golden_zone_count() -> usize;
    fn guion_golden_zone_location(index: usize) -> *const std::ffi::c_char;
    fn guion_golden_zone_tzid(location: *const std::ffi::c_char) -> *const std::ffi::c_char;
    fn guion_golden_zone_changes(
        location: *const std::ffi::c_char,
        end_year: i32,
        out: *mut i64,
        capacity: std::ffi::c_long,
    ) -> std::ffi::c_long;
}

const CHANGE_YEARS_SPARSE: [i64; 12] = [
    1, 100, 1000, 1500, 1800, 1850, 1883, 2200, 2300, 2400, 2500, 2582,
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 4 {
        eprintln!(
            "usage: libical_golden <tzdata dir> <libical source dir> <runtime tests dir> <out dir>"
        );
        std::process::exit(2);
    }
    let tzdata = PathBuf::from(&args[0]);
    let libical = PathBuf::from(&args[1]);
    let tests = PathBuf::from(&args[2]);
    let out = PathBuf::from(&args[3]);
    std::fs::create_dir_all(&out).unwrap();
    let zones = capture_zones(&tzdata);
    write_zst(&out.join("zones.jsonl.zst"), &zones);
    let calendars = capture_calendars(&libical, &tests);
    write_zst(&out.join("calendars.jsonl.zst"), &calendars);
}

fn write_zst(path: &Path, text: &str) {
    let compressed = guion_vm_core::compress::zstd_compress(text.as_bytes());
    let check = guion_vm_core::compress::zstd_decompress(&compressed, 1 << 32).unwrap();
    assert_eq!(check, text.as_bytes());
    std::fs::write(path, compressed).unwrap();
    eprintln!(
        "{}: {} bytes, {} compressed",
        path.display(),
        text.len(),
        std::fs::metadata(path).unwrap().len()
    );
}

// ---------------------------------------------------------------- civil time

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn local_fields(naive: i64) -> LocalDateTime {
    let days = naive.div_euclid(86400);
    let secs = naive.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    LocalDateTime {
        year,
        month,
        day,
        hour: secs / 3600,
        minute: secs / 60 % 60,
        second: secs % 60,
        microsecond: 0,
    }
}

fn naive_of(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + s
}

// ---------------------------------------------------------------- zones

struct SplitMix(u64);
impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn seed_of(text: &str) -> u64 {
    // FNV-1a, so seeds do not depend on Rust's hasher.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Result of one `resolve_local` probe: instants relative to the naive local seconds (that is,
/// minus the offset), or the error code.
fn probe(zone: &str, naive: i64) -> String {
    let local = local_fields(naive);
    probe_fields(zone, local, naive)
}

fn probe_fields(zone: &str, local: LocalDateTime, naive: i64) -> String {
    match resolve_local_time(local, zone) {
        Ok(resolution) => {
            let mut text = String::from("[");
            for (index, micros) in resolution.unix_microseconds.iter().enumerate() {
                assert_eq!(micros % 1_000_000, 0);
                if index > 0 {
                    text.push(',');
                }
                let _ = write!(text, "{}", micros / 1_000_000 - naive);
            }
            text.push(']');
            assert_eq!(
                resolution.kind,
                match resolution.unix_microseconds.len() {
                    0 => "gap",
                    1 => "exact",
                    _ => "fold",
                }
            );
            text
        }
        Err(error) => format!("\"{}\"", error.code),
    }
}

fn iana_names(tzdata: &Path) -> (BTreeSet<String>, BTreeSet<String>) {
    let files = [
        "africa",
        "antarctica",
        "asia",
        "australasia",
        "backward",
        "etcetera",
        "europe",
        "northamerica",
        "southamerica",
        "factory",
        "backzone",
    ];
    let mut zones = BTreeSet::new();
    let mut links = BTreeSet::new();
    for file in files {
        let text = std::fs::read_to_string(tzdata.join(file)).unwrap();
        for line in text.lines() {
            let line = line.split('#').next().unwrap();
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields.first() {
                Some(&"Zone") if fields.len() > 1 => {
                    zones.insert(fields[1].to_owned());
                }
                Some(&"Link") if fields.len() > 2 => {
                    links.insert(fields[2].to_owned());
                }
                _ => {}
            }
        }
    }
    (zones, links)
}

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

fn capture_zones(tzdata: &Path) -> String {
    let count = unsafe { guion_golden_zone_count() };
    let mut builtin = Vec::new();
    for index in 0..count {
        let location = unsafe { guion_golden_zone_location(index) };
        if !location.is_null() {
            builtin.push(
                unsafe { CStr::from_ptr(location) }
                    .to_str()
                    .unwrap()
                    .to_owned(),
            );
        }
    }
    eprintln!("libical lists {} built-in zones", builtin.len());
    let (iana_zones, iana_links) = iana_names(tzdata);
    let mut names: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
    for name in &builtin {
        names.entry(name.clone()).or_default().push("libical");
    }
    for name in &iana_zones {
        names.entry(name.clone()).or_default().push("iana-zone");
    }
    for name in &iana_links {
        names.entry(name.clone()).or_default().push("iana-link");
    }
    for name in [
        "UTC",
        "GMT",
        "Etc/UTC",
        "Etc/GMT",
        "Z",
        "utc",
        "",
        "america/los_angeles",
        "America/Los_Angeles ",
        " America/Los_Angeles",
        "America//Los_Angeles",
        "America/Los_Angeles/",
        "../America/Los_Angeles",
        "zones.tab",
        "Not/A_Real_Zone",
        "US/Pacific-New",
        "localtime",
        "posixrules",
        "Factory",
        "EST5EDT",
        "PST8PDT",
    ] {
        names.entry(name.to_owned()).or_default().push("probe");
    }
    // Prefixed TZIDs, as calendars written by other programs carry them.
    for name in &builtin {
        let location = CString::new(name.as_str()).unwrap();
        let tzid = unsafe { guion_golden_zone_tzid(location.as_ptr()) };
        if !tzid.is_null() {
            let tzid = unsafe { CStr::from_ptr(tzid) }.to_str().unwrap().to_owned();
            names.entry(tzid).or_default().push("libical-tzid");
        }
        for prefix in [
            "/freeassociation.sourceforge.net/",
            "/freeassociation.sourceforge.net/Tzfile/",
            "/citadel.org/20190914_1/",
            "/softwarestudio.org/Olson_20011030_5/",
            "/mozilla.org/20050126_1/",
        ] {
            names
                .entry(format!("{prefix}{name}"))
                .or_default()
                .push("prefixed");
        }
    }
    let mut years: Vec<i64> = CHANGE_YEARS_SPARSE.to_vec();
    years.extend(1900..=2100);
    years.sort_unstable();
    let year_set: BTreeSet<i64> = years.iter().copied().collect();
    let mut out = String::new();
    let mut change_buffer = vec![0i64; 3 * 200_000];
    for (done, (name, origins)) in names.iter().enumerate() {
        if done % 500 == 0 {
            eprintln!("zones: {done}/{}", names.len());
        }
        let accepted = probe(name, naive_of(2026, 1, 15, 12, 0, 0));
        let is_accepted = !accepted.starts_with('"');
        let _ = write!(
            out,
            "{{\"zone\":{},\"origin\":[{}],\"accepted\":{}",
            json_string(name),
            origins
                .iter()
                .map(|o| format!("\"{o}\""))
                .collect::<Vec<_>>()
                .join(","),
            is_accepted
        );
        if !is_accepted {
            let _ = writeln!(out, ",\"error\":{accepted}}}");
            continue;
        }
        // The full sweep for libical's own zones and every IANA name it accepts; prefixed and
        // probe spellings that resolve record one sample day so acceptance is pinned cheaply.
        let full = origins
            .iter()
            .any(|o| matches!(*o, "libical" | "iana-zone" | "iana-link" | "probe"));
        let c_name = CString::new(name.as_str()).unwrap_or_else(|_| CString::new("").unwrap());
        let n = unsafe {
            guion_golden_zone_changes(
                c_name.as_ptr(),
                2583,
                change_buffer.as_mut_ptr(),
                (change_buffer.len() / 3) as std::ffi::c_long,
            )
        };
        let mut changes: Vec<(i64, i64, i64)> = Vec::new();
        if n > 0 {
            for index in 0..n as usize {
                let change = (
                    change_buffer[index * 3],
                    change_buffer[index * 3 + 1],
                    change_buffer[index * 3 + 2],
                );
                if changes.last() != Some(&change) {
                    changes.push(change);
                }
            }
        }
        let in_years = |utc: i64| {
            let (y, _, _) = civil_from_days(utc.div_euclid(86400));
            year_set.contains(&y)
        };
        let mut probes: BTreeSet<i64> = BTreeSet::new();
        let mut reported = Vec::new();
        if full {
            for &(utc, prev, off) in &changes {
                if !in_years(utc) {
                    continue;
                }
                reported.push((utc, prev, off));
                for wall in [utc + prev, utc + off] {
                    probes.insert(wall - 1);
                    probes.insert(wall);
                    probes.insert(wall + 1);
                }
                if off != prev {
                    probes.insert(utc + prev.min(off) + (off - prev).abs() / 2);
                }
            }
            let mut rng = SplitMix(seed_of(name));
            for decade in (1800..=2100).step_by(10) {
                let low = naive_of(decade, 1, 1, 0, 0, 0);
                let high = naive_of(decade + 10, 1, 1, 0, 0, 0);
                for _ in 0..20 {
                    probes.insert(low + rng.below((high - low) as u64) as i64);
                }
            }
            probes.insert(naive_of(1, 1, 1, 0, 0, 0));
            probes.insert(naive_of(2582, 12, 31, 23, 59, 59));
            probes.insert(naive_of(1, 1, 1, 0, 0, 0) - 1);
            probes.insert(naive_of(2582, 12, 31, 23, 59, 59) + 1);
        } else {
            probes.insert(naive_of(2026, 1, 15, 12, 0, 0));
            probes.insert(naive_of(2026, 7, 15, 12, 0, 0));
        }
        out.push_str(",\"changes\":[");
        for (index, (utc, prev, off)) in reported.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let _ = write!(out, "[{utc},{prev},{off}]");
        }
        out.push_str("],\"probes\":[");
        let mut last = 0i64;
        for (index, naive) in probes.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let _ = write!(out, "[{},{}]", naive - last, probe(name, *naive));
            last = *naive;
        }
        out.push_str("]}\n");
    }
    // Range checks that do not depend on a zone's rules.
    let mut checks = String::from("{\"zone\":\"America/New_York\",\"origin\":[\"field-checks\"],\"accepted\":true,\"fields\":[");
    let cases: Vec<LocalDateTime> = vec![
        ld(0, 12, 31, 23, 59, 59, 0),
        ld(2583, 1, 1, 0, 0, 0, 0),
        ld(2026, 0, 1, 0, 0, 0, 0),
        ld(2026, 13, 1, 0, 0, 0, 0),
        ld(2026, 2, 29, 0, 0, 0, 0),
        ld(2024, 2, 29, 0, 0, 0, 0),
        ld(2100, 2, 29, 0, 0, 0, 0),
        ld(2000, 2, 29, 0, 0, 0, 0),
        ld(2026, 4, 31, 0, 0, 0, 0),
        ld(2026, 1, 0, 0, 0, 0, 0),
        ld(2026, 1, 1, 24, 0, 0, 0),
        ld(2026, 1, 1, -1, 0, 0, 0),
        ld(2026, 1, 1, 0, 60, 0, 0),
        ld(2026, 1, 1, 0, 0, 60, 0),
        ld(2026, 1, 1, 0, 0, 0, 1_000_000),
        ld(2026, 1, 1, 0, 0, 0, -1),
        ld(2026, 1, 1, 0, 0, 0, 999_999),
        ld(2026, 1, 1, 0, 0, 0, 123_456),
        ld(i64::from(i32::MAX) + 1, 1, 1, 0, 0, 0, 0),
        ld(2026, 1, 1, i64::from(i32::MAX) + 1, 0, 0, 0),
        ld(-5, 1, 1, 0, 0, 0, 0),
    ];
    for (index, case) in cases.into_iter().enumerate() {
        if index > 0 {
            checks.push(',');
        }
        let fields = format!(
            "[{},{},{},{},{},{},{}]",
            case.year, case.month, case.day, case.hour, case.minute, case.second, case.microsecond
        );
        let result = match resolve_local_time(case, "America/New_York") {
            Ok(resolution) => format!(
                "{{\"kind\":\"{}\",\"instants\":[{}]}}",
                resolution.kind,
                resolution
                    .unix_microseconds
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Err(error) => format!("\"{}\"", error.code),
        };
        let _ = write!(checks, "[{fields},{result}]");
    }
    checks.push_str("]}\n");
    out.push_str(&checks);
    out
}

fn ld(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    microsecond: i64,
) -> LocalDateTime {
    LocalDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        microsecond,
    }
}

// ---------------------------------------------------------------- calendars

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

fn digest_of(text: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn capture_calendars(libical: &Path, tests: &Path) -> String {
    let mut out = String::new();
    let mut record = |id: &str, input: &str| {
        let result = calendar_result(input);
        let _ = writeln!(
            out,
            "{{\"id\":{},\"input\":{},\"result\":{}}}",
            json_string(id),
            json_string(input),
            result
        );
    };
    // Every .ics file in the libical archive.
    let mut files = Vec::new();
    collect_ics(libical, libical, &mut files);
    files.sort();
    let mut skipped = 0;
    for relative in &files {
        let bytes = std::fs::read(libical.join(relative)).unwrap();
        match String::from_utf8(bytes) {
            Ok(text) => record(&format!("archive:{relative}"), &text),
            Err(_) => skipped += 1,
        }
    }
    eprintln!(
        "calendars: {} archive files, {skipped} not UTF-8 (Guion text cannot hold them)",
        files.len()
    );
    // Every calendar in the runtime's tests.
    for (id, text) in test_calendars(tests) {
        record(&id, &text);
    }
    // Seeded generated calendars.
    for index in 0..1000u64 {
        let text = generate_calendar(index);
        record(&format!("generated:{index}"), &text);
    }
    // The limits, generated by `limit_calendar` (repeated in the comparison test), recorded by
    // result digest because the calendars are large.
    for kind in [
        "events-100000",
        "events-100001",
        "bytes-16MiB",
        "bytes-16MiB+1",
    ] {
        let text = limit_calendar(kind);
        let result = calendar_result(&text);
        let summary = if result.len() > 4096 {
            format!(
                "{{\"sha256\":\"{}\",\"bytes\":{}}}",
                digest_of(&result),
                result.len()
            )
        } else {
            result
        };
        let _ = writeln!(
            out,
            "{{\"id\":\"limit:{kind}\",\"generate\":\"{kind}\",\"result\":{summary}}}"
        );
    }
    out
}

fn collect_ics(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            collect_ics(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("ics") {
            out.push(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
}

/// Calendars written as Rust string literals or fixture files in `crates/runtime/tests`.
fn test_calendars(tests: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(tests)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut start = 0;
        let mut ordinal = 0;
        while let Some(at) = text[start..].find("\"BEGIN:VCALENDAR") {
            let begin = start + at + 1;
            // The literal ends at the next unescaped quote.
            let bytes = text.as_bytes();
            let mut end = begin;
            while end < bytes.len() && !(bytes[end] == b'"' && bytes[end - 1] != b'\\') {
                end += 1;
            }
            let literal = &text[begin..end];
            start = end;
            if literal.contains('{') {
                // A format! template; the test fills it per zone, recorded below.
                continue;
            }
            found.push((format!("test:{name}:{ordinal}"), unescape_rust(literal)));
            ordinal += 1;
        }
    }
    let fixtures = tests.join("fixtures");
    if let Ok(entries) = std::fs::read_dir(&fixtures) {
        let mut names: Vec<PathBuf> = entries.map(|e| e.unwrap().path()).collect();
        names.sort();
        for path in names {
            if path.extension().and_then(|e| e.to_str()) == Some("ics") {
                let text = std::fs::read_to_string(&path).unwrap();
                found.push((
                    format!(
                        "test-fixture:{}",
                        path.file_name().unwrap().to_string_lossy()
                    ),
                    text,
                ));
            }
        }
    }
    // The per-zone template in stdlib_services.rs.
    for zone in [
        "America/Los_Angeles",
        "Europe/London",
        "Asia/Kolkata",
        "Australia/Lord_Howe",
        "UTC",
        "Pacific/Apia",
    ] {
        found.push((
            format!("test-template:{zone}"),
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{zone}\r\nDTSTART;TZID={zone}:20261101T013000\r\nDTEND;TZID={zone}:20261101T023000\r\nSUMMARY:Zone\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"),
        ));
    }
    found
}

fn unescape_rust(literal: &str) -> String {
    let mut out = String::new();
    let mut chars = literal.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\n') => {
                while matches!(chars.peek(), Some(c) if c.is_whitespace()) {
                    chars.next();
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The large calendars at Guion's limits. Repeated verbatim in the comparison test.
pub fn limit_calendar(kind: &str) -> String {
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

const ZONES: [&str; 12] = [
    "America/Los_Angeles",
    "America/New_York",
    "Europe/London",
    "Europe/Berlin",
    "Asia/Kolkata",
    "Australia/Lord_Howe",
    "Pacific/Apia",
    "America/Sao_Paulo",
    "Africa/Casablanca",
    "Asia/Tokyo",
    "America/St_Johns",
    "Pacific/Chatham",
];

fn pick<'a>(rng: &mut SplitMix, items: &[&'a str]) -> &'a str {
    items[rng.below(items.len() as u64) as usize]
}

/// One of 1,000 seeded calendars covering the features `calendar_parse` reads.
pub fn generate_calendar(index: u64) -> String {
    let mut rng = SplitMix(0x6775_696f_6e00 ^ index.wrapping_mul(0x9E37_79B9));
    // Seven in ten calendars avoid every choice that makes `calendar_parse` refuse the calendar.
    let clean = rng.below(10) < 7;
    let crlf = rng.below(4) != 0;
    let nl = if crlf { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = Vec::new();
    lines.push("BEGIN:VCALENDAR".into());
    lines.push("VERSION:2.0".into());
    lines.push(format!("PRODID:-//Guion//generated {index}//EN"));
    if rng.below(5) == 0 {
        lines.push("X-WR-CALNAME:Generated".into());
    }
    // An embedded VTIMEZONE, sometimes under a name that is also an IANA zone.
    let embedded = match rng.below(4) {
        0 => Some("Custom/Zone".to_owned()),
        1 => Some(pick(&mut rng, &ZONES).to_owned()),
        2 if rng.below(2) == 0 => {
            Some("/freeassociation.sourceforge.net/America/New_York".to_owned())
        }
        _ => None,
    };
    if let Some(tzid) = &embedded {
        let std_off = -(rng.below(12) as i64) * 3600 + if rng.below(5) == 0 { 1800 } else { 0 };
        let dst_off = std_off + 3600;
        let fmt = |off: i64| {
            let sign = if off < 0 { '-' } else { '+' };
            let a = off.abs();
            format!("{sign}{:02}{:02}", a / 3600, a / 60 % 60)
        };
        lines.push("BEGIN:VTIMEZONE".into());
        lines.push(format!("TZID:{tzid}"));
        let style = rng.below(4);
        lines.push("BEGIN:STANDARD".into());
        lines.push(format!("DTSTART:{}1101T020000", 1970 + rng.below(50)));
        lines.push(format!("TZOFFSETFROM:{}", fmt(dst_off)));
        lines.push(format!("TZOFFSETTO:{}", fmt(std_off)));
        if style != 3 {
            lines.push(match style {
                0 => "RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU".into(),
                1 => "RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10".into(),
                _ => format!(
                    "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU;UNTIL={}1030T010000Z",
                    2000 + rng.below(40)
                ),
            });
        }
        lines.push("TZNAME:STD".into());
        lines.push("END:STANDARD".into());
        if style != 3 {
            lines.push("BEGIN:DAYLIGHT".into());
            lines.push(format!("DTSTART:{}0308T020000", 1970 + rng.below(50)));
            lines.push(format!("TZOFFSETFROM:{}", fmt(std_off)));
            lines.push(format!("TZOFFSETTO:{}", fmt(dst_off)));
            lines.push(match style {
                0 => "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU".into(),
                1 => "RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=8,9,10,11,12,13,14;BYDAY=SU".into(),
                _ => "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU;COUNT=30".into(),
            });
            if rng.below(3) == 0 {
                lines.push(format!("RDATE:{}0401T020000", 1960 + rng.below(9)));
            }
            lines.push("TZNAME:DST".into());
            lines.push("END:DAYLIGHT".into());
        }
        lines.push("END:VTIMEZONE".into());
    }
    if rng.below(6) == 0 {
        lines.push("BEGIN:VTODO".into());
        lines.push("UID:todo".into());
        lines.push("DTSTART:20260101T000000Z".into());
        lines.push("END:VTODO".into());
    }
    let events = 1 + rng.below(4);
    for event in 0..events {
        lines.push("BEGIN:VEVENT".into());
        if clean || rng.below(30) != 0 {
            lines.push(format!("UID:gen-{index}-{event}"));
        } else if rng.below(2) == 0 {
            lines.push("UID:".into());
        }
        if rng.below(4) == 0 {
            lines.push("DTSTAMP:20260101T000000Z".into());
        }
        let year = match rng.below(10) {
            0 => 1800 + rng.below(170),
            1 => 2040 + rng.below(500),
            _ => 2000 + rng.below(40),
        };
        let month = 1 + rng.below(12);
        let day_span = if rng.below(20) == 0 { 31 } else { 28 };
        let day = 1 + rng.below(day_span);
        let hour = rng.below(24);
        let minute = [0, 15, 30, 45][rng.below(4) as usize];
        let kind = match rng.below(10) {
            2 | 4 | 5 if clean => 6,
            other => other,
        };
        let zone_param = |rng: &mut SplitMix| -> String {
            match rng.below(6) {
                0 if embedded.is_some() => format!(";TZID={}", embedded.as_ref().unwrap()),
                1 => format!(";TZID=\"{}\"", pick(rng, &ZONES)),
                2 if !clean => ";TZID=Nowhere/Unknown".into(),
                3 => format!(
                    ";TZID=/freeassociation.sourceforge.net/{}",
                    pick(rng, &ZONES)
                ),
                _ => format!(";TZID={}", pick(rng, &ZONES)),
            }
        };
        let (start, end) = match kind {
            0 => {
                // All day.
                let s = format!("DTSTART;VALUE=DATE:{year:04}{month:02}{day:02}");
                let e = match rng.below(4) {
                    0 => None,
                    1 | 2 if clean => None,
                    1 => Some(format!(
                        "DTEND;VALUE=DATE:{year:04}{month:02}{:02}",
                        day.saturating_sub(1).max(1)
                    )),
                    2 => Some(format!("DTEND:{year:04}{month:02}{day:02}T100000Z")),
                    _ => Some(format!(
                        "DTEND;VALUE=DATE:{year:04}{month:02}{:02}",
                        (day + 1).min(28)
                    )),
                };
                (s, e)
            }
            1 => {
                // UTC.
                let s = format!("DTSTART:{year:04}{month:02}{day:02}T{hour:02}{minute:02}00Z");
                let e = if !clean && rng.below(3) == 0 {
                    Some(format!(
                        "DTEND:{year:04}{month:02}{day:02}T{:02}{minute:02}00Z",
                        hour.saturating_sub(1)
                    ))
                } else {
                    Some(format!(
                        "DTEND:{year:04}{month:02}{day:02}T{:02}{minute:02}00Z",
                        (hour + 1).min(23)
                    ))
                };
                (s, e)
            }
            2 => {
                // Floating.
                (
                    format!("DTSTART:{year:04}{month:02}{day:02}T{hour:02}{minute:02}00"),
                    None,
                )
            }
            3 => {
                // Gap and fold hours in named zones.
                let zone = pick(
                    &mut rng,
                    &["America/Los_Angeles", "America/New_York", "Europe/London"],
                );
                let (m, d, h) = match (zone, rng.below(2)) {
                    ("Europe/London", 0) => (3, 29, 1),
                    ("Europe/London", _) => (10, 25, 1),
                    (_, 0) => (3, 8, 2),
                    _ => (11, 1, 1),
                };
                (
                    format!("DTSTART;TZID={zone}:2026{m:02}{d:02}T{h:02}3000"),
                    Some(format!(
                        "DTEND;TZID={zone}:2026{m:02}{d:02}T{:02}3000",
                        h + 1
                    )),
                )
            }
            4 => {
                // Malformed values.
                let s = match rng.below(5) {
                    0 => format!("DTSTART:{year:04}0230T100000Z"),
                    1 => "DTSTART:not-a-date".into(),
                    2 => format!("DTSTART:{year:04}{month:02}{day:02}T250000Z"),
                    3 => format!("DTSTART;VALUE=DATE:{year:04}1332"),
                    _ => format!("DTSTART:{year:04}{month:02}{day:02}T{hour:02}{minute:02}"),
                };
                (s, None)
            }
            5 => {
                // Missing DTSTART.
                (
                    String::new(),
                    Some(format!("DTEND:{year:04}{month:02}{day:02}T100000Z")),
                )
            }
            _ => {
                let p = zone_param(&mut rng);
                let s = format!("DTSTART{p}:{year:04}{month:02}{day:02}T{hour:02}{minute:02}00");
                let e = match rng.below(5) {
                    0 => None,
                    1 | 3 if clean => None,
                    1 => Some(format!(
                        "DTEND{p}:{year:04}{month:02}{day:02}T{:02}{minute:02}00",
                        hour.saturating_sub(2)
                    )),
                    2 => Some(format!(
                        "DTEND:{year:04}{month:02}{day:02}T{hour:02}{minute:02}00Z"
                    )),
                    3 => Some(format!("DTEND;VALUE=DATE:{year:04}{month:02}{day:02}")),
                    _ => Some(format!(
                        "DTEND{p}:{year:04}{month:02}{day:02}T{:02}{minute:02}00",
                        (hour + 1).min(23)
                    )),
                };
                (s, e)
            }
        };
        if !start.is_empty() {
            lines.push(start);
        }
        if let Some(end) = end {
            lines.push(end);
        }
        match rng.below(6) {
            0 => {}
            1 => lines.push("SUMMARY:Plain summary".into()),
            2 => lines.push("SUMMARY:Escaped\\, comma\\; semi\\\\ slash\\nnewline\\Nupper".into()),
            3 => lines.push(format!(
                "SUMMARY:{}",
                "Long summary text that will be folded across lines ".repeat(3)
            )),
            4 => lines.push("SUMMARY;LANGUAGE=en:Caf\u{e9} \u{1F600} unicode".into()),
            _ => lines.push("SUMMARY:".into()),
        }
        match rng.below(7) {
            0 => lines.push("STATUS:CANCELLED".into()),
            1 => lines.push("STATUS:TENTATIVE".into()),
            2 => lines.push("STATUS:CONFIRMED".into()),
            3 => lines.push("STATUS:NEEDS-ACTION".into()),
            4 => lines.push("STATUS:bogus".into()),
            _ => {}
        }
        match rng.below(9) {
            0 => lines.push("RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR".into()),
            1 => lines.push("RRULE:BYDAY=MO;FREQ=WEEKLY;INTERVAL=2".into()),
            2 => lines.push("RRULE:FREQ=MONTHLY;COUNT=10;BYMONTHDAY=-1".into()),
            3 => lines.push("RRULE:UNTIL=20271231T235959Z;FREQ=DAILY;WKST=SU".into()),
            4 => lines.push("RRULE:FREQ=YEARLY;BYMONTH=1,7;BYDAY=1MO,-1FR;BYSETPOS=1".into()),
            5 => lines.push(
                "RRULE:INTERVAL=3;FREQ=HOURLY;BYHOUR=9,17;BYMINUTE=0,30;UNTIL=20270101".into(),
            ),
            6 => lines.push(
                "RRULE:FREQ=MINUTELY;BYSECOND=0,30;COUNT=5;BYYEARDAY=1,-1;BYWEEKNO=20".into(),
            ),
            _ => {}
        }
        if rng.below(4) == 0 {
            lines.push("X-UNKNOWN-PROP;X-PARAM=\"quoted;value\":anything goes".into());
        }
        if rng.below(5) == 0 {
            lines.push("DESCRIPTION:Line one\\nLine two".into());
        }
        if rng.below(6) == 0 {
            lines.push("BEGIN:VALARM".into());
            lines.push("ACTION:DISPLAY".into());
            lines.push("TRIGGER:-PT15M".into());
            lines.push("END:VALARM".into());
        }
        if rng.below(8) == 0 {
            lines.push("BEGIN:X-CUSTOM".into());
            lines.push("X-FIELD:value".into());
            lines.push("END:X-CUSTOM".into());
        }
        lines.push("END:VEVENT".into());
    }
    if !clean && rng.below(20) == 0 {
        lines.push("GARBAGE LINE WITHOUT COLON".into());
    }
    if clean || rng.below(25) != 0 {
        lines.push("END:VCALENDAR".into());
    }
    let mut text = String::new();
    if rng.below(12) == 0 {
        text.push('\u{FEFF}');
    }
    let fold = rng.below(3) == 0;
    for line in lines {
        if fold && line.len() > 75 {
            let mut rest = line.as_str();
            let mut first = true;
            while !rest.is_empty() {
                let mut take = rest.len().min(if first { 75 } else { 74 });
                while !rest.is_char_boundary(take) {
                    take -= 1;
                }
                if !first {
                    text.push(' ');
                }
                text.push_str(&rest[..take]);
                text.push_str(nl);
                rest = &rest[take..];
                first = false;
            }
        } else {
            text.push_str(&line);
            text.push_str(nl);
        }
    }
    text
}
