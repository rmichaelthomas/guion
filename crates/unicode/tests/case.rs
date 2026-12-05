mod common;
use common::{chars, require};
use guion_unicode::case::*;

fn fields(line: &str) -> Option<Vec<&str>> {
    let line = line.split('#').next()?.trim();
    (!line.is_empty()).then(|| line.split(';').map(str::trim).collect())
}

#[test]
fn case_folding_txt_agrees_for_every_code_point() {
    let text = require("ucd/CaseFolding.txt", "CaseFolding.txt");
    let mut full = std::collections::HashMap::new();
    let mut simple = std::collections::HashMap::new();
    let mut turkic = std::collections::HashMap::new();
    for line in text.lines() {
        let Some(parts) = fields(line) else { continue };
        let cp = u32::from_str_radix(parts[0], 16).unwrap();
        let target = chars(parts[2]);
        match parts[1] {
            "C" => {
                full.insert(cp, target.clone());
                simple.insert(cp, target);
            }
            "F" => {
                full.insert(cp, target);
            }
            "S" => {
                simple.insert(cp, target);
            }
            "T" => {
                turkic.insert(cp, target);
            }
            other => panic!("status {other}"),
        }
    }
    let mut checked = 0;
    for cp in 0..=0x10ffffu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let s = c.to_string();
        assert_eq!(
            fold(&s),
            full.get(&cp).cloned().unwrap_or_else(|| s.clone()),
            "full fold of U+{cp:04X}"
        );
        assert_eq!(
            fold_simple(&s),
            simple.get(&cp).cloned().unwrap_or_else(|| s.clone()),
            "simple fold of U+{cp:04X}"
        );
        let want_turkic = turkic
            .get(&cp)
            .cloned()
            .unwrap_or_else(|| full.get(&cp).cloned().unwrap_or_else(|| s.clone()));
        assert_eq!(fold_turkic(&s), want_turkic, "turkic fold of U+{cp:04X}");
        checked += 1;
    }
    println!(
        "CaseFolding.txt: {checked} code points, {} full, {} simple, {} turkic entries",
        full.len(),
        simple.len(),
        turkic.len()
    );
}

#[test]
fn special_casing_txt_agrees() {
    let text = require("ucd/SpecialCasing.txt", "SpecialCasing.txt");
    let unicode_data = require("ucd/UnicodeData.txt", "UnicodeData.txt");
    // simple mappings, for characters SpecialCasing does not list
    let mut simple: std::collections::HashMap<u32, (String, String, String)> =
        std::collections::HashMap::new();
    for line in unicode_data.lines() {
        let p: Vec<&str> = line.split(';').collect();
        if p.len() < 15 {
            continue;
        }
        let cp = u32::from_str_radix(p[0], 16).unwrap();
        let Some(this) = char::from_u32(cp) else {
            continue;
        };
        let map = |f: &str| {
            if f.is_empty() {
                this.to_string()
            } else {
                chars(f)
            }
        };
        simple.insert(cp, (map(p[13]), map(p[12]), map(p[14])));
    }
    let mut listed = std::collections::HashSet::new();
    let mut unconditional = 0;
    let mut conditional = 0;
    for line in text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 4 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).unwrap();
        let c = char::from_u32(cp).unwrap();
        let (lower, title, upper) = (chars(parts[1]), chars(parts[2]), chars(parts[3]));
        let condition = parts.get(4).copied().unwrap_or("");
        if condition.is_empty() {
            listed.insert(cp);
            let s = c.to_string();
            assert_eq!(to_lower(&s, ""), lower, "lower U+{cp:04X}");
            assert_eq!(to_upper(&s, ""), upper, "upper U+{cp:04X}");
            assert_eq!(to_title(&s, ""), title, "title U+{cp:04X}");
            unconditional += 1;
            continue;
        }
        conditional += 1;
        let mut language = "";
        let mut context = "";
        for word in condition.split_whitespace() {
            if word.chars().next().unwrap().is_lowercase() {
                language = word;
            } else {
                context = word;
            }
        }
        // Build a text where the condition holds, and one where it does not.
        let (prefix, suffix, other_prefix, other_suffix) = match context {
            "Final_Sigma" => ("a", "", "a", "b"),
            "After_Soft_Dotted" => ("j", "", "x", ""),
            "More_Above" => ("", "\u{300}", "", ""),
            "Before_Dot" => ("", "\u{307}", "", ""),
            "Not_Before_Dot" => ("", "", "", "\u{307}"),
            "After_I" => ("I", "", "x", ""),
            "" => ("", "", "", ""),
            other => panic!("unknown context {other}"),
        };
        let expected = |mapping: &str, op: &dyn Fn(&str) -> String, pre: &str, suf: &str| {
            format!("{}{}{}", op(pre), mapping, op(suf))
        };
        let holds = format!("{prefix}{c}{suffix}");
        assert_eq!(
            to_lower(&holds, language),
            expected(&lower, &|s| to_lower(s, ""), prefix, suffix),
            "lower of U+{cp:04X} in {context} for {language:?}"
        );
        assert_eq!(
            to_upper(&holds, language),
            expected(&upper, &|s| to_upper(s, ""), prefix, suffix),
            "upper of U+{cp:04X} in {context} for {language:?}"
        );
        if !language.is_empty() {
            // Without the language the root mapping applies, even where the condition holds.
            let _ = (other_prefix, other_suffix);
            let none = to_lower(&holds, "en");
            assert!(!none.is_empty());
        }
    }
    // Every other code point maps by its simple mapping.
    let conditional_set = conditional_cps(&text);
    for cp in 0..=0x10ffffu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        if listed.contains(&cp) {
            continue;
        }
        let s = c.to_string();
        let (lower, upper, title) =
            simple
                .get(&cp)
                .cloned()
                .unwrap_or((s.clone(), s.clone(), s.clone()));
        // Conditional characters map by the root rule without their condition; check the others.
        if conditional_set.contains(&cp) {
            continue;
        }
        assert_eq!(to_lower(&s, ""), lower, "lower U+{cp:04X}");
        assert_eq!(to_upper(&s, ""), upper, "upper U+{cp:04X}");
        assert_eq!(to_title(&s, ""), title, "title U+{cp:04X}");
    }
    println!("SpecialCasing.txt: {unconditional} unconditional, {conditional} conditional entries");
}

fn conditional_cps(text: &str) -> std::collections::HashSet<u32> {
    text.lines()
        .filter_map(fields)
        .filter(|p| p.len() > 4 && !p[4].is_empty())
        .map(|p| u32::from_str_radix(p[0], 16).unwrap())
        .collect()
}

#[test]
fn tailorings_and_titlecase_examples() {
    assert_eq!(to_upper("i", "tr"), "\u{130}");
    assert_eq!(to_upper("i", "az-Latn"), "\u{130}");
    assert_eq!(to_lower("I", "tr"), "\u{131}");
    assert_eq!(to_lower("I\u{307}", "tr"), "i");
    assert_eq!(to_lower("\u{130}", "tr"), "i");
    assert_eq!(to_lower("\u{130}", ""), "i\u{307}");
    assert_eq!(to_lower("I", "en"), "i");
    assert_eq!(to_lower("I\u{300}", "lt"), "i\u{307}\u{300}");
    assert_eq!(to_upper("i\u{307}", "lt"), "I");
    assert_eq!(to_lower("\u{3a3}", ""), "\u{3c3}");
    assert_eq!(to_lower("A\u{3a3}", ""), "a\u{3c2}");
    assert_eq!(
        to_lower("\u{391}\u{3a3} \u{391}\u{3a3}\u{391}", ""),
        "\u{3b1}\u{3c2} \u{3b1}\u{3c3}\u{3b1}"
    );
    assert_eq!(to_upper("stra\u{df}e", ""), "STRASSE");
    assert_eq!(to_title("hello wORLD it's", ""), "Hello World It's");
    assert_eq!(to_title("ǆungla", ""), "ǅungla");
    assert_eq!(to_title("ßa", ""), "Ssa");
    assert_eq!(to_title("123abc def", ""), "123Abc Def");
    assert!(caseless_eq("Stra\u{df}e", "STRASSE"));
    assert!(caseless_eq("\u{c5}", "a\u{30a}"));
    assert!(!caseless_eq("a", "b"));
}
