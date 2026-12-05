//! Normalization data: combining classes, full decompositions, composition pairs and quick checks.

use super::props::emit_blob;
use super::trie::Table;
use super::{fields, parse_range, read, Output, RustOut};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const HANGUL_S_BASE: u32 = 0xAC00;
const HANGUL_S_END: u32 = 0xAC00 + 11172;

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let unicode_data = read(root, "ucd/UnicodeData.txt")?;
    let mut ccc: BTreeMap<u32, u8> = BTreeMap::new();
    let mut canonical: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut compat: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut first: Option<u32> = None;
    for line in unicode_data.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 15 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad code point")?;
        if parts[1].ends_with(", First>") {
            first = Some(cp);
            continue;
        }
        let (low, high) = if parts[1].ends_with(", Last>") {
            (first.take().ok_or("range end without start")?, cp)
        } else {
            (cp, cp)
        };
        let class: u8 = parts[3].parse().map_err(|_| "bad combining class")?;
        if class != 0 {
            for value in low..=high {
                ccc.insert(value, class);
            }
        }
        if parts[5].is_empty() {
            continue;
        }
        let (is_compat, rest) = match parts[5].strip_prefix('<') {
            Some(after) => (true, after.split_once('>').ok_or("bad tag")?.1.trim()),
            None => (false, parts[5]),
        };
        let chars: Vec<u32> = rest
            .split_whitespace()
            .map(|part| u32::from_str_radix(part, 16).map_err(|_| "bad decomposition"))
            .collect::<Result<_, _>>()?;
        if is_compat {
            compat.insert(cp, chars);
        } else {
            canonical.insert(cp, chars);
        }
    }

    // Composition exclusions and quick checks.
    let props_text = read(root, "ucd/DerivedNormalizationProps.txt")?;
    let mut full_exclusion: BTreeSet<u32> = BTreeSet::new();
    let mut nfc_qc: BTreeMap<u32, u8> = BTreeMap::new();
    let mut nfkc_qc: BTreeMap<u32, u8> = BTreeMap::new();
    for line in props_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        match parts[1] {
            "Full_Composition_Exclusion" => {
                for cp in low..=high {
                    full_exclusion.insert(cp);
                }
            }
            "NFC_QC" | "NFKC_QC" if parts.len() >= 3 => {
                let value = match parts[2] {
                    "N" => 2,
                    "M" => 1,
                    _ => 0,
                };
                let map = if parts[1] == "NFC_QC" {
                    &mut nfc_qc
                } else {
                    &mut nfkc_qc
                };
                for cp in low..=high {
                    map.insert(cp, value);
                }
            }
            _ => {}
        }
    }

    // Full decompositions.
    fn expand(
        cp: u32,
        canonical: &BTreeMap<u32, Vec<u32>>,
        compat: Option<&BTreeMap<u32, Vec<u32>>>,
        out: &mut Vec<u32>,
    ) {
        if (HANGUL_S_BASE..HANGUL_S_END).contains(&cp) {
            out.push(cp);
            return;
        }
        let mapping = canonical
            .get(&cp)
            .or_else(|| compat.and_then(|map| map.get(&cp)));
        match mapping {
            Some(chars) => {
                for &next in chars {
                    expand(next, canonical, compat, out);
                }
            }
            None => out.push(cp),
        }
    }
    let mut norm = Table::new(0);
    let mut pool: Vec<u32> = vec![0];
    let mut pairs: Vec<(u32, u32, u32)> = Vec::new();
    let mut firsts: BTreeSet<u32> = BTreeSet::new();
    let mut seconds: BTreeSet<u32> = BTreeSet::new();
    for (&cp, chars) in &canonical {
        if chars.len() == 2 && !full_exclusion.contains(&cp) {
            pairs.push((chars[0], chars[1], cp));
            firsts.insert(chars[0]);
            seconds.insert(chars[1]);
        }
    }
    // Hangul pairs compose algorithmically; their first and second elements still count.
    for l in 0x1100..0x1113u32 {
        firsts.insert(l);
    }
    for v in 0x1161..0x1176u32 {
        seconds.insert(v);
        firsts.insert(v);
    }
    for t in 0x11A8..0x11C3u32 {
        seconds.insert(t);
    }
    for s in (HANGUL_S_BASE..HANGUL_S_END).step_by(28) {
        firsts.insert(s);
    }
    pairs.sort();
    let mut cps: BTreeSet<u32> = BTreeSet::new();
    cps.extend(ccc.keys());
    cps.extend(canonical.keys());
    cps.extend(compat.keys());
    cps.extend(nfc_qc.keys());
    cps.extend(nfkc_qc.keys());
    cps.extend(firsts.iter());
    cps.extend(seconds.iter());
    for cp in cps {
        let mut value: u64 = *ccc.get(&cp).unwrap_or(&0) as u64;
        let is_hangul = (HANGUL_S_BASE..HANGUL_S_END).contains(&cp);
        let mut nfd = Vec::new();
        let mut nfkd = Vec::new();
        if !is_hangul {
            expand(cp, &canonical, None, &mut nfd);
            expand(cp, &canonical, Some(&compat), &mut nfkd);
        }
        let has_nfd = !is_hangul && nfd != [cp];
        let has_nfkd = !is_hangul && nfkd != [cp];
        if has_nfd {
            value |= 1 << 8;
        }
        if has_nfkd {
            value |= 1 << 9;
        }
        value |= (*nfc_qc.get(&cp).unwrap_or(&0) as u64) << 10;
        value |= (*nfkc_qc.get(&cp).unwrap_or(&0) as u64) << 12;
        if firsts.contains(&cp) {
            value |= 1 << 14;
        }
        if seconds.contains(&cp) {
            value |= 1 << 15;
        }
        if has_nfd || has_nfkd {
            let offset = pool.len();
            if offset > 0xFFFF {
                return Err("the normalization pool outgrew 16-bit offsets".into());
            }
            if has_nfd {
                pool.push(nfd.len() as u32);
                pool.extend(&nfd);
            } else {
                pool.push(0);
            }
            if has_nfkd && nfkd != nfd {
                pool.push(nfkd.len() as u32);
                pool.extend(&nfkd);
            } else {
                pool.push(0);
            }
            value |= (offset as u64) << 16;
        }
        norm.values[cp as usize] = value;
    }
    // Code points that decompose to nothing special still need their Hangul flags (handled in code).
    emit_blob(output, tables, "NORM", norm.to_bytes(4));
    emit_blob(
        output,
        tables,
        "NORM_POOL",
        pool.iter().flat_map(|value| value.to_le_bytes()).collect(),
    );
    emit_blob(
        output,
        tables,
        "COMPOSE",
        pairs
            .iter()
            .flat_map(|(a, b, c)| {
                let mut bytes = Vec::with_capacity(12);
                bytes.extend(a.to_le_bytes());
                bytes.extend(b.to_le_bytes());
                bytes.extend(c.to_le_bytes());
                bytes
            })
            .collect(),
    );
    Ok(())
}
