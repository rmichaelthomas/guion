//! Source syntax at the command line: brackets that span lines, constants, and default and named
//! arguments, as `run`, `check`, `fmt`, `lint`, `lsp` and `repl` see them.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("guion-source-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(root)
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        self.feed(args, "")
    }

    fn feed(&self, args: &[&str], input: &str) -> (bool, String, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("guion starts");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `guion check` says about `source`: it must fail.
fn refused(name: &str, source: &str) -> String {
    let folder = Folder::new(name, &[("main.gu", source)]);
    let (passed, _, stderr) = folder.run(&["check", "main.gu"]);
    assert!(!passed, "{source} was accepted");
    stderr
}

#[test]
fn a_bracket_left_open_is_reported_where_it_opens() {
    let error = refused(
        "open-end",
        "fn main() -> Unit:\n    let a = (1 + 2\n    print(a)\n",
    );
    assert!(
        error.contains("main.gu:2:13: error[E_BRACKET_UNCLOSED]") && error.contains("`(`"),
        "{error}"
    );
    // A new statement inside the brackets says so, whatever the brackets that follow close.
    let error = refused(
        "open-statement",
        "fn main() -> Unit:\n    let a = [1, 2\n    let b = 3]\n    print(a)\n",
    );
    assert!(
        error.contains("main.gu:2:13: error[E_BRACKET_UNCLOSED]") && error.contains("line 3"),
        "{error}"
    );
    let error = refused(
        "mismatched",
        "fn main() -> Unit:\n    let a = [\n        1,\n    )\n",
    );
    assert!(
        error.contains("main.gu:2:13: error[E_BRACKET_MISMATCH]") && error.contains("line 4"),
        "{error}"
    );
}

#[test]
fn fmt_keeps_lines_inside_brackets_and_is_stable() {
    let source = "fn f(a:Int,\n  b :Int,\n)->Int:\n    return (a\n  -b\n        + - 1\n-\n2)\n\nfn main()->Unit:\n    let m={\n\"a\" :-1,# one\n        \"b\":\n  -2,\n    }\n    print(f\n    (1,2 , ))\n";
    let folder = Folder::new("fmt", &[("main.gu", source)]);
    let (passed, _, stderr) = folder.run(&["fmt", "main.gu"]);
    assert!(passed, "{stderr}");
    let once = folder.read("main.gu");
    assert_eq!(
        once,
        "fn f(a: Int,\n  b: Int,\n) -> Int:\n    return (a\n  - b\n        + -1\n-\n2)\n\nfn main() -> Unit:\n    let m = {\n\"a\": -1, # one\n        \"b\":\n  -2,\n    }\n    print(f\n    (1, 2,))\n"
    );
    let (passed, _, stderr) = folder.run(&["fmt", "main.gu"]);
    assert!(passed, "{stderr}");
    assert_eq!(folder.read("main.gu"), once);
    let (passed, _, stderr) = folder.run(&["run", "main.gu"]);
    assert!(passed, "{stderr}");
}

#[test]
fn lint_reads_a_statement_over_several_lines_as_one() {
    let folder = Folder::new(
        "lint",
        &[(
            "main.gu",
            "fn pair() -> List[Int]:\n    return [\n        1,\n        2,\n    ]\n\nfn main() -> Unit:\n    print(pair())\n",
        )],
    );
    let (passed, stdout, stderr) = folder.run(&["lint", "main.gu"]);
    assert!(passed, "{stdout}{stderr}");
    assert!(!stdout.contains("W_"), "{stdout}");
}

#[test]
fn doc_reads_parameters_written_over_several_lines() {
    let folder = Folder::new(
        "doc",
        &[(
            "main.gu",
            "pub fn area(\n    width: Int,\n    height: Int,\n) -> Int:\n    return width * height\n\nfn main() -> Unit:\n    print(area(2, 3))\n",
        )],
    );
    let (passed, stdout, stderr) = folder.run(&["doc", "main.gu"]);
    assert!(passed, "{stderr}");
    assert!(
        stdout.contains("area(width: Int, height: Int) -> Int"),
        "{stdout}"
    );
}

#[test]
fn the_repl_reads_on_while_a_bracket_is_open() {
    let folder = Folder::new("repl", &[]);
    let (_, stdout, stderr) = folder.feed(
        &["repl"],
        "let xs = [\n    1,\n    2,\n]\nlen(\n    xs\n)\nfn f(a: Int,\n  b: Int) -> Int:\n    return a + b\n\nf(1,\n2)\n:quit\n",
    );
    assert_eq!(stdout, "ok\n2 : Int\nok\n3 : Int\n", "{stderr}");
}

#[test]
fn the_language_server_formats_and_lists_declarations_written_over_several_lines() {
    let text = "fn area(\n    width: Int,\n    height: Int,\n) -> Int:\n    return width * height\n\nenum Shape:\n    Box(\n        side: Int,\n    )\n    Dot\n\nfn main() -> Unit:\n    print(area(1,\n2))\n";
    let folder = Folder::new("lsp", &[]);
    let mut input = String::new();
    let message = |value: guion_json::Value, input: &mut String| {
        let body = value.to_string();
        input.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    };
    let uri = format!("file://{}/main.gu", folder.0.display());
    message(
        guion_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": uri, "text": text}}}),
        &mut input,
    );
    message(
        guion_json::json!({"jsonrpc": "2.0", "id": 1, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 0}}}),
        &mut input,
    );
    message(
        guion_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 4}}}),
        &mut input,
    );
    message(
        guion_json::json!({"jsonrpc": "2.0", "method": "exit"}),
        &mut input,
    );
    let (_, stdout, stderr) = folder.feed(&["lsp"], &input);
    assert!(stdout.contains("\"diagnostics\":[]"), "{stdout}{stderr}");
    assert!(
        stdout.contains("fn area(width: Int, height: Int,) -> Int"),
        "{stdout}"
    );
    assert!(stdout.contains("\"label\":\"Box\""), "{stdout}");
    // A parameter on its own line is not a variant.
    assert!(!stdout.contains("\"label\":\"side\""), "{stdout}");
}
