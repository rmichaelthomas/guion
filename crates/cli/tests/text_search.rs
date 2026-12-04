//! `text_contains` and `text_index_of` in `std:text`: scalar-index search built on `text_find`,
//! checked against `text_find` on every case, natively.

use std::path::PathBuf;
use std::process::Command;

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PROGRAM: &str = r#"import "std:text"

fn flag(value: Bool) -> Text:
    if value:
        return "true"
    return "false"

fn show(value: Text, needle: Text) -> Text:
    let found = text_find(value, needle, 0)
    var index = "none"
    match text_index_of(value, needle):
        Some(at):
            set index = int_to_text(at)
        None:
            set index = "none"
    var agrees = "ok"
    if text_contains(value, needle) != (found >= 0):
        set agrees = "CONTAINS-DISAGREES"
    if found >= 0 and index != int_to_text(found):
        set agrees = "INDEX-DISAGREES"
    if found < 0 and index != "none":
        set agrees = "INDEX-DISAGREES"
    return flag(text_contains(value, needle)) + ":" + index + ":" + int_to_text(found) + ":" + agrees

fn main() -> Int:
    print(show("banana", "ban") + "|" + show("banana", "nan") + "|" + show("banana", "ana") + "|" + show("banana", "a") + "|" + show("banana", "x") + "|" + show("banana", "") + "|" + show("", "") + "|" + show("", "a") + "|" + show("ab", "abc") + "|" + show("banana", "nana") + "|" + show("banana", "bananas") + "|" + show("naïve café", "é") + "|" + show("naïve café", "café") + "|" + show("naïve café", "ïve") + "|" + show("a🙂b🙂c", "🙂c") + "|" + show("a🙂b🙂c", "b🙂") + "|" + show("ïïx", "x") + "|" + show("ïïx", "ïx"))
    return 0
"#;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scratch = Scratch(dir);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Each case is `contains:index-of:text_find:agreement`. The cases are: a match at the start, in
/// the middle and at the end; no match; an empty needle; an empty value; an empty value and
/// needle; a needle longer than the value; a multi-scalar needle; and text where byte and scalar
/// indexes differ (`ï`, `é`, an emoji).
#[test]
fn contains_and_index_of_agree_with_text_find() {
    let out = run("text-search", PROGRAM);
    assert_eq!(
        out,
        "true:0:0:ok|true:2:2:ok|true:1:1:ok|true:1:1:ok|false:none:-1:ok|true:0:0:ok|true:0:0:ok|false:none:-1:ok|false:none:-1:ok|true:2:2:ok|false:none:-1:ok|true:9:9:ok|true:6:6:ok|true:2:2:ok|true:3:3:ok|true:2:2:ok|true:2:2:ok|true:1:1:ok\n"
    );
}

#[test]
fn text_find_start_past_the_end_still_traps() {
    let source = "fn main() -> Int:\n    print(text_find(\"banana\", \"an\", 7))\n    return 0\n";
    let dir = std::env::temp_dir().join(format!("guion-find-trap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scratch = Scratch(dir);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("R_INDEX_BOUNDS"));
}
