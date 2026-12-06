//! rebar's count lanes (count, count-spans, count-captures), timed best of N on the regex crate.
//! The definitions are rebar's own (vendored); the haystacks come from `fetch-haystacks.sh`.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

pub struct Bench {
    pub name: String,
    pub model: String,
    pub pattern: String,
    pub case_insensitive: bool,
    pub unicode: bool,
    pub haystack: String,
    pub count: u64,
}

/// What one engine must offer for the lanes.
pub trait Engine {
    fn count(&self, haystack: &str) -> u64;
    fn count_spans(&self, haystack: &str) -> u64;
    fn count_captures(&self, haystack: &str) -> u64;
}

pub struct RegexCrate(pub regex::Regex);

impl Engine for RegexCrate {
    fn count(&self, haystack: &str) -> u64 {
        self.0.find_iter(haystack).count() as u64
    }
    fn count_spans(&self, haystack: &str) -> u64 {
        self.0.find_iter(haystack).map(|m| m.len() as u64).sum()
    }
    fn count_captures(&self, haystack: &str) -> u64 {
        let mut count = 0;
        let mut at = 0;
        let mut locs = self.0.capture_locations();
        while let Some(m) = self.0.captures_read_at(&mut locs, haystack, at) {
            for index in 0..locs.len() {
                if locs.get(index).is_some() {
                    count += 1;
                }
            }
            at = if m.end() == m.start() {
                m.end() + 1
            } else {
                m.end()
            };
            if at > haystack.len() {
                break;
            }
        }
        count
    }
}

pub fn build_regex_crate(bench: &Bench) -> Option<RegexCrate> {
    regex::RegexBuilder::new(&bench.pattern)
        .case_insensitive(bench.case_insensitive)
        .unicode(bench.unicode)
        .size_limit(1 << 28)
        .dfa_size_limit(1 << 28)
        .build()
        .ok()
        .map(RegexCrate)
}

fn collect(dir: &Path, base: &Path, files: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, base, files);
        } else if path.extension().is_some_and(|e| e == "toml") {
            files.push(path);
        }
    }
}

fn read_haystack(table: &toml::Value, data: &Path) -> Option<String> {
    let mut text = match table {
        toml::Value::String(s) => s.clone(),
        toml::Value::Table(t) => {
            if let Some(contents) = t.get("contents").and_then(|v| v.as_str()) {
                contents.to_string()
            } else {
                let path = data.join("haystacks").join(t.get("path")?.as_str()?);
                let bytes = std::fs::read(&path).ok()?;
                if t.get("utf8-lossy").and_then(|v| v.as_bool()) == Some(true) {
                    String::from_utf8_lossy(&bytes).into_owned()
                } else {
                    String::from_utf8(bytes).ok()?
                }
            }
        }
        _ => return None,
    };
    if let toml::Value::Table(t) = table {
        if t.get("trim").and_then(|v| v.as_bool()) == Some(true) {
            text = text.trim().to_string();
        }
        let start = t.get("line-start").and_then(|v| v.as_integer());
        let end = t.get("line-end").and_then(|v| v.as_integer());
        if start.is_some() || end.is_some() {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            let s = start.unwrap_or(0) as usize;
            let e = end.map_or(lines.len(), |e| (e as usize).min(lines.len()));
            text = lines[s.min(e)..e].concat();
        }
        if let Some(n) = t.get("repeat").and_then(|v| v.as_integer()) {
            text = text.repeat(n as usize);
        }
        if let Some(p) = t.get("prepend").and_then(|v| v.as_str()) {
            text = format!("{p}{text}");
        }
        if let Some(a) = t.get("append").and_then(|v| v.as_str()) {
            text.push_str(a);
        }
    }
    Some(text)
}

fn read_pattern(value: &toml::Value, defs: &Path) -> Option<String> {
    match value {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Array(a) if a.len() == 1 => a[0].as_str().map(str::to_string),
        toml::Value::Table(t) => {
            let mut patterns: Vec<String> =
                if let Some(path) = t.get("path").and_then(|v| v.as_str()) {
                    let text = std::fs::read_to_string(defs.join("regexes").join(path)).ok()?;
                    match t.get("per-line").and_then(|v| v.as_str()) {
                        Some(_) => text.lines().map(str::to_string).collect(),
                        None => vec![text.trim().to_string()],
                    }
                } else {
                    match t.get("patterns")? {
                        toml::Value::String(s) => vec![s.clone()],
                        toml::Value::Array(a) => a
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect(),
                        _ => return None,
                    }
                };
            if t.get("literal").and_then(|v| v.as_bool()) == Some(true) {
                patterns = patterns.iter().map(|p| regex::escape(p)).collect();
            }
            if patterns.len() != 1
                && t.get("per-line").and_then(|v| v.as_str()) != Some("alternate")
            {
                return None;
            }
            let prepend = t.get("prepend").and_then(|v| v.as_str()).unwrap_or("");
            let append = t.get("append").and_then(|v| v.as_str()).unwrap_or("");
            let joined = patterns.join("|");
            Some(format!("{prepend}{joined}{append}"))
        }
        _ => None,
    }
}

/// Loads every count-style bench whose pattern and haystack are available.
pub fn load(defs: &Path, data: &Path) -> Vec<Bench> {
    let mut files = Vec::new();
    collect(
        &defs.join("definitions"),
        &defs.join("definitions"),
        &mut files,
    );
    let mut benches = Vec::new();
    for file in files {
        let group = file
            .strip_prefix(defs.join("definitions"))
            .unwrap()
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        let doc: toml::Value = std::fs::read_to_string(&file).unwrap().parse().unwrap();
        let Some(list) = doc.get("bench").and_then(|v| v.as_array()) else {
            continue;
        };
        for entry in list {
            let model = entry["model"].as_str().unwrap_or("");
            if !matches!(model, "count" | "count-spans" | "count-captures") {
                continue;
            }
            let Some(pattern) = entry.get("regex").and_then(|v| read_pattern(v, defs)) else {
                continue;
            };
            let Some(haystack) = entry.get("haystack").and_then(|h| read_haystack(h, data)) else {
                continue;
            };
            benches.push(Bench {
                name: format!("{group}/{}", entry["name"].as_str().unwrap()),
                model: model.to_string(),
                pattern,
                case_insensitive: entry
                    .get("case-insensitive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                unicode: entry
                    .get("unicode")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                haystack,
                count: entry["count"].as_integer().unwrap_or(-1) as u64,
            });
        }
    }
    benches
}

pub fn measure(engine: &dyn Engine, bench: &Bench, runs: usize) -> Option<(u64, u64)> {
    let run = |engine: &dyn Engine| match bench.model.as_str() {
        "count" => engine.count(&bench.haystack),
        "count-spans" => engine.count_spans(&bench.haystack),
        _ => engine.count_captures(&bench.haystack),
    };
    // One untimed run first: the lazily built tables of an engine (the first search of either
    // engine builds some) must not decide how many repeats a short lane gets, or the clock's own
    // cost ends up in the figure.
    let result = run(engine);
    let first = Instant::now();
    let again = run(engine);
    let once = first.elapsed();
    assert_eq!(again, result);
    if once.as_secs_f64() > 4.0 {
        return None;
    }
    // Short lanes are repeated so that one timing covers at least 2 ms.
    let iters = ((2_000_000.0 / (once.as_nanos().max(1) as f64)).ceil() as u64).clamp(1, 20_000);
    let mut best = u128::MAX;
    for _ in 0..runs {
        let start = Instant::now();
        for _ in 0..iters {
            let again = run(engine);
            assert_eq!(again, result);
        }
        best = best.min(start.elapsed().as_nanos() / u128::from(iters));
    }
    Some((best as u64, result))
}

pub fn run(defs: &str, data: &str, out: &str, runs: usize) {
    let benches = load(Path::new(defs), Path::new(data));
    let mut json = String::from("{\n  \"engine\": \"regex 1.13.1 (regex-syntax 0.8.11)\",\n");
    let _ = writeln!(json, "  \"runs\": {runs},\n  \"benches\": [");
    let mut first = true;
    let (mut done, mut skipped, mut wrong) = (0, 0, 0);
    for bench in &benches {
        let Some(engine) = build_regex_crate(bench) else {
            skipped += 1;
            continue;
        };
        let Some((ns, count)) = measure(&engine, bench, runs) else {
            skipped += 1;
            continue;
        };
        if bench.count != u64::MAX && bench.count != count {
            wrong += 1;
            eprintln!(
                "count differs from rebar's: {} got {count}, rebar says {}",
                bench.name, bench.count
            );
        }
        if !first {
            json.push_str(",\n");
        }
        first = false;
        let _ = write!(
            json,
            "    {{\"name\": \"{}\", \"model\": \"{}\", \"bytes\": {}, \"count\": {count}, \"ns\": {ns}}}",
            bench.name, bench.model, bench.haystack.len()
        );
        done += 1;
    }
    json.push_str("\n  ]\n}\n");
    std::fs::write(out, json).unwrap();
    eprintln!("speed: {done} lanes timed, {skipped} not run, {wrong} counts differ from rebar's");
}

pub struct Guion(pub guion_regex::Regex);

impl Engine for Guion {
    fn count(&self, haystack: &str) -> u64 {
        let mut it = self.0.find_iter(haystack, guion_regex::Iteration::Rust);
        let mut n = 0;
        while let Ok(Some(_)) = it.next_match() {
            n += 1;
        }
        n
    }
    fn count_spans(&self, haystack: &str) -> u64 {
        let mut it = self.0.find_iter(haystack, guion_regex::Iteration::Rust);
        let mut n = 0;
        while let Ok(Some(m)) = it.next_match() {
            let (s, e) = m.get(0).unwrap();
            n += (e - s) as u64;
        }
        n
    }
    fn count_captures(&self, haystack: &str) -> u64 {
        let mut it = self.0.captures_iter(haystack, guion_regex::Iteration::Rust);
        let mut n = 0;
        while let Ok(Some(c)) = it.next_match() {
            for g in 0..c.len() {
                if c.get(g).is_some() {
                    n += 1;
                }
            }
        }
        n
    }
}

pub fn build_guion(bench: &Bench) -> Option<Guion> {
    let flags = guion_regex::Flags { i: bench.case_insensitive, unicode: bench.unicode, ..Default::default() };
    guion_regex::Regex::with_limit(&bench.pattern, flags, 1 << 28).ok().map(Guion)
}

/// Times guion-regex and the regex crate side by side, in one process, best of `runs`.
pub fn compare(defs: &str, data: &str, out: &str, runs: usize, filter: &str) {
    let benches = load(Path::new(defs), Path::new(data));
    let mut json = String::from("{\n  \"benches\": [\n");
    let mut rows = Vec::new();
    let (mut skipped, mut wrong) = (0, 0);
    for bench in &benches {
        if !filter.is_empty() && !bench.name.contains(filter) {
            continue;
        }
        let Some(theirs) = build_regex_crate(bench) else {
            skipped += 1;
            continue;
        };
        let Some(ours) = build_guion(bench) else {
            eprintln!("guion-regex rejects: {}", bench.name);
            wrong += 1;
            continue;
        };
        let Some((ns_theirs, count_theirs)) = measure(&theirs, bench, runs) else {
            skipped += 1;
            continue;
        };
        let Some((ns_ours, count_ours)) = measure(&ours, bench, runs) else {
            eprintln!("guion-regex too slow: {}", bench.name);
            wrong += 1;
            continue;
        };
        if count_ours != count_theirs {
            eprintln!("COUNT DIFFERS {}: guion {count_ours} regex {count_theirs}", bench.name);
            wrong += 1;
        }
        rows.push((bench.name.clone(), bench.model.clone(), bench.haystack.len(), ns_ours.max(1), ns_theirs.max(1)));
    }
    for (index, (name, model, bytes, ours, theirs)) in rows.iter().enumerate() {
        if index > 0 {
            json.push_str(",\n");
        }
        let _ = write!(json, "    {{\"name\": \"{name}\", \"model\": \"{model}\", \"bytes\": {bytes}, \"guion_ns\": {ours}, \"regex_ns\": {theirs}}}");
    }
    json.push_str("\n  ]\n}\n");
    std::fs::write(out, json).unwrap();
    let mut over = 0;
    let mut sorted: Vec<_> = rows.iter().collect();
    sorted.sort_by(|a, b| (b.3 as f64 / b.4 as f64).partial_cmp(&(a.3 as f64 / a.4 as f64)).unwrap());
    for (name, _, _, ours, theirs) in sorted.iter().take(40) {
        println!("{:6.2}x  {name}  (guion {ours} ns, regex {theirs} ns)", *ours as f64 / *theirs as f64);
    }
    for (_, _, _, ours, theirs) in &rows {
        if *ours as f64 / *theirs as f64 > 1.5 {
            over += 1;
        }
    }
    eprintln!("compare: {} lanes, {over} over 1.5x, {skipped} not run, {wrong} problems", rows.len());
}
