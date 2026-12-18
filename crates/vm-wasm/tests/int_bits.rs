//! The integer bit operations on random operands: the transcript Python's own `int` gives, the
//! native runtime and the browser VM must all agree, line for line.

use guion_compiler::compile;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::PathBuf;
use std::process::Command;

fn generate(seed: u32, per_function: u32) -> (String, String) {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../cli/tests/fixtures/bits/gen_bits.py");
    let output = Command::new("python3")
        .arg(script)
        .args([seed.to_string(), per_function.to_string()])
        .output()
        .expect("python3 runs");
    assert!(output.status.success());
    let parsed: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    (
        parsed["program"].as_str().unwrap().to_owned(),
        parsed["expected"].as_str().unwrap().to_owned(),
    )
}

fn native(artifact: &[u8], entry: &str) -> String {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut runtime = Runtime::new()
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match runtime.invoke(entry, Vec::new()) {
        Ok(Value::Text(text)) => text.to_string(),
        other => panic!("native: {other:?}"),
    }
}

fn browser(artifact: &[u8], entry: &str) -> String {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": entry, "arguments": [],
        "capabilities": [], "limits": {"steps": 50_000_000u64, "allowRaisedSteps": true},
    });
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        artifact,
        request.to_string().as_bytes(),
    ))
    .unwrap();
    assert_eq!(response["ok"], true, "{response:?}");
    response["value"]["value"].as_str().unwrap().to_owned()
}

#[test]
fn random_bit_operations_agree_with_python_in_both_runtimes() {
    // The generator groups 60 calls to a `part_N` function; each part is one transcript.
    for seed in [11, 12, 13] {
        let (program, expected) = generate(seed, 120);
        let artifact = compile("bits.gu", &program)
            .expect("program compiles")
            .to_bytes()
            .unwrap();
        let lines: Vec<&str> = expected.lines().collect();
        for (index, chunk) in lines.chunks(60).enumerate() {
            let want = format!("{}\n", chunk.join("\n"));
            let entry = format!("part_{index}");
            assert_eq!(
                native(&artifact, &entry),
                want,
                "native, seed {seed}, {entry}"
            );
            assert_eq!(
                browser(&artifact, &entry),
                want,
                "browser, seed {seed}, {entry}"
            );
        }
    }
}
