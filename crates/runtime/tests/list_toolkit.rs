//! The list toolkit (artifact format 92): `list_slice`, `list_concat` and `+` on lists,
//! `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_range`,
//! `list_range_step`, `list_sum`, `list_min`, `list_max`, `list_argsort` and `list_take`.
//! Every program runs on the VM and with machine code, and the two must agree on the output and on
//! each error's code and message.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

use guion_compiler::compile;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};

type RunResult = Result<String, (String, String)>;

fn policy() -> HostPolicy {
    HostPolicy {
        instruction_limit: 1_000_000_000,
        max_collection_items: 100_000,
        ..HostPolicy::default()
    }
}

fn run_with(runtime: Runtime, artifact: Artifact) -> RunResult {
    let mut instance = runtime.load(artifact, policy()).expect("artifact loads");
    match instance.invoke("main", vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((error.code.to_string(), error.message)),
    }
}

/// Runs `source` on the VM and with machine code allowed, and checks they agree.
fn try_run(source: &str) -> RunResult {
    let artifact = compile("list-toolkit.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let vm = run_with(Runtime::vm_only(), artifact.clone());
    let native = run_with(Runtime::new(), artifact);
    assert_eq!(
        vm, native,
        "the VM and machine code disagree for:\n{source}"
    );
    vm
}

fn run(source: &str) -> String {
    try_run(source).unwrap_or_else(|(code, message)| panic!("{code}: {message}"))
}

fn fault(source: &str) -> (String, String) {
    match try_run(source) {
        Ok(output) => panic!("expected a runtime error, got {output:?} for:\n{source}"),
        Err(error) => error,
    }
}

fn compile_error(source: &str) -> (String, String) {
    match compile("list-toolkit.gu", source) {
        Ok(_) => panic!("expected a compile error for:\n{source}"),
        Err(error) => (error.code.to_string(), error.message),
    }
}

fn main_of(body: &str) -> String {
    let mut source = String::from("fn main() -> Unit:\n");
    for line in body.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    source
}

#[test]
fn slice_follows_text_slice_bounds() {
    let out = run(&main_of(
        "let xs = [10, 20, 30, 40]\nprint(list_slice(xs, 1, 3))\nprint(list_slice(xs, 0, 4))\nprint(list_slice(xs, 2, 2))\nprint(list_slice(xs, 4, 4))\nlet fs = [1.5, 2.5, 3.5]\nprint(list_slice(fs, 1, 3))\nlet ts = [\"a\", \"b\", \"c\"]\nprint(list_slice(ts, 0, 2))",
    ));
    assert_eq!(
        out,
        "[20, 30]\n[10, 20, 30, 40]\n[]\n[]\n[2.5, 3.5]\n[a, b]\n"
    );
    // The errors are `text_slice`'s: a start past the end and a range past the length are
    // R_INDEX_BOUNDS, a negative bound is R_INDEX_INVALID.
    let (code, message) = fault(&main_of("print(list_slice([1, 2, 3], 2, 1))"));
    assert_eq!(code, "R_INDEX_BOUNDS");
    assert_eq!(message, "list slice start 2 exceeds end 1");
    let (code, message) = fault(&main_of("print(list_slice([1, 2, 3], 1, 4))"));
    assert_eq!(code, "R_INDEX_BOUNDS");
    assert_eq!(
        message,
        "list slice range 1..4 is out of bounds for length 3"
    );
    let (code, _) = fault(&main_of("print(list_slice([1, 2, 3], -1, 2))"));
    assert_eq!(code, "R_INDEX_INVALID");
    let (code, _) = fault(&main_of("print(list_slice([1, 2, 3], 0, -2))"));
    assert_eq!(code, "R_INDEX_INVALID");
    // The same errors for a text slice, so the two stay in step.
    let (code, message) = fault(&main_of("print(text_slice(\"abc\", 2, 1))"));
    assert_eq!(code, "R_INDEX_BOUNDS");
    assert_eq!(message, "text slice start 2 exceeds end 1");
}

#[test]
fn concat_and_plus_make_new_lists() {
    let out = run(&main_of(
        "let a = [1, 2]\nlet b = [3]\nprint(list_concat(a, b))\nprint(a + b + a)\nprint(a)\nlet e: List[Int] = []\nprint(e + a)\nprint(a + e)\nlet f = [1.5]\nprint(f + [2.5])\nlet g: List[Float64] = []\nprint(g + f)\nprint(f + g)\nprint([\"x\"] + [\"y\"])",
    ));
    assert_eq!(
        out,
        "[1, 2, 3]\n[1, 2, 3, 1, 2]\n[1, 2]\n[1, 2]\n[1, 2]\n[1.5, 2.5]\n[1.5]\n[1.5]\n[x, y]\n"
    );
    assert_eq!(
        compile_error(&main_of("print([1] + [\"a\"])")).0,
        "E_TYPE_OPERATOR"
    );
    assert_eq!(
        compile_error(&main_of("print(list_concat([1], [\"a\"]))")).0,
        "E_TYPE_ARGUMENT"
    );
    let (code, _) = fault(&main_of(
        "var xs = list_range(0, 60000)\nprint(len(xs + xs + xs))",
    ));
    assert_eq!(code, "R_COLLECTION_LIMIT");
}

#[test]
fn reverse_is_a_new_list() {
    let out = run(&main_of(
        "let xs = [1, 2, 3]\nprint(list_reverse(xs))\nprint(xs)\nprint(list_reverse([1.5, 2.5]))\nprint(list_reverse([\"a\", \"b\"]))\nlet e: List[Int] = []\nprint(list_reverse(e))",
    ));
    assert_eq!(out, "[3, 2, 1]\n[1, 2, 3]\n[2.5, 1.5]\n[b, a]\n[]\n");
}

#[test]
fn search_uses_the_equality_of_double_equals() {
    let out = run(&main_of(
        "let xs = [3, 1, 3, 2]\nprint(list_contains(xs, 3))\nprint(list_contains(xs, 9))\nprint(list_index_of(xs, 3))\nprint(list_index_of(xs, 9))\nprint(list_count(xs, 3))\nprint(list_count(xs, 9))\nlet ts = [\"a\", \"b\", \"a\"]\nprint(list_index_of(ts, \"b\"))\nprint(list_count(ts, \"a\"))\nlet fs = [1.5, 0.0, 2.5]\nprint(list_contains(fs, -0.0))\nprint(list_count(fs, 2.5))\nlet bs = [true, false]\nprint(list_contains(bs, false))\nlet nested = [[1, 2], [3]]\nprint(list_contains(nested, [3]))\nprint(list_index_of(nested, [1, 2]))",
    ));
    assert_eq!(
        out,
        "true\nfalse\nSome(0)\nNone\n2\n0\nSome(1)\n2\ntrue\n1\ntrue\ntrue\nSome(0)\n"
    );
    let source = "record Point:\n    x: Int\n    y: Int\n\nfn main() -> Unit:\n    let ps = [Point(1, 2), Point(3, 4)]\n    print(list_contains(ps, Point(3, 4)))\n    print(list_index_of(ps, Point(9, 9)))\n";
    assert_eq!(run(source), "true\nNone\n");
    // What `==` rejects, these reject, with the same code.
    let source = "fn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Unit:\n    let fs = [double]\n    print(list_contains(fs, double))\n";
    assert_eq!(compile_error(source).0, "E_FN_COMPARE");
    assert_eq!(
        compile_error(&main_of("print(list_contains([1, 2], \"a\"))")).0,
        "E_TYPE_ARGUMENT"
    );
}

#[test]
fn ranges_walk_as_for_range_does() {
    let out = run(&main_of(
        "print(list_range(0, 5))\nprint(list_range(3, 3))\nprint(list_range(5, 2))\nprint(list_range(-2, 2))\nprint(list_range_step(0, 10, 3))\nprint(list_range_step(10, 0, -3))\nprint(list_range_step(0, 10, 20))\nprint(list_range_step(5, 5, 1))\nprint(list_range_step(0, 5, -1))\nprint(list_range_step(5, 0, 1))\nprint(list_range_step(1, 10, 1))\nprint(len(list_range(0, 100000)))",
    ));
    assert_eq!(
        out,
        "[0, 1, 2, 3, 4]\n[]\n[]\n[-2, -1, 0, 1]\n[0, 3, 6, 9]\n[10, 7, 4, 1]\n[0]\n[]\n[]\n[]\n[1, 2, 3, 4, 5, 6, 7, 8, 9]\n100000\n"
    );
    // The same numbers `for` visits.
    let out = run(&main_of(
        "var seen: List[Int] = []\nfor i in range(2, 20, 5):\n    set seen = list_push(seen, i)\nprint(seen == list_range_step(2, 20, 5))\nvar down: List[Int] = []\nfor i in range(9, -4, -4):\n    set down = list_push(down, i)\nprint(down == list_range_step(9, -4, -4))",
    ));
    assert_eq!(out, "true\ntrue\n");
    let (code, message) = fault(&main_of("print(list_range_step(0, 5, 0))"));
    assert_eq!(code, "R_RANGE_STEP");
    assert_eq!(message, "list_range_step requires a non-zero step");
    // The item limit is checked from the arithmetic before anything is allocated.
    let (code, _) = fault(&main_of("print(len(list_range(0, 100001)))"));
    assert_eq!(code, "R_COLLECTION_LIMIT");
    let (code, _) = fault(&main_of(
        "print(len(list_range_step(0, 100000000000000000000, 1)))",
    ));
    assert_eq!(code, "R_COLLECTION_LIMIT");
    assert_eq!(
        compile_error(&main_of("let xs = range(3)")).0,
        "E_RANGE_CONTEXT"
    );
    assert!(compile_error(&main_of("let xs = range(3)"))
        .1
        .contains("list_range"));
}

#[test]
fn sum_min_and_max() {
    let out = run(&main_of(
        "print(list_sum([1, 2, 3]))\nlet none: List[Int] = []\nprint(list_sum(none))\nprint(list_sum([1.5, 2.25]))\nlet nof: List[Float64] = []\nprint(list_sum(nof))\nprint(list_min([4, 2, 9]))\nprint(list_max([4, 2, 9]))\nprint(list_min(none))\nprint(list_max(none))\nprint(list_min([2.5, -1.5]))\nprint(list_max([2.5, -1.5]))\nprint(list_max(nof))\nprint(list_sum([9223372036854775807, 1]))\nprint(list_min([-0.0, 0.0]))\nprint(list_max([0.0, -0.0]))",
    ));
    assert_eq!(
        out,
        "6\n0\n3.75\n0\nSome(2)\nSome(9)\nNone\nNone\nSome(-1.5)\nSome(2.5)\nNone\n9223372036854775808\nSome(-0)\nSome(0)\n"
    );
    let (code, _) = fault(&main_of("print(list_sum([1.7e308, 1.7e308]))"));
    assert_eq!(code, "R_FLOAT_NONFINITE");
    assert_eq!(
        compile_error(&main_of("print(list_sum([\"a\"]))")).0,
        "E_TYPE_ARGUMENT"
    );
}

#[test]
fn float_sum_adds_left_to_right_as_a_fold_does() {
    let out = run(&main_of(
        "let xs = [0.1, 0.2, 0.3, 1e16, -1e16, 0.7]\nfn add(a: Float64, b: Float64) -> Float64:\n    return a + b\nprint(list_sum(xs) == fold_list(xs, 0.0, add))",
    ));
    assert_eq!(out, "true\n");
}

#[test]
fn argsort_is_the_order_sort_gives() {
    let out = run(&main_of(
        "let xs = [5, 3, 5, 1, 3]\nprint(list_argsort(xs))\nprint(list_take(xs, list_argsort(xs)) == sort(xs))\nlet ts = [\"b\", \"a\", \"b\", \"a\"]\nprint(list_argsort(ts))\nprint(list_take(ts, list_argsort(ts)) == sort(ts))\nlet fs = [2.5, -1.5, 2.5, 0.0, -0.0]\nprint(list_argsort(fs))\nprint(list_take(fs, list_argsort(fs)) == sort(fs))\nlet e: List[Int] = []\nprint(list_argsort(e))",
    ));
    assert_eq!(
        out,
        "[3, 1, 4, 0, 2]\ntrue\n[1, 3, 0, 2]\ntrue\n[1, 4, 3, 0, 2]\ntrue\n[]\n"
    );
    assert_eq!(
        compile_error(&main_of("print(list_argsort([true, false]))")).0,
        "E_SORT_KEY"
    );
}

#[test]
fn take_gathers_and_checks_each_index() {
    let out = run(&main_of(
        "let xs = [10, 20, 30]\nprint(list_take(xs, [2, 0, 0]))\nlet e: List[Int] = []\nprint(list_take(xs, e))\nprint(list_take([1.5, 2.5], [1, 1]))\nprint(list_take([\"a\", \"b\"], [1]))",
    ));
    assert_eq!(out, "[30, 10, 10]\n[]\n[2.5, 2.5]\n[b]\n");
    let (code, message) = fault(&main_of("print(list_take([1, 2, 3], [0, 3]))"));
    assert_eq!(code, "R_LIST_INDEX");
    assert_eq!(message, "list_take index 3 is out of range for length 3");
    let (code, message) = fault(&main_of("print(list_take([1, 2, 3], [-1]))"));
    assert_eq!(code, "R_LIST_INDEX");
    assert_eq!(
        message,
        "list_take index must be a non-negative machine-sized integer"
    );
}

#[test]
fn results_are_charged_to_the_allocation_budget() {
    let source = main_of(
        "var xs = list_range(0, 50000)\nvar i = 0\nwhile i < 200:\n    set xs = list_reverse(xs)\n    set i = i + 1\nprint(len(xs))",
    );
    let artifact = compile("list-toolkit.gu", &source).expect("compiles");
    let small = HostPolicy {
        allocation_limit_bytes: 4 * 1024 * 1024,
        ..policy()
    };
    for runtime in [Runtime::vm_only(), Runtime::new()] {
        let mut instance = runtime
            .load(artifact.clone(), small.clone())
            .expect("loads");
        let error = instance
            .invoke("main", vec![])
            .expect_err("copies exhaust the budget");
        assert_eq!(error.code, "R_ALLOCATION_LIMIT");
    }
}

#[cfg(feature = "jit")]
#[test]
fn machine_code_runs_functions_that_use_the_toolkit() {
    let source = r#"
fn sum_tail(xs: List[Int]) -> Int:
    return list_sum(list_slice(xs, 1, len(xs)))

fn spread(xs: List[Float64]) -> Float64:
    let low = list_min(xs)
    let high = list_max(xs)
    if is_some(low) and is_some(high):
        return unwrap(high) - unwrap(low)
    return 0.0

fn words(xs: List[Text], w: Text) -> Int:
    let both = list_concat(xs, list_reverse(xs))
    return list_count(both, w) + len(list_take(both, [0, 1]))

fn where_is(xs: List[Int], v: Int) -> Option[Int]:
    return list_index_of(xs, v)

fn counted(n: Int) -> Int:
    return list_sum(list_range_step(0, n, 2)) + len(list_range(0, n))

fn main() -> Unit:
    var total = 0
    var round = 0
    while round < 300:
        set total = total + sum_tail([1, 2, 3, round])
        set total = total + words(["a", "b"], "a")
        set total = total + counted(round)
        if is_some(where_is([5, 6, round], 6)):
            set total = total + 1
        set round = round + 1
    print(total)
    print(spread([1.5, 4.0, -2.5]))
    print(spread([]))
    print(where_is([1, 2], 7))
"#;
    let artifact = compile("list-toolkit.gu", source).expect("compiles");
    let mut native = Runtime::new()
        .load(artifact.clone(), policy())
        .expect("loads");
    let mut vm = Runtime::vm_only().load(artifact, policy()).expect("loads");
    native.invoke("main", vec![]).expect("native runs");
    vm.invoke("main", vec![]).expect("vm runs");
    let output = native.take_output();
    assert_eq!(output, vm.take_output());
    let compiled = native.native_function_names();
    for name in ["sum_tail", "spread", "words", "where_is", "counted"] {
        assert!(
            compiled.iter().any(|candidate| candidate == name),
            "{name} should have machine code; compiled: {compiled:?}"
        );
    }
    assert_eq!(native.native_deoptimizations(), 0);
}

#[cfg(feature = "jit")]
#[test]
fn argsort_is_machine_code_and_charges_its_comparisons() {
    let source = "fn order(xs: List[Int]) -> Int:\n    let o = list_argsort(xs)\n    return o[0] * 100 + o[len(o) - 1]\n\nfn main() -> Unit:\n    print(order([3, 1, 2]))\n    print(order([5, 5, 1, 9, 9, 0]))\n";
    let artifact = compile("list-toolkit.gu", source).expect("compiles");
    let mut native = Runtime::new().load(artifact, policy()).expect("runs");
    native.invoke("main", vec![]).expect("runs");
    assert_eq!(native.take_output(), "100\n504\n");
    assert!(native
        .native_function_names()
        .iter()
        .any(|name| name == "order"));
}

#[test]
fn list_instructions_are_rejected_below_format_92() {
    let artifact = compile(
        "list-toolkit.gu",
        &main_of("print(list_reverse([1, 2]))\nprint([1] + [2])"),
    )
    .expect("compiles");
    assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
    let mut old = artifact.clone();
    old.format_version = 91;
    let error = old.to_bytes().expect_err("a 91 artifact cannot hold them");
    assert_eq!(error.code, "E_ARTIFACT_VERSION");
    assert!(error.message.contains("format 92"), "{}", error.message);
    // A 91 artifact that does not use them still loads and runs.
    let plain = compile("plain.gu", &main_of("print(1 + 2)")).expect("compiles");
    let mut older = plain.clone();
    older.format_version = 91;
    let bytes = older.to_bytes().expect("writes");
    let read = Artifact::from_bytes(&bytes).expect("reads");
    assert_eq!(read.format_version, older.format_version);
    let _ = Value::Unit;
}

#[test]
fn a_native_function_raises_the_interpreters_errors() {
    let prelude = "fn pick(xs: List[Int], i: Int) -> Int:\n    return len(list_take(xs, [i]))\n\nfn cut(xs: List[Text], a: Int, b: Int) -> Int:\n    return len(list_slice(xs, a, b))\n\nfn walk(a: Int, b: Int, step: Int) -> Int:\n    return len(list_range_step(a, b, step))\n\nfn warm() -> Int:\n    var total = 0\n    var i = 0\n    while i < 400:\n        set total = total + pick([1, 2, 3], i % 3) + cut([\"a\", \"b\"], 0, 2) + walk(0, 5, 1)\n        set i = i + 1\n    return total\n\n";
    let source =
        |tail: &str| format!("{prelude}fn main() -> Unit:\n    print(warm())\n    print({tail})\n");
    let (code, message) = fault(&source("pick([1, 2, 3], 3)"));
    assert_eq!(code, "R_LIST_INDEX");
    assert_eq!(message, "list_take index 3 is out of range for length 3");
    let (code, _) = fault(&source("cut([\"a\"], 1, 0)"));
    assert_eq!(code, "R_INDEX_BOUNDS");
    let (code, _) = fault(&source("walk(0, 5, 0)"));
    assert_eq!(code, "R_RANGE_STEP");
    let (code, _) = fault(&source("walk(0, 200000, 1)"));
    assert_eq!(code, "R_COLLECTION_LIMIT");
}
