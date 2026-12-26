//! The html5lib-tests tree-construction and tokenizer cases (fixtures/html5lib).

use std::path::PathBuf;

use guion_html::tokenizer::{normalize_newlines, State, Token, Tokenizer};
use guion_html::{Document, Kind, Limits, Namespace};
use guion_json::Value;

fn fixtures(kind: &str) -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/html5lib")
        .join(kind);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dat" || e == "test"))
        .collect();
    files.sort();
    files
}

struct Case {
    data: String,
    context: Option<String>,
    scripting: Option<bool>,
    expected: String,
}

fn cases(text: &str) -> Vec<Case> {
    let mut out = Vec::new();
    for block in format!("\n{text}").split("\n#data\n").skip(1) {
        let mut data = Vec::new();
        let mut context = None;
        let mut scripting = None;
        let mut expected = Vec::new();
        let mut section = "data";
        let mut lines = block.split('\n');
        while let Some(line) = lines.next() {
            if section != "document" {
                match line {
                    "#errors" | "#new-errors" => {
                        section = "errors";
                        continue;
                    }
                    "#document-fragment" => {
                        context = lines.next().map(str::to_owned);
                        continue;
                    }
                    "#script-on" => {
                        scripting = Some(true);
                        continue;
                    }
                    "#script-off" => {
                        scripting = Some(false);
                        continue;
                    }
                    "#document" => {
                        section = "document";
                        continue;
                    }
                    _ => {}
                }
            }
            match section {
                "data" => data.push(line),
                "document" => expected.push(line),
                _ => {}
            }
        }
        while expected.last() == Some(&"") {
            expected.pop();
        }
        out.push(Case {
            data: data.join("\n"),
            context,
            scripting,
            expected: expected.join("\n"),
        });
    }
    out
}

fn dump(document: &Document, node: usize, depth: usize, out: &mut Vec<String>) {
    let n = &document.nodes[node];
    let pad = format!("| {}", "  ".repeat(depth));
    match n.kind {
        Kind::Document | Kind::Fragment => {}
        Kind::Doctype => {
            let (public, system) = n.data.split_once('\t').unwrap_or(("", ""));
            if public.is_empty() && system.is_empty() {
                out.push(format!("{pad}<!DOCTYPE {}>", n.name));
            } else {
                out.push(format!(
                    "{pad}<!DOCTYPE {} \"{public}\" \"{system}\">",
                    n.name
                ));
            }
        }
        Kind::Comment => out.push(format!("{pad}<!-- {} -->", n.data)),
        Kind::Text => out.push(format!("{pad}\"{}\"", n.data)),
        Kind::Element => {
            let prefix = match n.namespace {
                Namespace::Html => "",
                Namespace::Svg => "svg ",
                Namespace::MathMl => "math ",
            };
            out.push(format!("{pad}<{prefix}{}>", n.name));
            let mut attrs: Vec<(String, &str)> = n
                .attrs
                .iter()
                .map(|a| {
                    let name = if n.namespace != Namespace::Html
                        && guion_html::is_namespaced_attribute(&a.name)
                    {
                        a.name.replace(':', " ")
                    } else {
                        a.name.clone()
                    };
                    (name, a.value.as_str())
                })
                .collect();
            attrs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            for (name, value) in attrs {
                out.push(format!("{pad}  {name}=\"{value}\""));
            }
        }
    }
    let mut depth = if node == 0 { depth } else { depth + 1 };
    if n.is_html("template") {
        out.push(format!("| {}content", "  ".repeat(depth)));
        depth += 1;
    }
    for &child in &n.children {
        dump(document, child, depth, out);
    }
}

#[test]
fn tree_construction() {
    let mut total = 0;
    let mut failures = Vec::new();
    for file in fixtures("tree-construction") {
        let text = std::fs::read_to_string(&file).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        for (index, case) in cases(&text).into_iter().enumerate() {
            let modes: &[bool] = match case.scripting {
                Some(true) => &[true],
                Some(false) => &[false],
                None => &[false, true],
            };
            for &scripting in modes {
                total += 1;
                let data = normalize_newlines(&case.data);
                let got = std::panic::catch_unwind(|| {
                    guion_html::parse(&data, case.context.as_deref(), scripting, Limits::default())
                        .map(|document| {
                            let mut out = Vec::new();
                            dump(&document, 0, 0, &mut out);
                            out.join("\n")
                        })
                });
                let got = match got {
                    Ok(Ok(got)) => got,
                    Ok(Err(error)) => error,
                    Err(_) => "panicked".to_owned(),
                };
                if got != case.expected {
                    failures.push(format!(
                        "--- {name} #{index} scripting={scripting} context={:?}\n{}\n-- expected\n{}\n-- got\n{got}",
                        case.context, case.data, case.expected
                    ));
                }
            }
        }
    }
    println!(
        "tree-construction: {} of {total} passed",
        total - failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {total} failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// `\uXXXX` escapes of a double-escaped test; `None` when a lone surrogate would result, which a Rust
/// string cannot hold.
fn unescape(text: &str) -> Option<String> {
    let mut units: Vec<u16> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'u') {
            chars.next();
            let hex: String = chars.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&hex, 16).ok()?);
        } else {
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
    }
    String::from_utf16(&units).ok()
}

fn tokens(input: &str, state: State, last: &str) -> Vec<Value> {
    let input = normalize_newlines(input);
    let mut tokenizer = Tokenizer::new(&input);
    tokenizer.state = state;
    tokenizer.last_start = last.to_owned();
    let mut out: Vec<Value> = Vec::new();
    let mut chars = String::new();
    let text = |s: &str| Value::String(s.to_owned());
    let optional = |s: Option<String>| s.map_or(Value::Null, Value::String);
    loop {
        let token = tokenizer.next_token();
        if let Token::Chars(run) = &token {
            chars.push_str(run);
            continue;
        }
        if !chars.is_empty() {
            out.push(Value::Array(vec![text("Character"), text(&chars)]));
            chars.clear();
        }
        out.push(match token {
            Token::Eof => break,
            Token::Chars(_) => unreachable!(),
            Token::Comment(data) => Value::Array(vec![text("Comment"), text(&data)]),
            Token::Doctype {
                name,
                public,
                system,
                force_quirks,
            } => Value::Array(vec![
                text("DOCTYPE"),
                optional(name),
                optional(public),
                optional(system),
                Value::Bool(!force_quirks),
            ]),
            Token::Start(tag) => {
                let mut attrs = guion_json::Map::new();
                for (name, value) in &tag.attrs {
                    attrs.insert(name.clone(), text(value));
                }
                let mut token = vec![text("StartTag"), text(&tag.name), Value::Object(attrs)];
                if tag.self_closing {
                    token.push(Value::Bool(true));
                }
                Value::Array(token)
            }
            Token::End(tag) => Value::Array(vec![text("EndTag"), text(&tag.name)]),
        });
    }
    out
}

#[test]
fn tokenizer() {
    let mut total = 0;
    let mut skipped = 0;
    let mut failures = Vec::new();
    for file in fixtures("tokenizer") {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        // XML infoset coercion is not part of HTML parsing.
        if name == "xmlViolation.test" {
            continue;
        }
        let parsed: Value = guion_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let Some(tests) = parsed["tests"].as_array() else {
            continue;
        };
        for test in tests {
            let description = test["description"].as_str().unwrap_or("");
            let double = test["doubleEscaped"].as_bool().unwrap_or(false);
            let mut input = test["input"].as_str().unwrap().to_owned();
            let mut expected = test["output"].clone();
            if double {
                let Some(unescaped) = unescape(&input) else {
                    skipped += 1;
                    continue;
                };
                input = unescaped;
                let written = guion_json::to_string(&expected).unwrap();
                // The expected text holds the same `\u` escapes, one level down in JSON.
                let written = written.replace("\\\\u", "\\u");
                match guion_json::from_str(&written) {
                    Ok(value) => expected = value,
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                }
            }
            let states: Vec<&str> = test["initialStates"].as_array().map_or_else(
                || vec!["Data state"],
                |states| states.iter().filter_map(Value::as_str).collect(),
            );
            let last = test["lastStartTag"].as_str().unwrap_or("");
            for state in states {
                total += 1;
                let initial = match state {
                    "Data state" => State::Data,
                    "PLAINTEXT state" => State::Plaintext,
                    "RCDATA state" => State::Rcdata,
                    "RAWTEXT state" => State::Rawtext,
                    "Script data state" => State::ScriptData,
                    "CDATA section state" => State::CdataSection,
                    other => panic!("unknown state {other}"),
                };
                let got = Value::Array(tokens(&input, initial, last));
                if got != expected {
                    failures.push(format!(
                        "--- {name}: {description} ({state})\ninput {input:?}\nexpected {}\ngot      {}",
                        guion_json::to_string(&expected).unwrap(),
                        guion_json::to_string(&got).unwrap()
                    ));
                }
            }
        }
    }
    println!(
        "tokenizer: {} of {total} passed, {skipped} need lone surrogates",
        total - failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} of {total} failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
