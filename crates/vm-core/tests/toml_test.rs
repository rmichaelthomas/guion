//! The `toml-test` conformance suite (https://github.com/toml-lang/toml-test, vendored under
//! `evaluation/development/toml/toml-test`) run against Guion's TOML decoder, editor and encoder, for TOML 1.0
//! and TOML 1.1, with Guion's own runner on the suite's own contract:
//!
//! * a valid case must decode to the tagged JSON in the case's `.json` file;
//! * an invalid case must be rejected;
//! * the encoder takes the tagged JSON, writes TOML, and the TOML must decode to the same tagged JSON.
//!
//! Every case is also read through the editor's `Document`, which must agree with the decoder.

use guion_json::Value as Json;
use guion_toml::{Datetime, Document, Version};
use guion_vm_core::toml_json::{from_json, to_json};
use std::path::{Path, PathBuf};

fn suite() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/toml/toml-test/tests")
}

/// Whether two tagged JSON values mean the same TOML value.
fn same(expected: &Json, actual: &Json) -> bool {
    match (expected, actual) {
        (Json::Object(left), Json::Object(right)) => {
            if left.len() != right.len() {
                return false;
            }
            if let (Some(Json::String(kind)), Some(Json::String(left_text))) =
                (left.get("type"), left.get("value"))
            {
                if left.len() == 2 {
                    let (Some(Json::String(other_kind)), Some(Json::String(right_text))) =
                        (right.get("type"), right.get("value"))
                    else {
                        return false;
                    };
                    return kind == other_kind && same_scalar(kind, left_text, right_text);
                }
            }
            left.iter()
                .all(|(key, value)| right.get(key).is_some_and(|other| same(value, other)))
        }
        (Json::Array(left), Json::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same(a, b))
        }
        _ => false,
    }
}

fn same_scalar(kind: &str, left: &str, right: &str) -> bool {
    match kind {
        "float" => {
            let parse = |text: &str| match text {
                "nan" | "+nan" | "-nan" => Some(f64::NAN),
                "inf" | "+inf" => Some(f64::INFINITY),
                "-inf" => Some(f64::NEG_INFINITY),
                _ => text.parse::<f64>().ok(),
            };
            match (parse(left), parse(right)) {
                (Some(a), Some(b)) => {
                    (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits() || (a == b && a != 0.0)
                }
                _ => false,
            }
        }
        "datetime" | "datetime-local" | "date-local" | "time-local" => {
            match (left.parse::<Datetime>(), right.parse::<Datetime>()) {
                (Ok(mut a), Ok(mut b)) => {
                    for moment in [&mut a, &mut b] {
                        if let Some(time) = &mut moment.time {
                            time.second.get_or_insert(0);
                        }
                    }
                    a == b
                }
                _ => false,
            }
        }
        _ => left == right,
    }
}

#[derive(Default)]
struct Tally {
    valid: (usize, usize),
    invalid: (usize, usize),
    encoder: (usize, usize),
    document: (usize, usize),
    failures: Vec<String>,
}

fn run(version: Version) -> Tally {
    let root = suite();
    let list = std::fs::read_to_string(root.join(format!(
        "files-toml-{}.0",
        version.name().replace(".1", ".1")
    )))
    .or_else(|_| {
        let name = match version {
            Version::V1_0 => "files-toml-1.0.0",
            Version::V1_1 => "files-toml-1.1.0",
        };
        std::fs::read_to_string(root.join(name))
    });
    let list = list.expect("the file list of the suite");
    let mut tally = Tally::default();
    for line in list.lines() {
        let line = line.trim();
        if !line.ends_with(".toml") {
            continue;
        }
        let path = root.join(line);
        let bytes =
            std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        if line.starts_with("invalid/") {
            tally.invalid.1 += 1;
            tally.document.1 += 1;
            let decoded = guion_toml::from_slice_with(&bytes, version);
            if decoded.is_err() {
                tally.invalid.0 += 1;
            } else {
                tally.failures.push(format!("{line}: accepted"));
            }
            let through_document = std::str::from_utf8(&bytes)
                .ok()
                .map(|text| Document::parse_with(text, version));
            if through_document.is_none_or(|result| result.is_err()) {
                tally.document.0 += 1;
            } else {
                tally
                    .failures
                    .push(format!("{line}: the editor accepted it"));
            }
            continue;
        }
        let expected_path = path.with_extension("json");
        let expected_text = std::fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("{}: {error}", expected_path.display()));
        let expected: Json = guion_json::from_str(&expected_text).expect("expected JSON");
        // Decoder.
        tally.valid.1 += 1;
        let decoded = guion_toml::from_slice_with(&bytes, version);
        match &decoded {
            Ok(value) => match to_json(value, true) {
                Ok(actual) if same(&expected, &actual) => tally.valid.0 += 1,
                Ok(_) => tally
                    .failures
                    .push(format!("{line}: decoded to the wrong value")),
                Err(problem) => tally.failures.push(format!("{line}: {problem}")),
            },
            Err(problem) => tally.failures.push(format!("{line}: rejected: {problem}")),
        }
        // The editor's document reads the same value.
        tally.document.1 += 1;
        match (
            std::str::from_utf8(&bytes)
                .ok()
                .map(|text| Document::parse_with(text, version)),
            &decoded,
        ) {
            (Some(Ok(document)), Ok(value)) if document.to_value() == *value => {
                tally.document.0 += 1
            }
            other => tally.failures.push(format!(
                "{line}: the editor's document differs: {:?}",
                other.0.map(|result| result.err())
            )),
        }
        // Encoder.
        tally.encoder.1 += 1;
        let encoded = from_json(&expected, true)
            .map_err(|problem| format!("tagged JSON: {problem}"))
            .and_then(|value| guion_toml::to_string(&value).map_err(|problem| problem.to_string()));
        match encoded {
            Ok(text) => match guion_toml::from_str_with(&text, version)
                .map_err(|problem| problem.to_string())
                .and_then(|value| to_json(&value, true))
            {
                Ok(actual) if same(&expected, &actual) => tally.encoder.0 += 1,
                Ok(_) => tally.failures.push(format!(
                    "{line}: the encoder's text decodes to another value:\n{text}"
                )),
                Err(problem) => tally.failures.push(format!(
                    "{line}: the encoder wrote text that does not decode: {problem}\n{text}"
                )),
            },
            Err(problem) => tally
                .failures
                .push(format!("{line}: the encoder failed: {problem}")),
        }
    }
    tally
}

fn report(version: Version, tally: &Tally) {
    eprintln!(
        "toml-test {}: decoder valid {}/{}, invalid {}/{}; encoder {}/{}; editor document {}/{}",
        version.name(),
        tally.valid.0,
        tally.valid.1,
        tally.invalid.0,
        tally.invalid.1,
        tally.encoder.0,
        tally.encoder.1,
        tally.document.0,
        tally.document.1
    );
    for failure in tally.failures.iter().take(60) {
        eprintln!("  {failure}");
    }
}

#[test]
fn toml_1_1_passes_every_case() {
    let tally = run(Version::V1_1);
    report(Version::V1_1, &tally);
    assert!(
        tally.failures.is_empty(),
        "{} cases fail",
        tally.failures.len()
    );
}

#[test]
fn toml_1_0_passes_every_case() {
    let tally = run(Version::V1_0);
    report(Version::V1_0, &tally);
    assert!(
        tally.failures.is_empty(),
        "{} cases fail",
        tally.failures.len()
    );
}
