//! `guion mcp`: a Model Context Protocol server over standard input and output, one JSON-RPC 2.0
//! message per line. Its tools read the reference, document the standard library, and check,
//! format and inspect programs through the same functions the commands of those names use. It
//! runs no program.

use crate::scratch::ScratchDir;
use crate::syntax_topics;
use guion_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

const REFERENCE: &str = include_str!("../../../docs/agents/guion-reference.md");
/// The short reference, returned when no section is asked for.
const CORE: &str = include_str!("../../../docs/agents/guion-core.md");

/// Protocol revisions this server answers to; a client asking for another is offered the last.
const PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// The longest message read. A longer line is refused without being held in memory.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Serves until the client closes standard input or stops reading.
pub(crate) fn run_stdio() -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut line = Vec::new();
    loop {
        let reply = match read_message(&mut input, &mut line)
            .map_err(|error| format!("cannot read standard input: {error}"))?
        {
            Message::End => return Ok(()),
            Message::TooLong => Some(error_reply(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: the message is too long",
            )),
            Message::Line => answer_line(&line),
        };
        if let Some(reply) = reply {
            let mut output = stdout.lock();
            if writeln!(output, "{reply}")
                .and_then(|()| output.flush())
                .is_err()
            {
                return Ok(());
            }
        }
    }
}

enum Message {
    Line,
    TooLong,
    End,
}

/// Reads the next line into `line`, without its end. A line over the limit is read past and
/// reported instead of kept.
fn read_message(input: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<Message> {
    line.clear();
    let limit = MAX_LINE_BYTES as u64 + 1;
    if input.by_ref().take(limit).read_until(b'\n', line)? == 0 {
        return Ok(Message::End);
    }
    if line.len() > MAX_LINE_BYTES && line.last() != Some(&b'\n') {
        loop {
            line.clear();
            if input.by_ref().take(limit).read_until(b'\n', line)? == 0
                || line.last() == Some(&b'\n')
            {
                return Ok(Message::TooLong);
            }
        }
    }
    while line
        .last()
        .is_some_and(|byte| matches!(byte, b'\n' | b'\r'))
    {
        line.pop();
    }
    Ok(Message::Line)
}

/// The reply to one line, or None for a blank line, a notification or a response.
fn answer_line(line: &[u8]) -> Option<Value> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let request: Value = match guion_json::from_slice(line) {
        Ok(request) => request,
        Err(_) => return Some(error_reply(Value::Null, PARSE_ERROR, "Parse error")),
    };
    let Some(object) = request.as_object() else {
        return Some(error_reply(Value::Null, INVALID_REQUEST, "Invalid Request"));
    };
    let id = object.get("id").cloned();
    let method = object.get("method");
    // The server sends no requests, so a response from the client has nothing to answer.
    if method.is_none() && (object.get("result").is_some() || object.get("error").is_some()) {
        return None;
    }
    let version_is_right = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let Some(method) = method.and_then(Value::as_str).filter(|_| version_is_right) else {
        return Some(error_reply(
            id.unwrap_or(Value::Null),
            INVALID_REQUEST,
            "Invalid Request",
        ));
    };
    // A request without an id is a notification: none changes anything here.
    let id = id?;
    let empty = json!({});
    let params = object.get("params").unwrap_or(&empty);
    Some(match answer(method, params) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => error_reply(id, code, &message),
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

type Refusal = (i64, String);

fn invalid_params(message: impl Into<String>) -> Refusal {
    (INVALID_PARAMS, message.into())
}

fn answer(method: &str, params: &Value) -> Result<Value, Refusal> {
    if !params.is_object() {
        return Err(invalid_params("Invalid params: `params` must be an object"));
    }
    match method {
        "initialize" => initialize(params),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call(params),
        _ => Err((METHOD_NOT_FOUND, format!("Method not found: {method}"))),
    }
}

fn initialize(params: &Value) -> Result<Value, Refusal> {
    let asked = match params.get("protocolVersion") {
        None => PROTOCOL_VERSIONS[0],
        Some(version) => version
            .as_str()
            .ok_or_else(|| invalid_params("Invalid params: `protocolVersion` must be text"))?,
    };
    let version = PROTOCOL_VERSIONS
        .iter()
        .find(|known| **known == asked)
        .unwrap_or(&PROTOCOL_VERSIONS[PROTOCOL_VERSIONS.len() - 1]);
    Ok(json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "guion", "version": env!("CARGO_PKG_VERSION")},
        "instructions": "Guion is a typed programming language. Read guion_reference (with no argument it is the short core) before writing code, look names up with guion_doc, then use guion_check on it. This server does not run programs: use `guion test` and `guion run` in a shell."
    }))
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "additionalProperties": false
        }
    })
}

fn tools() -> Value {
    let headings = headings()
        .into_iter()
        .filter(|(level, _, _)| *level == 2)
        .map(|(_, title, _)| title)
        .collect::<Vec<_>>()
        .join("; ");
    let reference = format!(
        "The Guion reference. With no argument, the core: the whole language, the common built-ins and every module in one line each, about {} KB; read it first. `section` gives one section of the full reference (about {} KB), and `full` gives all of it. Sections: {headings}.",
        CORE.len() / 1000,
        REFERENCE.len() / 1000
    );
    let mut inspect = tool(
        "guion_inspect",
        "What `guion inspect --json` reports for a program: the effects each function and `main` can reach, and how they compare with the grants in guion.toml. A static reading; nothing runs.",
        json!({"path": {"type": "string", "description": "A .gu file, a .gub artifact or a project directory."}}),
    );
    inspect["inputSchema"]["required"] = json!(["path"]);
    let fmt = tool(
        "guion_fmt",
        "Format Guion source and return the result; no file is changed. Give `source` or `path`.",
        json!({
            "source": {"type": "string", "description": "Source text. It can import std: modules, not local files."},
            "path": {"type": "string", "description": "A .gu file to read, checked inside its project."}
        }),
    );
    json!([
        tool("guion_reference", &reference, json!({
            "section": {"type": "string", "description": "A heading of the full or the core reference, or `full`; omit for the core."}
        })),
        tool("guion_doc", "Signatures from the standard library, as `guion doc std:MODULE` prints them, and the language's keywords, operators, literals and types, each with its form and an example. With no argument, lists the modules.", json!({
            "name": {"type": "string", "description": "A module (`std:json`), a symbol in it (`std:json.json_parse`), a symbol alone (`json_parse`, `len`), a keyword or form (`match`, `for`, `?`, `List[T]`), or `--syntax` for the list of those."}
        })),
        tool("guion_check", "Compile a program without running it and return the report `guion check --json` prints: `guion_check_report`, or `guion_diagnostic` with a code, line and column. Give `source` or `path`. With `path`, as with `guion check`, path dependencies edited since they were installed are refreshed first.", json!({
            "source": {"type": "string", "description": "A whole program. It can import std: modules, not local files."},
            "path": {"type": "string", "description": "A .gu file or a project directory."}
        })),
        fmt,
        inspect,
    ])
}

/// What a tool returned: its text, and whether the tool could not do what was asked.
struct Output {
    text: String,
    is_error: bool,
}

impl Output {
    fn done(text: impl Into<String>) -> Self {
        Output {
            text: text.into(),
            is_error: false,
        }
    }

    fn failed(text: impl Into<String>) -> Self {
        Output {
            text: text.into(),
            is_error: true,
        }
    }
}

fn call(params: &Value) -> Result<Value, Refusal> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params("Invalid params: `name` must be text"))?;
    let empty = json!({});
    let arguments = params.get("arguments").unwrap_or(&empty);
    let arguments = arguments
        .as_object()
        .ok_or_else(|| invalid_params("Invalid params: `arguments` must be an object"))?;
    let known: &[&str] = match name {
        "guion_reference" => &["section"],
        "guion_doc" => &["name"],
        "guion_check" | "guion_fmt" => &["source", "path"],
        "guion_inspect" => &["path"],
        _ => return Err(invalid_params(format!("Unknown tool: {name}"))),
    };
    for (key, value) in arguments.iter() {
        if !known.contains(&key.as_str()) {
            return Err(invalid_params(format!(
                "Invalid params: {name} has no argument `{key}`"
            )));
        }
        if value.as_str().is_none() {
            return Err(invalid_params(format!(
                "Invalid params: `{key}` must be text"
            )));
        }
    }
    let argument = |key: &str| arguments.get(key).and_then(Value::as_str);
    let source_or_path = || match (argument("source"), argument("path")) {
        (Some(source), None) => Ok(Input::Source(source)),
        (None, Some(path)) => Ok(Input::Path(path)),
        _ => Err(invalid_params(format!(
            "Invalid params: {name} takes one of `source` and `path`"
        ))),
    };
    let input = match name {
        "guion_check" | "guion_fmt" => Some(source_or_path()?),
        "guion_inspect" => {
            Some(Input::Path(argument("path").ok_or_else(|| {
                invalid_params("Invalid params: guion_inspect needs `path`")
            })?))
        }
        _ => None,
    };
    // A fault inside the compiler ends this call, not the session.
    let output = std::panic::catch_unwind(|| match (name, input) {
        ("guion_reference", _) => reference(argument("section")),
        ("guion_doc", _) => doc(argument("name")),
        ("guion_check", Some(input)) => check(input),
        ("guion_fmt", Some(input)) => fmt(input),
        ("guion_inspect", Some(Input::Path(path))) => inspect(path),
        _ => Output::failed("unreachable tool call"),
    })
    .unwrap_or_else(|_| Output::failed("guion failed on this input (an internal error)"));
    Ok(json!({
        "content": [{"type": "text", "text": output.text}],
        "isError": output.is_error
    }))
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Source(&'a str),
    Path(&'a str),
}

/// A program on disk: what was asked for, or a private copy of the text that was sent.
struct Program {
    /// The name reports give it.
    name: String,
    source_path: PathBuf,
    project_root: PathBuf,
    /// Holds the copy until the call ends; Some when the program is text that was sent.
    scratch: Option<ScratchDir>,
}

fn program(input: Input<'_>) -> Result<Program, String> {
    match input {
        Input::Source(source) => {
            let scratch = ScratchDir::create()?;
            let root = scratch.path().to_path_buf();
            let source_path = root.join("main.gu");
            std::fs::write(&source_path, source)
                .map_err(|error| format!("cannot write the source: {error}"))?;
            Ok(Program {
                name: "<source>".to_owned(),
                source_path,
                project_root: root,
                scratch: Some(scratch),
            })
        }
        Input::Path(path) => {
            if !Path::new(path).exists() {
                return Err(format!("no such file or directory: {path}"));
            }
            let (source_path, project_root) = crate::resolve_target(path)?;
            Ok(Program {
                name: source_path.to_string_lossy().into_owned(),
                source_path,
                project_root,
                scratch: None,
            })
        }
    }
}

/// The `guion_diagnostic` report, naming the program as the caller knows it.
fn diagnostic(program: &Program, error: &guion_model::Diagnostic) -> String {
    let mut report = crate::render_diagnostic_json(&program.name, error);
    if program.scratch.is_some() && report["diagnostic"]["source"] == "main.gu" {
        report["diagnostic"]["source"] = json!(program.name);
    }
    if program.scratch.is_some() {
        for other in report["others"].as_array_mut().into_iter().flatten() {
            if other["source"] == "main.gu" {
                other["source"] = json!(program.name);
            }
        }
    }
    report.to_string()
}

fn check(input: Input<'_>) -> Output {
    let program = match program(input) {
        Ok(program) => program,
        Err(message) => return Output::failed(message),
    };
    let path = program.source_path.to_string_lossy().into_owned();
    if let Err(message) = refresh(&program.project_root) {
        return Output::failed(message);
    }
    let artifact = match crate::compile_project(&program.source_path, &program.project_root) {
        Ok(artifact) => artifact,
        Err(error) => return Output::done(diagnostic(&program, &error)),
    };
    if let Err(message) =
        crate::enforce_approved_package_effects(&path, &program.project_root, &artifact)
    {
        return Output::failed(message);
    }
    let (writes_files, host_calls) = crate::check_facts(&path, &artifact, &program.project_root);
    let report = crate::check_report(&program.name, &artifact, writes_files, &host_calls);
    match crate::check_library(&path, &artifact, &program.project_root) {
        Ok(Some(library)) if !library.errors.is_empty() => {
            Output::failed(library.errors.join("\n"))
        }
        Ok(Some(library)) if !library.warnings.is_empty() => Output::done(format!(
            "{report}\n{}",
            library
                .warnings
                .iter()
                .map(|warning| format!("warning: {warning}"))
                .collect::<Vec<_>>()
                .join("\n")
        )),
        Ok(_) => Output::done(report.to_string()),
        Err(message) => Output::failed(message),
    }
}

/// What `guion check` does first in a project: brings edited path dependencies up to date.
fn refresh(project_root: &Path) -> Result<(), String> {
    if !crate::project_manifest_path(project_root).is_file() {
        return Ok(());
    }
    for line in crate::native_packages::refresh_stale_path_dependencies(project_root, None)? {
        eprintln!("{line}");
    }
    Ok(())
}

fn fmt(input: Input<'_>) -> Output {
    let program = match program(input) {
        Ok(program) => program,
        Err(message) => return Output::failed(message),
    };
    let path = program.source_path.to_string_lossy().into_owned();
    if path.ends_with(".gut") {
        return Output::failed("templates are not formatted");
    }
    let source = match std::fs::read_to_string(&program.source_path) {
        Ok(source) => source,
        Err(error) => return Output::failed(format!("cannot read {path}: {error}")),
    };
    if crate::templates::is_generated(&source) {
        return Output::failed("this file is generated from a template and is not formatted");
    }
    match crate::compile_module(&program.source_path, &program.project_root) {
        Ok(()) => Output::done(crate::format_source(&source)),
        Err(error) => Output::failed(diagnostic(&program, &error)),
    }
}

fn inspect(path: &str) -> Output {
    let program = match program(Input::Path(path)) {
        Ok(program) => program,
        Err(message) => return Output::failed(message),
    };
    let path = program.source_path.to_string_lossy().into_owned();
    let bytes = match std::fs::read(&program.source_path) {
        Ok(bytes) => bytes,
        Err(error) => return Output::failed(format!("cannot read {path}: {error}")),
    };
    let artifact = if path.ends_with(".gub") || bytes.starts_with(b"VRTA") {
        match guion_model::Artifact::from_bytes(&bytes) {
            Ok(artifact) => artifact,
            Err(error) => {
                return Output::failed(format!("{path}: error[{}]: {}", error.code, error.message))
            }
        }
    } else {
        match crate::compile_project(&program.source_path, &program.project_root) {
            Ok(artifact) => artifact,
            Err(error) => return Output::failed(diagnostic(&program, &error)),
        }
    };
    Output::done(crate::inspect_report(&path, &artifact, &program.project_root).to_string())
}

/// The reference's headings outside code blocks: level, title and where the heading starts.
fn headings() -> Vec<(usize, &'static str, usize)> {
    headings_of(REFERENCE)
}

fn headings_of(text: &'static str) -> Vec<(usize, &'static str, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        if line.starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            let level = line.len() - line.trim_start_matches('#').len();
            if level > 0 {
                if let Some(title) = line[level..].strip_prefix(' ') {
                    found.push((level, title.trim(), at));
                }
            }
        }
        at += line.len();
    }
    found
}

/// The text under a heading, up to the next heading of the same or a higher level.
fn section(wanted: &str) -> Option<&'static str> {
    section_of(REFERENCE, wanted).or_else(|| section_of(CORE, wanted))
}

fn section_of(text: &'static str, wanted: &str) -> Option<&'static str> {
    let wanted = wanted.trim_start_matches('#').trim();
    let headings = headings_of(text);
    let index = headings
        .iter()
        .position(|(_, title, _)| title.eq_ignore_ascii_case(wanted))?;
    let (level, _, start) = headings[index];
    let end = headings[index + 1..]
        .iter()
        .find(|(other, _, _)| *other <= level)
        .map_or(text.len(), |(_, _, at)| *at);
    Some(&text[start..end])
}

fn reference(wanted: Option<&str>) -> Output {
    let Some(wanted) = wanted else {
        return Output::done(CORE);
    };
    if wanted == "full" {
        return Output::done(REFERENCE);
    }
    match section(wanted) {
        Some(text) => Output::done(text.trim_end()),
        None => Output::failed(format!(
            "the reference has no heading `{wanted}`; it has:\n{}",
            headings()
                .iter()
                .filter(|(level, _, _)| *level > 1)
                .map(|(level, title, _)| format!("{}{title}", "  ".repeat(level - 2)))
                .collect::<Vec<_>>()
                .join("\n")
        )),
    }
}

/// What `guion doc NAME` prints for a function or record that `guion_doc` can find.
pub(crate) fn doc_text(wanted: &str) -> Result<String, String> {
    let output = doc(Some(wanted));
    if output.is_error {
        Err(output.text)
    } else {
        Ok(output.text)
    }
}

fn doc(wanted: Option<&str>) -> Output {
    let modules = match crate::shipped_std_module_names() {
        Ok(modules) => modules,
        Err(message) => return Output::failed(message),
    };
    let listing = modules
        .iter()
        .map(|module| format!("std:{module}"))
        .collect::<Vec<_>>()
        .join("\n");
    let Some(wanted) = wanted else {
        return Output::done(format!("{listing}\n{}", syntax_topics::HOW_TO_LIST));
    };
    if wanted == "--syntax" {
        return Output::done(syntax_topics::listing());
    }
    let named = named_doc(wanted, modules, &listing);
    // What a word means in the language comes after the function, record or module of that name.
    match syntax_topics::text(wanted) {
        Some(syntax) if named.is_error => Output::done(syntax),
        Some(syntax) => Output::done(format!("{}\n\n{syntax}", named.text)),
        None => named,
    }
}

/// What `guion doc NAME` says of a module, or of a function, record or enum in one or built in.
fn named_doc(wanted: &str, modules: Vec<String>, listing: &str) -> Output {
    let bare = wanted.strip_prefix("std:").unwrap_or(wanted);
    let (module, symbol) = match bare.split_once('.') {
        Some((module, symbol)) => (Some(module), Some(symbol)),
        None if modules.iter().any(|module| module == bare) => (Some(bare), None),
        None if wanted.starts_with("std:") => (Some(bare), None),
        None => (None, Some(bare)),
    };
    if let Some(module) = module {
        if !modules.iter().any(|known| known == module) {
            return Output::failed(format!(
                "unknown standard-library module `std:{module}`; valid modules:\n{listing}"
            ));
        }
    }
    let Some(symbol) = symbol else {
        return match crate::std_module_report(bare) {
            Ok(report) => Output::done(crate::std_report_text(&report)),
            Err(message) => Output::failed(message),
        };
    };
    let searched = match module {
        Some(module) => vec![module.to_owned()],
        None => modules,
    };
    match symbol_lines(&searched, symbol) {
        Ok(lines) if !lines.is_empty() => Output::done(lines.join("\n")),
        Ok(_) => match module.is_none().then(|| builtin_line(symbol)).flatten() {
            Some(line) => Output::done(line),
            None => match crate::built_in_type_doc(symbol) {
                Some(text) => Output::done(text.to_owned()),
                None => Output::failed(format!(
                    "no function, record, enum or keyword named `{symbol}` was found; `guion doc --search {symbol}` looks for it in names and descriptions"
                )),
            },
        },
        Err(message) => Output::failed(message),
    }
}

/// The lines of each module's documentation that declare `symbol`.
fn symbol_lines(modules: &[String], symbol: &str) -> Result<Vec<String>, String> {
    let root = crate::compiler_driver::standard_library_root()
        .ok_or_else(|| "no standard-library root was found".to_owned())?;
    let mut lines = Vec::new();
    for module in modules {
        // Only a module whose text has the name is compiled.
        let path = crate::source_module_path(&root.join(module));
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read std:{module}: {error}"))?;
        let declared = text
            .lines()
            .any(|line| line.starts_with("pub ") && line.contains(symbol))
            || crate::enum_declarations(&text).iter().any(|(_, variants)| {
                variants
                    .iter()
                    .any(|variant| variant.split('(').next() == Some(symbol))
            });
        if !declared
            && !crate::lsp::module_builtins(module)
                .iter()
                .any(|builtin| builtin["name"] == symbol)
        {
            continue;
        }
        let mut report = crate::std_module_report(module)?;
        for kind in ["functions", "builtins", "records"] {
            if let Some(entries) = report[kind].as_array_mut() {
                entries.retain(|entry| entry["name"] == symbol);
            }
        }
        // An enum answers to its own name and to the name of a variant.
        if let Some(entries) = report["enums"].as_array_mut() {
            entries.retain(|entry| {
                entry["name"] == symbol
                    || entry["variants"].as_array().is_some_and(|variants| {
                        variants.iter().any(|variant| {
                            variant.as_str().and_then(|text| text.split('(').next()) == Some(symbol)
                        })
                    })
            });
        }
        let text = crate::std_report_text(&report);
        // The title, the summary when there is one, and how to import the module.
        let heading = 2 + usize::from(report["summary"].is_string());
        let mut import = None;
        for line in text.lines().skip(heading) {
            if line.starts_with(' ') || line.starts_with("make one: ") {
                lines.push(line.to_owned());
                continue;
            }
            // What the declaration before this one needs, below its description.
            lines.extend(import.take());
            lines.push(format!("std:{module}: {line}"));
            import = Some(if line.starts_with("built in: ") {
                "    no import needed".to_owned()
            } else {
                format!("    import \"std:{module}\"")
            });
        }
        lines.extend(import);
    }
    Ok(lines)
}

/// A builtin's signature as the reference lists it.
fn builtin_line(symbol: &str) -> Option<String> {
    let builtins = section("Builtin signatures")?;
    let found = builtins
        .lines()
        .filter(|line| {
            let line = line.trim_start_matches(['-', ' ', '`']);
            line.strip_prefix(symbol)
                .is_some_and(|rest| rest.starts_with(['(', '[']))
        })
        .collect::<Vec<_>>();
    (!found.is_empty()).then(|| format!("builtin:\n{}\n    no import needed", found.join("\n")))
}
