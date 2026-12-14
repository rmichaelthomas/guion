//! A nested `fn` that calls itself, and nested functions that call each other. Every program gives
//! the same output, error, message and trace, and stops at the same instruction and allocation
//! limits, with machine code on and off.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{both_with, policy, same_tiers};

fn check(label: &str, source: &str, expected: &str) {
    let output = same_tiers(label, source, false).unwrap_or_else(|e| panic!("{label}: {e}"));
    assert_eq!(output, expected, "{label}");
}

#[test]
fn direct_and_mutual_recursion_match_the_interpreter() {
    check(
        "direct",
        "fn main() -> Unit:\n    fn fact(n: Int) -> Int:\n        if n < 2:\n            return 1\n        return n * fact(n - 1)\n    print(fact(12))\n",
        "479001600\n",
    );
    check(
        "mutual",
        "fn main() -> Unit:\n    fn is_even(n: Int) -> Bool:\n        if n == 0:\n            return true\n        return is_odd(n - 1)\n    fn is_odd(n: Int) -> Bool:\n        if n == 0:\n            return false\n        return is_even(n - 1)\n    print(is_even(10))\n    print(is_odd(10))\n    print(is_odd(7))\n",
        "true\nfalse\ntrue\n",
    );
}

#[test]
fn captures_are_seen_on_every_recursive_call() {
    check(
        "scalar captures",
        "fn main() -> Unit:\n    let base = 100\n    let scale = 0.5\n    let flag = true\n    fn total(n: Int) -> Float64:\n        if n == 0:\n            return int_to_float(base)\n        if flag:\n            return scale + total(n - 1)\n        return 0.0\n    print(total(6))\n",
        "103\n",
    );
    check(
        "list, text and record captures",
        "record Cfg:\n    step: Int\n\nfn main() -> Unit:\n    let xs = [5, 6, 7]\n    let tag = \"t\"\n    let cfg = Cfg(2)\n    fn walk(i: Int) -> Text:\n        if i >= len(xs):\n            return tag\n        return int_to_text(xs[i] * cfg.step) + walk(i + 1)\n    print(walk(0))\n",
        "101214t\n",
    );
    check(
        "mutual with captures and a shadowed name",
        "fn main() -> Unit:\n    let n = 7\n    let w = 3\n    fn a(k: Int) -> Int:\n        if k == 0:\n            return w\n        return b(k - 1) + n\n    fn b(n: Int) -> Int:\n        if n == 0:\n            return w * 2\n        return a(n - 1) + 1\n    print(a(5))\n    print(b(4))\n",
        "29\n22\n",
    );
}

#[test]
fn a_later_sibling_that_does_not_call_back_is_seen_on_both_tiers() {
    check(
        "forward",
        "fn main() -> Unit:\n    let k = 10\n    let xs = [1, 2]\n    fn first(n: Int) -> Int:\n        return second(n) + k\n    fn between(n: Int) -> Int:\n        return n * 2\n    fn second(n: Int) -> Int:\n        return n + len(xs)\n    print(first(1))\n    print(between(4))\n    print(map_list([1, 2], first))\n",
        "13\n8\n[13, 14]\n",
    );
}

#[test]
fn a_recursive_nested_function_is_a_value_too() {
    check(
        "as a value",
        "fn main() -> Unit:\n    let scale = 2\n    fn fibs(n: Int) -> Int:\n        if n < 2:\n            return n * scale\n        return fibs(n - 1) + fibs(n - 2)\n    print(map_list([1, 2, 3], fn(x: Int) -> Int: fibs(x + 5) + x))\n    let again = fibs\n    print(again(6))\n    print(sort_by_int_key([3, 1, 2], fibs))\n",
        "[17, 28, 45]\n16\n[1, 2, 3]\n",
    );
}

#[test]
fn the_call_depth_limit_stops_recursion_the_same_way() {
    let source = "fn main() -> Unit:\n    let k = 1\n    fn down(n: Int) -> Int:\n        if n == 0:\n            return 0\n        return k + down(n - 1)\n    print(down(100000))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap_err().0, "R_CALL_DEPTH");
}

#[test]
fn a_fault_inside_a_recursive_nested_function_keeps_its_code_and_trace() {
    let source = "fn main() -> Unit:\n    let xs = [1, 2, 3]\n    fn get(i: Int) -> Int:\n        if i > 4:\n            return xs[i]\n        return get(i + 1)\n    print(get(0))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert!(result.native.is_err());
}
