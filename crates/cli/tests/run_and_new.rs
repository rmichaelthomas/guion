//! `guion run PATH -- ARGS` keeps the separator to itself, and `guion new` takes an empty folder.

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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_separator_after_the_path_is_not_an_argument() {
    let scratch = Scratch::new("run-separator");
    std::fs::write(
        scratch.0.join("main.gu"),
        "fn main() -> Int:\n    for argument in args():\n        print(\"<\" + argument + \">\")\n    return 0\n",
    )
    .unwrap();
    for (given, expected) in [
        (vec!["--", "x", "y"], "<x>\n<y>\n"),
        (vec!["x", "y"], "<x>\n<y>\n"),
        (vec!["--"], ""),
        // Only the separator itself: a later `--` belongs to the program.
        (vec!["--", "--", "x"], "<-->\n<x>\n"),
        (vec!["x", "--", "y"], "<x>\n<-->\n<y>\n"),
    ] {
        let mut args = vec!["run", "main.gu"];
        args.extend(&given);
        let output = guion(&scratch, &args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stdout), expected, "{given:?}");
    }
}

#[test]
fn new_takes_an_empty_folder_and_refuses_a_full_one() {
    let scratch = Scratch::new("new-empty");
    std::fs::create_dir(scratch.0.join("made")).unwrap();
    std::fs::create_dir(scratch.0.join("shared")).unwrap();
    for args in [vec!["new", "made"], vec!["new", "--lib", "shared"]] {
        let output = guion(&scratch, &args);
        assert!(output.status.success(), "{}", text(&output.stderr));
    }
    assert!(scratch.0.join("made/src/main.gu").is_file());
    assert!(scratch.0.join("shared/src/lib.gu").is_file());
    // The folder a program is standing in, when it is empty.
    let here = Scratch::new("new-here");
    let output = guion(&here, &["new", "."]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let manifest = std::fs::read_to_string(here.0.join("guion.toml")).unwrap();
    assert!(manifest.contains("name = \"guion-new-here-"), "{manifest}");

    std::fs::create_dir(scratch.0.join("full")).unwrap();
    std::fs::write(scratch.0.join("full/notes.txt"), "keep").unwrap();
    std::fs::write(scratch.0.join("file"), "keep").unwrap();
    for (args, say) in [
        (vec!["new", "full"], "folder is not empty"),
        (vec!["new", "--lib", "full"], "folder is not empty"),
        (vec!["new", "file"], "is not a folder"),
    ] {
        let output = guion(&scratch, &args);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            text(&output.stderr).contains(say),
            "{}",
            text(&output.stderr)
        );
    }
    assert!(!scratch.0.join("full/guion.toml").exists());
}

#[test]
fn lint_leaves_an_underscore_name_alone() {
    let dir = std::env::temp_dir().join(format!("guion-lint-underscore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("main.gu"),
        "fn main() -> Int:\n    let _dropped = 1\n    let kept = 2\n    return 0\n",
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["lint", "main.gu"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("`kept` is never used"), "{said}");
    assert!(!said.contains("_dropped"), "{said}");
}
