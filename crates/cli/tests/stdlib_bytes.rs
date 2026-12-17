//! `bytes_find`, `bytes_find_last`, `bytes_find_any` and `bytes_count` (artifact format 109) and
//! `std:bytes`, which gives the std:text search and cutting names to byte strings.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts")
}

fn stdout_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    let output = run(&scratch, source);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn failure_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    let output = run(&scratch, source);
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const PRELUDE: &str = "fn b(text: Text) -> Bytes:\n    return bytes_from_text(text)\n\n";

fn program(body: &str) -> String {
    format!("{PRELUDE}fn main() -> Unit:\n{body}")
}

#[test]
fn bytes_find_returns_the_first_match_at_or_after_start() {
    let out = stdout_of(
        "bytes-find",
        &program(
            "    let d = b(\"abcabcab\")\n    print(bytes_find(d, b(\"ab\"), 0))\n    print(bytes_find(d, b(\"ab\"), 1))\n    print(bytes_find(d, b(\"ab\"), 4))\n    print(bytes_find(d, b(\"ab\"), 7))\n    print(bytes_find(d, b(\"ca\"), 0))\n    print(bytes_find(d, b(\"zz\"), 0))\n    print(bytes_find(d, b(\"abcabcabc\"), 0))\n    print(bytes_find(d, b(\"b\"), 8))\n    print(bytes_find(b(\"\"), b(\"a\"), 0))\n",
        ),
    );
    assert_eq!(out, "0\n3\n6\n-1\n2\n-1\n-1\n-1\n-1\n");
}

#[test]
fn an_empty_needle_matches_at_the_start_and_a_bad_start_is_an_error() {
    let out = stdout_of(
        "bytes-find-empty",
        &program(
            "    let d = b(\"abc\")\n    print(bytes_find(d, b(\"\"), 0))\n    print(bytes_find(d, b(\"\"), 2))\n    print(bytes_find(d, b(\"\"), 3))\n    print(bytes_find(b(\"\"), b(\"\"), 0))\n",
        ),
    );
    assert_eq!(out, "0\n2\n3\n0\n");
    let past = failure_of(
        "bytes-find-past",
        &program("    print(bytes_find(b(\"abc\"), b(\"a\"), 4))\n"),
    );
    assert!(past.contains("R_INDEX_BOUNDS"), "{past}");
    let past_empty = failure_of(
        "bytes-find-past-empty",
        &program("    print(bytes_find(b(\"abc\"), b(\"\"), 4))\n"),
    );
    assert!(past_empty.contains("R_INDEX_BOUNDS"), "{past_empty}");
    let negative = failure_of(
        "bytes-find-negative",
        &program("    print(bytes_find(b(\"abc\"), b(\"a\"), -1))\n"),
    );
    assert!(negative.contains("R_INDEX_INVALID"), "{negative}");
}

#[test]
fn bytes_find_last_finds_the_last_match_that_ends_at_or_before_end() {
    let out = stdout_of(
        "bytes-find-last",
        &program(
            "    let d = b(\"abcabcab\")\n    print(bytes_find_last(d, b(\"ab\"), 8))\n    print(bytes_find_last(d, b(\"ab\"), 7))\n    print(bytes_find_last(d, b(\"ab\"), 5))\n    print(bytes_find_last(d, b(\"ab\"), 1))\n    print(bytes_find_last(d, b(\"abc\"), 8))\n    print(bytes_find_last(d, b(\"abc\"), 5))\n    print(bytes_find_last(d, b(\"zz\"), 8))\n    print(bytes_find_last(d, b(\"\"), 8))\n    print(bytes_find_last(d, b(\"\"), 3))\n    print(bytes_find_last(d, b(\"\"), 0))\n    print(bytes_find_last(b(\"\"), b(\"a\"), 0))\n    print(bytes_find_last(b(\"aaaa\"), b(\"aa\"), 4))\n",
        ),
    );
    assert_eq!(out, "6\n3\n3\n-1\n3\n0\n-1\n8\n3\n0\n-1\n2\n");
    let past = failure_of(
        "bytes-find-last-past",
        &program("    print(bytes_find_last(b(\"abc\"), b(\"a\"), 4))\n"),
    );
    assert!(past.contains("R_INDEX_BOUNDS"), "{past}");
    let negative = failure_of(
        "bytes-find-last-negative",
        &program("    print(bytes_find_last(b(\"abc\"), b(\"\"), -1))\n"),
    );
    assert!(negative.contains("R_INDEX_INVALID"), "{negative}");
}

#[test]
fn bytes_find_any_takes_any_byte_of_the_set_with_any_set_size() {
    let out = stdout_of(
        "bytes-find-any",
        &program(
            "    let d = b(\"hello, world; x\")\n    print(bytes_find_any(d, b(\",\"), 0))\n    print(bytes_find_any(d, b(\",;\"), 7))\n    print(bytes_find_any(d, b(\"xz;\"), 0))\n    print(bytes_find_any(d, b(\"xyzw\"), 0))\n    print(bytes_find_any(d, b(\"zzzzz\"), 0))\n    print(bytes_find_any(d, b(\"\"), 0))\n    print(bytes_find_any(d, b(\"h\"), 1))\n    print(bytes_find_any(d, b(\"x\"), 14))\n    print(bytes_find_any(d, b(\"x\"), 15))\n    print(bytes_find_any(b(\"\"), b(\"x\"), 0))\n",
        ),
    );
    assert_eq!(out, "5\n12\n12\n7\n-1\n-1\n-1\n14\n-1\n-1\n");
    let past = failure_of(
        "bytes-find-any-past",
        &program("    print(bytes_find_any(b(\"abc\"), b(\"\"), 4))\n"),
    );
    assert!(past.contains("R_INDEX_BOUNDS"), "{past}");
    let negative = failure_of(
        "bytes-find-any-negative",
        &program("    print(bytes_find_any(b(\"abc\"), b(\"a\"), -2))\n"),
    );
    assert!(negative.contains("R_INDEX_INVALID"), "{negative}");
}

#[test]
fn bytes_count_counts_matches_that_do_not_overlap() {
    let out = stdout_of(
        "bytes-count",
        &program(
            "    print(bytes_count(b(\"aaaa\"), b(\"aa\")))\n    print(bytes_count(b(\"aaaaa\"), b(\"aa\")))\n    print(bytes_count(b(\"abcabc\"), b(\"abc\")))\n    print(bytes_count(b(\"abcabc\"), b(\"b\")))\n    print(bytes_count(b(\"abcabc\"), b(\"z\")))\n    print(bytes_count(b(\"abc\"), b(\"\")))\n    print(bytes_count(b(\"\"), b(\"\")))\n    print(bytes_count(b(\"\"), b(\"a\")))\n    print(bytes_count(b(\"ab\"), b(\"abc\")))\n",
        ),
    );
    assert_eq!(out, "2\n2\n2\n2\n0\n4\n1\n0\n0\n");
}

#[test]
fn the_searches_see_bytes_that_are_not_text() {
    let out = stdout_of(
        "bytes-binary",
        &program(
            "    let d = bytes_from_ints([0, 255, 0, 255, 254, 0])\n    print(bytes_find(d, bytes_from_ints([255, 254]), 0))\n    print(bytes_find_last(d, bytes_from_ints([0]), 6))\n    print(bytes_find_any(d, bytes_from_ints([254, 253]), 0))\n    print(bytes_count(d, bytes_from_ints([0])))\n",
        ),
    );
    assert_eq!(out, "3\n5\n4\n3\n");
}

#[test]
fn std_bytes_matches_the_std_text_functions_it_is_named_for() {
    let out = stdout_of(
        "std-bytes",
        "import \"std:bytes\"\nimport \"std:text\"\n\nfn b(text: Text) -> Bytes:\n    return bytes_from_text(text)\n\nfn show(parts: List[Bytes]) -> Text:\n    var out = \"\"\n    for part in parts:\n        set out = out + \"[\" + text_from_bytes_lossy(part) + \"]\"\n    return out\n\nfn same(left: Text, right: Text) -> Unit:\n    print(left == right)\n\nfn main() -> Unit:\n    for pair in [[\"a,b,,c,\", \",\"], [\"\", \",\"], [\"abc\", \"\"], [\"abc\", \"abc\"], [\"abcabc\", \"bc\"], [\",\", \",\"], [\"no delimiter\", \"zz\"]]:\n        let value = pair[0]\n        let needle = pair[1]\n        var expected = \"\"\n        for piece in text_split(value, needle):\n            set expected = expected + \"[\" + piece + \"]\"\n        same(show(bytes_split(b(value), b(needle))), expected)\n        same(text_from_bytes_lossy(bytes_replace(b(value), b(needle), b(\"<>\"))), text_replace(value, needle, \"<>\"))\n        print(bytes_contains(b(value), b(needle)) == text_contains(value, needle))\n        print(bytes_starts_with(b(value), b(needle)) == text_starts_with(value, needle))\n        print(bytes_ends_with(b(value), b(needle)) == text_ends_with(value, needle))\n        print(bytes_index_of(b(value), b(needle)) == text_index_of(value, needle))\n",
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 7 * 6, "{out}");
    assert!(lines.iter().all(|line| *line == "true"), "{out}");
}

#[test]
fn std_bytes_handles_non_text_bytes_and_overlaps_like_the_text_functions() {
    let out = stdout_of(
        "std-bytes-binary",
        "import \"std:bytes\"\n\nfn main() -> Unit:\n    let d = bytes_from_ints([1, 0, 2, 0, 0, 3])\n    let z = bytes_from_ints([0])\n    let parts = bytes_split(d, z)\n    print(len(parts))\n    print(bytes_to_ints(parts[2]))\n    print(bytes_to_ints(bytes_replace(d, bytes_from_ints([0, 0]), bytes_from_ints([9, 9, 9]))))\n    print(bytes_to_ints(bytes_replace(bytes_from_text(\"aaa\"), bytes_from_text(\"aa\"), bytes_from_text(\"b\"))))\n    print(bytes_index_of(d, bytes_from_ints([2, 0])))\n    print(bytes_index_of(d, bytes_from_ints([7])))\n    print(bytes_starts_with(d, bytes_from_ints([1, 0])))\n    print(bytes_ends_with(d, bytes_from_ints([0, 3])))\n    print(bytes_ends_with(d, bytes_from_ints([4, 0, 0, 3])))\n",
    );
    assert_eq!(
        out,
        "4\n[]\n[1, 0, 2, 9, 9, 9, 3]\n[98, 97]\nSome(2)\nNone\ntrue\ntrue\nfalse\n"
    );
}

#[test]
fn a_search_is_charged_as_one_instruction_whatever_the_size() {
    // As with text_find, the instruction is charged and the bytes it reads are not: fifty searches
    // of a megabyte fit a limit of a few thousand instructions.
    let scratch = Scratch::new("bytes-fuel");
    std::fs::write(
        scratch.0.join("guion.toml"),
        "[package]\nname = \"fuel\"\nversion = \"0.1.0\"\n[runtime]\ninstruction_limit = 3000\n",
    )
    .unwrap();
    let source = "fn main() -> Unit:\n    let d = bytes_join([bytes_from_ints([7]), bytes_from_text(\"needle\")])\n    var big = bytes_from_text(\"xxxxxxxxxxxxxxxx\")\n    var round = 0\n    while round < 16:\n        set big = bytes_join([big, big])\n        set round = round + 1\n    set big = bytes_join([big, d])\n    var total = 0\n    var index = 0\n    while index < 50:\n        set total = total + bytes_find(big, bytes_from_text(\"needle\"), 0)\n        set total = total + bytes_count(big, bytes_from_text(\"needle\"))\n        set total = total + bytes_find_last(big, bytes_from_text(\"needle\"), len(big))\n        set total = total + bytes_find_any(big, bytes_from_ints([7, 8]), 0)\n        set index = index + 1\n    print(total)\n";
    let output = run(&scratch, source);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // 1,048,583 bytes: the needle is at 1048577, the 7 at 1048576.
    let expected = 50 * (1_048_577 + 1 + 1_048_577 + 1_048_576);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        expected.to_string()
    );
}
