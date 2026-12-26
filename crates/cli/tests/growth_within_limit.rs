//! A text or a list that grows until `allocation_limit_bytes` stops it keeps the process's
//! resident memory inside the limit plus a fixed overhead (known issue 66): the program is
//! refused the step that would pass the limit and is not found over it afterwards. The
//! overhead is what a program that holds nothing takes, measured here, and `SLACK`.
//!
//! Resident memory is read from `/usr/bin/time`, so the test runs where that reports it.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};
use std::process::Command;

const LIMIT: usize = 100_000_000;

/// What the process may hold beyond the limit and what a program that holds nothing takes: the
/// arena machine code keeps its values in, and the pages the system allocator has not yet
/// given back.
const SLACK: usize = 16 * 1024 * 1024;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guion-growth-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        format!(
            "[package]\nname = \"growth\"\nversion = \"0.1.0\"\n\n[runtime]\nallocation_limit_bytes = {LIMIT}\ninstruction_limit = 100000000000\nmax_text_bytes = 1000000000\nmax_collection_items = 100000000\n"
        ),
    )
    .unwrap();
    dir
}

/// The peak resident bytes of `guion run` with `extra` arguments, and its standard error; `None`
/// where `/usr/bin/time` cannot report them.
fn peak(dir: &Path, extra: &[&str]) -> Option<(usize, String)> {
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    // `--record` writes a new tape.
    let _ = std::fs::remove_file(dir.join("vm.tape"));
    let output = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--no-cache"])
        .args(extra)
        .arg("main.gu")
        .current_dir(dir)
        .output()
        .ok()?;
    let report = String::from_utf8_lossy(&output.stderr).into_owned();
    let line = report
        .lines()
        .find(|line| line.to_lowercase().contains("maximum resident set size"))?;
    let number: usize = line
        .split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())?
        .parse()
        .ok()?;
    // macOS reports bytes and GNU time kilobytes.
    let bytes = if cfg!(target_os = "macos") {
        number
    } else {
        number * 1024
    };
    Some((bytes, report))
}

/// Runs `source` until the limit stops it, in machine code and in the interpreter, and requires
/// `R_ALLOCATION_LIMIT` and a peak inside the limit plus what an empty program takes plus
/// `SLACK` from both.
fn stays_inside(name: &str, source: &str) {
    let dir = scratch(name);
    for extra in [&[][..], &["--record", "vm.tape"][..]] {
        std::fs::write(dir.join("main.gu"), "fn main() -> Unit:\n    print(0)\n").unwrap();
        let Some((empty, _)) = peak(&dir, extra) else {
            eprintln!("/usr/bin/time reports no resident memory here; {name} is not measured");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        std::fs::write(dir.join("main.gu"), source).unwrap();
        let (resident, report) = peak(&dir, extra).expect("the first run was measured");
        assert!(report.contains("R_ALLOCATION_LIMIT"), "{name}: {report}");
        println!("{name} {extra:?}: {resident} bytes resident, {empty} for an empty program");
        assert!(
            resident <= LIMIT + empty + SLACK,
            "{name} {extra:?}: {resident} bytes resident under a limit of {LIMIT}, {empty} for an empty program"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_text_that_doubles_stays_inside_the_limit() {
    stays_inside(
        "text",
        "fn main() -> Unit:\n    var s = \"0123456789abcdef\"\n    var i = 0\n    while i < 40:\n        set s = s + s\n        set i = i + 1\n    print(len(s))\n",
    );
}

#[test]
fn a_text_built_by_appends_stays_inside_the_limit() {
    stays_inside(
        "append",
        "fn main() -> Unit:\n    var s = \"\"\n    let piece = \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n    var i = 0\n    while i < 100000000:\n        set s = s + piece\n        set i = i + 1\n    print(len(s))\n",
    );
}

#[test]
fn a_list_of_records_that_grows_stays_inside_the_limit() {
    stays_inside(
        "records",
        "record Row:\n    id: Int\n    name: Text\n    score: Float64\n\nfn main() -> Unit:\n    var rows: List[Row] = []\n    var i = 0\n    while i < 100000000:\n        set rows = list_push(rows, Row(i, \"name \" + int_to_text(i), 1.5))\n        set i = i + 1\n    print(len(rows))\n",
    );
}

#[test]
fn a_list_of_numbers_that_grows_stays_inside_the_limit() {
    stays_inside(
        "numbers",
        "fn main() -> Unit:\n    var xs: List[Int] = []\n    var i = 0\n    while i < 1000000000:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    print(len(xs))\n",
    );
}
