//! `std:mime` (artifact format 105, written in Guion): the corpus differential against CPython's
//! email package, the 1,000-draft round trip that CPython must read with no defect, the defects
//! each malformed corpus message must name, the hostile inputs, and E_MIME_DRAFT refusals.
//!
//! The programs and scripts live in evaluation/development/mime; each test copies what it needs
//! into a scratch folder and runs there. Python is `$GUION_TEST_PYTHON`, else `python3` (the
//! differential agrees the same way under CPython 3.12, 3.14 and 3.15).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn mime_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/mime")
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-mime-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn copy(&self, file: &str) {
        std::fs::copy(mime_dir().join(file), self.0.join(file)).unwrap();
    }
    fn copy_corpus(&self) {
        let target = self.0.join("corpus");
        std::fs::create_dir_all(&target).unwrap();
        for entry in std::fs::read_dir(mime_dir().join("corpus")).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn python() -> String {
    std::env::var("GUION_TEST_PYTHON").unwrap_or_else(|_| "python3".to_owned())
}

#[test]
fn the_corpus_agrees_with_cpython_except_where_listed() {
    let scratch = Scratch::new("differential");
    let corpus = std::fs::read_dir(mime_dir().join("corpus"))
        .unwrap()
        .count();
    assert!(corpus >= 200, "the corpus has {corpus} messages");
    scratch.copy("dump.gu");
    scratch.copy_corpus();
    let dump = ok(&guion(&scratch.0, &["run", "dump.gu"]));
    std::fs::write(scratch.0.join("dump.txt"), &dump).unwrap();
    let output = Command::new(python())
        .arg("-I")
        .arg(mime_dir().join("differential.py"))
        .arg(scratch.0.join("dump.txt"))
        .output()
        .expect("python starts");
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{report}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        report.contains("unlisted: 0; stale list entries: 0"),
        "{report}"
    );
}

#[test]
fn every_defect_message_names_its_defect() {
    let scratch = Scratch::new("defects");
    scratch.copy("dump.gu");
    scratch.copy_corpus();
    let dump = ok(&guion(&scratch.0, &["run", "dump.gu"]));
    let mut current = String::new();
    let mut defects = std::collections::HashMap::new();
    for line in dump.lines() {
        if let Some(name) = line.strip_prefix("FILE ") {
            current = name.to_owned();
        } else if let Some(list) = line.strip_prefix("DEFECTS ") {
            defects.insert(current.clone(), list.to_owned());
        } else if line.starts_with("ERROR ") {
            panic!("{current} was refused: {line}");
        }
    }
    let expect = [
        ("defect-bare-lf.eml", "bare_lf"),
        ("defect-bare-lf-multipart.eml", "bare_lf"),
        ("defect-no-separator.eml", "no_header_separator"),
        (
            "defect-continuation-first.eml",
            "continuation_without_header",
        ),
        ("defect-8bit-header-utf8.eml", "8bit_header"),
        ("defect-8bit-header-latin1.eml", "8bit_header"),
        ("defect-no-boundary-param.eml", "no_boundary_parameter"),
        (
            "defect-repeated-boundary.eml",
            "repeated_boundary_parameter",
        ),
        ("defect-no-start-boundary.eml", "no_start_boundary"),
        ("defect-no-closing-boundary.eml", "no_closing_boundary"),
        ("defect-unknown-cte.eml", "unknown_transfer_encoding"),
        ("defect-unknown-cte-2.eml", "unknown_transfer_encoding"),
        ("defect-base64-padding.eml", "invalid_base64"),
        ("defect-base64-chars.eml", "invalid_base64"),
        ("defect-base64-length.eml", "invalid_base64"),
        ("defect-unknown-charset.eml", "unknown_charset"),
        ("defect-unknown-charset-word.eml", "unknown_charset"),
        ("defect-utf7-charset.eml", "unknown_charset"),
    ];
    for (suffix, code) in expect {
        let (name, list) = defects
            .iter()
            .find(|(name, _)| name.ends_with(suffix))
            .unwrap_or_else(|| panic!("no corpus message ends with {suffix}"));
        assert!(
            list.split(',').any(|found| found == code),
            "{name} should name {code}: [{list}]"
        );
    }
    // A well-formed message names none.
    for (name, list) in &defects {
        if name.contains("-alternative-") || name.contains("-mixed-") && !name.contains("odd") {
            assert!(list.is_empty(), "{name}: [{list}]");
        }
    }
}

#[test]
fn a_thousand_built_drafts_parse_back_and_cpython_reads_them_with_no_defect() {
    let scratch = Scratch::new("roundtrip");
    scratch.copy("roundtrip.gu");
    let out = ok(&guion(&scratch.0, &["run", "roundtrip.gu"]));
    assert!(out.ends_with("drafts 1000 mismatches 0\n"), "{out}");
    let output = Command::new(python())
        .arg("-I")
        .arg(mime_dir().join("check_built.py"))
        .arg(scratch.0.join("out"))
        .output()
        .expect("python starts");
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{report}");
    assert!(
        report.contains("built messages 1000 with a defect 0"),
        "{report}"
    );
}

#[test]
fn hostile_messages_end_within_the_limits() {
    let scratch = Scratch::new("hostile");
    scratch.copy("hostile.gu");
    for (case, expected) in [
        ("nested", "error E_MIME_LIMIT max_depth"),
        ("header", "error E_MIME_LIMIT max_header_bytes"),
        ("unclosed", "parsed 4001 no_closing_boundary"),
        ("words", "parsed 1  subject 30243"),
    ] {
        let started = Instant::now();
        let out = ok(&guion(&scratch.0, &["run", "hostile.gu", case]));
        let elapsed = started.elapsed();
        assert!(out.starts_with(expected), "{case}: {out}");
        // Generous for a loaded machine; the verification file records the measured times.
        assert!(elapsed < Duration::from_secs(20), "{case} took {elapsed:?}");
    }
}

#[test]
fn mime_build_refuses_injection_bad_addresses_and_no_recipients() {
    let scratch = Scratch::new("draft");
    let source = r#"import "std:mime"
import "std:time"
import "std:types"

fn code(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(bytes):
            return "ok"
        Err(problem):
            return problem.code

fn draft(from: MimeAddress, to: List[MimeAddress], subject: Text, extra: List[MimeHeader]) -> MimeDraft:
    let none: List[MimeAddress] = []
    let files: List[MimeAttachment] = []
    let refs: List[Text] = []
    return MimeDraft(from, to, none, none, subject, Instant(0), "", "", refs, "body", "", files, extra)

fn main() -> Int:
    let a = MimeAddress("Ann", "ann@example.com", "")
    let none: List[MimeHeader] = []
    let nobody: List[MimeAddress] = []
    print(code(mime_build(draft(a, [a], "fine", none))))
    print(code(mime_build(draft(a, [a], "evil\r\nBcc: victim@example.com", none))))
    print(code(mime_build(draft(a, [MimeAddress("Bob\nX: y", "bob@example.com", "")], "s", none))))
    print(code(mime_build(draft(a, [MimeAddress("", "not an address", "")], "s", none))))
    print(code(mime_build(draft(MimeAddress("", "@example.com", ""), [a], "s", none))))
    print(code(mime_build(draft(a, nobody, "s", none))))
    print(code(mime_build(draft(a, [a], "s", [MimeHeader("X-Ok", "value\r\nInjected: yes")]))))
    print(code(mime_build(draft(a, [a], "s", [MimeHeader("Bad Name", "v")]))))
    print(code(mime_build(draft(a, [a], "s", [MimeHeader("Bcc", "hidden@example.com")]))))
    match mime_new_message_id("example.com"):
        Ok(id):
            print(int_to_text(len(id)))
        Err(problem):
            print(problem.code)
    match mime_new_message_id("bad domain"):
        Ok(id):
            print("ok")
        Err(problem):
            print(problem.code)
    return 0
"#;
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let out = ok(&guion(&scratch.0, &["run", "main.gu"]));
    assert_eq!(
        out,
        "ok\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\nE_MIME_DRAFT\n46\nE_MIME_DRAFT\n"
    );
}

#[test]
fn mime_parse_refuses_only_a_missing_header_block_and_limits() {
    let scratch = Scratch::new("parse");
    let source = r#"import "std:mime"
import "std:encoding"
import "std:types"

fn code(data: Text, limits: MimeLimits) -> Text:
    match mime_parse(encoding_utf8_encode(data), limits):
        Ok(message):
            return "ok " + int_to_text(len(message.parts))
        Err(problem):
            return problem.code

fn main() -> Int:
    let d = mime_limits_default()
    print(code("", d))
    print(code("\r\nbody only\r\n", d))
    print(code("not a header line\r\n\r\nbody", d))
    print(code("Subject: x\r\n\r\nbody", d))
    print(code("Subject: x\r\n\r\nbody", MimeLimits(10, 1000, 1000, 100, 10)))
    print(code("A: 1\r\nB: 2\r\nC: 3\r\n\r\n", MimeLimits(1000, 2, 1000, 100, 10)))
    print(code("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\n1\r\n--b\r\n\r\n2\r\n--b--\r\n", MimeLimits(1000, 10, 1000, 2, 10)))
    match mime_addresses("\"unclosed <a@example.com>"):
        Ok(list):
            print("ok")
        Err(problem):
            print(problem.code)
    match mime_date("not a date"):
        Ok(instant):
            print("ok")
        Err(problem):
            print(problem.code)
    return 0
"#;
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let out = ok(&guion(&scratch.0, &["run", "main.gu"]));
    assert_eq!(
        out,
        "E_MIME_PARSE\nE_MIME_PARSE\nE_MIME_PARSE\nok 1\nE_MIME_LIMIT\nE_MIME_LIMIT\nE_MIME_LIMIT\nE_MIME_PARSE\nE_MIME_PARSE\n"
    );
}

/// Both examples run, need only the effects their file reads need, and docs/reference.md shows
/// each file and its output unchanged.
#[test]
fn the_examples_run_and_the_reference_shows_them() {
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/examples");
    let reference = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference.md"),
    )
    .unwrap();
    for (file, effects) in [
        ("xml_office.gu", r#"["filesystem.read","output.write"]"#),
        ("mime_message.gu", r#"["output.write"]"#),
    ] {
        let printed = ok(&guion(&examples, &["run", file]));
        let source = std::fs::read_to_string(examples.join(file)).unwrap();
        assert!(
            reference.contains(&format!("```guion\n{}\n```", source.trim_end())),
            "docs/reference.md must show language/examples/{file} unchanged"
        );
        assert!(
            reference.contains(&format!("```text\n{printed}```")),
            "docs/reference.md must show what {file} prints:\n{printed}"
        );
        let report = ok(&guion(&examples, &["inspect", "--json", file]));
        let report: guion_json::Value = guion_json::from_str(&report).unwrap();
        let required = guion_json::to_string(&report["required_effects"]).unwrap();
        assert_eq!(required, effects, "{file}");
    }
}
