//! The literal strategies (prefix scan, reverse suffix, reverse inner, start-state skipping) find
//! the same matches as the automata alone, on patterns built to tempt them and on random text.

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

const PATTERNS: &[&str] = &[
    r"\w+\s+Holmes",
    r"\w+\s+Holmes\s+\w+",
    r"\s[a-zA-Z]{0,12}ing\s",
    r"[\w.+-]+@[\w.-]+\.[\w.-]+",
    r"\w+@\w+",
    r"Sher[a-z]+|Hol[a-z]+",
    r"(?i)holmes",
    r"(?i)sherlock|watson",
    r"([A-Za-z]awyer|[A-Za-z]inn)\s",
    r"[a-z]+ing",
    r"x[a-c]*yz",
    r"a.{3}ab",
    r"\bfoo\b.*bar",
    r"(a|b)+@",
    r"[ab]{2,4}ab",
    r"ab|[ab]+c",
    r"\d+-\d+",
    r"[a-z]+\d+x",
    r"é+è",
    r"\w+ō",
    r"(?m)^ab.*cd$",
    r"b{3}a\s",
    r"[xy] y ab zz ab|y ab",
    r"x y ab zz ab|y ab",
    r"\s+Holmes",
    r"(?s).+Holmes",
    r"Holmes\b",
    r"\w+\b\s+ing",
];

const WORDS: &[&str] = &[
    "Holmes",
    "holmes",
    "HOLMES",
    "Sherlock",
    "Watson",
    "sing",
    "ing",
    "ab",
    "abab",
    "aab",
    "xyz",
    "xaayz",
    "foo",
    "bar",
    "a@b",
    "x@y.com",
    "lawyer",
    "inn",
    "12-34",
    "é",
    "è",
    "éè",
    "ō",
    "ab zz ab",
    "y ab",
    "x y ab zz ab",
    "cd",
    "1x",
    "b",
    "bbb",
    "a ",
];

fn text(rng: &mut Rng) -> String {
    let mut out = String::new();
    for _ in 0..rng.below(40) {
        match rng.below(6) {
            0 => out.push(' '),
            1 => out.push('\n'),
            2 | 3 => out.push_str(WORDS[rng.below(WORDS.len())]),
            4 => out.push((b'a' + rng.below(26) as u8) as char),
            _ => out.push_str(["  ", "\t", ".", "-"][rng.below(4)]),
        }
    }
    out
}

fn all(re: &Regex, hay: &str) -> Vec<(usize, usize)> {
    let mut it = re.find_iter(hay, Iteration::Rust);
    let mut found = Vec::new();
    while let Some(m) = it.next_match().unwrap() {
        found.push(m.get(0).unwrap());
    }
    found
}

#[test]
fn strategies_agree_with_plain_automata() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for pattern in PATTERNS {
        let fast = Regex::new(pattern, Flags::default()).unwrap();
        let plain = Regex::without_literals(pattern, Flags::default()).unwrap();
        for _ in 0..3000 {
            let hay = text(&mut rng);
            assert_eq!(
                all(&fast, &hay),
                all(&plain, &hay),
                "pattern {pattern:?} on {hay:?} ({})",
                fast.debug_plan()
            );
            for start in [0, hay.len() / 2] {
                let start = (start..=hay.len())
                    .find(|&i| hay.is_char_boundary(i))
                    .unwrap();
                assert_eq!(
                    fast.find_at(&hay, start).unwrap(),
                    plain.find_at(&hay, start).unwrap(),
                    "pattern {pattern:?} on {hay:?} from {start}"
                );
            }
        }
    }
}

#[test]
fn ordinary_patterns_use_the_automata_path() {
    for pattern in PATTERNS {
        let re = Regex::new(pattern, Flags::default()).unwrap();
        assert_eq!(re.engine(), guion_regex::Engine::Automata, "{pattern}");
    }
}
