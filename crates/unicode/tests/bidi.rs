//! UAX #9 against BidiTest.txt and BidiCharacterTest.txt. The whole files are read when
//! `cargo xtask unicode-data fetch` has been run; the committed samples otherwise.

mod common;

use guion_unicode::bidi::{self, Direction};

/// The class values the tables use, by the short names of the test file.
fn class(name: &str) -> u8 {
    let sample = match name {
        "L" => 'a',
        "R" => '\u{5D0}',
        "AL" => '\u{627}',
        "EN" => '0',
        "ES" => '+',
        "ET" => '$',
        "AN" => '\u{660}',
        "CS" => ',',
        "NSM" => '\u{300}',
        "BN" => '\u{AD}',
        "B" => '\n',
        "S" => '\t',
        "WS" => ' ',
        "ON" => '!',
        "LRE" => '\u{202A}',
        "LRO" => '\u{202D}',
        "RLE" => '\u{202B}',
        "RLO" => '\u{202E}',
        "PDF" => '\u{202C}',
        "LRI" => '\u{2066}',
        "RLI" => '\u{2067}',
        "FSI" => '\u{2068}',
        "PDI" => '\u{2069}',
        other => panic!("unknown class {other}"),
    };
    bidi::class_value(sample)
}

fn levels_of(text: &str) -> Vec<Option<u8>> {
    text.split_whitespace()
        .map(|part| part.parse().ok())
        .collect()
}

fn numbers(text: &str) -> Vec<usize> {
    text.split_whitespace()
        .map(|part| part.parse().unwrap())
        .collect()
}

#[test]
fn bidi_test() {
    let file = common::require("ucd/BidiTest.txt", "BidiTest.txt");
    let (mut levels, mut order) = (Vec::new(), Vec::new());
    let (mut passed, mut total) = (0usize, 0usize);
    for line in file.lines() {
        if let Some(rest) = line.strip_prefix("@Levels:") {
            levels = levels_of(rest);
        } else if let Some(rest) = line.strip_prefix("@Reorder:") {
            order = numbers(rest);
        } else if !line.is_empty() && !line.starts_with(['#', '@']) {
            let (classes, set) = line.split_once(';').unwrap();
            let classes: Vec<u8> = classes.split_whitespace().map(class).collect();
            let set: u8 = set.trim().parse().unwrap();
            for (bit, direction) in [
                (1, Direction::Auto),
                (2, Direction::Ltr),
                (4, Direction::Rtl),
            ] {
                if set & bit == 0 {
                    continue;
                }
                let found = bidi::resolve_classes(&classes, &[], direction);
                total += 1;
                passed +=
                    usize::from(found.levels == levels && bidi::reorder(&found.levels) == order);
            }
        }
    }
    println!("BidiTest.txt: {passed} of {total}");
    assert!(total > 1000);
    assert_eq!(passed, total);
}

#[test]
fn bidi_character_test() {
    let file = common::require("ucd/BidiCharacterTest.txt", "BidiCharacterTest.txt");
    let (mut passed, mut total) = (0usize, 0usize);
    for line in file.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(';').collect();
        let chars: Vec<char> = common::chars(fields[0]).chars().collect();
        let direction = match fields[1] {
            "0" => Direction::Ltr,
            "1" => Direction::Rtl,
            _ => Direction::Auto,
        };
        let found = bidi::resolve(&chars, direction);
        total += 1;
        passed += usize::from(
            found.level.to_string() == fields[2]
                && found.levels == levels_of(fields[3])
                && bidi::reorder(&found.levels) == numbers(fields[4]),
        );
    }
    println!("BidiCharacterTest.txt: {passed} of {total}");
    assert!(total > 1000);
    assert_eq!(passed, total);
}

#[test]
fn display_and_back() {
    let logical = "abc \u{5D0}\u{5D1}\u{5D2} (def) 12";
    let shown = bidi::display(logical, Direction::Auto);
    assert_eq!(shown, "abc \u{5D2}\u{5D1}\u{5D0} (def) 12");
    // A right-to-left paragraph mirrors its brackets, keeps marks on their bases and keeps
    // the line end where it is.
    assert_eq!(
        bidi::display("\u{5D0}\u{5B0}(\u{5D1}) 12\n", Direction::Auto),
        "12 (\u{5D1})\u{5D0}\u{5B0}\n"
    );
    assert_eq!(bidi::levels("a \u{5D0}", Direction::Rtl), [2, 1, 1]);
    let visual = ["\u{5D2}", "\u{5D1}", "\u{5D0}", " ", "1", "2"];
    let order = bidi::visual_to_logical(&visual).unwrap();
    let read: String = order.iter().map(|&at| visual[at]).collect();
    assert_eq!(read, "12 \u{5D0}\u{5D1}\u{5D2}");
}
