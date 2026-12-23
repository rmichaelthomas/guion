//! A list a map holds, read by its key in machine code (`rows["high"][1]`). The map holds the
//! interpreter's list, so machine code reads it out as a native one, once however often it is
//! read; every program runs on both tiers with the same output, errors and limits.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Instance, Runtime};
use sort_support::same_tiers;
use std::time::{Duration, Instant};

fn load(source: &str) -> Instance {
    let artifact = guion_compiler::compile("maps.gu", source)
        .unwrap_or_else(|error| panic!("{} {}\n{source}", error.code, error.message));
    let policy = HostPolicy {
        instruction_limit: 2_000_000_000,
        ..HostPolicy::default()
    };
    Runtime::new().load(artifact, policy).expect("loads")
}

/// A program whose `look` reads `expression` from a map of `item` with `value` at `"k"`.
fn program(item: &str, value: &str, expression: &str, result: &str) -> String {
    format!(
        "record P:
    x: Int
    y: Float64

record N:
    name: Text
    n: Int

fn look(m: Map[Text, {item}], key: Text) -> {result}:
    return {expression}

fn main() -> Int:
    var m: Map[Text, {item}] = {{}}
    set m = map_set(m, \"other\", {value})
    set m = map_set(m, \"k\", {value})
    print(look(m, \"k\"))
    print(look(m, \"k\"))
    return 0
"
    )
}

#[test]
fn every_kind_of_list_is_read_out_of_a_map() {
    for (item, value, expression, result, expected) in [
        ("List[Int]", "[30, 40]", "m[key][1]", "Int", "40"),
        ("List[Int]", "[30, 40]", "len(m[key])", "Int", "2"),
        (
            "List[Int]",
            "list_slice([1], 1, 1)",
            "len(m[key])",
            "Int",
            "0",
        ),
        ("List[Float64]", "[1.5]", "m[key][0]", "Float64", "1.5"),
        ("List[Bool]", "[false, true]", "m[key][1]", "Bool", "true"),
        ("List[Text]", "[\"a\", \"b\"]", "m[key][1]", "Text", "b"),
        ("List[P]", "[P(1, 2.5)]", "m[key][0].y", "Float64", "2.5"),
        ("List[N]", "[N(\"n\", 5)]", "m[key][0].name", "Text", "n"),
        (
            "List[List[Int]]",
            "[[7], [8, 9]]",
            "m[key][1][1]",
            "Int",
            "9",
        ),
    ] {
        let source = program(item, value, expression, result);
        let output = same_tiers(expression, &source, true).unwrap();
        assert_eq!(output, format!("{expected}\n{expected}\n"), "{item}");
        let mut instance = load(&source);
        instance.invoke("main", vec![]).unwrap();
        let compiled = instance.native_function_names();
        assert!(
            compiled.iter().any(|name| name == "look"),
            "{item}: {compiled:?}"
        );
    }
}

#[test]
fn deeper_lists_keep_to_the_interpreter() {
    let source = program(
        "List[List[List[Int]]]",
        "[[[7]], [[8, 9]]]",
        "m[key][1][0][1]",
        "Int",
    );
    assert_eq!(same_tiers("deeper", &source, false).unwrap(), "9\n9\n");
}

#[test]
fn an_update_of_a_list_from_a_map_leaves_the_map_as_it_was() {
    let output = same_tiers(
        "update",
        "fn change(m: Map[Text, List[Int]]) -> Int:
    let xs = list_push(m[\"k\"], 9)
    let ys = list_set(m[\"k\"], 0, 100)
    return len(xs) * 1000 + ys[0] + m[\"k\"][0] + len(m[\"k\"])

fn main() -> Int:
    var m: Map[Text, List[Int]] = {}
    set m = map_set(m, \"k\", [1, 2, 3])
    print(change(m))
    print(change(m))
    print(m[\"k\"])
    return 0
",
        false,
    )
    .unwrap();
    assert_eq!(output, "4104\n4104\n[1, 2, 3]\n");
}

#[test]
fn a_missing_key_and_a_missing_item_raise_the_interpreters_error() {
    for expression in ["m[\"none\"][0]", "m[key][7]"] {
        let source = program("List[Int]", "[30, 40]", expression, "Int");
        same_tiers(expression, &source, true).unwrap_err();
    }
}

#[test]
fn reading_a_long_list_from_a_map_does_not_cost_its_length_each_time() {
    let run = |count: usize| {
        let source = format!(
            "fn total(m: Map[Text, List[Int]], n: Int) -> Int:
    var sum = 0
    var i = 0
    while i < n:
        set sum = sum + m[\"k\"][i % 10]
        set i = i + 1
    return sum

fn main() -> Int:
    var m: Map[Text, List[Int]] = {{}}
    set m = map_set(m, \"k\", list_range(0, {count}))
    return total(m, 20000)
"
        );
        let mut instance = load(&source);
        (0..5)
            .map(|_| {
                let started = Instant::now();
                instance.invoke("main", vec![]).unwrap();
                started.elapsed()
            })
            .min()
            .unwrap()
    };
    let (few, many) = (run(10), run(100_000));
    assert!(
        many < few * 5 + Duration::from_millis(50),
        "10 items {few:?}, 100,000 items {many:?}"
    );
}
