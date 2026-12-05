//! The `plots` package in the browser VM. Every golden chart is compiled with the package source,
//! run through the wasm ABI and through the native runtime, and the two must produce the same
//! bytes as the file in `packages/plots/fixtures`: the SVG does not depend on the platform.

use guion_compiler::compile_project_with_roots;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// `packages/plots/golden.gu` compiled with the package source.
fn plots_artifact() -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("guion-vm-wasm-plots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = repository().join("packages/plots");
    copy_dir(&package.join("src"), &dir.join("src"));
    std::fs::copy(package.join("golden.gu"), dir.join("golden.gu")).unwrap();
    let stdlib = repository().join("language/stdlib");
    let artifact = compile_project_with_roots(
        &dir.join("golden.gu"),
        &dir,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .expect("plots program compiles");
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

const CHARTS: [&str; 12] = [
    "line_two_series",
    "line_with_gap",
    "scatter",
    "bars",
    "bars_grouped_negative",
    "histogram",
    "box",
    "log_y",
    "time_x",
    "escaped_title",
    "single_point",
    "constant_series",
];

/// The step budget the page asks for: the dearest chart (the scatter) takes 88,182 steps.
const STEP_BUDGET: u64 = 1_000_000;

fn browser_chart(artifact: &[u8], name: &str) -> (String, u64) {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": "chart_text",
        "arguments": [{"type": "Text", "value": name}], "capabilities": [],
        "limits": {"steps": STEP_BUDGET, "allowRaisedSteps": true},
    });
    let response = execute_artifact_request(artifact, request.to_string().as_bytes());
    let response: guion_json::Value = guion_json::from_slice(&response).unwrap();
    assert_eq!(response["ok"], true, "{name}: {response}");
    (
        response["value"]["value"].as_str().unwrap().to_owned(),
        response["steps"].as_u64().unwrap(),
    )
}

fn native_chart(artifact: &[u8], name: &str) -> String {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut runtime = Runtime::new()
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match runtime.invoke("chart_text", vec![Value::Text(name.into())]) {
        Ok(Value::Text(text)) => text.to_string(),
        other => panic!("native chart gave {other:?}"),
    }
}

#[test]
fn browser_and_native_draw_the_same_bytes() {
    let artifact = plots_artifact();
    for name in CHARTS {
        let golden = std::fs::read_to_string(
            repository().join(format!("packages/plots/fixtures/{name}.svg")),
        )
        .unwrap();
        // The fixture is the program's printed output, so it ends with the line `print` adds.
        let expected = golden
            .strip_suffix('\n')
            .expect("fixture ends in a newline");
        let (browser, steps) = browser_chart(&artifact, name);
        eprintln!("{name}: {steps} steps, {} bytes", browser.len());
        assert_eq!(
            browser, expected,
            "{name} in the browser differs from its golden file"
        );
        assert_eq!(
            native_chart(&artifact, name),
            browser,
            "{name}: native differs from browser"
        );
    }
}
