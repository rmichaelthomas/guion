//! `guion terms`: data terms written by the owner of some data, checked against what software
//! can do with it. See `docs/terms.md` and `docs/design-data-terms.md`.
//!
//! Every decision (validation, matching, outcomes, rendering) is made by the `terms` package,
//! written in Guion with no capabilities and run here under [`PortableHost`]: the browser page
//! runs the same compiled package. This file only reads files, builds a surface from a Guion
//! program, and signs.

use crate::{effects, grants};
use guion_model::{Artifact, ShareAcrossThreads, Span, Value};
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
    (
        "src/canonical.gu",
        include_str!("../../../packages/terms/src/canonical.gu"),
    ),
    (
        "src/diff.gu",
        include_str!("../../../packages/terms/src/diff.gu"),
    ),
    (
        "src/cutter.gu",
        include_str!("../../../packages/terms/src/cutter.gu"),
    ),
    (
        "src/explain.gu",
        include_str!("../../../packages/terms/src/explain.gu"),
    ),
];

/// Instructions one call into the checker may run. A 2,000-card Cutter catalog, the largest
/// fixture, uses well under a tenth of it (see docs/terms.md).
pub(crate) const STEP_BUDGET: u64 = 4_000_000_000;

const USAGE: &str = "\
usage: guion terms check [--json] [--strict] [--sign] --terms FILE
                         (PATH | --surface FILE | --cutter CATALOG --system NAME)
       guion terms validate [--json] FILE
       guion terms explain FILE
       guion terms rules FILE
       guion terms diff [--json] OLD NEW
       guion terms verify [--public-key HEX] FILE
       guion terms key";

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
        // The checker lives for the whole process and any thread may call it.
        artifact.share_across_threads();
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
/// `guion terms`. Exit 1 means the check found something; every error (a usage mistake, a file
/// that cannot be read, invalid terms) exits 2, so a script can tell the two apart.
pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    match run_command(args) {
        Ok(code) => Ok(code),
        Err(message) => {
            eprintln!("{message}");
            Ok(ExitCode::from(2))
        }
    }
}

fn run_command(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("validate") => validate(&args[1..]),
        Some("explain") => explain(&args[1..]),
        Some("rules") => rules(&args[1..]),
        Some("diff") => diff(&args[1..]),
        Some("verify") => verify(&args[1..]),
        Some("key") => key(&args[1..]),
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

/// `guion terms explain FILE`: the terms as plain sentences, one per rule.
fn explain(args: &[String]) -> Result<ExitCode, String> {
    let [file] = args else {
        return Err(format!("give one terms file\n{USAGE}"));
    };
    let terms = read_text(file, "terms file")?;
    let checker = Checker::get()?;
    if checker
        .call("validate", &[&terms])
        .map(|answer| answer.contains("\"ok\":true"))?
    {
        print!("{}", checker.call("explain", &[&terms])?);
        Ok(ExitCode::SUCCESS)
    } else {
        eprint!("{}", checker.call("explain", &[&terms])?);
        Ok(ExitCode::from(2))
    }
}

/// `guion terms rules FILE`: the rules as the JSON an application that embeds Guion gives to
/// `LabelRules::from_json`, so it needs no reader of terms of its own.
fn rules(args: &[String]) -> Result<ExitCode, String> {
    let [file] = args else {
        return Err(format!("give one terms file\n{USAGE}"));
    };
    println!("{}", rules_json(file)?);
    Ok(ExitCode::SUCCESS)
}

/// The rules of a terms file, read by the `terms` package; its problems as text otherwise.
fn rules_json(file: &str) -> Result<String, String> {
    let terms = read_text(file, "terms file")?;
    let checker = Checker::get()?;
    let answer = checker.call("rules_json", &[&terms])?;
    if parse_json(&answer)?["ok"] == false {
        return Err(checker
            .call("render_text", &[&answer])?
            .trim_end()
            .to_owned());
    }
    Ok(answer)
}

/// The rules `guion run --terms FILE` and `guion test --terms FILE` hold a program to.
pub(crate) fn run_rules(file: &str) -> Result<guion_runtime::LabelRules, String> {
    guion_runtime::LabelRules::from_json(&rules_json(file)?)
        .map_err(|error| format!("{file}: {error}"))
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
    sign: bool,
    terms: String,
    surface: Option<String>,
    program: Option<String>,
    cutter: Option<String>,
    system: Option<String>,
}

fn check_args(args: &[String]) -> Result<CheckArgs, String> {
    let mut parsed = CheckArgs {
        json: false,
        strict: false,
        sign: false,
        terms: String::new(),
        surface: None,
        program: None,
        cutter: None,
        system: None,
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
            "--sign" => parsed.sign = true,
            "--terms" => terms = Some(value()?),
            "--surface" => parsed.surface = Some(value()?),
            "--cutter" => parsed.cutter = Some(value()?),
            "--system" => parsed.system = Some(value()?),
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
    let sources = usize::from(parsed.surface.is_some())
        + usize::from(parsed.program.is_some())
        + usize::from(parsed.cutter.is_some());
    if sources != 1 {
        return Err(format!(
            "give one of PATH, --surface FILE or --cutter CATALOG\n{USAGE}"
        ));
    }
    if parsed.cutter.is_some() != parsed.system.is_some() {
        return Err(format!(
            "--cutter CATALOG and --system NAME go together: the system names the [systems.NAME] table of the terms\n{USAGE}"
        ));
    }
    Ok(parsed)
}

fn check(args: &[String]) -> Result<ExitCode, String> {
    let options = check_args(args)?;
    let terms = read_text(&options.terms, "terms file")?;
    let checker = Checker::get()?;
    let surface = if let Some(file) = &options.surface {
        read_text(file, "surface")?
    } else if let (Some(catalog), Some(system)) = (&options.cutter, &options.system) {
        let catalog = read_text(catalog, "Cutter catalog")?;
        let answer = checker.call("cutter_to_surface", &[&catalog, &terms, system])?;
        if parse_json(&answer)?["ok"] == false {
            return report_problems(&answer, options.json);
        }
        answer
    } else {
        program_surface(options.program.as_deref().unwrap_or_default())?
    };
    let answer = checker.call("check_json", &[&terms, &surface])?;
    let value = parse_json(&answer)?;
    if value["ok"] == false {
        return report_problems(&answer, options.json);
    }
    if options.sign {
        // The signed result is the document to keep, so it goes to stdout; the report goes
        // to stderr.
        let signed = sign_result(checker, &answer)?;
        println!("{signed}");
        eprint!("{}", checker.call("render_text", &[&signed])?);
    } else if options.json {
        println!("{answer}");
    } else {
        print!("{}", checker.call("render_text", &[&answer])?);
    }
    Ok(exit_status(&value, options.strict))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Where the signing key lives: `GUION_TERMS_KEY`, else `~/.config/guion/terms-key.pk8`.
fn key_path() -> Result<std::path::PathBuf, String> {
    if let Some(path) = std::env::var_os("GUION_TERMS_KEY") {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("set GUION_TERMS_KEY to the signing key's path (no home directory was found)")?;
    Ok(Path::new(&home).join(".config/guion/terms-key.pk8"))
}

/// The signing key, created (PKCS#8, readable only by its owner) on first use. The private key
/// is never printed.
fn signing_key() -> Result<ring::signature::Ed25519KeyPair, String> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let path = key_path()?;
    if !path.exists() {
        let document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .map_err(|_| "cannot generate a signing key".to_owned())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        write_private(&path, document.as_ref())?;
        let pair = Ed25519KeyPair::from_pkcs8(document.as_ref())
            .map_err(|_| "the new signing key does not load".to_owned())?;
        eprintln!(
            "created a signing key at {}\npublic key: {}",
            path.display(),
            hex(pair.public_key().as_ref())
        );
        return Ok(pair);
    }
    let bytes = fs::read(&path)
        .map_err(|error| format!("cannot read the signing key {}: {error}", path.display()))?;
    Ed25519KeyPair::from_pkcs8(&bytes)
        .map_err(|_| format!("{} is not an Ed25519 PKCS#8 key", path.display()))
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| format!("cannot create the signing key {}: {error}", path.display()))?;
    file.write_all(bytes)
        .map_err(|error| format!("cannot write the signing key {}: {error}", path.display()))
}

/// Windows has no 0600 mode; the key is written to the user's own profile (docs/known-issues.md).
#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("cannot create the signing key {}: {error}", path.display()))?;
    file.write_all(bytes)
        .map_err(|error| format!("cannot write the signing key {}: {error}", path.display()))
}

/// The signed form of a result: the package's canonical bytes of the result, signed with
/// Ed25519, wrapped and itself made canonical by the package.
fn sign_result(checker: &Checker, result: &str) -> Result<String, String> {
    use ring::signature::KeyPair;
    let payload = checker.call("canonical", &[result])?;
    let pair = signing_key()?;
    let signature = pair.sign(payload.as_bytes());
    let envelope = format!(
        "{{\"signed\":1,\"result\":{payload},\"signature\":{{\"alg\":\"ed25519\",\"public_key\":\"{}\",\"value\":\"{}\"}}}}",
        hex(pair.public_key().as_ref()),
        hex(signature.as_ref())
    );
    checker.call("canonical", &[&envelope])
}

fn key(args: &[String]) -> Result<ExitCode, String> {
    use ring::signature::KeyPair;
    if !args.is_empty() {
        return Err(USAGE.to_owned());
    }
    println!("{}", hex(signing_key()?.public_key().as_ref()));
    Ok(ExitCode::SUCCESS)
}

fn verify(args: &[String]) -> Result<ExitCode, String> {
    let mut expected = None;
    let mut file = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--public-key" => {
                index += 1;
                expected = Some(args.get(index).ok_or(USAGE)?.to_ascii_lowercase());
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option `{other}`\n{USAGE}"))
            }
            other => {
                if file.replace(other.to_owned()).is_some() {
                    return Err(USAGE.to_owned());
                }
            }
        }
        index += 1;
    }
    let file = file.ok_or(USAGE)?;
    let text = read_text(&file, "signed result")?;
    let checker = Checker::get()?;
    let answer = checker.call("signed_parts", &[&text])?;
    let parts = parse_json(&answer)?;
    if parts["ok"] != true {
        return report_problems(&answer, false);
    }
    let field = |name: &str| parts[name].as_str().unwrap_or_default().to_owned();
    let public_key = field("public_key").to_ascii_lowercase();
    if field("alg") != "ed25519" {
        println!(
            "{file}: does not verify: the signature algorithm is {}, not ed25519",
            field("alg")
        );
        return Ok(ExitCode::from(1));
    }
    let (Some(key_bytes), Some(signature)) = (unhex(&public_key), unhex(&field("value"))) else {
        println!("{file}: does not verify: the public key or signature is not hexadecimal");
        return Ok(ExitCode::from(1));
    };
    let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key_bytes);
    if key.verify(field("payload").as_bytes(), &signature).is_err() {
        println!("{file}: does not verify: the result is not what key {public_key} signed");
        return Ok(ExitCode::from(1));
    }
    if let Some(expected) = expected {
        if expected != public_key {
            println!("{file}: signed by key {public_key}, not the expected key {expected}");
            return Ok(ExitCode::from(1));
        }
    }
    println!("{file}: verified, signed by key {public_key}");
    Ok(ExitCode::SUCCESS)
}

fn diff(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|argument| argument == "--json");
    let files = args
        .iter()
        .filter(|argument| !argument.starts_with("--"))
        .collect::<Vec<_>>();
    let [old, new] = files.as_slice() else {
        return Err(USAGE.to_owned());
    };
    let old = read_text(old, "result")?;
    let new = read_text(new, "result")?;
    let checker = Checker::get()?;
    let answer = checker.call("diff_json", &[&old, &new])?;
    let value = parse_json(&answer)?;
    if value["ok"] == false {
        return report_problems(&answer, json);
    }
    if json {
        println!("{answer}");
    } else {
        print!("{}", checker.call("render_text", &[&answer])?);
    }
    Ok(if value["widening"] == true {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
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

pub(crate) use guion_vm_core::labels::span_text;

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
    // The root is resolved and an absolute path may not be: on Windows the two are then spelled
    // differently (`\\?\C:\...`), elsewhere they differ where the path goes through a link.
    let resolved = source_path
        .is_absolute()
        .then(|| source_path.canonicalize().ok())
        .flatten();
    let name = source_path
        .strip_prefix(&project_root)
        .ok()
        .or_else(|| resolved.as_deref()?.strip_prefix(&project_root).ok())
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

/// The surface of a Guion program: its flows when it declares labels, and the unlabelled
/// surface otherwise.
fn program_surface(path: &str) -> Result<String, String> {
    crate::flows::surface(&load_program(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2,000-card Cutter catalog, each card with three reaches and three relative imports,
    /// converts and checks far inside the step budget.
    #[test]
    fn a_two_thousand_card_catalog_fits_the_step_budget() {
        let mut terms = include_str!("../tests/fixtures/terms/youth_terms_systems.toml").to_owned();
        terms = terms.replace(
            "youth_record = [\"src/routes/participants.ts\"]",
            "youth_record = [\"src/m0.ts\", \"src/m1.ts\", \"src/m2.ts\"]",
        );
        let cards = (0..2000)
            .map(|index| {
                format!(
                    r#"{{"path":"src/m{index}.ts","imports":["./m{a}.js","./m{b}.js","hono"],"reach":[{{"kind":"fetch","target":"https://h{index}.example.org/","computed":false}},{{"kind":"show","target":"stderr","computed":false}},{{"kind":"kv","target":"CACHE","computed":false}}]}}"#,
                    a = (index + 1) % 2000,
                    b = (index + 2) % 2000
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let catalog =
            format!(r#"{{"format":2,"repo":"example/big","head":"abc","cards":[{cards}]}}"#);
        let checker = Checker::get().unwrap();
        let surface = checker
            .call("cutter_to_surface", &[&catalog, &terms, "records_app"])
            .unwrap();
        assert!(
            surface.starts_with(r#"{"flows":"#),
            "{}",
            &surface[..200.min(surface.len())]
        );
        let convert = checker
            .steps_for("cutter_to_surface", &[&catalog, &terms, "records_app"])
            .unwrap();
        let check = checker
            .steps_for("check_json", &[&terms, &surface])
            .unwrap();
        eprintln!("2,000 cards: {convert} steps to convert, {check} to check, of {STEP_BUDGET}");
        assert!(convert + check < STEP_BUDGET / 10, "{convert} + {check}");
    }

    /// The rules read by the package decide every case the same in the package and in the runtime,
    /// which is only given the list: labels, kinds, and places as they may be spelled.
    #[test]
    fn the_package_and_the_runtime_decide_alike() {
        const PLACES: [(&str, &str, &[&str]); 4] = [
            (
                "network.http",
                "host = \"records.example.org\"",
                &[
                    "records.example.org",
                    "https://Records.Example.org./a?b",
                    "http://records.example.org:8080/",
                    "https://records.example.org.evil.net/",
                    "https://user@records.example.org/",
                    "https://evil.net/records.example.org",
                    "",
                ],
            ),
            (
                "filesystem.write",
                "path = \"kept/report.csv\"",
                &["kept/report.csv", "report.csv"],
            ),
            (
                "process.spawn",
                "command = \"tee\"",
                &["tee", "/usr/bin/tee", "Tee"],
            ),
            ("output.write", "", &[""]),
        ];
        let checker = Checker::get().unwrap();
        let mut cases = 0;
        // Each of the four rules a kind can be named by is there or not, permitting or forbidding.
        for (kind, place, targets) in PLACES {
            let mut slots = vec![("youth_record", ""), ("*", "")];
            if !place.is_empty() {
                slots.extend([("youth_record", place), ("*", place)]);
            }
            for combination in 0..3usize.pow(slots.len() as u32) {
                let mut terms =
                    "[terms]\nformat = 1\nowner = \"Riverside\"\nversion = 1\n".to_owned();
                let mut left = combination;
                for (data, at) in &slots {
                    let table = ["", "permit", "forbid"][left % 3];
                    left /= 3;
                    if table.is_empty() {
                        continue;
                    }
                    let comma = if at.is_empty() { "" } else { ", " };
                    terms.push_str(&format!(
                        "\n[[{table}]]\ndata = \"{data}\"\nto = {{ kind = \"{kind}\"{comma}{at} }}\nbecause = \"{table} {data} {}\"\n",
                        if at.is_empty() { "anywhere" } else { "there" }
                    ));
                }
                let answer = checker.call("rules_json", &[&terms]).unwrap();
                let rules = guion_runtime::LabelRules::from_json(&answer).unwrap();
                for label in [Some("youth_record"), Some("medical"), None] {
                    for target in targets {
                        let data = label.map_or("null".to_owned(), |label| format!("\"{label}\""));
                        let surface = format!(
                            r#"{{"surface":1,"subject":{{"labels_tracked":true,"kind":"guion","name":"case","digest":"sha256:00"}},"flows":[{{"data":{data},"sink":{{"kind":"{kind}","target":"{target}","computed":false}},"confidence":"proven","path":["main"],"span":"main.gu:1:1"}}]}}"#
                        );
                        let checked = checker.call("check_json", &[&terms, &surface]).unwrap();
                        let checked = parse_json(&checked).unwrap();
                        let finding = &checked["findings"][0];
                        let package = (
                            finding["outcome"].as_str().unwrap().to_owned(),
                            finding["rule"]["because"].as_str().map(str::to_owned),
                        );
                        let runtime =
                            match rules.decide(label, kind, &mut |rule| rule.covers(target)) {
                                guion_vm_core::labels::Verdict::Allowed => ("permitted", None),
                                guion_vm_core::labels::Verdict::NotCovered => ("not_covered", None),
                                guion_vm_core::labels::Verdict::Forbidden(rule) => {
                                    ("forbidden", Some(rule.because.clone()))
                                }
                            };
                        assert_eq!(
                            package.0, runtime.0,
                            "{label:?} to {target}\n{terms}\n{checked}"
                        );
                        if runtime.1.is_some() {
                            assert_eq!(package.1, runtime.1, "{terms}");
                        }
                        cases += 1;
                    }
                }
            }
        }
        println!("cases: {cases}; differ: 0");
        assert!(cases > 1_000);
    }

    /// A check of 2,000 flows, each needing every rule, stays far inside the step budget.
    #[test]
    fn checking_two_thousand_flows_fits_the_step_budget() {
        let terms = include_str!("../tests/fixtures/terms/youth_terms.toml");
        let flows = (0..2000)
            .map(|index| {
                format!(
                    r#"{{"data":"youth_record","sink":{{"kind":"network.http","target":"host{index}.example.org","computed":false}},"confidence":"proven","path":["main"],"span":"main.gu:{index}:1"}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let surface = format!(
            r#"{{"surface":1,"subject":{{"kind":"guion","name":"big","digest":"sha256:00"}},"flows":[{flows}]}}"#
        );
        let steps = Checker::get()
            .unwrap()
            .steps_for("check_json", &[terms, &surface])
            .unwrap();
        eprintln!("2,000 flows: {steps} steps of {STEP_BUDGET}");
        assert!(steps < STEP_BUDGET / 10, "{steps}");
    }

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
