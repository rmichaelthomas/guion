//! Lane C (catastrophic patterns run in linear time on the automata path, the backtracker stops
//! on its budget) and lane D (truncations and mutations of patterns and subjects never panic).

use guion_regex::{Engine, ErrorKind, Flags, Iteration, Regex};
use std::time::{Duration, Instant};

fn haystack(unit: &str, bytes: usize) -> String {
    unit.repeat(bytes / unit.len() + 1)
}

#[test]
fn catastrophic_patterns_run_in_linear_time_on_the_automata_path() {
    let cases: &[(&str, String)] = &[
        (r"(a+)+$", haystack("a", 100_000) + "b"),
        (r"(a|aa)*b", haystack("a", 100_000)),
        (r"(a*)*b", haystack("a", 100_000)),
        (r"(x+x+)+y", haystack("x", 100_000)),
        (r"(a|a)*$", haystack("a", 100_000) + "!"),
        (r"(.*a){20}", haystack("a", 100_000)),
        (r"(?:a?){30}a{30}", haystack("a", 100_000)),
        (r"^(([a-z])+.)+[A-Z]([a-z])+$", haystack("a", 100_000) + "!"),
        (r"(\w+\s?)*$", haystack("word ", 100_000) + "!"),
        (r"(a+)+(b+)+c", haystack("ab", 100_000)),
    ];
    let started = Instant::now();
    for (pattern, text) in cases {
        let regex = Regex::new(pattern, Flags::default()).unwrap();
        assert_eq!(regex.engine(), Engine::Automata, "{pattern}");
        let one = Instant::now();
        let _ = regex.find_at(text, 0).unwrap();
        let _ = regex.captures_at(text, 0).unwrap();
        let mut count = 0;
        let mut it = regex.find_iter(text, Iteration::Rust);
        while it.next_match().unwrap().is_some() {
            count += 1;
            if count > 200_000 {
                break;
            }
        }
        assert!(
            one.elapsed() < Duration::from_secs(10),
            "{pattern} took {:?}",
            one.elapsed()
        );
    }
    eprintln!(
        "{} catastrophic patterns in {:?}",
        cases.len(),
        started.elapsed()
    );
}

#[test]
fn the_backtracker_stops_on_its_step_budget() {
    // A Python-only feature sends the pattern to the backtracker; these blow up exponentially.
    for pattern in [
        r"(a+)+(?=b)\1c",
        r"(?:a|aa)+(?>b)?\Z(?=x)",
        r"((a+)+)+\2(?!a)b",
    ] {
        let regex = Regex::new(pattern, Flags::default()).unwrap();
        assert_eq!(regex.engine(), Engine::Backtracking, "{pattern}");
        let text = haystack("a", 40_000);
        let started = Instant::now();
        // Finishing is fine; hanging is not.
        if let Err(error) = regex.find_at(&text, 0) {
            assert_eq!(error.kind, ErrorKind::Limit, "{pattern}");
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{pattern} took {:?}",
            started.elapsed()
        );
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "*",
    "+",
    "?",
    "|",
    "^",
    "$",
    ".",
    "\\",
    "\\1",
    "\\p{L}",
    "\\b",
    "(?i)",
    "(?=",
    "(?!",
    "(?<=",
    "(?>",
    "(?P<n>",
    "(?(1)",
    "a",
    "é",
    "日",
    "{2,3}",
    "*+",
    "--",
    "&&",
    "[:alpha:]",
    "\\x{110000}",
    "\\u{",
    "(?#",
    "(?x)",
    "\\z",
    "\\pN",
    "-",
    "\n",
];

fn exercise(pattern: &str, subject: &str) {
    let flags = [
        Flags::default(),
        Flags {
            i: true,
            m: true,
            s: true,
            ..Flags::default()
        },
    ];
    for flags in flags {
        let Ok(regex) = Regex::with_limit(pattern, flags, 1 << 20) else {
            continue;
        };
        let _ = regex.is_match_at(subject, 0);
        let _ = regex.captures_at(subject, 0);
        let mut it = regex.captures_iter(subject, Iteration::Python);
        for _ in 0..50 {
            match it.next_match() {
                Ok(Some(_)) => {}
                _ => break,
            }
        }
    }
}

#[test]
fn truncations_and_mutations_never_panic() {
    let seeds = [
        r"(?P<year>\d{4})-(?P<month>\d{2})-(?P<day>\d{2})",
        r"\b(\w+)\s+\1\b",
        r"(?i)straße|STRASSE|[a-z&&[^aeiou]]+",
        r"(?<=\$)\d+(?:\.\d\d)?(?![\d.])",
        r"^(?:[^\W\d_]+|\p{Han}+)(?:-[\p{Greek}]{1,3})*$",
        r"(?(1)a|b)(x)?(?>a+)b*+",
    ];
    let subject = "2026-12-05 straße STRASSE hello hello $12.50 日本語 αβγ-abc (x)aab\n";
    let mut cases = 0;
    for seed in seeds {
        let chars: Vec<char> = seed.chars().collect();
        for cut in 0..=chars.len() {
            let truncated: String = chars[..cut].iter().collect();
            exercise(&truncated, subject);
            cases += 1;
        }
    }
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..10_000 {
        let seed = seeds[rng.below(seeds.len())];
        let mut chars: Vec<char> = seed.chars().collect();
        for _ in 0..1 + rng.below(3) {
            let at = rng.below(chars.len() + 1);
            match rng.below(3) {
                0 if at < chars.len() => {
                    chars.remove(at);
                }
                1 => {
                    let piece: Vec<char> = PIECES[rng.below(PIECES.len())].chars().collect();
                    for (i, c) in piece.into_iter().enumerate() {
                        chars.insert((at + i).min(chars.len()), c);
                    }
                }
                _ if at < chars.len() => {
                    chars[at] = PIECES[rng.below(PIECES.len())].chars().next().unwrap();
                }
                _ => {}
            }
        }
        let pattern: String = chars.into_iter().collect();
        // A mutated subject: drop or repeat a slice of the text.
        let cut = rng.below(subject.len());
        let mut at = cut;
        while !subject.is_char_boundary(at) {
            at -= 1;
        }
        let mutated = format!("{}{}", &subject[at..], &subject[..at]);
        exercise(&pattern, &mutated);
        cases += 1;
    }
    eprintln!("{cases} patterns exercised without a panic");
}
