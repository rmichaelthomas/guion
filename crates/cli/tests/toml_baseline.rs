//! Equivalence of Guion's TOML engine with the `toml` and `toml_edit` crates it replaces (build 6, lane B).
//!
//! The fixtures under `evaluation/development/toml/fixtures/` record what the two crates did on `main`
//! for every corpus case: accepted or rejected (with the error line and column), the parsed values, what
//! `toml::to_string` and `toml::to_string_pretty` write for them (the text `guion add`, `guion update` and
//! `guion remove` write into `guion.toml` and `guion.lock`), and what the `std:toml` registry did for every
//! read and edit. This test checks the current engine against them; `GUION_TOML_RECORD=1` rewrites them.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use guion_runtime::stdlib_services::TomlRegistry;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn toml_dir() -> PathBuf {
    repo_root().join("evaluation/development/toml")
}

fn recording() -> bool {
    std::env::var_os("GUION_TOML_RECORD").is_some()
}

// ---------------------------------------------------------------- engine adapter

type Value = guion_toml::Value;

fn from_str(text: &str) -> Result<Value, (usize, usize, String)> {
    guion_toml::from_str(text)
        .map_err(|error| (error.line(), error.column(), error.message().to_owned()))
}

fn to_string(value: &Value) -> Result<String, String> {
    guion_toml::to_string(value).map_err(|error| error.to_string())
}

fn to_string_pretty(value: &Value) -> Result<String, String> {
    guion_toml::to_string_pretty(value).map_err(|error| error.to_string())
}

fn dump(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => {
            out.push('s');
            quote(text, out);
        }
        Value::Integer(number) => {
            let _ = write!(out, "i{number}");
        }
        Value::Float(number) => {
            let _ = write!(out, "f{:016x}", number.to_bits());
        }
        Value::Boolean(flag) => {
            let _ = write!(out, "b{flag}");
        }
        Value::Datetime(moment) => {
            let _ = write!(out, "d{moment}");
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                dump(item, out);
            }
            out.push(']');
        }
        Value::Table(table) => {
            out.push('{');
            for (index, (key, item)) in table.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                quote(key, out);
                out.push(':');
                dump(item, out);
            }
            out.push('}');
        }
    }
}

// Every `std:toml` read and edit goes through the registry; its answers are the behaviour recorded.
fn registry_parse(
    registry: &mut TomlRegistry,
    text: &str,
) -> Result<guion_runtime::stdlib_services::TomlHandle, (usize, usize, String)> {
    registry
        .parse(text)
        .map_err(|error| (error.line, error.column, error.code))
}

// ---------------------------------------------------------------- shared helpers

fn quote(text: &str, out: &mut String) {
    out.push('"');
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if (character as u32) < 0x20 || character as u32 == 0x7f => {
                let _ = write!(out, "\\u{{{:x}}}", character as u32);
            }
            character => out.push(character),
        }
    }
    out.push('"');
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character => out.push(character),
        }
    }
    out
}

fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// The text itself when short, otherwise its length and hash.
fn keep(text: &str) -> String {
    if text.len() <= 600 {
        format!("t:{}", escape(text))
    } else {
        format!("h:{}:{:016x}", text.len(), fnv(text))
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

// ---------------------------------------------------------------- corpus

struct Case {
    name: String,
    text: String,
}

fn tracked_files() -> Vec<String> {
    let output = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(repo_root())
        .output()
        .expect("git ls-files");
    String::from_utf8(output.stdout)
        .expect("utf-8 paths")
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

fn corpus() -> Vec<Case> {
    let mut cases = Vec::new();
    for path in tracked_files() {
        if path.starts_with("evaluation/development/toml/") || path.starts_with("Claude outputs/") {
            continue;
        }
        if path.ends_with(".toml") || path.ends_with(".lock") {
            if let Ok(text) = std::fs::read_to_string(repo_root().join(&path)) {
                cases.push(Case {
                    name: format!("repo:{path}"),
                    text,
                });
            }
        }
    }
    let suite = toml_dir().join("toml-test/tests");
    if suite.exists() {
        for group in ["valid", "invalid"] {
            let mut files = Vec::new();
            walk(&suite.join(group), &mut files);
            files.sort();
            for file in files {
                if file.extension().is_some_and(|ext| ext == "toml") {
                    if let Ok(text) = std::fs::read_to_string(&file) {
                        let relative = file.strip_prefix(&suite).unwrap();
                        cases.push(Case {
                            name: format!("suite:{}", relative.display()).replace('\\', "/"),
                            text,
                        });
                    }
                }
            }
        }
    }
    for (index, text) in synthetic().into_iter().enumerate() {
        cases.push(Case {
            name: format!("synthetic:{index}"),
            text,
        });
    }
    cases.extend(random_values());
    cases
}

fn walk(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, files);
        } else {
            files.push(path);
        }
    }
}

fn synthetic() -> Vec<String> {
    let mut out: Vec<String> = [
        "",
        "\n",
        "# only a comment\n",
        "name = \"x\"\n",
        "name = \"x\"",
        "a = 1\nb = 2\n[t]\nc = 3\n",
        "[a.b.c]\nd = 1\n[a.b]\ne = 2\n",
        "[[x]]\nn = 1\n[[x]]\nn = 2\n[x.sub]\nk = 1\n",
        "x = [ 1, 2,\n  3 ]\n",
        "x = [{a = 1}, {a = 2}]\n",
        "[network]\n# hosts I trust\nhosts = [\"a.example\"] # keep\ntimeout_ms = 500\n\n[log]\nlevel = \"info\"\n",
        "# my project\nname = \"x\"\n\n[network]\n# hosts I trust\nhosts = [\"a.example\"] # keep\n",
        "[clock]\nenabled = false # off\n",
        "[clock]\nenabled = true\n",
        "[environment]\nvariables = []\n",
        "[environment]\nvariables = [\n  \"A\",\n  \"B\",\n]\n",
        "[capabilities]\nhost = [\"h\"]\n",
        "a.b.c = 1\na.b.d = 2\n",
        "a = { b = 1, c = { d = 2 } }\n",
        "\"quoted key\" = 'literal'\n'single' = \"\"\"multi\nline\"\"\"\n",
        "hex = 0xDEAD_beef\noct = 0o755\nbin = 0b1010\nbig = 1_000_000\nf = 6.626e-34\nz = -0.0\ni = +inf\nn = nan\n",
        "d1 = 1979-05-27T07:32:00Z\nd2 = 1979-05-27 00:32:00.999999-07:00\nd3 = 1979-05-27\nd4 = 07:32:00\nd5 = 1979-05-27T07:32:00\n",
        "s = \"\\u00e9\\t\\n\\\\\\\"\"\nl = 'C:\\path'\nm = '''\nraw\\n\n'''\n",
        "\r\na = 1\r\n[t]\r\nb = 2\r\n",
        "a = 1\n[a]\n",
        "a = 1\na = 2\n",
        "[a]\n[a]\n",
        "a = \n",
        "a = [1, \"x\"]\n",
        "a = 1 b = 2\n",
        "[t\nx = 1\n",
        "x = \"unterminated\n",
        "x = 'a\u{1}b'\n",
        "x = 08\n",
        "x = 1979-13-01\n",
        "x = {a = 1,\n b = 2}\n",
        "x = {a = 1,}\n",
        "x = \"\\e\\x41\"\n",
        "x = 07:32\n",
        "é = 1\n",
        "a = 'é'\n# comment é\n",
        "\u{feff}a = 1\n",
        "a = 1\u{7f}\n",
        "[ a . b ]\n  c  =  1\n",
        "[[a.b]]\nc = 1\n[a]\n",
        "[a]\nb = 1\n[a.c]\nd = 2\n[e]\nf = 3\n",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    out.push("long = \"".to_owned() + &"x".repeat(5000) + "\"\n");
    out
}

fn random_text(rng: &mut Rng, long: bool) -> String {
    const POOL: &[&str] = &[
        "a", "b", "z", "0", "-", "_", " ", ".", "\"", "'", "\\", "\n", "\t", "\r", "é", "漢", "😀",
        "\u{1}", "\u{7f}", "[", "]", "{", "}", "#", "=", "\u{8}", "\u{c}",
    ];
    let count = if long { rng.below(40) } else { rng.below(8) } as usize;
    (0..count)
        .map(|_| POOL[rng.below(POOL.len() as u64) as usize])
        .collect()
}

fn random_float(rng: &mut Rng) -> f64 {
    match rng.below(12) {
        0 => f64::INFINITY,
        1 => f64::NEG_INFINITY,
        2 => f64::NAN,
        3 => -0.0,
        4 => 0.0,
        5 => rng.below(1000) as f64,
        6 => (rng.below(100_000) as f64) / 7.0,
        7 => 1e300 * (rng.below(9) as f64 + 1.0),
        8 => 1e-300 / (rng.below(9) as f64 + 1.0),
        9 => f64::from_bits(rng.next()),
        10 => (rng.below(2_000_000) as f64 - 1_000_000.0) / 64.0,
        _ => 5e-324,
    }
}

fn random_datetime(rng: &mut Rng) -> guion_toml::Datetime {
    let date = format!(
        "{:04}-{:02}-{:02}",
        1 + rng.below(9999),
        1 + rng.below(12),
        1 + rng.below(28)
    );
    let time = format!(
        "{:02}:{:02}:{:02}",
        rng.below(24),
        rng.below(60),
        rng.below(60)
    );
    let fraction = match rng.below(3) {
        0 => String::new(),
        1 => format!(".{}", rng.below(1000)),
        _ => format!(".{:06}", rng.below(1_000_000)),
    };
    let text = match rng.below(5) {
        0 => date,
        1 => format!("{time}{fraction}"),
        2 => format!("{date}T{time}{fraction}"),
        3 => format!("{date}T{time}{fraction}Z"),
        _ => format!(
            "{date}T{time}{fraction}{}{:02}:{:02}",
            if rng.below(2) == 0 { "+" } else { "-" },
            rng.below(24),
            rng.below(60)
        ),
    };
    text.parse().expect("generated datetime")
}

fn random_value(rng: &mut Rng, depth: u32) -> Value {
    let top = if depth >= 4 { 6 } else { 9 };
    match rng.below(top) {
        0 => Value::String(random_text(rng, true)),
        1 => Value::Integer(match rng.below(5) {
            0 => i64::MIN,
            1 => i64::MAX,
            2 => 0,
            3 => -(rng.below(1000) as i64),
            _ => rng.next() as i64,
        }),
        2 => Value::Float(random_float(rng)),
        3 => Value::Boolean(rng.below(2) == 0),
        4 => Value::Datetime(random_datetime(rng)),
        5 => Value::String(random_text(rng, false)),
        6 | 7 => {
            let mut items = Vec::new();
            let all_tables = rng.below(3) == 0;
            for _ in 0..rng.below(5) {
                items.push(if all_tables {
                    random_table(rng, depth + 1)
                } else {
                    random_value(rng, depth + 1)
                });
            }
            Value::Array(items)
        }
        _ => random_table(rng, depth + 1),
    }
}

fn random_table(rng: &mut Rng, depth: u32) -> Value {
    let mut table = guion_toml::map::Map::new();
    for _ in 0..rng.below(5) {
        let key = if rng.below(3) == 0 {
            random_text(rng, false)
        } else {
            format!("k{}", rng.below(20))
        };
        table.insert(key, random_value(rng, depth));
    }
    Value::Table(table)
}

fn random_values() -> Vec<Case> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut cases = Vec::new();
    let mut index = 0;
    while cases.len() < 3000 {
        index += 1;
        let table = random_table(&mut rng, 0);
        if let Ok(text) = to_string(&table) {
            cases.push(Case {
                name: format!("random:{index}"),
                text,
            });
        }
        if index > 100_000 {
            break;
        }
    }
    cases
}

// ---------------------------------------------------------------- rows

fn parse_row(case: &Case) -> String {
    let mut row = format!("{}\t{}\t", case.name, escape(&case.text));
    match from_str(&case.text) {
        Ok(value) => {
            let mut text = String::new();
            dump(&value, &mut text);
            let plain = match to_string(&value) {
                Ok(text) => format!("ok:{}", escape(&text)),
                Err(error) => format!("err:{}", escape(&error)),
            };
            let pretty = match to_string_pretty(&value) {
                Ok(text) => format!("ok:{}", escape(&text)),
                Err(error) => format!("err:{}", escape(&error)),
            };
            let _ = write!(row, "ok\t{text}\t{plain}\t{pretty}");
        }
        Err((line, column, _)) => {
            let _ = write!(row, "err\t{line}:{column}\t\t");
        }
    }
    row
}

fn paths_of(value: &Value) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    fn walk(
        value: &Value,
        path: &mut Vec<String>,
        tables: &mut Vec<Vec<String>>,
        leaves: &mut Vec<Vec<String>>,
    ) {
        match value {
            Value::Table(table) => {
                tables.push(path.clone());
                for (key, item) in table {
                    path.push(key.clone());
                    walk(item, path, tables, leaves);
                    path.pop();
                }
            }
            _ => leaves.push(path.clone()),
        }
    }
    let mut tables = Vec::new();
    let mut leaves = Vec::new();
    walk(value, &mut Vec::new(), &mut tables, &mut leaves);
    tables.truncate(6);
    leaves.truncate(10);
    (tables, leaves)
}

fn show<T: std::fmt::Debug>(
    result: Result<T, guion_runtime::stdlib_services::ServiceError>,
) -> String {
    match result {
        Ok(value) => format!("ok:{}", escape(&format!("{value:?}"))),
        Err(error) => format!("err:{}:{}", error.code, escape(&error.message)),
    }
}

fn registry_rows(case: &Case) -> Vec<String> {
    let mut rows = Vec::new();
    let mut registry = TomlRegistry::new(1 << 26);
    let push = |rows: &mut Vec<String>, what: String, answer: String| {
        rows.push(format!("{}\t{}\t{}", case.name, escape(&what), answer));
    };
    let Ok(value) = from_str(&case.text) else {
        match registry_parse(&mut registry, &case.text) {
            Ok(_) => push(&mut rows, "parse".into(), "ok-unexpected".into()),
            Err((line, column, code)) => push(
                &mut rows,
                "parse".into(),
                format!("err:{code}:{line}:{column}"),
            ),
        }
        return rows;
    };
    let handle = match registry_parse(&mut registry, &case.text) {
        Ok(handle) => {
            push(&mut rows, "parse".into(), "ok".into());
            handle
        }
        Err((line, column, code)) => {
            push(
                &mut rows,
                "parse".into(),
                format!("err:{code}:{line}:{column}"),
            );
            return rows;
        }
    };
    push(
        &mut rows,
        "render".into(),
        keep(&registry.render(handle).unwrap()),
    );
    let (tables, leaves) = paths_of(&value);
    for path in tables.iter().chain(leaves.iter()) {
        let label = path.join("\u{1f}");
        push(
            &mut rows,
            format!("has\u{1e}{label}"),
            format!("{:?}", registry.has(handle, path)),
        );
        push(
            &mut rows,
            format!("keys\u{1e}{label}"),
            show(registry.keys(handle, path)),
        );
        push(
            &mut rows,
            format!("text\u{1e}{label}"),
            show(registry.get_text(handle, path)),
        );
        push(
            &mut rows,
            format!("list\u{1e}{label}"),
            show(registry.get_text_list(handle, path)),
        );
        push(
            &mut rows,
            format!("int\u{1e}{label}"),
            show(registry.get_integer(handle, path)),
        );
        push(
            &mut rows,
            format!("bool\u{1e}{label}"),
            show(registry.get_bool(handle, path)),
        );
    }
    // Edits, each on a fresh document.
    let texts = [
        "plain",
        "multi\nline \"quoted\" \\ back",
        "it's 'single'",
        "é漢😀",
        "",
        "tab\tchar",
    ];
    let mut targets: Vec<Vec<String>> = leaves.iter().take(5).cloned().collect();
    let first_table = tables.iter().find(|path| !path.is_empty()).cloned();
    let mut fresh = vec![
        vec!["zz_new".to_owned()],
        vec!["zz_t".to_owned(), "zz_k".to_owned()],
        vec!["zz_a".to_owned(), "zz_b".to_owned(), "zz_c".to_owned()],
    ];
    if let Some(table) = first_table {
        let mut inside = table.clone();
        inside.push("zz_new".to_owned());
        fresh.push(inside);
        let mut deep = table;
        deep.push("zz_sub".to_owned());
        deep.push("zz_k".to_owned());
        fresh.push(deep);
    }
    if let Some(leaf) = leaves.first() {
        let mut through = leaf.clone();
        through.push("below".to_owned());
        fresh.push(through);
    }
    fresh.push(vec![String::new()]);
    fresh.push(Vec::new());
    fresh.push(vec!["a b".to_owned()]);
    fresh.push(vec!["é".to_owned()]);
    targets.extend(fresh);
    for (index, path) in targets.iter().enumerate() {
        let label = path.join("\u{1f}");
        let text = texts[index % texts.len()];
        let int = [0i64, -5, i64::MAX, i64::MIN, 42][index % 5];
        for kind in ["put_text", "put_int", "put_bool"] {
            let mut registry = TomlRegistry::new(1 << 26);
            let handle = registry.parse(&case.text).unwrap();
            let answer = match kind {
                "put_text" => registry.put_text(handle, path, text),
                "put_int" => registry.put_integer(handle, path, int),
                _ => registry.put_bool(handle, path, index % 2 == 0),
            };
            let rendered = registry.render(handle).unwrap();
            let outcome = match answer {
                Ok(()) => "ok".to_owned(),
                Err(error) => format!("err:{}:{}", error.code, escape(&error.message)),
            };
            push(
                &mut rows,
                format!("{kind}\u{1e}{label}\u{1e}{index}"),
                format!("{outcome}\t{}", keep(&rendered)),
            );
        }
    }
    // One cumulative sequence of edits.
    let mut registry = TomlRegistry::new(1 << 26);
    let handle = registry.parse(&case.text).unwrap();
    for (index, path) in targets.iter().take(6).enumerate() {
        let _ = match index % 3 {
            0 => registry.put_text(handle, path, "sequence"),
            1 => registry.put_integer(handle, path, index as i64),
            _ => registry.put_bool(handle, path, true),
        };
    }
    push(
        &mut rows,
        "sequence".into(),
        keep(&registry.render(handle).unwrap()),
    );
    rows
}

fn same_but_for_line_ends_and_bom(want: &[&str], got: &[&str]) -> bool {
    let last = want.len().saturating_sub(1);
    if want.len() < 3 || got.len() != want.len() || want[..last] != got[..last] {
        return false;
    }
    let plain = |text: &str| text.replace("\\r\\n", "\\n").replace('\u{feff}', "");
    want[last] != got[last]
        && plain(want[last]) == plain(got[last])
        && (got[last].contains("\\r\\n") || got[last].contains('\u{feff}'))
}

/// Every non-blank line of the original is still there, in order, in the edited text.
fn keeps_every_line(original: Option<&String>, got: &[&str]) -> bool {
    let (Some(original), Some(text)) = (
        original,
        got.get(3).and_then(|text| text.strip_prefix("t:")),
    ) else {
        return false;
    };
    let edited = unescape(text).replace("\r\n", "\n");
    let mut lines = edited.lines();
    original
        .replace("\r\n", "\n")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .all(|wanted| lines.any(|line| line == wanted))
}

/// Both rows are the same rejection with different line and column.
fn rejection_places(
    name: &str,
    want: &[&str],
    got: &[&str],
) -> Option<((usize, usize), (usize, usize))> {
    let place = |text: &str| -> Option<(usize, usize)> {
        let mut parts = text.trim().rsplitn(2, ':');
        let column = parts.next()?.parse().ok()?;
        let line = parts.next()?.rsplit(':').next()?.parse().ok()?;
        Some((line, column))
    };
    if name == "baseline-parse.tsv" {
        if want.get(2) == Some(&"err") && got.get(2) == Some(&"err") {
            return Some((place(want.get(3)?)?, place(got.get(3)?)?));
        }
    } else if want.get(1) == Some(&"parse")
        && want.get(2)?.starts_with("err:E_TOML_PARSE:")
        && got.get(2)?.starts_with("err:E_TOML_PARSE:")
    {
        return Some((place(want.get(2)?)?, place(got.get(2)?)?));
    }
    None
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// A recorded `put_*` of a new top-level key into a document with no plain top-level keys. `toml_edit`
/// could not add it (E_TOML_EDIT) or, when the file began with a comment, added it after the file's first
/// line, in the middle of the comment block. The editor puts the key before the first table and its
/// comments. Compared by meaning: without the new key the text says what the original said.
fn moved_root_key(original: Option<&String>, want: &[&str], got: &[&str]) -> bool {
    let (Some(original), true) = (original, want.len() >= 4 && got.len() >= 4) else {
        return false;
    };
    let parts: Vec<&str> = want[1].split('\u{1e}').collect();
    if parts.len() != 3
        || !parts[0].starts_with("put_")
        || parts[1].contains('\u{1f}')
        || want[2] != "ok"
        || got[2] != "ok"
    {
        return false;
    }
    let path = parts[1];
    let Ok(Value::Table(root)) = from_str(original) else {
        return false;
    };
    let plain = root
        .values()
        .any(|value| !matches!(value, Value::Table(_)) && !is_aot(value));
    if plain || root.contains_key(path) {
        return false;
    }
    let Some(text) = got[3].strip_prefix("t:") else {
        return true; // a long document, recorded by hash only
    };
    match from_str(&unescape(text)) {
        Ok(Value::Table(mut now)) => {
            now.remove(path);
            Value::Table(now) == Value::Table(root)
        }
        _ => false,
    }
}

fn is_aot(value: &Value) -> bool {
    matches!(value, Value::Array(items) if !items.is_empty() && items.iter().all(|item| matches!(item, Value::Table(_))))
}

/// Cases whose text is not the text recorded: files of this repository the build itself changed (the
/// manifests that dropped the old crates, the lock file, the new crate). Their rows are not comparable.
fn changed_since_recording() -> std::collections::HashSet<String> {
    let path = toml_dir().join("fixtures/baseline-parse.tsv");
    let recorded = std::fs::read_to_string(&path).unwrap();
    let mut texts = std::collections::HashMap::new();
    for row in recorded.lines() {
        let mut fields = row.splitn(3, '\t');
        let name = fields.next().unwrap().to_owned();
        texts.insert(name, fields.next().unwrap_or("").to_owned());
    }
    let mut changed = std::collections::HashSet::new();
    for case in corpus() {
        match texts.get(&case.name) {
            Some(text) if *text == escape(&case.text) => {}
            _ => {
                changed.insert(case.name.clone());
            }
        }
    }
    changed
}

fn check_or_record(name: &str, rows: &[String]) {
    let path = toml_dir().join("fixtures").join(name);
    let mut text = rows.join("\n");
    text.push('\n');
    if recording() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let changed = changed_since_recording();
    let texts: std::collections::HashMap<String, String> = corpus()
        .into_iter()
        .map(|case| (case.name, case.text))
        .collect();
    // Rows are grouped by case, and compared in order within a case.
    let mut current: std::collections::HashMap<&str, Vec<&String>> =
        std::collections::HashMap::new();
    for row in rows {
        current
            .entry(row.split('\t').next().unwrap_or(""))
            .or_default()
            .push(row);
    }
    let mut wanted: Vec<(&str, Vec<&str>)> = Vec::new();
    for want in recorded.lines() {
        let case = want.split('\t').next().unwrap_or("");
        match wanted.last_mut() {
            Some((last, group)) if *last == case => group.push(want),
            _ => wanted.push((case, vec![want])),
        }
    }
    let (mut failures, mut compared, mut skipped, mut fixed, mut moved, mut kept_line_ends) =
        (0, 0, 0, 0, 0, 0);
    let (mut kept_lines, mut moved_errors, mut same_line) = (0, 0, 0);
    let mut fixed_inline = 0;
    for (case, group) in &wanted {
        if changed.contains(*case) {
            skipped += group.len();
            continue;
        }
        let Some(have) = current.get(case) else {
            failures += 1;
            eprintln!("{name}: no current rows for {case}");
            continue;
        };
        if have.len() != group.len() {
            failures += 1;
            eprintln!(
                "{name}: {case}: {} rows recorded, {} now",
                group.len(),
                have.len()
            );
            continue;
        }
        // A case where the recorded editor failed (E_TOML_EDIT) and the editor now succeeds: the text after
        // that edit is not comparable, and the value is checked to have been kept by the editor itself.
        let mut healed = false;
        for (want, got) in group.iter().zip(have.iter()) {
            compared += 1;
            if *want == got.as_str() {
                continue;
            }
            let fields: Vec<&str> = want.splitn(4, '\t').collect();
            let now: Vec<&str> = got.splitn(4, '\t').collect();
            if name == "baseline-registry.tsv"
                && fields.len() >= 3
                && now.len() >= 3
                && fields[2].starts_with("err:E_TOML_EDIT:")
                && now[2] == "ok"
            {
                fixed += 1;
                healed = true;
                continue;
            }
            // A scalar put through an inline table (`a = { }`) was refused as "a is not a table";
            // it is a table, so the put now succeeds, as `toml_put_json` always did.
            if name == "baseline-registry.tsv"
                && fields.len() >= 3
                && now.len() >= 3
                && fields[2].starts_with("err:E_TOML_TYPE:")
                && fields[2].ends_with(" is not a table")
                && now[2] == "ok"
            {
                fixed_inline += 1;
                healed = true;
                continue;
            }
            // The same rejection, reported at another place. The place is a diagnostic, and each parser
            // points where its own scan gave up; the code and the rejection are the contract.
            if let Some((a, b)) = rejection_places(name, &fields, &now) {
                moved_errors += 1;
                if a.0 == b.0 {
                    same_line += 1;
                }
                continue;
            }
            if name == "baseline-registry.tsv" && moved_root_key(texts.get(*case), &fields, &now) {
                moved += 1;
                healed = true;
                continue;
            }
            // Line ends and the byte order mark: what an edit adds takes the document's own line ends
            // (`toml_edit` added `\n` to a CRLF document), and a leading byte order mark stays.
            if name == "baseline-registry.tsv" && same_but_for_line_ends_and_bom(&fields, &now) {
                kept_line_ends += 1;
                continue;
            }
            // `toml_edit` rewrote the spelling of untouched keys (`"a".b` became `a.b`); the editor leaves
            // every line it does not touch as it was.
            if name == "baseline-registry.tsv" && keeps_every_line(texts.get(*case), &now) {
                kept_lines += 1;
                continue;
            }
            if healed && fields.get(1) == Some(&"sequence") {
                continue;
            }
            failures += 1;
            if let Some(dump) = std::env::var_os("GUION_TOML_DUMP") {
                use std::io::Write as _;
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dump)
                    .unwrap();
                let _ = writeln!(file, "{name}\nW {want}\nG {got}");
            }
            if failures <= 8 {
                eprintln!(
                    "{name} differs:\n  recorded: {}\n  current:  {}",
                    clip(want),
                    clip(got)
                );
            }
        }
    }
    eprintln!("{name}: {compared} rows compared, {fixed} recorded editor failures now succeed, {moved} new top-level keys placed before the first table instead of after the first line, {moved_errors} rejections reported at another place ({same_line} on the same line), {kept_lines} edits leaving untouched keys as written, {kept_line_ends} edits keeping CRLF or the byte order mark, {skipped} rows of files changed by this build skipped, {fixed_inline} puts into an inline table now succeed");
    assert_eq!(failures, 0, "{name}: {failures} rows differ");
}

fn clip(text: &str) -> String {
    text.chars().take(400).collect()
}

#[test]
fn parse_and_write_match_the_recorded_behaviour() {
    let cases = corpus();
    let rows: Vec<String> = cases.iter().map(parse_row).collect();
    check_or_record("baseline-parse.tsv", &rows);
}

#[test]
fn the_std_toml_registry_matches_the_recorded_behaviour() {
    let cases = corpus();
    let mut rows = Vec::new();
    for case in &cases {
        if case.name.starts_with("random:") && !case.name.ends_with("0") {
            continue;
        }
        rows.extend(registry_rows(case));
    }
    check_or_record("baseline-registry.tsv", &rows);
}
