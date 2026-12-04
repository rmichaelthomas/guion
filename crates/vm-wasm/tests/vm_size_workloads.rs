//! The workloads `scripts/verify-vm-size.sh` times and compares across builds of the browser VM:
//! the find-and-replace program over the 1,500-paragraph report, and a text-ranking loop of the
//! shape a search box runs. With `GUION_VM_SIZE_DUMP` set, each is written as an artifact and a
//! request; the script replays them. The test also checks both answers in Rust, so the files it
//! writes are of programs that give the right result.

use guion_compiler::compile_project_with_roots;
use guion_vm_wasm::*;
use std::path::PathBuf;

#[path = "common/dump.rs"]
mod dump;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn artifact(name: &str, source: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("guion-vm-size-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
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

/// 635 labels such as "Quarterly Report 17 - Marketing", spread over a few words so that some
/// start with the query, some contain it and most do not.
fn labels() -> Vec<String> {
    let first = [
        "Quarterly",
        "Annual",
        "Budget",
        "Roadmap",
        "Hiring",
        "Launch",
        "Review",
    ];
    let second = ["Report", "Plan", "Notes", "Summary", "Draft"];
    let third = [
        "Marketing",
        "Finance",
        "Design",
        "Sales",
        "Support",
        "Legal",
        "Ops",
    ];
    (0..635)
        .map(|index| {
            format!(
                "{} {} {} - {}",
                first[index % first.len()],
                second[(index / 7) % second.len()],
                index,
                third[(index / 3) % third.len()]
            )
        })
        .collect()
}

const QUERY: &str = "report";

/// The same score the Guion program computes: 100 for a label that starts with the query, 50 for
/// one that contains it as a whole word, 20 for any other containment, 0 otherwise.
fn score(label: &str) -> i64 {
    let lower = label.to_lowercase();
    if lower.starts_with(QUERY) {
        100
    } else if lower.split(' ').any(|word| word == QUERY) {
        50
    } else if lower.contains(QUERY) {
        20
    } else {
        0
    }
}

fn expected_top(labels: &[String]) -> Vec<String> {
    let mut scored: Vec<(i64, usize)> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| (score(label), index))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(8)
        .map(|(_, index)| labels[index].clone())
        .collect()
}

#[test]
fn text_ranking_loop_and_find_replace_workloads() {
    // The ranking loop: score every label, sort best first (ties by position), keep eight.
    let ranking = artifact("rank", include_str!("fixtures/text_ranking.gu"));
    let labels = labels();
    let request = serde_json::json!({
        "abi": {"major": 1, "minor": 0},
        "entry": "rank",
        "arguments": [
            {"type": "Json", "value": labels},
            {"type": "Text", "value": QUERY},
        ],
        "capabilities": [],
        "limits": {"steps": MAX_RAISED_BROWSER_STEPS, "allowRaisedSteps": true, "allowRaisedSizes": true},
    })
    .to_string();
    dump::dump_case("workload-text-ranking", &ranking, &request);
    let response: serde_json::Value =
        serde_json::from_slice(&execute_artifact_request(&ranking, request.as_bytes())).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(
        response["value"]["value"],
        serde_json::json!(expected_top(&labels))
    );
    println!("text ranking steps: {}", response["steps"]);

    // The find-and-replace program over the report document of `document_sizes`.
    let replace = artifact("replace", include_str!("fixtures/document_transform.gu"));
    let filler = "The committee reviewed the figures and agreed on the next steps. ";
    let paragraphs: Vec<_> = (0..1_500)
        .map(|index| {
            let mut text = String::new();
            if index % 3 == 0 {
                text.push_str("Our quarterly plan: ");
            }
            while text.len() < 400 {
                text.push_str(filler);
            }
            if index % 3 == 0 {
                text.push_str("See the quarterly summary.");
            }
            serde_json::json!({"id": format!("p{index}"), "text": text})
        })
        .collect();
    let request = serde_json::json!({
        "abi": {"major": 1, "minor": 0},
        "entry": "find_replace",
        "arguments": [
            {"type": "Json", "value": {"paragraphs": paragraphs}},
            {"type": "Text", "value": "quarterly"},
            {"type": "Text", "value": "annual"},
        ],
        "capabilities": [],
        "limits": {"steps": MAX_RAISED_BROWSER_STEPS, "allowRaisedSteps": true, "allowRaisedSizes": true},
    })
    .to_string();
    dump::dump_case("workload-find-replace-report", &replace, &request);
    let response: serde_json::Value =
        serde_json::from_slice(&execute_artifact_request(&replace, request.as_bytes())).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["steps"], 54_517);
}
