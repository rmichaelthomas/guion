//! Adding one grant to `guion.toml` without disturbing anything else in it.
//!
//! The file is edited with `toml_edit`, so comments, blank lines, key order and the formatting of
//! every other entry stay as they were. A value is added to the existing table and key; a table
//! is created only when it is missing.

use guion_model::GrantHint;
use std::path::Path;
use toml_edit::{value, Array, DocumentMut, Item, Table};

/// Add `grant` to the manifest at `path`, creating the file's table or key if needed. A grant
/// already present leaves the file unchanged (returns `Ok(false)`).
pub fn add_grant(path: &Path, grant: &GrantHint) -> Result<bool, String> {
    let (Some(table_name), Some(key)) = (grant.table.as_deref(), grant.key.as_deref()) else {
        return Err("this grant has no guion.toml entry".into());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document = text
        .parse::<DocumentMut>()
        .map_err(|error| format!("{}: invalid TOML: {error}", path.display()))?;
    let changed = apply(&mut document, table_name, key, &grant.value)?;
    if changed {
        write_atomically(path, &document.to_string())?;
    }
    Ok(changed)
}

fn apply(
    document: &mut DocumentMut,
    table_name: &str,
    key: &str,
    grant_value: &str,
) -> Result<bool, String> {
    if !document.contains_key(table_name) {
        document[table_name] = Item::Table(Table::new());
    }
    let table = document[table_name]
        .as_table_like_mut()
        .ok_or_else(|| format!("guion.toml [{table_name}] must be a table"))?;
    if key == "enabled" {
        let already = table
            .get(key)
            .and_then(Item::as_bool)
            .is_some_and(|enabled| enabled);
        if already {
            return Ok(false);
        }
        table.insert(key, value(true));
        return Ok(true);
    }
    if table.get(key).is_none() {
        table.insert(key, value(Array::new()));
    }
    let array = table
        .get_mut(key)
        .and_then(Item::as_array_mut)
        .ok_or_else(|| format!("guion.toml [{table_name}].{key} must be an array"))?;
    if array
        .iter()
        .any(|entry| entry.as_str() == Some(grant_value))
    {
        return Ok(false);
    }
    array.push(grant_value);
    Ok(true)
}

fn write_atomically(path: &Path, contents: &str) -> Result<(), String> {
    let temporary = path.with_extension("toml.guion-tmp");
    std::fs::write(&temporary, contents)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot replace {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(text: &str, table: &str, key: &str, grant_value: &str) -> (String, bool) {
        let mut document = text.parse::<DocumentMut>().unwrap();
        let changed = apply(&mut document, table, key, grant_value).unwrap();
        (document.to_string(), changed)
    }

    #[test]
    fn adds_to_an_existing_array_and_keeps_comments_and_order() {
        let before = "# my project\nname = \"x\"\n\n[network]\n# hosts I trust\nhosts = [\"a.example\"] # keep\ntimeout_ms = 500\n\n[log]\nlevel = \"info\"\n";
        let (after, changed) = edited(before, "network", "hosts", "b.example");
        assert!(changed);
        assert_eq!(
            after,
            "# my project\nname = \"x\"\n\n[network]\n# hosts I trust\nhosts = [\"a.example\", \"b.example\"] # keep\ntimeout_ms = 500\n\n[log]\nlevel = \"info\"\n"
        );
    }

    #[test]
    fn creates_the_table_only_when_it_is_missing() {
        let before = "name = \"x\"\n";
        let (after, changed) = edited(before, "process", "commands", "git");
        assert!(changed);
        assert!(after.starts_with("name = \"x\"\n"), "{after}");
        assert!(after.contains("[process]\ncommands = [\"git\"]"), "{after}");
    }

    #[test]
    fn a_grant_already_there_changes_nothing() {
        let before = "[network]\nhosts = [\"a.example\"]\n";
        let (after, changed) = edited(before, "network", "hosts", "a.example");
        assert!(!changed);
        assert_eq!(after, before);
    }

    #[test]
    fn the_clock_flips_from_false_to_true_in_place() {
        let (after, changed) = edited(
            "[clock]\nenabled = false # off\n",
            "clock",
            "enabled",
            "true",
        );
        assert!(changed);
        assert!(after.contains("enabled = true"), "{after}");
        let (_, again) = edited(&after, "clock", "enabled", "true");
        assert!(!again);
    }

    // Lane B of the TOML build: the edits `guion approve-capabilities` makes, recorded from `toml_edit` on
    // `main` and checked against the current engine. `GUION_TOML_RECORD=1` rewrites the fixture.
    fn unescape(text: &str) -> String {
        let mut out = String::new();
        let mut characters = text.chars();
        while let Some(character) = characters.next() {
            if character == '\\' {
                match characters.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                }
            } else {
                out.push(character);
            }
        }
        out
    }

    fn escape(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    }

    #[test]
    fn grant_edits_match_the_recorded_behaviour() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../evaluation/development/toml/fixtures");
        let parse = std::fs::read_to_string(directory.join("baseline-parse.tsv")).unwrap();
        let grants = [
            ("network", "hosts", "a.example"),
            ("network", "hosts", "b.example"),
            ("process", "commands", "git"),
            ("clock", "enabled", "true"),
            ("environment", "variables", "HOME"),
            ("capabilities", "host", "h"),
            ("fs", "read", "data"),
        ];
        let mut rows = Vec::new();
        for line in parse.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let name = fields[0];
            let eligible = (name.starts_with("repo:")
                && (name.ends_with("guion.toml") || name.ends_with("veritas.toml")))
                || name.starts_with("synthetic:");
            if !eligible || fields[2] != "ok" {
                continue;
            }
            let text = unescape(fields[1]);
            let mut current = text.clone();
            for (table, key, grant_value) in grants {
                // Each grant on the original, then the grants one after another on the same text.
                let mut document = text.parse::<DocumentMut>().unwrap();
                let single = apply(&mut document, table, key, grant_value);
                rows.push(format!(
                    "{name}\tsingle\t{table}.{key}\t{}",
                    match single {
                        Ok(changed) => format!("ok:{changed}:{}", escape(&document.to_string())),
                        Err(error) => format!("err:{}", escape(&error)),
                    }
                ));
                let mut document = current.parse::<DocumentMut>().unwrap();
                let chained = apply(&mut document, table, key, grant_value);
                rows.push(format!(
                    "{name}\tchain\t{table}.{key}\t{}",
                    match chained {
                        Ok(changed) => {
                            current = document.to_string();
                            format!("ok:{changed}:{}", escape(&current))
                        }
                        Err(error) => format!("err:{}", escape(&error)),
                    }
                ));
            }
        }
        let path = directory.join("baseline-grants.tsv");
        let mut text = rows.join("\n");
        text.push('\n');
        if std::env::var_os("GUION_TOML_RECORD").is_some() {
            std::fs::write(&path, text).unwrap();
            return;
        }
        let recorded = std::fs::read_to_string(&path).unwrap();
        assert_eq!(recorded.lines().count(), rows.len());
        for (want, got) in recorded.lines().zip(rows.iter()) {
            assert_eq!(want, got);
        }
    }
}
