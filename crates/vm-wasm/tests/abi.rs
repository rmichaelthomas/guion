//! Native checks of the adapter logic using real `.gub` bytes. The u32-pointer ABI is only
//! meaningful on wasm32 and is exercised against the built module instead.

use guion_compiler::compile;
use guion_vm_wasm::*;

fn gub(source: &str) -> Vec<u8> {
    compile("fixture.gu", source)
        .expect("fixture compiles")
        .to_bytes()
        .expect("artifact serializes")
}

const HELLO: &str = include_str!("../../vm-core/tests/fixtures/hello.gu");

#[test]
fn reports_the_typed_v1_abi_version() {
    assert_eq!(guion_wasm_abi_version(), 0x0001_0001);
}

#[test]
fn v1_accepts_typed_arguments_and_returns_a_typed_non_integer_value() {
    let artifact = gub("fn greet(name: Text) -> Text:\n    return \"Hello, \" + name\n\nfn main() -> Int:\n    return 0\n");
    let response = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"greet","arguments":[{"type":"Text","value":"Ada"}],"capabilities":[],"limits":{"steps":1000,"outputBytes":1024}}"#,
    );
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["abi"]["major"], 1);
    assert_eq!(response["ok"], true);
    assert_eq!(response["value"]["type"], "Text");
    assert_eq!(response["value"]["value"], "Hello, Ada");
    assert!(response["steps"].as_u64().unwrap() > 0);
}

#[test]
fn v1_preserves_arbitrary_precision_integer_arguments_and_results() {
    let artifact =
        gub("fn echo(value: Int) -> Int:\n    return value\n\nfn main() -> Int:\n    return 0\n");
    let response = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"echo","arguments":[{"type":"Int","value":"1234567890123456789012345678901234567890"}],"capabilities":[]}"#,
    );
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["value"]["type"], "Int");
    assert_eq!(
        response["value"]["value"],
        "1234567890123456789012345678901234567890"
    );
}

#[test]
fn v1_fails_closed_for_capabilities_and_returns_stable_errors() {
    let artifact = gub("fn main() -> Int:\n    return 0\n");
    let response = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":["document.read"]}"#,
    );
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(response["code"], "E_CAPABILITY_UNSUPPORTED");

    let malformed = execute_artifact_request(&artifact, b"{not json");
    let malformed: guion_json::Value = guion_json::from_slice(&malformed).unwrap();
    assert_eq!(malformed["ok"], false);
    assert_eq!(malformed["code"], "E_ABI_REQUEST");

    let mut invalid_utf8 = br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"extra":"x"}"#.to_vec();
    *invalid_utf8.last_mut().unwrap() = 0xff;
    let invalid_utf8 = execute_artifact_request(&artifact, &invalid_utf8);
    let invalid_utf8: guion_json::Value = guion_json::from_slice(&invalid_utf8).unwrap();
    assert_eq!(invalid_utf8["ok"], false);
    assert_eq!(invalid_utf8["code"], "E_ABI_REQUEST");
}

#[test]
fn v1_rejects_noncanonical_values_and_excessive_limits() {
    let artifact =
        gub("fn echo(value: Int) -> Int:\n    return value\n\nfn main() -> Int:\n    return 0\n");
    let noncanonical = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"echo","arguments":[{"type":"Int","value":"01"}],"capabilities":[]}"#,
    );
    let noncanonical: guion_json::Value = guion_json::from_slice(&noncanonical).unwrap();
    assert_eq!(noncanonical["ok"], false);
    assert_eq!(noncanonical["code"], "E_ABI_VALUE");

    let too_many_steps = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"echo","arguments":[{"type":"Int","value":"1"}],"capabilities":[],"limits":{"steps":10001}}"#,
    );
    let too_many_steps: guion_json::Value = guion_json::from_slice(&too_many_steps).unwrap();
    assert_eq!(too_many_steps["ok"], false);
    assert_eq!(too_many_steps["code"], "E_ABI_LIMIT");
}

#[test]
fn v1_reports_typed_argument_mismatch_without_coercion() {
    let artifact =
        gub("fn echo(value: Text) -> Text:\n    return value\n\nfn main() -> Int:\n    return 0\n");
    let response = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"echo","arguments":[{"type":"Int","value":"7"}],"capabilities":[]}"#,
    );
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(response["code"], "R_CALL_TYPE");
}

#[test]
fn v1_enforces_the_caller_output_budget_and_strict_request_fields() {
    let artifact = gub("fn main() -> Int:\n    print(\"hello\")\n    return 0\n");
    let output_limited = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"limits":{"outputBytes":1}}"#,
    );
    let output_limited: guion_json::Value = guion_json::from_slice(&output_limited).unwrap();
    assert_eq!(output_limited["ok"], false);
    assert_eq!(output_limited["code"], "R_OUTPUT_LIMIT");

    let unknown_field = execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"dom":true}"#,
    );
    let unknown_field: guion_json::Value = guion_json::from_slice(&unknown_field).unwrap();
    assert_eq!(unknown_field["ok"], false);
    assert_eq!(unknown_field["code"], "E_ABI_REQUEST");
}

#[test]
fn v1_rejects_overdeep_values_before_vm_invocation() {
    let artifact = gub(
        "fn echo(value: Option[Option[Unit]]) -> Option[Option[Unit]]:\n    return value\n\nfn main() -> Int:\n    return 0\n",
    );
    let mut nested = r#"{"type":"Unit"}"#.to_owned();
    for _ in 0..=MAX_WIRE_DEPTH {
        nested = format!(r#"{{"type":"OptionSome","value":{nested}}}"#);
    }
    let request = format!(
        r#"{{"abi":{{"major":1,"minor":0}},"entry":"echo","arguments":[{nested}],"capabilities":[]}}"#
    );
    let response = execute_artifact_request(&artifact, request.as_bytes());
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(response["code"], "E_ABI_LIMIT");
}

#[test]
fn hello_runs_through_the_shared_vm() {
    let result = run_artifact(&gub(HELLO), 32).expect("hello runs");
    assert_eq!(result.output, "Hello, Guion!\n");
    assert_eq!(result.return_value, 0);
    assert!(result.steps > 0 && result.steps <= 32);
}

#[test]
fn browser_vm_reports_unsupported() {
    // Standard input is a host operation the browser VM does not have: both reads are refused
    // with the portable code, never skipped.
    for (source, op) in [
        (
            "fn main() -> Int:\n    let line = native_stdin_read_line()\n    return 0\n",
            "StdinReadLine",
        ),
        (
            "fn main() -> Int:\n    let rest = native_stdin_read_all()\n    return 0\n",
            "StdinReadAll",
        ),
    ] {
        let error = run_artifact(&gub(source), 100).unwrap_err();
        assert!(
            error.contains("R_HOST_UNSUPPORTED") && error.contains(op),
            "{error}"
        );
    }
}

#[test]
fn failures_report_clear_errors() {
    let spin = gub(
        "fn main() -> Int:\n    var i = 0\n    while true:\n        set i = i + 1\n    return i\n",
    );
    assert!(run_artifact(&spin, 32)
        .unwrap_err()
        .contains("R_STEP_LIMIT"));

    let host = gub("fn main() -> Int:\n    let content = read_text(\"x\")\n    return 0\n");
    let error = run_artifact(&host, 100).unwrap_err();
    assert!(
        error.contains("R_HOST_UNSUPPORTED") && error.contains("ReadText"),
        "{error}"
    );

    // File writers are native-only: the browser has no files to write.
    let writer = gub("fn main() -> Int:\n    let writer = file_open_writer(\"x\")\n    return 0\n");
    let error = run_artifact(&writer, 100).unwrap_err();
    assert!(
        error.contains("R_HOST_UNSUPPORTED") && error.contains("FileOpenWriter"),
        "{error}"
    );

    assert!(run_artifact(b"not an artifact", 32).is_err());
    assert!(run_artifact(&gub(HELLO), MAX_BROWSER_STEPS + 1).is_err());
    assert!(run_artifact(&vec![0; MAX_ARTIFACT_BYTES + 1], 32).is_err());
}

fn busy_loop(iterations: u32) -> Vec<u8> {
    gub(&format!(
        "fn count() -> Int:\n    var i = 0\n    while i < {iterations}:\n        set i = i + 1\n    return i\n\nfn main() -> Int:\n    return 0\n"
    ))
}

fn run_count(artifact: &[u8], limits: &str) -> guion_json::Value {
    let request = format!(
        r#"{{"abi":{{"major":1,"minor":0}},"entry":"count","arguments":[],"capabilities":[],"limits":{limits}}}"#
    );
    guion_json::from_slice(&execute_artifact_request(artifact, request.as_bytes())).unwrap()
}

#[test]
fn v1_default_step_ceiling_is_unchanged_without_the_explicit_option() {
    assert_eq!(MAX_BROWSER_STEPS, 10_000);
    let artifact = busy_loop(10_000);
    // The program needs more than 10,000 steps: the default budget stops it.
    let stopped = run_count(&artifact, r#"{"steps":10000}"#);
    assert_eq!(stopped["code"], "R_STEP_LIMIT");
    // Asking for more steps without the option is refused, and `false` is the same as absent.
    for limits in [
        r#"{"steps":20000}"#,
        r#"{"steps":20000,"allowRaisedSteps":false}"#,
    ] {
        let refused = run_count(&artifact, limits);
        assert_eq!(refused["ok"], false, "{limits}");
        assert_eq!(refused["code"], "E_ABI_LIMIT", "{limits}");
    }
}

#[test]
fn v1_allow_raised_steps_lifts_the_ceiling_to_the_stated_maximum_only() {
    let artifact = busy_loop(10_000);
    let finished = run_count(&artifact, r#"{"steps":100000,"allowRaisedSteps":true}"#);
    assert_eq!(finished["ok"], true, "{finished}");
    assert_eq!(finished["value"]["value"], "10000");
    assert!(finished["steps"].as_u64().unwrap() > u64::from(MAX_BROWSER_STEPS));

    // A raised budget is still a budget: a program that needs more is stopped.
    let still_bounded = run_count(&artifact, r#"{"steps":20000,"allowRaisedSteps":true}"#);
    assert_eq!(still_bounded["code"], "R_STEP_LIMIT");

    // The hard ceiling holds even with the option.
    let top = format!(
        r#"{{"steps":{},"allowRaisedSteps":true}}"#,
        MAX_RAISED_BROWSER_STEPS
    );
    assert_ne!(run_count(&artifact, &top)["code"], "E_ABI_LIMIT");
    let over = format!(
        r#"{{"steps":{},"allowRaisedSteps":true}}"#,
        MAX_RAISED_BROWSER_STEPS + 1
    );
    assert_eq!(run_count(&artifact, &over)["code"], "E_ABI_LIMIT");
    // The option does not lift the output ceiling.
    let output = run_count(
        &artifact,
        r#"{"outputBytes":65537,"allowRaisedSteps":true}"#,
    );
    assert_eq!(output["code"], "E_ABI_LIMIT");
}

// `limits.allowRaisedSizes`: the default size ceilings, what the option lifts, the hard
// ceilings it stops at, and what it leaves alone.

const SIZES: &str = "fn echo(t: Text) -> Text:\n    return t\n\nfn count(xs: List[Int]) -> Int:\n    return len(xs)\n\nfn total(xs: List[Text]) -> Int:\n    var n = 0\n    for x in xs:\n        set n = n + len(x)\n    return n\n\nfn five(t: Text) -> List[Text]:\n    return [t, t, t, t, t]\n\nfn long(t: Text) -> Int:\n    var i = 0\n    while i < 10000:\n        set i = i + 1\n    return len(t) + i\n\nfn main() -> Int:\n    return 0\n";

fn sized_request(entry: &str, arguments: guion_json::Value, limits: &str) -> String {
    let limits = if limits.is_empty() {
        String::new()
    } else {
        format!(r#","limits":{limits}"#)
    };
    format!(
        r#"{{"abi":{{"major":1,"minor":0}},"entry":"{entry}","arguments":{arguments},"capabilities":[]{limits}}}"#
    )
}

fn run_sized(artifact: &[u8], request: &str) -> guion_json::Value {
    guion_json::from_slice(&execute_artifact_request(artifact, request.as_bytes())).unwrap()
}

fn text_arg(bytes: usize) -> guion_json::Value {
    guion_json::json!([{"type": "Text", "value": "a".repeat(bytes)}])
}

fn int_list_arg(items: usize) -> guion_json::Value {
    let values: Vec<_> = (0..items)
        .map(|_| guion_json::json!({"type": "Int", "value": "1"}))
        .collect();
    guion_json::json!([{"type": "List", "value": values}])
}

fn text_list_arg(items: usize, bytes: usize) -> guion_json::Value {
    let values: Vec<_> = (0..items)
        .map(|_| guion_json::json!({"type": "Text", "value": "b".repeat(bytes)}))
        .collect();
    guion_json::json!([{"type": "List", "value": values}])
}

/// The four inputs that sit just past a default ceiling, with the value each run returns.
fn past_the_defaults() -> Vec<(&'static str, &'static str, guion_json::Value)> {
    vec![
        // One Text of 65,537 bytes: one over the 64 KiB value ceiling.
        (
            "text over 64 KiB",
            "echo",
            text_arg(MAX_WIRE_VALUE_BYTES + 1),
        ),
        // A List of 4,097 items: one over the collection ceiling.
        (
            "list of 4,097",
            "count",
            int_list_arg(MAX_WIRE_COLLECTION_ITEMS + 1),
        ),
        // Five 60,000-byte Texts: every value fits, the request is over 256 KiB.
        ("request over 256 KiB", "total", text_list_arg(5, 60_000)),
        // A 60,000-byte Text returned five times: the response is over 256 KiB.
        ("response over 256 KiB", "five", text_arg(60_000)),
    ]
}

#[test]
fn v1_default_size_ceilings_are_unchanged_constants() {
    assert_eq!(MAX_REQUEST_BYTES, 256 * 1024);
    assert_eq!(MAX_RESPONSE_BYTES, 256 * 1024);
    assert_eq!(MAX_WIRE_NODES, 4_096);
    assert_eq!(MAX_WIRE_COLLECTION_ITEMS, 4_096);
    assert_eq!(MAX_WIRE_VALUE_BYTES, 64 * 1024);
    assert_eq!(MAX_BROWSER_ALLOCATION_BYTES, 16 * 1024 * 1024);
}

#[test]
fn v1_size_ceilings_hold_without_the_explicit_option() {
    let artifact = gub(SIZES);
    for (case, entry, arguments) in past_the_defaults() {
        for limits in ["", r#"{"allowRaisedSizes":false}"#] {
            let request = sized_request(entry, arguments.clone(), limits);
            let refused = run_sized(&artifact, &request);
            assert_eq!(refused["ok"], false, "{case} {limits}");
            assert_eq!(refused["code"], "E_ABI_LIMIT", "{case} {limits}");
        }
    }
    // The request refusal is the same message as before the option existed.
    let (_, entry, arguments) = &past_the_defaults()[2];
    let request = sized_request(entry, arguments.clone(), "");
    assert!(request.len() > MAX_REQUEST_BYTES);
    assert_eq!(
        run_sized(&artifact, &request)["message"],
        "request exceeds the 262144-byte browser ABI limit"
    );
}

#[test]
fn v1_allow_raised_sizes_admits_each_past_the_default_input() {
    let artifact = gub(SIZES);
    let raised = r#"{"allowRaisedSizes":true}"#;
    for (case, entry, arguments) in past_the_defaults() {
        let request = sized_request(entry, arguments.clone(), raised);
        let response = run_sized(&artifact, &request);
        assert_eq!(response["ok"], true, "{case}: {response}");
        match case {
            "text over 64 KiB" => {
                assert_eq!(response["value"], arguments[0], "{case}");
            }
            "list of 4,097" => assert_eq!(response["value"]["value"], "4097"),
            "request over 256 KiB" => {
                assert!(request.len() > MAX_REQUEST_BYTES);
                assert_eq!(response["value"]["value"], "300000");
            }
            "response over 256 KiB" => {
                let response_bytes = execute_artifact_request(&artifact, request.as_bytes());
                assert!(response_bytes.len() > MAX_RESPONSE_BYTES);
                let items = response["value"]["value"].as_array().unwrap();
                assert_eq!(items.len(), 5);
                for item in items {
                    assert_eq!(item, &arguments[0]);
                }
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn v1_allow_raised_sizes_reaches_exactly_the_hard_ceilings() {
    let artifact = gub(SIZES);
    let raised = r#"{"allowRaisedSizes":true}"#;
    // At the ceilings: a 1,000,000-byte Text and a 100,000-item List both run.
    let at_text = run_sized(
        &artifact,
        &sized_request("echo", text_arg(MAX_RAISED_WIRE_VALUE_BYTES), raised),
    );
    assert_eq!(at_text["ok"], true, "{}", at_text["code"]);
    assert_eq!(
        at_text["value"]["value"].as_str().unwrap().len(),
        MAX_RAISED_WIRE_VALUE_BYTES
    );
    let at_list = run_sized(
        &artifact,
        &sized_request(
            "count",
            int_list_arg(MAX_RAISED_WIRE_COLLECTION_ITEMS),
            raised,
        ),
    );
    assert_eq!(at_list["ok"], true, "{}", at_list["code"]);
    assert_eq!(at_list["value"]["value"], "100000");
}

#[test]
fn v1_allow_raised_sizes_hard_ceilings_hold_and_name_the_refusing_layer() {
    let artifact = gub(SIZES);
    let raised = r#"{"allowRaisedSizes":true}"#;
    // Refused by the wire value check (`string value is too large`), before the VM sees it.
    let text = run_sized(
        &artifact,
        &sized_request("echo", text_arg(MAX_RAISED_WIRE_VALUE_BYTES + 1), raised),
    );
    assert_eq!(text["code"], "E_ABI_LIMIT");
    assert_eq!(text["message"], "string value is too large");
    // Refused by the wire collection check, before the VM sees it.
    let list = run_sized(
        &artifact,
        &sized_request(
            "count",
            int_list_arg(MAX_RAISED_WIRE_COLLECTION_ITEMS + 1),
            raised,
        ),
    );
    assert_eq!(list["code"], "E_ABI_LIMIT");
    assert_eq!(list["message"], "list contains too many values");
    // Refused on length alone, before the request is parsed.
    let mut request = sized_request("echo", text_arg(1), raised).into_bytes();
    request.resize(MAX_RAISED_REQUEST_BYTES + 1, b' ');
    let over: guion_json::Value =
        guion_json::from_slice(&execute_artifact_request(&artifact, &request)).unwrap();
    assert_eq!(over["code"], "E_ABI_LIMIT");
    assert_eq!(
        over["message"],
        "request exceeds the 8388608-byte browser ABI limit"
    );
}

#[test]
fn v1_allow_raised_sizes_lifts_no_other_ceiling() {
    let artifact = busy_loop(10);
    // Steps, output: still refused.
    let steps = run_count(&artifact, r#"{"steps":20000,"allowRaisedSizes":true}"#);
    assert_eq!(steps["code"], "E_ABI_LIMIT");
    let output = run_count(
        &artifact,
        r#"{"outputBytes":65537,"allowRaisedSizes":true}"#,
    );
    assert_eq!(output["code"], "E_ABI_LIMIT");
    // Depth: a value nested 65 deep is refused. `OptionSome` adds one JSON level per wire
    // level, so the request parses and the wire depth check is what refuses it.
    let mut nested = guion_json::json!({"type": "Unit"});
    for _ in 0..=MAX_WIRE_DEPTH {
        nested = guion_json::json!({"type": "OptionSome", "value": nested});
    }
    let sizes = gub(SIZES);
    let deep = run_sized(
        &sizes,
        &sized_request(
            "count",
            guion_json::json!([nested]),
            r#"{"allowRaisedSizes":true}"#,
        ),
    );
    assert_eq!(deep["code"], "E_ABI_LIMIT");
    assert_eq!(
        deep["message"],
        "value nesting exceeds the browser ABI limit"
    );
    // Capabilities: still none.
    let capability = run_sized(
        &sizes,
        r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":["document"],"limits":{"allowRaisedSizes":true}}"#,
    );
    assert_eq!(capability["code"], "E_CAPABILITY_UNSUPPORTED");
    // And `allowRaisedSteps` lifts no size ceiling.
    let text = run_sized(
        &sizes,
        &sized_request(
            "echo",
            text_arg(MAX_WIRE_VALUE_BYTES + 1),
            r#"{"allowRaisedSteps":true}"#,
        ),
    );
    assert_eq!(text["code"], "E_ABI_LIMIT");
}

#[test]
fn v1_allow_raised_sizes_and_steps_compose() {
    let artifact = gub(SIZES);
    let arguments = text_arg(500_000);
    let alone = run_sized(
        &artifact,
        &sized_request("long", arguments.clone(), r#"{"allowRaisedSizes":true}"#),
    );
    assert_eq!(alone["code"], "R_STEP_LIMIT", "{}", alone["message"]);
    let both = run_sized(
        &artifact,
        &sized_request(
            "long",
            arguments,
            r#"{"steps":100000,"allowRaisedSteps":true,"allowRaisedSizes":true}"#,
        ),
    );
    assert_eq!(both["ok"], true, "{}", both["message"]);
    assert_eq!(both["value"]["value"], "510000");
    assert!(both["steps"].as_u64().unwrap() > u64::from(MAX_BROWSER_STEPS));
}

#[test]
fn v1_an_unknown_limits_field_is_still_a_request_error() {
    let artifact = gub(SIZES);
    let response = run_sized(
        &artifact,
        r#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[],"limits":{"allowRaisedSizes":true,"allowRaisedEverything":true}}"#,
    );
    assert_eq!(response["code"], "E_ABI_REQUEST");
}

/// Data labels (artifact format 106) change nothing at run time: the same program runs through
/// the browser adapter written at format 105 (no labels) and at 106 (with a labelled field).
#[test]
fn format_105_and_labelled_format_106_artifacts_both_run() {
    let source = "label secret\n\nrecord P:\n    name: Text labelled secret\n\nfn greet(name: Text) -> Text:\n    let p = P(name)\n    return \"Hello, \" + p.name\n\nfn main() -> Int:\n    return 0\n";
    let current = compile("labels.gu", source).expect("labelled source compiles");
    assert_eq!(
        current.format_version,
        guion_model::Artifact::CURRENT_VERSION
    );
    assert_eq!(current.records[0].fields[0].labels, ["secret"]);
    let mut older = current.clone();
    older.format_version = 105;
    older.records[0].fields[0].labels.clear();
    for bytes in [current.to_bytes().unwrap(), older.to_bytes().unwrap()] {
        let response = execute_artifact_request(
            &bytes,
            br#"{"abi":{"major":1,"minor":0},"entry":"greet","arguments":[{"type":"Text","value":"Ada"}],"capabilities":[],"limits":{"steps":1000,"outputBytes":1024}}"#,
        );
        let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["value"]["value"], "Hello, Ada");
    }
}
