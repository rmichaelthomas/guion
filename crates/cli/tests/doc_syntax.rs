//! `guion doc` answers for the language itself: every word the compiler gives a meaning has a
//! topic, and every example in the topics is a program that compiles, runs and prints what the
//! topic says.

use guion_compiler::keywords::{
    CHANNEL_CALLS, CONSTRUCTORS, FAN_OUT_CALL, KEYWORDS, PYTHON_WORDS, TASK_CALLS, TYPE_NAMES,
};
use guion_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn guion(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

/// An empty folder, so that no file there has the name that is looked up.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("guion-doc-syntax-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn said(&self, args: &[&str]) -> String {
        let output = guion(args, &self.0);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        guion_json::from_str(&self.said(args)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect()
}

/// The lists are the compiler's own, and a test beside them reads the parser's source, so a
/// keyword cannot be added to the language without a topic.
#[test]
fn every_word_of_the_language_has_a_topic() {
    let folder = Folder::new("words");
    let report = folder.json(&["doc", "--syntax", "--json"]);
    assert_eq!(report["kind"], "guion_syntax");
    let mut own = Vec::new();
    let mut foreign = Vec::new();
    for topic in report["syntax"].as_array().unwrap() {
        own.push(topic["name"].as_str().unwrap().to_owned());
        own.extend(texts(&topic["words"]));
        foreign.extend(texts(&topic["not_guion"]));
    }
    let language = [
        KEYWORDS,
        CONSTRUCTORS,
        TYPE_NAMES,
        CHANNEL_CALLS,
        TASK_CALLS,
        &[FAN_OUT_CALL],
    ]
    .concat();
    let missing = language
        .iter()
        .filter(|word| !own.iter().any(|known| known == *word))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "no topic in crates/cli/src/syntax_topics.rs has {missing:?}"
    );
    for word in PYTHON_WORDS {
        assert!(foreign.iter().any(|known| known == word), "{word}");
    }
    // What the table has, the command answers for.
    for word in language.iter().chain(PYTHON_WORDS) {
        let text = folder.said(&["doc", word]);
        assert!(text.contains("syntax: "), "{word}: {text}");
    }
}

#[test]
fn every_example_compiles_and_prints_what_its_topic_says() {
    let folder = Folder::new("examples");
    let report = folder.json(&["doc", "--syntax", "--json"]);
    let mut run = 0;
    for topic in report["syntax"].as_array().unwrap() {
        let name = topic["name"].as_str().unwrap();
        let example = topic["example"].as_str().unwrap();
        std::fs::write(folder.0.join("main.gu"), format!("{example}\n")).unwrap();
        for command in [&["check", "main.gu"][..], &["fmt", "--check", "main.gu"]] {
            let output = guion(command, &folder.0);
            assert!(
                output.status.success(),
                "{name}: {command:?}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let Some(prints) = topic["prints"].as_str() else {
            assert_eq!(name, "extern", "only a host's function cannot run here");
            continue;
        };
        assert_eq!(
            folder.said(&["run", "main.gu"]),
            format!("{prints}\n"),
            "{name}"
        );
        if example.contains("fn test_") {
            folder.said(&["test", "main.gu"]);
        }
        run += 1;
    }
    assert!(run > 30);
}

#[test]
fn the_documents_a_topic_names_have_those_headings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folder = Folder::new("headings");
    for topic in folder.json(&["doc", "--syntax", "--json"])["syntax"]
        .as_array()
        .unwrap()
    {
        for see in topic["see"].as_array().unwrap() {
            let text = std::fs::read_to_string(root.join(see["file"].as_str().unwrap())).unwrap();
            let heading = format!("## {}", see["heading"].as_str().unwrap());
            assert!(
                text.lines().any(|line| line == heading),
                "{}: {see}",
                topic["name"]
            );
        }
    }
}

#[test]
fn signs_forms_and_words_of_other_languages_are_found() {
    let folder = Folder::new("forms");
    for (wanted, topic) in [
        ("?", "?"),
        ("f\"{x}\"", "f-string"),
        ("List[Int]", "List"),
        ("Result[T, E]", "Result"),
        ("Option[T]", "Option"),
        ("Ok(x)", "Result"),
        ("[]", "List"),
        ("{}", "Map"),
        ("()", "Unit"),
        ("+=", "set"),
        ("->", "fn"),
        ("-", "+"),
        ("lambda", "lambda"),
        ("elif", "if"),
        ("async", "together"),
    ] {
        let text = folder.said(&["doc", wanted]);
        assert!(
            text.contains(&format!("syntax: {topic}\n")),
            "{wanted}: {text}"
        );
    }
    assert!(folder
        .said(&["doc", "else", "if"])
        .starts_with("syntax: if\n"));
    assert!(folder
        .said(&["doc", "elif"])
        .contains("Guion has no `elif`; this is the form to use."));
    let unknown = guion(&["doc", "no_such_name"], &folder.0);
    assert!(!unknown.status.success());
}

/// A function keeps the answer it had, and what the word means in the language follows it.
#[test]
fn a_function_of_the_same_name_comes_first() {
    let folder = Folder::new("both");
    for (name, function) in [
        (
            "assert",
            "builtin:\nassert(Bool) -> Unit\n    no import needed\n\nsyntax: test\n",
        ),
        (
            "Some",
            "builtin:\nSome($T) -> Option[$T]\n    no import needed\n\nsyntax: Option\n",
        ),
    ] {
        let text = folder.said(&["doc", name]);
        assert!(text.starts_with(function), "{text}");
    }
    // `text` is a module before it is a type in other letters.
    assert!(folder
        .said(&["doc", "text"])
        .starts_with("API for std:text\n"));
    // A function that is no word of the language has nothing added.
    assert!(!folder.said(&["doc", "json_parse"]).contains("syntax: "));
}

#[test]
fn searches_and_lists_lead_to_the_topics() {
    let folder = Folder::new("search");
    let found = folder.said(&["doc", "--search", "match"]);
    assert!(
        found.starts_with("syntax: match  (guion doc match)  Runs the one arm"),
        "{found}"
    );
    // By what it says, and beside the functions.
    let found = folder.said(&["doc", "--search", "task"]);
    assert!(
        found.contains("syntax: together  (guion doc together)"),
        "{found}"
    );
    assert!(folder
        .said(&["doc", "--search", "text_trim"])
        .contains("text_trim(value: Text) -> Text"));
    let list = folder.said(&["doc", "--list"]);
    assert!(
        list.lines()
            .last()
            .unwrap()
            .starts_with("guion doc --syntax"),
        "{list}"
    );
    let syntax = folder.said(&["doc", "--syntax"]);
    for word in ["match", "for", "together", "f-string"] {
        assert!(
            syntax
                .lines()
                .any(|line| line.split("  ").next() == Some(word)),
            "{word}: {syntax}"
        );
    }
    assert!(folder
        .said(&["doc", "--help"])
        .contains("`doc --syntax` lists them"));
}

#[test]
fn the_json_form_has_the_topic_and_the_text() {
    let folder = Folder::new("json");
    let report = folder.json(&["doc", "--json", "match"]);
    assert_eq!(report["kind"], "guion_doc_name");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["syntax"][0]["name"], "match");
    assert_eq!(
        report["text"].as_str().unwrap(),
        folder.said(&["doc", "match"]).trim_end()
    );
    let function = folder.json(&["doc", "json_parse", "--json"]);
    assert!(function["text"].as_str().unwrap().contains("json_parse("));
    assert_eq!(function["syntax"].as_array().unwrap().len(), 0);
}
