//! The analyses that walk the call graph to decide who holds a list (`ListFlow`, the fresh-result
//! and read-only checks) end on every cycle of calls: a function that calls itself, two that call
//! each other, a ring of three, and a function that hands its list parameter round the cycle.
//! Each program runs with machine code on and off and must agree. (A self-recursive function
//! that returned a list of records and looped over its own result used to overflow the stack.)

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{policy, run_tier, same_tiers};

fn agree(label: &str, source: &str, expected: &str) {
    agree_with(label, source, expected, true);
}

/// `machine` false for programs the analyses keep in the interpreter (the answer is the same). A
/// build without the `jit` feature has no machine code to enter and checks the answers only.
fn agree_with(label: &str, source: &str, expected: &str, machine: bool) {
    match same_tiers(label, source, machine && cfg!(feature = "jit")) {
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

/// Two functions that call each other and take and return lists (the reviewer's smallest case).
/// Loading it used to overflow the stack, though `main` never called them.
#[test]
fn mutually_recursive_list_functions_load_although_main_never_calls_them() {
    let source = r#"fn f0(xs: List[Int], ws: List[Int], n: Int) -> List[Int]:
    var v0: List[Int] = [len(ws), n]
    var v2 = f1(xs, ws, n - 1)
    var v3 = f1(v2, ws, n - 1)
    var v4 = v3
    var v6 = f1(v4, v4, n - 1)
    return f0(v0, v3, n - 1)

fn f1(xs: List[Int], ws: List[Int], n: Int) -> List[Int]:
    if n <= 0:
        return list_push(xs, n)
    var v0: List[Int] = [len(ws), n]
    var v1 = f0(v0, v0, n - 1)
    return v0

fn main() -> Unit:
    let a = [1, 2, 3]
    print(len(a))
"#;
    agree_with("min1", source, "3\n", false);
}

/// A chain of functions that each copy their list and call the next one twice has no cycle, and
/// asking the same question of the next function twice at every step took time exponential in
/// the length of the chain (22 functions: over 40 seconds). Answers are kept now.
#[test]
fn a_chain_of_functions_that_each_call_the_next_twice_loads_at_once() {
    let n = 30;
    let mut source = String::new();
    for i in 0..n {
        source.push_str(&format!(
            "fn f{i}(xs: List[Int], n: Int) -> Int:\n    var total = 0\n    let ys = xs\n    for x in xs:\n        set total = total + x\n    if n <= 0:\n        return total\n"
        ));
        if i + 1 < n {
            for _ in 0..2 {
                source.push_str(&format!(
                    "    if n % {n} == 0:\n        set total = total + f{}(ys, n - 1)\n",
                    i + 1
                ));
            }
        }
        source.push_str("    return total\n\n");
    }
    source.push_str("fn main() -> Unit:\n    print(f0([1, 2, 3], 5))\n");
    // One load and run is timed. `agree_with` compiles the program about a hundred times to find
    // its limits, so its time says how fast the machine is.
    let start = std::time::Instant::now();
    let (result, _) = run_tier(true, &source, policy());
    let took = start.elapsed();
    assert_eq!(result, Ok("6\n".to_string()));
    assert!(
        took < std::time::Duration::from_secs(10),
        "the chain took {took:?}"
    );
    agree_with("chain", &source, "6\n", false);
}

/// Random programs of two to four functions that call each other and pass, copy, push to and
/// set lists, with the output a Python model of the same programs gives (`s*.out`). The
/// first fourteen were found by the reviewer's random check to overflow the stack or run
/// slowly; none changes a list another name still holds. Machine code on and off must agree
/// with the model.
#[test]
fn random_recursive_list_programs_match_a_model_with_machine_code_on_and_off() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recursive_lists");
    let mut count = 0;
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "gu"))
        .collect();
    names.sort();
    for path in names {
        let source = std::fs::read_to_string(&path).unwrap();
        let expected = std::fs::read_to_string(path.with_extension("out")).unwrap();
        agree_with(path.to_str().unwrap(), &source, &expected, false);
        count += 1;
    }
    assert!(count >= 20, "{count} programs");
}
