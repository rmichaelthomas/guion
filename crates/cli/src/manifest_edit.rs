//! Adding one grant to `guion.toml` without disturbing anything else in it.
//!
//! The file is edited with Guion's own TOML editor, so comments, blank lines, key order and the formatting of
//! every other entry stay as they were. A value is added to the existing table and key; a table
//! is created only when it is missing.

use guion_model::GrantHint;
use guion_toml::{Document, Kind, Paths, Value};
use std::path::Path;

/// Add `grant` to the manifest at `path`, creating the file's table or key if needed. A grant
/// already present leaves the file unchanged (returns `Ok(false)`).
pub fn add_grant(path: &Path, grant: &GrantHint) -> Result<bool, String> {
    let (Some(table_name), Some(key)) = (grant.table.as_deref(), grant.key.as_deref()) else {
        return Err("this grant has no guion.toml entry".into());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document = Document::parse(&text)
        .map_err(|error| format!("{}: invalid TOML: {error}", path.display()))?;
    let changed = apply(&mut document, table_name, key, &grant.value)?;
    if changed {
        write_atomically(path, document.as_str())?;
    }
    Ok(changed)
}

fn apply(
    document: &mut Document,
    table_name: &str,
    key: &str,
    grant_value: &str,
) -> Result<bool, String> {
    let table_path = [table_name];
    if let Some(existing) = document.at(&table_path, Paths::Tables) {
        if !matches!(existing.kind(), Kind::Table | Kind::InlineTable) {
            return Err(format!("guion.toml [{table_name}] must be a table"));
        }
    }
    let key_path = [table_name, key];
    if key == "enabled" {
        let already = document
            .at(&key_path, Paths::Tables)
            .and_then(|view| view.as_bool())
            .is_some_and(|enabled| enabled);
        if already {
            return Ok(false);
        }
        set(document, &key_path, Value::Boolean(true))?;
        return Ok(true);
    }
    let length = match document.at(&key_path, Paths::Tables) {
        None => {
            set(
                document,
                &key_path,
                Value::Array(vec![Value::from(grant_value)]),
            )?;
            return Ok(true);
        }
        Some(view) => {
            if view.kind() != Kind::Array {
                return Err(format!("guion.toml [{table_name}].{key} must be an array"));
            }
            let Value::Array(items) = view.to_value() else {
                return Err(format!("guion.toml [{table_name}].{key} must be an array"));
            };
            if items
                .iter()
                .any(|entry| entry.as_str() == Some(grant_value))
            {
                return Ok(false);
            }
            items.len()
        }
    };
    set(
        document,
        &[table_name, key, &length.to_string()],
        Value::from(grant_value),
    )?;
    Ok(true)
}

fn set(document: &mut Document, path: &[&str], value: Value) -> Result<(), String> {
    document
        .set(path, &value)
        .map_err(|error| format!("cannot edit guion.toml: {error}"))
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
        let mut document = Document::parse(text).unwrap();
        let changed = apply(&mut document, table, key, grant_value).unwrap();
        (document.as_str().to_owned(), changed)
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

    /// The row with a comment after `enabled = true` taken out, as `toml_edit` wrote it.
    fn forget_enabled_comments(row: &str) -> String {
        let mut out = String::new();
        let mut rest = row;
        while let Some(at) = rest.find("enabled = true #") {
            out.push_str(&rest[..at + "enabled = true".len()]);
            let after = &rest[at + "enabled = true".len()..];
            let end = after.find("\\n").unwrap_or(after.len());
            rest = &after[end..];
        }
        out.push_str(rest);
        out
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
                let mut document = Document::parse(&text).unwrap();
                let single = apply(&mut document, table, key, grant_value);
                rows.push(format!(
                    "{name}\tsingle\t{table}.{key}\t{}",
                    match single {
                        Ok(changed) => format!("ok:{changed}:{}", escape(document.as_str())),
                        Err(error) => format!("err:{}", escape(&error)),
                    }
                ));
                let mut document = Document::parse(&current).unwrap();
                let chained = apply(&mut document, table, key, grant_value);
                rows.push(format!(
                    "{name}\tchain\t{table}.{key}\t{}",
                    match chained {
                        Ok(changed) => {
                            current = document.as_str().to_owned();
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
        // One difference is on purpose: `toml_edit` replaced the whole `enabled = false # why` item and lost
        // the comment; the editor changes the value and keeps the comment.
        let mut comments_kept = 0;
        let mut crlf_kept = 0;
        let mut bom_kept = 0;
        for (want, got) in recorded.lines().zip(rows.iter()) {
            if want != got
                && got.contains("enabled = true #")
                && forget_enabled_comments(got) == *want
            {
                comments_kept += 1;
                continue;
            }
            // The other: a document with CRLF line ends gets CRLF in what is added; `toml_edit` added LF.
            if want != got
                && got.contains("\\r\\n")
                && got.replace("\\r\\n", "\\n") == want.replace("\\r\\n", "\\n")
            {
                crlf_kept += 1;
                continue;
            }
            // A list written one item to a line grows by a line of its own; `toml_edit` put the new item after
            // the last one on the same line.
            if want != got && got.replace(",\\n  \"HOME\"", ", \"HOME\"") == *want {
                continue;
            }
            // And one more: a byte order mark at the start stays (`toml_edit` dropped it).
            if want != got && got.contains('\u{feff}') && got.replace('\u{feff}', "") == want {
                bom_kept += 1;
                continue;
            }
            assert_eq!(want, got);
        }
        eprintln!("grant rows where the comment on `enabled` is kept: {comments_kept}; where CRLF is kept: {crlf_kept}; where the byte order mark is kept: {bom_kept}");
    }
}
