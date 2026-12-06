//! Dumps of the classes the regex crate builds: every property query it accepts, the Perl classes,
//! and the simple case-folding closure of every character.

use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange, Hir, HirKind};
use std::fmt::Write as _;

const QUERIES: &str = include_str!("../../fixtures/property-queries.txt");

fn ranges_text(class: &ClassUnicode) -> String {
    let mut out = String::new();
    for (index, range) in class.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{:X}-{:X}", range.start() as u32, range.end() as u32);
    }
    out
}

fn class_of(pattern: &str) -> Option<ClassUnicode> {
    let hir: Hir = regex_syntax::ParserBuilder::new()
        .build()
        .parse(pattern)
        .ok()?;
    match hir.kind() {
        HirKind::Class(regex_syntax::hir::Class::Unicode(class)) => Some(class.clone()),
        // A class of one character is simplified to a literal.
        HirKind::Literal(literal) => {
            let text = std::str::from_utf8(&literal.0).ok()?;
            let mut chars = text.chars();
            let c = chars.next()?;
            chars
                .next()
                .is_none()
                .then(|| ClassUnicode::new([ClassUnicodeRange::new(c, c)]))
        }
        _ => None,
    }
}

pub fn run_classes(path: &str) {
    let mut out = String::new();
    let mut accepted = 0;
    let mut queries: Vec<String> = QUERIES.lines().map(|q| format!("\\p{{{q}}}")).collect();
    for letter in 'A'..='Z' {
        queries.push(format!("\\p{letter}"));
    }
    for letter in 'a'..='z' {
        queries.push(format!("\\p{letter}"));
    }
    for q in ["\\w", "\\d", "\\s", "\\W", "\\D", "\\S"] {
        queries.push(q.to_string());
    }
    for pattern in queries {
        match class_of(&pattern) {
            Some(class) => {
                accepted += 1;
                let _ = writeln!(out, "{pattern}\tok\t{}", ranges_text(&class));
            }
            None => {
                let _ = writeln!(out, "{pattern}\terr\t");
            }
        }
    }
    std::fs::write(path, out).unwrap();
    eprintln!("classes: {accepted} queries accepted");
}

pub fn run_folds(path: &str) {
    let mut out = String::new();
    let mut count = 0;
    for code in 0u32..=0x10FFFF {
        let Some(c) = char::from_u32(code) else {
            continue;
        };
        let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
        class.try_case_fold_simple().unwrap();
        if class.iter().map(|r| r.len()).sum::<usize>() > 1 {
            count += 1;
            let _ = writeln!(out, "{code:X}\t{}", ranges_text(&class));
        }
    }
    std::fs::write(path, out).unwrap();
    eprintln!("folds: {count} characters with a non-trivial closure");
}
