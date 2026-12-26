//! `guion test` over a directory: the allocation limit counts the bytes a file's tests have in use,
//! not the chunks the allocator took for earlier files (which it never returns). A test that passes
//! alone passes in a whole-package run; and one that goes over the limit alone goes over it after
//! other files ran, which freed space in those chunks that the test then uses again.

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
const CHURN: &str = r#"fn main() -> Int:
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

/// Keeps about 45 MB of small texts, over the 40 MB limit.
const HOLDS: &str = r#"import "std:text"

fn main() -> Int:
    return 0

fn test_b_holds_too_much() -> Unit:
    var items: List[Text] = []
    var at = 0
    while at < 500000:
        set items = list_push(items, "text number " + int_to_text(at))
        set at = at + 1
    assert(len(items) == 500000)
"#;

fn setup(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("guion.toml"), MANIFEST).unwrap();
    for (file, source) in files {
        std::fs::write(directory.join(file), source).unwrap();
    }
    directory
}

#[test]
fn a_test_over_the_limit_is_stopped_after_other_files_ran_too() {
    let directory = setup(
        "run-limit-over",
        &[("tests_a.gu", FIRST), ("tests_b.gu", HOLDS)],
    );
    let alone = guion(&directory, &["test", "tests_b.gu"]);
    let all = guion(&directory, &["test", "."]);
    let _ = std::fs::remove_dir_all(&directory);
    for run in [&alone, &all] {
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(!run.status.success(), "{shown}");
        assert!(shown.contains("R_ALLOCATION_LIMIT"), "{shown}");
    }
}

#[test]
fn a_file_is_not_charged_for_what_earlier_files_left_in_the_allocator() {
    let directory = setup("run-limit", &[("tests_a.gu", FIRST), ("tests_b.gu", CHURN)]);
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

/// Holds about 20 MB of texts of one size at a time, frees them, and goes on to the next size.
const CLASSES: &str = r#"import "std:text"

fn fill(width: Int, count: Int) -> Int:
    var piece = ""
    while len(piece) < width:
        set piece = piece + "x"
    var items: List[Text] = []
    var at = 0
    while at < count:
        set items = list_push(items, piece + int_to_text(at % 10))
        set at = at + 1
    return len(items)

fn main() -> Int:
    var total = 0
    var width = 8
    while width <= 200:
        set total = total + fill(width, 20000000 / (width + 48))
        set width = width + 24
    print(total)
    return 0
"#;

/// The limit is on what the process holds, so passing under it shows that memory freed by one size
/// served the next: kept apart by size, it came to about 10 times what is in use at any moment.
#[test]
fn memory_freed_by_one_size_of_value_serves_the_next() {
    let directory = setup("run-limit-classes", &[("main.gu", CLASSES)]);
    let run = guion(&directory, &["run", "main.gu"]);
    let _ = std::fs::remove_dir_all(&directory);
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.status.success(), "{shown}");
}

/// The same program keeping one text in 500, so that something lives in every chunk: the rest of
/// each chunk serves the sizes that follow, and the program stays inside the limit as the one
/// that keeps nothing does.
#[test]
fn a_program_that_keeps_one_value_in_every_chunk_reuses_the_rest() {
    let source = CLASSES
        .replace(
            "fn fill(width: Int, count: Int) -> Int:",
            "fn fill(width: Int, count: Int) -> List[Text]:",
        )
        .replace(
            "    return len(items)\n",
            "    var kept: List[Text] = []\n    set at = 0\n    while at < count:\n        set kept = list_push(kept, items[at])\n        set at = at + 500\n    return kept\n",
        )
        .replace(
            "    var total = 0\n    var width",
            "    var total: List[List[Text]] = []\n    var width",
        )
        .replace(
            "set total = total + fill(width, 20000000 / (width + 48))",
            "set total = list_push(total, fill(width, 20000000 / (width + 48)))",
        )
        .replace("print(total)", "print(len(total))");
    let directory = setup("run-limit-pinned", &[("main.gu", source.as_str())]);
    let run = guion(&directory, &["run", "main.gu"]);
    let _ = std::fs::remove_dir_all(&directory);
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(run.status.success(), "{shown}");
    assert_eq!(shown.trim(), "9", "{shown}");
}

/// Eight tests of one file that each hold 24 MB for a while fit the 40 MB limit one at a time and
/// not together: a test that reaches the limit on memory its neighbours hold is run again alone.
/// One that goes over by itself still fails, and the report keeps declaration order.
#[test]
fn a_test_that_fits_alone_passes_beside_others_that_hold_memory() {
    let mut source = String::from("fn main() -> Int:\n    return 0\n");
    for number in 0..8 {
        source.push_str(&format!(
            "\nfn test_{number}_holds() -> Unit:\n    let block = array_i64_range(0, 3000000, 1)\n    var round = 0\n    var total = 0\n    while round < 60:\n        set total = total + array_size(array_i64_zeros([100000]))\n        set total = total + array_sum(block) - array_sum(block)\n        set round = round + 1\n    assert(total == 6000000)\n"
        ));
    }
    source.push_str("\nfn test_8_is_too_big() -> Unit:\n    let block = array_i64_range(0, 6000000, 1)\n    assert(array_size(block) == 6000000)\n");
    source.push_str("\nfn test_9_is_small() -> Unit:\n    assert(true)\n");
    let directory = setup("run-limit-together", &[("tests_a.gu", &source)]);
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", "tests_a.gu", "--json"])
        .env("GUION_TEST_JOBS", "8")
        .current_dir(&directory)
        .output()
        .expect("guion starts");
    let _ = std::fs::remove_dir_all(&directory);
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(shown.contains("\"passed\":9"), "{shown}");
    assert!(shown.contains("\"failed\":1"), "{shown}");
    assert!(shown.contains("R_ALLOCATION_LIMIT"), "{shown}");
    let places: Vec<usize> = (0..10)
        .map(|number| shown.find(&format!("\"test_{number}_")).expect("reported"))
        .collect();
    assert!(places.windows(2).all(|pair| pair[0] < pair[1]), "{shown}");
}
