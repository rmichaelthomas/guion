//! What people expect of the everyday commands: tests that need no `main`, running some of the
//! tests, whole projects formatted and linted, options that are refused rather than passed over,
//! and errors that say what went wrong.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root =
            std::env::temp_dir().join(format!("guion-everyday-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(root)
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        self.run_in(&self.0, args)
    }

    fn run_in(&self, directory: &Path, args: &[&str]) -> (bool, String, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(directory)
            .output()
            .expect("guion starts");
        (
            status.success(),
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PROJECT: &str = "[project]\nname = \"demo\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n";
const MAIN: &str = "import \"math.gu\"\n\nfn main() -> Int:\n    print(double(2))\n    return 0\n";
const TWO_TESTS: &str = "fn test_add() -> Unit:\n    assert(1 + 1 == 2)\n\nfn test_mul() -> Unit:\n    let a = 4\n    assert(a == 5)\n";

#[test]
fn a_file_of_tests_needs_no_main() {
    let folder = Folder::new(
        "nomain",
        &[(
            "a.gu",
            "pub fn one() -> Int:\n    return 1\n\nfn test_one() -> Unit:\n    assert(one() == 1)\n",
        )],
    );
    let (passed, stdout, stderr) = folder.run(&["test", "a.gu"]);
    assert!(passed, "{stderr}");
    assert_eq!(stdout, "ok test_one\n1 test passed\n");
    // Only testing lets it off: the file is still no program.
    let (passed, _, stderr) = folder.run(&["run", "a.gu"]);
    assert!(!passed && stderr.contains("E_ENTRY_MISSING"), "{stderr}");
}

#[test]
fn a_filter_runs_the_tests_whose_name_contains_it() {
    let folder = Folder::new("filter", &[("a.gu", TWO_TESTS)]);
    let (passed, stdout, stderr) = folder.run(&["test", "a.gu", "--filter", "add"]);
    assert!(passed, "{stderr}");
    assert_eq!(stdout, "ok test_add\n1 test passed\n");
    let (_, stdout, _) = folder.run(&[
        "test", "--filter", "add", "--filter", "mul", "--list", "a.gu",
    ]);
    assert_eq!(stdout, "test_add\ntest_mul\n");
    let (passed, _, stderr) = folder.run(&["test", "--filter", "zzz", "a.gu"]);
    assert!(
        !passed && stderr.contains("no test's name contains `zzz`"),
        "{stderr}"
    );
}

#[test]
fn a_filter_may_match_in_only_some_of_the_files() {
    let good = "fn test_add() -> Unit:\n    assert(true)\n";
    let other = "fn test_other() -> Unit:\n    assert(true)\n";
    let folder = Folder::new("filter-files", &[("tests.gu", good), ("tests_b.gu", other)]);
    assert!(folder.run(&["test", "--filter", "other"]).0);
    assert!(!folder.run(&["test", "--filter", "neither"]).0);
}

#[test]
fn a_failed_assertion_shows_its_line() {
    let folder = Folder::new("assertion", &[("a.gu", TWO_TESTS)]);
    let (passed, _, stderr) = folder.run(&["test", "a.gu"]);
    assert!(!passed);
    assert_eq!(
        stderr,
        "FAILED test_mul: a.gu:6:5: runtime error[R_ASSERTION]: assertion failed\n    assert(a == 5)\n  left: 4\n  right: 5\n1 of 2 tests failed\n"
    );
}

#[test]
fn an_option_or_a_path_too_many_is_an_error() {
    let folder = Folder::new("options", &[("a.gu", MAIN), ("math.gu", "")]);
    for (args, wanted) in [
        (vec!["test", "a.gu", "--bogus"], "unknown option `--bogus`"),
        (vec!["test", "a.gu", "test_add"], "--filter test_add"),
        (vec!["check", "a.gu", "--bogus"], "unknown option `--bogus`"),
        (vec!["fmt", "--chek", "a.gu"], "unknown option `--chek`"),
        (vec!["lint", "a.gu", "b.gu"], "takes one path"),
        (
            vec!["build", "a.gu", "--out", "x"],
            "unknown option `--out`",
        ),
    ] {
        let (passed, _, stderr) = folder.run(&args);
        assert!(!passed && stderr.contains(wanted), "{args:?}: {stderr}");
    }
}

#[test]
fn a_command_without_a_path_takes_the_project_it_stands_in() {
    let folder = Folder::new(
        "here",
        &[
            ("guion.toml", PROJECT),
            ("src/main.gu", MAIN),
            (
                "src/math.gu",
                "pub fn double(n: Int) -> Int:\n    return n * 2\n",
            ),
        ],
    );
    for command in ["check", "run", "lint", "build"] {
        let (passed, _, stderr) = folder.run(&[command]);
        assert!(passed, "{command}: {stderr}");
    }
    assert_eq!(folder.run(&["run"]).1, "4\n");
    let (passed, _, stderr) = folder.run_in(&folder.0.join("src"), &["check"]);
    assert!(!passed && stderr.contains("no path was given"), "{stderr}");
}

#[test]
fn formatting_and_linting_a_project_take_every_module() {
    let folder = Folder::new(
        "modules",
        &[
            ("guion.toml", PROJECT),
            ("src/main.gu", MAIN),
            (
                "src/math.gu",
                "pub fn double(n: Int)   ->   Int:\n    let z = 1\n    return n * 2\n",
            ),
            (".guion/packages/x/lib.gu", "not   guion\n"),
        ],
    );
    let (passed, _, stderr) = folder.run(&["fmt", "--check", "."]);
    assert!(
        !passed && stderr.contains("math.gu needs formatting"),
        "{stderr}"
    );
    assert!(!stderr.contains(".guion"), "{stderr}");
    assert!(folder.run(&["fmt"]).0);
    assert!(folder.run(&["fmt", "--check"]).0);
    let (_, stdout, stderr) = folder.run(&["lint"]);
    assert!(
        stderr.contains("math.gu:2:9: warning[W_UNUSED_LOCAL]: local `z` is never used"),
        "{stderr}"
    );
    assert!(stdout.contains("(1 warning)"), "{stdout}");
}

#[test]
fn a_plain_folder_of_files_is_formatted_too() {
    let folder = Folder::new("plain", &[("a.gu", "fn f()   ->   Int:\n    return 1\n")]);
    assert!(!folder.run(&["fmt", "--check", "."]).0);
    assert!(folder.run(&["fmt", "."]).0);
    assert!(folder.run(&["fmt", "--check", "."]).0);
}

#[test]
fn what_follows_the_program_belongs_to_it() {
    let folder = Folder::new(
        "help",
        &[(
            "a.gu",
            "fn main() -> Int:\n    for a in args():\n        print(a)\n    return 0\n",
        )],
    );
    let (_, stdout, _) = folder.run(&["run", "a.gu", "-h", "--help", "--bogus"]);
    assert_eq!(stdout, "-h\n--help\n--bogus\n");
    assert!(folder
        .run(&["run", "--help"])
        .1
        .starts_with("usage: guion run"));
    for command in ["check", "test", "fmt", "build"] {
        let (passed, stdout, _) = folder.run(&[command, "--help"]);
        assert!(
            passed && stdout.contains(&format!("usage: guion {command}")),
            "{command}: {stdout}"
        );
    }
}

#[test]
fn unwrapping_an_err_says_what_the_error_was() {
    let folder = Folder::new(
        "unwrap",
        &[
            (
                "a.gu",
                "fn main() -> Int:\n    let r: Result[Int, Text] = Err(\"disk full\")\n    print(unwrap(r))\n    return 0\n",
            ),
            (
                "long.gu",
                "fn main() -> Int:\n    var s = \"\u{e9}\"\n    for i in list_range(0, 12):\n        set s = s + s\n    let r: Result[Int, Text] = Err(\"x\" + s)\n    print(unwrap(r))\n    return 0\n",
            ),
        ],
    );
    let (_, _, stderr) = folder.run(&["run", "a.gu"]);
    assert!(
        stderr.contains("cannot unwrap an Err result: disk full"),
        "{stderr}"
    );
    let (_, _, stderr) = folder.run(&["run", "long.gu"]);
    assert!(stderr.contains("...") && stderr.len() < 700, "{stderr}");
}

#[test]
fn too_deep_a_recursion_names_the_setting_and_shows_the_place_once() {
    let folder = Folder::new(
        "deep",
        &[(
            "a.gu",
            "fn r(n: Int) -> Int:\n    if n == 0:\n        return 0\n    return 1 + r(n - 1)\n\nfn main() -> Int:\n    print(r(100000))\n    return 0\n",
        )],
    );
    let (_, _, stderr) = folder.run(&["run", "a.gu"]);
    assert!(stderr.contains("call_depth_limit"), "{stderr}");
    assert!(stderr.contains("more like it)"), "{stderr}");
    assert!(stderr.lines().count() < 8, "{stderr}");
}

#[test]
fn the_formatter_puts_no_space_after_an_opening_bracket() {
    let good = "fn main() -> Int:\n    let a = false\n    let d = {\"a\": {\"b\": 1}}\n    assert(not a)\n    assert((not a) and [not a][0])\n    print(-1)\n    print(len(d))\n    return 0\n";
    let spaced = good
        .replace("(not", "( not")
        .replace("[not", "[ not")
        .replace("{\"", "{ \"");
    let folder = Folder::new("brackets", &[("good.gu", good), ("spaced.gu", &spaced)]);
    let (passed, _, stderr) = folder.run(&["fmt", "--check", "good.gu"]);
    assert!(passed, "{stderr}");
    assert!(folder.run(&["fmt", "spaced.gu"]).0);
    assert_eq!(
        std::fs::read_to_string(folder.0.join("spaced.gu")).unwrap(),
        good
    );
}
