//! The shipped browser page (`docs/browser.md`) is pinned to the code: its ABI version, each
//! limit in its table, and its host-operation statements are asserted here.

use guion_compiler::compile;
use guion_vm_wasm::*;
use std::fs;
use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn page() -> String {
    fs::read_to_string(repository().join("docs/browser.md")).expect("docs/browser.md exists")
}

#[test]
fn docs_browser_abi_version_matches_constant() {
    let page = page();
    let major = WASM_ABI_VERSION >> 16;
    let minor = WASM_ABI_VERSION & 0xffff;
    assert!(
        page.contains(&format!("ABI {major}.{minor}")),
        "page must name ABI {major}.{minor}"
    );
    assert!(
        page.contains(&format!("0x{major:04x}_{minor:04x}")),
        "page must show the packed value of guion_wasm_abi_version()"
    );
    assert!(page.contains("guion_wasm_abi_version"));
}

fn constants() -> Vec<(&'static str, usize)> {
    vec![
        ("MAX_ARTIFACT_BYTES", MAX_ARTIFACT_BYTES),
        ("MAX_REQUEST_BYTES", MAX_REQUEST_BYTES),
        ("MAX_RAISED_REQUEST_BYTES", MAX_RAISED_REQUEST_BYTES),
        ("MAX_RESPONSE_BYTES", MAX_RESPONSE_BYTES),
        ("MAX_RAISED_RESPONSE_BYTES", MAX_RAISED_RESPONSE_BYTES),
        ("MAX_BROWSER_STEPS", MAX_BROWSER_STEPS as usize),
        (
            "MAX_RAISED_BROWSER_STEPS",
            MAX_RAISED_BROWSER_STEPS as usize,
        ),
        ("MAX_OUTPUT_BYTES", MAX_OUTPUT_BYTES),
        ("MAX_ERROR_BYTES", MAX_ERROR_BYTES),
        ("MAX_BROWSER_ALLOCATION_BYTES", MAX_BROWSER_ALLOCATION_BYTES),
        (
            "MAX_RAISED_BROWSER_ALLOCATION_BYTES",
            MAX_RAISED_BROWSER_ALLOCATION_BYTES,
        ),
        ("MAX_LIVE_INPUTS", MAX_LIVE_INPUTS),
        ("MAX_INPUT_BUFFER_BYTES", MAX_INPUT_BUFFER_BYTES),
        ("MAX_LIVE_INPUT_BYTES", MAX_LIVE_INPUT_BYTES),
        ("MAX_WIRE_DEPTH", MAX_WIRE_DEPTH),
        ("MAX_WIRE_NODES", MAX_WIRE_NODES),
        ("MAX_RAISED_WIRE_NODES", MAX_RAISED_WIRE_NODES),
        ("MAX_WIRE_COLLECTION_ITEMS", MAX_WIRE_COLLECTION_ITEMS),
        (
            "MAX_RAISED_WIRE_COLLECTION_ITEMS",
            MAX_RAISED_WIRE_COLLECTION_ITEMS,
        ),
        ("MAX_WIRE_VALUE_BYTES", MAX_WIRE_VALUE_BYTES),
        ("MAX_RAISED_WIRE_VALUE_BYTES", MAX_RAISED_WIRE_VALUE_BYTES),
        ("MAX_WIRE_INTEGER_DIGITS", MAX_WIRE_INTEGER_DIGITS),
    ]
}

#[test]
fn docs_browser_limits_match_constants() {
    let page = page();
    let mut seen = Vec::new();
    for line in page.lines().filter(|line| line.starts_with('|')) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let Some(constant) = cells.iter().find_map(|cell| {
            cell.strip_prefix('`')
                .and_then(|cell| cell.strip_suffix('`'))
                .filter(|name| name.starts_with("MAX_"))
        }) else {
            continue;
        };
        let value = cells
            .iter()
            .find_map(|cell| {
                cell.split_whitespace()
                    .next()
                    .map(|word| word.replace(',', ""))
                    .and_then(|word| word.parse::<usize>().ok())
            })
            .unwrap_or_else(|| panic!("no numeric value in row: {line}"));
        let (_, expected) = *constants()
            .iter()
            .find(|(name, _)| *name == constant)
            .unwrap_or_else(|| panic!("table row for unknown constant {constant}"));
        assert_eq!(value, expected, "{constant} in docs/browser.md");
        seen.push(constant.to_string());
    }
    for (name, _) in constants() {
        assert!(
            seen.iter().any(|seen| seen == name),
            "docs/browser.md has no table row for {name}"
        );
    }
    // Every error code the table names must be one the code can return.
    for code in [
        "E_ABI_LIMIT",
        "R_STEP_LIMIT",
        "R_OUTPUT_LIMIT",
        "R_ALLOCATION_LIMIT",
    ] {
        assert!(page.contains(code), "table names {code}");
    }
}

#[test]
fn docs_name_r_host_unsupported_and_five_classes() {
    let page = page();
    assert!(page.contains("R_HOST_UNSUPPORTED"));
    assert!(page.contains("E_CAPABILITY_UNSUPPORTED"));
    for class in ["filesystem", "network", "database", "clock", "process"] {
        assert!(page.contains(class), "page names the {class} class");
    }
    // The statements are true: a host operation fails with the named code, and a granted
    // capability is refused.
    let artifact = compile(
        "fixture.gu",
        "fn main() -> Int:\n    let content = read_text(\"x\")\n    return 0\n",
    )
    .unwrap()
    .to_bytes()
    .unwrap();
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
    ))
    .unwrap();
    assert_eq!(response["code"], "R_HOST_UNSUPPORTED");
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":["x"]}"#,
    ))
    .unwrap();
    assert_eq!(response["code"], "E_CAPABILITY_UNSUPPORTED");
}

#[test]
fn function_values_and_higher_order_builtins_run_in_the_browser_vm() {
    let page = page();
    assert!(page.contains("map_list"));
    let run = |source: &str| -> guion_json::Value {
        let artifact = compile("fixture.gu", source).unwrap().to_bytes().unwrap();
        guion_json::from_slice(&execute_artifact_request(
            &artifact,
            br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
        ))
        .unwrap()
    };
    let direct = run(
        "fn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Int:\n    let f = double\n    return f(21)\n",
    );
    assert_eq!(direct["ok"], true, "{direct}");
    assert_eq!(direct["value"]["value"], "42");
    let mapped = run(
        "fn main() -> Int:\n    let k = 10\n    let scaled = map_list([1, 2], fn(x: Int) -> Int: x * k)\n    return scaled[1]\n",
    );
    assert_eq!(mapped["ok"], true, "{mapped}");
    assert_eq!(mapped["value"]["value"], "20");
    let sorted = run("fn main() -> Int:\n    return sort([3, 1, 2])[0]\n");
    assert_eq!(sorted["ok"], true, "{sorted}");
    assert_eq!(sorted["value"]["value"], "1");
}

#[test]
fn nested_functions_call_themselves_and_each_other_in_the_browser_vm() {
    let run = |source: &str| -> guion_json::Value {
        let artifact = compile("fixture.gu", source).unwrap().to_bytes().unwrap();
        guion_json::from_slice(&execute_artifact_request(
            &artifact,
            br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
        ))
        .unwrap()
    };
    let recursive = run(
        "fn main() -> Int:\n    let base = 100\n    fn total(n: Int) -> Int:\n        if n == 0:\n            return base\n        return n + total(n - 1)\n    return total(5)\n",
    );
    assert_eq!(recursive["ok"], true, "{recursive}");
    assert_eq!(recursive["value"]["value"], "115");
    let mutual = run(
        "fn main() -> Int:\n    let step = 2\n    fn is_even(n: Int) -> Bool:\n        if n == 0:\n            return true\n        return is_odd(n - 1)\n    fn is_odd(n: Int) -> Bool:\n        if n == 0:\n            return false\n        return is_even(n - 1)\n    if is_even(10) and is_odd(7):\n        return step\n    return 0\n",
    );
    assert_eq!(mutual["ok"], true, "{mutual}");
    assert_eq!(mutual["value"]["value"], "2");
    let forward = run(
        "fn main() -> Int:\n    let k = 10\n    fn first(n: Int) -> Int:\n        return second(n) + k\n    fn second(n: Int) -> Int:\n        return n + k\n    return first(1)\n",
    );
    assert_eq!(forward["ok"], true, "{forward}");
    assert_eq!(forward["value"]["value"], "21");
}

#[test]
fn agent_index_lists_browser_page() {
    let index: guion_json::Value =
        guion_json::from_slice(&fs::read(repository().join("docs/agents/index.json")).unwrap())
            .unwrap();
    assert_eq!(index["documents"]["browser"], "docs/browser.md");
    assert!(repository().join("docs/browser.md").is_file());
}

#[test]
fn parallel_map_and_tasks_run_in_the_browser_vm_on_one_thread() {
    let artifact = compile(
        "fixture.gu",
        "fn k(x: Int) -> Int:\n    return 0 - x\n\nfn main() -> Int:\n    match parallel_map([1, 2], k, 2):\n        Ok(values):\n            return values[1]\n        Err(e):\n            return 0\n",
    )
    .unwrap()
    .to_bytes()
    .unwrap();
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
    ))
    .unwrap();
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["value"]["value"], "-2");
    let page = page();
    assert!(page.contains("R_DEADLOCK"));
    assert!(page.contains("virtual"));
}

#[test]
fn output_past_the_ceiling_is_r_output_limit() {
    let artifact = compile(
        "fixture.gu",
        "fn main() -> Int:\n    var t = \"xxxxxxxxxxxxxxxx\"\n    var i = 0\n    while i < 13:\n        set t = t + t\n        set i = i + 1\n    print(t)\n    return 0\n",
    )
    .unwrap()
    .to_bytes()
    .unwrap();
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        &artifact,
        br#"{"abi":{"major":1,"minor":0},"entry":"main","arguments":[],"capabilities":[]}"#,
    ))
    .unwrap();
    assert_eq!(response["code"], "R_OUTPUT_LIMIT");
}
