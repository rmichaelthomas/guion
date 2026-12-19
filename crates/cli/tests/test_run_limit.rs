//! `guion test` over a directory: the allocation limit counts what a file's tests hold, not what the
//! files tested before them left in the allocator's chunks (which are never returned), so a test
//! that passes alone passes in a whole-package run.

use std::path::Path;
use std::process::{Command, Output};

fn guion(directory: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(directory)
        .output()
        .expect("guion starts")
}

const MANIFEST: &str = "[project]\nname = \"limit-per-file\"\nversion = \"0.1.0\"\nentry = \"tests_a.gu\"\n\n[runtime]\nallocation_limit_bytes = 40000000\n";

/// Holds many small texts at once, so the allocator keeps their chunks when the test is over.
const FIRST: &str = r#"import "std:text"

fn main() -> Int:
    return 0

fn test_a_fills_small_chunks() -> Unit:
    var items: List[Text] = []
    var at = 0
    while at < 330000:
        set items = list_push(items, "text number " + int_to_text(at))
        set at = at + 1
    assert(len(items) == 330000)
"#;

/// Charges more than the limit in all, one block at a time, and holds little at any moment.
const SECOND: &str = r#"fn main() -> Int:
    return 0

fn test_b_churns_blocks() -> Unit:
    var round = 0
    var total = 0
    while round < 40:
        let block = array_i64_zeros([500000])
        set total = total + array_size(block)
        set round = round + 1
    assert(total == 20000000)
"#;

#[test]
fn a_file_is_not_charged_for_what_earlier_files_left_in_the_allocator() {
    let directory = std::env::temp_dir().join(format!("guion-run-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("guion.toml"), MANIFEST).unwrap();
    std::fs::write(directory.join("tests_a.gu"), FIRST).unwrap();
    std::fs::write(directory.join("tests_b.gu"), SECOND).unwrap();
    let alone = guion(&directory, &["test", "tests_b.gu"]);
    let all = guion(&directory, &["test", "."]);
    let _ = std::fs::remove_dir_all(&directory);
    assert!(
        alone.status.success(),
        "{}",
        String::from_utf8_lossy(&alone.stdout)
    );
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&all.stdout),
        String::from_utf8_lossy(&all.stderr)
    );
    assert!(all.status.success(), "{shown}");
    assert!(shown.contains("test_b_churns_blocks"), "{shown}");
}
