//! The large tables the readers carry compressed. Each output is a zstd frame written from a committed
//! source file; the crates decode it the first time the table is used.
//!
//! `cargo xtask packed-tables` checks that the committed frames are what the sources give;
//! `cargo xtask packed-tables --write` writes them again.

use std::fs;
use std::path::Path;

/// The CJK indexes of the Encoding Standard: index name, output name and bytes per code point.
const INDEXES: [(&str, &str, usize); 5] = [
    ("jis0208", "jis0208", 2),
    ("jis0212", "jis0212", 2),
    ("euc-kr", "euc_kr", 2),
    ("gb18030", "gb18030", 2),
    ("big5", "big5", 4),
];

/// Files compressed as they are.
const WHOLE: [(&str, &str); 3] = [
    (
        "crates/pdf/data/glyphlist.txt",
        "crates/pdf/data/glyphlist.txt.zst",
    ),
    (
        "crates/vm-core/src/brotli/dictionary.bin",
        "crates/vm-core/src/brotli/dictionary.bin.zst",
    ),
    (
        "crates/vm-core/src/brotli/dict_words.bin",
        "crates/vm-core/src/brotli/dict_words.bin.zst",
    ),
];

const ENTITY_SOURCE: &str = "crates/html/data/entities.txt";
const ENTITY_FRAME: &str = "crates/html/data/entities.zst";

fn read(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    fs::read(root.join(path)).map_err(|error| format!("{path}: {error}"))
}

fn text(root: &Path, path: &str) -> Result<String, String> {
    String::from_utf8(read(root, path)?).map_err(|error| format!("{path}: {error}"))
}

/// A table by pointer, each entry stored as its difference from the one before, with the bytes of the
/// differences gathered by position: all the low bytes, then all the next ones.
fn index_table(root: &Path, name: &str, width: usize) -> Result<Vec<u8>, String> {
    let path = format!("crates/encodings/data/index-{name}.txt");
    let mut table: Vec<u32> = Vec::new();
    for line in text(root, &path)?.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let bad = || format!("{path}: unreadable line `{line}`");
        let pointer: usize = fields.next().and_then(|f| f.parse().ok()).ok_or_else(bad)?;
        let code = fields
            .next()
            .and_then(|f| u32::from_str_radix(f.trim_start_matches("0x"), 16).ok())
            .ok_or_else(bad)?;
        if width == 2 && code > 0xFFFF {
            return Err(format!("{path}: a code point past the BMP"));
        }
        if table.len() <= pointer {
            table.resize(pointer + 1, 0);
        }
        table[pointer] = code;
    }
    let mut previous = 0u32;
    let differences: Vec<[u8; 4]> = table
        .iter()
        .map(|&code| {
            let difference = code.wrapping_sub(previous);
            previous = code;
            difference.to_le_bytes()
        })
        .collect();
    Ok((0..width)
        .flat_map(|plane| differences.iter().map(move |bytes| bytes[plane]))
        .collect())
}

/// `name;HEX HEX` lines, sorted by name, as `name NUL value NUL` pairs.
fn entity_table(root: &Path) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut previous = String::new();
    for line in text(root, ENTITY_SOURCE)?.lines() {
        if line.starts_with('#') {
            continue;
        }
        let bad = || format!("{ENTITY_SOURCE}: unreadable line `{line}`");
        let (name, codes) = line.rsplit_once(' ').ok_or_else(bad)?;
        if name <= previous.as_str() {
            return Err(format!("{ENTITY_SOURCE}: `{name}` is out of order"));
        }
        previous = name.to_owned();
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        for code in codes.split(',') {
            let c = u32::from_str_radix(code, 16)
                .ok()
                .and_then(char::from_u32)
                .filter(|&c| c != '\0')
                .ok_or_else(bad)?;
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        out.push(0);
    }
    Ok(out)
}

fn outputs(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut plain = Vec::new();
    for (name, out, width) in INDEXES {
        plain.push((
            format!("crates/encodings/src/generated/{out}.zst"),
            index_table(root, name, width)?,
        ));
    }
    for (source, out) in WHOLE {
        plain.push((out.to_owned(), read(root, source)?));
    }
    plain.push((ENTITY_FRAME.to_owned(), entity_table(root)?));
    Ok(plain
        .into_iter()
        .map(|(path, bytes)| (path, guion_vm_core::zstd::compress(&bytes, 19)))
        .collect())
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let write = args.iter().any(|arg| arg == "--write");
    let result = outputs(root).and_then(|outputs| {
        let mut stale = Vec::new();
        for (path, frame) in &outputs {
            if write {
                if let Some(parent) = root.join(path).parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                fs::write(root.join(path), frame).map_err(|error| format!("{path}: {error}"))?;
                println!("{path}: {} bytes", frame.len());
            } else if fs::read(root.join(path)).ok().as_ref() != Some(frame) {
                stale.push(path.clone());
            }
        }
        if stale.is_empty() {
            Ok(outputs.len())
        } else {
            Err(format!(
                "stale compressed tables: {} (run cargo xtask packed-tables --write)",
                stale.join(", ")
            ))
        }
    });
    match result {
        Ok(count) => {
            println!("{count} compressed tables are current");
            0
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}
