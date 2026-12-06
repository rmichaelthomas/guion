//! Literal strategies beyond a prefix: a required literal at the end of the pattern or inside it
//! is found with a substring search, and the rest of the match is found by running the reverse
//! automaton from the literal. A strategy is used only when the first confirmed literal is provably
//! the start of the leftmost-first match, so the answers are those of the plain search.

use crate::literal::Prefilter;
use crate::parse::Node;

/// What the literal search finds and how the match around it is recovered.
pub enum Plan {
    /// The pattern is `prefix` then the literal, to its end: one substring is searched.
    Suffix { literal: Vec<u8> },
    /// A top-level piece of the pattern begins with one of `literals`; `prefix` is what precedes it.
    Inner {
        literals: Vec<Vec<u8>>,
        prefix: Node,
    },
}

/// The pieces of the top-level concatenation, with captures and nested concatenations opened.
fn flatten<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    match node {
        Node::Cat(nodes) => nodes.iter().for_each(|n| flatten(n, out)),
        Node::Cap { node, .. } => flatten(node, out),
        other => out.push(other),
    }
}

/// The same tree without capture groups (a reverse automaton for a prefix has no use for them).
fn uncapture(node: &Node) -> Node {
    match node {
        Node::Cap { node, .. } => uncapture(node),
        Node::Cat(nodes) => Node::Cat(nodes.iter().map(uncapture).collect()),
        Node::Alt(nodes) => Node::Alt(nodes.iter().map(uncapture).collect()),
        Node::Rep {
            node,
            min,
            max,
            greedy,
            possessive,
        } => Node::Rep {
            node: Box::new(uncapture(node)),
            min: *min,
            max: *max,
            greedy: *greedy,
            possessive: *possessive,
        },
        other => other.clone(),
    }
}

fn utf8_len(c: u32) -> usize {
    match c {
        0..=0x7f => 1,
        0x80..=0x7ff => 2,
        0x800..=0xffff => 3,
        _ => 4,
    }
}

/// The least and greatest number of bytes the node can match, `None` for no greatest.
pub fn byte_len(node: &Node) -> (usize, Option<usize>) {
    match node {
        Node::Empty | Node::Look(_) => (0, Some(0)),
        Node::Lit(c) => {
            let n = c.len_utf8();
            (n, Some(n))
        }
        Node::Class(ranges) => {
            let min = ranges.iter().map(|&(a, _)| utf8_len(a)).min().unwrap_or(1);
            let max = ranges.iter().map(|&(_, b)| utf8_len(b)).max().unwrap_or(1);
            (min, Some(max))
        }
        Node::Cat(nodes) => {
            let mut min = 0;
            let mut max = Some(0usize);
            for n in nodes {
                let (a, b) = byte_len(n);
                min += a;
                max = max.zip(b).map(|(x, y)| x + y);
            }
            (min, max)
        }
        Node::Alt(nodes) => {
            let mut min = usize::MAX;
            let mut max = Some(0usize);
            for n in nodes {
                let (a, b) = byte_len(n);
                min = min.min(a);
                max = max.zip(b).map(|(x, y)| x.max(y));
            }
            (if min == usize::MAX { 0 } else { min }, max)
        }
        Node::Rep { node, min, max, .. } => {
            let (a, b) = byte_len(node);
            let lo = a.saturating_mul(*min as usize);
            let hi = match (b, max) {
                (Some(0), _) => Some(0),
                (Some(b), Some(m)) => b.checked_mul(*m as usize),
                _ => None,
            };
            (lo, hi)
        }
        Node::Bytes(_) => (1, Some(1)),
        Node::Cap { node, .. } => byte_len(node),
        _ => (0, None),
    }
}

fn has_fixed_length(node: &Node) -> bool {
    let (min, max) = byte_len(node);
    max == Some(min)
}

fn class_has(ranges: &[(u32, u32)], c: u32) -> bool {
    ranges.iter().any(|&(a, b)| a <= c && c <= b)
}

fn ranges_disjoint(a: &[(u32, u32)], b: &[(u32, u32)]) -> bool {
    a.iter()
        .all(|&(x, y)| b.iter().all(|&(p, q)| y < p || q < x))
}

/// Whether the node can consume the byte somewhere; low precision on purpose (any class matches a
/// byte above 0x7f).
fn can_consume_byte(node: &Node, byte: u8) -> bool {
    match node {
        Node::Empty | Node::Look(_) => false,
        Node::Lit(c) => {
            let mut buf = [0u8; 4];
            c.encode_utf8(&mut buf).as_bytes().contains(&byte)
        }
        Node::Class(ranges) => byte > 0x7f || class_has(ranges, u32::from(byte)),
        Node::Bytes(ranges) => class_has(ranges, u32::from(byte)),
        Node::Rep { node, .. } | Node::Cap { node, .. } => can_consume_byte(node, byte),
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().any(|n| can_consume_byte(n, byte)),
        _ => true,
    }
}

/// Whether the node can match some text that holds every byte of the literal.
fn can_contain_literal(node: &Node, lit: &[u8]) -> bool {
    lit.is_empty() || lit.iter().all(|&b| can_consume_byte(node, b))
}

fn is_empty_only(node: &Node) -> bool {
    byte_len(node).1 == Some(0)
}

fn bare(mut node: &Node) -> &Node {
    while let Node::Cap { node: inner, .. } = node {
        node = inner;
    }
    node
}

/// A class that must be consumed at least once, if the node is one.
fn required_class(node: &Node) -> Option<&[(u32, u32)]> {
    match bare(node) {
        Node::Class(ranges) => Some(ranges),
        Node::Rep { node, min, .. } if *min > 0 => match bare(node) {
            Node::Class(ranges) => Some(ranges),
            _ => None,
        },
        _ => None,
    }
}

fn disjoint_from_class(node: &Node, class: &[(u32, u32)]) -> bool {
    match node {
        Node::Empty | Node::Look(_) => true,
        Node::Lit(c) => !class_has(class, u32::from(*c)),
        Node::Class(ranges) => ranges_disjoint(ranges, class),
        Node::Rep { node, .. } | Node::Cap { node, .. } => disjoint_from_class(node, class),
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().all(|n| disjoint_from_class(n, class)),
        _ => false,
    }
}

fn class_avoids_literals(class: &[(u32, u32)], lits: &[Vec<u8>]) -> bool {
    lits.iter().all(|lit| match std::str::from_utf8(lit) {
        Ok(text) => text.chars().all(|c| !class_has(class, u32::from(c))),
        Err(_) => false,
    })
}

/// Whether the first or last consuming piece of the prefix is a required class that no other piece
/// and no literal can consume: it separates a match start from every literal candidate.
fn has_class_separator(prefix: &Node, lits: &[Vec<u8>]) -> bool {
    let Node::Cat(nodes) = bare(prefix) else {
        return false;
    };
    if nodes.len() < 2 {
        return false;
    }
    let Some(first) = nodes.iter().position(|n| !is_empty_only(n)) else {
        return false;
    };
    let last = nodes.iter().rposition(|n| !is_empty_only(n)).unwrap();
    let at = |index: usize| -> bool {
        let Some(class) = required_class(&nodes[index]) else {
            return false;
        };
        class_avoids_literals(class, lits)
            && nodes
                .iter()
                .enumerate()
                .all(|(i, n)| i == index || disjoint_from_class(n, class))
    };
    at(last) || (first != last && at(first))
}

/// Whether a match found from the first confirmed literal is the leftmost-first match.
fn no_earlier_match(prefix: &Node, lits: &[Vec<u8>], single_prefix_check: bool) -> bool {
    if lits.is_empty() || lits.iter().any(|l| l.is_empty()) {
        return false;
    }
    if single_prefix_check && lits.len() == 1 && !can_contain_literal(prefix, &lits[0]) {
        return true;
    }
    has_fixed_length(prefix) || has_class_separator(prefix, lits)
}

/// The text of a piece made of literal characters only.
fn literal_text(node: &Node) -> Option<String> {
    match node {
        Node::Cat(nodes) if !nodes.is_empty() => nodes
            .iter()
            .map(|n| match n {
                Node::Lit(c) => Some(*c),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// The plan for a pattern that has no usable prefix literal, if some literal strategy is sound.
pub fn plan(node: &Node) -> Option<Plan> {
    let mut flat = Vec::new();
    flatten(node, &mut flat);
    if flat.len() < 2 {
        return None;
    }
    // Neighbouring literal characters are one piece, so that "Holmes" is a literal of six bytes.
    let mut merged: Vec<Node> = Vec::new();
    let mut run: Vec<Node> = Vec::new();
    for node in flat {
        if matches!(node, Node::Lit(_)) {
            run.push(node.clone());
            continue;
        }
        if !run.is_empty() {
            merged.push(Node::Cat(std::mem::take(&mut run)));
        }
        merged.push(node.clone());
    }
    if !run.is_empty() {
        merged.push(Node::Cat(run));
    }
    let pieces: Vec<&Node> = merged.iter().collect();
    if pieces.len() < 2 {
        return None;
    }
    // A literal that ends the pattern.
    if let Some(text) = pieces.last().and_then(|n| literal_text(n)) {
        let literal = text.into_bytes();
        let prefix = Node::Cat(
            pieces[..pieces.len() - 1]
                .iter()
                .map(|n| uncapture(n))
                .collect(),
        );
        let fast = Prefilter::from_lits(vec![literal.clone()], false).is_fast();
        if fast && no_earlier_match(&prefix, std::slice::from_ref(&literal), true) {
            return Some(Plan::Suffix { literal });
        }
    }
    // A literal inside the pattern.
    for i in 1..pieces.len() {
        let rest = Node::Cat(pieces[i..].iter().map(|n| (*n).clone()).collect());
        let own = Prefilter::required_prefixes(pieces[i]);
        let Some(own_lits) = own else {
            continue;
        };
        let pre = Prefilter::from_lits(own_lits.clone(), false);
        if !pre.is_fast() {
            continue;
        }
        let literals = match Prefilter::required_prefixes(&rest) {
            Some(more) if Prefilter::from_lits(more.clone(), false).is_fast() => more,
            _ => own_lits,
        };
        let prefix = Node::Cat(pieces[..i].iter().map(|n| uncapture(n)).collect());
        if no_earlier_match(&prefix, &literals, true) {
            return Some(Plan::Inner { literals, prefix });
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse, Flags};

    fn describe(pattern: &str, unicode: bool) -> String {
        let flags = Flags {
            unicode,
            ..Flags::default()
        };
        let parsed = parse(pattern, flags).unwrap();
        match plan(&parsed.node) {
            None => format!("none {:?}", parsed.node),
            Some(Plan::Suffix { literal }) => {
                format!("suffix {}", String::from_utf8_lossy(&literal))
            }
            Some(Plan::Inner { literals, .. }) => format!(
                "inner {:?}",
                literals
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect::<Vec<_>>()
            ),
        }
    }

    #[test]
    fn plans() {
        for (p, u) in [
            (r"\w+\s+Holmes\s+\w+", false),
            (r"\w+\s+Holmes", false),
            (r"[a-z]+ing", true),
            (r"\w+@\w+", true),
            (r"\s[a-zA-Z]{0,12}ing\s", true),
            (r"[a-q][^u-z]{23}x", true),
        ] {
            eprintln!("{p} unicode={u}: {}", describe(p, u));
        }
    }
}
