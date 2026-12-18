//! Tasks, channels, `first_ready`, `parallel_map` and `try_parallel_map` in the browser VM. Each
//! program runs through the native runtime (threads) and through the wasm ABI (one thread), and
//! the two must give the same transcript, the same error codes and the same instruction count.

use guion_compiler::compile_project_with_roots;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn gub(name: &str, source: &str) -> Vec<u8> {
    let dir =
        std::env::temp_dir().join(format!("guion-vm-wasm-conc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let helper = "\nfn yes(flag: Bool) -> Text:\n    if flag:\n        return \"true\"\n    return \"false\"\n";
    std::fs::write(dir.join("main.gu"), format!("{source}{helper}")).unwrap();
    let stdlib = repository().join("language/stdlib");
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

#[derive(Debug, PartialEq, Eq, Clone)]
struct Run {
    value: Result<String, String>,
    stdout: String,
    steps: u64,
}

fn native(artifact: &[u8], entry: &str) -> Run {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut runtime = Runtime::new()
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    let result = runtime.invoke(entry, Vec::new());
    Run {
        value: match result {
            Ok(Value::Text(text)) => Ok(text.to_string()),
            Ok(Value::Int(value)) => Ok(value.to_string()),
            Ok(other) => panic!("unexpected native value {other:?}"),
            Err(error) => Err(error.code),
        },
        stdout: runtime.take_output(),
        steps: runtime.steps_used(),
    }
}

fn browser(artifact: &[u8], entry: &str) -> Run {
    browser_with(artifact, entry, 50_000_000)
}

fn browser_with(artifact: &[u8], entry: &str, steps: u64) -> Run {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": entry, "arguments": [],
        "capabilities": [], "limits": {"steps": steps, "allowRaisedSteps": true},
    });
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        artifact,
        request.to_string().as_bytes(),
    ))
    .unwrap();
    let ok = response["ok"] == true;
    Run {
        value: if ok {
            Ok(response["value"]["value"].as_str().unwrap().to_owned())
        } else {
            Err(response["code"].as_str().unwrap().to_owned())
        },
        stdout: response["stdout"].as_str().unwrap_or("").to_owned(),
        steps: response["steps"].as_u64().unwrap_or(0),
    }
}

/// Both runtimes give the same outcome; the transcript is pinned to `expected`. The instruction
/// counts are compared too when `steps` is set (the count is part of the contract for programs
/// whose work does not depend on timing).
fn agree(name: &str, source: &str, entry: &str, expected: &str, steps: bool) {
    let artifact = gub(name, source);
    let native_run = native(&artifact, entry);
    let browser_run = browser(&artifact, entry);
    assert_eq!(browser_run.value, native_run.value, "{name}: value");
    assert_eq!(browser_run.stdout, native_run.stdout, "{name}: output");
    if steps {
        assert_eq!(browser_run.steps, native_run.steps, "{name}: steps");
    }
    assert_eq!(browser_run.value, Ok(expected.to_owned()), "{name}");
}

const BASIC: &str = "fn double(n: Int) -> Int:
    return n * 2

fn triple(n: Int) -> Int:
    return n * 3

fn transcript() -> Text:
    var total = 0
    together:
        let a = start(double, 21)
        let b = start(triple, 5)
        let x = wait(a)
        let y = wait(b)
        if is_ok(x) and is_ok(y):
            set total = unwrap(x) + unwrap(y)
    return int_to_text(total)

fn main() -> Int:
    return 0
";

#[test]
fn tasks_run_and_wait_gives_their_results() {
    agree("tasks-basic", BASIC, "transcript", "57", true);
}

#[test]
fn a_fault_in_a_task_is_its_own_err_and_siblings_are_untouched() {
    agree(
        "tasks-fault",
        "fn pick(n: Int) -> Int:
    let items = [10, 20]
    return items[n]

fn transcript() -> Text:
    var out = \"\"
    together:
        let a = start(pick, 1)
        let b = start(pick, 9)
        let c = start(pick, 0)
        let x = wait(a)
        let y = wait(b)
        let z = wait(c)
        set out = yes(is_ok(x)) + \",\" + yes(is_ok(y)) + \",\" + yes(is_ok(z))
        if not is_ok(y):
            set out = out + \",\" + task_code(error(y)) + \",\" + int_to_text(task_index(error(y)))
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        "true,false,true,R_INDEX_BOUNDS,1",
        true,
    );
}

#[test]
fn a_task_not_waited_for_is_stopped_when_its_block_ends() {
    agree(
        "tasks-unwaited",
        "fn spin(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn transcript() -> Text:
    var out = \"\"
    together:
        let watcher = start(spin, 4000000000)
        set out = \"working\"
    return out + \" done\"

fn main() -> Int:
    return 0
",
        "transcript",
        "working done",
        false,
    );
}

#[test]
fn task_output_is_shown_when_the_task_is_waited_for() {
    agree(
        "tasks-output",
        "fn say(n: Int) -> Int:
    print(\"task \" + int_to_text(n))
    return n

fn main() -> Int:
    together:
        let a = start(say, 1)
        let b = start(say, 2)
        let y = wait(b)
        let x = wait(a)
        print(\"main\")
    return 0
",
        "main",
        "0",
        true,
    );
}

fn producer(limit: u32) -> String {
    format!(
        "fn produce(out: Channel[Int]) -> Int:
    var i = 1
    while i <= {limit}:
        let sent = send(out, i)
        set i = i + 1
    close(out)
    return {limit}

"
    )
}

#[test]
fn a_producer_and_a_consumer_pass_every_value_in_order_through_a_small_channel() {
    let source = format!(
        "{}fn transcript() -> Text:
    var total = 0
    var count = 0
    together:
        let results: Channel[Int] = channel(2)
        let producer = start(produce, results)
        var more = true
        while more:
            match receive(results):
                Some(value):
                    set total = total + value
                    set count = count + 1
                None:
                    set more = false
        let done = wait(producer)
    return int_to_text(count) + \" \" + int_to_text(total)

fn main() -> Int:
    return 0
",
        producer(200)
    );
    agree("channel-pass", &source, "transcript", "200 20100", false);
}

#[test]
fn a_full_channel_blocks_its_sender() {
    let source = format!(
        "{}fn transcript() -> Text:
    var out = \"\"
    together:
        let results: Channel[Int] = channel(3)
        let producer = start(produce, results)
        let early = wait_within(producer, 400)
        set out = yes(is_ok(early))
        var taken = 0
        while taken < 3:
            match receive(results):
                Some(value):
                    set out = out + \" \" + int_to_text(value)
                    set taken = taken + 1
                None:
                    set taken = 99
    return out

fn main() -> Int:
    return 0
",
        producer(10)
    );
    agree("channel-full", &source, "transcript", "false 1 2 3", false);
}

#[test]
fn first_ready_names_the_task_that_finished_first_and_first_value_the_channel() {
    agree(
        "first-ready",
        "import \"std:process\"

fn nap(ms: Int) -> Int:
    sleep_ms(ms)
    return ms

fn say(out: Channel[Int]) -> Int:
    let sent = send(out, 7)
    return 0

fn transcript() -> Text:
    var out = \"\"
    together:
        let slow = start(nap, 400)
        let fast = start(nap, 5)
        let won = first_ready([slow, fast])
        set out = int_to_text(won.index) + \" \" + int_to_text(unwrap(won.value))
        let still = first_ready_within([slow], 30)
        set out = out + \" \" + yes(is_some(still))
        let quiet: Channel[Int] = channel(1)
        let loud: Channel[Int] = channel(1)
        let speaker = start(say, loud)
        let heard = first_value([quiet, loud])
        set out = out + \" \" + int_to_text(heard.index)
        match heard.value:
            Some(n):
                set out = out + \" \" + int_to_text(n)
            None:
                set out = out + \" none\"
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        "1 5 false 1 7",
        false,
    );
}

#[test]
fn wait_within_gives_up_with_r_deadline() {
    agree(
        "wait-within",
        "fn nap(ms: Int) -> Int:
    sleep_ms(ms)
    return ms

fn transcript() -> Text:
    var out = \"\"
    together:
        let quick = start(nap, 10)
        let slow = start(nap, 600)
        let first = wait_within(quick, 3000)
        let second = wait_within(slow, 100)
        set out = yes(is_ok(first))
        if is_ok(second):
            set out = out + \" slow finished\"
        else:
            set out = out + \" \" + task_code(error(second))
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        "true R_DEADLINE",
        false,
    );
}

#[test]
fn two_consumers_sharing_a_channel_never_lose_or_double_a_value() {
    agree(
        "two-consumers",
        "import \"std:process\"

fn drain(c: Channel[Int]) -> Int:
    var total = 0
    var open = true
    while open:
        let got = first_value([c])
        match got.value:
            Some(n):
                set total = total + n
            None:
                set open = false
    return total

fn transcript() -> Text:
    var out = \"\"
    together:
        let c: Channel[Int] = channel(4)
        let one = start(drain, c)
        let two = start(drain, c)
        var i = 1
        while i <= 200:
            let sent = send(c, i)
            set i = i + 1
        close(c)
        let a = wait(one)
        let b = wait(two)
        set out = int_to_text(unwrap(a) + unwrap(b))
    return out

fn main() -> Int:
    return 0
",
        "transcript",
        "20100",
        false,
    );
}

#[test]
fn parallel_map_gives_results_in_index_order_and_the_first_failure_by_index() {
    let source = "fn square(n: Int) -> Int:
    return n * n

fn pick(n: Int) -> Int:
    let items = [1, 2, 3]
    return items[n]

fn transcript() -> Text:
    var out = \"\"
    match parallel_map([1, 2, 3, 4], square, 3):
        Ok(values):
            set out = int_to_text(values[0] + values[3])
        Err(e):
            set out = task_code(e)
    match parallel_map([0, 1, 7, 2, 9], pick, 4):
        Ok(values):
            set out = out + \" ok\"
        Err(e):
            set out = out + \" \" + task_code(e) + \"@\" + int_to_text(task_index(e))
    return out

fn main() -> Int:
    return 0
";
    agree(
        "parallel-map",
        source,
        "transcript",
        "17 R_INDEX_BOUNDS@2",
        true,
    );
}

#[test]
fn parallel_map_counts_items_against_the_instruction_budget_in_index_order() {
    let source = "fn work(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn transcript() -> Text:
    match parallel_map([100, 200000000, 300], work, 2):
        Ok(values):
            return \"ok\"
        Err(e):
            return task_code(e) + \"@\" + int_to_text(task_index(e))

fn main() -> Int:
    return 0
";
    let artifact = gub("parallel-budget", source);
    let native_run = native(&artifact, "transcript");
    // The native default instruction limit is 2,000,000.
    let browser_run = browser_with(&artifact, "transcript", 2_000_000);
    assert_eq!(browser_run.value, native_run.value);
    assert_eq!(browser_run.steps, native_run.steps);
}

#[test]
fn try_parallel_map_keeps_each_items_own_result() {
    agree(
        "try-parallel",
        "import \"std:process\"

fn pick(n: Int) -> Int:
    let items = [10, 20]
    return items[n]

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([0, 1, 5, 1], pick, Workers(at_once=2, each_ms=0, all_ms=0))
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
        "10 20 R_INDEX_BOUNDS 20 ",
        true,
    );
}

#[test]
fn try_parallel_map_deadlines_cut_items_that_sleep_or_compute_too_long() {
    agree(
        "try-deadline",
        "import \"std:process\"

fn nap(ms: Int) -> Int:
    sleep_ms(ms)
    return ms

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([5, 800, 5], nap, Workers(at_once=3, each_ms=200, all_ms=0))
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
        "5 R_DEADLINE 5 ",
        false,
    );
}

#[test]
fn all_ms_keeps_finished_results_and_stops_the_rest() {
    agree(
        "try-all-ms",
        "import \"std:process\"

fn nap(ms: Int) -> Int:
    sleep_ms(ms)
    return ms

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([50, 50, 50, 50], nap, Workers(at_once=1, each_ms=0, all_ms=120))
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
        "50 50 R_DEADLINE R_DEADLINE ",
        false,
    );
}

#[test]
fn a_program_that_can_never_go_on_reports_a_deadlock() {
    let artifact = gub(
        "deadlock",
        "fn transcript() -> Text:
    var out = \"\"
    together:
        let c: Channel[Int] = channel(1)
        match receive(c):
            Some(n):
                set out = int_to_text(n)
            None:
                set out = \"closed\"
    return out

fn main() -> Int:
    return 0
",
    );
    // The native runtime would wait for ever here; the browser VM has nothing to wait for.
    assert_eq!(
        browser(&artifact, "transcript").value,
        Err("R_DEADLOCK".to_owned())
    );
}

#[test]
fn an_item_that_only_computes_is_stopped_at_its_deadline() {
    // One millisecond is `STEPS_PER_MS` instructions, so 20 ms allows two million of them; the
    // item would need far more.
    let artifact = gub(
        "compute-deadline",
        "import \"std:process\"

fn spin(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn transcript() -> Text:
    var out = \"\"
    let results = try_parallel_map([10, 100000000, 10], spin, Workers(at_once=2, each_ms=20, all_ms=0))
    for r in results:
        if is_ok(r):
            set out = out + \"ok \"
        else:
            set out = out + task_code(error(r)) + \" \"
    return out

fn main() -> Int:
    return 0
",
    );
    let run = browser(&artifact, "transcript");
    assert_eq!(run.value, Ok("ok R_DEADLINE ok ".to_owned()));
}
