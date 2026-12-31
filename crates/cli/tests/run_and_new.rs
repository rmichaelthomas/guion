//! `guion run PATH -- ARGS` keeps the separator to itself, and `guion new` takes a folder that
//! is there already.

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
fn new_takes_an_empty_folder_and_a_library_refuses_a_full_one() {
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
fn new_sets_up_a_project_in_a_folder_that_has_files() {
    let scratch = Scratch::new("new-in-place");
    std::fs::write(scratch.0.join("brief.md"), "keep").unwrap();
    std::fs::write(scratch.0.join("README.md"), "mine").unwrap();
    let output = guion(&scratch, &["new", "."]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("wrote guion.toml and src/main.gu"));
    assert_eq!(read(&scratch, "brief.md"), "keep");
    assert_eq!(read(&scratch, "README.md"), "mine");
    assert!(read(&scratch, "guion.toml").contains("entry = \"src/main.gu\""));
    let output = guion(&scratch, &["test"]);
    assert!(output.status.success(), "{}", text(&output.stderr));

    // A second time there is a manifest, and nothing is written.
    let manifest = read(&scratch, "guion.toml");
    std::fs::remove_file(scratch.0.join("src/main.gu")).unwrap();
    let output = guion(&scratch, &["new", "."]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("already has a guion.toml"),
        "{}",
        text(&output.stderr)
    );
    assert_eq!(read(&scratch, "guion.toml"), manifest);
    assert!(!scratch.0.join("src/main.gu").exists());

    // A source file that is there is kept, and a folder may be named.
    std::fs::create_dir_all(scratch.0.join("has-code/src")).unwrap();
    std::fs::write(scratch.0.join("has-code/src/main.gu"), "# mine\n").unwrap();
    let output = guion(&scratch, &["new", "has-code"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("kept the src/main.gu"));
    assert_eq!(read(&scratch, "has-code/src/main.gu"), "# mine\n");
    assert!(read(&scratch, "has-code/guion.toml").contains("name = \"has-code\""));

    // `src` as a file leaves the folder as it was.
    std::fs::create_dir(scratch.0.join("odd")).unwrap();
    std::fs::write(scratch.0.join("odd/src"), "keep").unwrap();
    let output = guion(&scratch, &["new", "odd"]);
    assert!(!output.status.success());
    assert!(!scratch.0.join("odd/guion.toml").exists());
    assert_eq!(read(&scratch, "odd/src"), "keep");
}

fn read(scratch: &Scratch, path: &str) -> String {
    std::fs::read_to_string(scratch.0.join(path)).unwrap()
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
