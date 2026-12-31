//! Generate the compact, single-file programming reference for agents.
use guion_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

const OUTPUT: &str = "docs/agents/guion-reference.md";
/// The short reference an agent reads first: hand-written prose about the language with the
/// signatures and the module table filled in from the sources, so they cannot go stale.
const CORE_TEMPLATE: &str = "docs/agents/guion-core.template.md";
const CORE_OUTPUT: &str = "docs/agents/guion-core.md";
const CORE_LIMIT: usize = 32 * 1024;

/// The built-ins a typical program uses, a line of the core reference each group.
const CORE_BUILTINS: &[&[&str]] = &[
    &["print", "eprint", "to_text", "assert", "args"],
    &["len", "unwrap", "is_ok", "is_some", "error"],
    &[
        "list_push",
        "list_insert",
        "list_remove",
        "list_slice",
        "list_concat",
    ],
    &[
        "list_contains",
        "list_index_of",
        "list_count",
        "list_reverse",
        "list_take",
    ],
    &[
        "list_range",
        "list_sum",
        "list_min",
        "list_max",
        "list_argsort",
    ],
    &[
        "sort",
        "sort_by",
        "map_list",
        "filter_list",
        "fold_list",
        "any_list",
        "all_list",
        "try_map_list",
    ],
    &[
        "map_get",
        "map_has",
        "map_set",
        "map_remove",
        "map_keys",
        "map_values",
    ],
    &[
        "set_of",
        "set_new",
        "set_add",
        "set_remove",
        "set_has",
        "set_union",
        "set_difference",
        "set_to_list",
    ],
    &[
        "int_to_text",
        "float_to_text",
        "format_float",
        "int_to_float",
        "float_to_int",
        "sqrt",
    ],
    &[
        "text_chars",
        "text_slice",
        "text_find",
        "text_parse_int",
        "text_parse_float",
    ],
    &["text_repeat", "text_pad_left", "text_pad_right"],
    &[
        "bytes_from_text",
        "text_from_bytes",
        "bytes_to_ints",
        "bytes_from_ints",
        "bytes_slice",
        "bytes_join",
    ],
    &[
        "read_text",
        "write_text",
        "write_text_atomic",
        "read_bytes",
        "write_bytes",
    ],
    &["http_get", "http_request_bytes", "http_response_text"],
    &[
        "json_parse",
        "json_stringify",
        "json_object",
        "json_array",
        "json_set",
        "json_push",
    ],
    &[
        "json_text",
        "json_int",
        "json_float",
        "json_bool",
        "json_null",
    ],
    &[
        "json_try_get",
        "json_try_get_text",
        "json_try_get_int",
        "json_try_index",
        "json_len",
        "json_has",
    ],
    &["env", "unix_time_ms", "sleep_ms", "parallel_map"],
];

/// Module functions common enough to list: the module, then the names.
const CORE_MODULE_FUNCTIONS: &[(&str, &[&str])] = &[
    (
        "text",
        &[
            "text_split",
            "text_join",
            "text_trim",
            "text_replace",
            "text_contains",
            "text_starts_with",
            "text_ends_with",
            "text_index_of",
            "text_lower",
            "text_upper",
        ],
    ),
    (
        "fs",
        &[
            "fs_read_text",
            "fs_exists",
            "fs_list_dir",
            "fs_make_dir",
            "fs_remove",
        ],
    ),
];

fn render_core(root: &Path) -> Result<String, String> {
    let template = read(root, CORE_TEMPLATE)?;
    let catalog: Value = guion_json::from_str(&read(root, "language/builtin-signatures.json")?)
        .map_err(|error| format!("parse language/builtin-signatures.json: {error}"))?;
    let signature = |name: &str| -> Result<String, String> {
        let entry = catalog["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["name"] == name)
            .ok_or_else(|| format!("the core reference names no built-in `{name}`"))?;
        let parameters = entry["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let result = entry["result"].as_str().ok_or("builtin without result")?;
        let plain = |text: &str| text.replace("Record[HttpResponse]", "HttpResponse");
        Ok(format!(
            "{name}({}) -> {}",
            plain(&parameters),
            plain(result)
        ))
    };
    let mut builtins = Vec::new();
    for group in CORE_BUILTINS {
        let line = group
            .iter()
            .map(|name| signature(name))
            .collect::<Result<Vec<_>, _>>()?;
        builtins.push(line.join("; "));
    }
    let mut common = Vec::new();
    for (module, names) in CORE_MODULE_FUNCTIONS {
        let source = read(root, &format!("language/stdlib/{module}.gu"))?;
        let signatures = pub_signatures(&source);
        common.push(format!("# std:{module}"));
        for name in *names {
            let found = signatures
                .iter()
                .find_map(|signature| {
                    let rest = signature.strip_prefix("pub fn ")?;
                    rest.strip_prefix(name)?.starts_with('(').then_some(rest)
                })
                .ok_or_else(|| format!("std:{module} has no `{name}`"))?;
            common.push(found.to_owned());
        }
    }
    let mut files: Vec<_> = fs::read_dir(root.join("language/stdlib"))
        .map_err(|error| format!("read language/stdlib: {error}"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("read standard library entry: {error}"))?;
    files.sort();
    let mut modules = vec!["| Module | For |".to_owned(), "|---|---|".to_owned()];
    let mut parts = Vec::new();
    for path in files {
        if path.extension().is_none_or(|extension| extension != "gu") {
            continue;
        }
        let module = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("non-UTF-8 standard library filename")?;
        if internal_module(module) {
            parts.push(format!("`{module}`"));
            continue;
        }
        let source = read(root, &format!("language/stdlib/{module}.gu"))?;
        let prefix = format!("# std:{module}: ");
        let summary = source
            .lines()
            .find_map(|line| line.strip_prefix(prefix.as_str()))
            .filter(|summary| summary.len() <= 110)
            .ok_or_else(|| {
                format!("std:{module} needs a line `{prefix}...` of at most 110 bytes")
            })?;
        modules.push(format!("| `std:{module}` | {summary} |"));
    }
    modules.push(format!(
        "\nThe parts of `std:formula`, not imported by programs: {}.",
        parts.join(", ")
    ));
    let mut output = template;
    for (marker, text) in [
        ("<!-- builtins -->", builtins.join("\n")),
        ("<!-- common -->", common.join("\n")),
        ("<!-- modules -->", modules.join("\n")),
    ] {
        if !output.contains(marker) {
            return Err(format!("{CORE_TEMPLATE} has no {marker}"));
        }
        output = output.replace(marker, &text);
    }
    if output.len() > CORE_LIMIT {
        return Err(format!(
            "the core reference is {} bytes; limit is {CORE_LIMIT}",
            output.len()
        ));
    }
    Ok(output)
}

const RECIPES: &[(&str, &str, &str)] = &[
    (
        "JSON file CLI",
        "cargo run --locked -p guion-cli -- run docs/agents/examples/file_data_cli.gu records.json",
        "docs/agents/examples/file_data_cli.gu",
    ),
    (
        "Granted HTTP request",
        "cargo run --locked -p guion-cli -- run --allow-http-host api.example.org docs/agents/examples/http_request.gu https://api.example.org/health",
        "docs/agents/examples/http_request.gu",
    ),
    (
        "TOML and SQLite",
        "cargo run --locked -p guion-cli -- run --file-root /tmp/guion-agent-data docs/agents/examples/sqlite_toml.gu",
        "docs/agents/examples/sqlite_toml.gu",
    ),
    (
        "Bounded concurrent work",
        "cargo run --locked -p guion-cli -- run docs/agents/examples/concurrent_task.gu",
        "docs/agents/examples/concurrent_task.gu",
    ),
    (
        "Failure paths",
        "See the four invocations listed with the example below.",
        "docs/agents/examples/failure_paths.gu",
    ),
];

fn read(root: &Path, path: &str) -> Result<String, String> {
    fs::read_to_string(root.join(path)).map_err(|error| format!("read {path}: {error}"))
}

/// Modules that are the inside of `std:formula`: a program imports `std:formula`, never these.
fn internal_module(module: &str) -> bool {
    const PART_OF_THE_API: &[&str] = &[
        "formula_types",
        "formula_sheet",
        "formula2_file",
        "formula2_format",
        "formula2_help",
    ];
    (module.starts_with("formula_") || module.starts_with("formula2_"))
        && !PART_OF_THE_API.contains(&module)
}

/// The paragraphs of the contract's "Runtime rules" that say how the language behaves, by the way
/// each one starts. The rest of that section describes one library module each and stays in the
/// contract; `render` fails when a paragraph named here is no longer there.
const CORE_RULES: &[&str] = &[
    "- `Int` is arbitrary precision",
    "- Integers compare by mathematical value.",
    "- Locals are frame-owned values.",
    "- `print(value)` writes its display form",
    "The list toolkit",
    "Collections (artifact format 117)",
    "`parallel_map(items, worker, limit)`",
    "Numeric conversion and math",
    "Bytes, encodings and URLs",
    "Background work",
    "General sorting",
    "Function values",
    "Maps keyed by `Int`",
    "Generic records",
    "Named record arguments",
    "Effects of function values",
    "Serialization boundaries",
    "Higher-order builtins",
    "Bit operations and visible errors",
    "Showing values",
    "Runtime and compile errors preserve source spans.",
];

fn core_rules(section: &str) -> Result<String, String> {
    let mut found = Vec::new();
    for start in CORE_RULES {
        let paragraph = section
            .lines()
            .find(|line| {
                line.starts_with(start)
                    || line
                        .strip_prefix("- ")
                        .is_some_and(|rest| rest.starts_with(start))
            })
            .ok_or_else(|| format!("no runtime rule starts with `{start}`"))?;
        found.push(paragraph);
    }
    Ok(found.join("\n\n"))
}

fn markdown_section(document: &str, title: &str) -> Result<String, String> {
    let heading = format!("## {title}");
    let start = document
        .find(&heading)
        .ok_or_else(|| format!("missing markdown section {heading}"))?;
    let rest = &document[start..];
    let end = rest[heading.len()..]
        .find("\n## ")
        .map(|offset| heading.len() + offset + 1)
        .unwrap_or(rest.len());
    Ok(rest[..end].trim().to_string())
}

fn pub_signatures(source: &str) -> Vec<String> {
    let mut signatures = Vec::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let mut declaration = line.trim().to_string();
        if declaration.starts_with("pub let ") {
            signatures.push(declaration);
            continue;
        }
        if !declaration.starts_with("pub fn ") {
            continue;
        }
        // A parameter list may go on over several lines.
        while declaration.matches('(').count() > declaration.matches(')').count() {
            let Some(more) = lines.next() else { break };
            if !declaration.ends_with('(') && !more.trim().starts_with(')') {
                declaration.push(' ');
            }
            declaration.push_str(more.trim());
        }
        signatures.push(declaration.trim_end_matches(':').to_string());
    }
    signatures
}

fn walk_files(directory: &Path, output: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(directory)
        .map_err(|error| format!("read directory {}: {error}", directory.display()))?
    {
        let path = entry
            .map_err(|error| format!("read directory entry: {error}"))?
            .path();
        if path.is_dir() {
            // The frozen self-hosted compiler is a stored historical artifact; the reference
            // does not read it.
            if path.ends_with("language/self_host") {
                continue;
            }
            // Integration tests hold strings that only look like codes (`"E_" + n`, `E_FIRST`
            // in a test program), not definitions of codes the runtime reports.
            if path.file_name().is_some_and(|name| name == "tests") {
                continue;
            }
            walk_files(&path, output)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "rs" || extension == "gu" || extension == "js")
        {
            output.push(path);
        }
    }
    Ok(())
}

fn error_codes(root: &Path) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    // The codes the runtime, the standard library, the `frames` and `plots` packages and the
    // registry report.
    for directory in [
        root.join("crates"),
        root.join("language"),
        root.join("packages/frames/src"),
        root.join("packages/plots/src"),
        root.join("registry/src"),
    ] {
        walk_files(&directory, &mut files)?;
    }
    let mut codes = std::collections::BTreeSet::new();
    for path in files {
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        let bytes = text.as_bytes();
        let mut index = 0;
        while index + 2 < bytes.len() {
            // A code starts a word: `RETIRE_SPINS` holds no `E_SPINS`.
            let starts_word = index == 0
                || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_');
            if starts_word
                && (bytes[index] == b'R' || bytes[index] == b'E')
                && bytes[index + 1] == b'_'
            {
                let mut end = index + 2;
                while end < bytes.len()
                    && (bytes[end].is_ascii_uppercase()
                        || bytes[end].is_ascii_digit()
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > index + 2 {
                    codes.insert(String::from_utf8_lossy(&bytes[index..end]).into_owned());
                }
                index = end;
            } else {
                index += 1;
            }
        }
    }
    Ok(codes.into_iter().collect())
}

pub fn render(root: &Path) -> Result<String, String> {
    let spec = read(root, "language/spec.md")?;
    let host_api = read(root, "language/host-api.md")?;
    let builtin_text = read(root, "language/builtin-signatures.json")?;
    let builtin_json: Value = guion_json::from_str(&builtin_text)
        .map_err(|error| format!("parse language/builtin-signatures.json: {error}"))?;
    let entries = builtin_json["entries"]
        .as_array()
        .ok_or("builtin signature catalog has no entries array")?;
    let mut builtins = Vec::new();
    for entry in entries {
        let name = entry["name"].as_str().ok_or("builtin without name")?;
        // Internals that the standard library and first-party packages are written over.
        if name.contains("native") {
            continue;
        }
        let parameters = entry["parameters"]
            .as_array()
            .ok_or("builtin without parameters")?
            .iter()
            .map(|value| value.as_str().ok_or("non-text builtin parameter"))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let result = entry["result"].as_str().ok_or("builtin without result")?;
        builtins.push(format!("{name}({parameters}) -> {result}"));
    }
    builtins.sort();

    let mut standard_library = Vec::new();
    let stdlib_dir = root.join("language/stdlib");
    let mut files: Vec<_> = fs::read_dir(&stdlib_dir)
        .map_err(|error| format!("read {}: {error}", stdlib_dir.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("read standard library entry: {error}"))?;
    files.sort();
    for path in files {
        if path.extension().is_some_and(|extension| extension == "gu") {
            let module = path
                .file_stem()
                .and_then(|name| name.to_str())
                .ok_or("non-UTF-8 standard library filename")?;
            if internal_module(module) {
                continue;
            }
            let source = fs::read_to_string(&path)
                .map_err(|error| format!("read {}: {error}", path.display()))?;
            let signatures = pub_signatures(&source);
            if signatures.is_empty() {
                continue;
            }
            standard_library.push(format!("# std:{module}"));
            for signature in signatures {
                let short = signature.strip_prefix("pub fn ").unwrap_or(&signature);
                standard_library.push(short.to_owned());
            }
        }
    }

    let mut output = String::from(
        "# Guion reference for agents\n\nGenerated from the current Guion language contract, builtin signature catalog, standard library, host API, diagnostics, and runnable examples. Use this file as a compact entry point; the linked contracts remain authoritative.\n\n",
    );
    output.push_str("## Syntax summary\n\n");
    for title in ["Source and declarations", "Statements and expressions"] {
        output.push_str(&markdown_section(&spec, title)?);
        output.push_str("\n\n");
    }
    output.push_str("## Runtime rules\n\nHow the language behaves. The behaviour of each library module (its limits, error codes and formats) is under \"Runtime rules\" in the [language contract](../../language/spec.md), and `guion doc std:NAME` prints a module's functions and records.\n\n");
    output.push_str(&core_rules(&markdown_section(&spec, "Runtime rules")?)?);
    output.push_str("\n\n");

    output.push_str("## Builtin signatures\n\n```text\n");
    for signature in builtins {
        output.push_str(&signature);
        output.push('\n');
    }
    output.push_str("```\n\n`sort(List[T])` orders a list of `Text` (Unicode scalar order, the order of sorted map keys), `Int` or `Float64` (`-0.0` before `0.0`, NaN last), and `sort_by(List[T], key)` orders any list by a named pure `(T) -> K` key function with `K` in `Text`, `Int` or `Float64`; both are stable, `sort_by` runs the key once per item, and a key returning another type is `E_SORT_KEY`. A named `(T, T) -> Int` function passed to `sort_by` is still a comparator. `sort_by_int_key` requires a named pure `(T) -> Int` function, evaluates that key once per item, uses a stable sort, and preserves the input and its aliases. `merge_sorted_by_int_key` stably merges sorted `List[List[T]]` feeds using the same key contract and returns `R_SORT_ORDER` if any feed is not already sorted by key. Native comparisons count against the guest instruction budget. Function values (`fn(Int) -> Int`) are named functions or closures (`fn(x: Int) -> Int: x + n`), cannot be compared (`E_FN_COMPARE`) and cannot reach JSON, CSV, TOML, SQLite, process, HTTP, file or print boundaries (`E_FN_NOT_SERIALIZABLE`); list builtins, sorts and `parallel_map` take either; `parallel_map` and `start` cannot capture a native resource, task or channel (`E_FN_CLOSURE`; `R_FN_CLOSURE` from a variable). Also `enum`, `match`, generics `fn f[T]`.\n\n## Standard-library public signatures\n\nEach `# std:NAME` line is followed by what `import \"std:NAME\"` gives.\n\n```text\n");
    for signature in standard_library {
        output.push_str(&signature);
        output.push('\n');
    }
    output.push_str("```\n\n## Effects and grants\n\n");
    output.push_str("Guest source cannot expand the host grants. File access is limited to granted roots and relative paths. Network access is denied by default and requires exact host grants. Environment variables and clock reads also require explicit grants. Resource limits are enforced by the host policy. This is a capability policy inside the runtime, not an operating-system sandbox.\n\n");
    for title in [
        "Capabilities and policy",
        "File behavior",
        "HTTP behavior",
        "Structured concurrency behavior",
        "Durable storage and interoperability services",
    ] {
        output.push_str(&markdown_section(&host_api, title)?);
        output.push_str("\n\n");
    }

    output.push_str("## Stable compiler and runtime error codes\n\n");
    output.push_str("Codes below are collected from compiler/runtime source and Guion language files. Host error codes are also documented beside their operations in the host API contract.\n\n```text\n");
    for code in error_codes(root)? {
        output.push_str(&code);
        output.push('\n');
    }
    output.push_str("```\n\n## Runnable recipes\n\n");
    for (title, command, path) in RECIPES {
        output.push_str(&format!("### {title}\n\nCommand: `{command}`\n\n"));
        if *title == "Failure paths" {
            output.push_str("Run each mode independently:\n\n```sh\n");
            for mode in [
                "missing-file",
                "denied-http",
                "sqlite-escape",
                "worker-failure",
            ] {
                output.push_str(&format!(
                    "cargo run --locked -p guion-cli -- run {path} {mode}\n"
                ));
            }
            output.push_str("```\n\n");
        }
        output.push_str("```guion\n");
        output.push_str(&read(root, path)?);
        if !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str("```\n\n");
    }
    output.push_str("## Authoritative sources\n\n- [Language contract](../../language/spec.md)\n- [Builtin signature catalog](../../language/builtin-signatures.json)\n- [Standard library](../../language/stdlib/)\n- [Host API and effects](../../language/host-api.md)\n- [Agent recipes](recipes.md)\n\n");
    let digest = Sha256::digest(output.as_bytes());
    output.push_str(&format!("<!-- Generated reference content digest: sha256:{digest:x}. Validated by `cargo xtask agent-reference --check`. -->\n"));
    let bytes = output.len();
    // A cap so that the file stays small enough to read whole. Raise it only for new public API.
    if bytes > 176 * 1024 {
        return Err(format!(
            "generated agent reference is {bytes} bytes; limit is 180224"
        ));
    }
    Ok(output)
}

pub fn check(root: &Path) -> Result<(), String> {
    for (output, expected) in [(OUTPUT, render(root)?), (CORE_OUTPUT, render_core(root)?)] {
        if read(root, output)? != expected {
            return Err(format!(
                "{output} is out of date; run `cargo xtask agent-reference --write`"
            ));
        }
    }
    Ok(())
}

pub fn write(root: &Path) -> Result<(), String> {
    for (output, text) in [(OUTPUT, render(root)?), (CORE_OUTPUT, render_core(root)?)] {
        fs::write(root.join(output), text).map_err(|error| format!("write {output}: {error}"))?;
    }
    Ok(())
}
