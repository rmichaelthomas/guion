//! The Thompson NFA over UTF-8 bytes, compiled from the parse tree, forward or reversed.

use crate::hash::FxMap;
use crate::parse::{Look, Node};
use guion_sort::ColdSort as _;

pub type StateId = u32;

#[derive(Clone, Debug)]
pub enum State {
    /// Consume one byte in a range; ranges are sorted and disjoint.
    Sparse(Box<[(u8, u8, StateId)]>),
    /// Try the first, then the second.
    Split(StateId, StateId),
    /// Try each in order.
    Union(Box<[StateId]>),
    Look(Look, StateId),
    Save(u32, StateId),
    Match,
    Fail,
    // Only in patterns that need the backtracking engine:
    Backref {
        group: u32,
        fold: bool,
        next: StateId,
    },
    LookAround {
        behind: bool,
        negate: bool,
        width: usize,
        sub: StateId,
        next: StateId,
    },
    Atomic {
        sub: StateId,
        next: StateId,
    },
    Cond {
        group: u32,
        yes: StateId,
        no: StateId,
    },
    SubMatch,
    /// Records the position in a scratch slot; `Check` fails a loop iteration that matched nothing.
    Mark(u32, StateId),
    Check(u32, StateId),
}

#[derive(Debug)]
pub struct Nfa {
    pub states: Vec<State>,
    pub start: StateId,
    /// The start state with the `.*?` prefix that makes a search unanchored.
    pub start_unanchored: StateId,
    pub groups: usize,
    pub slots: usize,
    pub looks: u32,
    /// A loop whose body can match nothing and holds an assertion: the DFA settles the order of
    /// such a body's empty and non-empty ways differently from the NFA simulations, so it is not
    /// used for these patterns.
    pub empty_loop_look: bool,
    pub size: usize,
    /// Whether a search starts only at character boundaries (false for byte patterns).
    pub utf8: bool,
    /// For a `Split` whose first branch takes some bytes straight back to the split (a greedy
    /// loop over a class), the index of its byte table in `loop_tables`; `NO_LOOP` otherwise.
    pub loop_of: Vec<u32>,
    pub loop_tables: Vec<[bool; 256]>,
    /// For a `Union` of several ways, the index in `union_firsts` of what each way can begin
    /// with; `NO_LOOP` for any other state.
    pub union_of: Vec<u32>,
    pub union_firsts: Vec<Box<[First]>>,
}

/// The bytes a way through the automaton can begin with: a superset, so that a way whose set
/// lacks the next byte can be left out of a search. `any` when it may match without taking a
/// byte or when it could not be told.
#[derive(Debug, Clone)]
pub struct First {
    bits: [u64; 4],
    any: bool,
}

impl First {
    #[inline]
    pub fn admits(&self, byte: Option<u8>) -> bool {
        self.any || byte.is_some_and(|b| self.bits[usize::from(b >> 6)] & (1u64 << (b & 63)) != 0)
    }
}

/// Unions of fewer ways than this are tried in order as they are.
const MIN_UNION_WAYS: usize = 4;
/// Unions of more ways than this (in all) are not given sets.
const MAX_UNION_WAYS: usize = 20_000;
/// The states one way's set may take to work out.
const FIRST_VISITS: usize = 2_000;

fn first_of(states: &[State], from: StateId, seen: &mut [u32], stamp: u32) -> First {
    let mut first = First {
        bits: [0; 4],
        any: false,
    };
    let mut stack = vec![from];
    let mut visits = 0;
    while let Some(id) = stack.pop() {
        if seen[id as usize] == stamp {
            continue;
        }
        seen[id as usize] = stamp;
        visits += 1;
        if visits > FIRST_VISITS {
            first.any = true;
            break;
        }
        match &states[id as usize] {
            State::Fail => {}
            State::Sparse(edges) => {
                for &(lo, hi, _) in edges.iter() {
                    for b in lo..=hi {
                        first.bits[usize::from(b >> 6)] |= 1u64 << (b & 63);
                    }
                }
            }
            State::Split(a, b) => {
                stack.push(*b);
                stack.push(*a);
            }
            State::Union(alts) => stack.extend(alts.iter().rev()),
            State::Save(_, next) | State::Mark(_, next) | State::Look(_, next) => stack.push(*next),
            // A match with no byte taken, or something that is not worked out here.
            _ => {
                first.any = true;
                break;
            }
        }
    }
    first
}

fn find_unions(states: &[State]) -> (Vec<u32>, Vec<Box<[First]>>) {
    let mut of = vec![NO_LOOP; states.len()];
    let mut firsts = Vec::new();
    let ways: usize = states
        .iter()
        .map(|s| match s {
            State::Union(alts) if alts.len() >= MIN_UNION_WAYS => alts.len(),
            _ => 0,
        })
        .sum();
    if ways == 0 || ways > MAX_UNION_WAYS {
        return (of, firsts);
    }
    let mut seen = vec![0u32; states.len()];
    let mut stamp = 0;
    for (sid, state) in states.iter().enumerate() {
        let State::Union(alts) = state else { continue };
        if alts.len() < MIN_UNION_WAYS {
            continue;
        }
        let sets: Vec<First> = alts
            .iter()
            .map(|&alt| {
                stamp += 1;
                first_of(states, alt, &mut seen, stamp)
            })
            .collect();
        of[sid] = firsts.len() as u32;
        firsts.push(sets.into_boxed_slice());
    }
    (of, firsts)
}

pub const NO_LOOP: u32 = u32::MAX;

/// Finds the greedy single-byte loops of a state list.
fn find_loops(states: &[State]) -> (Vec<u32>, Vec<[bool; 256]>) {
    let mut of = vec![NO_LOOP; states.len()];
    let mut tables = Vec::new();
    for (sid, state) in states.iter().enumerate() {
        let State::Split(a, _) = state else { continue };
        let State::Sparse(edges) = &states[*a as usize] else {
            continue;
        };
        let mut table = [false; 256];
        let mut any = false;
        for &(lo, hi, target) in edges.iter() {
            if target as usize == sid {
                any = true;
                for b in lo..=hi {
                    table[b as usize] = true;
                }
            }
        }
        if any {
            of[sid] = tables.len() as u32;
            tables.push(table);
        }
    }
    (of, tables)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    TooBig,
}

pub fn look_bit(look: Look) -> u32 {
    1 << (look as u32)
}

fn flip(look: Look) -> Look {
    match look {
        Look::Start => Look::End,
        Look::End => Look::Start,
        Look::StartLF => Look::EndLF,
        Look::EndLF => Look::StartLF,
        Look::StartCRLF => Look::EndCRLF,
        Look::EndCRLF => Look::StartCRLF,
        Look::WordStartAscii => Look::WordEndAscii,
        Look::WordEndAscii => Look::WordStartAscii,
        Look::WordStartUnicode => Look::WordEndUnicode,
        Look::WordEndUnicode => Look::WordStartUnicode,
        Look::WordStartHalfAscii => Look::WordEndHalfAscii,
        Look::WordEndHalfAscii => Look::WordStartHalfAscii,
        Look::WordStartHalfUnicode => Look::WordEndHalfUnicode,
        Look::WordEndHalfUnicode => Look::WordStartHalfUnicode,
        other => other,
    }
}

struct Compiler {
    states: Vec<State>,
    size: usize,
    limit: usize,
    reverse: bool,
    irregular: bool,
    extra: u32,
    cache: FxMap<Vec<(u8, u8, StateId)>, StateId>,
    looks: u32,
    empty_loop_look: bool,
    groups: usize,
}

type Res<T> = Result<T, CompileError>;

impl Compiler {
    fn add(&mut self, state: State) -> Res<StateId> {
        self.size += match &state {
            State::Sparse(edges) => 32 + edges.len() * 26,
            State::Union(alts) => 32 + alts.len() * 4,
            _ => 32,
        };
        if self.size > self.limit {
            return Err(CompileError::TooBig);
        }
        self.states.push(state);
        Ok((self.states.len() - 1) as StateId)
    }

    fn sparse(&mut self, edges: Vec<(u8, u8, StateId)>) -> Res<StateId> {
        if let Some(&id) = self.cache.get(&edges) {
            return Ok(id);
        }
        let id = self.add(State::Sparse(edges.clone().into_boxed_slice()))?;
        self.cache.insert(edges, id);
        Ok(id)
    }

    /// Compiles a set of scalar values into a byte automaton that continues at `next`.
    fn class(&mut self, ranges: &[(u32, u32)], next: StateId) -> Res<StateId> {
        let mut seqs: Vec<Vec<(u8, u8)>> = Vec::new();
        for &(lo, hi) in ranges {
            utf8_sequences(lo, hi, &mut seqs);
        }
        if self.reverse {
            for seq in &mut seqs {
                seq.reverse();
            }
        }
        if seqs.is_empty() {
            return self.add(State::Fail);
        }
        let refs: Vec<&[(u8, u8)]> = seqs.iter().map(Vec::as_slice).collect();
        self.trie(&refs, next)
    }

    fn trie(&mut self, seqs: &[&[(u8, u8)]], next: StateId) -> Res<StateId> {
        let mut sorted: Vec<&[(u8, u8)]> = seqs.to_vec();
        sorted.cold_sort_unstable();
        self.trie_sorted(&sorted, 0, next)
    }

    /// `seqs` are sorted; each is read from `depth` on. The usual case is that the first byte
    /// ranges are equal or disjoint, so the sequences with one range are a contiguous run.
    fn trie_sorted(&mut self, seqs: &[&[(u8, u8)]], depth: usize, next: StateId) -> Res<StateId> {
        let mut edges: Vec<(u8, u8, StateId)> = Vec::new();
        let mut start = 0;
        let mut previous_end: Option<u8> = None;
        while start < seqs.len() {
            let range = seqs[start][depth];
            if previous_end.is_some_and(|end| range.0 <= end) {
                return self.trie_general(seqs, depth, next);
            }
            let mut end = start + 1;
            while end < seqs.len() && seqs[end][depth] == range {
                end += 1;
            }
            let group = &seqs[start..end];
            // A sequence that ends here beside longer ones with the same range is not regular.
            let target = if group.iter().any(|seq| seq.len() == depth + 1) {
                next
            } else {
                self.trie_sorted(group, depth + 1, next)?
            };
            match edges.last_mut() {
                Some(last) if last.2 == target && last.1 as u16 + 1 == range.0 as u16 => {
                    last.1 = range.1
                }
                _ => edges.push((range.0, range.1, target)),
            }
            previous_end = Some(range.1);
            start = end;
        }
        self.sparse(edges)
    }

    fn trie_general(&mut self, seqs: &[&[(u8, u8)]], depth: usize, next: StateId) -> Res<StateId> {
        let tails: Vec<&[(u8, u8)]> = seqs.iter().map(|s| &s[depth..]).collect();
        let seqs = &tails[..];
        // Cut the first-level ranges at every boundary, so each piece has one set of tails.
        let mut cuts: Vec<u16> = Vec::new();
        for seq in seqs {
            cuts.push(seq[0].0 as u16);
            cuts.push(seq[0].1 as u16 + 1);
        }
        cuts.cold_sort_unstable();
        cuts.dedup();
        let mut edges: Vec<(u8, u8, StateId)> = Vec::new();
        for pair in cuts.windows(2) {
            let (lo, hi) = (pair[0], pair[1] - 1);
            let covering: Vec<&[(u8, u8)]> = seqs
                .iter()
                .filter(|seq| (seq[0].0 as u16) <= lo && hi <= seq[0].1 as u16)
                .map(|seq| &seq[1..])
                .collect();
            if covering.is_empty() {
                continue;
            }
            let target = if covering.iter().any(|tail| tail.is_empty()) {
                next
            } else {
                self.trie(&covering, next)?
            };
            match edges.last_mut() {
                Some(last) if last.2 == target && last.1 as u16 + 1 == lo => last.1 = hi as u8,
                _ => edges.push((lo as u8, hi as u8, target)),
            }
        }
        self.sparse(edges)
    }

    fn literal(&mut self, c: char, next: StateId) -> Res<StateId> {
        let mut buf = [0u8; 4];
        let bytes = c.encode_utf8(&mut buf).as_bytes().to_vec();
        let mut target = next;
        if self.reverse {
            for &b in &bytes {
                target = self.sparse(vec![(b, b, target)])?;
            }
        } else {
            for &b in bytes.iter().rev() {
                target = self.sparse(vec![(b, b, target)])?;
            }
        }
        Ok(target)
    }

    fn nullable(node: &Node) -> bool {
        match node {
            Node::Empty | Node::Look(_) | Node::LookAround { .. } => true,
            Node::Lit(_) | Node::Class(_) | Node::Bytes(_) => false,
            Node::Cat(nodes) => nodes.iter().all(Self::nullable),
            Node::Alt(nodes) => nodes.iter().any(Self::nullable),
            Node::Rep { node, min, .. } => *min == 0 || Self::nullable(node),
            Node::Cap { node, .. } | Node::Atomic(node) => Self::nullable(node),
            Node::Backref { .. } => true,
            Node::Cond { yes, no, .. } => Self::nullable(yes) || Self::nullable(no),
        }
    }

    fn c(&mut self, node: &Node, next: StateId) -> Res<StateId> {
        match node {
            Node::Empty => Ok(next),
            Node::Lit(c) => self.literal(*c, next),
            Node::Class(ranges) => self.class(ranges, next),
            Node::Bytes(ranges) => {
                let edges = ranges
                    .iter()
                    .map(|&(lo, hi)| (lo as u8, hi as u8, next))
                    .collect();
                self.sparse(edges)
            }
            Node::Look(look) => {
                let look = if self.reverse { flip(*look) } else { *look };
                self.looks |= look_bit(look);
                self.add(State::Look(look, next))
            }
            Node::Cat(nodes) => {
                let mut target = next;
                if self.reverse {
                    for node in nodes {
                        target = self.c(node, target)?;
                    }
                } else {
                    for node in nodes.iter().rev() {
                        target = self.c(node, target)?;
                    }
                }
                Ok(target)
            }
            Node::Alt(nodes) => {
                let mut entries = Vec::with_capacity(nodes.len());
                for node in nodes {
                    entries.push(self.c(node, next)?);
                }
                if entries.len() == 2 {
                    self.add(State::Split(entries[0], entries[1]))
                } else {
                    self.add(State::Union(entries.into_boxed_slice()))
                }
            }
            Node::Cap { index, node } => {
                if self.reverse {
                    return self.c(node, next);
                }
                let close = self.add(State::Save(2 * index + 1, next))?;
                let body = self.c(node, close)?;
                self.add(State::Save(2 * index, body))
            }
            Node::Rep {
                node,
                min,
                max,
                greedy,
                possessive,
            } => {
                if *possessive {
                    let sub_end = self.add(State::SubMatch)?;
                    let inner = Node::Rep {
                        node: node.clone(),
                        min: *min,
                        max: *max,
                        greedy: true,
                        possessive: false,
                    };
                    let sub = self.c(&inner, sub_end)?;
                    return self.add(State::Atomic { sub, next });
                }
                self.repeat(node, *min, *max, *greedy, next)
            }
            Node::Backref { group, fold } => self.add(State::Backref {
                group: *group,
                fold: *fold,
                next,
            }),
            Node::LookAround {
                behind,
                negate,
                width,
                node,
            } => {
                let sub_end = self.add(State::SubMatch)?;
                let sub = self.c(node, sub_end)?;
                self.add(State::LookAround {
                    behind: *behind,
                    negate: *negate,
                    width: *width,
                    sub,
                    next,
                })
            }
            Node::Atomic(node) => {
                let sub_end = self.add(State::SubMatch)?;
                let sub = self.c(node, sub_end)?;
                self.add(State::Atomic { sub, next })
            }
            Node::Cond { group, yes, no } => {
                let yes = self.c(yes, next)?;
                let no = self.c(no, next)?;
                self.add(State::Cond {
                    group: *group,
                    yes,
                    no,
                })
            }
        }
    }

    /// One iteration of a loop body, with the empty-iteration check when the body can match
    /// nothing and the pattern has constructs the check matters for.
    fn body(&mut self, node: &Node, next: StateId) -> Res<StateId> {
        if self.irregular && Self::nullable(node) {
            let slot = self.groups as u32 * 2 + self.extra;
            self.extra += 1;
            let check = self.add(State::Check(slot, next))?;
            let inner = self.c(node, check)?;
            return self.add(State::Mark(slot, inner));
        }
        self.c(node, next)
    }

    fn repeat(
        &mut self,
        node: &Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        next: StateId,
    ) -> Res<StateId> {
        let split = |g: bool, body: StateId, exit: StateId| {
            if g {
                State::Split(body, exit)
            } else {
                State::Split(exit, body)
            }
        };
        if Self::nullable(node) && has_look(node) {
            self.empty_loop_look = true;
        }
        let mut target;
        let copies;
        match max {
            None if min == 0 && Self::nullable(node) => {
                // A body that can match nothing: (x+)?, so that an empty iteration is not a loop.
                let plus = self.add(State::Fail)?;
                let entry = self.body(node, plus)?;
                self.states[plus as usize] = split(greedy, entry, next);
                let question = self.add(split(greedy, entry, next))?;
                return Ok(question);
            }
            None => {
                // x{m,} is m-1 copies and then x+, or x* when m is 0.
                let placeholder = self.add(State::Fail)?;
                let entry = self.body(node, placeholder)?;
                self.states[placeholder as usize] = split(greedy, entry, next);
                target = if min == 0 { placeholder } else { entry };
                copies = min.saturating_sub(1);
            }
            Some(max) => {
                let mut inner = next;
                for _ in 0..max.saturating_sub(min) {
                    let entry = self.body(node, inner)?;
                    if entry == inner {
                        break;
                    }
                    inner = self.add(split(greedy, entry, next))?;
                }
                target = inner;
                copies = min;
            }
        }
        for _ in 0..copies {
            let entry = self.body(node, target)?;
            if entry == target {
                break;
            }
            target = entry;
        }
        Ok(target)
    }
}

fn has_look(node: &Node) -> bool {
    match node {
        Node::Look(_) => true,
        Node::Cat(nodes) | Node::Alt(nodes) => nodes.iter().any(has_look),
        Node::Rep { node, .. } | Node::Cap { node, .. } | Node::Atomic(node) => has_look(node),
        _ => false,
    }
}

/// Splits a range of scalar values into sequences of byte ranges, one per UTF-8 shape.
pub fn utf8_sequences(lo: u32, hi: u32, out: &mut Vec<Vec<(u8, u8)>>) {
    fn max_scalar(len: usize) -> u32 {
        match len {
            1 => 0x7F,
            2 => 0x7FF,
            3 => 0xFFFF,
            _ => 0x10FFFF,
        }
    }
    let mut stack: Vec<(u32, u32)> = vec![(lo, hi)];
    'outer: while let Some((start, mut end)) = stack.pop() {
        loop {
            if start < 0xE000 && end > 0xD7FF {
                stack.push((0xE000, end));
                end = 0xD7FF;
                continue;
            }
            if start > end {
                continue 'outer;
            }
            for len in 1..4 {
                let max = max_scalar(len);
                if start <= max && max < end {
                    stack.push((max + 1, end));
                    end = max;
                    continue;
                }
            }
            if end <= 0x7F {
                out.push(vec![(start as u8, end as u8)]);
                continue 'outer;
            }
            let mut split = false;
            for i in 1..4 {
                let m = (1u32 << (6 * i)) - 1;
                if (start & !m) != (end & !m) {
                    if (start & m) != 0 {
                        stack.push(((start | m) + 1, end));
                        end = start | m;
                        split = true;
                        break;
                    }
                    if (end & m) != m {
                        stack.push((end & !m, end));
                        end = (end & !m) - 1;
                        split = true;
                        break;
                    }
                }
            }
            if split {
                continue;
            }
            let (mut a, mut b) = ([0u8; 4], [0u8; 4]);
            let n = char::from_u32(start).unwrap().encode_utf8(&mut a).len();
            let _ = char::from_u32(end).unwrap().encode_utf8(&mut b).len();
            out.push((0..n).map(|i| (a[i], b[i])).collect());
            continue 'outer;
        }
    }
}

pub fn compile(
    node: &Node,
    groups: usize,
    irregular: bool,
    reverse: bool,
    limit: usize,
) -> Result<Nfa, CompileError> {
    let mut c = Compiler {
        states: Vec::new(),
        size: 0,
        limit,
        reverse,
        irregular,
        extra: 0,
        cache: FxMap::default(),
        looks: 0,
        empty_loop_look: false,
        groups,
    };
    let matched = c.add(State::Match)?;
    let start = if reverse {
        c.c(node, matched)?
    } else {
        let close = c.add(State::Save(1, matched))?;
        let body = c.c(node, close)?;
        c.add(State::Save(0, body))?
    };
    // The unanchored start: try the pattern, otherwise skip a byte and try again.
    let placeholder = c.add(State::Fail)?;
    let any = c.sparse(vec![(0, 255, placeholder)])?;
    c.states[placeholder as usize] = State::Split(start, any);
    let slots = groups * 2 + c.extra as usize;
    let (loop_of, loop_tables) = if reverse {
        (Vec::new(), Vec::new())
    } else {
        find_loops(&c.states)
    };
    let (union_of, union_firsts) = if reverse {
        (Vec::new(), Vec::new())
    } else {
        find_unions(&c.states)
    };
    Ok(Nfa {
        states: c.states,
        start,
        start_unanchored: placeholder,
        groups,
        slots,
        looks: c.looks,
        empty_loop_look: c.empty_loop_look,
        size: c.size,
        utf8: true,
        loop_of,
        loop_tables,
        union_of,
        union_firsts,
    })
}
