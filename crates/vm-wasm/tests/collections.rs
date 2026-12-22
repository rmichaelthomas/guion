//! The collection built-ins and syntax of format 117. Each program is compiled, written as an
//! artifact and read back, then run by the interpreter, by machine code and by the browser VM;
//! all three must give the same transcript or the same error.

use guion_compiler::compile;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;

fn build(source: &str) -> Vec<u8> {
    compile("collections.gu", source)
        .unwrap_or_else(|error| panic!("{} {}\n{source}", error.code, error.message))
        .to_bytes()
        .expect("artifact serializes")
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Text(String),
    Error(String, String),
}

fn native(artifact: &[u8], runtime: Runtime) -> Outcome {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut loaded = runtime
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match loaded.invoke("report", Vec::new()) {
        Ok(Value::Text(text)) => Outcome::Text(text.to_string()),
        Ok(other) => panic!("unexpected native value {other:?}"),
        Err(error) => Outcome::Error(error.code.to_string(), error.message),
    }
}

fn browser(artifact: &[u8]) -> Outcome {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": "report", "arguments": [],
        "capabilities": [], "limits": {"steps": 5_000_000u64, "allowRaisedSteps": true},
    });
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        artifact,
        request.to_string().as_bytes(),
    ))
    .unwrap();
    if response["ok"] == true {
        Outcome::Text(response["value"]["value"].as_str().unwrap().to_owned())
    } else {
        Outcome::Error(
            response["code"].as_str().unwrap().to_owned(),
            response["message"].as_str().unwrap_or_default().to_owned(),
        )
    }
}

/// Runs `body`, which declares `fn report() -> Text`, three ways and checks they agree.
fn run(body: &str) -> Outcome {
    let artifact = build(&format!("{body}\nfn main() -> Int:\n    return 0\n"));
    let interpreted = native(&artifact, Runtime::vm_only());
    assert_eq!(
        native(&artifact, Runtime::new()),
        interpreted,
        "machine code differs from the interpreter:\n{body}"
    );
    match (&browser(&artifact), &interpreted) {
        (Outcome::Error(code, _), Outcome::Error(expected, _)) => assert_eq!(code, expected),
        (seen, expected) => assert_eq!(seen, expected, "the browser differs:\n{body}"),
    }
    interpreted
}

/// The text of a report built from `lines`, each of which adds to `out`.
fn text(definitions: &str, lines: &str) -> String {
    let mut body = format!("{definitions}\nfn report() -> Text:\n    var out = \"\"\n");
    for line in lines.lines() {
        body.push_str("    ");
        body.push_str(line);
        body.push('\n');
    }
    body.push_str("    return out\n");
    match run(&body) {
        Outcome::Text(text) => text,
        Outcome::Error(code, message) => panic!("{code}: {message}\n{body}"),
    }
}

fn fault(lines: &str) -> (String, String) {
    let mut body = String::from("fn report() -> Text:\n");
    for line in lines.lines() {
        body.push_str("    ");
        body.push_str(line);
        body.push('\n');
    }
    body.push_str("    return \"\"\n");
    match run(&body) {
        Outcome::Text(text) => panic!("expected an error, got {text:?}:\n{body}"),
        Outcome::Error(code, message) => (code, message),
    }
}

fn refused(source: &str) -> (String, String) {
    match compile("collections.gu", source) {
        Ok(_) => panic!("expected a compile error:\n{source}"),
        Err(error) => (error.code.to_string(), error.message),
    }
}

fn refused_in_main(lines: &str) -> (String, String) {
    let mut source = String::from("fn main() -> Unit:\n");
    for line in lines.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    refused(&source)
}

#[test]
fn lists_take_and_lose_items() {
    let out = text(
        "",
        r#"let xs = [1, 2, 3]
set out += f"{list_insert(xs, 0, 9)} {list_insert(xs, 3, 9)} {list_remove(xs, 1)} {xs}\n"
var ys = xs
set ys = list_insert(ys, 1, len(ys))
set ys = list_remove(ys, 0)
set out += f"{ys} {xs}\n"
let fs = [1.5, 2.5]
var gs = list_remove(list_remove(fs, 0), 0)
set out += f"{gs} {gs == list_remove([1.0], 0)} {fs}\n"
set gs = list_insert(gs, 0, 0.5)
let bs = ["b"]
let a = "a"
set out += f"{gs} {list_insert(bs, 0, a)}\n""#,
    );
    assert_eq!(
        out,
        "[9, 1, 2, 3] [1, 2, 3, 9] [1, 3] [1, 2, 3]\n[3, 2, 3] [1, 2, 3]\n[] true [1.5, 2.5]\n[0.5] [a, b]\n"
    );
}

#[test]
fn maps_lose_keys_and_give_keys_and_values_in_for_order() {
    let out = text(
        "",
        r#"var m = {"b": 2, "a": 1, "c": 3}
let before = m
let b = "b"
let z = "z"
set out += f"{map_keys(m)} {map_values(m)} {map_remove(m, b)} {map_remove(m, z) == m}\n"
set m = map_remove(m, "a")
set m = map_remove(m, "a")
set out += f"{m} {before}\n"
var n = {10: "ten", -3: "minus", 2: "two"}
set out += f"{map_keys(n)} {map_values(n)}\n"
set n = map_remove(n, 2)
for k in n:
    set out += f"{k};"
set out += f" {map_keys(n)} {len(n)}\n""#,
    );
    assert_eq!(
        out,
        "[a, b, c] [1, 2, 3] {\"a\": 1, \"c\": 3} true\n{\"b\": 2, \"c\": 3} {\"a\": 1, \"b\": 2, \"c\": 3}\n[-3, 2, 10] [minus, two, ten]\n-3;10; [-3, 10] 2\n"
    );
}

#[test]
fn an_index_outside_the_list_is_an_error() {
    let (code, message) = fault("let xs = list_insert([1], 2, 0)");
    assert_eq!(code, "R_LIST_INDEX");
    assert_eq!(
        message,
        "list_insert index 2 is out of range for length 1; it may be 0 to 1"
    );
    let (code, message) = fault("var xs = [1]\nset xs = list_remove(xs, 1)");
    assert_eq!(code, "R_LIST_INDEX");
    assert_eq!(message, "list_remove index 1 is out of range for length 1");
    assert_eq!(fault("let xs = list_remove([1], -1)").0, "R_LIST_INDEX");
    assert_eq!(fault("let xs = list_insert([1], -1, 0)").0, "R_LIST_INDEX");
}

#[test]
fn a_function_of_the_programs_own_wins() {
    let out = text(
        r#"fn map_keys(x: Int) -> Int:
    return x + 1

fn list_remove(xs: List[Int], value: Int) -> List[Int]:
    return [value]

record map_values:
    n: Int
"#,
        r#"var xs = [1, 2]
set xs = list_remove(xs, 7)
set out += f"{map_keys(1)} {xs} {map_values(3)}""#,
    );
    assert_eq!(out, "2 [7] map_values(3)");
}

#[test]
fn the_built_ins_check_their_types() {
    assert_eq!(
        refused_in_main("let x = list_insert([1], 0, \"a\")"),
        (
            "E_TYPE_ARGUMENT".to_owned(),
            "list_insert value must match the List item type".to_owned()
        )
    );
    assert_eq!(
        refused_in_main("let x = map_keys([1])").1,
        "map_keys argument must be a Map"
    );
    assert_eq!(
        refused_in_main("let x = map_remove({1: 2}, \"a\")").1,
        "map_remove key must be Int"
    );
    assert_eq!(
        refused_in_main("let x = list_remove([1])").1,
        "builtin `list_remove` expects 2 arguments, got 1"
    );
    assert_eq!(
        refused_in_main("let xs = [1]\nset xs = list_remove(xs, 0)").0,
        "E_ASSIGN_IMMUTABLE"
    );
}

#[test]
fn an_index_is_assigned_in_lists_and_maps() {
    let out = text(
        "",
        r#"var xs = [1, 2, 3]
let before = xs
set xs[0] = 10
set xs[len(xs) - 1] += xs[0]
set xs[1] *= 7
var i = 2
set xs[i] //= 2
set out += f"{xs} {before}\n"
var m = {"a": 1}
set m["b"] = 2
set m["a"] = 5
set m["b"] += 10
let k = "a"
set m[k] -= 1
set out += f"{m}\n"
var n: Map[Int, Text] = {}
set n[10] = "x"
set n[2 + 2] = "y"
set n[10] += "z"
set out += f"{n}\n"
var fs = [1.5]
set fs[0] += 1.0
var ts = ["a"]
set ts[0] += "b"
set out += f"{fs} {ts}""#,
    );
    assert_eq!(
        out,
        "[10, 14, 6] [1, 2, 3]\n{\"a\": 4, \"b\": 12}\n{\"10\": xz, \"4\": y}\n[2.5] [ab]"
    );
}

#[test]
fn paths_go_through_fields_and_indexes() {
    let definitions = r#"record Item:
    name: Text
    tags: List[Text]
    count: Int

record Store:
    items: List[Item]
    by_name: Map[Text, Item]
    grid: List[List[Int]]
"#;
    let out = text(
        definitions,
        r#"var none_list: List[Text] = []
var s = Store([Item("a", none_list, 0)], {"a": Item("a", none_list, 0)}, [[1, 2], [3, 4]])
let before = s
set s.items[0].count += 1
set s.items[0].tags = list_push(s.items[0].tags, "t")
set s.by_name["a"].count = 7
set s.by_name["a"].tags = list_insert(s.by_name["a"].tags, 0, "u")
set s.grid[1][0] = 30
set s.grid[0][1] += s.grid[1][1]
set out += f"{s.items} {s.by_name} {s.grid}\n"
set out += f"{before.items} {before.grid}\n"
var grid = [[1], [2]]
let old = grid
set grid[0][0] = grid[1][0] + 100
set grid[1] = list_push(grid[1], 9)
set out += f"{grid} {old}\n"
var groups = {"x": [1]}
set groups["x"] = list_push(groups["x"], 2)
set groups["x"][0] += 40
set groups["y"] = []
set groups["y"] = list_push(groups["y"], 3)
set out += f"{groups}\n"
var deep = [{"k": [[0]]}]
set deep[0]["k"][0][0] = 5
var people = [Item("b", none_list, 1)]
set people[0].count += 1
set people[0].name = "c"
set out += f"{deep} {people}""#,
    );
    assert_eq!(
        out,
        "[Item(a, [t], 1)] {\"a\": Item(a, [u], 7)} [[1, 6], [30, 4]]\n\
         [Item(a, [], 0)] [[1, 2], [3, 4]]\n\
         [[102], [2, 9]] [[1], [2]]\n\
         {\"x\": [41, 2], \"y\": [3]}\n\
         [{\"k\": [[5]]}] [Item(c, [], 2)]"
    );
}

#[test]
fn an_index_is_evaluated_once() {
    let definitions = r#"fn pick(i: Int) -> Int:
    print(f"pick {i}")
    return i
"#;
    let source = format!(
        "{definitions}\nfn main() -> Unit:\n    var xs = [[1, 2]]\n    set xs[pick(0)][pick(1)] += 5\n    set xs[pick(0)] = [pick(7)]\n    print(xs)\n"
    );
    let mut instance = Runtime::vm_only()
        .load(
            compile("collections.gu", &source).unwrap(),
            HostPolicy::default(),
        )
        .unwrap();
    instance.invoke("main", vec![]).unwrap();
    assert_eq!(
        instance.take_output(),
        "pick 0\npick 1\npick 0\npick 7\n[[7]]\n"
    );
}

#[test]
fn a_missing_index_or_key_is_an_error() {
    assert_eq!(fault("var xs = [1]\nset xs[1] = 2").0, "R_LIST_INDEX");
    assert_eq!(fault("var xs = [1]\nset xs[-1] = 2").0, "R_LIST_INDEX");
    assert_eq!(fault("var xs = [1]\nset xs[1] += 2").0, "R_INDEX_BOUNDS");
    assert_eq!(
        fault("var m = {\"a\": 1}\nset m[\"b\"] += 2"),
        (
            "R_MAP_KEY_MISSING".to_owned(),
            "map has no key `b`".to_owned()
        )
    );
    assert_eq!(
        fault("var g = [[1]]\nset g[3][0] = 2"),
        (
            "R_LIST_INDEX".to_owned(),
            "index 3 is out of range for length 1".to_owned()
        )
    );
    assert_eq!(
        fault("var m = {\"a\": [1]}\nset m[\"b\"][0] = 2").0,
        "R_MAP_KEY_MISSING"
    );
}

#[test]
fn the_target_of_an_index_assignment_is_a_var() {
    assert_eq!(
        refused_in_main("let xs = [1]\nset xs[0] = 2"),
        (
            "E_ASSIGN_IMMUTABLE".to_owned(),
            "`xs` is immutable; declare it with `var` to assign it".to_owned()
        )
    );
    assert_eq!(
        refused(
            "fn f(xs: List[Int]) -> Unit:\n    set xs[0] = 2\n\nfn main() -> Unit:\n    f([1])\n"
        )
        .0,
        "E_ASSIGN_IMMUTABLE"
    );
    assert_eq!(
        refused_in_main("var xs = [1]\nxs[0] = 5"),
        (
            "E_STMT_EXPR".to_owned(),
            "to change a value write `set` first: `set xs[0] = ...`".to_owned()
        )
    );
    assert_eq!(
        refused_in_main("var m = {\"a\": 1}\nm[\"a\"] += 5").1,
        "to change a value write `set` first: `set m[\"a\"] = ...`"
    );
    assert_eq!(
        refused_in_main("var x = 1\nx = 5").1,
        "to change a value write `set` first: `set x = ...`"
    );
    assert_eq!(
        refused_in_main("var xs = [1]\nset xs[0:1] = [2]").0,
        "E_ASSIGN_SLICE"
    );
    assert_eq!(
        refused_in_main("var t = \"ab\"\nset t[0] = \"c\"").1,
        "a Text cannot be changed by index; build a new one with `+` or text_replace"
    );
    assert_eq!(
        refused_in_main("var xs = [1]\nset xs[0] = \"c\""),
        (
            "E_TYPE_ASSIGN".to_owned(),
            "cannot assign Text to `xs[0]`, which holds Int".to_owned()
        )
    );
    assert_eq!(
        refused_in_main("var xs = [1]\nset xs[\"a\"] = 2").1,
        "list index must be Int"
    );
}

#[test]
fn slices_of_lists_texts_and_bytes() {
    let out = text(
        "",
        r#"let xs = [1, 2, 3, 4, 5]
set out += f"{xs[1:3]} {xs[2:]} {xs[:2]} {xs[:]} {xs[5:]} {xs[2:2]}\n"
let t = "héllo"
set out += f"{t[1:3]}|{t[2:]}|{t[:0]}|{t[:4][1:]}\n"
let fs = [1.5, 2.5, 3.5]
set out += f"{fs[1:]} {len(xs[1:])}""#,
    );
    assert_eq!(
        out,
        "[2, 3] [3, 4, 5] [1, 2] [1, 2, 3, 4, 5] [] []\nél|llo||éll\n[2.5, 3.5] 4"
    );
    let out = text(
        "fn three() -> Bytes:\n    return bytes_from_text(\"abc\")\n",
        r#"set out += f"{len(three()[1:])} {len(three()[0:1])}""#,
    );
    assert_eq!(out, "2 1");
}

#[test]
fn slice_bounds_are_those_of_list_slice() {
    let same = |body: &str| fault(&format!("let xs = [1, 2, 3]\n{body}"));
    assert_eq!(same("print(xs[2:1])"), same("print(list_slice(xs, 2, 1))"));
    assert_eq!(same("print(xs[1:4])"), same("print(list_slice(xs, 1, 4))"));
    assert_eq!(same("print(xs[-1:])"), same("print(list_slice(xs, -1, 3))"));
    assert_eq!(same("print(xs[4:])").0, "R_INDEX_BOUNDS");
    assert_eq!(fault("let t = \"ab\"\nprint(t[:3])").0, "R_INDEX_BOUNDS");
    assert_eq!(
        refused_in_main("let n = 4\nprint(n[1:])").1,
        "only a List, a Text or Bytes can be sliced, not Int"
    );
}

#[test]
fn in_looks_in_lists_map_keys_and_text() {
    let definitions = "fn two() -> Int:\n    print(\"two\")\n    return 2\n\nfn nums() -> List[Int]:\n    print(\"nums\")\n    return [1, 2]\n";
    let out = text(
        definitions,
        r#"let xs = [1, 2, 3]
let m = {"a": 1}
let n = {5: "five"}
let k = 5
set out += f"{2 in xs} {4 in xs} {4 not in xs} {k in n} {k + 1 in n}\n"
let a = "a"
let t = "banana"
let nan = "nan"
let z = "z"
let e = ""
set out += f"{a in m} {z in m} {nan in t} {z not in t} {e in t}\n"
set out += f"{1 + 1 in xs and not (9 in xs)} {[1] in [[1], [2]]}\n"
var seen = 0
for x in xs:
    if x in [2, 3]:
        set seen += x
set out += f"{seen}""#,
    );
    assert_eq!(
        out,
        "true false true true false\ntrue false true true true\ntrue true\n5"
    );
}

#[test]
fn in_runs_its_left_side_first() {
    let source = "fn left() -> Int:\n    print(\"left\")\n    return 2\n\nfn right() -> List[Int]:\n    print(\"right\")\n    return [1, 2]\n\nfn main() -> Unit:\n    print(left() in right())\n";
    let mut instance = Runtime::vm_only()
        .load(
            compile("collections.gu", source).unwrap(),
            HostPolicy::default(),
        )
        .unwrap();
    instance.invoke("main", vec![]).unwrap();
    assert_eq!(instance.take_output(), "left\nright\ntrue\n");
}

#[test]
fn in_checks_its_types() {
    assert_eq!(
        refused_in_main("print(1 in 2)"),
        (
            "E_TYPE_OPERATOR".to_owned(),
            "`in` looks in a List, a Set, the keys of a Map or a Text, not Int".to_owned()
        )
    );
    assert_eq!(
        refused_in_main("let s = \"a\"\nprint(s in [1])").1,
        "`in` here needs an item of the list's type, not Text"
    );
    assert_eq!(
        refused_in_main("let m = {1: 2}\nlet s = \"a\"\nprint(s in m)").1,
        "`in` here needs an Int key, not Text"
    );
}

#[test]
fn sets_of_ints_and_texts() {
    let out = text(
        "",
        r#"var s = set_of([10, 2, -3, 2])
let before = s
set out += f"{s} {len(s)} {2 in s} {5 not in s} {set_has(s, 10)}\n"
set s = set_add(s, 5)
set s = set_add(s, 5)
set s = set_remove(s, -3)
set s = set_remove(s, 100)
set out += f"{s} {before} {s == before} {set_add(set_remove(s, 5), -3) == before}\n"
for x in s:
    set out += f"{x + 1};"
let t = set_of([2, 7])
set out += f"\n{set_union(s, t)} {set_intersection(s, t)} {set_difference(s, t)} {s}\n"
set out += f"{set_to_list(set_union(s, t))}\n"
var words: Set[Text] = set_new()
var more = set_new[Text]()
let b = "b"
let a = "a"
set words = set_add(words, b)
set words = set_add(words, a)
set more = set_union(more, words)
set more = set_union(more, set_of(["c"]))
set more = set_difference(more, set_of(["a"]))
set out += f"{words} {more} {set_new[Int]()} {set_intersection(words, more)} {a in words}\n"
for w in more:
    set out += w"#,
    );
    assert_eq!(
        out,
        "{-3, 2, 10} 3 true true true\n\
         {2, 5, 10} {-3, 2, 10} false true\n\
         3;6;11;\n\
         {2, 5, 7, 10} {2} {5, 10} {2, 5, 10}\n\
         [2, 5, 7, 10]\n\
         {a, b} {b, c} {} {b} true\n\
         bc"
    );
}

#[test]
fn sets_are_values_that_are_passed_and_stored() {
    let definitions = r#"record Tagged:
    tags: Set[Text]
    seen: List[Set[Int]]

fn odd(n: Int) -> Set[Int]:
    var out: Set[Int] = set_new()
    for i in range(n):
        if i % 2 == 1:
            set out = set_add(out, i)
    return out

fn size[T](s: Set[T]) -> Int:
    return len(s)

fn fresh[T](x: T) -> Set[T]:
    return set_add(set_new[T](), x)
"#;
    let out = text(
        definitions,
        r#"var r = Tagged(set_new[Text](), [odd(6)])
let x = "x"
set r.tags = set_add(r.tags, x)
set r.seen[0] = set_add(r.seen[0], 100)
var groups = {"g": set_of([1])}
set groups["g"] = set_add(groups["g"], 2)
set out += f"{r.tags} {r.seen} {groups} {size(odd(10))} {size(r.tags)} {fresh(3)} {fresh(x)}\n"
set out += f"{[set_of([2, 1])]} {Some(set_of([x]))}""#,
    );
    assert_eq!(
        out,
        "{x} [{1, 3, 5, 100}] {\"g\": {1, 2}} 5 1 {3} {x}\n[{1, 2}] Some({x})"
    );
}

#[test]
fn an_assert_shows_sets_with_text_quoted() {
    let (_, message) = fault("assert(set_of([\"a\"]) == set_of([\"b\"]))");
    assert!(
        message.contains("{\"a\"}") && message.contains("{\"b\"}"),
        "{message}"
    );
}

#[test]
fn set_errors_name_the_set_type() {
    assert_eq!(
        refused_in_main("let s = set_of([1.5])"),
        (
            "E_TYPE_SET".to_owned(),
            "a Set holds Int or Text, not Float64".to_owned()
        )
    );
    assert_eq!(
        refused("fn f(s: Set[Bool]) -> Int:\n    return 1\n\nfn main() -> Unit:\n    print(1)\n").1,
        "a Set holds Int or Text, not Bool"
    );
    assert_eq!(refused_in_main("let s = set_new()").0, "E_GENERIC_INFER");
    assert_eq!(
        refused_in_main("let s = set_add(set_of([1]), \"a\")").1,
        "set_add value must be Int, not Text"
    );
    assert_eq!(
        refused_in_main("let s = set_union(set_of([1]), set_of([\"a\"]))").1,
        "set_union second argument must be Set[Int], not Set[Text]"
    );
    assert_eq!(
        refused_in_main("let s = set_of([1])\nprint(s.items)").1,
        "a Set[Int] has no fields"
    );
    let (_, message) = refused(
        "fn f() -> Set[Int]:\n    return set_of([\"a\"])\n\nfn main() -> Unit:\n    print(1)\n",
    );
    assert!(!message.contains("Record("), "{message}");
    assert!(message.contains("Set[Int]"), "{message}");
}

#[test]
fn a_set_of_the_programs_own_wins() {
    let definitions = r#"record Set:
    size: Int

fn set_add(a: Int, b: Int) -> Int:
    return a + b
"#;
    let out = text(
        definitions,
        "let s = Set(3)\nset out = f\"{s} {set_add(1, 2)}\"",
    );
    assert_eq!(out, "Set(3) 3");
    let definitions =
        "record Set[T]:\n    item: T\n\nfn show(s: Set[Int]) -> Text:\n    return f\"{s}\"\n";
    assert_eq!(text(definitions, "set out = show(Set(4))"), "Set<Int>(4)");
}

#[test]
fn tuples_are_values() {
    let definitions = r#"record Holder:
    pair: (Int, Text)

fn divide(a: Int, b: Int) -> (Int, Int):
    return (a // b, a % b)

fn swap[A, B](p: (A, B)) -> (B, A):
    let a, b = p
    return (b, a)

fn sum(p: (Int, Int)) -> Int:
    let x, y = p
    return x + y
"#;
    let out = text(
        definitions,
        r#"let q, r = divide(17, 5)
let _, only = divide(9, 2)
set out += f"{q} {r} {only} {divide(7, 2)} {divide(7, 2) == (3, 1)} {(1, \n)}\n""#
            .replace("{(1, \\n)}", "{sum((2, 3))}")
            .as_str(),
    );
    assert_eq!(out, "3 2 1 (3, 1) true 5\n");
    let out = text(
        definitions,
        r#"let a = "a"
var x, y = (1, a)
set x += 10
set out += f"{x} {y} {swap((x, y))}\n"
var list: List[(Int, Text)] = []
set list = list_push(list, (2, "b"))
set list = list_push(list, (1, "a"))
var m = {"k": (1, 2)}
set m["k"] = (3, 4)
let h = Holder((5, "h"))
let t: (List[Int], Option[Int]) = ([], None)
set out += f"{list} {m} {h} {h.pair} {t} {((1, 2), [3])} {set_of([(1)])}""#,
    );
    assert_eq!(
        out,
        "11 a (a, 11)\n[(2, b), (1, a)] {\"k\": (3, 4)} Holder((5, h)) (5, h) ([], None) ((1, 2), [3]) {1}"
    );
}

#[test]
fn for_takes_apart_maps_enumerations_and_lists_of_tuples() {
    let out = text(
        "",
        r#"var m = {"b": 2, "a": 1}
for k, v in m:
    set out += f"{k}={v};"
    set m[k] = v + 100
set out += f" {m}\n"
var n = {10: "ten", 2: "two"}
for k, v in n:
    set out += f"{k + 1}:{v};"
set out += "\n"
for i, x in enumerate([5, 6, 7, 8]):
    if i == 1:
        continue
    if i == 3:
        break
    set out += f"{i}.{x};"
for i, s in enumerate(set_of([30, 4])):
    set out += f"{i}.{s};"
set out += "\n"
for a, b, c in [(1, 2, 3), (4, 5, 6)]:
    set out += f"{a}{b}{c};"
for _, b in [(1, 2)]:
    set out += f"{b}""#,
    );
    assert_eq!(
        out,
        "a=1;b=2; {\"a\": 101, \"b\": 102}\n3:two;11:ten;\n0.5;2.7;0.4;1.30;\n123;456;2"
    );
}

#[test]
fn match_takes_tuples_apart() {
    let definitions = r#"enum Shape:
    Dot
    Line(length: Int)

fn describe(a: Int, b: Int) -> Text:
    match (a, b):
        (0, 0):
            return "origin"
        (0, y):
            return f"y={y}"
        (x, 0):
            return f"x={x}"
        _:
            return "elsewhere"

fn flags(a: Bool, b: Bool) -> Text:
    match (a, b):
        (true, true):
            return "both"
        (true, false):
            return "first"
        (false, _):
            return "not first"

fn options(p: (Option[Int], Option[Int])) -> Int:
    match p:
        (Some(a), Some(b)):
            return a + b
        (Some(a), None):
            return a
        (None, b):
            match b:
                Some(n):
                    return -n
                None:
                    return 0

fn shapes(s: Shape, name: Text) -> Text:
    match (s, name):
        (Dot, "d"):
            return "named dot"
        (Line(n), _):
            return f"line {n}"
        (_, other):
            return f"other {other}"

fn nested(p: Option[(Int, Text)]) -> Text:
    match p:
        Some((0, t)):
            return f"zero {t}"
        Some(pair):
            return f"{pair}"
        None:
            return "none"
"#;
    let out = text(
        definitions,
        r#"let d = "d"
let z = "z"
set out += f"{describe(0, 0)} {describe(0, 2)} {describe(3, 0)} {describe(1, 1)}\n"
set out += f"{flags(true, true)} {flags(true, false)} {flags(false, true)}\n"
set out += f"{options((Some(1), Some(2)))} {options((Some(1), None))} {options((None, Some(4)))} {options((None, None))}\n"
set out += f"{shapes(Dot, d)} {shapes(Dot, z)} {shapes(Line(3), d)}\n"
set out += f"{nested(Some((0, z)))} {nested(Some((1, z)))} {nested(None)}""#,
    );
    assert_eq!(
        out,
        "origin y=2 x=3 elsewhere\nboth first not first\n3 1 -4 0\nnamed dot other z line 3\nzero z (1, z) none"
    );
}

#[test]
fn tuple_errors_read_as_the_source_does() {
    let code = |body: &str| refused_in_main(body).0;
    let message = |body: &str| refused_in_main(body).1;
    assert_eq!(
        message("let a, b = 3"),
        "2 names take apart a tuple of 2 values, not Int"
    );
    assert_eq!(
        message("let a, b, c = (1, 2)"),
        "3 names take apart a tuple of 3 values, not (Int, Int)"
    );
    assert_eq!(
        message("let t = (1, 2)\nprint(t.0)"),
        "a tuple has no fields; take it apart with `let a, b = ...`"
    );
    assert_eq!(code("let t = (1, 2)\nprint(t.first)"), "E_FIELD_UNKNOWN");
    assert_eq!(code("let t = (1, 2)\nprint(t[0])"), "E_TYPE_INDEX");
    assert_eq!(code("print(())"), "E_SYNTAX");
    assert_eq!(code("print((1,))"), "E_SYNTAX");
    assert_eq!(code("(1, 2)"), "E_STMT_EXPR");
    let (_, top) = refused("let a, b = (1, 2)\n\nfn main() -> Unit:\n    print(a)\n");
    assert!(top.starts_with("a constant has one name"), "{top}");
    assert_eq!(code("let xs = [1]\nxs[0:1]"), "E_STMT_EXPR");
    assert_eq!(code("1 in [1]"), "E_STMT_EXPR");
    assert_eq!(
        message("var a = 1\nvar b = 2\na, b = (b, a)"),
        "to take a tuple apart write `let a, b = ...`"
    );
    assert_eq!(code("let p = enumerate([1])"), "E_ENUMERATE_CONTEXT");
    assert_eq!(
        code("for p in enumerate([1]):\n    print(p)"),
        "E_ENUMERATE_CONTEXT"
    );
    assert_eq!(
        message("for a, b in [1, 2]:\n    print(a)"),
        "2 names take apart a tuple of 2 values, not Int"
    );
    assert_eq!(
        code("for a, b, c in {\"a\": 1}:\n    print(a)"),
        "E_TYPE_ITERATION"
    );
    assert_eq!(code("let a, a = (1, 2)"), "E_NAME_DUPLICATE");
    assert_eq!(
        message("match (1, 2):\n    (1, b):\n        print(b)"),
        "match does not handle every value of this tuple; add a `_` arm for the others"
    );
    assert_eq!(
        code("match (1, 2):\n    _:\n        print(1)\n    (1, b):\n        print(b)"),
        "E_MATCH_DUPLICATE"
    );
    assert_eq!(
        message("match 3:\n    (1, b):\n        print(b)\n    _:\n        print(0)"),
        "the arms match a tuple of 2 values, but this value is Int"
    );
    let (_, wrong) = refused(
        "fn f() -> (Int, Text):\n    return (\"a\", 1)\n\nfn main() -> Unit:\n    print(1)\n",
    );
    assert!(!wrong.contains("Record("), "{wrong}");
    assert!(wrong.contains("(Int, Text)"), "{wrong}");
}

#[test]
fn an_assert_shows_tuples_with_text_quoted() {
    let (_, message) = fault("assert((1, \"a\") == (2, \"b\"))");
    assert!(
        message.contains("(1, \"a\")") && message.contains("(2, \"b\")"),
        "{message}"
    );
}

#[test]
fn a_function_named_enumerate_wins() {
    let definitions = "fn enumerate(xs: List[Int]) -> List[(Int, Int)]:\n    return [(xs[0], 9)]\n";
    let out = text(
        definitions,
        "for a, b in enumerate([5]):\n    set out += f\"{a} {b}\"",
    );
    assert_eq!(out, "5 9");
}

#[test]
fn sets_and_tuples_are_constants_and_defaults() {
    let definitions = r#"let PRIMES: Set[Int] = set_of([2, 3, 5])
let NONE_YET = set_new[Text]()
let PAIR = (1, "one")
let TABLE = [(1, PRIMES), (2, set_of([7]))]

fn f(p: (Int, Text) = (2, "two"), s: Set[Int] = set_of([9])) -> Text:
    return f"{p} {s}"
"#;
    let out = text(
        definitions,
        r#"var mine = PRIMES
set mine = set_add(mine, 11)
set out = f"{PRIMES} {mine} {NONE_YET} {PAIR} {TABLE} {f()}""#,
    );
    assert_eq!(
        out,
        "{2, 3, 5} {2, 3, 5, 11} {} (1, one) [(1, {2, 3, 5}), (2, {7})] (2, two) {9}"
    );
}
