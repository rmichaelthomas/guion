//! `cargo xtask unicode-data`: fetches the pinned Unicode, UCA and CLDR sources (checking each against a
//! recorded SHA-256), generates the tables `crates/unicode` compiles in, and checks that the committed
//! tables are what the generator writes.
//!
//! Sources, all pinned to Unicode 18.0.0 (CLDR 49 carries the UCA 18.0.0 root collation):
//!   - https://www.unicode.org/Public/18.0.0/ucd/UCD.zip
//!   - https://www.unicode.org/Public/18.0.0/idna/IdnaMappingTable.txt
//!   - https://www.unicode.org/Public/18.0.0/uca/allkeys.txt and CollationTest.zip
//!   - https://www.unicode.org/Public/cldr/49/cldr-common-49.zip
//!
//! Usage: `cargo xtask unicode-data [fetch|generate|check]` (default `generate`, which fetches first).

pub mod casing;
pub mod collation;
pub mod idna;
pub mod norm;
pub mod props;
pub mod seg;
pub mod text_names;
pub mod trie;

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The Unicode version everything is pinned to.
pub const UNICODE_VERSION: &str = "18.0.0";
pub const CLDR_VERSION: &str = "49";

struct Source {
    file: &'static str,
    url: &'static str,
    sha256: &'static str,
    /// Directory (under inputs/) the archive is extracted into; empty for a plain file.
    extract: &'static str,
}

const SOURCES: &[Source] = &[
    Source {
        file: "IdnaMappingTable.txt",
        url: "https://www.unicode.org/Public/18.0.0/idna/IdnaMappingTable.txt",
        sha256: "a03b1eb38032268c696406a83f0972d6a815acd2c8d4151d42ec0fda70ffced1",
        extract: "",
    },
    Source {
        file: "UCD.zip",
        url: "https://www.unicode.org/Public/18.0.0/ucd/UCD.zip",
        sha256: "7b3e555514060b92290d154f53655c5eb0fa62b16eb04c03434ff72d1a66a0d8",
        extract: "ucd",
    },
    Source {
        file: "CollationTest.zip",
        url: "https://www.unicode.org/Public/18.0.0/uca/CollationTest.zip",
        sha256: "02af87f32b787fef873eaa9a279420f41c6ea58caa15ed95821e911fc91bf662",
        extract: "uca",
    },
    Source {
        file: "allkeys.txt",
        url: "https://www.unicode.org/Public/18.0.0/uca/allkeys.txt",
        sha256: "9b7539f54715e9b9f6686eee87fd846185e689eef7f182ac23fd5eae1eca5814",
        extract: "",
    },
    Source {
        file: "cldr-common-49.zip",
        url: "https://www.unicode.org/Public/cldr/49/cldr-common-49.zip",
        sha256: "78403d8d6fb1fed6e208bf9001bf5be00bb5abfd9f8110dae062bf49309d6a89",
        extract: "cldr",
    },
];

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("generate");
    let result = match mode {
        "fetch" => fetch(root),
        "generate" => fetch(root).and_then(|()| generate(root, &out_dir(root), true)),
        "check" => fetch(root).and_then(|()| check(root)),
        other => Err(format!(
            "unknown mode `{other}`; use fetch, generate or check"
        )),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("unicode-data: {error}");
            1
        }
    }
}

pub fn inputs_dir(root: &Path) -> PathBuf {
    root.join("crates/unicode/inputs")
}

pub fn out_dir(root: &Path) -> PathBuf {
    root.join("crates/unicode/src/generated")
}

/// Downloads any missing source, checks every archive against its SHA-256 and extracts it.
pub fn fetch(root: &Path) -> Result<(), String> {
    let inputs = inputs_dir(root);
    fs::create_dir_all(&inputs).map_err(|error| error.to_string())?;
    for source in SOURCES {
        let path = inputs.join(source.file);
        if !path.exists() {
            eprintln!("downloading {}", source.url);
            let status = Command::new("curl")
                .args(["-fsSL", "--retry", "3", "-o"])
                .arg(&path)
                .arg(source.url)
                .status()
                .map_err(|error| format!("curl: {error}"))?;
            if !status.success() {
                return Err(format!("could not download {}", source.url));
            }
        }
        let bytes = fs::read(&path).map_err(|error| error.to_string())?;
        let digest = sha256_hex(&bytes);
        if digest != source.sha256 {
            return Err(format!(
                "{} has SHA-256 {digest}, expected {}",
                source.file, source.sha256
            ));
        }
        if !source.extract.is_empty() {
            let target = inputs.join(source.extract);
            let marker = target.join(".extracted");
            if !marker.exists() {
                fs::create_dir_all(&target).map_err(|error| error.to_string())?;
                let status = Command::new("unzip")
                    .arg("-q")
                    .arg("-o")
                    .arg(&path)
                    .arg("-d")
                    .arg(&target)
                    .status()
                    .map_err(|error| format!("unzip: {error}"))?;
                if !status.success() {
                    return Err(format!("could not extract {}", source.file));
                }
                fs::write(&marker, source.sha256).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(())
}

/// Reads an input file.
pub fn read(root: &Path, relative: &str) -> Result<String, String> {
    let path = inputs_dir(root).join(relative);
    fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The fields of a data line, comments removed; `None` for a blank or comment-only line.
pub fn fields(line: &str) -> Option<Vec<&str>> {
    let line = line.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return None;
    }
    Some(line.split(';').map(str::trim).collect())
}

pub fn parse_range(text: &str) -> Result<(u32, u32), String> {
    let (low, high) = match text.split_once("..") {
        Some((low, high)) => (low, high),
        None => (text, text),
    };
    let parse = |part: &str| {
        u32::from_str_radix(part.trim(), 16).map_err(|_| format!("bad code point `{text}`"))
    };
    Ok((parse(low)?, parse(high)?))
}

/// Applies `@missing` defaults, then the data lines, to a code-point-indexed table of text values.
pub fn range_values(text: &str, value_field: usize) -> Result<Vec<(u32, u32, String)>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# @missing:") {
            let parts: Vec<&str> = rest.split(';').map(str::trim).collect();
            if parts.len() > value_field {
                let (low, high) = parse_range(parts[0])?;
                out.push((low, high, parts[value_field].to_owned()));
            }
        }
    }
    for line in text.lines() {
        if let Some(parts) = fields(line) {
            if parts.len() > value_field {
                let (low, high) = parse_range(parts[0])?;
                out.push((low, high, parts[value_field].to_owned()));
            }
        }
    }
    Ok(out)
}

/// PropertyValueAliases for one property: long name and every alias map to the short name.
pub struct Aliases {
    /// short name -> long name, in file order
    pub order: Vec<(String, String)>,
    lookup: BTreeMap<String, String>,
}

impl Aliases {
    pub fn load(root: &Path, property: &str) -> Result<Aliases, String> {
        let text = read(root, "ucd/PropertyValueAliases.txt")?;
        let mut order: Vec<(String, String)> = Vec::new();
        let mut lookup = BTreeMap::new();
        for line in text.lines() {
            let Some(parts) = fields(line) else { continue };
            if parts.len() < 3 || parts[0] != property {
                continue;
            }
            let short = parts[1].to_owned();
            let long = parts[2].to_owned();
            order.push((short.clone(), long.clone()));
            for name in parts[1..].iter() {
                lookup.insert(loose(name), short.clone());
            }
        }
        if order.is_empty() {
            return Err(format!("no aliases for `{property}`"));
        }
        Ok(Aliases { order, lookup })
    }

    pub fn short(&self, name: &str) -> Result<&str, String> {
        self.lookup
            .get(&loose(name))
            .map(String::as_str)
            .ok_or_else(|| format!("unknown value `{name}`"))
    }

    pub fn index(&self, name: &str) -> Result<usize, String> {
        let short = self.short(name)?;
        self.order
            .iter()
            .position(|(candidate, _)| candidate == short)
            .ok_or_else(|| format!("unknown value `{name}`"))
    }
}

/// UAX #44 loose matching: case, spaces, hyphens and underscores are ignored.
pub fn loose(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// A growing generated Rust source file.
#[derive(Default)]
pub struct RustOut {
    pub text: String,
}

impl RustOut {
    pub fn new(header: &str) -> RustOut {
        let mut out = RustOut::default();
        out.text
            .push_str("// Generated by `cargo xtask unicode-data`; do not edit.\n");
        out.text
            .push_str(&format!("// Unicode {UNICODE_VERSION}; {header}\n\n"));
        out.text.push_str("use crate::blob::Blob;\n\n");
        out
    }

    pub fn line(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
    }
}

/// Everything the generator writes: file name -> bytes.
#[derive(Default)]
pub struct Output {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Output {
    pub fn add_bytes(&mut self, name: &str, bytes: Vec<u8>) {
        self.files.insert(name.to_owned(), bytes);
    }
    pub fn add_text(&mut self, name: &str, text: String) {
        self.files.insert(name.to_owned(), text.into_bytes());
    }
}

pub fn build(root: &Path) -> Result<Output, String> {
    let mut output = Output::default();
    let mut tables = RustOut::new("the include list of the generated tables.");
    let props = props::generate(root, &mut output, &mut tables)?;
    norm::generate(root, &mut output, &mut tables)?;
    casing::generate(root, &mut output, &mut tables)?;
    seg::generate(root, &mut output, &mut tables, &props)?;
    text_names::generate(root, &mut output, &mut tables)?;
    collation::generate(root, &mut output, &mut tables)?;
    collation::ducet(root, &mut output, &mut tables)?;
    idna::generate(root, &mut output, &mut tables)?;
    output.add_text("tables.rs", tables.text);
    let mut sums = String::new();
    for (name, bytes) in &output.files {
        sums.push_str(&format!("{}  {name}\n", sha256_hex(bytes)));
    }
    output.add_text("SHA256SUMS", sums);
    Ok(output)
}

pub fn generate(root: &Path, dir: &Path, report: bool) -> Result<(), String> {
    let output = build(root)?;
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let mut total = 0usize;
    for (name, bytes) in &output.files {
        fs::write(dir.join(name), bytes).map_err(|error| error.to_string())?;
        total += bytes.len();
        if report {
            eprintln!("  {name}: {} bytes", bytes.len());
        }
    }
    if report {
        eprintln!("wrote {} files, {total} bytes", output.files.len());
    }
    Ok(())
}

/// The committed tables must be what the generator writes, byte for byte.
pub fn check(root: &Path) -> Result<(), String> {
    let output = build(root)?;
    let dir = out_dir(root);
    let mut bad = Vec::new();
    for (name, bytes) in &output.files {
        match fs::read(dir.join(name)) {
            Ok(existing) if &existing == bytes => {}
            _ => bad.push(name.clone()),
        }
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !output.files.contains_key(&name) {
                bad.push(format!("{name} (not written by the generator)"));
            }
        }
    }
    if bad.is_empty() {
        println!(
            "the committed tables are what the generator writes ({} files)",
            output.files.len()
        );
        Ok(())
    } else {
        Err(format!(
            "committed tables differ from the generator: {}",
            bad.join(", ")
        ))
    }
}
