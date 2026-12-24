//! No input panics, and what parses serializes to a URL that parses to itself.

use guion_url::Url;

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "http:",
    "https:",
    "file:",
    "a:",
    "blob:",
    "ws:",
    "//",
    "/",
    "\\",
    "?",
    "#",
    "@",
    ":",
    ".",
    "..",
    "%",
    "%2e",
    "%00",
    "[",
    "]",
    "::",
    "0",
    "1",
    "255",
    "0x",
    "65536",
    "xn--",
    "a",
    "Z",
    "C|",
    "c:",
    " ",
    "\t",
    "\n",
    "\0",
    "é",
    "ß",
    "\u{200c}",
    "\u{200d}",
    "\u{627}",
    "\u{5d0}",
    "\u{301}",
    "\u{ff0e}",
    "\u{ad}",
    "\u{fffd}",
    "💩",
    "localhost",
    "example.com",
    "-",
];

#[test]
fn random_inputs_parse_or_are_refused_and_round_trip() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let bases = ["http://h/a/b?c#d", "file:///c:/x", "a:opaque", "a://h/p"]
        .map(|base| Url::parse(base).unwrap());
    for _ in 0..200_000 {
        let input: String = (0..random.below(14))
            .map(|_| PIECES[random.below(PIECES.len())])
            .collect();
        let base = &bases[random.below(bases.len())];
        for url in [Url::parse(&input), base.join(&input)]
            .into_iter()
            .flatten()
        {
            let text = url.to_string();
            let again = Url::parse(&text).unwrap_or_else(|error| {
                panic!("{input:?} gave {text:?}, which does not parse: {error}")
            });
            assert_eq!(again.to_string(), text, "from {input:?}");
        }
    }
}

#[test]
fn long_inputs_finish() {
    for input in [
        format!("http://{}/", "@".repeat(100_000)),
        format!("http://{}h/", "a@".repeat(100_000)),
        format!("http://h/{}", "../".repeat(100_000)),
        format!("http://{}/", "é".repeat(100_000)),
        format!("http://xn--{}.é/", "a".repeat(100_000)),
        format!("http://[{}]/", ":".repeat(100_000)),
        format!("http://{}/", "9".repeat(100_000)),
    ] {
        let _ = Url::parse(&input);
    }
}
