//! `cargo xtask currency-data`: fetches the ISO 4217 current-currencies list ("List One") that SIX, the
//! ISO 4217 maintenance agency, publishes, checks it against a recorded SHA-256, and writes
//! `language/stdlib/currency_data.gu`, the table behind `currency_minor_units`, byte for byte.
//!
//! Source: https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml
//! SIX replaces that file in place when ISO 4217 changes, so the hash below pins the one list used. To adopt a
//! newer list, change `SHA256` and `PUBLISHED` together after reading its `Pblshd` attribute.
//!
//! Usage: `cargo xtask currency-data [fetch|generate|check]` (default `generate`, which fetches first).

use crate::unicode_data::sha256_hex;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const URL: &str = "https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml";
pub const SHA256: &str = "33139b438657d1cee116ba737807ea71d19d6de4b90f799a09c56f0cc6a1b0ff";
/// The `Pblshd` attribute of the pinned list.
pub const PUBLISHED: &str = "2026-09-17";
pub const COMMAND: &str = "cargo xtask currency-data";

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("generate");
    let result = match mode {
        "fetch" => fetch(root).map(|_| ()),
        "generate" => fetch(root).and_then(|xml| {
            let text = render(&xml)?;
            fs::write(output_path(root), text).map_err(|error| error.to_string())
        }),
        "check" => fetch(root).and_then(|xml| {
            let text = render(&xml)?;
            let committed =
                fs::read_to_string(output_path(root)).map_err(|error| error.to_string())?;
            if committed == text {
                Ok(())
            } else {
                Err("language/stdlib/currency_data.gu is not what the generator writes".to_owned())
            }
        }),
        other => Err(format!(
            "unknown mode `{other}`; use fetch, generate or check"
        )),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("currency-data: {error}");
            1
        }
    }
}

pub fn inputs_dir(root: &Path) -> PathBuf {
    root.join("xtask/inputs/currency-data")
}

pub fn output_path(root: &Path) -> PathBuf {
    root.join("language/stdlib/currency_data.gu")
}

/// Downloads the list if it is missing and checks its SHA-256; returns its text.
pub fn fetch(root: &Path) -> Result<String, String> {
    let dir = inputs_dir(root);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join("list-one.xml");
    if !path.exists() {
        eprintln!("downloading {URL}");
        let status = Command::new("curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(&path)
            .arg(URL)
            .status()
            .map_err(|error| format!("curl: {error}"))?;
        if !status.success() {
            return Err(format!("could not download {URL}"));
        }
    }
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    let digest = sha256_hex(&bytes);
    if digest != SHA256 {
        return Err(format!(
            "list-one.xml has SHA-256 {digest}, expected {SHA256} (SIX replaces the file in place; \
             delete {} to fetch again, and update SHA256 and PUBLISHED together to adopt a new list)",
            path.display()
        ));
    }
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

/// The text between `<tag>` and `</tag>` in one entry, if present.
fn element<'a>(entry: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = entry.find(&open)? + open.len();
    let end = entry[start..].find(&close)? + start;
    Some(entry[start..end].trim())
}

/// Every alphabetic code with numeric minor units, as written in the list. A code listed for several
/// countries must agree on its minor units everywhere; `N.A.` and entries with no code are left out.
pub fn parse(xml: &str) -> Result<BTreeMap<String, u32>, String> {
    let published = xml
        .split("<ISO_4217 Pblshd=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .ok_or("no Pblshd attribute")?;
    if published != PUBLISHED {
        return Err(format!(
            "the list says Pblshd=\"{published}\" but PUBLISHED is \"{PUBLISHED}\""
        ));
    }
    let mut table: BTreeMap<String, u32> = BTreeMap::new();
    let mut not_applicable = Vec::new();
    for entry in xml.split("<CcyNtry>").skip(1) {
        let entry = entry.split("</CcyNtry>").next().unwrap_or("");
        let Some(code) = element(entry, "Ccy") else {
            continue;
        };
        if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err(format!("bad currency code `{code}`"));
        }
        let units = element(entry, "CcyMnrUnts")
            .ok_or_else(|| format!("{code} has no CcyMnrUnts element"))?;
        if units == "N.A." {
            not_applicable.push(code.to_owned());
            continue;
        }
        let units: u32 = units
            .parse()
            .map_err(|_| format!("{code} has minor units `{units}`"))?;
        if let Some(&earlier) = table.get(code) {
            if earlier != units {
                return Err(format!(
                    "{code} is listed with minor units {earlier} and {units}"
                ));
            }
        }
        table.insert(code.to_owned(), units);
    }
    for code in &not_applicable {
        if table.contains_key(code) {
            return Err(format!("{code} is listed both with units and as N.A."));
        }
    }
    if table.is_empty() {
        return Err("no currencies found".to_owned());
    }
    Ok(table)
}

/// The whole of `currency_data.gu`.
pub fn render(xml: &str) -> Result<String, String> {
    let table = parse(xml)?;
    let mut out = String::new();
    out.push_str("# std:currency_data: GENERATED FILE, do not edit.\n#\n");
    out.push_str("# The minor units (decimal places) of every ISO 4217 currency that has them, from the ISO 4217\n");
    out.push_str("# current-currencies list published by SIX, the ISO 4217 maintenance agency.\n");
    out.push_str(&format!("#   source:    {URL}\n"));
    out.push_str(&format!(
        "#   published: {PUBLISHED} (the list's Pblshd attribute)\n"
    ));
    out.push_str(&format!("#   sha256:    {SHA256}\n"));
    out.push_str(&format!("#   regenerate: {COMMAND}\n"));
    out.push_str("#\n");
    out.push_str(&format!(
        "# {} codes. A code the list gives \"N.A.\" minor units (for example gold, silver and SDR) and a code\n",
        table.len()
    ));
    out.push_str("# the list does not have are both None. A code listed for several countries appears once; the\n");
    out.push_str("# generator fails if its listings disagree.\n\n");
    out.push_str("pub fn currency_minor_units(code: Text) -> Option[Int]:\n    match code:\n");
    for (code, units) in &table {
        out.push_str(&format!(
            "        \"{code}\":\n            return Some({units})\n"
        ));
    }
    out.push_str("        _:\n            return None\n");
    Ok(out)
}
