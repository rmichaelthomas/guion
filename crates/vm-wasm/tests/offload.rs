//! `parallel_map` and `try_parallel_map` with the items run by workers (here: a second VM
//! instance in this process, driven the way the page's worker pool drives it) give the answers of
//! the cooperative path: the same values, errors, first failure by index, output, and instruction
//! count, including when an item runs the call out of instructions or memory.

use guion_compiler::compile_project_with_roots;
use guion_json::Value as Json;
use guion_vm_wasm::*;
use std::path::PathBuf;

fn gub(name: &str, source: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "guion-vm-wasm-offload-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{name} does not compile: {error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

#[derive(Debug, PartialEq, Eq)]
struct Run {
    value: Result<String, String>,
    stdout: String,
    steps: u64,
}

fn read(response: &Json) -> Run {
    Run {
        value: if response["ok"] == true {
            Ok(response["value"]["value"].as_str().unwrap().to_owned())
        } else {
            Err(response["code"].as_str().unwrap().to_owned())
        },
        stdout: response["stdout"].as_str().unwrap_or("").to_owned(),
        steps: response["steps"].as_u64().unwrap_or(0),
    }
}

/// What the page's worker pool does with the pause: one `execute_item_v1` per item.
fn run_items(artifact: &[u8], payload: &str) -> String {
    let document: Json = guion_json::from_slice(payload.as_bytes()).unwrap();
    let mut results = Vec::new();
    for item in document["items"].as_array().unwrap() {
        let mut arguments: Vec<Json> = document["captured"].as_array().unwrap().clone();
        arguments.push(item.clone());
        let mut request = document.clone();
        request["arguments"] = Json::from(arguments);
        let answer = execute_item_request(artifact, request.to_string().as_bytes());
        let answer: Json = guion_json::from_slice(&answer).unwrap();
        results.push(answer);
    }
    Json::from(results).to_string()
}

fn request(entry: &str, steps: u64, offload: bool) -> String {
    guion_json::json!({
        "abi": {"major": 1, "minor": 1}, "entry": entry, "arguments": [],
        "capabilities": if offload { vec!["guion:parallel_map"] } else { Vec::<&str>::new() },
        "limits": {"steps": steps, "allowRaisedSteps": true, "allowRaisedSizes": true},
    })
    .to_string()
}

/// Returns the run and how many calls were sent to workers.
fn browser(artifact: &[u8], entry: &str, steps: u64, offload: bool) -> (Run, usize) {
    let (bytes, mut status) =
        execute_artifact_request_with_status(artifact, request(entry, steps, offload).as_bytes());
    let mut response: Json = guion_json::from_slice(&bytes).unwrap();
    let mut calls = 0;
    while status == 2 {
        let pending = &response["pending"];
        assert_eq!(pending["call"], "guion:parallel_map", "{response}");
        let payload = pending["arguments"][0]["value"].as_str().unwrap();
        let results = run_items(artifact, payload);
        let answer = guion_json::json!({
            "id": pending["id"].as_u64().unwrap(),
            "result": {"type": "Text", "value": results},
        });
        calls += 1;
        let (bytes, next) = resume_artifact_request(answer.to_string().as_bytes());
        response = guion_json::from_slice(&bytes).unwrap();
        status = next;
    }
    (read(&response), calls)
}

/// The same program with and without workers: identical, and the workers were used.
fn agree(name: &str, source: &str, entry: &str, steps: u64) -> Run {
    let artifact = gub(name, source);
    let (cooperative, none) = browser(&artifact, entry, steps, false);
    assert_eq!(none, 0);
    let (offloaded, calls) = browser(&artifact, entry, steps, true);
    assert!(calls > 0, "{name}: the call went to workers");
    assert_eq!(offloaded, cooperative, "{name}");
    cooperative
}

#[test]
fn values_come_back_in_index_order_with_the_same_steps() {
    let run = agree(
        "values",
        "fn square(n: Int) -> Int:
    return n * n

fn transcript() -> Text:
    var out = \"\"
    match parallel_map([1, 2, 3, 4, 5, 6], square, 3):
        Ok(values):
            for v in values:
                set out = out + int_to_text(v) + \" \"
        Err(e):
            set out = task_code(e)
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        5_000_000,
    );
    assert_eq!(run.value, Ok("1 4 9 16 25 36 ".to_owned()));
}

#[test]
fn a_closure_carries_what_it_captured_and_items_keep_their_output_order() {
    let run = agree(
        "closure",
        "fn transcript() -> Text:
    let k = 10
    var out = \"\"
    match parallel_map([1, 2, 3], fn(x: Int) -> Int: x * k, 2):
        Ok(values):
            set out = int_to_text(values[0] + values[1] + values[2])
        Err(e):
            set out = task_code(e)
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        5_000_000,
    );
    assert_eq!(run.value, Ok("60".to_owned()));
}

#[test]
fn the_first_failure_by_index_is_reported_with_its_item() {
    let run = agree(
        "fault",
        "import \"std:process\"

fn pick(n: Int) -> Int:
    let items = [1, 2, 3]
    return items[n]

fn transcript() -> Text:
    match parallel_map([0, 1, 7, 2, 9], pick, 4):
        Ok(values):
            return \"ok\"
        Err(e):
            return task_code(e) + \"@\" + int_to_text(task_index(e))

fn main() -> Int:
    return 0
",
        "transcript",
        5_000_000,
    );
    assert_eq!(run.value, Ok("R_INDEX_BOUNDS@2".to_owned()));
}

#[test]
fn try_parallel_map_keeps_every_items_result() {
    let run = agree(
        "try",
        "import \"std:process\"

fn pick(n: Int) -> Int:
    let items = [10, 20]
    return items[n]

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([0, 1, 5, 1, 9], pick, Workers(at_once=2, each_ms=0, all_ms=0))
    for r in results:
        if is_ok(r):
            set out = out + int_to_text(unwrap(r)) + \" \"
        else:
            set out = out + task_code(error(r)) + \" \"
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        5_000_000,
    );
    assert_eq!(
        run.value,
        Ok("10 20 R_INDEX_BOUNDS 20 R_INDEX_BOUNDS ".to_owned())
    );
}

/// The call's instruction allowance runs out partway through the items: the items that fit keep
/// their results, the one that does not fails with `R_STEP_LIMIT` at the same point and the
/// instruction count is the same.
#[test]
fn an_instruction_budget_that_runs_out_midway_ends_the_same_way() {
    let source = "import \"std:process\"

fn work(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([200, 300, 400, 500, 600, 700], work, Workers(at_once=3, each_ms=0, all_ms=0))
    for r in results:
        if is_ok(r):
            set out = out + int_to_text(unwrap(r)) + \" \"
        else:
            set out = out + task_code(error(r)) + \" \"
    return out

fn main() -> Int:
    return 0
";
    let artifact = gub("steps", source);
    let mut exhausted = 0;
    // Sweep the instruction budget: some budgets are enough, some run out in the middle.
    for steps in (2000..16000).step_by(900) {
        let (cooperative, _) = browser(&artifact, "transcript", steps, false);
        let (offloaded, _) = browser(&artifact, "transcript", steps, true);
        assert_eq!(offloaded, cooperative, "steps {steps}");
        if cooperative
            .value
            .as_deref()
            .is_ok_and(|text| text.contains("R_STEP_LIMIT"))
        {
            exhausted += 1;
        }
    }
    assert!(exhausted > 0, "some budget ended the call midway");
    // The whole-call form ends with the limit error as well.
    let whole = "fn work(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn transcript() -> Text:
    match parallel_map([200, 300, 400, 500, 600, 700], work, 3):
        Ok(values):
            return \"ok\"
        Err(e):
            return task_code(e) + \"@\" + int_to_text(task_index(e))

fn main() -> Int:
    return 0
";
    let artifact = gub("steps-whole", whole);
    for steps in (2000..16000).step_by(1300) {
        let (cooperative, _) = browser(&artifact, "transcript", steps, false);
        let (offloaded, _) = browser(&artifact, "transcript", steps, true);
        assert_eq!(offloaded, cooperative, "steps {steps}");
    }
}

#[test]
fn what_items_print_appears_in_index_order() {
    let run = agree(
        "print",
        "fn say(n: Int) -> Int:
    print(\"item \" + int_to_text(n))
    return n

fn transcript() -> Text:
    match parallel_map([1, 2, 3, 4], say, 2):
        Ok(values):
            return int_to_text(values[3])
        Err(e):
            return task_code(e)

fn main() -> Int:
    return 0
",
        "transcript",
        5_000_000,
    );
    assert_eq!(run.value, Ok("4".to_owned()));
    assert_eq!(run.stdout, "item 1\nitem 2\nitem 3\nitem 4\n");
}

#[test]
fn effects_and_sleep_keep_the_items_on_this_thread() {
    let artifact = gub(
        "sleep",
        "fn nap(n: Int) -> Int:
    sleep_ms(n)
    return n

fn transcript() -> Text:
    match parallel_map([1, 2, 3], nap, 3):
        Ok(values):
            return int_to_text(values[2])
        Err(e):
            return task_code(e)

fn main() -> Int:
    return 0
",
    );
    let (run, calls) = browser(&artifact, "transcript", 5_000_000, true);
    assert_eq!(calls, 0);
    assert_eq!(run.value, Ok("3".to_owned()));
}

#[test]
fn a_page_that_cannot_run_the_items_gets_the_same_answer() {
    let artifact = gub(
        "page-fails",
        "fn square(n: Int) -> Int:
    return n * n

fn transcript() -> Text:
    match parallel_map([1, 2, 3], square, 2):
        Ok(values):
            return int_to_text(values[0] + values[1] + values[2])
        Err(e):
            return task_code(e)

fn main() -> Int:
    return 0
",
    );
    let (cooperative, _) = browser(&artifact, "transcript", 5_000_000, false);
    for answer in [
        guion_json::json!({"id": 1, "error": {"message": "workers are not available"}}),
        guion_json::json!({"id": 1, "result": {"type": "Text", "value": "[]"}}),
        guion_json::json!({"id": 1, "result": {"type": "Text", "value": "[{\"unusable\":true}]"}}),
        guion_json::json!({"id": 1, "result": {"type": "Text", "value": "not json"}}),
    ] {
        let (bytes, status) = execute_artifact_request_with_status(
            &artifact,
            request("transcript", 5_000_000, true).as_bytes(),
        );
        assert_eq!(status, 2, "{}", String::from_utf8_lossy(&bytes));
        let (bytes, _) = resume_artifact_request(answer.to_string().as_bytes());
        let response: Json = guion_json::from_slice(&bytes).unwrap();
        assert_eq!(read(&response), cooperative, "{answer}");
    }
}
