//! ABI 1.1: host calls that pause the run and resume with the page's answer. These drive the
//! same request and resume paths the `execute_artifact_v1` / `resume_artifact_v1` exports use.
//! Module state is per thread, so each test has a module of its own.

use guion_compiler::compile;
use guion_model::{Artifact, BigInt, Value};
use guion_runtime::{HostFunctionError, HostPolicy, Runtime};
use guion_vm_wasm::*;
use serde_json::{json, Value as Json};

include!("common/golden_cases.rs");

const HOST_CALL: &str = include_str!("../../../docs/browser-wasm-abi/examples/host-call.gu");

fn gub(source: &str) -> Vec<u8> {
    compile("host.gu", source)
        .expect("program compiles")
        .to_bytes()
        .expect("artifact serializes")
}

fn request(entry: &str, arguments: Json, capabilities: &[&str]) -> Vec<u8> {
    json!({
        "abi": {"major": 1, "minor": 1},
        "entry": entry,
        "arguments": arguments,
        "capabilities": capabilities,
        "limits": {"steps": 5000, "outputBytes": 4096},
    })
    .to_string()
    .into_bytes()
}

fn execute(artifact: &[u8], request: &[u8]) -> (Json, u32) {
    let (response, status) = execute_artifact_request_with_status(artifact, request);
    (serde_json::from_slice(&response).unwrap(), status)
}

fn resume(answer: Json) -> (Json, u32) {
    let (response, status) = resume_artifact_request(answer.to_string().as_bytes());
    (serde_json::from_slice(&response).unwrap(), status)
}

fn int(value: &str) -> Json {
    json!({"type": "Int", "value": value})
}

fn text(value: &str) -> Json {
    json!({"type": "Text", "value": value})
}

fn assert_pending(response: &Json, id: u64, call: &str) {
    assert_eq!(
        response["abi"],
        json!({"major": 1, "minor": 1}),
        "{response}"
    );
    assert_eq!(response["pending"]["id"], id, "{response}");
    assert_eq!(response["pending"]["call"], call, "{response}");
    assert!(response.get("ok").is_none(), "{response}");
}

fn assert_failure(response: &Json, code: &str) {
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["code"], code, "{response}");
}

#[test]
fn the_module_reports_abi_1_1() {
    assert_eq!(guion_wasm_abi_version(), 0x0001_0001);
}

#[test]
fn abi_1_0_responses_are_byte_identical_to_the_module_before_1_1() {
    let golden: Vec<Json> = serde_json::from_str(include_str!("data/abi_1_0_golden.json")).unwrap();
    let cases = golden_cases();
    assert_eq!(golden.len(), cases.len());
    for (case, expected) in cases.iter().zip(&golden) {
        let (name, source, request) = case;
        assert_eq!(expected["name"], *name);
        let (response, _) = execute_artifact_request_with_status(&gub(source), request.as_bytes());
        let response = String::from_utf8(response).unwrap();
        if name.starts_with("version-") {
            // The only 1.0-era response that changed: the module now names both versions.
            let expected = expected["response"].as_str().unwrap();
            assert_eq!(
                response,
                expected.replace("implements 1.0", "implements 1.0 and 1.1"),
                "{name}"
            );
        } else {
            assert_eq!(response, expected["response"].as_str().unwrap(), "{name}");
        }
    }
}

#[test]
fn a_1_0_request_with_a_non_empty_list_is_still_unsupported() {
    let artifact = gub(HOST_CALL);
    let (response, status) = execute_artifact_request_with_status(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":["app:fetch_title"]}"#,
    );
    assert_eq!(status, 1);
    assert_eq!(
        String::from_utf8(response).unwrap(),
        r#"{"abi":{"major":1,"minor":0},"ok":false,"code":"E_CAPABILITY_UNSUPPORTED","message":"ABI 1.0 grants no host capabilities"}"#
    );
}

#[test]
fn a_1_0_request_to_a_host_call_program_is_denied_without_pausing() {
    let (response, status) = execute(
        &gub(HOST_CALL),
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
    );
    assert_eq!(status, 0);
    assert_eq!(response["abi"], json!({"major": 1, "minor": 0}));
    assert_failure(&response, "R_HOST_CALL_DENIED");
}

#[test]
fn a_1_1_request_without_host_calls_matches_1_0_apart_from_the_version() {
    let source = "fn greet(name: Text) -> Text:\n    print(\"hi\")\n    return \"Hello, \" + name\n\nfn main() -> Int:\n    return 7\n";
    let artifact = gub(source);
    for (entry, arguments) in [("greet", json!([text("Ada")])), ("main", json!([]))] {
        let limits = json!({"steps": 1000, "outputBytes": 1024});
        let ask = |minor: u32| {
            json!({"abi": {"major": 1, "minor": minor}, "entry": entry, "arguments": arguments,
                   "capabilities": [], "limits": limits})
            .to_string()
        };
        let (old, old_status) = execute_artifact_request_with_status(&artifact, ask(0).as_bytes());
        let (new, new_status) = execute_artifact_request_with_status(&artifact, ask(1).as_bytes());
        assert_eq!(old_status, new_status);
        let old = String::from_utf8(old).unwrap();
        let new = String::from_utf8(new).unwrap();
        assert_eq!(old.replace(r#""minor":0"#, r#""minor":1"#), new, "{entry}");
    }
}

#[test]
fn one_pause_and_resume() {
    let artifact = gub(
        "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn main() -> Int:\n    print(\"before\")\n    let a = ask(20)\n    print(\"after\")\n    return a + 2\n",
    );
    let (first, status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 2, "{first}");
    assert_pending(&first, 1, "app:ask");
    assert_eq!(first["pending"]["arguments"], json!([int("20")]));
    assert_eq!(first["pending"]["stdout"], "before\n");
    let paused_steps = first["pending"]["steps"].as_u64().unwrap();
    assert!(paused_steps > 0);

    let (last, status) = resume(json!({"id": 1, "result": int("5")}));
    assert_eq!(status, 0, "{last}");
    assert_eq!(last["abi"], json!({"major": 1, "minor": 1}));
    assert_eq!(last["ok"], true);
    assert_eq!(last["value"], int("7"));
    assert_eq!(last["stdout"], "before\nafter\n");
    assert!(last["steps"].as_u64().unwrap() > paused_steps);
}

#[test]
fn three_pauses_accumulate_output_and_steps() {
    let artifact = gub(
        "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn main() -> Int:\n    var total = 0\n    for i in range(0, 3):\n        set total = total + ask(i)\n        print(\"got\")\n    return total\n",
    );
    let (mut response, mut status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    let mut last_steps = 0;
    for id in 1..=3_u64 {
        assert_eq!(status, 2, "{response}");
        assert_pending(&response, id, "app:ask");
        assert_eq!(
            response["pending"]["arguments"],
            json!([int(&(id - 1).to_string())])
        );
        assert_eq!(
            response["pending"]["stdout"],
            "got\n".repeat(id as usize - 1)
        );
        let steps = response["pending"]["steps"].as_u64().unwrap();
        assert!(steps > last_steps);
        last_steps = steps;
        (response, status) = resume(json!({"id": id, "result": int(&(10 * id).to_string())}));
    }
    assert_eq!(status, 0, "{response}");
    assert_eq!(response["value"], int("60"));
    assert_eq!(response["stdout"], "got\ngot\ngot\n");
    assert!(response["steps"].as_u64().unwrap() > last_steps);
}

#[test]
fn the_example_program_runs_through_two_host_functions() {
    let artifact = gub(HOST_CALL);
    let caps = &["app:fetch_title", "app:save_note"];
    let (first, status) = execute(&artifact, &request("main", json!([]), caps));
    assert_eq!(status, 2);
    assert_pending(&first, 1, "app:fetch_title");
    assert_eq!(first["pending"]["arguments"], json!([int("7")]));
    let (second, status) = resume(json!({"id": 1, "result": text("Dune")}));
    assert_eq!(status, 2);
    assert_pending(&second, 2, "app:save_note");
    assert_eq!(second["pending"]["arguments"], json!([text("read Dune")]));
    let (last, status) = resume(json!({"id": 2, "result": {"type": "Bool", "value": true}}));
    assert_eq!(status, 0, "{last}");
    assert_eq!(last["value"], int("4"));
    assert_eq!(last["stdout"], "asking the page\ntitle: Dune\nsaved\n");
}

const ASK: &str =
    "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn main() -> Int:\n    return ask(1)\n";

fn waiting_on_ask() -> Vec<u8> {
    let artifact = gub(ASK);
    let (first, status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 2, "{first}");
    artifact
}

#[test]
fn resume_with_an_error_ends_the_run_with_the_hosts_message() {
    waiting_on_ask();
    let (response, status) = resume(json!({"id": 1, "error": {"message": "quota exceeded"}}));
    assert_eq!(status, 1);
    assert_failure(&response, "R_HOST_CALL_FAILED");
    assert_eq!(
        response["message"],
        "host function `app:ask` failed: quota exceeded"
    );
    assert!(response["steps"].as_u64().unwrap() > 0);
    // The run is over.
    assert_failure(
        &resume(json!({"id": 1, "result": int("1")})).0,
        "E_ABI_STATE",
    );
}

#[test]
fn resume_with_the_wrong_type_ends_the_run_and_clears_the_state() {
    waiting_on_ask();
    let (response, status) = resume(json!({"id": 1, "result": text("not a number")}));
    assert_eq!(status, 1);
    assert_failure(&response, "R_CALL_TYPE");
    assert!(response["message"].as_str().unwrap().contains("app:ask"));
    assert_failure(
        &resume(json!({"id": 1, "result": int("1")})).0,
        "E_ABI_STATE",
    );
    // A new run can start.
    let (_, status) = execute(&gub(ASK), &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 2);
}

#[test]
fn resume_with_a_value_the_wire_cannot_decode_ends_the_run() {
    waiting_on_ask();
    let (response, status) = resume(json!({"id": 1, "result": int("01")}));
    assert_eq!(status, 1);
    assert_failure(&response, "E_ABI_VALUE");
    assert_failure(
        &resume(json!({"id": 1, "result": int("1")})).0,
        "E_ABI_STATE",
    );
}

#[test]
fn a_wrong_id_is_a_state_error_and_the_run_keeps_waiting() {
    waiting_on_ask();
    let (response, status) = resume(json!({"id": 2, "result": int("1")}));
    assert_eq!(status, 1);
    assert_failure(&response, "E_ABI_STATE");
    let (last, status) = resume(json!({"id": 1, "result": int("41")}));
    assert_eq!(status, 0, "{last}");
    assert_eq!(last["value"], int("41"));
}

#[test]
fn resume_with_nothing_waiting_is_a_state_error() {
    let (response, status) = resume(json!({"id": 1, "result": int("1")}));
    assert_eq!(status, 1);
    assert_failure(&response, "E_ABI_STATE");
}

#[test]
fn malformed_resume_requests_are_refused_and_the_run_keeps_waiting() {
    waiting_on_ask();
    for bad in [
        json!({"id": 1}),
        json!({"id": 1, "result": int("1"), "error": {"message": "x"}}),
        json!({"id": 1, "result": int("1"), "extra": true}),
        json!({"id": 1, "error": {"message": "x", "code": 1}}),
        json!({"result": int("1")}),
        json!({"id": "1", "result": int("1")}),
    ] {
        let (response, status) = resume(bad.clone());
        assert_eq!(status, 1, "{bad}");
        assert_failure(&response, "E_ABI_REQUEST");
    }
    let (response, status) = resume_artifact_request(b"{not json");
    assert_eq!(status, 1);
    assert_failure(&serde_json::from_slice(&response).unwrap(), "E_ABI_REQUEST");
    let (last, status) = resume(json!({"id": 1, "result": int("3")}));
    assert_eq!((status, &last["value"]), (0, &int("3")));
}

#[test]
fn execute_while_waiting_is_refused_and_the_waiting_run_is_kept() {
    let artifact = waiting_on_ask();
    let (response, status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 1);
    assert_failure(&response, "E_ABI_STATE");
    let (response, _) = execute(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
    );
    assert_failure(&response, "E_ABI_STATE");
    let (last, status) = resume(json!({"id": 1, "result": int("9")}));
    assert_eq!((status, &last["value"]), (0, &int("9")));
}

#[test]
fn cancel_drops_the_run_and_a_new_run_can_start() {
    let artifact = waiting_on_ask();
    cancel_waiting_run();
    assert_failure(
        &resume(json!({"id": 1, "result": int("1")})).0,
        "E_ABI_STATE",
    );
    cancel_waiting_run(); // safe with nothing waiting
    let (first, status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 2);
    // The id starts again for a new run.
    assert_pending(&first, 1, "app:ask");
}

#[test]
fn an_ungranted_call_is_denied_naming_the_function() {
    let artifact = gub(ASK);
    for capabilities in [&[][..], &["app:other"][..]] {
        let (response, status) = execute(&artifact, &request("main", json!([]), capabilities));
        assert_eq!(status, 1);
        assert_failure(&response, "R_HOST_CALL_DENIED");
        let message = response["message"].as_str().unwrap();
        assert!(message.contains("`app:ask`"), "{message}");
        assert!(message.contains("capabilities"), "{message}");
    }
}

#[test]
fn a_pending_call_inside_a_map_list_callback_is_nested() {
    let artifact = gub(
        "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn each(x: Int) -> Int:\n    return ask(x)\n\nfn main() -> Int:\n    let doubled = map_list([1, 2], each)\n    return len(doubled)\n",
    );
    let (response, status) = execute(&artifact, &request("main", json!([]), &["app:ask"]));
    assert_eq!(status, 1, "{response}");
    assert_failure(&response, "R_HOST_CALL_NESTED");
}

#[test]
fn capability_lists_are_validated() {
    let artifact = gub(ASK);
    let long = format!("app:{}", "a".repeat(125));
    let many: Vec<String> = (0..65).map(|n| format!("app:f{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let at_limit: Vec<String> = (0..64).map(|n| format!("app:f{n}")).collect();
    let at_limit: Vec<&str> = at_limit.iter().map(String::as_str).collect();
    let cases: Vec<(&str, Vec<&str>, bool)> = vec![
        ("duplicate", vec!["app:ask", "app:ask"], false),
        ("no colon", vec!["ask"], false),
        ("empty function", vec!["app:"], false),
        ("uppercase", vec!["App:ask"], false),
        ("empty", vec![""], false),
        ("too long", vec![&long], false),
        ("65 names", many, false),
        ("64 names", at_limit, true),
        ("dotted namespace", vec!["app.store:load_count"], true),
        ("128 bytes", vec![&long[..128]], true),
    ];
    for (name, capabilities, valid) in cases {
        let (response, status) = execute(&artifact, &request("main", json!([]), &capabilities));
        if valid {
            // It validated: the program ran as far as its call (granted only if listed).
            assert_ne!(response["code"], "E_ABI_REQUEST", "{name}: {response}");
            cancel_waiting_run();
        } else {
            assert_eq!(status, 1, "{name}");
            assert_failure(&response, "E_ABI_REQUEST");
        }
    }
}

#[test]
fn other_versions_are_still_refused() {
    let (response, status) = execute(
        &gub(ASK),
        br#"{"abi":{"major":1,"minor":2},"entry":"main","arguments":[],"capabilities":[]}"#,
    );
    assert_eq!(status, 1);
    assert_failure(&response, "E_ABI_VERSION");
}

#[test]
fn the_step_ceiling_covers_the_whole_run() {
    let artifact = gub(
        "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn main() -> Int:\n    var total = 0\n    for i in range(0, 1000):\n        set total = total + ask(i)\n    return total\n",
    );
    let body = json!({"abi": {"major": 1, "minor": 1}, "entry": "main", "arguments": [],
        "capabilities": ["app:ask"], "limits": {"steps": 100}});
    let (mut response, mut status) = execute(&artifact, body.to_string().as_bytes());
    let mut pauses = 0_u64;
    while status == 2 {
        pauses += 1;
        (response, status) = resume(json!({"id": pauses, "result": int("1")}));
    }
    assert_failure(&response, "R_STEP_LIMIT");
    assert!(pauses > 1 && pauses < 100, "{pauses} pauses");
}

#[test]
fn the_output_ceiling_covers_the_whole_run() {
    let artifact = gub(
        "extern host \"app:ask\" fn ask(x: Int) -> Int\n\nfn main() -> Int:\n    var total = 0\n    for i in range(0, 20):\n        print(\"0123456789\")\n        set total = total + ask(i)\n    return total\n",
    );
    let body = json!({"abi": {"major": 1, "minor": 1}, "entry": "main", "arguments": [],
        "capabilities": ["app:ask"], "limits": {"steps": 5000, "outputBytes": 100}});
    let (mut response, mut status) = execute(&artifact, body.to_string().as_bytes());
    let mut id = 0;
    while status == 2 {
        id += 1;
        (response, status) = resume(json!({"id": id, "result": int("1")}));
    }
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["code"], "R_OUTPUT_LIMIT");
    assert!((8..12).contains(&id), "ended after {id} pauses");
}

/// One host function per wire type: the page gets the argument and answers with the same value.
const TYPES: &str = "\
record Point:
    x: Int
    label: Text

extern host \"t:int\" fn t_int(v: Int) -> Int
extern host \"t:float\" fn t_float(v: Float64) -> Float64
extern host \"t:bool\" fn t_bool(v: Bool) -> Bool
extern host \"t:text\" fn t_text(v: Text) -> Text
extern host \"t:bytes\" fn t_bytes(v: Bytes) -> Bytes
extern host \"t:unit\" fn t_unit(v: Unit) -> Unit
extern host \"t:list\" fn t_list(v: List[Int]) -> List[Int]
extern host \"t:map\" fn t_map(v: Map[Text, Int]) -> Map[Text, Int]
extern host \"t:record\" fn t_record(v: Point) -> Point
extern host \"t:option\" fn t_option(v: Option[Int]) -> Option[Int]
extern host \"t:result\" fn t_result(v: Result[Int, Text]) -> Result[Int, Text]
extern host \"t:json\" fn t_json(v: Json) -> Json

fn via_int(v: Int) -> Int:
    return t_int(v)

fn via_float(v: Float64) -> Float64:
    return t_float(v)

fn via_bool(v: Bool) -> Bool:
    return t_bool(v)

fn via_text(v: Text) -> Text:
    return t_text(v)

fn via_bytes(v: Bytes) -> Bytes:
    return t_bytes(v)

fn via_unit(v: Unit) -> Unit:
    return t_unit(v)

fn via_list(v: List[Int]) -> List[Int]:
    return t_list(v)

fn via_map(v: Map[Text, Int]) -> Map[Text, Int]:
    return t_map(v)

fn via_record(v: Point) -> Point:
    return t_record(v)

fn via_option(v: Option[Int]) -> Option[Int]:
    return t_option(v)

fn via_result(v: Result[Int, Text]) -> Result[Int, Text]:
    return t_result(v)

fn via_json(v: Json) -> Json:
    return t_json(v)

fn main() -> Int:
    return 0
";

#[test]
fn every_wire_type_crosses_in_both_directions() {
    let artifact = gub(TYPES);
    let samples = [
        (
            "int",
            json!({"type": "Int", "value": "123456789012345678901234567890"}),
        ),
        (
            "float",
            json!({"type": "Float64", "value": "c05edfffffffffff"}),
        ),
        ("bool", json!({"type": "Bool", "value": true})),
        ("text", text("héllo 🌱")),
        ("bytes", json!({"type": "Bytes", "value": "AAF//w=="})),
        ("unit", json!({"type": "Unit"})),
        (
            "list",
            json!({"type": "List", "value": [int("1"), int("2")]}),
        ),
        (
            "map",
            json!({"type": "Map", "value": [{"key": "a", "value": int("1")}, {"key": "b", "value": int("2")}]}),
        ),
        (
            "record",
            json!({"type": "Record", "value": {"name": "Point", "fields": [
                {"name": "x", "value": int("3")}, {"name": "label", "value": text("p")}]}}),
        ),
        ("option", json!({"type": "OptionNone"})),
        ("option", json!({"type": "OptionSome", "value": int("5")})),
        ("result", json!({"type": "ResultOk", "value": int("5")})),
        ("result", json!({"type": "ResultErr", "value": text("no")})),
        (
            "json",
            json!({"type": "Json", "value": {"n": 12345678901234567890_u64, "ok": [true, null]}}),
        ),
    ];
    for (name, sample) in samples {
        let capability = format!("t:{name}");
        let (pending, status) = execute(
            &artifact,
            &request(&format!("via_{name}"), json!([sample]), &[&capability]),
        );
        assert_eq!(status, 2, "{name}: {pending}");
        assert_pending(&pending, 1, &capability);
        assert_eq!(pending["pending"]["arguments"], json!([sample]), "{name}");
        let (last, status) = resume(json!({"id": 1, "result": sample}));
        assert_eq!(status, 0, "{name}: {last}");
        assert_eq!(last["value"], sample, "{name}");
    }
}

#[test]
fn the_pause_response_respects_the_response_ceiling() {
    let artifact = gub(
        "extern host \"t:text\" fn t_text(v: Text) -> Text\n\nfn big(v: Text) -> Text:\n    return t_text(v)\n\nfn main() -> Int:\n    return 0\n",
    );
    let value = "x".repeat(60_000);
    let body = json!({"abi": {"major": 1, "minor": 1}, "entry": "big", "arguments": [text(&value)],
        "capabilities": ["t:text"], "limits": {"steps": 1000}});
    let (response, status) = execute(&artifact, body.to_string().as_bytes());
    assert_eq!(status, 2, "{response}");
    assert_eq!(
        response["pending"]["arguments"][0]["value"]
            .as_str()
            .unwrap()
            .len(),
        60_000
    );
    let (last, status) = resume(json!({"id": 1, "result": text(&value)}));
    assert_eq!(status, 0);
    assert_eq!(last["value"]["value"].as_str().unwrap().len(), 60_000);
}

/// The browser, answering each call after a pause, and the native runtime, answering with
/// synchronous closures, agree on the value and the output.
#[test]
fn paused_and_native_synchronous_runs_agree() {
    let program = "extern host \"app:double\" fn double(x: Int) -> Int\nextern host \"app:shout\" fn shout(s: Text) -> Text\n\nfn main() -> Int:\n    var total = 0\n    for i in range(1, 4):\n        let d = double(i)\n        print(shout(\"n\"))\n        set total = total + d\n    return total\n";
    let artifact_bytes = gub(program);

    let mut runtime = Runtime::new()
        .load(
            Artifact::from_bytes(&artifact_bytes).unwrap(),
            HostPolicy::default().with_host_functions(["app:double", "app:shout"]),
        )
        .unwrap();
    runtime
        .register_host_function("app:double", |args| match &args[0] {
            Value::Int(n) => Ok(Value::Int(BigInt::from_i64(n.to_i64().unwrap() * 2))),
            _ => Err(HostFunctionError::new("not an Int")),
        })
        .unwrap();
    runtime
        .register_host_function("app:shout", |args| match &args[0] {
            Value::Text(t) => Ok(Value::Text(format!("{t}!").into())),
            _ => Err(HostFunctionError::new("not Text")),
        })
        .unwrap();
    let native_value = runtime.invoke("main", vec![]).unwrap();
    let native_output = runtime.take_output();
    let native_steps = runtime.steps_used();

    let (mut response, mut status) = execute(
        &artifact_bytes,
        &request("main", json!([]), &["app:double", "app:shout"]),
    );
    let mut id = 0;
    while status == 2 {
        id += 1;
        let arguments = &response["pending"]["arguments"];
        let answer = match response["pending"]["call"].as_str().unwrap() {
            "app:double" => {
                let n: i64 = arguments[0]["value"].as_str().unwrap().parse().unwrap();
                int(&(n * 2).to_string())
            }
            _ => text(&format!("{}!", arguments[0]["value"].as_str().unwrap())),
        };
        (response, status) = resume(json!({"id": id, "result": answer}));
    }
    assert_eq!(status, 0, "{response}");
    assert_eq!(id, 6);
    assert_eq!(
        native_value.to_string(),
        response["value"]["value"].as_str().unwrap()
    );
    assert_eq!(native_output, response["stdout"].as_str().unwrap());
    assert_eq!(
        native_steps,
        response["steps"].as_u64().unwrap(),
        "step count, native (synchronous) against browser (paused): {response}"
    );
}

/// The same comparison with the native backend off: the bytecode VM on both sides.
#[test]
fn paused_and_vm_only_synchronous_runs_agree_on_steps() {
    let program = "extern host \"app:double\" fn double(x: Int) -> Int\n\nfn main() -> Int:\n    var total = 0\n    for i in range(1, 4):\n        set total = total + double(i)\n    return total\n";
    let artifact_bytes = gub(program);
    let mut runtime = Runtime::vm_only()
        .load(
            Artifact::from_bytes(&artifact_bytes).unwrap(),
            HostPolicy::default().with_host_function("app:double"),
        )
        .unwrap();
    runtime
        .register_host_function("app:double", |args| match &args[0] {
            Value::Int(n) => Ok(Value::Int(BigInt::from_i64(n.to_i64().unwrap() * 2))),
            _ => Err(HostFunctionError::new("not an Int")),
        })
        .unwrap();
    runtime.invoke("main", vec![]).unwrap();
    let (mut response, mut status) = execute(
        &artifact_bytes,
        &request("main", json!([]), &["app:double"]),
    );
    let mut id = 0;
    while status == 2 {
        id += 1;
        let n: i64 = response["pending"]["arguments"][0]["value"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        (response, status) = resume(json!({"id": id, "result": int(&(n * 2).to_string())}));
    }
    assert_eq!(status, 0, "{response}");
    assert_eq!(runtime.steps_used(), response["steps"].as_u64().unwrap());
}
