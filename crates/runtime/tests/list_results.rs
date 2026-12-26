//! Functions that return a list in machine code: the callee hands the list it made to its caller,
//! which holds it alone and can update it in place. A function that returns a list it
//! did not make has machine code when it only reads it (a parameter); one that returns an alias
//! stays in the interpreter. Every program gives the same
//! output, error, message and trace, and stops at the same step and allocation limit, with
//! machine code on and off.

// Some imports serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(unused_imports))]
#![allow(dead_code)]

mod sort_support;

use guion_compiler::compile;
use guion_runtime::{CancellationToken, HostPolicy, Runtime};
use sort_support::{both_with, policy};

fn same_compiled(source: &str) -> (String, Vec<String>) {
    let artifact = compile("list-results.gu", source)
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
    // Without the `jit` feature no function has machine code.
    if !cfg!(feature = "jit") {
        return;
    }
    for name in expected {
        assert!(
            names.iter().any(|candidate| candidate == name),
            "`{name}` should have machine code: {names:?}"
        );
    }
}

fn assert_not_compiled(names: &[String], unexpected: &[&str]) {
    for name in unexpected {
        assert!(
            !names.iter().any(|candidate| candidate == name),
            "`{name}` should stay in the interpreter: {names:?}"
        );
    }
}

const MAKE: &str = "fn make(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * 3)\n        set i = i + 1\n    return xs\n\nfn make_floats(n: Int) -> List[Float64]:\n    var xs: List[Float64] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, int_to_float(i) * 0.5)\n        set i = i + 1\n    return xs\n\nfn make_flags(n: Int) -> List[Bool]:\n    var xs: List[Bool] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i % 3 == 0)\n        set i = i + 1\n    return xs\n\nfn make_words(n: Int) -> List[Text]:\n    var xs: List[Text] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, \"w\")\n        set i = i + 1\n    return xs\n\n";

#[cfg(feature = "jit")]
#[test]
fn functions_that_return_int_float_bool_and_text_lists_have_machine_code() {
    let source = format!(
        "{MAKE}fn main() -> Unit:\n    let a = make(40)\n    let b = make_floats(40)\n    let c = make_flags(40)\n    let d = make_words(40)\n    var i = 0\n    var total = 0\n    var flags = 0\n    while i < 40:\n        set total = total + a[i] + len(d[i])\n        if c[i]:\n            set flags = flags + 1\n        set i = i + 1\n    print(total)\n    print(flags)\n    print(list_sum(b))\n    print(len(a) + len(b) + len(c) + len(d))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_eq!(out, "2380\n14\n390\n160\n");
    assert_compiled(
        &names,
        &["make", "make_floats", "make_flags", "make_words", "main"],
    );
}

#[cfg(feature = "jit")]
#[test]
fn the_interpreter_gets_the_lists_native_functions_return() {
    // `main` prints a map of lists, so it runs in the interpreter and receives each list from machine
    // code; it then updates them, so the capacity of what came back matters for the charges.
    // Without the map it is machine code too.
    let source = format!(
        "{MAKE}fn main() -> Unit:\n    var a = make(9)\n    set a = list_push(a, 1)\n    var b = make_floats(5)\n    set b = list_push(b, 2.5)\n    var c = make_flags(3)\n    set c = list_push(c, true)\n    var d = make_words(5)\n    set d = list_push(d, \"z\")\n    print(a)\n    print(b)\n    print(c)\n    print(d)\n    let e: List[Int] = make(0)\n    print(e)\n    print(make_floats(0))\n"
    );
    let (lists, names) = same_compiled(&source);
    assert_compiled(
        &names,
        &["main", "make", "make_floats", "make_flags", "make_words"],
    );
    let (out, names) = same_compiled(&format!("{source}    print({{\"a\": [1]}})\n"));
    assert_eq!(out, format!("{lists}{{\"a\": [1]}}\n"));
    assert_compiled(&names, &["make", "make_floats", "make_flags", "make_words"]);
    assert_not_compiled(&names, &["main"]);
}

#[cfg(feature = "jit")]
#[test]
fn the_caller_updates_a_returned_list_in_place_with_the_interpreters_charges() {
    let source = format!(
        "{MAKE}fn main() -> Unit:\n    var a = make(5)\n    var i = 0\n    while i < 60:\n        set a = list_push(a, i)\n        set i = i + 1\n    set a = list_set(a, 0, 7)\n    var b = make_words(5)\n    var j = 0\n    while j < 40:\n        set b = list_push(b, \"x\")\n        set j = j + 1\n    print(len(a) + a[0] + a[64] + len(b))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_eq!(out, "176\n");
    assert_compiled(&names, &["main", "make", "make_words"]);
    for limit in (2_000..30_000).step_by(700) {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
    for limit in (150..1500).step_by(37) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
}

#[test]
fn a_function_that_returns_its_parameter_has_machine_code_and_an_alias_stays_in_the_interpreter() {
    // The caller then updates what it got and the original must not change: the interpreter
    // that called `pass` gets its own argument back, and copies it on the update.
    let source = "fn pass(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn alias(xs: List[Int]) -> List[Int]:\n    let ys = xs\n    return ys\n\nfn pick(xs: List[Int], ys: List[Int], first: Bool) -> List[Int]:\n    if first:\n        return xs\n    return ys\n\nfn main() -> Unit:\n    var original: List[Int] = [1, 2, 3]\n    var other: List[Int] = [7, 8]\n    var a = pass(original)\n    set a = list_push(a, 4)\n    var b = alias(original)\n    set b = list_push(b, 5)\n    set b = list_set(b, 0, 9)\n    var c = pick(original, other, false)\n    set c = list_push(c, 6)\n    print(original)\n    print(a)\n    print(b)\n    print(c)\n    print(other)\n";
    let (out, names) = same_compiled(source);
    assert_eq!(
        out,
        "[1, 2, 3]\n[1, 2, 3, 4]\n[9, 2, 3, 5]\n[7, 8, 6]\n[7, 8]\n"
    );
    assert_compiled(&names, &["pass", "pick"]);
    assert_not_compiled(&names, &["alias"]);
}

#[cfg(feature = "jit")]
#[test]
fn a_function_that_returns_a_copy_or_a_literal_hands_over_a_list_it_holds_alone() {
    let source = "fn copy(n: Int) -> List[Int]:\n    return map_list(list_range(0, n), fn(x: Int) -> Int: x + 1)\n\nfn kept(n: Int) -> List[Int]:\n    return filter_list(list_range(0, n), fn(x: Int) -> Bool: x > 1)\n\nfn literal(k: Int) -> List[Int]:\n    let t = [k, k + 1, k + 2]\n    return t\n\nfn sorted(n: Int) -> List[Int]:\n    return sort_by(list_range(0, n), fn(x: Int, y: Int) -> Int: y - x)\n\nfn main() -> Unit:\n    var a = copy(5)\n    set a = list_push(a, 4)\n    set a = list_set(a, 0, 9)\n    var b = kept(6)\n    set b = list_push(b, 5)\n    var c = literal(10)\n    set c = list_push(c, 13)\n    var d = sorted(5)\n    set d = list_push(d, 0)\n    var i = 0\n    var total = 0\n    while i < 3:\n        set total = total + a[i] + b[i] + c[i] + d[i]\n        set i = i + 1\n    print(total)\n    print(len(a) + len(b) + len(c) + len(d))\n";
    let (out, names) = same_compiled(source);
    assert!(!out.is_empty());
    assert_compiled(&names, &["copy", "kept", "literal", "sorted", "main"]);
    for limit in (1_000..20_000).step_by(501) {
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

#[cfg(feature = "jit")]
#[test]
fn a_copy_of_a_list_parameter_is_returned_from_machine_code_and_the_original_is_left_alone() {
    // The caller's own list is a parameter of the callee, so the interpreter runs the caller; the
    // callee still has machine code and returns a list it holds alone.
    let source = "fn copy(xs: List[Int]) -> List[Int]:\n    return map_list(xs, fn(x: Int) -> Int: x)\n\nfn main() -> Unit:\n    let original = [3, 1, 2]\n    var a = copy(original)\n    set a = list_push(a, 4)\n    set a = list_set(a, 0, 9)\n    print(original)\n    print(a)\n";
    let (out, names) = same_compiled(source);
    assert_eq!(out, "[3, 1, 2]\n[9, 1, 2, 4]\n");
    assert_compiled(&names, &["copy"]);
}

#[cfg(feature = "jit")]
#[test]
fn a_list_passed_through_functions_that_return_lists_keeps_its_owners_apart() {
    let source = format!(
        "{MAKE}fn twice(n: Int) -> List[Int]:\n    return make(n)\n\nfn both(n: Int) -> List[Int]:\n    let first = make(n)\n    var second = twice(n)\n    set second = list_push(second, 1)\n    return second\n\nfn main() -> Unit:\n    let one = make(6)\n    var two = both(6)\n    set two = list_push(two, 5)\n    let three = both(3)\n    print(one[5] + two[0] + two[6] + len(two) + len(three))\n"
    );
    let (out, names) = same_compiled(&source);
    assert!(!out.is_empty());
    assert_compiled(&names, &["twice", "both", "main"]);
}

#[test]
fn an_error_in_a_callee_that_returns_a_list_keeps_its_trace() {
    let source = "fn make(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, 100 / (5 - i))\n        set i = i + 1\n    return xs\n\nfn outer(n: Int) -> Int:\n    let xs = make(n)\n    return len(xs)\n\nfn main() -> Unit:\n    print(outer(3))\n    print(outer(8))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let (code, _, trace) = result.native.unwrap_err();
    assert_eq!(code, "R_DIV_ZERO");
    assert!(trace.len() >= 3);
}

#[test]
fn an_overflow_while_building_the_returned_list_resumes_exactly() {
    let source = "fn make(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var x = 3037000490\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, x * x)\n        set x = x + 1\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let a = make(30)\n    print(a)\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert!(result.native.unwrap().contains("9223372"));
}

#[test]
fn step_limits_and_cancellation_through_list_returning_functions_match_the_vm() {
    let source = format!(
        "{MAKE}fn main() -> Unit:\n    var total = 0\n    var round = 0\n    while round < 20:\n        let xs = make(30 + round)\n        let ys = make_floats(10)\n        set total = total + len(xs) + xs[3] + len(ys)\n        set round = round + 1\n    print(total)\n"
    );
    for limit in (200..4000).step_by(113) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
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
}

#[test]
fn a_recursive_function_that_returns_a_list_agrees_with_the_vm() {
    let source = "fn countdown(n: Int) -> List[Int]:\n    if n == 0:\n        return [0]\n    var xs = countdown(n - 1)\n    set xs = list_push(xs, n)\n    return xs\n\nfn main() -> Unit:\n    let xs = countdown(20)\n    print(len(xs) + xs[20])\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "41\n");
}
