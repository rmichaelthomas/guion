//! The search of a short text over the DFA states already built (the quick search) finds the same
//! matches as the general search, on random patterns and random short texts.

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

fn all(re: &Regex, hay: &str, captures: bool) -> Vec<Vec<Option<(usize, usize)>>> {
    let mut out = Vec::new();
    for mode in [Iteration::Rust, Iteration::Python] {
        let mut it = if captures {
            re.captures_iter(hay, mode)
        } else {
            re.find_iter(hay, mode)
        };
        while let Some(m) = it.next_match().unwrap() {
            out.push((0..m.len()).map(|g| m.get(g)).collect());
        }
        out.push(vec![]);
    }
    out
}

#[test]
fn the_quick_search_agrees_with_the_general_search() {
    quick_against_general(9, 4000, 0x2545_f491_4f6c_dd1d);
}

/// Texts longer than the quick search's look at a text's start (48 bytes).
#[test]
fn the_quick_search_agrees_on_longer_texts() {
    quick_against_general(60, 1500, 0x9e37_79b9_7f4a_7c15);
}

fn quick_against_general(most: usize, rounds: usize, seed: u64) {
    let mut rng = Rng(seed);
    let mut checked = 0;
    for round in 0..rounds {
        let pat = pattern(&mut rng, 3);
        let flags = Flags {
            unicode: round % 5 != 0,
            i: round % 7 == 0,
            ..Default::default()
        };
        let (Ok(fast), Ok(slow)) = (
            Regex::new(&pat, flags),
            Regex::without_shortcuts(&pat, flags),
        ) else {
            continue;
        };
        for _ in 0..40 {
            let hay = text(&mut rng, most);
            for captures in [false, true] {
                assert_eq!(
                    all(&fast, &hay, captures),
                    all(&slow, &hay, captures),
                    "pattern {pat:?} on {hay:?}"
                );
            }
            // Finding the matches and finding them with their groups give the same spans.
            let spans = |captures| -> Vec<_> {
                all(&fast, &hay, captures)
                    .into_iter()
                    .map(|m| m.first().copied().flatten())
                    .collect()
            };
            assert_eq!(spans(false), spans(true), "pattern {pat:?} on {hay:?}");
            let at = (0..=hay.len())
                .rev()
                .find(|&i| hay.is_char_boundary(i) && i <= hay.len() / 2 + 1)
                .unwrap();
            assert_eq!(
                fast.find_at(&hay, at).unwrap(),
                slow.find_at(&hay, at).unwrap(),
                "pattern {pat:?} on {hay:?} from {at}"
            );
            checked += 1;
        }
    }
    assert!(checked > rounds * 5, "{checked}");
}

/// A loop whose body can match nothing and holds an assertion: finding the matches used to give
/// a longer first match than finding them with their groups (the regex crate's answers).
#[test]
fn a_loop_of_an_empty_or_assertion_body_finds_what_the_groups_search_finds() {
    type Case<'a> = (&'a str, &'a str, &'a [(usize, usize)]);
    let cases: &[Case] = &[
        (r"(?:^|a)+", "a\naaa\n", &[(0, 0), (2, 5)]),
        (
            r"(?m)(?:^|a)+",
            "a\naaa\n",
            &[(0, 0), (2, 2), (3, 5), (6, 6)],
        ),
        (r"(?:^|a)*", "a\naaa\n", &[(0, 0), (1, 1), (2, 5), (6, 6)]),
        (r"(?:\b|h)+", "h", &[(0, 0), (1, 1)]),
    ];
    for (pat, hay, want) in cases {
        let re = Regex::new(pat, Flags::default()).unwrap();
        for _ in 0..2 {
            for captures in [false, true] {
                let got: Vec<_> = all(&re, hay, captures)
                    .into_iter()
                    .take_while(|m| !m.is_empty())
                    .map(|m| m[0].unwrap())
                    .collect();
                assert_eq!(&got, want, "{pat:?} on {hay:?} (groups: {captures})");
            }
        }
    }
}

#[test]
fn texts_that_stop_matching_at_their_start_and_start_again_are_searched_alike() {
    // One regex over a run of texts without a match at the start, then texts with one: the
    // search that has learned to leave out the anchored pass must still find it.
    let pats = [r"(a+)*[b-z]", r"[a-c]+d", r"\d{2}x?", r"(?:ab|cd)e"];
    let hays = [
        "aaaaaaaaaaaa",
        "zzzzzzzz",
        "ad",
        "abcd",
        "xx12x",
        "cde",
        "  cde  ",
        "12",
    ];
    for pat in pats {
        let re = Regex::new(pat, Flags::default()).unwrap();
        let plain = Regex::without_shortcuts(pat, Flags::default()).unwrap();
        for round in 0..6 {
            for hay in hays.iter().cycle().skip(round).take(20) {
                for captures in [false, true] {
                    assert_eq!(
                        all(&re, hay, captures),
                        all(&plain, hay, captures),
                        "{pat:?} on {hay:?} (round {round}, groups: {captures})"
                    );
                }
            }
        }
    }
}
