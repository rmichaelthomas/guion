//! A closure that captures a list or text, called through a function value by a function in
//! machine code, runs in machine code: the captured values are held in the arena and passed by
//! handle. Every program is compared with machine code off: output, error code and message,
//! trace, the smallest instruction and allocation limit a run succeeds under, the run one below
//! failing identically, and a sweep of allocation limits.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{run_tier, same_tiers, smallest, with_allocation, with_steps};

fn compiled(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), sort_support::policy())
        .expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    instance.native_function_names()
}

fn sweep(label: &str, source: &str) {
    let top = smallest(false, source, &with_allocation, 1 << 22);
    for limit in (0..top + 64).step_by(5) {
        assert_eq!(
            run_tier(true, source, with_allocation(limit)).0,
            run_tier(false, source, with_allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
}

/// How many times the callers below run the closure.
const LOOP: &str = "fn call_int(f: fn(Int) -> Int, n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + f(i)\n        set i = i + 1\n    return total\n\n";

#[cfg(feature = "jit")]
#[test]
fn closures_that_capture_lists_of_every_kind_run_through_a_function_value() {
    let source = format!("{LOOP}fn call_float(f: fn(Int) -> Float64, n: Int) -> Float64:\n    var total = 0.0\n    var i = 0\n    while i < n:\n        set total = total + f(i)\n        set i = i + 1\n    return total\n\nfn call_bool(f: fn(Int) -> Bool, n: Int) -> Int:\n    var count = 0\n    var i = 0\n    while i < n:\n        if f(i):\n            set count = count + 1\n        set i = i + 1\n    return count\n\nfn main() -> Unit:\n    let ints = [10, 20, 30, 40]\n    let floats = [0.5, 1.5, 2.5]\n    let flags = [true, false, true]\n    let names = [\"ab\", \"cde\", \"f\"]\n    let word = \"hello\"\n    let k = 3\n    print(call_int(fn(i: Int) -> Int: ints[i % len(ints)] + k, 9))\n    print(call_float(fn(i: Int) -> Float64: floats[i % len(floats)], 7))\n    print(call_bool(fn(i: Int) -> Bool: flags[i % len(flags)], 10))\n    print(call_int(fn(i: Int) -> Int: len(names[i % len(names)]) + len(word), 6))\n    print(call_int(fn(i: Int) -> Int: len(word) * i + ints[0] + len(names), 5))\n");
    let out = same_tiers("captures", &source, true).expect("runs");
    assert_eq!(out.lines().count(), 5, "{out}");
    let names = compiled(&source);
    for name in ["call_int", "call_float", "call_bool"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    assert!(
        names.iter().any(|n| n.starts_with("lambda@")),
        "the closures have machine code: {names:?}"
    );
    sweep("captures", &source);
}

#[cfg(feature = "jit")]
#[test]
fn a_closure_that_appends_to_its_captured_list_leaves_it_as_it_was() {
    let source = format!("{LOOP}fn main() -> Unit:\n    let table = [1, 2, 3]\n    print(call_int(fn(i: Int) -> Int: len(list_push(table, i)) + table[0], 6))\n    print(table)\n    let again = call_int(fn(i: Int) -> Int: len(list_push(list_push(table, i), i)), 4)\n    print(again)\n    print(table)\n");
    let out = same_tiers("append to capture", &source, true).expect("runs");
    assert!(out.contains("[1, 2, 3]\n"), "{out}");
    sweep("append to capture", &source);
}

#[test]
fn many_closures_and_alternating_calls_find_their_own_captured_values() {
    let source = "fn alternate(f: fn(Int) -> Int, g: fn(Int) -> Int, n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total * 3 + f(i) - g(i)\n        set i = i + 1\n    return total\n\nfn one(xs: List[Int], extra: List[Int]) -> Int:\n    return alternate(fn(i: Int) -> Int: xs[i % len(xs)], fn(i: Int) -> Int: extra[i % len(extra)], 12)\n\nfn main() -> Unit:\n    var round = 0\n    var sum = 0\n    while round < 24:\n        let a = list_range(round, round + 3)\n        let b = list_range(round * 2, round * 2 + 5)\n        set sum = sum + one(a, b)\n        set round = round + 1\n    print(sum)\n";
    let out = same_tiers("many closures", source, false).expect("runs");
    assert!(!out.is_empty());
    sweep("many closures", source);
}

#[test]
fn errors_inside_a_closure_with_captured_lists_match() {
    let index = format!("{LOOP}fn main() -> Unit:\n    let table = [1, 2, 3]\n    print(call_int(fn(i: Int) -> Int: table[i], 6))\n");
    let divide = format!("{LOOP}fn main() -> Unit:\n    let divisors = [4, 2, 0]\n    let word = \"abc\"\n    print(call_int(fn(i: Int) -> Int: 100 / divisors[i % 3] + len(word), 6))\n");
    for (label, source) in [("index", index), ("divide", divide)] {
        let err = same_tiers(label, &source, false).expect_err(label);
        assert!(!err.is_empty());
        for limit in [1u64, 8, 20, 45, 90, 200] {
            assert_eq!(
                run_tier(true, &source, with_steps(limit)).0,
                run_tier(false, &source, with_steps(limit)).0,
                "{label} limit {limit}"
            );
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn more_closures_than_the_arena_remembers_survive_a_reclamation_of_handles() {
    // Twenty closures, each over its own list, called in turn for long enough that the arena
    // retires dead handles while cached and uncached captured lists are in use.
    let count = 20;
    let params: Vec<String> = (0..count)
        .map(|k| format!("f{k}: fn(Int) -> Int"))
        .collect();
    let calls: Vec<String> = (0..count).map(|k| format!("f{k}(i)")).collect();
    let makers: Vec<String> = (0..count)
        .map(|k| format!("fn(i: Int) -> Int: t{k}[i % len(t{k})] + {k}"))
        .collect();
    let lets: Vec<String> = (0..count)
        .map(|k| format!("    let t{k} = list_range({k}, {k} + 3 + {k} % 4)\n"))
        .collect();
    let source = format!(
        "fn drive({}, n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + {}\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n{}    print(drive({}, 700))\n",
        params.join(", "),
        calls.join(" + "),
        lets.concat(),
        makers.join(", ")
    );
    let (native, _) = run_tier(true, &source, sort_support::policy());
    let (vm, _) = run_tier(false, &source, sort_support::policy());
    assert_eq!(native, vm);
    assert!(vm.is_ok(), "{vm:?}");
    assert!(compiled(&source).iter().any(|n| n == "drive"));
    for limit in [10_000u64, 40_000, 90_000] {
        assert_eq!(
            run_tier(true, &source, with_steps(limit)).0,
            run_tier(false, &source, with_steps(limit)).0,
            "limit {limit}"
        );
    }
}
