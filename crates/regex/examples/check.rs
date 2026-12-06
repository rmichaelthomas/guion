//! Compares the engine with the recorded results of the regex crate (fixtures/corpus.tsv).
use guion_regex::{expand_rust, Flags, Iteration, Regex};
use std::fmt::Write as _;

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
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
                it.next(); // {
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

fn esc(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn spans(caps: &guion_regex::Captures) -> String {
    (0..caps.len())
        .map(|i| {
            caps.get(i)
                .map_or("-".to_string(), |(s, e)| format!("{s}:{e}"))
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn record(pattern: &str, subject: &str) -> String {
    let regex = match Regex::new(pattern, Flags::default()) {
        Ok(r) => r,
        Err(e) => return format!("err\t{}", esc(&e.message)),
    };
    let names: Vec<String> = regex
        .capture_names()
        .iter()
        .map(|n| n.clone().unwrap_or("-".to_string()))
        .collect();
    let mut out = String::from("ok");
    let _ = write!(out, "\t{}\t{}", regex.captures_len(), esc(&names.join(",")));
    let m = |r: Result<Option<guion_regex::Captures>, guion_regex::Error>| r.unwrap_or(None);
    let _ = write!(
        out,
        "\t{}",
        u8::from(regex.is_match_at(subject, 0).unwrap_or(false))
    );
    match m(regex.captures_at(subject, 0)) {
        Some(c) => {
            let _ = write!(out, "\t{}", spans(&c));
        }
        None => out.push_str("\tnone"),
    }
    let mut all = Vec::new();
    let mut it = regex.captures_iter(subject, Iteration::Rust);
    while let Ok(Some(c)) = it.next_match() {
        all.push(spans(&c));
        if all.len() == 60 {
            break;
        }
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
    let replace = |limit: usize| {
        let mut res = String::new();
        let mut last = 0;
        let mut it = regex.captures_iter(subject, Iteration::Rust);
        let mut count = 0;
        while let Ok(Some(c)) = it.next_match() {
            let (s, e) = c.get(0).unwrap();
            res.push_str(&subject[last..s]);
            expand_rust("<$0|$1>", &c, regex.capture_names(), subject, &mut res);
            last = e;
            count += 1;
            if count == limit {
                break;
            }
        }
        res.push_str(&subject[last..]);
        res
    };
    let _ = write!(out, "\t{}\t{}", esc(&replace(usize::MAX)), esc(&replace(1)));
    let split = |limit: usize| {
        let mut pieces = Vec::new();
        let mut last = 0;
        let mut it = regex.find_iter(subject, Iteration::Rust);
        while let Ok(Some(c)) = it.next_match() {
            if pieces.len() + 1 >= limit {
                break;
            }
            let (s, e) = c.get(0).unwrap();
            pieces.push(esc(&subject[last..s]));
            last = e;
        }
        pieces.push(esc(&subject[last..]));
        pieces.truncate(60);
        pieces.join("\u{1f}")
    };
    let _ = write!(out, "\t{}\t{}", split(usize::MAX), split(3));
    let mut mid = subject.len() / 2;
    while !subject.is_char_boundary(mid) {
        mid -= 1;
    }
    let _ = write!(out, "\t{mid}");
    match regex.find_at(subject, mid).unwrap_or(None) {
        Some((s, e)) => {
            let _ = write!(out, "\t{s}:{e}");
        }
        None => out.push_str("\tnone"),
    }
    out
}

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let limit: usize = std::env::args().nth(2).map_or(20, |s| s.parse().unwrap());
    let text = std::fs::read_to_string(path).unwrap();
    let (mut total, mut bad) = (0, 0);
    let mut allowed: std::collections::BTreeMap<&str, usize> = Default::default();
    for line in text.lines() {
        let cols: Vec<&str> = line.splitn(3, '\t').collect();
        let (pattern, subject) = (unesc(cols[0]), unesc(cols[1]));
        let expected = cols[2];
        total += 1;
        let started = std::time::Instant::now();
        let got = std::panic::catch_unwind(|| record(&pattern, &subject))
            .unwrap_or_else(|_| "PANIC".to_string());
        if started.elapsed().as_millis() > 300 {
            println!("SLOW {} ms: {:?}", started.elapsed().as_millis(), pattern);
        }
        if got != expected {
            let category = if expected.contains("backreferences are not supported") {
                Some("backreference")
            } else if expected.contains("look-around") {
                Some("lookaround")
            } else if expected.contains("Compiled regex exceeds size limit") {
                Some("size")
            } else if expected.contains("unrecognized flag") && pattern.contains("(?a") {
                Some("ascii-flag")
            } else if expected.contains("invalid escape sequence found in character class") {
                Some("class-escape")
            } else {
                None
            };
            if let Some(name) = category {
                *allowed.entry(name).or_insert(0usize) += 1;
                if std::env::var("SHOW").is_ok_and(|v| v == name) {
                    println!("{name}: {:?}", pattern);
                }
                continue;
            }
            bad += 1;
            if bad <= limit {
                println!(
                    "PATTERN {:?} SUBJECT {:?}\n  want {}\n  got  {}",
                    pattern, subject, expected, got
                );
            }
        }
    }
    println!("allowed (intentional) differences: {allowed:?}");
    println!("{bad} of {total} differ");
}
