//! `std:page`, `std:diff` and `url_resolve`, by the programs under evaluation/development/page and
//! evaluation/development/diff. The pages are Koncord's own fixtures; see the README beside them.

use std::path::PathBuf;
use std::process::Command;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(folder: &str, program: &str) -> String {
    let folder = repository().join("evaluation/development").join(folder);
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(&folder)
        .args(["run", "--file-root", ".", program])
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    let report = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    assert!(
        output.status.success(),
        "stdout: {report}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    report
}

#[test]
fn every_example_of_rfc_3986_resolves() {
    assert_eq!(
        run("page", "resolve.gu"),
        "rfc 3986 5.4.1: 23; 5.4.2: 19; others: 40; wrong: 0"
    );
}

#[test]
fn every_page_reads_as_written_out() {
    assert_eq!(run("page", "lines.gu"), "pages: 23; lines: 273; wrong: 0");
    assert_eq!(run("page", "reading.gu"), "checks: 47; wrong: 0");
}

#[test]
fn what_a_page_declares_is_read() {
    assert_eq!(run("page", "declared.gu"), "checks: 100; wrong: 0");
}

#[test]
fn forms_what_they_ask_for_and_where_the_page_disagrees_with_itself() {
    assert_eq!(run("page", "forms.gu"), "checks: 179; wrong: 0");
}

#[test]
fn hostile_pages_end_in_a_reading_or_an_error() {
    assert_eq!(run("page", "hostile.gu"), "checks: 12; wrong: 0");
    assert_eq!(run("page", "fuzz.gu"), "read: 1500; refused: 0; differ: 0");
}

#[test]
fn comparisons_are_shortest_and_rebuild_both_texts() {
    assert_eq!(run("diff", "diff.gu"), "checks: 12426; wrong: 0");
}

#[test]
fn the_examples_run() {
    let examples = repository().join("language/examples");
    for (program, line) in [
        ("page_reading.gu", "note already_ticked"),
        ("text_changes.gu", "~ The mill opens at [-nine][+ten]."),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .arg("run")
            .arg(examples.join(program))
            .output()
            .expect("guion starts");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains(line), "{text}");
    }
}
