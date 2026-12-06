//! The seeded random corpus: patterns from a grammar over a fixed alphabet, mutations of them
//! (most of which do not compile), and subjects drawn from the same alphabet.

use crate::esc;
use regex::{Regex, RegexBuilder};
use std::fmt::Write as _;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Characters the corpus draws from: ASCII, accented and special-folding letters, Greek (final
/// sigma), Kelvin and ohm signs, long s, CJK, kana, an emoji and the Turkish dotted/dotless i.
const ALPHABET: &[&str] = &[
    "a", "b", "c", "x", "y", "z", "A", "B", "C", "X", "0", "1", "9", "_", "-", " ", " ", ".", ",",
    "\n", "\r\n", "\t", "é", "É", "ß", "ſ", "K", "Σ", "σ", "ς", "Ω", "Ω", "日", "本", "ひ", "ア",
    "😀", "İ", "ı", "ǅ", "k", "s", "S", "ǆ", "Ǆ", "ᾈ", "ᾀ", "ΐ", "ΐ", "ﬃ", "ff", "é", "ñ", "Ñ",
];

const ATOMS: &[&str] = &[
    "a",
    "b",
    "c",
    "x",
    "y",
    "ab",
    "abc",
    "é",
    "ß",
    "σ",
    "日",
    "k",
    "K",
    "s",
    "ſ",
    "Σ",
    "ς",
    "\\.",
    "\\d",
    "\\D",
    "\\w",
    "\\W",
    "\\s",
    "\\S",
    "\\b",
    "\\B",
    "\\A",
    "\\z",
    "\\n",
    "\\t",
    "\\x41",
    "\\x{263a}",
    "\\u0041",
    "\\pL",
    "\\PL",
    "\\p{Lu}",
    "\\p{Ll}",
    "\\p{Greek}",
    "\\p{Han}",
    "\\p{Hiragana}",
    "\\p{Nd}",
    "\\p{Alphabetic}",
    "\\p{Script=Latin}",
    "\\p{scx=Latin}",
    "\\p{Uppercase}",
    "\\p{Any}",
    "\\p{ASCII}",
    "\\p{Cased_Letter}",
    "\\p{Sc}",
    "\\pN",
    "\\p{Zs}",
    ".",
    ".",
    "^",
    "$",
    "(?m:^)",
    "(?m:$)",
    "(?s:.)",
    "(?-s:.)",
    "(?i:k)",
    "(?i:s)",
    "[a-z]",
    "[^a-c]",
    "[abc]",
    "[\\d\\s]",
    "[a-z&&[^aeiou]]",
    "[[:alpha:]]",
    "[\\p{L}--[a-z]]",
    "[a-zA-Z0-9_]",
    "[é-ü]",
    "[^\\n]",
    "[\\w&&\\p{Greek}]",
    "[a-c~~b-d]",
    "[[:^digit:]]",
    "[σς]",
    "[\\x00-\\x7f]",
    "[[:word:]]",
    "[\\pL&&\\p{Lu}]",
    "[-a]",
    "[a-]",
    "[\\]]",
    "[]a]",
    "[\\^a]",
    "\\x{1F600}",
    "\\u{3b1}",
    "\\p{Latin}",
    "\\p{Cyrillic}",
    "\\P{Greek}",
    "\\p{gc=Lu}",
    "\\p{General_Category=Letter}",
    "\\p{Script_Extensions=Greek}",
    "\\p{White_Space}",
    "\\p{Emoji}",
    "\\p{Age=V6_0}",
    "\\p{Word_Break=Newline}",
    "\\p{Sentence_Break=Sep}",
];

const REPS: &[&str] = &[
    "*", "+", "?", "*?", "+?", "??", "{2}", "{1,3}", "{2,}", "{0,2}", "{0}", "{1,2}?", "{2,}?",
    "{3}?", "{0,1}",
];

pub fn gen_pattern(rng: &mut Rng, depth: usize, names: &mut usize) -> String {
    // alternation of 1..3 concatenations
    let alts = if depth == 0 { 1 } else { 1 + rng.below(3) };
    let mut out = String::new();
    for index in 0..alts {
        if index > 0 {
            out.push('|');
        }
        let items = if rng.chance(8) { 0 } else { 1 + rng.below(4) };
        for _ in 0..items {
            let mut piece = String::new();
            let choice = rng.below(100);
            if depth > 0 && choice < 22 {
                let inner = gen_pattern(rng, depth - 1, names);
                match rng.below(9) {
                    0..=2 => {
                        let _ = write!(piece, "({inner})");
                    }
                    3 | 4 => {
                        let _ = write!(piece, "(?:{inner})");
                    }
                    5 => {
                        *names += 1;
                        let _ = write!(piece, "(?P<n{}>{inner})", names);
                    }
                    6 => {
                        *names += 1;
                        let _ = write!(piece, "(?<n{}>{inner})", names);
                    }
                    7 => {
                        let flag =
                            *rng.pick(&["i", "s", "m", "U", "x", "-i", "i-s", "R", "u", "-u"]);
                        let _ = write!(piece, "(?{flag}:{inner})");
                    }
                    _ => {
                        let _ = write!(piece, "(?:{inner})");
                    }
                }
            } else if choice < 26 {
                let flag = *rng.pick(&[
                    "i", "s", "m", "U", "-i", "-s", "-m", "i-m", "sm", "R", "x", "u", "-u",
                ]);
                let _ = write!(piece, "(?{flag})");
                out.push_str(&piece);
                continue;
            } else {
                piece.push_str(rng.pick(ATOMS));
            }
            out.push_str(&piece);
            if rng.chance(30) {
                out.push_str(rng.pick(REPS));
            }
        }
    }
    out
}

fn gen_subject(rng: &mut Rng, pattern: &str) -> String {
    let mut out = String::new();
    let len = if rng.chance(10) { 0 } else { rng.below(24) };
    let literals: Vec<char> = pattern.chars().filter(|c| c.is_alphanumeric()).collect();
    for _ in 0..len {
        if !literals.is_empty() && rng.chance(25) {
            out.push(*rng.pick(&literals));
        } else {
            out.push_str(rng.pick(ALPHABET));
        }
    }
    out
}

fn mutate(rng: &mut Rng, pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    if chars.is_empty() {
        return "(".to_string();
    }
    let at = rng.below(chars.len());
    let special: Vec<char> = "()[]{}*+?|\\^$.-&~#<>=!:P,0123456789xuipsmUR"
        .chars()
        .collect();
    let mut out: Vec<char> = chars.clone();
    match rng.below(5) {
        0 => out.truncate(at),
        1 => {
            out.remove(at);
        }
        2 => out.insert(at, *rng.pick(&special)),
        3 => out[at] = *rng.pick(&special),
        _ => {
            let other = rng.below(chars.len());
            out.swap(at, other);
        }
    }
    out.into_iter().collect()
}

fn spans_text(spans: impl Iterator<Item = Option<(usize, usize)>>) -> String {
    let mut parts = Vec::new();
    for span in spans {
        parts.push(match span {
            Some((s, e)) => format!("{s}:{e}"),
            None => "-".to_string(),
        });
    }
    parts.join(",")
}

pub fn build(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
}

/// The result columns for one pattern and subject (without the pattern and subject).
pub fn record(pattern: &str, subject: &str) -> String {
    let regex = match build(pattern) {
        Ok(regex) => regex,
        Err(error) => return format!("err\t{}", esc(&error.to_string())),
    };
    let mut out = String::from("ok");
    let names: Vec<String> = regex
        .capture_names()
        .map(|name| name.unwrap_or("-").to_string())
        .collect();
    let _ = write!(out, "\t{}\t{}", regex.captures_len(), esc(&names.join(",")));
    let _ = write!(out, "\t{}", u8::from(regex.is_match(subject)));
    match regex.captures(subject) {
        Some(caps) => {
            let _ = write!(
                out,
                "\t{}",
                spans_text(caps.iter().map(|m| m.map(|m| (m.start(), m.end()))))
            );
        }
        None => out.push_str("\tnone"),
    }
    let mut all = Vec::new();
    for caps in regex.captures_iter(subject).take(60) {
        all.push(spans_text(
            caps.iter().map(|m| m.map(|m| (m.start(), m.end()))),
        ));
    }
    let _ = write!(
        out,
        "\t{}",
        if all.is_empty() {
            "none".to_string()
        } else {
            all.join(";")
        }
    );
    let _ = write!(out, "\t{}", esc(&regex.replace_all(subject, "<$0|$1>")));
    let _ = write!(out, "\t{}", esc(&regex.replace(subject, "<$0|$1>")));
    let pieces: Vec<String> = regex.split(subject).take(60).map(esc).collect();
    let _ = write!(out, "\t{}", pieces.join("\u{1f}"));
    let pieces: Vec<String> = regex.splitn(subject, 3).map(esc).collect();
    let _ = write!(out, "\t{}", pieces.join("\u{1f}"));
    let mut mid = subject.len() / 2;
    while !subject.is_char_boundary(mid) {
        mid -= 1;
    }
    let _ = write!(out, "\t{mid}");
    match regex.find_at(subject, mid) {
        Some(m) => {
            let _ = write!(out, "\t{}:{}", m.start(), m.end());
        }
        None => out.push_str("\tnone"),
    }
    out
}

pub fn run(path: &str) {
    let mut rng = Rng::new(0x5EED_0008);
    let mut lines = String::new();
    let (mut compiled, mut rejected) = (0, 0);
    let mut names = 0;
    for index in 0..10_000 {
        let base = gen_pattern(&mut rng, 3, &mut names);
        let pattern = if index % 5 == 4 {
            mutate(&mut rng, &base)
        } else {
            base
        };
        let subject = gen_subject(&mut rng, &pattern);
        let result = record(&pattern, &subject);
        if result.starts_with("ok") {
            compiled += 1;
        } else {
            rejected += 1;
        }
        let _ = writeln!(lines, "{}\t{}\t{}", esc(&pattern), esc(&subject), result);
    }
    std::fs::write(path, lines).unwrap();
    eprintln!("corpus: {compiled} compile, {rejected} rejected");
}
