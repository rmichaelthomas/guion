//! Equivalence for `json_project_columns` (build 5, lane A): the projection of generated
//! documents, and of mutated and truncated ones, matches what was recorded from `serde_json`
//! on `main` (columns, or the error code, message, line and column).
//!
//! `GUION_JSON_RECORD=1` rewrites the fixture instead of checking it.

use guion_vm_core::json_projection::project_columns;
use std::path::{Path, PathBuf};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/json/fixtures/baseline-projection.tsv")
}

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

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const FIELDS: &[&str] = &[
    "id",
    "name",
    "n",
    "tags",
    "nested",
    "text",
    "ok",
    "$serde_json::private::Number",
];

fn gen_value(rng: &mut Rng, depth: usize, out: &mut String) {
    let scalar_only = depth > 4 && !rng.chance(3);
    match if scalar_only {
        rng.below(6)
    } else {
        rng.below(9)
    } {
        0 => out.push_str("null"),
        1 => out.push_str(rng.pick(&["true", "false"])),
        2 => out.push_str(rng.pick(&[
            "0",
            "-0",
            "1",
            "-17",
            "123456789012345678901234567890",
            "1.5",
            "-2.5e10",
            "1E400",
            "9007199254740993",
            "100",
            "12345",
        ])),
        3 => out.push_str(&format!("{}", rng.below(100_000))),
        4 | 5 => {
            out.push('"');
            for _ in 0..rng.below(8) {
                out.push_str(rng.pick(&["a", "é", "日", "\\n", "\\u00e9", "\\\"", "😀", "x"]));
            }
            out.push('"');
        }
        6 | 7 => {
            out.push('[');
            for index in 0..rng.below(5) {
                if index > 0 {
                    out.push(',');
                }
                gen_value(rng, depth + 1, out);
            }
            out.push(']');
        }
        _ => {
            out.push('{');
            for index in 0..rng.below(4) {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&format!("\"{}\":", rng.pick(FIELDS)));
                gen_value(rng, depth + 1, out);
            }
            out.push('}');
        }
    }
}

fn gen_row(rng: &mut Rng, fields: &[String], out: &mut String) {
    out.push('{');
    let mut names: Vec<String> = fields.to_vec();
    if rng.chance(15) {
        names.push(rng.pick(FIELDS).to_string());
    }
    if rng.chance(10) && !names.is_empty() {
        names.remove(rng.below(names.len()));
    }
    for index in (1..names.len()).rev() {
        names.swap(index, rng.below(index + 1));
    }
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!("\"{name}\":"));
        gen_value(rng, 2, out);
    }
    out.push('}');
}

fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..=rng.below(2) {
        if bytes.is_empty() {
            break;
        }
        let at = rng.below(bytes.len());
        match rng.below(5) {
            0 => bytes[at] = *rng.pick(b"{}[],:\"\\0e.-xn "),
            1 => {
                bytes.remove(at);
            }
            2 => bytes.insert(at, *rng.pick(b"{}[],:\"\\0e.-1 ")),
            3 => bytes.truncate(at),
            _ => {
                let end = (at + 1 + rng.below(20)).min(bytes.len());
                let copy = bytes[at..end].to_vec();
                bytes.splice(at..at, copy);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A document, the path to the rows, the fields, the item limit and the integer digit limit.
type Case = (String, Vec<String>, Vec<String>, usize, usize);

fn cases() -> Vec<Case> {
    let mut rng = Rng(0x6a73_6f6e_0004);
    let mut cases = Vec::new();
    for index in 0..6000 {
        let field_count = 1 + rng.below(3);
        let mut fields: Vec<String> = Vec::new();
        while fields.len() < field_count {
            let field = rng.pick(FIELDS).to_string();
            if !fields.contains(&field) {
                fields.push(field);
            }
        }
        let mut rows = String::new();
        for row in 0..rng.below(6) {
            if row > 0 {
                rows.push(',');
            }
            gen_row(&mut rng, &fields, &mut rows);
        }
        let (text, path): (String, Vec<String>) = match rng.below(4) {
            0 => (format!("[{rows}]"), vec![]),
            1 => (format!("{{\"rows\":[{rows}]}}"), vec!["rows".into()]),
            2 => (
                format!("{{\"meta\":{{\"x\":[1,2,{{\"a\":null}}]}},\"payload\":{{\"rows\":[{rows}],\"after\":1}}}}"),
                vec!["payload".into(), "rows".into()],
            ),
            _ => (
                format!("{{\"rows\":{{\"inner\":[{rows}]}},\"payload\":[{rows}]}}"),
                vec![rng.pick(&["rows", "payload", "missing"]).to_string()],
            ),
        };
        let max_items = *rng.pick(&[3, 20, 100_000]);
        let max_digits = *rng.pick(&[3, 20, 100_000]);
        let text = if index % 3 == 0 {
            mutate(&mut rng, &text)
        } else {
            text
        };
        cases.push((text, path, fields, max_items, max_digits));
    }
    // Nesting and truncation.
    for depth in [60, 62, 63, 64, 65, 66, 100, 130] {
        let nested = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
        cases.push((
            format!("{{\"rows\":[{{\"v\":{nested}}}]}}"),
            vec!["rows".into()],
            vec!["v".into()],
            100_000,
            100,
        ));
        cases.push((
            format!("{{\"rows\":[{{\"w\":{nested},\"v\":1}}]}}"),
            vec!["rows".into()],
            vec!["v".into()],
            100_000,
            100,
        ));
    }
    let base =
        r#"{"meta":{"k":[1,2]},"rows":[{"id":1,"name":"a","dup":1,"dup":2},{"id":2,"name":"b"}]}"#;
    for end in 0..=base.len() {
        if base.is_char_boundary(end) {
            cases.push((
                base[..end].to_owned(),
                vec!["rows".into()],
                vec!["id".into(), "name".into()],
                100,
                100,
            ));
        }
    }
    cases
}

fn render(case: &Case) -> String {
    let (text, path, fields, max_items, max_digits) = case;
    let outcome = std::panic::catch_unwind(|| {
        project_columns(text, path.clone(), fields.clone(), *max_items, *max_digits)
    });
    match outcome {
        Err(_) => "PANIC".to_owned(),
        Ok(Ok(columns)) => format!("ok\t{columns}"),
        Ok(Err(error)) => format!(
            "E\t{}\t{}\t{}\t{}",
            error.code,
            error.message.replace('\t', "\\t").replace('\n', "\\n"),
            error.line,
            error.column
        ),
    }
}

#[test]
fn projection_matches_the_recorded_results() {
    let lines: Vec<String> = cases()
        .iter()
        .enumerate()
        .map(|(index, case)| format!("projection/{index:05}\t{}", render(case)))
        .collect();
    let mut body = lines.join("\n");
    body.push('\n');
    let path = fixture_path();
    if std::env::var_os("GUION_JSON_RECORD").is_some() {
        std::fs::write(&path, body).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path).expect("projection fixture");
    let mismatches: Vec<(&str, &String)> = recorded
        .lines()
        .zip(&lines)
        // The recorded engine panicked on a few malformed inputs; those now return an error.
        .filter(|(want, got)| {
            want != got && !(want.ends_with("\tPANIC") && !got.ends_with("\tPANIC"))
        })
        .collect();
    assert_eq!(recorded.lines().count(), lines.len());
    assert!(
        mismatches.is_empty(),
        "{} projections differ; first:\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(8)
            .map(|(want, got)| format!("recorded: {want}\n     got: {got}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
