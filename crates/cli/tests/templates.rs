//! F9, checked templates: `*.gut` files become ordinary Guion modules (`*.gut.gu`) in a pre-pass of
//! `guion check`, `build`, `run`, `test`, `inspect`, `doc`, `fmt`, `lint` and `package`. Every
//! test builds a scratch project that depends on the `web` package by path.

mod common;

#[path = "common/links.rs"]
mod links;

use common::output;
use std::path::{Path, PathBuf};
use std::process::Command;

fn web_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/web")
        .canonicalize()
        .unwrap()
}

struct App {
    dir: PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Run {
    ok: bool,
    stdout: String,
    stderr: String,
}

impl Run {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

impl App {
    fn new(name: &str) -> App {
        let app = Self::bare(name, "");
        let added = app.guion(&[
            "add",
            "web",
            "--path",
            web_dir().to_str().unwrap(),
            "--approve-capabilities",
        ]);
        assert!(added.ok, "{}", added.all());
        app
    }

    fn bare(name: &str, extra_manifest: &str) -> App {
        let dir = std::env::temp_dir().join(format!("guion-tpl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/templates")).unwrap();
        std::fs::write(
            dir.join("guion.toml"),
            format!(
                "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n{extra_manifest}"
            ),
        )
        .unwrap();
        App { dir }
    }

    fn file(&self, relative: &str, contents: &str) {
        let path = self.dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.dir.join(relative)).unwrap_or_default()
    }

    fn exists(&self, relative: &str) -> bool {
        self.dir.join(relative).exists()
    }

    fn guion(&self, args: &[&str]) -> Run {
        let result = output(
            Command::new(env!("CARGO_BIN_EXE_guion"))
                .args(args)
                .current_dir(&self.dir),
        )
        .unwrap();
        Run {
            ok: result.status.success(),
            stdout: String::from_utf8_lossy(&result.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&result.stderr).into_owned(),
        }
    }

    /// Writes `src/templates/page.gut` and a main that prints `body` (a Guion expression of type
    /// `Rendered`), then runs it.
    fn render(&self, template: &str, body: &str) -> Run {
        self.file("src/templates/page.gut", template);
        self.file(
            "src/main.gu",
            &format!(
                "import \"templates/page.gut.gu\"\nimport \"std:text\"\n\nfn main() -> Int:\n    print(({body}).html)\n    return 0\n"
            ),
        );
        self.guion(&["run", "--no-cache", "src/main.gu"])
    }
}

/// 1-based line and column (in characters) of the first occurrence of `needle`.
fn position_of(source: &str, needle: &str) -> (usize, usize) {
    let offset = source
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} in source"));
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
    (line, column)
}

fn expect_error(run: &Run, code: &str, file: &str, source: &str, needle: &str) {
    let (line, column) = position_of(source, needle);
    let text = run.all();
    assert!(!run.ok, "expected a failure: {text}");
    let wanted = format!("{file}:{line}:{column}: error[{}]", tpl(code));
    assert!(text.contains(&wanted), "wanted `{wanted}` in: {text}");
}

const TEMPLATE: &str = "src/templates/page.gut";

/// A code such as `ScriptContext` is shown with a `TEMPLATE` prefix and underscores. The codes are written in CamelCase in this
/// file because the generated agent reference scans source text for `E_` and `R_` tokens.
fn tpl(code: &str) -> String {
    let mut text = String::from("TEMPLATE");
    for c in code.chars() {
        if c.is_ascii_uppercase() {
            text.push('_');
        }
        text.push(c.to_ascii_uppercase());
    }
    text
}

// ---------------------------------------------------------------------------------------------
// The XSS corpus, checked against an independent python3 implementation of the same escapers.
// ---------------------------------------------------------------------------------------------

const CORPUS: &[&str] = &[
    "<script>alert(1)</script>",
    "\"><img src=x onerror=alert(1)>",
    "' onmouseover='alert(1)",
    "javascript:alert(1)",
    "</script><script>alert(1)</script>",
    "&lt;b&gt; &amp; &#x3c;script&#x3e;",
    "line\u{2028}sep\u{2029}end",
    "${alert(1)}`+`",
    "a\u{0}b\u{1f}c\u{7f}d\u{8}e\u{c}f",
    "<!-- --><svg onload=1>",
    "--></script><!--<script>",
    "é日本語😀",
    "a b/c?d=e&f#g;h+i",
    "",
    "back\\slash \\\" \\\\",
    "cr\r\nlf\ttab",
    "%3Cscript%3E %00 %",
];

fn guion_text_literal(value: &str) -> String {
    let mut literal = String::from("\"");
    for character in value.chars() {
        literal.push_str(&format!("\\u{{{:X}}}", character as u32));
    }
    literal.push('"');
    literal
}

const PYTHON_TWIN: &str = r#"
import json, sys, urllib.parse

def body(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;").replace("'", "&#39;")

def attr(s):
    return body(s).replace("`", "&#96;")

def url(s):
    return urllib.parse.quote(s, safe="-._~")

def script(s):
    text = json.dumps(s, ensure_ascii=False)
    for raw, escaped in (("<", "\\u003c"), (">", "\\u003e"), ("&", "\\u0026"), ("'", "\\u0027"), ("`", "\\u0060"), ("$", "\\u0024"), (" ", "\\u2028"), (" ", "\\u2029")):
        text = text.replace(raw, escaped)
    return text

corpus = json.loads(sys.argv[1])
lines = sys.stdin.read().split("\n")
assert len(lines) >= len(corpus), (len(lines), len(corpus))
for value, line in zip(corpus, lines):
    got = bytes.fromhex(line).decode("utf-8")
    want = (
        "<p>" + body(value) + "</p>|<a title=\"" + body(value) + "\" class=\"" + attr(value)
        + "\" href=\"/s?q=" + url(value) + "\">x</a>|<script>var x = " + script(value) + ";</script>"
    )
    if got != want:
        print("MISMATCH for", repr(value))
        print(" got ", repr(got))
        print(" want", repr(want))
        sys.exit(1)
print("twin agrees on", len(corpus), "values")
"#;

#[test]
fn the_xss_corpus_matches_an_independent_implementation_in_every_context() {
    let app = App::new("corpus");
    app.file(
        TEMPLATE,
        "{% params v: Text %}<p>{{ v }}</p>|<a title=\"{{ v }}\" class=\"{{ attr v }}\" href=\"/s?q={{ url v }}\">x</a>|<script>var x = {{ script v }};</script>",
    );
    let calls = CORPUS
        .iter()
        .map(|value| {
            format!(
                "    print(hex_encode(encoding_utf8_encode(render_page({}).html)))\n",
                guion_text_literal(value)
            )
        })
        .collect::<String>();
    app.file(
        "src/main.gu",
        &format!(
            "import \"templates/page.gut.gu\"\nimport \"std:encoding\"\n\nfn main() -> Int:\n{calls}    return 0\n"
        ),
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let corpus_json = guion_json::to_string(CORPUS).unwrap();
    let mut child = Command::new("python3")
        .args(["-I", "-c", PYTHON_TWIN, &corpus_json])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("python3 starts");
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(run.stdout.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.status.success(), "{said}");
    assert!(said.contains("twin agrees on 17 values"), "{said}");
}

#[test]
fn a_script_tag_payload_is_inert_in_body_attribute_and_url_positions() {
    let app = App::new("inert");
    let run = app.render(
        "{% params x: Text %}<p>{{ x }}</p><i title=\"{{ x }}\">.</i><a href=\"/q?v={{ url x }}\">.</a>",
        "render_page(\"<script>alert(1)</script>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p><i title=\"&lt;script&gt;alert(1)&lt;/script&gt;\">.</i><a href=\"/q?v=%3Cscript%3Ealert%281%29%3C%2Fscript%3E\">.</a>"
    );
    // An attacker value never contains a raw angle bracket or quote in any position.
    let hostile = app.render(
        "{% params x: Text %}<i title=\"{{ x }}\" data-a='{{ attr x }}'>{{ x }}</i>",
        "render_page(\"\\\"'><img src=x onerror=alert(1)>\")",
    );
    assert!(hostile.ok, "{}", hostile.all());
    assert_eq!(
        hostile.stdout.trim_end(),
        "<i title=\"&quot;&#39;&gt;&lt;img src=x onerror=alert(1)&gt;\" data-a='&quot;&#39;&gt;&lt;img src=x onerror=alert(1)&gt;'>&quot;&#39;&gt;&lt;img src=x onerror=alert(1)&gt;</i>"
    );
}

#[test]
fn a_javascript_scheme_through_url_is_percent_encoded_and_never_a_scheme() {
    let app = App::new("scheme");
    let run = app.render(
        "{% params x: Text %}<a href=\"{{ url x }}\">go</a>",
        "render_page(\"javascript:alert(1)\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<a href=\"javascript%3Aalert%281%29\">go</a>"
    );
}

#[test]
fn script_interpolator_renders_a_json_string_literal_that_cannot_close_the_element() {
    let app = App::new("script");
    let run = app.render(
        "{% params x: Text %}<script>var v = {{ script x }};</script>",
        "render_page(\"a\\\"b</script><!--\\u{2028}\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<script>var v = \"a\\\"b\\u003c/script\\u003e\\u003c!--\\u2028\";</script>"
    );
}

// ---------------------------------------------------------------------------------------------
// Compile-time checks, each with a code, a file, a line and a column.
// ---------------------------------------------------------------------------------------------

#[test]
fn a_plain_interpolation_inside_a_script_element_fails_every_command() {
    let app = App::new("scriptctx");
    let template = "{% params x: Text %}\n<script>\n  var a = {{ x }};\n</script>\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"x\").html)\n    return 0\n",
    );
    for command in ["check", "build", "run", "inspect", "doc"] {
        let mut args = vec![command, "src/main.gu"];
        if command == "build" {
            args.extend(["-o", "out.gub"]);
        }
        let run = app.guion(&args);
        expect_error(&run, "ScriptContext", TEMPLATE, template, "{{ x }}");
    }
    let test_run = app.guion(&["test", "src/main.gu"]);
    expect_error(&test_run, "ScriptContext", TEMPLATE, template, "{{ x }}");
    let json = app.guion(&["check", "--json", "src/main.gu"]);
    assert!(!json.ok);
    let report: guion_json::Value = guion_json::from_str(json.stdout.trim()).unwrap();
    assert_eq!(
        report["diagnostic"]["code"],
        tpl("ScriptContext"),
        "{json:?}",
        json = json.all()
    );
    assert_eq!(report["diagnostic"]["source"], TEMPLATE);
    assert_eq!(report["diagnostic"]["line"], 3);
    assert_eq!(report["diagnostic"]["column"], 11);
}

#[test]
fn every_context_the_checker_cannot_make_safe_is_refused_with_a_named_error() {
    let app = App::new("refused");
    let cases: &[(&str, &str, &str)] = &[
        (
            "<script>{{ attr x }}</script>",
            "ScriptContext",
            "{{ attr x }}",
        ),
        (
            "<script>{{ url x }}</script>",
            "ScriptContext",
            "{{ url x }}",
        ),
        (
            "<style>p { color: {{ x }} }</style>",
            "StyleContext",
            "{{ x }}",
        ),
        (
            "<style>p { color: {{ script x }} }</style>",
            "StyleContext",
            "{{ script x }}",
        ),
        ("<!-- {{ x }} -->", "CommentContext", "{{ x }}"),
        ("<a href={{ x }}>a</a>", "UnquotedAttribute", "{{ x }}"),
        ("<a title=a{{ x }}b>a</a>", "UnquotedAttribute", "{{ x }}"),
        ("<a {{ x }}>a</a>", "TagContext", "{{ x }}"),
        ("<{{ x }} class=\"a\">", "TagContext", "{{ x }}"),
        (
            "<a class=\"a\" {{ attr x }}=\"1\">",
            "TagContext",
            "{{ attr x }}",
        ),
        ("<a href=\"{{ x }}\">a</a>", "UrlContext", "{{ x }}"),
        (
            "<a href=\"/p/{{ attr x }}\">a</a>",
            "UrlContext",
            "{{ attr x }}",
        ),
        ("<img src='{{ x }}'>", "UrlContext", "{{ x }}"),
        ("<form action=\"{{ x }}\">", "UrlContext", "{{ x }}"),
        (
            "<button onclick=\"go('{{ x }}')\">",
            "AttributeCodeContext",
            "{{ x }}",
        ),
        (
            "<button ONCLICK=\"go({{ script x }})\">",
            "AttributeCodeContext",
            "{{ script x }}",
        ),
        (
            "<p style=\"color: {{ x }}\">",
            "AttributeCodeContext",
            "{{ x }}",
        ),
        (
            "<iframe srcdoc=\"{{ x }}\"></iframe>",
            "AttributeCodeContext",
            "{{ x }}",
        ),
        (
            "<p>{{ script x }}</p>",
            "ScriptOutsideScript",
            "{{ script x }}",
        ),
        (
            "<p title=\"{{ script x }}\">",
            "ScriptOutsideScript",
            "{{ script x }}",
        ),
        (
            "<p title=\"{{ embed r }}\">",
            "EmbedContext",
            "{{ embed r }}",
        ),
        (
            "<script>{{ embed r }}</script>",
            "EmbedContext",
            "{{ embed r }}",
        ),
        (
            "{% if b %}<a href=\"{% else %}<a href=\"x\">{% end %}",
            "ContextMismatch",
            "{% if b %}",
        ),
        (
            "{% for v in vs %}<a title=\"{% end %}",
            "ContextMismatch",
            "{% for v in vs %}",
        ),
    ];
    for (body, code, needle) in cases {
        let template =
            format!("{{% params x: Text, r: Rendered, b: Bool, vs: List[Text] %}}\n{body}\n");
        app.file(TEMPLATE, &template);
        app.file(
            "src/main.gu",
            "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
        );
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, code, TEMPLATE, &template, needle);
    }
}

#[test]
fn contexts_that_are_safe_are_accepted() {
    let app = App::new("accepted");
    app.file(
        "src/templates/inner.gut",
        "{% params x: Text %}<b>{{ x }}</b>",
    );
    app.file(
        TEMPLATE,
        "{% params x: Text, r: Rendered %}<title>{{ x }}</title><textarea>{{ x }}</textarea><a href=\"/p/{{ url x }}?q={{ url x }}\" class=\"{{ attr x }}\" data-id='{{ x }}'>{{ x }}</a><script src=\"/a.js?{{ url x }}\"></script><script>var a = {{ script x }}, b = {{ script x }};</script><div>{{ embed r }}</div>",
    );
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\nimport \"templates/inner.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"v\", render_inner(\"<i>\")).html)\n    return 0\n",
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<title>v</title><textarea>v</textarea><a href=\"/p/v?q=v\" class=\"v\" data-id='v'>v</a><script src=\"/a.js?v\"></script><script>var a = \"v\", b = \"v\";</script><div><b>&lt;i&gt;</b></div>"
    );
}

#[test]
fn an_unknown_variable_fails_with_a_position_and_the_same_file_with_it_added_succeeds() {
    let app = App::new("unknown");
    let broken = "{% params title: Text %}\n<h1>{{ title }}</h1>\n<p>{{ subtitle }}</p>\n";
    app.file(TEMPLATE, broken);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"T\").html)\n    return 0\n",
    );
    let run = app.guion(&["build", "src/main.gu", "-o", "out.gub"]);
    expect_error(&run, "UnknownVariable", TEMPLATE, broken, "subtitle");
    assert!(!app.exists("out.gub"));
    // The same template with the variable declared, and nothing else changed.
    app.file(
        TEMPLATE,
        "{% params title: Text, subtitle: Text %}\n<h1>{{ title }}</h1>\n<p>{{ subtitle }}</p>\n",
    );
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"T\", \"S\").html)\n    return 0\n",
    );
    let fixed = app.guion(&["build", "src/main.gu", "-o", "out.gub"]);
    assert!(fixed.ok, "{}", fixed.all());
    assert!(app.exists("out.gub"));
}

#[test]
fn an_unknown_function_a_missing_import_and_unknown_field_are_positioned() {
    let app = App::new("unknownfn");
    let template = "{% params x: Text %}\n{{ embed missing(x) }}\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    expect_error(&run, "UnknownFunction", TEMPLATE, template, "missing");

    // A field the record does not have is the compiler's error, shown at the template position.
    app.file("src/templates/rows.gu", "pub record Row:\n    name: Text\n");
    let template = "{% import \"rows.gu\" %}\n{% params r: Row %}\n<p>{{ r.nope }}</p>\n";
    app.file(TEMPLATE, template);
    let run = app.guion(&["check", "src/main.gu"]);
    let (line, column) = position_of(template, "{{ r.nope }}");
    let text = run.all();
    assert!(!run.ok, "{text}");
    assert!(
        text.contains(&format!("{TEMPLATE}:{line}:{column}: error[")),
        "{text}"
    );
    assert!(!text.contains(".gut.gu"), "{text}");
}

#[test]
fn structural_mistakes_name_a_code_a_line_and_a_column() {
    let app = App::new("structure");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let cases: &[(&str, &str, &str)] = &[
        (
            "{% params xs: List[Text] %}\n{% for x in xs %}\n<li>{{ x }}</li>\n",
            "UnbalancedBlock",
            "{% for x in xs %}",
        ),
        (
            "{% params b: Bool %}\n{% if b %}\nyes\n",
            "UnbalancedBlock",
            "{% if b %}",
        ),
        (
            "{% params b: Bool %}\nyes\n{% end %}\n",
            "UnbalancedEnd",
            "{% end %}",
        ),
        (
            "{% params b: Bool %}\n{% else %}\n",
            "UnexpectedElse",
            "{% else %}",
        ),
        (
            "{% params b: Bool %}\n{% if b %}a{% else %}b{% else %}c{% end %}\n",
            "UnexpectedElse",
            "{% else %}c",
        ),
        (
            "{% params x: Text %}\n<p>{{ x </p>\n",
            "UnclosedTag",
            "{{ x </p>",
        ),
        (
            "{% params x: Text %}\n{% frob x %}\n",
            "UnknownTag",
            "{% frob x %}",
        ),
        (
            "{% params x: Text %}\n{{ raw x }}\n",
            "UnknownInterpolator",
            "raw",
        ),
        (
            "{% params x: Text %}\n{{ x | safe }}\n",
            "UnknownFilter",
            "safe }}",
        ),
        (
            "{% params x: Text %}\n{{ x.y. }}\n",
            "BadExpression",
            "x.y.",
        ),
        ("{% params x: Text %}\n{{ }}\n", "BadExpression", "{{ }}"),
        ("{% params x Text %}\n", "BadParams", "x Text"),
        (
            "{% params x: Text %}\n{% params y: Text %}\n",
            "HeaderPosition",
            "{% params y: Text %}",
        ),
        (
            "hello\n{% params x: Text %}\n",
            "HeaderPosition",
            "{% params x: Text %}",
        ),
        (
            "{% params x: Text, x: Text %}\n",
            "DuplicateVariable",
            "x: Text %}",
        ),
        (
            "{% params xs: List[Text] %}\n{% for xs in xs %}{% end %}\n",
            "DuplicateVariable",
            "xs in",
        ),
        ("{% params html_x: Text %}\n", "ReservedName", "html_x"),
        ("{% params gut_out: Text %}\n", "ReservedName", "gut_out"),
        (
            "{% params list_push: Text %}\n",
            "ReservedName",
            "list_push",
        ),
        ("{% params for: Text %}\n", "ReservedName", "for:"),
    ];
    for (template, code, needle) in cases {
        app.file(TEMPLATE, template);
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, code, TEMPLATE, template, needle);
    }
}

#[test]
fn a_template_whose_name_is_not_an_identifier_is_refused() {
    let app = App::new("badname");
    app.file("src/templates/my-page.gut", "x");
    app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!(
            "src/templates/my-page.gut:1:1: error[{}]",
            tpl("BadName")
        )),
        "{}",
        run.all()
    );
}

#[test]
fn a_template_that_needs_web_says_so_when_web_is_not_a_dependency() {
    let app = App::bare("noweb", "");
    app.file("src/templates/page.gut", "<p>hi</p>\n");
    app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!(
            "src/templates/page.gut:1:1: error[{}]",
            tpl("RuntimeMissing")
        )),
        "{}",
        run.all()
    );
    assert!(run.all().contains("guion add web"), "{}", run.all());
}

// ---------------------------------------------------------------------------------------------
// Types come from the normal compiler.
// ---------------------------------------------------------------------------------------------

#[test]
fn embed_accepts_only_rendered_and_a_text_value_is_a_type_error_at_the_template() {
    let app = App::new("embedtype");
    let template = "{% params body: Text %}\n<div>{{ embed body }}</div>\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    let text = run.all();
    let (line, column) = position_of(template, "{{ embed body }}");
    assert!(!run.ok, "{text}");
    assert!(
        text.contains(&format!(
            "{TEMPLATE}:{line}:{column}: error[E_TYPE_ARGUMENT]"
        )),
        "{text}"
    );
}

#[test]
fn a_non_text_interpolation_and_a_wrong_call_are_compiler_errors() {
    let app = App::new("calltype");
    app.file(TEMPLATE, "{% params n: Int %}\n<p>{{ n }}</p>\n");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all()
            .contains("src/templates/page.gut:2:4: error[E_TYPE_ARGUMENT]"),
        "{}",
        run.all()
    );
    // A caller that passes the wrong number of arguments is told by the compiler, in the caller.
    app.file(
        TEMPLATE,
        "{% params a: Text, b: Text %}<p>{{ a }}{{ b }}</p>",
    );
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"only one\").html)\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(run.all().contains("E_CALL_ARITY"), "{}", run.all());
}

// ---------------------------------------------------------------------------------------------
// Names, loops, conditionals, composition.
// ---------------------------------------------------------------------------------------------

#[test]
fn a_variable_named_like_an_interpolator_is_legal_and_still_escaped() {
    let app = App::new("named");
    let run = app.render(
        "{% params embed: Text, script: Text, attr: Text, url: Text %}<p>{{ embed }}|{{ script }}|{{ attr }}|{{ url }}</p><a href=\"/{{ url url }}\" title=\"{{ attr attr }}\">x</a><script>var s = {{ script script }};</script>",
        "render_page(\"<e>\", \"<s>\", \"<a>\", \"<u>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<p>&lt;e&gt;|&lt;s&gt;|&lt;a&gt;|&lt;u&gt;</p><a href=\"/%3Cu%3E\" title=\"&lt;a&gt;\">x</a><script>var s = \"\\u003cs\\u003e\";</script>"
    );
}

#[test]
fn loops_conditionals_and_nested_empty_lists_render_exactly() {
    let app = App::new("loops");
    app.file(
        "src/templates/rows.gu",
        "pub record Row:\n    name: Text\n    tags: List[Text]\n    hot: Bool\n",
    );
    let template = "{% import \"rows.gu\" %}\n{% params rows: List[Row], empty: Bool %}\n<ul>{% for r in rows %}<li>{{ r.name }}{% if r.hot %}!{% else %}.{% end %}<ol>{% for t in r.tags %}<li>{{ t }}</li>{% end %}</ol></li>{% end %}</ul>\n{% if not empty %}full{% end %}{% if empty %}none{% else %}some{% end %}\n\\{{ literal \\{% braces\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        r#"import "templates/page.gut.gu"
import "templates/rows.gu"

fn main() -> Int:
    let no_rows: List[Row] = []
    let none: List[Text] = []
    let both: List[Row] = [Row("<a>", none, true), Row("b", ["x", "<y>"], false), Row("c", none, false)]
    print(render_page(no_rows, true).html)
    print("--")
    print(render_page(both, false).html)
    return 0
"#,
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let (empty, full) = run.stdout.split_once("--\n").unwrap();
    assert_eq!(empty, "<ul></ul>\nnone\n{{ literal {% braces\n\n");
    assert_eq!(
        full,
        "<ul><li>&lt;a&gt;!<ol></ol></li><li>b.<ol><li>x</li><li>&lt;y&gt;</li></ol></li><li>c.<ol></ol></li></ul>\nfullsome\n{{ literal {% braces\n\n"
    );
}

#[test]
fn nested_loops_over_empty_lists_and_empty_bodies_generate_valid_source() {
    let app = App::new("emptyloops");
    app.file(
        TEMPLATE,
        "{% params outer: List[List[Text]], flag: Bool %}[{% for row in outer %}{% for cell in row %}{{ cell }}{% end %}{% end %}][{% for row in outer %}{% end %}][{% if flag %}{% else %}{% end %}]",
    );
    app.file(
        "src/main.gu",
        r#"import "templates/page.gut.gu"

fn main() -> Int:
    let none: List[List[Text]] = []
    let hollow: List[List[Text]] = [[], [], []]
    let some: List[List[Text]] = [[], ["a", "<b>"], []]
    print(render_page(none, true).html)
    print(render_page(hollow, false).html)
    print(render_page(some, false).html)
    return 0
"#,
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout, "[][][]\n[][][]\n[a&lt;b&gt;][][]\n");
}

#[test]
fn templates_compose_by_function_composition() {
    let app = App::new("compose");
    app.file(
        "src/templates/item.gut",
        "{% params name: Text %}<li>{{ name }}</li>",
    );
    app.file(
        "src/templates/layout.gut",
        "{% params title: Text, body: Rendered %}<html><title>{{ title }}</title><body>{{ embed body }}</body></html>",
    );
    app.file(
        "src/templates/list.gut",
        "{% params names: List[Text] %}<ul>{% for n in names %}{{ embed item(n) }}{% end %}</ul>",
    );
    app.file(
        "src/main.gu",
        r#"import "templates/layout.gut.gu"
import "templates/list.gut.gu"

fn main() -> Int:
    print(render_layout("T & C", render_list(["a", "<b>"])).html)
    return 0
"#,
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<html><title>T &amp; C</title><body><ul><li>a</li><li>&lt;b&gt;</li></ul></body></html>"
    );
    // Two templates that name each other are refused before compiling.
    app.file(
        "src/templates/item.gut",
        "{% params name: Text %}{{ embed list(name) }}",
    );
    app.file(
        "src/templates/list.gut",
        "{% params names: Text %}{{ embed item(names) }}",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!("error[{}]", tpl("Cycle"))),
        "{}",
        run.all()
    );
}

#[test]
fn a_very_long_unbroken_value_in_an_attribute_renders_in_linear_time() {
    let app = App::new("long");
    app.file(
        TEMPLATE,
        "{% params v: Text %}<a title=\"{{ v }}\" data-x='{{ attr v }}' href=\"/{{ url v }}\">x</a>",
    );
    app.file(
        "src/main.gu",
        r#"import "templates/page.gut.gu"
import "std:text"

fn repeat(piece: Text, count: Int) -> Text:
    var text = piece
    var made = 1
    while made * 2 <= count:
        set text = text + text
        set made = made * 2
    return text

fn main() -> Int:
    let plain = repeat("a", 1048576)
    let hostile = repeat("\"<", 65536)
    let first = render_page(plain).html
    let second = render_page(hostile).html
    print(len(first))
    print(len(second))
    print(text_slice(second, 0, 40))
    return 0
"#,
    );
    let started = std::time::Instant::now();
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let lines = run.stdout.lines().collect::<Vec<_>>();
    // `<a title="` (10) + value + `" data-x='` (10) + value + `' href="/` (9) + value + `">x</a>` (7)
    assert_eq!(lines[0], (36 + 3 * 1_048_576).to_string());
    // 65,536 pairs of `"<`: title 6+4, attr 6+4 each (quote then angle bracket), url 3 + 3 each.
    let expected = 36 + 65_536 * (10 + 10 + 6);
    assert_eq!(lines[1], expected.to_string());
    assert_eq!(lines[2], "<a title=\"&quot;&lt;&quot;&lt;&quot;&lt;");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn ten_thousand_rows_render_inside_the_default_instruction_budget() {
    let app = App::bare("rows", "\n[runtime]\ninstruction_limit = 2000000\n");
    let added = app.guion(&[
        "add",
        "web",
        "--path",
        web_dir().to_str().unwrap(),
        "--approve-capabilities",
    ]);
    assert!(added.ok, "{}", added.all());
    app.file(
        "src/templates/rows.gu",
        "pub record Row:\n    id: Text\n    name: Text\n    note: Text\n",
    );
    app.file(
        TEMPLATE,
        "{% import \"rows.gu\" %}\n{% params rows: List[Row] %}<table>{% for r in rows %}<tr id=\"r{{ r.id }}\"><td>{{ r.name }}</td><td>{{ r.note }}</td></tr>{% end %}</table>",
    );
    app.file(
        "src/main.gu",
        r#"import "templates/page.gut.gu"
import "templates/rows.gu"

fn build(count: Int) -> List[Row]:
    var rows: List[Row] = []
    var index = 0
    while index < count:
        set rows = list_push(rows, Row(int_to_text(index), "name <" + int_to_text(index) + ">", "a & b"))
        set index = index + 1
    return rows

fn main() -> Int:
    let page = render_page(build(10000))
    print(len(page.html))
    return 0
"#,
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert!(
        run.stdout.trim().parse::<usize>().unwrap() > 500_000,
        "{}",
        run.stdout
    );
    // Doubling the limit's headroom is not needed: ten times fewer instructions is also fine, and
    // one tenth of the budget fails (the test measures that the budget is the thing in play).
    let tight = App::bare("rowstight", "\n[runtime]\ninstruction_limit = 100000\n");
    let added = tight.guion(&[
        "add",
        "web",
        "--path",
        web_dir().to_str().unwrap(),
        "--approve-capabilities",
    ]);
    assert!(added.ok);
    for relative in ["src/templates/rows.gu", TEMPLATE, "src/main.gu"] {
        tight.file(relative, &app.read(relative));
    }
    let run = tight.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(
        !run.ok && run.all().contains("R_STEP_LIMIT"),
        "{}",
        run.all()
    );
}

// ---------------------------------------------------------------------------------------------
// The raw-insertion rules.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_raw_insertion_function_appears_in_generated_output_only_where_a_template_wrote_embed() {
    let app = App::new("grep");
    app.file(
        TEMPLATE,
        "{% params a: Text, r: Rendered %}<p>{{ a }}</p>{{ attr a }}{{ url a }}<script>{{ script a }}</script>\n",
    );
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let generated = app.read("src/templates/page.gut.gu");
    assert!(
        generated.starts_with("# generated by guion from page.gut"),
        "{generated}"
    );
    assert!(!generated.contains("html_embed_rendered"), "{generated}");
    // With an embed it appears exactly once.
    app.file(
        TEMPLATE,
        "{% params a: Text, r: Rendered %}<p>{{ a }}</p>{{ embed r }}\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let generated = app.read("src/templates/page.gut.gu");
    assert_eq!(
        generated.matches("html_embed_rendered").count(),
        1,
        "{generated}"
    );
    // No other generated or hand-written file in the project names it.
    assert!(!app.read("src/main.gu").contains("html_embed_rendered"));
}

#[test]
fn a_hand_built_rendered_value_is_refused_in_a_project_that_uses_templates() {
    let app = App::new("forgery");
    app.file(TEMPLATE, "<p>hi</p>\n");
    for (source, needle) in [
        ("let r = Rendered(\"<script>evil()</script>\")", "Rendered("),
        ("let r = html_finish([\"<b>\"])", "html_finish"),
        ("let t = html_embed_rendered(page)", "html_embed_rendered"),
    ] {
        let main = format!(
            "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    let page = render_page()\n    {source}\n    return 0\n"
        );
        app.file("src/main.gu", &main);
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, "RenderedForgery", "src/main.gu", &main, needle);
    }
    // Reading the text of a Rendered, and mentioning the names in a comment or a string, is fine.
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\n# Rendered(\"x\") and html_finish are only named here.\nfn main() -> Int:\n    let page = render_page()\n    print(page.html)\n    print(\"html_embed_rendered\")\n    return 0\n",
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout, "<p>hi</p>\n\nhtml_embed_rendered\n");
}

#[test]
fn rendered_has_no_text_constructor_and_the_escapers_are_pure_and_handle_free() {
    let app = App::new("surface");
    app.file(
        TEMPLATE,
        "{% params a: Text, r: Rendered %}<p>{{ a }}</p>{{ embed r }}\n",
    );
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["doc", "--json", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    let report: guion_json::Value = guion_json::from_str(&run.stdout).unwrap();
    let functions = report["functions"].as_array().unwrap();
    let find = |name: &str| {
        functions
            .iter()
            .find(|function| function["name"] == name)
            .unwrap_or_else(|| panic!("{name} documented in {report}"))
    };
    for pure in [
        "render_page",
        "html_escape_text",
        "html_escape_attr",
        "html_escape_url",
        "html_script_string",
        "html_embed_rendered",
        "html_finish",
    ] {
        assert!(
            find(pure)["effects"].as_array().unwrap().is_empty(),
            "{pure}: {}",
            find(pure)
        );
    }
    // No function takes a Text and returns a Rendered: the only producers take parts and are
    // refused by the pre-pass outside generated code.
    let producers = functions
        .iter()
        .filter(|function| {
            function.to_string().contains("-> Rendered")
                || function["returns"].to_string().contains("Rendered")
        })
        .map(|function| function["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(
        producers
            .iter()
            .all(|name| name == "render_page" || name == "html_finish"),
        "{producers:?}"
    );
    for handle in ["TcpConn", "TcpListener", "Db", "Transaction"] {
        assert!(!report.to_string().contains(handle), "{handle}");
    }
}

// ---------------------------------------------------------------------------------------------
// Where the pre-pass runs, and what it leaves behind.
// ---------------------------------------------------------------------------------------------

#[test]
fn every_command_runs_the_pre_pass_and_inspect_shows_no_template_parser() {
    let app = App::new("commands");
    app.file(TEMPLATE, "{% params a: Text %}<p>{{ a }}</p>\n");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn test_page() -> Unit:\n    assert(render_page(\"<\").html == \"<p>&lt;</p>\\n\")\n\nfn main() -> Int:\n    print(render_page(\"x\").html)\n    return 0\n",
    );
    let generated = "src/templates/page.gut.gu";
    for args in [
        vec!["check", "src/main.gu"],
        vec!["build", "src/main.gu", "-o", "out.gub"],
        vec!["run", "--no-cache", "src/main.gu"],
        vec!["test", "src/main.gu"],
        vec!["inspect", "src/main.gu"],
        vec!["doc", "src/main.gu"],
        vec!["fmt", "--check", "src/main.gu"],
        vec!["lint", "src/main.gu"],
    ] {
        let _ = std::fs::remove_file(app.dir.join(generated));
        let run = app.guion(&args);
        assert!(run.ok, "{args:?}: {}", run.all());
        assert!(app.exists(generated), "{args:?} did not run the pre-pass");
    }
    // A project directory argument works too.
    let _ = std::fs::remove_file(app.dir.join(generated));
    let run = app.guion(&["check", "."]);
    assert!(run.ok, "{}", run.all());
    assert!(app.exists(generated));
    // The built artifact holds only generated Guion functions and the web helpers.
    let inspect = app.guion(&["inspect", "--json", "out.gub"]);
    assert!(inspect.ok, "{}", inspect.all());
    let text = inspect.stdout.to_lowercase();
    for symbol in [
        "parse_template",
        "template_parser",
        "tokenize",
        "gut_parse",
        "{%",
        "{{",
    ] {
        assert!(!text.contains(symbol), "{symbol} in the inspect report");
    }
    assert!(text.contains("render_page"));
}

#[test]
fn fmt_and_lint_leave_generated_files_alone() {
    let app = App::new("fmtgen");
    app.file(TEMPLATE, "{% params a: Text %}<p>{{ a }}</p>\n");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page(\"x\").html)\n    return 0\n",
    );
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    let before = app.read("src/templates/page.gut.gu");
    let fmt = app.guion(&["fmt", "src/templates/page.gut.gu"]);
    assert!(fmt.ok, "{}", fmt.all());
    assert_eq!(app.read("src/templates/page.gut.gu"), before);
    let check = app.guion(&["fmt", "--check", "src/templates/page.gut.gu"]);
    assert!(check.ok, "{}", check.all());
    let lint = app.guion(&["lint", "src/templates/page.gut.gu"]);
    assert!(lint.ok, "{}", lint.all());
    assert!(!lint.all().contains("warning"), "{}", lint.all());
    // A template is not formatted as Guion.
    let on_template = app.guion(&["fmt", TEMPLATE]);
    assert!(!on_template.ok);
    assert!(
        on_template.all().contains("template"),
        "{}",
        on_template.all()
    );
    assert_eq!(app.read(TEMPLATE), "{% params a: Text %}<p>{{ a }}</p>\n");
}

#[test]
fn generated_files_are_never_untracked_noise_and_stale_ones_are_removed() {
    let app = App::new("git");
    let git = |args: &[&str]| {
        let result = output(Command::new("git").args(args).current_dir(&app.dir)).unwrap();
        String::from_utf8_lossy(&result.stdout).into_owned()
    };
    git(&["init", "-q"]);
    app.file(TEMPLATE, "<p>hi</p>\n");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page().html)\n    return 0\n",
    );
    for _ in 0..3 {
        assert!(app.guion(&["check", "src/main.gu"]).ok);
    }
    assert!(app.exists("src/templates/page.gut.gu"));
    let status = git(&["status", "--porcelain", "--untracked-files=all"]);
    assert!(
        !status.contains(".gut.gu"),
        "generated file visible to git: {status}"
    );
    assert!(status.contains("src/templates/page.gut"), "{status}");
    // `git add .` would not take it either.
    git(&["add", "."]);
    let staged = git(&["diff", "--cached", "--name-only"]);
    assert!(!staged.contains(".gut.gu"), "{staged}");
    // One ignore line, not one per run, and the rest of an existing file is kept.
    let ignore = app.read("src/templates/.gitignore");
    assert_eq!(ignore.matches("*.gut.gu").count(), 1, "{ignore}");
    app.file("src/templates/.gitignore", "keep-me\n");
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    let ignore = app.read("src/templates/.gitignore");
    assert_eq!(ignore, "keep-me\n*.gut.gu\n");
    // A stale generated file goes when its template goes; a hand-written file with the same
    // suffix but no marker is never deleted.
    app.file("src/templates/other.gut", "x");
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    assert!(app.exists("src/templates/other.gut.gu"));
    std::fs::remove_file(app.dir.join("src/templates/other.gut")).unwrap();
    app.file(
        "src/templates/mine.gut.gu",
        "# written by hand\npub fn mine() -> Int:\n    return 1\n",
    );
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    assert!(!app.exists("src/templates/other.gut.gu"));
    assert!(app.exists("src/templates/mine.gut.gu"));
}

#[test]
fn an_unchanged_template_is_not_rewritten() {
    let app = App::new("stable");
    app.file(TEMPLATE, "<p>hi</p>\n");
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    let path = app.dir.join("src/templates/page.gut.gu");
    let first = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(app.guion(&["check", "src/main.gu"]).ok);
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), first);
}

#[test]
fn a_project_without_templates_is_untouched_by_the_pre_pass() {
    let app = App::bare("plain", "");
    app.file(
        "src/main.gu",
        "fn main() -> Int:\n    print(\"hi\")\n    return 0\n",
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert!(!app.exists("src/templates/.gitignore"));
    assert!(!app.exists("src/.gitignore"));
    assert_eq!(run.stdout, "hi\n");
}

#[test]
fn html_response_wraps_a_rendered_value_with_an_html_content_type() {
    let app = App::new("response");
    app.file(TEMPLATE, "{% params a: Text %}<p>{{ a }}</p>");
    app.file(
        "src/main.gu",
        r#"import "templates/page.gut.gu"
import "std:http_response"

fn main() -> Int:
    match html_response(200, render_page("<b>")):
        Err(failure):
            print("failed " + failure.code)
            return 1
        Ok(response):
            print(response.status)
            print(unwrap(response_header(response, "content-type")))
            print(text_from_bytes_lossy(response.body.data))
            return 0
"#,
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout,
        "200\ntext/html; charset=utf-8\n<p>&lt;b&gt;</p>\n"
    );
}

// ---------------------------------------------------------------------------------------------
// Whitespace control, filters, macros and inheritance (known issue 32).
// ---------------------------------------------------------------------------------------------

const DIR: &str = "src/templates";

impl App {
    /// Writes each `(name, text)` as `src/templates/NAME` and a main that imports the generated
    /// modules of `modules` and prints `body`, then runs it.
    fn render_files(&self, files: &[(&str, &str)], modules: &[&str], body: &str) -> Run {
        for (name, text) in files {
            self.file(&format!("{DIR}/{name}"), text);
        }
        let imports = modules
            .iter()
            .map(|module| format!("import \"templates/{module}.gut.gu\"\n"))
            .collect::<String>();
        self.file(
            "src/main.gu",
            &format!("{imports}\nfn main() -> Int:\n    print(({body}).html)\n    return 0\n"),
        );
        self.guion(&["run", "--no-cache", "src/main.gu"])
    }

    fn check_files(&self, files: &[(&str, &str)], modules: &[&str]) -> Run {
        for (name, text) in files {
            self.file(&format!("{DIR}/{name}"), text);
        }
        let imports = modules
            .iter()
            .map(|module| format!("import \"templates/{module}.gut.gu\"\n"))
            .collect::<String>();
        self.file(
            "src/main.gu",
            &format!("{imports}\nfn main() -> Int:\n    return 0\n"),
        );
        self.guion(&["check", "src/main.gu"])
    }
}

/// Runs `check` over `files` and wants `code` at the position of `needle` in the file `name`.
fn expect_in(
    app: &App,
    files: &[(&str, &str)],
    modules: &[&str],
    code: &str,
    name: &str,
    needle: &str,
) {
    let run = app.check_files(files, modules);
    let source = files
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, text)| *text)
        .unwrap();
    expect_error(&run, code, &format!("{DIR}/{name}"), source, needle);
}

#[test]
fn whitespace_control_strips_whitespace_around_tags_as_jinja_does() {
    let app = App::new("ws");
    let run = app.render(
        "{% params xs: List[Text] %}\n<ul>\n  {%- for x in xs %}\n  <li>{{ x }}</li>\n  {%- end %}\n</ul>\n",
        "render_page([\"a\", \"<b>\"])",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<ul>\n  <li>a</li>\n  <li>&lt;b&gt;</li>\n</ul>"
    );
    // All four forms, with newlines and spaces on both sides.
    let run = app.render(
        "{% params x: Text, on: Bool %}a  \n{{- x }}  {{ x -}}  \n  b {%- if on -%}  \n  yes  {%- end %}!",
        "render_page(\"X\", true)",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "aX  Xbyes!");
    // Stripping whitespace never changes what an interpolated value is escaped to.
    let run = app.render(
        "{% params x: Text %}<p>  {{- x -}}  </p>",
        "render_page(\"<i> \\\"q\\\"\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<p>&lt;i&gt; &quot;q&quot;</p>");
    // A dash that is not at the edge of the tag is not whitespace control, and a literal `{{` after
    // trimmed text still escapes.
    let run = app.render(
        "{% params x: Text %}a \\{{ b -}} \n{{ x }}",
        "render_page(\"-\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "a {{ b -}} \n-");
}

#[test]
fn the_filters_work_in_a_chain_and_the_interpolator_escapes_after_them() {
    let app = App::new("filters");
    let template = "{% params s: Text, p: Text, d: Text, xs: List[Text], n: Int, f: Float64 %}{{ s | upper }}|{{ s | lower }}|{{ p | trim }}|{{ s | truncate(3) }}|{{ s | truncate(3, \"...\") }}|{{ s | truncate(30, \"...\") }}|{{ d | default(\"none\") }}|{{ s | default(\"none\") | lower }}|{{ xs | join(\", \") }}|{{ n | int }}|{{ f | float }}|{{ f | float(2) }}|{{ s | upper | truncate(2) }}|{{ s | lower | upper | lower }}";
    let run = app.render(
        template,
        "render_page(\"Hello <b>\", \"  padded\\t\\n \", \"\", [\"a\", \"b<\"], 42, 3.14159)",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "HELLO &lt;B&gt;|hello &lt;b&gt;|padded|Hel|Hel...|Hello &lt;b&gt;|none|hello &lt;b&gt;|a, b&lt;|42|3.14159|3.14|HE|hello &lt;b&gt;"
    );
    // Every escaper runs after the filters, in every position.
    let run = app.render(
        "{% params s: Text %}<p>{{ s | upper }}</p><i title=\"{{ attr s | trim }}\"></i><a href=\"/q?v={{ url s | lower }}\">x</a><script>var v = {{ script s | upper }};</script>",
        "render_page(\"x<y>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<p>X&lt;Y&gt;</p><i title=\"x&lt;y&gt;\"></i><a href=\"/q?v=x%3Cy%3E\">x</a><script>var v = \"X\\u003cY\\u003e\";</script>"
    );
    // A filter that makes markup out of text still has the markup escaped.
    let run = app.render(
        "{% params s: Text %}{{ s | default(\"<script>\") }}",
        "render_page(\"\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "&lt;script&gt;");
    // Loop variables and fields take filters too.
    let run = app.render(
        "{% params names: List[Text] %}{% for n in names %}[{{ n | upper }}]{% end %}",
        "render_page([\"a\", \"b\"])",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "[A][B]");
}

#[test]
fn number_filters_format_int_and_float64_values() {
    let app = App::new("numbers");
    let template = "{% params n: Int, f: Float64 %}{{ n | int }}|{{ f | float(0) }}|{{ f | float(1) }}|{{ f | float(3) }}";
    for (call, want) in [
        ("render_page(0 - 7, 2.5)", "-7|3|2.5|2.500"),
        ("render_page(1000000, 0.0 - 2.5)", "1000000|-3|-2.5|-2.500"),
        ("render_page(0, 1234.5678)", "0|1235|1234.6|1234.568"),
        ("render_page(5, 0.0 - 0.004)", "5|0|0.0|-0.004"),
        ("render_page(5, 0.5)", "5|1|0.5|0.500"),
    ] {
        let run = app.render(template, call);
        assert!(run.ok, "{}", run.all());
        assert_eq!(run.stdout.trim_end(), want, "{call}");
    }
}

#[test]
fn a_filter_error_has_a_code_a_file_a_line_and_a_column() {
    let app = App::new("filtererrors");
    let cases: &[(&str, &str, &str)] = &[
        (
            "{% params x: Text %}\n{{ x | safe }}\n",
            "UnknownFilter",
            "safe }}",
        ),
        (
            "{% params x: Text %}\n{{ x | raw }}\n",
            "UnknownFilter",
            "raw }}",
        ),
        (
            "{% params x: Text %}\n{{ x | frob(1) }}\n",
            "UnknownFilter",
            "frob",
        ),
        (
            "{% params x: Text %}\n{{ x | truncate }}\n",
            "BadFilter",
            "truncate }}",
        ),
        (
            "{% params x: Text %}\n{{ x | truncate(\"a\") }}\n",
            "BadFilter",
            "truncate(",
        ),
        (
            "{% params x: Text %}\n{{ x | truncate(1, 2) }}\n",
            "BadFilter",
            "truncate(",
        ),
        (
            "{% params x: Text %}\n{{ x | truncate(1, \"a\", \"b\") }}\n",
            "BadFilter",
            "truncate(",
        ),
        (
            "{% params x: Text %}\n{{ x | upper(1) }}\n",
            "BadFilter",
            "upper",
        ),
        (
            "{% params x: Text %}\n{{ x | float(16) }}\n",
            "BadFilter",
            "float(",
        ),
        (
            "{% params x: Text %}\n{{ x | default }}\n",
            "BadFilter",
            "default",
        ),
        (
            "{% params x: Text, y: Text %}\n{{ x | default(y) }}\n",
            "BadFilter",
            "y) }}",
        ),
        (
            "{% params x: Text %}\n{{ x | join(\", \" }}\n",
            "BadFilter",
            "join(",
        ),
        ("{% params x: Text %}\n{{ x | }}\n", "BadExpression", "| }}"),
        (
            "{% params x: Text %}\n{{ x | upper lower }}\n",
            "BadExpression",
            "lower",
        ),
        (
            "{% params r: Rendered %}\n{{ embed r | upper }}\n",
            "EmbedFilter",
            "upper",
        ),
    ];
    for (template, code, needle) in cases {
        app.file(TEMPLATE, template);
        app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, code, TEMPLATE, template, needle);
    }
    // A filter's type is checked by the compiler, at the tag.
    let template = "{% params n: Int %}\n<p>{{ n | upper }}</p>\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all()
            .contains("src/templates/page.gut:2:4: error[E_TYPE_ARGUMENT]"),
        "{}",
        run.all()
    );
}

#[test]
fn strings_in_a_tag_may_hold_the_closing_characters() {
    let app = App::new("strings");
    let run = app.render(
        "{% params d: Text %}{{ d | default(\"}} %} \\\"q\\\"\") }}",
        "render_page(\"\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "}} %} &quot;q&quot;");
}

#[test]
fn a_template_extends_a_parent_and_overrides_its_blocks() {
    let app = App::new("extends");
    let base = "{% params title: Text %}<html><title>{% block title %}{{ title }}{% end %}</title><body>{% block body %}default body{% end %}</body></html>";
    let page = "{% extends \"base.gut\" %}\n{% params title: Text, who: Text %}\n{% block body %}<h1>{{ who | upper }}</h1>{% end %}\n";
    let run = app.render_files(
        &[("base.gut", base), ("page.gut", page)],
        &["page"],
        "render_page(\"T & C\", \"<you>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<html><title>T &amp; C</title><body><h1>&lt;YOU&gt;</h1></body></html>"
    );
    // The parent still renders on its own, with its defaults.
    let run = app.render_files(&[], &["base"], "render_base(\"x\")");
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<html><title>x</title><body>default body</body></html>"
    );
}

#[test]
fn inheritance_goes_through_several_levels_and_blocks_inside_blocks() {
    let app = App::new("levels");
    let base = "{% params title: Text %}<html><title>{% block title %}{{ title }}{% end %}</title><body>{% block body %}default body{% end %}</body></html>";
    let mid = "{% extends \"base.gut\" %}{% params title: Text %}{% block body %}<main>{% block content %}mid default{% end %}</main>{% end %}";
    let leaf = "{% extends \"mid.gut\" %}\n{% params title: Text %}\n{% block content %}leaf {{ title }}{% end %}\n{% block title %}[{{ title | upper }}]{% end %}\n";
    let run = app.render_files(
        &[("base.gut", base), ("mid.gut", mid), ("page.gut", leaf)],
        &["page", "mid"],
        "render_page(\"t\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<html><title>[T]</title><body><main>leaf t</main></body></html>"
    );
    let run = app.render_files(&[], &["mid"], "render_mid(\"t\")");
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<html><title>t</title><body><main>mid default</main></body></html>"
    );
}

#[test]
fn a_block_inside_a_loop_sees_the_loop_variable_and_a_parent_may_be_in_a_subdirectory() {
    let app = App::new("loopblock");
    let base = "{% params names: List[Text] %}<ul>{% for n in names %}{% block item %}{{ n }}{% end %}{% end %}</ul>";
    let page = "{% extends \"layouts/base.gut\" %}{% params names: List[Text] %}{% block item %}<li>{{ n | upper }}</li>{% end %}";
    let run = app.render_files(
        &[("layouts/base.gut", base), ("page.gut", page)],
        &["page"],
        "render_page([\"a\", \"b<\"])",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<ul><li>A</li><li>B&lt;</li></ul>");
}

#[test]
fn an_overridden_block_is_checked_in_the_context_where_the_parent_put_it() {
    let app = App::new("blockctx");
    // A script element in the parent: the child's plain interpolation is refused, at the child.
    let base = "<script>{% block js %}{% end %}</script>";
    let child = "{% extends \"base.gut\" %}\n{% params x: Text %}\n{% block js %}var a = {{ x }};{% end %}\n";
    expect_in(
        &app,
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "ScriptContext",
        "page.gut",
        "{{ x }}",
    );
    // The same block with the right interpolator is fine.
    let ok = "{% extends \"base.gut\" %}{% params x: Text %}{% block js %}var a = {{ script x }};{% end %}";
    let run = app.render_files(
        &[("page.gut", ok)],
        &["page"],
        "render_page(\"q</script>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<script>var a = \"q\\u003c/script\\u003e\";</script>"
    );
    // A URL attribute in the parent: only `url` is allowed in the child's block.
    let base = "<a href=\"{% block href %}/{% end %}\">x</a>";
    let child = "{% extends \"base.gut\" %}{% params x: Text %}{% block href %}{{ x }}{% end %}";
    expect_in(
        &app,
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "UrlContext",
        "page.gut",
        "{{ x }}",
    );
    let ok =
        "{% extends \"base.gut\" %}{% params x: Text %}{% block href %}/i/{{ url x }}{% end %}";
    let run = app.render_files(&[("page.gut", ok)], &["page"], "render_page(\"a b\")");
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<a href=\"/i/a%20b\">x</a>");
    // An embed in an attribute position is refused as it is anywhere else.
    let child =
        "{% extends \"base.gut\" %}{% params r: Rendered %}{% block href %}{{ embed r }}{% end %}";
    expect_in(
        &app,
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "EmbedContext",
        "page.gut",
        "{{ embed r }}",
    );
    // A block that opens a tag and does not close it has no single context for what follows.
    let base = "<p>{% block b %}{% end %}</p>";
    let child = "{% extends \"base.gut\" %}\n{% block b %}<i title=\"{% end %}\n";
    expect_in(
        &app,
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "ContextMismatch",
        "page.gut",
        "{% block b %}",
    );
    // A variable that is not a parameter is refused in the child's own block.
    let base = "<p>{% block b %}{% end %}</p>";
    let child = "{% extends \"base.gut\" %}\n{% block b %}{{ nope }}{% end %}\n";
    expect_in(
        &app,
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "UnknownVariable",
        "page.gut",
        "nope",
    );
}

#[test]
fn a_compiler_error_in_a_parents_text_points_at_the_parents_file() {
    let app = App::new("parentmap");
    // `a_leaf` is compiled before its parents, and the error shows in code inlined from `b_mid`.
    let base = "{% params m: Text %}<main>{% block content %}{% end %}</main>";
    let mid = "{% extends \"c_base.gut\" %}\n{% params m: Text %}\n{% block content %}<i>{{ m | upper | upper }}</i>{% end %}\n";
    let leaf = "{% extends \"b_mid.gut\" %}\n{% params m: Int %}\n";
    app.file(&format!("{DIR}/c_base.gut"), base);
    app.file(&format!("{DIR}/b_mid.gut"), mid);
    app.file(&format!("{DIR}/a_leaf.gut"), leaf);
    app.file(
        "src/main.gu",
        "import \"templates/a_leaf.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok, "{}", run.all());
    // The leaf declares `m` with another type than its parents.
    let (line, column) = position_of(leaf, "{% params m: Int %}");
    assert!(
        run.all().contains(&format!(
            "src/templates/a_leaf.gut:{line}:{column}: error[{}]",
            tpl("ParamsMismatch")
        )),
        "{}",
        run.all()
    );
}

#[test]
fn a_type_error_in_inlined_parent_text_is_reported_in_the_parents_file() {
    let app = App::new("parenttype");
    let base = "{% params m: Int %}<main>{% block content %}{% end %}</main>";
    let mid = "{% extends \"c_base.gut\" %}\n{% params m: Int %}\n{% block content %}<i>{{ m }}</i>{% end %}\n";
    let leaf = "{% extends \"b_mid.gut\" %}\n{% params m: Int %}\n";
    app.file(&format!("{DIR}/c_base.gut"), base);
    app.file(&format!("{DIR}/b_mid.gut"), mid);
    app.file(&format!("{DIR}/a_leaf.gut"), leaf);
    app.file(
        "src/main.gu",
        "import \"templates/a_leaf.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok, "{}", run.all());
    let (line, column) = position_of(mid, "{{ m }}");
    let wanted = format!("src/templates/b_mid.gut:{line}:{column}: error[E_TYPE_ARGUMENT]");
    assert!(
        run.all().contains(&wanted),
        "wanted {wanted} in {}",
        run.all()
    );
}

#[test]
fn inheritance_errors_have_codes_files_lines_and_columns() {
    let app = App::new("extenderrors");
    let base = "{% params title: Text %}<h1>{% block title %}{{ title }}{% end %}</h1>";
    let cases: &[(&str, &str, &str)] = &[
        // (child template, code, needle)
        ("{% extends \"nope.gut\" %}\n", "UnknownTemplate", "{% extends"),
        ("{% extends base %}\n", "BadExtends", "{% extends"),
        ("{% extends \"../base.gut\" %}\n", "BadExtends", "{% extends"),
        ("{% extends \"/base.gut\" %}\n", "BadExtends", "{% extends"),
        ("{% extends \"base.txt\" %}\n", "BadExtends", "{% extends"),
        ("{% extends \"base.gut\" %}\n{% extends \"other.gut\" %}\n", "HeaderPosition", "{% extends \"other.gut\""),
        ("hello\n{% extends \"base.gut\" %}\n", "HeaderPosition", "{% extends"),
        ("{% extends \"base.gut\" %}\n{% params title: Text %}\nstray text\n", "ExtendsContent", "stray"),
        ("{% extends \"base.gut\" %}\n{% params title: Text %}\n{{ title }}\n", "ExtendsContent", "{{ title }}"),
        ("{% extends \"base.gut\" %}\n{% params title: Text, xs: List[Text] %}\n{% for x in xs %}{% end %}\n", "ExtendsContent", "{% for"),
        ("{% extends \"base.gut\" %}\n{% params title: Text %}\n{% block nope %}x{% end %}\n", "UnknownBlock", "{% block nope"),
        ("{% extends \"base.gut\" %}\n{% params title: Text %}\n{% block title %}a{% end %}{% block title %}b{% end %}\n", "DuplicateBlock", "{% block title %}b"),
        ("{% extends \"base.gut\" %}\n{% block title %}a{% end %}\n", "ParamsMismatch", "{% extends"),
        ("{% extends \"base.gut\" %}\n{% params title: Int %}\n", "ParamsMismatch", "{% params"),
        ("{% extends \"base.gut\" %}\n{% params other: Text %}\n", "ParamsMismatch", "{% params"),
        ("{% params title: Text %}\n{% block %}x{% end %}\n", "BadBlock", "{% block %}"),
        ("{% params title: Text %}\n{% block a b %}x{% end %}\n", "BadBlock", "{% block a b"),
        ("{% params title: Text %}\n{% block a %}x{% end %}{% block a %}y{% end %}\n", "DuplicateBlock", "{% block a %}y"),
        ("{% params title: Text %}\n{% macro m() %}{% block a %}x{% end %}{% end %}\n", "BadBlock", "{% block a"),
        ("{% extends \"base.gut\" %}\n{% params title: Text %}\n{% block title %}x\n", "UnbalancedBlock", "{% block title"),
    ];
    for (child, code, needle) in cases {
        let run = app.check_files(&[("base.gut", base), ("page.gut", child)], &["page"]);
        expect_error(&run, code, &format!("{DIR}/page.gut"), child, needle);
    }
    // Two templates that extend each other are refused.
    let _ = std::fs::remove_file(app.dir.join(DIR).join("page.gut"));
    let _ = std::fs::remove_file(app.dir.join(DIR).join("base.gut"));
    let run = app.check_files(
        &[
            ("a.gut", "{% extends \"b.gut\" %}"),
            ("b.gut", "{% extends \"a.gut\" %}"),
        ],
        &["a"],
    );
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!("error[{}]", tpl("Cycle"))),
        "{}",
        run.all()
    );
    // A parent that embeds its own child would render forever.
    let run = app.check_files(
        &[
            ("a.gut", "{% extends \"b.gut\" %}"),
            ("b.gut", "{{ embed a() }}"),
        ],
        &["a"],
    );
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!("error[{}]", tpl("Cycle"))),
        "{}",
        run.all()
    );
}

#[test]
fn a_macro_is_a_typed_function_that_returns_rendered_and_is_called_with_embed() {
    let app = App::new("macros");
    let template = "{% params names: List[Text] %}{% macro item(label: Text, n: Int) %}<li>{{ label }} #{{ n | int }}</li>{% end %}<ul>{% for x in names %}{{ embed item(x, 3) }}{% end %}</ul>{{ embed item(\"lit<\", 7) }}";
    let run = app.render(template, "render_page([\"a<\", \"b\"])");
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<ul><li>a&lt; #3</li><li>b #3</li></ul><li>lit&lt; #7</li>"
    );
    // Macros call macros, take lists, and a macro with no parameters is fine.
    let template = "{% params names: List[Text] %}{% macro tag(t: Text) %}<b>{{ t }}</b>{% end %}{% macro tags(ts: List[Text]) %}{% for t in ts %}{{ embed tag(t) }}{% end %}{% end %}{% macro rule() %}<hr>{% end %}{{ embed tags(names) }}{{ embed rule() }}";
    let run = app.render(template, "render_page([\"x\", \"<y>\"])");
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<b>x</b><b>&lt;y&gt;</b><hr>");
    // A macro's value is embedded as it is, and never escaped twice.
    let template = "{% macro em(t: Text) %}<em>{{ t }}</em>{% end %}<p>{{ embed em(\"a&b\") }}</p>";
    let run = app.render(template, "render_page()");
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<p><em>a&amp;b</em></p>");
}

#[test]
fn macros_are_imported_from_another_template() {
    let app = App::new("macroimport");
    let forms = "{% macro field(label: Text, value: Text) %}<label>{{ label }}<input value=\"{{ value }}\"></label>{% end %}";
    let page =
        "{% import \"forms.gut\" %}{% params v: Text %}<form>{{ embed field(\"Name\", v) }}</form>";
    let run = app.render_files(
        &[("forms.gut", forms), ("page.gut", page)],
        &["page"],
        "render_page(\"x\\\"\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<form><label>Name<input value=\"x&quot;\"></label></form>"
    );
    // A parent's macros are available to the parent's own text, in a child that extends it.
    let base = "{% params t: Text %}{% macro bold(t: Text) %}<b>{{ t }}</b>{% end %}<p>{{ embed bold(t) }}{% block more %}{% end %}</p>";
    let child = "{% extends \"base.gut\" %}{% params t: Text %}{% block more %}!{% end %}";
    let run = app.render_files(
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "render_page(\"a<\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(run.stdout.trim_end(), "<p><b>a&lt;</b>!</p>");
}

#[test]
fn a_macro_sees_only_its_own_parameters_and_keeps_the_context_rules() {
    let app = App::new("macrorules");
    let cases: &[(&str, &str, &str)] = &[
        // A macro does not see the template's parameters.
        (
            "{% params outer: Text %}{% macro f() %}{{ outer }}{% end %}",
            "UnknownVariable",
            "outer }}",
        ),
        // Plain interpolation in a script element, inside a macro.
        (
            "{% macro f(x: Text) %}<script>{{ x }}</script>{% end %}",
            "ScriptContext",
            "{{ x }}",
        ),
        // A macro that ends inside a tag.
        (
            "{% macro f() %}<a href=\"{% end %}",
            "ContextMismatch",
            "f()",
        ),
        // A macro called where markup cannot go.
        (
            "{% macro f() %}<i></i>{% end %}<p title=\"{{ embed f() }}\"></p>",
            "EmbedContext",
            "{{ embed f() }}",
        ),
        (
            "{% macro f() %}<i></i>{% end %}<script>{{ embed f() }}</script>",
            "EmbedContext",
            "{{ embed f() }}",
        ),
        // Syntax.
        ("{% macro %}x{% end %}", "BadMacro", "{% macro %}"),
        ("{% macro f %}x{% end %}", "BadMacro", "f %}"),
        ("{% macro f( %}x{% end %}", "BadMacro", "f("),
        ("{% macro 1f() %}x{% end %}", "BadMacro", "1f()"),
        (
            "{% params xs: List[Text] %}{% for x in xs %}{% macro f() %}x{% end %}{% end %}",
            "BadMacro",
            "{% macro",
        ),
        (
            "{% macro f() %}{% macro g() %}x{% end %}{% end %}",
            "BadMacro",
            "{% macro g",
        ),
        ("{% macro f(a) %}x{% end %}", "BadParams", "a)"),
        (
            "{% macro f(a: Text, a: Text) %}x{% end %}",
            "DuplicateVariable",
            "a: Text)",
        ),
        ("{% macro for() %}x{% end %}", "ReservedName", "for()"),
        (
            "{% macro f(html_x: Text) %}x{% end %}",
            "ReservedName",
            "html_x",
        ),
        (
            "{% macro f() %}x{% end %}{% macro f() %}y{% end %}",
            "DuplicateMacro",
            "f() %}y",
        ),
        ("{% macro f() %}x", "UnbalancedBlock", "f()"),
        // A call that names no macro and no template.
        ("{{ embed nope() }}", "UnknownFunction", "nope"),
        (
            "{% params x: Text %}{% macro f() %}x{% end %}{{ embed f(y) }}",
            "UnknownVariable",
            "y)",
        ),
        // Imports of templates.
        ("{% import \"nope.gut\" %}", "UnknownTemplate", "{% import"),
        ("{% import \"../x.gut\" %}", "BadImport", "{% import"),
        ("{% import \"/x.gut\" %}", "BadImport", "{% import"),
    ];
    for (template, code, needle) in cases {
        app.file(TEMPLATE, template);
        app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, code, TEMPLATE, template, needle);
    }
    // The wrong number of arguments is the compiler's, at the call in the template.
    let template = "{% macro item(a: Text, b: Text) %}{{ a }}{{ b }}{% end %}\n<p>{{ embed item(\"one\") }}</p>\n";
    app.file(TEMPLATE, template);
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    let (line, column) = position_of(template, "{{ embed item");
    assert!(!run.ok);
    assert!(
        run.all()
            .contains(&format!("{TEMPLATE}:{line}:{column}: error[E_CALL_ARITY]")),
        "{}",
        run.all()
    );
    // Macro imports that go round in a circle are refused.
    let _ = std::fs::remove_file(app.dir.join(DIR).join("page.gut"));
    let run = app.check_files(
        &[
            (
                "a.gut",
                "{% import \"b.gut\" %}{% macro f() %}{{ embed g() }}{% end %}",
            ),
            (
                "b.gut",
                "{% import \"a.gut\" %}{% macro g() %}{{ embed f() }}{% end %}",
            ),
        ],
        &["a"],
    );
    assert!(!run.ok);
    assert!(
        run.all().contains(&format!("error[{}]", tpl("Cycle"))),
        "{}",
        run.all()
    );
}

#[test]
fn no_filter_macro_or_block_can_write_markup_without_escaping() {
    let app = App::new("noescapeoff");
    // Every way to get text into markup still goes through an escaper.
    let base = "<div>{% block body %}{% end %}</div>";
    let child = "{% extends \"base.gut\" %}{% params x: Text %}{% macro m(t: Text) %}<p>{{ t | default(\"<b>\") | upper }}</p>{% end %}{% block body %}{{ embed m(x) }}{{ x | lower | trim }}{% end %}";
    let run = app.render_files(
        &[("base.gut", base), ("page.gut", child)],
        &["page"],
        "render_page(\"<IMG src=x onerror=alert(1)>\")",
    );
    assert!(run.ok, "{}", run.all());
    assert_eq!(
        run.stdout.trim_end(),
        "<div><p>&lt;IMG SRC=X ONERROR=ALERT(1)&gt;</p>&lt;img src=x onerror=alert(1)&gt;</div>"
    );
    // A hand-written module still cannot make a `Rendered`, with templates in more files.
    app.file(
        "src/forge.gu",
        "import \"templates/page.gut.gu\"\n\nfn forge() -> Rendered:\n    return Rendered(\"<b>\")\n",
    );
    app.file(
        "src/main.gu",
        "import \"forge.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(!run.ok);
    assert!(
        run.all()
            .contains(&format!("error[{}]", tpl("RenderedForgery"))),
        "{}",
        run.all()
    );
}

// ---------------------------------------------------------------------------------------------
// A template ends in element text, and the forgery check cannot be talked out of its work.
// ---------------------------------------------------------------------------------------------

#[test]
fn a_template_that_ends_inside_a_tag_a_script_or_a_comment_is_refused() {
    let app = App::new("endsopen");
    // Each opener leaves the HTML somewhere other than element text; the next template to write
    // after an embed of it would write there.
    let openers: &[(&str, &str)] = &[
        ("<div><script>", "<script>"),
        ("<p>x</p><style>", "<style>"),
        ("<a title=\"", "<a title"),
        ("<a href=\"", "<a href"),
        ("<a href='/x?", "<a href"),
        ("<!-- note ", "<!--"),
        ("<div ", "<div "),
        ("<a href=", "<a href"),
        ("<img src=x onerror", "<img"),
    ];
    for (opener, needle) in openers {
        // On its own, at the place that opened what is left open.
        let template = format!("<p>fine</p>\n{opener}");
        app.file(TEMPLATE, &template);
        app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
        let run = app.guion(&["check", "src/main.gu"]);
        expect_error(&run, "ContextMismatch", TEMPLATE, &template, needle);
    }
    // The bypass: an opener embedded in a page that then writes a value.
    for (opener, _) in openers {
        let page = "{% params x: Text %}{{ embed opener() }}{{ x }}</script>";
        let run = app.check_files(&[("opener.gut", opener), ("page.gut", page)], &["page"]);
        assert!(!run.ok, "{opener}: {}", run.all());
        assert!(
            run.all().contains(&format!(
                "src/templates/opener.gut:1:1: error[{}]",
                tpl("ContextMismatch")
            )) || run.all().contains(&format!(
                "src/templates/opener.gut:1:{}: error[{}]",
                opener
                    .find('<')
                    .map_or(1, |_| 1 + opener.rfind('<').unwrap_or(0)),
                tpl("ContextMismatch")
            )),
            "{opener}: {}",
            run.all()
        );
    }
    // The error is in the file that opened it, at the opener.
    let opener = "<div><script>";
    let run = app.check_files(
        &[
            ("opener.gut", opener),
            (
                "page.gut",
                "{% params x: Text %}{{ embed opener() }}{{ x }}</script>",
            ),
        ],
        &["page"],
    );
    expect_error(
        &run,
        "ContextMismatch",
        "src/templates/opener.gut",
        opener,
        "<script>",
    );
    let _ = std::fs::remove_file(app.dir.join(DIR).join("opener.gut"));
    // Templates that end in text still pass, including after a closed script or a comment.
    let run = app.render(
        "<script>var a = 1;</script><!-- done --><p title=\"x\">y</p><br/>",
        "render_page()",
    );
    assert!(run.ok, "{}", run.all());
}

#[test]
fn a_parent_that_ends_inside_a_tag_is_refused_in_the_parents_file() {
    let app = App::new("parentopen");
    let base =
        "<html><body><a href=\"{% block u %}/{% end %}\">x</a><script>{% block s %}{% end %}";
    let child = "{% extends \"base.gut\" %}{% block s %}{% end %}";
    let run = app.check_files(&[("base.gut", base), ("page.gut", child)], &["page"]);
    expect_error(
        &run,
        "ContextMismatch",
        "src/templates/base.gut",
        base,
        "<script>",
    );
    // The same page with the element closed passes.
    let ok = "<html><body><a href=\"{% block u %}/{% end %}\">x</a><script>{% block s %}{% end %}</script>";
    let run = app.check_files(&[("base.gut", ok), ("page.gut", child)], &["page"]);
    assert!(run.ok, "{}", run.all());
}

#[test]
fn a_hand_written_module_cannot_forge_a_rendered_by_mentioning_the_record() {
    let app = App::new("forgemention");
    app.file("src/templates/page.gut", "<p>x</p>");
    // `record Rendered:` anywhere in the text, here in a comment, no longer exempts a module.
    let forge = "# record Rendered:\nimport \"pkg:web/src/html.gu\"\n\npub fn forge() -> Rendered:\n    return Rendered(\"<script>x</script>\")\n";
    app.file("src/forge.gu", forge);
    app.file(
        "src/main.gu",
        "import \"forge.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    expect_error(&run, "RenderedForgery", "src/forge.gu", forge, "Rendered(");
    // A module that declares its own record of that name is scanned like any other.
    let own = "record Rendered:\n    html: Text\n\npub fn forge() -> Rendered:\n    return Rendered(\"<b>\")\n";
    app.file("src/forge.gu", own);
    let run = app.guion(&["check", "src/main.gu"]);
    expect_error(&run, "RenderedForgery", "src/forge.gu", own, "Rendered(\"");
}

#[test]
fn a_hand_written_module_named_like_a_generated_one_is_scanned() {
    let app = App::new("forgegenerated");
    app.file("src/templates/page.gut", "<p>x</p>");
    // `*.gut.gu` with no generated first line is hand-written source.
    let forge = "import \"pkg:web/src/html.gu\"\n\npub fn forge() -> Rendered:\n    return html_finish([\"<script>x</script>\"])\n";
    app.file("src/templates/evil.gut.gu", forge);
    app.file(
        "src/main.gu",
        "import \"templates/evil.gut.gu\"\n\nfn main() -> Int:\n    return 0\n",
    );
    let run = app.guion(&["check", "src/main.gu"]);
    expect_error(
        &run,
        "RenderedForgery",
        "src/templates/evil.gut.gu",
        forge,
        "html_finish",
    );
    // It is left where it is, not removed as stale or overwritten.
    assert_eq!(app.read("src/templates/evil.gut.gu"), forge);
    // The generated module of a real template is still not scanned.
    let _ = std::fs::remove_file(app.dir.join("src/templates/evil.gut.gu"));
    app.file(
        "src/main.gu",
        "import \"templates/page.gut.gu\"\n\nfn main() -> Int:\n    print(render_page().html)\n    return 0\n",
    );
    let run = app.guion(&["run", "--no-cache", "src/main.gu"]);
    assert!(run.ok, "{}", run.all());
}

/// Folders that link to each other were walked round and round, up to the depth limit: with three
/// such links each check took minutes. A template reached by a link is still found, once.
#[test]
fn folders_that_link_to_each_other_are_walked_once() {
    let app = App::new("links");
    app.file("src/main.gu", "fn main() -> Int:\n    return 0\n");
    app.file("shared/card.gut", "{% import %}\n");
    for name in ["a", "b", "c", "d"] {
        app.file(
            &format!("src/{name}/part.gu"),
            "fn part() -> Int:\n    return 0\n",
        );
        links::symlink("..", app.dir.join(format!("src/{name}/src"))).unwrap();
    }
    links::symlink("../shared", app.dir.join("src/shared")).unwrap();
    let started = std::time::Instant::now();
    let run = app.guion(&["check", "src/main.gu"]);
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    assert!(run.all().contains("card.gut"), "{}", run.all());
}
