//! Runs the engine against the recorded results of the regex crate (1.13.1, regex-syntax 0.8.11,
//! Unicode 16.0.0) and of CPython 3.15.2's test_re.py. The fixtures are in
//! evaluation/development/regex/fixtures; the checks are the examples `check`, `fixtures` and
//! `pycheck`, which print what differs.

use std::path::{Path, PathBuf};
use std::process::Command;

fn example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().parent().unwrap().join("examples");
    let mut path = dir.join(name);
    if cfg!(windows) {
        path.set_extension("exe");
    }
    assert!(path.exists(), "build the examples first: {path:?}");
    path
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/regex/fixtures")
        .join(name)
}

fn run(name: &str, args: &[&str]) -> String {
    let out = Command::new(example(name)).args(args).output().unwrap();
    assert!(out.status.success(), "{name} failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn the_random_corpus_matches_the_regex_crate_apart_from_the_listed_differences() {
    let corpus = fixture("corpus.tsv");
    let out = run("check", &[corpus.to_str().unwrap()]);
    assert!(out.contains("0 of 10000 differ"), "{out}");
    assert!(
        out.contains(
            r#"allowed (intentional) differences: {"ascii-flag": 3, "backreference": 16, "class-escape": 7, "size": 4}"#
        ),
        "{out}"
    );
}

#[test]
fn the_regex_crates_own_test_data_matches() {
    let suite = fixture("suite.tsv");
    let out = run("fixtures", &["suite", suite.to_str().unwrap()]);
    assert!(
        out.contains(
            "suite: 1076 cases, 1066 run, 10 not expressible (a line terminator other than the line feed), 0 differ"
        ),
        "{out}"
    );
}

#[test]
fn case_folding_differs_only_where_unicode_18_added_a_character() {
    let folds = fixture("folds.tsv");
    let out = run("fixtures", &["folds", folds.to_str().unwrap()]);
    assert!(out.contains("folds: 2938 characters, 2 differ"), "{out}");
    let rows: Vec<&str> = out.lines().filter(|l| l.contains("want")).collect();
    assert_eq!(rows.len(), 2, "{out}");
    assert!(rows.iter().all(|l| l.contains("1DF95")), "{out}");
}

#[test]
fn class_tables_differ_only_by_the_unicode_version() {
    let classes = fixture("classes.tsv");
    let out = run("fixtures", &["classes", classes.to_str().unwrap()]);
    assert!(out.contains("classes: 4267 queries, 830 differ"), "{out}");
    // Queries whose answer changed for a character Unicode 16.0.0 already had: the UCD files of
    // 18.0.0 (crates/unicode/inputs) say so, for example U+00B8 is a word-break ALetter and U+0277
    // changes when uppercased; the rest of the 830 are characters assigned after 16.0.
    let old = out.lines().filter(|l| l.contains("not new")).count();
    assert_eq!(old, 171, "{out}");
}

#[test]
fn cpythons_test_re_cases_pass_apart_from_the_listed_differences() {
    let cases = fixture("python-cases.tsv");
    let out = run("pycheck", &[cases.to_str().unwrap()]);
    for line in [
        "all: 64 of 64",
        "search: 731 of 731",
        "split: 6 of 6",
        "fullmatch: 884 of 884",
        "match: 42 of 51",
        "sub: 9 of 11",
        "reject: 233 of 366",
        "total: 1969 of 2113",
    ] {
        assert!(out.lines().any(|l| l == line), "missing {line:?} in\n{out}");
    }
}
