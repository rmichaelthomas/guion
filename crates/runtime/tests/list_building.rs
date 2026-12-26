//! Functions that build lists in machine code: `list_push` into a local in a loop, `list_set` on
//! it, lists made fresh each round, and `list_argsort`. Every program gives the same output,
//! error, message and trace with machine code on and off, and the same allocation and step
//! charges (a limit sweep stops both at the same place).

// Some imports serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(unused_imports))]
#![allow(dead_code)]

mod sort_support;

use guion_compiler::compile;
use guion_runtime::{CancellationToken, HostPolicy, Runtime};
use sort_support::{both_with, policy};

/// Runs `source` with machine code on and off, checks the two agree, and returns the output and
/// the names of the functions that had machine code.
fn same_compiled(source: &str) -> (String, Vec<String>) {
    let artifact = compile("list-building.gu", source)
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

/// Runs the source under a sweep of step and allocation limits and requires the two tiers to
/// stop at the same place with the same error.
fn sweep_limits(source: &str, steps: std::ops::Range<u64>, step_by: usize, allocations: &[usize]) {
    for limit in steps.step_by(step_by) {
        let result = both_with(
            source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in allocations {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: *limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

// ---- Allocation counted from the thread's own charges ----

#[test]
fn a_bridged_list_operation_beside_a_task_that_allocates_matches_the_vm() {
    // The task charges the shared allocation pool while the parent runs list operations through
    // the bridge. What those operations charged is counted from the parent's own charges, not
    // from the difference of the pool, so a replay gives back exactly that much.
    let source = "fn churn(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return len(xs)\n\nfn joined(a: List[Int], b: List[Int], k: Int) -> Int:\n    let both = list_concat(a, b)\n    let r = list_reverse(both)\n    return len(r) + list_sum(r) + k * 3037000500 * 3037000500 - k * 3037000500 * 3037000500\n\nfn main() -> Unit:\n    var total = 0\n    together:\n        let t = start(churn, 4000)\n        var i = 0\n        while i < 300:\n            set total = total + joined([1, 2, 3, i], [4, 5], i)\n            set i = i + 1\n        let r = wait(t)\n        if is_ok(r):\n            set total = total + unwrap(r)\n    print(total)\n";
    let generous = HostPolicy {
        allocation_limit_bytes: 400_000_000,
        ..policy()
    };
    for _ in 0..5 {
        let result = both_with(source, generous.clone());
        assert_eq!(result.native, result.vm);
        result.native.expect("runs");
    }
    // The task and the parent charge one pool, so whether a run fits depends on how their
    // charges interleave. That is true of the interpreter alone: between about 200,000 and
    // 350,000 bytes it succeeds in some runs and fails in others. Only limits clear of that band
    // have one answer.
    for limit in [2_000_000, 900_000, 80_000, 30_000, 9_000, 2_000, 300] {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(
            result.native.is_ok(),
            result.vm.is_ok(),
            "allocation limit {limit}"
        );
        if let (Err(native), Err(vm)) = (&result.native, &result.vm) {
            assert_eq!(native.0, vm.0, "allocation limit {limit}");
        }
    }
}

// ---- Push-building in machine code ----

const BUILDERS: &str = "fn ints(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, (i * 7919) % 1000)\n        set i = i + 1\n    var total = 0\n    var j = 0\n    while j < len(xs):\n        set total = total + xs[j]\n        set j = j + 1\n    return total + len(xs)\n\nfn floats(n: Int) -> Float64:\n    var xs: List[Float64] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, int_to_float(i) * 0.5)\n        set i = i + 1\n    var total = 0.0\n    var j = 0\n    while j < len(xs):\n        set total = total + xs[j]\n        set j = j + 1\n    return total\n\nfn bools(n: Int) -> Int:\n    var xs: List[Bool] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i % 3 == 0)\n        set i = i + 1\n    var count = 0\n    var j = 0\n    while j < len(xs):\n        if xs[j]:\n            set count = count + 1\n        set j = j + 1\n    return count\n\nfn words(n: Int) -> Int:\n    var xs: List[Text] = []\n    var i = 0\n    while i < n:\n        if i % 3 == 0:\n            set xs = list_push(xs, \"ab\")\n        else:\n            set xs = list_push(xs, \"cde\")\n        set i = i + 1\n    var total = 0\n    var j = 0\n    while j < len(xs):\n        set total = total + len(xs[j])\n        set j = j + 1\n    return total\n\n";

#[cfg(feature = "jit")]
#[test]
fn push_built_int_float_bool_and_text_lists_are_machine_code() {
    let source = format!(
        "{BUILDERS}fn main() -> Unit:\n    print(ints(0))\n    print(ints(3))\n    print(ints(10))\n    print(ints(5000))\n    print(floats(0))\n    print(floats(9))\n    print(floats(3000))\n    print(bools(0))\n    print(bools(100))\n    print(words(0))\n    print(words(7))\n    print(words(2000))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_compiled(&names, &["ints", "floats", "bools", "words"]);
    assert!(out.starts_with("0\n"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn push_building_charges_like_the_interpreter_at_every_limit() {
    let source = format!(
        "{BUILDERS}fn main() -> Unit:\n    var round = 0\n    var total = 0\n    while round < 20:\n        set total = total + ints(round * 3) + bools(round)\n        set total = total + len(words(round))\n        set round = round + 1\n    print(total)\n    print(floats(40))\n"
    );
    let _ = source;
    let source = format!(
        "{BUILDERS}fn main() -> Unit:\n    var round = 0\n    var total = 0\n    while round < 20:\n        set total = total + ints(round * 3) + bools(round) + words(round)\n        set round = round + 1\n    print(total)\n    print(floats(40))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_compiled(&names, &["ints", "bools", "words", "floats"]);
    assert!(!out.is_empty());
    sweep_limits(
        &source,
        200..9_000,
        53,
        &[
            200_000, 40_000, 12_000, 6_000, 3_500, 2_000, 1_200, 800, 500, 300, 200,
        ],
    );
}

// ---- Ownership: who else holds the list ----

#[test]
fn both_names_of_a_list_observe_an_update_as_in_the_interpreter() {
    // `let ys = xs` makes two holders; pushing to one must leave the other as it was, and the
    // push after the alias is charged as a copy by the interpreter. Machine code compares the
    // two names when it updates one, and copies and charges as the interpreter does.
    let source = "fn aliased(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let ys = xs\n    set xs = list_push(xs, 99)\n    set xs = list_set(xs, 0, 7)\n    return len(ys) * 1000 + len(xs) + ys[0] * 100000 + xs[0]\n\nfn main() -> Unit:\n    print(aliased(5))\n    print(aliased(0 + 12))\n";
    let (out, names) = same_compiled(source);
    assert_eq!(out, "5013\n12020\n");
    assert_compiled(&names, &["aliased"]);
    sweep_limits(source, 100..2_000, 37, &[100_000, 5_000, 2_500, 1_200, 700]);
}

#[cfg(feature = "jit")]
#[test]
fn a_built_list_passed_to_a_reader_stays_in_machine_code() {
    let source = "fn total(xs: List[Int]) -> Int:\n    var sum = 0\n    var i = 0\n    while i < len(xs):\n        set sum = sum + xs[i]\n        set i = i + 1\n    return sum\n\nfn count_over(xs: List[Int], limit: Int) -> Int:\n    return len(filter_list(xs, fn(x: Int) -> Bool: x > limit))\n\nfn run(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * 3 % 17)\n        set i = i + 1\n    let first = total(xs)\n    set xs = list_push(xs, 1000)\n    return first * 10000 + total(xs) + count_over(xs, 8)\n\nfn main() -> Unit:\n    print(run(0))\n    print(run(40))\n    print(run(400))\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["total", "run"]);
    assert!(!out.is_empty());
    sweep_limits(
        source,
        100..6_000,
        211,
        &[200_000, 20_000, 6_000, 2_500, 900],
    );
}

#[test]
fn a_callee_that_updates_its_own_copy_leaves_the_callers_list_alone() {
    // The callee pushes to a second name of its parameter, so the parameter and the caller hold
    // the list too: the interpreter copies, and machine code, which compares the names and reads
    // the list's `owned` mark where the push is made, copies as well.
    let source = "fn grown(xs: List[Int]) -> Int:\n    var ys = xs\n    set ys = list_push(ys, 42)\n    return len(ys)\n\nfn bump(xs: List[Int]) -> Int:\n    var mine = xs\n    set mine = list_set(mine, 0, 99)\n    return mine[0] + len(xs)\n\nfn run(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return grown(xs) * 1000 + bump(xs) * 10 + len(xs) + xs[0]\n\nfn main() -> Unit:\n    print(run(3))\n    print(run(30))\n";
    let (out, names) = same_compiled(source);
    assert_eq!(out, "5023\n32320\n");
    assert_compiled(&names, &["grown"]);
    sweep_limits(source, 100..2_000, 101, &[100_000, 3_000, 1_500, 800, 400]);
}

#[test]
fn a_list_stored_is_not_owned_and_a_captured_one_is_copied_at_its_next_push() {
    let source = "record Box:\n    items: List[Int]\n    n: Int\n\nfn boxed(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let b = Box(xs, n)\n    set xs = list_push(xs, 77)\n    return len(b.items) * 100 + len(xs)\n\nfn captured(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let f = fn(x: Int) -> Int: x + len(xs)\n    set xs = list_push(xs, 5)\n    return f(1) * 100 + len(xs)\n\nfn nested(n: Int) -> Int:\n    var xs: List[Int] = []\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set rows = list_push(rows, xs)\n        set i = i + 1\n    return len(rows) * 1000 + len(rows[n - 1])\n\nfn main() -> Unit:\n    print(boxed(4))\n    print(captured(6))\n    print(nested(5))\n";
    let (out, names) = same_compiled(source);
    assert_eq!(out, "405\n707\n5005\n");
    assert!(!names.iter().any(|name| name == "boxed"), "{names:?}");
    // The row pushed is held by the list of rows from then on, so its next push copies it.
    #[cfg(feature = "jit")]
    assert!(names.iter().any(|name| name == "nested"), "{names:?}");
    // A closure holding the list is one more holder until the next push, which copies the list
    // in machine code as in the interpreter.
    #[cfg(feature = "jit")]
    assert!(names.iter().any(|name| name == "captured"), "{names:?}");
    sweep_limits(source, 100..2_000, 97, &[100_000, 3_000, 1_500, 800, 400]);
}

// ---- list_set on a built list, argsort, cancellation ----

#[cfg(feature = "jit")]
#[test]
fn list_set_on_a_push_built_list_updates_in_place_with_the_interpreters_charges() {
    let source = "fn sieve(n: Int) -> Int:\n    var marks: List[Bool] = []\n    var i = 0\n    while i < n:\n        set marks = list_push(marks, true)\n        set i = i + 1\n    var step = 2\n    while step * step < n:\n        if marks[step]:\n            var j = step * step\n            while j < n:\n                set marks = list_set(marks, j, false)\n                set j = j + step\n        set step = step + 1\n    var count = 0\n    var k = 2\n    while k < n:\n        if marks[k]:\n            set count = count + 1\n        set k = k + 1\n    return count\n\nfn scaled(n: Int) -> Float64:\n    var xs: List[Float64] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, int_to_float(i))\n        set i = i + 1\n    var j = 0\n    while j < n:\n        set xs = list_set(xs, j, xs[j] * 1.5)\n        set j = j + 1\n    return list_sum(xs)\n\nfn main() -> Unit:\n    print(sieve(10))\n    print(sieve(2000))\n    print(scaled(0))\n    print(scaled(100))\n";
    let (out, names) = same_compiled(source);
    assert_eq!(out, "4\n303\n0\n7425\n");
    assert_compiled(&names, &["sieve", "scaled"]);
    sweep_limits(
        source,
        200..30_000,
        997,
        &[400_000, 60_000, 20_000, 9_000, 4_000, 2_000, 900],
    );
}

#[cfg(feature = "jit")]
#[test]
fn argsort_orders_stably_and_charges_one_step_per_comparison() {
    let source = "fn order(xs: List[Int]) -> Int:\n    let o = list_argsort(xs)\n    var code = 0\n    var i = 0\n    while i < len(o):\n        set code = (code * 31 + o[i]) % 1000003\n        set i = i + 1\n    return code\n\nfn order_f(xs: List[Float64]) -> Int:\n    let o = list_argsort(xs)\n    return o[0] * 1000 + o[len(o) - 1]\n\nfn make(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, (i * 7919) % 41)\n        set i = i + 1\n    return order(xs)\n\nfn main() -> Unit:\n    print(order([]))\n    print(order([5, 5, 1, 9, 9, 0]))\n    print(order_f([2.5, -1.0, 2.5, 0.0]))\n    print(make(20))\n    print(make(33))\n    print(make(300))\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["order", "order_f", "make"]);
    assert_eq!(out.lines().count(), 6, "{out}");
    // Every step limit between "nothing" and "enough" stops both tiers at the same comparison.
    sweep_limits(
        source,
        5..3_000,
        13,
        &[100_000, 8_000, 3_000, 1_500, 700, 300],
    );
    // The comparison counts of the insertion sort (up to 32 items) and the merge sort (past it)
    // are charged to the same budget: a limit that cuts the sort short gives the same error.
    for limit in 40..140 {
        let result = both_with(
            source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
}

#[test]
fn a_cancelled_building_loop_stops_with_the_same_error() {
    let source = "fn main() -> Unit:\n    var total = 0\n    var round = 0\n    while round < 100000000:\n        var xs: List[Int] = []\n        var i = 0\n        while i < 1000:\n            set xs = list_push(xs, i)\n            set i = i + 1\n        set total = total + len(xs)\n        set round = round + 1\n    print(total)\n";
    let artifact = compile("cancel.gu", source).unwrap();
    // Only the cancellation may stop the loop. Each `list_push` onto a 1,000-item list is charged
    // as a copy, so a release-built interpreter spends the default 256 MiB allocation budget in
    // about the 150 ms the canceller waits; both limits are lifted, not just the step limit.
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime
            .load(
                artifact.clone(),
                HostPolicy {
                    instruction_limit: u64::MAX / 2,
                    allocation_limit_bytes: usize::MAX / 2,
                    ..policy()
                },
            )
            .unwrap();
        let token = CancellationToken::new();
        let canceller = token.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            canceller.cancel();
        });
        let started = std::time::Instant::now();
        let error = instance
            .invoke_with_cancellation("main", vec![], token)
            .unwrap_err();
        handle.join().unwrap();
        assert_eq!(error.code, "R_CANCELLED");
        // The caller cancelled it; no parallel sibling failed.
        assert_eq!(error.message, "invocation was cancelled");
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }
}

#[cfg(feature = "jit")]
#[test]
fn for_loops_over_built_and_passed_lists_are_machine_code() {
    // `for x in xs` gives the list a second name, a hidden local. With no update of any list
    // after that the two are the same list for good; where there is one, they are compared.
    let source = "fn total(xs: List[Int]) -> Int:\n    var sum = 0\n    for x in xs:\n        set sum = sum + x\n    return sum\n\nfn built(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * i % 11)\n        set i = i + 1\n    var sum = 0\n    for x in xs:\n        set sum = sum + x\n    return sum + total(xs)\n\nfn growing(n: Int) -> Int:\n    var xs: List[Int] = [1]\n    var sum = 0\n    for round in range(0, n):\n        for x in xs:\n            set sum = sum + x\n        set xs = list_push(xs, round)\n    return sum + len(xs)\n\nfn main() -> Unit:\n    print(built(0))\n    print(built(25))\n    print(growing(6))\n    print(total([4, 5, 6]))\n";
    let (out, names) = same_compiled(source);
    // `growing` updates its list after the copy, on every turn of the outer loop.
    assert_compiled(&names, &["total", "built", "growing"]);
    assert!(!out.is_empty());
    sweep_limits(
        source,
        100..4_000,
        131,
        &[100_000, 8_000, 3_000, 1_500, 700],
    );
}

#[cfg(feature = "jit")]
#[test]
fn lists_made_each_round_are_reclaimed_while_other_values_stay_live() {
    // The loop makes a new list and a closure every round while a list, a function value and a
    // closure made before it stay live; enough charge piles up for the safepoints to retire the
    // dead ones, and everything live reads the same afterwards.
    let source = "fn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Unit:\n    var keep: List[Int] = []\n    var i = 0\n    while i < 600:\n        set keep = list_push(keep, i)\n        set i = i + 1\n    let floats = [1.5, 2.5, 3.5]\n    let words = [\"a\", \"bb\", \"ccc\"]\n    let f = double\n    let k = 7\n    let g = fn(x: Int) -> Int: x + k\n    var total = 0\n    var round = 0\n    while round < 800:\n        let ys = map_list(keep, fn(x: Int) -> Int: x + round)\n        let zs = filter_list(ys, fn(y: Int) -> Bool: y % 5 == 0)\n        set total = total + len(zs) + f(round) + g(round) + len(words[round % 3]) + keep[round % 600]\n        set round = round + 1\n    print(total)\n    print(list_sum(keep))\n    print(floats[1])\n    print(words[2])\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["main"]);
    assert!(out.ends_with("2.5\nccc\n"), "{out}");
}

// ---- A function reached as a function value shares its caller's arena ----

const CHURN: &str = "fn churn(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = [i, i + 1]\n        set total = total + len(t)\n        set i = i + 1\n    return total\n\n";

#[test]
fn a_function_called_through_a_function_value_does_not_free_its_callers_lists() {
    // `churn` is made into a value and called by `run`, whose `keep` lives in the same arena.
    // Reclaiming dead handles inside `churn` knows only `churn`'s own locals; it used to free
    // `keep` and crash.
    let source = format!(
        "{CHURN}fn run(f: fn(Int) -> Int, keep: List[Int]) -> Int:\n    let a = f(60000)\n    return a + keep[0] + len(keep)\n\nfn main() -> Unit:\n    print(run(churn, [7, 8, 9]))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "120010\n");
}

#[test]
fn a_capturing_closure_that_loops_does_not_free_its_callers_lists() {
    let source = format!(
        "{CHURN}fn run(f: fn(Int) -> Int, keep: List[Int]) -> Int:\n    let a = f(60000)\n    return a + keep[0] + len(keep)\n\nfn main() -> Unit:\n    let k = 5\n    print(run(fn(n: Int) -> Int: churn(n) + k, [7, 8, 9]))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "120015\n");
}

#[test]
fn a_nested_function_with_a_loop_never_retires_handles_it_cannot_see() {
    // The callee has callers, and a text list of the caller is live across the call.
    let source = format!(
        "{CHURN}fn run(keep: List[Text]) -> Int:\n    let a = churn(60000)\n    return a + len(keep) + len(keep[1])\n\nfn main() -> Unit:\n    print(run([\"a\", \"bb\", \"c\"]))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "120005\n");
}

#[test]
fn a_text_list_pushed_to_after_a_safepoint_charges_like_the_interpreter() {
    // A five-item literal comes back from a reclamation with room for five, not eight, so the
    // next push is charged for a new buffer exactly when the interpreter charges it.
    let source = "fn main() -> Unit:\n    var names = [\"a\", \"b\", \"c\", \"d\", \"e\"]\n    var total = 0\n    var i = 0\n    while i < 30000:\n        let t = [i, i + 1]\n        set total = total + len(t)\n        set i = i + 1\n    set names = list_push(names, \"f\")\n    set names = list_push(names, \"g\")\n    print(total + len(names))\n";
    let baseline = both_with(source, policy());
    assert_eq!(baseline.native, baseline.vm);
    for limit in (400_000..=3_000_000).step_by(200_000) {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[test]
fn a_list_inside_a_result_or_option_is_read_by_the_interpreter() {
    // A list payload is not a native list descriptor; reading it out in machine code used to
    // crash. Such functions stay in the interpreter.
    let source = "fn count(r: Result[List[Int], Text], o: Option[List[Int]]) -> Int:\n    var i = 0\n    var t = 0\n    while i < 10:\n        set t = t + len(unwrap(r)) + len(unwrap(o))\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let r: Result[List[Int], Text] = Ok([1, 2, 3])\n    let o: Option[List[Int]] = Some([4, 5])\n    print(count(r, o))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "50\n");
}
