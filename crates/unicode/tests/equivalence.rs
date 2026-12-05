//! Lane C: on the 100,000-string corpus, our casefold, normalization, whitespace collapse, case mapping and
//! grapheme segmentation give what ICU4X 2.4 gave on main, recorded as fixtures before the switch.

mod common;
use common::require;
use guion_unicode::{
    case,
    normalize::{normalize, Form},
    props::is_white_space,
    segment,
};
use std::collections::HashMap;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/unicode/fixtures")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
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

fn corpus() -> Vec<String> {
    std::fs::read_to_string(fixtures().join("corpus.txt"))
        .unwrap()
        .split('\n')
        .map(unescape)
        .collect()
}

fn recorded(name: &str) -> HashMap<usize, String> {
    std::fs::read_to_string(fixtures().join(format!("icu/{name}.tsv")))
        .unwrap()
        .split('\n')
        .filter_map(|line| line.split_once('\t'))
        .map(|(index, text)| (index.parse().unwrap(), unescape(text)))
        .collect()
}

fn collapse(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut needs_space = false;
    for scalar in text.chars() {
        if is_white_space(scalar) {
            needs_space = !output.is_empty();
        } else {
            if needs_space {
                output.push(' ');
            }
            needs_space = false;
            output.push(scalar);
        }
    }
    output
}

fn compare(name: &str, corpus: &[String], f: &dyn Fn(&str) -> String) {
    let icu = recorded(name);
    let mut differences = Vec::new();
    for (index, text) in corpus.iter().enumerate() {
        let want = icu.get(&index).cloned().unwrap_or_else(|| text.clone());
        let got = f(text);
        if got != want {
            differences.push((index, text.clone(), want, got));
        }
    }
    println!(
        "{name}: {} of {} strings differ from ICU4X 2.4",
        differences.len(),
        corpus.len()
    );
    for (index, text, want, got) in differences.iter().take(5) {
        println!("  #{index} {:?} ICU {:?} ours {:?}", text, want, got);
    }
    assert!(
        differences.is_empty(),
        "{name}: {} differences",
        differences.len()
    );
}

#[test]
fn the_corpus_gives_what_icu_gave() {
    let corpus = corpus();
    assert_eq!(corpus.len(), 100_000);
    compare("casefold", &corpus, &|t| case::fold(t));
    compare("nfc", &corpus, &|t| normalize(t, Form::Nfc));
    compare("nfd", &corpus, &|t| normalize(t, Form::Nfd));
    compare("nfkc", &corpus, &|t| normalize(t, Form::Nfkc));
    compare("nfkd", &corpus, &|t| normalize(t, Form::Nfkd));
    compare("collapse_whitespace", &corpus, &|t| collapse(t));
    compare("upper", &corpus, &|t| case::to_upper(t, ""));
    compare("lower", &corpus, &|t| case::to_lower(t, ""));
}

#[test]
fn grapheme_boundaries_match_icu() {
    let corpus = corpus();
    let icu: HashMap<usize, String> = std::fs::read_to_string(fixtures().join("icu/graphemes.tsv"))
        .unwrap()
        .split('\n')
        .filter_map(|line| line.split_once('\t'))
        .map(|(index, text)| (index.parse().unwrap(), text.to_owned()))
        .collect();
    // ICU4X 2.4 keeps the older GB9c, which needs a consonant before the linker; Unicode 18.0 (and
    // GraphemeBreakTest.txt, which we pass in full) has the linker alone join the next consonant.
    let linkers: std::collections::HashSet<u32> =
        require("ucd/DerivedCoreProperties.txt", "DerivedCoreProperties.txt")
            .lines()
            .filter(|l| l.contains("InCB; Linker"))
            .flat_map(|l| {
                let range = l.split(';').next().unwrap().trim();
                let (lo, hi) = range.split_once("..").unwrap_or((range, range));
                u32::from_str_radix(lo, 16).unwrap()..=u32::from_str_radix(hi, 16).unwrap()
            })
            .collect();
    let mut differences = 0;
    let mut explained = 0;
    let mut checked = 0;
    for (index, text) in corpus.iter().enumerate() {
        let Some(want) = icu.get(&index) else {
            continue;
        };
        let got: Vec<String> = segment::grapheme_breaks(text)
            .iter()
            .map(|b| b.to_string())
            .collect();
        checked += 1;
        if &got.join(",") != want {
            if text
                .chars()
                .any(|c| guion_unicode::props::age(c) == "18.0" || linkers.contains(&(c as u32)))
            {
                explained += 1;
            } else {
                differences += 1;
                if differences <= 5 {
                    println!("  #{index} {:?} ICU {want} ours {}", text, got.join(","));
                }
            }
        }
    }
    println!("graphemes: {differences} of {checked} strings differ from ICU4X 2.4 beyond {explained} that hold a character new in Unicode 18.0 or an InCB linker");
    assert_eq!(differences, 0);
}

/// Lane C, the two sites that used Rust's own `to_uppercase` and `to_lowercase`: the same result for every
/// character that existed before Unicode 18.0 and for text in context (the final sigma), except the four
/// characters Unicode 18.0 gave a new uppercase letter (U+0277, U+027C, U+AB4B and U+AB4C).
#[test]
fn text_upper_and_lower_match_the_standard_library() {
    let mut differences = 0;
    let mut checked = 0;
    for cp in 0..=0x10ffffu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        if guion_unicode::props::age(c) == "18.0" || guion_unicode::props::age(c) == "Unassigned" {
            continue;
        }
        let s = c.to_string();
        checked += 1;
        if matches!(cp, 0x277 | 0x27C | 0xAB4B | 0xAB4C) {
            assert_ne!(case::to_upper(&s, ""), s.to_uppercase());
            continue;
        }
        if case::to_upper(&s, "") != s.to_uppercase() || case::to_lower(&s, "") != s.to_lowercase()
        {
            differences += 1;
            if differences <= 5 {
                println!(
                    "U+{cp:04X}: upper {:?} vs {:?}, lower {:?} vs {:?}",
                    case::to_upper(&s, ""),
                    s.to_uppercase(),
                    case::to_lower(&s, ""),
                    s.to_lowercase()
                );
            }
        }
    }
    println!("upper and lower: {checked} characters compared with the standard library, {differences} differences");
    let corpus = corpus();
    let mut text_differences = 0;
    let moved = |c: char| matches!(c as u32, 0x277 | 0x27C | 0xAB4B | 0xAB4C);
    for text in corpus.iter().filter(|t| {
        !t.chars()
            .any(|c| guion_unicode::props::age(c) == "18.0" || moved(c))
    }) {
        if case::to_upper(text, "") != text.to_uppercase()
            || case::to_lower(text, "") != text.to_lowercase()
        {
            text_differences += 1;
            if text_differences <= 5 {
                println!("{text:?}");
            }
        }
    }
    println!(
        "upper and lower: {} corpus strings, {text_differences} differences",
        corpus.len()
    );
    assert_eq!(differences + text_differences, 0);
}
