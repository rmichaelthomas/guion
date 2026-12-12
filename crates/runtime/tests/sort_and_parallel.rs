//! Sorts and parallel work call their key, comparator or worker through machine code with raw
//! words when it has some. Every program gives the same output, error, message and trace with
//! machine code on and off.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_compiler::compile;
use guion_runtime::{CancellationToken, HostPolicy, Runtime};
use sort_support::{both_with, policy, same, BUILD};

#[cfg(feature = "jit")]
#[test]
fn key_sorts_with_int_float_and_text_keys_match_and_use_machine_code() {
    let source = format!(
        "{BUILD}fn key(x: Int) -> Int:\n    return x % 10\n\nfn fkey(x: Int) -> Float64:\n    return 0.5 * int_to_float(x % 7)\n\nfn tkey(x: Int) -> Text:\n    return int_to_text(x % 13)\n\nfn main() -> Unit:\n    let xs = build(80)\n    print(sort_by(xs, key))\n    print(sort_by(xs, fkey))\n    print(sort_by(xs, tkey))\n    print(sort_by_int_key(xs, key))\n    print(sort_by(xs, fn(x: Int) -> Int: 0 - x))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
    assert!(result.native_calls > 0);
}

#[test]
fn equal_keys_keep_their_input_order() {
    // Pairs of (key, tag) as records would need more setup: tag each item in its low digits.
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    let xs = map_list(list_range(0, 60), fn(i: Int) -> Int: (i % 4) * 1000 + i)\n    print(sort_by(xs, fn(x: Int) -> Int: x / 1000))\n    print(sort_by_int_key(xs, fn(x: Int) -> Int: x / 1000))\n    print(sort_by(xs, fn(a: Int, b: Int) -> Int: a / 1000 - b / 1000))\n"
    );
    let out = same(&source);
    assert!(out.contains("56, 1001, 1005"), "{out}");
}

#[test]
fn comparator_sorts_below_and_above_the_insertion_limit_match() {
    for n in [0, 1, 2, 20, 32, 33, 200] {
        let source = format!(
            "{BUILD}fn by_mod(a: Int, b: Int) -> Int:\n    return a % 10 - b % 10\n\nfn main() -> Unit:\n    let xs = build({n})\n    print(sort_by(xs, by_mod))\n    print(sort_by(xs, fn(a: Int, b: Int) -> Int: b - a))\n    let floats = map_list(xs, fn(x: Int) -> Float64: 0.25 * int_to_float(x))\n    print(sort_by(floats, fn(a: Float64, b: Float64) -> Int: float_to_int(a * 4.0) % 5 - float_to_int(b * 4.0) % 5))\n"
        );
        let result = both_with(&source, policy());
        assert_eq!(result.native, result.vm, "n {n}");
        result.native.expect("runs");
    }
}

#[test]
fn a_comparator_error_keeps_its_code_message_and_trace() {
    let source = format!(
        "{BUILD}fn cmp(a: Int, b: Int) -> Int:\n    return 100 / (a - 50) + b\n\nfn main() -> Unit:\n    print(sort_by(build(60), cmp))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    let (code, _, trace) = result.native.unwrap_err();
    assert_eq!(code, "R_DIV_ZERO");
    assert!(!trace.is_empty());
}

#[test]
fn step_and_allocation_limits_in_sorts_match_the_vm() {
    let source = format!(
        "{BUILD}fn key(x: Int) -> Int:\n    return x % 10\n\nfn main() -> Unit:\n    let xs = build(120)\n    print(len(sort_by(xs, key)))\n    print(len(sort_by(xs, fn(a: Int, b: Int) -> Int: a % 3 - b % 3)))\n    print(len(sort_by_int_key(xs, fn(x: Int) -> Int: x + 3)))\n"
    );
    let mut stopped = 0;
    for limit in (200..20_000).step_by(211) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
        if result.vm.is_err() {
            stopped += 1;
        }
    }
    assert!(stopped > 10);
    for limit in [2_000_000, 200_000, 40_000, 20_000, 10_000, 6_000, 3_000] {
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
fn a_cancelled_sort_stops_with_machine_code_on_and_off() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    print(len(sort_by(build(5000), fn(a: Int, b: Int) -> Int: a % 3 - b % 3)))\n"
    );
    let artifact = compile("sort.gu", &source).unwrap();
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime.load(artifact.clone(), policy()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let error = instance
            .invoke_with_cancellation("main", vec![], token)
            .unwrap_err();
        assert_eq!(error.code, "R_CANCELLED");
    }
}

#[test]
fn parallel_map_with_a_named_worker_matches_the_vm() {
    let source = "fn work(x: Int) -> Int:\n    var n = 0\n    var i = 0\n    while i < 200:\n        set n = n + x % 7 + i\n        set i = i + 1\n    return n\n\nfn half(x: Float64) -> Float64:\n    return x * 0.5\n\nfn main() -> Unit:\n    print(parallel_map(list_range(0, 40), work, 4))\n    print(parallel_map([1.5, 2.5], half, 2))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
}

#[test]
fn parallel_map_reports_the_same_failing_item_and_trace() {
    let source = "fn recip(x: Int) -> Int:\n    return 100 / x\n\nfn main() -> Unit:\n    print(parallel_map([5, 0, 2], recip, 2))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
}

#[test]
fn try_parallel_map_reports_each_failing_item() {
    let source = "import \"std:process\"\n\nfn recip(x: Int) -> Int:\n    return 100 / x\n\nfn main() -> Unit:\n    let rs = try_parallel_map([5, 0, 2, 0], recip, Workers(2, 0, 0))\n    print(len(rs))\n    print(rs)\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.contains("R_DIV_ZERO"), "{out}");
}

#[test]
fn try_parallel_map_deadlines_stop_the_slow_item() {
    let source = "import \"std:process\"\n\nfn spin(n: Int) -> Int:\n    var i = 0\n    while i < n:\n        set i = i + 1\n    return i\n\nfn main() -> Unit:\n    let rs = try_parallel_map([10, 4000000000, 20], spin, Workers(at_once=3, each_ms=400, all_ms=0))\n    print(len(rs))\n    print(rs[0])\n    print(rs[2])\n    print(is_ok(rs[1]))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.ends_with("false\n"), "{out}");
}

#[test]
fn a_parallel_worker_that_prints_keeps_its_output_in_order() {
    let source = "fn work(x: Int) -> Int:\n    print(x)\n    return x * 2\n\nfn main() -> Unit:\n    print(parallel_map([1, 2, 3], work, 3))\n";
    assert_eq!(same(source), "1\n2\n3\nOk([2, 4, 6])\n");
}
