//! Literal prefilters: when every match must begin with one of a few short literals, a fast scan
//! for those literals skips the text between candidates, and when the pattern is nothing but
//! literals the scan alone finds the matches.

use crate::parse::Node;
use guion_bytes_search::{byte_rank, Finder};
use guion_sort::ColdSort as _;

const MAX_LITERALS: usize = 64;
const MAX_LEN: usize = 100;
/// The most pairs (or first bytes) compared in one vector pass before a table scan is cheaper.
const MAX_COMPARED: usize = 12;

#[derive(Clone, Debug)]
struct Seq {
    /// Each literal and whether it is the whole of what the node matches.
    lits: Vec<(Vec<u8>, bool)>,
}

fn cross(a: Seq, b: Seq) -> Option<Seq> {
    let exact_count = a.lits.iter().filter(|(_, e)| *e).count();
    let inexact_count = a.lits.len() - exact_count;
    if inexact_count + exact_count * b.lits.len() > MAX_LITERALS {
        // Too many combinations: keep what is known and stop extending it.
        let lits = a.lits.into_iter().map(|(l, _)| (l, false)).collect();
        return Some(Seq { lits });
    }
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
                match seq(node) {
                    Some(next) => acc = cross(acc, next)?,
                    None => {
                        // Nothing known about this part: what came before is a prefix only.
                        acc.lits.iter_mut().for_each(|(_, exact)| *exact = false);
                        break;
                    }
                }
            }
            if acc.lits.iter().any(|(l, _)| l.is_empty()) {
                return None;
            }
            Some(acc)
        }
        Node::Alt(nodes) => {
            let mut lits = Vec::new();
            for node in nodes {
                lits.extend(seq(node)?.lits);
            }
            if lits.len() > MAX_LITERALS {
                lits = shrink(lits)?;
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

/// Cuts the literals to the longest common length that leaves at most `MAX_LITERALS` of them
/// (none when even single characters are too many); what is cut is no longer exact.
fn shrink(lits: Vec<(Vec<u8>, bool)>) -> Option<Vec<(Vec<u8>, bool)>> {
    let longest = lits.iter().map(|(l, _)| l.len()).max()?;
    for keep in (1..=longest).rev() {
        let mut out: Vec<(Vec<u8>, bool)> = Vec::new();
        for (l, exact) in &lits {
            let mut cut = l.len().min(keep);
            while cut > 0 && std::str::from_utf8(&l[..cut]).is_err() {
                cut -= 1;
            }
            if cut == 0 {
                return None;
            }
            let item = (l[..cut].to_vec(), *exact && cut == l.len());
            if !out.iter().any(|(x, _)| *x == item.0) {
                out.push(item);
            }
        }
        if out.len() <= MAX_LITERALS {
            return Some(out);
        }
    }
    None
}

enum Kind {
    None,
    /// One literal; a long text is searched by a vector search for two of its bytes.
    Single(Finder, Option<Box<crate::teddy::PackedPair>>),
    /// One to three first bytes.
    Bytes(Vec<u8>),
    /// Two bytes of every literal, at two offsets, compared together.
    Pairs {
        first: usize,
        second: usize,
        pairs: Vec<(u8, u8)>,
    },
    /// Two bytes at two offsets, each matched through a mask (a letter in either case is one
    /// compare), for every combination of them.
    Masked {
        first: usize,
        second: usize,
        mask_first: u8,
        want_first: u8,
        mask_second: u8,
        want_second: u8,
    },
    /// A vector search for the literals (checked, so it finds only real starts).
    Teddy(Box<crate::teddy::Teddy>, Box<Kind>),
    /// Any other set of first bytes.
    Table(Box<[bool; 256]>),
}

pub struct Prefilter {
    kind: Kind,
    lits: Vec<Vec<u8>>,
    exact: bool,
    /// Every match starts with a word boundary and every literal with an ASCII word byte: a
    /// candidate right after a word byte is no match.
    word_start: bool,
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
            word_start: false,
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
        let mut pre = Self::build(seq.lits.into_iter().map(|(l, _)| l).collect(), exact, true);
        pre.word_start = !pre.exact
            && starts_with_word_look(node)
            && pre
                .lits
                .iter()
                .all(|l| l[0].is_ascii_alphanumeric() || l[0] == b'_');
        pre
    }

    /// The literals that every match of the node must begin with one of, when there are some.
    pub fn required_prefixes(node: &Node) -> Option<Vec<Vec<u8>>> {
        let seq = seq(node)?;
        if seq.lits.is_empty() || seq.lits.iter().any(|(l, _)| l.is_empty()) {
            return None;
        }
        let mut lits: Vec<Vec<u8>> = Vec::new();
        for (l, _) in seq.lits {
            if !lits.contains(&l) {
                lits.push(l);
            }
        }
        Some(trim_common(lits))
    }

    pub fn from_lits(all: Vec<Vec<u8>>, exact: bool) -> Self {
        Self::build(all, exact, false)
    }

    /// `vector`: whether a vector search may be used for a set of literals.
    fn build(all: Vec<Vec<u8>>, exact: bool, vector: bool) -> Self {
        let mut lits: Vec<Vec<u8>> = Vec::new();
        for l in &all {
            if !lits.contains(l) {
                lits.push(l.clone());
            }
        }
        if !exact {
            lits = shorten(lits);
            lits = trim_common(lits);
        }
        let kind = if lits.len() == 1 {
            let pair = crate::teddy::PackedPair::new(&lits[0]).filter(|_| vector);
            Kind::Single(Finder::new(&lits[0]), pair.map(Box::new))
        } else {
            let mut firsts: Vec<u8> = lits.iter().map(|l| l[0]).collect();
            firsts.cold_sort_unstable();
            firsts.dedup();
            let shortest = lits.iter().map(|l| l.len()).min().unwrap_or(0);
            // A few rare first bytes: scanning for them alone is the fastest search, and the
            // automaton checks what follows.
            let rare_firsts =
                firsts.len() <= 3 && firsts.iter().all(|&b| b < 0x80 && !is_common_byte(b));
            let teddy = if vector && shortest >= 2 && !rare_firsts {
                crate::teddy::Teddy::new(&lits)
            } else {
                None
            };
            let base = match best_pairs(&lits).filter(|_| !(vector && rare_firsts)) {
                Some((first, second, pairs)) => match masks(&pairs) {
                    Some((mask_first, want_first, mask_second, want_second)) => Kind::Masked {
                        first,
                        second,
                        mask_first,
                        want_first,
                        mask_second,
                        want_second,
                    },
                    None => Kind::Pairs {
                        first,
                        second,
                        pairs,
                    },
                },
                None if firsts.len() <= 3 => Kind::Bytes(firsts),
                None => Self::table(&firsts),
            };
            match teddy {
                Some(teddy) => Kind::Teddy(Box::new(teddy), Box::new(base)),
                None => base,
            }
        };
        Prefilter {
            kind,
            lits,
            exact,
            word_start: false,
        }
    }

    fn table(firsts: &[u8]) -> Kind {
        let mut table = Box::new([false; 256]);
        for &b in firsts {
            table[b as usize] = true;
        }
        Kind::Table(table)
    }

    /// Whether scanning for the literals is clearly faster than running an automaton over the
    /// text: a substring, or a few pairs of bytes, or a few rare first bytes.
    pub fn is_fast(&self) -> bool {
        match &self.kind {
            Kind::None | Kind::Table(_) => false,
            Kind::Single(..) => {
                let lit = &self.lits[0];
                lit.len() >= 2 || !is_common_byte(lit[0])
            }
            Kind::Pairs { .. } | Kind::Masked { .. } | Kind::Teddy(..) => true,
            Kind::Bytes(bytes) => bytes.iter().all(|&b| !is_common_byte(b)),
        }
    }

    /// The length of the literal that starts at `at`, if one does.
    pub fn literal_len_at(&self, hay: &[u8], at: usize) -> Option<usize> {
        self.lits
            .iter()
            .find(|lit| lit_at(hay, at, lit))
            .map(|lit| lit.len())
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
        let mut at = at;
        loop {
            let p = at + Self::find_in(&self.kind, &hay[at..])?;
            if self.word_start && p > 0 {
                let before = hay[p - 1];
                if before.is_ascii_alphanumeric() || before == b'_' {
                    at = p + 1;
                    if at > hay.len() {
                        return None;
                    }
                    continue;
                }
            }
            return Some(p);
        }
    }

    fn find_in(kind: &Kind, tail: &[u8]) -> Option<usize> {
        match kind {
            Kind::None => Some(0),
            Kind::Single(finder, pair) => match (finder.needle(), pair) {
                ([byte], _) => crate::teddy::find_any_byte(&[*byte], tail),
                (_, Some(pair)) if tail.len() >= crate::teddy::PACKED_MIN => {
                    pair.find(tail, |rest| finder.find(rest))
                }
                _ => finder.find(tail),
            },
            Kind::Bytes(bytes) => crate::teddy::find_any_byte(bytes, tail),
            Kind::Pairs {
                first,
                second,
                pairs,
            } => find_pairs(pairs, *first, *second, tail),
            Kind::Masked {
                first,
                second,
                mask_first,
                want_first,
                mask_second,
                want_second,
            } => find_masked(
                (*first, *mask_first, *want_first),
                (*second, *mask_second, *want_second),
                tail,
            ),
            Kind::Teddy(teddy, other) => match teddy.find(tail) {
                Some(found) => found,
                None => Self::find_in(other, tail),
            },
            Kind::Table(table) => find_in_table(table, tail),
        }
    }

    /// The first occurrence of one of the literals at or after `at`: where it starts and its
    /// length. The filter's candidates are checked here, so the caller sees only real ones.
    pub fn find_literal(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        let mut from = at;
        loop {
            let p = self.find(hay, from)?;
            if let Some(len) = self.literal_len_at(hay, p) {
                return Some((p, len));
            }
            from = p + 1;
        }
    }

    /// For an exact prefilter: the match that starts exactly at `at`.
    pub fn match_at(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        self.lits
            .iter()
            .find(|lit| lit_at(hay, at, lit))
            .map(|lit| (at, at + lit.len()))
    }

    /// For an exact prefilter: the leftmost-first match at or after `at`.
    pub fn find_match(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        if let Kind::Single(finder, pair) = &self.kind {
            // One literal, found whole: the position is the match.
            let tail = &hay[at..];
            let p = match pair {
                Some(pair) if tail.len() >= crate::teddy::PACKED_MIN => {
                    pair.find(tail, |rest| finder.find(rest))?
                }
                _ => finder.find(tail)?,
            };
            return Some((at + p, at + p + finder.needle().len()));
        }
        let mut from = at;
        loop {
            let p = self.find(hay, from)?;
            for lit in &self.lits {
                if lit_at(hay, p, lit) {
                    return Some((p, p + lit.len()));
                }
            }
            from = p + 1;
        }
    }
}

/// The first byte of `tail` that is in the set: sixteen bytes are looked up and combined before
/// any is tested, which keeps the branches (and the dependent loads) out of the long runs of bytes
/// that are not in it.
fn find_in_table(table: &[bool; 256], tail: &[u8]) -> Option<usize> {
    let mut at = 0;
    for block in tail.chunks_exact(16) {
        let lo = u64::from_le_bytes(block[..8].try_into().unwrap());
        let hi = u64::from_le_bytes(block[8..].try_into().unwrap());
        let mut any = false;
        for shift in 0..8 {
            any |= table[(lo >> (8 * shift)) as u8 as usize];
            any |= table[(hi >> (8 * shift)) as u8 as usize];
        }
        if any {
            break;
        }
        at += 16;
    }
    tail[at..]
        .iter()
        .position(|&b| table[b as usize])
        .map(|p| at + p)
}

/// Whether two slices of equal length are equal, a byte at a time (the literals are short, and a
/// call to the library comparison costs more than the loop).
#[inline]
pub fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `lit` is at `at` of `hay` (the first byte is compared before the rest).
#[inline]
fn lit_at(hay: &[u8], at: usize, lit: &[u8]) -> bool {
    match hay.get(at..at + lit.len()) {
        Some(window) => same_bytes(window, lit),
        None => false,
    }
}

/// Literals that share a beginning need only that beginning found.
/// A big set of candidates is cut to its first few bytes (and the literals that then start with
/// another one dropped) until it is small enough for a vector search to verify cheaply: a longer
/// literal only filters candidates the automaton would filter anyway.
/// Whether every match must begin with a word boundary (or the start of a word).
fn starts_with_word_look(node: &Node) -> bool {
    use crate::parse::Look;
    match node {
        Node::Look(l) => matches!(
            l,
            Look::WordAscii | Look::WordUnicode | Look::WordStartAscii | Look::WordStartUnicode
        ),
        Node::Cat(nodes) => nodes.first().is_some_and(starts_with_word_look),
        Node::Cap { node, .. } => starts_with_word_look(node),
        _ => false,
    }
}

fn shorten(mut lits: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    for (keep, limit) in [(5usize, 10usize), (4, 10), (3, 64), (2, 64), (1, 10)] {
        if lits.len() <= limit {
            break;
        }
        let mut cut: Vec<Vec<u8>> = Vec::new();
        for l in &lits {
            let c = l[..l.len().min(keep)].to_vec();
            if !cut.contains(&c) {
                cut.push(c);
            }
        }
        // A literal that another one starts with stands for it.
        let all = cut.clone();
        cut.retain(|l| !all.iter().any(|o| o.len() < l.len() && l.starts_with(o)));
        lits = cut;
    }
    lits
}

fn trim_common(lits: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    if lits.len() < 2 {
        return lits;
    }
    let first = lits[0].clone();
    let mut common = first.len();
    for l in &lits[1..] {
        common = common.min(first.iter().zip(l).take_while(|(a, b)| a == b).count());
    }
    while common > 0 && std::str::from_utf8(&first[..common]).is_err() {
        common -= 1;
    }
    if common > 0 {
        vec![first[..common].to_vec()]
    } else {
        lits
    }
}

/// Bytes so frequent in text that stopping at each one costs more than the automaton saves.
fn is_common_byte(b: u8) -> bool {
    (b.is_ascii_alphanumeric() && !b"jkqvxzJKQVXZ".contains(&b))
        || b == b' '
        || b == b'\n'
        || b == b'_'
        || b == b'\t'
}

fn has_look(node: &Node) -> bool {
    match node {
        Node::Look(_) => true,
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().any(has_look),
        Node::Rep { node, .. } | Node::Cap { node, .. } => has_look(node),
        _ => false,
    }
}

/// The two offsets of the literals, and the byte pairs found there, that make a candidate
/// rarest: the offsets whose bytes are least common in text, if few enough pairs result.
type Pairs = (usize, usize, Vec<(u8, u8)>);

fn best_pairs(lits: &[Vec<u8>]) -> Option<Pairs> {
    let shortest = lits.iter().map(|l| l.len()).min()?;
    if shortest < 2 {
        return None;
    }
    let reach = shortest.min(16);
    // How common the bytes at each offset are, the commonest of them counting.
    let mut scored: Vec<(usize, u32)> = (0..reach)
        .map(|k| {
            let worst = lits
                .iter()
                .map(|l| u32::from(byte_rank(l[k])))
                .max()
                .unwrap_or(0);
            (k, worst)
        })
        .collect();
    scored.cold_sort_by_key(|&(k, score)| (score, k));
    let mut best: Option<(u32, Pairs)> = None;
    for a in 0..scored.len().min(4) {
        for b in a + 1..scored.len().min(4) {
            let (x, y) = (scored[a].0.min(scored[b].0), scored[a].0.max(scored[b].0));
            let mut pairs: Vec<(u8, u8)> = lits.iter().map(|l| (l[x], l[y])).collect();
            pairs.cold_sort_unstable();
            pairs.dedup();
            if pairs.len() > MAX_COMPARED {
                continue;
            }
            let cost = scored[a].1 + scored[b].1;
            if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                best = Some((cost, (x, y, pairs)));
            }
        }
    }
    best.map(|(_, found)| found)
}

/// When the pairs are every combination of two sets of bytes and each set is one byte or two
/// bytes that differ in a single bit, the (mask, wanted value) of each side.
fn masks(pairs: &[(u8, u8)]) -> Option<(u8, u8, u8, u8)> {
    let side = |values: Vec<u8>| -> Option<(u8, u8)> {
        let mut values = values;
        values.cold_sort_unstable();
        values.dedup();
        match values.as_slice() {
            [v] => Some((0xff, *v)),
            [a, b] if (a ^ b).count_ones() == 1 => Some((!(a ^ b), *a & !(a ^ b))),
            _ => None,
        }
    };
    let (ma, va) = side(pairs.iter().map(|p| p.0).collect())?;
    let (mb, vb) = side(pairs.iter().map(|p| p.1).collect())?;
    let count_a = 1usize << (!ma).count_ones().min(1);
    let count_b = 1usize << (!mb).count_ones().min(1);
    let mut distinct = pairs.to_vec();
    distinct.cold_sort_unstable();
    distinct.dedup();
    (distinct.len() == count_a * count_b).then_some((ma, va, mb, vb))
}

/// Like `find_pairs` for two masked bytes.
fn find_masked(a: (usize, u8, u8), b: (usize, u8, u8), hay: &[u8]) -> Option<usize> {
    const BLOCK: usize = 32;
    let ((first, ma, va), (second, mb, vb)) = (a, b);
    let reach = first.max(second);
    let mut at = 0;
    while at + BLOCK + reach <= hay.len() {
        let x: &[u8; BLOCK] = hay[at + first..at + first + BLOCK].try_into().unwrap();
        let y: &[u8; BLOCK] = hay[at + second..at + second + BLOCK].try_into().unwrap();
        let mut any = 0u8;
        for i in 0..BLOCK {
            any |= u8::from((x[i] & ma) == va) & u8::from((y[i] & mb) == vb);
        }
        if any != 0 {
            return (0..BLOCK)
                .find(|&i| (x[i] & ma) == va && (y[i] & mb) == vb)
                .map(|i| at + i);
        }
        at += BLOCK;
    }
    while at + reach < hay.len() {
        if (hay[at + first] & ma) == va && (hay[at + second] & mb) == vb {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// The first position `t` where some pair of the literals' bytes is at `t + first` and
/// `t + second`, compared a block at a time.
fn find_pairs(pairs: &[(u8, u8)], first: usize, second: usize, hay: &[u8]) -> Option<usize> {
    const BLOCK: usize = 32;
    let mut at = 0;
    while at + BLOCK + second <= hay.len() {
        let a: &[u8; BLOCK] = hay[at + first..at + first + BLOCK].try_into().unwrap();
        let b: &[u8; BLOCK] = hay[at + second..at + second + BLOCK].try_into().unwrap();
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
    while at + second < hay.len() {
        if pairs.contains(&(hay[at + first], hay[at + second])) {
            return Some(at);
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::find_in_table;

    #[test]
    fn the_table_search_finds_the_first_byte_of_the_set_at_every_offset() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2000 {
            let mut table = Box::new([false; 256]);
            for _ in 0..1 + next() % 6 {
                table[(next() % 256) as usize] = true;
            }
            let len = (next() % 70) as usize;
            let hay: Vec<u8> = (0..len)
                .map(|_| {
                    let b = (next() % 256) as u8;
                    if next() % 8 == 0 {
                        b
                    } else {
                        (0..=255u8).find(|&c| !table[c as usize]).unwrap()
                    }
                })
                .collect();
            assert_eq!(
                find_in_table(&table, &hay),
                hay.iter().position(|&b| table[b as usize])
            );
        }
    }
}
