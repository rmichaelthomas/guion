//! The complete `std:unicode` (artifact format 103) run end to end through the compiler and the VM, and the
//! format gate on its instructions.

#[path = "common/older_ops.rs"]
mod older_ops;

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

fn guion(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn stdout_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = guion(&scratch, &["run", "main.gu"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const PROGRAM: &str = r#"import "std:unicode"
import "std:types"

fn show(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn flag(result: Result[Bool, StdError]) -> Text:
    match result:
        Ok(value):
            if value:
                return "yes"
            return "no"
        Err(problem):
            return "ERR " + problem.code

fn number(result: Result[Int, StdError]) -> Text:
    match result:
        Ok(value):
            return int_to_text(value)
        Err(problem):
            return "ERR " + problem.code

fn main() -> Int:
    print(unicode_upper_in("istanbul", "tr") + " " + unicode_lower("ΑΣ") + " " + unicode_title("hello world"))
    print(unicode_casefold("Straße") + " " + unicode_casefold_turkic("I"))
    print(int_to_text(len(unicode_graphemes("e\u{301}x"))) + " " + int_to_text(len(unicode_words("one two"))) + " " + int_to_text(len(unicode_sentences("A. B."))))
    print(int_to_text(unicode_width("日本a")))
    print(show(unicode_category(65)) + " " + show(unicode_script(0x41)) + " " + flag(unicode_property(0x41, "alphabetic")))
    print(show(unicode_name(0x41)) + " " + show(unicode_lookup("LATIN SMALL LETTER A")))
    print(number(unicode_compare("a", "B", "en")) + " " + number(unicode_compare("z", "ä", "sv")) + " " + number(unicode_compare("a2", "a10", "en-u-kn-true")))
    print(show(unicode_name(-1)) + " " + number(unicode_compare("a", "b", "xx-nowhere")) + " " + show(unicode_normalize("a", "nfx")))
    print(unicode_version() + " " + int_to_text(len(unicode_locales())))
    print(flag(Ok(unicode_caseless_equal("Straße", "STRASSE"))))
    print(show(unicode_numeric(0xBD)) + " " + show(unicode_east_asian_width(0x65E5)) + " " + show(unicode_property_value(0x41, "word_break")))
    print(text_join_native(unicode_wrap("the quick brown fox jumps over", 10), "|"))
    print(text_join_native(unicode_wrap("日本語のテキスト abc\nnext", 8), "|"))
    print(text_join_native(unicode_wrap("abcdefghijkl", 5), "|"))
    print(int_to_text(len(unicode_line_breaks("a b-c d"))) + " " + int_to_text(len(unicode_mandatory_breaks("a\nb\n"))) + " " + int_to_text(len(unicode_grapheme_breaks("e\u{301}x"))))
    return 0
"#;

#[test]
fn the_complete_std_unicode_runs() {
    let out = stdout_of("unicode-run", PROGRAM);
    let expected = "İSTANBUL ας Hello World\nstrasse ı\n2 3 2\n5\nLu Latin yes\nLATIN CAPITAL LETTER A a\n-1 -1 -1\nERR E_UNICODE_CODE_POINT -1 ERR E_NORMALIZATION_FORM\n18.0.0 115\nyes\n1/2 W ALetter\nthe quick|brown fox|jumps over\n日本語の|テキスト|abc|next\nabcde|fghij|kl\n4 2 2\n";
    assert_eq!(out, expected);
}

/// The artifact stamped one format below 103 is `E_ARTIFACT_VERSION` on write and on read.
#[test]
fn the_new_instructions_need_format_103() {
    use guion_model::Artifact;
    let scratch = Scratch::new("unicode-gate");
    std::fs::write(scratch.0.join("main.gu"), PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = guion(
        &scratch,
        &["build", "main.gu", "--output", built.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
    assert!(artifact.format_version >= 103);
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|i| matches!(i.op, guion_model::Op::UnicodeCompare))));
    artifact.format_version = 102;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&102u32.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// Format 106 added a label count to every record field. A test that patches an older format
/// number into a current artifact's header first re-encodes the body at format 105, the layout
/// the older formats share, so only the instruction gate it tests can refuse it.
fn before_labels(bytes: &[u8]) -> Vec<u8> {
    let mut artifact = guion_model::Artifact::from_bytes(bytes).expect("a current artifact");
    older_ops::replace_newer_ops(&mut artifact);
    artifact.format_version = 105;
    artifact
        .to_bytes()
        .expect("no labels and nothing newer than format 105")
}
