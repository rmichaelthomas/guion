//! What `frames` keeps to number a text column again is held under the run's allocation limit: a program
//! that groups, joins and sorts one large text column after another finishes under a limit those
//! columns' numberings would pass if they were all kept, and its peak resident size stays near the
//! limit (measured with `/usr/bin/time`).

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

const PROGRAM: &str = r#"import "pkg:frames/src/lib.gu"
import "std:text"

fn main() -> Unit:
    var turn = 0
    while turn < 24:
        var names: List[Text] = []
        var ids: List[Int] = []
        var row = 0
        while row < 90000:
            set names = list_push(names, "column " + int_to_text(turn) + " holds the text of row " + int_to_text(row))
            set ids = list_push(ids, row)
            set row = row + 1
        let frame = unwrap(frame_new([column_text("name", names), column_i64("id", ids)]))
        let grouped = unwrap(frame_group(frame, ["name"], ["id:sum"]))
        let sorted = unwrap(frame_sort(frame, ["name"], [true]))
        let joined = unwrap(frame_merge(frame, grouped, join_with_on(join_options("inner"), ["name"])))
        print(int_to_text(frame_rows(grouped) + frame_rows(sorted) + frame_rows(joined)))
        set turn = turn + 1
"#;

#[test]
fn numberings_kept_for_reuse_stay_inside_the_runs_allocation_limit() {
    const LIMIT: u64 = 200 * 1024 * 1024;
    let dir = std::env::temp_dir().join(format!("guion-numbering-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let scratch = Scratch(dir);
    let dir = &scratch.0;
    std::fs::write(
        dir.join("guion.toml"),
        format!("[project]\nname = \"w\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\ninstruction_limit = 10000000000\nallocation_limit_bytes = {LIMIT}\n"),
    )
    .unwrap();
    std::fs::write(dir.join("src/main.gu"), PROGRAM).unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames");
    let added = guion(
        dir,
        &[
            "add",
            "frames",
            "--path",
            package.to_str().unwrap(),
            "--approve-capabilities",
        ],
    );
    assert!(added.status.success(), "{added:?}");
    // What the process takes to load the program, before it holds anything.
    std::fs::write(
        dir.join("src/main.gu"),
        PROGRAM.replace("while turn < 24:", "while turn < 0:"),
    )
    .unwrap();
    let (_, loading) = run_measured(dir);
    std::fs::write(dir.join("src/main.gu"), PROGRAM).unwrap();
    let (shown, peak) = run_measured(dir);
    assert_eq!(shown, "270000\n".repeat(24));
    println!("peak {peak} bytes, {loading} to load, under a limit of {LIMIT}");
    assert!(
        peak < loading + LIMIT + 150 * 1024 * 1024,
        "peak {peak} bytes is far over the {loading} to load and the limit {LIMIT}"
    );
}

/// Runs the project's program and returns its output and its peak resident size in bytes.
fn run_measured(dir: &Path) -> (String, u64) {
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let ran = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "src/main.gu"])
        .current_dir(dir)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&ran.stderr).into_owned();
    let shown = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(ran.status.success(), "{shown}{report}");
    let peak = report
        .lines()
        .find_map(|line| {
            if cfg!(target_os = "macos") {
                line.trim()
                    .strip_suffix("maximum resident set size")
                    .and_then(|value| value.trim().parse::<u64>().ok())
            } else {
                line.trim()
                    .strip_prefix("Maximum resident set size (kbytes):")
                    .and_then(|value| value.trim().parse::<u64>().ok().map(|kib| kib * 1024))
            }
        })
        .unwrap_or_else(|| panic!("a peak resident size is reported: {report}"));
    (shown, peak)
}
