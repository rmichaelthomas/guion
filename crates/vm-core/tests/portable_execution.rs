//! Executes real compiled artifacts (the `.gub` byte format) through the shared VM core.

use guion_compiler::compile;
use guion_model::{Artifact, BigInt, Value};
use guion_vm_core::{PortableHost, VmLimits};
use std::sync::Arc;

const HELLO: &str = include_str!("fixtures/hello.gu");

/// Compile, serialize to the `.gub` format, and decode again, exactly as a loader would.
fn artifact_from_source(name: &str, source: &str) -> Arc<Artifact> {
    let compiled = compile(name, source).expect("fixture compiles");
    let bytes = compiled.to_bytes().expect("artifact serializes");
    assert_eq!(compiled.format_version, Artifact::CURRENT_VERSION);
    Arc::new(Artifact::from_bytes(&bytes).expect("artifact decodes"))
}

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

#[test]
fn hello_prints_and_returns_zero() {
    let artifact = artifact_from_source("hello.gu", HELLO);
    let main_len = artifact
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main exists")
        .code
        .len();
    let mut host = PortableHost::new(artifact, VmLimits::default());

    let run = host.invoke("main", vec![], 32).expect("hello runs");

    assert_eq!(host.take_output(), "Hello, Guion!\n");
    assert_eq!(run.return_value, int(0));
    assert_eq!(
        run.steps as usize, main_len,
        "straight-line code runs each instruction once"
    );
}

#[test]
fn pure_computation_uses_loops_and_arithmetic() {
    let source = "fn main() -> Int:\n    var total = 0\n    var i = 1\n    while i <= 10:\n        set total = total + i\n        set i = i + 1\n    print(total)\n    return total\n";
    let mut host = PortableHost::new(artifact_from_source("sum.gu", source), VmLimits::default());

    let run = host.invoke("main", vec![], 10_000).expect("sum runs");

    assert_eq!(host.take_output(), "55\n");
    assert_eq!(run.return_value, int(55));
}

#[test]
fn local_resolver_signature_verifies_with_the_portable_vm_stack_types() {
    use std::{collections::HashMap, fs, path::PathBuf};

    let root = std::env::temp_dir().join(format!(
        "guion-vm-temporal-types-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:time\"\nfn main() -> Int:\n    let resolution = unwrap(resolve_local(LocalDateTime(2026, 11, 1, 1, 30, 0, 0), \"America/Los_Angeles\"))\n    return len(resolution.instants)\n",
    )
    .unwrap();
    let stdlib = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact =
        guion_compiler::compile_project_with_roots(&entry, &root, Some(&stdlib), &HashMap::new())
            .expect("local resolver source compiles");
    guion_vm_core::verify(&artifact).expect("resolver stack types verify in portable VM");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn function_calls_recurse_and_return() {
    let source = "fn fib(n: Int) -> Int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\n\nfn main() -> Int:\n    return fib(10)\n";
    let mut host = PortableHost::new(artifact_from_source("fib.gu", source), VmLimits::default());

    let run = host.invoke("main", vec![], 100_000).expect("fib runs");

    assert_eq!(run.return_value, int(55));
}

#[test]
fn call_depth_limit_is_enforced() {
    let source = "fn down(n: Int) -> Int:\n    return down(n + 1)\n\nfn main() -> Int:\n    return down(0)\n";
    let limits = VmLimits {
        call_depth_limit: 16,
        ..VmLimits::default()
    };
    let mut host = PortableHost::new(artifact_from_source("depth.gu", source), limits);

    let error = host
        .invoke("main", vec![], 1_000_000)
        .expect_err("recursion is bounded");

    assert_eq!(error.code, "R_CALL_DEPTH");
}

#[test]
fn instruction_budget_exhaustion_is_an_error() {
    let source =
        "fn main() -> Int:\n    var i = 0\n    while true:\n        set i = i + 1\n    return i\n";
    let mut host = PortableHost::new(artifact_from_source("spin.gu", source), VmLimits::default());

    let error = host
        .invoke("main", vec![], 32)
        .expect_err("budget is enforced");

    assert_eq!(error.code, "R_STEP_LIMIT");
    assert_eq!(host.steps_used(), 32);
}

#[test]
fn unsupported_host_operation_fails_explicitly() {
    let source = "fn main() -> Int:\n    let content = read_text(\"input.txt\")\n    print(is_ok(content))\n    return 0\n";
    let mut host = PortableHost::new(
        artifact_from_source("host-op.gu", source),
        VmLimits::default(),
    );

    let error = host
        .invoke("main", vec![], 1_000)
        .expect_err("read_text is not available");

    assert_eq!(error.code, "R_HOST_UNSUPPORTED");
    assert!(error.message.contains("ReadText"), "{}", error.message);
    assert_eq!(
        host.take_output(),
        "",
        "nothing runs past the rejected operation"
    );
}

#[test]
fn unknown_export_and_arity_are_rejected() {
    let artifact = artifact_from_source("hello.gu", HELLO);
    let mut host = PortableHost::new(artifact, VmLimits::default());

    assert_eq!(
        host.invoke("nope", vec![], 32)
            .expect_err("unknown export")
            .code,
        "R_EXPORT_UNKNOWN"
    );
    assert_eq!(
        host.invoke("main", vec![int(1)], 32)
            .expect_err("arity")
            .code,
        "R_CALL_ARITY"
    );
}

/// The higher-order builtins and every sort run in the portable VM and print exactly what the
/// native runtime printed for the same program (`higher_order.out` was captured from `guion run`).
#[test]
fn higher_order_builtins_and_sorts_match_the_native_runtime() {
    let mut host = PortableHost::new(
        artifact_from_source("higher_order.gu", include_str!("fixtures/higher_order.gu")),
        VmLimits::default(),
    );
    host.invoke("main", vec![], 1_000_000)
        .expect("higher-order program runs in the portable VM");
    assert_eq!(
        host.take_output(),
        include_str!("fixtures/higher_order.out")
    );
}

#[test]
fn a_closure_is_a_sort_key_and_parallel_map_runs_on_one_thread() {
    let closure = "fn main() -> Int:\n    let k = 2\n    let key = fn(x: Int) -> Int: (x * k) % 5\n    let cmp = fn(a: Int, b: Int) -> Int: key(a) - key(b)\n    return sort_by_int_key([3, 1], key)[0] * 100 + sort_by([3, 1], cmp)[0] * 10 + merge_sorted_by_int_key([[1], [3]], key)[0]\n";
    let mut host = PortableHost::new(artifact_from_source("c.gu", closure), VmLimits::default());
    let run = host
        .invoke("main", vec![], 10_000)
        .expect("closure sort keys run in the portable VM");
    assert_eq!(run.return_value, int(333));

    let parallel = "fn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Int:\n    match parallel_map([1, 2], double, 2):\n        Ok(values):\n            return values[0] + values[1]\n        Err(e):\n            return 0\n";
    let mut host = PortableHost::new(artifact_from_source("p.gu", parallel), VmLimits::default());
    let run = host
        .invoke("main", vec![], 10_000)
        .expect("parallel_map runs its items one after another");
    assert_eq!(run.return_value, int(6));
}

#[test]
fn the_step_budget_covers_work_done_inside_higher_order_builtins() {
    let source = "fn work(x: Int) -> Int:\n    var n = 0\n    while n < 1000:\n        set n = n + 1\n    return n\n\nfn main() -> Int:\n    return len(map_list([1, 2, 3], work))\n";
    let mut host = PortableHost::new(artifact_from_source("b.gu", source), VmLimits::default());
    let error = host
        .invoke("main", vec![], 500)
        .expect_err("budget runs out inside the callee");
    assert_eq!(error.code, "R_STEP_LIMIT");
}

/// What the data-terms checker needs in the browser: `json_parse` and `toml_parse` (from
/// `std:json` and `std:toml`) run under `PortableHost::invoke` with no capabilities, by the same
/// parsers the native runtime uses.
#[test]
fn json_and_toml_parsing_run_in_the_portable_host() {
    use std::{collections::HashMap, fs, path::Path};

    let root = std::env::temp_dir().join(format!(
        "guion-vm-json-toml-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let entry = root.join("main.gu");
    fs::write(
        &entry,
        "import \"std:json\"\nimport \"std:toml\"\n\nfn main() -> Int:\n    return 0\n\npub fn both(json: Text, toml: Text) -> Text:\n    let value = unwrap(json_parse(json))\n    match toml_parse(toml):\n        Ok(document):\n            match toml_get_text(document, [\"owner\"]):\n                Ok(owner):\n                    return json_stringify(json_get(value, \"a\")) + \" \" + owner\n                Err(error):\n                    return \"toml get: \" + error.message\n        Err(error):\n            return \"toml: \" + error.message\n",
    )
    .unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let compiled =
        guion_compiler::compile_project_with_roots(&entry, &root, Some(&stdlib), &HashMap::new())
            .expect("fixture compiles");
    let _ = fs::remove_dir_all(&root);
    let artifact = Arc::new(Artifact::from_bytes(&compiled.to_bytes().unwrap()).unwrap());
    let mut host = PortableHost::new(artifact, VmLimits::default());
    let run = host
        .invoke(
            "both",
            vec![
                Value::Text("{\"a\": [1, {\"b\": true}]}".into()),
                Value::Text("owner = \"Riverside Youth League\"\n".into()),
            ],
            1_000_000,
        )
        .expect("json_parse and toml_parse run without a host");
    assert_eq!(
        run.return_value,
        Value::Text("[1,{\"b\":true}] Riverside Youth League".into())
    );
}

/// A paused call's items run by other hosts (as the page's workers do) combine to exactly what the
/// call gives when the host runs them itself, whatever the allocation allowance: items that fit it in
/// index order keep their results, the one that crosses it fails the same way, and the charges agree.
#[test]
fn offloaded_parallel_items_combine_like_the_hosts_own_under_a_shared_allocation_limit() {
    use guion_vm_core::RunOutcome;
    let source = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return xs\n\nfn main() -> Int:\n    match parallel_map([300, 300, 300, 300, 300, 300, 300, 300, 300, 300], build, 3):\n        Ok(lists):\n            return 1000\n        Err(e):\n            return task_index(e)\n";
    let artifact = artifact_from_source("alloc.gu", source);
    let drive = |limit: usize, offload: bool| {
        let limits = VmLimits {
            allocation_limit_bytes: limit,
            ..VmLimits::default()
        };
        let mut host = PortableHost::new(Arc::clone(&artifact), limits);
        if offload {
            host.enable_parallel_offload();
        }
        let mut sent = 0;
        let mut outcome = host.invoke_resumable("main", vec![], 5_000_000);
        loop {
            match outcome {
                Ok(RunOutcome::Suspended(suspension)) if suspension.is_offload() => {
                    let request = host.take_offload_request().expect("a request");
                    sent += 1;
                    let results = request
                        .items
                        .iter()
                        .map(|item| {
                            let mut arguments = request.captured.clone();
                            arguments.push(item.clone());
                            let mut worker =
                                PortableHost::new(Arc::clone(&artifact), request.limits);
                            worker.run_parallel_item(
                                request.function,
                                arguments,
                                request.depth,
                                &request,
                            )
                        })
                        .collect();
                    outcome = host.resume_offload(suspension, Some(results));
                }
                Ok(RunOutcome::Finished(value)) => {
                    return (Ok(value), host.steps_used(), sent);
                }
                Ok(RunOutcome::Suspended(_)) => panic!("an unexpected host call"),
                Err(error) => return (Err(error.code), host.steps_used(), sent),
            }
        }
    };
    let mut mixed = 0;
    for limit in (40_000..400_000).step_by(20_000) {
        let (own, own_steps, own_sent) = drive(limit, false);
        let (offloaded, steps, sent) = drive(limit, true);
        assert_eq!(own_sent, 0);
        assert_eq!(sent, 1, "limit {limit}");
        assert_eq!(offloaded, own, "limit {limit}");
        assert_eq!(steps, own_steps, "limit {limit}");
        if let Ok(Value::Int(value)) = &own {
            let value = value.to_i64().unwrap();
            if (1..10).contains(&value) {
                mixed += 1;
            }
        }
    }
    assert!(mixed > 0, "some limit let part of the items through");
}
