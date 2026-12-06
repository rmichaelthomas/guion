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
const UNKNOWN: u32 = u32::MAX;
const DEAD_INDEX: u32 = 0;
const QUIT_INDEX: u32 = 1;
const MATCH_DEAD_INDEX: u32 = 2;
const FIRST_STATE_INDEX: u32 = 3;

const CTX_START: u8 = 1;
const CTX_LF: u8 = 2;
const CTX_WORD: u8 = 4;
const CTXS: usize = 8;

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
    all_matches: bool,
    /// Whether the unanchored start state is a stop where a prefilter may skip ahead.
    accel: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    items: Box<[u32]>,
    ctx: u8,
    matched: bool,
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
        self.memory = 0;
        // Three fixed states: dead, quit, and dead-with-a-match (the answer to the end of input).
        for index in 0..FIRST_STATE_INDEX {
            self.keys.push(Key {
                items: Box::new([]),
                ctx: 0,
                matched: index == MATCH_DEAD_INDEX,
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
    /// Whether a non-ASCII byte makes a search give up (a Unicode word boundary is in the
    /// pattern).
    pub fn quits_on_non_ascii(&self) -> bool {
        self.quit_non_ascii
    }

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
        LazyDfa {
            map,
            reps,
            classes,
            stride: classes + 1,
            looks: nfa.looks,
            quit_non_ascii,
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
        let looks = self.looks;
        let mut have = 0;
        let start = ctx & CTX_START != 0;
        let lf = ctx & CTX_LF != 0;
        let before = ctx & CTX_WORD != 0;
        let after = next.is_some_and(is_word_byte);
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

    fn id_of(&self, cache: &DfaCache, index: u32) -> u32 {
        let plain = (index as usize * self.stride) as u32;
        let key = &cache.keys[index as usize];
        if key.matched || key.start {
            plain | TAG
        } else {
            plain
        }
    }

    fn start_state(
        &self,
        nfa: &Nfa,
        cache: &mut DfaCache,
        anchored: bool,
        prev: Option<u8>,
        at: usize,
    ) -> Result<u32, GaveUp> {
        let ctx = self.ctx_after(prev);
        let slot = usize::from(anchored) * CTXS + ctx as usize;
        if cache.starts[slot] != UNKNOWN {
            return Ok(cache.starts[slot]);
        }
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
        let key = Key {
            items,
            ctx,
            matched: false,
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
        let from_index = from as usize / self.stride;
        let (items, ctx) = {
            let key = &cache.keys[from_index];
            (key.items.clone(), key.ctx)
        };
        let next_byte = (class < self.classes).then(|| self.reps[class]);
        if self.quit_non_ascii && next_byte.is_some_and(|b| b >= 0x80) {
            let id = (QUIT_INDEX as usize * self.stride) as u32 | TAG;
            return Ok((id, false));
        }
        let have = if self.has_looks() {
            self.look_have(ctx, next_byte)
        } else {
            0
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
        let key = Key {
            items: next_items.into_boxed_slice(),
            ctx,
            matched,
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
        if self.quit_non_ascii && Self::prev_byte(hay, start).is_some_and(|b| b >= 0x80) {
            return Err(GaveUp);
        }
        let mut sid = self.start_state(nfa, cache, anchored, Self::prev_byte(hay, start), start)?;
        let mut last = None;
        let mut at = start;
        if sid & TAG != 0 {
            // A match state as the start (the previous byte decided): handled like any other below.
            sid &= !TAG;
        }
        let first = sid;
        while at < len {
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
            let index = (n & !TAG) as usize / self.stride;
            match index as u32 {
                DEAD_INDEX => {
                    *dead_at = at;
                    return Ok(last);
                }
                QUIT_INDEX => return Err(GaveUp),
                _ if cache.keys[index].start => {
                    // Back at the start: no match is in progress, so the text up to the next
                    // place a match could begin is skipped.
                    sid = n & !TAG;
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
                                    at,
                                )? & !TAG;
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
                    sid = n & !TAG;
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
        if (n & !TAG) as usize / self.stride == MATCH_DEAD_INDEX as usize {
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
        if self.quit_non_ascii && prev.is_some_and(|b| b >= 0x80) {
            return Err(Limited::GaveUp);
        }
        let mut sid = self.start_state(nfa, cache, true, prev, hi)?;
        sid &= !TAG;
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
            match ((n & !TAG) as usize / self.stride) as u32 {
                DEAD_INDEX => return Ok(last),
                QUIT_INDEX => return Err(Limited::GaveUp),
                _ => {
                    if over {
                        return Err(Limited::Quadratic);
                    }
                    // A match ended (in scan order) just before this byte.
                    last = Some(at + 1);
                    sid = n & !TAG;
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
        let index = ((n & !TAG) as usize / self.stride) as u32;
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
