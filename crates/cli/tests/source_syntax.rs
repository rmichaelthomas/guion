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
    assert!(!stderr.contains("W_"), "{stdout}{stderr}");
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

#[test]
fn a_constant_is_not_assigned_declared_twice_or_computed_by_a_call() {
    for (name, source, code, part) in [
        (
            "var",
            "var COUNT = 1\n\nfn main() -> Unit:\n    print(COUNT)\n",
            "E_VAR_TOP_LEVEL",
            "main.gu:1:1",
        ),
        (
            "call",
            "let SIZE = len([1])\n\nfn main() -> Unit:\n    print(SIZE)\n",
            "E_CONST_VALUE",
            "`len`",
        ),
        (
            "function-value",
            "fn f() -> Int:\n    return 1\n\nlet F = f\n\nfn main() -> Unit:\n    print(1)\n",
            "E_CONST_VALUE",
            "`f`",
        ),
        (
            "lambda",
            "let F = fn(x: Int) -> Int: x\n\nfn main() -> Unit:\n    print(1)\n",
            "E_CONST_VALUE",
            "function",
        ),
        (
            "order",
            "let A = B + 1\nlet B = 2\n\nfn main() -> Unit:\n    print(A)\n",
            "E_CONST_ORDER",
            "`B`",
        ),
        (
            "itself",
            "let A = A + 1\n\nfn main() -> Unit:\n    print(A)\n",
            "E_CONST_ORDER",
            "`A`",
        ),
        (
            "assign",
            "let A = 1\n\nfn main() -> Unit:\n    set A = 2\n",
            "E_ASSIGN_IMMUTABLE",
            "`A` is a constant",
        ),
        (
            "assign-field",
            "record P:\n    x: Int\n\nlet A = P(1)\n\nfn main() -> Unit:\n    set A.x = 2\n",
            "E_ASSIGN_IMMUTABLE",
            "`A` is a constant",
        ),
        (
            "call-it",
            "let A = 1\n\nfn main() -> Unit:\n    print(A())\n",
            "E_NAME_UNKNOWN",
            "`A` is a constant",
        ),
        (
            "twice",
            "let A = 1\nlet A = 2\n\nfn main() -> Unit:\n    print(A)\n",
            "E_NAME_DUPLICATE",
            "main.gu:2",
        ),
        (
            "function",
            "fn A() -> Int:\n    return 1\n\nlet A = 2\n\nfn main() -> Unit:\n    print(1)\n",
            "E_NAME_DUPLICATE",
            "`A`",
        ),
        (
            "record",
            "record A:\n    x: Int\n\nlet A = 2\n\nfn main() -> Unit:\n    print(1)\n",
            "E_NAME_DUPLICATE",
            "`A`",
        ),
        (
            "variant",
            "enum E:\n    A\n\nlet A = 2\n\nfn main() -> Unit:\n    print(1)\n",
            "E_ENUM_VARIANT_NAME",
            "`A`",
        ),
        (
            "type",
            "let A: Text = 2\n\nfn main() -> Unit:\n    print(1)\n",
            "E_TYPE",
            "main.gu:1",
        ),
        (
            "empty",
            "let A = []\n\nfn main() -> Unit:\n    print(1)\n",
            "E_",
            "main.gu:1",
        ),
    ] {
        let error = refused(&format!("const-{name}"), source);
        assert!(
            error.contains(code) && error.contains(part),
            "{name}: {error}"
        );
    }
}

#[test]
fn constants_are_exported_as_functions_are() {
    let files = [
        ("a.gu", "pub let SIZE = 1\nlet SECRET = 2\n"),
        ("b.gu", "pub let SIZE = 3\n"),
        (
            "private.gu",
            "import \"a.gu\"\n\nfn main() -> Unit:\n    print(SECRET)\n",
        ),
        (
            "both.gu",
            "import \"a.gu\"\nimport \"b.gu\"\n\nfn main() -> Unit:\n    print(SIZE)\n",
        ),
        (
            "own.gu",
            "import \"a.gu\"\nimport \"b.gu\"\n\nlet SIZE = 9\n\nfn main() -> Unit:\n    print(SIZE)\n",
        ),
        (
            "f.gu",
            "pub fn SIZE() -> Int:\n    return 4\n",
        ),
        (
            "mixed.gu",
            "import \"a.gu\"\nimport \"f.gu\"\n\nfn main() -> Unit:\n    print(SIZE)\n",
        ),
        (
            "shadowed.gu",
            "import \"f.gu\"\n\nlet SIZE = 8\n\nfn main() -> Unit:\n    print(SIZE)\n",
        ),
    ];
    let folder = Folder::new("const-modules", &files);
    for (file, code) in [
        ("private.gu", "E_NAME_UNKNOWN"),
        ("both.gu", "E_NAME_AMBIGUOUS"),
        ("mixed.gu", "E_NAME_AMBIGUOUS"),
    ] {
        let (passed, _, stderr) = folder.run(&["check", file]);
        assert!(!passed && stderr.contains(code), "{file}: {stderr}");
    }
    for (file, printed) in [("own.gu", "9\n"), ("shadowed.gu", "8\n")] {
        let (passed, stdout, stderr) = folder.run(&["run", file]);
        assert!(passed, "{file}: {stderr}");
        assert_eq!(stdout, printed, "{file}");
    }
}

#[test]
fn lint_and_doc_know_constants() {
    let folder = Folder::new(
        "const-tools",
        &[
            (
                "lib.gu",
                "pub let LIMIT: Int = 10\npub let NAMES = [\n    \"a\",\n]\n",
            ),
            (
                "main.gu",
                "import \"lib.gu\"\n\nlet UNUSED = 1\n\npub let WIDTH = LIMIT * 2\n\nfn main() -> Unit:\n    print(WIDTH)\n",
            ),
            (
                "unused.gu",
                "import \"lib.gu\"\n\nfn main() -> Unit:\n    print(1)\n",
            ),
        ],
    );
    let (_, _, warnings) = folder.run(&["lint", "main.gu"]);
    assert!(
        warnings.contains("constant `UNUSED` is never used")
            && !warnings.contains("W_UNUSED_IMPORT"),
        "{warnings}"
    );
    assert!(!warnings.contains("`WIDTH`"), "{warnings}");
    let (_, _, warnings) = folder.run(&["lint", "unused.gu"]);
    assert!(warnings.contains("W_UNUSED_IMPORT"), "{warnings}");
    let (passed, stdout, stderr) = folder.run(&["doc", "main.gu"]);
    assert!(passed, "{stderr}");
    for line in [
        "constant LIMIT: Int = 10  (lib.gu)",
        "constant NAMES = [\"a\",]  (lib.gu)",
        "constant WIDTH = LIMIT * 2  (main.gu)",
        "constant UNUSED = 1  (main.gu)",
    ] {
        assert!(stdout.contains(line), "{line}: {stdout}");
    }
}

#[test]
fn argument_and_default_mistakes_are_named() {
    let base = "fn f(a: Int, b: Int = 2) -> Int:\n    return a + b\n\nfn main() -> Unit:\n    let g = f\n    print(BODY)\n";
    for (body, code, words) in [
        ("f()", "E_CALL_ARITY", "missing an argument for `a`"),
        ("f(b=1)", "E_CALL_ARITY", "missing an argument for `a`"),
        ("f(1, 2, 3)", "E_CALL_ARITY", "at most 2 arguments, got 3"),
        (
            "f(1, c=3)",
            "E_CALL_KEYWORD",
            "no parameter `c`; its parameters are a, b",
        ),
        ("f(1, a=3)", "E_CALL_KEYWORD", "`a` to `f` is given twice"),
        (
            "f(1, b=1, b=2)",
            "E_CALL_KEYWORD",
            "`b` to `f` is given twice",
        ),
        ("f(a=1, 2)", "E_PYTHON_ARGUMENT_ORDER", "before"),
        ("f(1, b=\"x\")", "E_TYPE_ARGUMENT", "`f`"),
        (
            "g(1)",
            "E_CALL_ARITY",
            "function value `g` expects 2 arguments, got 1",
        ),
        ("g(a=1, b=2)", "E_CALL_KEYWORD", "function value"),
        ("len(value=[1])", "E_CALL_KEYWORD", "builtin `len`"),
    ] {
        let error = refused("args-bad", &base.replace("BODY", body));
        assert!(
            error.contains(code) && error.contains(words),
            "{body}: {error}"
        );
    }
    for (name, declaration, code, words) in [
        (
            "order",
            "fn f(a: Int = 1, b: Int) -> Int:\n    return b\n",
            "E_DEFAULT_ORDER",
            "`b`",
        ),
        (
            "call",
            "fn g() -> Int:\n    return 1\n\nfn f(a: Int = g()) -> Int:\n    return a\n",
            "E_CONST_VALUE",
            "`g`",
        ),
        (
            "parameter",
            "fn f(a: Int, b: Int = a) -> Int:\n    return b\n",
            "E_CONST_VALUE",
            "parameter `a`",
        ),
        (
            "unknown",
            "fn f(a: Int = nothing) -> Int:\n    return a\n",
            "E_NAME_UNKNOWN",
            "nothing",
        ),
        (
            "type",
            "fn f(a: Int = \"x\") -> Int:\n    return a\n",
            "E_TYPE_ARGUMENT",
            "default value of `a`",
        ),
        (
            "lambda",
            "fn f() -> Int:\n    let g = fn(a: Int = 1) -> Int: a\n    return g(1)\n",
            "E_DEFAULT_ARGUMENT",
            "top level",
        ),
        (
            "nested",
            "fn f() -> Int:\n    fn g(a: Int = 1) -> Int:\n        return a\n    return g(1)\n",
            "E_DEFAULT_ARGUMENT",
            "top level",
        ),
        (
            "enum",
            "enum E:\n    V(a: Int = 1)\n",
            "E_DEFAULT_ARGUMENT",
            "top level",
        ),
        (
            "extern",
            "extern host \"a:b\" fn h(a: Int = 1) -> Int\n",
            "E_DEFAULT_ARGUMENT",
            "top level",
        ),
    ] {
        let source = format!("{declaration}\nfn main() -> Unit:\n    print(1)\n");
        let error = refused(&format!("default-{name}"), &source);
        assert!(
            error.contains(code) && error.contains(words),
            "{name}: {error}"
        );
    }
}

#[test]
fn doc_shows_defaults() {
    let folder = Folder::new(
        "doc-defaults",
        &[(
            "main.gu",
            "pub fn pad(\n    text: Text,\n    with: Text = \"a, b) = {\",\n    widths: List[Int] = [\n        1,\n        2,\n    ],\n) -> Text:\n    return text + with\n\nfn main() -> Unit:\n    print(pad(\"x\"))\n",
        )],
    );
    let (passed, stdout, stderr) = folder.run(&["doc", "main.gu"]);
    assert!(passed, "{stderr}");
    assert!(
        stdout.contains(
            "pad(text: Text, with: Text = \"a, b) = {\", widths: List[Int] = [1, 2,]) -> Text"
        ),
        "{stdout}"
    );
}

#[test]
fn the_language_server_still_reads_what_follows_a_bracket_being_typed() {
    let text =
        "fn main() -> Unit:\n    print(area(\n\nfn area() -> Int:\n    return 1\n\nlet LATER = 2\n";
    let folder = Folder::new("lsp-open", &[]);
    let uri = format!("file://{}/main.gu", folder.0.display());
    let input = [
        guion_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": uri, "text": text}}}),
        guion_json::json!({"jsonrpc": "2.0", "id": 1, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 1, "character": 0}}}),
        guion_json::json!({"jsonrpc": "2.0", "method": "exit"}),
    ]
    .map(|value| {
        let body = value.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    })
    .concat();
    let (_, stdout, stderr) = folder.feed(&["lsp"], &input);
    assert!(stdout.contains("E_BRACKET_UNCLOSED"), "{stdout}{stderr}");
    for label in ["area", "LATER"] {
        assert!(
            stdout.contains(&format!("\"label\":\"{label}\"")),
            "{stdout}"
        );
    }
}

#[test]
fn slices_indexes_and_in_are_formatted() {
    let source = "fn main() -> Unit:\n    var xs = [1,2,3]\n    let n=1\n    set xs[ n ]+=1\n    let a = xs[n : n+1]\n    let b = xs[ : -n]\n    let fs = [fn(x: Int) -> Int: x]\n    print(a == b or 2 not   in xs[n :])\n";
    let folder = Folder::new("slices", &[("main.gu", source)]);
    let (ok, _, errors) = folder.run(&["fmt", "main.gu"]);
    assert!(ok, "{errors}");
    assert_eq!(
        folder.read("main.gu"),
        "fn main() -> Unit:\n    var xs = [1, 2, 3]\n    let n = 1\n    set xs[n] += 1\n    let a = xs[n:n + 1]\n    let b = xs[:-n]\n    let fs = [fn(x: Int) -> Int: x]\n    print(a == b or 2 not in xs[n:])\n"
    );
}

#[test]
fn lint_reads_f_text_holes_and_names_taken_apart() {
    let source = "fn main() -> Unit:\n    let n = 1\n    let width = 3\n    let a, b, _ = (n, 2, 3)\n    let unused, c = (1, 2)\n    print(f\"{a} {b:>4} {c} {[width][0]}\")\n";
    let folder = Folder::new("lint-holes", &[("main.gu", source)]);
    let (ok, out, errors) = folder.run(&["lint", "main.gu"]);
    assert!(ok, "{errors}");
    let warnings: Vec<&str> = out
        .lines()
        .chain(errors.lines())
        .filter(|line| line.contains("W_UNUSED_LOCAL"))
        .collect();
    assert_eq!(warnings.len(), 1, "{out}{errors}");
    assert!(warnings[0].contains("`unused`"), "{warnings:?}");
}

#[test]
fn fmt_and_the_repl_take_tuples_and_sets() {
    let source = "fn pair( ) -> ( Int,Text ):\n    return ( 1,\"a\" )\n\nfn main() -> Unit:\n    let a,b = pair( )\n    for k,v in {\"x\":a}:\n        print(k)\n        print(v)\n    print(b in set_of( [\"a\"] ))\n";
    let folder = Folder::new("tuple-fmt", &[("main.gu", source)]);
    let (ok, _, errors) = folder.run(&["fmt", "main.gu"]);
    assert!(ok, "{errors}");
    assert_eq!(
        folder.read("main.gu"),
        "fn pair() -> (Int, Text):\n    return (1, \"a\")\n\nfn main() -> Unit:\n    let a, b = pair()\n    for k, v in {\"x\": a}:\n        print(k)\n        print(v)\n    print(b in set_of([\"a\"]))\n"
    );
    let (ok, out, errors) = folder.feed(
        &["repl"],
        "let a, b = (1, \"x\")\n(a, b)\nvar s = set_of([2, 1])\nset s = set_add(s, 3)\ns\n1 in s\n",
    );
    assert!(ok, "{errors}");
    assert!(out.contains("(1, x)"), "{out}{errors}");
    assert!(out.contains("{1, 2, 3} : Set[Int]"), "{out}{errors}");
    assert!(out.contains("true : Bool"), "{out}{errors}");
}
