//! Random patterns over random texts: the engine against itself without its shortcuts, and against
//! the `regex` crate. Arguments: a seed and a number of patterns. Prints each disagreement, then
//! the totals; exits with 1 when there was one. The generator is that of
//! `crates/regex/tests/short_texts.rs`.
//!   cargo run --release --example random_agreement -- 13580246801 30000
use guion_regex::{Flags, Iteration, Regex};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const ATOMS: &[&str] = &[
    "a",
    "b",
    "c",
    "x",
    ".",
    r"\w",
    r"\W",
    r"\d",
    r"\s",
    r"\b",
    r"\B",
    "[a-c]",
    "[^a]",
    r"\pL",
    "é",
    "δ",
    "💩",
    "(?i:a)",
    "(?-u:\\w)",
    "^",
    "$",
    "(?m:^)",
    "(?m:$)",
    "",
    "ab",
    "abc",
    "[ab]",
];

fn pattern(rng: &mut Rng, depth: usize) -> String {
    match rng.below(if depth == 0 { 3 } else { 9 }) {
        0..=2 => ATOMS[rng.below(ATOMS.len())].to_string(),
        3 | 4 => format!("{}{}", pattern(rng, depth - 1), pattern(rng, depth - 1)),
        5 => format!(
            "(?:{}|{})",
            pattern(rng, depth - 1),
            pattern(rng, depth - 1)
        ),
        6 => format!(
            "(?:{}){}",
            pattern(rng, depth - 1),
            ["*", "+", "?", "{2}", "*?", "{1,3}"][rng.below(6)]
        ),
        // Several ways (a union, which the search may leave some ways of out).
        8 if depth > 1 => {
            let ways: Vec<String> = (0..4 + rng.below(3))
                .map(|_| pattern(rng, depth - 2))
                .collect();
            format!("({})", ways.join("|"))
        }
        _ => format!("({})", pattern(rng, depth - 1)),
    }
}

const PIECES: &[&str] = &[
    "a", "b", "c", "x", " ", "\n", "é", "δ", "💩", "1", "_", "ab", "abc",
];

fn text(rng: &mut Rng, most: usize) -> String {
    (0..rng.below(most))
        .map(|_| PIECES[rng.below(PIECES.len())])
        .collect()
}

type Found = Vec<Vec<Option<(usize, usize)>>>;

fn all(re: &Regex, hay: &str, captures: bool, mode: Iteration) -> Found {
    let mut out = vec![];
    let mut it = if captures {
        re.captures_iter(hay, mode)
    } else {
        re.find_iter(hay, mode)
    };
    while let Some(m) = it.next_match().unwrap() {
        out.push((0..m.len()).map(|g| m.get(g)).collect());
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut rng = Rng(args[1].parse().unwrap());
    let rounds: usize = args[2].parse().unwrap();
    let (mut patterns, mut texts, mut bad) = (0u64, 0u64, 0u64);
    for round in 0..rounds {
        let pat = pattern(&mut rng, 3);
        let (unicode, i) = (round % 5 != 0, round % 7 == 0);
        let flags = Flags {
            unicode,
            i,
            ..Default::default()
        };
        let (Ok(fast), Ok(slow)) = (
            Regex::new(&pat, flags),
            Regex::without_shortcuts(&pat, flags),
        ) else {
            continue;
        };
        let theirs = regex::RegexBuilder::new(&pat)
            .unicode(unicode)
            .case_insensitive(i)
            .build()
            .ok();
        patterns += 1;
        for k in 0..40 {
            let most = match k {
                0..=24 => 9,
                25..=37 => 60,
                _ => 400,
            };
            let hay = text(&mut rng, most);
            texts += 1;
            let mut wrong = None;
            for mode in [Iteration::Rust, Iteration::Python] {
                for captures in [false, true] {
                    if all(&fast, &hay, captures, mode) != all(&slow, &hay, captures, mode) {
                        wrong = Some("without shortcuts");
                    }
                }
            }
            if let Some(re) = &theirs {
                let groups: Found = re
                    .captures_iter(&hay)
                    .map(|c| {
                        (0..c.len())
                            .map(|g| c.get(g).map(|m| (m.start(), m.end())))
                            .collect()
                    })
                    .collect();
                let spans: Found = re
                    .find_iter(&hay)
                    .map(|m| vec![Some((m.start(), m.end()))])
                    .collect();
                let mine: Found = all(&fast, &hay, false, Iteration::Rust)
                    .into_iter()
                    .map(|m| vec![m[0]])
                    .collect();
                if all(&fast, &hay, true, Iteration::Rust) != groups || mine != spans {
                    wrong = Some("regex crate");
                }
            }
            if let Some(other) = wrong {
                println!("DIFFERS from {other}: {pat:?} unicode {unicode} i {i} on {hay:?}");
                bad += 1;
                break;
            }
        }
    }
    println!("{patterns} patterns, {texts} texts, {bad} patterns that differ");
    std::process::exit(i32::from(bad > 0));
}
