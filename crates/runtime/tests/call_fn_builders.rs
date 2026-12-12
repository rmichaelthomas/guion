//! A function that appends to a list of its own (`list_push` on a local it made) is entered
//! through a function value in machine code, as it is when called by name. Every program is
//! compared with machine code off: output, error code and message, trace, the smallest
//! instruction and allocation limit a run succeeds under, the run one below failing identically,
//! and a sweep of allocation limits.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{run_tier, same_tiers, with_allocation, with_steps};

fn compiled(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), sort_support::policy())
        .expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    instance.native_function_names()
}

fn sweep(label: &str, source: &str) {
    let top = sort_support::smallest(false, source, &with_allocation, 1 << 22);
    for limit in (0..top + 64).step_by(5) {
        assert_eq!(
            run_tier(true, source, with_allocation(limit)).0,
            run_tier(false, source, with_allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
}

const BUILDERS: &str = "fn squares(xs: List[Int]) -> List[Int]:\n    var out: List[Int] = []\n    var j = 0\n    while j < len(xs):\n        set out = list_push(out, xs[j] * xs[j])\n        set j = j + 1\n    return out\n\nfn halves(xs: List[Float64]) -> List[Float64]:\n    var out: List[Float64] = []\n    var j = 0\n    while j < len(xs):\n        set out = list_push(out, xs[j] * 0.5)\n        set j = j + 1\n    return out\n\nfn signs(xs: List[Int]) -> List[Bool]:\n    var out: List[Bool] = []\n    var j = 0\n    while j < len(xs):\n        set out = list_push(out, xs[j] > 2)\n        set j = j + 1\n    return out\n\nfn labels(xs: List[Int]) -> List[Text]:\n    var out: List[Text] = []\n    var j = 0\n    while j < len(xs):\n        set out = list_push(out, \"n\" + int_to_text(xs[j]))\n        set j = j + 1\n    return out\n\n";

#[cfg(feature = "jit")]
#[test]
fn builders_of_every_item_kind_run_through_a_function_value() {
    let source = format!("{BUILDERS}fn ints(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let ys = f(xs)\n    return len(ys) * 100 + ys[0] + ys[len(ys) - 1]\n\nfn floats(f: fn(List[Float64]) -> List[Float64], xs: List[Float64]) -> Float64:\n    return f(xs)[1] + int_to_float(len(f(xs)))\n\nfn bools(f: fn(List[Int]) -> List[Bool], xs: List[Int]) -> Int:\n    return len(filter_list(f(xs), fn(b: Bool) -> Bool: b))\n\nfn texts(f: fn(List[Int]) -> List[Text], xs: List[Int]) -> Int:\n    let ts = f(xs)\n    return len(ts[0]) + len(ts) * 10\n\nfn main() -> Unit:\n    print(ints(squares, [1, 2, 3, 4]))\n    print(floats(halves, [1.0, 3.0, 5.0]))\n    print(bools(signs, [1, 2, 3, 4, 5]))\n    print(texts(labels, [10, 20, 30]))\n");
    let out = same_tiers("builders", &source, true).expect("runs");
    assert_eq!(out, "417\n4.5\n3\n33\n", "{out}");
    let names = compiled(&source);
    for name in ["squares", "halves", "signs", "ints", "floats"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    sweep("builders", &source);
}

#[cfg(feature = "jit")]
#[test]
fn a_loop_of_calls_to_a_builder_through_a_function_value_charges_as_the_interpreter() {
    let source = format!("{BUILDERS}fn drive(f: fn(List[Int]) -> List[Int], base: List[Int], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + len(f(base)) + f(base)[i % len(base)]\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(drive(squares, [3, 1, 4, 1, 5, 9], 50))\n");
    same_tiers("loop", &source, true).expect("runs");
    sweep("loop", &source);
    assert!(compiled(&source).iter().any(|n| n == "drive"));
}

#[test]
fn a_builder_that_fails_part_way_fails_the_same_way_through_a_function_value() {
    let index = format!("{BUILDERS}fn broken(xs: List[Int]) -> List[Int]:\n    var out: List[Int] = []\n    var j = 0\n    while j < len(xs) + 2:\n        set out = list_push(out, xs[j])\n        set j = j + 1\n    return out\n\nfn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    return len(f(xs))\n\nfn main() -> Unit:\n    print(via(squares, [1, 2]))\n    print(via(broken, [1, 2, 3]))\n");
    let divide = "fn ratios(xs: List[Int]) -> List[Int]:\n    var out: List[Int] = []\n    var j = 0\n    while j < len(xs):\n        set out = list_push(out, 100 / xs[j])\n        set j = j + 1\n    return out\n\nfn via(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    return len(f(xs))\n\nfn main() -> Unit:\n    print(via(ratios, [5, 0, 2]))\n";
    for (label, source) in [("index", index.as_str()), ("divide", divide)] {
        let err = same_tiers(label, source, false).expect_err(label);
        assert!(!err.is_empty());
        for limit in [1u64, 6, 15, 30, 60, 120] {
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
fn a_builder_through_a_function_value_beside_a_list_it_was_given_leaves_it_alone() {
    let source = format!("{BUILDERS}fn twice(f: fn(List[Int]) -> List[Int], xs: List[Int]) -> Int:\n    let a = f(xs)\n    let b = f(a)\n    return len(a) + b[len(b) - 1] + xs[0]\n\nfn main() -> Unit:\n    let xs = [2, 3, 4]\n    print(twice(squares, xs))\n    print(xs)\n");
    let out = same_tiers("given list", &source, true).expect("runs");
    assert!(out.ends_with("[2, 3, 4]\n"), "{out}");
    sweep("given list", &source);
}
