//! `cargo xtask tz-data`: fetches the pinned IANA time zone database release (checking each archive
//! against a recorded SHA-256), compiles it with Guion's own reader of the `zic` source format, and
//! writes the tables `crates/tz` compiles in.
//!
//! Sources, pinned to release 2026c (both in the public domain):
//!   - https://data.iana.org/time-zones/releases/tzdata2026c.tar.gz (the rules)
//!   - https://data.iana.org/time-zones/releases/tzcode2026c.tar.gz (reference `zic`, used only by
//!     the verification script to check the tables; never shipped)
//!
//! Usage: `cargo xtask tz-data [fetch|generate|check]` (default `generate`, which fetches first).

pub mod zic;

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The IANA release everything is pinned to.
pub const TZDB_VERSION: &str = "2026c";

pub struct Source {
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    /// Directory (under inputs/) the archive is extracted into.
    pub extract: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        file: "tzdata2026c.tar.gz",
        url: "https://data.iana.org/time-zones/releases/tzdata2026c.tar.gz",
        sha256: "e4a178a4477f3d0ea77cc31828ff72aa38feff8d61aa13e7e99e142e9d902be4",
        extract: "tzdata",
    },
    Source {
        file: "tzcode2026c.tar.gz",
        url: "https://data.iana.org/time-zones/releases/tzcode2026c.tar.gz",
        sha256: "b1cffc3ace4c4c7cd0efba2f7add86ec3d0b79da48bcf03582671fd3c8feace8",
        extract: "tzcode",
    },
];

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("generate");
    let result = match mode {
        "fetch" => fetch(root),
        "generate" => fetch(root).and_then(|()| generate(root, &out_dir(root))),
        "check" => fetch(root).and_then(|()| check(root)),
        "reference" => fetch(root).and_then(|()| reference(root, &reference_path(root))),
        "reference-check" => fetch(root).and_then(|()| reference_check(root)),
        other => Err(format!(
            "unknown mode `{other}`; use fetch, generate or check"
        )),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("tz-data: {error}");
            1
        }
    }
}

pub fn inputs_dir(root: &Path) -> PathBuf {
    root.join("crates/tz/inputs")
}

pub fn out_dir(root: &Path) -> PathBuf {
    root.join("crates/tz/src/generated")
}

/// The source files the reference build compiles by default (tzdata's Makefile: the main data,
/// `factory` and `backward`; `backzone` is not part of it).
pub const SOURCE_FILES: &[&str] = &[
    "africa",
    "antarctica",
    "asia",
    "australasia",
    "europe",
    "northamerica",
    "southamerica",
    "etcetera",
    "factory",
    "backward",
];

/// The last year whose local times Guion resolves.
pub const LAST_YEAR: i64 = 2582;

/// Reads the pinned release.
pub fn read_source(root: &Path) -> Result<zic::Source, String> {
    let mut source = zic::Source::default();
    for file in SOURCE_FILES {
        let path = tzdata_dir(root).join(file);
        let text =
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        source.read(file, &text)?;
    }
    source.associate()?;
    Ok(source)
}

/// One zone as the table stores it.
pub struct ZoneTable {
    pub initial: i64,
    /// (UT seconds, offset), each changing the offset.
    pub transitions: Vec<(i64, i64)>,
    /// The first year the standing rule governs, the standard offset and the two rules.
    pub standing: Option<(i64, i64, Vec<zic::Rule>)>,
}

/// Offset changes only: drops transitions that keep the offset.
fn offset_changes(compiled: &zic::Compiled) -> (i64, Vec<(i64, i64)>) {
    let initial = compiled.types[compiled.default_type].utoff;
    let mut current = initial;
    let mut out = Vec::new();
    for &(at, ty) in &compiled.transitions {
        let offset = compiled.types[ty].utoff;
        if offset != current {
            out.push((at, offset));
            current = offset;
        }
    }
    (initial, out)
}

/// The two transitions a standing rule makes in `year`, as the runtime computes them.
pub fn standing_transitions(stdoff: i64, rules: &[zic::Rule], year: i64) -> [(i64, i64); 2] {
    let local = [
        zic::rpytime(&rules[0].when, year),
        zic::rpytime(&rules[1].when, year),
    ];
    let (first, second) = if local[0] <= local[1] { (0, 1) } else { (1, 0) };
    let at = |rule: &zic::Rule, local: i64, prior_save: i64| {
        let mut offset = if rule.when.todisut { 0 } else { stdoff };
        if !rule.when.todisstd {
            offset += prior_save;
        }
        local - offset
    };
    [
        (
            at(&rules[first], local[first], rules[second].save),
            stdoff + rules[first].save,
        ),
        (
            at(&rules[second], local[second], rules[first].save),
            stdoff + rules[second].save,
        ),
    ]
}

/// Compiles one zone and checks that its explicit transitions and standing rule give exactly the
/// transitions the full computation gives through 2600.
pub fn compile_zone(source: &zic::Source, name: &str) -> Result<ZoneTable, String> {
    let lines = &source.zones[name];
    let horizon = 2600;
    let (full_initial, full) = offset_changes(&zic::outzone(source, lines, horizon));
    let table = match zic::standing(source, lines) {
        Some((first_free, standing)) => {
            let (_, data_max) = zic_year_bounds(source, lines);
            let first_year = first_free.max(data_max + 1);
            let (initial, transitions) =
                offset_changes(&zic::outzone(source, lines, first_year - 1));
            ZoneTable {
                initial,
                transitions,
                standing: (!standing.rules.is_empty()).then_some((
                    first_year,
                    standing.stdoff,
                    standing.rules,
                )),
            }
        }
        None => {
            let (initial, transitions) =
                offset_changes(&zic::outzone(source, lines, LAST_YEAR + 1));
            ZoneTable {
                initial,
                transitions,
                standing: None,
            }
        }
    };
    // Expand the stored form through the horizon and compare.
    let mut expanded = table.transitions.clone();
    let mut current = expanded.last().map(|&(_, o)| o).unwrap_or(table.initial);
    if let Some((first_year, stdoff, rules)) = &table.standing {
        for year in *first_year..horizon {
            for (at, offset) in standing_transitions(*stdoff, rules, year) {
                if let Some(&(last, _)) = expanded.last() {
                    if at <= last {
                        return Err(format!(
                            "{name}: standing rule transition at {at} does not follow {last}"
                        ));
                    }
                }
                if offset != current {
                    expanded.push((at, offset));
                    current = offset;
                }
            }
        }
    }
    let horizon_time = zic::rpytime(
        &zic::RuleTime {
            loyear: horizon - 1,
            hiyear: horizon - 1,
            hiwasnum: true,
            month: 0,
            dycode: zic::DayCode::Dom,
            dayofmonth: 1,
            wday: 0,
            tod: 0,
            todisstd: false,
            todisut: false,
        },
        horizon - 1,
    );
    let cut = |list: &[(i64, i64)]| -> Vec<(i64, i64)> {
        list.iter()
            .copied()
            .filter(|&(at, _)| at < horizon_time)
            .collect()
    };
    if full_initial != table.initial || cut(&full) != cut(&expanded) {
        let a = cut(&full);
        let b = cut(&expanded);
        let first = a
            .iter()
            .zip(b.iter())
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        return Err(format!(
            "{name}: stored form differs from the full computation at transition {first}: {:?} vs {:?}",
            a.get(first),
            b.get(first)
        ));
    }
    Ok(table)
}

fn zic_year_bounds(source: &zic::Source, lines: &[zic::ZoneLine]) -> (i64, i64) {
    let (mut low, mut high) = (1970, 1970);
    for (index, line) in lines.iter().enumerate() {
        if index + 1 < lines.len() {
            let year = line.until.as_ref().unwrap().loyear;
            low = low.min(year);
            high = high.max(year);
        }
        if let Some(rules) = source.rules.get(&line.rule) {
            for rule in rules {
                low = low.min(rule.when.loyear);
                high = high.max(rule.when.loyear);
                if rule.when.hiwasnum {
                    high = high.max(rule.when.hiyear);
                }
            }
        }
    }
    (low, high)
}

fn put_unsigned(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn put_signed(out: &mut Vec<u8>, value: i64) {
    put_unsigned(out, ((value << 1) ^ (value >> 63)) as u64);
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_unsigned(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// Compiles the whole release into the table's bytes.
pub fn build_table(root: &Path) -> Result<Vec<u8>, String> {
    let source = read_source(root)?;
    let zone_names: Vec<&String> = source.zones.keys().collect();
    let mut out = b"GTZ1".to_vec();
    put_text(&mut out, TZDB_VERSION);
    put_unsigned(&mut out, zone_names.len() as u64);
    for name in &zone_names {
        let table = compile_zone(&source, name)?;
        put_signed(&mut out, table.initial);
        put_unsigned(&mut out, table.transitions.len() as u64);
        let mut previous = 0;
        for &(at, offset) in &table.transitions {
            put_signed(&mut out, at - previous);
            put_signed(&mut out, offset);
            previous = at;
        }
        match &table.standing {
            None => put_signed(&mut out, 0),
            Some((first_year, stdoff, rules)) => {
                put_signed(&mut out, *first_year);
                put_signed(&mut out, *stdoff);
                for rule in rules {
                    let w = &rule.when;
                    put_unsigned(&mut out, w.month as u64);
                    put_unsigned(
                        &mut out,
                        match w.dycode {
                            zic::DayCode::Dom => 0,
                            zic::DayCode::DowGeq => 1,
                            zic::DayCode::DowLeq => 2,
                        },
                    );
                    put_unsigned(&mut out, w.dayofmonth as u64);
                    put_unsigned(&mut out, w.wday as u64);
                    put_signed(&mut out, w.tod);
                    put_unsigned(
                        &mut out,
                        if w.todisut {
                            2
                        } else if w.todisstd {
                            1
                        } else {
                            0
                        },
                    );
                    put_signed(&mut out, rule.save);
                }
            }
        }
    }
    // Names: every zone, and every link resolved to the zone it ends at.
    let mut names: Vec<(String, usize)> = Vec::new();
    for (index, name) in zone_names.iter().enumerate() {
        names.push(((*name).clone(), index));
    }
    for link in source.links.keys() {
        let mut target = &source.links[link];
        let mut hops = 0;
        while let Some(next) = source.links.get(target) {
            target = next;
            hops += 1;
            if hops > 8 {
                return Err(format!("link loop at {link}"));
            }
        }
        let index = zone_names
            .iter()
            .position(|zone| *zone == target)
            .ok_or_else(|| format!("link {link} names no zone ({target})"))?;
        if source.zones.contains_key(link) {
            return Err(format!("{link} is both a zone and a link"));
        }
        names.push((link.clone(), index));
    }
    names.sort();
    put_unsigned(&mut out, names.len() as u64);
    for (name, index) in &names {
        put_text(&mut out, name);
        put_unsigned(&mut out, *index as u64);
    }
    Ok(out)
}

/// Writes the table into `out`.
pub fn generate(root: &Path, out: &Path) -> Result<(), String> {
    let table = build_table(root)?;
    let compressed = guion_vm_core::compress::zstd_compress(&table);
    fs::create_dir_all(out).map_err(|error| error.to_string())?;
    fs::write(out.join("zones.bin.zst"), &compressed).map_err(|error| error.to_string())?;
    eprintln!(
        "tz-data: wrote {} bytes ({} before compression)",
        compressed.len(),
        table.len()
    );
    Ok(())
}

/// Checks that the committed table is what the generator writes.
pub fn check(root: &Path) -> Result<(), String> {
    let table = guion_vm_core::compress::zstd_compress(&build_table(root)?);
    let committed =
        fs::read(out_dir(root).join("zones.bin.zst")).map_err(|error| error.to_string())?;
    if committed != table {
        return Err("crates/tz/src/generated/zones.bin.zst is not what the generator writes; run `cargo xtask tz-data`".into());
    }
    eprintln!("tz-data: committed table matches ({} bytes)", table.len());
    Ok(())
}

/// The offsets reference `zic` gives every name, committed so tests can check Guion's tables
/// against it offline.
pub fn reference_path(root: &Path) -> PathBuf {
    root.join("crates/tz/tests/reference/zic-2026c.jsonl.zst")
}

fn run_tool(command: &mut Command, what: &str) -> Result<std::process::Output, String> {
    let output = command
        .output()
        .map_err(|error| format!("{what}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{what} failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(output)
}

/// Builds tzcode's own `zic` and `zdump` from the pinned release under `target/tz-reference`,
/// compiles the source files with that `zic`, and returns the directory of TZif files and the
/// `zdump` binary. Used only for verification; nothing built here ships.
pub fn build_reference(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let base = root.join("target/tz-reference");
    let build = base.join("src");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&build).map_err(|error| error.to_string())?;
    for dir in [tzcode_dir(root), tzdata_dir(root)] {
        for entry in fs::read_dir(&dir).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_file()
            {
                fs::copy(entry.path(), build.join(entry.file_name()))
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    run_tool(
        Command::new("make")
            .current_dir(&build)
            .args(["-s", "zic", "zdump"]),
        "make zic zdump",
    )?;
    let zoneinfo = base.join("zoneinfo");
    let mut zic = Command::new(build.join("zic"));
    zic.current_dir(&build).arg("-d").arg(&zoneinfo);
    for file in SOURCE_FILES {
        zic.arg(file);
    }
    run_tool(&mut zic, "zic")?;
    Ok((zoneinfo, build.join("zdump")))
}

const MONTH_ABBRS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The first second of 1 January of `year`, UT.
pub fn year_start(year: i64) -> i64 {
    days_from_civil(year, 1, 1) * SECS
}
const SECS: i64 = 86_400;

/// Reads `zdump -v` lines: `(UT seconds, offset)` for every line whose UT date parses.
fn parse_zdump(text: &str) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" UT = ") else {
            continue;
        };
        let Some(offset) = right
            .rsplit_once("gmtoff=")
            .and_then(|(_, o)| o.trim().parse::<i64>().ok())
        else {
            continue;
        };
        // left ends with `Www Mmm dd hh:mm:ss yyyy`.
        let parts: Vec<&str> = left.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let n = parts.len();
        let (month, day, clock, year) = (parts[n - 4], parts[n - 3], parts[n - 2], parts[n - 1]);
        let Some(month) = MONTH_ABBRS.iter().position(|m| *m == month) else {
            continue;
        };
        let (Ok(day), Ok(year)) = (day.parse::<i64>(), year.parse::<i64>()) else {
            continue;
        };
        let hms: Vec<i64> = clock.split(':').filter_map(|p| p.parse().ok()).collect();
        if hms.len() != 3 {
            continue;
        }
        let t = days_from_civil(year, month as i64 + 1, day) * SECS
            + hms[0] * 3600
            + hms[1] * 60
            + hms[2];
        out.push((t, offset));
    }
    out.sort();
    out
}

/// One name's offsets per reference `zic`: the offset at the start of year 1 and every change
/// before 2584.
pub struct ReferenceZone {
    pub initial: i64,
    pub changes: Vec<(i64, i64)>,
}

pub fn reference_zones(root: &Path) -> Result<BTreeMap<String, ReferenceZone>, String> {
    let (zoneinfo, zdump) = build_reference(root)?;
    let source = read_source(root)?;
    let mut names: Vec<String> = source.zones.keys().cloned().collect();
    names.extend(source.links.keys().cloned());
    names.sort();
    let low = year_start(1);
    let high = year_start(2584);
    let mut out = BTreeMap::new();
    for name in names {
        let path = zoneinfo.join(&name);
        let output = run_tool(
            Command::new(&zdump).args(["-v", "-c", "1,2584"]).arg(&path),
            &format!("zdump {name}"),
        )?;
        let lines = parse_zdump(&String::from_utf8_lossy(&output.stdout));
        let initial = lines
            .iter()
            .take_while(|(t, _)| *t <= low)
            .last()
            .map(|&(_, o)| o)
            .ok_or_else(|| format!("zdump gave no offset before year 1 for {name}"))?;
        let mut changes = Vec::new();
        let mut current = initial;
        for window in lines.windows(2) {
            let (a, b) = (window[0], window[1]);
            if b.0 == a.0 + 1 && b.1 != a.1 && b.0 > low && b.0 < high {
                if a.1 != current {
                    return Err(format!("{name}: zdump offsets out of sequence at {}", a.0));
                }
                changes.push((b.0, b.1));
                current = b.1;
            }
        }
        out.insert(name, ReferenceZone { initial, changes });
    }
    Ok(out)
}

fn reference_bytes(root: &Path) -> Result<Vec<u8>, String> {
    let zones = reference_zones(root)?;
    let mut text = String::new();
    for (name, zone) in &zones {
        text.push_str(&format!(
            "{{\"zone\":\"{name}\",\"initial\":{},\"changes\":[",
            zone.initial
        ));
        for (index, (t, o)) in zone.changes.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(&format!("[{t},{o}]"));
        }
        text.push_str("]}\n");
    }
    Ok(guion_vm_core::compress::zstd_compress(text.as_bytes()))
}

/// Writes the reference offsets reference `zic` gives every name (years 1 to 2583).
pub fn reference(root: &Path, path: &Path) -> Result<(), String> {
    let bytes = reference_bytes(root)?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
    fs::write(path, &bytes).map_err(|error| error.to_string())?;
    eprintln!("tz-data: wrote {} ({} bytes)", path.display(), bytes.len());
    Ok(())
}

/// Rebuilds the reference from tzcode's `zic` and checks the committed file is what it gives.
pub fn reference_check(root: &Path) -> Result<(), String> {
    let bytes = reference_bytes(root)?;
    let committed = fs::read(reference_path(root)).map_err(|error| error.to_string())?;
    if bytes != committed {
        return Err("crates/tz/tests/reference/zic-2026c.jsonl.zst is not what reference zic gives; run `cargo xtask tz-data reference`".into());
    }
    eprintln!(
        "tz-data: committed reference matches reference zic ({} bytes)",
        bytes.len()
    );
    Ok(())
}

/// The extracted rules of the pinned release.
pub fn tzdata_dir(root: &Path) -> PathBuf {
    inputs_dir(root).join("tzdata")
}

/// The extracted reference code of the pinned release.
pub fn tzcode_dir(root: &Path) -> PathBuf {
    inputs_dir(root).join("tzcode")
}

/// Downloads any missing archive, checks each against its SHA-256 and extracts it.
pub fn fetch(root: &Path) -> Result<(), String> {
    let inputs = inputs_dir(root);
    fs::create_dir_all(&inputs).map_err(|error| error.to_string())?;
    for source in SOURCES {
        let path = inputs.join(source.file);
        if !path.exists() {
            eprintln!("downloading {}", source.url);
            let status = Command::new("curl")
                .args(["-fsSL", "--retry", "3", "-o"])
                .arg(&path)
                .arg(source.url)
                .status()
                .map_err(|error| format!("curl: {error}"))?;
            if !status.success() {
                return Err(format!("could not download {}", source.url));
            }
        }
        let bytes = fs::read(&path).map_err(|error| error.to_string())?;
        let digest = sha256_hex(&bytes);
        if digest != source.sha256 {
            return Err(format!(
                "{} has SHA-256 {digest}, expected {}",
                source.file, source.sha256
            ));
        }
        let target = inputs.join(source.extract);
        let marker = target.join(".extracted");
        if !marker.exists() {
            fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            let status = Command::new("tar")
                .arg("-xzf")
                .arg(&path)
                .arg("-C")
                .arg(&target)
                .status()
                .map_err(|error| format!("tar: {error}"))?;
            if !status.success() {
                return Err(format!("could not extract {}", source.file));
            }
            fs::write(&marker, source.sha256).map_err(|error| error.to_string())?;
        }
    }
    let version = fs::read_to_string(tzdata_dir(root).join("version"))
        .map_err(|error| format!("tzdata version file: {error}"))?;
    if version.trim() != TZDB_VERSION {
        return Err(format!(
            "tzdata archive reports version {}, expected {TZDB_VERSION}",
            version.trim()
        ));
    }
    Ok(())
}
