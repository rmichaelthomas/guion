//! A document-sized workload through the browser ABI. This is a stand-in for a real consumer
//! (a web view running Guion against whole documents), not one: its job is to put measured
//! numbers behind the `limits.allowRaisedSizes` ceilings, as the beacon receipt check did for
//! `allowRaisedSteps`. Three generated documents, from a letter to a book, run a find-and-replace
//! program; each run's edits are checked against the same replacement computed here in Rust.

use guion_compiler::compile_project_with_roots;
use guion_vm_wasm::*;
use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn artifact() -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("guion-vm-wasm-document-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("main.gu"),
        include_str!("fixtures/document_transform.gu"),
    )
    .unwrap();
    let stdlib = repository().join("language/stdlib");
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("document_transform does not compile: {error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

const TERM: &str = "quarterly";
const REPLACEMENT: &str = "annual";

/// A document of `paragraphs` paragraphs of about `bytes_each` bytes; every third holds `TERM`.
fn document(paragraphs: usize, bytes_each: usize) -> serde_json::Value {
    let filler = "The committee reviewed the figures and agreed on the next steps. ";
    let items: Vec<_> = (0..paragraphs)
        .map(|index| {
            let mut text = String::new();
            if index % 3 == 0 {
                text.push_str("Our quarterly plan: ");
            }
            while text.len() < bytes_each {
                text.push_str(filler);
            }
            if index % 3 == 0 {
                text.push_str("See the quarterly summary.");
            }
            serde_json::json!({"id": format!("p{index}"), "text": text})
        })
        .collect();
    serde_json::json!({ "paragraphs": items })
}

fn expected_edits(document: &serde_json::Value) -> serde_json::Value {
    let edits: Vec<_> = document["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|paragraph| {
            let text = paragraph["text"].as_str().unwrap();
            text.contains(TERM).then(|| {
                serde_json::json!({
                    "id": paragraph["id"],
                    "text": text.replace(TERM, REPLACEMENT),
                })
            })
        })
        .collect();
    serde_json::Value::Array(edits)
}

struct Run {
    request_bytes: usize,
    response_bytes: usize,
    response: serde_json::Value,
}

fn run(artifact: &[u8], document: &serde_json::Value, limits: serde_json::Value) -> Run {
    let request = serde_json::json!({
        "abi": {"major": 1, "minor": 0},
        "entry": "find_replace",
        "arguments": [
            {"type": "Json", "value": document},
            {"type": "Text", "value": TERM},
            {"type": "Text", "value": REPLACEMENT},
        ],
        "capabilities": [],
        "limits": limits,
    })
    .to_string();
    let response = execute_artifact_request(artifact, request.as_bytes());
    Run {
        request_bytes: request.len(),
        response_bytes: response.len(),
        response: serde_json::from_slice(&response).unwrap(),
    }
}

fn report(case: &str, option: &str, run: &Run, artifact: &[u8]) {
    let outcome = if run.response["ok"] == true {
        "ok".to_string()
    } else {
        format!(
            "{}: {}",
            run.response["code"].as_str().unwrap_or("?"),
            run.response["message"].as_str().unwrap_or("")
        )
    };
    println!(
        "| {case} | {option} | {outcome} | {} | {} | {} | {} |",
        run.request_bytes,
        run.response_bytes,
        run.response["steps"]
            .as_u64()
            .map_or("-".to_string(), |s| s.to_string()),
        artifact.len()
    );
}

fn assert_edits(run: &Run, document: &serde_json::Value) {
    assert_eq!(run.response["ok"], true, "{}", run.response);
    assert_eq!(run.response["value"]["type"], "Json");
    assert_eq!(run.response["value"]["value"], expected_edits(document));
}

#[test]
fn document_sized_inputs_through_the_browser_abi() {
    let artifact = artifact();
    let raised = serde_json::json!({"steps": MAX_RAISED_BROWSER_STEPS, "allowRaisedSteps": true, "allowRaisedSizes": true});
    println!(
        "| Case | Option | Outcome | Request bytes | Response bytes | Steps | Artifact bytes |"
    );
    println!("|---|---|---|---:|---:|---:|---:|");

    // Letter: about 12 KB in 40 paragraphs. Runs with no option at all.
    let letter = document(40, 300);
    let plain = run(&artifact, &letter, serde_json::json!({}));
    report("Letter", "none", &plain, &artifact);
    assert_edits(&plain, &letter);

    // Report: about 600 KB in 1,500 paragraphs. Refused by default, runs with the options.
    let report_doc = document(1_500, 400);
    let refused = run(&artifact, &report_doc, serde_json::json!({}));
    report("Report", "none", &refused, &artifact);
    assert_eq!(refused.response["code"], "E_ABI_LIMIT");
    let sizes_only = run(
        &artifact,
        &report_doc,
        serde_json::json!({"allowRaisedSizes": true}),
    );
    report("Report", "allowRaisedSizes", &sizes_only, &artifact);
    let raised_run = run(&artifact, &report_doc, raised.clone());
    report(
        "Report",
        "allowRaisedSizes + allowRaisedSteps",
        &raised_run,
        &artifact,
    );
    assert_edits(&raised_run, &report_doc);
    if sizes_only.response["ok"] == true {
        assert_edits(&sizes_only, &report_doc);
    } else {
        assert_eq!(sizes_only.response["code"], "R_STEP_LIMIT");
    }

    // Book: about 5 MB in 12,000 paragraphs, with both options. Every wire ceiling admits it,
    // but the document is one `Json` value of about 5.9 MB, and the VM's own limit on one text
    // or JSON value (`VmLimits::max_text_bytes`, 1,000,000 bytes, the native default) refuses it
    // at the boundary, before the program takes a step. The browser is not looser than the VM.
    let book = document(12_000, 420);
    let book_run = run(&artifact, &book, raised);
    report(
        "Book",
        "allowRaisedSizes + allowRaisedSteps",
        &book_run,
        &artifact,
    );
    assert!(book_run.request_bytes <= MAX_RAISED_REQUEST_BYTES);
    assert_eq!(book_run.response["ok"], false);
    assert_eq!(book_run.response["code"], "R_TEXT_LIMIT");
    assert_eq!(book_run.response["steps"], 0);
}
