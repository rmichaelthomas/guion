mod common;
use common::{chars, require};
use guion_unicode::normalize::{is_normalized, normalize, Form};

#[test]
fn normalization_test_txt_passes_every_line() {
    let text = require("ucd/NormalizationTest.txt", "NormalizationTest.txt");
    let mut checked = 0usize;
    for line in text.lines() {
        if line.starts_with('#') || line.starts_with('@') || line.trim().is_empty() {
            continue;
        }
        let columns: Vec<String> = line.split(';').take(5).map(chars).collect();
        let (c1, c2, c3, c4, c5) = (
            &columns[0],
            &columns[1],
            &columns[2],
            &columns[3],
            &columns[4],
        );
        let check = |form: Form, from: &[&String], want: &String| {
            for source in from {
                assert_eq!(
                    &normalize(source, form),
                    want,
                    "{form:?} of {source:?} on {line}"
                );
            }
            assert!(
                is_normalized(want, form),
                "{form:?} is_normalized({want:?}) on {line}"
            );
        };
        check(Form::Nfc, &[c1, c2, c3], c2);
        check(Form::Nfc, &[c4, c5], c4);
        check(Form::Nfd, &[c1, c2, c3], c3);
        check(Form::Nfd, &[c4, c5], c5);
        check(Form::Nfkc, &[c1, c2, c3, c4, c5], c4);
        check(Form::Nfkd, &[c1, c2, c3, c4, c5], c5);
        checked += 1;
    }
    assert!(checked > 19_000, "only {checked} lines");
    println!("NormalizationTest.txt: {checked} lines");
}

#[test]
fn every_scalar_not_listed_is_stable_in_every_form() {
    let text = require("ucd/NormalizationTest.txt", "NormalizationTest.txt");
    let mut listed = std::collections::HashSet::new();
    let mut in_part1 = false;
    for line in text.lines() {
        if line.starts_with("@Part1") {
            in_part1 = true;
            continue;
        }
        if line.starts_with("@Part") {
            in_part1 = false;
            continue;
        }
        if in_part1 && !line.starts_with('#') && !line.is_empty() {
            let first = line.split(';').next().unwrap();
            if !first.contains(' ') {
                listed.insert(u32::from_str_radix(first, 16).unwrap());
            }
        }
    }
    for cp in 0..=0x10ffffu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        if listed.contains(&cp) {
            continue;
        }
        let s = c.to_string();
        for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
            assert_eq!(normalize(&s, form), s, "U+{cp:04X} {form:?}");
        }
    }
}
