//! `calendar_write` and `vcard_write`: what they write reads back as the same value; and the day
//! arithmetic of std:time. The calendars are
//! the 2,800 recorded from the libical corpus (crates/runtime/tests/fixtures/libical-golden).

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-writers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn copy(&self, file: &str) {
        let name = Path::new(file).file_name().unwrap();
        std::fs::copy(root().join(file), self.0.join(name)).unwrap();
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[String]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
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
fn the_libical_calendars_come_back_the_same() {
    let scratch = Scratch::new("calendars");
    scratch.copy("evaluation/development/writers/calendar_roundtrip.gu");
    let packed = std::fs::read(
        root().join("crates/runtime/tests/fixtures/libical-golden/calendars.jsonl.zst"),
    )
    .unwrap();
    let lines =
        String::from_utf8(guion_vm_core::compress::zstd_decompress(&packed, 1 << 32).unwrap())
            .unwrap();
    let mut names = Vec::new();
    for line in lines.lines() {
        let record: guion_json::Value = guion_json::from_str(line).unwrap();
        // The size and event-count limit cases are not stored as text.
        let Some(input) = record["input"].as_str() else {
            continue;
        };
        if input.len() > 200_000 {
            continue;
        }
        let name = format!("{}.ics", names.len());
        std::fs::write(scratch.0.join(&name), input).unwrap();
        names.push(name);
    }
    let mut report = String::new();
    for group in names.chunks(400) {
        let mut args = vec!["run".to_owned(), "calendar_roundtrip.gu".to_owned()];
        args.extend(group.iter().cloned());
        report.push_str(&guion(&scratch.0, &args));
    }
    println!("{report}");
    let other: Vec<&str> = report
        .lines()
        .filter(|line| !line.starts_with("calendars: "))
        .collect();
    assert!(other.is_empty(), "{}", other.join("\n"));
}

#[test]
fn cards_come_back_the_same() {
    let scratch = Scratch::new("cards");
    for file in [
        "evaluation/development/writers/vcard_roundtrip.gu",
        "evaluation/development/mail/samples/four-forms.vcf",
        "evaluation/development/mail/samples/utf-16.vcf",
    ] {
        scratch.copy(file);
    }
    let args: Vec<String> = ["run", "vcard_roundtrip.gu", "four-forms.vcf", "utf-16.vcf"]
        .map(str::to_owned)
        .to_vec();
    let report = guion(&scratch.0, &args);
    assert_eq!(report.lines().count(), 1, "{report}");
    assert!(
        report.starts_with("cards written and read back: "),
        "{report}"
    );
}

#[test]
fn written_time_zones_agree_with_the_database() {
    let scratch = Scratch::new("zones");
    scratch.copy("evaluation/development/writers/calendar_zones.gu");
    let report = guion(
        &scratch.0,
        &["run".to_owned(), "calendar_zones.gu".to_owned()],
    );
    assert_eq!(report.lines().count(), 1, "{report}");
    assert!(report.starts_with("times checked: "), "{report}");
}

#[test]
fn days_of_the_calendar_are_counted_right() {
    let scratch = Scratch::new("days");
    scratch.copy("evaluation/development/writers/days.gu");
    let report = guion(&scratch.0, &["run".to_owned(), "days.gu".to_owned()]);
    assert_eq!(report.trim(), "wrong: 0", "{report}");
}
