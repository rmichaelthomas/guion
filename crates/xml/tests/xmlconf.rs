//! The W3C XML Conformance Test Suite (xmlconf 2013-09-23), fetched by
//! `evaluation/development/xml/fetch-xmlconf.sh` (git-ignored).
//!
//! In scope (XML 1.0 Fifth Edition, Namespaces 1.0, no external entities):
//! - every not-wf case that needs no external entity must be refused;
//! - every valid or invalid case (both are well-formed) with no internal DTD subset must parse, and
//!   its tree must render back the identical bytes (UTF-8 sources) or, for a source in another
//!   encoding, UTF-8 that parses to the same tree.
//!
//! Out of scope, counted by reason: XML 1.1 and Namespaces 1.1 cases, cases for earlier editions
//! only, `error` cases (optional errors), non-namespace-aware cases, cases that need an external
//! entity, and well-formed cases with an internal DTD subset (refused by design, E_XML_DOCTYPE).
//! No case may panic.

use guion_xml::{Document, EventKind, Limits, Pull, Reader};
use std::collections::BTreeMap;
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

fn suite() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/xml/xmlconf")
}

struct Case {
    id: String,
    kind: String,
    entities: String,
    version: String,
    edition: String,
    namespace: String,
    recommendation: String,
    file: PathBuf,
}

/// The TEST elements of one included list, read with guion-xml's own stream reader.
fn cases_in(list: &Path) -> Vec<Case> {
    let text = fs::read_to_string(list).unwrap();
    // Strip an XML declaration so the list can be wrapped in one root element.
    let body = match text.strip_prefix("<?xml") {
        Some(rest) => &rest[rest.find("?>").unwrap() + 2..],
        None => text.as_str(),
    };
    let wrapped = format!("<wrap>{body}</wrap>");
    let mut reader = Reader::from_bytes(wrapped.as_bytes(), Limits::default()).unwrap();
    let dir = list.parent().unwrap();
    let mut out = Vec::new();
    loop {
        let Pull::Event(event) = reader
            .pull()
            .unwrap_or_else(|e| panic!("{}: {e}", list.display()))
        else {
            panic!("a whole source never needs input")
        };
        match event.kind {
            EventKind::Eof => return out,
            EventKind::Start if event.name.local == "TEST" => {
                let get = |name: &str, default: &str| {
                    event
                        .attributes
                        .iter()
                        .find(|(n, _)| n.local == name)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| default.to_owned())
                };
                out.push(Case {
                    id: get("ID", ""),
                    kind: get("TYPE", ""),
                    entities: get("ENTITIES", "none"),
                    version: get("VERSION", "1.0"),
                    edition: get("EDITION", ""),
                    namespace: get("NAMESPACE", "yes"),
                    recommendation: get("RECOMMENDATION", "XML1.0"),
                    file: dir.join(get("URI", "")),
                });
            }
            _ => {}
        }
    }
}

fn all_cases() -> Vec<Case> {
    let root = suite();
    let master = fs::read_to_string(root.join("xmlconf.xml")).unwrap_or_else(|_| {
        panic!(
            "the conformance suite is missing: run sh evaluation/development/xml/fetch-xmlconf.sh"
        )
    });
    let mut out = Vec::new();
    for line in master.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("<!ENTITY") {
            let path = rest.split('"').nth(1).unwrap();
            out.extend(cases_in(&root.join(path)));
        }
    }
    out
}

fn has_internal_subset(bytes: &[u8]) -> bool {
    Document::parse(bytes, Limits::default())
        .err()
        .is_some_and(|error| error.code == "E_XML_DOCTYPE")
}

fn out_of_scope(case: &Case) -> Option<&'static str> {
    if case.version.contains("1.1") || case.recommendation.contains("1.1") {
        return Some("XML 1.1 or Namespaces 1.1");
    }
    if !case.edition.is_empty() && !case.edition.split_whitespace().any(|e| e == "5") {
        return Some("earlier editions only");
    }
    if case.kind == "error" {
        return Some("optional error (TYPE=error)");
    }
    if case.namespace == "no" {
        return Some("not namespace-well-formed by design (NAMESPACE=no)");
    }
    if case.entities != "none" {
        return Some("needs an external entity");
    }
    None
}

/// A tree compared by what it holds: names, attributes and text, in order.
fn shape(document: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![document.root() as i64];
    while let Some(id) = stack.pop() {
        let kind = document.kind(id).unwrap();
        let name = document.name(id);
        let mut attributes = document.attributes(id);
        attributes.sort_by(|a, b| (&a.0.namespace, &a.0.local).cmp(&(&b.0.namespace, &b.0.local)));
        let text = if kind == guion_xml::Kind::Element {
            String::new()
        } else {
            document.text(id)
        };
        out.push(format!(
            "{kind:?} {{{}}}{} {:?} {:?}",
            name.namespace,
            name.local,
            attributes
                .iter()
                .map(|(n, v)| format!("{{{}}}{}={v}", n.namespace, n.local))
                .collect::<Vec<_>>(),
            text
        ));
        let mut children = document.children(id);
        children.reverse();
        stack.extend(children.into_iter().map(|c| c as i64));
    }
    out
}

#[test]
fn the_conformance_suite() {
    let cases = all_cases();
    let mut out_of_scope_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut refused_by_check = 0;
    let mut refused_by_doctype = 0;
    let mut parsed_identical = 0;
    let mut parsed_reencoded = 0;
    let mut failures: Vec<String> = Vec::new();
    let mut panics = 0;
    for case in &cases {
        let Ok(bytes) = fs::read(&case.file) else {
            failures.push(format!("{} missing file {}", case.id, case.file.display()));
            continue;
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Document::parse(&bytes, Limits::default())
        }));
        let Ok(result) = outcome else {
            panics += 1;
            failures.push(format!("{} panicked", case.id));
            continue;
        };
        // The stream reader must not panic either, in or out of scope.
        let streamed = catch_unwind(AssertUnwindSafe(|| {
            let mut reader = Reader::from_bytes(&bytes, Limits::default()).unwrap();
            loop {
                match reader.pull() {
                    Ok(Pull::Event(event)) if event.kind == EventKind::Eof => return true,
                    Ok(Pull::Event(_)) => {}
                    Ok(Pull::NeedInput) => return false,
                    Err(_) => return false,
                }
            }
        }));
        let Ok(stream_ok) = streamed else {
            panics += 1;
            failures.push(format!("{} reader panicked", case.id));
            continue;
        };
        if let Some(reason) = out_of_scope(case) {
            *out_of_scope_counts.entry(reason).or_default() += 1;
            continue;
        }
        if stream_ok != result.is_ok() {
            failures.push(format!(
                "{}: the tree and the stream reader disagree",
                case.id
            ));
        }
        match case.kind.as_str() {
            "not-wf" => match result {
                Ok(_) => failures.push(format!(
                    "{} not-wf accepted ({})",
                    case.id,
                    case.file.display()
                )),
                Err(error) if error.code == "E_XML_DOCTYPE" => refused_by_doctype += 1,
                Err(_) => refused_by_check += 1,
            },
            "valid" | "invalid" => {
                if has_internal_subset(&bytes) {
                    *out_of_scope_counts
                        .entry("well-formed with an internal DTD subset (refused by design)")
                        .or_default() += 1;
                    continue;
                }
                match result {
                    Err(error) => failures.push(format!(
                        "{} rejected: {error} ({})",
                        case.id,
                        case.file.display()
                    )),
                    Ok(document) => {
                        let rendered = document.render();
                        if rendered == bytes {
                            parsed_identical += 1;
                        } else {
                            match Document::parse(&rendered, Limits::default()) {
                                Ok(again)
                                    if shape(&again) == shape(&document)
                                        && std::str::from_utf8(&bytes).is_err() =>
                                {
                                    parsed_reencoded += 1
                                }
                                Ok(_) => {
                                    failures.push(format!("{} renders different bytes", case.id))
                                }
                                Err(error) => failures.push(format!(
                                    "{} renders unparsable output: {error}",
                                    case.id
                                )),
                            }
                        }
                    }
                }
            }
            other => failures.push(format!("{} unknown type {other}", case.id)),
        }
    }
    println!("xmlconf cases: {}", cases.len());
    println!("not-wf refused by a well-formedness check: {refused_by_check}");
    println!("not-wf refused for an internal DTD subset: {refused_by_doctype}");
    println!("well-formed parsed, rendered byte-identical: {parsed_identical}");
    println!("well-formed parsed, non-UTF-8 source rendered as UTF-8 to the same tree: {parsed_reencoded}");
    for (reason, count) in &out_of_scope_counts {
        println!("out of scope, {reason}: {count}");
    }
    println!("panics: {panics}");
    println!("failures: {}", failures.len());
    for failure in &failures {
        println!("  {failure}");
    }
    assert!(
        failures.is_empty(),
        "{} in-scope cases failed",
        failures.len()
    );
}
