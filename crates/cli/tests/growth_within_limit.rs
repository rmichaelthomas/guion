//! A text or a list that grows until `allocation_limit_bytes` stops it keeps the process's
//! resident memory inside the limit plus a fixed overhead (known issue 66): the program is
//! refused the step that would pass the limit and is not found over it afterwards. The
//! overhead is what a program that holds nothing takes, measured here, and `SLACK`.
//!
//! A value that passes between machine code and the interpreter is held to the same bound: the
//! two forms of it are not both resident past the limit. Either the value is handed over in the
//! buffer it was built in, or machine code gives the call up and the interpreter runs it, on
//! the value as it is or again from its start. Machine code is never refused a program the
//! interpreter finishes: each case here ends the same way in both. Where a call cannot be run
//! twice the value is copied, and the bound is wider by the copy (`COPY`).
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
    peak_and_output(dir, extra).map(|(bytes, report, _)| (bytes, report))
}

/// `peak`, and what the program printed.
fn peak_and_output(dir: &Path, extra: &[&str]) -> Option<(usize, String, String)> {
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
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    Some((bytes, report, printed))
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

const BUILD_INTS: &str = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return xs\n\n";

/// A function the interpreter runs, which keeps a `main` that calls it in the interpreter.
const STAYS_INTERPRETED: &str = "fn stay(k: Int) -> Int:\n    var ms: List[Map[Text, Int]] = [{\"a\": 1}, {\"b\": 2}]\n    let first = ms[0]\n    set ms[0][\"a\"] = k\n    return ms[0][\"a\"] * 10 + first[\"a\"]\n\n";

/// Runs a program whose values fit the limit in the interpreter's form, in machine code and in
/// the interpreter. Both print `printed` and both stay inside the limit plus what an empty
/// program takes plus `SLACK`.
fn crosses_inside(name: &str, source: &str, printed: &str) {
    crosses_within(name, source, printed, 0, &[]);
}

/// `crosses_inside` with `more` bytes allowed beyond its bound and `flags` given to both runs.
fn crosses_within(name: &str, source: &str, printed: &str, more: usize, flags: &[&str]) {
    let dir = scratch(name);
    let interpreted = [flags, &["--record", "vm.tape"][..]].concat();
    for extra in [flags, &interpreted[..]] {
        std::fs::write(dir.join("main.gu"), "fn main() -> Unit:\n    print(0)\n").unwrap();
        let Some((empty, _)) = peak(&dir, extra) else {
            eprintln!("/usr/bin/time reports no resident memory here; {name} is not measured");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        std::fs::write(dir.join("main.gu"), source).unwrap();
        let (resident, report, output) =
            peak_and_output(&dir, extra).expect("the first run was measured");
        let refused = report.contains("R_ALLOCATION_LIMIT");
        println!(
            "{name} {extra:?}: {resident} bytes resident, {empty} for an empty program, {}",
            if refused { "refused" } else { "ran" }
        );
        assert!(
            !refused && output.trim() == printed,
            "{name} {extra:?}: printed {output:?}; {report}"
        );
        assert!(
            resident <= LIMIT + empty + SLACK + more,
            "{name} {extra:?}: {resident} bytes resident under a limit of {LIMIT}, {empty} for an empty program"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 3,900,000 `Int` are 31 MB as machine code holds them and 94 MB as the interpreter does.
#[test]
fn a_list_of_numbers_put_in_a_map_by_machine_code_is_not_held_twice() {
    let source = format!(
        "{BUILD_INTS}fn main() -> Unit:\n    let xs = build(3900000)\n    let m = {{\"k\": xs}}\n    print(len(m[\"k\"]))\n"
    );
    // The map needs the interpreter's form beside machine code's: machine code gives `main`
    // up and the interpreter runs it.
    crosses_inside("map-of-list", &source, "3900000");
}

#[test]
fn a_list_of_numbers_returned_to_the_interpreter_is_handed_over_in_its_buffer() {
    let source = format!(
        "{STAYS_INTERPRETED}{BUILD_INTS}fn main() -> Unit:\n    let xs = build(3900000)\n    print(len(xs) + stay(1))\n"
    );
    crosses_inside("returned-ints", &source, "3900011");
    let floats = format!(
        "{STAYS_INTERPRETED}fn build(n: Int) -> List[Float64]:\n    var xs: List[Float64] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, 1.5)\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(9000000)\n    print(len(xs) + stay(1))\n"
    );
    crosses_inside("returned-floats", &floats, "9000011");
    let texts = format!(
        "{STAYS_INTERPRETED}fn build(n: Int) -> List[Text]:\n    var xs: List[Text] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, \"abcdefgh\")\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(3000000)\n    print(len(xs) + stay(1))\n"
    );
    crosses_inside("returned-texts", &texts, "3000011");
}

#[test]
fn records_and_rows_returned_to_the_interpreter_are_not_held_twice() {
    let records = format!(
        "record P:\n    x: Int\n    y: Int\n\n{STAYS_INTERPRETED}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i))\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(700000)\n    print(len(xs) + stay(1))\n"
    );
    crosses_inside("returned-records", &records, "700011");
    let rows = format!(
        "{STAYS_INTERPRETED}fn build(n: Int) -> List[List[Int]]:\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < n:\n        set rows = list_push(rows, [i, i, i, i, i, i, i, i])\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build(300000)\n    print(len(rows) + stay(1))\n"
    );
    crosses_inside("returned-rows", &rows, "300011");
}

#[test]
fn a_list_the_interpreter_holds_is_not_copied_for_machine_code_past_the_limit() {
    let source = format!(
        "{STAYS_INTERPRETED}fn total(xs: List[Int]) -> Int:\n    var s = 0\n    for x in xs:\n        set s = s + x\n    return s\n\nfn main() -> Unit:\n    var xs: List[Int] = []\n    var i = 0\n    while i < 3900000:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    print(total(xs) + stay(1))\n"
    );
    // The interpreter runs `total` on the list as it is.
    crosses_inside("argument", &source, "7604998050011");
}

#[test]
fn a_call_that_machine_code_gives_up_does_not_leave_its_values_resident() {
    // `big + 1` passes 64 bits: machine code gives the call up and the interpreter runs it
    // again, building the list again.
    let source = format!(
        "{BUILD_INTS}fn over(n: Int) -> Int:\n    let xs = build(n)\n    var big = 9223372036854775800\n    var i = 0\n    while i < 10:\n        set big = big + 1\n        set i = i + 1\n    return len(xs) + big % 7\n\nfn main() -> Unit:\n    print(over(3900000))\n"
    );
    crosses_inside("given-up", &source, "3900003");
}

#[test]
fn lists_handed_to_parallel_map_and_to_runtime_calls_are_not_held_twice() {
    let parallel = format!(
        "{BUILD_INTS}fn total(xs: List[Int]) -> Int:\n    var s = 0\n    for x in xs:\n        set s = s + x\n    return s\n\nfn main() -> Unit:\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < 8:\n        set rows = list_push(rows, build(400000))\n        set i = i + 1\n    let sums = parallel_map(rows, total, 4)\n    print(len(unwrap(sums)))\n"
    );
    crosses_inside("parallel-items", &parallel, "8");
    let reversed = format!(
        "{BUILD_INTS}fn turned(n: Int) -> Int:\n    let xs = build(n)\n    let ys = list_reverse(xs)\n    return ys[0] + len(xs)\n\nfn main() -> Unit:\n    print(turned(1900000))\n"
    );
    crosses_inside("runtime-call", &reversed, "3799999");
}

/// What a value copied beside machine code's form of it may add: the interpreter's form of
/// 3,900,000 `Int` beside the 31 MB machine code holds (29 MB measured over the bound).
const COPY: usize = 40 * 1024 * 1024;

/// `main` goes on to write files through `map_list`, so the interpreter cannot run it again
/// from its start: the list is copied for the map, and the copy is over the bound.
#[test]
fn a_call_that_cannot_be_run_twice_copies_its_value() {
    let source = format!(
        "{BUILD_INTS}fn save(i: Int) -> Int:\n    let w = write_text_atomic(\"out\" + int_to_text(i) + \".txt\", \"x\")\n    return i\n\nfn main() -> Unit:\n    let xs = build(3900000)\n    let m = {{\"k\": xs}}\n    let done = map_list([1, 2], save)\n    print(len(m[\"k\"]) + len(done))\n"
    );
    crosses_within("copied", &source, "3900002", COPY, &["--file-root", "."]);
}

/// Where the interpreter is refused, machine code is refused too.
#[test]
fn a_program_the_interpreter_is_refused_is_refused_in_machine_code() {
    let sorted = format!(
        "{BUILD_INTS}fn sorted(n: Int) -> Int:\n    let xs = build(n)\n    let ys = sort_by(xs, fn(a: Int, b: Int) -> Int: b - a)\n    return ys[0] + len(xs)\n\nfn main() -> Unit:\n    print(sorted(1900000))\n"
    );
    stays_inside("sorted", &sorted);
    let results = format!(
        "{BUILD_INTS}fn main() -> Unit:\n    let made = parallel_map([450000, 450000, 450000, 450000, 450000, 450000, 450000, 450000], build, 4)\n    print(len(unwrap(made)))\n"
    );
    stays_inside("parallel-results", &results);
}

/// Results waiting to be counted are not held past the limit, however many items follow.
#[test]
fn many_results_of_a_parallel_map_stay_inside_the_limit() {
    let items = ["450000"; 40].join(", ");
    let results = format!(
        "{BUILD_INTS}fn main() -> Unit:\n    let made = parallel_map([{items}], build, 4)\n    print(len(unwrap(made)))\n"
    );
    stays_inside("many-parallel-results", &results);
}

/// The item the limit refuses is the one a single worker is refused at: what the other items
/// hold in the process does not count against it.
#[test]
fn a_parallel_map_is_refused_at_the_same_item_with_any_number_of_workers() {
    let dir = scratch("parallel-same-item");
    let refused_at = |workers: usize| {
        let source = format!(
            "{BUILD_INTS}fn main() -> Unit:\n    let made = parallel_map([450000, 450000, 450000, 450000, 450000, 450000, 450000, 450000], build, {workers})\n    print(len(unwrap(made)))\n"
        );
        std::fs::write(dir.join("main.gu"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["run", "--no-cache", "main.gu"])
            .current_dir(&dir)
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stderr).into_owned();
        let start = report
            .find("TaskError(")
            .unwrap_or_else(|| panic!("{workers} workers: {report}"));
        report[start..].split(',').next().unwrap().to_string()
    };
    let alone = refused_at(1);
    for _ in 0..8 {
        assert_eq!(refused_at(4), alone);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A call machine code gives up while it holds a list of texts is run again by the
/// interpreter.
#[test]
fn a_given_up_call_that_holds_texts_is_run_by_the_interpreter() {
    let source = "fn build(n: Int) -> List[Text]:\n    var xs: List[Text] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, \"abcdefgh\")\n        set i = i + 1\n    return xs\n\nfn over(n: Int) -> Int:\n    let xs = build(n)\n    var big = 9223372036854775800\n    var i = 0\n    while i < 10:\n        set big = big + 1\n        set i = i + 1\n    return len(xs) + big % 7\n\nfn main() -> Unit:\n    print(over(3000000))\n";
    crosses_inside("given-up-texts", source, "3000003");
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
