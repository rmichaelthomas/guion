//! Source syntax: brackets that span lines, constants, and default and named arguments. Each
//! program is compiled, written as an artifact and read back, then run by the interpreter, by
//! machine code and by the browser VM; all three must give the same transcript.

use guion_compiler::compile_project_with_roots;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn build(name: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("guion-source-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, source) in files {
        std::fs::write(dir.join(file), source).unwrap();
    }
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&repository().join("language/stdlib")),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{name} does not compile: {error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Text(String),
    Error(String),
}

fn native(artifact: &[u8], runtime: Runtime) -> Outcome {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut loaded = runtime
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match loaded.invoke("report", Vec::new()) {
        Ok(Value::Text(text)) => Outcome::Text(text.to_string()),
        Ok(other) => panic!("unexpected native value {other:?}"),
        Err(error) => Outcome::Error(error.code),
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
        Outcome::Error(response["code"].as_str().unwrap().to_owned())
    }
}

fn run(name: &str, files: &[(&str, &str)]) -> Outcome {
    let artifact = build(name, files);
    let interpreted = native(&artifact, Runtime::vm_only());
    assert_eq!(
        native(&artifact, Runtime::new()),
        interpreted,
        "{name}: machine code differs from the interpreter"
    );
    assert_eq!(
        browser(&artifact),
        interpreted,
        "{name}: the browser differs from the interpreter"
    );
    interpreted
}

/// The transcript of a program whose `report() -> Text` says what it saw.
fn text(name: &str, files: &[(&str, &str)]) -> String {
    match run(name, files) {
        Outcome::Text(text) => text,
        Outcome::Error(code) => panic!("{name}: failed with {code}"),
    }
}

fn program(body: &str) -> String {
    format!("{body}\nfn main() -> Int:\n    return 0\n")
}

#[test]
fn a_line_break_inside_brackets_is_only_space() {
    let source = program(
        "record Point:
    x: Int
    y: Int

fn add(
    a: Int,  # the first
    b: Int,
) -> Int:
    return (
a
        + b
    )

fn report() -> Text:
    let values: List[
        Int,
    ] = [
        1,

            # a comment of its own
  2,
    3,
    ]
    let names: Map[Text, Int,] = {
        \"a\": 1,
\t\"b\": 2,
    }
    var total = 0
    for i in range(
        3,
    ):
        set total += add(
            values[
                i
            ],
            names[\"b\"],
        )
    let p = Point(
        x = 1,
        y = 2,
    )
    if (total > 0
        and p.y == 2):
        return f\"{total} {add(p.x, p.y,)}\"
    return \"no\"
",
    );
    assert_eq!(text("brackets", &[("main.gu", &source)]), "12 3");
}
