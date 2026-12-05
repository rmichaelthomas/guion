//! Native embedders register host functions (`extern host`) on an instance. Registering never
//! grants; the policy names each function the program may call.

use guion_compiler::compile;
use guion_model::{BigInt, Shared, SharedJson, Value};
use guion_runtime::{
    CancellationToken, EffectKind, EffectOutcome, HostFunctionError, HostPolicy, Runtime, TapeMode,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const ASK: &str = "extern host \"app:ask\" fn ask(x: Int) -> Int\n\n";

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn load(runtime: Runtime, source: &str, policy: HostPolicy) -> guion_runtime::Instance {
    let artifact = compile("host.gu", source).expect("program compiles");
    runtime.load(artifact, policy).expect("artifact loads")
}

fn doubling(instance: &mut guion_runtime::Instance, name: &str) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    instance
        .register_host_function(name, move |args| {
            seen.fetch_add(1, Ordering::SeqCst);
            match &args[0] {
                Value::Int(n) => Ok(Value::Int(BigInt::from_i64(n.to_i64().unwrap() * 2))),
                other => Err(HostFunctionError::new(format!("unexpected {other}"))),
            }
        })
        .unwrap();
    calls
}

const SIMPLE: &str = "fn main() -> Int:\n    return ask(20) + 2\n";

fn simple(policy: HostPolicy) -> guion_runtime::Instance {
    load(Runtime::new(), &format!("{ASK}{SIMPLE}"), policy)
}

#[test]
fn granted_and_registered_returns_the_value_and_records_the_effect() {
    let mut instance = simple(HostPolicy::default().with_host_function("app:ask"));
    let calls = doubling(&mut instance, "app:ask");
    assert_eq!(instance.invoke("main", vec![]).unwrap(), int(42));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let effects: Vec<_> = instance
        .effect_report()
        .iter()
        .filter(|effect| effect.kind == EffectKind::HostCall)
        .collect();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].target, "app:ask");
    assert_eq!(effects[0].outcome, EffectOutcome::Returned);
}

#[test]
fn registered_but_not_granted_is_denied_with_a_hint() {
    let mut instance = simple(HostPolicy::default());
    let calls = doubling(&mut instance, "app:ask");
    let error = instance.invoke("main", vec![]).unwrap_err();
    assert_eq!(error.code, "R_HOST_CALL_DENIED");
    assert!(error.message.contains("app:ask"), "{}", error.message);
    let grant = error.grant.as_ref().expect("a grant hint");
    assert_eq!(
        grant.manifest_line().as_deref(),
        Some("[capabilities] host = [\"app:ask\"]")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "the closure never ran");
    assert!(instance
        .effect_report()
        .iter()
        .all(|effect| effect.kind != EffectKind::HostCall));
}

#[test]
fn granted_and_not_registered_is_unavailable() {
    let mut instance = simple(HostPolicy::default().with_host_functions(["app:ask"]));
    let error = instance.invoke("main", vec![]).unwrap_err();
    assert_eq!(error.code, "R_HOST_CALL_UNAVAILABLE");
    assert!(error.message.contains("app:ask"));
}

#[test]
fn neither_registered_nor_granted_is_unavailable() {
    let mut instance = simple(HostPolicy::default());
    let error = instance.invoke("main", vec![]).unwrap_err();
    assert_eq!(error.code, "R_HOST_CALL_UNAVAILABLE");
}

#[test]
fn a_closure_error_is_a_failed_call_with_its_message() {
    let mut instance = simple(HostPolicy::default().with_host_function("app:ask"));
    instance
        .register_host_function("app:ask", |_| Err(HostFunctionError::new("disk on fire")))
        .unwrap();
    let error = instance.invoke("main", vec![]).unwrap_err();
    assert_eq!(error.code, "R_HOST_CALL_FAILED");
    assert_eq!(
        error.message,
        "host function `app:ask` failed: disk on fire"
    );
    let effect = instance
        .effect_report()
        .iter()
        .find(|effect| effect.kind == EffectKind::HostCall)
        .unwrap();
    assert_eq!(effect.outcome, EffectOutcome::ReturnedError);
}

#[test]
fn a_wrong_result_type_is_a_type_error_naming_the_function() {
    let mut instance = simple(HostPolicy::default().with_host_function("app:ask"));
    instance
        .register_host_function("app:ask", |_| Ok(Value::Bool(true)))
        .unwrap();
    let error = instance.invoke("main", vec![]).unwrap_err();
    assert_eq!(error.code, "R_CALL_TYPE");
    assert!(error.message.contains("app:ask"), "{}", error.message);
}

#[test]
fn bad_names_are_refused_at_registration() {
    let mut instance = simple(HostPolicy::default());
    for name in [
        "ask", "App:ask", "app:", ":ask", "app:a-b", "app.:ask", "a:b:c",
    ] {
        assert!(
            instance
                .register_host_function(name, |_| Ok(Value::Unit))
                .is_err(),
            "{name}"
        );
    }
    assert!(instance
        .register_host_function("app.store:load_count", |_| Ok(Value::Unit))
        .is_ok());
}

#[test]
fn a_record_and_a_json_value_round_trip() {
    let source = "record Point:\n    x: Int\n    tags: List[Text]\n\nextern host \"app:bump\" fn bump(p: Point) -> Point\nextern host \"app:same\" fn same(j: Json) -> Json\n\nfn main() -> Int:\n    let p = bump(Point(1, [\"a\"]))\n    let j = same(unwrap(json_parse(\"{\\\"k\\\": [1, 2]}\")))\n    print(json_stringify(j))\n    print(p.tags[0])\n    return p.x\n";
    let mut instance = load(
        Runtime::new(),
        source,
        HostPolicy::default().with_host_functions(["app:bump", "app:same"]),
    );
    instance
        .register_host_function("app:bump", |args| match &args[0] {
            Value::Record(name, fields) => {
                let mut fields = fields.to_vec();
                fields[0] = Value::Int(BigInt::from_i64(41));
                Ok(Value::Record(name.clone(), Shared::new(fields)))
            }
            other => Err(HostFunctionError::new(format!("unexpected {other}"))),
        })
        .unwrap();
    instance
        .register_host_function("app:same", |args| match &args[0] {
            Value::Json(json) => Ok(Value::Json(SharedJson::from_value(
                guion_json::from_str(&json.to_string()).unwrap(),
            ))),
            other => Err(HostFunctionError::new(format!("unexpected {other}"))),
        })
        .unwrap();
    assert_eq!(instance.invoke("main", vec![]).unwrap(), int(41));
    assert_eq!(instance.take_output(), "{\"k\":[1,2]}\na\n");
}

const MAPPED: &str = "fn main() -> Int:\n    let xs = map_list([1, 2, 3], fn(x: Int) -> Int: ask(x))\n    return xs[0] + xs[1] + xs[2]\n";

#[test]
fn a_call_inside_map_list_gets_its_answer_at_once() {
    let mut instance = load(
        Runtime::new(),
        &format!("{ASK}{MAPPED}"),
        HostPolicy::default().with_host_function("app:ask"),
    );
    let calls = doubling(&mut instance, "app:ask");
    assert_eq!(instance.invoke("main", vec![]).unwrap(), int(12));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

const PARALLEL: &str = "fn work(x: Int) -> Int:\n    return ask(x)\n\nfn main() -> Int:\n    let xs = parallel_map([1, 2, 3, 4, 5, 6, 7, 8], work, 4)\n    var total = 0\n    for x in unwrap(xs):\n        set total = total + x\n    return total\n";

#[test]
fn a_call_from_a_parallel_worker_reaches_the_registered_closure_serialized() {
    let mut instance = load(
        Runtime::new(),
        &format!("{ASK}{PARALLEL}"),
        HostPolicy::default().with_host_function("app:ask"),
    );
    // A closure that is not re-entrant: workers must never overlap inside it.
    let inside = Arc::new(AtomicUsize::new(0));
    let overlapped = Arc::new(AtomicUsize::new(0));
    let (enter, clash) = (inside.clone(), overlapped.clone());
    instance
        .register_host_function("app:ask", move |args| {
            if enter.fetch_add(1, Ordering::SeqCst) != 0 {
                clash.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            enter.fetch_sub(1, Ordering::SeqCst);
            match &args[0] {
                Value::Int(n) => Ok(Value::Int(BigInt::from_i64(n.to_i64().unwrap() * 2))),
                _ => Err(HostFunctionError::new("bad")),
            }
        })
        .unwrap();
    assert_eq!(instance.invoke("main", vec![]).unwrap(), int(72));
    assert_eq!(overlapped.load(Ordering::SeqCst), 0);
}

#[test]
fn a_worker_call_without_a_grant_is_denied() {
    let source = PARALLEL.replace(
        "    let xs = parallel_map([1, 2, 3, 4, 5, 6, 7, 8], work, 4)\n",
        "    let xs = parallel_map([1, 2, 3, 4, 5, 6, 7, 8], work, 4)\n    print(xs)\n",
    );
    let mut instance = load(
        Runtime::new(),
        &format!("{ASK}{source}"),
        HostPolicy::default(),
    );
    let calls = doubling(&mut instance, "app:ask");
    let _ = instance.invoke("main", vec![]);
    assert!(instance.take_output().contains("R_HOST_CALL_DENIED"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

fn tape_path(label: &str) -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "guion-host-tape-{label}-{}-{nonce}.json",
        std::process::id()
    ))
}

const TWICE: &str = "fn main() -> Int:\n    let a = ask(1)\n    let b = ask(a)\n    return a + b\n";

fn taped(mode: TapeMode, policy: HostPolicy, source: &str) -> guion_runtime::Instance {
    load(
        Runtime::new().with_tape(mode),
        &format!("{ASK}{source}"),
        policy,
    )
}

#[test]
fn replay_answers_from_the_tape_without_the_closure() {
    let path = tape_path("replay");
    let granted = HostPolicy::default().with_host_function("app:ask");
    let mut recording = taped(TapeMode::Record(path.clone()), granted, TWICE);
    let calls = doubling(&mut recording, "app:ask");
    assert_eq!(recording.invoke("main", vec![]).unwrap(), int(6));
    recording.finish_tape().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // Closure removed, and not even granted: the tape supplies the answers.
    let mut replaying = taped(TapeMode::Replay(path.clone()), HostPolicy::default(), TWICE);
    assert_eq!(replaying.invoke("main", vec![]).unwrap(), int(6));
    replaying.finish_tape().unwrap();

    // A closure that panics is never called.
    let mut strict = taped(
        TapeMode::ReplayStrict(path.clone()),
        HostPolicy::default().with_host_function("app:ask"),
        TWICE,
    );
    strict
        .register_host_function("app:ask", |_| panic!("replay must not call the closure"))
        .unwrap();
    assert_eq!(strict.invoke("main", vec![]).unwrap(), int(6));
    strict.finish_tape().unwrap();
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_recorded_failure_replays_as_the_same_failure() {
    let path = tape_path("failure");
    let granted = HostPolicy::default().with_host_function("app:ask");
    let mut recording = taped(TapeMode::Record(path.clone()), granted, SIMPLE);
    recording
        .register_host_function("app:ask", |_| Err(HostFunctionError::new("nope")))
        .unwrap();
    let recorded = recording.invoke("main", vec![]).unwrap_err();
    recording.finish_tape().unwrap();
    let mut replaying = taped(
        TapeMode::Replay(path.clone()),
        HostPolicy::default(),
        SIMPLE,
    );
    let replayed = replaying.invoke("main", vec![]).unwrap_err();
    assert_eq!(replayed.code, recorded.code);
    assert_eq!(replayed.message, recorded.message);
    let _ = std::fs::remove_file(path);
}

#[test]
fn replay_with_different_arguments_diverges() {
    let path = tape_path("diverge");
    let with_input =
        "fn run(n: Int) -> Int:\n    return ask(n) + 2\n\nfn main() -> Int:\n    return 0\n";
    let granted = HostPolicy::default().with_host_function("app:ask");
    let mut recording = taped(TapeMode::Record(path.clone()), granted, with_input);
    doubling(&mut recording, "app:ask");
    recording.invoke("run", vec![int(20)]).unwrap();
    recording.finish_tape().unwrap();

    // The same program given a different argument: strict and relaxed replay both diverge.
    for mode in [
        TapeMode::Replay(path.clone()),
        TapeMode::ReplayStrict(path.clone()),
    ] {
        let label = format!("{mode:?}");
        let mut replaying = taped(mode, HostPolicy::default(), with_input);
        let error = replaying.invoke("run", vec![int(21)]).expect_err(&label);
        assert_eq!(error.code, "R_TAPE_DIVERGED", "{label}: {}", error.message);
    }
    // An edited program that asks for a different value: relaxed replay matches by arguments.
    let edited = "fn run(n: Int) -> Int:\n    let unused = 0\n    return ask(n + 1) + 2\n\nfn main() -> Int:\n    return 0\n";
    for mode in [
        TapeMode::Replay(path.clone()),
        TapeMode::ReplayChanged(path.clone()),
    ] {
        let label = format!("{mode:?}");
        let mut replaying = taped(mode, HostPolicy::default(), edited);
        let error = replaying.invoke("run", vec![int(20)]).expect_err(&label);
        assert_eq!(error.code, "R_TAPE_DIVERGED", "{label}: {}", error.message);
    }
    // A strict replay of an edited program is refused when it loads.
    let artifact = compile("host.gu", &format!("{ASK}{edited}")).unwrap();
    let refused = Runtime::new()
        .with_tape(TapeMode::ReplayStrict(path.clone()))
        .load(artifact, HostPolicy::default())
        .unwrap_err();
    assert_eq!(refused.code, "R_TAPE");
    let _ = std::fs::remove_file(path);
}

#[test]
fn cancelling_during_the_first_call_stops_before_the_second() {
    let token = CancellationToken::new();
    let mut instance = taped_free(TWICE);
    let calls = Arc::new(AtomicUsize::new(0));
    let (seen, handle) = (calls.clone(), token.clone());
    instance
        .register_host_function("app:ask", move |args| {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                handle.cancel();
            }
            match &args[0] {
                Value::Int(n) => Ok(Value::Int(BigInt::from_i64(n.to_i64().unwrap() * 2))),
                _ => Err(HostFunctionError::new("bad")),
            }
        })
        .unwrap();
    let error = instance
        .invoke_with_cancellation("main", vec![], token)
        .unwrap_err();
    assert_eq!(error.code, "R_CANCELLED");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the second call never ran");
}

fn taped_free(source: &str) -> guion_runtime::Instance {
    load(
        Runtime::new(),
        &format!("{ASK}{source}"),
        HostPolicy::default().with_host_function("app:ask"),
    )
}

#[test]
fn a_function_with_a_host_call_runs_in_the_interpreter_beside_native_code() {
    let source = "fn square(n: Int) -> Int:\n    return n * n\n\nfn sum_squares(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + square(i)\n        set i = i + 1\n    return total\n\nfn main() -> Int:\n    return sum_squares(1000) + ask(5)\n";
    let mut instance = load(
        Runtime::new(),
        &format!("{ASK}{source}"),
        HostPolicy::default().with_host_function("app:ask"),
    );
    doubling(&mut instance, "app:ask");
    let expected: i64 = (0..1000i64).map(|i| i * i).sum::<i64>() + 10;
    assert_eq!(instance.invoke("main", vec![]).unwrap(), int(expected));
    let compiled = instance.native_function_names();
    assert!(
        !compiled.iter().any(|name| name == "main"),
        "the function holding the host call is not native: {compiled:?}"
    );
}

// The documented embedder: `crates/runtime/examples/host_functions.rs` is compiled into this
// test and run, and `docs/host-functions.md` is checked to show it unchanged.
#[path = "../examples/host_functions.rs"]
mod example;

#[test]
fn the_documented_embedder_example_runs() {
    let (output, value, total) = example::run().expect("the example runs");
    assert_eq!(
        output,
        "tea\n350\nscone\n275\nskipped: no price for unicorn\n"
    );
    assert_eq!(value, int(625));
    assert_eq!(total, 625);
}

fn repository_file(path: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap_or_else(|error| panic!("{path}: {error}"))
}

#[test]
fn the_host_functions_page_shows_the_files_the_tests_run() {
    let page = repository_file("docs/host-functions.md");
    for (language, path) in [
        ("guion", "language/examples/host_functions.gu"),
        ("rust", "crates/runtime/examples/host_functions.rs"),
        ("guion", "docs/browser-wasm-abi/examples/host-call.gu"),
        ("js", "docs/browser-wasm-abi/examples/host-call.mjs"),
    ] {
        let file = repository_file(path);
        let block = format!("```{language}\n{}\n```", file.trim_end());
        assert!(
            page.contains(&block),
            "docs/host-functions.md must show {path} as a ```{language} block, unchanged"
        );
    }
    // The program output the page prints is what the example prints.
    let (output, value, total) = example::run().unwrap();
    let printed = format!("{output}result: {value}\nthe application recorded {total}\n");
    assert!(
        page.contains(&format!("```text\n{printed}```")),
        "the output block of docs/host-functions.md must match the example's output"
    );
}
