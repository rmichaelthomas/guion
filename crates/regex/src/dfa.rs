//! The lazy DFA: states are built from the NFA the first time a search reaches them and kept in a
//! cache of bounded size. It finds where a leftmost-first match ends (forward, unanchored) and,
//! run backwards on the reversed NFA, where it starts. It does not know capture groups; the engines
//! in `exec` take those from the matched window.
//!
//! A state is an ordered list of NFA states (priority order, which is what makes the match
//! leftmost-first) plus what the previous byte was (for `^`, `$` and `\b`). A match is noticed one
//! byte late: the state reached after a byte says that a match ended just before that byte, because
//! the assertions at that position can only be decided once the next byte is known.

use crate::literal::Prefilter;
use crate::nfa::{look_bit, Nfa, State, StateId};
use crate::parse::Look;

use crate::hash::FxMap;

/// Set on a transition entry that is not an ordinary state: unknown, dead, quit or match.
const TAG: u32 = 1 << 31;
/// Set (with `TAG`) on the id of a state that is a plain match state: not the start, not done, not
/// one of the fixed states. A search takes the match from the id alone, with no look at the key.
const MATCHED: u32 = 1 << 30;
/// What is left of an id once its flags are taken off.
const ID: u32 = !(TAG | MATCHED);
/// The transition not yet worked out (it has `TAG` and not `MATCHED`).
const UNKNOWN: u32 = TAG | (MATCHED - 1);
/// What `quick_anchored` answers when it cannot say.
pub const NO_ANSWER: usize = usize::MAX;
/// What it answers when no match starts at `start`.
pub const NO_MATCH: usize = usize::MAX - 1;
/// What it answers when the look stopped at its limit with the search still going.
pub const NO_LIMIT: usize = usize::MAX - 2;
const DEAD_INDEX: u32 = 0;
const QUIT_INDEX: u32 = 1;
const MATCH_DEAD_INDEX: u32 = 2;
const FIRST_STATE_INDEX: u32 = 3;

const CTX_START: u8 = 1;
const CTX_LF: u8 = 2;
const CTX_WORD: u8 = 4;
/// The previous byte was not ASCII: whether the character it ends is a word character is not
/// known to the state, and is read from the text where a Unicode word assertion needs it.
const CTX_HI: u8 = 8;
const CTXS: usize = 16;

/// The default memory budget of one cache.
pub const CACHE_CAPACITY: usize = 64 << 20;

/// Why a DFA search could not answer; the caller falls back to the Pike VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GaveUp;

/// Why a limited reverse scan stopped without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limited {
    GaveUp,
    /// The scan was still going below the point where a previous scan ended.
    Quadratic,
}

impl From<GaveUp> for Limited {
    fn from(_: GaveUp) -> Self {
        Limited::GaveUp
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether the pattern can be run by the DFA at all.
pub fn supported(nfa: &Nfa) -> bool {
    if nfa.empty_loop_look {
        return false;
    }
    let crlf = look_bit(Look::StartCRLF) | look_bit(Look::EndCRLF);
    nfa.looks & crlf == 0
}

pub struct LazyDfa {
    map: [u8; 256],
    reps: Vec<u8>,
    classes: usize,
    stride: usize,
    looks: u32,
    quit_non_ascii: bool,
    /// The Unicode word assertions of the pattern.
    uword: u32,
    /// Per NFA state: whether a Unicode word assertion can be reached from it over empty
    /// transitions (so that a state waiting on another assertion may be decided on one).
    reaches_uword: Vec<bool>,
    all_matches: bool,
    /// Whether the unanchored start state is a stop where a prefilter may skip ahead.
    accel: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    items: Box<[u32]>,
    ctx: u8,
    matched: bool,
    /// The first item is the match: nothing the next byte brings can change the answer, so a
    /// search that reaches this state stops there.
    done: bool,
    /// The unanchored start state (only when the DFA is accelerated).
    start: bool,
}

struct Scratch {
    seen: Vec<u32>,
    stamp: u32,
    stack: Vec<StateId>,
    resolved: Vec<u32>,
}

pub struct DfaCache {
    keys: Vec<Key>,
    index: FxMap<Key, u32>,
    trans: Vec<u32>,
    starts: [u32; 2 * CTXS],
    start_items: [Option<Box<[u32]>>; CTXS],
    /// Transitions that depend on the characters around a byte, by state, byte class and what
    /// the characters are.
    decoded: FxMap<u64, u32>,
    memory: usize,
    clears: usize,
    /// Set when a search gave up because the states are too many for the text (not when it
    /// met a byte it does not handle).
    pub thrashed: bool,
    states_at_clear: usize,
    last_clear_at: usize,
    scratch: Scratch,
}

impl DfaCache {
    pub fn new(nfa: &Nfa, dfa: &LazyDfa) -> Self {
        let mut cache = DfaCache {
            keys: Vec::new(),
            index: FxMap::default(),
            trans: Vec::new(),
            starts: [UNKNOWN; 2 * CTXS],
            start_items: Default::default(),
            decoded: FxMap::default(),
            memory: 0,
            clears: 0,
            thrashed: false,
            states_at_clear: 0,
            last_clear_at: 0,
            scratch: Scratch {
                seen: vec![0; nfa.states.len()],
                stamp: 0,
                stack: Vec::new(),
                resolved: Vec::new(),
            },
        };
        cache.reset(dfa);
        cache
    }

    fn reset(&mut self, dfa: &LazyDfa) {
        self.keys.clear();
        self.index.clear();
        self.trans.clear();
        self.starts = [UNKNOWN; 2 * CTXS];
        self.start_items = Default::default();
        self.decoded.clear();
        self.memory = 0;
        // Three fixed states: dead, quit, and dead-with-a-match (the answer to the end of input).
        for index in 0..FIRST_STATE_INDEX {
            self.keys.push(Key {
                items: Box::new([]),
                ctx: 0,
                matched: index == MATCH_DEAD_INDEX,
                done: false,
                start: false,
            });
            let base = self.trans.len();
            self.trans.resize(base + dfa.stride, UNKNOWN);
            let own = (index as usize * dfa.stride) as u32 | TAG;
            for slot in &mut self.trans[base..base + dfa.stride] {
                *slot = if index == QUIT_INDEX { own } else { DEAD_ID };
            }
        }
    }

    pub fn debug_stats(&self) -> (usize, usize, usize) {
        let items: usize = self.keys.iter().map(|k| k.items.len()).sum();
        (self.keys.len(), items, self.memory)
    }

    fn clear(&mut self, dfa: &LazyDfa, at: usize) {
        self.states_at_clear = self.keys.len();
        self.last_clear_at = at;
        self.clears += 1;
        self.reset(dfa);
    }
}

/// The id of the dead state (index 0), whose transitions all lead back to it.
const DEAD_ID: u32 = TAG;

impl LazyDfa {
    pub fn new(nfa: &Nfa, all_matches: bool) -> LazyDfa {
        // Bytes that no range or assertion tells apart share a class.
        let mut cut = [false; 257];
        cut[0] = true;
        cut[256] = true;
        for state in &nfa.states {
            if let State::Sparse(edges) = state {
                for &(lo, hi, _) in edges.iter() {
                    cut[lo as usize] = true;
                    cut[hi as usize + 1] = true;
                }
            }
        }
        let word_looks = look_bit(Look::WordAscii)
            | look_bit(Look::NotWordAscii)
            | look_bit(Look::WordStartAscii)
            | look_bit(Look::WordEndAscii)
            | look_bit(Look::WordStartHalfAscii)
            | look_bit(Look::WordEndHalfAscii);
        let unicode_word_looks = look_bit(Look::WordUnicode)
            | look_bit(Look::NotWordUnicode)
            | look_bit(Look::WordStartUnicode)
            | look_bit(Look::WordEndUnicode)
            | look_bit(Look::WordStartHalfUnicode)
            | look_bit(Look::WordEndHalfUnicode);
        let any_word = nfa.looks & (word_looks | unicode_word_looks) != 0;
        let line_looks = look_bit(Look::StartLF) | look_bit(Look::EndLF);
        if nfa.looks & line_looks != 0 {
            cut[b'\n' as usize] = true;
            cut[b'\n' as usize + 1] = true;
        }
        if any_word {
            for (lo, hi) in [(b'0', b'9'), (b'A', b'Z'), (b'_', b'_'), (b'a', b'z')] {
                cut[lo as usize] = true;
                cut[hi as usize + 1] = true;
            }
        }
        let quit_non_ascii = nfa.looks & unicode_word_looks != 0;
        if quit_non_ascii {
            cut[0x80] = true;
        }
        let mut map = [0u8; 256];
        let mut reps = Vec::new();
        let mut class = 0usize;
        for b in 0..256usize {
            if cut[b] && b != 0 {
                class += 1;
            }
            if cut[b] {
                reps.push(b as u8);
            }
            map[b] = class as u8;
        }
        let classes = class + 1;
        let mut reaches_uword = vec![false; nfa.states.len()];
        if quit_non_ascii {
            let mut changed = true;
            while changed {
                changed = false;
                for (id, state) in nfa.states.iter().enumerate() {
                    let reach = match state {
                        State::Look(look, next) => {
                            look_bit(*look) & unicode_word_looks != 0
                                || reaches_uword[*next as usize]
                        }
                        State::Split(a, b) => {
                            reaches_uword[*a as usize] || reaches_uword[*b as usize]
                        }
                        State::Union(alts) => alts.iter().any(|&a| reaches_uword[a as usize]),
                        State::Save(_, next) => reaches_uword[*next as usize],
                        _ => false,
                    };
                    if reach && !reaches_uword[id] {
                        reaches_uword[id] = true;
                        changed = true;
                    }
                }
            }
        }
        LazyDfa {
            map,
            reps,
            classes,
            stride: classes + 1,
            looks: nfa.looks,
            quit_non_ascii,
            uword: unicode_word_looks,
            reaches_uword,
            all_matches,
            accel: false,
        }
    }

    pub fn set_accel(&mut self) {
        self.accel = true;
    }

    fn has_looks(&self) -> bool {
        self.looks != 0
    }

    /// Which assertions hold between the previous byte (described by `ctx`) and the next one
    /// (`None` at the end of the input).
    fn look_have(&self, ctx: u8, next: Option<u8>) -> u32 {
        self.look_have_with(ctx, next, None)
    }

    /// Like `look_have`, with whether the character after the position is a word character given
    /// when the next byte alone does not say.
    fn look_have_with(&self, ctx: u8, next: Option<u8>, after: Option<bool>) -> u32 {
        let looks = self.looks;
        let mut have = 0;
        let start = ctx & CTX_START != 0;
        let lf = ctx & CTX_LF != 0;
        let before = ctx & CTX_WORD != 0;
        let after = after.unwrap_or_else(|| next.is_some_and(is_word_byte));
        let mut set = |look: Look, holds: bool| {
            if looks & look_bit(look) != 0 && holds {
                have |= look_bit(look);
            }
        };
        set(Look::Start, start);
        set(Look::End, next.is_none());
        set(Look::StartLF, start || lf);
        set(Look::EndLF, next.is_none() || next == Some(b'\n'));
        set(Look::WordAscii, before != after);
        set(Look::WordUnicode, before != after);
        set(Look::NotWordAscii, before == after);
        set(Look::NotWordUnicode, before == after);
        set(Look::WordStartAscii, !before && after);
        set(Look::WordStartUnicode, !before && after);
        set(Look::WordEndAscii, before && !after);
        set(Look::WordEndUnicode, before && !after);
        set(Look::WordStartHalfAscii, !before);
        set(Look::WordStartHalfUnicode, !before);
        set(Look::WordEndHalfAscii, !after);
        set(Look::WordEndHalfUnicode, !after);
        have
    }

    fn ctx_after(&self, byte: Option<u8>) -> u8 {
        if !self.has_looks() {
            return 0;
        }
        match byte {
            None => CTX_START,
            Some(b) => {
                let mut ctx = 0;
                if b == b'\n' {
                    ctx |= CTX_LF;
                }
                if is_word_byte(b) {
                    ctx |= CTX_WORD;
                }
                if b >= 0x80 && self.quit_non_ascii {
                    ctx |= CTX_HI;
                }
                ctx
            }
        }
    }

    /// Follows the empty transitions from `from` in priority order, appending the states that wait
    /// for a byte or are the match. Assertions are kept as pending items when `have` is `None` and
    /// decided by it otherwise.
    fn expand(
        &self,
        nfa: &Nfa,
        scratch: &mut Scratch,
        from: StateId,
        have: Option<u32>,
        out: &mut Vec<u32>,
    ) {
        scratch.stack.push(from);
        while let Some(id) = scratch.stack.pop() {
            if scratch.seen[id as usize] == scratch.stamp {
                continue;
            }
            scratch.seen[id as usize] = scratch.stamp;
            match &nfa.states[id as usize] {
                State::Sparse(_) | State::Match => out.push(id),
                State::Split(a, b) => {
                    scratch.stack.push(*b);
                    scratch.stack.push(*a);
                }
                State::Union(alts) => {
                    for alt in alts.iter().rev() {
                        scratch.stack.push(*alt);
                    }
                }
                State::Save(_, next) => scratch.stack.push(*next),
                State::Look(look, next) => match have {
                    None => out.push(id),
                    Some(have) => {
                        if have & look_bit(*look) != 0 {
                            scratch.stack.push(*next);
                        }
                    }
                },
                _ => {}
            }
        }
    }

    fn fresh_stamp(&self, scratch: &mut Scratch) {
        scratch.stamp = scratch.stamp.wrapping_add(1);
        if scratch.stamp == 0 {
            scratch.seen.iter_mut().for_each(|s| *s = 0);
            scratch.stamp = 1;
        }
    }

    fn intern(&self, cache: &mut DfaCache, key: Key, at: usize) -> Result<(u32, bool), GaveUp> {
        if let Some(&index) = cache.index.get(&key) {
            return Ok((self.id_of(cache, index), false));
        }
        let cost = self.stride * 4 + key.items.len() * 8 + 96;
        let mut cleared = false;
        if cache.memory + cost > CACHE_CAPACITY && cache.keys.len() > FIRST_STATE_INDEX as usize {
            // Too many states: start over, unless that keeps happening faster than the search
            // makes progress, in which case a slower engine is the better choice.
            let progress = at.saturating_sub(cache.last_clear_at);
            if cache.clears >= 3 && progress < 10 * cache.states_at_clear {
                cache.thrashed = true;
                return Err(GaveUp);
            }
            cache.clear(self, at);
            cleared = true;
        }
        let index = cache.keys.len() as u32;
        cache.memory += cost;
        let base = cache.trans.len();
        cache.trans.resize(base + self.stride, UNKNOWN);
        cache.index.insert(key.clone(), index);
        cache.keys.push(key);
        Ok((self.id_of(cache, index), cleared))
    }

    /// Whether the first of the items is the match, in a search for the leftmost-first match.
    fn is_done(&self, nfa: &Nfa, items: &[u32]) -> bool {
        !self.all_matches
            && items
                .first()
                .is_some_and(|&i| matches!(nfa.states[i as usize], State::Match))
    }

    fn id_of(&self, cache: &DfaCache, index: u32) -> u32 {
        let plain = (index as usize * self.stride) as u32;
        let key = &cache.keys[index as usize];
        if key.start || key.done {
            plain | TAG
        } else if key.matched {
            plain | TAG | MATCHED
        } else {
            plain
        }
    }

    #[inline(always)]
    fn start_state(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        anchored: bool,
        prev: Option<u8>,
        prev_word: bool,
        at: usize,
    ) -> Result<u32, GaveUp> {
        let mut ctx = self.ctx_after(prev);
        if ctx & CTX_HI != 0 {
            // The character before the start is read from the text.
            ctx = if prev_word { CTX_WORD } else { 0 };
        }
        let slot = usize::from(anchored) * CTXS + ctx as usize;
        if cache.starts[slot] != UNKNOWN {
            return Ok(cache.starts[slot]);
        }
        self.build_start_state(nfa, cache, anchored, ctx, slot, at)
    }

    #[inline(never)]
    fn build_start_state(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        anchored: bool,
        ctx: u8,
        slot: usize,
        at: usize,
    ) -> Result<u32, GaveUp> {
        let mut scratch = std::mem::replace(
            &mut cache.scratch,
            Scratch {
                seen: Vec::new(),
                stamp: 0,
                stack: Vec::new(),
                resolved: Vec::new(),
            },
        );
        self.fresh_stamp(&mut scratch);
        let mut items = Vec::new();
        let entry = if anchored {
            nfa.start
        } else {
            nfa.start_unanchored
        };
        self.expand(nfa, &mut scratch, entry, None, &mut items);
        cache.scratch = scratch;
        let items = items.into_boxed_slice();
        let is_start = self.accel && !anchored;
        if is_start {
            cache.start_items[ctx as usize] = Some(items.clone());
        }
        let done = self.is_done(nfa, &items);
        let key = Key {
            items,
            ctx,
            matched: false,
            done,
            start: is_start,
        };
        let (id, cleared) = self.intern(cache, key, at)?;
        let _ = cleared;
        cache.starts[slot] = id;
        Ok(id)
    }

    /// The state after `class` from state `from` (an id without tags), computed and stored.
    /// Returns the id and whether the cache was cleared on the way (then `from` is gone).
    fn determinize(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        from: u32,
        class: usize,
        at: usize,
    ) -> Result<(u32, bool), GaveUp> {
        self.determinize_with(nfa, cache, from, class, at, None)
    }

    /// The transition over a byte that a Unicode word assertion cannot be decided on from the byte
    /// alone: the characters on both sides are read from the text.
    #[allow(clippy::too_many_arguments)]
    fn decode_step(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        from: u32,
        hay: &[u8],
        boundary: usize,
        class: usize,
        at: usize,
        forward: bool,
    ) -> Result<u32, GaveUp> {
        let (before, after) = if forward {
            (
                crate::looks::word_before_unicode(hay, boundary),
                crate::looks::word_after_unicode(hay, boundary),
            )
        } else {
            (
                crate::looks::word_after_unicode(hay, boundary),
                crate::looks::word_before_unicode(hay, boundary),
            )
        };
        let variant = if nfa.utf8 && crate::looks::inside_char(hay, boundary) {
            4
        } else {
            u8::from(before) | u8::from(after) << 1
        };
        let key = (u64::from(from) << 32) | ((class as u64) << 3) | u64::from(variant);
        if let Some(&id) = cache.decoded.get(&key) {
            return Ok(id);
        }
        let (id, cleared) = self.determinize_with(nfa, cache, from, class, at, Some(variant))?;
        if !cleared {
            cache.decoded.insert(key, id);
        }
        Ok(id)
    }

    /// Whether a Unicode word assertion is waiting among the items.
    fn pending_unicode_word(&self, nfa: &Nfa, items: &[u32]) -> bool {
        items.iter().any(|&item| match &nfa.states[item as usize] {
            State::Look(..) => self.reaches_uword[item as usize],
            _ => false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn determinize_with(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        from: u32,
        class: usize,
        at: usize,
        decoded: Option<u8>,
    ) -> Result<(u32, bool), GaveUp> {
        let from_index = from as usize / self.stride;
        let (items, ctx) = {
            let key = &cache.keys[from_index];
            (key.items.clone(), key.ctx)
        };
        let next_byte = (class < self.classes).then(|| self.reps[class]);
        if self.quit_non_ascii
            && decoded.is_none()
            && (ctx & CTX_HI != 0 || next_byte.is_some_and(|b| b >= 0x80))
            && self.pending_unicode_word(nfa, &items)
        {
            // The characters on both sides are needed: the search reads them from the text.
            let id = (QUIT_INDEX as usize * self.stride) as u32 | TAG;
            return Ok((id, false));
        }
        let have = if !self.has_looks() {
            0
        } else if let Some(variant) = decoded {
            let plain = self.look_have(ctx & !CTX_HI, next_byte);
            if variant == 4 {
                plain & !self.uword
            } else {
                let ctx =
                    (ctx & !(CTX_WORD | CTX_HI)) | if variant & 1 != 0 { CTX_WORD } else { 0 };
                let over = self.look_have_with(ctx, next_byte, Some(variant & 2 != 0));
                (plain & !self.uword) | (over & self.uword)
            }
        } else {
            self.look_have(ctx, next_byte)
        };
        let mut scratch = std::mem::replace(
            &mut cache.scratch,
            Scratch {
                seen: Vec::new(),
                stamp: 0,
                stack: Vec::new(),
                resolved: Vec::new(),
            },
        );
        // 1. Decide the pending assertions: the states that really wait for a byte, in order,
        // cut after the first match when the leftmost-first one is wanted.
        self.fresh_stamp(&mut scratch);
        let mut resolved = std::mem::take(&mut scratch.resolved);
        resolved.clear();
        for &item in items.iter() {
            match &nfa.states[item as usize] {
                State::Look(look, next) => {
                    if have & look_bit(*look) != 0 {
                        self.expand(nfa, &mut scratch, *next, Some(have), &mut resolved);
                    }
                }
                _ => {
                    if scratch.seen[item as usize] != scratch.stamp {
                        scratch.seen[item as usize] = scratch.stamp;
                        resolved.push(item);
                    }
                }
            }
            if !self.all_matches
                && resolved
                    .last()
                    .is_some_and(|&last| matches!(nfa.states[last as usize], State::Match))
            {
                break;
            }
        }
        let mut matched = false;
        let mut limit = resolved.len();
        for (i, &id) in resolved.iter().enumerate() {
            if matches!(nfa.states[id as usize], State::Match) {
                matched = true;
                if !self.all_matches {
                    limit = i;
                    break;
                }
            }
        }
        // 2. Step over the byte.
        let mut next_items = Vec::new();
        if let Some(byte) = next_byte {
            self.fresh_stamp(&mut scratch);
            for &id in &resolved[..limit] {
                if let State::Sparse(edges) = &nfa.states[id as usize] {
                    let at = edges.partition_point(|&(_, hi, _)| hi < byte);
                    if let Some(&(lo, _, target)) = edges.get(at) {
                        if lo <= byte {
                            self.expand(nfa, &mut scratch, target, None, &mut next_items);
                        }
                    }
                }
            }
        }
        scratch.resolved = resolved;
        cache.scratch = scratch;
        if next_byte.is_none() {
            let index = if matched {
                MATCH_DEAD_INDEX
            } else {
                DEAD_INDEX
            };
            let id = (index as usize * self.stride) as u32 | TAG;
            return Ok((id, false));
        }
        if next_items.is_empty() && !matched {
            return Ok((DEAD_ID, false));
        }
        let ctx = self.ctx_after(next_byte);
        let start = self.accel
            && !matched
            && cache.start_items[ctx as usize].as_deref() == Some(&next_items[..]);
        let done = self.is_done(nfa, &next_items);
        let key = Key {
            items: next_items.into_boxed_slice(),
            ctx,
            matched,
            done,
            start,
        };
        self.intern(cache, key, at)
    }

    fn prev_byte(hay: &[u8], at: usize) -> Option<u8> {
        at.checked_sub(1).map(|i| hay[i])
    }

    /// The end of the leftmost-first match starting at or after `start`; with `anchored` it must
    /// start at `start`. `earliest` stops at the first position where some match is known to end.
    pub fn find_forward(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        hay: &[u8],
        start: usize,
        anchored: bool,
        earliest: bool,
    ) -> Result<Option<usize>, GaveUp> {
        self.find_forward_stop(nfa, cache, hay, start, anchored, earliest, &mut 0, None)
    }

    /// The end of the leftmost-first match that starts exactly at `start` (or, unless `anchored`,
    /// at or after it), when one is found over
    /// states and transitions that are already built; `NO_MATCH` when none starts there; `NO_ANSWER`
    /// for anything else (a missing transition, a byte the DFA does not handle), which the general
    /// search then decides. A cheap first try for a short text. With a `limit` short of the text's
    /// end, only an answer settled before it counts.
    #[inline]
    pub fn quick_forward(
        &self,
        cache: &DfaCache,
        hay: &[u8],
        start: usize,
        anchored: bool,
        limit: usize,
    ) -> usize {
        let stop = hay.len().min(limit);
        let mut ctx = self.ctx_after(Self::prev_byte(hay, start));
        if ctx & CTX_HI != 0 {
            ctx = if crate::looks::word_before_unicode(hay, start) {
                CTX_WORD
            } else {
                0
            };
        }
        let mut sid = cache.starts[usize::from(anchored) * CTXS + ctx as usize];
        if sid == UNKNOWN {
            return NO_ANSWER;
        }
        sid &= ID;
        let trans = &cache.trans[..];
        let mut last = NO_MATCH;
        let mut at = start;
        while at < stop {
            let n = trans[sid as usize + self.map[hay[at] as usize] as usize];
            at += 1;
            if n & TAG == 0 {
                sid = n;
                continue;
            }
            if n & MATCHED != 0 {
                last = at - 1;
                sid = n & ID;
                continue;
            }
            if n == UNKNOWN {
                return NO_ANSWER;
            }
            let index = (n & ID) as usize / self.stride;
            match index as u32 {
                DEAD_INDEX => return last,
                QUIT_INDEX => return NO_ANSWER,
                _ if cache.keys[index].done => return at,
                _ if cache.keys[index].start => sid = n & ID,
                _ => {
                    last = at - 1;
                    sid = n & ID;
                }
            }
        }
        if stop < hay.len() {
            // Not dead yet where the look ends: what follows could still change the answer.
            return NO_LIMIT;
        }
        let n = trans[sid as usize + self.classes];
        if n == UNKNOWN {
            return NO_ANSWER;
        }
        let index = (n & ID) as usize / self.stride;
        if index as u32 == QUIT_INDEX {
            return NO_ANSWER;
        }
        if index as u32 == MATCH_DEAD_INDEX {
            last = hay.len();
        }
        last
    }

    /// Like `find_forward`, and when no match is found `dead_at` is where the search stopped.
    #[allow(clippy::too_many_arguments)]
    pub fn find_forward_stop(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        hay: &[u8],
        start: usize,
        anchored: bool,
        earliest: bool,
        dead_at: &mut usize,
        pre: Option<&Prefilter>,
    ) -> Result<Option<usize>, GaveUp> {
        let len = hay.len();
        *dead_at = len;
        let mut sid = self.start_state(
            nfa,
            cache,
            anchored,
            Self::prev_byte(hay, start),
            self.quit_non_ascii && crate::looks::word_before_unicode(hay, start),
            start,
        )?;
        let mut last = None;
        let mut at = start;
        if sid & TAG != 0 {
            // A match state as the start (the previous byte decided): handled like any other below.
            sid &= ID;
        }
        let first = sid;
        while at < len {
            // Away from the start state, four bytes at a time: the transitions are read in a chain
            // and only checked for a tag as they come, which keeps the loop's own bookkeeping off
            // the critical path.
            {
                let trans = &cache.trans[..];
                let map = &self.map;
                while at + 4 <= len {
                    let n0 = trans[sid as usize + map[hay[at] as usize] as usize];
                    if n0 & TAG != 0 {
                        break;
                    }
                    let n1 = trans[n0 as usize + map[hay[at + 1] as usize] as usize];
                    if n1 & TAG != 0 {
                        sid = n0;
                        at += 1;
                        break;
                    }
                    let n2 = trans[n1 as usize + map[hay[at + 2] as usize] as usize];
                    if n2 & TAG != 0 {
                        sid = n1;
                        at += 2;
                        break;
                    }
                    let n3 = trans[n2 as usize + map[hay[at + 3] as usize] as usize];
                    if n3 & TAG != 0 {
                        sid = n2;
                        at += 3;
                        break;
                    }
                    sid = n3;
                    at += 4;
                    if (n0 ^ first) | (n1 ^ first) | (n2 ^ first) | (n3 ^ first) == 0 {
                        // Two in a row stayed in the start state: a run, taken wide below.
                        break;
                    }
                }
                if at >= len {
                    break;
                }
            }
            let n = cache.trans[sid as usize + self.map[hay[at] as usize] as usize];
            at += 1;
            if n & TAG == 0 {
                if n == sid && sid == first {
                    // The start state going back to itself: the bytes that keep it there are read
                    // without waiting on the previous result, which is much faster.
                    let row = &cache.trans[sid as usize..sid as usize + self.stride];
                    let map = &self.map;
                    // A few bytes one at a time first: most runs are short.
                    let warm = (at + 4).min(len);
                    while at < warm && row[map[hay[at] as usize] as usize] == sid {
                        at += 1;
                    }
                    if at < warm {
                        continue;
                    }
                    while at + 16 <= len {
                        let chunk = &hay[at..at + 16];
                        let mut all = true;
                        for &b in chunk {
                            all &= row[map[b as usize] as usize] == sid;
                        }
                        if !all {
                            break;
                        }
                        at += 16;
                    }
                    while at < len && row[map[hay[at] as usize] as usize] == sid {
                        at += 1;
                    }
                    continue;
                }
                sid = n;
                continue;
            }
            if n & MATCHED != 0 {
                // A plain match state: the match ended just before this byte.
                last = Some(at - 1);
                if earliest {
                    return Ok(last);
                }
                sid = n & ID;
                continue;
            }
            let mut n = n;
            if n == UNKNOWN {
                let class = self.map[hay[at - 1] as usize] as usize;
                let (id, cleared) = self.determinize(nfa, cache, sid, class, at)?;
                if !cleared {
                    cache.trans[sid as usize + class] = id;
                }
                n = id;
                if n & TAG == 0 {
                    sid = n;
                    continue;
                }
            }
            if (n & ID) as usize / self.stride == QUIT_INDEX as usize {
                let class = self.map[hay[at - 1] as usize] as usize;
                n = self.decode_step(nfa, cache, sid, hay, at - 1, class, at, true)?;
                if n & TAG == 0 {
                    sid = n;
                    continue;
                }
            }
            let index = (n & ID) as usize / self.stride;
            match index as u32 {
                DEAD_INDEX => {
                    *dead_at = at;
                    return Ok(last);
                }
                QUIT_INDEX => return Err(GaveUp),
                _ if cache.keys[index].done => {
                    *dead_at = at;
                    return Ok(Some(at));
                }
                _ if cache.keys[index].start => {
                    // Back at the start: no match is in progress, so the text up to the next
                    // place a match could begin is skipped.
                    sid = n & ID;
                    if let Some(pre) = pre {
                        match pre.find(hay, at) {
                            None => {
                                *dead_at = len;
                                return Ok(last);
                            }
                            Some(p) if p > at => {
                                at = p;
                                sid = self.start_state(
                                    nfa,
                                    cache,
                                    false,
                                    Self::prev_byte(hay, at),
                                    self.quit_non_ascii
                                        && crate::looks::word_before_unicode(hay, at),
                                    at,
                                )? & ID;
                            }
                            Some(_) => {}
                        }
                    }
                }
                _ => {
                    last = Some(at - 1);
                    if earliest {
                        return Ok(last);
                    }
                    sid = n & ID;
                }
            }
        }
        // The end of the input.
        let class = self.classes;
        let mut n = cache.trans[sid as usize + class];
        if n == UNKNOWN {
            let (id, cleared) = self.determinize(nfa, cache, sid, class, at)?;
            if !cleared {
                cache.trans[sid as usize + class] = id;
            }
            n = id;
        }
        if (n & ID) as usize / self.stride == QUIT_INDEX as usize {
            n = self.decode_step(nfa, cache, sid, hay, len, class, len, true)?;
        }
        if (n & ID) as usize / self.stride == MATCH_DEAD_INDEX as usize {
            last = Some(len);
        }
        Ok(last)
    }

    /// Run on the reversed NFA: the smallest position at or after `lo` where a match that ends at
    /// `hi` can start.
    pub fn find_reverse(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        hay: &[u8],
        lo: usize,
        hi: usize,
    ) -> Result<Option<usize>, GaveUp> {
        self.find_reverse_limited(nfa, cache, hay, lo, hi, 0)
            .map_err(|_| GaveUp)
    }

    /// Like `find_reverse`, but a scan that is still alive below `min_start` is `Quadratic`: the
    /// caller then gives up on the literal strategy rather than rescan text it has seen.
    pub fn find_reverse_limited(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        hay: &[u8],
        lo: usize,
        hi: usize,
        min_start: usize,
    ) -> Result<Option<usize>, Limited> {
        let prev = if hi < hay.len() { Some(hay[hi]) } else { None };
        let prev_word = self.quit_non_ascii && crate::looks::word_after_unicode(hay, hi);
        let mut sid = self.start_state(nfa, cache, true, prev, prev_word, hi)?;
        sid &= ID;
        let mut last = None;
        let mut at = hi;
        while at > lo {
            at -= 1;
            let over = at < min_start && at + 1 != hi;
            let class = self.map[hay[at] as usize] as usize;
            let mut n = cache.trans[sid as usize + class];
            if n & TAG == 0 {
                if over {
                    return Err(Limited::Quadratic);
                }
                sid = n;
                continue;
            }
            if n & MATCHED != 0 {
                if over {
                    return Err(Limited::Quadratic);
                }
                // A match ended (in scan order) just before this byte.
                last = Some(at + 1);
                sid = n & ID;
                continue;
            }
            if n == UNKNOWN {
                let (id, cleared) = self.determinize(nfa, cache, sid, class, hi - at)?;
                if !cleared {
                    cache.trans[sid as usize + class] = id;
                }
                n = id;
                if n & TAG == 0 {
                    if over {
                        return Err(Limited::Quadratic);
                    }
                    sid = n;
                    continue;
                }
            }
            if (n & ID) as usize / self.stride == QUIT_INDEX as usize {
                n = self.decode_step(nfa, cache, sid, hay, at + 1, class, hi - at, false)?;
                if n & TAG == 0 {
                    if over {
                        return Err(Limited::Quadratic);
                    }
                    sid = n;
                    continue;
                }
            }
            match ((n & ID) as usize / self.stride) as u32 {
                DEAD_INDEX => return Ok(last),
                QUIT_INDEX => return Err(Limited::GaveUp),
                _ => {
                    if over {
                        return Err(Limited::Quadratic);
                    }
                    // A match ended (in scan order) just before this byte.
                    last = Some(at + 1);
                    sid = n & ID;
                }
            }
        }
        // Whether a match starts exactly at `lo`: look at the byte before it, or the edge.
        let class = if lo > 0 {
            self.map[hay[lo - 1] as usize] as usize
        } else {
            self.classes
        };
        let mut n = cache.trans[sid as usize + class];
        if n == UNKNOWN {
            let (id, cleared) = self.determinize(nfa, cache, sid, class, hi - lo)?;
            if !cleared {
                cache.trans[sid as usize + class] = id;
            }
            n = id;
        }
        if (n & ID) as usize / self.stride == QUIT_INDEX as usize {
            n = self.decode_step(nfa, cache, sid, hay, lo, class, hi - lo, false)?;
        }
        let index = ((n & ID) as usize / self.stride) as u32;
        if index == QUIT_INDEX {
            return Err(Limited::GaveUp);
        }
        let matched = index == MATCH_DEAD_INDEX || cache.keys[index as usize].matched;
        if matched {
            last = Some(lo);
        }
        Ok(last)
    }
}
