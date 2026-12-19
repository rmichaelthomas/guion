//! The analyses that walk the call graph to decide who holds a list (`ListFlow`, the fresh-result
//! and read-only checks) end on every cycle of calls: a function that calls itself, two that call
//! each other, a ring of three, and a function that hands its list parameter round the cycle.
//! Each program runs with machine code on and off and must agree. (A self-recursive function
//! that returned a list of records and looped over its own result used to overflow the stack.)

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

fn agree(label: &str, source: &str, expected: &str) {
    agree_with(label, source, expected, true);
}

/// `machine` false for programs the analyses keep in the interpreter (the answer is the same).
fn agree_with(label: &str, source: &str, expected: &str, machine: bool) {
    match same_tiers(label, source, machine) {
        Ok(output) => assert_eq!(output, expected, "{label}"),
        Err(error) => panic!("{label}: {error}"),
    }
}

#[test]
fn a_function_returning_records_that_loops_over_its_own_result() {
    let source = r#"import "std:json"

record Pair:
    name: Text
    value: Json

fn is_object(value: Json) -> Bool:
    return text_slice(json_stringify(value), 0, 1) == "{"

fn flatten(object: Json, prefix: Text, level: Int) -> List[Pair]:
    var out: List[Pair] = []
    for key in unwrap(json_keys_ordered(object)):
        let value = json_get(object, key)
        var name = key
        if prefix != "":
            set name = prefix + "." + key
        if is_object(value):
            for inner in flatten(value, name, level + 1):
                set out = list_push(out, inner)
        else:
            set out = list_push(out, Pair(name, value))
    return out

fn main() -> Unit:
    let doc = unwrap(json_parse("{\"a\":{\"b\":1,\"c\":{\"d\":2}},\"e\":3}"))
    let pairs = flatten(doc, "", 0)
    print(len(pairs))
    print(pairs[1].name)
"#;
    agree("self-recursive-records", source, "3\na.c.d\n");
}

#[test]
fn a_list_passed_round_a_self_cycle() {
    let source = r#"record Item:
    name: Text
    n: Int

fn grow(items: List[Item], depth: Int) -> List[Item]:
    if depth == 0:
        return items
    var next: List[Item] = []
    for one in items:
        set next = list_push(next, one)
    set next = list_push(next, Item("x", depth))
    return grow(next, depth - 1)

fn main() -> Unit:
    let start: List[Item] = []
    print(len(grow(start, 5)))
"#;
    agree_with("self-cycle-parameter", source, "5\n", false);
}

#[test]
fn two_functions_that_call_each_other() {
    let source = r#"record Item:
    n: Int

fn ping(n: Int) -> List[Item]:
    var out: List[Item] = []
    if n > 0:
        for one in pong(n - 1):
            set out = list_push(out, one)
        set out = list_push(out, Item(n))
    return out

fn pong(n: Int) -> List[Item]:
    var out: List[Item] = []
    if n > 0:
        for one in ping(n - 1):
            set out = list_push(out, one)
        set out = list_push(out, Item(n * 10))
    return out

fn main() -> Unit:
    let all = ping(5)
    print(len(all))
    print(all[4].n)
"#;
    agree("mutual-recursion", source, "5\n5\n");
}

#[test]
fn a_ring_of_three_that_hands_a_list_on() {
    let source = r#"fn a(xs: List[Int], n: Int) -> List[Int]:
    if n == 0:
        return xs
    return b(list_push(xs, n), n - 1)

fn b(xs: List[Int], n: Int) -> List[Int]:
    if n == 0:
        return xs
    return c(xs, n - 1)

fn c(xs: List[Int], n: Int) -> List[Int]:
    var copy: List[Int] = []
    for x in xs:
        set copy = list_push(copy, x)
    return a(copy, n)

fn main() -> Unit:
    let start: List[Int] = []
    print(len(a(start, 9)))
"#;
    agree_with("ring-of-three", source, "5\n", false);
}

#[test]
fn recursion_through_arrays_and_function_values() {
    let source = r#"fn make(n: Int) -> Array[f64]:
    if n == 0:
        return array_f64([1.0])
    return array_concat([make(n - 1), array_f64([2.0])])

fn walk(n: Int) -> Array[f64]:
    if n == 0:
        return make(2)
    return walk2(n - 1)

fn walk2(n: Int) -> Array[f64]:
    return walk(n)

fn main() -> Unit:
    print(array_size(make(4)))
    print(array_size(walk(3)))
"#;
    agree("arrays-and-cycles", source, "5\n3\n");
}
