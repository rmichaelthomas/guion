//! Replays the re calls that CPython's test_re.py makes (fixtures/python-cases.tsv, recorded by
//! record_python.py) and compares the answers with CPython's.
//!   pycheck <python-cases.tsv> [-v]
use guion_regex::{expand_python, Flags, Iteration, Regex};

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
                out.push(
                    char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap_or('\u{fffd}'),
                );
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
                out.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

/// Character index of each byte offset.
fn char_index(text: &str, byte: usize) -> usize {
    text[..byte].chars().count()
}

fn spans(text: &str, caps: &guion_regex::Captures) -> String {
    (0..caps.len())
        .map(|i| match caps.get(i) {
            Some((s, e)) => format!("{}:{}", char_index(text, s), char_index(text, e)),
            None => "n".to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(b, _)| b)
}

fn flags_of(bits: i64) -> Flags {
    Flags {
        i: bits & 2 != 0,
        m: bits & 8 != 0,
        s: bits & 16 != 0,
        x: bits & 64 != 0,
        ascii: bits & 256 != 0,
        ..Flags::default()
    }
}

fn run(kind: &str, bits: i64, pattern: &str, subject: &str, extra: &str) -> String {
    let regex = match Regex::new(pattern, flags_of(bits)) {
        Ok(r) => r,
        Err(_) => return "-reject".to_string(),
    };
    let fail = |e: guion_regex::Error| format!("error {}", e.message);
    match kind {
        "reject" => "-accepted".to_string(),
        "search" | "match" | "fullmatch" => {
            let pos: usize = extra.parse().unwrap_or(0);
            let start = byte_of(subject, pos);
            let found = match kind {
                "search" => regex.captures_at(subject, start),
                "match" => regex.match_at_start(subject, start),
                _ => regex.full_match_at(subject, start),
            };
            match found {
                Ok(Some(c)) => spans(subject, &c),
                Ok(None) => "-".to_string(),
                Err(e) => fail(e),
            }
        }
        "all" => {
            let mut it = regex.captures_iter(subject, Iteration::Python);
            let mut parts = Vec::new();
            loop {
                match it.next_match() {
                    Ok(Some(c)) => parts.push(spans(subject, &c)),
                    Ok(None) => break,
                    Err(e) => return fail(e),
                }
            }
            if parts.is_empty() {
                "-".to_string()
            } else {
                parts.join("|")
            }
        }
        "sub" => {
            let (count, template) = extra.split_once('\t').unwrap();
            let template = unesc(template);
            let limit: usize = match count.parse::<i64>().unwrap() {
                n if n <= 0 => usize::MAX,
                n => n as usize,
            };
            let mut out = String::new();
            let mut last = 0;
            let mut it = regex.captures_iter(subject, Iteration::Python);
            let mut taken = 0;
            while taken < limit {
                let c = match it.next_match() {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(e) => return fail(e),
                };
                let (s, e) = c.get(0).unwrap();
                out.push_str(&subject[last..s]);
                if let Err(e) =
                    expand_python(&template, &c, regex.capture_names(), subject, &mut out)
                {
                    return format!("error {}", e.0);
                }
                last = e;
                taken += 1;
            }
            out.push_str(&subject[last..]);
            esc(&out)
        }
        "split" => {
            let limit: usize = match extra.parse::<i64>().unwrap() {
                n if n <= 0 => usize::MAX,
                n => n as usize,
            };
            let mut parts: Vec<Option<String>> = Vec::new();
            let mut last = 0;
            let mut it = regex.captures_iter(subject, Iteration::Python);
            let mut taken = 0;
            while taken < limit {
                let c = match it.next_match() {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(e) => return fail(e),
                };
                let (s, e) = c.get(0).unwrap();
                parts.push(Some(subject[last..s].to_string()));
                for g in 1..c.len() {
                    parts.push(c.get(g).map(|(a, b)| subject[a..b].to_string()));
                }
                last = e;
                taken += 1;
            }
            parts.push(Some(subject[last..].to_string()));
            parts
                .iter()
                .map(|p| match p {
                    None => "N".to_string(),
                    Some(t) => format!("S{}", esc(t)),
                })
                .collect::<Vec<_>>()
                .join("\x1f")
        }
        _ => "?".to_string(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let verbose = args.iter().any(|a| a == "-v");
    let text = std::fs::read_to_string(&args[1]).unwrap();
    let (mut total, mut same) = (0, 0);
    let mut by_kind: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let (kind, bits) = (f[0], f[1].parse::<i64>().unwrap());
        let (pattern, subject) = (unesc(f[2]), unesc(f[3]));
        let (extra, expected) = if kind == "sub" {
            (format!("{}\t{}", f[4], f[5]), f[6].to_string())
        } else {
            (f[4].to_string(), f[5].to_string())
        };
        let got = run(kind, bits, &pattern, &subject, &extra);
        let ok = match kind {
            "reject" => got == "-reject",
            _ => got == expected,
        };
        total += 1;
        let entry = by_kind.entry(kind.to_string()).or_default();
        entry.0 += 1;
        if ok {
            same += 1;
            entry.1 += 1;
        } else if verbose {
            println!("DIFF {kind} flags={bits} pattern={} subject={} extra={} expected={expected} got={got}", esc(&pattern), esc(&subject), esc(&extra));
        }
    }
    for (k, (n, ok)) in &by_kind {
        println!("{k}: {ok} of {n}");
    }
    println!("total: {same} of {total}");
}
