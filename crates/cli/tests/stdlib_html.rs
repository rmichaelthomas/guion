//! `std:html` from Guion: reading, selecting, editing, writing, cleaning and plain text, by the
//! programs under evaluation/development/html. The parser's conformance to html5lib-tests and the
//! sanitiser's attack cases are tested in crates/html.

use std::path::PathBuf;
use std::process::Command;

fn run(program: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/html")
        .join(program);
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("run")
        .arg(&path)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_text_of_mail_shapes_is_as_expected() {
    let report = run("text.gu");
    assert_eq!(report.trim(), "cases: 18; wrong: 0", "{report}");
}

#[test]
fn a_page_is_read_edited_written_and_cleaned() {
    let report = run("tree.gu");
    assert_eq!(report.trim(), "wrong: 0", "{report}");
}
