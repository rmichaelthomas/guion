//! `std:imap`, `std:smtp`, `std:mbox`, `std:vcard`, `std:pst`, `calendar_parse_full` and
//! `fs_read_range`: transcripts of real servers cut at every byte, a thousand mailboxes against a
//! plain reader, and address books, calendars and Outlook files against the output that was checked
//! by hand and, for Outlook files, with `readpst` (`pst_check.py`).
//!
//! The programs, samples and expected output live in evaluation/development/mail. Python is
//! `$GUION_TEST_PYTHON`, else `python3`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn mail_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/mail")
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-mail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn copy(&self, file: &str) {
        let target = self.0.join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(mail_dir().join(file), target).unwrap();
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> String {
    text(
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(dir)
            .env("GUION_NO_PROMPT", "1")
            .output()
            .expect("guion starts"),
    )
}

fn python(script: &str, args: &[&str]) -> String {
    let python = std::env::var("GUION_TEST_PYTHON").unwrap_or_else(|_| "python3".to_owned());
    text(
        Command::new(python)
            .arg("-I")
            .arg(mail_dir().join(script))
            .args(args)
            .output()
            .expect("python starts"),
    )
}

fn text(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn expect(name: &str, actual: &str) {
    let expected = std::fs::read_to_string(mail_dir().join("expected").join(name)).unwrap();
    let differs = expected
        .lines()
        .zip(actual.lines())
        .find(|(left, right)| left != right);
    assert!(expected == actual, "{name} differs: {differs:?}");
}

#[test]
fn servers_answers_read_the_same_however_they_are_cut() {
    let scratch = Scratch::new("transcripts");
    scratch.copy("play.gu");
    let mut names: Vec<String> = std::fs::read_dir(mail_dir().join("transcripts"))
        .unwrap()
        .map(|entry| {
            format!(
                "transcripts/{}",
                entry.unwrap().file_name().to_string_lossy()
            )
        })
        .collect();
    names.sort();
    assert!(names.len() >= 43, "{} transcripts", names.len());
    let mut args = vec!["run", "play.gu"];
    for name in &names {
        scratch.copy(name);
        args.push(name);
    }
    let output = guion(&scratch.0, &args);
    assert!(!output.contains("DIFFERS"), "{output}");
    expect("transcripts.txt", &output);
}

#[test]
fn mailboxes_agree_with_a_plain_reader() {
    let scratch = Scratch::new("mbox");
    scratch.copy("mbox_dump.gu");
    let report = python(
        "mbox_check.py",
        &[
            env!("CARGO_BIN_EXE_guion"),
            scratch.0.to_str().unwrap(),
            "60",
        ],
    );
    assert!(report.contains("mailboxes: 60; different: 0"), "{report}");
}

#[test]
fn address_books_and_calendars_are_read_in_full() {
    let scratch = Scratch::new("cards");
    for file in [
        "vcard_dump.gu",
        "calendar_dump.gu",
        "samples/four-forms.vcf",
        "samples/utf-16.vcf",
        "samples/calendar.ics",
    ] {
        scratch.copy(file);
    }
    for (program, sample, name) in [
        ("vcard_dump.gu", "samples/four-forms.vcf", "four-forms.txt"),
        ("vcard_dump.gu", "samples/utf-16.vcf", "utf-16.txt"),
        ("calendar_dump.gu", "samples/calendar.ics", "calendar.txt"),
    ] {
        expect(name, &guion(&scratch.0, &["run", program, sample]));
    }
}

#[test]
fn outlook_files_are_read_and_damage_is_named() {
    let scratch = Scratch::new("pst");
    scratch.copy("pst_dump.gu");
    scratch.copy("rtf_check.gu");
    expect("rtf.txt", &guion(&scratch.0, &["run", "rtf_check.gu"]));
    for name in [
        "sample1",
        "sample2",
        "submessage",
        "test_ansi",
        "test_unicode",
        "made-items",
    ] {
        let file = format!("pst/{name}.pst");
        scratch.copy(&file);
        expect(
            &format!("{name}.txt"),
            &guion(&scratch.0, &["run", "pst_dump.gu", &file]),
        );
        let path = mail_dir().join(&file);
        let report = python(
            "fuzz.py",
            &[
                env!("CARGO_BIN_EXE_guion"),
                "damage",
                "0",
                "0",
                path.to_str().unwrap(),
            ],
        );
        expect(&format!("{name}-damaged.txt"), &report);
    }
}

/// A short run of each parser on mutated samples; mail-import-verification.md has the long one.
#[test]
fn mutated_samples_stop_no_parser() {
    let files: Vec<String> = ["sample1", "sample2", "submessage", "test_unicode"]
        .iter()
        .map(|name| {
            mail_dir()
                .join(format!("pst/{name}.pst"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for kind in ["imap", "smtp", "mbox", "vcard", "calendar", "rtf", "pst"] {
        let mut args = vec![env!("CARGO_BIN_EXE_guion"), kind, "1", "5"];
        if kind == "pst" {
            args.extend(files.iter().map(String::as_str));
        }
        let report = python("fuzz.py", &args);
        assert!(report.contains("none stopped it"), "{report}");
    }
}

#[test]
fn a_file_is_read_by_ranges() {
    let scratch = Scratch::new("range");
    std::fs::write(scratch.0.join("ten.txt"), "0123456789").unwrap();
    std::fs::write(
        scratch.0.join("range.gu"),
        r#"import "std:fs"

fn show(start: Int, length: Int, path: Text = "ten.txt") -> Unit:
    match fs_read_range(path, start, length):
        Ok(data):
            print("[" + text_from_bytes_lossy(data) + "]")
        Err(problem):
            print(file_error_code(problem))

fn main() -> Int:
    show(2, 3)
    show(8, 10)
    show(10, 1)
    show(50, 1)
    show(0, 0)
    show(-1, 1)
    show(0, -1)
    show(0, 1, "absent")
    return 0
"#,
    )
    .unwrap();
    assert_eq!(
        guion(&scratch.0, &["run", "range.gu"]),
        "[234]\n[89]\n[]\n[]\n[]\nR_FILE_READ\nR_FILE_READ\nR_FILE_NOT_FOUND\n"
    );
}

/// The example runs with no effect but printing, and docs/reference.md shows it and its output.
#[test]
fn the_example_runs_and_the_reference_shows_it() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let reference = std::fs::read_to_string(root.join("docs/reference.md")).unwrap();
    let examples = root.join("language/examples");
    let source = std::fs::read_to_string(examples.join("mail_session.gu")).unwrap();
    let printed = guion(&examples, &["run", "mail_session.gu"]);
    assert!(reference.contains(&format!("```guion\n{}\n```", source.trim_end())));
    assert!(reference.contains(&format!("```text\n{printed}```")));
    let report = guion(&examples, &["inspect", "--json", "mail_session.gu"]);
    let report: guion_json::Value = guion_json::from_str(&report).unwrap();
    assert_eq!(
        guion_json::to_string(&report["required_effects"]).unwrap(),
        r#"["output.write"]"#
    );
}
