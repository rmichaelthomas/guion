//! `std:font`, `std:pdf`, `std:cms`, `std:qr` and `std:hyphen` (written in Guion): the known
//! answers, round trips and malformed-input checks of `language/conformance/write_foundations.gu`.
//!
//! The checks against outside tools (fontTools, qpdf, veraPDF, OpenSSL, zbarimg and pyphen) are the
//! `crosscheck` scripts beside it in `language/conformance/{font,pdf,cms,qr,hyphen}`; they are run,
//! never vendored, and their last results are in `write-foundations-verification.md`.

use std::path::PathBuf;
use std::process::Command;

fn conformance() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/conformance")
}

#[test]
fn write_foundations_conformance_passes() {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", "write_foundations.gu"])
        .current_dir(conformance())
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("tests passed"), "{stdout}");
}

#[test]
fn the_shipped_hyphenation_patterns_are_listed_with_their_licences() {
    // Every pattern set in the index has its patterns and its licence text, and nothing else is there.
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib/hyphen_patterns");
    let index = std::fs::read_to_string(dir.join("index.txt")).unwrap();
    let mut tags = Vec::new();
    for line in index
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
    {
        let tag = line.split(' ').next().unwrap().to_owned();
        assert!(
            dir.join(format!("hyph-{tag}.pat.txt")).is_file(),
            "{tag} patterns"
        );
        assert!(
            dir.join(format!("hyph-{tag}.lic.txt")).is_file(),
            "{tag} licence"
        );
        tags.push(tag);
    }
    assert!(tags.len() >= 50, "{} sets", tags.len());
    let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
    for tag in &tags {
        assert!(readme.contains(&format!("| {tag} |")), "README lists {tag}");
    }
    for entry in std::fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name == "index.txt" || name == "README.md" {
            continue;
        }
        let tag = name
            .trim_start_matches("hyph-")
            .trim_end_matches(".pat.txt")
            .trim_end_matches(".hyp.txt")
            .trim_end_matches(".lic.txt");
        assert!(tags.iter().any(|t| t == tag), "{name} is not in the index");
    }
}
