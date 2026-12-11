//! Every XML part of the office corpus (evaluation/development/xml/office): guion-xml against
//! CPython's xml.etree.ElementTree, the byte-for-byte round trip, and a one-attribute edit.
//! The interpreter is `$GUION_TEST_PYTHON` (the verification script points it at the pinned
//! managed CPython), else `python3`.

use guion_xml::{Document, Kind, Limits, Name, XMLNS_NAMESPACE};
use std::path::PathBuf;
use std::process::Command;

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/xml/office")
}

fn python() -> String {
    std::env::var("GUION_TEST_PYTHON").unwrap_or_else(|_| "python3".to_owned())
}

const DUMP: &str = r#"
import json, sys, zipfile, xml.etree.ElementTree as ET
out = {}
for path in sys.argv[1:]:
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            if not (name.endswith('.xml') or name.endswith('.rels')):
                continue
            data = z.read(name)
            root = ET.fromstring(data)
            rows = []
            for e in root.iter():
                if not isinstance(e.tag, str):
                    continue
                rows.append([e.tag, sorted([k, v] for k, v in e.attrib.items()), e.text or '', e.tail or ''])
            rows[0][3] = ''
            out[path.rsplit('/', 1)[-1] + '!' + name] = {'rows': rows, 'bytes': list(data)}
json.dump(out, sys.stdout)
"#;

/// An element as ElementTree sees it: tag, attributes, text, tail.
type Row = (String, Vec<(String, String)>, String, String);

fn clark(name: &Name) -> String {
    if name.namespace.is_empty() {
        name.local.clone()
    } else {
        format!("{{{}}}{}", name.namespace, name.local)
    }
}

/// The ElementTree view of a guion-xml tree: per element in document order, its tag, attributes
/// (namespace declarations left out, as ElementTree leaves them out), text and tail; comments and
/// instructions dropped with their text joined, as ElementTree's default parser does.
fn rows(document: &Document) -> Vec<Row> {
    let mut out = Vec::new();
    walk(document, document.root() as i64, &mut out);
    out
}

fn walk(document: &Document, id: i64, out: &mut Vec<Row>) {
    let mut attributes: Vec<(String, String)> = document
        .attributes(id)
        .into_iter()
        .filter(|(name, _)| name.namespace != XMLNS_NAMESPACE)
        .map(|(name, value)| (clark(&name), value))
        .collect();
    attributes.sort();
    let index = out.len();
    out.push((
        clark(&document.name(id)),
        attributes,
        String::new(),
        String::new(),
    ));
    let mut text = String::new();
    let mut last_element: Option<usize> = None;
    for child in document.children(id) {
        let child = child as i64;
        match document.kind(child).unwrap() {
            Kind::Text | Kind::CData => {
                let value = document.text(child);
                match last_element {
                    None => text.push_str(&value),
                    Some(at) => out[at].3.push_str(&value),
                }
            }
            Kind::Element => {
                let at = out.len();
                walk(document, child, out);
                last_element = Some(at);
            }
            _ => {}
        }
    }
    out[index].2 = text;
}

#[test]
fn the_office_corpus_agrees_with_elementtree_and_round_trips() {
    let mut files: Vec<String> = std::fs::read_dir(corpus())
        .unwrap()
        .map(|entry| entry.unwrap().path().to_string_lossy().into_owned())
        .filter(|path| !path.ends_with(".md"))
        .collect();
    files.sort();
    assert!(files.len() >= 12, "{files:?}");
    let output = Command::new(python())
        .arg("-I")
        .arg("-c")
        .arg(DUMP)
        .args(&files)
        .output()
        .expect("python starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: guion_json::Value =
        guion_json::from_str(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    let parts = parsed.as_object().unwrap();
    let mut checked = 0;
    let mut edited = 0;
    for (part, entry) in parts.iter() {
        let bytes: Vec<u8> = entry["bytes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect();
        let document =
            Document::parse(&bytes, Limits::default()).unwrap_or_else(|e| panic!("{part}: {e}"));
        // Names, namespaces, attributes and text agree.
        let want: Vec<Row> = entry["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let row = row.as_array().unwrap();
                let attributes = row[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|pair| {
                        let pair = pair.as_array().unwrap();
                        (
                            pair[0].as_str().unwrap().to_owned(),
                            pair[1].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect();
                (
                    row[0].as_str().unwrap().to_owned(),
                    attributes,
                    row[2].as_str().unwrap().to_owned(),
                    row[3].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let got = rows(&document);
        assert_eq!(got.len(), want.len(), "{part}: element count");
        for (index, (g, w)) in got.iter().zip(want.iter()).enumerate() {
            assert_eq!(g, w, "{part}: element {index}");
        }
        // No edit: byte for byte.
        assert_eq!(document.render(), bytes, "{part}: round trip");
        // One attribute changed: the diff is that attribute only.
        let mut document = document;
        if let Some((id, name, value)) = first_attribute(&document) {
            let replacement = format!("{value}X");
            document.set_attribute(id, &name, &replacement).unwrap();
            let rendered = document.render();
            let (before, after) = diff(&bytes, &rendered);
            // The value grew by one letter, written where the old value ended: nothing else moved.
            assert!(
                before.is_empty() && after == b"X",
                "{part}: the diff is more than the attribute: {:?} -> {:?}",
                String::from_utf8_lossy(before),
                String::from_utf8_lossy(after)
            );
            let again = Document::parse(&rendered, Limits::default()).unwrap();
            let changed = again
                .attributes(id)
                .into_iter()
                .find(|(n, _)| n.namespace == name.namespace && n.local == name.local)
                .unwrap();
            assert_eq!(changed.1, replacement, "{part}");
            edited += 1;
        }
        checked += 1;
    }
    println!("office parts compared with ElementTree and round-tripped: {checked}; parts with one attribute edited: {edited}");
    assert!(checked >= 100, "{checked}");
}

/// The last element in the part with a plain attribute value (no references or line breaks, so
/// the source text is the value).
fn first_attribute(document: &Document) -> Option<(i64, Name, String)> {
    let mut stack = vec![document.root() as i64];
    let mut found = None;
    while let Some(id) = stack.pop() {
        for (name, value) in document.attributes(id) {
            if name.namespace != XMLNS_NAMESPACE
                && !value.contains(['&', '<', '"', '\'', '\n', '\t'])
            {
                found = Some((id, name, value));
            }
        }
        for child in document.children(id) {
            if document.kind(child as i64) == Some(Kind::Element) {
                stack.push(child as i64);
            }
        }
    }
    found
}

/// The differing middle of two byte strings, after their common prefix and suffix.
fn diff<'a>(a: &'a [u8], b: &'a [u8]) -> (&'a [u8], &'a [u8]) {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix])
}
