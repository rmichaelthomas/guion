//! Lane D: the 4,000 strings ICU4X 2.4 sorted for each of 23 locale setups must come out of our collator
//! in the same order (strings ICU ties may be in either order).

use guion_unicode::collation::Collator;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/unicode/fixtures/collation")
}

fn tag(name: &str, locale: &str) -> String {
    let extra = match name {
        "en-numeric" => "-u-kn-true",
        "en-upper-first" => "-u-kf-upper",
        "en-primary" => "-u-ks-level1",
        "en-secondary" => "-u-ks-level2",
        _ => "",
    };
    if extra.is_empty() {
        locale.to_owned()
    } else {
        format!("{locale}{extra}")
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn every_locale_setup_sorts_like_icu() {
    let index = std::fs::read_to_string(fixtures().join("index.tsv")).unwrap();
    let mut total_failures = 0;
    for line in index.lines() {
        let mut parts = line.split('\t');
        let (name, locale) = (parts.next().unwrap(), parts.next().unwrap());
        let tag = tag(name, locale);
        let collator = match Collator::new(&tag) {
            Ok(collator) => collator,
            Err(error) => {
                println!("{name} ({tag}): {error}");
                total_failures += 1;
                continue;
            }
        };
        let text = std::fs::read_to_string(fixtures().join(format!("{name}.txt"))).unwrap();
        let strings: Vec<String> = text
            .split('\n')
            .filter_map(|l| l.strip_prefix("W\t"))
            .map(unescape)
            .collect();
        let keys: Vec<Vec<u8>> = strings.iter().map(|s| collator.sort_key(s)).collect();
        let order: Vec<usize> = text
            .split('\n')
            .find_map(|l| l.strip_prefix("O\t"))
            .unwrap()
            .split(',')
            .map(|n| n.parse().unwrap())
            .collect();
        let mut failures = 0;
        for pair in order.windows(2) {
            if keys[pair[0]] > keys[pair[1]] {
                failures += 1;
                if failures <= 3 {
                    println!(
                        "  {name}: {:?} should not precede {:?}",
                        strings[pair[0]], strings[pair[1]]
                    );
                }
            }
        }
        let mut pairs = 0;
        for entry in text
            .split('\n')
            .find_map(|l| l.strip_prefix("P\t"))
            .unwrap()
            .split(';')
        {
            if entry.is_empty() {
                continue;
            }
            let mut parts = entry.split(',');
            let (a, b, relation) = (
                parts.next().unwrap().parse::<usize>().unwrap(),
                parts.next().unwrap().parse::<usize>().unwrap(),
                parts.next().unwrap(),
            );
            let got = keys[a].cmp(&keys[b]);
            let want = match relation {
                "<" => std::cmp::Ordering::Less,
                ">" => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            };
            pairs += 1;
            if got != want {
                failures += 1;
                if failures <= 6 {
                    println!(
                        "  {name}: {:?} vs {:?}: ICU {relation}, ours {got:?}",
                        strings[a], strings[b]
                    );
                }
            }
        }
        let _ = pairs;
        println!(
            "{name} ({tag}): {} strings, {failures} out of ICU order",
            strings.len()
        );
        total_failures += failures;
    }
    assert_eq!(total_failures, 0);
}
