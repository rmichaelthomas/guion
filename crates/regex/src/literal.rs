//! Literal prefilters: when every match must begin with one of a few short literals, a fast scan
//! for those literals skips the text between candidates, and when the pattern is nothing but
//! literals the scan alone finds the matches.

use crate::parse::Node;
use guion_bytes_search::{find_byte, find_byte2, find_byte3, Finder};

const MAX_LITERALS: usize = 64;
const MAX_LEN: usize = 24;
/// The most pairs (or first bytes) compared in one vector pass before a table scan is cheaper.
const MAX_COMPARED: usize = 12;

#[derive(Clone, Debug)]
struct Seq {
    /// Each literal and whether it is the whole of what the node matches.
    lits: Vec<(Vec<u8>, bool)>,
}

fn cross(a: Seq, b: Seq) -> Option<Seq> {
    let mut lits = Vec::new();
    for (x, x_exact) in a.lits {
        if !x_exact {
            lits.push((x, false));
            continue;
        }
        for (y, y_exact) in &b.lits {
            let mut joined = x.clone();
            joined.extend_from_slice(y);
            let mut exact = *y_exact;
            if joined.len() > MAX_LEN {
                joined.truncate(MAX_LEN);
                while std::str::from_utf8(&joined).is_err() && !joined.is_empty() {
                    joined.pop();
                }
                exact = false;
            }
            lits.push((joined, exact));
            if lits.len() > MAX_LITERALS {
                return None;
            }
        }
    }
    Some(Seq { lits })
}

fn seq(node: &Node) -> Option<Seq> {
    match node {
        Node::Empty | Node::Look(_) => Some(Seq {
            lits: vec![(Vec::new(), true)],
        }),
        Node::Lit(c) => {
            let mut buf = [0u8; 4];
            Some(Seq {
                lits: vec![(c.encode_utf8(&mut buf).as_bytes().to_vec(), true)],
            })
        }
        Node::Class(ranges) => {
            let count: u64 = ranges.iter().map(|&(a, b)| u64::from(b - a) + 1).sum();
            if count > 12 {
                return None;
            }
            let mut lits = Vec::new();
            for &(a, b) in ranges {
                for code in a..=b {
                    let c = char::from_u32(code)?;
                    let mut buf = [0u8; 4];
                    lits.push((c.encode_utf8(&mut buf).as_bytes().to_vec(), true));
                }
            }
            Some(Seq { lits })
        }
        Node::Cat(nodes) => {
            let mut acc = Seq {
                lits: vec![(Vec::new(), true)],
            };
            for node in nodes {
                if acc.lits.iter().all(|(_, exact)| !exact) {
                    break;
                }
                acc = cross(acc, seq(node)?)?;
            }
            Some(acc)
        }
        Node::Alt(nodes) => {
            let mut lits = Vec::new();
            for node in nodes {
                lits.extend(seq(node)?.lits);
                if lits.len() > MAX_LITERALS {
                    return None;
                }
            }
            Some(Seq { lits })
        }
        Node::Rep { node, min, .. } if *min >= 1 => {
            let mut inner = seq(node)?;
            inner.lits.iter_mut().for_each(|(_, exact)| *exact = false);
            Some(inner)
        }
        Node::Cap { node, .. } => seq(node),
        _ => None,
    }
}

enum Kind {
    None,
    Single(Finder),
    /// One to three first bytes.
    Bytes(Vec<u8>),
    /// The first two bytes of every literal, compared together.
    Pairs(Vec<(u8, u8)>),
    /// Any other set of first bytes.
    Table(Box<[bool; 256]>),
}

pub struct Prefilter {
    kind: Kind,
    lits: Vec<Vec<u8>>,
    exact: bool,
}

impl std::fmt::Debug for Prefilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Prefilter({} literals, exact: {})",
            self.lits.len(),
            self.exact
        )
    }
}

impl Prefilter {
    pub fn none() -> Self {
        Prefilter {
            kind: Kind::None,
            lits: Vec::new(),
            exact: false,
        }
    }

    pub fn new(node: &Node, irregular: bool) -> Self {
        if irregular {
            return Self::none();
        }
        let Some(seq) = seq(node) else {
            return Self::none();
        };
        if seq.lits.is_empty() || seq.lits.iter().any(|(l, _)| l.is_empty()) {
            return Self::none();
        }
        // Looks make the literal match necessary but not sufficient.
        let exact = seq.lits.iter().all(|(_, e)| *e) && !has_look(node);
        let mut lits: Vec<Vec<u8>> = Vec::new();
        for (l, _) in &seq.lits {
            if !lits.contains(l) {
                lits.push(l.clone());
            }
        }
        let kind = if lits.len() == 1 {
            Kind::Single(Finder::new(&lits[0]))
        } else {
            let mut firsts: Vec<u8> = lits.iter().map(|l| l[0]).collect();
            firsts.sort_unstable();
            firsts.dedup();
            if firsts.len() <= 3 {
                Kind::Bytes(firsts)
            } else if lits.iter().all(|l| l.len() >= 2) {
                let mut pairs: Vec<(u8, u8)> = lits.iter().map(|l| (l[0], l[1])).collect();
                pairs.sort_unstable();
                pairs.dedup();
                if pairs.len() <= MAX_COMPARED {
                    Kind::Pairs(pairs)
                } else {
                    Self::table(&firsts)
                }
            } else {
                Self::table(&firsts)
            }
        };
        Prefilter { kind, lits, exact }
    }

    fn table(firsts: &[u8]) -> Kind {
        let mut table = Box::new([false; 256]);
        for &b in firsts {
            table[b as usize] = true;
        }
        Kind::Table(table)
    }

    pub fn is_none(&self) -> bool {
        matches!(self.kind, Kind::None)
    }

    /// Whether the literals are the whole pattern, so that a literal found is a match.
    pub fn is_exact(&self) -> bool {
        self.exact && !self.is_none()
    }

    /// The first position at or after `at` where a match could start.
    pub fn find(&self, hay: &[u8], at: usize) -> Option<usize> {
        let tail = &hay[at..];
        let found = match &self.kind {
            Kind::None => return Some(at),
            Kind::Single(finder) => finder.find(tail),
            Kind::Bytes(bytes) => match bytes.len() {
                1 => find_byte(bytes[0], tail),
                2 => find_byte2(bytes[0], bytes[1], tail),
                _ => find_byte3(bytes[0], bytes[1], bytes[2], tail),
            },
            Kind::Pairs(pairs) => find_pairs(pairs, tail),
            Kind::Table(table) => tail.iter().position(|&b| table[b as usize]),
        };
        found.map(|i| at + i)
    }

    /// For an exact prefilter: the match that starts exactly at `at`.
    pub fn match_at(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        self.lits
            .iter()
            .find(|lit| hay[at..].starts_with(lit))
            .map(|lit| (at, at + lit.len()))
    }

    /// For an exact prefilter: the leftmost-first match at or after `at`.
    pub fn find_match(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        let mut from = at;
        loop {
            let p = self.find(hay, from)?;
            for lit in &self.lits {
                if hay[p..].starts_with(lit) {
                    return Some((p, p + lit.len()));
                }
            }
            from = p + 1;
        }
    }
}

fn has_look(node: &Node) -> bool {
    match node {
        Node::Look(_) => true,
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().any(has_look),
        Node::Rep { node, .. } | Node::Cap { node, .. } => has_look(node),
        _ => false,
    }
}

/// The first position where some pair of adjacent bytes is one of `pairs`, compared a block at a time.
fn find_pairs(pairs: &[(u8, u8)], hay: &[u8]) -> Option<usize> {
    const BLOCK: usize = 32;
    let mut at = 0;
    while at + BLOCK + 1 <= hay.len() {
        let a: &[u8; BLOCK] = hay[at..at + BLOCK].try_into().unwrap();
        let b: &[u8; BLOCK] = hay[at + 1..at + 1 + BLOCK].try_into().unwrap();
        let mut hit = [0u8; BLOCK];
        for &(x, y) in pairs {
            for i in 0..BLOCK {
                hit[i] |= u8::from(a[i] == x) & u8::from(b[i] == y);
            }
        }
        let mut any = 0u8;
        for h in hit {
            any |= h;
        }
        if any != 0 {
            return Some(at + hit.iter().position(|&h| h != 0).unwrap());
        }
        at += BLOCK;
    }
    while at + 1 < hay.len() {
        if pairs.contains(&(hay[at], hay[at + 1])) {
            return Some(at);
        }
        at += 1;
    }
    None
}
