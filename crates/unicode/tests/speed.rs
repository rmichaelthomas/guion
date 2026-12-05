//! Lane E: the speed of case mapping, normalization, grapheme segmentation and collation on a 10 MB
//! mixed-script text (the same text the ICU4X harness timed, `evaluation/development/unicode/fixtures/
//! icu-speed.json`), best of 5, single thread. Run with `--release --ignored --nocapture`; the test
//! writes `GUION_UNICODE_SPEED` (a path) when it is set, and fails when a lane is over 1.5 times ICU4X.

use guion_unicode::{
    case, collation,
    normalize::{normalize, Form},
    segment,
};
use std::path::PathBuf;
use std::time::Instant;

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

fn best_of_5(mut f: impl FnMut() -> usize) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..5 {
        let start = Instant::now();
        std::hint::black_box(f());
        best = best.min(start.elapsed().as_secs_f64());
    }
    best
}

#[test]
#[ignore = "a timing run: cargo test -p guion-unicode --test speed --release -- --ignored --nocapture"]
fn lanes_are_within_one_and_a_half_times_icu4x() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/unicode/fixtures");
    let corpus: Vec<String> = std::fs::read_to_string(fixtures.join("corpus.txt"))
        .unwrap()
        .split('\n')
        .map(unescape)
        .collect();
    let mut text = String::with_capacity(10_100_000);
    'outer: loop {
        for line in &corpus {
            if line.is_empty() {
                continue;
            }
            text.push_str(line);
            text.push('\n');
            if text.len() >= 10_000_000 {
                break 'outer;
            }
        }
    }
    let icu: String = std::fs::read_to_string(fixtures.join("icu-speed.json")).unwrap();
    let icu_value = |name: &str| -> f64 {
        let at = icu.find(&format!("\"{name}\"")).unwrap();
        let rest = &icu[at..];
        let colon = rest.find(':').unwrap();
        let end = rest.find([',', '\n']).unwrap();
        rest[colon + 1..end].trim().parse().unwrap()
    };
    let words: Vec<&str> = text.split('\n').collect();
    let collator = collation::Collator::new("root").unwrap();
    let mut results: Vec<(&str, f64)> = Vec::new();
    results.push(("casefold", best_of_5(|| case::fold(&text).len())));
    results.push(("uppercase", best_of_5(|| case::to_upper(&text, "").len())));
    results.push(("lowercase", best_of_5(|| case::to_lower(&text, "").len())));
    results.push(("nfc", best_of_5(|| normalize(&text, Form::Nfc).len())));
    results.push(("nfd", best_of_5(|| normalize(&text, Form::Nfd).len())));
    results.push(("nfkc", best_of_5(|| normalize(&text, Form::Nfkc).len())));
    results.push((
        "graphemes",
        best_of_5(|| segment::grapheme_breaks(&text).len()),
    ));
    results.push((
        "collation_sort",
        best_of_5(|| {
            let mut sorted = words.clone();
            sorted.sort_by(|a, b| collator.compare(a, b));
            sorted.len() + sorted[0].len()
        }),
    ));
    results.push((
        "collation_sort_keys",
        best_of_5(|| words.iter().map(|word| collator.sort_key(word).len()).sum()),
    ));
    let mut json = format!("{{\n  \"bytes\": {},\n  \"guion_unicode\": \"this build\",\n  \"method\": \"best of 5, release build, single thread\",\n", text.len());
    let mut slow = Vec::new();
    for (index, (name, seconds)) in results.iter().enumerate() {
        let reference = icu_value(name);
        println!(
            "{name}: {seconds:.4}s, ICU4X {reference:.4}s, ratio {:.2}",
            seconds / reference
        );
        json.push_str(&format!(
            "  \"{name}\": {{\"seconds\": {seconds:.6}, \"icu4x_seconds\": {reference:.6}, \"ratio\": {:.3}}}{}\n",
            seconds / reference,
            if index + 1 < results.len() { "," } else { "" }
        ));
        if seconds / reference > 1.5 {
            slow.push(*name);
        }
    }
    json.push_str("}\n");
    if let Ok(path) = std::env::var("GUION_UNICODE_SPEED") {
        std::fs::write(path, json).unwrap();
    }
    assert!(slow.is_empty(), "over 1.5 times ICU4X: {slow:?}");
}

/// The cost of the first use of each compressed table group, in a process that has used none of them.
/// Run alone: `cargo test -p guion-unicode --test speed --release first_use -- --ignored --nocapture`.
#[test]
#[ignore = "a timing run"]
fn first_use_decode_cost() {
    use guion_unicode::{case, collation::Collator, names, props, segment};
    let time = |label: &str, run: &dyn Fn()| {
        let start = Instant::now();
        run();
        println!("first use, {label}: {:?}", start.elapsed());
    };
    time("properties (general category)", &|| {
        std::hint::black_box(props::general_category('a'));
    });
    time("case (lower)", &|| {
        std::hint::black_box(case::to_lower("Ab", ""));
    });
    time("segmentation (graphemes)", &|| {
        std::hint::black_box(segment::graphemes("ab").len());
    });
    time("character names", &|| {
        std::hint::black_box(names::name('a'));
    });
    time("collation, CLDR root", &|| {
        std::hint::black_box(Collator::new("und").unwrap().sort_key("ab"));
    });
    time("collation, DUCET", &|| {
        std::hint::black_box(Collator::new("ducet").unwrap().sort_key("ab"));
    });
    time("collation, German tailoring", &|| {
        std::hint::black_box(Collator::new("de-u-co-phonebk").unwrap().sort_key("ab"));
    });
}
