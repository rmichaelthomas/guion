mod common;
use common::require;

fn try_chars(hex: &str) -> Option<String> {
    hex.split_whitespace()
        .map(|part| char::from_u32(u32::from_str_radix(part, 16).ok()?))
        .collect()
}
use guion_unicode::collation::Collator;

/// The strings of a CollationTest file in order; every string's key must not be less than the one before.
fn check(file: &str, name: &str, locale: &str) -> usize {
    let text = require(file, name);
    let collator = Collator::new(locale).unwrap();
    let mut previous: Option<(String, Vec<u8>, String)> = None;
    let mut count = 0;
    let mut failures = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let codes = line.split(';').next().unwrap().trim();
        let Some(string) = try_chars(codes) else {
            continue;
        };
        let key = collator.sort_key(&string);
        if let Some((_, before_key, before_codes)) = &previous {
            if before_key > &key {
                failures += 1;
                if failures <= 10 {
                    println!("{name}: out of order: {before_codes} then {codes}");
                }
            }
        }
        previous = Some((string, key, codes.to_owned()));
        count += 1;
    }
    println!("{name} ({locale}): {count} strings, {failures} out of order");
    assert_eq!(failures, 0, "{name}");
    count
}

#[test]
fn cldr_root_non_ignorable() {
    check(
        "cldr/common/uca/CollationTest_CLDR_NON_IGNORABLE_SHORT.txt",
        "CollationTest_CLDR_NON_IGNORABLE_SHORT.txt",
        "und-u-ks-level3",
    );
}

#[test]
fn cldr_root_shifted() {
    check(
        "cldr/common/uca/CollationTest_CLDR_SHIFTED_SHORT.txt",
        "CollationTest_CLDR_SHIFTED_SHORT.txt",
        "und-u-ka-shifted-ks-level4",
    );
}

#[test]
#[ignore = "needs the 40MB of full files `cargo xtask unicode-data fetch` downloads; run with --ignored"]
fn cldr_root_full_files() {
    check(
        "cldr/common/uca/CollationTest_CLDR_NON_IGNORABLE.txt",
        "CollationTest_CLDR_NON_IGNORABLE.txt",
        "und-u-ks-level3",
    );
    check(
        "cldr/common/uca/CollationTest_CLDR_SHIFTED.txt",
        "CollationTest_CLDR_SHIFTED.txt",
        "und-u-ka-shifted-ks-level4",
    );
}

#[test]
fn every_tailoring_builds_and_orders_a_sample() {
    use guion_unicode::collation::locales;
    let sample = [
        "a", "A", "ä", "z", "ñ", "ç", "я", "Я", "日", "한", "ا", "1", "10", "2", " ", "-", "é",
        "ß", "ø", "å",
    ];
    let mut built = 0;
    for locale in locales() {
        let kinds = [
            "",
            "-u-co-search",
            "-u-co-phonebk",
            "-u-co-trad",
            "-u-co-pinyin",
            "-u-co-stroke",
            "-u-co-zhuyin",
            "-u-co-unihan",
            "-u-co-eor",
            "-u-co-emoji",
            "-u-co-dict",
            "-u-co-compat",
        ];
        for kind in kinds {
            let tag = format!("{locale}{kind}");
            let Ok(collator) = Collator::new(&tag) else {
                continue;
            };
            let mut keys: Vec<Vec<u8>> = sample.iter().map(|s| collator.sort_key(s)).collect();
            keys.sort();
            built += 1;
        }
    }
    println!("{built} locale and type combinations built");
    assert!(built >= 156);
}

#[test]
fn options_change_the_order() {
    let compare =
        |tag: &str, a: &str, b: &str| guion_unicode::collation::compare(a, b, tag).unwrap();
    use std::cmp::Ordering::*;
    assert_eq!(compare("en", "a", "B"), Less);
    assert_eq!(compare("en", "a", "A"), Less);
    assert_eq!(compare("en-u-kf-upper", "a", "A"), Greater);
    assert_eq!(compare("en-u-ks-level1", "a", "A"), Equal);
    assert_eq!(compare("en-u-ks-level1", "a", "á"), Equal);
    assert_eq!(compare("en-u-ks-level2", "a", "á"), Less);
    assert_eq!(compare("en-u-ks-level2", "a", "A"), Equal);
    assert_eq!(compare("en-u-kc-true-ks-level2", "a", "A"), Less);
    assert_eq!(compare("en", "a2", "a10"), Greater);
    assert_eq!(compare("en-u-kn-true", "a2", "a10"), Less);
    assert_eq!(compare("en-u-kn-true", "a02", "a2"), Equal);
    assert_eq!(compare("en", "a b", "ab"), Less);
    assert_eq!(compare("en-u-ka-shifted-ks-level3", "a b", "ab"), Equal);
    assert_eq!(compare("en-u-ka-shifted-ks-level4", "a b", "ab"), Less);
    assert_eq!(compare("fr-u-kb-true", "cote", "côte"), Less);
    assert_eq!(compare("fr-u-kb-true", "côte", "coté"), Less);
    assert_eq!(compare("en", "côte", "coté"), Greater);
    assert_eq!(compare("sv", "z", "ä"), Less);
    assert_eq!(compare("de", "z", "ä"), Greater);
    assert_eq!(compare("de-u-co-phonebk", "ae", "ä"), Less);
    assert_eq!(compare("es", "nz", "ñ"), Less);
    assert_eq!(compare("es-u-co-trad", "cz", "ch"), Less);
    assert_eq!(compare("es-u-co-trad", "ch", "d"), Less);
    assert_eq!(compare("es-u-co-trad", "d", "ch"), Greater);
    assert!(guion_unicode::collation::compare("a", "b", "x").is_err());
    assert!(guion_unicode::collation::compare("a", "b", "en-u-co-nosuchtype").is_err());
    assert_eq!(compare("", "a", "b"), Less);
    assert_eq!(compare("root", "a", "b"), Less);
}
