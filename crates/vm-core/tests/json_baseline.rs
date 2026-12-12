//! Corpus equivalence for the JSON engine (build 5, lane A).
//!
//! The fixtures under `evaluation/development/json/fixtures/` record, for every corpus case, what
//! the JSON implementation did: accept or reject, the error line, column and message, the compact
//! and pretty output, the number conversions and the top-level key order. The fixtures were first
//! recorded from `serde_json` on `main`; this test checks the current engine against them.
//!
//! `GUION_JSON_RECORD=1` rewrites the fixtures instead of checking them.

use guion_json as j;
use guion_vm_core::json_decode::{parse_unique_shared_json, JsonDecodeError};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json_dir() -> PathBuf {
    repo_root().join("evaluation/development/json")
}

fn recording() -> bool {
    std::env::var_os("GUION_JSON_RECORD").is_some()
}

// ---------------------------------------------------------------- engine adapter

type Value = j::Value;

fn from_slice(bytes: &[u8]) -> Result<Value, (usize, usize, String)> {
    j::from_slice::<Value>(bytes).map_err(|error| (error.line(), error.column(), error.to_string()))
}

fn from_str(text: &str) -> Result<Value, (usize, usize, String)> {
    j::from_str::<Value>(text).map_err(|error| (error.line(), error.column(), error.to_string()))
}

fn compact(value: &Value) -> String {
    j::to_string(value).expect("compact output")
}

fn pretty(value: &Value, width: usize) -> String {
    j::to_string_with(value, j::Format::pretty(width)).expect("pretty output")
}

fn number_from_f64(float: f64) -> Option<String> {
    j::Number::from_f64(float).map(|number| number.to_string())
}

// ---------------------------------------------------------------- hashing and rendering

fn fnv(text: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}:{}", text.len())
}

fn tsv_safe(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn render_parse(result: &Result<Value, (usize, usize, String)>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err((line, column, message)) => format!("E{line}:{column}:{}", tsv_safe(message)),
    }
}

fn render_unique(text: &str) -> (String, Option<guion_model::SharedJson>) {
    // The recorded engine panics on a few malformed inputs (a lone quote after a `$` or a
    // backslash); the result is recorded as `PANIC`.
    let outcome = std::panic::catch_unwind(|| parse_unique_shared_json(text));
    let Ok(outcome) = outcome else {
        return ("PANIC".to_owned(), None);
    };
    match outcome {
        Ok(value) => ("ok".to_owned(), Some(value)),
        Err(JsonDecodeError::DuplicateKey { key, line, column }) => {
            (format!("D{line}:{column}:{}", tsv_safe(&key)), None)
        }
        Err(JsonDecodeError::Parse(error)) => (
            format!(
                "E{}:{}:{}",
                error.line(),
                error.column(),
                tsv_safe(&error.to_string())
            ),
            None,
        ),
    }
}

fn numbers_digest(value: &Value, out: &mut String) {
    match value {
        Value::Number(number) => {
            let _ = write!(
                out,
                "{}|{:?}|{:?}|{:?}|{}{}{};",
                number,
                number.as_i64(),
                number.as_u64(),
                number.as_f64().map(f64::to_bits),
                u8::from(number.is_i64()),
                u8::from(number.is_u64()),
                u8::from(number.is_f64()),
            );
        }
        Value::Array(items) => {
            for item in items {
                numbers_digest(item, out);
            }
        }
        Value::Object(members) => {
            for (key, item) in members {
                out.push_str(key);
                out.push('=');
                numbers_digest(item, out);
            }
        }
        _ => {}
    }
}

/// One full observation: both parse entry points, the language's duplicate-key parse, and every
/// output derived from the parsed value.
fn observe_full(bytes: &[u8], reserved_token: bool) -> String {
    let mut fields: Vec<String> = Vec::new();
    // `serde_json` reads an object whose only key is its private number token as a number. The
    // language never exposes that, so the generic parse columns leave such inputs out.
    let skip_generic = reserved_token;
    let by_slice = from_slice(bytes);
    fields.push(if skip_generic {
        "-".into()
    } else {
        render_parse(&by_slice)
    });
    let text = std::str::from_utf8(bytes).ok();
    fields.push(match text {
        Some(text) if !skip_generic => render_parse(&from_str(text)),
        _ => "-".into(),
    });
    let unique = text.map(render_unique);
    fields.push(
        unique
            .as_ref()
            .map_or_else(|| "-".to_owned(), |(rendered, _)| rendered.clone()),
    );
    if let (Ok(value), false) = (&by_slice, skip_generic) {
        fields.push(fnv(compact(value).as_bytes()));
        fields.push(fnv(pretty(value, 2).as_bytes()));
        fields.push(fnv(pretty(value, 4).as_bytes()));
        let mut digest = String::new();
        numbers_digest(value, &mut digest);
        fields.push(fnv(digest.as_bytes()));
    } else {
        fields.extend(["-".into(), "-".into(), "-".into(), "-".into()]);
    }
    match (&unique, text) {
        (Some((_, Some(shared))), Some(text)) => {
            let encoded = j::to_string(shared).expect("shared output");
            fields.push(fnv(encoded.as_bytes()));
            fields.push(fnv(j::top_level_keys_in_order(text)
                .join("\u{1}")
                .as_bytes()));
        }
        _ => fields.extend(["-".into(), "-".into()]),
    }
    fields.join("\t")
}

/// A shorter observation for mutations and truncations.
fn observe_short(bytes: &[u8], reserved_token: bool) -> String {
    let mut fields: Vec<String> = Vec::new();
    let by_slice = from_slice(bytes);
    fields.push(if reserved_token {
        "-".into()
    } else {
        render_parse(&by_slice)
    });
    let text = std::str::from_utf8(bytes).ok();
    fields.push(match text {
        Some(text) if !reserved_token => render_parse(&from_str(text)),
        _ => "-".into(),
    });
    fields.push(
        text.map(render_unique)
            .map_or_else(|| "-".to_owned(), |(rendered, _)| rendered),
    );
    match (&by_slice, reserved_token) {
        (Ok(value), false) => fields.push(fnv(compact(value).as_bytes())),
        _ => fields.push("-".into()),
    }
    fields.join("\t")
}

fn has_reserved_token(bytes: &[u8]) -> bool {
    bytes.windows(10).any(|window| window == b"serde_json")
}

/// JSON Lines: every non-empty line parses on its own.
fn observe_jsonl(bytes: &[u8]) -> String {
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut digest = String::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.iter().all(|byte| matches!(byte, b' ' | b'\r' | b'\t')) {
            continue;
        }
        if has_reserved_token(line) {
            continue;
        }
        match from_slice(line) {
            Ok(value) => {
                ok += 1;
                digest.push_str(&compact(&value));
                digest.push('\n');
            }
            Err((line_no, column, message)) => {
                failed += 1;
                let _ = writeln!(digest, "E{line_no}:{column}:{message}");
            }
        }
    }
    format!("jsonl\t{ok}\t{failed}\t{}", fnv(digest.as_bytes()))
}

// ---------------------------------------------------------------- deterministic generator

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn sized(&mut self, percent: usize, big: usize, small: usize) -> usize {
        let bound = if self.chance(percent) { big } else { small };
        self.below(bound)
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn gen_ws(rng: &mut Rng, out: &mut String) {
    if rng.chance(70) {
        return;
    }
    for _ in 0..=rng.below(3) {
        out.push(*rng.pick(&[' ', ' ', '\n', '\t', '\r']));
    }
}

fn gen_number(rng: &mut Rng, out: &mut String) {
    const POOL: &[&str] = &[
        "0",
        "-0",
        "0.0",
        "-0.0",
        "0e0",
        "-0e-0",
        "1",
        "-1",
        "1E400",
        "1e400",
        "-1e400",
        "1e-400",
        "1E-400",
        "4.9e-324",
        "2.2250738585072014e-308",
        "1.7976931348623157e308",
        "1.7976931348623159e308",
        "9007199254740993",
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "18446744073709551615",
        "18446744073709551616",
        "123456789012345678901234567890",
        "0.1",
        "0.30000000000000004",
        "1e5",
        "1E5",
        "1e+5",
        "1e-5",
        "1.5E+10",
        "123e-2",
        "100000000000000000000000000000000000000000000000000000000000000000000000",
        "0.000000000000000000000000000000000000000000000000000000000001",
        "1e99999999999999999999",
        "-1e-99999999999999999999",
    ];
    if rng.chance(30) {
        out.push_str(rng.pick(POOL));
        return;
    }
    if rng.chance(50) {
        out.push('-');
    }
    let int_digits = 1 + rng.sized(15, 40, 8);
    out.push(char::from(b'1' + rng.below(9) as u8));
    for _ in 1..int_digits {
        out.push(char::from(b'0' + rng.below(10) as u8));
    }
    if rng.chance(50) {
        out.push('.');
        for _ in 0..=rng.sized(15, 40, 10) {
            out.push(char::from(b'0' + rng.below(10) as u8));
        }
    }
    if rng.chance(25) {
        out.push(*rng.pick(&['e', 'E']));
        match rng.below(3) {
            0 => out.push('+'),
            1 => out.push('-'),
            _ => {}
        }
        for _ in 0..=rng.sized(10, 25, 3) {
            out.push(char::from(b'0' + rng.below(10) as u8));
        }
    }
}

fn gen_string_body(rng: &mut Rng, out: &mut String) {
    const ESCAPES: &[&str] = &[
        "\\\"",
        "\\\\",
        "\\/",
        "\\b",
        "\\f",
        "\\n",
        "\\r",
        "\\t",
        "\\u0000",
        "\\u001f",
        "\\u001F",
        "\\u007f",
        "\\u0080",
        "\\u00e9",
        "\\u00E9",
        "\\u2028",
        "\\u2029",
        "\\ud83d\\ude00",
        "\\uD83D\\uDE00",
        "\\uffff",
        "\\ufeff",
    ];
    const BAD_ESCAPES: &[&str] = &[
        "\\ud800",
        "\\udc00",
        "\\ud83d x",
        "\\ud83d\\u0041",
        "\\ud83d\\ud83d\\ude00",
        "\\udbff\\udfff",
        "\\x41",
        "\\u12",
        "\\u12G4",
        "\\",
        "\\ud800\\n",
        "\\ud800\\",
    ];
    const RAW: &[&str] = &[
        "a",
        "Z",
        " ",
        "é",
        "日本",
        "😀",
        "\u{7f}",
        "\u{2028}",
        "\u{feff}",
        "\u{10ffff}",
        "/",
        "$",
        "{",
        "}",
        "[",
        "]",
        ",",
        ":",
    ];
    let length = if rng.chance(5) {
        rng.below(3000)
    } else {
        rng.below(12)
    };
    for _ in 0..length {
        match rng.below(100) {
            0..=44 => out.push_str(rng.pick(RAW)),
            45..=84 => out.push_str(rng.pick(ESCAPES)),
            85..=92 => out.push_str(rng.pick(BAD_ESCAPES)),
            93..=95 => out.push(char::from(rng.below(0x20) as u8)),
            _ => out.push(char::from(b'a' + rng.below(26) as u8)),
        }
    }
}

fn gen_value(rng: &mut Rng, depth: usize, out: &mut String) {
    gen_ws(rng, out);
    let scalar_only = depth >= 6 && !rng.chance(5);
    match if scalar_only {
        rng.below(5)
    } else {
        rng.below(8)
    } {
        0 => out.push_str("null"),
        1 => out.push_str(if rng.chance(50) { "true" } else { "false" }),
        2 | 3 => gen_number(rng, out),
        4 => {
            out.push('"');
            gen_string_body(rng, out);
            out.push('"');
        }
        5 | 6 => {
            out.push('[');
            let count = if rng.chance(10) {
                rng.below(40)
            } else {
                rng.below(5)
            };
            for index in 0..count {
                if index > 0 {
                    gen_ws(rng, out);
                    out.push(',');
                }
                gen_value(rng, depth + 1, out);
            }
            gen_ws(rng, out);
            out.push(']');
        }
        _ => {
            out.push('{');
            let count = if rng.chance(10) {
                rng.below(30)
            } else {
                rng.below(5)
            };
            let mut previous: Option<String> = None;
            for index in 0..count {
                if index > 0 {
                    gen_ws(rng, out);
                    out.push(',');
                }
                gen_ws(rng, out);
                let mut key = String::new();
                if rng.chance(8) {
                    if let Some(previous) = &previous {
                        key = previous.clone();
                    }
                }
                if key.is_empty() {
                    gen_string_body(rng, &mut key);
                }
                out.push('"');
                out.push_str(&key);
                out.push('"');
                previous = Some(key);
                gen_ws(rng, out);
                out.push(':');
                gen_value(rng, depth + 1, out);
            }
            gen_ws(rng, out);
            out.push('}');
        }
    }
    gen_ws(rng, out);
}

fn random_document(rng: &mut Rng, index: usize) -> Vec<u8> {
    let mut text = String::new();
    match index % 50 {
        // Deep nesting around the recursion limit.
        0 => {
            let depth = 120 + rng.below(16);
            let object = rng.chance(40);
            for _ in 0..depth {
                text.push_str(if object { "{\"k\":" } else { "[" });
            }
            text.push('1');
            for _ in 0..depth {
                text.push_str(if object { "}" } else { "]" });
            }
        }
        1 => {
            // Very long string.
            text.push('"');
            for _ in 0..(20_000 + rng.below(30_000)) {
                text.push(*rng.pick(&['a', 'é', '日', '\u{1f600}']));
            }
            text.push('"');
        }
        _ => gen_value(rng, 0, &mut text),
    }
    let mut bytes = text.into_bytes();
    if rng.chance(8) && !bytes.is_empty() {
        let at = rng.below(bytes.len());
        match rng.below(3) {
            0 => {
                bytes.remove(at);
            }
            1 => bytes[at] = *rng.pick(b"{}[],:\"\\0e.-+tfn x"),
            _ => bytes.truncate(at),
        }
    }
    bytes
}

fn mutate(rng: &mut Rng, base: &[u8]) -> Vec<u8> {
    const SIGNIFICANT: &[u8] = b"{}[],:\"\\0123456789eE+-.tfnrulasx \n\t\x00\x1f\x7f";
    let mut bytes = base.to_vec();
    for _ in 0..=rng.below(3) {
        if bytes.is_empty() {
            bytes.push(*rng.pick(SIGNIFICANT));
            continue;
        }
        let at = rng.below(bytes.len());
        match rng.below(7) {
            0 => bytes[at] = rng.next() as u8,
            1 => bytes[at] = *rng.pick(SIGNIFICANT),
            2 => {
                let end = (at + 1 + rng.below(8)).min(bytes.len());
                bytes.drain(at..end);
            }
            3 => {
                for _ in 0..=rng.below(8) {
                    bytes.insert(at, *rng.pick(SIGNIFICANT));
                }
            }
            4 => {
                let end = (at + 1 + rng.below(16)).min(bytes.len());
                let copy = bytes[at..end].to_vec();
                bytes.splice(at..at, copy);
            }
            5 => bytes.truncate(at),
            _ => {
                bytes.insert(at, 0xc3);
            }
        }
    }
    bytes
}

// ---------------------------------------------------------------- the corpus

struct Case {
    id: String,
    bytes: Vec<u8>,
}

fn read_dir_sorted(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == extension))
        .collect();
    paths.sort();
    paths
}

fn corpus_cases() -> Vec<Case> {
    let corpus = json_dir().join("corpus");
    let mut cases = Vec::new();
    let mut add_dir = |label: &str, dir: PathBuf| {
        for path in read_dir_sorted(&dir, "json") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            cases.push(Case {
                id: format!("{label}/{name}"),
                bytes: std::fs::read(&path).unwrap(),
            });
        }
    };
    add_dir("JSONTestSuite", corpus.join("JSONTestSuite/test_parsing"));
    add_dir(
        "jsonchecker",
        corpus.join("nativejson-benchmark/data/jsonchecker"),
    );
    add_dir(
        "roundtrip",
        corpus.join("nativejson-benchmark/data/roundtrip"),
    );
    add_dir("nativejson", corpus.join("nativejson-benchmark/data"));
    cases
}

fn repo_cases() -> Vec<Case> {
    let output = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(repo_root())
        .output()
        .expect("git ls-files");
    let mut cases = Vec::new();
    for path in output.stdout.split(|byte| *byte == 0) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        let wanted = path.ends_with(".json") || path.ends_with(".jsonl");
        if !wanted || path.starts_with("evaluation/development/json/") {
            continue;
        }
        if let Ok(bytes) = std::fs::read(repo_root().join(path)) {
            cases.push(Case {
                id: format!("repo/{path}"),
                bytes,
            });
        }
    }
    cases.sort_by(|a, b| a.id.cmp(&b.id));
    cases
}

fn special_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut add = |name: &str, text: String| {
        cases.push(Case {
            id: format!("special/{name}"),
            bytes: text.into_bytes(),
        });
    };
    for depth in [1, 2, 64, 126, 127, 128, 129, 130, 200, 5000] {
        add(
            &format!("deep-array-{depth}"),
            format!("{}1{}", "[".repeat(depth), "]".repeat(depth)),
        );
        add(
            &format!("deep-object-{depth}"),
            format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth)),
        );
        add(
            &format!("deep-mixed-{depth}"),
            format!(
                "{}null{}",
                "[{\"a\":".repeat(depth / 2 + 1),
                "}]".repeat(depth / 2 + 1)
            ),
        );
        add(&format!("deep-unclosed-{depth}"), "[".repeat(depth));
    }
    for (name, text) in [
        ("empty", ""),
        ("space", " "),
        ("bom", "\u{feff}[]"),
        ("neg-zero", "-0"),
        ("neg-zero-frac", "-0.0"),
        ("exp-upper", "1E5"),
        ("exp-plus", "1e+5"),
        ("exp-huge", "1e400"),
        ("exp-tiny", "1e-400"),
        ("int-max", "18446744073709551615"),
        ("int-over", "18446744073709551616"),
        ("i64-min", "-9223372036854775808"),
        ("i64-under", "-9223372036854775809"),
        ("lead-zero", "01"),
        ("neg-lead-zero", "-01"),
        ("plus", "+1"),
        ("dot-lead", ".5"),
        ("dot-trail", "1."),
        ("exp-empty", "1e"),
        ("exp-sign-only", "1e+"),
        ("hex", "0x10"),
        ("nan", "NaN"),
        ("infinity", "Infinity"),
        ("neg-infinity", "-Infinity"),
        ("single-quote", "'a'"),
        ("trailing-comma-array", "[1,]"),
        ("trailing-comma-object", "{\"a\":1,}"),
        ("leading-comma", "[,1]"),
        ("double-comma", "[1,,2]"),
        ("unquoted-key", "{a:1}"),
        ("missing-colon", "{\"a\" 1}"),
        ("missing-value", "{\"a\":}"),
        ("comment", "[1]//x"),
        ("two-values", "1 2"),
        ("trailing-space", "[1] \n\t\r"),
        ("trailing-nul", "[1]\u{0}"),
        ("tab-in-string", "\"a\tb\""),
        ("newline-in-string", "\"a\nb\""),
        ("del-in-string", "\"a\u{7f}b\""),
        ("bad-escape", "\"\\x\""),
        ("short-hex", "\"\\u12\""),
        ("bad-hex", "\"\\u12g4\""),
        ("lone-lead", "\"\\ud800\""),
        ("lone-trail", "\"\\udc00\""),
        ("lead-then-char", "\"\\ud800a\""),
        ("lead-then-escape", "\"\\ud800\\n\""),
        ("lead-then-lead", "\"\\ud800\\ud800\\udc00\""),
        ("pair", "\"\\ud83d\\ude00\""),
        ("pair-upper", "\"\\uD83D\\uDE00\""),
        ("unterminated-string", "\"abc"),
        ("unterminated-escape", "\"abc\\"),
        ("unterminated-array", "[1,2"),
        ("unterminated-object", "{\"a\":1"),
        ("unterminated-key", "{\"a"),
        ("unterminated-after-key", "{\"a\""),
        ("unterminated-after-colon", "{\"a\":"),
        ("true-bad", "tru"),
        ("true-wrong", "trux"),
        ("true-long", "truee"),
        ("null-bad", "nul"),
        ("false-bad", "fals"),
        ("nested-trailing", "{\"a\":[1,2,{\"b\":3,}]}"),
        ("multi-line-error", "{\n  \"a\": 1,\n  \"b\": ]\n}"),
        ("crlf-error", "{\r\n  \"a\": 1,\r\n  x\r\n}"),
        ("dup-key", "{\"a\":1,\"a\":2}"),
        ("dup-key-nested", "{\"x\":{\"a\":1,\"a\":2}}"),
        ("dup-key-after-error", "{\"a\":1,\"a\" 5"),
        ("dup-key-escaped", "{\"a\":1,\"\\u0061\":2}"),
        (
            "dup-key-multiline",
            "{\n \"a\": 1,\n \"b\": 2,\n \"a\": 3\n}",
        ),
        ("dup-in-array-objects", "[{\"a\":1},{\"a\":2}]"),
        (
            "reserved-number-key-string",
            "{\"$serde_json::private::Number\":\"123\"}",
        ),
        (
            "reserved-number-key-object",
            "{\"$serde_json::private::Number\":{\"nested\":1}}",
        ),
        (
            "reserved-number-key-two",
            "{\"$serde_json::private::Number\":\"1\",\"b\":2}",
        ),
        (
            "reserved-number-key-dup",
            "{\"$serde_json::private::Number\":1,\"$serde_json::private::Number\":2}",
        ),
        (
            "reserved-number-key-escaped",
            "{\"\\u0024serde_json::private::Number\":\"7\"}",
        ),
        (
            "key-order",
            "{\"b\":1,\"a\":2,\"c\":{\"z\":1,\"y\":2},\"\":3}",
        ),
        ("key-order-unicode", "{\"é\":1,\"a\":2,\"\\u00e9x\":3}"),
        (
            "empty-containers",
            "{\"a\":[],\"b\":{},\"c\":[[]],\"d\":[{}]}",
        ),
        (
            "escapes-roundtrip",
            "\"\\\"\\\\\\/\\b\\f\\n\\r\\t\\u0000\\u001f\\u007f\\u00e9\\u2028\\ud83d\\ude00\"",
        ),
        ("raw-unicode", "\"é日本😀\u{2028}\u{7f}\""),
        (
            "number-array",
            "[0,-0,1,-1,0.5,-0.5,1e3,1E3,1e-3,12345678901234567890,1.0,100.00,1e+0]",
        ),
    ] {
        add(name, text.to_owned());
    }
    // Control characters in and around strings, every byte value.
    for byte in 0u8..=0x20 {
        let mut text = String::from("\"a");
        text.push(char::from(byte));
        text.push_str("b\"");
        add(&format!("control-in-string-{byte:02x}"), text);
        add(
            &format!("control-alone-{byte:02x}"),
            char::from(byte).to_string(),
        );
    }
    cases
}

fn truncation_points(len: usize) -> Vec<usize> {
    if len <= 2048 {
        return (0..=len).collect();
    }
    let mut points: Vec<usize> = (0..16).collect();
    points.extend((len - 16)..=len);
    for step in 1..=96 {
        points.push(len * step / 97);
    }
    points.sort_unstable();
    points.dedup();
    points
}

// ---------------------------------------------------------------- fixture files

/// Cases where the new engine deliberately differs from what was recorded: the case, the line it
/// must now produce, and why. The recorded engine treated an object key spelled like its private
/// number token specially and, when the text was cut off after a repeated copy of that key,
/// reported the missing brace instead of the repeated key; the new engine reports the repeated
/// key, as it does for every other key.
const INTENDED_DIFFERENCES: &[(&str, &str, &str)] = &[(
    "truncate/special/reserved-number-key-dup@64",
    "truncate/special/reserved-number-key-dup@64\t7910682b8eb871f1:64\t-\t-\tD1:35:$serde_json::private::Number\t-",
    "repeated key reported before the missing brace",
)];

fn compare(name: &str, lines: Vec<String>) {
    let path = json_dir().join("fixtures").join(name);
    let mut body = lines.join("\n");
    body.push('\n');
    if recording() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("fixture {} is missing: {error}", path.display()));
    let by_id: std::collections::HashMap<&str, &str> = recorded
        .lines()
        .map(|line| (line.split('\t').next().unwrap_or(""), line))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut mismatches = Vec::new();
    let mut checked = 0usize;
    let mut skipped = 0usize;
    let mut fixed_panics = 0usize;
    let mut intended = 0usize;
    for line in &lines {
        let id = line.split('\t').next().unwrap_or("");
        seen.insert(id.to_owned());
        let Some(expected) = by_id.get(id) else {
            if id.starts_with("repo/") {
                skipped += 1;
            } else {
                mismatches.push(format!("case without a recorded result: {id}"));
            }
            continue;
        };
        if line == expected {
            checked += 1;
        } else if let Some((_, now, _)) =
            INTENDED_DIFFERENCES.iter().find(|(case, _, _)| *case == id)
        {
            assert_eq!(line, now, "{id} changed again");
            intended += 1;
        } else if recorded_panic_fixed(line, expected) {
            fixed_panics += 1;
        } else if is_stale_repo_case(line, expected) {
            skipped += 1;
        } else {
            mismatches.push(format!("recorded: {expected}\n     got: {line}"));
        }
    }
    for id in by_id.keys() {
        if !id.starts_with("repo/") && !seen.contains(*id) {
            mismatches.push(format!("recorded case is missing: {id}"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{name}: {} of {} cases differ from the recorded results; first differences:\n{}",
        mismatches.len(),
        lines.len(),
        mismatches
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    eprintln!(
        "{name}: {checked} cases identical, {intended} intended differences, {fixed_panics} recorded panics now return a result, {skipped} repository files changed since recording"
    );
}

/// The recorded engine panicked on this input; the current one must return a result, and every
/// other field must be identical.
fn recorded_panic_fixed(line: &str, expected: &str) -> bool {
    let got: Vec<&str> = line.split('\t').collect();
    let want: Vec<&str> = expected.split('\t').collect();
    if got.len() != want.len() || !want.contains(&"PANIC") || got.contains(&"PANIC") {
        return false;
    }
    got.iter()
        .zip(&want)
        .all(|(got, want)| got == want || *want == "PANIC")
}

/// A repository file that was edited after the fixtures were recorded has a different content
/// hash (the second field); it cannot be compared and is skipped.
fn is_stale_repo_case(line: &str, expected: &str) -> bool {
    line.starts_with("repo/") && line.split('\t').nth(1) != expected.split('\t').nth(1)
}

fn observe_case(case: &Case) -> String {
    let observation = if case.id.ends_with(".jsonl") {
        observe_jsonl(&case.bytes)
    } else {
        observe_full(&case.bytes, has_reserved_token(&case.bytes))
    };
    format!("{}\t{}\t{observation}", case.id, fnv(&case.bytes))
}

#[test]
fn corpus_files_match_the_recorded_results() {
    let mut cases = corpus_cases();
    cases.extend(special_cases());
    let lines = cases.iter().map(observe_case).collect();
    compare("baseline-corpus.tsv", lines);
}

#[test]
fn repository_json_files_match_the_recorded_results() {
    let lines = repo_cases().iter().map(observe_case).collect();
    compare("baseline-repo.tsv", lines);
}

#[test]
fn ten_thousand_random_documents_match_the_recorded_results() {
    let mut rng = Rng(0x6a73_6f6e_0001);
    let lines = (0..10_000)
        .map(|index| {
            let bytes = random_document(&mut rng, index);
            let case = Case {
                id: format!("random/{index:05}"),
                bytes,
            };
            observe_case(&case)
        })
        .collect();
    compare("baseline-random.tsv", lines);
}

/// The commit whose repository files the recorded mutation fixtures were made from.
const RECORDED_AT: &str = "54ae01b4";

/// The mutation bases are recorded fixtures, so a repo file that later changes
/// (a schema with new hashes, say) must keep the bytes it had when recorded.
/// Read it from the commit that recorded the fixtures; fall back to the
/// working tree when that history is not available (a shallow clone).
fn pinned_repo_case(case: Case) -> Case {
    let path = case.id.trim_start_matches("repo/").to_string();
    let output = std::process::Command::new("git")
        .args(["show", &format!("{RECORDED_AT}:{path}")])
        .current_dir(repo_root())
        .output();
    match output {
        Ok(out) if out.status.success() => Case {
            id: case.id,
            bytes: out.stdout,
        },
        _ => case,
    }
}

fn mutation_bases() -> Vec<Case> {
    let mut bases: Vec<Case> = corpus_cases()
        .into_iter()
        .filter(|case| case.bytes.len() <= 20_000)
        .collect();
    bases.extend(
        special_cases()
            .into_iter()
            .filter(|case| case.bytes.len() <= 2_000),
    );
    bases.extend(pinned_repo_bases());
    bases
}

/// The 150 repository JSON files the mutations were recorded from: the first 150 (by path) of
/// at most 4,000 bytes in the commit that recorded the fixtures, with the bytes they had there.
/// Choosing them from that commit keeps a JSON file added later (a test fixture, say) from
/// shifting the selection. Without that history (a shallow clone), the working tree is used.
fn pinned_repo_bases() -> Vec<Case> {
    let listed = std::process::Command::new("git")
        .args(["ls-tree", "-r", "-l", "-z", RECORDED_AT])
        .current_dir(repo_root())
        .output();
    let Some(listed) = listed.ok().filter(|out| out.status.success()) else {
        return repo_cases()
            .into_iter()
            .filter(|case| case.bytes.len() <= 4_000 && case.id.ends_with(".json"))
            .take(150)
            .collect();
    };
    let mut paths = Vec::new();
    for entry in listed.stdout.split(|byte| *byte == 0) {
        // "<mode> blob <object> <size>\t<path>"
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let size = meta
            .split_whitespace()
            .nth(3)
            .and_then(|size| size.parse::<usize>().ok());
        if path.ends_with(".json")
            && !path.starts_with("evaluation/development/json/")
            && size.is_some_and(|size| size <= 4_000)
        {
            paths.push(path.to_string());
        }
    }
    paths.sort_by_key(|path| format!("repo/{path}"));
    paths
        .into_iter()
        .take(150)
        .map(|path| {
            pinned_repo_case(Case {
                id: format!("repo/{path}"),
                bytes: Vec::new(),
            })
        })
        .collect()
}

#[test]
fn ten_thousand_mutations_match_the_recorded_results() {
    let bases = mutation_bases();
    let mut rng = Rng(0x6a73_6f6e_0002);
    let lines = (0..10_000)
        .map(|index| {
            let base = &bases[rng.below(bases.len())];
            let bytes = mutate(&mut rng, &base.bytes);
            format!(
                "mutation/{index:05}\t{}\t{}",
                fnv(&bytes),
                observe_short(&bytes, has_reserved_token(&bytes))
            )
        })
        .collect();
    compare("baseline-mutations.tsv", lines);
}

#[test]
fn every_truncation_matches_the_recorded_results() {
    let mut cases = corpus_cases();
    cases.extend(
        special_cases()
            .into_iter()
            .filter(|case| case.bytes.len() <= 2_000),
    );
    let mut lines = Vec::new();
    for case in &cases {
        if case.id.starts_with("nativejson/") {
            continue;
        }
        for point in truncation_points(case.bytes.len()) {
            let bytes = &case.bytes[..point];
            lines.push(format!(
                "truncate/{}@{point}\t{}\t{}",
                case.id,
                fnv(bytes),
                observe_short(bytes, has_reserved_token(bytes))
            ));
        }
    }
    for case in cases
        .iter()
        .filter(|case| case.id.starts_with("nativejson/"))
    {
        for point in truncation_points(case.bytes.len()).into_iter().step_by(1) {
            let bytes = &case.bytes[..point];
            lines.push(format!(
                "truncate/{}@{point}\t{}\t{}",
                case.id,
                fnv(bytes),
                observe_short(bytes, has_reserved_token(bytes))
            ));
        }
    }
    compare("baseline-truncations.tsv", lines);
}

#[test]
fn float_text_matches_the_recorded_results() {
    let mut rng = Rng(0x6a73_6f6e_0003);
    let mut lines = Vec::new();
    let specials = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.1,
        0.5,
        1e21,
        1e22,
        1e15,
        1e16,
        1.5e300,
        123456789012345680.0,
        1e-5,
        1e-6,
        1e-7,
        0.000123,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        5e-324,
        f64::EPSILON,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        9007199254740993.0,
        4.35,
        100.0,
        1e100,
        12345.678,
    ];
    for (index, float) in specials.iter().enumerate() {
        lines.push(format!(
            "special/{index:03}\t{:016x}\t{:?}",
            float.to_bits(),
            number_from_f64(*float)
        ));
    }
    for chunk in 0..400 {
        let mut text = String::new();
        for _ in 0..1000 {
            let bits = match rng.below(4) {
                0 => rng.next(),
                1 => {
                    (rng.next() & 0x800f_ffff_ffff_ffff)
                        | (u64::from((rng.below(60) + 1000) as u32) << 52)
                }
                2 => ((rng.below(2000) as f64 - 1000.0) / 8.0).to_bits(),
                _ => (rng.below(100_000_000) as f64
                    * [1e-9, 1e-3, 1.0, 1e5, 1e12, 1e20][rng.below(6)])
                .to_bits(),
            };
            let float = f64::from_bits(bits);
            match number_from_f64(float) {
                Some(rendered) => {
                    text.push_str(&rendered);
                    text.push(' ');
                }
                None => text.push_str("none "),
            }
        }
        lines.push(format!("chunk/{chunk:03}\t{}", fnv(text.as_bytes())));
    }
    compare("baseline-floats.tsv", lines);
}
