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
