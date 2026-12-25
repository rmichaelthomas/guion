//! Collation: the Unicode Collation Algorithm over the CLDR root order, with every CLDR tailoring.
//!
//! A [`Collator`] is made for a locale tag (`"sv"`, `"de-u-co-phonebk"`, `"en-u-kn-true-kf-upper"`) and
//! turns text into collation elements (a primary, secondary and tertiary weight each), then into a sort key
//! whose byte order is the collation order. The root order comes from CLDR's `FractionalUCA.txt` (the
//! weights are wide enough to insert new ones between any two), the tailorings from the CLDR rule text,
//! which is parsed and applied when a locale is first used.

use crate::blob::Blob;
use crate::normalize::{
    combining_class_of, decompose_char, is_nfd_starter, is_normalized, normalize, Form,
};
use crate::tables::*;
use crate::trie::Trie;
use guion_sort::ColdSort as _;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

/// A small, fast hasher for the lookups made once per character while building a sort key (the data is
/// our own, so no defence against collision attacks is needed).
#[derive(Default, Clone, Copy)]
struct Fx(u64);

const FX_SEED: u64 = 0x517c_c1b7_2722_0a95;

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(byte)).wrapping_mul(FX_SEED);
        }
    }
    fn write_u32(&mut self, value: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(value)).wrapping_mul(FX_SEED);
    }
    fn write_usize(&mut self, value: usize) {
        self.0 = (self.0.rotate_left(5) ^ value as u64).wrapping_mul(FX_SEED);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;
type FxSet<K> = HashSet<K, BuildHasherDefault<Fx>>;

/// A collation element. Weights are left aligned, with room below the root weights for tailoring: the
/// primary's top byte is the script group's reordered position, then the 32-bit fractional weight, then 24
/// bits of room.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Ce {
    pub p: u64,
    pub s: u32,
    pub t: u32,
}

const COMMON_S: u32 = 0x0500_0000;
const COMMON_T: u32 = 0x0500_0000;

fn han_primary(cp: u32) -> Option<u64> {
    let at = COLL_HAN_RUNS.partition_point(|run| run.0 <= cp);
    let (low, high, position) = *COLL_HAN_RUNS.get(at.checked_sub(1)?)?;
    (cp <= high).then(|| u64::from(0x8200_0000 + (position + (cp - low) + 1) * 0x100) << 24)
}

/// One contraction in the root data: the prefix it needs, where its elements are, and how many.
type RootContraction = (&'static [u32], u32, u8);

/// Tailored contractions: for one main string, each (prefix, elements).
type TailoredContractions = FxMap<Vec<u32>, Vec<(Vec<u32>, Vec<Ce>)>>;

/// A root collation order: the CLDR root, or the DUCET (the UCA's own table, `und-u-co-ducet`).
struct Root {
    single: Trie,
    ces: &'static Blob,
    /// Whether this is the DUCET (its implicit weights follow UCA section 10.1.3).
    ducet: bool,
    /// main string -> (prefix, offset, count)
    contractions: FxMap<&'static [u32], Vec<RootContraction>>,
    max_len: FxMap<u32, usize>,
    prefixes: FxSet<&'static [u32]>,
    /// Characters that start a contraction or a context rule.
    complex: FxSet<u32>,
    /// Characters that continue a contraction (at its second place or later).
    nonfirst: FxSet<u32>,
    primaries: Vec<u64>,
    secondaries: Vec<u32>,
    tertiaries: Vec<u32>,
}

impl Root {
    fn build(
        single: Trie,
        ces: &'static Blob,
        table: &'static [(&'static [u32], &'static [u32], u32, u8)],
        ducet: bool,
    ) -> Root {
        let mut contractions: FxMap<&'static [u32], Vec<RootContraction>> = FxMap::default();
        let mut max_len: FxMap<u32, usize> = FxMap::default();
        let mut prefixes: FxSet<&'static [u32]> = FxSet::default();
        let mut complex: FxSet<u32> = FxSet::default();
        let mut nonfirst: FxSet<u32> = FxSet::default();
        for &(prefix, main, offset, count) in table.iter() {
            complex.insert(main[0]);
            nonfirst.extend(main[1..].iter().copied());
            contractions
                .entry(main)
                .or_default()
                .push((prefix, offset, count));
            let longest = max_len.entry(main[0]).or_insert(0);
            *longest = (*longest).max(main.len());
            for end in 1..main.len() {
                prefixes.insert(&main[..end]);
            }
        }
        let mut root = Root {
            single,
            ces,
            ducet,
            contractions,
            max_len,
            prefixes,
            complex,
            nonfirst,
            primaries: Vec::new(),
            secondaries: Vec::new(),
            tertiaries: Vec::new(),
        };
        // The distinct weights, which tailoring places new weights among (the CLDR root only).
        if !ducet {
            let mut primaries = BTreeSet::new();
            let mut secondaries = BTreeSet::new();
            let mut tertiaries = BTreeSet::new();
            for entry in 0..ces.get().len() / 8 {
                let ce = root.ce(entry);
                primaries.insert(ce.p);
                secondaries.insert(ce.s);
                tertiaries.insert(ce.t);
            }
            root.primaries = primaries.into_iter().collect();
            root.secondaries = secondaries.into_iter().collect();
            root.tertiaries = tertiaries.into_iter().collect();
        }
        root
    }

    fn ce(&self, entry: usize) -> Ce {
        let at = entry * 8;
        let b = &self.ces.get()[at..at + 8];
        let p = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let s = u16::from_le_bytes([b[4], b[5]]);
        let t = u16::from_le_bytes([b[6], b[7]]);
        Ce {
            p: u64::from(p) << 24,
            s: u32::from(s) << 16,
            t: u32::from(t) << 16,
        }
    }

    fn ces_at(&self, offset: usize, count: usize) -> Vec<Ce> {
        (offset..offset + count)
            .map(|entry| self.ce(entry))
            .filter(|ce| ce.p != 0 || ce.s != 0 || ce.t != 0)
            .collect()
    }

    fn single_ces(&self, cp: u32) -> Option<Vec<Ce>> {
        let value = self.single.get64(cp);
        if value >> 32 & 1 == 0 {
            return None;
        }
        Some(self.ces_at((value & 0xff_ffff) as usize, (value >> 24 & 0xff) as usize))
    }

    /// Appends the elements of a character the table does not list.
    fn implicit_into(&self, cp: u32, out: &mut Vec<Ce>) {
        if !self.ducet {
            let p = match han_primary(cp) {
                Some(p) => p,
                None => u64::from(0xE400_0000u32 | cp) << 24,
            };
            out.push(Ce {
                p,
                s: COMMON_S,
                t: COMMON_T,
            });
            return;
        }
        // UCA 10.1.3: a pair of elements, [AAAA.0020.0002][BBBB.0000.0000].
        let ranged = DUCET_IMPLICIT
            .iter()
            .find(|(low, high, _)| (*low..=*high).contains(&cp));
        let (first, second) = match ranged {
            Some(&(low, _, base)) => {
                // Ranges sharing a base continue one numbering, from the first of them.
                let first = DUCET_IMPLICIT
                    .iter()
                    .filter(|range| range.2 == base)
                    .map(|range| range.0)
                    .min()
                    .unwrap_or(low);
                (base, (cp - first) | 0x8000)
            }
            None => {
                let core = unified(cp)
                    && ((0x4E00..=0x9FFF).contains(&cp) || (0xF900..=0xFAFF).contains(&cp));
                let base = if core {
                    0xFB40
                } else if unified(cp) {
                    0xFB80
                } else {
                    0xFBC0
                };
                (base + (cp >> 15), (cp & 0x7FFF) | 0x8000)
            }
        };
        out.push(Ce {
            p: u64::from(0x0300_0000 + first) << 24,
            s: 0x0020 << 16,
            t: 0x0002 << 16,
        });
        out.push(Ce {
            p: u64::from(0x0300_0000 + second) << 24,
            s: 0,
            t: 0,
        });
    }
}

fn unified(cp: u32) -> bool {
    char::from_u32(cp).is_some_and(|c| crate::props::has_binary(c, BIN_UNIFIED_IDEOGRAPH))
}

fn root() -> &'static Root {
    static ROOT: OnceLock<Root> = OnceLock::new();
    ROOT.get_or_init(|| {
        Root::build(
            Trie::new(&COLL_SINGLE),
            &COLL_CES,
            &COLL_CONTRACTIONS,
            false,
        )
    })
}

fn ducet() -> &'static Root {
    static ROOT: OnceLock<Root> = OnceLock::new();
    ROOT.get_or_init(|| {
        Root::build(
            Trie::new(&DUCET_SINGLE),
            &DUCET_CES,
            &DUCET_CONTRACTIONS,
            true,
        )
    })
}

// ---- script groups and reordering -----------------------------------------------------------------------

struct Groups {
    /// (first 32-bit primary, group code)
    starts: Vec<(u32, String)>,
}

fn group_code(marker: u32) -> String {
    match marker {
        0xA0 => "space".to_owned(),
        0x201C => "punct".to_owned(),
        0x263A => "symbol".to_owned(),
        0x20AC => "currency".to_owned(),
        0x34 => "digit".to_owned(),
        other => char::from_u32(other)
            .map(|c| crate::props::script_code(c).to_owned())
            .unwrap_or_default(),
    }
}

fn groups() -> &'static Groups {
    static GROUPS: OnceLock<Groups> = OnceLock::new();
    GROUPS.get_or_init(|| {
        let mut starts: Vec<(u32, String)> = COLL_GROUP_STARTS
            .iter()
            .map(|&(p, marker)| (p, group_code(marker)))
            .collect();
        starts.push((0x81A5_3401, "Hani".to_owned()));
        starts.push((0xE400_0000, "Zzzz".to_owned()));
        starts.push((0xEF00_0000, "trailing".to_owned()));
        starts.cold_sort();
        Groups { starts }
    })
}

impl Groups {
    fn index_of(&self, p32: u32) -> usize {
        match self.starts.binary_search_by(|(start, _)| start.cmp(&p32)) {
            Ok(at) => at,
            Err(0) => 0,
            Err(at) => at - 1,
        }
    }

    fn find(&self, code: &str) -> Option<usize> {
        self.starts
            .iter()
            .position(|(_, name)| name.eq_ignore_ascii_case(code))
    }
}

/// New order of the script groups: `ranks[group]` is the group's position.
fn reorder_ranks(codes: &[String]) -> Vec<u8> {
    let g = groups();
    let count = g.starts.len();
    let specials = ["space", "punct", "symbol", "currency", "digit"];
    let mut listed: Vec<usize> = Vec::new();
    let mut others_at: Option<usize> = None;
    for code in codes {
        if code.eq_ignore_ascii_case("others") || code.eq_ignore_ascii_case("Zzzz") {
            others_at = Some(listed.len());
            continue;
        }
        let name = if code.eq_ignore_ascii_case("Zyyy") || code.eq_ignore_ascii_case("common") {
            continue;
        } else {
            code.as_str()
        };
        if let Some(index) = g.find(name) {
            if !listed.contains(&index) {
                listed.push(index);
            }
        } else if let Some(&start) = special_index(name) {
            let _ = start;
        }
    }
    let first_group = 0usize;
    let trailing = count - 1;
    let mut order: Vec<usize> = Vec::with_capacity(count);
    // The special groups not listed stay first.
    for special in specials {
        if let Some(index) = g.find(special) {
            if !listed.contains(&index) {
                order.push(index);
            }
        }
    }
    let rest: Vec<usize> = (first_group..trailing)
        .filter(|index| !listed.contains(index) && !order.contains(index))
        .collect();
    match others_at {
        Some(at) => {
            order.extend(&listed[..at]);
            order.extend(&rest);
            order.extend(&listed[at..]);
        }
        None => {
            order.extend(&listed);
            order.extend(&rest);
        }
    }
    order.push(trailing);
    let mut ranks = vec![0u8; count];
    for (position, group) in order.iter().enumerate() {
        ranks[*group] = position.min(250) as u8 + 2;
    }
    ranks
}

fn special_index(_name: &str) -> Option<&'static usize> {
    None
}

// ---- tailoring -----------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Settings {
    strength: u8,
    shifted: bool,
    case_first: i8,
    case_level: bool,
    numeric: bool,
    backwards: bool,
    max_variable: u8,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            strength: 3,
            shifted: false,
            case_first: 0,
            case_level: false,
            numeric: false,
            backwards: false,
            max_variable: 1,
        }
    }
}

#[derive(Default)]
struct Tailoring {
    singles: FxMap<u32, Vec<Ce>>,
    contractions: TailoredContractions,
    max_len: FxMap<u32, usize>,
    prefixes: FxSet<Vec<u32>>,
    suppressed: FxSet<u32>,
    complex: FxSet<u32>,
    nonfirst: FxSet<u32>,
    settings: Settings,
    reorder: Option<Vec<u8>>,
}

/// A collator for one locale and its options.
pub struct Collator {
    tailoring: Arc<Tailoring>,
    settings: Settings,
    ranks: Option<Arc<Vec<u8>>>,
    /// Whether this collator orders by the DUCET instead of the CLDR root.
    ducet: bool,
}

fn rule_text(locale: &str, kind: &str) -> Option<&'static str> {
    let at = COLL_RULES_INDEX
        .binary_search_by(|(l, k, _, _)| (*l, *k).cmp(&(locale, kind)))
        .ok()?;
    let (_, _, start, length) = COLL_RULES_INDEX[at];
    std::str::from_utf8(&COLL_RULES.get()[start as usize..(start + length) as usize]).ok()
}

/// The locales that have a tailoring of their own (with the types that tailor them).
pub fn locales() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for (locale, _, _, _) in COLL_RULES_INDEX.iter() {
        if !out.contains(locale) {
            out.push(locale);
        }
    }
    out
}

// -- a symbolic weight: a root weight and a path of ranks that orders tailored weights after it --

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
struct Key {
    base: u64,
    path: Vec<u64>,
}

impl Key {
    fn root(base: u64) -> Key {
        Key {
            base,
            path: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Sce {
    p: Key,
    s: Key,
    t: Key,
    /// The case bits (0 lower or uncased, 1 mixed, 2 upper) a tailored string gets, or `None` to keep the
    /// tertiary weight as it is.
    case: Option<u8>,
}

type Scope = (u8, Vec<Key>, u64, Vec<u64>);

struct Entry {
    prefix: Vec<u32>,
    main: Vec<u32>,
    ces: Vec<Sce>,
}

const STEP: u64 = 1 << 32;
const MID: u64 = 1 << 63;

#[derive(Default)]
struct Builder {
    entries: Vec<Entry>,
    index: HashMap<(Vec<u32>, Vec<u32>), usize>,
    siblings: HashMap<Scope, BTreeSet<u64>>,
    settings: Settings,
    reorder_codes: Option<Vec<String>>,
    suppressed: HashSet<u32>,
    depth: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Primary = 1,
    Secondary = 2,
    Tertiary = 3,
}

impl Builder {
    fn lookup_exact(&self, main: &[u32]) -> Option<&Entry> {
        self.index
            .get(&(Vec::new(), main.to_vec()))
            .map(|&at| &self.entries[at])
    }

    /// The elements of a string at this point: tailored mappings first, then the root.
    fn ces_of(&self, text: &[u32]) -> Vec<Sce> {
        if let Some(entry) = self.lookup_exact(text) {
            return entry.ces.clone();
        }
        let mut out = Vec::new();
        let chars: Vec<char> = text.iter().filter_map(|&c| char::from_u32(c)).collect();
        let root_only = Collator::root_only();
        let mut i = 0;
        while i < chars.len() {
            // the longest tailored match, then the root
            let mut found = false;
            for len in (1..=chars.len() - i).rev() {
                let key: Vec<u32> = chars[i..i + len].iter().map(|&c| c as u32).collect();
                if let Some(entry) = self.lookup_exact(&key) {
                    out.extend(entry.ces.iter().cloned());
                    i += len;
                    found = true;
                    break;
                }
            }
            if found {
                continue;
            }
            let (next, ces) = root_only.match_prefix(&chars, i);
            for ce in ces {
                out.push(Sce {
                    p: Key::root(ce.p),
                    s: Key::root(u64::from(ce.s)),
                    t: Key::root(u64::from(ce.t)),
                    case: None,
                });
            }
            i = next;
        }
        out
    }

    fn scope(level: Level, ctx: Vec<Key>, anchor: &Key) -> Scope {
        (level as u8, ctx, anchor.base, anchor.path.clone())
    }

    fn head_child(&mut self, level: Level, ctx: Vec<Key>, anchor: &Key) -> Key {
        let set = self
            .siblings
            .entry(Self::scope(level, ctx, anchor))
            .or_default();
        let rank = set.first().map(|first| first - STEP).unwrap_or(MID);
        set.insert(rank);
        let mut path = anchor.path.clone();
        path.push(rank);
        Key {
            base: anchor.base,
            path,
        }
    }

    fn tail_child(&mut self, level: Level, ctx: Vec<Key>, anchor: &Key) -> Key {
        let set = self
            .siblings
            .entry(Self::scope(level, ctx, anchor))
            .or_default();
        let rank = set.last().map(|last| last + STEP).unwrap_or(MID);
        set.insert(rank);
        let mut path = anchor.path.clone();
        path.push(rank);
        Key {
            base: anchor.base,
            path,
        }
    }

    fn sibling_after(&mut self, level: Level, ctx: Vec<Key>, previous: &Key) -> Key {
        let mut parent = previous.path.clone();
        let last = parent.pop().unwrap_or(MID);
        let scope = (level as u8, ctx, previous.base, parent.clone());
        let set = self.siblings.entry(scope).or_default();
        let next = set.range(last + 1..).next().copied();
        let rank = match next {
            Some(next) => last + ((next - last) / 4096).max(1),
            None => last + STEP,
        };
        set.insert(rank);
        parent.push(rank);
        Key {
            base: previous.base,
            path: parent,
        }
    }

    fn add_entry(&mut self, prefix: Vec<u32>, main: Vec<u32>, ces: Vec<Sce>) {
        let key = (prefix.clone(), main.clone());
        match self.index.get(&key) {
            Some(&at) => self.entries[at].ces = ces,
            None => {
                self.index.insert(key, self.entries.len());
                self.entries.push(Entry { prefix, main, ces });
            }
        }
    }
}

/// 0 for lowercase or uncased text, 2 for uppercase, 1 for a mix.
fn case_bits_of(cps: &[u32]) -> u8 {
    let (mut upper, mut lower) = (false, false);
    for c in cps.iter().filter_map(|&c| char::from_u32(c)) {
        if crate::props::is_uppercase(c) {
            upper = true;
        } else if crate::props::is_lowercase(c) {
            lower = true;
        } else if crate::props::general_category(c) == "Lt" {
            upper = true;
            lower = true;
        }
    }
    match (upper, lower) {
        (true, true) => 1,
        (true, false) => 2,
        _ => 0,
    }
}

fn is_pattern_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{200E}' | '\u{200F}')
}

fn nfd_cps(text: &str) -> Vec<u32> {
    normalize(text, Form::Nfd)
        .chars()
        .map(|c| c as u32)
        .collect()
}

struct Parser<'a> {
    chars: Vec<char>,
    at: usize,
    builder: &'a mut Builder,
    locale: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Relation {
    Primary,
    Secondary,
    Tertiary,
    Quaternary,
    Identical,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        loop {
            match self.peek() {
                Some(c) if is_pattern_space(c) => self.at += 1,
                Some('#') => {
                    while let Some(c) = self.peek() {
                        self.at += 1;
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    /// A bracketed setting: everything up to the matching `]`.
    fn bracket(&mut self) -> String {
        let mut depth = 0;
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.at += 1;
            if c == '[' {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            } else if c == ']' {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            out.push(c);
        }
        out
    }

    fn escape(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        let digits = match c {
            'u' => 4,
            'U' => 8,
            'x' => {
                if self.peek() == Some('{') {
                    self.at += 1;
                    let mut hex = String::new();
                    while let Some(d) = self.peek() {
                        self.at += 1;
                        if d == '}' {
                            break;
                        }
                        hex.push(d);
                    }
                    return u32::from_str_radix(hex.trim(), 16)
                        .ok()
                        .and_then(char::from_u32);
                }
                2
            }
            'n' => return Some('\n'),
            't' => return Some('\t'),
            other => return Some(other),
        };
        let hex: String = self.chars[self.at..(self.at + digits).min(self.chars.len())]
            .iter()
            .collect();
        self.at += hex.len();
        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
    }

    /// One string of a rule: characters up to whitespace or a rule operator; `'...'` and `\` quote.
    fn string(&mut self) -> Option<String> {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            match c {
                c if is_pattern_space(c) => break,
                '<' | '=' | '&' | '/' | '|' | '[' | ']' | '#' => break,
                '\'' => {
                    self.at += 1;
                    if self.peek() == Some('\'') {
                        self.at += 1;
                        out.push('\'');
                        continue;
                    }
                    while let Some(q) = self.peek() {
                        self.at += 1;
                        if q == '\'' {
                            if self.peek() == Some('\'') {
                                self.at += 1;
                                out.push('\'');
                                continue;
                            }
                            break;
                        }
                        out.push(q);
                    }
                }
                '\\' => {
                    self.at += 1;
                    if let Some(e) = self.escape() {
                        out.push(e);
                    }
                }
                other => {
                    self.at += 1;
                    out.push(other);
                }
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }

    fn run(&mut self) -> Result<(), String> {
        let mut state: Option<ChainState> = None;
        loop {
            self.skip_space();
            let Some(c) = self.peek() else { break };
            match c {
                '[' => {
                    let setting = self.bracket();
                    self.setting(&setting)?;
                }
                '&' => {
                    self.at += 1;
                    state = Some(self.reset()?);
                }
                '<' | '=' => {
                    let Some(chain) = state.as_mut() else {
                        return Err("a relation before any reset".into());
                    };
                    let (relation, star) = self.relation();
                    self.skip_space();
                    let mut items: Vec<String> = Vec::new();
                    if star {
                        items = self.star_list();
                    } else if let Some(first) = self.string() {
                        // an optional prefix | main and expansion / text
                        items.push(first);
                    }
                    if items.is_empty() {
                        return Err(format!("a relation without a string in {}", self.locale));
                    }
                    for item in items {
                        let mut prefix = String::new();
                        let mut main = item;
                        let mut expansion = String::new();
                        if self.peek() == Some('|') && !star {
                            self.at += 1;
                            prefix = main;
                            main = self.string().unwrap_or_default();
                        }
                        if self.peek() == Some('/') && !star {
                            self.at += 1;
                            expansion = self.string().unwrap_or_default();
                        }
                        self.apply_relation(chain, relation, &prefix, &main, &expansion);
                    }
                }
                _ => {
                    return Err(format!(
                        "unexpected character {c:?} in the rules of {}",
                        self.locale
                    ))
                }
            }
        }
        Ok(())
    }

    fn relation(&mut self) -> (Relation, bool) {
        if self.peek() == Some('=') {
            self.at += 1;
            let star = self.peek() == Some('*');
            if star {
                self.at += 1;
            }
            return (Relation::Identical, star);
        }
        let mut count = 0;
        while self.peek() == Some('<') {
            count += 1;
            self.at += 1;
        }
        let star = self.peek() == Some('*');
        if star {
            self.at += 1;
        }
        let relation = match count {
            1 => Relation::Primary,
            2 => Relation::Secondary,
            3 => Relation::Tertiary,
            _ => Relation::Quaternary,
        };
        (relation, star)
    }

    /// The characters of `<*abc` and `<*a-d`: each its own item.
    fn star_list(&mut self) -> Vec<String> {
        let mut chars: Vec<char> = Vec::new();
        let mut range = false;
        while let Some(c) = self.peek() {
            match c {
                c if is_pattern_space(c) => break,
                '<' | '=' | '&' | '[' | ']' | '#' | '/' | '|' => break,
                '\'' => {
                    self.at += 1;
                    while let Some(q) = self.peek() {
                        self.at += 1;
                        if q == '\'' {
                            break;
                        }
                        chars.push(q);
                    }
                }
                '\\' => {
                    self.at += 1;
                    if let Some(e) = self.escape() {
                        chars.push(e);
                    }
                }
                '-' => {
                    self.at += 1;
                    range = true;
                    continue;
                }
                other => {
                    self.at += 1;
                    chars.push(other);
                }
            }
            if range && chars.len() >= 2 {
                let end = chars.pop().unwrap();
                let start = chars.pop().unwrap();
                for cp in start as u32..=end as u32 {
                    if let Some(c) = char::from_u32(cp) {
                        chars.push(c);
                    }
                }
                range = false;
            }
        }
        chars.into_iter().map(|c| c.to_string()).collect()
    }

    fn reset(&mut self) -> Result<ChainState, String> {
        self.skip_space();
        let mut before = 0u8;
        let mut special: Option<String> = None;
        if self.peek() == Some('[') {
            let body = self.bracket();
            let body = body.trim().to_owned();
            if let Some(level) = body.strip_prefix("before ") {
                before = level.trim().parse().unwrap_or(1);
                self.skip_space();
            } else {
                special = Some(body);
            }
        }
        let ces: Vec<Sce> = if let Some(name) = special {
            let (p, s, t) = COLL_ANCHORS
                .iter()
                .find(|(n, _, _, _)| *n == name)
                .map(|&(_, p, s, t)| (u64::from(p) << 24, u32::from(s) << 16, u32::from(t) << 16))
                .ok_or_else(|| format!("unknown reset anchor [{name}]"))?;
            vec![Sce {
                p: Key::root(p),
                s: Key::root(u64::from(s)),
                t: Key::root(u64::from(t)),
                case: None,
            }]
        } else {
            let text = self.string().ok_or("a reset without a string")?;
            // optional  | and / in a reset are not used by CLDR; a following `/ expansion` is skipped
            let cps = nfd_cps(&text);
            self.builder.ces_of(&cps)
        };
        let mut ces = ces;
        if ces.is_empty() {
            ces.push(Sce {
                p: Key::root(0),
                s: Key::root(0),
                t: Key::root(0),
                case: None,
            });
        }
        let last = ces.pop().unwrap();
        let mut chain = ChainState {
            prefix: ces,
            last,
            p_new: false,
            s_new: false,
            t_new: false,
        };
        if before > 0 {
            chain.apply_before(self.builder, before);
        }
        Ok(chain)
    }

    fn apply_relation(
        &mut self,
        chain: &mut ChainState,
        relation: Relation,
        prefix: &str,
        main: &str,
        expansion: &str,
    ) {
        let main_cps = nfd_cps(main);
        if main_cps.is_empty() {
            return;
        }
        let prefix_cps = if prefix.is_empty() {
            Vec::new()
        } else {
            nfd_cps(prefix)
        };
        let mut ce = chain.next(self.builder, relation);
        ce.case = Some(case_bits_of(&main_cps));
        let mut ces: Vec<Sce> = chain.prefix.clone();
        ces.push(ce.clone());
        if !expansion.is_empty() {
            let more = self.builder.ces_of(&nfd_cps(expansion));
            ces.extend(more);
        }
        self.builder.add_entry(prefix_cps, main_cps, ces);
    }

    fn setting(&mut self, body: &str) -> Result<(), String> {
        let body = body.trim();
        let mut words = body.splitn(2, char::is_whitespace);
        let name = words.next().unwrap_or("");
        let rest = words.next().unwrap_or("").trim();
        match name {
            "import" => {
                let (locale, kind) = parse_import(rest);
                let text = find_rules(&locale, &kind)
                    .ok_or_else(|| format!("[import {rest}] names no rules"))?;
                if self.builder.depth > 8 {
                    return Err("imports nest too deeply".into());
                }
                self.builder.depth += 1;
                let mut parser = Parser {
                    chars: text.chars().collect(),
                    at: 0,
                    builder: &mut *self.builder,
                    locale: locale.clone(),
                };
                parser.run()?;
                self.builder.depth -= 1;
            }
            "reorder" => {
                self.builder.reorder_codes =
                    Some(rest.split_whitespace().map(str::to_owned).collect());
            }
            "strength" => self.builder.settings.strength = rest.parse().unwrap_or(3),
            "alternate" => self.builder.settings.shifted = rest == "shifted",
            "caseFirst" => {
                self.builder.settings.case_first = match rest {
                    "upper" => 1,
                    "lower" => -1,
                    _ => 0,
                }
            }
            "caseLevel" => self.builder.settings.case_level = rest == "on",
            "numeric" => self.builder.settings.numeric = rest == "on",
            "backwards" => self.builder.settings.backwards = rest.trim() == "2",
            "suppressContractions" => {
                for cp in unicode_set_first_chars(rest) {
                    self.builder.suppressed.insert(cp);
                }
            }
            // normalization is always on; optimize only speeds tailoring up
            "normalization" | "optimize" | "hiraganaQ" | "match-boundaries" => {}
            "maxVariable" => {
                self.builder.settings.max_variable = match rest {
                    "space" => 0,
                    "punct" => 1,
                    "symbol" => 2,
                    "currency" => 3,
                    _ => 1,
                }
            }
            other => return Err(format!("unknown setting [{other}]")),
        }
        Ok(())
    }
}

fn unicode_set_first_chars(set: &str) -> Vec<u32> {
    // [aб-в A-C ...]
    let inner = set.trim().trim_start_matches('[').trim_end_matches(']');
    let chars: Vec<char> = inner.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut previous: Option<u32> = None;
    let mut range = false;
    let push = |cp: u32, out: &mut Vec<u32>, previous: &mut Option<u32>, range: &mut bool| {
        if *range {
            if let Some(start) = *previous {
                for c in start..=cp {
                    out.push(c);
                }
            }
            *range = false;
            *previous = None;
        } else {
            out.push(cp);
            *previous = Some(cp);
        }
    };
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => {
                i += 1;
            }
            '-' => {
                range = true;
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                let (digits, skip) = match chars[i + 1] {
                    'u' => (4, 2),
                    'U' => (8, 2),
                    _ => (0, 1),
                };
                if digits > 0 {
                    let hex: String = chars[i + skip..(i + skip + digits).min(chars.len())]
                        .iter()
                        .collect();
                    if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                        push(cp, &mut out, &mut previous, &mut range);
                    }
                    i += skip + digits;
                } else {
                    push(chars[i + 1] as u32, &mut out, &mut previous, &mut range);
                    i += 2;
                }
            }
            c => {
                push(c as u32, &mut out, &mut previous, &mut range);
                i += 1;
            }
        }
    }
    out
}

fn parse_import(text: &str) -> (String, String) {
    // "de-u-co-phonebk", "und-u-co-search", "sv-u-co-standard"
    let text = text.trim();
    let (locale, kind) = match text.split_once("-u-co-") {
        Some((locale, kind)) => (locale, kind),
        None => (text, "standard"),
    };
    let locale = if locale == "und" { "root" } else { locale };
    (locale.to_owned(), canonical_type(kind))
}

fn canonical_type(kind: &str) -> String {
    match kind {
        "phonebk" => "phonebook",
        "trad" => "traditional",
        "dict" => "dictionary",
        "gb2312" => "gb2312han",
        other => other,
    }
    .to_owned()
}

fn find_rules(locale: &str, kind: &str) -> Option<&'static str> {
    rule_text(locale, kind)
}

/// The weights chain of one reset and the relations that follow it.
struct ChainState {
    prefix: Vec<Sce>,
    last: Sce,
    p_new: bool,
    s_new: bool,
    t_new: bool,
}

fn previous_weight<T: Copy + Ord>(sorted: &[T], value: T) -> Option<T> {
    match sorted.binary_search(&value) {
        Ok(0) | Err(0) => None,
        Ok(at) | Err(at) => Some(sorted[at - 1]),
    }
}

impl ChainState {
    fn apply_before(&mut self, builder: &mut Builder, level: u8) {
        let r = root();
        match level {
            1 => {
                if let Some(pred) = previous_weight(&r.primaries, self.last.p.base) {
                    let anchor = Key::root(pred);
                    self.last.p = builder.tail_child(Level::Primary, Vec::new(), &anchor);
                    // the chain's first relation lands right after this placeholder
                    self.p_new = true;
                    self.last.s = Key::root(u64::from(COMMON_S));
                    self.last.t = Key::root(u64::from(COMMON_T));
                    self.s_new = false;
                    self.t_new = false;
                    self.placeholder_before(1);
                }
            }
            2 => {
                if let Some(pred) = previous_weight(&r.secondaries, self.last.s.base as u32) {
                    let anchor = Key::root(u64::from(pred));
                    self.last.s =
                        builder.tail_child(Level::Secondary, vec![self.last.p.clone()], &anchor);
                    self.s_new = true;
                    self.last.t = Key::root(u64::from(COMMON_T));
                    self.t_new = false;
                    self.placeholder_before(2);
                }
            }
            _ => {
                if let Some(pred) = previous_weight(&r.tertiaries, self.last.t.base as u32) {
                    let anchor = Key::root(u64::from(pred));
                    self.last.t = builder.tail_child(
                        Level::Tertiary,
                        vec![self.last.p.clone(), self.last.s.clone()],
                        &anchor,
                    );
                    self.t_new = true;
                    self.placeholder_before(3);
                }
            }
        }
    }

    /// The reset position is "just before X": the key made above is the position the first relation of the
    /// chain takes, so the chain's first item uses it rather than a position after it.
    fn placeholder_before(&mut self, _level: u8) {
        // The placeholder key is consumed by the first relation (see `next`), flagged by `before_pending`.
    }

    fn next(&mut self, builder: &mut Builder, relation: Relation) -> Sce {
        match relation {
            // ICU gives a `<<<<` string the same elements as the one before it, with no quaternary weight.
            Relation::Identical | Relation::Quaternary => self.last.clone(),
            Relation::Primary => {
                let key = if self.p_new {
                    builder.sibling_after(Level::Primary, Vec::new(), &self.last.p.clone())
                } else {
                    builder.head_child(Level::Primary, Vec::new(), &self.last.p.clone())
                };
                self.last = Sce {
                    p: key,
                    s: Key::root(u64::from(COMMON_S)),
                    t: Key::root(u64::from(COMMON_T)),
                    case: None,
                };
                self.p_new = true;
                self.s_new = false;
                self.t_new = false;
                self.last.clone()
            }
            Relation::Secondary => {
                let ctx = vec![self.last.p.clone()];
                let key = if self.s_new {
                    builder.sibling_after(Level::Secondary, ctx, &self.last.s.clone())
                } else {
                    builder.head_child(Level::Secondary, ctx, &self.last.s.clone())
                };
                self.last.s = key;
                self.last.t = Key::root(u64::from(COMMON_T));
                self.s_new = true;
                self.t_new = false;
                self.last.clone()
            }
            Relation::Tertiary => {
                let ctx = vec![self.last.p.clone(), self.last.s.clone()];
                let key = if self.t_new {
                    builder.sibling_after(Level::Tertiary, ctx, &self.last.t.clone())
                } else {
                    builder.head_child(Level::Tertiary, ctx, &self.last.t.clone())
                };
                self.last.t = key;
                self.t_new = true;
                self.last.clone()
            }
        }
    }
}

fn finish(builder: Builder) -> Tailoring {
    let r = root();
    // Collect every symbolic weight that needs a number.
    let mut p_keys: BTreeSet<Key> = BTreeSet::new();
    let mut s_keys: BTreeSet<Key> = BTreeSet::new();
    let mut t_keys: BTreeSet<Key> = BTreeSet::new();
    for entry in &builder.entries {
        for ce in &entry.ces {
            if !ce.p.path.is_empty() {
                p_keys.insert(ce.p.clone());
            }
            if !ce.s.path.is_empty() {
                s_keys.insert(ce.s.clone());
            }
            if !ce.t.path.is_empty() {
                t_keys.insert(ce.t.clone());
            }
        }
    }
    fn assign(keys: &BTreeSet<Key>, next_root: &dyn Fn(u64) -> u64) -> HashMap<Key, u64> {
        let mut out = HashMap::new();
        let mut by_base: BTreeMap<u64, Vec<&Key>> = BTreeMap::new();
        for key in keys {
            by_base.entry(key.base).or_default().push(key);
        }
        for (base, list) in by_base {
            let next = next_root(base).max(base + 1);
            let step = (next - base) / (list.len() as u64 + 1);
            for (index, key) in list.into_iter().enumerate() {
                out.insert(key.clone(), base + step * (index as u64 + 1));
            }
        }
        out
    }
    let next_primary = |base: u64| -> u64 {
        match r.primaries.binary_search(&base) {
            Ok(at) | Err(at) => {
                let at = if r.primaries.get(at) == Some(&base) {
                    at + 1
                } else {
                    at
                };
                r.primaries
                    .get(at)
                    .copied()
                    .unwrap_or(base + (0x100u64 << 24))
            }
        }
        .min(base + (0x100u64 << 24) * 4096)
    };
    let next_secondary = |base: u64| -> u64 {
        let base = base as u32;
        let at = r.secondaries.partition_point(|&s| s <= base);
        u64::from(r.secondaries.get(at).copied().unwrap_or(u32::MAX))
    };
    let next_tertiary = |base: u64| -> u64 {
        let base = base as u32;
        let at = r.tertiaries.partition_point(|&t| t <= base);
        // Tailored tertiary weights stay below the case bits (the top two).
        u64::from(r.tertiaries.get(at).copied().unwrap_or(u32::MAX)).min(0x4000_0000)
    };
    let p_map = assign(&p_keys, &next_primary);
    let s_map = assign(&s_keys, &next_secondary);
    let t_map = assign(&t_keys, &next_tertiary);
    let resolve = |ce: &Sce| -> Ce {
        let p = if ce.p.path.is_empty() {
            ce.p.base
        } else {
            p_map[&ce.p]
        };
        let s = if ce.s.path.is_empty() {
            ce.s.base
        } else {
            s_map[&ce.s]
        };
        let t = if ce.t.path.is_empty() {
            ce.t.base
        } else {
            t_map[&ce.t]
        };
        let t = match ce.case {
            Some(bits) => (t as u32 & 0x3FFF_FFFF) | (u32::from(bits) << 30),
            None => t as u32,
        };
        Ce { p, s: s as u32, t }
    };
    let mut tailoring = Tailoring {
        settings: builder.settings.clone(),
        suppressed: builder.suppressed.iter().copied().collect(),
        ..Tailoring::default()
    };
    for &cp in &tailoring.suppressed.clone() {
        tailoring.complex.insert(cp);
    }
    for entry in &builder.entries {
        let ces: Vec<Ce> = entry
            .ces
            .iter()
            .map(&resolve)
            .filter(|ce| ce.p != 0 || ce.s != 0 || ce.t != 0)
            .collect();
        if entry.main.len() == 1 && entry.prefix.is_empty() {
            tailoring.singles.insert(entry.main[0], ces);
        } else {
            tailoring.complex.insert(entry.main[0]);
            tailoring.nonfirst.extend(entry.main[1..].iter().copied());
            let longest = tailoring.max_len.entry(entry.main[0]).or_insert(1);
            *longest = (*longest).max(entry.main.len());
            for end in 1..entry.main.len() {
                tailoring.prefixes.insert(entry.main[..end].to_vec());
            }
            tailoring
                .contractions
                .entry(entry.main.clone())
                .or_default()
                .push((entry.prefix.clone(), ces));
        }
    }
    tailoring.reorder = builder
        .reorder_codes
        .as_ref()
        .map(|codes| reorder_ranks(codes));
    tailoring
}

// ---- locale tags ---------------------------------------------------------------------------------------

struct Tag {
    language: String,
    script: String,
    region: String,
    extensions: HashMap<String, String>,
}

fn parse_tag(tag: &str) -> Result<Tag, String> {
    let tag = tag.trim().replace('_', "-");
    if tag.is_empty() || tag == "root" {
        return Ok(Tag {
            language: "root".into(),
            script: String::new(),
            region: String::new(),
            extensions: HashMap::new(),
        });
    }
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or("").to_ascii_lowercase();
    if language.len() < 2
        || language.len() > 8
        || !language.chars().all(|c| c.is_ascii_alphabetic())
    {
        return Err(format!("{tag:?} is not a language tag"));
    }
    let mut script = String::new();
    let mut region = String::new();
    let mut extensions = HashMap::new();
    let rest: Vec<&str> = parts.collect();
    let mut i = 0;
    while i < rest.len() {
        let part = rest[i];
        if part.eq_ignore_ascii_case("u") {
            i += 1;
            let mut key: Option<String> = None;
            while i < rest.len() && rest[i].len() > 1 {
                let item = rest[i];
                if item.len() == 2 {
                    key = Some(item.to_ascii_lowercase());
                    extensions.insert(item.to_ascii_lowercase(), String::new());
                } else if let Some(key) = &key {
                    let entry = extensions.entry(key.clone()).or_insert_with(String::new);
                    if !entry.is_empty() {
                        entry.push('-');
                    }
                    entry.push_str(&item.to_ascii_lowercase());
                }
                i += 1;
            }
            continue;
        }
        if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) && script.is_empty() {
            script = format!(
                "{}{}",
                part[..1].to_ascii_uppercase(),
                part[1..].to_ascii_lowercase()
            );
        } else if (part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
            || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()))
        {
            region = part.to_ascii_uppercase();
        }
        i += 1;
    }
    Ok(Tag {
        language,
        script,
        region,
        extensions,
    })
}

fn locale_chain(tag: &Tag) -> Vec<String> {
    let mut chain = Vec::new();
    let mut script = tag.script.clone();
    if script.is_empty()
        && tag.language == "zh"
        && matches!(tag.region.as_str(), "TW" | "HK" | "MO")
    {
        script = "Hant".to_owned();
    }
    if !script.is_empty() && !tag.region.is_empty() {
        chain.push(format!("{}-{}-{}", tag.language, script, tag.region));
    }
    if !script.is_empty() {
        chain.push(format!("{}-{}", tag.language, script));
    }
    if !tag.region.is_empty() {
        chain.push(format!("{}-{}", tag.language, tag.region));
    }
    chain.push(tag.language.clone());
    chain
}

fn tailoring_for(tag: &Tag) -> Result<Arc<Tailoring>, String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<Tailoring>>>> = OnceLock::new();
    let chain = locale_chain(tag);
    let requested = tag.extensions.get("co").map(|kind| canonical_type(kind));
    let default_type = chain.iter().find_map(|locale| {
        COLL_DEFAULT_TYPES
            .iter()
            .find(|(l, _)| l == locale)
            .map(|(_, k)| (*k).to_owned())
    });
    let kind = requested
        .clone()
        .or(default_type)
        .unwrap_or_else(|| "standard".to_owned());
    let found = chain
        .iter()
        .find(|locale| rule_text(locale, &kind).is_some())
        .cloned()
        .or_else(|| {
            (kind == "standard")
                .then(|| "root".to_owned())
                .filter(|_| rule_text("root", "standard").is_some())
        });
    let key = format!("{}|{kind}", found.clone().unwrap_or_default());
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = cache
        .lock()
        .map_err(|_| "collation cache poisoned")?
        .get(&key)
    {
        return Ok(existing.clone());
    }
    let tailoring = match found {
        Some(locale) => {
            let text = rule_text(&locale, &kind).ok_or("rules vanished")?;
            let mut builder = Builder::default();
            let mut parser = Parser {
                chars: text.chars().collect(),
                at: 0,
                builder: &mut builder,
                locale: locale.clone(),
            };
            parser.run()?;
            Arc::new(finish(builder))
        }
        None if requested.is_none() || kind == "standard" => Arc::new(Tailoring::default()),
        None => {
            return Err(format!(
                "no collation type {kind:?} for locale {:?}",
                chain.last().cloned().unwrap_or_default()
            ))
        }
    };
    cache
        .lock()
        .map_err(|_| "collation cache poisoned")?
        .insert(key, tailoring.clone());
    Ok(tailoring)
}

impl Collator {
    fn root_only() -> Collator {
        static ROOT_ONLY: OnceLock<Arc<Tailoring>> = OnceLock::new();
        Collator {
            tailoring: ROOT_ONLY
                .get_or_init(|| Arc::new(Tailoring::default()))
                .clone(),
            settings: Settings::default(),
            ranks: None,
            ducet: false,
        }
    }

    /// A collator for a locale tag; the `-u-` extension carries options: `co` (type), `ks` (strength:
    /// `level1` to `level4`, `identic`), `ka` (`shifted`/`noignore`), `kb` (backwards secondary), `kc`
    /// (case level), `kf` (`upper`/`lower`/`false`), `kn` (numeric) and `kv` (`space`, `punct`, `symbol`,
    /// `currency`).
    pub fn new(locale: &str) -> Result<Collator, String> {
        let wanted = locale.trim().to_ascii_lowercase().replace('_', "-");
        let locale = if wanted == "ducet" {
            "und-u-co-ducet"
        } else {
            locale
        };
        let tag = parse_tag(locale)?;
        let ducet = tag.extensions.get("co").map(String::as_str) == Some("ducet");
        let tailoring = if ducet {
            Arc::new(Tailoring::default())
        } else {
            tailoring_for(&tag)?
        };
        let mut settings = tailoring.settings.clone();
        let flag = |value: &str| value.is_empty() || value == "true" || value == "yes";
        for (key, value) in &tag.extensions {
            match key.as_str() {
                "ks" => {
                    settings.strength = match value.as_str() {
                        "level1" => 1,
                        "level2" => 2,
                        "level3" => 3,
                        "level4" => 4,
                        "identic" => 5,
                        other => return Err(format!("unknown strength {other:?}")),
                    }
                }
                "ka" => settings.shifted = value == "shifted",
                "kb" => settings.backwards = flag(value),
                "kc" => settings.case_level = flag(value),
                "kf" => {
                    settings.case_first = match value.as_str() {
                        "upper" => 1,
                        "lower" => -1,
                        _ => 0,
                    }
                }
                "kn" => settings.numeric = flag(value),
                "kv" => {
                    settings.max_variable = match value.as_str() {
                        "space" => 0,
                        "punct" => 1,
                        "symbol" => 2,
                        "currency" => 3,
                        other => return Err(format!("unknown maxVariable {other:?}")),
                    }
                }
                _ => {}
            }
        }
        let ranks = tailoring.reorder.clone().map(Arc::new);
        Ok(Collator {
            tailoring,
            settings,
            ranks,
            ducet,
        })
    }

    // -- elements --

    fn contraction_entry(&self, main: &[u32], before: &[u32]) -> Option<Vec<Ce>> {
        let matches_prefix = |prefix: &[u32]| prefix.is_empty() || before.ends_with(prefix);
        if let Some(list) = self.tailoring.contractions.get(main) {
            // a longer prefix wins
            let best = list
                .iter()
                .filter(|(prefix, _)| matches_prefix(prefix))
                .max_by_key(|(prefix, _)| prefix.len());
            if let Some((_, ces)) = best {
                return Some(ces.clone());
            }
        }
        if main.len() == 1 {
            if let Some(ces) = self.tailoring.singles.get(&main[0]) {
                return Some(ces.clone());
            }
        }
        if main.len() >= 2 && self.tailoring.suppressed.contains(&main[0]) {
            return None;
        }
        let r = self.root();
        if let Some(list) = r.contractions.get(main) {
            let best = list
                .iter()
                .filter(|(prefix, _, _)| matches_prefix(prefix))
                .max_by_key(|(prefix, _, _)| prefix.len());
            if let Some(&(_, offset, count)) = best {
                return Some(r.ces_at(offset as usize, usize::from(count)));
            }
        }
        None
    }

    fn single(&self, cp: u32) -> Vec<Ce> {
        if let Some(ces) = self.tailoring.singles.get(&cp) {
            return ces.clone();
        }
        let root = self.root();
        match root.single_ces(cp) {
            Some(ces) => ces,
            None => {
                let mut out = Vec::with_capacity(2);
                root.implicit_into(cp, &mut out);
                out
            }
        }
    }

    /// Appends the elements of one character that starts no contraction.
    fn push_single(&self, cp: u32, out: &mut Vec<Ce>) {
        if let Some(ces) = self.tailoring.singles.get(&cp) {
            out.extend_from_slice(ces);
            return;
        }
        let root = self.root();
        let value = root.single.get64(cp);
        if value >> 32 & 1 == 0 {
            root.implicit_into(cp, out);
            return;
        }
        let offset = (value & 0xff_ffff) as usize;
        let count = (value >> 24 & 0xff) as usize;
        for entry in offset..offset + count {
            let ce = root.ce(entry);
            if ce.p != 0 || ce.s != 0 || ce.t != 0 {
                out.push(ce);
            }
        }
    }

    fn max_len(&self, first: u32) -> usize {
        let a = self.tailoring.max_len.get(&first).copied().unwrap_or(1);
        let b = if self.tailoring.suppressed.contains(&first) {
            1
        } else {
            self.root().max_len.get(&first).copied().unwrap_or(1)
        };
        a.max(b)
    }

    fn is_prefix(&self, sequence: &[u32]) -> bool {
        self.tailoring.prefixes.contains(sequence)
            || (!self.tailoring.suppressed.contains(&sequence[0])
                && self.root().prefixes.contains(sequence))
    }

    /// The longest match at `chars[at]` (no discontiguous contractions): the index after it and its elements.
    fn match_prefix(&self, chars: &[char], at: usize) -> (usize, Vec<Ce>) {
        let cps: Vec<u32> = chars.iter().map(|&c| c as u32).collect();
        let (next, _, ces) = self.match_at(&cps, at, &[]);
        (next, ces)
    }

    /// Returns the next index, the indexes consumed out of order (discontiguous), and the elements.
    fn match_at(&self, chars: &[u32], at: usize, skip: &[bool]) -> (usize, Vec<usize>, Vec<Ce>) {
        let first = chars[at];
        if !self.tailoring.complex.contains(&first) && !self.root().complex.contains(&first) {
            return (at + 1, Vec::new(), self.single(first));
        }
        let max = self.max_len(first).min(chars.len() - at);
        let before = &chars[..at];
        let mut len = 1;
        let mut ces: Option<Vec<Ce>> = None;
        for l in (2..=max).rev() {
            if let Some(found) = self.contraction_entry(&chars[at..at + l], before) {
                len = l;
                ces = Some(found);
                break;
            }
        }
        let mut ces = match ces {
            Some(ces) => ces,
            None => match self.contraction_entry(&chars[at..at + 1], before) {
                Some(ces) => ces,
                None => self.single(first),
            },
        };
        // Discontiguous: a following non-starter that extends the contraction.
        let mut matched: Vec<u32> = chars[at..at + len].to_vec();
        let mut removed: Vec<usize> = Vec::new();
        if self.is_prefix(&matched) || self.contraction_candidate(&matched) {
            let mut k = at + len;
            let mut blocked_ccc = 0u8;
            while k < chars.len() {
                if skip.get(k).copied().unwrap_or(false) {
                    k += 1;
                    continue;
                }
                let cc = combining_class_of(chars[k]);
                if cc == 0 {
                    break;
                }
                if blocked_ccc >= cc {
                    k += 1;
                    continue;
                }
                let mut trial = matched.clone();
                trial.push(chars[k]);
                if let Some(found) = self.contraction_entry(&trial, before) {
                    matched = trial;
                    ces = found;
                    removed.push(k);
                } else {
                    blocked_ccc = blocked_ccc.max(cc);
                    if !self.is_prefix(&matched) {
                        break;
                    }
                }
                k += 1;
            }
        }
        (at + len, removed, ces)
    }

    fn contraction_candidate(&self, matched: &[u32]) -> bool {
        self.is_prefix(matched)
    }

    fn elements(&self, text: &str) -> Vec<Ce> {
        let chars: Vec<u32> = if is_normalized(text, Form::Nfd) {
            text.chars().map(|c| c as u32).collect()
        } else {
            normalize(text, Form::Nfd)
                .chars()
                .map(|c| c as u32)
                .collect()
        };
        self.elements_from(&chars, 0)
    }

    /// The elements of `chars[start..]` (already in NFD); the characters before `start` are context only.
    fn elements_from(&self, chars: &[u32], start: usize) -> Vec<Ce> {
        // Which characters a discontiguous contraction already used; allocated only when one does.
        let mut skip: Vec<bool> = Vec::new();
        let mut out: Vec<Ce> = Vec::with_capacity(chars.len() + 4);
        let mut i = start;
        while i < chars.len() {
            if skip.get(i).copied().unwrap_or(false) {
                i += 1;
                continue;
            }
            if self.settings.numeric {
                if let Some((end, digits)) = numeric_run(chars, i) {
                    numeric_elements(&digits, &mut out);
                    i = end;
                    continue;
                }
            }
            let first = chars[i];
            if !self.tailoring.complex.contains(&first) && !self.root().complex.contains(&first) {
                self.push_single(first, &mut out);
                i += 1;
                continue;
            }
            let (next, removed, ces) = self.match_at(chars, i, &skip);
            if !removed.is_empty() {
                skip.resize(chars.len(), false);
            }
            for index in removed {
                skip[index] = true;
            }
            out.extend(ces);
            i = next;
        }
        out
    }

    fn root(&self) -> &'static Root {
        if self.ducet {
            ducet()
        } else {
            root()
        }
    }

    fn variable_limit(&self) -> u32 {
        if self.ducet {
            return DUCET_VARIABLE_TOP;
        }
        let starts = |marker: u32| {
            COLL_GROUP_STARTS
                .iter()
                .find(|(_, m)| *m == marker)
                .map(|(p, _)| *p)
        };
        match self.settings.max_variable {
            0 => starts(0x201C).unwrap_or(0x0500_0000),
            1 => starts(0x263A).unwrap_or(0x0C00_0000),
            2 => starts(0x20AC).unwrap_or(0x0D00_0000),
            _ => starts(0x34).unwrap_or(0x0F00_0000),
        }
    }

    fn rank(&self, p: u64) -> u64 {
        let p32 = (p >> 24) as u32;
        // The trailing weights (U+FFFD, U+FFFF) and the merge separator keep their places.
        if p32 >= 0xEF00_0000 {
            return 0xFF << 56 | p;
        }
        if p32 < 0x0300_0000 {
            return 1 << 56 | p;
        }
        let rank = match &self.ranks {
            Some(ranks) => u64::from(ranks[groups().index_of(p32).min(ranks.len() - 1)]),
            None => 2,
        };
        rank << 56 | p
    }

    /// The sort key of `text`: comparing keys byte by byte orders texts by this collation.
    pub fn sort_key(&self, text: &str) -> Vec<u8> {
        let ces = self.elements(text);
        let s = &self.settings;
        if !s.shifted && !s.case_level && s.strength <= 4 {
            return self.plain_key(&ces);
        }
        let limit = self.variable_limit();
        // U+FFFE's primary (0x0200 in the DUCET) is the lowest weight and not variable.
        let floor = if self.ducet { 0x0300_0201 } else { 0x0300_0000 };
        let mut primary: Vec<u64> = Vec::new();
        let mut secondary: Vec<u32> = Vec::new();
        let mut case_level: Vec<u8> = Vec::new();
        let mut tertiary: Vec<u32> = Vec::new();
        let mut quaternary: Vec<u64> = Vec::new();
        let mut after_variable = false;
        for ce in &ces {
            let p32 = (ce.p >> 24) as u32;
            if s.shifted {
                let variable = ce.p != 0 && p32 >= floor && p32 < limit;
                if variable {
                    after_variable = true;
                    quaternary.push(self.rank(ce.p));
                    continue;
                }
                if ce.p == 0 && after_variable {
                    continue;
                }
                after_variable = false;
                if ce.p != 0 || ce.s != 0 || ce.t != 0 {
                    quaternary.push(u64::MAX);
                }
            }
            if ce.p != 0 {
                primary.push(self.rank(ce.p));
            }
            if ce.s != 0 {
                secondary.push(ce.s);
            }
            let case_bits = (ce.t >> 30) & 3;
            if s.case_level && ce.p != 0 {
                let order = match (case_bits, s.case_first) {
                    (2, 1) => 0,
                    (1, 1) => 1,
                    (0, 1) => 2,
                    (other, _) => other as u8,
                };
                case_level.push(order + 1);
            }
            if ce.t != 0 {
                let masked = if s.case_level {
                    ce.t & 0x3FFF_FFFF
                } else if s.case_first == 1 {
                    let order = match case_bits {
                        2 => 0,
                        1 => 1,
                        _ => 2,
                    };
                    (ce.t & 0x3FFF_FFFF) | (order << 30)
                } else if s.case_first == -1 {
                    ce.t
                } else {
                    // Case is already in the order of the tertiary weights themselves.
                    ce.t & 0x3FFF_FFFF
                };
                tertiary.push(masked);
            }
        }
        let mut key: Vec<u8> = Vec::with_capacity(primary.len() * 8 + secondary.len() * 4 + 16);
        for p in &primary {
            key.extend(p.to_be_bytes());
        }
        if s.strength >= 2 {
            key.push(0);
            if s.backwards {
                secondary.reverse();
            }
            for weight in &secondary {
                key.extend(weight.to_be_bytes());
            }
        }
        if s.case_level && s.strength >= 1 {
            key.push(0);
            key.extend(&case_level);
        }
        if s.strength >= 3 {
            key.push(0);
            for weight in &tertiary {
                let mut bytes = weight.to_be_bytes();
                if bytes[0] == 0 {
                    bytes[0] = 1;
                }
                key.extend(bytes);
            }
        }
        if s.strength >= 4 && s.shifted {
            key.push(0);
            for weight in &quaternary {
                key.extend(weight.to_be_bytes());
            }
        }
        if s.strength >= 5 {
            key.push(0);
            for c in normalize(text, Form::Nfd).chars() {
                key.extend((c as u32).to_be_bytes());
            }
        }
        key
    }

    /// The key for the usual settings (no shifting, no case level, at most tertiary strength), written in
    /// one pass.
    fn plain_key(&self, ces: &[Ce]) -> Vec<u8> {
        let s = &self.settings;
        let mut key: Vec<u8> = Vec::with_capacity(ces.len() * 12 + 8);
        let mut secondary: Vec<u32> = Vec::with_capacity(ces.len());
        let mut tertiary: Vec<u32> = Vec::with_capacity(ces.len());
        for ce in ces {
            if ce.p != 0 {
                key.extend(self.rank(ce.p).to_be_bytes());
            }
            if ce.s != 0 {
                secondary.push(ce.s);
            }
            if ce.t != 0 {
                let case_bits = (ce.t >> 30) & 3;
                tertiary.push(match s.case_first {
                    1 => {
                        let order = match case_bits {
                            2 => 0,
                            1 => 1,
                            _ => 2,
                        };
                        (ce.t & 0x3FFF_FFFF) | (order << 30)
                    }
                    -1 => ce.t,
                    _ => ce.t & 0x3FFF_FFFF,
                });
            }
        }
        if s.strength >= 2 {
            key.push(0);
            if s.backwards {
                secondary.reverse();
            }
            for weight in &secondary {
                key.extend(weight.to_be_bytes());
            }
        }
        if s.strength >= 3 {
            key.push(0);
            for weight in &tertiary {
                let mut bytes = weight.to_be_bytes();
                if bytes[0] == 0 {
                    bytes[0] = 1;
                }
                key.extend(bytes);
            }
        }
        key
    }

    /// Whether a character can start a piece of text that is collated on its own: a starter (combining
    /// class 0) that continues no contraction.
    fn starts_piece(&self, c: char) -> bool {
        let cp = c as u32;
        let first = if is_nfd_starter(cp) {
            cp
        } else if combining_class_of(cp) != 0 {
            return false;
        } else {
            decompose_char(c, false)[0] as u32
        };
        combining_class_of(first) == 0
            && !self.tailoring.nonfirst.contains(&first)
            && !self.root().nonfirst.contains(&first)
    }

    /// The primary weights of the text, one at a time, as long as every character needs no context.
    fn primary_stream<'a>(&'a self, text: &'a str) -> PrimaryStream<'a> {
        PrimaryStream {
            collator: self,
            chars: text.chars(),
            buffer: [0; 16],
            count: 0,
            next: 0,
        }
    }

    /// The part of the answer that most pairs of texts settle: the first primary difference, looked for in a
    /// window past the common beginning that grows when the windows agree. `None` when the primary weights
    /// do not decide (the texts are equal at the primary level, or an option needs the whole key).
    fn compare_primary(&self, left: &str, right: &str) -> Option<Ordering> {
        let s = &self.settings;
        if s.numeric || s.shifted || s.strength < 1 {
            return None;
        }
        let (lb, rb) = (left.as_bytes(), right.as_bytes());
        let mut common = 0;
        while common < lb.len() && common < rb.len() && lb[common] == rb[common] {
            common += 1;
        }
        while common > 0 && !left.is_char_boundary(common) {
            common -= 1;
        }
        // Back to a place where both texts can be cut: the character after it starts a piece.
        let cut_ok = |text: &str, at: usize| {
            text[at..]
                .chars()
                .next()
                .is_none_or(|c| self.starts_piece(c))
        };
        while common > 0 && !(cut_ok(left, common) && cut_ok(right, common)) {
            common -= 1;
            while common > 0 && !left.is_char_boundary(common) {
                common -= 1;
            }
        }
        // The usual case: both texts are plain from the cut on, and a primary weight differs soon.
        {
            let mut a = self.primary_stream(&left[common..]);
            let mut b = self.primary_stream(&right[common..]);
            loop {
                match (a.next_primary(), b.next_primary()) {
                    (Step::Weight(x), Step::Weight(y)) => {
                        if x != y {
                            return Some(x.cmp(&y));
                        }
                    }
                    (Step::End, Step::End) => return None,
                    (Step::End, Step::Weight(_)) => return Some(Ordering::Less),
                    (Step::Weight(_), Step::End) => return Some(Ordering::Greater),
                    _ => break,
                }
            }
        }
        // Context for rules that look back: the last few characters before the cut, from a starter on.
        let context = {
            let head = &left[..common];
            let mut at = common;
            let mut count = 0;
            for (index, c) in head.char_indices().rev() {
                at = index;
                count += 1;
                if count >= 12 && combining_class_of(c as u32) == 0 {
                    break;
                }
            }
            if head.is_empty() {
                at = 0;
            }
            normalize(&head[at..], Form::Nfd)
                .chars()
                .map(|c| c as u32)
                .collect::<Vec<u32>>()
        };
        let mut window = 24usize;
        loop {
            let mut sides: [(Vec<u64>, bool); 2] = [(Vec::new(), false), (Vec::new(), false)];
            for (side, text) in [left, right].into_iter().enumerate() {
                let tail = &text[common..];
                // `window` characters, then on to the next place the text can be cut.
                let mut end = tail.len();
                for (seen, (index, c)) in tail.char_indices().enumerate() {
                    if seen >= window && self.starts_piece(c) {
                        end = index;
                        break;
                    }
                }
                let mut chars = context.clone();
                let start = chars.len();
                chars.extend(normalize(&tail[..end], Form::Nfd).chars().map(|c| c as u32));
                let ces = self.elements_from(&chars, start);
                sides[side] = (
                    ces.iter()
                        .filter(|ce| ce.p != 0)
                        .map(|ce| self.rank(ce.p))
                        .collect(),
                    end == tail.len(),
                );
            }
            let ((a, a_done), (b, b_done)) = (&sides[0], &sides[1]);
            let shared = a.len().min(b.len());
            if let Some(at) = (0..shared).find(|&i| a[i] != b[i]) {
                return Some(a[at].cmp(&b[at]));
            }
            if *a_done && *b_done {
                return match a.len().cmp(&b.len()) {
                    Ordering::Equal => None,
                    other => Some(other),
                };
            }
            if window > left.len().max(right.len()) {
                return None;
            }
            window *= 8;
        }
    }

    /// Compares two texts in this collation.
    pub fn compare(&self, left: &str, right: &str) -> Ordering {
        if left == right {
            return Ordering::Equal;
        }
        if self.ducet {
            return self.sort_key(left).cmp(&self.sort_key(right));
        }
        if let Some(order) = self.compare_primary(left, right) {
            return order;
        }
        self.sort_key(left).cmp(&self.sort_key(right))
    }
}

enum Step {
    Weight(u64),
    End,
    Bail,
}

/// Primary weights read from simple characters without building any list.
struct PrimaryStream<'a> {
    collator: &'a Collator,
    chars: std::str::Chars<'a>,
    buffer: [u64; 16],
    count: usize,
    next: usize,
}

impl PrimaryStream<'_> {
    /// Adds the primary weights of one character that needs no context. With `ignorable_only` a character
    /// that has a primary weight is refused (a combining mark must not, or the order of marks would matter).
    fn push_plain(&mut self, cp: u32, ignorable_only: bool) -> bool {
        let collator = self.collator;
        if let Some(ces) = collator.tailoring.singles.get(&cp) {
            for ce in ces.iter().filter(|ce| ce.p != 0) {
                if ignorable_only || self.count == self.buffer.len() {
                    return false;
                }
                self.buffer[self.count] = collator.rank(ce.p);
                self.count += 1;
            }
            return true;
        }
        let root = collator.root();
        let value = root.single.get64(cp);
        if value >> 32 & 1 == 0 {
            if ignorable_only || self.count == self.buffer.len() {
                return false;
            }
            self.buffer[self.count] = {
                let mut implicit = Vec::new();
                root.implicit_into(cp, &mut implicit);
                collator.rank(implicit[0].p)
            };
            self.count += 1;
            return true;
        }
        let offset = (value & 0xff_ffff) as usize;
        let count = (value >> 24 & 0xff) as usize;
        for entry in offset..offset + count {
            let ce = root.ce(entry);
            if ce.p != 0 {
                if ignorable_only || self.count == self.buffer.len() {
                    return false;
                }
                self.buffer[self.count] = collator.rank(ce.p);
                self.count += 1;
            }
        }
        true
    }

    /// Whether a character takes no part in a contraction or a context rule.
    fn is_free(&self, cp: u32) -> bool {
        let c = self.collator;
        !c.tailoring.complex.contains(&cp)
            && !self.collator.root().complex.contains(&cp)
            && !c.tailoring.nonfirst.contains(&cp)
            && !self.collator.root().nonfirst.contains(&cp)
    }

    /// Adds one character's weights; false when the general path is needed.
    fn push_char(&mut self, c: char) -> bool {
        let cp = c as u32;
        if !self.is_free(cp) {
            return false;
        }
        if is_nfd_starter(cp) {
            return self.push_plain(cp, false);
        }
        if combining_class_of(cp) != 0 {
            return self.push_plain(cp, true);
        }
        // A character that decomposes (a Hangul syllable into its jamo too): its parts, each plain.
        for part in decompose_char(c, false) {
            let part = part as u32;
            if !self.is_free(part) {
                return false;
            }
            let ok = if combining_class_of(part) != 0 {
                self.push_plain(part, true)
            } else {
                self.push_plain(part, false)
            };
            if !ok {
                return false;
            }
        }
        true
    }

    fn next_primary(&mut self) -> Step {
        loop {
            if self.next < self.count {
                self.next += 1;
                return Step::Weight(self.buffer[self.next - 1]);
            }
            let Some(c) = self.chars.next() else {
                return Step::End;
            };
            self.count = 0;
            self.next = 0;
            if !self.push_char(c) {
                return Step::Bail;
            }
        }
    }
}

fn is_decimal(cp: u32) -> Option<u32> {
    char::from_u32(cp)
        .and_then(crate::props::decimal)
        .map(u32::from)
}

/// A run of decimal digits at `at` (any script): the index after it and the digit values.
fn numeric_run(chars: &[u32], at: usize) -> Option<(usize, Vec<u32>)> {
    is_decimal(chars[at])?;
    let mut digits = Vec::new();
    let mut i = at;
    while i < chars.len() {
        match is_decimal(chars[i]) {
            Some(d) => digits.push(d),
            None => break,
        }
        i += 1;
    }
    Some((i, digits))
}

fn numeric_elements(digits: &[u32], out: &mut Vec<Ce>) {
    let start = digits
        .iter()
        .position(|&d| d != 0)
        .unwrap_or(digits.len().saturating_sub(1));
    let significant = &digits[start..];
    for chunk in significant.chunks(0xFFFF) {
        let length = chunk.len() as u32;
        out.push(Ce {
            p: u64::from(0x1000_0000u32 + (length << 8)) << 24,
            s: COMMON_S,
            t: COMMON_T,
        });
        for &digit in chunk {
            out.push(Ce {
                p: u64::from(0x1100_0000u32 + digit * 0x100) << 24,
                s: COMMON_S,
                t: COMMON_T,
            });
        }
    }
}

// ---- the simple interface --------------------------------------------------------------------------------

/// Compares two texts in the order of `locale` (a BCP 47 tag, with optional `-u-` options). `""` and `root`
/// are the root order.
pub fn compare(left: &str, right: &str, locale: &str) -> Result<Ordering, String> {
    Ok(Collator::new(locale)?.compare(left, right))
}

/// The sort key of `text` in `locale`: byte-comparing two keys orders the texts.
pub fn sort_key(text: &str, locale: &str) -> Result<Vec<u8>, String> {
    Ok(Collator::new(locale)?.sort_key(text))
}
