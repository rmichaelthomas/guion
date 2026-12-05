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
        // The parsed value keeps the order of its text: writing it in that order is what
        // `json.dumps(json.loads(text))` writes, with either route.
        if !sorted {
            let value: Value = guion_json::from_str(source).unwrap();
            let got =
                guion_json::to_string_with(&guion_json::InOrder(&value), format_of(case)).unwrap();
            if got != expected {
                failures.push(format!(
                    "case {index} (parsed order): source {source:?}\n  python: {expected:?}\n  ours:   {got:?}"
                ));
            }
        }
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

#[test]
fn objects_built_key_by_key_write_in_insertion_order() {
    let fixture: Value =
        guion_json::from_slice(&std::fs::read(fixture_path()).expect("fixture")).expect("parses");
    let built = fixture["built"].as_array().expect("built");
    assert!(built.len() >= 100);
    for (index, case) in built.iter().enumerate() {
        let mut object = guion_json::Map::new();
        for step in case["steps"].as_array().unwrap() {
            let key = step[0].as_str().unwrap().to_owned();
            let value: Value = guion_json::from_str(step[1].as_str().unwrap()).unwrap();
            object.insert(key, value);
        }
        let value = Value::Object(object);
        let format = format_of(case);
        let got = if case["sort_keys"].as_bool().unwrap() {
            guion_json::to_string_with(&value, format).unwrap()
        } else {
            guion_json::to_string_with(&guion_json::InOrder(&value), format).unwrap()
        };
        assert_eq!(
            got,
            case["expected"].as_str().unwrap(),
            "built case {index}"
        );
        let keys: Vec<&str> = match &value {
            Value::Object(members) => members.keys_in_order().iter().map(|k| k.as_str()).collect(),
            _ => unreachable!(),
        };
        let wanted: Vec<&str> = case["keys_in_order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap())
            .collect();
        assert_eq!(keys, wanted, "built case {index} keys");
    }
}

#[test]
fn equality_ignores_insertion_order_and_removal_forgets_a_key() {
    let a: Value = guion_json::from_str(r#"{"b":1,"a":2}"#).unwrap();
    let b: Value = guion_json::from_str(r#"{"a":2,"b":1}"#).unwrap();
    assert_eq!(a, b);
    assert_eq!(
        guion_json::to_string(&a).unwrap(),
        guion_json::to_string(&b).unwrap()
    );
    let Value::Object(mut members) = a else {
        unreachable!()
    };
    members.insert("c".into(), Value::Null);
    members.insert("b".into(), Value::Bool(true));
    assert_eq!(members.keys_in_order(), vec!["b", "a", "c"]);
    members.remove("b");
    members.insert("b".into(), Value::Null);
    assert_eq!(members.keys_in_order(), vec!["a", "c", "b"]);
}

#[test]
fn removing_and_retaining_members_keep_the_remaining_insertion_order() {
    let mut members = guion_json::Map::new();
    for key in ["d", "b", "e", "a", "c"] {
        members.insert(key.to_string(), Value::Null);
    }
    members.remove("b");
    assert_eq!(members.keys_in_order(), vec!["d", "e", "a", "c"]);
    members.retain(|key, _| key != "e");
    assert_eq!(members.keys_in_order(), vec!["d", "a", "c"]);
    members.insert("b".into(), Value::Null);
    assert_eq!(members.keys_in_order(), vec!["d", "a", "c", "b"]);
    assert_eq!(
        members.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c", "d"]
    );
}
