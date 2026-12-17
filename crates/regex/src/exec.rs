//! The two engines that report capture groups: the Pike VM (linear time, any regular pattern) and
//! the backtracker (bounded by a visited set for regular patterns, by a step budget for the rest).

use crate::looks::{holds, holds_with, Sides};
use crate::nfa::{Nfa, State, StateId};
use crate::parse::Look;

pub const NONE: usize = usize::MAX;

/// Raised when a backtracking search spends its whole step budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepLimit;

pub fn is_boundary(hay: &[u8], at: usize) -> bool {
    at >= hay.len() || hay[at] & 0xC0 != 0x80
}

// ---- Pike VM ----

struct SparseSet {
    dense: Vec<StateId>,
    sparse: Vec<u32>,
}

impl SparseSet {
    fn new(n: usize) -> Self {
        SparseSet {
            dense: Vec::with_capacity(n),
            sparse: vec![0; n],
        }
    }
    fn contains(&self, id: StateId) -> bool {
        let i = self.sparse[id as usize] as usize;
        i < self.dense.len() && self.dense[i] == id
    }
    fn insert(&mut self, id: StateId) {
        self.sparse[id as usize] = self.dense.len() as u32;
        self.dense.push(id);
    }
    fn clear(&mut self) {
        self.dense.clear();
    }
}

enum Frame {
    Explore(StateId),
    Restore(u32, usize),
}

/// One list of Pike threads: the states waiting on a byte (or at the match), in priority order,
/// each with its capture slots at `table[state * slots ..]`.
struct Threads {
    seen: SparseSet,
    list: Vec<StateId>,
    table: Vec<usize>,
}

impl Threads {
    fn new(nfa: &Nfa) -> Self {
        Threads {
            seen: SparseSet::new(nfa.states.len()),
            list: Vec::new(),
            table: vec![NONE; nfa.states.len() * nfa.slots],
        }
    }
}

pub struct PikeCache {
    current: Threads,
    next: Threads,
    stack: Vec<Frame>,
    slots: Vec<usize>,
    sides: Sides,
}

impl PikeCache {
    pub fn new(nfa: &Nfa) -> Self {
        PikeCache {
            current: Threads::new(nfa),
            next: Threads::new(nfa),
            stack: Vec::new(),
            slots: vec![NONE; nfa.slots],
            sides: Sides::new(),
        }
    }
}

/// Copies a thread's slots (two for a search that wants a span, which a library call costs more
/// than).
#[inline(always)]
fn copy_slots(dst: &mut [usize], src: &[usize]) {
    if dst.len() == 2 {
        dst[0] = src[0];
        dst[1] = src[1];
    } else {
        dst.copy_from_slice(src);
    }
}

/// Adds the closure of `state` at position `at` to `threads`, carrying `slots`.
#[allow(clippy::too_many_arguments)]
fn closure(
    nfa: &Nfa,
    threads: &mut Threads,
    stack: &mut Vec<Frame>,
    slots: &mut [usize],
    sides: &mut Sides,
    hay: &[u8],
    at: usize,
    state: StateId,
) {
    let n = nfa.slots;
    // Most targets are a state that takes a byte: no exploring to do.
    if matches!(nfa.states[state as usize], State::Match | State::Sparse(_)) {
        if !threads.seen.contains(state) {
            threads.seen.insert(state);
            let base = state as usize * n;
            copy_slots(&mut threads.table[base..base + n], slots);
            threads.list.push(state);
        }
        return;
    }
    stack.push(Frame::Explore(state));
    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Restore(slot, old) => slots[slot as usize] = old,
            Frame::Explore(mut sid) => loop {
                if threads.seen.contains(sid) {
                    break;
                }
                threads.seen.insert(sid);
                match &nfa.states[sid as usize] {
                    State::Match | State::Sparse(_) => {
                        let base = sid as usize * n;
                        copy_slots(&mut threads.table[base..base + n], slots);
                        threads.list.push(sid);
                        break;
                    }
                    State::Split(a, b) => {
                        stack.push(Frame::Explore(*b));
                        sid = *a;
                    }
                    State::Union(alts) => {
                        for &alt in alts.iter().skip(1).rev() {
                            stack.push(Frame::Explore(alt));
                        }
                        sid = alts[0];
                    }
                    State::Look(look, next) => {
                        if holds_with(*look, hay, at, sides) {
                            sid = *next;
                        } else {
                            break;
                        }
                    }
                    State::Save(slot, next) => {
                        stack.push(Frame::Restore(*slot, slots[*slot as usize]));
                        slots[*slot as usize] = at;
                        sid = *next;
                    }
                    _ => break,
                }
            },
        }
    }
}

/// Searches `hay[start..end]` (assertions look at all of `hay`) and fills `out` with the leftmost-
/// first match's slots. With `no_empty_at`, an empty match at that position is not accepted.
#[allow(clippy::too_many_arguments)]
pub fn pike_search(
    nfa: &Nfa,
    cache: &mut PikeCache,
    hay: &[u8],
    start: usize,
    end: usize,
    anchored: bool,
    earliest: bool,
    no_empty_at: Option<usize>,
    pre: Option<&crate::literal::Prefilter>,
    out: &mut Vec<usize>,
) -> bool {
    let n = nfa.slots;
    let mut matched = false;
    cache.current.list.clear();
    cache.current.seen.clear();
    // What the sides of a position are was worked out for the text of the last search.
    cache.sides = Sides::new();
    let mut at = start;
    while at <= end {
        // With no thread alive, the text up to the next place a match could begin is skipped.
        if let (Some(pre), false, true) = (pre, matched, cache.current.list.is_empty()) {
            match pre.find(hay, at) {
                Some(p) if p <= end => at = p,
                _ => return false,
            }
        }
        if !matched && (!anchored || at == start) && (!nfa.utf8 || is_boundary(hay, at)) {
            cache.slots.iter_mut().for_each(|s| *s = NONE);
            let PikeCache {
                current,
                stack,
                slots,
                sides,
                ..
            } = cache;
            closure(nfa, current, stack, slots, sides, hay, at, nfa.start);
        }
        cache.next.list.clear();
        cache.next.seen.clear();
        let byte = (at < end).then(|| hay[at]);
        let mut index = 0;
        while index < cache.current.list.len() {
            let PikeCache {
                current,
                next,
                stack,
                slots,
                sides,
            } = &mut *cache;
            let sid = current.list[index];
            index += 1;
            let base = sid as usize * n;
            match &nfa.states[sid as usize] {
                State::Match => {
                    let (s0, s1) = (current.table[base], current.table[base + 1]);
                    if no_empty_at == Some(at) && s0 == at && s1 == at {
                        continue;
                    }
                    out.clear();
                    out.extend_from_slice(&current.table[base..base + nfa.groups * 2]);
                    matched = true;
                    if earliest {
                        return true;
                    }
                    break;
                }
                State::Sparse(edges) => {
                    let Some(b) = byte else { continue };
                    if let Some(target) = edge(edges, b) {
                        copy_slots(slots, &current.table[base..base + n]);
                        closure(nfa, next, stack, slots, sides, hay, at + 1, target);
                    }
                }
                _ => {}
            }
        }
        std::mem::swap(&mut cache.current, &mut cache.next);
        if cache.current.list.is_empty() && (matched || anchored) {
            break;
        }
        at += 1;
    }
    matched
}

// ---- backtracker ----

enum Back {
    Try(StateId, usize),
    Restore(u32, usize),
    /// The second branch of a loop split, at each position from `hi` down to `lo`.
    Range(StateId, usize, usize),
}

/// The target of the edge that takes `byte` (the ranges are sorted and disjoint).
#[inline]
fn edge(edges: &[(u8, u8, StateId)], byte: u8) -> Option<StateId> {
    if edges.len() <= 8 || byte < 0x80 {
        return edges
            .iter()
            .find(|&&(lo, hi, _)| lo <= byte && byte <= hi)
            .map(|e| e.2);
    }
    let at = edges.partition_point(|&(_, hi, _)| hi < byte);
    edges.get(at).filter(|e| e.0 <= byte).map(|e| e.2)
}

/// The buffers of a backtracker, kept between searches.
#[derive(Default)]
pub struct BtScratch {
    /// All zero between searches: a search clears the words it touched (`touched`) when done.
    visited: Vec<u64>,
    touched: Vec<u32>,
    slots: Vec<usize>,
    stack: Vec<Back>,
}

pub struct Backtracker<'a> {
    nfa: &'a Nfa,
    hay: &'a [u8],
    slots: Vec<usize>,
    stack: Vec<Back>,
    visited: Option<Vec<u64>>,
    /// The words of `visited` set so far, for a scratch that is cleared word by word.
    touched: Option<Vec<u32>>,
    keep_visited: bool,
    origin: usize,
    width: usize,
    pub steps: u64,
    budget: u64,
    end: usize,
    no_empty_at: Option<usize>,
    /// Where a match could begin, when the pattern has a prefilter for it.
    pre: Option<&'a crate::literal::Prefilter>,
}

impl<'a> Backtracker<'a> {
    /// `visited` bounds the work for regular patterns; patterns with Python-only features run on
    /// `budget` steps instead.
    pub fn new(
        nfa: &'a Nfa,
        hay: &'a [u8],
        start: usize,
        end: usize,
        use_visited: bool,
        budget: u64,
    ) -> Self {
        let width = end - start + 1;
        let visited = use_visited.then(|| vec![0u64; (nfa.states.len() * width).div_ceil(64)]);
        Backtracker {
            nfa,
            hay,
            slots: vec![NONE; nfa.slots],
            stack: Vec::new(),
            visited,
            touched: None,
            keep_visited: false,
            origin: start,
            width,
            steps: 0,
            budget,
            end,
            no_empty_at: None,
            pre: None,
        }
    }

    /// Like `new`, reusing the buffers of `scratch` (give them back with `recycle`).
    pub fn with_scratch(
        scratch: &mut BtScratch,
        nfa: &'a Nfa,
        hay: &'a [u8],
        start: usize,
        end: usize,
        budget: u64,
    ) -> Self {
        let width = end - start + 1;
        let mut visited = std::mem::take(&mut scratch.visited);
        let words = (nfa.states.len() * width).div_ceil(64);
        if visited.len() < words {
            visited.resize(words, 0);
        }
        let mut touched = std::mem::take(&mut scratch.touched);
        touched.clear();
        let mut slots = std::mem::take(&mut scratch.slots);
        slots.clear();
        slots.resize(nfa.slots, NONE);
        let mut stack = std::mem::take(&mut scratch.stack);
        stack.clear();
        Backtracker {
            nfa,
            hay,
            slots,
            stack,
            visited: Some(visited),
            touched: Some(touched),
            keep_visited: true,
            origin: start,
            width,
            steps: 0,
            budget,
            end,
            no_empty_at: None,
            pre: None,
        }
    }

    pub fn recycle(self, scratch: &mut BtScratch) {
        scratch.slots = self.slots;
        scratch.stack = self.stack;
        if self.keep_visited {
            let mut visited = self.visited.unwrap_or_default();
            let mut touched = self.touched.unwrap_or_default();
            for word in touched.drain(..) {
                visited[word as usize] = 0;
            }
            scratch.visited = visited;
            scratch.touched = touched;
        }
    }

    pub fn set_prefilter(&mut self, pre: Option<&'a crate::literal::Prefilter>) {
        self.pre = pre;
    }

    pub fn set_no_empty_at(&mut self, at: Option<usize>) {
        self.no_empty_at = at;
    }

    /// Tries to match with the match starting exactly at `start`.
    pub fn anchored(&mut self, start: usize, out: &mut Vec<usize>) -> Result<bool, StepLimit> {
        self.slots.iter_mut().for_each(|s| *s = NONE);
        self.stack.clear();
        let found = self.run(self.nfa.start, start, None)?;
        if let Some(_end) = found {
            out.clear();
            out.extend_from_slice(&self.slots[..self.nfa.groups * 2]);
            return Ok(true);
        }
        Ok(false)
    }

    /// The leftmost match starting at or after `start`.
    pub fn search(&mut self, start: usize, out: &mut Vec<usize>) -> Result<bool, StepLimit> {
        let mut at = start;
        loop {
            if let Some(pre) = self.pre {
                match pre.find(self.hay, at) {
                    Some(p) if p <= self.end => at = p,
                    _ => return Ok(false),
                }
            }
            if (!self.nfa.utf8 || is_boundary(self.hay, at)) && self.anchored(at, out)? {
                return Ok(true);
            }
            if at >= self.end {
                return Ok(false);
            }
            at += 1;
        }
    }

    #[inline(always)]
    fn mark_visited(&mut self, state: StateId, pos: usize) -> bool {
        let Some(visited) = &mut self.visited else {
            return true;
        };
        let key = state as usize * self.width + (pos - self.origin);
        let (word, bit) = (key / 64, 1u64 << (key % 64));
        let old = visited[word];
        if old & bit != 0 {
            return false;
        }
        if old == 0 {
            if let Some(touched) = &mut self.touched {
                touched.push(word as u32);
            }
        }
        visited[word] = old | bit;
        true
    }

    /// Runs from `state` at `pos` until a Match (or, in a sub-run, a SubMatch); returns the end.
    fn run(
        &mut self,
        state: StateId,
        pos: usize,
        must_end: Option<usize>,
    ) -> Result<Option<usize>, StepLimit> {
        // Copies of the shared references and the counters, so the loop keeps them in registers
        // instead of reloading them through `self` after every write.
        let nfa = self.nfa;
        let hay = self.hay;
        let end = self.end;
        let budget = self.budget;
        let mut steps = self.steps;
        let filter = self.visited.is_some();
        let base = self.stack.len();
        self.stack.push(Back::Try(state, pos));
        while self.stack.len() > base {
            let Some(frame) = self.stack.pop() else { break };
            let (mut sid, mut at) = match frame {
                Back::Restore(slot, old) => {
                    self.slots[slot as usize] = old;
                    continue;
                }
                Back::Try(sid, at) => (sid, at),
                Back::Range(sid, lo, hi) => {
                    if hi > lo {
                        self.stack.push(Back::Range(sid, lo, hi - 1));
                    }
                    (sid, hi)
                }
            };
            loop {
                steps += 1;
                if steps > budget {
                    self.steps = steps;
                    return Err(StepLimit);
                }
                if !self.mark_visited(sid, at) {
                    break;
                }
                match &nfa.states[sid as usize] {
                    State::Fail => break,
                    State::Match => {
                        if self.no_empty_at == Some(at) && self.slots[0] == at {
                            break;
                        }
                        self.slots[1] = at;
                        // Drop the alternatives and the restore frames above the base: the
                        // slots stay as they are.
                        self.stack.truncate(base);
                        self.steps = steps;
                        return Ok(Some(at));
                    }
                    State::SubMatch => {
                        if must_end.is_some_and(|e| e != at) {
                            break;
                        }
                        // Keep the restore frames so the caller can unwind this path later.
                        self.steps = steps;
                        return Ok(Some(at));
                    }
                    State::Sparse(edges) => {
                        if at >= end {
                            break;
                        }
                        let b = hay[at];
                        match edge(edges, b) {
                            Some(next) => {
                                sid = next;
                                at += 1;
                            }
                            None => break,
                        }
                    }
                    State::Split(a, b) => {
                        let table = nfa.loop_of.get(sid as usize).copied();
                        match table {
                            Some(t) if t != crate::nfa::NO_LOOP => {
                                // A greedy loop over single bytes: take them all at once and
                                // leave the ways to give them back as one frame.
                                let table = &nfa.loop_tables[t as usize];
                                let mut p = at;
                                while p < end && table[hay[p] as usize] {
                                    p += 1;
                                }
                                self.stack.push(Back::Range(*b, at, p));
                                at = p;
                            }
                            _ => self.stack.push(Back::Try(*b, at)),
                        }
                        sid = *a;
                    }
                    State::Union(alts) => {
                        // Over a regular pattern (its visited set bounds the work, so the steps
                        // spent are not counted against a budget), a way that cannot begin with
                        // the next byte is left out.
                        let sets = match nfa.union_of.get(sid as usize) {
                            Some(&u) if u != crate::nfa::NO_LOOP && filter => {
                                Some(&nfa.union_firsts[u as usize])
                            }
                            _ => None,
                        };
                        let Some(sets) = sets else {
                            for &alt in alts.iter().skip(1).rev() {
                                self.stack.push(Back::Try(alt, at));
                            }
                            sid = alts[0];
                            continue;
                        };
                        let next = (at < end).then(|| hay[at]);
                        let Some(first) = sets.iter().position(|set| set.admits(next)) else {
                            break;
                        };
                        for k in (first + 1..alts.len()).rev() {
                            if sets[k].admits(next) {
                                self.stack.push(Back::Try(alts[k], at));
                            }
                        }
                        sid = alts[first];
                    }
                    State::Look(look, next) => {
                        if holds(*look, hay, at) {
                            sid = *next;
                        } else {
                            break;
                        }
                    }
                    State::Save(slot, next) | State::Mark(slot, next) => {
                        self.stack
                            .push(Back::Restore(*slot, self.slots[*slot as usize]));
                        self.slots[*slot as usize] = at;
                        sid = *next;
                    }
                    State::Check(slot, next) => {
                        if self.slots[*slot as usize] == at {
                            break;
                        }
                        sid = *next;
                    }
                    State::Backref { group, fold, next } => {
                        let (s, e) = (
                            self.slots[*group as usize * 2],
                            self.slots[*group as usize * 2 + 1],
                        );
                        if s == NONE || e == NONE {
                            break;
                        }
                        match match_backref(self.hay, s, e, at, self.end, *fold) {
                            Some(after) => {
                                at = after;
                                sid = *next;
                            }
                            None => break,
                        }
                    }
                    State::Cond { group, yes, no } => {
                        let set = self.slots[*group as usize * 2] != NONE
                            && self.slots[*group as usize * 2 + 1] != NONE;
                        sid = if set { *yes } else { *no };
                    }
                    State::Atomic { sub, next } => {
                        let sub_base = self.stack.len();
                        self.steps = steps;
                        let sub_result = self.run(*sub, at, None)?;
                        steps = self.steps;
                        match sub_result {
                            Some(after) => {
                                // The sub-run left its slot-restore frames on the stack above the
                                // alternatives it abandoned; keep only the restores.
                                self.keep_restores(sub_base);
                                at = after;
                                sid = *next;
                            }
                            None => break,
                        }
                    }
                    State::LookAround {
                        behind,
                        negate,
                        width,
                        sub,
                        next,
                    } => {
                        let start_at = if *behind {
                            match step_back(self.hay, at, *width) {
                                Some(p) => p,
                                None => {
                                    if *negate {
                                        sid = *next;
                                        continue;
                                    }
                                    break;
                                }
                            }
                        } else {
                            at
                        };
                        let sub_base = self.stack.len();
                        let must = behind.then_some(at);
                        self.steps = steps;
                        let result = self.run(*sub, start_at, must)?;
                        steps = self.steps;
                        match (result.is_some(), *negate) {
                            (true, false) => {
                                self.keep_restores(sub_base);
                                sid = *next;
                            }
                            (true, true) => {
                                // Undo what the sub-run wrote, then fail.
                                self.unwind_to(sub_base);
                                break;
                            }
                            (false, true) => sid = *next,
                            (false, false) => break,
                        }
                    }
                }
            }
        }
        self.steps = steps;
        Ok(None)
    }

    /// After a successful sub-run: drop the alternatives above `base` but keep the slot restores.
    fn keep_restores(&mut self, base: usize) {
        let tail: Vec<Back> = self
            .stack
            .drain(base..)
            .filter(|f| matches!(f, Back::Restore(..)))
            .collect();
        self.stack.extend(tail);
    }

    fn unwind_to(&mut self, base: usize) {
        while self.stack.len() > base {
            if let Some(Back::Restore(slot, old)) = self.stack.pop() {
                self.slots[slot as usize] = old;
            }
        }
    }
}

/// The position `count` characters before `at`.
pub fn step_back(hay: &[u8], at: usize, count: usize) -> Option<usize> {
    let mut pos = at;
    for _ in 0..count {
        if pos == 0 {
            return None;
        }
        pos -= 1;
        while pos > 0 && hay[pos] & 0xC0 == 0x80 {
            pos -= 1;
        }
    }
    Some(pos)
}

fn match_backref(
    hay: &[u8],
    s: usize,
    e: usize,
    at: usize,
    end: usize,
    fold: bool,
) -> Option<usize> {
    let want = &hay[s..e];
    if !fold {
        let after = at.checked_add(want.len())?;
        return (after <= end && &hay[at..after] == want).then_some(after);
    }
    let (Ok(want_text), Ok(rest)) = (
        std::str::from_utf8(want),
        std::str::from_utf8(&hay[at..end]),
    ) else {
        return None;
    };
    let mut pos = 0;
    let mut chars = rest.char_indices();
    for w in want_text.chars() {
        let (i, c) = chars.next()?;
        if guion_unicode::case::fold_simple_char(w) != guion_unicode::case::fold_simple_char(c) {
            return None;
        }
        pos = i + c.len_utf8();
    }
    Some(at + pos)
}

#[allow(dead_code)]
pub fn look_name(look: Look) -> &'static str {
    let _ = look;
    ""
}
