//! `map_list`, `filter_list`, `fold_list`, `any_list` and `all_list` over a list of rows (lists
//! of Int, Float64, Bool or Text) in a function that has machine code: the host hands each row to
//! the function as a list argument, and the result is held for the code that follows. Every
//! program is compared with machine code off: output, error code and message, trace, the
//! smallest instruction and allocation limit a run succeeds under, the run one below failing
//! identically, and a sweep of allocation limits.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{run_tier, same_tiers, smallest, with_allocation, with_steps};

struct Kind {
    name: &'static str,
    item: &'static str,
    test: &'static str,
    weight: &'static str,
}

const KINDS: [Kind; 4] = [
    Kind {
        name: "Int",
        item: "i * 3 + j",
        test: "len(row) > 1 and row[0] % 2 == 0",
        weight: "len(row) + row[0]",
    },
    Kind {
        name: "Float64",
        item: "int_to_float(i * 3 + j) * 0.5",
        test: "len(row) > 1 and row[0] >= 1.0",
        weight: "len(row) + float_to_int(row[0])",
    },
    Kind {
        name: "Bool",
        item: "(i + j) % 2 == 0",
        test: "len(row) > 1 and row[0]",
        weight: "len(row) + len(filter_list(row, fn(b: Bool) -> Bool: b))",
    },
    Kind {
        name: "Text",
        item: "\"t\" + int_to_text(i + j)",
        test: "len(row) > 1 and len(row[0]) > 1",
        weight: "len(row) + len(row[0])",
    },
];

fn compiled(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), sort_support::policy())
        .expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    instance.native_function_names()
}

fn sweep(label: &str, source: &str) {
    let top = smallest(false, source, &with_allocation, 1 << 22);
    for limit in (0..top + 64).step_by(11) {
        assert_eq!(
            run_tier(true, source, with_allocation(limit)).0,
            run_tier(false, source, with_allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
}

/// `main` builds the rows (it stays in the interpreter) and hands them to `work`, which runs the
/// operation in machine code.
fn program(kind: &Kind, rows: usize, width: usize, operation: &str) -> String {
    let name = kind.name;
    let (item, test, weight) = (kind.item, kind.test, kind.weight);
    let body = match operation {
        "map" => format!(
            "    let out = map_list(rows, fn(row: List[{name}]) -> Int: {weight})\n    return len(out) * 1000 + fold_list(out, 0, fn(a: Int, x: Int) -> Int: a * 3 + x)\n"
        ),
        "filter" => format!(
            "    let out = filter_list(rows, fn(row: List[{name}]) -> Bool: {test})\n    if len(out) == 0:\n        return -1\n    return len(out) * 1000 + len(out[0])\n"
        ),
        "fold" => format!(
            "    return fold_list(rows, 0, fn(acc: Int, row: List[{name}]) -> Int: acc * 3 + {weight})\n"
        ),
        "any" => format!(
            "    var n = 0\n    if any_list(rows, fn(row: List[{name}]) -> Bool: {test}):\n        set n = n + 1\n    if any_list(rows, fn(row: List[{name}]) -> Bool: len(row) > 100):\n        set n = n + 10\n    return n\n"
        ),
        "all" => format!(
            "    var n = 0\n    if all_list(rows, fn(row: List[{name}]) -> Bool: {test}):\n        set n = n + 1\n    if all_list(rows, fn(row: List[{name}]) -> Bool: len(row) >= 0):\n        set n = n + 10\n    return n\n"
        ),
        "push" => format!(
            "    let out = map_list(rows, fn(row: List[{name}]) -> Int: len(list_push(row, row[0])))\n    return fold_list(out, 0, fn(a: Int, x: Int) -> Int: a + x)\n"
        ),
        _ => unreachable!(),
    };
    format!(
        "fn work(rows: List[List[{name}]]) -> Int:\n{body}\nfn build() -> List[List[{name}]]:\n    var rows: List[List[{name}]] = []\n    var i = 0\n    while i < {rows}:\n        var row: List[{name}] = []\n        var j = 0\n        while j < {width} + i % 3:\n            set row = list_push(row, {item})\n            set j = j + 1\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n    print(work(rows))\n    print(work(rows) + 1)\n    print(len(rows))\n"
    )
}

#[cfg(feature = "jit")]
#[test]
fn every_operation_over_every_row_kind_matches_the_interpreter() {
    for kind in &KINDS {
        for operation in ["map", "filter", "fold", "any", "all", "push"] {
            for (rows, width) in [(1usize, 1usize), (7, 2), (25, 4)] {
                let source = program(kind, rows, width, operation);
                let label = format!("{} {operation} rows {rows} width {width}", kind.name);
                same_tiers(&label, &source, false).unwrap_or_else(|e| panic!("{label}: {e}"));
                if rows == 7 {
                    assert!(
                        compiled(&source).iter().any(|n| n == "work"),
                        "{label}: work has machine code"
                    );
                }
            }
        }
    }
}

#[test]
fn allocation_limits_sweep_the_same_for_rows() {
    for (kind, operation) in [
        (&KINDS[0], "map"),
        (&KINDS[1], "filter"),
        (&KINDS[3], "fold"),
    ] {
        let source = program(kind, 9, 3, operation);
        sweep(&format!("{} {operation}", kind.name), &source);
    }
}

#[test]
fn an_empty_list_of_rows_and_a_capturing_function_match() {
    let source = "fn work(rows: List[List[Int]], k: Int, table: List[Int]) -> Int:\n    let kept = filter_list(rows, fn(row: List[Int]) -> Bool: len(row) > k)\n    let sums = map_list(kept, fn(row: List[Int]) -> Int: len(row) + k + table[0])\n    return len(kept) * 100 + fold_list(sums, 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn main() -> Unit:\n    let none: List[List[Int]] = []\n    print(work(none, 2, [5, 6]))\n    print(work([[1, 2, 3], [4], [5, 6, 7, 8]], 2, [5, 6]))\n    print(work([[1, 2, 3], [4], [5, 6, 7, 8]], 0, [7]))\n";
    let out = same_tiers("capturing", source, false).expect("runs");
    assert_eq!(out.lines().count(), 3, "{out}");
    sweep("capturing", source);
}

#[cfg(feature = "jit")]
#[test]
fn errors_from_the_function_a_row_is_given_to_match() {
    let index = "fn work(rows: List[List[Int]]) -> Int:\n    return fold_list(map_list(rows, fn(row: List[Int]) -> Int: row[0]), 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn main() -> Unit:\n    let empty: List[Int] = []\n    print(work([[1, 2], [3], empty, [4]]))\n";
    let divide = "fn work(rows: List[List[Int]]) -> Int:\n    return len(filter_list(rows, fn(row: List[Int]) -> Bool: 10 / len(row) > 2))\n\nfn main() -> Unit:\n    let empty: List[Int] = []\n    print(work([[1, 2], [3], empty]))\n";
    for (label, source) in [("index", index), ("divide", divide)] {
        let err = same_tiers(label, source, false).expect_err(label);
        assert!(!err.is_empty());
        assert!(compiled(
            &source
                .replace("empty, [4]", "[9], [4]")
                .replace("[3], empty]", "[3], [7]]")
        )
        .iter()
        .any(|n| n == "work"));
        for limit in [1u64, 8, 20, 45, 90] {
            assert_eq!(
                run_tier(true, source, with_steps(limit)).0,
                run_tier(false, source, with_steps(limit)).0,
                "{label} limit {limit}"
            );
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_loop_of_row_maps_charges_as_the_interpreter() {
    let source = "fn weigh(rows: List[List[Int]]) -> Int:\n    return fold_list(map_list(rows, fn(row: List[Int]) -> Int: len(row) + row[0]), 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn drive(rows: List[List[Int]], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + weigh(rows)\n        if any_list(rows, fn(row: List[Int]) -> Bool: row[0] > i):\n            set total = total + 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(drive([[1, 2], [3, 4, 5], [6], [7, 8]], 60))\n";
    same_tiers("loop", source, false).expect("runs");
    let names = compiled(source);
    // `drive` allocates in a loop and has a caller, so it stays in the interpreter; `weigh` runs
    // the row maps in machine code on every call.
    assert!(names.iter().any(|n| n == "weigh"), "{names:?}");
    sweep("loop", source);
}

/// Rows made in machine code (a literal of rows, in a loop) are mapped, filtered and folded
/// without the interpreter having built them: the host makes the interpreter's values from the
/// row descriptors at the call.
#[cfg(feature = "jit")]
#[test]
fn rows_built_in_machine_code_are_mapped_in_a_loop() {
    for (name, literal, test, weight) in [
        (
            "Int",
            "[[i, i + 1], [i * 2], [7, 8, 9]]",
            "len(row) > 1 and row[0] % 2 == 0",
            "len(row) + row[0]",
        ),
        (
            "Float64",
            "[[int_to_float(i), 1.5], [2.5], [0.25, 0.5, 0.75]]",
            "len(row) > 1 and row[0] >= 1.0",
            "len(row) + float_to_int(row[0])",
        ),
        (
            "Bool",
            "[[i % 2 == 0, true], [false], [true, true, false]]",
            "len(row) > 1 and row[0]",
            "len(row) + len(filter_list(row, fn(b: Bool) -> Bool: b))",
        ),
        (
            "Text",
            "[[\"a\" + int_to_text(i), \"b\"], [\"cc\"], [\"x\", \"y\", \"z\"]]",
            "len(row) > 1 and len(row[0]) > 1",
            "len(row) + len(row[0])",
        ),
    ] {
        let source = format!(
            "fn work(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let rows: List[List[{name}]] = {literal}\n        let weights = map_list(rows, fn(row: List[{name}]) -> Int: {weight})\n        let kept = filter_list(rows, fn(row: List[{name}]) -> Bool: {test})\n        set total = total + fold_list(weights, 0, fn(a: Int, x: Int) -> Int: a + x) + len(kept)\n        if any_list(rows, fn(row: List[{name}]) -> Bool: len(row) > 2):\n            set total = total + 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(work(40))\n    print(work(0))\n"
        );
        same_tiers(&format!("built rows {name}"), &source, false)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            compiled(&source).iter().any(|n| n == "work"),
            "{name}: work has machine code"
        );
        sweep(&format!("built rows {name}"), &source);
    }
}
