//! Map literals with items in machine code: `{"a": x, "b": y}`. Every program runs on both tiers
//! with the same output, errors and charges; `work` is asserted to be machine code and is not left
//! while it runs.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, same_tiers};

const TYPES: &str = "record Dot:
    x: Int
    y: Int

record Q:
    a: Int
    b: Text
";

fn run(label: &str, body: &str, argument: i64, leaves: bool) -> Result<String, String> {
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
    if !leaves {
        assert_eq!(
            instance.native_deoptimizations(),
            0,
            "{label}: machine code is left: {}",
            instance.native_deoptimization_sites()
        );
    }
    same_tiers(label, &source, true)
}

fn gives(label: &str, body: &str, argument: i64, expected: i64) {
    assert_eq!(
        run(label, body, argument, false),
        Ok(format!("{expected}\n")),
        "{label}"
    );
}

#[test]
fn a_map_literal_holds_every_kind_of_value() {
    gives(
        "whole numbers",
        "    var t = 0\n    for k in range(n):\n        let m = {\"a\": k, \"b\": 2, \"\": k * 2}\n        set t += m[\"a\"] + m[\"\"] + len(m)\n    return t",
        10,
        165,
    );
    gives(
        "floats and truths",
        "    var t = 0\n    for k in range(n):\n        let f = {\"a\": int_to_float(k), \"b\": 0.5}\n        let b = {\"a\": k % 2 == 0, \"b\": k > 7}\n        if f[\"a\"] > f[\"b\"] and b[\"a\"]:\n            set t += 1\n        if b[\"b\"]:\n            set t += 10\n    return t",
        10,
        24,
    );
    gives(
        "text",
        "    var t = 0\n    for k in range(n):\n        let m = {\"a\": int_to_text(k), \"b\": \"xyz\"}\n        set t += len(m[\"a\"]) * 10 + len(m[\"b\"])\n    return t",
        12,
        176,
    );
    gives(
        "records",
        "    var t = 0\n    for k in range(n):\n        let d = {\"a\": Dot(k, 1), \"b\": Dot(2, k)}\n        let q = {\"a\": Q(k, \"pq\")}\n        set t += d[\"a\"].x + d[\"b\"].y * 10 + len(q[\"a\"].b)\n    return t",
        5,
        120,
    );
    gives(
        "lists and maps",
        "    var t = 0\n    for k in range(n):\n        let l = {\"a\": [k, 2], \"b\": [3]}\n        let m = {\"a\": {\"x\": k}, \"b\": {\"y\": 4}}\n        set t += l[\"a\"][0] + len(l[\"b\"]) + m[\"a\"][\"x\"] * 10 + m[\"b\"][\"y\"]\n    return t",
        5,
        135,
    );
}

/// What goes into the literal under a name is held by both, and what is changed afterwards is
/// copied where the interpreter copies it.
#[test]
fn a_map_literal_is_updated_and_shared() {
    gives(
        "updated in place",
        "    var m = {\"a\": n, \"b\": 1}\n    for k in range(n):\n        set m[\"a\"] = m[\"b\"] + k\n        set m[\"b\"] = k\n    return m[\"a\"] * 100 + m[\"b\"]",
        10,
        1709,
    );
    gives(
        "a new literal each turn, and the old one kept",
        "    var m = {\"a\": n}\n    var t = 0\n    for k in range(n):\n        let old = m\n        set m = {\"a\": k, \"b\": k}\n        set m[\"b\"] = 7\n        set t += old[\"a\"] * 10 + m[\"b\"] + len(old)\n    return t",
        5,
        154,
    );
    gives(
        "a list with a name of its own",
        "    let xs = [1, n]\n    var t = 0\n    for k in range(n):\n        let m = {\"a\": xs, \"b\": [k]}\n        set t += m[\"a\"][1] + m[\"b\"][0]\n    return t + xs[1]",
        5,
        40,
    );
    gives(
        "a list in it is updated",
        "    var t = 0\n    for k in range(n):\n        var m = {\"a\": [1, 2], \"b\": [3, 4]}\n        set m[\"a\"][0] = k\n        set m[\"b\"][1] += k\n        set t += m[\"a\"][0] * 10 + m[\"b\"][1]\n    return t",
        5,
        130,
    );
}

/// A literal over the item limit, or out of room, ends the program as the interpreter ends it.
#[test]
fn a_map_literal_past_a_limit_is_the_interpreters_error() {
    let source = "fn work(n: Int) -> Int:\n    var t = 0\n    for k in range(n):\n        let m = {\"a\": k, \"b\": 2, \"c\": 3}\n        set t += len(m)\n    return t\n\nfn main() -> Int:\n    print(work(40))\n    return 0\n";
    for (items, bytes) in [(2, 1 << 20), (3, 1 << 20), (1000, 4000), (1000, 9001)] {
        let mut ends = Vec::new();
        for native in [true, false] {
            let policy = HostPolicy {
                max_collection_items: items,
                allocation_limit_bytes: bytes,
                ..HostPolicy::default()
            };
            let runtime = if native {
                Runtime::new()
            } else {
                Runtime::vm_only()
            };
            let mut instance = runtime.load(build_artifact(source), policy).expect("loads");
            let result = instance.invoke("main", vec![]);
            ends.push((format!("{result:?}"), instance.take_output()));
        }
        assert_eq!(ends[0], ends[1], "{items} items, {bytes} bytes");
    }
}

/// One number of a list in a map is read without the list, also where a push is decided at run
/// time and lists that are read out are marked as held.
#[test]
fn a_number_is_read_from_a_map_beside_a_push_to_a_shared_list() {
    gives(
        "a push, a length and an item",
        "    let m: Map[Text, List[Int]] = {\"a\": [7, 8]}\n    var a = [1, 2]\n    let b = a\n    set a = list_push(a, n)\n    return len(m[\"a\"]) * 100 + m[\"a\"][1] * 10 + len(a) + len(b)",
        3,
        285,
    );
}
