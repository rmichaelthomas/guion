//! An instruction added to the VM has to be looked at for data labels before it is released: what
//! its result carries, whether it is an effect, and which operand says where that effect goes.

use std::collections::{BTreeMap, BTreeSet};

const MODEL: &str = include_str!("../../model/src/lib.rs");
const REVIEWED: &str = include_str!("labels_reviewed_ops.txt");

/// The variants of an enum of the model, read from its source.
fn variants(name: &str) -> BTreeSet<String> {
    let start = MODEL.find(&format!("pub enum {name} {{\n")).unwrap();
    let body = &MODEL[start..];
    let body = &body[body.find('\n').unwrap()..body.find("\n}\n").unwrap()];
    let mut found = BTreeSet::new();
    let mut depth = 0i32;
    for line in body.lines() {
        let line = line.split("//").next().unwrap().trim();
        if depth == 0 && line.starts_with(|c: char| c.is_ascii_uppercase()) {
            found.insert(
                line.chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect(),
            );
        }
        for c in line.chars() {
            depth += i32::from(matches!(c, '(' | '{')) - i32::from(matches!(c, ')' | '}'));
        }
    }
    found
}

#[test]
fn every_instruction_has_been_looked_at_for_labels() {
    let mut reviewed: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut group = "";
    for line in REVIEWED.lines().filter(|line| !line.starts_with('#')) {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            group = name;
        } else {
            reviewed
                .entry(group)
                .or_default()
                .extend(line.split_whitespace().map(str::to_owned));
        }
    }
    assert!(reviewed["Op"].len() > 200);
    for (name, listed) in reviewed {
        let there = variants(name);
        let new: Vec<_> = there.difference(&listed).collect();
        let gone: Vec<_> = listed.difference(&there).collect();
        assert!(
            new.is_empty() && gone.is_empty(),
            "{name}: new {new:?}, gone {gone:?}. Look at each new one in \
             crates/vm-core/src/labels.rs (transfer, op_effects, effect_targets, leaves_contents, \
             error_text), then list it in crates/vm-core/tests/labels_reviewed_ops.txt"
        );
    }
}
