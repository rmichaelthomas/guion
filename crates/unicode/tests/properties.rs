//! Lane B: every code point's properties against the Unicode Character Database files (the generator read
//! the same files, so this checks the packed tables and the readers; the Python comparison in
//! `evaluation/development/unicode/lane_b_python.py` is the independent second check).

mod common;
use common::data_file;
use guion_unicode::{names, props};

/// `(first, last, value)` for each data line of a UCD file, with the value taken from `field`.
fn ranges(file: &str, field: usize) -> Vec<(u32, u32, String)> {
    let text = data_file(file, file.rsplit('/').next().unwrap())
        .unwrap_or_else(|| panic!("missing {file}: run `cargo xtask unicode-data fetch`"));
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(';').map(str::trim).collect();
        let (low, high) = match parts[0].split_once("..") {
            Some((low, high)) => (low, high),
            None => (parts[0], parts[0]),
        };
        out.push((
            u32::from_str_radix(low, 16).unwrap(),
            u32::from_str_radix(high, 16).unwrap(),
            parts[field].to_owned(),
        ));
    }
    out
}

/// Checks `get` on every code point listed in `file`; returns how many were checked.
fn check_ranges(
    file: &str,
    field: usize,
    what: &str,
    get: &dyn Fn(char) -> String,
    same: &dyn Fn(&str, &str) -> bool,
) -> usize {
    let mut checked = 0;
    let mut failures = 0;
    for (low, high, want) in ranges(file, field) {
        for cp in low..=high {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            checked += 1;
            let got = get(c);
            if !same(&got, &want) {
                failures += 1;
                if failures <= 5 {
                    println!("{what}: U+{cp:04X} is {got:?}, {file} says {want:?}");
                }
            }
        }
    }
    println!("{what}: {checked} code points checked, {failures} differences");
    assert_eq!(failures, 0, "{what}");
    checked
}

fn eq(a: &str, b: &str) -> bool {
    a == b
}

#[test]
fn general_category_bidi_width_combining_class() {
    check_ranges(
        "ucd/extracted/DerivedGeneralCategory.txt",
        1,
        "General_Category",
        &|c| props::general_category(c).to_owned(),
        &eq,
    );
    check_ranges(
        "ucd/extracted/DerivedBidiClass.txt",
        1,
        "Bidi_Class",
        &|c| props::bidi_class(c).to_owned(),
        &eq,
    );
    check_ranges(
        "ucd/extracted/DerivedCombiningClass.txt",
        1,
        "Canonical_Combining_Class",
        &|c| props::combining_class(c).to_string(),
        &eq,
    );
    check_ranges(
        "ucd/EastAsianWidth.txt",
        1,
        "East_Asian_Width",
        &|c| props::east_asian_width(c).to_owned(),
        &eq,
    );
}

#[test]
fn script_block_age() {
    // Scripts.txt gives long names; script() returns long names
    check_ranges(
        "ucd/Scripts.txt",
        1,
        "Script",
        &|c| props::script(c).to_owned(),
        &|a, b| a == b,
    );
    check_ranges(
        "ucd/Blocks.txt",
        1,
        "Block",
        &|c| props::block(c).to_owned(),
        &|a, b| a == b,
    );
    check_ranges(
        "ucd/DerivedAge.txt",
        1,
        "Age",
        &|c| props::age(c).to_owned(),
        &|a, b| a == b,
    );
}

#[test]
fn numeric_values() {
    let mut failures = 0;
    let mut checked = 0;
    for (low, high, want) in ranges("ucd/extracted/DerivedNumericValues.txt", 3) {
        for cp in low..=high {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            checked += 1;
            let value = props::numeric_value(c);
            let expected = match want.split_once('/') {
                Some((n, d)) => n.parse::<f64>().unwrap() / d.parse::<f64>().unwrap(),
                None => want.parse::<f64>().unwrap(),
            };
            if value.is_none_or(|v| (v - expected).abs() > 1e-9) {
                failures += 1;
                if failures <= 5 {
                    println!("U+{cp:04X}: {value:?}, file says {want}");
                }
            }
        }
    }
    println!("Numeric_Value: {checked} code points checked, {failures} differences");
    assert_eq!(failures, 0);
}

#[test]
fn binary_properties() {
    let mut total = 0;
    for file in [
        "ucd/PropList.txt",
        "ucd/DerivedCoreProperties.txt",
        "ucd/emoji/emoji-data.txt",
        "ucd/extracted/DerivedBinaryProperties.txt",
    ] {
        let mut by_property: std::collections::BTreeMap<String, Vec<(u32, u32)>> =
            Default::default();
        for (low, high, name) in ranges(file, 1) {
            by_property.entry(name).or_default().push((low, high));
        }
        for (name, list) in by_property {
            if name == "InCB" || name.contains(' ') {
                continue;
            }
            let Some(index) = props::binary_property_index(&name) else {
                continue;
            };
            let mut set = std::collections::HashSet::new();
            for (low, high) in &list {
                for cp in *low..=*high {
                    set.insert(cp);
                }
            }
            let mut failures = 0;
            for cp in 0..=0x10ffffu32 {
                let Some(c) = char::from_u32(cp) else {
                    continue;
                };
                if props::has_binary(c, index) != set.contains(&cp) {
                    failures += 1;
                    if failures <= 3 {
                        println!("{name}: U+{cp:04X} differs from {file}");
                    }
                }
            }
            assert_eq!(failures, 0, "{name} in {file}");
            total += 1;
        }
    }
    println!("{total} binary property lists checked over every code point");
    assert!(total >= 40);
}

#[test]
fn names_round_trip() {
    let text = data_file("ucd/UnicodeData.txt", "UnicodeData.txt").expect("UnicodeData.txt");
    let mut checked = 0;
    let mut first: Option<u32> = None;
    for line in text.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 3 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).unwrap();
        if parts[1].ends_with(", First>") {
            first = Some(cp);
            continue;
        }
        let range = match (parts[1].ends_with(", Last>"), first.take()) {
            (true, Some(start)) => start..=cp,
            _ => cp..=cp,
        };
        let algorithmic = parts[1].starts_with('<');
        for value in range {
            let Some(c) = char::from_u32(value) else {
                continue;
            };
            let got = names::name(c);
            if algorithmic {
                // CJK, Hangul and the like have rule-made names; control characters have none.
                if let Some(name) = &got {
                    assert_eq!(
                        names::lookup(name).as_deref(),
                        Some(c.to_string().as_str()),
                        "U+{value:04X} {name}"
                    );
                }
            } else {
                assert_eq!(got.as_deref(), Some(parts[1]), "name of U+{value:04X}");
                assert_eq!(
                    names::lookup(parts[1]).as_deref(),
                    Some(c.to_string().as_str()),
                    "lookup of {}",
                    parts[1]
                );
            }
            checked += 1;
        }
    }
    println!("names: {checked} code points round-tripped");
    assert!(checked > 150_000);
}
