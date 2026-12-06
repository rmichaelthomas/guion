//! Checks the engine against the recorded suite, class and fold fixtures.
//!   fixtures suite <suite.tsv> | classes <classes.tsv> | folds <folds.tsv>
use guion_regex::{class_ranges, fold_class, Flags, Iteration, Regex};

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('u') => {
                it.next();
                let mut hex = String::new();
                for d in it.by_ref() {
                    if d == '}' {
                        break;
                    }
                    hex.push(d);
                }
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn spans(c: &guion_regex::Captures, full: bool) -> String {
    if !full {
        return c.get(0).map_or("-".into(), |(s, e)| format!("{s}:{e}"));
    }
    (0..c.len())
        .map(|i| {
            c.get(i)
                .map_or("-".to_string(), |(s, e)| format!("{s}:{e}"))
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn suite(path: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    let (mut total, mut ran, mut bad, mut skipped) = (0, 0, 0, 0);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let (name, file, pattern, hay, options, expected) = (
            cols[0],
            cols[1],
            unesc(cols[2]),
            unesc(cols[3]),
            cols[4],
            cols.get(5).copied().unwrap_or(""),
        );
        total += 1;
        let mut flags = Flags::default();
        let (mut anchored, mut limit1, mut compiles, mut bounds) = (false, false, true, None);
        let mut unsupported = false;
        for opt in options.split(';').filter(|o| !o.is_empty()) {
            let (k, v) = opt.split_once('=').unwrap();
            match k {
                "unicode" => flags.unicode = v == "true",
                "case-insensitive" => flags.i = v == "true",
                "anchored" => anchored = v == "true",
                "match-limit" => limit1 = v == "1",
                "compiles" => compiles = v == "true",
                "bounds" => {
                    let (a, b) = v.split_once(':').unwrap();
                    bounds = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                }
                "utf8" => flags.bytes = v == "false",
                // a line terminator other than the line feed has no counterpart in Guion
                _ => unsupported = true,
            }
        }
        if unsupported {
            skipped += 1;
            continue;
        }
        if file == "regex-lite.toml" {
            // regex-lite reads \d \w \s and case folding as ASCII only
            flags.ascii = true;
            flags.unicode = true;
        }
        let (start, end) = bounds.unwrap_or((0, hay.len()));
        ran += 1;
        let result = Regex::with_limit(&pattern, flags, 10 << 20);
        let regex = match result {
            Ok(r) => {
                if !compiles {
                    bad += 1;
                    println!("{name} [{file}] {pattern:?}: compiled but should not");
                }
                r
            }
            Err(e) => {
                if compiles {
                    bad += 1;
                    println!(
                        "{name} [{file}] {pattern:?}: {}",
                        e.message.replace('\n', " | ")
                    );
                }
                continue;
            }
        };
        if !compiles {
            continue;
        }
        let full = expected.contains(',');
        let mut got = Vec::new();
        let bytes = hay.as_bytes();
        if anchored {
            let mut at = start;
            let mut last_end: Option<usize> = None;
            while let Some(c) = regex
                .search_bytes(bytes, at, end, true, true)
                .unwrap_or(None)
            {
                let (s, e) = c.get(0).unwrap();
                if !(s == e && last_end == Some(e)) {
                    got.push(spans(&c, full));
                    if limit1 {
                        break;
                    }
                }
                last_end = Some(e);
                if s == e {
                    if e >= end {
                        break;
                    }
                    // one byte on: a position inside a character gives no match (see the engine)
                    let next = e + 1;
                    at = next;
                } else {
                    at = e;
                }
            }
        } else {
            let mut it = regex.captures_iter_bytes(bytes, Iteration::Rust);
            it.set_start(start);
            it.set_end(end);
            while let Ok(Some(c)) = it.next_match() {
                got.push(spans(&c, full));
                if limit1 {
                    break;
                }
            }
        }
        let got = got.join(";");
        if got != expected {
            bad += 1;
            println!("{name} [{file}] {pattern:?} on {hay:?}: want {expected:?} got {got:?}");
        }
    }
    let _ = Iteration::Rust;
    println!("suite: {total} cases, {ran} run, {skipped} not expressible (a line terminator other than the line feed), {bad} differ");
}

fn text_ranges(ranges: &[(u32, u32)]) -> String {
    ranges
        .iter()
        .map(|(a, b)| format!("{a:X}-{b:X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_ranges(text: &str) -> Vec<(u32, u32)> {
    text.split(' ')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (a, b) = p.split_once('-').unwrap();
            (
                u32::from_str_radix(a, 16).unwrap(),
                u32::from_str_radix(b, 16).unwrap(),
            )
        })
        .collect()
}

fn classes(path: &str) {
    let mut changed: std::collections::BTreeMap<u32, Vec<String>> = Default::default();
    let mut new_chars: std::collections::BTreeSet<u32> = Default::default();
    let text = std::fs::read_to_string(path).unwrap();
    let (mut total, mut bad) = (0, 0);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let (pattern, status, want) = (cols[0], cols[1], cols.get(2).copied().unwrap_or(""));
        total += 1;
        let got = class_ranges(pattern);
        match (status, got) {
            ("err", None) => {}
            ("err", Some(_)) => {
                bad += 1;
                println!("{pattern}: accepted but the regex crate rejects it");
            }
            ("ok", None) => {
                bad += 1;
                println!("{pattern}: rejected");
            }
            (_, Some(got)) => {
                // regex-syntax's \p classes exclude surrogates implicitly; compare as ranges
                let strip = |r: &[(u32, u32)]| -> std::collections::BTreeSet<u32> {
                    r.iter()
                        .flat_map(|&(a, b)| a..=b)
                        .filter(|c| !(0xD800..=0xDFFF).contains(c))
                        .collect()
                };
                let want = parse_ranges(want);
                if strip(&got) != strip(&want) {
                    bad += 1;
                    let (g, w) = (strip(&got), strip(&want));
                    for c in g.symmetric_difference(&w) {
                        let ch = char::from_u32(*c).unwrap();
                        let age = guion_unicode::props::age(ch);
                        let new = age.split_once('.').is_some_and(|(a, b)| {
                            (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap()) > (16, 0)
                        });
                        if !new {
                            if std::env::var_os("GUION_DUMP_DIFFS").is_some() {
                                println!("DIFF\t{pattern}\t{c:X}\t{}", g.contains(c));
                            }
                            changed.entry(*c).or_default().push(pattern.to_string());
                        } else {
                            new_chars.insert(*c);
                        }
                    }
                    let only_got: Vec<_> =
                        g.difference(&w).take(6).map(|c| format!("{c:X}")).collect();
                    let only_want: Vec<_> =
                        w.difference(&g).take(6).map(|c| format!("{c:X}")).collect();
                    let old: Vec<u32> = g
                        .symmetric_difference(&w)
                        .copied()
                        .filter(|c| {
                            !guion_unicode::props::age(char::from_u32(*c).unwrap())
                                .split_once('.')
                                .is_some_and(|(a, b)| {
                                    (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap()) > (16, 0)
                                })
                        })
                        .collect();
                    if !old.is_empty() {
                        println!(
                            "{pattern}: +{} -{} of which {} not new: first {:X?}",
                            g.difference(&w).count(),
                            w.difference(&g).count(),
                            old.len(),
                            &old[..old.len().min(4)]
                        );
                    }
                    let _ = (only_got, only_want);
                }
            }
            _ => {}
        }
    }
    println!(
        "characters that differ and were assigned after Unicode 16.0: {}",
        new_chars.len()
    );
    for (c, queries) in changed.iter().filter(|_| false) {
        let ch = char::from_u32(*c).unwrap();
        println!(
            "U+{c:04X} (age {}, category {}) differs in {} queries, e.g. {}",
            guion_unicode::props::age(ch),
            guion_unicode::props::general_category(ch),
            queries.len(),
            queries
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    println!("classes: {total} queries, {bad} differ");
}

fn folds(path: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    let (mut total, mut bad) = (0, 0);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let code = u32::from_str_radix(cols[0], 16).unwrap();
        total += 1;
        let got = fold_class(&vec![(code, code)]);
        if text_ranges(&got) != cols[1] {
            bad += 1;
            println!("{:X}: want {} got {}", code, cols[1], text_ranges(&got));
        }
    }
    println!("folds: {total} characters, {bad} differ");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args[1].as_str() {
        "suite" => suite(&args[2]),
        "classes" => classes(&args[2]),
        "folds" => folds(&args[2]),
        _ => panic!(),
    }
}
