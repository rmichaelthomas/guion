//! Lane D of the TOML build: no panic on any input.
//!
//! Every truncation (at every character boundary) of every document of the toml-test suite and of a set of
//! documents written for the purpose, and 10,000 seeded mutations of them, are parsed in both versions: the
//! answer is `Ok` or an `Error` with a place, never a panic. Every document that parses is then edited at
//! random paths (set, set inline, remove), and what an edit returns is `Ok` (and the text parses again, with
//! the value in it) or an `Error`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use guion_toml::{Document, Paths, Value, Version};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn walk(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, files);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            files.push(path);
        }
    }
}

fn corpus() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/toml/toml-test/tests");
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut texts: Vec<String> = files
        .iter()
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| String::from_utf8(bytes).ok())
        .collect();
    texts.extend(
        [
            "# c\na = 1 # x\n[t]\nb = [1,\n 2, # two\n]\n[[u]]\nc = { d = 1, e = 'f' }\n[[u]]\nc.d = 0x10\n",
            "\"quoted key\" = '''\nmulti\nline'''\nx.y.z = 1979-05-27T07:32:00-07:00\n",
            "a = \"\"\"\\\n   folded \\u00e9 \\U0001F600\"\"\"\nb = inf\nc = -nan\nd = 1_000.5e-3\n",
        ]
        .map(str::to_owned),
    );
    texts
}

fn parse_both(text: &str) -> usize {
    let mut accepted = 0;
    for version in [Version::V1_0, Version::V1_1] {
        match Document::parse_with(text, version) {
            Ok(document) => {
                accepted += 1;
                // The text is kept as it was and reads back.
                assert_eq!(document.as_str(), text);
                let _ = document.to_value();
            }
            Err(error) => {
                assert!(
                    error.line() >= 1 && error.column() >= 1,
                    "an error has a place: {error}"
                );
                assert!(!error.message().is_empty());
            }
        }
        let _ = guion_toml::from_str_with(text, version);
    }
    accepted
}

#[test]
fn every_truncation_is_ok_or_an_error() {
    let corpus = corpus();
    let mut inputs = 0usize;
    let mut accepted = 0usize;
    for text in &corpus {
        let boundaries: Vec<usize> = text
            .char_indices()
            .map(|(index, _)| index)
            .chain(std::iter::once(text.len()))
            .collect();
        for end in boundaries {
            let outcome = catch_unwind(AssertUnwindSafe(|| parse_both(&text[..end])));
            match outcome {
                Ok(count) => accepted += count,
                Err(_) => panic!("a truncation panicked:\n{:?}", &text[..end]),
            }
            inputs += 1;
        }
    }
    eprintln!("lane D: {inputs} truncations of {} documents, {accepted} accepted, the rest rejected with a place, no panic", corpus.len());
    assert!(inputs > 50_000);
}

fn mutate(rng: &mut Rng, text: &str, others: &[String]) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let rounds = 1 + rng.below(4);
    for _ in 0..rounds {
        if bytes.is_empty() {
            bytes.push(b'a');
        }
        let at = rng.below(bytes.len());
        match rng.below(7) {
            0 => bytes[at] = rng.next() as u8,
            1 => bytes[at] ^= 1 << rng.below(8),
            2 => {
                bytes.remove(at);
            }
            3 => {
                const PIECES: &[u8] = b"=[]{}\"'#.,\n\r\t \\_+-:0e";
                let byte = PIECES[rng.below(PIECES.len())];
                bytes.insert(at, byte);
            }
            4 => {
                let end = (at + 1 + rng.below(12)).min(bytes.len());
                bytes.drain(at..end);
            }
            5 => {
                let end = (at + 1 + rng.below(12)).min(bytes.len());
                let piece: Vec<u8> = bytes[at..end].to_vec();
                let to = rng.below(bytes.len());
                for (offset, byte) in piece.into_iter().enumerate() {
                    bytes.insert(to + offset, byte);
                }
            }
            _ => {
                let other = &others[rng.below(others.len())];
                if !other.is_empty() {
                    let from = rng.below(other.len());
                    let to = (from + rng.below(40)).min(other.len());
                    if other.is_char_boundary(from) && other.is_char_boundary(to) {
                        for (offset, byte) in other.as_bytes()[from..to].iter().enumerate() {
                            bytes.insert(at + offset, *byte);
                        }
                    }
                }
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn paths_of(value: &Value) -> Vec<Vec<String>> {
    fn walk(value: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        out.push(path.clone());
        match value {
            Value::Table(table) => {
                for (key, item) in table {
                    path.push(key.clone());
                    walk(item, path, out);
                    path.pop();
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    path.push(index.to_string());
                    walk(item, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, &mut Vec::new(), &mut out);
    out.truncate(40);
    out
}

fn some_value(rng: &mut Rng) -> Value {
    match rng.below(7) {
        0 => Value::Integer(rng.next() as i64),
        1 => Value::Float(f64::from_bits(rng.next())),
        2 => Value::Boolean(rng.below(2) == 0),
        3 => Value::String("a \"quoted\"\nline\u{1}".to_owned()),
        4 => Value::Array(vec![Value::Integer(1), Value::String("x".to_owned())]),
        5 => {
            let mut table = guion_toml::Table::new();
            table.insert("k".to_owned(), Value::Integer(1));
            table.insert("t".to_owned(), Value::Table(guion_toml::Table::new()));
            Value::Table(table)
        }
        _ => {
            let mut table = guion_toml::Table::new();
            table.insert("n".to_owned(), Value::Boolean(true));
            Value::Array(vec![Value::Table(table.clone()), Value::Table(table)])
        }
    }
}

fn edit_at_random(rng: &mut Rng, document: &Document) {
    let value = document.to_value();
    let paths = paths_of(&value);
    for _ in 0..4 {
        let mut path = paths[rng.below(paths.len())].clone();
        match rng.below(4) {
            0 => path.push(format!("zz{}", rng.below(3))),
            1 => path.push(rng.below(3).to_string()),
            _ => {}
        }
        if path.is_empty() {
            continue;
        }
        let replacement = some_value(rng);
        for inline in [false, true] {
            let mut copy = document.clone();
            let outcome = if inline {
                copy.set_inline(&path, &replacement)
            } else {
                copy.set(&path, &replacement)
            };
            if outcome.is_ok() {
                let again =
                    Document::parse_with(copy.as_str(), copy.version()).unwrap_or_else(|error| {
                        panic!("an edit left invalid TOML ({error}):\n{}", copy.as_str())
                    });
                let found = again
                    .at(&path, Paths::Indexed)
                    .unwrap_or_else(|| {
                        panic!("the edited value is gone: {path:?}\n{}", copy.as_str())
                    })
                    .to_value();
                assert_eq!(found, replacement, "{path:?}\n{}", copy.as_str());
            }
        }
        let mut copy = document.clone();
        if let Ok(true) = copy.remove(&path) {
            Document::parse_with(copy.as_str(), copy.version()).unwrap_or_else(|error| {
                panic!(
                    "a removal left invalid TOML ({error}):\n{path:?}\n{}",
                    copy.as_str()
                )
            });
            assert!(
                copy.at(&path, Paths::Indexed).is_none()
                    || path
                        .last()
                        .is_some_and(|last| last.parse::<usize>().is_ok()),
                "the removed value is still there: {path:?}\n{}",
                copy.as_str()
            );
        }
    }
}

#[test]
fn ten_thousand_mutations_and_edits_do_not_panic() {
    let corpus = corpus();
    let mut rng = Rng(0x00C0_FFEE_D00D_F00D);
    let mut accepted = 0usize;
    let mut edited = 0usize;
    for round in 0..10_000 {
        let base = &corpus[rng.below(corpus.len())];
        let text = mutate(&mut rng, base, &corpus);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let count = parse_both(&text);
            let mut edits = 0;
            if let Ok(document) = Document::parse(&text) {
                let mut local = Rng(round as u64 + 1);
                edit_at_random(&mut local, &document);
                edits = 1;
            }
            (count, edits)
        }));
        match outcome {
            Ok((count, edits)) => {
                accepted += count;
                edited += edits;
            }
            Err(_) => panic!("a mutation panicked (round {round}):\n{text:?}"),
        }
    }
    // The documents of the corpus themselves are edited too.
    for (round, text) in corpus.iter().enumerate() {
        if let Ok(document) = Document::parse(text) {
            let mut local = Rng(round as u64 + 77);
            let outcome = catch_unwind(AssertUnwindSafe(|| edit_at_random(&mut local, &document)));
            assert!(outcome.is_ok(), "an edit panicked:\n{text:?}");
            edited += 1;
        }
    }
    eprintln!("lane D: 10000 mutations, {accepted} parses accepted, {edited} documents edited at random paths, no panic");
}
