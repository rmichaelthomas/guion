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
