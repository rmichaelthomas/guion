//! `xs == ys` and `xs != ys` in machine code, for lists of every kind of item. Every program runs
//! on both tiers with the same output, errors and charges; `work` is asserted to be machine code
//! and is not left while it runs.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, same_tiers};

const TYPES: &str = "record Dot:
    x: Int
    y: Float64

record Q:
    a: Int
    b: Text
";

fn gives(label: &str, body: &str, argument: i64, expected: i64) {
    let source = format!(
        "{TYPES}\nfn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work({argument}))\n    return 0\n"
    );
    let mut instance = Runtime::new()
        .load(build_artifact(&source), HostPolicy::default())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    assert!(
        instance
            .native_function_names()
            .iter()
            .any(|name| name == "work"),
        "{label}: not machine code: {}\n{source}",
        instance.native_compile_profile()
    );
    assert_eq!(
        instance.native_deoptimizations(),
        0,
        "{label}: machine code is left: {}",
        instance.native_deoptimization_sites()
    );
    assert_eq!(
        same_tiers(label, &source, true),
        Ok(format!("{expected}\n")),
        "{label}"
    );
}

/// Counts 1 for each turn where `a == b`, and 100 for each where `a != b`.
fn compares(label: &str, before: &str, change: &str, argument: i64, expected: i64) {
    gives(
        label,
        &format!("{before}    var t = 0\n    for k in range(n):\n        {change}\n        if a == b:\n            set t += 1\n        if a != b:\n            set t += 100\n    return t"),
        argument,
        expected,
    );
}

#[test]
fn lists_of_numbers_and_text_are_compared() {
    compares(
        "whole numbers",
        "    let a = [1, 2, 3]\n    var b = [1, 2, 3]\n",
        "set b[0] = k % 3",
        9,
        603,
    );
    compares(
        "zero and its negative are equal",
        "    let a = [0.0, 1.5]\n    var b = [0.0, 1.5]\n",
        "set b[0] = int_to_float(k % 2) * -0.0",
        4,
        4,
    );
    compares(
        "truths",
        "    let a = [true, false]\n    var b = [true, false]\n",
        "set b[1] = k == 2",
        4,
        103,
    );
    compares(
        "text",
        "    let a = [\"x\", \"12\"]\n    var b = [\"x\", \"y\"]\n",
        "set b[1] = int_to_text(k)",
        14,
        1301,
    );
    compares(
        "lengths and empty lists",
        "    var a: List[Int] = []\n    var b: List[Int] = []\n",
        "set b = list_push(b, k)",
        3,
        300,
    );
    compares(
        "one list under two names",
        "    let a = [1, 2]\n    var b = [3]\n",
        "set b = a",
        3,
        3,
    );
}

#[test]
fn lists_of_lists_and_records_are_compared() {
    compares(
        "rows",
        "    let a = [[1, 2], [3, 4]]\n    var b = [[1, 2], [3, 4]]\n",
        "set b[1][0] = k",
        5,
        401,
    );
    compares(
        "rows of text",
        "    let a = [[\"a\"], [\"3\", \"c\"]]\n    var b: List[List[Text]] = []\n",
        "set b = [[\"a\"], [int_to_text(k), \"c\"]]",
        5,
        401,
    );
    compares(
        "records of numbers",
        "    let a = [Dot(1, 0.5), Dot(2, 1.0)]\n    var b = [Dot(1, 0.5), Dot(2, 1.0)]\n",
        "set b[1] = Dot(k, 1.0)",
        5,
        401,
    );
    compares(
        "records with text",
        "    let a = [Q(1, \"p\"), Q(2, \"3\")]\n    var b = [Q(1, \"p\"), Q(2, \"q\")]\n",
        "set b[1] = Q(2, int_to_text(k))",
        5,
        401,
    );
}
