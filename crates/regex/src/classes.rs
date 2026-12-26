//! Character classes as sorted, disjoint, inclusive ranges of scalar values, and the Unicode data
//! behind them: general categories, scripts, binary properties, ages, segmentation breaks, the Perl
//! classes and simple case folding, all from `guion-unicode`.

use crate::names::{BINARY, PROPERTY_NAMES, PROPERTY_VALUES};
use guion_sort::ColdSort as _;
use guion_unicode::{case, props, query};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub type Ranges = Vec<(u32, u32)>;

const MAX: u32 = 0x10FFFF;

/// Sorts and merges ranges, dropping the surrogate gap's contents.
pub fn normalize(mut ranges: Ranges) -> Ranges {
    ranges.cold_sort_unstable();
    let mut out: Ranges = Vec::with_capacity(ranges.len());
    for (lo, hi) in ranges {
        if let Some(last) = out.last_mut() {
            if lo <= last.1.saturating_add(1) {
                last.1 = last.1.max(hi);
                continue;
            }
        }
        out.push((lo, hi));
    }
    out
}

/// The complement within `0..=max` (the scalar values when `max` is 0x10FFFF).
pub fn negate(ranges: &Ranges, max: u32) -> Ranges {
    let mut out = Ranges::new();
    let mut next = 0u32;
    for &(lo, hi) in ranges {
        if lo > next {
            out.push((next, lo - 1));
        }
        next = hi.saturating_add(1);
    }
    if next <= max {
        out.push((next, max));
    }
    if max == MAX {
        out = remove_surrogates(out);
    }
    out
}

/// Removes U+D800..=U+DFFF from a set of ranges.
pub fn remove_surrogates(ranges: Ranges) -> Ranges {
    let mut out = Ranges::new();
    for (lo, hi) in ranges {
        if hi < 0xD800 || lo > 0xDFFF {
            out.push((lo, hi));
            continue;
        }
        if lo < 0xD800 {
            out.push((lo, 0xD7FF));
        }
        if hi > 0xDFFF {
            out.push((0xE000, hi));
        }
    }
    out
}

pub fn union(a: &Ranges, b: &Ranges) -> Ranges {
    let mut all = a.clone();
    all.extend_from_slice(b);
    normalize(all)
}

pub fn intersect(a: &Ranges, b: &Ranges) -> Ranges {
    let (mut i, mut j) = (0, 0);
    let mut out = Ranges::new();
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

pub fn difference(a: &Ranges, b: &Ranges) -> Ranges {
    intersect(a, &negate(b, MAX))
}

pub fn symmetric_difference(a: &Ranges, b: &Ranges) -> Ranges {
    union(&difference(a, b), &difference(b, a))
}

pub fn contains(ranges: &[(u32, u32)], c: u32) -> bool {
    ranges
        .binary_search_by(|&(lo, hi)| {
            if c < lo {
                std::cmp::Ordering::Greater
            } else if c > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

// ---- case folding ----

struct Orbits {
    /// Characters with a non-trivial orbit, sorted, and the index of their orbit.
    members: Vec<(u32, u32)>,
    orbits: Vec<Vec<u32>>,
}

fn orbits() -> &'static Orbits {
    static ORBITS: OnceLock<Orbits> = OnceLock::new();
    ORBITS.get_or_init(|| {
        let mut by_fold: HashMap<u32, Vec<u32>> = HashMap::new();
        for cp in 0..=MAX {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            let f = case::fold_simple_char(c) as u32;
            if f != cp {
                let entry = by_fold.entry(f).or_default();
                if entry.is_empty() {
                    entry.push(f);
                }
                entry.push(cp);
            }
        }
        let mut orbits: Vec<Vec<u32>> = by_fold.into_values().collect();
        for orbit in &mut orbits {
            orbit.cold_sort_unstable();
        }
        orbits.cold_sort();
        let mut members = Vec::new();
        for (index, orbit) in orbits.iter().enumerate() {
            for &c in orbit {
                members.push((c, index as u32));
            }
        }
        members.cold_sort_unstable();
        Orbits { members, orbits }
    })
}

/// Every character equal to `c` under simple case folding (including `c`); `None` when `c` has no
/// other case.
pub fn orbit(c: char) -> Option<&'static [u32]> {
    let cp = c as u32;
    // ASCII letters other than k and s fold only to their other case.
    let table = orbits();
    table
        .members
        .binary_search_by_key(&cp, |&(member, _)| member)
        .ok()
        .map(|at| table.orbits[table.members[at].1 as usize].as_slice())
}

/// Adds the simple case-folding orbit of every character in the class.
pub fn case_fold(ranges: &Ranges) -> Ranges {
    let table = orbits();
    let mut out = ranges.clone();
    // Members are sorted by code point; walk the ones inside each range.
    for &(lo, hi) in ranges {
        let start = table.members.partition_point(|&(m, _)| m < lo);
        for &(member, index) in &table.members[start..] {
            if member > hi {
                break;
            }
            for &other in &table.orbits[index as usize] {
                out.push((other, other));
            }
        }
    }
    normalize(out)
}

/// ASCII-only case folding of a class.
pub fn case_fold_ascii(ranges: &Ranges) -> Ranges {
    let mut out = ranges.clone();
    for &(lo, hi) in ranges {
        let (lo_u, hi_u) = (lo.max(b'a' as u32), hi.min(b'z' as u32));
        if lo_u <= hi_u {
            out.push((lo_u - 32, hi_u - 32));
        }
        let (lo_l, hi_l) = (lo.max(b'A' as u32), hi.min(b'Z' as u32));
        if lo_l <= hi_l {
            out.push((lo_l + 32, hi_l + 32));
        }
    }
    normalize(out)
}

// ---- building classes from properties ----

/// Builds the class of characters satisfying `predicate`: the assigned planes are scanned, the
/// uniform regions beyond them are sampled, and the noncharacters are checked one by one.
fn scan(predicate: impl Fn(char) -> bool) -> Ranges {
    let mut out = Ranges::new();
    let mut run: Option<(u32, u32)> = None;
    for cp in (0..=0x3FFFFu32).chain(0xE0000..=0xE0FFF) {
        let hit = char::from_u32(cp).is_some_and(&predicate);
        match (&mut run, hit) {
            (Some(r), true) if r.1 + 1 == cp => r.1 = cp,
            (_, true) => {
                out.extend(run.take());
                run = Some((cp, cp));
            }
            _ => {}
        }
    }
    out.extend(run);
    for (lo, hi, sample) in [
        (0x40000u32, 0xDFFFFu32, 0x40000u32),
        (0xE1000, 0xEFFFF, 0xE1000),
        (0xF0000, 0x10FFFF, 0xF0000),
    ] {
        if predicate(char::from_u32(sample).unwrap()) {
            out.push((lo, hi));
        }
    }
    let mut result = normalize(out);
    for plane in 4..=0x10u32 {
        for nc in [plane << 16 | 0xFFFE, plane << 16 | 0xFFFF] {
            let truth = predicate(char::from_u32(nc).unwrap());
            if truth != contains(&result, nc) {
                result = if truth {
                    union(&result, &vec![(nc, nc)])
                } else {
                    difference(&result, &vec![(nc, nc)])
                };
            }
        }
    }
    result
}

type Cache = Mutex<HashMap<String, Arc<Ranges>>>;

fn cached(key: &str, build: impl FnOnce() -> Ranges) -> Arc<Ranges> {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(key) {
        return Arc::clone(found);
    }
    let built = Arc::new(build());
    cache
        .lock()
        .unwrap()
        .insert(key.to_string(), Arc::clone(&built));
    built
}

fn loose(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn gc_codes(canonical: &str) -> &'static [&'static str] {
    match canonical {
        "Cased_Letter" => &["Lu", "Ll", "Lt"],
        "Close_Punctuation" => &["Pe"],
        "Connector_Punctuation" => &["Pc"],
        "Control" => &["Cc"],
        "Currency_Symbol" => &["Sc"],
        "Dash_Punctuation" => &["Pd"],
        "Decimal_Number" => &["Nd"],
        "Enclosing_Mark" => &["Me"],
        "Final_Punctuation" => &["Pf"],
        "Format" => &["Cf"],
        "Initial_Punctuation" => &["Pi"],
        "Letter" => &["Lu", "Ll", "Lt", "Lm", "Lo"],
        "Letter_Number" => &["Nl"],
        "Line_Separator" => &["Zl"],
        "Lowercase_Letter" => &["Ll"],
        "Mark" => &["Mn", "Mc", "Me"],
        "Math_Symbol" => &["Sm"],
        "Modifier_Letter" => &["Lm"],
        "Modifier_Symbol" => &["Sk"],
        "Nonspacing_Mark" => &["Mn"],
        "Number" => &["Nd", "Nl", "No"],
        "Open_Punctuation" => &["Ps"],
        "Other" => &["Cc", "Cf", "Cs", "Co", "Cn"],
        "Other_Letter" => &["Lo"],
        "Other_Number" => &["No"],
        "Other_Punctuation" => &["Po"],
        "Other_Symbol" => &["So"],
        "Paragraph_Separator" => &["Zp"],
        "Private_Use" => &["Co"],
        "Punctuation" => &["Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po"],
        "Separator" => &["Zs", "Zl", "Zp"],
        "Space_Separator" => &["Zs"],
        "Spacing_Mark" => &["Mc"],
        "Surrogate" => &["Cs"],
        "Symbol" => &["Sm", "Sc", "Sk", "So"],
        "Titlecase_Letter" => &["Lt"],
        "Unassigned" => &["Cn"],
        "Uppercase_Letter" => &["Lu"],
        _ => &[],
    }
}

/// Why a property query failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyError {
    NotFound,
    ValueNotFound,
}

/// What a `\p{...}` query names, before it is turned into a class.
#[derive(Debug)]
pub enum Query<'a> {
    OneLetter(char),
    Binary(&'a str),
    ByValue { name: &'a str, value: &'a str },
}

/// Lowercases and drops ` `, `_` and `-` and a leading `is`.
fn normalize_name(text: &str) -> String {
    let mut bytes: Vec<u8> = Vec::new();
    let raw = text.as_bytes();
    let start = if raw.len() >= 2 && raw[..2].eq_ignore_ascii_case(b"is") {
        2
    } else {
        0
    };
    for &b in &raw[start..] {
        if matches!(b, b' ' | b'_' | b'-') || !b.is_ascii() {
            continue;
        }
        bytes.push(b.to_ascii_lowercase());
    }
    // `isc` is the alias of ISO_Comment; the prefix rule would turn it into `c`.
    if start == 2 && bytes == b"c" {
        return "isc".to_string();
    }
    String::from_utf8(bytes).unwrap_or_default()
}

fn canonical_prop(norm: &str) -> Option<&'static str> {
    PROPERTY_NAMES
        .binary_search_by_key(&norm, |&(n, _)| n)
        .ok()
        .map(|i| PROPERTY_NAMES[i].1)
}

fn property_values(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    PROPERTY_VALUES
        .binary_search_by_key(&name, |&(n, _)| n)
        .ok()
        .map(|i| PROPERTY_VALUES[i].1)
}

fn canonical_value(values: &[(&'static str, &'static str)], norm: &str) -> Option<&'static str> {
    values
        .binary_search_by_key(&norm, |&(n, _)| n)
        .ok()
        .map(|i| values[i].1)
}

fn canonical_gencat(norm: &str) -> Option<&'static str> {
    match norm {
        "any" => Some("Any"),
        "assigned" => Some("Assigned"),
        "ascii" => Some("ASCII"),
        _ => canonical_value(property_values("General_Category")?, norm),
    }
}

fn canonical_script(norm: &str) -> Option<&'static str> {
    canonical_value(property_values("Script")?, norm)
}

enum Canonical {
    Binary(&'static str),
    GeneralCategory(&'static str),
    Script(&'static str),
    ByValue(&'static str, &'static str),
}

fn canonicalize(query: &Query) -> Result<Canonical, PropertyError> {
    let canonical_binary = |name: &str| -> Result<Canonical, PropertyError> {
        let norm = normalize_name(name);
        if norm != "cf" && norm != "sc" && norm != "lc" {
            if let Some(canon) = canonical_prop(&norm) {
                return Ok(Canonical::Binary(canon));
            }
        }
        if let Some(canon) = canonical_gencat(&norm) {
            return Ok(Canonical::GeneralCategory(canon));
        }
        if let Some(canon) = canonical_script(&norm) {
            return Ok(Canonical::Script(canon));
        }
        Err(PropertyError::NotFound)
    };
    match *query {
        Query::OneLetter(c) => canonical_binary(&c.to_string()),
        Query::Binary(name) => canonical_binary(name),
        Query::ByValue { name, value } => {
            let name = normalize_name(name);
            let value = normalize_name(value);
            let canon = canonical_prop(&name).ok_or(PropertyError::NotFound)?;
            Ok(match canon {
                "General_Category" => Canonical::GeneralCategory(
                    canonical_gencat(&value).ok_or(PropertyError::ValueNotFound)?,
                ),
                "Script" => {
                    Canonical::Script(canonical_script(&value).ok_or(PropertyError::ValueNotFound)?)
                }
                _ => {
                    let values = property_values(canon).ok_or(PropertyError::ValueNotFound)?;
                    let canon_value =
                        canonical_value(values, &value).ok_or(PropertyError::ValueNotFound)?;
                    Canonical::ByValue(canon, canon_value)
                }
            })
        }
    }
}

fn version_of(canonical: &str) -> Option<(u32, u32)> {
    let rest = canonical.strip_prefix('V')?;
    let (major, minor) = rest.split_once('_')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn age_of(c: char) -> Option<(u32, u32)> {
    let text = props::age(c);
    let (major, minor) = text.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Values the `regex` crate has no class for: the ones it cannot represent (surrogates) and the
/// script and break-property values it does not list. Queries naming them
/// are rejected exactly as it rejects them.
fn is_unsupported(canon: &Canonical) -> bool {
    match canon {
        Canonical::GeneralCategory(name) => *name == "Surrogate",
        Canonical::Script(name) => matches!(*name, "Katakana_Or_Hiragana" | "Unknown"),
        Canonical::ByValue(property, value) => match *property {
            "Script_Extensions" => matches!(*value, "Katakana_Or_Hiragana" | "Unknown"),
            "Age" => *value == "Unassigned",
            "Grapheme_Cluster_Break" | "Word_Break" => {
                matches!(
                    *value,
                    "Other" | "E_Base" | "E_Base_GAZ" | "E_Modifier" | "Glue_After_Zwj"
                )
            }
            "Sentence_Break" => *value == "Other",
            _ => false,
        },
        Canonical::Binary(_) => false,
    }
}

/// The class a `\p{...}` query names.
pub fn property_class(query: &Query) -> Result<Arc<Ranges>, PropertyError> {
    let canon = canonicalize(query)?;
    if is_unsupported(&canon) {
        return Err(if matches!(query, Query::ByValue { .. }) {
            PropertyError::ValueNotFound
        } else {
            PropertyError::NotFound
        });
    }
    Ok(match canon {
        Canonical::Binary(name) => {
            if !BINARY.contains(&name) {
                return Err(PropertyError::NotFound);
            }
            cached(&format!("b:{name}"), || {
                scan(|c| {
                    props::binary_property(c, name)
                        .or_else(|| props::other_property(c, name))
                        .unwrap_or(false)
                })
            })
        }
        Canonical::GeneralCategory("Any") => Arc::new(vec![(0, 0xD7FF), (0xE000, MAX)]),
        Canonical::GeneralCategory("Assigned") => cached("gc:Assigned", || {
            scan(|c| props::general_category(c) != "Cn")
        }),
        Canonical::GeneralCategory("ASCII") => Arc::new(vec![(0, 0x7F)]),
        Canonical::GeneralCategory(name) => {
            let codes = gc_codes(name);
            if name == "Surrogate" {
                return Ok(Arc::new(Ranges::new()));
            }
            cached(&format!("gc:{name}"), || {
                scan(|c| codes.contains(&props::general_category(c)))
            })
        }
        Canonical::Script(name) => {
            let want = loose(name);
            cached(&format!("sc:{name}"), || {
                scan(|c| loose(props::script(c)) == want)
            })
        }
        Canonical::ByValue("Script_Extensions", name) => {
            let want = loose(name);
            cached(&format!("scx:{name}"), || {
                scan(|c| props::script_extensions(c).iter().any(|s| loose(s) == want))
            })
        }
        Canonical::ByValue("Age", name) => {
            let version = version_of(name).ok_or(PropertyError::ValueNotFound)?;
            cached(&format!("age:{name}"), || {
                scan(|c| age_of(c).is_some_and(|age| age <= version))
            })
        }
        Canonical::ByValue(property, name) => {
            let key = match property {
                "Grapheme_Cluster_Break" => "gcb",
                "Sentence_Break" => "sb",
                "Word_Break" => "wb",
                _ => return Err(PropertyError::NotFound),
            };
            let want = loose(name);
            cached(&format!("{key}:{name}"), || {
                scan(|c| query::property(c, key).is_some_and(|value| loose(&value) == want))
            })
        }
    })
}

pub fn perl_digit() -> Arc<Ranges> {
    cached("perl:d", || scan(|c| props::general_category(c) == "Nd"))
}

pub fn perl_space() -> Arc<Ranges> {
    cached("perl:s", || scan(props::is_white_space))
}

pub fn perl_word() -> Arc<Ranges> {
    cached("perl:w", || {
        scan(|c| {
            props::is_alphabetic(c)
                || matches!(props::general_category(c), "Mn" | "Mc" | "Me" | "Nd" | "Pc")
                || c == '\u{200C}'
                || c == '\u{200D}'
        })
    })
}

pub const ASCII_WORD: [(u32, u32); 4] = [(48, 57), (65, 90), (95, 95), (97, 122)];
pub const ASCII_DIGIT: [(u32, u32); 1] = [(48, 57)];
pub const ASCII_SPACE: [(u32, u32); 2] = [(9, 13), (32, 32)];

/// Whether `c` is a Unicode word character (the class `\w` matches).
pub fn is_word_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    // A bitmap for the basic multilingual plane; the rest searches the ranges.
    static BMP: std::sync::OnceLock<(Box<[u64; 1024]>, Arc<Ranges>)> = std::sync::OnceLock::new();
    let (bmp, ranges) = BMP.get_or_init(|| {
        let ranges = perl_word();
        let mut bits = Box::new([0u64; 1024]);
        for &(lo, hi) in ranges.iter() {
            for code in lo..=hi.min(0xFFFF) {
                bits[(code / 64) as usize] |= 1 << (code % 64);
            }
        }
        (bits, ranges)
    });
    let code = c as u32;
    if code <= 0xFFFF {
        return bmp[(code / 64) as usize] >> (code % 64) & 1 != 0;
    }
    contains(ranges, code)
}
