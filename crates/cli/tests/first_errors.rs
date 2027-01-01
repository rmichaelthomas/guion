//! Compile errors that a newcomer meets first say what to write, and one check finds every missing
//! import.

use std::path::PathBuf;
use std::process::Command;

struct Project(PathBuf);

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "guion-first-errors-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        Project(dir)
    }

    fn guion(&self, args: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("guion starts");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn error(&self) -> String {
        let (passed, _, said) = self.guion(&["check", "main.gu"]);
        assert!(!passed);
        said
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const MISSING: &str = r#"import "helper.gu"

record Row:
    day: Date

fn text_split(s: Text) -> Text:
    return s

fn send(conn: TcpConn) -> Result[Int, StdError]:
    let text_trim = fn(s: Text) -> Text: s
    print(text_trim("a local"))
    return Ok(1)

fn main() -> Unit:
    print(f"{text_join(["a"], ",")} {text_split("a")}")
    print(text_join(["again"], ","))
    print(json_keys(json_object()))
    print(map_list(["a"], unicode_upper))
    print(json_len(json_object()))
"#;

#[test]
fn one_check_finds_every_missing_import() {
    let project = Project::new(&[
        ("main.gu", MISSING),
        (
            "helper.gu",
            "pub fn up(s: Text) -> Text:\n    return text_upper(s)\n",
        ),
    ]);
    let wanted = [
        ("main.gu:4:", "unknown type `Date`", "time"),
        ("main.gu:9:", "unknown type `TcpConn`", "net"),
        ("main.gu:15:", "unknown function `text_join`", "text"),
        ("main.gu:17:", "unknown function `json_keys`", "json"),
        ("main.gu:18:", "unknown name `unicode_upper`", "unicode"),
        ("helper.gu:2:", "unknown function `text_upper`", "text"),
    ];
    let said = project.error();
    let lines = said
        .lines()
        .filter(|line| line.contains("error["))
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), wanted.len(), "{said}");
    for (line, (place, name, module)) in lines.iter().zip(wanted) {
        assert!(
            line.contains(place)
                && line.contains(name)
                && line.ends_with(&format!(
                    "it is in `std:{module}`, add `import \"std:{module}\"`"
                )),
            "{line}"
        );
    }

    let (_, json, _) = project.guion(&["check", "--json", "main.gu"]);
    let report: guion_json::Value = guion_json::from_str(&json).unwrap();
    assert_eq!(report["diagnostic"]["line"], 4);
    let others = report["others"].as_array().unwrap();
    assert_eq!(others.len(), wanted.len() - 1);
    assert_eq!(others[4]["source"], "helper.gu");

    // With those imports the program is right: nothing was named that was not missing.
    let imports = "import \"std:time\"\nimport \"std:net\"\nimport \"std:json\"\nimport \"std:unicode\"\nimport \"std:text\"\n";
    let fixed = Project::new(&[
        (
            "main.gu",
            &format!(
                "{imports}{}",
                MISSING
                    .replace("fn text_split", "fn split_it")
                    .replace(" {text_split(", " {split_it(")
            ),
        ),
        (
            "helper.gu",
            "import \"std:text\"\n\npub fn up(s: Text) -> Text:\n    return text_upper(s)\n",
        ),
    ]);
    let (passed, _, said) = fixed.guion(&["check", "main.gu"]);
    assert!(passed, "{said}");
}

#[test]
fn std_error_alone_names_std_types() {
    let project = Project::new(&[(
        "main.gu",
        "fn f() -> Result[Int, StdError]:\n    return Ok(1)\n\nfn main() -> Unit:\n    print(1)\n",
    )]);
    let said = project.error();
    assert!(said.contains("add `import \"std:types\"`"), "{said}");
    assert_eq!(said.matches("error[").count(), 1, "{said}");
    // Beside a missing module that brings `StdError`, one import is enough; `SqlValue` is only
    // in `std:types`.
    let project = Project::new(&[(
        "main.gu",
        "fn f() -> Result[Int, StdError]:\n    print(text_trim(\"a\"))\n    return Ok(1)\n\nfn g(v: SqlValue) -> Unit:\n    print(1)\n\nfn main() -> Unit:\n    print(1)\n",
    )]);
    let said = project.error();
    assert!(said.contains("`StdError` is in `std:text`"), "{said}");
    assert_eq!(said.matches("import \"std:types\"").count(), 1, "{said}");
}

#[test]
fn a_match_used_as_a_value_shows_the_statement_that_does_the_same() {
    for (line, name) in [
        ("let port = match text_parse_int(\"3\"):", "port"),
        ("var port = match (text_parse_int(\"3\")):", "port"),
        ("set start = match text_parse_int(\"3\"):", "start"),
        ("return match text_parse_int(\"3\"):", "found"),
    ] {
        let project = Project::new(&[(
            "main.gu",
            &format!("fn main() -> Int:\n    var start = 0\n    {line}\n        Ok(n): n\n        Err(_): 0\n    return 1\n"),
        )]);
        let said = project.error();
        assert!(
            said.contains("error[E_SYNTAX]: ")
                && said.contains("`match` is a statement and gives no value")
                && said.contains(&format!("\n            set {name} = value\n")),
            "{line}: {said}"
        );
    }
    // `match` is still a name a variable can have, and another mistake beside it is its own.
    let project = Project::new(&[(
        "main.gu",
        "fn main() -> Unit:\n    let match = 1\n    let y = match\n    print(y + match)\n",
    )]);
    let (passed, _, said) = project.guion(&["check", "main.gu"]);
    assert!(passed, "{said}");
    let project = Project::new(&[(
        "main.gu",
        "fn main() -> Unit:\n    let match = 1\n    let y = match 2\n",
    )]);
    assert!(!project.error().contains("statement"));
}

/// The program that the help of `E_RESULT_TRY_ERROR` describes compiles.
#[test]
fn a_question_mark_on_another_error_type_shows_the_conversion() {
    let with = |result: &str, body: &str| {
        Project::new(&[(
            "main.gu",
            &format!("import \"std:types\"\n\nenum Problem:\n    Bad\n\nfn read(text: Text) -> Result[Int, {result}]:\n{body}\nfn main() -> Unit:\n    print(is_ok(read(\"3\")))\n"),
        )])
    };
    for (result, made) in [
        ("StdError", "std_error(problem.code, problem.message)"),
        ("Text", "problem.message"),
    ] {
        let said = with(result, "    return Ok(text_parse_int(text)?)\n").error();
        assert!(
            said.contains(&format!(
                "this is `FileError`, and the function returns `{result}`"
            )) && said.contains(&format!("            return Err({made})")),
            "{said}"
        );
        let fixed = with(
            result,
            &format!("    match text_parse_int(text):\n        Ok(value):\n            return Ok(value)\n        Err(problem):\n            return Err({made})\n"),
        );
        let (passed, out, said) = fixed.guion(&["run", "main.gu"]);
        assert!(passed && out == "true\n", "{said}");
    }
    let said = with("JsonError", "    return Ok(text_parse_int(text)?)\n").error();
    assert!(said.contains("return `Result[Int, StdError]`"), "{said}");
    let said = with("Problem", "    return Ok(text_parse_int(text)?)\n").error();
    assert!(
        said.contains("`converted` stands for the `Problem` you make from `problem`"),
        "{said}"
    );
}

/// A record or an enum on one line gets its block form, with the names that were written, and the
/// block is one that compiles.
#[test]
fn a_type_declared_on_one_line_shows_the_block() {
    for (declared, place, help, made) in [
        (
            "record Bucket(info: Int, warn: Int, error: Int, max_ms: Int)",
            "main.gu:1:14: error[E_SYNTAX]: expected `:`; each field of a record goes on a line of its own\n",
            "    record Bucket:\n        info: Int\n        warn: Int\n        error: Int\n        max_ms: Int\n",
            "let value = Bucket(0, 0, 0, 0)",
        ),
        (
            "pub record Row: name: Text, by_day: Map[Text, Int], keep: Bool = true  # a row",
            "main.gu:1:17: error[E_SYNTAX]",
            "    record Row:\n        name: Text\n        by_day: Map[Text, Int]\n        keep: Bool\n",
            "let value = Row(\"\", {}, false)",
        ),
        (
            "record Row {\n    name: Text,\n    size: Int,\n}",
            "main.gu:1:12: error[E_SYNTAX]",
            "    record Row:\n        name: Text\n        size: Int\n",
            "let value = Row(\"\", 0)",
        ),
        (
            "enum Shape: Dot | Rect(width: Int, height: Int)",
            "each variant of an enum goes on a line of its own\n",
            "    enum Shape:\n        Dot\n        Rect(width: Int, height: Int)\n",
            "let value = Rect(0, 0)",
        ),
        // What was written is no list of fields with types.
        (
            "record Pair(left, right)",
            "main.gu:1:12: error[E_SYNTAX]",
            "    record Pair:\n        first: Int\n        second: Text\n",
            "let value = Pair(0, \"\")",
        ),
    ] {
        let main = "\n\nfn main() -> Unit:\n    print(1)\n";
        let said = Project::new(&[("main.gu", &format!("{declared}{main}"))]).error();
        assert!(said.contains(place), "{said}");
        assert!(
            said.contains(&format!("\nhelp: write it as a block:\n{help}help: ")),
            "{said}"
        );
        assert!(said.contains(&format!("`{made}`")), "{said}");
        let block = help.lines().map(|line| &line[4..]).collect::<Vec<_>>().join("\n");
        let fixed = Project::new(&[(
            "main.gu",
            &format!("{block}\n\nfn main() -> Unit:\n    {made}\n    print(value)\n"),
        )]);
        let (passed, _, said) = fixed.guion(&["check", "main.gu"]);
        assert!(passed, "{said}");
    }
    // Another mistake in a block, or after one, is not taken for this.
    for source in [
        "record Row:\n    name Text\n",
        "record Row\n    name: Text\n",
        "record Row:\n    name: Text\n\nfn main() -> Unit:\n    let = 3\n",
    ] {
        let said = Project::new(&[("main.gu", source)]).error();
        assert!(!said.contains("write it as a block"), "{said}");
    }
}

#[test]
fn a_built_in_type_that_is_called_says_what_makes_one() {
    for (call, wanted) in [
        (
            "FileError(\"E_X\", \"no\")",
            "a program cannot make one\nhelp: return an error of your own: `return Err(std_error(",
        ),
        ("JsonError()", "need `import \"std:types\"`"),
        ("Int(\"5\")", "`text_parse_int(text)`"),
        ("Db()", "`guion doc Db`"),
    ] {
        let source = format!("fn main() -> Unit:\n    print({call})\n");
        let said = Project::new(&[("main.gu", &source)]).error();
        assert!(said.contains(wanted), "{said}");
    }
    for name in guion_compiler::keywords::TYPE_NAMES {
        let source = format!("fn main() -> Unit:\n    print({name}(1))\n");
        let said = Project::new(&[("main.gu", &source)]).error();
        assert!(
            said.contains(&format!("unknown function `{name}`; it is a"))
                && !said.contains("did you mean"),
            "{said}"
        );
    }
}
