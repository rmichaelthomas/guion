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
    print(json_stringify_with(doc, None, false, ", ", ": "))
    print(json_stringify_with(doc, None, true, ", ", ": "))
    print(json_stringify_with(doc, Some(2), true, ",", ": "))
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
