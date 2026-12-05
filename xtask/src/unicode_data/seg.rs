//! Segmentation data: the grapheme, word, sentence and line break classes of a code point, packed into one
//! 32-bit value so a segmenter looks each character up once.
//!
//! Bits: 0..5 grapheme class, 5..10 word class, 10..15 sentence class, 15..21 line break class (after
//! LB1), 21..23 Indic conjunct break (0 none, 1 consonant, 2 extend, 3 linker), 23 Extended_Pictographic,
//! 24 East Asian Width is not F, W or H, 25 Extended_Pictographic and unassigned, 26 Pi, 27 Pf.

use super::props::{emit_blob, emit_consts, emit_names, Props};
use super::trie::Table;
use super::{fields, parse_range, range_values, read, Aliases, Output, RustOut};
use std::path::Path;

pub fn generate(
    root: &Path,
    output: &mut Output,
    tables: &mut RustOut,
    props: &Props,
) -> Result<(), String> {
    let gcb = Aliases::load(root, "GCB")?;
    let wb = Aliases::load(root, "WB")?;
    let sb = Aliases::load(root, "SB")?;
    let lb = Aliases::load(root, "lb")?;
    emit_names(tables, "GCB_NAMES", &gcb);
    emit_consts(tables, "GCB", &gcb);
    emit_names(tables, "WB_NAMES", &wb);
    emit_consts(tables, "WB", &wb);
    emit_names(tables, "SB_NAMES", &sb);
    emit_consts(tables, "SB", &sb);
    emit_names(tables, "LB_NAMES", &lb);
    emit_consts(tables, "LB", &lb);
    if gcb.order.len() > 32 || wb.order.len() > 32 || sb.order.len() > 32 || lb.order.len() > 64 {
        return Err("a break class list outgrew its bit field".into());
    }
    let mut packed = Table::new(0);
    // Grapheme, word, sentence: default is the "Other" class (XX).
    for (file, aliases, shift, other) in [
        ("ucd/auxiliary/GraphemeBreakProperty.txt", &gcb, 0u32, "XX"),
        ("ucd/auxiliary/WordBreakProperty.txt", &wb, 5, "XX"),
        ("ucd/auxiliary/SentenceBreakProperty.txt", &sb, 10, "XX"),
    ] {
        let text = read(root, file)?;
        let other_index = aliases.index(other)? as u64;
        for cp in 0..0x110000usize {
            packed.values[cp] |= other_index << shift;
        }
        for (low, high, value) in range_values(&text, 1)? {
            let index = aliases.index(&value)? as u64;
            for cp in low..=high {
                let slot = &mut packed.values[cp as usize];
                *slot = (*slot & !(0x1fu64 << shift)) | (index << shift);
            }
        }
    }
    // Line break classes, resolved as LB1 says.
    let lb_text = read(root, "ucd/LineBreak.txt")?;
    let mut lb_class = vec![lb.index("XX")? as u8; 0x110000];
    for (low, high, value) in range_values(&lb_text, 1)? {
        let index = lb.index(&value)? as u8;
        for cp in low..=high {
            lb_class[cp as usize] = index;
        }
    }
    let al = lb.index("AL")? as u8;
    let cm = lb.index("CM")? as u8;
    let ns = lb.index("NS")? as u8;
    let (ai, sg, xx, sa, cj) = (
        lb.index("AI")? as u8,
        lb.index("SG")? as u8,
        lb.index("XX")? as u8,
        lb.index("SA")? as u8,
        lb.index("CJ")? as u8,
    );
    let mn = props.gc_aliases.index("Mn")? as u64;
    let mc = props.gc_aliases.index("Mc")? as u64;
    let cn = props.gc_aliases.index("Cn")? as u64;
    let pi = props.gc_aliases.index("Pi")? as u64;
    let pf = props.gc_aliases.index("Pf")? as u64;
    let qu = lb.index("QU")? as u8;
    let ext_pict = props
        .binary
        .get("Extended_Pictographic")
        .ok_or("no Extended_Pictographic")?;
    let mut is_ext_pict = vec![false; 0x110000];
    for (low, high) in ext_pict {
        for cp in *low..=*high {
            is_ext_pict[cp as usize] = true;
        }
    }
    let narrow = |cp: u32| -> bool {
        let value = props.eaw.get(cp) as usize;
        let short = &props.eaw_aliases.order[value].0;
        !matches!(short.as_str(), "F" | "W" | "H")
    };
    for cp in 0..0x110000u32 {
        let gc = props.gc.get(cp);
        let mut class = lb_class[cp as usize];
        if class == ai || class == sg || class == xx {
            class = al;
        } else if class == sa {
            class = if gc == mn || gc == mc { cm } else { al };
        } else if class == cj {
            class = ns;
        }
        let slot = &mut packed.values[cp as usize];
        *slot |= (class as u64) << 15;
        if is_ext_pict[cp as usize] {
            *slot |= 1 << 23;
            if gc == cn {
                *slot |= 1 << 25;
            }
        }
        if narrow(cp) {
            *slot |= 1 << 24;
        }
        if class == qu && gc == pi {
            *slot |= 1 << 26;
        }
        if class == qu && gc == pf {
            *slot |= 1 << 27;
        }
    }
    // Indic conjunct break.
    let core = read(root, "ucd/DerivedCoreProperties.txt")?;
    for line in core.lines() {
        let Some(parts) = fields(line) else { continue };
        if parts.len() == 3 && parts[1] == "InCB" {
            let value = match parts[2] {
                "Consonant" => 1u64,
                "Extend" => 2,
                "Linker" => 3,
                _ => 0,
            };
            let (low, high) = parse_range(parts[0])?;
            for cp in low..=high {
                packed.values[cp as usize] |= value << 21;
            }
        }
    }
    emit_blob(output, tables, "SEG", packed.to_bytes(4));
    Ok(())
}
