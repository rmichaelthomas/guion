//! `json_stringify_ascii` and `json_stringify_with`: the options of Python's `json.dumps`. The
//! expected text was written by `json.dumps(..., sort_keys=True)` in Python 3.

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
    String::from_utf8(output.stdout).unwrap()
}

const PROGRAM: &str = r#"import "std:json"

fn main() -> Int:
    let doc = unwrap(json_parse("{\"b\":[1,2.5,\"é\\n日\",\"😀\"],\"a\":{\"k\":\"x,y:z\"},\"e\":{}}"))
    print(json_stringify_ascii(doc))
    print(json_stringify_with(doc, None, false, true, ", ", ": "))
    print(json_stringify_with(doc, None, true, true, ", ", ": "))
    print(json_stringify_with(doc, Some(2), true, true, ",", ": "))
    return 0
"#;

#[test]
fn the_options_write_what_python_json_dumps_writes() {
    let text = stdout_of("json-dumps-options", PROGRAM);
    let expected = concat!(
        r#"{"a":{"k":"x,y:z"},"b":[1,2.5,"\u00e9\n\u65e5","\ud83d\ude00"],"e":{}}"#,
        "\n",
        r#"{"a": {"k": "x,y:z"}, "b": [1, 2.5, "é\n日", "😀"], "e": {}}"#,
        "\n",
        r#"{"a": {"k": "x,y:z"}, "b": [1, 2.5, "\u00e9\n\u65e5", "\ud83d\ude00"], "e": {}}"#,
        "\n",
        "{\n  \"a\": {\n    \"k\": \"x,y:z\"\n  },\n  \"b\": [\n    1,\n    2.5,\n    \"\\u00e9\\n\\u65e5\",\n    \"\\ud83d\\ude00\"\n  ],\n  \"e\": {}\n}\n",
    );
    assert_eq!(text, expected);
}

const FIXTURE_PROGRAM: &str = r#"import "std:json"
import "std:types"

fn check(index: Int, case: Json, got: Text) -> Int:
    let expected = json_as_text(json_get(case, "expected"))
    if got == expected:
        return 0
    print("case " + int_to_text(index) + " differs")
    print("  want " + expected)
    print("  got  " + got)
    return 1

fn main() -> Int:
    let fixture = unwrap(json_parse(unwrap(read_text("python-dumps.json"))))
    let cases = json_get(fixture, "cases")
    var failures = 0
    var checked = 0
    for index in range(0, json_len(cases)):
        let case = json_index(cases, index)
        let source = json_as_text(json_get(case, "source"))
        let ascii_only = json_as_bool(json_get(case, "ascii_only"))
        let sort_keys = json_as_bool(json_get(case, "sort_keys"))
        let item = json_as_text(json_get(case, "item_separator"))
        let key = json_as_text(json_get(case, "key_separator"))
        var indent: Option[Int] = None
        if not json_is_null(json_get(case, "indent")):
            set indent = Some(json_as_int(json_get(case, "indent")))
        let written = unwrap(json_reformat(source, indent, ascii_only, sort_keys, item, key))
        set failures = failures + check(index, case, written)
        let value = unwrap(json_parse(source))
        set failures = failures + check(index, case, json_stringify_with(value, indent, ascii_only, sort_keys, item, key))
        set checked = checked + 1
    let built = json_get(fixture, "built")
    for index in range(0, json_len(built)):
        let case = json_index(built, index)
        let ascii_only = json_as_bool(json_get(case, "ascii_only"))
        let sort_keys = json_as_bool(json_get(case, "sort_keys"))
        let item = json_as_text(json_get(case, "item_separator"))
        let key = json_as_text(json_get(case, "key_separator"))
        var indent: Option[Int] = None
        if not json_is_null(json_get(case, "indent")):
            set indent = Some(json_as_int(json_get(case, "indent")))
        var object = unwrap(json_parse("{}"))
        let steps = json_get(case, "steps")
        for step in range(0, json_len(steps)):
            let pair = json_index(steps, step)
            set object = json_set(object, json_as_text(json_index(pair, 0)), unwrap(json_parse(json_as_text(json_index(pair, 1)))))
        set failures = failures + check(index, case, json_stringify_with(object, indent, ascii_only, sort_keys, item, key))
        let want = json_get(case, "keys_in_order")
        let got = unwrap(json_keys_ordered(object))
        if len(got) != json_len(want):
            print("built " + int_to_text(index) + " key count differs")
            set failures = failures + 1
        else:
            for position in range(0, len(got)):
                if got[position] != json_as_text(json_index(want, position)):
                    print("built " + int_to_text(index) + " key order differs")
                    set failures = failures + 1
        set checked = checked + 1
    print("checked " + int_to_text(checked) + " failures " + int_to_text(failures))
    return failures
"#;

#[test]
fn the_python_dumps_fixture_matches_through_the_built_ins() {
    let scratch = Scratch::new("json-dumps-fixture");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../evaluation/development/json/fixtures/python-dumps.json"),
        scratch.0.join("python-dumps.json"),
    )
    .unwrap();
    std::fs::write(scratch.0.join("main.gu"), FIXTURE_PROGRAM).unwrap();
    let output = guion(
        &scratch,
        &["run", "--file-root", ".", "--no-prompt", "main.gu"],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("failures 0"),
        "stdout: {}\nstderr: {}",
        &stdout[..stdout.len().min(2000)],
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn reformat_keeps_the_source_order_and_reports_what_json_parse_reports() {
    let text = stdout_of(
        "json-reformat",
        r#"import "std:json"

fn show(result: Result[Text, JsonError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return json_error_code(problem) + " " + json_error_message(problem)

fn main() -> Int:
    print(show(json_reformat("{\"b\":1,\"a\":{\"z\":[],\"y\":{}}}", Some(2), false, false, ",", ": ")))
    print(show(json_reformat("{\"b\":1,\"a\":2}", None, false, true, ",", ":")))
    print(show(json_reformat("{\"a\":1,\"a\":2}", None, false, false, ",", ":")))
    print(show(json_reformat("[1,", None, false, false, ",", ":")))
    return 0
"#,
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "{");
    assert_eq!(lines[1], "  \"b\": 1,");
    assert_eq!(lines[2], "  \"a\": {");
    assert!(text.contains("{\"a\":2,\"b\":1}\n"), "{text}");
    assert!(text.contains("R_JSON_DUPLICATE_KEY"), "{text}");
    assert!(text.contains("R_JSON_PARSE"), "{text}");
}

#[test]
fn an_indent_outside_zero_to_sixteen_is_the_indent_fault() {
    let scratch = Scratch::new("json-indent-fault");
    let output = run(
        &scratch,
        r#"import "std:json"

fn main() -> Int:
    print(json_stringify_with(json_null(), Some(17), false, true, ",", ": "))
    return 0
"#,
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("R_JSON_INDENT"));
}
