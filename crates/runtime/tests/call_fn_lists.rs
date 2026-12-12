//! A call through a function value whose parameters or result are lists of Int, Float64, Bool or
//! Text, made inside machine code: the lists are passed and returned the way a direct call passes
//! them, and a target that cannot be entered from a function value (it updates a list in place)
//! or whose value the table does not know runs in the interpreter with the same result. Every
//! program is compared with machine code off: output, error code and message, trace, and the
//! smallest instruction limit and allocation limit a run succeeds under.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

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

fn limits_match(source: &str, label: &str) {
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
    assert_eq!(
        (a_native, s_native),
        (a_vm, s_vm),
        "{label}: allocation and step limits"
    );
}

fn same_everywhere(label: &str, source: &str) -> (String, usize) {
    let (native, calls) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(native, vm, "{label}");
    limits_match(source, label);
    let out = vm.unwrap_or_else(|(code, message, _)| panic!("{label}: {code}: {message}"));
    (out, calls)
}

#[cfg(feature = "jit")]
#[test]
fn list_parameters_of_every_kind_pass_through_a_function_value() {
    let source = "fn total(xs: List[Int]) -> Int:\n    var s = 0\n    for x in xs:\n        set s = s + x\n    return s\n\nfn weight(xs: List[Float64]) -> Float64:\n    return xs[0] * 2.0 + xs[len(xs) - 1]\n\nfn count_true(xs: List[Bool]) -> Int:\n    return len(filter_list(xs, fn(b: Bool) -> Bool: b))\n\nfn joined(xs: List[Text]) -> Int:\n    return len(xs[0]) + len(xs[len(xs) - 1]) * 10\n\nfn on_ints(f: fn(List[Int]) -> Int, xs: List[Int]) -> Int:\n    return f(xs) + f(xs) * 2\n\nfn on_floats(f: fn(List[Float64]) -> Float64, xs: List[Float64]) -> Float64:\n    return f(xs) + 0.5\n\nfn on_bools(f: fn(List[Bool]) -> Int, xs: List[Bool]) -> Int:\n    return f(xs)\n\nfn on_texts(f: fn(List[Text]) -> Int, xs: List[Text]) -> Int:\n    return f(xs)\n\nfn main() -> Unit:\n    print(on_ints(total, [1, 2, 3, 4]))\n    print(on_floats(weight, [1.5, 2.5, 3.5]))\n    print(on_bools(count_true, [true, false, true, true]))\n    print(on_texts(joined, [\"ab\", \"cde\", \"fghi\"]))\n    let extra = 5\n    print(on_ints(fn(xs: List[Int]) -> Int: total(xs) + extra, [10, 20]))\n";
    let (out, calls) = same_everywhere("list parameters", source);
    assert!(calls > 0);
    assert!(out.starts_with("30\n"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn list_results_of_every_kind_come_back_through_a_function_value() {
    let source = "fn doubled(xs: List[Int]) -> List[Int]:\n    return map_list(xs, fn(x: Int) -> Int: x * 2)\n\nfn halves(xs: List[Float64]) -> List[Float64]:\n    return map_list(xs, fn(x: Float64) -> Float64: x * 0.5)\n\nfn flipped(xs: List[Bool]) -> List[Bool]:\n    return map_list(xs, fn(b: Bool) -> Bool: not b)\n\nfn grow(xs: List[Int]) -> List[Int]:\n    return filter_list(xs, fn(x: Int) -> Bool: x > 1)\n\nfn texts(xs: List[Int]) -> List[Text]:\n    return map_list(xs, fn(x: Int) -> Text: int_to_text(x) + \"!\")\n\nfn via_ints(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let ys = f(xs)\n    return len(ys) * 100 + ys[0] + ys[len(ys) - 1]\n\nfn via_floats(f: fn(List[Float64]) -> List[Float64], xs: List[Float64]) -> Float64:\n    return f(xs)[1]\n\nfn via_bools(f: fn(List[Bool]) -> List[Bool], xs: List[Bool]) -> Int:\n    return len(filter_list(f(xs), fn(b: Bool) -> Bool: b))\n\nfn via_texts(f: fn(List[Int]) -> List[Text], xs: List[Int]) -> Int:\n    let ts = f(xs)\n    return len(ts[0]) + len(ts)\n\nfn pushed(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let ys = list_push(f(xs), 99)\n    return len(ys) * 1000 + ys[len(ys) - 1]\n\nfn main() -> Unit:\n    print(via_ints(doubled, [1, 2, 3]))\n    print(via_ints(grow, [1, 2, 3, 4]))\n    print(via_floats(halves, [1.0, 3.0, 5.0]))\n    print(via_bools(flipped, [true, false, false]))\n    print(via_texts(texts, [10, 20, 30]))\n    print(pushed(doubled, [4, 5]))\n    let k = 3\n    print(via_ints(fn(xs: List[Int]) -> List[Int]: map_list(xs, fn(x: Int) -> Int: x + k), [1, 2]))\n";
    let (out, calls) = same_everywhere("list results", source);
    assert!(calls > 0);
    assert!(out.starts_with("308\n"), "{out}");
}

#[test]
fn a_target_that_builds_its_result_in_place_runs_in_the_interpreter_with_the_same_result() {
    let source = "fn built(xs: List[Int]) -> List[Int]:\n    var out: List[Int] = []\n    for x in xs:\n        set out = list_push(out, x * x)\n    return out\n\nfn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    return len(f(xs)) + f(xs)[2]\n\nfn main() -> Unit:\n    print(via(built, [1, 2, 3, 4]))\n";
    same_everywhere("in place target", source);
}

#[test]
fn errors_through_a_function_value_with_list_arguments_match() {
    let index = "fn pick(xs: List[Int]) -> Int:\n    return xs[7]\n\nfn via(f: fn(List[Int]) -> Int, xs: List[Int]) -> Int:\n    return f(xs)\n\nfn main() -> Unit:\n    print(via(pick, [1, 2, 3]))\n";
    let divide = "fn ratio(xs: List[Int]) -> List[Int]:\n    return map_list(xs, fn(x: Int) -> Int: 100 / x)\n\nfn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    return len(f(xs))\n\nfn main() -> Unit:\n    print(via(ratio, [5, 0, 2]))\n";
    for (label, source) in [("index", index), ("divide", divide)] {
        let (native, _) = run(true, source, policy());
        let (vm, _) = run(false, source, policy());
        assert_eq!(native, vm, "{label}");
        vm.expect_err(label);
        for limit in [1u64, 5, 12, 25, 60] {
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
            assert_eq!(make(true), make(false), "{label} limit {limit}");
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_loop_of_calls_through_a_function_value_with_lists_charges_as_the_interpreter() {
    let source = "fn tail(xs: List[Int]) -> List[Int]:\n    return filter_list(xs, fn(x: Int) -> Bool: x > 2)\n\nfn sum_of(xs: List[Int]) -> Int:\n    return fold_list(xs, 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn drive(f: fn(List[Int]) -> List[Int], g: fn(List[Int]) -> Int, n: Int) -> Int:\n    let base = [1, 2, 3, 4, 5, 6]\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + g(f(base)) + i\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(drive(tail, sum_of, 40))\n";
    let (out, calls) = same_everywhere("loop", source);
    assert!(calls > 0);
    assert!(!out.is_empty());
}

#[test]
fn a_closure_that_captures_a_list_called_through_a_function_value_matches() {
    let source = "fn via(f: fn(List[Int]) -> Int, xs: List[Int]) -> Int:\n    return f(xs)\n\nfn main() -> Unit:\n    let table = [10, 20, 30]\n    let names = [\"a\", \"bb\"]\n    print(via(fn(xs: List[Int]) -> Int: xs[0] + table[1] + len(names[1]), [1, 2]))\n";
    same_everywhere("captured list", source);
}
