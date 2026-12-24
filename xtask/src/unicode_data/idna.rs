//! The UTS #46 IDNA mapping table and the Joining_Type property, which domain-to-ASCII needs.

use super::props::emit_blob;
use super::trie::Table;
use super::{fields, parse_range, read, Output, RustOut};
use std::collections::BTreeMap;
use std::path::Path;

const IGNORED: u64 = 1;
const DISALLOWED: u64 = 2;
const FIRST_MAPPING: u64 = 3;
const DEVIATION: u64 = 0x8000;

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<(), String> {
    let text = read(root, "IdnaMappingTable.txt")?;
    let mut status = Table::new(DISALLOWED);
    let mut mappings: Vec<String> = Vec::new();
    let mut seen: BTreeMap<String, u64> = BTreeMap::new();
    for line in text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            return Err(format!("bad IdnaMappingTable line `{line}`"));
        }
        let (low, high) = parse_range(parts[0])?;
        let mut mapping = |field: usize| -> Result<u64, String> {
            let mut mapped = String::new();
            for code in parts.get(field).copied().unwrap_or("").split_whitespace() {
                let code = u32::from_str_radix(code, 16).map_err(|error| error.to_string())?;
                mapped.push(char::from_u32(code).ok_or("mapping is not a scalar value")?);
            }
            Ok(*seen.entry(mapped.clone()).or_insert_with(|| {
                mappings.push(mapped);
                (mappings.len() - 1) as u64
            }))
        };
        let value = match parts[1] {
            "valid" => 0,
            "ignored" => IGNORED,
            "disallowed" => DISALLOWED,
            "mapped" => FIRST_MAPPING + mapping(2)?,
            "deviation" => DEVIATION | mapping(2)?,
            other => return Err(format!("unknown IDNA status `{other}`")),
        };
        status.set_range(low, high, value);
    }
    if mappings.len() as u64 + FIRST_MAPPING >= DEVIATION {
        return Err("too many IDNA mappings for a two-byte value".into());
    }

    // A count, then count + 1 offsets into the UTF-8 text that follows.
    let mut pool = Vec::new();
    pool.extend_from_slice(&(mappings.len() as u32).to_le_bytes());
    let mut offset = 0u32;
    pool.extend_from_slice(&offset.to_le_bytes());
    for mapping in &mappings {
        offset += mapping.len() as u32;
        pool.extend_from_slice(&offset.to_le_bytes());
    }
    for mapping in &mappings {
        pool.extend_from_slice(mapping.as_bytes());
    }

    let mut joining = Table::new(0);
    let text = read(root, "ucd/extracted/DerivedJoiningType.txt")?;
    for line in text.lines() {
        let Some(parts) = fields(line) else { continue };
        let (low, high) = parse_range(parts[0])?;
        let value = match parts.get(1).copied() {
            Some("C") => 1,
            Some("D") => 2,
            Some("R") => 3,
            Some("L") => 4,
            Some("T") => 5,
            Some("U") => 0,
            other => return Err(format!("unknown joining type {other:?}")),
        };
        joining.set_range(low, high, value);
    }

    emit_blob(output, tables, "IDNA", status.to_bytes(2));
    emit_blob(output, tables, "IDNA_POOL", pool);
    emit_blob(output, tables, "JOINING", joining.to_bytes(1));
    Ok(())
}
