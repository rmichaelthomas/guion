//! Case mapping data: simple mappings of UnicodeData, full and conditional mappings of SpecialCasing, full,
//! simple and Turkic case folding of CaseFolding.

use super::props::emit_blob;
use super::trie::Table;
use super::{fields, read, Output, RustOut};
use std::collections::BTreeMap;
use std::path::Path;

/// A SpecialCasing line with a condition: code point, language, context, lower, title, upper.
type Conditional = (u32, String, String, Vec<u32>, Vec<u32>, Vec<u32>);

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let unicode_data = read(root, "ucd/UnicodeData.txt")?;
    // cp -> (lower, upper, title) simple mappings
    let mut simple: BTreeMap<u32, (i64, i64, i64)> = BTreeMap::new();
    for line in unicode_data.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 15 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad code point")?;
        let delta = |field: &str| -> Result<i64, String> {
            if field.is_empty() {
                Ok(0)
            } else {
                Ok(
                    i64::from(u32::from_str_radix(field, 16).map_err(|_| "bad mapping")?)
                        - i64::from(cp),
                )
            }
        };
        let (lower, upper, title) = (delta(parts[13])?, delta(parts[12])?, delta(parts[14])?);
        if lower != 0 || upper != 0 || title != 0 {
            simple.insert(cp, (lower, upper, title));
        }
    }

    let hex_list = |text: &str| -> Result<Vec<u32>, String> {
        text.split_whitespace()
            .map(|part| u32::from_str_radix(part, 16).map_err(|_| "bad mapping".to_owned()))
            .collect()
    };

    // CaseFolding.txt: C common, F full, S simple, T Turkic.
    let folding = read(root, "ucd/CaseFolding.txt")?;
    let mut fold_simple: BTreeMap<u32, i64> = BTreeMap::new();
    let mut fold_full: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut fold_turkic: Vec<(u32, u32)> = Vec::new();
    for line in folding.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 3 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad code point")?;
        let target = hex_list(parts[2])?;
        match parts[1] {
            "C" => {
                fold_simple.insert(cp, i64::from(target[0]) - i64::from(cp));
            }
            "S" => {
                fold_simple.insert(cp, i64::from(target[0]) - i64::from(cp));
            }
            "F" => {
                fold_full.insert(cp, target);
            }
            "T" => fold_turkic.push((cp, target[0])),
            other => return Err(format!("unknown case folding status {other}")),
        }
    }

    // SpecialCasing.txt: code; lower; title; upper; [conditions;]
    let special = read(root, "ucd/SpecialCasing.txt")?;
    let mut full_lower: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut full_title: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut full_upper: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut conditional: Vec<Conditional> = Vec::new();
    for line in special.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 4 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad code point")?;
        let (lower, title, upper) = (
            hex_list(parts[1])?,
            hex_list(parts[2])?,
            hex_list(parts[3])?,
        );
        if parts.len() > 4 && !parts[4].is_empty() {
            // "tr", "az", "lt After_Soft_Dotted", "Final_Sigma", "Not_Before_Dot" ...
            let mut language = String::new();
            let mut context = String::new();
            for word in parts[4].split_whitespace() {
                if word.chars().next().is_some_and(|c| c.is_lowercase()) {
                    language = word.to_owned();
                } else {
                    context = word.to_owned();
                }
            }
            conditional.push((cp, language, context, lower, title, upper));
        } else {
            let single = |list: &[u32]| list.len() == 1;
            let (simple_lower, simple_upper, simple_title) =
                simple.get(&cp).copied().unwrap_or((0, 0, 0));
            // Only record where the full mapping differs from the simple one.
            let differs = |list: &[u32], delta: i64| {
                !(single(list) && i64::from(list[0]) - i64::from(cp) == delta)
            };
            if differs(&lower, simple_lower) {
                full_lower.insert(cp, lower);
            }
            if differs(&title, simple_title) {
                full_title.insert(cp, title);
            }
            if differs(&upper, simple_upper) {
                full_upper.insert(cp, upper);
            }
        }
    }

    // One record per distinct combination, a trie of record numbers.
    const HAS_FULL_LOWER: u16 = 1;
    const HAS_FULL_UPPER: u16 = 2;
    const HAS_FULL_TITLE: u16 = 4;
    const HAS_FULL_FOLD: u16 = 8;
    const HAS_CONDITIONAL: u16 = 16;
    let mut records: Vec<(u16, i64, i64, i64, i64)> = vec![(0, 0, 0, 0, 0)];
    let mut case = Table::new(0);
    let mut all: Vec<u32> = Vec::new();
    all.extend(simple.keys());
    all.extend(fold_simple.keys());
    all.extend(fold_full.keys());
    all.extend(full_lower.keys());
    all.extend(full_upper.keys());
    all.extend(full_title.keys());
    all.extend(conditional.iter().map(|entry| entry.0));
    all.sort_unstable();
    all.dedup();
    for cp in all {
        let (lower, upper, title) = simple.get(&cp).copied().unwrap_or((0, 0, 0));
        let mut flags = 0;
        if full_lower.contains_key(&cp) {
            flags |= HAS_FULL_LOWER;
        }
        if full_upper.contains_key(&cp) {
            flags |= HAS_FULL_UPPER;
        }
        if full_title.contains_key(&cp) {
            flags |= HAS_FULL_TITLE;
        }
        if fold_full.contains_key(&cp) {
            flags |= HAS_FULL_FOLD;
        }
        if conditional.iter().any(|entry| entry.0 == cp) {
            flags |= HAS_CONDITIONAL;
        }
        let record = (
            flags,
            lower,
            upper,
            title,
            fold_simple.get(&cp).copied().unwrap_or(0),
        );
        let index = match records.iter().position(|candidate| *candidate == record) {
            Some(index) => index,
            None => {
                records.push(record);
                records.len() - 1
            }
        };
        case.values[cp as usize] = index as u64;
    }
    tables.line(&format!(
        "pub static CASE_RECORDS: [(u16, i32, i32, i32, i32); {}] = [",
        records.len()
    ));
    for (flags, lower, upper, title, fold) in &records {
        tables.line(&format!(
            "    ({flags}, {lower}, {upper}, {title}, {fold}),"
        ));
    }
    tables.line("];");
    emit_blob(output, tables, "CASE", case.to_bytes(1));
    let emit_full = |tables: &mut RustOut, name: &str, map: &BTreeMap<u32, Vec<u32>>| {
        tables.line(&format!(
            "pub static {name}: [(u32, &[u32]); {}] = [",
            map.len()
        ));
        for (cp, list) in map {
            tables.line(&format!("    ({cp:#x}, &{list:?}),"));
        }
        tables.line("];");
    };
    emit_full(tables, "FULL_LOWER", &full_lower);
    emit_full(tables, "FULL_UPPER", &full_upper);
    emit_full(tables, "FULL_TITLE", &full_title);
    emit_full(tables, "FULL_FOLD", &fold_full);
    tables.line(&format!(
        "pub static FOLD_TURKIC: [(u32, u32); {}] = [",
        fold_turkic.len()
    ));
    for (from, to) in &fold_turkic {
        tables.line(&format!("    ({from:#x}, {to:#x}),"));
    }
    tables.line("];");
    tables.line(&format!(
        "pub static CONDITIONAL_CASING: [(u32, &str, &str, &[u32], &[u32], &[u32]); {}] = [",
        conditional.len()
    ));
    for (cp, language, context, lower, title, upper) in &conditional {
        tables.line(&format!(
            "    ({cp:#x}, {language:?}, {context:?}, &{lower:?}, &{title:?}, &{upper:?}),"
        ));
    }
    tables.line("];");
    Ok(())
}
