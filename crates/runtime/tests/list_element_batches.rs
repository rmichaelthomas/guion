//! `map_list`, `filter_list`, `fold_list`, `any_list` and `all_list` over a list of lists, in a
//! function that stays in the interpreter (it builds a `List[List[..]]`), call the machine-code
//! target with the inner list handed over as a list argument, without a value for the element.
//! Every program is compared with machine code off: output, error code and message, trace, and
//! the smallest instruction limit and allocation limit a run succeeds under.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

struct Kind {
    name: &'static str,
    /// An expression of the element type from `i` (an Int) and `j`.
    item: &'static str,
    /// A Bool over `row: List[<name>]`.
    test: &'static str,
    /// A scalar Int of the row.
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

fn program(kind: &Kind, rows: usize, width: usize, operation: &str) -> String {
    let name = kind.name;
    let (item, test, weight) = (kind.item, kind.test, kind.weight);
    let body = match operation {
        "map" => format!(
            "    let out = map_list(rows, fn(row: List[{name}]) -> Int: {weight})\n    print(out)\n"
        ),
        "filter" => format!(
            "    let out = filter_list(rows, fn(row: List[{name}]) -> Bool: {test})\n    print(len(out))\n    print(out)\n"
        ),
        "fold" => format!(
            "    print(fold_list(rows, 0, fn(acc: Int, row: List[{name}]) -> Int: acc * 3 + {weight}))\n"
        ),
        "any" => format!(
            "    print(any_list(rows, fn(row: List[{name}]) -> Bool: {test}))\n    print(any_list(rows, fn(row: List[{name}]) -> Bool: len(row) > 100))\n"
        ),
        "all" => format!(
            "    print(all_list(rows, fn(row: List[{name}]) -> Bool: {test}))\n    print(all_list(rows, fn(row: List[{name}]) -> Bool: len(row) >= 0))\n"
        ),
        // A callee that appends to its parameter copies first, and returns a length.
        "push" => format!(
            "    print(map_list(rows, fn(row: List[{name}]) -> Int: len(list_push(row, row[0]))))\n    print(rows)\n"
        ),
        _ => unreachable!(),
    };
    format!(
        "fn build() -> List[List[{name}]]:\n    var rows: List[List[{name}]] = []\n    var i = 0\n    while i < {rows}:\n        var row: List[{name}] = []\n        var j = 0\n        while j < {width} + i % 3:\n            set row = list_push(row, {item})\n            set j = j + 1\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n{body}"
    )
}

fn run(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    run_with(runtime, source, policy)
}

/// The smallest value of `limit` (by bisection, the runs being monotone in it) a run succeeds under.
fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy, ceiling: u64) -> u64 {
    let (mut low, mut high) = (0, ceiling);
    assert!(run(native, source, make(high)).0.is_ok(), "{source}");
    while low < high {
        let middle = (low + high) / 2;
        if run(native, source, make(middle)).0.is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

fn limits_match(source: &str, label: &str, mismatches: &mut Vec<String>) {
    let allocation = |limit: u64| HostPolicy {
        allocation_limit_bytes: limit as usize,
        ..policy()
    };
    let steps = |limit: u64| HostPolicy {
        instruction_limit: limit,
        ..policy()
    };
    let a_native = smallest(true, source, &allocation, 1 << 22);
    let a_vm = smallest(false, source, &allocation, 1 << 22);
    let s_native = smallest(true, source, &steps, 1 << 22);
    let s_vm = smallest(false, source, &steps, 1 << 22);
    if (a_native, s_native) != (a_vm, s_vm) {
        mismatches.push(format!(
            "{label}: allocation {a_native} vs {a_vm}, steps {s_native} vs {s_vm}"
        ));
    }
}

#[cfg(feature = "jit")]
#[test]
fn every_operation_over_every_row_kind_matches_the_interpreter() {
    let mut mismatches = Vec::new();
    for kind in &KINDS {
        for operation in ["map", "filter", "fold", "any", "all", "push"] {
            for (rows, width) in [(1usize, 1usize), (7, 2), (25, 4), (12, 9)] {
                let source = program(kind, rows, width, operation);
                let (native, calls) = run(true, &source, policy());
                let (vm, _) = run(false, &source, policy());
                let label = format!("{} {operation} rows {rows} width {width}", kind.name);
                if native != vm {
                    mismatches.push(format!("{label}: native {native:?}, vm {vm:?}"));
                    continue;
                }
                if vm.is_err() {
                    mismatches.push(format!("{label}: does not run: {vm:?}"));
                    continue;
                }
                // A target that appends to its row stays in the interpreter.
                if operation != "push" {
                    assert!(calls > 0, "{label}: no machine code ran");
                }
                // The limits take many runs each: a few shapes are enough.
                if rows == 7 {
                    limits_match(&source, &label, &mut mismatches);
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn a_row_the_target_reads_past_its_end_fails_as_the_interpreter_does() {
    let source = "fn build() -> List[List[Float64]]:\n    var rows: List[List[Float64]] = []\n    var i = 0\n    while i < 6:\n        var row: List[Float64] = []\n        var j = 0\n        while j < 2 - i % 2:\n            set row = list_push(row, int_to_float(i))\n            set j = j + 1\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n    print(map_list(rows, fn(row: List[Float64]) -> Float64: row[0] + row[1]))\n";
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    let error = vm.expect_err("the one-item rows are out of range");
    assert_eq!(error.0, "R_INDEX_BOUNDS");
    let mut mismatches = Vec::new();
    limits_match_failure(source, &mut mismatches);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The smallest step limit under which the run reaches the same error, in both tiers.
fn limits_match_failure(source: &str, mismatches: &mut Vec<String>) {
    for limit in [1u64, 20, 60, 120, 400] {
        let make = |native: bool| {
            run(
                native,
                source,
                HostPolicy {
                    instruction_limit: limit,
                    ..policy()
                },
            )
            .0
        };
        let (native, vm) = (make(true), make(false));
        if native != vm {
            mismatches.push(format!("limit {limit}: native {native:?}, vm {vm:?}"));
        }
    }
}

#[test]
fn a_target_that_returns_or_stores_nothing_of_its_row_cannot_change_the_callers_rows() {
    // The target pushes onto its own parameter and onto a copy it returns by length; the rows
    // the caller holds are unchanged afterwards, and a second pass sees the same rows.
    let source = "fn build() -> List[List[Int]]:\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < 5:\n        var row: List[Int] = []\n        set row = list_push(row, i)\n        set row = list_push(row, i * 2)\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn grow(row: List[Int]) -> Int:\n    var copy = row\n    set copy = list_push(copy, 99)\n    set copy = list_push(copy, 98)\n    return len(copy) * 10 + len(row)\n\nfn main() -> Unit:\n    let rows = build()\n    print(map_list(rows, grow))\n    print(rows)\n    print(map_list(rows, grow))\n    print(fold_list(rows, 0, fn(acc: Int, row: List[Int]) -> Int: acc + grow(row)))\n";
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    let out = vm.expect("runs");
    assert!(out.contains("[[0, 0], [1, 2]"), "{out}");
}

#[test]
fn rows_that_do_not_fit_a_word_run_through_the_interpreter_with_the_same_result() {
    let source = "fn build() -> List[List[Int]]:\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < 4:\n        var row: List[Int] = []\n        set row = list_push(row, 9223372036854775807 + i)\n        set row = list_push(row, i)\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n    print(map_list(rows, fn(row: List[Int]) -> Int: row[0] + row[1]))\n    print(filter_list(rows, fn(row: List[Int]) -> Bool: row[0] > 9223372036854775808))\n";
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    vm.expect("runs");
}

#[test]
fn an_empty_rows_list_and_empty_rows_match() {
    let source = "fn build() -> List[List[Float64]]:\n    var rows: List[List[Float64]] = []\n    var i = 0\n    while i < 4:\n        var row: List[Float64] = []\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n    print(map_list(rows, fn(row: List[Float64]) -> Int: len(row)))\n    print(any_list(rows, fn(row: List[Float64]) -> Bool: len(row) > 0))\n    print(fold_list(rows, 7, fn(acc: Int, row: List[Float64]) -> Int: acc + len(row)))\n    let none: List[List[Float64]] = []\n    print(map_list(none, fn(row: List[Float64]) -> Int: len(row)))\n";
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    vm.expect("runs");
}

#[test]
fn a_target_that_prints_prints_the_same_in_the_same_order() {
    let source = "fn build() -> List[List[Text]]:\n    var rows: List[List[Text]] = []\n    var i = 0\n    while i < 5:\n        var row: List[Text] = []\n        set row = list_push(row, \"a\" + int_to_text(i))\n        set row = list_push(row, \"b\")\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn show(row: List[Text]) -> Int:\n    print(row[0])\n    return len(row)\n\nfn main() -> Unit:\n    let rows = build()\n    print(map_list(rows, show))\n";
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    assert!(vm.expect("runs").starts_with("a0\na1\n"));
}
