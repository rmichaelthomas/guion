//! `sort_by` (key and comparator forms), `sort_by_int_key` and `sort_by_key` inside machine code:
//! a function that sorts a list of Ints, Float64s or Bools has machine code, and every program
//! gives the same output, error, message and trace, and stops at the same step and allocation
//! limit, with machine code on and off.

#![allow(dead_code)]
// Some imports serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(unused_imports))]

mod sort_support;

use guion_compiler::compile;
use guion_runtime::{CancellationToken, HostPolicy, Runtime};
use sort_support::{both_with, policy};

/// Statements that make `xs`, a list of `n` Ints, in the function that holds them.
fn fill(n: &str) -> String {
    format!("    var xs: List[Int] = []\n    var fill_at = 0\n    while fill_at < {n}:\n        set xs = list_push(xs, (fill_at * 7919) % 101)\n        set fill_at = fill_at + 1\n")
}

const BUILD: &str = "fn order_floats(x: Float64, y: Float64) -> Int:\n    if x > y:\n        return 1\n    return 0 - 1\n\nfn bool_key(b: Bool) -> Int:\n    if b:\n        return 1\n    return 0\n\nfn key(x: Int) -> Int:\n    return x % 10\n\nfn by_distance(a: Int, b: Int) -> Int:\n    return a % 7 - b % 7\n\n";

/// Runs `source` with machine code on and off, checks the two agree, and returns the output and
/// the names of the functions that had machine code.
fn same_compiled(source: &str) -> (String, Vec<String>) {
    let artifact = compile("native-sorts.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let mut instance = Runtime::new()
        .load(artifact.clone(), policy())
        .expect("native runtime loads");
    instance.invoke("main", vec![]).expect("native run");
    let output = instance.take_output();
    let names = instance.native_function_names();
    let mut vm = Runtime::vm_only().load(artifact, policy()).unwrap();
    vm.invoke("main", vec![]).expect("VM run");
    assert_eq!(output, vm.take_output());
    (output, names)
}

fn assert_compiled(names: &[String], expected: &[&str]) {
    for name in expected {
        assert!(
            names.iter().any(|candidate| candidate == name),
            "`{name}` should have machine code: {names:?}"
        );
    }
}

#[cfg(feature = "jit")]
#[test]
fn every_sort_form_over_ints_floats_and_bools_is_machine_code_and_agrees_with_the_vm() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n{fill300}    let k = 3\n    let a = sort_by(xs, key)\n    let b = sort_by(xs, by_distance)\n    let c = sort_by(xs, fn(x: Int) -> Int: x % 10 + k)\n    let d = sort_by(xs, fn(x: Int, y: Int) -> Int: y - x + k - k)\n    let e = sort_by_int_key(xs, fn(x: Int) -> Int: (x * 31) % 17)\n    let fs = [3.5, 1.25, 2.0, 9.0, 0.5]\n    let f = sort_by(fs, fn(x: Float64) -> Float64: 0.0 - x)\n    let g = sort_by(fs, order_floats)\n    let h = sort_by([true, false, true, false], bool_key)\n    print(a[0] * 1000 + a[299])\n    print(b[0] * 1000 + b[299])\n    print(len(c) + c[0] + c[299])\n    print(d[0] * 1000 + d[299])\n    print(e[0] * 1000 + e[299])\n    print(f[0])\n    print(g[0])\n    print(h[0])\n    print(h[3])\n",
        fill300 = fill("300")
    );
    let (out, names) = same_compiled(&source);
    assert!(!out.is_empty());
    assert_compiled(&names, &["main"]);
}

#[cfg(feature = "jit")]
#[test]
fn a_main_that_builds_sorts_and_reads_is_machine_code_with_sorts_in_a_loop() {
    // The same sort at call sites visited many times: the decline memory and the pooled entries.
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    var total = 0\n    var round = 0\n    while round < 30:\n        let ys = sort_by(list_range(round, round + 50), fn(x: Int) -> Int: (x * 7 + round) % 11)\n        set total = total + ys[0] + ys[len(ys) - 1] + len(ys)\n        set round = round + 1\n    print(total)\n"
    );
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["main"]);
}

#[test]
fn empty_and_single_item_lists_sort_to_themselves() {
    let source = "fn main() -> Unit:\n    let none: List[Int] = []\n    let one = [5]\n    let a = sort_by(none, fn(x: Int) -> Int: x)\n    let b = sort_by(one, fn(x: Int, y: Int) -> Int: x - y)\n    let c = sort_by_int_key(one, fn(x: Int) -> Int: 0 - x)\n    var total = 0\n    var i = 0\n    while i < 5:\n        set total = total + len(a) + b[0] + c[0]\n        set i = i + 1\n    print(total)\n";
    let (out, _) = same_compiled(source);
    assert_eq!(out, "50\n");
}

#[test]
fn sorts_are_stable_for_equal_keys() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n{fill80}    let ys = sort_by(xs, fn(x: Int) -> Int: x % 3)\n    var total = 0\n    var i = 0\n    while i < len(ys):\n        set total = (total * 31 + ys[i]) % 1000003\n        set i = i + 1\n    print(total)\n    print(ys)\n",
        fill80 = fill("80")
    );
    same_compiled(&source);
}

#[test]
fn a_key_that_leaves_64_bits_gives_the_exact_vm_order() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    let xs = [3037000500, 2, 3037000499, 7, 3037000500]\n    let ys = sort_by_int_key(xs, fn(x: Int) -> Int: x * x * x)\n    let zs = sort_by(xs, fn(x: Int, y: Int) -> Int: x * x * x - y * y * y)\n    var i = 0\n    var total = 0\n    while i < 3:\n        set total = total + ys[0] + zs[4]\n        set i = i + 1\n    print(ys)\n    print(zs)\n    print(total)\n"
    );
    same_compiled(&source);
}

#[test]
fn errors_inside_keys_and_comparators_keep_code_message_and_trace() {
    for body in [
        "sort_by(xs, fn(x: Int) -> Int: 100 / (x % 5))",
        "sort_by_int_key(xs, fn(x: Int) -> Int: 100 / (x % 5))",
        "sort_by(xs, fn(x: Int, y: Int) -> Int: 100 / (x % 5) - y)",
    ] {
        let source = format!(
            "{BUILD}fn main() -> Unit:\n{fill60}    var i = 0\n    while i < 2:\n        let ys = {body}\n        print(ys[0])\n        set i = i + 1\n",
            fill60 = fill("60")
        );
        let result = both_with(&source, policy());
        assert_eq!(result.native, result.vm, "{body}");
        let (code, _, trace) = result.native.unwrap_err();
        assert_eq!(code, "R_DIV_ZERO", "{body}");
        assert!(!trace.is_empty());
    }
}

#[test]
fn step_and_allocation_limits_stop_both_tiers_at_the_same_place() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n{fill200}    let a = sort_by(xs, key)\n    let b = sort_by(xs, fn(x: Int, y: Int) -> Int: x % 13 - y % 13)\n    let c = sort_by_int_key(a, fn(x: Int) -> Int: 0 - x)\n    var i = 0\n    var total = 0\n    while i < 3:\n        set total = total + a[i] + b[i] + c[i]\n        set i = i + 1\n    print(total)\n",
        fill200 = fill("200")
    );
    let baseline = both_with(&source, policy());
    assert_eq!(baseline.native, baseline.vm);
    baseline.native.expect("runs");
    for limit in (300..9000).step_by(173) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in (3_000..120_000).step_by(2_900) {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[test]
fn a_cancelled_sort_stops_with_the_same_error() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n{fill2000}    let ys = sort_by(xs, key)\n    print(len(ys))\n",
        fill2000 = fill("2000")
    );
    let artifact = compile("cancel.gu", &source).unwrap();
    let mut codes = Vec::new();
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime.load(artifact.clone(), policy()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        codes.push(
            instance
                .invoke_with_cancellation("main", vec![], token)
                .map(|_| ())
                .map_err(|error| error.code.to_string()),
        );
    }
    assert_eq!(codes[0], codes[1]);
    assert_eq!(codes[0].clone().unwrap_err(), "R_CANCELLED");
}

#[test]
fn a_sort_of_a_text_list_runs_in_machine_code() {
    let source = "fn main() -> Unit:\n    let names = [\"pear\", \"fig\", \"apple\"]\n    let sorted = sort_by(names, fn(s: Text) -> Int: len(s))\n    print(sorted)\n";
    let (out, names) = same_compiled(source);
    assert!(out.find("fig") < out.find("pear") && out.find("pear") < out.find("apple"));
    #[cfg(feature = "jit")]
    assert!(names.iter().any(|name| name == "main"), "{names:?}");
    #[cfg(not(feature = "jit"))]
    let _ = names;
}

#[test]
fn parallel_map_with_captures_gives_the_same_results_with_machine_code_on_and_off() {
    // `parallel_map` and `try_parallel_map` are called from machine code, the interpreter's
    // workers run the worker body (which has machine code), and a closure that captures values
    // is accepted.
    let source = "import \"std:process\"\n\nfn main() -> Unit:\n    let k = 10\n    let scale = 3\n    let inputs = list_range(1, 33)\n    let r = parallel_map(inputs, fn(x: Int) -> Int: x * scale + k, 4)\n    let t = try_parallel_map(inputs, fn(x: Int) -> Int: 100 / (x - 5) + k, Workers(at_once=4, each_ms=0, all_ms=0))\n    print(unwrap(r))\n    print(len(t))\n    print(t[0])\n    print(t[4])\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.contains("R_DIV_ZERO"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn a_function_with_sorts_runs_to_the_end_in_machine_code_without_leaving_it() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n{fill400}    let a = sort_by(xs, key)\n    let b = sort_by_int_key(a, fn(x: Int) -> Int: 0 - x)\n    print(a[0] + b[0] + len(b))\n",
        fill400 = fill("400")
    );
    let artifact = compile("sorts.gu", &source).unwrap();
    let mut instance = Runtime::new().load(artifact, policy()).unwrap();
    instance.invoke("main", vec![]).unwrap();
    assert_eq!(instance.native_deoptimizations(), 0);
    assert!(instance
        .native_function_names()
        .iter()
        .any(|name| name == "main"));
}
