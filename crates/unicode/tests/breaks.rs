mod common;
use common::require;

/// Runs a UAX #29 / #14 break test file: `÷` is a break, `×` is none; returns the number of lines.
fn run(file: &str, compute: impl Fn(&str) -> Vec<usize>) -> usize {
    let text = require(&format!("ucd/auxiliary/{file}"), file);
    let mut count = 0;
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let mut string = String::new();
        let mut expected = Vec::new();
        for token in line.split_whitespace() {
            match token {
                "÷" => expected.push(string.len()),
                "×" => {}
                hex => string.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()),
            }
        }
        let got = compute(&string);
        // The tests list the start of text as a boundary position 0 and the end as the length.
        assert_eq!(got, expected, "{file}: {line}");
        count += 1;
    }
    count
}

#[test]
fn grapheme_break_test() {
    let count = run(
        "GraphemeBreakTest.txt",
        guion_unicode::segment::grapheme_breaks,
    );
    println!("GraphemeBreakTest.txt: {count} lines");
    assert!(count > 700);
}

#[test]
fn word_break_test() {
    let count = run("WordBreakTest.txt", guion_unicode::segment::word_breaks);
    println!("WordBreakTest.txt: {count} lines");
    assert!(count > 1800);
}

#[test]
fn sentence_break_test() {
    let count = run(
        "SentenceBreakTest.txt",
        guion_unicode::segment::sentence_breaks,
    );
    println!("SentenceBreakTest.txt: {count} lines");
    assert!(count > 500);
}

#[test]
fn line_break_test() {
    let text = require("ucd/auxiliary/LineBreakTest.txt", "LineBreakTest.txt");
    let mut count = 0;
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let mut string = String::new();
        let mut expected = Vec::new();
        for token in line.split_whitespace() {
            match token {
                "÷" => expected.push(string.len()),
                "×" => {}
                hex => string.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()),
            }
        }
        let got: Vec<usize> = guion_unicode::linebreak::line_breaks(&string)
            .iter()
            .map(|b| b.offset)
            .collect();
        assert_eq!(got, expected, "LineBreakTest.txt: {line}");
        count += 1;
    }
    println!("LineBreakTest.txt: {count} lines");
    assert!(count > 19_000);
}
