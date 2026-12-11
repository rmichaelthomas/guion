//! `guion terms`: data terms written by the owner of some data, checked against what software
//! can do with it. See `docs/terms.md` and `docs/design-data-terms.md`.
//!
//! Every decision (validation, matching, outcomes, rendering) is made by the `terms` package,
//! written in Guion with no capabilities and run here under [`PortableHost`]: the browser page
//! runs the same compiled package. This file only reads files, builds a surface from a Guion
//! program, and signs.

use crate::{effects, grants};
use guion_model::{Artifact, Span, Value};
use guion_vm_core::{PortableHost, VmLimits};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::ExitCode,
    sync::{Arc, OnceLock},
};

/// The package source, embedded so `guion terms` works from any directory.
const PACKAGE_FILES: &[(&str, &str)] = &[
    (
        "guion.toml",
        include_str!("../../../packages/terms/guion.toml"),
    ),
    (
        "src/lib.gu",
        include_str!("../../../packages/terms/src/lib.gu"),
    ),
    (
        "src/util.gu",
        include_str!("../../../packages/terms/src/util.gu"),
    ),
    (
        "src/terms.gu",
        include_str!("../../../packages/terms/src/terms.gu"),
    ),
    (
        "src/surface.gu",
        include_str!("../../../packages/terms/src/surface.gu"),
    ),
    (
        "src/check.gu",
        include_str!("../../../packages/terms/src/check.gu"),
    ),
    (
        "src/render.gu",
        include_str!("../../../packages/terms/src/render.gu"),
    ),
];

/// Instructions one call into the checker may run. A 2,000-card Cutter catalog, the largest
/// fixture, uses well under a tenth of it (see docs/terms.md).
pub(crate) const STEP_BUDGET: u64 = 4_000_000_000;

const USAGE: &str = "\
usage: guion terms check [--json] [--strict] --terms FILE (PATH | --surface FILE)
       guion terms validate [--json] FILE";

/// The compiled checker, built once per process.
pub(crate) struct Checker {
    artifact: Arc<Artifact>,
}

static CHECKER: OnceLock<Result<Checker, String>> = OnceLock::new();

impl Checker {
    pub(crate) fn get() -> Result<&'static Checker, String> {
        CHECKER
            .get_or_init(Checker::compile)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn compile() -> Result<Checker, String> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let root = std::env::temp_dir().join(format!("guion-terms-{}-{stamp}", std::process::id()));
        let result = Self::compile_in(&root);
        let _ = fs::remove_dir_all(&root);
        result
    }

    fn compile_in(root: &Path) -> Result<Checker, String> {
        for (name, text) in PACKAGE_FILES {
            let path = root.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot prepare the terms checker: {error}"))?;
            }
            fs::write(&path, text)
                .map_err(|error| format!("cannot prepare the terms checker: {error}"))?;
        }
        let stdlib = crate::compiler_driver::standard_library_root();
        let artifact = crate::compiler_driver::compile_project_with_roots(
            &root.join("src/lib.gu"),
            root,
            stdlib.as_deref(),
            &Default::default(),
        )
        .map_err(|diagnostic| {
            format!(
                "the terms checker did not compile: error[{}]: {}",
                diagnostic.code, diagnostic.message
            )
        })?;
        Ok(Checker {
            artifact: Arc::new(artifact),
        })
    }

    pub(crate) fn limits() -> VmLimits {
        VmLimits {
            max_text_bytes: 64 * 1024 * 1024,
            max_collection_items: 4_000_000,
            allocation_limit_bytes: 2 * 1024 * 1024 * 1024,
            ..VmLimits::default()
        }
    }

    /// Run one entry of the package with text arguments; its answer is text.
    pub(crate) fn call(&self, entry: &str, arguments: &[&str]) -> Result<String, String> {
        let mut host = PortableHost::new(Arc::clone(&self.artifact), Self::limits());
        let values = arguments
            .iter()
            .map(|argument| Value::Text((*argument).into()))
            .collect();
        let run = host.invoke(entry, values, STEP_BUDGET).map_err(|error| {
            format!(
                "the terms checker failed: error[{}]: {}",
                error.code, error.message
            )
        })?;
        match run.return_value {
            Value::Text(text) => Ok(text.as_ref().to_owned()),
            other => Err(format!("the terms checker returned {other:?}, not text")),
        }
    }

    #[cfg(test)]
    pub(crate) fn steps_for(&self, entry: &str, arguments: &[&str]) -> Result<u64, String> {
        let mut host = PortableHost::new(Arc::clone(&self.artifact), Self::limits());
        let values = arguments
            .iter()
            .map(|argument| Value::Text((*argument).into()))
            .collect();
        host.invoke(entry, values, STEP_BUDGET)
            .map(|run| run.steps)
            .map_err(|error| format!("error[{}]: {}", error.code, error.message))
    }
}

fn read_text(path: &str, what: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("cannot read the {what} {path}: {error}"))
}

fn parse_json(text: &str) -> Result<guion_json::Value, String> {
    guion_json::from_str(text)
        .map_err(|error| format!("the terms checker answered with bad JSON: {error}"))
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// `guion terms ...`.
pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("validate") => validate(&args[1..]),
        Some("--help" | "-h" | "help") | None => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!("unknown terms command `{other}`\n{USAGE}")),
    }
}

/// Invalid terms or surface: the package's problems, and exit status 2.
fn report_problems(answer: &str, json: bool) -> Result<ExitCode, String> {
    if json {
        println!("{answer}");
    } else {
        eprint!("{}", Checker::get()?.call("render_text", &[answer])?);
    }
    Ok(ExitCode::from(2))
}

fn validate(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|argument| argument == "--json");
    let files = args
        .iter()
        .filter(|argument| !argument.starts_with("--"))
        .collect::<Vec<_>>();
    let [file] = files.as_slice() else {
        return Err(USAGE.to_owned());
    };
    let terms = read_text(file, "terms file")?;
    let answer = Checker::get()?.call("validate", &[&terms])?;
    if parse_json(&answer)?["ok"] == true {
        if json {
            println!("{answer}");
        } else {
            println!("{file}: the terms are valid");
        }
        return Ok(ExitCode::SUCCESS);
    }
    report_problems(&answer, json).map(|_| ExitCode::from(1))
}

struct CheckArgs {
    json: bool,
    strict: bool,
    terms: String,
    surface: Option<String>,
    program: Option<String>,
}

fn check_args(args: &[String]) -> Result<CheckArgs, String> {
    let mut parsed = CheckArgs {
        json: false,
        strict: false,
        terms: String::new(),
        surface: None,
        program: None,
    };
    let mut terms = None;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        let mut value = || {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{argument} needs a value\n{USAGE}"))
        };
        match argument {
            "--json" => parsed.json = true,
            "--strict" => parsed.strict = true,
            "--terms" => terms = Some(value()?),
            "--surface" => parsed.surface = Some(value()?),
            other if other.starts_with("--") => {
                return Err(format!("unknown option `{other}`\n{USAGE}"))
            }
            other => {
                if parsed.program.replace(other.to_owned()).is_some() {
                    return Err(USAGE.to_owned());
                }
            }
        }
        index += 1;
    }
    parsed.terms = terms.ok_or_else(|| format!("--terms FILE is required\n{USAGE}"))?;
    let sources = usize::from(parsed.surface.is_some()) + usize::from(parsed.program.is_some());
    if sources != 1 {
        return Err(format!("give one of PATH or --surface FILE\n{USAGE}"));
    }
    Ok(parsed)
}

fn check(args: &[String]) -> Result<ExitCode, String> {
    let options = check_args(args)?;
    let terms = read_text(&options.terms, "terms file")?;
    let surface = if let Some(file) = &options.surface {
        read_text(file, "surface")?
    } else {
        program_surface(options.program.as_deref().unwrap_or_default())?
    };
    let checker = Checker::get()?;
    let answer = checker.call("check_json", &[&terms, &surface])?;
    let value = parse_json(&answer)?;
    if value["ok"] == false {
        return report_problems(&answer, options.json);
    }
    if options.json {
        println!("{answer}");
    } else {
        print!("{}", checker.call("render_text", &[&answer])?);
    }
    Ok(exit_status(&value, options.strict))
}

/// 1 when anything is forbidden or not covered, and with `--strict` when anything cannot be told.
fn exit_status(result: &guion_json::Value, strict: bool) -> ExitCode {
    let count = |outcome: &str| result["counts"][outcome].as_i64().unwrap_or(0);
    let failing =
        count("forbidden") + count("not_covered") + if strict { count("cannot_tell") } else { 0 };
    if failing > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `file:line:column` of a span, with the source name the artifact records.
pub(crate) fn span_text(artifact: &Artifact, span: Span) -> String {
    let source = artifact
        .sources
        .get(span.source_id as usize)
        .map(String::as_str)
        .unwrap_or("?");
    format!("{source}:{}:{}", span.line, span.column)
}

/// The program a PATH names, compiled (or decoded), with the name and digest it is known by.
pub(crate) struct Program {
    pub(crate) artifact: Artifact,
    pub(crate) name: String,
    pub(crate) digest: String,
    pub(crate) inspected: guion_json::Value,
}

pub(crate) fn load_program(path: &str) -> Result<Program, String> {
    let (source_path, project_root) = crate::resolve_target(path)?;
    let bytes = fs::read(&source_path)
        .map_err(|error| format!("cannot read {}: {error}", source_path.display()))?;
    let is_artifact = path.ends_with(".gub") || bytes.starts_with(b"VRTA");
    let artifact = if is_artifact {
        Artifact::from_bytes(&bytes)
            .map_err(|error| format!("{path}: error[{}]: {}", error.code, error.message))?
    } else {
        crate::compile_project(&source_path, &project_root)
            .map_err(|error| crate::render_diagnostic(path, &error))?
    };
    let name = source_path
        .strip_prefix(&project_root)
        .unwrap_or(&source_path)
        .to_string_lossy()
        .replace('\\', "/");
    let digest = sha256(
        &artifact
            .to_bytes()
            .map_err(|error| format!("{path}: error[{}]: {}", error.code, error.message))?,
    );
    let inspected = crate::inspection_report(path, &artifact, &project_root, is_artifact);
    Ok(Program {
        artifact,
        name,
        digest,
        inspected,
    })
}

/// The kinds whose flows have a target; a flow of one of these with no literal target is
/// `computed`. Every other kind has no target at all.
pub(crate) fn kind_has_target(kind: &str) -> bool {
    matches!(
        kind,
        "network.http"
            | "network.socket"
            | "filesystem.read"
            | "filesystem.write"
            | "process.spawn"
            | "process.environment"
            | "host.call"
    )
}

fn need_kinds(kind: &str) -> &'static [grants::NeedKind] {
    use grants::NeedKind;
    match kind {
        "network.http" => &[NeedKind::Fetch],
        "network.socket" => &[NeedKind::Connect, NeedKind::Listen],
        "process.spawn" => &[NeedKind::Run],
        "process.environment" => &[NeedKind::Environment],
        "host.call" => &[NeedKind::HostCall],
        _ => &[],
    }
}

pub(crate) fn surface_json(
    subject_kind: &str,
    name: &str,
    digest: &str,
    flows: Vec<guion_json::Value>,
) -> String {
    guion_json::json!({
        "surface": 1,
        "subject": {"kind": subject_kind, "name": name, "digest": digest},
        "flows": flows,
    })
    .to_string()
}

pub(crate) fn flow_json(
    data: Option<&str>,
    kind: &str,
    target: Option<&str>,
    confidence: &str,
    path: &[String],
    span: &str,
) -> guion_json::Value {
    let computed = target.is_none() && kind_has_target(kind);
    guion_json::json!({
        "data": data,
        "sink": {"kind": kind, "target": target.unwrap_or(""), "computed": computed},
        "confidence": confidence,
        "path": path,
        "span": span,
    })
}

/// The surface of a program that declares no labels: one flow per effect of each
/// entry-reachable function, carrying no label, with the literal targets `inspect --grants`
/// finds and `computed` targets otherwise.
pub(crate) fn unlabelled_surface(program: &Program) -> String {
    let artifact = &program.artifact;
    let needs = grants::needs_by_function(artifact, &program.inspected);
    let mut flows = BTreeSet::new();
    for (index, function) in artifact.functions.iter().enumerate() {
        let entry = &program.inspected["functions"][function.name.as_str()];
        if entry["entry_reachable"] != true {
            continue;
        }
        let mut first_span = std::collections::BTreeMap::<&str, Span>::new();
        for instruction in &function.code {
            for kind in effects::op_effects(&instruction.op) {
                first_span.entry(kind).or_insert(instruction.span);
            }
        }
        for (kind, span) in first_span {
            let targets = needs
                .iter()
                .filter(|(function_index, need)| {
                    *function_index == index && need_kinds(kind).contains(&need.kind)
                })
                .map(|(_, need)| need.target.clone())
                .collect::<BTreeSet<_>>();
            let targets = if targets.is_empty() || !kind_has_target(kind) {
                BTreeSet::from([None])
            } else {
                targets
            };
            for target in targets {
                flows.insert(
                    flow_json(
                        None,
                        kind,
                        target.as_deref(),
                        "proven",
                        std::slice::from_ref(&function.name),
                        &span_text(artifact, span),
                    )
                    .to_string(),
                );
            }
        }
    }
    let flows = flows
        .into_iter()
        .map(|flow| guion_json::from_str(&flow).expect("a flow just written"))
        .collect();
    surface_json("guion", &program.name, &program.digest, flows)
}

fn program_surface(path: &str) -> Result<String, String> {
    let program = load_program(path)?;
    Ok(unlabelled_surface(&program))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Invariant: the kinds the checker accepts are exactly the kinds the inspector reports.
    #[test]
    fn the_package_knows_every_effect_string_the_inspector_reports() {
        let answer = Checker::get().unwrap().call("effect_kinds", &[]).unwrap();
        let listed = parse_json(&answer).unwrap();
        let listed = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|kind| kind.as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(listed, effects::EFFECT_KINDS);
    }

    #[test]
    fn the_package_reports_this_guion_version() {
        let lib = PACKAGE_FILES
            .iter()
            .find(|(name, _)| *name == "src/lib.gu")
            .unwrap()
            .1;
        assert!(
            lib.contains(&format!("return \"{}\"", env!("CARGO_PKG_VERSION"))),
            "terms_guion_version() in packages/terms/src/lib.gu must be {}",
            env!("CARGO_PKG_VERSION")
        );
    }

    #[test]
    fn every_package_source_file_is_embedded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/terms/src");
        let mut on_disk = fs::read_dir(&root)
            .unwrap()
            .map(|entry| format!("src/{}", entry.unwrap().file_name().to_string_lossy()))
            .collect::<Vec<_>>();
        on_disk.sort();
        let mut embedded = PACKAGE_FILES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .filter(|name| name.starts_with("src/"))
            .collect::<Vec<_>>();
        embedded.sort();
        assert_eq!(embedded, on_disk);
    }
}
