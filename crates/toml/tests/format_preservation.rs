//! Lane C of the TOML build: format preservation.
//!
//! 500 seeded documents with comments, odd spacing, every quote style, number formats, dotted keys, inline
//! tables, arrays of tables and (in some) CRLF line ends. For each one:
//!
//! * a no-op edit (setting a key to the value it has, removing a key that is not there) gives back the
//!   same bytes;
//! * an edit of a single key changes only the lines that key is written on: every line before them and every
//!   line after them is the same, and the document says what it should.

use guion_toml::{Document, Value};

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
    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

/// A key of the generated document: where it is and the lines it is written on.
struct Leaf {
    path: Vec<String>,
    first_line: usize,
    last_line: usize,
}

struct Generated {
    text: String,
    leaves: Vec<Leaf>,
    eol: &'static str,
}

fn words(rng: &mut Rng) -> String {
    const WORDS: [&str; 12] = [
        "alpha", "beta", "gamma", "delta", "name", "path", "port", "mode", "limit", "kind", "tag",
        "size",
    ];
    WORDS[rng.below(WORDS.len())].to_owned()
}

fn key_text(rng: &mut Rng, key: &str) -> String {
    match rng.below(6) {
        0 => format!("\"{key}\""),
        1 => format!("'{key}'"),
        _ => key.to_owned(),
    }
}

fn scalar(rng: &mut Rng) -> (String, Value) {
    match rng.below(12) {
        0 => ("0xDEAD_beef".to_owned(), Value::Integer(0xdead_beef)),
        1 => ("0o755".to_owned(), Value::Integer(0o755)),
        2 => ("0b1010".to_owned(), Value::Integer(10)),
        3 => ("1_000_000".to_owned(), Value::Integer(1_000_000)),
        4 => ("+17".to_owned(), Value::Integer(17)),
        5 => ("3.25".to_owned(), Value::Float(3.25)),
        6 => ("1e3".to_owned(), Value::Float(1000.0)),
        7 => ("true".to_owned(), Value::Boolean(true)),
        8 => (
            "'literal \\ text'".to_owned(),
            Value::String("literal \\ text".to_owned()),
        ),
        9 => (
            "\"tab\\there\"".to_owned(),
            Value::String("tab\there".to_owned()),
        ),
        10 => (
            "1979-05-27T07:32:00Z".to_owned(),
            Value::Datetime("1979-05-27T07:32:00Z".parse().unwrap()),
        ),
        _ => ("\"plain\"".to_owned(), Value::String("plain".to_owned())),
    }
}

fn comment(rng: &mut Rng, out: &mut Vec<String>) {
    if rng.chance(3) {
        out.push(format!("# {} {}", words(rng), words(rng)));
    }
    if rng.chance(6) {
        out.push(String::new());
    }
}

fn generate(seed: u64) -> Generated {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for _ in 0..4 {
        rng.next();
    }
    let eol = if rng.chance(4) { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = Vec::new();
    let mut leaves: Vec<Leaf> = Vec::new();
    let sections = 1 + rng.below(5);
    // Root keys.
    for index in 0..rng.below(4) {
        comment(&mut rng, &mut lines);
        let key = format!("root{index}");
        let (text, _) = scalar(&mut rng);
        let spacing = if rng.chance(3) { "   " } else { " " };
        let trailing = if rng.chance(3) { "  # why" } else { "" };
        leaves.push(Leaf {
            path: vec![key.clone()],
            first_line: lines.len(),
            last_line: lines.len(),
        });
        lines.push(format!(
            "{}{spacing}={spacing}{text}{trailing}",
            key_text(&mut rng, &key)
        ));
    }
    for section in 0..sections {
        comment(&mut rng, &mut lines);
        let name = format!("{}{section}", words(&mut rng));
        let is_array = rng.chance(5);
        let indent = if rng.chance(4) { "  " } else { "" };
        let header_path = vec![name.clone()];
        if is_array {
            lines.push(format!("[[{name}]]"));
        } else if rng.chance(4) {
            lines.push(format!("[ {name} ]  # section"));
        } else {
            lines.push(format!("[{name}]"));
        }
        let count = 1 + rng.below(5);
        for entry in 0..count {
            comment(&mut rng, &mut lines);
            let key = format!("k{entry}");
            let mut path = header_path.clone();
            // Array-of-tables keys are reached through the position of their (only) element.
            if is_array {
                path.push("0".to_owned());
            }
            path.push(key.clone());
            match rng.below(8) {
                0 => {
                    // A multi-line array with comments inside.
                    let first = lines.len();
                    lines.push(format!("{indent}{key} = ["));
                    lines.push("    1, # one".to_owned());
                    lines.push("    2,".to_owned());
                    lines.push(format!("{indent}]"));
                    leaves.push(Leaf {
                        path,
                        first_line: first,
                        last_line: lines.len() - 1,
                    });
                }
                1 => {
                    // A multi-line basic string.
                    let first = lines.len();
                    lines.push(format!("{indent}{key} = \"\"\"first"));
                    lines.push("second\"\"\"".to_owned());
                    leaves.push(Leaf {
                        path,
                        first_line: first,
                        last_line: lines.len() - 1,
                    });
                }
                2 => {
                    // A dotted key, which names a table: its leaves are the keys under it.
                    let first = lines.len();
                    lines.push(format!("{indent}{key}.inner = 7"));
                    let mut inner = path.clone();
                    inner.push("inner".to_owned());
                    leaves.push(Leaf {
                        path: inner,
                        first_line: first,
                        last_line: first,
                    });
                }
                3 => {
                    // An inline table.
                    let first = lines.len();
                    lines.push(format!("{indent}{key} = {{ a = 1, b = \"two\" }} # inline"));
                    let mut inner = path.clone();
                    inner.push("a".to_owned());
                    leaves.push(Leaf {
                        path: inner,
                        first_line: first,
                        last_line: first,
                    });
                }
                _ => {
                    let (text, _) = scalar(&mut rng);
                    let spacing = if rng.chance(3) { "\t" } else { " " };
                    let trailing = if rng.chance(3) { " # note" } else { "" };
                    leaves.push(Leaf {
                        path,
                        first_line: lines.len(),
                        last_line: lines.len(),
                    });
                    lines.push(format!(
                        "{indent}{}{spacing}={spacing}{text}{trailing}",
                        key_text(&mut rng, &key)
                    ));
                }
            }
        }
        if rng.chance(3) {
            lines.push(String::new());
        }
    }
    let mut text = lines.join(eol);
    text.push_str(eol);
    Generated { text, leaves, eol }
}

fn lines_of(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// The first and last line of a leaf are the same lines in the generated text because every generated line
/// ends in one `\n` (CRLF included); lines are compared as split on `\n`.
#[test]
fn five_hundred_documents_keep_their_format() {
    let mut no_op = 0;
    let mut edits = 0;
    for seed in 1..=500u64 {
        let generated = generate(seed);
        let source = generated.text.clone();
        let document = match Document::parse(&source) {
            Ok(document) => document,
            Err(error) => {
                panic!("seed {seed}: the generated document is invalid: {error}\n{source}")
            }
        };

        // No-op edits.
        for leaf in &generated.leaves {
            let mut copy = document.clone();
            let current = copy
                .at(&leaf.path, guion_toml::Paths::Indexed)
                .unwrap_or_else(|| panic!("seed {seed}: no value at {:?}\n{source}", leaf.path))
                .to_value();
            copy.set(&leaf.path, &current)
                .unwrap_or_else(|error| panic!("seed {seed}: {:?}: {error}\n{source}", leaf.path));
            assert_eq!(
                copy.as_str(),
                source,
                "seed {seed}: setting {:?} to what it is changed the text",
                leaf.path
            );
            no_op += 1;
        }
        let mut copy = document.clone();
        assert!(!copy.remove(&["not_there"]).unwrap());
        assert!(!copy.remove(&["not_there", "deeper"]).unwrap());
        assert_eq!(
            copy.as_str(),
            source,
            "seed {seed}: removing nothing changed the text"
        );
        no_op += 2;

        // One-key edits: a different value of a different kind.
        for (index, leaf) in generated.leaves.iter().enumerate() {
            if (index + seed as usize) % 2 == 1 {
                continue;
            }
            let mut copy = document.clone();
            let replacement = Value::String(format!("changed {index}"));
            copy.set(&leaf.path, &replacement)
                .unwrap_or_else(|error| panic!("seed {seed}: {:?}: {error}\n{source}", leaf.path));
            let before = lines_of(&source);
            let after = lines_of(copy.as_str());
            // Lines before the key and lines after it are the same lines.
            let head = leaf.first_line;
            let tail = before.len() - 1 - leaf.last_line;
            assert!(
                after.len() >= head + tail,
                "seed {seed}: {:?}: the text got shorter than its untouched lines",
                leaf.path
            );
            assert_eq!(
                &after[..head],
                &before[..head],
                "seed {seed}: {:?}: lines before the key changed\n{source}\n---\n{}",
                leaf.path,
                copy.as_str()
            );
            assert_eq!(
                &after[after.len() - tail..],
                &before[before.len() - tail..],
                "seed {seed}: {:?}: lines after the key changed\n{source}\n---\n{}",
                leaf.path,
                copy.as_str()
            );
            // The line ends are the document's own.
            if generated.eol == "\r\n" {
                assert!(
                    !copy.as_str().replace("\r\n", "").contains('\n'),
                    "seed {seed}: a line end that is not CRLF was added"
                );
            }
            // The document says the new thing and nothing else moved.
            let now = copy
                .at(&leaf.path, guion_toml::Paths::Indexed)
                .unwrap()
                .to_value();
            assert_eq!(now, replacement, "seed {seed}: {:?}", leaf.path);
            let mut expected = document.to_value();
            put(&mut expected, &leaf.path, replacement);
            assert_eq!(
                copy.to_value(),
                expected,
                "seed {seed}: {:?}: another value changed",
                leaf.path
            );
            edits += 1;
        }
    }
    eprintln!("lane C: 500 documents, {no_op} no-op edits byte-identical, {edits} one-key edits touching only that key's lines");
    assert!(no_op > 1000 && edits > 1000);
}

/// Sets `value` at `path` in a plain value (arrays reached by position).
fn put(root: &mut Value, path: &[String], value: Value) {
    let mut current = root;
    for segment in &path[..path.len() - 1] {
        current = match current {
            Value::Table(table) => table.get_mut(segment).expect("table path"),
            Value::Array(items) => items
                .get_mut(segment.parse::<usize>().expect("position"))
                .expect("array path"),
            _ => panic!("path through a scalar"),
        };
    }
    match current {
        Value::Table(table) => {
            table.insert(path[path.len() - 1].clone(), value);
        }
        Value::Array(items) => {
            items[path[path.len() - 1].parse::<usize>().unwrap()] = value;
        }
        _ => panic!("path through a scalar"),
    }
}
