//! `json_keys_in_order` (artifact format 93): the top-level keys of the JSON object a text writes,
//! in the order the text writes them.

#[path = "common/older_ops.rs"]
mod older_ops;

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn run(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    guion(scratch, &["run", "main.gu"])
}

fn stdout_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    let output = run(&scratch, source);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Builds `source` to a `.gub`, checks it carries `op` at the current format, and checks that
/// the same artifact stamped one format below `first_format` is `E_ARTIFACT_VERSION` on write and
/// on read, while artifacts without the operation still load.
fn assert_old_format_rejects(
    name: &str,
    source: &str,
    first_format: u32,
    has_op: fn(&guion_model::Op) -> bool,
) {
    use guion_model::Artifact;
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let built = scratch.0.join("main.gub");
    let output = guion(
        &scratch,
        &["build", "main.gu", "--output", built.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
    assert!(artifact.format_version >= first_format);
    assert!(artifact
        .functions
        .iter()
        .any(|function| function.code.iter().any(|i| has_op(&i.op))));
    let previous = first_format - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

fn program(body: &str) -> String {
    format!(
        "import \"std:json\"\nimport \"std:text\"\nimport \"std:types\"\n\nfn keys_of(text: Text) -> Text:\n    match json_keys_in_order(text):\n        Ok(keys):\n            return \"[\" + text_join(keys, \"|\") + \"]\"\n        Err(problem):\n            return json_error_code(problem) + \": \" + json_error_message(problem)\n\nfn main() -> Int:\n{body}    return 0\n"
    )
}

#[test]
fn keys_come_back_in_the_order_the_text_writes_them() {
    let out = stdout_of(
        "kio-order",
        &program(
            "    let text = \"{\\\"b\\\":1,\\\"a\\\":2,\\\"B\\\":3,\\\"\\u{00e9}\\\":4,\\\"aa\\\":5}\"\n    print(keys_of(text))\n    print(json_stringify(unwrap(json_parse(text))))\n    match json_keys(unwrap(json_parse(text))):\n        Ok(sorted):\n            print(text_join(sorted, \"|\"))\n        Err(problem):\n            print(json_error_code(problem))\n    print(keys_of(\"{}\"))\n    print(keys_of(\" \\n{ \\\"z\\\" : 1 ,\\n \\\"y\\\":2 }\\t\"))\n",
        ),
    );
    assert_eq!(
        out,
        "[b|a|B|\u{00e9}|aa]\n{\"B\":3,\"a\":2,\"aa\":5,\"b\":1,\"\u{00e9}\":4}\nB|a|aa|b|\u{00e9}\n[]\n[z|y]\n"
    );
}

#[test]
fn nested_values_and_text_that_looks_like_structure_do_not_confuse_the_scan() {
    let out = stdout_of(
        "kio-nested",
        &program(
            "    print(keys_of(\"{\\\"z\\\":{\\\"b\\\":1,\\\"a\\\":[{\\\"q\\\":2},3]},\\\"m\\\":\\\"},{\\\\\\\"k\\\\\\\":\\\",\\\"a\\\":[[],{}],\\\"n\\\":null}\"))\n",
        ),
    );
    assert_eq!(out, "[z|m|a|n]\n");
}

#[test]
fn escaped_keys_are_decoded() {
    let out = stdout_of(
        "kio-escapes",
        &program(
            "    match json_keys_in_order(\"{\\\"b\\\\\\\"q\\\":1,\\\"line\\\\nbreak\\\":2,\\\"\\\":3,\\\"\\\\u00e9\\\":4,\\\"$serde_json::private::Number\\\":5,\\\"a\\\":6}\"):\n        Ok(keys):\n            print(len(keys))\n            for key in keys:\n                print(len(key))\n        Err(problem):\n            print(json_error_code(problem))\n",
        ),
    );
    assert_eq!(out, "6\n3\n10\n0\n1\n28\n1\n");
}

#[test]
fn errors_are_those_of_json_parse_and_a_non_object_is_a_type_error() {
    let out = stdout_of(
        "kio-errors",
        &program(
            "    print(keys_of(\"{\\\"a\\\":1,\\\"a\\\":2}\"))\n    print(keys_of(\"{\\\"a\\\":\"))\n    print(keys_of(\"\"))\n    print(keys_of(\"[1]\"))\n    print(keys_of(\"3\"))\n    print(keys_of(\"null\"))\n    print(keys_of(\"\\\"x\\\"\"))\n    print(keys_of(\"true\"))\n    print(keys_of(\"{\\\"a\\\":{\\\"b\\\":1,\\\"b\\\":2}}\"))\n    print(keys_of(\"{} {}\"))\n",
        ),
    );
    let expected = [
        "R_JSON_DUPLICATE_KEY: JSON object contains duplicate key `a`",
        "R_JSON_PARSE: EOF while parsing a value at line 1 column 5",
        "R_JSON_PARSE: EOF while parsing a value at line 1 column 0",
        "R_JSON_TYPE: json_keys_in_order expects a JSON object, found array",
        "R_JSON_TYPE: json_keys_in_order expects a JSON object, found number",
        "R_JSON_TYPE: json_keys_in_order expects a JSON object, found null",
        "R_JSON_TYPE: json_keys_in_order expects a JSON object, found string",
        "R_JSON_TYPE: json_keys_in_order expects a JSON object, found boolean",
        "R_JSON_DUPLICATE_KEY: JSON object contains duplicate key `b`",
        "R_JSON_PARSE: trailing characters at line 1 column 4",
    ]
    .join("\n")
        + "\n";
    assert_eq!(out, expected);
}

#[test]
fn many_keys_keep_their_order() {
    let out = stdout_of(
        "kio-many",
        &program(
            "    var text = \"{\"\n    var i = 0\n    while i < 300:\n        if i > 0:\n            set text = text + \",\"\n        set text = text + \"\\\"k\" + int_to_text(299 - i) + \"\\\":\" + int_to_text(i)\n        set i = i + 1\n    set text = text + \"}\"\n    match json_keys_in_order(text):\n        Ok(keys):\n            print(len(keys))\n            print(keys[0] + \" \" + keys[1] + \" \" + keys[299])\n        Err(problem):\n            print(json_error_code(problem))\n",
        ),
    );
    assert_eq!(out, "300\nk299 k298 k0\n");
}

#[test]
fn old_format_rejects_json_keys_in_order() {
    assert_old_format_rejects(
        "kio-old",
        "import \"std:json\"\n\nfn main() -> Int:\n    match json_keys_in_order(\"{}\"):\n        Ok(keys):\n            print(len(keys))\n        Err(problem):\n            print(json_error_code(problem))\n    return 0\n",
        93,
        |op| matches!(op, guion_model::Op::JsonKeysInOrder),
    );
}

#[test]
fn doc_lists_json_keys_in_order() {
    let scratch = Scratch::new("kio-doc");
    let output = guion(&scratch, &["doc", "std:json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("json_keys_in_order(source: Text) -> Result[List[Text], JsonError]"),
        "{text}"
    );
}

/// Format 106 added a label count to every record field. A test that patches an older format
/// number into a current artifact's header first re-encodes the body at format 105, the layout
/// the older formats share, so only the instruction gate it tests can refuse it.
fn before_labels(bytes: &[u8]) -> Vec<u8> {
    let mut artifact = guion_model::Artifact::from_bytes(bytes).expect("a current artifact");
    older_ops::replace_newer_ops(&mut artifact);
    artifact.format_version = 105;
    artifact
        .to_bytes()
        .expect("no labels and nothing newer than format 105")
}
