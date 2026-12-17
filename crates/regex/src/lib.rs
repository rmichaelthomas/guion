//! Guion's own regular-expression engine.
//!
//! The syntax is the Rust `regex` crate's, with Python `re`'s backreferences, lookaround, atomic
//! groups, possessive quantifiers, conditionals and comments added. Ordinary patterns run on
//! automata (a lazy DFA finds match bounds, a Pike VM or bounded backtracker reports groups) and
//! take time linear in the haystack; patterns that use the Python-only features run on a
//! backtracking engine with a step budget and report [`ErrorKind::Limit`] when it is spent.
//! Safe Rust only.

#![deny(unsafe_code)]

mod classes;
mod dfa;
mod exec;
mod hash;
mod literal;
mod looks;
mod names;
mod nfa;
mod parse;
mod strategy;
mod teddy;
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

/// The longest text, in bytes, for which a search first tries a match at its start.
const SHORT_TEXT: usize = 48;

/// Texts up to this long are searched by the backtracker when the Pike VM would be used.
const SHORT_BACKTRACK: usize = 64;

/// How many searches skip the lazy DFA after it gave up.
const GIVE_UP_SKIP: u32 = 32;

/// The searches that go without a one-pass look when they have not paid.
/// Short texts without a match at their start after which the anchored pass is left out.
const START_MISSES: u32 = 4;
const PROBE_SKIP: u32 = 64;

/// The compiled-size limit in bytes, the same as the regex crate's default.
pub const SIZE_LIMIT: usize = 1 << 20;
/// The most (state, position) pairs the bounded backtracker may track: 256 KiB of bits.
const BACKTRACK_BITS: usize = 256 * 1024 * 8;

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
    slots: Slots,
}

/// The slots of a match; a match of the whole pattern alone needs no allocation.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Slots {
    Whole(usize, usize),
    Groups(Vec<usize>),
}

impl Captures {
    fn whole(start: usize, end: usize) -> Self {
        Captures {
            slots: Slots::Whole(start, end),
        }
    }

    fn from_slots(slots: Vec<usize>) -> Self {
        Captures {
            slots: Slots::Groups(slots),
        }
    }

    /// The slots: `slots()[2 * i]` and `slots()[2 * i + 1]` are group `i`'s span.
    pub fn slots(&self) -> Vec<usize> {
        match &self.slots {
            Slots::Whole(s, e) => vec![*s, *e],
            Slots::Groups(v) => v.clone(),
        }
    }

    fn span(&self) -> (usize, usize) {
        match &self.slots {
            Slots::Whole(s, e) => (*s, *e),
            Slots::Groups(v) => (v[0], v[1]),
        }
    }

    pub fn get(&self, group: usize) -> Option<(usize, usize)> {
        let (s, e) = match &self.slots {
            Slots::Whole(s, e) => {
                if group != 0 {
                    return None;
                }
                (*s, *e)
            }
            Slots::Groups(v) => (*v.get(2 * group)?, *v.get(2 * group + 1)?),
        };
        (s != exec::NONE && e != exec::NONE).then_some((s, e))
    }
    pub fn len(&self) -> usize {
        match &self.slots {
            Slots::Whole(..) => 1,
            Slots::Groups(v) => v.len() / 2,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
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
    fwd: Option<dfa::DfaCache>,
    rev: Option<dfa::DfaCache>,
    inner: Option<dfa::DfaCache>,
    bt: exec::BtScratch,
    /// Searches still to run without the lazy DFA, after it gave up on a text.
    skip_dfa: u32,
    /// Where a search that wants only a span keeps its slots.
    spare: Vec<usize>,
    /// How well the one-pass looks at the next bytes have paid, and the searches that go without
    /// one for now.
    probe_fails: u32,
    probe_skip: u32,
    /// Short texts in a row where nothing began at the start; after a few the search goes
    /// straight to the unanchored pass.
    start_misses: u32,
}

struct InnerPlan {
    pre: literal::Prefilter,
    /// What precedes the literal; its reverse automaton is built when a search first needs it.
    prefix: parse::Node,
    built: std::cell::OnceCell<Option<(nfa::Nfa, dfa::LazyDfa)>>,
}

/// How a search with no prefix literal is sped up by a literal further in.
enum Reverse {
    None,
    /// The pattern ends with this literal; the whole reverse automaton finds the start.
    Suffix(guion_bytes_search::Finder),
    /// A top-level piece begins with one of these literals; a reverse automaton for what precedes
    /// it finds the start.
    Inner(Box<InnerPlan>),
}

pub struct Regex {
    pattern: String,
    groups: usize,
    names: Vec<Option<String>>,
    irregular: bool,
    limit: usize,
    /// The fewest bytes any match takes: a shorter text is refused without a search.
    min_len: usize,
    /// For a pattern that starts with `^` and ends with `$`: the longest text it can match.
    whole_max: Option<usize>,
    /// Every match starts at the start of the text.
    start_anchored: bool,
    fwd: nfa::Nfa,
    /// The reverse automaton and its DFA, built when a search first needs them.
    revs: std::cell::OnceCell<Option<(nfa::Nfa, dfa::LazyDfa)>>,
    end_anchored: bool,
    fwd_dfa: Option<dfa::LazyDfa>,
    prefilter: literal::Prefilter,
    reverse: Reverse,
    /// Whether the forward automaton skips ahead with the prefilter whenever it is at its start.
    accelerated: bool,
    /// A search needs nothing but the forward DFA (no literal or reverse automaton to help it),
    /// so a match at the very start of a short text can be taken without the general search.
    plain_dfa: bool,
    /// A pattern that ends with `$` (and does not start with `^`): the reverse automaton from the
    /// end of the text finds the match.
    end_dfa: bool,
    /// The literals are the whole pattern and nothing else shapes a search: a literal found is
    /// the match.
    exact_scan: bool,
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
        Self::build(pattern, flags, limit, true)
    }

    /// The same pattern without the shortcuts of the search (the search over built DFA states,
    /// the literal match taken straight from the prefilter, the sets that leave out the ways of
    /// a union that cannot begin with the next byte), for checking them against the general
    /// search.
    #[doc(hidden)]
    pub fn without_shortcuts(pattern: &str, flags: Flags) -> Result<Regex, Error> {
        let mut re = Self::build(pattern, flags, SIZE_LIMIT, true)?;
        re.plain_dfa = false;
        re.end_dfa = false;
        re.exact_scan = false;
        re.fwd.union_of.clear();
        Ok(re)
    }

    /// The same pattern with no literal strategy at all, for checking the strategies against the
    /// plain automata.
    #[doc(hidden)]
    pub fn without_literals(pattern: &str, flags: Flags) -> Result<Regex, Error> {
        Self::build(pattern, flags, SIZE_LIMIT, false)
    }

    fn build(pattern: &str, flags: Flags, limit: usize, literals: bool) -> Result<Regex, Error> {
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
        let mut fwd = nfa::compile(&parsed.node, parsed.groups, parsed.irregular, false, limit)
            .map_err(|_| size_error())?;
        fwd.utf8 = !flags.bytes;
        let usable = !parsed.irregular && dfa::supported(&fwd);
        let fwd_dfa = usable.then(|| dfa::LazyDfa::new(&fwd, false));
        let prefilter = literal::Prefilter::new(&parsed.node, parsed.irregular || !literals);
        let accelerated = prefilter.is_fast() && !prefilter.is_exact();
        let mut fwd_dfa = fwd_dfa;
        if accelerated {
            if let Some(dfa) = fwd_dfa.as_mut() {
                dfa.set_accel();
            }
        }
        let node = parsed.node;
        let end_anchored = ends_with_end(&node);
        let start_anchored = starts_anchored(&node);
        let mut reverse = Reverse::None;
        if literals
            && fwd_dfa.is_some()
            && !end_anchored
            && !prefilter.is_fast()
            && !starts_anchored(&node)
        {
            match strategy::plan(&node) {
                Some(strategy::Plan::Suffix { literal, .. }) => {
                    reverse = Reverse::Suffix(guion_bytes_search::Finder::new(&literal));
                }
                Some(strategy::Plan::Inner { literals, prefix }) => {
                    reverse = Reverse::Inner(Box::new(InnerPlan {
                        pre: literal::Prefilter::from_lits(literals, false),
                        prefix,
                        built: std::cell::OnceCell::new(),
                    }));
                }
                None => {}
            }
        }
        let exact_scan = prefilter.is_exact() && !parsed.irregular && !start_anchored;
        let end_dfa = fwd_dfa.is_some()
            && matches!(reverse, Reverse::None)
            && end_anchored
            && !start_anchored;
        let plain_dfa = fwd_dfa.is_some()
            && matches!(reverse, Reverse::None)
            && prefilter.is_none()
            && !end_anchored
            && !start_anchored;
        Ok(Regex {
            pattern: pattern.to_string(),
            groups: parsed.groups,
            names: parsed.names,
            irregular: parsed.irregular,
            limit,
            min_len: strategy::byte_len(&node).0,
            start_anchored: starts_anchored(&node),
            whole_max: if starts_anchored(&node) && end_anchored {
                strategy::byte_len(&node).1
            } else {
                None
            },
            fwd,
            revs: std::cell::OnceCell::new(),
            end_anchored,
            fwd_dfa,
            prefilter,
            reverse,
            accelerated,
            plain_dfa,
            end_dfa,
            exact_scan,
            node,
            full: RefCell::new(None),
            caches: RefCell::new(Caches {
                skip_dfa: 0,
                spare: Vec::new(),
                probe_fails: 8,
                probe_skip: 0,
                start_misses: 0,
                pike: None,
                fwd: None,
                rev: None,
                inner: None,
                bt: exec::BtScratch::default(),
            }),
        })
    }

    /// The estimated size in bytes of the compiled pattern, as limited by [`SIZE_LIMIT`].
    #[doc(hidden)]
    pub fn debug_plan(&self) -> String {
        let r = match &self.reverse {
            Reverse::None => "none",
            Reverse::Suffix(_) => "suffix",
            Reverse::Inner(_) => "inner",
        };
        format!(
            "prefilter {:?} fast {} reverse {r} end_anchored {} dfa {}",
            self.prefilter,
            self.prefilter.is_fast(),
            self.end_anchored,
            self.fwd_dfa.is_some()
        )
    }

    #[doc(hidden)]
    pub fn debug_dfa_states(&self) -> (usize, usize, usize) {
        let c = self.caches.borrow();
        match &c.fwd {
            Some(f) => f.debug_stats(),
            None => (0, 0, 0),
        }
    }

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
        Ok(self.search_at(hay, start, None, false)?.map(|c| c.span()))
    }

    pub fn captures_at(&self, hay: &str, start: usize) -> Result<Option<Captures>, Error> {
        self.search_at(hay, start, None, true)
    }

    /// A search of `hay[start..end]` for a regex over bytes; the text outside the window stays
    /// visible to assertions. `anchored` wants a match that starts at `start`.
    pub fn search_bytes(
        &self,
        hay: &[u8],
        start: usize,
        end: usize,
        anchored: bool,
        captures: bool,
    ) -> Result<Option<Captures>, Error> {
        self.run(
            &self.fwd,
            hay,
            start,
            end.min(hay.len()),
            anchored,
            None,
            captures,
        )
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

    /// The reverse automaton of the whole pattern, with its DFA; `None` when there is none.
    fn reverse_pair(&self) -> Option<(&nfa::Nfa, &dfa::LazyDfa)> {
        self.revs
            .get_or_init(|| {
                if self.irregular || self.fwd_dfa.is_none() {
                    return None;
                }
                let rev = nfa::compile(
                    &self.node,
                    self.groups,
                    false,
                    true,
                    self.limit.saturating_mul(4),
                )
                .ok()?;
                dfa::supported(&rev).then(|| {
                    let dfa = dfa::LazyDfa::new(&rev, true);
                    (rev, dfa)
                })
            })
            .as_ref()
            .map(|(a, b)| (a, b))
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
        if start > end
            || end - start < self.min_len
            || self.whole_max.is_some_and(|m| hay.len() > m)
        {
            return Ok(None);
        }
        // A pattern that begins with the start of the text matches there or nowhere.
        if self.start_anchored && start > 0 {
            return Ok(None);
        }
        let mut probed = false;
        if (self.plain_dfa || self.end_dfa)
            && end == hay.len()
            && no_empty_at.is_none()
            && !anchored
            && std::ptr::eq(nfa, &self.fwd)
        {
            match self.quick_span(hay, start) {
                (dfa::NO_ANSWER, looked) => probed = looked != 0,
                (dfa::NO_MATCH, _) => return Ok(None),
                (begin, end) if !captures => return Ok(Some(Captures::whole(begin, end))),
                (begin, end) => {
                    if let Some(found) = self.quick_groups(hay, begin, end) {
                        return Ok(found);
                    }
                }
            }
        }
        self.run_general(
            nfa,
            hay,
            start,
            end,
            anchored,
            no_empty_at,
            captures,
            probed,
        )
    }

    /// `run` once the checks and the quick search are done; `probed` when the quick search has
    /// already looked at the start of a long text and counted what it found.
    #[allow(clippy::too_many_arguments)]
    fn run_general(
        &self,
        nfa: &nfa::Nfa,
        hay: &[u8],
        start: usize,
        end: usize,
        anchored: bool,
        no_empty_at: Option<usize>,
        captures: bool,
        probed: bool,
    ) -> Result<Option<Captures>, Error> {
        let anchored = anchored || self.start_anchored;
        let mut out: Vec<usize> = Vec::new();
        if self.irregular {
            return self.run_irregular(nfa, hay, start, end, anchored, no_empty_at);
        }
        if no_empty_at.is_none()
            && std::ptr::eq(nfa, &self.fwd)
            && end == hay.len()
            && self.prefilter.is_exact()
            && (!captures || self.groups == 1)
        {
            let found = if anchored {
                self.prefilter_at(hay, start)
            } else {
                self.prefilter.find_match(hay, start)
            };
            return Ok(found.map(|(s, e)| Captures::whole(s, e)));
        }
        if no_empty_at.is_none() && std::ptr::eq(nfa, &self.fwd) && end == hay.len() {
            if let Some(found) = self.run_dfa(hay, start, anchored, captures, probed, &mut out) {
                return Ok(found);
            }
        }
        self.run_slow(nfa, hay, start, end, anchored, no_empty_at, captures, out)
    }

    /// The leftmost-first match of a text, searched over the DFA states that are already built
    /// (the text itself only as far as its start tells): `(begin, end)`, or `(NO_MATCH, _)` when
    /// a short text holds none, or `(NO_ANSWER, _)` when the built states cannot say and the
    /// general search runs.
    #[inline]
    fn quick_span(&self, hay: &[u8], start: usize) -> (usize, usize) {
        const UNKNOWN: (usize, usize) = (dfa::NO_ANSWER, 0);
        if self.end_dfa {
            return self.quick_end_span(hay, start);
        }
        // The general search is told when the start of a longer text has been looked at.
        const PROBED: (usize, usize) = (dfa::NO_ANSWER, 1);
        let (Some(fdfa), Ok(mut guard)) = (self.fwd_dfa.as_ref(), self.caches.try_borrow_mut())
        else {
            return UNKNOWN;
        };
        let Caches {
            fwd: Some(fcache),
            rev: rslot,
            skip_dfa: 0,
            probe_fails,
            probe_skip,
            start_misses,
            ..
        } = &mut *guard
        else {
            return UNKNOWN;
        };
        let long = hay.len() - start > SHORT_TEXT;
        let mut begin = start;
        let mut end = dfa::NO_MATCH;
        // The next few bytes of a longer text are looked at as the general search does, unless
        // looks have not been paying; the account is kept here.
        let mut skip_anchored = false;
        if long {
            if *probe_skip > 0 {
                *probe_skip -= 1;
                skip_anchored = true;
            } else {
                end = fdfa.quick_forward(fcache, hay, start, true, start + SHORT_TEXT);
                if end == dfa::NO_ANSWER {
                    return UNKNOWN;
                }
                if end < dfa::NO_LIMIT {
                    *probe_fails = (*probe_fails + 8).min(32);
                } else {
                    skip_anchored = true;
                    if *probe_fails <= 1 {
                        *probe_fails = 2;
                        *probe_skip = PROBE_SKIP;
                    } else {
                        *probe_fails -= 1;
                    }
                }
            }
        } else if *start_misses >= START_MISSES {
            // Nothing has begun at the start of the last few texts: the unanchored pass alone.
            skip_anchored = true;
        } else {
            end = fdfa.quick_forward(fcache, hay, start, true, usize::MAX);
            if end == dfa::NO_ANSWER {
                return UNKNOWN;
            }
            *start_misses = if end >= dfa::NO_MATCH {
                *start_misses + 1
            } else {
                0
            };
        }
        if skip_anchored || end >= dfa::NO_MATCH {
            // Nothing starts here: the same states, unanchored, say whether a match starts
            // further on, and the reverse automaton where.
            if long {
                match fdfa
                    .find_forward_stop(&self.fwd, fcache, hay, start, false, false, &mut 0, None)
                {
                    Ok(None) => return (dfa::NO_MATCH, 0),
                    Ok(Some(found)) => end = found,
                    Err(_) => return PROBED,
                }
            } else {
                end = fdfa.quick_forward(fcache, hay, start, false, usize::MAX);
                if end == dfa::NO_MATCH {
                    return (dfa::NO_MATCH, 0);
                }
                if end == dfa::NO_ANSWER {
                    return UNKNOWN;
                }
            }
            let Some((rev, rdfa)) = self.reverse_pair() else {
                return UNKNOWN;
            };
            let rcache = rslot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
            let Ok(Some(found)) = rdfa.find_reverse(rev, rcache, hay, start, end) else {
                return if long { PROBED } else { UNKNOWN };
            };
            begin = found;
            if !long && begin == start {
                *start_misses = 0;
            }
        }
        // An empty match inside a character is not a match.
        if self.fwd.utf8 && begin == end && !exec::is_boundary(hay, end) {
            return if long { PROBED } else { UNKNOWN };
        }
        (begin, end)
    }

    /// `quick_span` for a pattern that ends with `$`: the reverse automaton from the end of the
    /// text says where the match begins, if there is one.
    fn quick_end_span(&self, hay: &[u8], start: usize) -> (usize, usize) {
        const UNKNOWN: (usize, usize) = (dfa::NO_ANSWER, 0);
        let (Some((rev, rdfa)), Ok(mut guard)) =
            (self.reverse_pair(), self.caches.try_borrow_mut())
        else {
            return UNKNOWN;
        };
        let Caches {
            rev: rslot,
            skip_dfa: 0,
            ..
        } = &mut *guard
        else {
            return UNKNOWN;
        };
        let rcache = rslot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
        match rdfa.find_reverse(rev, rcache, hay, start, hay.len()) {
            Ok(Some(begin)) => {
                if self.fwd.utf8 && begin == hay.len() && !exec::is_boundary(hay, begin) {
                    return (dfa::NO_MATCH, 0);
                }
                (begin, hay.len())
            }
            Ok(None) => (dfa::NO_MATCH, 0),
            Err(_) => UNKNOWN,
        }
    }

    /// The groups of a match whose span `quick_span` found.
    #[inline(never)]
    fn quick_groups(&self, hay: &[u8], begin: usize, end: usize) -> Option<Option<Captures>> {
        let mut guard = self.caches.try_borrow_mut().ok()?;
        let Caches { pike, bt, .. } = &mut *guard;
        self.finish(hay, begin, end, true, &mut Vec::new(), pike, bt)
    }

    /// A pattern with Python-only features: the step-budgeted backtracker.
    #[inline(never)]
    fn run_irregular(
        &self,
        nfa: &nfa::Nfa,
        hay: &[u8],
        start: usize,
        end: usize,
        anchored: bool,
        no_empty_at: Option<usize>,
    ) -> Result<Option<Captures>, Error> {
        let mut out: Vec<usize> = Vec::new();
        let budget = STEP_BUDGET + STEPS_PER_BYTE * (end - start) as u64;
        let mut bt = exec::Backtracker::new(nfa, hay, start, end, false, budget);
        bt.set_no_empty_at(no_empty_at);
        let found = if anchored {
            bt.anchored(start, &mut out)
        } else {
            bt.search(start, &mut out)
        };
        match found {
            Ok(true) => Ok(Some(Captures::from_slots(out))),
            Ok(false) => Ok(None),
            Err(_) => Err(Self::limit_error()),
        }
    }

    /// The searches that are not the lazy DFA's: kept out of `run` so that the common path has a
    /// small frame.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn run_slow(
        &self,
        nfa: &nfa::Nfa,
        hay: &[u8],
        start: usize,
        end: usize,
        anchored: bool,
        no_empty_at: Option<usize>,
        captures: bool,
        mut out: Vec<usize>,
    ) -> Result<Option<Captures>, Error> {
        let mut guard = self.caches.borrow_mut();
        let caches = &mut *guard;
        // A short text: the backtracker with its visited set is quicker than the Pike VM.
        if end - start <= SHORT_BACKTRACK && nfa.states.len() * (end - start + 1) <= BACKTRACK_BITS
        {
            let mut run =
                exec::Backtracker::with_scratch(&mut caches.bt, nfa, hay, start, end, u64::MAX);
            run.set_no_empty_at(no_empty_at);
            let into = if captures {
                &mut out
            } else {
                &mut caches.spare
            };
            run.set_prefilter(
                (self.accelerated && !anchored && std::ptr::eq(nfa, &self.fwd))
                    .then_some(&self.prefilter),
            );
            let found = if anchored {
                if nfa.utf8 && !exec::is_boundary(hay, start) {
                    Ok(false)
                } else {
                    run.anchored(start, into)
                }
            } else {
                run.search(start, into)
            };
            run.recycle(&mut caches.bt);
            if matches!(found, Ok(true)) {
                return Ok(Some(if captures {
                    Captures::from_slots(out)
                } else {
                    Captures::whole(caches.spare[0], caches.spare[1])
                }));
            }
            if matches!(found, Ok(false)) {
                return Ok(None);
            }
        }
        let pre = (self.accelerated && !anchored && std::ptr::eq(nfa, &self.fwd))
            .then_some(&self.prefilter);
        let pike = caches.pike.get_or_insert_with(|| exec::PikeCache::new(nfa));
        if !captures {
            // Only the span is wanted: the slots are kept between searches, and nothing is
            // allocated for a match.
            let found = exec::pike_search(
                nfa,
                pike,
                hay,
                start,
                end,
                anchored,
                false,
                no_empty_at,
                pre,
                &mut caches.spare,
            );
            return Ok(found.then(|| Captures::whole(caches.spare[0], caches.spare[1])));
        }
        let found = exec::pike_search(
            nfa,
            pike,
            hay,
            start,
            end,
            anchored,
            false,
            no_empty_at,
            pre,
            &mut out,
        );
        if !found {
            return Ok(None);
        }
        Ok(Some(Captures::from_slots(out)))
    }

    /// The lazy DFAs find the span; capture groups, when wanted, come from a second pass over just
    /// the matched part. `None` when the DFA could not decide (the caller runs the Pike VM).
    fn run_dfa(
        &self,
        hay: &[u8],
        start: usize,
        anchored: bool,
        captures: bool,
        probed: bool,
        out: &mut Vec<usize>,
    ) -> Option<Option<Captures>> {
        let fdfa = self.fwd_dfa.as_ref()?;
        let (rev, rdfa) = self.reverse_pair()?;
        let mut guard = self.caches.borrow_mut();
        let Caches {
            pike,
            fwd: fslot,
            rev: rslot,
            inner: islot,
            bt,
            skip_dfa,
            probe_fails,
            probe_skip,
            ..
        } = &mut *guard;
        if *skip_dfa > 0 {
            *skip_dfa -= 1;
            return None;
        }
        let fcache = fslot.get_or_insert_with(|| dfa::DfaCache::new(&self.fwd, fdfa));
        let mut from = start;
        if !anchored && !matches!(self.reverse, Reverse::None) {
            if let Some(found) = self.literal_search(hay, from, fcache, rslot, islot) {
                return match found {
                    None => Some(None),
                    Some((begin, end)) => self.finish(hay, begin, end, captures, out, pike, bt),
                };
            }
        }
        let (begin, end) = loop {
            if self.end_anchored && !anchored {
                let rcache = rslot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
                let begin = rdfa.find_reverse(rev, rcache, hay, from, hay.len()).ok()?;
                let Some(begin) = begin else {
                    return Some(None);
                };
                if self.fwd.utf8 && begin == hay.len() && !exec::is_boundary(hay, begin) {
                    return Some(None);
                }
                break (begin, hay.len());
            }
            if !self.prefilter.is_none() && !anchored {
                match self.prefilter.find(hay, from) {
                    Some(p) => from = p,
                    None => return Some(None),
                }
            }
            // A short text that holds a match at its very start is answered by one anchored
            // pass: the start is known, so the reverse scan is not needed.
            let quick = if anchored {
                None
            } else if hay.len() - from <= SHORT_TEXT {
                match fdfa.quick_forward(fcache, hay, from, true, usize::MAX) {
                    dfa::NO_MATCH => None,
                    dfa::NO_ANSWER => fdfa
                        .find_forward_stop(&self.fwd, fcache, hay, from, true, false, &mut 0, None)
                        .ok()
                        .flatten(),
                    end => Some(end),
                }
            } else if probed {
                None
            } else if *probe_skip > 0 {
                *probe_skip -= 1;
                None
            } else {
                // A longer text: the same pass over its next few bytes, taken only when the
                // search died inside them (so the answer cannot depend on what follows). A
                // pattern whose passes keep failing is left to the ordinary search for a while.
                let limit = from + SHORT_TEXT;
                let found = match fdfa.quick_forward(fcache, hay, from, true, limit) {
                    dfa::NO_MATCH | dfa::NO_LIMIT => None,
                    dfa::NO_ANSWER => {
                        let window = &hay[..limit];
                        let mut dead = window.len();
                        match fdfa.find_forward_stop(
                            &self.fwd, fcache, window, from, true, false, &mut dead, None,
                        ) {
                            Ok(Some(end)) if dead < window.len() => Some(end),
                            _ => None,
                        }
                    }
                    end => Some(end),
                };
                // Worth its cost while about one search in nine ends in one.
                if found.is_some() {
                    *probe_fails = (*probe_fails + 8).min(32);
                } else if *probe_fails <= 1 {
                    *probe_fails = 2;
                    *probe_skip = PROBE_SKIP;
                } else {
                    *probe_fails -= 1;
                }
                found
            };
            let pre = (self.accelerated && !anchored).then_some(&self.prefilter);
            let end = match quick {
                Some(end) => Some(end),
                None => match fdfa
                    .find_forward_stop(&self.fwd, fcache, hay, from, anchored, false, &mut 0, pre)
                {
                    Ok(end) => end,
                    Err(_) => {
                        // The states are too many for the text: the next searches go straight
                        // to the other engines, and the lazy DFA is tried again after those.
                        if std::mem::take(&mut fcache.thrashed) {
                            *skip_dfa = GIVE_UP_SKIP;
                        }
                        return None;
                    }
                },
            };
            let Some(end) = end else {
                return Some(None);
            };
            let begin = if anchored || quick.is_some() {
                from
            } else {
                let rcache = rslot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
                rdfa.find_reverse(rev, rcache, hay, from, end).ok()??
            };
            // An empty match inside a character is not a match: look again after it.
            if self.fwd.utf8 && begin == end && !exec::is_boundary(hay, end) {
                if anchored {
                    return Some(None);
                }
                from = end + 1;
                continue;
            }
            break (begin, end);
        };
        self.finish(hay, begin, end, captures, out, pike, bt)
    }

    /// The leftmost-first match found by a literal further in and a reverse scan from it.
    /// `None` when the strategy cannot decide (the ordinary search runs instead).
    fn literal_search(
        &self,
        hay: &[u8],
        from: usize,
        fcache: &mut dfa::DfaCache,
        rslot: &mut Option<dfa::DfaCache>,
        islot: &mut Option<dfa::DfaCache>,
    ) -> Option<Option<(usize, usize)>> {
        let fdfa = self.fwd_dfa.as_ref()?;
        match &self.reverse {
            Reverse::None => None,
            Reverse::Suffix(finder) => {
                let (rev, rdfa) = self.reverse_pair()?;
                let rcache = rslot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
                let len = finder.needle().len();
                let mut span = from;
                let mut min_start = 0;
                loop {
                    let Some(at) = finder.find_from(hay, span) else {
                        return Some(None);
                    };
                    let lit_end = at + len;
                    match rdfa.find_reverse_limited(rev, rcache, hay, from, lit_end, min_start) {
                        Err(_) => return None,
                        Ok(Some(begin)) => {
                            return match fdfa
                                .find_forward(&self.fwd, fcache, hay, begin, true, false)
                            {
                                Ok(Some(end)) => Some(Some((begin, end))),
                                _ => None,
                            };
                        }
                        Ok(None) => {
                            span = at + 1;
                            min_start = lit_end;
                        }
                    }
                }
            }
            Reverse::Inner(plan) => {
                let pre = &plan.pre;
                let (rev, rdfa) = plan
                    .built
                    .get_or_init(|| {
                        let rev = nfa::compile(
                            &plan.prefix,
                            1,
                            false,
                            true,
                            self.limit.saturating_mul(4),
                        )
                        .ok()?;
                        dfa::supported(&rev).then(|| {
                            let dfa = dfa::LazyDfa::new(&rev, true);
                            (rev, dfa)
                        })
                    })
                    .as_ref()
                    .map(|(a, b)| (a, b))?;
                let icache = islot.get_or_insert_with(|| dfa::DfaCache::new(rev, rdfa));
                let mut span = from;
                let mut min_match_start = 0;
                let mut min_pre_start = 0;
                let mut scanned = 0usize;
                loop {
                    let Some((at, lit_len)) = pre.find_literal(hay, span) else {
                        return Some(None);
                    };
                    // A literal inside what a failed forward scan read: scanning for it again
                    // costs what that scan did, so only while the total stays in proportion to
                    // the text passed.
                    if at < min_pre_start && scanned > 8 * (at - from + 1024) {
                        return None;
                    }
                    let lit_end = at + lit_len;
                    match rdfa.find_reverse_limited(rev, icache, hay, from, at, min_match_start) {
                        Err(_) => return None,
                        Ok(Some(begin)) => {
                            let mut dead = 0;
                            match fdfa.find_forward_stop(
                                &self.fwd, fcache, hay, begin, true, false, &mut dead, None,
                            ) {
                                Ok(Some(end)) => return Some(Some((begin, end))),
                                Ok(None) => {
                                    min_pre_start = dead;
                                    scanned += dead.saturating_sub(begin);
                                }
                                Err(_) => return None,
                            }
                        }
                        Ok(None) => {}
                    }
                    span = at + 1;
                    min_match_start = lit_end;
                }
            }
        }
    }

    /// The groups of a match whose span the automata found.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        hay: &[u8],
        begin: usize,
        end: usize,
        captures: bool,
        out: &mut Vec<usize>,
        pike: &mut Option<exec::PikeCache>,
        bt: &mut exec::BtScratch,
    ) -> Option<Option<Captures>> {
        if !captures {
            return Some(Some(Captures::whole(begin, end)));
        }
        let window = end - begin;
        if self.fwd.states.len() * (window + 1) <= BACKTRACK_BITS {
            let budget = u64::MAX;
            let mut run = exec::Backtracker::with_scratch(bt, &self.fwd, hay, begin, end, budget);
            let found = matches!(run.anchored(begin, out), Ok(true));
            run.recycle(bt);
            if found {
                return Some(Some(Captures::from_slots(std::mem::take(out))));
            }
        }
        let pike = pike.get_or_insert_with(|| exec::PikeCache::new(&self.fwd));
        if exec::pike_search(
            &self.fwd, pike, hay, begin, end, true, false, None, None, out,
        ) {
            return Some(Some(Captures::from_slots(std::mem::take(out))));
        }
        None
    }

    fn prefilter_at(&self, hay: &[u8], at: usize) -> Option<(usize, usize)> {
        self.prefilter.match_at(hay, at)
    }

    fn full_match(&self, hay: &[u8], start: usize) -> Result<Option<Captures>, Error> {
        let full = {
            let mut slot = self.full.borrow_mut();
            if slot.is_none() {
                let node =
                    parse::Node::Cat(vec![self.node.clone(), parse::Node::Look(parse::Look::End)]);
                let mut compiled =
                    nfa::compile(&node, self.groups, self.irregular, false, self.limit).map_err(
                        |_| Error {
                            kind: ErrorKind::Size,
                            message: format!(
                                "Compiled regex exceeds size limit of {} bytes.",
                                self.limit
                            ),
                            span: None,
                        },
                    )?;
                compiled.utf8 = self.fwd.utf8;
                *slot = Some(std::rc::Rc::new(compiled));
            }
            std::rc::Rc::clone(slot.as_ref().unwrap())
        };
        self.run(&full, hay, start, hay.len(), true, None, true)
    }
}

// ---- listing matches one after another ----

/// Whether every match must start at the start of the text.
fn starts_anchored(node: &parse::Node) -> bool {
    match node {
        parse::Node::Look(parse::Look::Start) => true,
        parse::Node::Cat(nodes) => nodes.first().is_some_and(starts_anchored),
        parse::Node::Alt(nodes) => nodes.iter().all(starts_anchored),
        parse::Node::Cap { node, .. } => starts_anchored(node),
        _ => false,
    }
}

/// Whether every match must end at the end of the text (the pattern ends with `$` in its
/// non-multiline form), so that a search can start from the end.
fn ends_with_end(node: &parse::Node) -> bool {
    match node {
        parse::Node::Look(parse::Look::End) => true,
        parse::Node::Cat(nodes) => nodes.last().is_some_and(ends_with_end),
        parse::Node::Alt(nodes) => nodes.iter().all(ends_with_end),
        parse::Node::Cap { node, .. } => ends_with_end(node),
        _ => false,
    }
}

/// The text with every character that has a meaning in a pattern escaped, so that the pattern
/// matches the text literally.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if parse::is_meta(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn next_boundary(hay: &[u8], at: usize, utf8: bool) -> usize {
    let mut next = at + 1;
    if utf8 {
        while next < hay.len() && hay[next] & 0xC0 == 0x80 {
            next += 1;
        }
    }
    next
}

/// The matches of a pattern in a text, one after another.
pub struct Matches<'r, 'h> {
    regex: &'r Regex,
    hay: &'h [u8],
    /// Where the search window ends (assertions still see all of `hay`).
    end: usize,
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
        self.iter_bytes(hay.as_bytes(), mode, true)
    }

    pub fn find_iter<'r, 'h>(&'r self, hay: &'h str, mode: Iteration) -> Matches<'r, 'h> {
        self.iter_bytes(hay.as_bytes(), mode, false)
    }

    /// `captures_iter` over bytes, which need not be UTF-8 (compile the pattern with
    /// `Flags::bytes` for it to match any byte, an empty match to fall anywhere).
    pub fn captures_iter_bytes<'r, 'h>(
        &'r self,
        hay: &'h [u8],
        mode: Iteration,
    ) -> Matches<'r, 'h> {
        self.iter_bytes(hay, mode, true)
    }

    pub fn find_iter_bytes<'r, 'h>(&'r self, hay: &'h [u8], mode: Iteration) -> Matches<'r, 'h> {
        self.iter_bytes(hay, mode, false)
    }

    fn iter_bytes<'r, 'h>(
        &'r self,
        hay: &'h [u8],
        mode: Iteration,
        captures: bool,
    ) -> Matches<'r, 'h> {
        Matches {
            regex: self,
            hay,
            end: hay.len(),
            pos: 0,
            last_end: None,
            must_advance: false,
            mode,
            done: false,
            captures,
        }
    }
}

impl Matches<'_, '_> {
    /// Starts the iteration at `at` instead of the beginning (the text before it stays visible to assertions).
    pub fn set_start(&mut self, at: usize) {
        self.pos = at;
    }

    /// Ends the search window at `end` (the text after it stays visible to assertions).
    pub fn set_end(&mut self, end: usize) {
        self.end = end.min(self.hay.len());
    }

    /// The next match, or an error if a backtracking search ran out of steps.
    pub fn next_match(&mut self) -> Result<Option<Captures>, Error> {
        if self.done || self.pos > self.end {
            return Ok(None);
        }
        match self.mode {
            Iteration::Rust => loop {
                let mut probed = None;
                let re = self.regex;
                let exact = re.exact_scan && (!self.captures || re.groups == 1);
                if self.end == self.hay.len()
                    && (exact || ((re.plain_dfa || re.end_dfa) && !self.captures))
                {
                    if self.end - self.pos < re.min_len {
                        self.done = true;
                        return Ok(None);
                    }
                    let found = if exact {
                        match re.prefilter.find_match(self.hay, self.pos) {
                            Some(span) => span,
                            None => (dfa::NO_MATCH, 0),
                        }
                    } else {
                        re.quick_span(self.hay, self.pos)
                    };
                    match found {
                        (dfa::NO_ANSWER, looked) => probed = Some(looked != 0),
                        (dfa::NO_MATCH, _) => {
                            self.done = true;
                            return Ok(None);
                        }
                        (start, end) => {
                            if start == end && Some(end) == self.last_end {
                                if self.pos >= self.end {
                                    self.done = true;
                                    return Ok(None);
                                }
                                self.pos = next_boundary(self.hay, self.pos, re.fwd.utf8);
                                continue;
                            }
                            self.pos = end;
                            self.last_end = Some(end);
                            return Ok(Some(Captures::whole(start, end)));
                        }
                    }
                }
                let found = match probed {
                    // The checks and the quick search are done.
                    Some(probed) => self.regex.run_general(
                        &self.regex.fwd,
                        self.hay,
                        self.pos,
                        self.end,
                        false,
                        None,
                        false,
                        probed,
                    )?,
                    None => self.regex.run(
                        &self.regex.fwd,
                        self.hay,
                        self.pos,
                        self.end,
                        false,
                        None,
                        self.captures,
                    )?,
                };
                let Some(m) = found else {
                    self.done = true;
                    return Ok(None);
                };
                let (start, end) = m.span();
                if start == end && Some(end) == self.last_end {
                    if self.pos >= self.end {
                        self.done = true;
                        return Ok(None);
                    }
                    self.pos = next_boundary(self.hay, self.pos, self.regex.fwd.utf8);
                    continue;
                }
                self.pos = end;
                self.last_end = Some(end);
                return Ok(Some(m));
            },
            Iteration::Python => {
                let no_empty = self.must_advance.then_some(self.pos);
                let Some(m) = self.regex.run(
                    &self.regex.fwd,
                    self.hay,
                    self.pos,
                    self.end,
                    false,
                    no_empty,
                    self.captures,
                )?
                else {
                    self.done = true;
                    return Ok(None);
                };
                let (start, end) = m.span();
                self.must_advance = start == end;
                self.pos = end;
                Ok(Some(m))
            }
        }
    }
}
