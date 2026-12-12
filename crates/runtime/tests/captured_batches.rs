//! `map_list`, `filter_list`, `fold_list`, `any_list`, `all_list` and the sorts, run by a function
//! that stays in the interpreter (it pushes a list onto a list), call a closure that captures a
//! list, an array or a function value through machine code with the captured value held in the
//! arena for the whole run. Every program is compared with machine code off: output, error code
//! and message, trace, and the smallest instruction limit and allocation limit a run succeeds
//! under.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

/// A `main` that stays in the interpreter, whatever `body` holds.
fn hosted(body: &str) -> String {
    format!(
        "fn main() -> Unit:\n    var pad: List[List[Int]] = []\n    set pad = list_push(pad, [1])\n    let xs = list_range(0, 40)\n{body}"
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

/// The same result, error and limits in both tiers; returns the output.
fn same_everywhere(label: &str, body: &str) -> String {
    let source = hosted(body);
    let (native, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm, "{label}");
    let mut mismatches = Vec::new();
    limits_match(&source, label, &mut mismatches);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    assert!(calls > 0, "{label}: no machine code ran");
    vm.unwrap_or_else(|(code, message, _)| panic!("{label}: {code}: {message}"))
}

#[cfg(feature = "jit")]
#[test]
fn closures_capturing_lists_of_every_kind_match_the_interpreter() {
    let body = "    let ints = [10, 20, 30, 40]\n    let floats = [0.5, 1.5, 2.5, 3.5]\n    let bools = [true, false, true, false]\n    let names = [\"a\", \"bb\", \"ccc\", \"dddd\"]\n    print(map_list(xs, fn(x: Int) -> Int: ints[x % 4] + len(names[x % 4])))\n    print(map_list(xs, fn(x: Int) -> Float64: floats[x % 4] * int_to_float(x)))\n    print(map_list(xs, fn(x: Int) -> Bool: bools[x % 4]))\n    print(filter_list(xs, fn(x: Int) -> Bool: bools[x % 4] and ints[x % 4] > 10))\n    print(fold_list(xs, 0, fn(a: Int, x: Int) -> Int: a + ints[x % 4] * len(names[x % 4])))\n    print(fold_list(floats, 0.0, fn(a: Float64, f: Float64) -> Float64: a + f * int_to_float(ints[0])))\n    print(any_list(xs, fn(x: Int) -> Bool: floats[x % 4] > 3.0))\n    print(all_list(xs, fn(x: Int) -> Bool: ints[x % 4] >= 10))\n    print(sort_by_int_key(xs, fn(x: Int) -> Int: ints[x % 4] - x))\n    print(sort_by(xs, fn(x: Int) -> Int: len(names[x % 4]) * 100 - x))\n";
    let out = same_everywhere("captured lists", body);
    assert!(out.contains("11, 22, 33"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn closures_capturing_arrays_and_function_values_match_the_interpreter() {
    let body = "    let table = array_i64([5, 6, 7, 8])\n    let weights = array_f64([0.5, 1.0, 1.5, 2.0])\n    let triple = fn(x: Int) -> Int: x * 3\n    let k = 4\n    let add_k = fn(x: Int) -> Int: x + k\n    fn named(x: Int) -> Int:\n        return x + 100\n    let f = named\n    print(map_list(xs, fn(x: Int) -> Int: array_get(table, x % 4) + x))\n    print(map_list(xs, fn(x: Int) -> Float64: array_get(weights, x % 4) * int_to_float(x)))\n    print(map_list(xs, fn(x: Int) -> Int: triple(add_k(x))))\n    print(map_list(xs, fn(x: Int) -> Int: f(x) + triple(x)))\n    print(filter_list(xs, fn(x: Int) -> Bool: triple(x) % 2 == 0 and array_get(table, x % 4) > 5))\n    print(fold_list(xs, 1, fn(a: Int, x: Int) -> Int: (a * 7 + f(x)) % 1000003))\n    print(any_list(xs, fn(x: Int) -> Bool: add_k(x) == 41))\n";
    let out = same_everywhere("captured arrays and functions", body);
    assert!(out.starts_with("[5"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn a_captured_list_longer_than_a_small_list_and_a_long_run_match() {
    let body = "    var table: List[Int] = []\n    var i = 0\n    while i < 300:\n        set table = list_push(table, (i * 37) % 101)\n        set i = i + 1\n    let long = list_range(0, 600)\n    print(fold_list(long, 0, fn(a: Int, x: Int) -> Int: a + table[x % 300]))\n    print(len(filter_list(long, fn(x: Int) -> Bool: table[x % 300] > 50)))\n";
    same_everywhere("long captured list", body);
}

#[cfg(feature = "jit")]
#[test]
fn a_target_that_loops_and_allocates_while_holding_captured_lists_matches() {
    // The target builds enough lists for the arena to retire handles at a loop safepoint; the
    // captured list must still be the same list for the next element.
    let body = "    let table = [3, 1, 4, 1, 5, 9, 2, 6]\n    let names = [\"p\", \"qq\", \"rrr\"]\n    fn churn(x: Int) -> Int:\n        var total = 0\n        var j = 0\n        while j < 2600:\n            let tmp = [j, j + 1, x]\n            set total = total + tmp[2] + table[j % 8] + len(names[j % 3])\n            set j = j + 1\n        return total\n    print(map_list(list_range(0, 6), churn))\n    print(map_list(list_range(0, 4), fn(x: Int) -> Int: churn(x) + table[x] + len(names[x % 3])))\n";
    let source = hosted(body);
    let (native, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm);
    assert!(calls > 0);
    vm.expect("runs");
}

#[test]
fn errors_in_a_target_with_a_captured_list_match_in_code_message_and_trace() {
    let index_error =
        hosted("    let table = [1, 2, 3]\n    print(map_list(xs, fn(x: Int) -> Int: table[x]))\n");
    let divide_error = hosted("    let table = [1, 2, 0, 4]\n    print(map_list(xs, fn(x: Int) -> Int: 100 / table[x % 4]))\n");
    for (label, source) in [("index", index_error), ("divide", divide_error)] {
        let (native, _) = run(true, &source, policy());
        let (vm, _) = run(false, &source, policy());
        assert_eq!(native, vm, "{label}");
        vm.expect_err(label);
        for limit in [1u64, 10, 40, 90, 200, 600] {
            let make = |native: bool| {
                run(
                    native,
                    &source,
                    HostPolicy {
                        instruction_limit: limit,
                        ..policy()
                    },
                )
                .0
            };
            assert_eq!(make(true), make(false), "{label} limit {limit}");
        }
    }
}

#[test]
fn a_target_that_prints_and_one_that_appends_to_its_capture_match() {
    let body = "    let table = [7, 8, 9]\n    fn show(x: Int) -> Int:\n        print(table[x % 3])\n        return x\n    fn grown(x: Int) -> Int:\n        var copy = table\n        set copy = list_push(copy, x)\n        return len(copy) + copy[3]\n    print(map_list(list_range(0, 5), show))\n    print(map_list(list_range(0, 5), grown))\n    print(table)\n";
    let source = hosted(body);
    let (native, _) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm);
    vm.expect("runs");
}

#[cfg(feature = "jit")]
#[test]
fn row_elements_and_captured_lists_together_match() {
    let source = "fn build() -> List[List[Float64]]:\n    var rows: List[List[Float64]] = []\n    var i = 0\n    while i < 30:\n        var row: List[Float64] = []\n        set row = list_push(row, int_to_float(i))\n        set row = list_push(row, int_to_float(i * 2))\n        set rows = list_push(rows, row)\n        set i = i + 1\n    return rows\n\nfn main() -> Unit:\n    let rows = build()\n    let weights = [0.5, 2.0]\n    let labels = [\"a\", \"b\"]\n    print(map_list(rows, fn(row: List[Float64]) -> Float64: row[0] * weights[0] + row[1] * weights[1]))\n    print(fold_list(rows, 0, fn(a: Int, row: List[Float64]) -> Int: a + len(row) + len(labels[0])))\n    print(any_list(rows, fn(row: List[Float64]) -> Bool: row[1] > weights[1] * 20.0))\n";
    let (native, calls) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm);
    assert!(calls > 0);
    let mut mismatches = Vec::new();
    limits_match(source, "rows and captures", &mut mismatches);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[cfg(feature = "jit")]
#[test]
fn a_closure_that_only_captures_an_array_runs_in_machine_code_and_matches() {
    // `main` stays in the interpreter, so a machine-code call can only be the closure's.
    let source = hosted("    let table = array_i64([5, 6, 7, 8])\n    let weights = array_f64_linspace(0.5, 2.0, 4)\n    print(map_list(xs, fn(x: Int) -> Int: array_get(table, x % 4) + array_size(table)))\n    print(fold_list(xs, 0.0, fn(a: Float64, x: Int) -> Float64: a + array_get(weights, x % 4) + array_mean(weights)))\n    print(filter_list(xs, fn(x: Int) -> Bool: array_get(table, x % 4) > 6))\n");
    let (native, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm);
    assert!(
        calls >= 120,
        "the closures ran {calls} times in machine code"
    );
    let mut mismatches = Vec::new();
    limits_match(&source, "array only", &mut mismatches);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    // An index past the end faults in the same place, with the same message.
    let faulting = hosted("    let table = array_i64([5, 6, 7])\n    print(map_list(xs, fn(x: Int) -> Int: array_get(table, x)))\n");
    let (native, _) = run(true, &faulting, policy());
    let (vm, _) = run(false, &faulting, policy());
    assert_eq!(native, vm);
    assert!(vm.unwrap_err().0.contains("R_ARRAY_INDEX"));
}

#[cfg(feature = "jit")]
#[test]
fn a_target_that_allocates_while_holding_a_captured_array_matches() {
    // The target builds enough lists for the arena to retire handles; the array must still be
    // the same array for the next element.
    let body = "    let table = array_i64([3, 1, 4, 1, 5, 9, 2, 6])\n    fn churn(x: Int) -> Int:\n        var total = 0\n        var j = 0\n        while j < 2600:\n            let tmp = [j, j + 1, x]\n            set total = total + tmp[2] + array_get(table, j % 8)\n            set j = j + 1\n        return total\n    print(map_list(list_range(0, 6), churn))\n";
    let source = hosted(body);
    let (native, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm);
    assert!(calls > 0);
    vm.expect("runs");
}
