//! Collation data: the CLDR root collation from FractionalUCA (a fractional weight per collation element),
//! the script group boundaries for reordering, the special `[first ...]`/`[last ...]` anchors, and the CLDR
//! tailoring rules of every locale (kept as their rule text; the runtime reads them).

use super::props::emit_blob;
use super::{read, Output, RustOut};
use std::collections::BTreeMap;
use std::path::Path;

fn bytes_value(text: &str, max: usize, what: &str) -> Result<u32, String> {
    let mut value = 0u32;
    for (count, part) in text.split_whitespace().enumerate() {
        let byte = u8::from_str_radix(part, 16).map_err(|_| format!("bad weight byte {part}"))?;
        if count >= max {
            return Err(format!("a {what} weight has more than {max} bytes: {text}"));
        }
        value |= u32::from(byte) << (8 * (3 - count));
    }
    Ok(value)
}

type Ce = (u32, u16, u16);

/// The unified ideographs in the order CLDR sorts them (radical, then stroke): the `[radical ...]` lists of
/// FractionalUCA.txt in turn, then any unified ideograph they leave out in code point order, as runs
/// (first code point, last code point, position of the first).
pub fn han_runs(fractional: &str, han: &[(u32, u32)]) -> Vec<(u32, u32, u32)> {
    let mut order: Vec<u32> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in fractional.lines() {
        let Some(rest) = line.strip_prefix("[radical ") else {
            continue;
        };
        let Some((_, list)) = rest.split_once(':') else {
            continue;
        };
        let list = list.trim_end_matches(']');
        let chars: Vec<char> = list.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let start = chars[i] as u32;
            if i + 2 < chars.len() && chars[i + 1] == '-' {
                let end = chars[i + 2] as u32;
                for cp in start..=end {
                    if seen.insert(cp) {
                        order.push(cp);
                    }
                }
                i += 3;
            } else {
                if seen.insert(start) {
                    order.push(start);
                }
                i += 1;
            }
        }
    }
    for &(low, high) in han {
        for cp in low..=high {
            if seen.insert(cp) {
                order.push(cp);
            }
        }
    }
    let mut runs: Vec<(u32, u32, u32)> = Vec::new();
    for (position, &cp) in order.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.1 + 1 == cp && run.2 + (run.1 - run.0) + 1 == position as u32 => {
                run.1 = cp
            }
            _ => runs.push((cp, cp, position as u32)),
        }
    }
    runs.sort();
    runs
}

/// The primary of a unified ideograph: from lead byte 82 on, 256 apart, in the order of `runs`.
pub fn han_primary(runs: &[(u32, u32, u32)], cp: u32) -> Option<u32> {
    let at = runs.partition_point(|run| run.0 <= cp);
    let (low, high, position) = *runs.get(at.checked_sub(1)?)?;
    (cp <= high).then(|| 0x8200_0000 + (position + (cp - low) + 1) * 0x100)
}

fn parse_ces(text: &str, han: &[(u32, u32, u32)]) -> Result<Vec<Ce>, String> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while let Some(start) = rest.find('[') {
        let end = rest[start..]
            .find(']')
            .ok_or("unterminated collation element")?
            + start;
        let inner = &rest[start + 1..end];
        let parts: Vec<&str> = inner.split(',').collect();
        if parts[0].starts_with("U+") {
            let cp = u32::from_str_radix(&parts[0][2..], 16).map_err(|_| "bad U+ element")?;
            let primary = han_primary(han, cp).ok_or("U+ element is not a unified ideograph")?;
            let (secondary, tertiary) = match parts.len() {
                1 => (0x0500, 0x0500),
                2 => (0x0500, (bytes_value(parts[1], 2, "tertiary")? >> 16) as u16),
                _ => (
                    (bytes_value(parts[1], 2, "secondary")? >> 16) as u16,
                    (bytes_value(parts[2], 2, "tertiary")? >> 16) as u16,
                ),
            };
            out.push((primary, secondary, tertiary));
            rest = &rest[end + 1..];
            continue;
        }
        if parts.len() != 3 {
            return Err(format!("bad collation element [{inner}]"));
        }
        let primary = bytes_value(parts[0], 4, "primary")?;
        let secondary = (bytes_value(parts[1], 2, "secondary")? >> 16) as u16;
        let tertiary = (bytes_value(parts[2], 2, "tertiary")? >> 16) as u16;
        out.push((primary, secondary, tertiary));
        rest = &rest[end + 1..];
    }
    Ok(out)
}

fn code_points(text: &str) -> Result<Vec<u32>, String> {
    text.split_whitespace()
        .map(|part| u32::from_str_radix(part, 16).map_err(|_| format!("bad code point {part}")))
        .collect()
}

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let fractional = read(root, "cldr/common/uca/FractionalUCA.txt")?;
    let mut pool: Vec<Ce> = Vec::new();
    let mut seen: BTreeMap<Vec<Ce>, u32> = BTreeMap::new();
    let mut intern = |ces: Vec<Ce>| -> Result<(u32, usize), String> {
        let count = ces.len();
        if count > 255 {
            return Err("an entry has more than 255 collation elements".into());
        }
        if let Some(&at) = seen.get(&ces) {
            return Ok((at, count));
        }
        let at = pool.len() as u32;
        pool.extend(&ces);
        seen.insert(ces, at);
        Ok((at, count))
    };
    let mut single = super::trie::Table::new(0);
    let mut contractions: Vec<(Vec<u32>, Vec<u32>, u32, usize)> = Vec::new();
    let mut groups: Vec<(u32, String)> = Vec::new();
    let mut anchors: Vec<(String, Ce)> = Vec::new();
    let mut han: Vec<(u32, u32)> = Vec::new();
    let mut variable_top = 0u32;
    let mut han_order: Vec<(u32, u32, u32)> = Vec::new();
    for line in fractional.lines() {
        if let Some(rest) = line.strip_prefix("[Unified_Ideograph ") {
            let list = rest.split(']').next().unwrap_or("");
            for range in list.split_whitespace() {
                let (low, high) = match range.split_once("..") {
                    Some((low, high)) => (low, high),
                    None => (range, range),
                };
                han.push((
                    u32::from_str_radix(low, 16).map_err(|_| "bad range")?,
                    u32::from_str_radix(high, 16).map_err(|_| "bad range")?,
                ));
            }
            han_order = han_runs(&fractional, &han);
            continue;
        }
        if let Some(rest) = line.strip_prefix("[variable top = ") {
            variable_top = bytes_value(rest.split(']').next().unwrap_or(""), 4, "variable top")?;
            continue;
        }
        for kind in ["first", "last"] {
            let prefix = format!("[{kind} ");
            if let Some(rest) = line.strip_prefix(prefix.as_str()) {
                if let Some(at) = rest.find(" [") {
                    let name = format!("{kind} {}", &rest[..at]);
                    let ce_text = rest[at + 1..].split(']').next().unwrap_or("");
                    let ce_text = format!("{}]", ce_text.replace('X', ""));
                    let ces =
                        parse_ces(&ce_text, &han_order).map_err(|e| format!("{name}: {e}"))?;
                    if let Some(ce) = ces.first() {
                        anchors.push((name, *ce));
                    }
                }
            }
        }
        if line.starts_with('[') || line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((keys, rest)) = line.split_once(';') else {
            continue;
        };
        let ces_text = rest.split('#').next().unwrap_or("");
        let key_text = keys.trim();
        // Special group start markers: FDD1 (script or group first primary), FDD0.
        if let Some(marker) = key_text.strip_prefix("FDD1 ") {
            let cp = u32::from_str_radix(marker.trim(), 16).map_err(|_| "bad group marker")?;
            let ces = parse_ces(ces_text, &han_order)?;
            groups.push((ces[0].0, format!("{cp:X}")));
            continue;
        }
        if key_text.starts_with("FDD0 ") {
            continue;
        }
        let ces = parse_ces(ces_text, &han_order)?;
        let (prefix, main) = match key_text.split_once('|') {
            Some((prefix, main)) => (code_points(prefix)?, code_points(main)?),
            None => (Vec::new(), code_points(key_text)?),
        };
        if main.is_empty() {
            continue;
        }
        let (at, count) = intern(ces)?;
        if prefix.is_empty() && main.len() == 1 {
            if at >= 1 << 24 {
                return Err("the collation element pool outgrew 24 bits".into());
            }
            single.values[main[0] as usize] = u64::from(at) | ((count as u64) << 24) | (1 << 32);
        } else {
            contractions.push((prefix, main, at, count));
        }
    }
    if variable_top == 0 || groups.is_empty() || han.is_empty() {
        return Err("FractionalUCA.txt lacks a header the collation generator needs".into());
    }
    // Pool: u32 primary, u16 secondary, u16 tertiary, little endian.
    let mut pool_bytes = Vec::with_capacity(pool.len() * 8);
    for (primary, secondary, tertiary) in &pool {
        pool_bytes.extend(primary.to_le_bytes());
        pool_bytes.extend(secondary.to_le_bytes());
        pool_bytes.extend(tertiary.to_le_bytes());
    }
    emit_blob(output, tables, "COLL_CES", pool_bytes);
    emit_blob(output, tables, "COLL_SINGLE", single.to_bytes(8));
    contractions.sort_by(|a, b| {
        (a.1[0], std::cmp::Reverse(a.1.len()), &a.0).cmp(&(
            b.1[0],
            std::cmp::Reverse(b.1.len()),
            &b.0,
        ))
    });
    tables.line(&format!(
        "pub static COLL_CONTRACTIONS: [(&[u32], &[u32], u32, u8); {}] = [",
        contractions.len()
    ));
    for (prefix, main, at, count) in &contractions {
        tables.line(&format!("    (&{prefix:?}, &{main:?}, {at}, {count}),"));
    }
    tables.line("];");
    groups.sort();
    tables.line(&format!(
        "pub static COLL_GROUP_STARTS: [(u32, u32); {}] = [",
        groups.len()
    ));
    for (start, marker) in &groups {
        tables.line(&format!(
            "    ({start:#x}, {:#x}),",
            u32::from_str_radix(marker, 16).unwrap()
        ));
    }
    tables.line("];");
    tables.line(&format!(
        "pub const COLL_VARIABLE_TOP: u32 = {variable_top:#x};"
    ));
    tables.line(&format!(
        "pub static COLL_HAN_RUNS: [(u32, u32, u32); {}] = [",
        han_order.len()
    ));
    for (low, high, position) in &han_order {
        tables.line(&format!("    ({low:#x}, {high:#x}, {position}),"));
    }
    tables.line("];");
    tables.line(&format!(
        "pub static COLL_ANCHORS: [(&str, u32, u16, u16); {}] = [",
        anchors.len()
    ));
    for (name, (p, s, t)) in &anchors {
        tables.line(&format!("    ({name:?}, {p:#x}, {s:#x}, {t:#x}),"));
    }
    tables.line("];");
    tailorings(root, output, tables)
}

/// The Default Unicode Collation Element Table (`allkeys.txt`) in the same table layout as the CLDR root:
/// primaries are written as 0x03000000 + the 16-bit weight, so one engine reads both.
pub fn ducet(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let text = read(root, "allkeys.txt")?;
    let mut pool: Vec<Ce> = Vec::new();
    let mut seen: BTreeMap<Vec<Ce>, u32> = BTreeMap::new();
    let mut single = super::trie::Table::new(0);
    let mut contractions: Vec<(Vec<u32>, Vec<u32>, u32, usize)> = Vec::new();
    let mut implicit: Vec<(u32, u32, u32)> = Vec::new();
    let mut variable_max = 0u32;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("@implicitweights ") {
            let body = rest.split('#').next().unwrap_or("");
            let (range, base) = body.split_once(';').ok_or("bad @implicitweights")?;
            let (low, high) = range.trim().split_once("..").ok_or("bad implicit range")?;
            implicit.push((
                u32::from_str_radix(low, 16).map_err(|_| "bad implicit range")?,
                u32::from_str_radix(high, 16).map_err(|_| "bad implicit range")?,
                u32::from_str_radix(base.trim(), 16).map_err(|_| "bad implicit base")?,
            ));
            continue;
        }
        if line.starts_with('@') || line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((keys, rest)) = line.split_once(';') else {
            continue;
        };
        let mut ces: Vec<Ce> = Vec::new();
        let mut body = rest.split('#').next().unwrap_or("").trim();
        while let Some(start) = body.find('[') {
            let end = body[start..].find(']').ok_or("unterminated element")? + start;
            let inner = &body[start + 1..end];
            let variable = inner.starts_with('*');
            let weights: Vec<&str> = inner[1..].split('.').collect();
            if weights.len() < 3 {
                return Err(format!("bad allkeys element [{inner}]"));
            }
            let weight = |text: &str| u32::from_str_radix(text, 16).map_err(|_| "bad weight");
            let primary = weight(weights[0])?;
            if variable && primary > variable_max {
                variable_max = primary;
            }
            ces.push((
                if primary == 0 {
                    0
                } else {
                    0x0300_0000 + primary
                },
                weight(weights[1])? as u16,
                weight(weights[2])? as u16,
            ));
            body = &body[end + 1..];
        }
        let cps = code_points(keys)?;
        if cps.is_empty() {
            continue;
        }
        let count = ces.len();
        let at = match seen.get(&ces) {
            Some(&at) => at,
            None => {
                let at = pool.len() as u32;
                pool.extend(&ces);
                seen.insert(ces, at);
                at
            }
        };
        if cps.len() == 1 {
            single.values[cps[0] as usize] = u64::from(at) | ((count as u64) << 24) | (1 << 32);
        } else {
            contractions.push((Vec::new(), cps, at, count));
        }
    }
    let mut pool_bytes = Vec::with_capacity(pool.len() * 8);
    for (primary, secondary, tertiary) in &pool {
        pool_bytes.extend(primary.to_le_bytes());
        pool_bytes.extend(secondary.to_le_bytes());
        pool_bytes.extend(tertiary.to_le_bytes());
    }
    emit_blob(output, tables, "DUCET_CES", pool_bytes);
    emit_blob(output, tables, "DUCET_SINGLE", single.to_bytes(8));
    contractions.sort_by(|a, b| {
        (a.1[0], std::cmp::Reverse(a.1.len())).cmp(&(b.1[0], std::cmp::Reverse(b.1.len())))
    });
    tables.line(&format!(
        "pub static DUCET_CONTRACTIONS: [(&[u32], &[u32], u32, u8); {}] = [",
        contractions.len()
    ));
    for (prefix, main, at, count) in &contractions {
        tables.line(&format!("    (&{prefix:?}, &{main:?}, {at}, {count}),"));
    }
    tables.line("];");
    tables.line(&format!(
        "pub static DUCET_IMPLICIT: [(u32, u32, u32); {}] = [",
        implicit.len()
    ));
    for (low, high, base) in &implicit {
        tables.line(&format!("    ({low:#x}, {high:#x}, {base:#x}),"));
    }
    tables.line("];");
    tables.line(&format!(
        "pub const DUCET_VARIABLE_TOP: u32 = {:#x};",
        0x0300_0000 + variable_max + 1
    ));
    Ok(())
}

fn strip_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let key = format!("{name}={quote}");
        if let Some(at) = tag.find(&key) {
            let after = &tag[at + key.len()..];
            return after.split(quote).next().map(str::to_owned);
        }
    }
    None
}

fn tailorings(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let directory = super::inputs_dir(root).join("cldr/common/collation");
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .map_err(|e| format!("{}: {e}", directory.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "xml"))
        .collect();
    files.sort_by_key(|entry| entry.file_name());
    let mut text = String::new();
    let mut index: Vec<(String, String, usize, usize)> = Vec::new();
    let mut defaults: Vec<(String, String)> = Vec::new();
    for entry in files {
        let name = entry.file_name().to_string_lossy().into_owned();
        let locale = name.trim_end_matches(".xml").replace('_', "-");
        let xml = strip_comments(
            &std::fs::read_to_string(entry.path()).map_err(|e| format!("{name}: {e}"))?,
        );
        if let Some(at) = xml.find("<defaultCollation>") {
            let after = &xml[at + "<defaultCollation>".len()..];
            if let Some(value) = after.split('<').next() {
                defaults.push((locale.clone(), value.trim().to_owned()));
            }
        }
        let mut rest = xml.as_str();
        while let Some(at) = rest.find("<collation") {
            let after = &rest[at + "<collation".len()..];
            if !after.starts_with(|c: char| c.is_whitespace()) {
                rest = after;
                continue;
            }
            let tag_end = after.find('>').ok_or("unterminated collation tag")?;
            let tag = &after[..tag_end];
            let body_end = after.find("</collation").ok_or("unterminated collation")?;
            let body = &after[tag_end + 1..body_end];
            rest = &after[body_end + 2..];
            if attribute(tag, "alt").is_some() {
                continue;
            }
            let kind = attribute(tag, "type").unwrap_or_else(|| "standard".to_owned());
            let Some(cr_start) = body.find("<cr>") else {
                continue;
            };
            let cr = &body[cr_start + 4..];
            let cr = cr.split("</cr>").next().unwrap_or("");
            let cr = cr.trim();
            let cr = cr.strip_prefix("<![CDATA[").unwrap_or(cr);
            let cr = cr.strip_suffix("]]>").unwrap_or(cr);
            let start = text.len();
            text.push_str(&cr.trim().replace("\r\n", "\n"));
            index.push((locale.clone(), kind, start, text.len() - start));
        }
    }
    index.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    emit_blob(output, tables, "COLL_RULES", text.into_bytes());
    tables.line(&format!(
        "pub static COLL_RULES_INDEX: [(&str, &str, u32, u32); {}] = [",
        index.len()
    ));
    for (locale, kind, start, length) in &index {
        tables.line(&format!("    ({locale:?}, {kind:?}, {start}, {length}),"));
    }
    tables.line("];");
    tables.line(&format!(
        "pub static COLL_DEFAULT_TYPES: [(&str, &str); {}] = [",
        defaults.len()
    ));
    for (locale, kind) in &defaults {
        tables.line(&format!("    ({locale:?}, {kind:?}),"));
    }
    tables.line("];");
    Ok(())
}
