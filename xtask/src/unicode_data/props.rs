//! Character properties: general category, script and script extensions, bidi class, combining class,
//! east asian width, age, block, numeric values, one-step decomposition mappings and every binary property
//! of PropList, DerivedCoreProperties, emoji-data and DerivedNormalizationProps.

use super::trie::Table;
use super::{fields, parse_range, range_values, read, Aliases, Output, RustOut};
use std::collections::BTreeMap;
use std::path::Path;

pub struct Props {
    pub gc: Table,
    pub gc_aliases: Aliases,
    pub eaw: Table,
    pub eaw_aliases: Aliases,
    pub binary: BTreeMap<String, Vec<(u32, u32)>>,
}

pub fn const_name(prefix: &str, short: &str) -> String {
    format!("{prefix}_{}", short.to_uppercase().replace('-', "_"))
}

pub fn emit_names(tables: &mut RustOut, name: &str, aliases: &Aliases) {
    tables.line(&format!(
        "pub static {name}: [(&str, &str); {}] = [",
        aliases.order.len()
    ));
    for (short, long) in &aliases.order {
        tables.line(&format!("    ({short:?}, {long:?}),"));
    }
    tables.line("];");
}

pub fn emit_consts(tables: &mut RustOut, prefix: &str, aliases: &Aliases) {
    for (index, (short, _)) in aliases.order.iter().enumerate() {
        tables.line(&format!(
            "pub const {}: u8 = {index};",
            const_name(prefix, short)
        ));
    }
}

/// Tables that normalization reads for every character stay as they are (no first-use decoding on the hot
/// path); everything else is compressed.
const RAW_TABLES: [&str; 3] = ["NORM", "NORM_POOL", "COMPOSE"];

/// Writes a table as a zstd frame (Guion's own encoder, level 19) and the static that decodes it on first use.
pub fn emit_blob(output: &mut Output, tables: &mut RustOut, name: &str, bytes: Vec<u8>) {
    if RAW_TABLES.contains(&name) {
        let file = format!("{}.bin", name.to_lowercase());
        tables.line(&format!(
            "pub static {name}: &[u8] = include_bytes!({file:?});"
        ));
        output.add_bytes(&file, bytes);
        return;
    }
    let file = format!("{}.zst", name.to_lowercase());
    tables.line(&format!(
        "pub static {name}: Blob = Blob::new(include_bytes!({file:?}));"
    ));
    output.add_bytes(&file, guion_vm_core::zstd::compress(&bytes, 19));
}

fn ranges_into(
    table: &mut Table,
    ranges: &[(u32, u32, String)],
    map: impl Fn(&str) -> Result<u64, String>,
) -> Result<(), String> {
    for (low, high, value) in ranges {
        table.set_range(*low, *high, map(value)?);
    }
    Ok(())
}

pub fn generate(root: &Path, output: &mut Output, tables: &mut RustOut) -> Result<Props, String> {
    let unicode_data = read(root, "ucd/UnicodeData.txt")?;

    // ---- general category -------------------------------------------------------------------
    let gc_aliases = Aliases::load(root, "gc")?;
    let cn = gc_aliases.index("Cn")? as u64;
    let mut gc = Table::new(cn);
    let mut ccc = Table::new(0);
    let mut mirrored = Vec::new();
    let mut raw_decomp: Vec<(u32, String)> = Vec::new();
    let mut numeric_fields: BTreeMap<u32, (String, String, String)> = BTreeMap::new();
    let mut first: Option<u32> = None;
    for line in unicode_data.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 15 {
            continue;
        }
        let cp = u32::from_str_radix(parts[0], 16).map_err(|_| "bad UnicodeData code point")?;
        let gc_value = gc_aliases.index(parts[2])? as u64;
        let combining: u64 = parts[3].parse().map_err(|_| "bad combining class")?;
        let name = parts[1];
        if name.ends_with(", First>") {
            first = Some(cp);
            continue;
        }
        let (low, high) = if name.ends_with(", Last>") {
            (first.take().ok_or("range end without start")?, cp)
        } else {
            (cp, cp)
        };
        gc.set_range(low, high, gc_value);
        ccc.set_range(low, high, combining);
        if parts[9] == "Y" {
            mirrored.push((low, high));
        }
        if !parts[5].is_empty() {
            raw_decomp.push((cp, parts[5].to_owned()));
        }
        if !parts[6].is_empty() || !parts[7].is_empty() || !parts[8].is_empty() {
            numeric_fields.insert(
                cp,
                (
                    parts[6].to_owned(),
                    parts[7].to_owned(),
                    parts[8].to_owned(),
                ),
            );
        }
    }
    emit_names(tables, "GC_NAMES", &gc_aliases);
    emit_consts(tables, "GC", &gc_aliases);
    emit_blob(output, tables, "GC", gc.to_bytes(1));
    emit_blob(output, tables, "CCC", ccc.to_bytes(1));

    // ---- script and script extensions ----------------------------------------------------------
    let sc_aliases = Aliases::load(root, "sc")?;
    let zzzz = sc_aliases.index("Zzzz")? as u64;
    let mut script = Table::new(zzzz);
    let scripts_text = read(root, "ucd/Scripts.txt")?;
    ranges_into(&mut script, &range_values(&scripts_text, 1)?, |name| {
        Ok(sc_aliases.index(name)? as u64)
    })?;
    emit_names(tables, "SCRIPT_NAMES", &sc_aliases);
    emit_blob(output, tables, "SCRIPT", script.to_bytes(1));
    let mut scx = Table::new(0);
    let mut lists: Vec<Vec<u8>> = vec![Vec::new()];
    let scx_text = read(root, "ucd/ScriptExtensions.txt")?;
    for line in scx_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        let mut list = Vec::new();
        for name in parts[1].split_whitespace() {
            list.push(sc_aliases.index(name)? as u8);
        }
        let index = match lists.iter().position(|candidate| *candidate == list) {
            Some(index) => index,
            None => {
                lists.push(list);
                lists.len() - 1
            }
        };
        scx.set_range(low, high, index as u64);
    }
    tables.line(&format!(
        "pub static SCX_LISTS: [&[u8]; {}] = [",
        lists.len()
    ));
    for list in &lists {
        tables.line(&format!("    &{list:?},"));
    }
    tables.line("];");
    emit_blob(output, tables, "SCX", scx.to_bytes(1));

    // ---- bidi class, east asian width ------------------------------------------------------------
    let bc_aliases = Aliases::load(root, "bc")?;
    let mut bidi = Table::new(bc_aliases.index("L")? as u64);
    let bidi_text = read(root, "ucd/extracted/DerivedBidiClass.txt")?;
    ranges_into(&mut bidi, &range_values(&bidi_text, 1)?, |name| {
        Ok(bc_aliases.index(name)? as u64)
    })?;
    emit_names(tables, "BIDI_NAMES", &bc_aliases);
    emit_consts(tables, "BC", &bc_aliases);
    emit_blob(output, tables, "BIDI", bidi.to_bytes(1));

    // ---- paired brackets and mirroring (UAX #9) --------------------------------------------------
    let hex = |part: &str| {
        u32::from_str_radix(part.trim(), 16).map_err(|_| format!("bad code point `{part}`"))
    };
    let mut pairs: Vec<(u32, u32, bool)> = Vec::new();
    for line in read(root, "ucd/BidiBrackets.txt")?.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 3 {
            continue;
        }
        pairs.push((hex(parts[0])?, hex(parts[1])?, parts[2] == "o"));
    }
    pairs.sort_unstable();
    tables.line(&format!(
        "pub static BIDI_BRACKETS: [(u32, u32, bool); {}] = [",
        pairs.len()
    ));
    for (code, pair, open) in &pairs {
        tables.line(&format!("    ({code:#x}, {pair:#x}, {open}),"));
    }
    tables.line("];");
    let mut mirrors: Vec<(u32, u32)> = Vec::new();
    for line in read(root, "ucd/BidiMirroring.txt")?.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        mirrors.push((hex(parts[0])?, hex(parts[1])?));
    }
    mirrors.sort_unstable();
    tables.line(&format!(
        "pub static BIDI_MIRRORING: [(u32, u32); {}] = [",
        mirrors.len()
    ));
    for (code, mirror) in &mirrors {
        tables.line(&format!("    ({code:#x}, {mirror:#x}),"));
    }
    tables.line("];");
    let ea_aliases = Aliases::load(root, "ea")?;
    let mut eaw = Table::new(ea_aliases.index("N")? as u64);
    let eaw_text = read(root, "ucd/EastAsianWidth.txt")?;
    ranges_into(&mut eaw, &range_values(&eaw_text, 1)?, |name| {
        Ok(ea_aliases.index(name)? as u64)
    })?;
    emit_names(tables, "EAW_NAMES", &ea_aliases);
    emit_consts(tables, "EA", &ea_aliases);
    emit_blob(output, tables, "EAW", eaw.to_bytes(1));

    // ---- age and block ---------------------------------------------------------------------------
    let age_text = read(root, "ucd/DerivedAge.txt")?;
    let mut ages: Vec<String> = vec!["NA".to_owned()];
    let mut age = Table::new(0);
    for line in age_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        let index = match ages.iter().position(|candidate| candidate == parts[1]) {
            Some(index) => index,
            None => {
                ages.push(parts[1].to_owned());
                ages.len() - 1
            }
        };
        age.set_range(low, high, index as u64);
    }
    tables.line(&format!(
        "pub static AGE_NAMES: [&str; {}] = {ages:?};",
        ages.len()
    ));
    emit_blob(output, tables, "AGE", age.to_bytes(1));
    let blocks_text = read(root, "ucd/Blocks.txt")?;
    let mut blocks: Vec<(u32, u32, String)> = Vec::new();
    for line in blocks_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        blocks.push((low, high, parts[1].to_owned()));
    }
    let mut block = Table::new(0);
    tables.line(&format!(
        "pub static BLOCKS: [(u32, u32, &str); {}] = [",
        blocks.len() + 1
    ));
    tables.line("    (0, 0, \"No_Block\"),");
    for (index, (low, high, name)) in blocks.iter().enumerate() {
        block.set_range(*low, *high, index as u64 + 1);
        tables.line(&format!("    ({low:#x}, {high:#x}, {name:?}),"));
    }
    tables.line("];");
    emit_blob(output, tables, "BLOCK", block.to_bytes(1));

    // ---- numeric values -------------------------------------------------------------------------
    let mut numerics: Vec<(u8, i64, u32)> = vec![(0, 0, 1)];
    let mut numeric = Table::new(0);
    let values_text = read(root, "ucd/extracted/DerivedNumericValues.txt")?;
    let mut values: BTreeMap<u32, (i64, u32)> = BTreeMap::new();
    for line in values_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 4 {
            continue;
        }
        let (low, high) = parse_range(parts[0])?;
        let (num, den) = match parts[3].split_once('/') {
            Some((n, d)) => (
                n.parse::<i64>().map_err(|_| "bad numerator")?,
                d.parse::<u32>().map_err(|_| "bad denominator")?,
            ),
            None => (parts[3].parse::<i64>().map_err(|_| "bad numeric value")?, 1),
        };
        for cp in low..=high {
            values.insert(cp, (num, den));
        }
    }
    let types_text = read(root, "ucd/extracted/DerivedNumericType.txt")?;
    let mut types: BTreeMap<u32, u8> = BTreeMap::new();
    for line in types_text.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() < 2 {
            continue;
        }
        let kind = match parts[1] {
            "Decimal" => 1,
            "Digit" => 2,
            "Numeric" => 3,
            _ => continue,
        };
        let (low, high) = parse_range(parts[0])?;
        for cp in low..=high {
            types.insert(cp, kind);
        }
    }
    for (cp, kind) in &types {
        let (num, den) = values
            .get(cp)
            .copied()
            .ok_or_else(|| format!("U+{cp:04X} has a numeric type and no value"))?;
        let entry = (*kind, num, den);
        let index = match numerics.iter().position(|candidate| *candidate == entry) {
            Some(index) => index,
            None => {
                numerics.push(entry);
                numerics.len() - 1
            }
        };
        numeric.values[*cp as usize] = index as u64;
    }
    // The digit value of UnicodeData field 7 can differ from the numeric value only never; keep the type.
    let _ = numeric_fields;
    tables.line(&format!(
        "pub static NUMERICS: [(u8, i64, u32); {}] = [",
        numerics.len()
    ));
    for (kind, num, den) in &numerics {
        tables.line(&format!("    ({kind}, {num}, {den}),"));
    }
    tables.line("];");
    emit_blob(output, tables, "NUMERIC", numeric.to_bytes(1));

    // ---- one-step decomposition mappings (the `decomposition` text of Python's unicodedata) ---------
    let mut tags: Vec<String> = vec![String::new()];
    let mut raw = Table::new(0);
    let mut pool: Vec<u32> = vec![0];
    for (cp, text) in &raw_decomp {
        let (tag, rest) = match text.strip_prefix('<') {
            Some(after) => {
                let (tag, rest) = after.split_once('>').ok_or("bad decomposition tag")?;
                (tag.to_owned(), rest.trim())
            }
            None => (String::new(), text.as_str()),
        };
        let tag_index = match tags.iter().position(|candidate| *candidate == tag) {
            Some(index) => index,
            None => {
                tags.push(tag);
                tags.len() - 1
            }
        };
        let chars: Vec<u32> = rest
            .split_whitespace()
            .map(|part| u32::from_str_radix(part, 16).map_err(|_| "bad decomposition"))
            .collect::<Result<_, _>>()?;
        raw.values[*cp as usize] = pool.len() as u64;
        pool.push(((tag_index as u32) << 8) | chars.len() as u32);
        pool.extend(chars);
    }
    // Hangul syllables decompose algorithmically; Python reports their decomposition from the data, so
    // the pool carries no entry for them and callers use the algorithm.
    tables.line(&format!(
        "pub static DECOMPOSITION_TAGS: [&str; {}] = {tags:?};",
        tags.len()
    ));
    emit_blob(output, tables, "DECOMP_RAW", raw.to_bytes(2));
    emit_blob(
        output,
        tables,
        "DECOMP_RAW_POOL",
        pool.iter().flat_map(|value| value.to_le_bytes()).collect(),
    );

    // ---- binary properties ---------------------------------------------------------------------------
    let mut binary: BTreeMap<String, Vec<(u32, u32)>> = BTreeMap::new();
    for file in [
        "ucd/PropList.txt",
        "ucd/DerivedCoreProperties.txt",
        "ucd/emoji/emoji-data.txt",
        "ucd/DerivedNormalizationProps.txt",
        "ucd/extracted/DerivedBinaryProperties.txt",
    ] {
        let text = read(root, file)?;
        for line in text.lines() {
            let Some(parts) = fields(line) else { continue };
            if parts.len() != 2 {
                continue;
            }
            let (low, high) = parse_range(parts[0])?;
            binary
                .entry(parts[1].to_owned())
                .or_default()
                .push((low, high));
        }
    }
    binary.insert("ASCII".to_owned(), vec![(0, 0x7f)]);
    binary.insert("Any".to_owned(), vec![(0, 0x10ffff)]);
    let unassigned = gc_aliases.index("Cn")? as u64;
    let mut assigned = Vec::new();
    let mut start: Option<u32> = None;
    for cp in 0..=0x10ffffu32 {
        let is_assigned = gc.get(cp) != unassigned;
        match (is_assigned, start) {
            (true, None) => start = Some(cp),
            (false, Some(low)) => {
                assigned.push((low, cp - 1));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(low) = start {
        assigned.push((low, 0x10ffff));
    }
    binary.insert("Assigned".to_owned(), assigned);
    if !mirrored.is_empty() {
        binary.entry("Bidi_Mirrored".to_owned()).or_insert(mirrored);
    }
    // The Other_* contributory properties are not part of the public property list; they get a table
    // of their own that regex classes (`\p{Other_Math}` and the like) read.
    let other: Vec<(String, Vec<(u32, u32)>)> = binary
        .iter()
        .filter(|(name, _)| name.starts_with("Other_"))
        .map(|(name, ranges)| (name.clone(), ranges.clone()))
        .collect();
    binary.retain(|name, _| !name.starts_with("Other_"));
    let mut other_table = Table::new(0);
    for (index, (_, ranges)) in other.iter().enumerate() {
        for (low, high) in ranges {
            for cp in *low..=*high {
                other_table.values[cp as usize] |= 1u64 << index;
            }
        }
    }
    emit_blob(output, tables, "OTHER", other_table.to_bytes(8));
    let other_names: Vec<&str> = other.iter().map(|(name, _)| name.as_str()).collect();
    tables.line(&format!(
        "pub static OTHER_NAMES: [&str; {}] = {other_names:?};",
        other_names.len()
    ));
    let names: Vec<String> = binary.keys().cloned().collect();
    if names.len() > 128 {
        return Err(format!(
            "{} binary properties do not fit two 64-bit tables",
            names.len()
        ));
    }
    let mut halves = [Table::new(0), Table::new(0)];
    for (index, name) in names.iter().enumerate() {
        for (low, high) in &binary[name] {
            for cp in *low..=*high {
                halves[index / 64].values[cp as usize] |= 1u64 << (index % 64);
            }
        }
    }
    emit_blob(output, tables, "BINARY0", halves[0].to_bytes(8));
    emit_blob(output, tables, "BINARY1", halves[1].to_bytes(8));
    // Names with their aliases: (loosely matched alias, index).
    let aliases_text = read(root, "ucd/PropertyAliases.txt")?;
    let mut alias_pairs: Vec<(String, usize)> = Vec::new();
    for line in aliases_text.lines() {
        let Some(parts) = fields(line) else { continue };
        let Some(index) = parts
            .iter()
            .skip(1)
            .find_map(|part| names.iter().position(|name| name == part))
        else {
            continue;
        };
        for part in &parts {
            alias_pairs.push((super::loose(part), index));
        }
    }
    for (index, name) in names.iter().enumerate() {
        alias_pairs.push((super::loose(name), index));
    }
    alias_pairs.sort();
    alias_pairs.dedup();
    tables.line(&format!(
        "pub static BINARY_NAMES: [&str; {}] = {names:?};",
        names.len()
    ));
    tables.line(&format!(
        "pub static BINARY_ALIASES: [(&str, u8); {}] = [",
        alias_pairs.len()
    ));
    for (alias, index) in &alias_pairs {
        tables.line(&format!("    ({alias:?}, {index}),"));
    }
    tables.line("];");
    for (index, name) in names.iter().enumerate() {
        tables.line(&format!(
            "pub const BIN_{}: u8 = {index};",
            name.to_uppercase()
        ));
    }

    Ok(Props {
        gc,
        gc_aliases,
        eaw,
        eaw_aliases: ea_aliases,
        binary,
    })
}
