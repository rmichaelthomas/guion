//! The engine's writer against Python: `evaluation/development/json/fixtures/python-dumps.json`
//! holds the text `json.dumps` wrote (Python 3, `harness/python_dumps_fixtures.py`) for a varied
//! set of documents under every combination of `indent`, `ensure_ascii`, `sort_keys` and
//! `separators` that Guion offers. Every case must match byte for byte.

use guion_json::{Format, Value};
use std::path::{Path, PathBuf};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/json/fixtures/python-dumps.json")
}

fn format_of(case: &Value) -> Format {
    let indent = case["indent"]
        .as_u64()
        .map(|width| " ".repeat(width as usize));
    Format {
        indent,
        ensure_ascii: case["ascii_only"].as_bool().unwrap(),
        item_separator: Some(case["item_separator"].as_str().unwrap().to_owned()),
        key_separator: Some(case["key_separator"].as_str().unwrap().to_owned()),
    }
}

#[test]
fn every_python_dumps_case_matches() {
    let fixture: Value =
        guion_json::from_slice(&std::fs::read(fixture_path()).expect("fixture")).expect("parses");
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(cases.len() > 4000, "the fixture is the full set");
    let mut failures = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let source = case["source"].as_str().unwrap();
        let expected = case["expected"].as_str().unwrap();
        let sorted = case["sort_keys"].as_bool().unwrap();
        let got = if sorted {
            let value: Value = guion_json::from_str(source).unwrap();
            guion_json::to_string_with(&value, format_of(case)).unwrap()
        } else {
            guion_json::to_string_in_source_order(source, format_of(case)).unwrap()
        };
        if got != expected {
            failures.push(format!(
                "case {index}: source {source:?} options {case:?}\n  python: {expected:?}\n  ours:   {got:?}"
            ));
        }
        // Sorted output through the in-order writer is the same text when the source is sorted
        // already and the keys read the same; the Value path must always agree with Python.
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ; first:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
