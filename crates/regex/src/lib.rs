//! Guion's own regular-expression engine.
//!
//! The syntax is the Rust `regex` crate's, with Python `re`'s backreferences, lookaround, atomic
//! groups, possessive quantifiers, conditionals and comments added. Ordinary patterns run on
//! automata (a lazy DFA finds match bounds, a Pike VM or bounded backtracker reports groups) and
//! take time linear in the haystack; patterns that use the Python-only features run on a
//! backtracking engine with a step budget and report [`ErrorKind::Limit`] when it is spent.
//! Safe Rust only.

#![forbid(unsafe_code)]

mod classes;
mod dfa;
mod exec;
mod literal;
mod looks;
mod names;
mod nfa;
mod parse;
mod template;

pub use classes::{case_fold as fold_class, is_word_char};
pub use parse::{Flags, Look};

/// The character ranges a pattern that is one class (such as `\\p{Greek}`) stands for, or `None`
/// when the pattern does not parse or is not a single class.
#[doc(hidden)]
pub fn class_ranges(pattern: &str) -> Option<Vec<(u32, u32)>> {
    match parse::parse(pattern, Flags::default()).ok()?.node {
        parse::Node::Class(ranges) => Some(ranges),
        _ => None,
    }
}
pub use template::{expand_python, expand_rust, TemplateError};

use std::cell::RefCell;

/// The compiled-size limit in bytes, the same as the regex crate's default.
pub const SIZE_LIMIT: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The pattern is not valid.
    Syntax,
    /// The compiled pattern is larger than the size limit.
    Size,
    /// A backtracking search spent its step budget.
    Limit,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    /// Byte offsets in the pattern of the part the error points at.
    pub span: Option<(usize, usize)>,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Capture slots of one match: `slots[2 * i]` and `slots[2 * i + 1]` are group `i`'s span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Captures {
    pub slots: Vec<usize>,
}

impl Captures {
    pub fn get(&self, group: usize) -> Option<(usize, usize)> {
        let (s, e) = (*self.slots.get(2 * group)?, *self.slots.get(2 * group + 1)?);
        (s != exec::NONE && e != exec::NONE).then_some((s, e))
    }
    pub fn len(&self) -> usize {
        self.slots.len() / 2
    }
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}

/// How empty matches are handled when matches are listed one after another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Iteration {
    /// The `regex` crate: an empty match right after the previous match is skipped.
    Rust,
    /// Python 3.7+: an empty match right after a non-empty one is kept.
    Python,
}

/// The step budget of a backtracking search: this many steps plus [`STEPS_PER_BYTE`] per byte of
/// haystack.
pub const STEP_BUDGET: u64 = 10_000_000;
pub const STEPS_PER_BYTE: u64 = 64;

/// How a pattern is matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Automata only, linear time.
    Automata,
    /// The backtracking engine with a step budget.
    Backtracking,
}

struct Caches {
    pike: Option<exec::PikeCache>,
    fwd: Option<dfa::Dfa>,
    rev: Option<dfa::Dfa>,
}

pub struct Regex {
    pattern: String,
    groups: usize,
    names: Vec<Option<String>>,
    irregular: bool,
    limit: usize,
    fwd: nfa::Nfa,
    rev: Option<nfa::Nfa>,
    prefilter: literal::Prefilter,
    node: parse::Node,
    full: RefCell<Option<std::rc::Rc<nfa::Nfa>>>,
    caches: RefCell<Caches>,
}

impl std::fmt::Debug for Regex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Regex({:?})", self.pattern)
    }
}

impl Regex {
    pub fn new(pattern: &str, flags: Flags) -> Result<Regex, Error> {
        Self::with_limit(pattern, flags, SIZE_LIMIT)
    }

    pub fn with_limit(pattern: &str, flags: Flags, limit: usize) -> Result<Regex, Error> {
        let parsed = parse::parse(pattern, flags).map_err(|e| Error {
            kind: ErrorKind::Syntax,
            message: e.render(),
            span: Some(e.span),
        })?;
        let size_error = || Error {
            kind: ErrorKind::Size,
            message: format!("Compiled regex exceeds size limit of {limit} bytes."),
            span: None,
        };
        let fwd = nfa::compile(&parsed.node, parsed.groups, parsed.irregular, false, limit)
            .map_err(|_| size_error())?;
        let rev = if parsed.irregular {
            None
        } else {
            nfa::compile(
                &parsed.node,
                parsed.groups,
                false,
                true,
                limit.saturating_mul(4),
            )
            .ok()
        };
        let prefilter = literal::Prefilter::new(&parsed.node, parsed.irregular);
        let node = parsed.node;
        Ok(Regex {
            pattern: pattern.to_string(),
            groups: parsed.groups,
            names: parsed.names,
            irregular: parsed.irregular,
            limit,
            fwd,
            rev,
            prefilter,
            node,
            full: RefCell::new(None),
            caches: RefCell::new(Caches {
                pike: None,
                fwd: None,
                rev: None,
            }),
        })
    }

    /// The estimated size in bytes of the compiled pattern, as limited by [`SIZE_LIMIT`].
    pub fn compiled_size(&self) -> usize {
        self.fwd.size
    }

    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// The number of groups, group 0 (the whole match) included.
    pub fn captures_len(&self) -> usize {
        self.groups
    }

    /// The name of each group, in order; group 0 and unnamed groups have none.
    pub fn capture_names(&self) -> &[Option<String>] {
        &self.names
    }

    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.as_deref() == Some(name))
    }

    /// Which engine runs this pattern.
    pub fn engine(&self) -> Engine {
        if self.irregular {
            Engine::Backtracking
        } else {
            Engine::Automata
        }
    }

    pub fn is_match_at(&self, hay: &str, start: usize) -> Result<bool, Error> {
        Ok(self.search_at(hay, start, None, false)?.is_some())
    }

    pub fn find_at(&self, hay: &str, start: usize) -> Result<Option<(usize, usize)>, Error> {
        Ok(self
            .search_at(hay, start, None, false)?
            .map(|c| (c.slots[0], c.slots[1])))
    }

    pub fn captures_at(&self, hay: &str, start: usize) -> Result<Option<Captures>, Error> {
        self.search_at(hay, start, None, true)
    }

    /// The match starting exactly at `start`.
    pub fn match_at_start(&self, hay: &str, start: usize) -> Result<Option<Captures>, Error> {
        self.run(
            &self.fwd,
            hay.as_bytes(),
            start,
            hay.len(),
            true,
            None,
            true,
        )
    }

    /// The match that starts at `start` and ends exactly at the end of `hay`.
    pub fn full_match_at(&self, hay: &str, start: usize) -> Result<Option<Captures>, Error> {
        // A leftmost-first match need not be the longest, so ask for a match that ends at the end
        // by wrapping the search: run anchored, rejecting matches that stop early.
        self.full_match(hay.as_bytes(), start)
    }

    /// The leftmost-first match at or after `start`, never an empty match at `no_empty_at`.
    pub fn search_at(
        &self,
        hay: &str,
        start: usize,
        no_empty_at: Option<usize>,
        captures: bool,
    ) -> Result<Option<Captures>, Error> {
        self.run(
            &self.fwd,
            hay.as_bytes(),
            start,
            hay.len(),
            false,
            no_empty_at,
            captures,
        )
    }

    fn limit_error() -> Error {
        Error {
            kind: ErrorKind::Limit,
            message: "the backtracking search exceeded its step budget".to_string(),
            span: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        nfa: &nfa::Nfa,
        hay: &[u8],
        start: usize,
        end: usize,
        anchored: bool,
        no_empty_at: Option<usize>,
        captures: bool,
    ) -> Result<Option<Captures>, Error> {
        if start > end {
            return Ok(None);
        }
        let mut out: Vec<usize> = Vec::new();
        if self.irregular {
            let budget = STEP_BUDGET + STEPS_PER_BYTE * (end - start) as u64;
            let mut bt = exec::Backtracker::new(nfa, hay, start, end, false, budget);
            bt.set_no_empty_at(no_empty_at);
            let found = if anchored {
                bt.anchored(start, &mut out)
            } else {
                bt.search(start, &mut out)
            };
            return match found {
                Ok(true) => Ok(Some(Captures { slots: out })),
                Ok(false) => Ok(None),
                Err(_) => Err(Self::limit_error()),
            };
        }
        let mut caches = self.caches.borrow_mut();
        let pike = caches.pike.get_or_insert_with(|| exec::PikeCache::new(nfa));
        let found = exec::pike_search(
            nfa,
            pike,
            hay,
            start,
            end,
            anchored,
            !captures && no_empty_at.is_none(),
            no_empty_at,
            &mut out,
        );
        if !found {
            return Ok(None);
        }
        if !captures {
            // Only the span was wanted; `earliest` stopped at the first match state, so redo the
            // search for the leftmost-first end.
            let found = exec::pike_search(
                nfa,
                pike,
                hay,
                start,
                end,
                anchored,
                false,
                no_empty_at,
                &mut out,
            );
            debug_assert!(found);
        }
        Ok(Some(Captures { slots: out }))
    }

    fn full_match(&self, hay: &[u8], start: usize) -> Result<Option<Captures>, Error> {
        let full = {
            let mut slot = self.full.borrow_mut();
            if slot.is_none() {
                let node =
                    parse::Node::Cat(vec![self.node.clone(), parse::Node::Look(parse::Look::End)]);
                let compiled = nfa::compile(&node, self.groups, self.irregular, false, self.limit)
                    .map_err(|_| Error {
                        kind: ErrorKind::Size,
                        message: format!(
                            "Compiled regex exceeds size limit of {} bytes.",
                            self.limit
                        ),
                        span: None,
                    })?;
                *slot = Some(std::rc::Rc::new(compiled));
            }
            std::rc::Rc::clone(slot.as_ref().unwrap())
        };
        self.run(&full, hay, start, hay.len(), true, None, true)
    }
}

// ---- listing matches one after another ----

fn next_boundary(hay: &str, at: usize) -> usize {
    let mut next = at + 1;
    while next < hay.len() && !hay.is_char_boundary(next) {
        next += 1;
    }
    next
}

/// The matches of a pattern in a text, one after another.
pub struct Matches<'r, 'h> {
    regex: &'r Regex,
    hay: &'h str,
    pos: usize,
    last_end: Option<usize>,
    must_advance: bool,
    mode: Iteration,
    done: bool,
    captures: bool,
}

impl Regex {
    /// Iterates over the matches with capture groups (cheaper without: use `find_iter`).
    pub fn captures_iter<'r, 'h>(&'r self, hay: &'h str, mode: Iteration) -> Matches<'r, 'h> {
        Matches {
            regex: self,
            hay,
            pos: 0,
            last_end: None,
            must_advance: false,
            mode,
            done: false,
            captures: true,
        }
    }

    pub fn find_iter<'r, 'h>(&'r self, hay: &'h str, mode: Iteration) -> Matches<'r, 'h> {
        Matches {
            regex: self,
            hay,
            pos: 0,
            last_end: None,
            must_advance: false,
            mode,
            done: false,
            captures: false,
        }
    }
}

impl Matches<'_, '_> {
    /// Starts the iteration at `at` instead of the beginning (the text before it stays visible to assertions).
    pub fn set_start(&mut self, at: usize) {
        self.pos = at;
    }

    /// The next match, or an error if a backtracking search ran out of steps.
    pub fn next_match(&mut self) -> Result<Option<Captures>, Error> {
        if self.done || self.pos > self.hay.len() {
            return Ok(None);
        }
        match self.mode {
            Iteration::Rust => loop {
                let Some(m) = self
                    .regex
                    .search_at(self.hay, self.pos, None, self.captures)?
                else {
                    self.done = true;
                    return Ok(None);
                };
                let (start, end) = (m.slots[0], m.slots[1]);
                if start == end && Some(end) == self.last_end {
                    if self.pos >= self.hay.len() {
                        self.done = true;
                        return Ok(None);
                    }
                    self.pos = next_boundary(self.hay, self.pos);
                    continue;
                }
                self.pos = end;
                self.last_end = Some(end);
                return Ok(Some(m));
            },
            Iteration::Python => {
                let no_empty = self.must_advance.then_some(self.pos);
                let Some(m) = self
                    .regex
                    .search_at(self.hay, self.pos, no_empty, self.captures)?
                else {
                    self.done = true;
                    return Ok(None);
                };
                let (start, end) = (m.slots[0], m.slots[1]);
                self.must_advance = start == end;
                self.pos = end;
                Ok(Some(m))
            }
        }
    }
}
