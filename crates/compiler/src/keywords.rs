//! The words the language gives a meaning of its own. `guion doc WORD` and the language server
//! answer for every one of them; the test below reads the parser's source, so a word the parser
//! starts to look for has to be added here, and then needs a topic in
//! `crates/cli/src/syntax_topics.rs`.

/// The words that begin or join statements, declarations and expressions. `pass`, `priv`,
/// `label`, `labelled`, `together`, `host` and `python` have their meaning only in their own
/// place, and are ordinary names elsewhere.
pub const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "set", "if", "else", "while", "for", "in", "return", "break", "continue",
    "match", "pass", "record", "enum", "pub", "priv", "import", "true", "false", "not", "and",
    "or", "label", "labelled", "extern", "host", "python", "together",
];

/// The constructors of `Option` and `Result`, which are values and patterns.
pub const CONSTRUCTORS: &[&str] = &["Some", "None", "Ok", "Err"];

/// The names of the built-in types a program can write.
pub const TYPE_NAMES: &[&str] = &[
    "Int",
    "Float64",
    "Bool",
    "Text",
    "Bytes",
    "Unit",
    "Json",
    "List",
    "Map",
    "Set",
    "Array",
    "Option",
    "Result",
    "Channel",
    "TaskError",
    "JsonError",
    "FileError",
    "HttpError",
    "FileReader",
    "FileWriter",
    "Db",
    "Transaction",
    "TomlDocument",
    "XmlDocument",
    "XmlReader",
    "XmlWriter",
];

/// The calls on channels, which the compiler types itself and so are in no catalog of built-ins.
pub const CHANNEL_CALLS: &[&str] = &[
    "channel",
    "send",
    "receive",
    "close",
    "first_ready",
    "first_ready_within",
    "first_value",
    "first_value_within",
];

/// The calls on background tasks, as [`CHANNEL_CALLS`].
pub const TASK_CALLS: &[&str] = &["start", "wait", "wait_within"];

/// The call that runs a function over a list with a deadline for each item, as [`CHANNEL_CALLS`].
pub const FAN_OUT_CALL: &str = "try_parallel_map";

/// The words of Python that the compiler answers with the Guion form to write.
pub const PYTHON_WORDS: &[&str] = &[
    "def", "elif", "class", "try", "except", "case", "from", "True", "False",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The double-quoted literals of `source` that are one word, error codes left out.
    fn words(source: &str) -> BTreeSet<&str> {
        source
            .split('"')
            .skip(1)
            .filter(|piece| {
                piece.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && piece.starts_with(|c: char| c.is_ascii_alphabetic())
                    && !piece.starts_with("E_")
            })
            .collect()
    }

    /// The top-level items of `source` whose first line is `first`, each up to its closing brace.
    fn items<'a>(source: &'a str, first: &'a str) -> impl Iterator<Item = &'a str> {
        source
            .split(first)
            .skip(1)
            .map(|rest| rest.split("\n}\n").next().unwrap_or_default())
    }

    #[test]
    fn every_word_the_parser_looks_for_is_listed() {
        let listed = [KEYWORDS, CONSTRUCTORS, TYPE_NAMES]
            .concat()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let mut found = BTreeSet::new();
        for source in [
            include_str!("lib.rs"),
            include_str!("tuples.rs"),
            include_str!("collections.rs"),
            include_str!("paths.rs"),
        ] {
            for parser in items(source, "\nimpl Parser {\n") {
                found.extend(words(parser));
            }
        }
        // The hidden field an enum is stored with, which no program writes.
        found.remove("tag");
        let missing = found.difference(&listed).collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "the parser looks for {missing:?}: add each to a list in keywords.rs, and a topic for it to crates/cli/src/syntax_topics.rs"
        );
        let unused = KEYWORDS
            .iter()
            .chain(CONSTRUCTORS)
            .filter(|word| !found.contains(**word))
            .collect::<Vec<_>>();
        assert!(unused.is_empty(), "the parser never looks for {unused:?}");
    }

    #[test]
    fn every_python_word_with_an_answer_is_listed() {
        let source = include_str!("lib.rs");
        let body = items(source, "\nfn python_recovery_diagnostic(")
            .next()
            .expect("the function is in lib.rs");
        let listed = [KEYWORDS, PYTHON_WORDS]
            .concat()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let found = words(body);
        assert!(PYTHON_WORDS.iter().all(|word| found.contains(word)));
        let missing = found.difference(&listed).collect::<Vec<_>>();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
