//! Seeded fuzzing of `calendar_parse`: 10,000 calendars made by mutating the recorded calendars
//! (`tests/fixtures/libical-golden/calendars.jsonl.zst`). None may panic, and none may take long.

use guion_runtime::stdlib_services::calendar_parse;
use std::time::{Duration, Instant};

const CASES: u64 = 10_000;
const SEED: u64 = 0x6775_696f_6e66_7a7a;
/// The slowest any one calendar may take.
const BUDGET: Duration = Duration::from_secs(2);

struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Text calendar readers find hard: delimiters, escapes, folding, separators and odd values.
const PIECES: &[&str] = &[
    ":",
    ";",
    ",",
    "\"",
    "\\",
    "\r\n",
    "\n",
    "\r",
    " ",
    "\t",
    "=",
    "^",
    "^n",
    "^^",
    "^'",
    "T",
    "Z",
    "0",
    "9",
    "-",
    "+",
    "/",
    "BEGIN:VEVENT\r\n",
    "END:VEVENT\r\n",
    "BEGIN:VCALENDAR\r\n",
    "END:VCALENDAR\r\n",
    "BEGIN:VTIMEZONE\r\n",
    "END:VTIMEZONE\r\n",
    "BEGIN:STANDARD\r\n",
    "END:DAYLIGHT\r\n",
    "TZID=",
    ";TZID=",
    ";VALUE=DATE",
    ";VALUE=PERIOD",
    "RRULE:FREQ=YEARLY;",
    "BYDAY=-1SU",
    "BYMONTH=13",
    "COUNT=0",
    "UNTIL=99991231T235959Z",
    "INTERVAL=32767",
    "BYSETPOS=-385",
    "TZOFFSETFROM:+2400",
    "TZOFFSETTO:-9999",
    "DTSTART:00000101T000000",
    "DTSTART:25821231T235959",
    "RDATE:19700101T000000,",
    "\u{FEFF}",
    "é",
    "😀",
    "\u{0}",
    "X-",
    "UID:",
    "SUMMARY:",
    "DTEND:",
    "STATUS:CANCELLED",
    "\\n",
    "\\,",
    "\\;",
    "\\\\",
    "/freeassociation.sourceforge.net/",
    "/citadel.org/20190914_1/",
];

fn mutate(rng: &mut SplitMix, seed: &str) -> String {
    let mut text: Vec<char> = seed.chars().collect();
    let edits = 1 + rng.below(8);
    for _ in 0..edits {
        let len = text.len() as u64;
        match rng.below(8) {
            0 if len > 0 => {
                // Delete a run.
                let at = rng.below(len) as usize;
                let run = (1 + rng.below(16)) as usize;
                let end = (at + run).min(text.len());
                text.drain(at..end);
            }
            1 | 2 => {
                // Insert a hard piece.
                let at = rng.below(len + 1) as usize;
                let piece = PIECES[rng.below(PIECES.len() as u64) as usize];
                // NUL bytes are refused before parsing; keep most cases past that.
                if piece == "\u{0}" && rng.below(4) != 0 {
                    continue;
                }
                for (offset, ch) in piece.chars().enumerate() {
                    text.insert(at + offset, ch);
                }
            }
            3 if len > 0 => {
                // Replace one character with a hard one.
                let at = rng.below(len) as usize;
                text[at] = [
                    ':', ';', ',', '"', '\\', ' ', '\n', '\r', '0', 'Z', 'T', '-',
                ][rng.below(12) as usize];
            }
            4 => {
                // Duplicate a line.
                let lines: Vec<String> = text
                    .iter()
                    .collect::<String>()
                    .split('\n')
                    .map(str::to_owned)
                    .collect();
                if lines.is_empty() {
                    continue;
                }
                let at = rng.below(lines.len() as u64) as usize;
                let mut out = lines.clone();
                out.insert(at, lines[at].clone());
                text = out.join("\n").chars().collect();
            }
            5 => {
                // Swap two lines.
                let mut lines: Vec<String> = text
                    .iter()
                    .collect::<String>()
                    .split('\n')
                    .map(str::to_owned)
                    .collect();
                if lines.len() < 2 {
                    continue;
                }
                let a = rng.below(lines.len() as u64) as usize;
                let b = rng.below(lines.len() as u64) as usize;
                lines.swap(a, b);
                text = lines.join("\n").chars().collect();
            }
            6 if len > 0 => {
                // Truncate.
                let at = rng.below(len) as usize;
                text.truncate(at);
            }
            _ => {
                // Repeat a run many times (long lines, deep nesting).
                if len == 0 {
                    continue;
                }
                let at = rng.below(len) as usize;
                let run = (1 + rng.below(40)) as usize;
                let end = (at + run).min(text.len());
                let piece: Vec<char> = text[at..end].to_vec();
                let times = 1 + rng.below(200) as usize;
                let mut inserted = Vec::with_capacity(piece.len() * times);
                for _ in 0..times {
                    inserted.extend_from_slice(&piece);
                }
                text.splice(end..end, inserted);
            }
        }
    }
    text.into_iter().collect()
}

fn seeds() -> Vec<String> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/libical-golden/calendars.jsonl.zst");
    let bytes = std::fs::read(&path).unwrap();
    let text =
        String::from_utf8(guion_vm_core::compress::zstd_decompress(&bytes, 1 << 32).unwrap())
            .unwrap();
    let mut out = Vec::new();
    for line in text.lines() {
        // The input is the second field: `{"id":…,"input":"…","result":…}`.
        let Some(start) = line.find(",\"input\":\"") else {
            continue;
        };
        let rest = &line[start + 10..];
        let mut value = String::new();
        let mut chars = rest.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => value.push('\n'),
                    Some('r') => value.push('\r'),
                    Some('t') => value.push('\t'),
                    Some('u') => {
                        let hex: String = chars.by_ref().take(4).collect();
                        value.push(
                            char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap_or('?'),
                        );
                    }
                    Some(other) => value.push(other),
                    None => break,
                },
                other => value.push(other),
            }
        }
        // Keep the seeds small enough that 10,000 cases stay quick.
        if value.len() <= 64 * 1024 {
            out.push(value);
        }
    }
    out
}

#[test]
fn ten_thousand_mutated_calendars_neither_panic_nor_stall() {
    let seeds = seeds();
    assert!(
        seeds.len() > 2_000,
        "seed corpus too small: {}",
        seeds.len()
    );
    let mut rng = SplitMix(SEED);
    let mut slowest = (Duration::ZERO, 0u64);
    let mut ok = 0usize;
    let mut errors = std::collections::BTreeMap::<String, usize>::new();
    for case in 0..CASES {
        let seed = &seeds[rng.below(seeds.len() as u64) as usize];
        let input = mutate(&mut rng, seed);
        let started = Instant::now();
        let outcome = std::panic::catch_unwind(|| calendar_parse(&input));
        let took = started.elapsed();
        match outcome {
            Ok(Ok(_)) => ok += 1,
            Ok(Err(error)) => *errors.entry(error.code).or_default() += 1,
            Err(_) => panic!("case {case} panicked; input:\n{input}"),
        }
        if took > slowest.0 {
            slowest = (took, case);
        }
        assert!(took < BUDGET, "case {case} took {took:?}; input:\n{input}");
    }
    eprintln!(
        "{CASES} cases: {ok} read, errors {errors:?}; slowest case {} took {:?}",
        slowest.1, slowest.0
    );
}
