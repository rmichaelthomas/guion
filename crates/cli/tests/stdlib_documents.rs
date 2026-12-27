//! `std:pdf`'s reader, `std:document` and `std:image` from Guion programs
//! (evaluation/development/documents). The formats themselves are tested in their crates.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("guion-documents-{name}-{}", std::process::id()));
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

fn guion(dir: &Path, args: &[&str]) -> String {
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

fn expected(name: &str) -> String {
    std::fs::read_to_string(
        root()
            .join("evaluation/development/documents/expected")
            .join(name),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

#[test]
fn what_std_pdf_writes_it_reads_back() {
    let scratch = Scratch::new("pdf");
    scratch.copy("evaluation/development/documents/pdf_roundtrip.gu");
    scratch.copy("language/conformance/font/fixture.ttf");
    let report = guion(&scratch.0, &["run", "pdf_roundtrip.gu", "fixture.ttf"]);
    assert_eq!(report, expected("pdf_roundtrip.txt"));
}

#[test]
fn std_image_reads_changes_and_writes_pictures() {
    let scratch = Scratch::new("image");
    scratch.copy("evaluation/development/documents/image_read.gu");
    std::fs::create_dir(scratch.0.join("image")).unwrap();
    let files = ["basi6a08.png", "baseline420.jpg", "still.gif", "lzw.tif"];
    for file in files {
        std::fs::copy(
            root()
                .join("evaluation/development/documents/image")
                .join(file),
            scratch.0.join("image").join(file),
        )
        .unwrap();
    }
    let paths: Vec<String> = files.iter().map(|f| format!("image/{f}")).collect();
    let mut args = vec!["run", "image_read.gu"];
    args.extend(paths.iter().map(String::as_str));
    assert_eq!(guion(&scratch.0, &args), expected("image_read.txt"));
}

#[test]
fn std_document_reads_each_office_format() {
    let scratch = Scratch::new("office");
    scratch.copy("evaluation/development/documents/office_read.gu");
    std::fs::create_dir(scratch.0.join("office")).unwrap();
    let files = [
        "a.docx",
        "a.pptx",
        "a.odt",
        "a.ods",
        "a.odp",
        "t.docx",
        "t.odt",
        "t.rtf",
        "t.doc",
        "marks.docx",
        "marks.odt",
        "poi-61586.doc",
        "poi-word6.doc",
        "poi-word95.doc",
        "styles.doc",
    ];
    for file in files {
        std::fs::copy(
            root()
                .join("evaluation/development/documents/office")
                .join(file),
            scratch.0.join("office").join(file),
        )
        .unwrap();
    }
    let paths: Vec<String> = files.iter().map(|f| format!("office/{f}")).collect();
    let mut args = vec!["run", "office_read.gu"];
    args.extend(paths.iter().map(String::as_str));
    assert_eq!(guion(&scratch.0, &args), expected("office_read.txt"));
}

#[test]
fn std_document_writes_docx_and_odt() {
    let scratch = Scratch::new("office-write");
    scratch.copy("evaluation/development/documents/office_write.gu");
    std::fs::create_dir(scratch.0.join("image")).unwrap();
    std::fs::copy(
        root().join("evaluation/development/documents/image/basi6a08.png"),
        scratch.0.join("image/basi6a08.png"),
    )
    .unwrap();
    let report = guion(&scratch.0, &["run", "office_write.gu"]);
    assert_eq!(report, expected("office_write.txt"));
    // What it wrote, `document_read` reads as it reads any other file.
    for file in ["made.docx", "made.odt"] {
        assert!(scratch.0.join(file).is_file(), "{file}");
    }
}

#[test]
fn std_workbook_writes_and_reads_workbooks() {
    let scratch = Scratch::new("workbook");
    scratch.copy("evaluation/development/documents/workbook.gu");
    let report = guion(&scratch.0, &["run", "workbook.gu"]);
    assert_eq!(report, expected("workbook.txt"));
}

#[test]
fn the_ledger_example_runs() {
    let scratch = Scratch::new("ledger");
    scratch.copy("language/examples/workbook_ledger.gu");
    let report = guion(&scratch.0, &["run", "workbook_ledger.gu"]);
    assert!(report.contains("  E4 =SUM(E2:E3)\n"), "{report}");
    assert!(scratch.0.join("ledger.xlsx").is_file());
}
