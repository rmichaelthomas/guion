//! Flattens the regex crate's own test data (testdata/*.toml and testdata/fowler/*.toml) into one
//! tsv file: name, file, pattern, haystack, options, expected.
//!
//! The expected column is the list of matches as the data gives them: `s:e` for a plain match,
//! group spans joined by `,` (`-` for a group that did not take part) when the test lists
//! captures, matches joined by `;`. Tests the string API cannot express (pattern sets,
//! overlapping and all-match semantics, haystacks that are not UTF-8) are counted and left out.

use crate::esc;
use std::fmt::Write as _;

fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 >= bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes[i] {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'\\' => out.push(b'\\'),
            b'\'' => out.push(b'\''),
            b'"' => out.push(b'"'),
            b'0' => out.push(0),
            b'x' => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 2;
            }
            other => {
                out.push(b'\\');
                out.push(other);
            }
        }
        i += 1;
    }
    out
}

fn span(value: &toml::Value) -> String {
    let array = value.as_array().unwrap();
    if array.is_empty() {
        return "-".to_string();
    }
    format!(
        "{}:{}",
        array[0].as_integer().unwrap(),
        array[1].as_integer().unwrap()
    )
}

pub fn run(dir: &str, out_path: &str) {
    let mut out = String::new();
    let (mut kept, mut skipped) = (0, 0);
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "toml") {
            files.push(path);
        }
    }
    for entry in std::fs::read_dir(format!("{dir}/fowler")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "toml") {
            files.push(path);
        }
    }
    files.sort();
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        let doc: toml::Value = source.parse().unwrap();
        let file = path
            .strip_prefix(dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for test in doc["test"].as_array().unwrap() {
            let name = test["name"].as_str().unwrap();
            let Some(pattern) = test["regex"].as_str() else {
                skipped += 1;
                continue;
            };
            let haystack_raw = test["haystack"].as_str().unwrap();
            let unescape_on = test.get("unescape").and_then(|v| v.as_bool()) == Some(true);
            let haystack_bytes = if unescape_on {
                unescape(haystack_raw)
            } else {
                haystack_raw.as_bytes().to_vec()
            };
            let Ok(haystack) = String::from_utf8(haystack_bytes) else {
                skipped += 1;
                continue;
            };
            let match_kind = test
                .get("match-kind")
                .and_then(|v| v.as_str())
                .unwrap_or("leftmost-first");
            let search_kind = test
                .get("search-kind")
                .and_then(|v| v.as_str())
                .unwrap_or("leftmost");
            if match_kind != "leftmost-first" || search_kind != "leftmost" {
                skipped += 1;
                continue;
            }
            let mut options = Vec::new();
            for key in [
                "unicode",
                "utf8",
                "case-insensitive",
                "anchored",
                "line-terminator",
                "match-limit",
            ] {
                if let Some(value) = test.get(key) {
                    let text = match value {
                        toml::Value::String(s) => esc(s),
                        other => other.to_string(),
                    };
                    options.push(format!("{key}={text}"));
                }
            }
            if let Some(bounds) = test.get("bounds") {
                let (start, end) = match bounds {
                    toml::Value::Array(a) => {
                        (a[0].as_integer().unwrap(), a[1].as_integer().unwrap())
                    }
                    other => (
                        other["start"].as_integer().unwrap(),
                        other["end"].as_integer().unwrap(),
                    ),
                };
                options.push(format!("bounds={start}:{end}"));
            }
            let compiles = test
                .get("compiles")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !compiles {
                options.push("compiles=false".to_string());
            }
            let mut expected = Vec::new();
            for m in test["matches"].as_array().unwrap() {
                if m.is_table() {
                    expected.clear();
                    expected.push("SET".to_string());
                    break;
                }
                let a = m.as_array().unwrap();
                if a.first().is_some_and(|v| v.is_array()) {
                    // captures: a list of group spans
                    expected.push(a.iter().map(span).collect::<Vec<_>>().join(","));
                } else if a.first().is_some_and(|v| v.is_table()) {
                    expected.clear();
                    expected.push("SET".to_string());
                    break;
                } else {
                    expected.push(span(m));
                }
            }
            if expected.first().is_some_and(|e| e == "SET") {
                skipped += 1;
                continue;
            }
            kept += 1;
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}",
                name,
                file,
                esc(pattern),
                esc(&haystack),
                options.join(";"),
                expected.join(";")
            );
        }
    }
    std::fs::write(out_path, out).unwrap();
    eprintln!("suite: {kept} kept, {skipped} left out");
}
