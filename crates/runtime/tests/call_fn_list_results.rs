//! A function that takes a function value and calls it with a list, binding or using the list it
//! returns, runs in machine code. The list a function value returns is never known to be held by
//! the caller alone (the callee may return its own parameter or a list it captured), so the
//! caller only reads it; a caller that pushes to it stays in the interpreter. Every program is
//! compared with machine code off: output, error code and message, trace, and the smallest
//! instruction limit and allocation limit a run succeeds under, with the run one below failing
//! the same way.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, policy, run_with, RunResult};

fn run(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    run_with(runtime, source, policy)
}

fn compiled(source: &str) -> Vec<String> {
    let mut instance = Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    instance.native_function_names()
}

fn allocation(limit: u64) -> HostPolicy {
    HostPolicy {
        allocation_limit_bytes: limit as usize,
        ..policy()
    }
}

fn steps(limit: u64) -> HostPolicy {
    HostPolicy {
        instruction_limit: limit,
        ..policy()
    }
}

fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy) -> u64 {
    let (mut low, mut high) = (0, 1u64 << 22);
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

/// Output, errors and traces agree; the smallest successful limits agree; the run one below each
/// fails identically on both tiers; and a sweep of allocation limits agrees everywhere.
fn same_everywhere(label: &str, source: &str) -> String {
    let (native, _) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm, "{label}");
    for (name, make) in [
        ("allocation", &allocation as &dyn Fn(u64) -> HostPolicy),
        ("steps", &steps),
    ] {
        let a = smallest(true, source, make);
        let b = smallest(false, source, make);
        assert_eq!(a, b, "{label}: smallest {name} limit");
        if a > 0 {
            assert_eq!(
                run(true, source, make(a - 1)).0,
                run(false, source, make(a - 1)).0,
                "{label}: one below the {name} limit"
            );
            assert!(run(true, source, make(a - 1)).0.is_err(), "{label}");
        }
    }
    let top = smallest(false, source, &allocation);
    for limit in (0..top + 64).step_by(7) {
        assert_eq!(
            run(true, source, allocation(limit)).0,
            run(false, source, allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
    vm.unwrap_or_else(|(code, message, _)| panic!("{label}: {code}: {message}"))
}

const CALLEES: &str = "fn keep(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn fresh(xs: List[Int]) -> List[Int]:\n    return map_list(xs, fn(x: Int) -> Int: x + 100)\n\n";

#[cfg(feature = "jit")]
#[test]
fn the_list_a_function_value_returns_binds_to_a_local_in_machine_code() {
    let source = format!("{CALLEES}fn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let ys = f(xs)\n    return len(ys) * 1000 + ys[0] + ys[len(ys) - 1]\n\nfn main() -> Unit:\n    let cap = [7, 8, 9]\n    print(via(keep, [1, 2, 3]))\n    print(via(fresh, [1, 2]))\n    print(via(fn(a: List[Int]) -> List[Int]: cap, [4]))\n    print(via(fn(a: List[Int]) -> List[Int]: a, [5, 6]))\n");
    let out = same_everywhere("bound result", &source);
    assert_eq!(out, "3004\n2203\n3016\n2011\n", "{out}");
    let names = compiled(&source);
    assert!(names.iter().any(|n| n == "via"), "{names:?}");
}

#[test]
fn a_caller_that_pushes_to_the_returned_list_leaves_the_argument_and_the_capture_alone() {
    let source = format!("{CALLEES}fn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    var ys = f(xs)\n    var i = 0\n    while i < 4:\n        set ys = list_push(ys, i)\n        set i = i + 1\n    return len(ys)\n\nfn main() -> Unit:\n    let xs = [1, 2, 3]\n    let cap = [7, 8]\n    print(via(keep, xs))\n    print(via(fresh, xs))\n    print(via(fn(a: List[Int]) -> List[Int]: cap, xs))\n    print(xs)\n    print(cap)\n");
    let out = same_everywhere("push to result", &source);
    assert_eq!(out, "7\n7\n6\n[1, 2, 3]\n[7, 8]\n");
    // The caller appends in place, so it stays where the holder count is exact.
    assert!(!compiled(&source).iter().any(|n| n == "via"));
}

#[cfg(feature = "jit")]
#[test]
fn a_loop_of_calls_that_each_read_the_returned_list_matches() {
    let source = format!("{CALLEES}fn drive(f: fn(List[Int]) -> List[Int], base: List[Int], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let ys = f(base)\n        set total = total + len(ys) + ys[i % len(ys)]\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let base = [3, 1, 4, 1, 5]\n    print(drive(keep, base, 30))\n    print(drive(fresh, base, 30))\n    print(base)\n");
    let out = same_everywhere("loop", &source);
    assert!(out.ends_with("[3, 1, 4, 1, 5]\n"), "{out}");
    let names = compiled(&source);
    assert!(names.iter().any(|n| n == "drive"), "{names:?}");
}

#[test]
fn the_returned_list_passes_on_to_another_function_value_and_into_a_comparison() {
    let source = format!("{CALLEES}fn twice(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Bool:\n    let ys = f(xs)\n    let zs = f(ys)\n    return ys == zs\n\nfn total(xs: List[Int]) -> Int:\n    return fold_list(xs, 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn sum_via(f: fn(List[Int]) -> List[Int], g: fn(List[Int]) -> Int, xs: List[Int]) -> Int:\n    let ys = f(xs)\n    return g(ys) + g(ys)\n\nfn main() -> Unit:\n    print(twice(keep, [1, 2]))\n    print(twice(fresh, [1, 2]))\n    print(sum_via(fresh, total, [1, 2, 3]))\n    print(sum_via(keep, total, [1, 2, 3]))\n");
    let out = same_everywhere("chained", &source);
    assert_eq!(out, "true\nfalse\n612\n12\n");
}

#[test]
fn errors_after_a_list_comes_back_through_a_function_value_match() {
    let source = format!("{CALLEES}fn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let ys = f(xs)\n    return ys[9]\n\nfn main() -> Unit:\n    print(via(fresh, [1, 2]))\n");
    let (native, _) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(native, vm);
    vm.expect_err("index error");
    for limit in [1u64, 8, 20, 40, 80] {
        assert_eq!(
            run(true, &source, steps(limit)).0,
            run(false, &source, steps(limit)).0,
            "limit {limit}"
        );
    }
}
