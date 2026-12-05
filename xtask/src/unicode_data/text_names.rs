//! Character names: a word dictionary, one id stream per named code point, algorithmic name patterns,
//! Hangul syllable parts, name aliases and named sequences.

use super::props::emit_blob;
use super::{fields, parse_range, read, Output, RustOut};
use std::collections::BTreeMap;
use std::path::Path;

fn push_id(stream: &mut Vec<u8>, id: usize) {
    if id < 127 {
        stream.push(id as u8);
    } else {
        let v = id - 127;
        stream.push(0x80 | (v >> 8) as u8);
        stream.push((v & 0xff) as u8);
    }
}

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let names_text = read(root, "ucd/extracted/DerivedName.txt")?;
    let mut explicit: BTreeMap<u32, String> = BTreeMap::new();
    let mut patterns: Vec<(u32, u32, String)> = Vec::new();
    for line in names_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        if let Some(prefix) = parts[1].strip_suffix('*') {
            patterns.push((low, high, prefix.to_owned()));
        } else {
            for cp in low..=high {
                explicit.insert(cp, parts[1].to_owned());
            }
        }
    }
    // Word dictionary ordered by frequency.
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for name in explicit.values() {
        for word in name.split(' ') {
            *counts.entry(word).or_default() += 1;
        }
    }
    let mut words: Vec<(&str, usize)> = counts.into_iter().collect();
    words.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let ids: BTreeMap<&str, usize> = words
        .iter()
        .enumerate()
        .map(|(id, (word, _))| (*word, id))
        .collect();
    if words.len() >= 127 + 0x7F00 {
        return Err("too many name words".into());
    }
    let mut stream: Vec<u8> = Vec::new();
    let mut cps: Vec<u8> = Vec::new();
    let mut blocks: Vec<u8> = Vec::new();
    for (index, (cp, name)) in explicit.iter().enumerate() {
        if index % 32 == 0 {
            blocks.extend((stream.len() as u32).to_le_bytes());
        }
        cps.extend(&cp.to_le_bytes()[..3]);
        for word in name.split(' ') {
            push_id(&mut stream, ids[word]);
        }
        stream.push(0x7f);
    }
    let mut dictionary: Vec<u8> = Vec::new();
    dictionary.extend((words.len() as u32).to_le_bytes());
    let mut offset = 0u32;
    for (word, _) in &words {
        dictionary.extend(offset.to_le_bytes());
        offset += word.len() as u32;
    }
    dictionary.extend(offset.to_le_bytes());
    for (word, _) in &words {
        dictionary.extend(word.as_bytes());
    }
    emit_blob(output, tables, "NAME_WORDS", dictionary);
    emit_blob(output, tables, "NAME_STREAM", stream);
    emit_blob(output, tables, "NAME_CPS", cps);
    emit_blob(output, tables, "NAME_BLOCKS", blocks);
    tables.line(&format!(
        "pub const NAME_COUNT: usize = {};",
        explicit.len()
    ));
    tables.line(&format!(
        "pub static NAME_PATTERNS: [(u32, u32, &str); {}] = [",
        patterns.len()
    ));
    for (low, high, prefix) in &patterns {
        tables.line(&format!("    ({low:#x}, {high:#x}, {prefix:?}),"));
    }
    tables.line("];");

    // Hangul syllable parts from Jamo.txt.
    let jamo = read(root, "ucd/Jamo.txt")?;
    let mut l = Vec::new();
    let mut v = Vec::new();
    let mut t: Vec<String> = vec![String::new()];
    for line in jamo.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad jamo code point")?;
        match cp {
            0x1100..=0x1112 => l.push(parts[1].to_owned()),
            0x1161..=0x1175 => v.push(parts[1].to_owned()),
            0x11A8..=0x11C2 => t.push(parts[1].to_owned()),
            _ => {}
        }
    }
    if l.len() != 19 || v.len() != 21 || t.len() != 28 {
        return Err("Jamo.txt does not give 19 + 21 + 27 short names".into());
    }
    tables.line(&format!("pub static JAMO_L: [&str; 19] = {l:?};"));
    tables.line(&format!("pub static JAMO_V: [&str; 21] = {v:?};"));
    tables.line(&format!("pub static JAMO_T: [&str; 28] = {t:?};"));

    // Name aliases and named sequences.
    let aliases = read(root, "ucd/NameAliases.txt")?;
    let mut alias_list: Vec<(String, u32)> = Vec::new();
    for line in aliases.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 3 {
            continue;
        }
        alias_list.push((
            parts[1].to_owned(),
            u32::from_str_radix(parts[0], 16).map_err(|_| "bad alias code point")?,
        ));
    }
    alias_list.sort();
    tables.line(&format!(
        "pub static NAME_ALIASES: [(&str, u32); {}] = [",
        alias_list.len()
    ));
    for (name, cp) in &alias_list {
        tables.line(&format!("    ({name:?}, {cp:#x}),"));
    }
    tables.line("];");
    let sequences = read(root, "ucd/NamedSequences.txt")?;
    let mut sequence_list: Vec<(String, Vec<u32>)> = Vec::new();
    for line in sequences.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let chars: Vec<u32> = parts[1]
            .split_whitespace()
            .map(|part| u32::from_str_radix(part, 16).map_err(|_| "bad sequence"))
            .collect::<Result<_, _>>()?;
        sequence_list.push((parts[0].to_owned(), chars));
    }
    sequence_list.sort();
    tables.line(&format!(
        "pub static NAMED_SEQUENCES: [(&str, &[u32]); {}] = [",
        sequence_list.len()
    ));
    for (name, chars) in &sequence_list {
        tables.line(&format!("    ({name:?}, &{chars:?}),"));
    }
    tables.line("];");
    Ok(())
}
