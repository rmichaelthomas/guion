use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Component, Path},
    process::ExitCode,
    time::{Duration, Instant},
};
mod bytecode_ir;
mod compiler_driver;
#[cfg(feature = "python-interop")]
mod dependencies;
mod effects;
mod flows;
mod grants;
mod lsp;
mod manifest_edit;
mod mcp;
mod native_dependencies;
mod native_packages;
mod package_capabilities;
mod package_host;
mod package_name;
mod package_version;
mod pe;
mod pool_alloc;
mod prompt;
mod registry;
mod repl;
mod scratch;
mod source_run_cache;
mod syntax_topics;
mod templates;
mod terms;
mod web;

#[global_allocator]
static GLOBAL_ALLOCATOR: pool_alloc::PoolAllocator = pool_alloc::PoolAllocator;
use package_host::{slash_path, LAUNCHER_FILE, RUNTIME_FILE};

use guion_model::{Artifact, BuildMetadata, Op, ResourceLimits, Value};
use guion_runtime::{EffectKind, EffectOutcome, HostPolicy, Runtime};

fn main() -> ExitCode {
    // `allocation_limit_bytes` bounds the memory a program holds, measured by this binary's
    // allocator, rather than the total it ever allocates.
    guion_runtime::set_live_memory_probe(pool_alloc::held_by_program);
    // A worker thread hands the memory it freed to the others when its job ends.
    guion_runtime::set_thread_memory_release(pool_alloc::release_thread_memory);
    // What a machine-code call that gave up held leaves the process before the interpreter
    // makes it again.
    guion_runtime::set_freed_page_return(pool_alloc::return_freed_pages);
    let args = env::args().skip(1).collect();
    match execute(args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

const USAGE: &str = "usage: guion <new|check|fmt|lint|test|run|build|package|verify-package|add|sync|update|inspect|doc|terms|doctor|install|publish|yank|token|lsp|mcp|repl|cache> [path]";

const HELP: &str = "\
new        create a project (guion new <dir>, or --lib for a library); `guion new .` in a
           folder with files adds guion.toml and src/main.gu and changes nothing there
check      compile a source file or project and report problems without running it
fmt        format source (--check reports unformatted files)
lint       report unused imports and locals and unreachable statements
test       run the test_* functions of a file or project; no path or a directory runs its tests.gu
           (--filter TEXT runs the tests whose name contains it, --list names them)
           and then every tests_*.gu in name order; tests run in parallel (GUION_TEST_JOBS=N)
           and are reported in declaration order
run        run a source file, artifact or project; permissions such as --file-root,
           --allow-http-host and --allow-clock are granted with flags; in a terminal
           it asks once about what is missing (--no-prompt turns that off); --sealed
           runs with no access; --terms FILE stops it before labelled data goes where the
           data's owner did not permit; --record and --replay save and rerun from a tape
build      compile to an artifact
package    produce a distributable package; verify-package checks one
add        add a dependency; sync and update resolve and refresh them
inspect    print artifact and function metadata and the effects a program can have;
           --grants compares what a program needs with what guion.toml grants;
           --flows lists where labelled record fields can go
doc        print function, record and external signatures; `doc --search WORD` finds a name,
           `doc std:NAME` prints a standard-library module, `doc --all --json` all of them
           (`doc --list` is the long full list of modules); `doc match` explains a keyword,
           an operator, a literal or a type, and `doc --syntax` lists them
terms      check what a program can do with data against terms its owner wrote
           (guion terms check|validate; `guion run --terms` holds a run to them;
           see docs/terms.md)
doctor     report the current host and enabled profile
lsp        language server for editors, over standard input and output
mcp        server for coding agents (Model Context Protocol) over standard input and output:
           the agent reference, doc, check, fmt and inspect; it runs no program
repl       interactive prompt; takes the same permission flags as run
install    install a library package
publish    publish a package to a registry; yank withdraws a version; token manages publisher tokens
cache      guion cache clean [project] removes the compiled-source cache
--version  print the version

Programs run with no permissions until you grant them. See docs/getting-started.md.";

fn execute(args: Vec<String>) -> Result<ExitCode, String> {
    if args.first().is_some_and(|command| command == "cache") {
        return execute_cache_command(&args);
    }
    if args.first().is_some_and(|command| command == "lsp") {
        lsp::run_stdio();
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|command| command == "repl") {
        return repl::run(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "terms") {
        return terms::run(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "inspect")
        && args.iter().any(|argument| argument == "--flows")
    {
        return flows::inspect(&args[1..]);
    }
    if let Some(command) = args.first() {
        if args[1..]
            .first()
            .is_some_and(|argument| argument == "--help" || argument == "-h")
        {
            if let Some(help) = command_help(command) {
                println!("{help}");
                return Ok(ExitCode::SUCCESS);
            }
        }
        if command == "help" {
            if let Some(help) = args.get(1).and_then(|name| command_help(name)) {
                println!("{help}");
                return Ok(ExitCode::SUCCESS);
            }
        }
        if command == "test" {
            return test_command(&args[1..]);
        }
        if command == "mcp" {
            if args.len() > 1 {
                return Err("usage: guion mcp".into());
            }
            mcp::run_stdio()?;
            return Ok(ExitCode::SUCCESS);
        }
    }
    let phase_timings_enabled = env::var_os("GUION_PHASE_TIMINGS").is_some();
    let cli_started = phase_timings_enabled.then(Instant::now);
    let runtime_profile_setting = env::var_os("GUION_RUNTIME_PROFILE");
    let runtime_profile_enabled = runtime_profile_setting.is_some();
    let runtime_profile_sampled =
        runtime_profile_setting.as_deref() == Some(std::ffi::OsStr::new("sampled"));
    let Some(command) = args.first().map(String::as_str) else {
        return Err(USAGE.into());
    };
    if matches!(command, "--help" | "-h" | "help") {
        println!("{USAGE}\n\n{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if command == "--version" || command == "version" {
        println!(
            "guion {} (artifact format {}, timezone data {})",
            env!("CARGO_PKG_VERSION"),
            guion_model::Artifact::CURRENT_VERSION,
            guion_runtime::stdlib_services::IANA_TZDB_VERSION
        );
        return Ok(ExitCode::SUCCESS);
    }
    if command == "assemble-ir" {
        let Some(input) = args.get(1) else {
            return Err("usage: guion assemble-ir <input.gui.json> --output <output.gub>".into());
        };
        let output = args
            .iter()
            .position(|argument| argument == "--output" || argument == "-o")
            .and_then(|index| args.get(index + 1))
            .ok_or("usage: guion assemble-ir <input.gui.json> --output <output.gub>")?;
        bytecode_ir::assemble_file(input, output)?;
        println!("assembled {input} -> {output}");
        return Ok(ExitCode::SUCCESS);
    }
    if command == "doctor" {
        if args.iter().any(|argument| argument == "--json") {
            println!("{}", python_doctor_report());
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(feature = "python-interop")]
        let python = env::var_os("GUION_PYTHON")
            .map(|path| {
                format!(
                    "explicit interpreter: {}",
                    std::path::PathBuf::from(path).display()
                )
            })
            .unwrap_or_else(|| "not configured (set GUION_PYTHON to opt in)".into());
        #[cfg(not(feature = "python-interop"))]
        let python = "disabled (rebuild with --features python-interop to enable)";
        println!(
            "Guion {}\nHost: {}-{}\nPython sidecar: {python}\n{}",
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH,
            python_doctor_status()
        );
        return Ok(ExitCode::SUCCESS);
    }
    if command == "run"
        && args[1..run_target_index(&args)]
            .iter()
            .any(|argument| argument == "--help" || argument == "-h")
    {
        println!("usage: guion run [--json] [--no-cache] [--no-prompt] [--sealed] [--keep-temp] [--file-root DIR] [--allow-http-host HOST] [--allow-clock] [--allow-command NAME] [--allow-connect HOST:PORT] [--allow-bind HOST:PORT] [--terms FILE] [--record TAPE | --replay TAPE | --replay-strict TAPE | --replay-changed TAPE] <source|artifact|project> [ARGS...]");
        return Ok(ExitCode::SUCCESS);
    }
    if command == "sync" {
        if args.iter().any(|argument| argument == "--locked") {
            let project = std::env::current_dir()
                .map_err(|error| format!("cannot inspect current directory: {error}"))?;
            if args.iter().any(|argument| argument == "--offline") {
                println!("{}", native_packages::sync_locked_offline(&project)?);
            } else {
                println!("{}", native_packages::sync_locked(&project)?);
            }
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(feature = "python-interop"))]
        {
            if !args.iter().any(|argument| argument == "--offline") {
                return Err("`guion sync` needs `--locked` in this build: `guion sync --locked` installs what guion.lock pins and `guion sync --locked --offline` checks the installed packages against it; to refresh dependencies from their sources, including edited path dependencies, run `guion update`".into());
            }
            let project = args
                .iter()
                .skip(1)
                .find(|argument| !argument.starts_with('-'))
                .map(Path::new)
                .map(Path::to_path_buf)
                .unwrap_or(
                    std::env::current_dir()
                        .map_err(|error| format!("cannot inspect current directory: {error}"))?,
                );
            println!("{}", native_packages::sync_locked_offline(&project)?);
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(feature = "python-interop")]
        {
            let update = args.iter().any(|argument| argument == "--update");
            let json_report = args.iter().any(|argument| argument == "--json");
            let Some(path) = args
                .iter()
                .skip(1)
                .find(|argument| argument.as_str() != "--update" && argument.as_str() != "--json")
            else {
                let message = "usage: guion sync [--json] [--update] <project>";
                if json_report {
                    print_sync_failure("E_SYNC_ARGUMENT", message);
                    return Ok(ExitCode::from(1));
                }
                return Err(message.into());
            };
            if !Path::new(path).is_dir() {
                let message = format!("project directory does not exist: {path}");
                if json_report {
                    print_sync_failure("E_PROJECT_NOT_FOUND", &message);
                    return Ok(ExitCode::from(1));
                }
                return Err(message);
            }
            let (_, root) = match resolve_target(path) {
                Ok(target) => target,
                Err(message) if json_report => {
                    print_sync_failure("E_SYNC_PROJECT", &message);
                    return Ok(ExitCode::from(1));
                }
                Err(message) => return Err(message),
            };
            match dependencies::sync(&root, update) {
                Ok(message) if json_report => {
                    let lock_path = project_lock_path(&root);
                    let bridge_lock = project_bridge_root(&root).join("uv.lock");
                    let lock_digest = file_sha256(&lock_path).ok();
                    let bridge_lock_digest = file_sha256(&bridge_lock).ok();
                    println!(
                        "{}",
                        guion_json::json!({
                            "schema_version": 1,
                            "kind": "guion_sync_report",
                            "status": "succeeded",
                            "project": root,
                            "updated": update,
                            "lock_sha256": lock_digest,
                            "bridge_lock_sha256": bridge_lock_digest,
                            "message": message,
                        })
                    );
                }
                Ok(message) => println!("{message}"),
                Err(error) if json_report => {
                    print_sync_failure(error.code, &error.message);
                    return Ok(ExitCode::from(1));
                }
                Err(error) => return Err(error.message),
            }
            return Ok(ExitCode::SUCCESS);
        }
    }
    if command == "new" {
        // Anything after `new` that looks like an option is never a directory name: `--help` and
        // `-h` print the usage, and any other option (a mistyped `--lib`, say) is refused, so
        // neither creates a folder named after it.
        const NEW_USAGE: &str = "usage: guion new <directory> | guion new --lib <directory>";
        let name_index = if args.get(1).is_some_and(|argument| argument == "--lib") {
            2
        } else {
            1
        };
        if args[1..]
            .iter()
            .any(|argument| argument == "--help" || argument == "-h")
        {
            println!("{NEW_USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(option) = args.get(name_index).filter(|name| name.starts_with('-')) {
            return Err(format!(
                "unknown option `{option}` for guion new\n{NEW_USAGE}"
            ));
        }
    }
    if command == "new" && args.get(1).is_some_and(|argument| argument == "--lib") {
        let Some(name) = args.get(2) else {
            return Err("usage: guion new --lib <directory>".into());
        };
        let root = std::path::Path::new(name);
        println!("{}", native_packages::create_library(root)?);
        return Ok(ExitCode::SUCCESS);
    }
    if command == "new" {
        let Some(name) = args.get(1) else {
            return Err("usage: guion new <directory> | guion new --lib <directory>".into());
        };
        let root = std::path::Path::new(name);
        println!("{}", create_project(root)?);
        return Ok(ExitCode::SUCCESS);
    }
    if command == "install" {
        let Some(package) = args.get(1) else {
            return Err("usage: guion install <package-directory> [--prefix DIRECTORY]".into());
        };
        let prefix = args
            .iter()
            .position(|argument| argument == "--prefix")
            .and_then(|index| args.get(index + 1))
            .map(Path::new)
            .map(Path::to_path_buf)
            .or_else(|| {
                env::var_os("HOME")
                    .or_else(|| cfg!(windows).then(|| env::var_os("USERPROFILE")).flatten())
                    .map(|home| Path::new(&home).join(".local"))
            })
            .ok_or("cannot determine install prefix; pass --prefix DIRECTORY")?;
        let executable = install_application(Path::new(package), &prefix)?;
        println!("installed application at {}", executable.display());
        return Ok(ExitCode::SUCCESS);
    }
    if command == "add" {
        let Some(name) = args.get(1) else {
            return Err(
                "usage: guion add NAME --path PATH | --url URL --version VERSION --sha256 HASH"
                    .into(),
            );
        };
        let project = std::env::current_dir()
            .map_err(|error| format!("cannot inspect current directory: {error}"))?;
        let path_index = args.iter().position(|argument| argument == "--path");
        if let Some(index) = path_index {
            let path = args.get(index + 1).ok_or("--path requires a directory")?;
            println!(
                "{}",
                native_packages::add_path(
                    &project,
                    name,
                    Path::new(path),
                    args.iter()
                        .any(|argument| argument == "--approve-capabilities")
                )?
            );
            return Ok(ExitCode::SUCCESS);
        }
        let get_option = |option: &str| {
            args.iter()
                .position(|argument| argument == option)
                .and_then(|index| args.get(index + 1))
        };
        if let (Some(url), Some(version), Some(sha256)) = (
            get_option("--url"),
            get_option("--version"),
            get_option("--sha256"),
        ) {
            println!(
                "{}",
                native_packages::add_url(
                    &project,
                    name,
                    url,
                    version,
                    sha256,
                    args.iter()
                        .any(|argument| argument == "--approve-capabilities")
                )?
            );
            return Ok(ExitCode::SUCCESS);
        }
        if get_option("--url").is_none() && get_option("--sha256").is_none() {
            println!(
                "{}",
                native_packages::add_from_registry(
                    &project,
                    name,
                    get_option("--version").map(String::as_str),
                    args.iter()
                        .any(|argument| argument == "--approve-capabilities")
                )?
            );
            return Ok(ExitCode::SUCCESS);
        }
        return Err(
            "usage: guion add NAME [--version REQUIREMENT] | --path PATH | --url URL --version VERSION --sha256 HASH".into(),
        );
    }
    if command == "publish" {
        let library = std::env::current_dir()
            .map_err(|error| format!("cannot inspect current directory: {error}"))?;
        let library = args
            .get(1)
            .filter(|argument| !argument.starts_with("--"))
            .map_or(library, std::path::PathBuf::from);
        println!("{}", native_packages::publish_library(&library)?);
        return Ok(ExitCode::SUCCESS);
    }
    if command == "yank" {
        let (Some(name), Some(version)) = (args.get(1), args.get(2)) else {
            return Err("usage: guion yank NAME VERSION [--undo]".into());
        };
        let project = std::env::current_dir()
            .map_err(|error| format!("cannot inspect current directory: {error}"))?;
        let undo = args.iter().any(|argument| argument == "--undo");
        println!(
            "{}",
            registry::Registry::configured(&project)?.set_yanked(name, version, !undo)?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if command == "token" {
        let rotate = match args.get(1).map(String::as_str) {
            Some("rotate") => true,
            Some("revoke") => false,
            _ => return Err("usage: guion token <rotate|revoke>".into()),
        };
        let project = std::env::current_dir()
            .map_err(|error| format!("cannot inspect current directory: {error}"))?;
        println!(
            "{}",
            registry::Registry::configured(&project)?.retire_token(rotate)?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if command == "update" {
        let project = std::env::current_dir()
            .map_err(|error| format!("cannot inspect current directory: {error}"))?;
        println!(
            "{}",
            native_packages::update_paths(
                &project,
                args.iter()
                    .any(|argument| argument == "--approve-capabilities")
            )?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if command == "package" {
        if args.iter().any(|argument| argument == "--library") {
            let source = args
                .iter()
                .position(|argument| argument == "--library")
                .and_then(|index| args.get(index + 1))
                .ok_or("usage: guion package --library <source-dir> --output <directory>")?;
            let output = args
                .iter()
                .position(|argument| argument == "--output" || argument == "-o")
                .and_then(|index| args.get(index + 1))
                .ok_or("library package output directory is missing")?;
            let digest = native_packages::package_library(Path::new(source), Path::new(output))?;
            println!("packaged native library {} ({digest})", output);
            return Ok(ExitCode::SUCCESS);
        }
        let json_package = args.iter().any(|argument| argument == "--json");
        let project_index = if args.get(1).is_some_and(|argument| argument == "--json") {
            2
        } else {
            1
        };
        let Some(project) = args.get(project_index) else {
            let message = "usage: guion package [--json] <project-dir> [--output <directory>]";
            if json_package {
                print_cli_diagnostic("E_PACKAGE_ARGUMENT", message);
                return Ok(ExitCode::from(1));
            }
            return Err(message.into());
        };
        let project_path = std::path::Path::new(project);
        if !project_path.is_dir() {
            if json_package {
                print_cli_diagnostic(
                    "E_PROJECT_NOT_FOUND",
                    &format!("project directory does not exist: {project}"),
                );
                return Ok(ExitCode::from(1));
            }
            return Err("guion package requires a project directory".into());
        }
        let (_, root) = match resolve_target(project) {
            Ok(target) => target,
            Err(message) if json_package => {
                print_cli_diagnostic("E_PACKAGE_PROJECT", &message);
                return Ok(ExitCode::from(1));
            }
            Err(message) => return Err(message),
        };
        let output = if let Some(index) = args
            .iter()
            .position(|argument| argument == "--output" || argument == "-o")
        {
            let Some(output) = args.get(index + 1) else {
                let message = "package output directory is missing";
                if json_package {
                    print_cli_diagnostic("E_PACKAGE_ARGUMENT", message);
                    return Ok(ExitCode::from(1));
                }
                return Err(message.into());
            };
            std::path::PathBuf::from(output)
        } else {
            root.join("dist").join(project_name(&root))
        };
        if let Err(message) = package_project(&root, &output) {
            if json_package {
                if message.starts_with("package output already exists:") {
                    print_cli_diagnostic("E_PACKAGE_OUTPUT_EXISTS", &message);
                } else {
                    println!("{}", package_failure_diagnostic(&message));
                }
                return Ok(ExitCode::from(1));
            }
            return Err(message);
        }
        if json_package {
            let metadata_path = output.join("PACKAGE.json");
            let metadata_bytes = fs::read(&metadata_path).map_err(|error| {
                format!(
                    "cannot read package metadata {}: {error}",
                    metadata_path.display()
                )
            })?;
            let metadata: guion_json::Value = guion_json::from_slice(&metadata_bytes)
                .map_err(|error| format!("invalid package metadata: {error}"))?;
            println!(
                "{}",
                guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_package_report",
                    "status": "packaged",
                    "directory": output,
                    "package_schema_version": metadata["schema_version"],
                    "target": metadata["target"],
                    "artifact_sha256": metadata["artifact_sha256"],
                    "package_metadata_sha256": format!("{:x}", Sha256::digest(&metadata_bytes)),
                    "resource_count": metadata["resources"].as_array().map_or(0, Vec::len),
                    "python_runtime_included": !metadata["python_runtime"].is_null(),
                })
            );
        } else {
            println!("packaged {}", output.display());
        }
        return Ok(ExitCode::SUCCESS);
    }
    if command == "verify-package" {
        let json_verification = args.iter().any(|argument| argument == "--json");
        let positional: Vec<&String> = args[1..]
            .iter()
            .filter(|argument| !argument.starts_with("--"))
            .collect();
        if positional.len() >= 2 {
            // `NAME VERSION` checks a published release against the registry; `ARCHIVE NAME
            // VERSION` checks archive bytes already on disk against the same record.
            let (archive, name, version) = match positional.as_slice() {
                [name, version] => (None, name, version),
                [archive, name, version] => (Some(archive), name, version),
                _ => {
                    return Err(
                        "usage: guion verify-package [--json] <package-directory> | [--json] [ARCHIVE] NAME VERSION"
                            .into(),
                    )
                }
            };
            let project = std::env::current_dir()
                .map_err(|error| format!("cannot inspect current directory: {error}"))?;
            let outcome = (|| {
                let bytes = match archive {
                    Some(path) => {
                        Some(fs::read(path).map_err(|error| registry::VerifyFailure {
                            code: "E_PACKAGE_ARCHIVE",
                            message: format!("cannot read {path}: {error}"),
                        })?)
                    }
                    None => None,
                };
                registry::Registry::configured(&project)
                    .map_err(|message| registry::VerifyFailure {
                        code: "E_PACKAGE_REGISTRY",
                        message,
                    })?
                    .verify_release(name, version, bytes)
            })();
            return match outcome {
                Ok(report) => {
                    if json_verification {
                        println!(
                            "{}",
                            guion_json::json!({
                                "schema_version": 1,
                                "kind": "guion_package_release_verification",
                                "status": "verified",
                                "name": name,
                                "version": version,
                                "sha256": report.sha256,
                                "log_seq": report.log_seq,
                                "key_id": report.key_id,
                            })
                        );
                    } else {
                        println!(
                            "verified {name} {version}: archive {}, log entry {} signed",
                            report.sha256, report.log_seq
                        );
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(failure) if json_verification => {
                    print_cli_diagnostic(failure.code, &failure.message);
                    Ok(ExitCode::from(1))
                }
                Err(failure) => Err(format!("{}: {}", failure.code, failure.message)),
            };
        }
        let path_index = if args.get(1).is_some_and(|argument| argument == "--json") {
            2
        } else {
            1
        };
        let Some(path) = args.get(path_index) else {
            let message = "usage: guion verify-package [--json] <package-directory>";
            if json_verification {
                print_cli_diagnostic("E_PACKAGE_ARGUMENT", message);
                return Ok(ExitCode::from(1));
            }
            return Err(message.into());
        };
        if let Err(message) = verify_package(Path::new(path)) {
            if json_verification {
                print_cli_diagnostic("E_PACKAGE_VERIFY_FAILED", &message);
                return Ok(ExitCode::from(1));
            }
            return Err(message);
        }
        if json_verification {
            let metadata_bytes = fs::read(Path::new(path).join("PACKAGE.json"))
                .map_err(|error| format!("cannot read package metadata: {error}"))?;
            let metadata: guion_json::Value = guion_json::from_slice(&metadata_bytes)
                .map_err(|error| format!("invalid package metadata: {error}"))?;
            println!(
                "{}",
                guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_package_verification_report",
                    "status": "verified",
                    "directory": path,
                    "package_schema_version": metadata["schema_version"],
                    "target": metadata["target"],
                    "package_metadata_sha256": format!("{:x}", Sha256::digest(&metadata_bytes)),
                })
            );
        } else {
            println!("verified package {}", Path::new(path).display());
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !["check", "fmt", "lint", "run", "build", "inspect", "doc"].contains(&command) {
        return Err(format!("unknown command `{command}`\n{USAGE}"));
    }
    if command == "doc"
        && args[1..].iter().any(|arg| {
            arg == "--all"
                || arg == "--list"
                || arg == "--search"
                || arg == "--syntax"
                || (arg.starts_with("std:") && !arg.contains('.'))
        })
    {
        return doc_standard_library(&args[1..]);
    }
    if command == "doc" {
        if let Some(said) = doc_by_name(&args[1..])? {
            println!("{said}");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let mut json_run = false;
    let mut no_source_cache = false;
    let mut no_prompt = false;
    let mut sealed = false;
    let mut keep_temp = false;
    let mut file_root_overrides = Vec::new();
    let mut http_host_overrides = Vec::new();
    let mut clock_override = false;
    let mut command_overrides = Vec::new();
    let mut socket_overrides: Vec<String> = Vec::new();
    let mut tape_record: Option<String> = None;
    let mut tape_replay: Option<String> = None;
    let mut tape_replay_changed = false;
    let mut tape_replay_strict = false;
    let mut terms_file: Option<String> = None;
    let json_inspect = command == "inspect" && args.iter().any(|argument| argument == "--json");
    let json_doc = command == "doc" && args.iter().any(|argument| argument == "--json");
    let json_build = command == "build" && args.iter().any(|argument| argument == "--json");
    let json_lint = command == "lint" && args.iter().any(|argument| argument == "--json");
    let json_check = command == "check" && args.iter().any(|argument| argument == "--json");
    let path_index = if command == "run" {
        let mut index = 1;
        while let Some(argument) = args.get(index).map(String::as_str) {
            match argument {
                "--json" if !json_run => {
                    json_run = true;
                    index += 1;
                }
                "--no-cache" => {
                    no_source_cache = true;
                    index += 1;
                }
                "--no-prompt" => {
                    no_prompt = true;
                    index += 1;
                }
                "--sealed" => {
                    sealed = true;
                    index += 1;
                }
                "--keep-temp" => {
                    keep_temp = true;
                    index += 1;
                }
                "--file-root" => {
                    let Some(root) = args.get(index + 1) else {
                        return Err("usage: guion run [--json] [--file-root DIR] <source|artifact|project> [ARGS...]".into());
                    };
                    file_root_overrides.push(root.clone());
                    index += 2;
                }
                "--allow-http-host" => {
                    let Some(host) = args.get(index + 1) else {
                        return Err("usage: guion run [--json] [--file-root DIR] [--allow-http-host HOST] [--allow-clock] <source|artifact|project> [ARGS...]".into());
                    };
                    http_host_overrides.push(host.clone());
                    index += 2;
                }
                "--allow-clock" => {
                    clock_override = true;
                    index += 1;
                }
                "--allow-connect" | "--allow-bind" => {
                    let Some(entry) = args.get(index + 1) else {
                        return Err(format!("usage: guion run [{argument} HOST:PORT] <source|artifact|project> [ARGS...]"));
                    };
                    validate_socket_entry(entry)?;
                    socket_overrides.push(format!("{}={entry}", &argument[8..]));
                    index += 2;
                }
                "--record" | "--replay" | "--replay-strict" | "--replay-changed" => {
                    let Some(file) = args.get(index + 1) else {
                        return Err(format!("usage: guion run [{argument} TAPE] <source|artifact|project> [ARGS...]"));
                    };
                    if argument == "--record" {
                        tape_record = Some(file.clone());
                    } else {
                        tape_replay = Some(file.clone());
                        tape_replay_changed = argument == "--replay-changed";
                        tape_replay_strict = argument == "--replay-strict";
                    }
                    index += 2;
                }
                "--terms" => {
                    let Some(file) = args.get(index + 1) else {
                        return Err(
                            "usage: guion run [--terms FILE] <source|artifact|project> [ARGS...]"
                                .into(),
                        );
                    };
                    if terms_file.replace(file.clone()).is_some() {
                        return Err(
                            "`--terms` is given once: a run is held to one terms file".into()
                        );
                    }
                    index += 2;
                }
                "--allow-command" => {
                    let Some(name) = args.get(index + 1) else {
                        return Err("usage: guion run [--allow-command NAME] <source|artifact|project> [ARGS...]".into());
                    };
                    command_overrides.push(name.clone());
                    index += 2;
                }
                _ => break,
            }
        }
        index
    } else {
        named_path_index(command, &args)?
    };
    // Inside a project, a command given no path works on that project, as `guion test` does.
    let args = if args.len() <= path_index && project_manifest_path(Path::new(".")).is_file() {
        let mut args = args;
        args.insert(path_index, ".".into());
        args
    } else {
        args
    };
    let command = args[0].as_str();
    let Some(path) = args.get(path_index) else {
        return Err(format!(
            "usage: guion {command} <source.gu|project>; no path was given and this directory has no guion.toml"
        ));
    };
    // `fmt` and `lint` take every module of a directory, not only the ones its entry imports.
    if matches!(command, "fmt" | "lint") && Path::new(path).is_dir() {
        let modules = directory_modules(Path::new(path))?;
        if modules.is_empty() {
            return Err(format!("{path} has no .gu files"));
        }
        let mut status = ExitCode::SUCCESS;
        for module in modules {
            let mut each = args.clone();
            each[path_index] = slash_path(&module);
            match execute(each) {
                Ok(code) if code == ExitCode::SUCCESS => {}
                Ok(_) => status = ExitCode::from(1),
                Err(message) => {
                    eprintln!("{message}");
                    status = ExitCode::from(1);
                }
            }
        }
        return Ok(status);
    }
    let (source_path, project_root) = resolve_target(path)?;
    // A path dependency edited since it was copied into .guion/packages is refreshed before the
    // project compiles, so a run never uses the old copy; a sealed run or a replay refuses instead.
    if matches!(command, "check" | "run" | "build")
        && project_manifest_path(&project_root).is_file()
    {
        let refusal = if sealed {
            Some("`guion run --sealed`")
        } else if tape_replay.is_some() {
            Some("a replay")
        } else {
            None
        };
        for line in native_packages::refresh_stale_path_dependencies(&project_root, refusal)? {
            eprintln!("{line}");
        }
    }
    let path = source_path.to_string_lossy().into_owned();
    if path.ends_with(".gut") {
        return Err(format!(
            "{path} is a template: it is compiled to Guion by the project that imports its `.gut.gu` module, so name that project or a `.gu` entry (templates are not formatted or linted)"
        ));
    }
    let mut runtime_file_roots = Vec::with_capacity(file_root_overrides.len());
    for root in &file_root_overrides {
        let root = Path::new(root);
        if !root.is_dir() {
            return Err(format!(
                "file-access root is not a directory: {}",
                root.display()
            ));
        }
        runtime_file_roots.push(root.canonicalize().map_err(|error| {
            format!(
                "cannot resolve file-access root {}: {error}",
                root.display()
            )
        })?);
    }
    if command == "fmt" {
        let source =
            fs::read_to_string(&path).map_err(|error| format!("cannot read {path}: {error}"))?;
        if templates::is_generated(&source) {
            println!("skipped {path} (generated from a template)");
            return Ok(ExitCode::SUCCESS);
        }
        compile_module(&source_path, &project_root)
            .map_err(|error| render_diagnostic(&path, &error))?;
        let formatted = format_source(&source);
        if args.iter().any(|arg| arg == "--check") {
            if formatted != source {
                return Err(format!("{path} needs formatting"));
            }
            println!("formatted {path}");
        } else {
            fs::write(&path, formatted).map_err(|error| format!("cannot write {path}: {error}"))?;
            println!("formatted {path}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if command == "lint" {
        let source =
            fs::read_to_string(&path).map_err(|error| format!("cannot read {path}: {error}"))?;
        if templates::is_generated(&source) {
            if json_lint {
                println!(
                    "{}",
                    guion_json::json!({
                        "schema_version": 1,
                        "kind": "guion_lint_report",
                        "source": path,
                        "status": "passed",
                        "diagnostics": [],
                    })
                );
            } else {
                println!("skipped {path} (generated from a template)");
            }
            return Ok(ExitCode::SUCCESS);
        }
        guion_compiler::take_redundant_catch_alls();
        if let Err(error) = compile_module(&source_path, &project_root) {
            if json_lint {
                println!("{}", render_diagnostic_json(&path, &error));
                return Ok(ExitCode::from(1));
            }
            return Err(render_diagnostic(&path, &error));
        }
        let mut diagnostics = lint_source(&source, &source_path, &project_root);
        // The compiler sees which `_` arms of an enum match take nothing; source 0 is this file.
        for arm in guion_compiler::take_redundant_catch_alls() {
            if arm.span.source_id == 0 {
                diagnostics.push(lint_diagnostic(
                    "W_REDUNDANT_CATCH_ALL",
                    format!(
                        "this `_` arm takes nothing: the other arms name every variant of `{}`",
                        arm.enum_name
                    ),
                    arm.span.line,
                    arm.span.column,
                ));
            }
        }
        diagnostics.sort_by_key(|diagnostic| {
            (
                diagnostic["line"].as_u64().unwrap_or(0),
                diagnostic["column"].as_u64().unwrap_or(0),
            )
        });
        if json_lint {
            println!(
                "{}",
                guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_lint_report",
                    "source": path,
                    "status": "passed",
                    "diagnostics": diagnostics,
                })
            );
        } else if diagnostics.is_empty() {
            println!("linted {path} (no warnings)");
        } else {
            for diagnostic in &diagnostics {
                eprintln!(
                    "{}:{}:{}: warning[{}]: {}",
                    path,
                    diagnostic["line"],
                    diagnostic["column"],
                    diagnostic["code"].as_str().unwrap_or_default(),
                    diagnostic["message"].as_str().unwrap_or_default()
                );
            }
            println!("linted {path} ({})", counted(diagnostics.len(), "warning"));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let mut source_cache_status = "not_applicable";
    let mut compiler_phase_timings = None;
    let mut source_compile_or_cache_ns = None;
    let mut input_artifact_decode_ns = None;
    let artifact = if command == "run" || command == "inspect" {
        let bytes = fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
        if path.ends_with(".gub") || bytes.starts_with(b"VRTA") {
            let decode_started = phase_timings_enabled.then(Instant::now);
            let decoded = Artifact::from_bytes(&bytes);
            input_artifact_decode_ns = decode_started.map(|started| started.elapsed().as_nanos());
            match decoded {
                Ok(artifact) => artifact,
                Err(error) if json_run || json_inspect => {
                    println!(
                        "{}",
                        guion_json::json!({
                            "schema_version": 1,
                            "kind": "guion_diagnostic",
                            "diagnostic": {
                                "code": error.code,
                                "message": error.message,
                                "source": path
                            }
                        })
                    );
                    return Ok(ExitCode::from(1));
                }
                Err(error) => {
                    return Err(format!("{path}: error[{}]: {}", error.code, error.message))
                }
            }
        } else {
            String::from_utf8(bytes)
                .map_err(|e| format!("{path}: source is not valid UTF-8: {e}"))?;
            let compilation = if command == "run" {
                let compile_started = phase_timings_enabled.then(Instant::now);
                let result = compile_project_for_run(
                    &source_path,
                    &project_root,
                    no_source_cache,
                    &runtime_file_roots,
                    &http_host_overrides,
                    clock_override,
                    &command_overrides,
                    &socket_overrides,
                    phase_timings_enabled,
                );
                source_compile_or_cache_ns =
                    compile_started.map(|started| started.elapsed().as_nanos());
                result.map(|(artifact, cache_status, timings)| {
                    source_cache_status = cache_status;
                    compiler_phase_timings = timings;
                    artifact
                })
            } else {
                compile_project(&source_path, &project_root)
            };
            match compilation {
                Ok(artifact) => artifact,
                Err(error) if json_run || json_inspect => {
                    println!("{}", render_diagnostic_json(&path, &error));
                    return Ok(ExitCode::from(1));
                }
                Err(error) => return Err(render_diagnostic(&path, &error)),
            }
        }
    } else {
        fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
        match compile_project(&source_path, &project_root) {
            Ok(artifact) => artifact,
            Err(error) if json_check || json_run || json_build || json_lint => {
                println!("{}", render_diagnostic_json(&path, &error));
                return Ok(ExitCode::from(1));
            }
            Err(error) => return Err(render_diagnostic(&path, &error)),
        }
    };
    if matches!(command, "check" | "build" | "run") {
        enforce_approved_package_effects(&path, &project_root, &artifact)?;
    }
    match command {
        "check" => {
            let (writes_files, host_calls) = check_facts(&path, &artifact, &project_root);
            if json_check {
                println!(
                    "{}",
                    check_report(&path, &artifact, writes_files, &host_calls)
                );
            } else {
                println!("checked {} ({} functions)", path, artifact.functions.len());
                if !host_calls.is_empty() {
                    println!(
                        "effect host.call: {} (an application that embeds Guion must provide and grant these; `guion run` provides none)",
                        host_calls.join(", ")
                    );
                }
                if writes_files {
                    println!("{}", file_write_notice(&project_root));
                }
            }
            if let Some(library) = check_library(&path, &artifact, &project_root)? {
                if !json_check {
                    if let Some(surface) = &library.surface {
                        println!("{surface}");
                    }
                }
                for warning in &library.warnings {
                    eprintln!("warning: {warning}");
                }
                if !library.errors.is_empty() {
                    return Err(library.errors.join("\n"));
                }
            }
        }
        "build" => {
            let output =
                if let Some(i) = args.iter().position(|arg| arg == "-o" || arg == "--output") {
                    args.get(i + 1)
                        .cloned()
                        .ok_or("build output path is missing")?
                } else {
                    source_path
                        .with_extension("gub")
                        .to_string_lossy()
                        .into_owned()
                };
            let mut artifact = artifact;
            artifact.build_metadata = Some(build_metadata(
                runtime_policy(&project_root)?,
                &artifact,
                &project_root,
            )?);
            let bytes = artifact
                .to_bytes()
                .map_err(|e| format!("error[{}]: {}", e.code, e.message))?;
            fs::write(&output, &bytes).map_err(|e| format!("cannot write {output}: {e}"))?;
            if json_build {
                println!(
                    "{}",
                    guion_json::json!({
                        "schema_version": 1,
                        "kind": "guion_build_report",
                        "source": path,
                        "artifact": output,
                        "artifact_format": artifact.format_version,
                        "artifact_size_bytes": bytes.len(),
                        "artifact_sha256": format!("{:x}", Sha256::digest(&bytes)),
                        "source_sha256": artifact.compiled_source_sha256,
                        "compiler_version": env!("CARGO_PKG_VERSION"),
                        "target": format!("{}-{}", env::consts::OS, env::consts::ARCH),
                    })
                );
            } else {
                println!(
                    "built {output} (artifact format {})",
                    artifact.format_version
                );
            }
        }
        "inspect" if args.iter().any(|argument| argument == "--speed") => {
            return speed_report(
                &artifact,
                json_inspect,
                runtime_policy(&project_root)?.max_integer_digits,
            );
        }
        "inspect" if args.iter().any(|argument| argument == "--grants") => {
            let inspected =
                inspection_report(&path, &artifact, &project_root, path.ends_with(".gub"));
            let needs = grants::needs(&artifact, &inspected);
            let policy = runtime_policy(&project_root)?;
            if json_inspect {
                println!("{}", grants::report_json(&path, &needs, &policy));
            } else {
                print!("{}", grants::report_text(&needs, &policy));
            }
            return Ok(ExitCode::SUCCESS);
        }
        "inspect" => {
            if json_inspect {
                println!("{}", inspect_report(&path, &artifact, &project_root));
                return Ok(ExitCode::SUCCESS);
            }
            let effects_report =
                inspection_report(&path, &artifact, &project_root, path.ends_with(".gub"));
            println!("capabilities (static reachability; not a sandbox):");
            if let Some(functions) = effects_report["functions"].as_object() {
                for function in &artifact.functions {
                    let entry = &functions[&function.name];
                    let effects = entry["effects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(guion_json::Value::as_str)
                        .collect::<Vec<_>>();
                    println!(
                        "  {}{}: {}",
                        function.name,
                        if entry["entry_reachable"] == true {
                            " (entry-reachable)"
                        } else {
                            ""
                        },
                        if effects.is_empty() {
                            "no known host effects".to_owned()
                        } else {
                            let hosts = entry["host_calls"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(guion_json::Value::as_str)
                                .collect::<Vec<_>>();
                            if hosts.is_empty() {
                                effects.join(", ")
                            } else {
                                format!("{} [host: {}]", effects.join(", "), hosts.join(", "))
                            }
                        }
                    );
                }
            }
            if artifact.has_python_externals() {
                println!("  Python declarations are opaque external effects; declared types do not prove behavior.");
            }
            let package_report =
                api_report(&path, &project_root, &artifact)["package_effects"].clone();
            for (package, entry) in package_report.as_object().into_iter().flatten() {
                let effects = entry["effects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(guion_json::Value::as_str)
                    .collect::<Vec<_>>();
                println!(
                    "  package {package}: {}",
                    if effects.is_empty() {
                        "no known host effects".to_owned()
                    } else {
                        effects.join(", ")
                    }
                );
            }
            if entry_writes_files(&effects_report) {
                println!("{}", file_write_notice(&project_root));
            }
            println!(
                "artifact format: {}\nentry: {}\nsource: {}",
                artifact.format_version, artifact.entry, artifact.source_name
            );
            if let Some(metadata) = &artifact.build_metadata {
                let limits = &metadata.resource_limits;
                println!(
                    "metadata schema: {}\ncompiler: {}\ntarget: {}\nsource sha256: {}\npython dependency locks: {}\nresource limits:\n  instruction_limit: {}\n  allocation_limit_bytes: {}\n  call_depth_limit: {}\n  output_limit_bytes: {}\n  max_integer_digits: {}\n  max_text_bytes: {}\n  max_collection_items: {}\n  max_parallelism: {}\n  max_file_bytes: {}",
                    metadata.metadata_schema_version,
                    metadata.compiler_version,
                    metadata.target,
                    metadata.source_sha256.as_deref().unwrap_or("absent (legacy artifact)"),
                    metadata
                        .dependency_lock_sha256
                        .as_deref()
                        .unwrap_or("absent"),
                    if limits.instruction_limit == u64::MAX {
                        "none".to_owned()
                    } else {
                        limits.instruction_limit.to_string()
                    },
                    limits.allocation_limit_bytes,
                    limits.call_depth_limit,
                    limits.output_limit_bytes,
                    limits.max_integer_digits,
                    limits.max_text_bytes,
                    limits.max_collection_items,
                    limits.max_parallelism,
                    limits.max_file_bytes,
                );
            } else {
                println!("build metadata: absent (legacy or unconfigured artifact)");
            }
            for f in &artifact.functions {
                println!(
                    "fn {}({}) -> {}; {} instructions",
                    f.name,
                    f.parameters
                        .iter()
                        .map(display_type)
                        .collect::<Vec<_>>()
                        .join(", "),
                    display_type(&f.result),
                    f.code.len()
                );
            }
            for external in &artifact.externals {
                match external.kind {
                    guion_model::ExternalKind::Python => println!(
                        "extern python {}:{} as {} (opaque external effect)",
                        external.module, external.callable, external.name
                    ),
                    guion_model::ExternalKind::Host => println!(
                        "extern host {}:{} as {}({}) -> {} (host function)",
                        external.module,
                        external.callable,
                        external.name,
                        external
                            .parameters
                            .iter()
                            .map(display_type)
                            .collect::<Vec<_>>()
                            .join(", "),
                        display_type(&external.result)
                    ),
                }
            }
        }
        "doc" if json_doc => {
            println!("{}", file_report(&path, &project_root, &artifact));
        }
        "doc" => {
            print_api_report_human(&file_report(&path, &project_root, &artifact));
        }
        "run" => {
            pool_alloc::mark_run_start();
            #[cfg(feature = "python-interop")]
            let managed_interpreter = dependencies::interpreter_for_locked_run(&project_root)?;
            let runtime = if runtime_profile_sampled {
                Runtime::new().with_sampled_runtime_profile()
            } else if runtime_profile_enabled {
                Runtime::new().with_runtime_profile()
            } else {
                Runtime::new()
            }
            .with_whole_program_entry();
            if tape_record.is_some() && tape_replay.is_some() {
                return Err("--record and --replay cannot be used together".into());
            }
            let runtime = match (&tape_record, &tape_replay) {
                (Some(file), _) => runtime
                    .with_tape(guion_runtime::TapeMode::Record(file.into()))
                    .with_tape_redactions(tape_redactions(&project_root)),
                (_, Some(file)) if tape_replay_changed => {
                    runtime.with_tape(guion_runtime::TapeMode::ReplayChanged(file.into()))
                }
                (_, Some(file)) if tape_replay_strict => {
                    runtime.with_tape(guion_runtime::TapeMode::ReplayStrict(file.into()))
                }
                (_, Some(file)) => runtime.with_tape(guion_runtime::TapeMode::Replay(file.into())),
                _ => runtime,
            };
            // A `--` right after the path separates the program's arguments and is not one of
            // them; any later one is the program's.
            let after_path = args.get(path_index + 1..).unwrap_or_default();
            let program_args = after_path
                .strip_prefix(&["--".to_owned()])
                .unwrap_or(after_path)
                .to_vec();
            if sealed
                && (!http_host_overrides.is_empty()
                    || clock_override
                    || !command_overrides.is_empty()
                    || !socket_overrides.is_empty()
                    || !runtime_file_roots.is_empty())
            {
                return Err("--sealed grants nothing, so it cannot be combined with --allow-http-host, --allow-clock, --allow-command, --allow-connect, --allow-bind or --file-root".into());
            }
            // The private `temp:` folder: fresh for this run, removed when it ends.
            let mut scratch = None;
            let mut policy = if tape_replay.is_some() {
                // A replay is fed from the tape: it gets no file, network, clock, command or
                // socket access, whatever the command line says.
                runtime_policy(&project_root)?
            } else if sealed {
                // Sealed runs code you have not read: no files, and none of the grants the
                // project file would give either.
                let mut policy = runtime_policy(&project_root)?.with_arguments(program_args);
                policy.allowed_http_hosts.clear();
                policy.allowed_commands.clear();
                policy.allowed_environment_variables.clear();
                policy.allowed_connect.clear();
                policy.allowed_bind.clear();
                policy.allow_clock = false;
                policy
            } else {
                let folder = scratch::ScratchDir::create()?;
                let policy = runtime_policy(&project_root)?
                    .with_file_access(project_root.clone(), true, true)
                    .with_file_root_alias("temp:", folder.path())
                    .with_arguments(program_args);
                scratch = Some(folder);
                policy
            };
            if keep_temp {
                if let Some(folder) = scratch.as_mut() {
                    folder.keep();
                    eprintln!("keeping temp folder: {}", folder.path().display());
                }
            }
            for host in http_host_overrides {
                policy
                    .allowed_http_hosts
                    .insert(normalize_http_host(&host)?);
            }
            if clock_override {
                policy = policy.with_clock_access();
            }
            for entry in socket_overrides {
                match entry.split_once('=') {
                    Some(("connect", value)) => policy.allowed_connect.insert(value.to_owned()),
                    Some((_, value)) => policy.allowed_bind.insert(value.to_owned()),
                    None => false,
                };
            }
            for name in command_overrides {
                validate_command_name(&name)?;
                policy.allowed_commands.insert(name);
            }
            for root in runtime_file_roots {
                policy = policy.with_additional_file_root(root);
            }
            if let Some(file) = &terms_file {
                refuse_labelled_recording(&artifact, tape_record.is_some())?;
                policy = policy.with_terms(terms::run_rules(file)?);
            }
            #[cfg(feature = "python-interop")]
            if let Some(interpreter) = managed_interpreter {
                policy = policy.with_python(interpreter, std::time::Duration::from_secs(15));
            } else if let Some(interpreter) = env::var_os("GUION_PYTHON") {
                policy = policy.with_python(interpreter, std::time::Duration::from_secs(15));
            }
            // One plain question before any Guion code runs, only when a person is present. It
            // never runs for replays, sealed runs or JSON reports, and never without a terminal;
            // see `prompt::present`. The same terminal then answers the rare mid-run case, a
            // target that is only known while the program runs.
            if !json_run && tape_replay.is_none() && !sealed {
                if let Some(mut tty) = prompt::present(no_prompt) {
                    let inspected =
                        inspection_report(&path, &artifact, &project_root, path.ends_with(".gub"));
                    let missing = grants::needs(&artifact, &inspected)
                        .into_iter()
                        .filter(|need| need.hint().is_some() && !need.is_granted(&policy))
                        .collect::<Vec<_>>();
                    let manifest = project_manifest_path(&project_root);
                    let can_save = manifest.is_file();
                    let program = source_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    let mut declined = false;
                    if !missing.is_empty() {
                        let answer = prompt::ask_before_run(&mut tty, &program, &missing, can_save);
                        declined = answer == guion_runtime::GrantAnswer::No;
                        if !declined {
                            let always = answer == guion_runtime::GrantAnswer::Always;
                            for need in &missing {
                                if always {
                                    if let Some(hint) = need.hint() {
                                        prompt::save_grant(&mut tty, &manifest, &hint);
                                    }
                                }
                                need.note_answered(&policy, always);
                                if let Some(hint) = need.hint() {
                                    prompt::note_for_repl(&hint.flag);
                                }
                                need.grant_for_run(&mut policy);
                            }
                        }
                    }
                    // A "no" to the first question means run without them, so nothing more is
                    // asked this run.
                    if !declined {
                        policy = policy.with_grant_asker(std::sync::Arc::new(
                            prompt::TtyAsker::new(tty, &program, can_save.then_some(manifest)),
                        ));
                    }
                }
            }
            // Each print reaches the terminal or pipe as it happens; a JSON report keeps it.
            if !json_run {
                policy = policy.with_streaming_output(true);
            }
            let runtime_load_started = phase_timings_enabled.then(Instant::now);
            let mut instance = match runtime.load(artifact.clone(), policy) {
                Ok(instance) => instance,
                Err(error) if json_run => {
                    println!(
                        "{}",
                        guion_json::json!({
                            "schema_version": 1,
                            "kind": "guion_run_report",
                            "source": path,
                            "status": "failed",
                            "program_stdout": "",
                            "host_stderr": "",
                            "python_native_image_observation": "not_used",
                            "python_native_images": [],
                            "diagnostic": runtime_diagnostic_json(&path, &artifact, &error)
                        })
                    );
                    return Ok(ExitCode::from(1));
                }
                Err(error) => return Err(render_runtime(&path, &artifact, &error)),
            };
            let runtime_load_ns = runtime_load_started.map(|started| started.elapsed().as_nanos());
            let program_started = phase_timings_enabled.then(Instant::now);
            // Text mode prints the notice; a JSON report carries it as `tape_notice` (null when there
            // is none), so a consumer can tell a relaxed replay from an exact one.
            let tape_notice = instance.tape_notice();
            if !json_run {
                if let Some(notice) = &tape_notice {
                    eprintln!("note: {notice}");
                }
            }
            // Loading the program is not what it holds; the run limit counts from here.
            pool_alloc::mark_run_start();
            let result = instance.invoke("main", vec![]);
            let tape_result = instance.finish_tape();
            let result = match (result, tape_result) {
                (Ok(value), Ok(())) => Ok(value),
                (Ok(_), Err(error)) => Err(error),
                (Err(error), _) => Err(error),
            };
            let program_execute_ns = program_started.map(|started| started.elapsed().as_nanos());
            let program_stdout = instance.take_output();
            let program_stderr = instance.take_program_stderr();
            let host_stderr = instance.take_host_stderr();
            let python_native_image_observation =
                instance.python_native_image_observation().to_owned();
            let python_native_images = instance.python_native_images().to_vec();
            let runtime_profile = instance.runtime_profile();
            // Only a report asks for these; the compile profile of a program with no machine
            // code is worked out from the whole program.
            let native_backend = if json_run {
                guion_json::json!({
                    "compiled_functions": instance.native_function_names(),
                    "compilations": instance.native_compilations(),
                    "bytecode_instructions": instance.native_bytecode_instructions(),
                    "bytecode_blocks": instance.native_bytecode_blocks(),
                    "cranelift_ir_blocks": instance.native_cranelift_ir_blocks(),
                    "cranelift_ir_instructions": instance.native_cranelift_ir_instructions(),
                    "compile_profile": instance.native_compile_profile(),
                    "calls": instance.native_calls(),
                    "deoptimizations": instance.native_deoptimizations(),
                    "deoptimization_sites": instance.native_deoptimization_sites()
                })
            } else {
                guion_json::Value::Null
            };
            let effects = instance
                .effect_report()
                .iter()
                .map(|effect| {
                    let kind = match effect.kind {
                        EffectKind::ProgramOutput => "program_output",
                        EffectKind::ProgramErrorOutput => "program_error_output",
                        EffectKind::FileRead => "file_read",
                        EffectKind::FileWrite => "file_write",
                        EffectKind::HttpRequest => "http_request",
                        EffectKind::PythonCall => "python_call",
                        EffectKind::HostCall => "host_call",
                        EffectKind::EnvironmentRead => "environment_read",
                        EffectKind::ClockRead => "clock_read",
                        EffectKind::ClockSleep => "clock_sleep",
                        EffectKind::ProcessSpawn => "process_spawn",
                        EffectKind::NetworkSocket => "network_socket",
                        EffectKind::StdinRead => "stdin_read",
                    };
                    let outcome = match effect.outcome {
                        EffectOutcome::Started => "started",
                        EffectOutcome::Returned => "returned",
                        EffectOutcome::ReturnedError => "returned_error",
                        EffectOutcome::Interrupted => "interrupted",
                    };
                    guion_json::json!({
                        "kind": kind,
                        "target": effect.target.as_str(),
                        "target_truncated": effect.target_truncated,
                        "outcome": outcome
                    })
                })
                .collect::<Vec<_>>();
            let omitted_effects = instance.omitted_effects();
            let grants_from_question = instance
                .answered_grants()
                .iter()
                .map(|answer| {
                    guion_json::json!({
                        "effect": answer.kind.name(),
                        "target": answer.target,
                        "always": answer.always,
                    })
                })
                .collect::<Vec<_>>();
            let denials = instance
                .denials()
                .iter()
                .map(|denial| {
                    guion_json::json!({
                        "code": denial.code,
                        "message": denial.message,
                        "grant": denial.grant.as_ref().map(grant_json),
                    })
                })
                .collect::<Vec<_>>();
            instance.close();
            if json_run {
                let (status, exit_code, diagnostic) = match result {
                    Ok(Value::Unit) => ("passed", 0, None),
                    Ok(Value::Int(value)) => match value.to_string().parse::<u8>() {
                        Ok(code) => ("passed", code, None),
                        Err(_) => (
                            "failed",
                            1,
                            Some(guion_json::json!({
                                "code": "E_MAIN_EXIT_CODE",
                                "message": "main returned an exit code outside 0..255",
                                "source": path
                            })),
                        ),
                    },
                    Ok(_) => (
                        "failed",
                        1,
                        Some(guion_json::json!({
                            "code": "E_MAIN_RETURN",
                            "message": "main must return Int or Unit",
                            "source": path
                        })),
                    ),
                    Err(error) => (
                        "failed",
                        1,
                        Some(runtime_diagnostic_json(&path, &artifact, &error)),
                    ),
                };
                let mut report = guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_run_report",
                    "source": path,
                    "status": status,
                    "program_stdout": program_stdout,
                    "program_stderr": program_stderr,
                    "host_stderr": host_stderr,
                    "effects": effects,
                    "omitted_effects": omitted_effects,
                    "denials": denials,
                    "grants_from_question": grants_from_question,
                    "python_native_image_observation": python_native_image_observation,
                    "python_native_images": python_native_images,
                    "tape_notice": tape_notice,
                    "source_cache": source_cache_status,
                    "native_backend": native_backend,
                    "exit_code": exit_code,
                    "diagnostic": diagnostic
                });
                add_runtime_profile(&mut report, runtime_profile);
                if phase_timings_enabled {
                    report["phase_timings_ns"] = guion_json::json!({
                        "cli_to_report_excluding_process_startup_ns": cli_started
                            .expect("phase timing clock started")
                            .elapsed()
                            .as_nanos(),
                        "input_artifact_decode_ns": input_artifact_decode_ns,
                        "source_compile_or_cache_ns": source_compile_or_cache_ns,
                        "compiler_pipeline": compiler_phase_timings.as_ref().map(compiler_phase_report),
                        "artifact_runtime_load_ns": runtime_load_ns,
                        "program_execute_ns": program_execute_ns,
                        "native_compilation": native_backend["compile_profile"],
                    });
                }
                println!("{}", report);
                return Ok(ExitCode::from(exit_code));
            }
            print!("{program_stdout}");
            eprint!("{program_stderr}");
            eprint!("{host_stderr}");
            let result = result.map_err(|e| render_runtime(&path, &artifact, &e))?;
            let code = match result {
                Value::Unit => 0,
                Value::Int(value) => value
                    .to_string()
                    .parse::<u8>()
                    .map_err(|_| "main returned an exit code outside 0..255".to_owned())?,
                _ => return Err("main must return Int or Unit".into()),
            };
            return Ok(ExitCode::from(code));
        }
        _ => unreachable!(),
    }
    Ok(ExitCode::SUCCESS)
}

fn execute_cache_command(args: &[String]) -> Result<ExitCode, String> {
    if args.get(1).map(String::as_str) != Some("clean") || args.len() > 3 {
        return Err("usage: guion cache clean [project]".into());
    }
    let project = if let Some(path) = args.get(2) {
        Path::new(path).to_path_buf()
    } else {
        env::current_dir().map_err(|error| format!("cannot inspect current directory: {error}"))?
    };
    let project_text = project
        .to_str()
        .ok_or("project path is not valid Unicode")?;
    let (_, project_root) = resolve_target(project_text)?;
    let removed_bytes = source_run_cache::clean_project_cache(&project_root)?;
    println!(
        "cleaned Guion source cache for {} ({} bytes removed)",
        project_root.display(),
        removed_bytes
    );
    Ok(ExitCode::SUCCESS)
}

fn package_project(root: &std::path::Path, output: &std::path::Path) -> Result<(), String> {
    use std::path::Path;

    if cfg!(not(any(unix, windows))) {
        return Err("guion package runs on macOS, Linux and Windows".into());
    }
    match fs::symlink_metadata(output) {
        Ok(_) => {
            return Err(format!(
                "package output already exists: {}; choose a new directory",
                output.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "cannot inspect package output {}: {error}",
                output.display()
            ));
        }
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("cannot resolve project root: {error}"))?;
    let application = project_identity(&root)?;
    let manifest_path = project_manifest_path(&root);
    let manifest_text = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?;
    let manifest: guion_toml::Value = guion_toml::from_str(&manifest_text)
        .map_err(|error| format!("{}: invalid TOML: {error}", manifest_path.display()))?;
    let has_python_project = manifest.get("python").is_some();
    if has_python_project && !cfg!(feature = "python-interop") {
        return Err("this project requires optional Python interoperability; rebuild with --features python-interop".into());
    }
    if has_python_project && cfg!(windows) {
        return Err(
            "a project with a [python] table can be packaged on macOS and Linux only".into(),
        );
    }
    let resources = package_resources(&manifest, &root)?;
    let (entry, _) = resolve_target(root.to_str().ok_or("project path is not valid Unicode")?)?;
    let entry_text = entry.to_string_lossy().into_owned();
    let mut artifact =
        compile_project(&entry, &root).map_err(|error| render_diagnostic(&entry_text, &error))?;
    if !has_python_project && artifact.has_python_externals() {
        return Err(
            "this project declares Python calls but has no managed [python] project to bundle"
                .into(),
        );
    }
    artifact.build_metadata = Some(build_metadata(runtime_policy(&root)?, &artifact, &root)?);
    let artifact_bytes = artifact
        .to_bytes()
        .map_err(|error| format!("error[{}]: {}", error.code, error.message))?;

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create package parent {}: {error}", parent.display()))?;
    let stage = parent.join(format!(
        ".guion-package-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir(&stage)
        .map_err(|error| format!("cannot create package staging directory: {error}"))?;
    let build = (|| {
        fs::write(stage.join("app.gub"), &artifact_bytes)
            .map_err(|error| format!("cannot write packaged artifact: {error}"))?;
        fs::copy(&manifest_path, stage.join("guion.toml"))
            .map_err(|error| format!("cannot copy project manifest: {error}"))?;
        let executable = env::current_exe()
            .map_err(|error| format!("cannot locate the Guion runtime executable: {error}"))?;
        fs::copy(&executable, stage.join(RUNTIME_FILE))
            .map_err(|error| format!("cannot copy the Guion runtime: {error}"))?;
        let rust_notices = distribution_rust_notices(&executable, &stage)?;
        let (runtime_sha256, runtime_size_bytes) = sha256_path(&stage.join(RUNTIME_FILE))?;
        #[cfg(feature = "python-interop")]
        let python_bundle = dependencies::bundle_python(&root, &stage)?;
        #[cfg(feature = "python-interop")]
        let python_runtime = python_bundle
            .as_ref()
            .map(|bundle| {
                guion_json::json!({
                    "version": bundle.version,
                    "uv_version": bundle.uv_version,
                    "uv_sha256": bundle.uv_sha256,
                    "uv_lock_sha256": bundle.lock_sha256,
                    "python_runtime_sha256": bundle.python_sha256,
                    "python_runtime_size_bytes": bundle.python_size_bytes,
                    "python_cache_sha256": bundle.python_cache_sha256,
                    "python_cache_size_bytes": bundle.python_cache_size_bytes,
                    "dependency_report_sha256": bundle.dependency_report_sha256,
                })
            })
            .unwrap_or(guion_json::Value::Null);
        #[cfg(not(feature = "python-interop"))]
        let python_runtime = guion_json::Value::Null;
        let mut resource_records = Vec::with_capacity(resources.len());
        for (source, relative) in &resources {
            let destination = stage.join(relative);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create resource directory: {error}"))?;
            }
            fs::copy(source, &destination).map_err(|error| {
                format!(
                    "cannot copy package resource {}: {error}",
                    relative.display()
                )
            })?;
            let (digest, size_bytes) = sha256_path(&destination)?;
            resource_records.push(guion_json::json!({
                "path": slash_path(relative),
                "sha256": digest,
                "size_bytes": size_bytes,
            }));
        }
        let native_report_sha256 = native_dependencies::write_report(&stage)?;
        let launcher = if cfg!(windows) {
            package_host::WINDOWS_LAUNCHER
        } else {
            "#!/bin/sh\nset -eu\nHERE=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nif [ \"${GUION_VERIFY_PACKAGE:-0}\" = \"1\" ]; then\n  \"$HERE/guion\" verify-package \"$HERE\" >/dev/null\nfi\nif [ -x \"$HERE/toolchains/uv\" ]; then\n  export GUION_UV=\"$HERE/toolchains/uv\"\n  export UV_PYTHON_INSTALL_DIR=\"$HERE/python\"\n  if [ -w \"$HERE/.uv-cache\" ]; then\n    export UV_CACHE_DIR=\"$HERE/.uv-cache\"\n  else\n    UV_CACHE_DIR=$(mktemp -d \"${TMPDIR:-/tmp}/guion-uv-cache.XXXXXX\")\n    export UV_CACHE_DIR\n    trap 'rm -rf \"$UV_CACHE_DIR\"' EXIT\n  fi\n  export UV_OFFLINE=1\nfi\n\"$HERE/guion\" run --file-root \"${GUION_FILE_ROOT:-$PWD}\" \"$HERE/app.gub\" -- \"$@\"\n"
        };
        fs::write(stage.join(LAUNCHER_FILE), launcher)
            .map_err(|error| format!("cannot write package launcher: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(stage.join("run"))
                .map_err(|error| format!("cannot inspect package launcher: {error}"))?
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(stage.join("run"), permissions)
                .map_err(|error| format!("cannot mark package launcher executable: {error}"))?;
        }
        fs::write(
            stage.join("PACKAGE.txt"),
            if cfg!(windows) { "Guion application package\n\nRun with: run.cmd [arguments]\nCheck it with: guion.exe verify-package .\nSet GUION_VERIFY_PACKAGE=1 to make the launcher verify the package before running. Verification hashes the bundled runtime, the resources and the native images, so it adds some startup time. The hashes detect accidental corruption; they do not authenticate the publisher. The launcher gives the program the files below the current folder, or below the folder named by GUION_FILE_ROOT. The package contains a source-free Guion artifact, the matching runtime, its project policy, and the resources listed in guion.toml [package].resources. NATIVE-DEPENDENCIES.json records the DLLs each executable imports, their processor and their hashes. If it lists anything under required_runtimes, the computer that runs the package needs the Microsoft Visual C++ Redistributable, which is not part of Windows. The package runs on the target named in PACKAGE.json.\n" } else { "Guion application package\n\nRun with: ./run [arguments]\nCheck it with: ./guion verify-package .\nSet GUION_VERIFY_PACKAGE=1 to make the launcher verify the package before running. Full verification hashes the bundled runtime, resources, Python environment, and native images, so it can add noticeable startup time for large bundles. Verification hashes detect accidental corruption; they do not authenticate the publisher. The package contains a source-free Guion artifact, the matching host runtime, its project policy, and the resources listed in guion.toml [package].resources. NATIVE-DEPENDENCIES.json records macOS Mach-O dependencies and wheel images; linux-dependencies.json records Linux ELF dependencies, runtime resolutions, and required glibc versions. Both reports include architectures, hashes, and available distribution provenance. Python-assisted projects also include pinned managed CPython, uv, locked bridge project, offline dependency cache, Python distribution metadata, and CPython/uv/Tcl/Tk license notices. Prepared Guion distributions also contribute target-specific Rust dependency inventory and license files. The inventory does not assess legal compatibility. On macOS, `guion run --json` reports newly resident native images loaded by Python calls; transient loads between snapshots may not appear. The package is verified for macOS ARM64 or Debian 12-compatible GNU/Linux ARM64 with glibc. Run it on its named target; other operating systems, architectures, Linux distributions, and libc implementations are unverified.\n" },
        )
        .map_err(|error| format!("cannot write package instructions: {error}"))?;
        let package_metadata = guion_json::json!({
            "schema_version": 2,
            "application": application,
            "compiler_version": env!("CARGO_PKG_VERSION"),
            "target": format!("{}-{}", env::consts::OS, env::consts::ARCH),
            "artifact_sha256": format!("{:x}", Sha256::digest(&artifact_bytes)),
            "runtime_sha256": runtime_sha256,
            "runtime_size_bytes": runtime_size_bytes,
            "rust_notices": rust_notices.as_ref().map(|notices| guion_json::json!({
                "inventory_sha256": notices.inventory_sha256,
                "files_sha256": notices.files_sha256,
                "files_size_bytes": notices.files_size_bytes,
            })),
            "native_dependency_report_sha256": native_report_sha256,
            "source_sha256": artifact.build_metadata.as_ref().and_then(|metadata| metadata.source_sha256.as_deref()),
            "python_runtime": python_runtime,
            "resources": resource_records,
        });
        let package_metadata = guion_json::to_vec_pretty(&package_metadata)
            .map_err(|error| format!("cannot encode package metadata: {error}"))?;
        fs::write(stage.join("PACKAGE.json"), package_metadata)
            .map_err(|error| format!("cannot write package metadata: {error}"))?;
        Ok::<(), String>(())
    })();
    if let Err(error) = build {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    if let Err(error) = publish_package_stage(&stage, output) {
        let _ = fs::remove_dir_all(&stage);
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(format!(
                "package output already exists: {}; choose a new directory",
                output.display()
            ));
        }
        return Err(format!(
            "cannot install package at {}: {error}",
            output.display()
        ));
    }
    Ok(())
}

fn install_application(package: &Path, prefix: &Path) -> Result<std::path::PathBuf, String> {
    verify_package(package)?;
    let package = package
        .canonicalize()
        .map_err(|error| format!("cannot resolve package directory: {error}"))?;
    let metadata: guion_json::Value = guion_json::from_slice(
        &fs::read(package.join("PACKAGE.json"))
            .map_err(|error| format!("cannot read package metadata: {error}"))?,
    )
    .map_err(|error| format!("invalid package metadata: {error}"))?;
    let application = metadata.get("application").ok_or(
        "package metadata has no application identity; repackage it with this Guion version",
    )?;
    let name = application
        .get("name")
        .and_then(guion_json::Value::as_str)
        .ok_or("package application name is missing")?;
    let id = application
        .get("id")
        .and_then(guion_json::Value::as_str)
        .ok_or("package application id is missing")?;
    let version = application
        .get("version")
        .and_then(guion_json::Value::as_str)
        .ok_or("package application version is missing")?;
    if safe_application_id(name) != id
        || id.is_empty()
        || !version.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_')
        })
        || version.is_empty()
        || matches!(version, "." | "..")
    {
        return Err("package application identity contains an unsafe path component".into());
    }
    let prefix = prefix.to_path_buf();
    let app_parent = prefix.join("share/guion/apps").join(id);
    let bin = prefix.join("bin");
    fs::create_dir_all(&app_parent)
        .map_err(|error| format!("cannot create application install directory: {error}"))?;
    fs::create_dir_all(&bin)
        .map_err(|error| format!("cannot create command install directory: {error}"))?;
    let executable = bin.join(package_host::command_file(id));
    if let Ok(existing) = fs::read(&executable) {
        if !String::from_utf8_lossy(&existing).contains(package_host::MANAGED_MARK) {
            return Err(format!(
                "refusing to replace existing command {}",
                executable.display()
            ));
        }
    }
    let destination = app_parent.join(version);
    if destination.exists() {
        let (existing_hash, _) = sha256_tree(&destination)?;
        let (source_hash, _) = sha256_tree(&package)?;
        if existing_hash != source_hash {
            return Err(format!(
                "application {id} version {version} is already installed with different contents"
            ));
        }
    } else {
        let stage = app_parent.join(format!(
            ".{version}.stage-{}-{}",
            std::process::id(),
            unique_nonce()
        ));
        copy_package_contents(&package, &stage)?;
        let moved = if cfg!(windows) {
            publish_package_stage(&stage, &destination)
        } else {
            fs::rename(&stage, &destination)
        };
        if let Err(error) = moved {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("cannot publish installed application: {error}"));
        }
    }
    let temporary_launcher = bin.join(format!(".{id}.guion-{}.tmp", std::process::id()));
    let launcher = package_host::command_text(id, version);
    fs::write(&temporary_launcher, launcher)
        .map_err(|error| format!("cannot write app launcher: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&temporary_launcher)
            .map_err(|error| format!("cannot inspect app launcher: {error}"))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&temporary_launcher, permissions)
            .map_err(|error| format!("cannot mark app launcher executable: {error}"))?;
    }
    if let Err(error) = fs::rename(&temporary_launcher, &executable) {
        let _ = fs::remove_file(&temporary_launcher);
        return Err(format!("cannot publish app launcher: {error}"));
    }
    Ok(executable)
}

fn unique_nonce() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn copy_package_contents(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir(destination)
        .map_err(|error| format!("cannot create app staging directory: {error}"))?;
    let result = (|| {
        for entry in fs::read_dir(source)
            .map_err(|error| format!("cannot read package directory: {error}"))?
        {
            let entry = entry.map_err(|error| format!("cannot read package entry: {error}"))?;
            let kind = entry
                .file_type()
                .map_err(|error| format!("cannot inspect package entry: {error}"))?;
            let target = destination.join(entry.file_name());
            if kind.is_dir() {
                copy_package_contents(&entry.path(), &target)?;
            } else if kind.is_file() {
                fs::copy(entry.path(), &target)
                    .map_err(|error| format!("cannot copy package file: {error}"))?;
            } else {
                return Err(format!(
                    "package contains an unsupported filesystem entry: {}",
                    entry.path().display()
                ));
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(destination);
    }
    result
}

fn compile_project(
    entry: &std::path::Path,
    project_root: &std::path::Path,
) -> Result<Artifact, guion_model::Diagnostic> {
    compile_project_using(
        entry,
        project_root,
        compiler_driver::compile_project_with_roots,
    )
}

type CompileWithRoots = fn(
    &Path,
    &Path,
    Option<&Path>,
    &std::collections::HashMap<String, std::path::PathBuf>,
) -> Result<Artifact, guion_model::Diagnostic>;

fn compile_project_using(
    entry: &std::path::Path,
    project_root: &std::path::Path,
    compile: CompileWithRoots,
) -> Result<Artifact, guion_model::Diagnostic> {
    templates::prepass(entry, project_root).map_err(|error| error.to_diagnostic())?;
    let package_roots = if project_manifest_path(project_root).is_file() {
        native_packages::load_locked_roots(project_root).map_err(|message| {
            let (code, message) = match package_version::split_error_code(&message) {
                Some((code, rest)) if code == package_version::GUION_VERSION_CODE => {
                    (code.to_owned(), rest.to_owned())
                }
                _ => ("E_PACKAGE_LOCK".to_owned(), message),
            };
            guion_model::Diagnostic::new(
                &code,
                message,
                guion_model::Span {
                    source_id: 0,
                    start: 0,
                    end: 0,
                    line: 1,
                    column: 1,
                },
            )
        })?
    } else {
        std::collections::BTreeMap::new()
    };
    let package_roots = package_roots.into_iter().collect();
    compile(
        entry,
        project_root,
        compiler_driver::standard_library_root().as_deref(),
        &package_roots,
    )
    .map_err(|error| templates::remap(error, project_root))
}

/// Compiles a file for `fmt` and `lint`, which only need it to be well formed. A library module
/// has no `main`, so a missing entry point is not an error here (it is found only after the module
/// has been parsed and resolved).
fn compile_module(
    entry: &std::path::Path,
    project_root: &std::path::Path,
) -> Result<(), guion_model::Diagnostic> {
    match compile_project(entry, project_root) {
        Ok(_) => Ok(()),
        Err(error) if error.code == "E_ENTRY_MISSING" => Ok(()),
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_project_for_run(
    entry: &Path,
    project_root: &Path,
    no_cache: bool,
    file_roots: &[std::path::PathBuf],
    http_hosts: &[String],
    clock_override: bool,
    commands: &[String],
    sockets: &[String],
    profile_compilation: bool,
) -> Result<
    (
        Artifact,
        &'static str,
        Option<compiler_driver::CompilerPhaseTimings>,
    ),
    guion_model::Diagnostic,
> {
    templates::prepass(entry, project_root).map_err(|error| error.to_diagnostic())?;
    let package_roots = if project_manifest_path(project_root).is_file() {
        native_packages::load_locked_roots(project_root).map_err(|message| {
            let (code, message) = match package_version::split_error_code(&message) {
                Some((code, rest)) if code == package_version::GUION_VERSION_CODE => {
                    (code.to_owned(), rest.to_owned())
                }
                _ => ("E_PACKAGE_LOCK".to_owned(), message),
            };
            guion_model::Diagnostic::new(
                &code,
                message,
                guion_model::Span {
                    source_id: 0,
                    start: 0,
                    end: 0,
                    line: 1,
                    column: 1,
                },
            )
        })?
    } else {
        std::collections::BTreeMap::new()
    }
    .into_iter()
    .collect::<std::collections::HashMap<_, _>>();
    let stdlib_root = compiler_driver::standard_library_root();
    let mut file_roots = file_roots
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let mut http_hosts = http_hosts.to_vec();
    file_roots.sort();
    http_hosts.sort();
    let mut commands = commands.to_vec();
    commands.sort();
    let mut sockets = sockets.to_vec();
    sockets.sort();
    let runtime_identity = guion_json::json!({
        "file_roots": file_roots,
        "http_hosts": http_hosts,
        "clock": clock_override,
        "commands": commands,
        "sockets": sockets,
    })
    .to_string();
    let compiler_identity = compiler_driver::cache_identity();
    let mut compiler_timings = None;
    let (artifact, cache_status) = source_run_cache::load_or_compile(
        source_run_cache::SourceRunCacheContext {
            entry,
            project_root,
            stdlib_root: stdlib_root.as_deref(),
            package_roots: &package_roots,
            compiler_identity: &compiler_identity,
            runtime_identity: &runtime_identity,
            no_cache,
        },
        || {
            if profile_compilation {
                compiler_driver::compile_project_with_roots_profiled(
                    entry,
                    project_root,
                    stdlib_root.as_deref(),
                    &package_roots,
                )
                .map(|(artifact, timings)| {
                    compiler_timings = Some(timings);
                    artifact
                })
            } else {
                compiler_driver::compile_project_with_roots(
                    entry,
                    project_root,
                    stdlib_root.as_deref(),
                    &package_roots,
                )
            }
        },
    )
    .map_err(|error| templates::remap(error, project_root))?;
    Ok((artifact, cache_status, compiler_timings))
}

fn compiler_phase_report(timings: &compiler_driver::CompilerPhaseTimings) -> guion_json::Value {
    guion_json::json!({
        "compiler_backend": "rust",
        "rust_compiler_compile_ns": timings.rust_compiler_compile_ns,
        "compile_program_ns": timings.compile_program_ns,
        "modules": timings.modules.iter().map(|module| guion_json::json!({
            "source_name": module.source_name,
            "source_bytes": module.source_bytes,
            "import_count": module.import_count,
            "path_validation_ns": module.path_validation_ns,
            "source_read_ns": module.source_read_ns,
            "parse_ns": module.parse_ns,
            "import_resolution_ns": module.import_resolution_ns,
        })).collect::<Vec<_>>(),
    })
}

fn add_runtime_profile(report: &mut guion_json::Value, runtime_profile: Option<guion_json::Value>) {
    if let Some(runtime_profile) = runtime_profile {
        report["runtime_profile"] = runtime_profile;
    }
}

#[cfg(feature = "python-interop")]
fn python_doctor_report() -> String {
    dependencies::doctor_report().to_string()
}

#[cfg(not(feature = "python-interop"))]
fn python_doctor_report() -> String {
    guion_json::json!({
        "schema_version": 1,
        "kind": "guion_doctor_report",
        "python_interop": "disabled",
        "message": "Python interoperability is optional; rebuild with --features python-interop to enable it"
    })
    .to_string()
}

#[cfg(feature = "python-interop")]
fn python_doctor_status() -> String {
    dependencies::doctor_status()
}

#[cfg(not(feature = "python-interop"))]
fn python_doctor_status() -> String {
    "Python interoperability is disabled in this core build".into()
}

#[cfg(target_os = "macos")]
fn publish_package_stage(stage: &std::path::Path, output: &std::path::Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let stage = CString::new(stage.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "package stage path contains NUL",
        )
    })?;
    let output = CString::new(output.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "package output path contains NUL",
        )
    })?;
    // RENAME_EXCL makes destination validation and publication one kernel operation.
    let result = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            stage.as_ptr(),
            libc::AT_FDCWD,
            output.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn publish_package_stage(stage: &std::path::Path, output: &std::path::Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let stage = CString::new(stage.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "package stage path contains NUL",
        )
    })?;
    let output = CString::new(output.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "package output path contains NUL",
        )
    })?;
    // RENAME_NOREPLACE makes destination validation and publication one kernel operation.
    // Called by number: musl has no `renameat2` function, so a static build would not link.
    // SAFETY: both paths are NUL-terminated and live until the call returns.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            stage.as_ptr(),
            libc::AT_FDCWD,
            output.as_ptr(),
            1 as libc::c_uint, // RENAME_NOREPLACE
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn publish_package_stage(stage: &std::path::Path, output: &std::path::Path) -> std::io::Result<()> {
    package_host::move_new_directory(stage, output)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn publish_package_stage(
    _stage: &std::path::Path,
    _output: &std::path::Path,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic no-replace package publication is supported on macOS, Linux and Windows",
    ))
}

struct RustNoticeBundle {
    inventory_sha256: String,
    files_sha256: String,
    files_size_bytes: u64,
}

/// Copies the Rust dependency notices that came with this `guion` into a package. A prepared
/// distribution keeps them beside the binary; an installed release or wheel, under `share/guion`.
fn distribution_rust_notices(
    executable: &Path,
    package_root: &Path,
) -> Result<Option<RustNoticeBundle>, String> {
    let executable = executable
        .canonicalize()
        .unwrap_or_else(|_| executable.to_path_buf());
    let Some(directory) = executable.parent() else {
        return Ok(None);
    };
    match copy_rust_notices(directory, package_root)? {
        Some(notices) => Ok(Some(notices)),
        None => match directory.parent() {
            Some(prefix) => copy_rust_notices(&prefix.join("share/guion"), package_root),
            None => Ok(None),
        },
    }
}

fn copy_rust_notices(
    distribution_root: &Path,
    package_root: &Path,
) -> Result<Option<RustNoticeBundle>, String> {
    let source = distribution_root.join("licenses");
    let inventory = source.join("RUST-DEPENDENCIES.md");
    let source_files = source.join("rust");
    if !inventory.exists() && !source_files.exists() {
        return Ok(None);
    }
    let inventory_is_regular = fs::symlink_metadata(&inventory)
        .map(|metadata| metadata.file_type().is_file())
        .unwrap_or(false);
    let source_files_are_directory = fs::symlink_metadata(&source_files)
        .map(|metadata| metadata.file_type().is_dir())
        .unwrap_or(false);
    if !inventory_is_regular || !source_files_are_directory {
        return Err("Guion distribution has an incomplete Rust dependency notice set".into());
    }
    let destination = package_root.join("licenses");
    fs::create_dir_all(&destination)
        .map_err(|error| format!("cannot create app license directory: {error}"))?;
    fs::copy(&inventory, destination.join("RUST-DEPENDENCIES.md"))
        .map_err(|error| format!("cannot copy Rust dependency inventory: {error}"))?;
    copy_notice_tree(&source_files, &destination.join("rust"))?;
    let (inventory_sha256, _) = sha256_path(&destination.join("RUST-DEPENDENCIES.md"))?;
    let (files_sha256, files_size_bytes) = sha256_tree(&destination.join("rust"))?;
    Ok(Some(RustNoticeBundle {
        inventory_sha256,
        files_sha256,
        files_size_bytes,
    }))
}

fn copy_notice_tree(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination)
        .map_err(|error| format!("cannot create Rust notice directory: {error}"))?;
    for entry in fs::read_dir(source)
        .map_err(|error| format!("cannot inspect Rust notice directory: {error}"))?
    {
        let entry = entry.map_err(|error| format!("cannot inspect Rust notice entry: {error}"))?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|error| format!("cannot inspect Rust notice entry: {error}"))?;
        if kind.is_dir() {
            copy_notice_tree(&source_path, &destination_path)?;
        } else if kind.is_file() {
            fs::copy(&source_path, &destination_path)
                .map_err(|error| format!("cannot copy Rust notice file: {error}"))?;
        } else {
            return Err(format!(
                "unsupported file type in Rust notice set: {}",
                source_path.display()
            ));
        }
    }
    Ok(())
}

fn sha256_path(path: &std::path::Path) -> Result<(String, u64), String> {
    use std::io::Read;

    let mut file = fs::File::open(path).map_err(|error| {
        format!(
            "cannot read {} for package metadata: {error}",
            path.display()
        )
    })?;
    let mut digest = Sha256::new();
    let mut size_bytes = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot hash {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        size_bytes = size_bytes
            .checked_add(read as u64)
            .ok_or_else(|| format!("package resource {} is too large to report", path.display()))?;
    }
    Ok((format!("{:x}", digest.finalize()), size_bytes))
}

fn sha256_tree(root: &Path) -> Result<(String, u64), String> {
    fn visit(root: &Path, path: &Path, digest: &mut Sha256, size: &mut u64) -> Result<(), String> {
        let relative = path.strip_prefix(root).unwrap_or(path);
        digest.update(slash_path(relative).as_bytes());
        digest.update([0]);
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("cannot inspect package entry {}: {error}", path.display()))?;
        let kind = metadata.file_type();
        if kind.is_symlink() {
            digest.update(b"L");
            let target = fs::read_link(path)
                .map_err(|error| format!("cannot read package link {}: {error}", path.display()))?;
            digest.update(target.to_string_lossy().as_bytes());
        } else if kind.is_dir() {
            digest.update(b"D");
            let mut entries = fs::read_dir(path)
                .map_err(|error| {
                    format!("cannot scan package directory {}: {error}", path.display())
                })?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("cannot scan package directory: {error}"))?;
            entries.sort();
            for entry in entries {
                visit(root, &entry, digest, size)?;
            }
        } else if kind.is_file() {
            digest.update(b"F");
            let bytes = fs::read(path)
                .map_err(|error| format!("cannot read package file {}: {error}", path.display()))?;
            digest.update(&bytes);
            *size = size
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| "package directory is too large to report".to_owned())?;
        } else {
            return Err(format!(
                "unsupported special package entry: {}",
                path.display()
            ));
        }
        digest.update([0xff]);
        Ok(())
    }
    let mut digest = Sha256::new();
    let mut size = 0;
    visit(root, root, &mut digest, &mut size)?;
    Ok((format!("{:x}", digest.finalize()), size))
}

fn verify_package(directory: &Path) -> Result<(), String> {
    let root = fs::canonicalize(directory).map_err(|error| {
        format!(
            "cannot open package directory {}: {error}",
            directory.display()
        )
    })?;
    let manifest_path = root.join("PACKAGE.json");
    let metadata: guion_json::Value =
        guion_json::from_slice(&fs::read(&manifest_path).map_err(|error| {
            format!(
                "cannot read package report {}: {error}",
                manifest_path.display()
            )
        })?)
        .map_err(|error| {
            format!(
                "invalid package report {}: {error}",
                manifest_path.display()
            )
        })?;
    let package_schema = metadata["schema_version"].as_u64();
    if !matches!(package_schema, Some(1 | 2)) {
        return Err(
            "unsupported package report schema; rebuild with a compatible Guion CLI".into(),
        );
    }
    let expected_target = format!("{}-{}", env::consts::OS, env::consts::ARCH);
    if metadata["target"].as_str() != Some(&expected_target) {
        return Err(format!(
            "package target mismatch: this host is {expected_target}, package targets {}",
            metadata["target"].as_str().unwrap_or("an unknown target")
        ));
    }
    verify_package_file(
        &root,
        "app.gub",
        metadata["artifact_sha256"].as_str(),
        None,
        "artifact",
    )?;
    verify_package_file(
        &root,
        RUNTIME_FILE,
        metadata["runtime_sha256"].as_str(),
        metadata["runtime_size_bytes"].as_u64(),
        "Guion runtime",
    )?;
    if let Some(notices) = metadata
        .get("rust_notices")
        .filter(|value| !value.is_null())
    {
        verify_package_file(
            &root,
            "licenses/RUST-DEPENDENCIES.md",
            notices["inventory_sha256"].as_str(),
            None,
            "Rust dependency inventory",
        )?;
        let rust_root = package_file(&root, "licenses/rust", "Rust dependency notices")?;
        if !rust_root.is_dir() {
            return Err(
                "package verification failed: Rust dependency notice directory is missing".into(),
            );
        }
        let (digest, size) = sha256_tree(&rust_root)?;
        if Some(digest.as_str()) != notices["files_sha256"].as_str()
            || Some(size) != notices["files_size_bytes"].as_u64()
        {
            return Err(
                "package verification failed: Rust dependency notice integrity check failed".into(),
            );
        }
    }
    let resources = metadata["resources"]
        .as_array()
        .ok_or("invalid package report: resources must be an array")?;
    for resource in resources {
        let path = resource["path"]
            .as_str()
            .ok_or("invalid package report: resource path is missing")?;
        let digest = resource["sha256"].as_str();
        let size = resource["size_bytes"].as_u64();
        verify_package_file(&root, path, digest, size, "resource")?;
    }
    if let Some(expected) = metadata["native_dependency_report_sha256"].as_str() {
        verify_package_file(
            &root,
            "NATIVE-DEPENDENCIES.json",
            Some(expected),
            None,
            "native dependency report",
        )?;
        let native_report: guion_json::Value = guion_json::from_slice(
            &fs::read(root.join("NATIVE-DEPENDENCIES.json"))
                .map_err(|error| format!("cannot read native dependency report: {error}"))?,
        )
        .map_err(|error| format!("invalid native dependency report: {error}"))?;
        if native_report["unresolved"]
            .as_array()
            .is_none_or(|items| !items.is_empty())
        {
            return Err(
                "package verification failed: native dependency report is incomplete".into(),
            );
        }
        let images = native_report["images"]
            .as_array()
            .ok_or("invalid native dependency report: images must be an array")?;
        for image in images {
            let path = image["path"]
                .as_str()
                .ok_or("invalid native dependency report: image path is missing")?;
            let owner = image["owner"]
                .as_object()
                .ok_or("invalid native dependency report: image owner is missing")?;
            let owner_kind = owner
                .get("kind")
                .and_then(guion_json::Value::as_str)
                .ok_or("invalid native dependency report: image owner kind is missing")?;
            if path.contains("site-packages") && owner_kind != "python_distribution" {
                return Err(format!(
                    "package verification failed: native Python image has no distribution owner: {path}"
                ));
            }
            verify_package_file(
                &root,
                path,
                image["sha256"].as_str(),
                image["size_bytes"].as_u64(),
                "native image",
            )?;
        }
        if let Some(cached_images) = native_report
            .get("cached_images")
            .and_then(guion_json::Value::as_array)
        {
            for image in cached_images {
                let path = image["path"]
                    .as_str()
                    .ok_or("invalid native dependency report: cached image path is missing")?;
                let owner = image["owner"]
                    .as_object()
                    .ok_or("invalid native dependency report: cached image owner is missing")?;
                if !path.starts_with(".uv-cache/")
                    || !path.contains("/archive-v")
                    || owner.get("kind").and_then(guion_json::Value::as_str)
                        != Some("python_distribution")
                    || owner.get("environment").and_then(guion_json::Value::as_str)
                        != Some("offline-wheel-cache")
                {
                    return Err(format!(
                        "package verification failed: cached native image provenance is invalid: {path}"
                    ));
                }
                let name = owner
                    .get("name")
                    .and_then(guion_json::Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or(
                        "invalid native dependency report: cached image owner name is missing",
                    )?;
                let version = owner
                    .get("version")
                    .and_then(guion_json::Value::as_str)
                    .filter(|version| !version.is_empty())
                    .ok_or(
                        "invalid native dependency report: cached image owner version is missing",
                    )?;
                let record = owner
                    .get("record")
                    .and_then(guion_json::Value::as_str)
                    .ok_or(
                        "invalid native dependency report: cached owner RECORD path is missing",
                    )?;
                if !record.starts_with(".uv-cache/") || !record.ends_with(".dist-info/RECORD") {
                    return Err(format!(
                        "package verification failed: cached native owner RECORD path is invalid for {name} {version}"
                    ));
                }
                if !package_file(&root, record, "cached Python distribution RECORD")?.is_file() {
                    return Err(format!(
                        "package verification failed: cached Python distribution RECORD is missing for {name} {version}"
                    ));
                }
                verify_package_file(
                    &root,
                    path,
                    image["sha256"].as_str(),
                    image["size_bytes"].as_u64(),
                    "cached native image",
                )?;
            }
        }
    }
    if !metadata["python_runtime"].is_null() {
        #[cfg(not(feature = "python-interop"))]
        {
            return Err(
                "verifying this package requires the optional `python-interop` feature".into(),
            );
        }
        #[cfg(feature = "python-interop")]
        {
            let python = &metadata["python_runtime"];
            verify_package_file(
                &root,
                "toolchains/uv",
                python["uv_sha256"].as_str(),
                None,
                "bundled uv executable",
            )?;
            verify_package_file(
                &root,
                ".guion/python-bridge/uv.lock",
                python["uv_lock_sha256"].as_str(),
                None,
                "Python dependency lock",
            )?;
            let python_root = package_file(&root, "python", "Python runtime")?;
            if !python_root.is_dir() {
                return Err(
                    "package verification failed: Python runtime directory is missing".into(),
                );
            }
            let (digest, size) = dependencies::sha256_tree(&python_root)?;
            if Some(digest.as_str()) != python["python_runtime_sha256"].as_str()
                || Some(size) != python["python_runtime_size_bytes"].as_u64()
            {
                return Err(
                    "package verification failed: Python runtime integrity check failed".into(),
                );
            }
            if package_schema.unwrap_or(1) >= 2 {
                let cache_root =
                    package_file(&root, ".uv-cache", "offline Python dependency cache")?;
                if !cache_root.is_dir() {
                    return Err(
                        "package verification failed: offline Python dependency cache is missing"
                            .into(),
                    );
                }
                let (cache_digest, cache_size) =
                    dependencies::sha256_python_cache_payload(&cache_root)?;
                if Some(cache_digest.as_str()) != python["python_cache_sha256"].as_str()
                    || Some(cache_size) != python["python_cache_size_bytes"].as_u64()
                {
                    return Err(
                        "package verification failed: offline Python cache integrity check failed"
                            .into(),
                    );
                }
            }
            verify_package_file(
                &root,
                "PYTHON-DEPENDENCIES.json",
                python["dependency_report_sha256"].as_str(),
                None,
                "Python dependency report",
            )?;
            let dependency_report: guion_json::Value = guion_json::from_slice(
                &fs::read(root.join("PYTHON-DEPENDENCIES.json"))
                    .map_err(|error| format!("cannot read Python dependency report: {error}"))?,
            )
            .map_err(|error| format!("invalid Python dependency report: {error}"))?;
            let packages = dependency_report["packages"]
                .as_array()
                .ok_or("invalid Python dependency report: packages must be an array")?;
            let native_report: guion_json::Value = guion_json::from_slice(
                &fs::read(root.join("NATIVE-DEPENDENCIES.json"))
                    .map_err(|error| format!("cannot read native dependency report: {error}"))?,
            )
            .map_err(|error| format!("invalid native dependency report: {error}"))?;
            for image in native_report["images"]
                .as_array()
                .ok_or("invalid native dependency report: images must be an array")?
            {
                let path = image["path"].as_str().unwrap_or_default();
                if !path.contains("site-packages") {
                    continue;
                }
                let owner = &image["owner"];
                let name = owner["name"]
                    .as_str()
                    .ok_or("invalid native dependency report: Python owner name is missing")?;
                let version = owner["version"]
                    .as_str()
                    .ok_or("invalid native dependency report: Python owner version is missing")?;
                let environment = owner["environment"].as_str().ok_or(
                    "invalid native dependency report: Python owner environment is missing",
                )?;
                let package = packages.iter().find(|package| {
                package["name"].as_str() == Some(name)
                    && package["version"].as_str() == Some(version)
                    && package["environment"].as_str() == Some(environment)
            }).ok_or_else(|| format!(
                "package verification failed: native image owner {name} {version} is absent from Python dependency report"
            ))?;
                if owner["license_status"] != package["license_status"]
                    || owner["license_files"] != package["license_files"]
                {
                    return Err(format!(
                    "package verification failed: native image owner license metadata disagrees with Python dependency report for {name} {version}"
                ));
                }
                let record = owner["record"].as_str().ok_or(
                    "invalid native dependency report: Python owner RECORD path is missing",
                )?;
                if !package_file(&root, record, "Python distribution RECORD")?.is_file() {
                    return Err(format!(
                    "package verification failed: Python distribution RECORD is not a regular file: {record}"
                ));
                }
            }
            for package in packages {
                let files = package["license_files"]
                    .as_array()
                    .ok_or("invalid Python dependency report: license_files must be an array")?;
                for file in files {
                    verify_package_file(
                        &root,
                        file["path"]
                            .as_str()
                            .ok_or("invalid Python dependency report: license path is missing")?,
                        file["sha256"].as_str(),
                        file["size_bytes"].as_u64(),
                        "Python dependency license",
                    )?;
                }
            }
            let runtime_components = dependency_report["runtime_components"]
                .as_array()
                .ok_or("invalid Python dependency report: runtime_components must be an array")?;
            for component in runtime_components {
                let files = component["license_files"].as_array().ok_or(
                    "invalid Python dependency report: runtime license_files must be an array",
                )?;
                for file in files {
                    verify_package_file(
                        &root,
                        file["path"].as_str().ok_or(
                            "invalid Python dependency report: runtime license path is missing",
                        )?,
                        file["sha256"].as_str(),
                        file["size_bytes"].as_u64(),
                        "Python runtime license",
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn package_file(root: &Path, relative: &str, label: &str) -> Result<std::path::PathBuf, String> {
    let relative_path = Path::new(relative);
    if relative_path.as_os_str().is_empty()
        || relative_path.is_absolute()
        || relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("invalid {label} path in package report"));
    }
    let path = root.join(relative_path);
    let canonical = fs::canonicalize(&path).map_err(|error| {
        format!("package verification failed: {label} is missing or unreadable: {error}")
    })?;
    if !canonical.starts_with(root) {
        return Err(format!(
            "package verification failed: {label} escapes the package directory"
        ));
    }
    Ok(canonical)
}

fn verify_package_file(
    root: &Path,
    relative: &str,
    expected_digest: Option<&str>,
    expected_size: Option<u64>,
    label: &str,
) -> Result<(), String> {
    let path = package_file(root, relative, label)?;
    if !path.is_file() {
        return Err(format!(
            "package verification failed: {label} is not a regular file"
        ));
    }
    let (actual_digest, actual_size) = sha256_path(&path)?;
    if Some(actual_digest.as_str()) != expected_digest
        || expected_size.is_some_and(|size| size != actual_size)
    {
        return Err(format!(
            "package verification failed: {label} integrity check failed"
        ));
    }
    Ok(())
}

fn package_resources(
    manifest: &guion_toml::Value,
    root: &std::path::Path,
) -> Result<Vec<(std::path::PathBuf, std::path::PathBuf)>, String> {
    use std::collections::BTreeSet;
    use std::path::{Component, Path};

    let Some(package) = manifest.get("package") else {
        return Ok(Vec::new());
    };
    let package = package
        .as_table()
        .ok_or("guion.toml [package] must be a table")?;
    if let Some(key) = package.keys().find(|key| key.as_str() != "resources") {
        return Err(format!("unsupported guion.toml [package] field `{key}`"));
    }
    let Some(resources) = package.get("resources") else {
        return Ok(Vec::new());
    };
    let resources = resources
        .as_array()
        .ok_or("guion.toml [package].resources must be an array of project-relative file paths")?;
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(resources.len());
    let reserved = [
        "app.gub",
        "guion.toml",
        "guion.lock",
        RUNTIME_FILE,
        "guion",
        "app.vrb",
        "veritas.toml",
        "veritas.lock",
        "veritas",
        LAUNCHER_FILE,
        "run",
        "PACKAGE.txt",
        "PACKAGE.json",
        "PYTHON-DEPENDENCIES.json",
        "NATIVE-DEPENDENCIES.json",
        "python",
        "licenses",
        ".uv-cache",
        ".guion",
        ".veritas",
        "toolchains",
    ];
    for value in resources {
        let raw = value
            .as_str()
            .ok_or("guion.toml [package].resources entries must be strings")?;
        let relative = Path::new(raw);
        if relative.as_os_str().is_empty()
            || relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(format!(
                "package resource `{raw}` must be a relative path without `.` or `..` components"
            ));
        }
        if reserved
            .iter()
            .any(|name| package_host::paths_meet(relative, Path::new(name)))
        {
            return Err(format!(
                "package resource `{raw}` uses a path reserved by the package runtime"
            ));
        }
        if !seen.insert(relative.to_path_buf()) {
            return Err(format!("duplicate package resource `{raw}`"));
        }
        let source = root
            .join(relative)
            .canonicalize()
            .map_err(|error| format!("package resource `{raw}` cannot be resolved: {error}"))?;
        if !source.starts_with(root) || !source.is_file() {
            return Err(format!(
                "package resource `{raw}` must be a file inside the project root"
            ));
        }
        result.push((source, relative.to_path_buf()));
    }
    Ok(result)
}

fn build_metadata(
    policy: HostPolicy,
    artifact: &Artifact,
    project_root: &std::path::Path,
) -> Result<BuildMetadata, String> {
    let source_sha256 = artifact
        .compiled_source_sha256
        .clone()
        .ok_or("compiler did not attach a source digest to this build")?;
    let dependency_lock_sha256 = dependency_lock_digest(project_root)?;
    Ok(BuildMetadata {
        metadata_schema_version: 1,
        compiler_version: env!("CARGO_PKG_VERSION").to_owned(),
        target: format!("{}-{}", env::consts::OS, env::consts::ARCH),
        source_sha256: Some(source_sha256),
        dependency_lock_sha256,
        resource_limits: ResourceLimits {
            instruction_limit: policy.instruction_limit,
            allocation_limit_bytes: policy.allocation_limit_bytes,
            call_depth_limit: policy.call_depth_limit,
            output_limit_bytes: policy.output_limit_bytes,
            max_integer_digits: policy.max_integer_digits,
            max_text_bytes: policy.max_text_bytes,
            max_collection_items: policy.max_collection_items,
            max_parallelism: policy.max_parallelism,
            max_file_bytes: policy.max_file_bytes,
        },
        packages: native_packages::locked_package_identities(project_root, &artifact.sources)?,
    })
}

fn dependency_lock_digest(root: &std::path::Path) -> Result<Option<String>, String> {
    let locks = [
        ("project lock", project_lock_path(root)),
        (
            "Python bridge lock",
            project_bridge_root(root).join("uv.lock"),
        ),
    ];
    let mut digest = Sha256::new();
    let mut found = false;
    for (identity, path) in locks {
        if path.is_file() {
            let bytes = fs::read(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            digest.update(identity.as_bytes());
            digest.update([0]);
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
            found = true;
        }
    }
    Ok(found.then(|| format!("{:x}", digest.finalize())))
}

/// A plain-English line for a native-compile rejection code.
fn speed_advice(code: &str, reason: &str) -> String {
    match code {
        "recursive_function" => format!(
            "{reason}. On this target a call depth limit above 256 keeps recursion in the interpreter; keep the limit at 256 or below for machine code."
        ),
        "integer_digit_limit" => format!(
            "{reason}. Raise max_integer_digits to 19 or more to get machine code."
        ),
        "text_append_to_local" => "this function appends to a text variable; the interpreter does that in place, so it is left there on purpose.".to_owned(),
        "callee_requires_vm" => format!("{reason}. A function is only compiled when everything it calls is."),
        "unsupported_types_or_control_flow" => "the machine-code path cannot prove this function's types, or it passes a list, map or text on to be updated in place, which the interpreter does faster. The program still runs; it just has no machine code here.".to_owned(),
        _ => reason.to_owned(),
    }
}

/// `guion inspect --speed`: for each function, whether it runs as machine code or in the
/// interpreter, and when it is in the interpreter, why and where.
fn speed_report(
    artifact: &Artifact,
    json: bool,
    project_integer_digits: usize,
) -> Result<ExitCode, String> {
    let call_depth_limit = artifact
        .build_metadata
        .as_ref()
        .map(|metadata| metadata.resource_limits.call_depth_limit)
        .unwrap_or_else(|| HostPolicy::default().call_depth_limit);
    let max_integer_digits = artifact
        .build_metadata
        .as_ref()
        .map(|metadata| metadata.resource_limits.max_integer_digits)
        .map_or(project_integer_digits, |digits| {
            digits.min(project_integer_digits)
        });
    let policy = HostPolicy {
        call_depth_limit,
        max_integer_digits,
        ..HostPolicy::default()
    };
    let instance = Runtime::new()
        .load(artifact.clone(), policy)
        .map_err(|error| format!("cannot load the program: {error:?}"))?;
    let profile = instance.native_compile_profile();
    let rejected: std::collections::HashMap<String, guion_json::Value> = profile
        ["rejected_functions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry["name"].as_str()?.to_owned(), entry.clone())))
        .collect();
    let mut rows = Vec::new();
    for function in &artifact.functions {
        // Functions from the standard library and packages are listed too, but only a
        // function written in this project has a line worth reporting.
        let line = function
            .code
            .first()
            .map_or(0, |instruction| instruction.span.line);
        let entry = rejected.get(&function.name);
        let blocking_line = entry
            .and_then(|entry| entry["blocking_instruction"].as_str())
            .and_then(|text| {
                text.split(|c: char| !c.is_ascii_digit())
                    .find(|part| !part.is_empty())
                    .and_then(|digits| digits.parse::<usize>().ok())
            })
            .and_then(|ip| function.code.get(ip))
            .map(|instruction| instruction.span.line);
        rows.push(guion_json::json!({
            "function": function.name,
            "line": line,
            "runs_as": if entry.is_some() { "interpreter" } else { "machine code" },
            "reason_code": entry.map(|entry| entry["reason_code"].clone()),
            "reason": entry.map(|entry| entry["reason"].clone()),
            "blocking_line": blocking_line,
        }));
    }
    if json {
        println!("{}", guion_json::json!({ "functions": rows }));
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "how each function runs (machine code is the fast path; the interpreter is the fallback):"
    );
    for row in &rows {
        let name = row["function"].as_str().unwrap_or("?");
        if row["runs_as"] == "machine code" {
            println!("  {name}: machine code");
        } else {
            let at = row["blocking_line"]
                .as_u64()
                .map(|line| format!(" (blocked near line {line})"))
                .unwrap_or_default();
            let code = row["reason_code"].as_str().unwrap_or("?");
            println!(
                "  {name}: interpreter, {code}{at}\n    {}",
                speed_advice(code, row["reason"].as_str().unwrap_or(""))
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn display_type(ty: &guion_model::Type) -> String {
    use guion_model::Type;
    match ty {
        Type::Int => "Int".into(),
        Type::Float64 => "Float64".into(),
        Type::Record(name) => name.clone(),
        Type::Bool => "Bool".into(),
        Type::Text => "Text".into(),
        Type::Bytes => "Bytes".into(),
        Type::Unit => "Unit".into(),
        Type::TaskError => "TaskError".into(),
        Type::Json => "Json".into(),
        Type::JsonError => "JsonError".into(),
        Type::FileError => "FileError".into(),
        Type::HttpError => "HttpError".into(),
        Type::NativeResource(name) => name.clone(),
        Type::Array(element) => format!("Array[{}]", element.name()),
        Type::List(item) => format!("List[{}]", display_type(item)),
        Type::Map(item) => format!("Map[Text, {}]", display_type(item)),
        Type::IntMap(item) => format!("Map[Int, {}]", display_type(item)),
        Type::RecordApp(name, arguments) => format!(
            "{name}[{}]",
            arguments
                .iter()
                .map(display_type)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Type::Task(item) => format!("Task[{}]", display_type(item)),
        Type::Channel(item) => format!("Channel[{}]", display_type(item)),
        Type::Option(item) => format!("Option[{}]", display_type(item)),
        Type::Result(ok, err) => format!("Result[{}, {}]", display_type(ok), display_type(err)),
        Type::Fn(parameters, result) => format!(
            "fn({}) -> {}",
            parameters
                .iter()
                .map(display_type)
                .collect::<Vec<_>>()
                .join(", "),
            display_type(result)
        ),
    }
}

/// The library's exported modules and every module of its own that they offer on with
/// `pub import`, at any depth, as paths from the library's root. What another package or the
/// standard library declares is not the library's.
fn offered_modules(project_root: &Path, exports: &[String]) -> Vec<String> {
    let mut offered = exports.to_vec();
    let mut at = 0;
    while let Some(module) = offered.get(at) {
        at += 1;
        let module_path = project_root.join(module);
        let Ok(source) = fs::read_to_string(&module_path) else {
            continue;
        };
        for line in source.lines() {
            let Some(import) = line
                .trim()
                .strip_prefix("pub ")
                .and_then(|rest| import_path(rest.trim_start()))
                .filter(|import| !import.starts_with("std:") && !import.starts_with("pkg:"))
            else {
                continue;
            };
            let Some((path, _)) = lint_import_source(import, &module_path, project_root) else {
                continue;
            };
            // Import paths hold no `.` or `..`, so this is the name the compiler gives the module.
            let Some(name) = path
                .strip_prefix(project_root)
                .ok()
                .and_then(|path| path.to_str())
                .map(|path| path.replace('\\', "/"))
            else {
                continue;
            };
            if !offered.contains(&name) {
                offered.push(name);
            }
        }
    }
    offered
}

/// The functions the library offers: those declared in the modules of `offered_modules`. Modules
/// whose names clash get an `@module/N/` prefix that points back at their source.
fn library_functions<'a>(
    artifact: &'a Artifact,
    project_root: &Path,
    exports: &[String],
) -> Vec<&'a guion_model::Function> {
    let exports = offered_modules(project_root, exports);
    let declared: BTreeSet<String> = exports
        .iter()
        .filter_map(|export| fs::read_to_string(project_root.join(export)).ok())
        .flat_map(|text| function_declarations(&text))
        .map(|declaration| declaration.name)
        .collect();
    let mut functions = Vec::new();
    for function in &artifact.functions {
        let belongs = match function.name.strip_prefix("@module/") {
            Some(rest) => {
                let (module_id, name) = rest.split_once('/').unwrap_or(("", rest));
                module_id
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| artifact.sources.get(index))
                    .is_some_and(|identity| exports.iter().any(|export| export == identity))
                    && declared.contains(name)
            }
            None => declared.contains(function.name.as_str()),
        };
        if belongs {
            functions.push(function);
        }
    }
    functions
}

/// Effects (including those of callees) found in the functions the library offers.
fn library_used_effects(
    source: &str,
    artifact: &Artifact,
    project_root: &Path,
    exports: &[String],
) -> BTreeSet<String> {
    let inspected = inspection_report(source, artifact, project_root, false);
    let mut used = BTreeSet::new();
    for function in library_functions(artifact, project_root, exports) {
        if let Some(effects) = inspected["functions"][function.name.as_str()]["effects"].as_array()
        {
            used.extend(effects.iter().filter_map(|e| e.as_str().map(str::to_owned)));
        }
    }
    used
}

/// The host functions the library's own functions can reach, as `namespace:function`.
fn library_used_host_calls(
    source: &str,
    artifact: &Artifact,
    project_root: &Path,
    exports: &[String],
) -> BTreeSet<String> {
    let inspected = inspection_report(source, artifact, project_root, false);
    let mut used = BTreeSet::new();
    for function in library_functions(artifact, project_root, exports) {
        if let Some(names) = inspected["functions"][function.name.as_str()]["host_calls"].as_array()
        {
            used.extend(names.iter().filter_map(|e| e.as_str().map(str::to_owned)));
        }
    }
    used
}

/// Hosts the library's own functions name in string literals, each with the first function that
/// names it. A literal that starts with a URL scheme (`http`, `https`, `ws`, `wss`) names its
/// host, so a literal base such as `"https://host/api"` that a path is added to counts. A literal
/// without a scheme (`"host"`, `"host/v2"`, `"host:8443"`) counts only when it names a host the
/// library declares, because any other text could be anything. Hosts built entirely at run time
/// are not visible here.
fn library_literal_hosts(
    artifact: &Artifact,
    project_root: &Path,
    exports: &[String],
    declared: &BTreeSet<String>,
) -> std::collections::BTreeMap<String, String> {
    let mut hosts = std::collections::BTreeMap::new();
    for function in library_functions(artifact, project_root, exports) {
        for instruction in &function.code {
            instruction.op.each_literal_text(&mut |text| {
                let host = if ["http://", "https://", "ws://", "wss://"]
                    .iter()
                    .any(|scheme| text.starts_with(scheme))
                {
                    guion_http::Url::parse(text)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
                } else {
                    bare_declared_host(text, declared)
                };
                if let Some(host) = host {
                    let name = function
                        .name
                        .rsplit('/')
                        .next()
                        .unwrap_or(&function.name)
                        .to_owned();
                    hosts.entry(host).or_insert(name);
                }
            });
        }
    }
    hosts
}

/// The declared host a scheme-less literal names: the text up to a `/`, minus a `:port`.
fn bare_declared_host(text: &str, declared: &BTreeSet<String>) -> Option<String> {
    let authority = text.split('/').next().unwrap_or("");
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    declared.contains(&host).then_some(host)
}

/// Whether what `main` reaches can change files, and the host functions it reaches.
fn check_facts(path: &str, artifact: &Artifact, project_root: &Path) -> (bool, Vec<String>) {
    let inspection = inspection_report(path, artifact, project_root, false);
    let host_calls = inspection["host_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|call| call["reachable_from_entry"] == true)
        .filter_map(|call| call["function"].as_str().map(str::to_owned))
        .collect();
    (entry_writes_files(&inspection), host_calls)
}

/// The `guion_check_report` of a program that compiled.
fn check_report(
    path: &str,
    artifact: &Artifact,
    writes_files: bool,
    host_calls: &[String],
) -> guion_json::Value {
    let mut report = guion_json::json!({
        "schema_version": 1,
        "kind": "guion_check_report",
        "source": path,
        "status": "passed",
        "function_count": artifact.functions.len(),
        "writes_files": writes_files
    });
    if !host_calls.is_empty() {
        report["effects"] = guion_json::json!(["host.call"]);
        report["host_calls"] = guion_json::json!(host_calls);
    }
    report
}

/// What `check` finds about a library project beyond its compiling.
struct LibraryCheck {
    surface: Option<String>,
    warnings: Vec<String>,
    errors: Vec<String>,
}

/// Checks a library's exports and compares what they reach with what the manifest declares. None
/// for a project that is not a library.
fn check_library(
    path: &str,
    artifact: &Artifact,
    project_root: &Path,
) -> Result<Option<LibraryCheck>, String> {
    let Some(surface) = native_packages::check_library_surface(project_root)? else {
        return Ok(None);
    };
    let mut library = LibraryCheck {
        surface: Some(surface),
        warnings: Vec::new(),
        errors: Vec::new(),
    };
    if let Some((exports, declared)) = native_packages::library_declaration(project_root)? {
        let used = library_used_effects(path, artifact, project_root, &exports);
        let (mut errors, mut warnings) = declared.compare_with_effects(&used);
        let used_host_calls = library_used_host_calls(path, artifact, project_root, &exports);
        let (call_errors, call_warnings) = declared.compare_with_host_calls(&used_host_calls);
        errors.extend(call_errors);
        warnings.extend(call_warnings);
        let declared_hosts: BTreeSet<String> = declared
            .network
            .iter()
            .map(|host| host.to_ascii_lowercase())
            .collect();
        let hosts = library_literal_hosts(artifact, project_root, &exports, &declared_hosts);
        let (host_errors, host_warnings) = declared.compare_with_hosts(&used, &hosts);
        errors.extend(host_errors);
        warnings.extend(host_warnings);
        library.errors = errors;
        library.warnings = warnings;
    }
    Ok(Some(library))
}

/// What `guion inspect --json` prints: the inspection report with each package's effects.
fn inspect_report(path: &str, artifact: &Artifact, project_root: &Path) -> guion_json::Value {
    let mut report = inspection_report(path, artifact, project_root, path.ends_with(".gub"));
    report["package_effects"] = api_report(path, project_root, artifact)["package_effects"].clone();
    report
}

fn inspection_report(
    source: &str,
    artifact: &Artifact,
    project_root: &Path,
    artifact_without_project: bool,
) -> guion_json::Value {
    let mut direct_effects = vec![BTreeSet::<String>::new(); artifact.functions.len()];
    let mut calls = vec![BTreeSet::<usize>::new(); artifact.functions.len()];
    let mut python_calls = vec![BTreeSet::<usize>::new(); artifact.functions.len()];
    let mut host_calls = vec![BTreeSet::<usize>::new(); artifact.functions.len()];
    for (function_index, function) in artifact.functions.iter().enumerate() {
        for instruction in &function.code {
            match &instruction.op {
                // A function value takes on its function's effects where it is formed;
                // calling through it adds nothing further.
                Op::Call(target, _) | Op::MakeFn(target) | Op::MakeClosure(target, _) => {
                    calls[function_index].insert(*target);
                }
                Op::ParallelMap(target) => {
                    calls[function_index].insert(*target);
                }
                Op::PythonCall(target, _) | Op::PythonCallKw(target, _, _) => {
                    python_calls[function_index].insert(*target);
                }
                Op::HostCall(target, _) => {
                    host_calls[function_index].insert(*target);
                }
                _ => {}
            }
            direct_effects[function_index].extend(
                effects::op_effects(&instruction.op)
                    .iter()
                    .map(|&kind| kind.to_owned()),
            );
        }
    }
    let mut effects = direct_effects.clone();
    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..artifact.functions.len() {
            let mut joined = effects[index].clone();
            for target in &calls[index] {
                if let Some(callee_effects) = effects.get(*target) {
                    joined.extend(callee_effects.iter().cloned());
                }
            }
            if joined != effects[index] {
                effects[index] = joined;
                changed = true;
            }
        }
    }
    // Every host function a function can reach, directly or through what it calls.
    let mut host_reach = host_calls.clone();
    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..artifact.functions.len() {
            let mut joined = host_reach[index].clone();
            for target in &calls[index] {
                if let Some(callee) = host_reach.get(*target) {
                    joined.extend(callee.iter().copied());
                }
            }
            if joined != host_reach[index] {
                host_reach[index] = joined;
                changed = true;
            }
        }
    }
    let host_names = |targets: &BTreeSet<usize>| -> Vec<String> {
        targets
            .iter()
            .filter_map(|target| artifact.externals.get(*target))
            .map(|external| format!("{}:{}", external.module, external.callable))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    let mut reachable = BTreeSet::new();
    let mut pending = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
        .into_iter()
        .collect::<Vec<_>>();
    while let Some(index) = pending.pop() {
        if !reachable.insert(index) {
            continue;
        }
        if let Some(targets) = calls.get(index) {
            pending.extend(targets.iter().copied());
        }
    }
    let functions = artifact
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| {
            let names = calls[index]
                .iter()
                .filter_map(|target| artifact.functions.get(*target))
                .map(|function| function.name.clone())
                .collect::<Vec<_>>();
            (
                function.name.clone(),
                guion_json::json!({
                "direct_effects": direct_effects[index].iter().collect::<Vec<_>>(),
                "effects": effects[index].iter().collect::<Vec<_>>(),
                "host_calls": host_names(&host_reach[index]),
                "calls": names,
                "entry_reachable": reachable.contains(&index),
                }),
            )
        })
        .collect::<guion_json::Map<_, _>>();
    let used_host = host_calls
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    let used_python = python_calls
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    let entry_network_grant_required = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
        .and_then(|index| effects.get(index))
        .is_some_and(|effects| effects.contains("network.http"));
    let entry_socket_grant_required = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
        .and_then(|index| effects.get(index))
        .is_some_and(|effects| effects.contains("network.socket"));
    let entry_process_grant_required = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
        .and_then(|index| effects.get(index))
        .is_some_and(|effects| effects.contains("process.spawn"));
    let entry_clock_grant_required = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry)
        .and_then(|index| effects.get(index))
        .is_some_and(|effects| effects.contains("clock.read"));
    let entry_index = artifact
        .functions
        .iter()
        .position(|function| function.name == artifact.entry);
    let required_effects = entry_index
        .and_then(|index| effects.get(index))
        .cloned()
        .unwrap_or_default();
    let manifest_path = project_manifest_path(project_root);
    let (manifest_grants, manifest_provenance) = if manifest_path.is_file() {
        match runtime_policy(project_root) {
            Ok(policy) => {
                let mut hosts = policy
                    .allowed_http_hosts
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>();
                hosts.sort();
                let mut commands = policy.allowed_commands.iter().cloned().collect::<Vec<_>>();
                commands.sort();
                let mut socket_connect = policy.allowed_connect.iter().cloned().collect::<Vec<_>>();
                socket_connect.sort();
                let mut socket_bind = policy.allowed_bind.iter().cloned().collect::<Vec<_>>();
                socket_bind.sort();
                (
                    guion_json::json!({
                        "provenance": "guion.toml",
                        "network_hosts": hosts,
                        "clock_enabled": policy.allow_clock,
                        "process_commands": commands,
                        "socket_connect": socket_connect,
                        "socket_bind": socket_bind,
                    }),
                    "guion.toml",
                )
            }
            Err(error) => (
                guion_json::json!({
                    "provenance": "invalid_manifest",
                    "network_hosts": null,
                    "clock_enabled": null,
                    "diagnostic": error,
                }),
                "invalid_manifest",
            ),
        }
    } else if artifact_without_project {
        (
            guion_json::json!({
                "provenance": "artifact_without_project_manifest",
                "network_hosts": null,
                "clock_enabled": null,
            }),
            "artifact_without_project_manifest",
        )
    } else {
        (
            guion_json::json!({
                "provenance": "no_project_manifest",
                "network_hosts": null,
                "clock_enabled": null,
            }),
            "no_project_manifest",
        )
    };
    let network_assessment = if !entry_network_grant_required {
        "not_required"
    } else if manifest_provenance == "invalid_manifest" {
        "invalid_manifest"
    } else if manifest_provenance != "guion.toml" {
        "unknown_external_runner"
    } else if manifest_grants["network_hosts"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        "missing"
    } else {
        "present_but_target_dynamic"
    };
    let clock_assessment = if !entry_clock_grant_required {
        "not_required"
    } else if manifest_provenance == "invalid_manifest" {
        "invalid_manifest"
    } else if manifest_provenance != "guion.toml" {
        "unknown_external_runner"
    } else if manifest_grants["clock_enabled"] == true {
        "present"
    } else {
        "missing"
    };
    let filesystem_assessment = |effect: &str| {
        if required_effects.contains(effect) {
            "unknown_external_runner"
        } else {
            "not_required"
        }
    };
    guion_json::json!({
        "schema_version": 1,
        "kind": "guion_inspection_report",
        "source": source,
        "artifact_format": artifact.format_version,
        "entry": artifact.entry,
        "capability_claim": "static_bytecode_reachability_not_sandbox",
        "analysis_scope": "reachable direct calls and parallel_map worker functions; host effects are categorized from bytecode operations",
        "required_effects": required_effects.iter().collect::<Vec<_>>(),
        "manifest_grants": manifest_grants,
        "grant_assessment": {
            "network_http": network_assessment,
            "clock_read": clock_assessment,
            "filesystem_read": filesystem_assessment("filesystem.read"),
            "filesystem_write": filesystem_assessment("filesystem.write"),
            "caller_cli_grants": "not_supplied_to_inspect",
        },
        "functions": functions,
        "python_calls": artifact.externals.iter().enumerate().filter(|(_, external)| external.kind == guion_model::ExternalKind::Python).map(|(index, external)| guion_json::json!({
            "name": external.name,
            "module": external.module,
            "callable": external.callable,
            "effect": "opaque_external",
            "reachable_from_entry": reachable.iter().any(|function| python_calls[*function].contains(&index)),
            "declaration_used": used_python.contains(&index),
            "declared_types_are_not_effect_proofs": true,
        })).collect::<Vec<_>>(),
        "host_calls": artifact.externals.iter().enumerate().filter(|(_, external)| external.kind == guion_model::ExternalKind::Host).map(|(index, external)| guion_json::json!({
            "function": format!("{}:{}", external.module, external.callable),
            "name": external.name,
            "parameters": external.parameter_names.iter().zip(&external.parameters).map(|(name, ty)| guion_json::json!({"name": name, "type": display_type(ty)})).collect::<Vec<_>>(),
            "result": display_type(&external.result),
            "effect": "host.call",
            "reachable_from_entry": reachable.iter().any(|function| host_calls[*function].contains(&index)),
            "declaration_used": used_host.contains(&index),
            "grant": {"manifest_key": "[capabilities].host", "run_option": null, "grant_model": "the embedding application grants and provides the function; guion run provides none"},
        })).collect::<Vec<_>>(),
        "network_grant": {
            "required_for_entry": entry_network_grant_required,
            "manifest_key": "[network].hosts",
            "run_option": "guion run --allow-http-host HOST",
            "grant_model": "exact hostname; network access is denied when no grant is present",
            "runtime_supplied_urls_require_an_explicit_hostname_grant": true,
        },
        "socket_grant": {
            "required_for_entry": entry_socket_grant_required,
            "manifest_key": "[sockets].connect / [sockets].bind",
            "run_option": "guion run --allow-connect HOST:PORT --allow-bind HOST:PORT",
            "grant_model": "exact host and port (or host:*); connecting, sending datagrams and binding are denied without a matching entry; every call has a timeout and size cap",
        },
        "process_grant": {
            "required_for_entry": entry_process_grant_required,
            "manifest_key": "[process].commands",
            "run_option": "guion run --allow-command NAME",
            "grant_model": "exact command name; every command is denied when no grant is present; no shell, cleared environment, timeout and output caps apply",
        },
        "clock_grant": {
            "required_for_entry": entry_clock_grant_required,
            "manifest_key": "[clock].enabled",
            "run_option": "guion run --allow-clock",
            "grant_model": "wall-clock reads are denied unless explicitly enabled",
            "local_date_uses_host_process_time_zone": true,
        },
    })
}

fn api_report(source: &str, project_root: &Path, artifact: &Artifact) -> guion_json::Value {
    let package_roots = native_packages::load_locked_roots(project_root).unwrap_or_default();
    let standard_root = compiler_driver::standard_library_root();
    let source_texts = artifact
        .sources
        .iter()
        .filter_map(|identity| {
            let source_path = if let Some(relative) = identity.strip_prefix("std:") {
                standard_root.as_ref()?.join(relative)
            } else if let Some(package_path) = identity.strip_prefix("pkg:") {
                let (package, relative) = package_path.split_once('/')?;
                package_roots.get(package)?.join(relative)
            } else {
                project_root.join(identity)
            };
            let source_path = source_module_path(&source_path);
            Some((identity.clone(), fs::read_to_string(source_path).ok()?))
        })
        .collect::<Vec<_>>();
    let declarations = source_texts
        .iter()
        .flat_map(|(identity, text)| {
            function_declarations(text)
                .into_iter()
                .map(move |declaration| {
                    (
                        identity.clone(),
                        declaration.name,
                        declaration.parameters,
                        declaration.public,
                    )
                })
        })
        .collect::<Vec<_>>();
    let deprecations = source_texts
        .iter()
        .map(|(identity, text)| (identity.clone(), function_deprecations(text)))
        .collect::<BTreeMap<_, _>>();
    let inspected = inspection_report(source, artifact, project_root, false);
    // Hidden functions the compiler lifts closures into are not part of a program's API.
    let functions = artifact.functions.iter().filter(|function| !function.name.contains("lambda@")).map(|function| {
        let (module_id, base_name) = if let Some(rest) = function.name.strip_prefix("@module/") {
            let (module_id, name) = rest.split_once('/').unwrap_or(("", rest));
            (module_id.parse::<usize>().ok(), name)
        } else { (None, function.name.as_str()) };
        let selected = module_id.and_then(|index| artifact.sources.get(index)).and_then(|identity| {
            declarations.iter().find(|(source, name, _, _)| source == identity && name == base_name)
        }).or_else(|| declarations.iter().find(|(_, name, _, public)| name == base_name && (*public || module_id.is_none())));
        let parameter_names = selected.map(|(_, _, names, _)| names.clone()).unwrap_or_default();
        let parameters = function.parameters.iter().enumerate().map(|(index, ty)| {
            let declared = parameter_names.get(index);
            let mut parameter = guion_json::json!({
                "name": declared.map_or_else(|| format!("arg{}", index + 1), |(name, _)| name.clone()),
                "type": display_type(ty),
            });
            if let Some((_, Some(default))) = declared {
                parameter["default"] = guion_json::json!(default);
            }
            parameter
        }).collect::<Vec<_>>();
        let effects = inspected["functions"].get(&function.name).and_then(|entry| entry["effects"].as_array()).cloned().unwrap_or_default();
        let mut entry = guion_json::json!({
            "name": function.name,
            "source": selected.map(|(source, _, _, _)| source.as_str()),
            "parameters": parameters,
            "result": display_type(&function.result),
            "effects": effects,
            "host_calls": inspected["functions"].get(&function.name).and_then(|entry| entry["host_calls"].as_array()).cloned().unwrap_or_default(),
            "profile_requirements": if !artifact.has_python_externals() { Vec::<String>::new() } else { vec!["python-interop".to_owned()] },
        });
        if let Some((source, name, _, _)) = selected {
            if let Some((since, replacement)) = deprecations.get(source).and_then(|marked| marked.get(name)) {
                entry["deprecated"] = deprecation_json(since, replacement);
            }
        }
        entry
    }).collect::<Vec<_>>();
    let required_stdlib = artifact
        .sources
        .iter()
        .filter_map(|identity| {
            identity
                .strip_prefix("std:")
                .map(|module| module.trim_end_matches(".gu").to_owned())
        })
        .collect::<BTreeSet<_>>();
    let available_stdlib = standard_root
        .as_deref()
        .map(list_stdlib_modules)
        .unwrap_or_default();
    let packages = artifact
        .sources
        .iter()
        .filter_map(|identity| {
            identity
                .strip_prefix("pkg:")
                .and_then(|name| name.split_once('/').map(|(package, _)| package.to_owned()))
        })
        .collect::<BTreeSet<_>>();
    let mut report = guion_json::json!({
        "schema_version": 2,
        "kind": "guion_api_report",
        "source": source,
        "functions": functions,
        "python_functions": artifact.externals.iter().filter(|external| external.kind == guion_model::ExternalKind::Python).map(|external| guion_json::json!({
            "name": external.name,
            "module": external.module,
            "callable": external.callable,
            "parameters": external.parameter_names.iter().zip(&external.parameters).map(|(name, ty)| guion_json::json!({"name": name, "type": display_type(ty)})).collect::<Vec<_>>(),
            "result": display_type(&external.result),
            "effect": "opaque_python_call",
            "profile_requirement": "python-interop",
        })).collect::<Vec<_>>(),
        "host_functions": artifact.externals.iter().filter(|external| external.kind == guion_model::ExternalKind::Host).map(|external| guion_json::json!({
            "function": format!("{}:{}", external.module, external.callable),
            "name": external.name,
            "parameters": external.parameter_names.iter().zip(&external.parameters).map(|(name, ty)| guion_json::json!({"name": name, "type": display_type(ty)})).collect::<Vec<_>>(),
            "result": display_type(&external.result),
            "effect": "host.call",
        })).collect::<Vec<_>>(),
        "records": artifact.records.iter().map(|record| guion_json::json!({
            "name": record.name.as_str(),
            "fields": record.fields.iter().map(|field| guion_json::json!({"name": field.name, "type": display_type(&field.ty)})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "standard_library": {
            "profile": "core",
            "available_modules": available_stdlib,
            "required_modules": required_stdlib,
        },
        "native_packages": packages,
        "package_effects": package_effects_report(&functions, &packages, project_root),
        "optional_profiles": if !artifact.has_python_externals() { Vec::<String>::new() } else { vec!["python-interop".to_owned()] },
        "capabilities": inspected["network_grant"],
    });
    // Constants leave nothing in the artifact of their own, so they are read from the sources.
    let constants = source_texts
        .iter()
        .flat_map(|(identity, text)| {
            constant_declarations(text)
                .into_iter()
                .map(move |constant| {
                    guion_json::json!({
                        "name": constant.name,
                        "source": identity,
                        "type": constant.ty,
                        "value": constant.value,
                        "public": constant.public,
                    })
                })
        })
        .collect::<Vec<_>>();
    if !constants.is_empty() {
        report["constants"] = guion_json::Value::Array(constants);
    }
    report
}

/// Per linked package, the union of the effects of the functions it defines (a function's effects
/// already include everything it reaches, in this package, another package or the standard
/// library), and, when the project keeps `[approved-capabilities.NAME]`, what that approval does
/// not cover. A package function that calls into another package is attributed to the caller's
/// package with the callee's effects, so an approval is checked against what really runs.
fn package_effects_report(
    functions: &[guion_json::Value],
    packages: &BTreeSet<String>,
    project_root: &Path,
) -> guion_json::Value {
    let approved = native_packages::project_approved_capabilities(project_root)
        .ok()
        .flatten();
    let mut report = guion_json::Map::new();
    for package in packages {
        let prefix = format!("pkg:{package}/");
        let mut effects = BTreeSet::<String>::new();
        let mut host_calls = BTreeSet::<String>::new();
        for function in functions {
            if function["source"]
                .as_str()
                .is_some_and(|s| s.starts_with(&prefix))
            {
                host_calls.extend(
                    function["host_calls"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.as_str().map(str::to_owned)),
                );
                effects.extend(
                    function["effects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.as_str().map(str::to_owned)),
                );
            }
        }
        let (approved_json, beyond) = match &approved {
            Some(map) => {
                let entry = map.get(package).cloned().unwrap_or_default();
                let mut beyond = entry.uncovered_effects(&effects);
                beyond.extend(entry.uncovered_host_calls(&host_calls));
                (entry.to_toml_json(), beyond)
            }
            None => (guion_json::Value::Null, Vec::new()),
        };
        report.insert(
            package.clone(),
            guion_json::json!({
                "effects": effects.iter().collect::<Vec<_>>(),
                "host_calls": host_calls.iter().collect::<Vec<_>>(),
                "approved": approved_json,
                "beyond_approved": beyond,
            }),
        );
    }
    guion_json::Value::Object(report)
}

/// With `[approved-capabilities]` in the project manifest, a program whose linked packages reach
/// effects beyond their approval does not check, build or run.
fn enforce_approved_package_effects(
    source: &str,
    project_root: &Path,
    artifact: &Artifact,
) -> Result<(), String> {
    // Nothing to approve unless the project has installed a package (which always writes a lock),
    // so a project that links none pays no analysis cost.
    if !project_lock_path(project_root).is_file()
        || native_packages::project_approved_capabilities(project_root)?.is_none()
    {
        return Ok(());
    }
    let report = api_report(source, project_root, artifact);
    let mut lines = Vec::new();
    for (package, entry) in report["package_effects"].as_object().into_iter().flatten() {
        for beyond in entry["beyond_approved"].as_array().into_iter().flatten() {
            if let Some(beyond) = beyond.as_str() {
                lines.push(format!("  {package}: {beyond}"));
            }
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    Err(format!(
        "linked packages reach effects beyond what the project approved:\n{}\nwiden [approved-capabilities.NAME] in guion.toml, or remove the call",
        lines.join("\n")
    ))
}

/// How many more brackets a line opens than it closes, and the line without its comment.
pub(crate) fn line_brackets(line: &str) -> (isize, &str) {
    let mut open = 0;
    let mut at = 0;
    while let Some(byte) = line.as_bytes().get(at) {
        match byte {
            b'"' => {
                at = guion_compiler::scan_text(line.as_bytes(), at).end;
                continue;
            }
            b'#' => return (open, &line[..at]),
            b'(' | b'[' | b'{' => open += 1,
            b')' | b']' | b'}' => open -= 1,
            _ => {}
        }
        at += 1;
    }
    (open, line)
}

/// The statements of a source file, each with the index of the line it starts on. A line that
/// ends inside brackets is joined to the ones after it, without their comments.
pub(crate) fn logical_lines(source: &str) -> Vec<(usize, std::borrow::Cow<'_, str>)> {
    use std::borrow::Cow;
    let mut statements: Vec<(usize, Cow<'_, str>)> = Vec::new();
    let mut open = 0isize;
    for (index, line) in source.lines().enumerate() {
        let (change, code) = line_brackets(line);
        // A declaration at the margin ends a statement whose bracket was never closed, as while
        // one is being typed, so what follows is still read.
        if ["fn ", "pub ", "record ", "enum ", "let ", "import "]
            .iter()
            .any(|keyword| line.starts_with(keyword))
        {
            open = 0;
        }
        match statements.last_mut() {
            Some((_, statement)) if open > 0 => {
                let more = code.trim();
                if !more.is_empty() {
                    let statement = statement.to_mut();
                    statement.truncate(line_brackets(statement).1.trim_end().len());
                    if !statement.ends_with(['(', '[', '{']) && !more.starts_with([')', ']', '}']) {
                        statement.push(' ');
                    }
                    statement.push_str(more);
                }
            }
            _ => statements.push((index, Cow::Borrowed(line))),
        }
        open = (open + change).max(0);
    }
    statements
}

/// A function as its source line declares it.
struct FunctionDeclaration {
    name: String,
    /// Each parameter's name, and its default value as written if it has one.
    parameters: Vec<(String, Option<String>)>,
    public: bool,
}

fn function_declarations(source: &str) -> Vec<FunctionDeclaration> {
    let mut declarations = Vec::new();
    for (_, line) in logical_lines(source) {
        let trimmed = line.trim_start();
        let (signature, public) = if let Some(signature) = trimmed.strip_prefix("pub fn ") {
            (signature, true)
        } else if let Some(signature) = trimmed.strip_prefix("fn ") {
            (signature, false)
        } else {
            continue;
        };
        let Some(open) = signature.find('(') else {
            continue;
        };
        let name = signature[..open].trim();
        let Some(parameters) = split_signature_parameters(&signature[open + 1..]) else {
            continue;
        };
        let parameters = parameters
            .into_iter()
            .filter_map(|parameter| {
                let (name, rest) = parameter.split_once(':')?;
                // A type holds no `=`, so the first one starts the default value.
                let default = rest
                    .split_once('=')
                    .map(|(_, value)| value.trim().to_owned());
                Some((name.trim().to_owned(), default))
            })
            .collect();
        declarations.push(FunctionDeclaration {
            name: name.to_owned(),
            parameters,
            public,
        });
    }
    declarations
}

/// A top-level `let` as written: its name, the type after the name if one is written, the value,
/// and whether it is `pub`.
struct ConstantDeclaration {
    name: String,
    ty: Option<String>,
    value: String,
    public: bool,
}

fn constant_declarations(source: &str) -> Vec<ConstantDeclaration> {
    let mut declarations = Vec::new();
    for (_, line) in logical_lines(source) {
        let (declaration, public) = match line.strip_prefix("pub ") {
            Some(rest) => (rest, true),
            None => (&*line, false),
        };
        let Some(declaration) = declaration.strip_prefix("let ") else {
            continue;
        };
        let code = line_brackets(declaration).1;
        let Some((target, value)) = code.split_once('=') else {
            continue;
        };
        let (name, ty) = match target.split_once(':') {
            Some((name, ty)) => (name, Some(ty.trim().to_owned())),
            None => (target, None),
        };
        declarations.push(ConstantDeclaration {
            name: name.trim().to_owned(),
            ty,
            value: value.trim().to_owned(),
            public,
        });
    }
    declarations
}

/// Parse one `# deprecated(since 0.3.0): use NAME` doc-comment line (VERSIONING.md section 7).
fn parse_deprecation_comment(line: &str) -> Option<(String, String)> {
    let rest = line
        .trim_start()
        .strip_prefix('#')?
        .trim_start()
        .strip_prefix("deprecated(since ")?;
    let (since, rest) = rest.split_once(')')?;
    let replacement = rest.strip_prefix(':')?.trim_start().strip_prefix("use ")?;
    let replacement = replacement.trim();
    let since = since.trim();
    (!since.is_empty() && !replacement.is_empty() && !replacement.contains(char::is_whitespace))
        .then(|| (since.to_owned(), replacement.to_owned()))
}

/// What each public function does: the first sentence of the block of `#` lines directly above its
/// `pub fn`.
fn function_summaries(source: &str) -> BTreeMap<String, String> {
    let lines = logical_lines(source)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>();
    let mut summaries = BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(signature) = line.trim_start().strip_prefix("pub fn ") else {
            continue;
        };
        let name = signature
            .split(['(', '['])
            .next()
            .unwrap_or_default()
            .trim();
        let mut block = lines[..index]
            .iter()
            .rev()
            .map(|above| above.trim())
            .take_while(|above| above.starts_with('#'))
            .filter(|above| parse_deprecation_comment(above).is_none())
            .map(|above| above.trim_start_matches('#').trim())
            .collect::<Vec<_>>();
        block.reverse();
        let text = block.join(" ");
        let text = text.trim();
        let first = text.find(". ").map_or(text, |end| &text[..=end]);
        if !first.is_empty() {
            summaries.insert(name.to_owned(), first.to_owned());
        }
    }
    summaries
}

/// What the source says about a public record and about its fields.
#[derive(Default)]
struct RecordComments {
    summary: Option<String>,
    fields: BTreeMap<String, String>,
    /// Every field with its type, as written, but for the private ones.
    declared: Vec<(String, String)>,
    /// The private fields, which only the module's own functions can give a value.
    private: Vec<(String, String)>,
    /// The fields in the order written, each `name: Type` with its `priv`.
    lines: Vec<(String, String)>,
    /// `[T]` for a generic record: a program that only imports the module has no type for it to
    /// be compiled with.
    generic: Option<String>,
}

impl RecordComments {
    /// The record as a program declares it, with what the source says of each field beside it.
    fn declaration(&self, name: &str) -> String {
        let mut text = format!("record {name}{}:", self.generic.as_deref().unwrap_or(""));
        for (field, line) in &self.lines {
            text.push_str(&format!("\n    {line}"));
            if let Some(comment) = self.fields.get(field) {
                text.push_str(&format!("  # {comment}"));
            }
        }
        text
    }

    /// The call that makes a value, when a program can make one.
    fn construct(&self, name: &str) -> Option<String> {
        self.private.is_empty().then(|| {
            let fields = self
                .declared
                .iter()
                .map(|(field, _)| field.as_str())
                .collect::<Vec<_>>();
            format!("{name}({})", fields.join(", "))
        })
    }
}

/// Said where a record has private fields, in place of the call that makes one.
const MADE_BY_ITS_MODULE: &str = "only by a function of its module, as it has private fields";

/// An enum as a program declares it.
fn enum_declaration(name: &str, variants: &[String]) -> String {
    format!("enum {name}:\n    {}", variants.join("\n    "))
}

/// The call that makes a value of an enum: of the first variant that holds values, or the name of
/// the first when none does.
fn enum_construct(variants: &[String]) -> String {
    let variant = variants
        .iter()
        .find(|variant| variant.contains('('))
        .or(variants.first())
        .map_or("", String::as_str);
    let Some((name, _)) = variant.split_once('(') else {
        return variant.to_owned();
    };
    let values = signature_parameters(variant)
        .iter()
        .map(|parameter| parameter.split(':').next().unwrap_or_default().trim())
        .collect::<Vec<_>>();
    format!("{name}({})", values.join(", "))
}

/// The parameters between the brackets of `name(a: A, b: B)`, each as written.
fn signature_parameters(signature: &str) -> Vec<&str> {
    let inside = signature
        .split_once('(')
        .and_then(|(_, rest)| rest.rsplit_once(')'))
        .map_or("", |(inside, _)| inside);
    let mut depth = 0usize;
    inside
        .split(|character: char| {
            match character {
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth == 0 && character == ','
        })
        .map(str::trim)
        .filter(|parameter| !parameter.is_empty())
        .collect()
}

/// The enums `source` declares, as `guion doc --json` has them.
fn enum_reports(source: &str) -> guion_json::Value {
    enum_declarations(source)
        .into_iter()
        .map(|(name, variants)| {
            guion_json::json!({
                "name": name,
                "declaration": enum_declaration(&name, &variants),
                "construct": enum_construct(&variants),
                "variants": variants,
            })
        })
        .collect::<Vec<_>>()
        .into()
}

/// Adds the generic records, which an importing program is compiled without.
fn add_generic_records(
    report: &mut guion_json::Value,
    comments: &BTreeMap<String, RecordComments>,
) {
    if let Some(records) = report["records"].as_array_mut() {
        for (name, found) in comments {
            let Some(generics) = &found.generic else {
                continue;
            };
            records.push(guion_json::json!({
                "name": name,
                "type_parameters": generics,
                "fields": found
                    .lines
                    .iter()
                    .filter_map(|(name, line)| {
                        let (_, ty) = line.split_once(": ")?;
                        Some(guion_json::json!({ "name": name, "type": ty }))
                    })
                    .collect::<Vec<_>>(),
            }));
        }
    }
}

/// Adds to each record what its source says: the comments, the declaration, the call that makes
/// one and which fields are private.
fn describe_records(report: &mut guion_json::Value, comments: &BTreeMap<String, RecordComments>) {
    for record in report["records"].as_array_mut().into_iter().flatten() {
        let Some(name) = record["name"].as_str().map(str::to_owned) else {
            continue;
        };
        let Some(found) = comments.get(&name) else {
            continue;
        };
        record["declaration"] = guion_json::json!(found.declaration(&name));
        if let Some(construct) = found.construct(&name) {
            record["construct"] = guion_json::json!(construct);
        }
        if let Some(summary) = &found.summary {
            record["summary"] = guion_json::json!(summary);
        }
        for field in record["fields"].as_array_mut().into_iter().flatten() {
            let Some(field_name) = field["name"].as_str().map(str::to_owned) else {
                continue;
            };
            if let Some(summary) = found.fields.get(&field_name) {
                field["summary"] = guion_json::json!(summary);
            }
            if found
                .private
                .iter()
                .any(|(private, _)| *private == field_name)
            {
                field["private"] = guion_json::json!(true);
            }
        }
    }
}

/// The declared enums and records of a report: each block as a program would write it, and under
/// it how a value is made.
fn declaration_lines(report: &guion_json::Value) -> Vec<String> {
    let mut lines = Vec::new();
    for declared in report["enums"].as_array().into_iter().flatten() {
        lines.extend(declared["declaration"].as_str().map(str::to_owned));
        let others = declared["variants"]
            .as_array()
            .is_some_and(|variants| variants.len() > 1);
        lines.push(format!(
            "make one: {}{}",
            declared["construct"].as_str().unwrap_or("?"),
            if others { ", or another variant" } else { "" }
        ));
    }
    for record in report["records"].as_array().into_iter().flatten() {
        let Some(declaration) = record["declaration"].as_str() else {
            continue;
        };
        lines.push(declaration.to_owned());
        lines.push(format!(
            "make one: {}",
            record["construct"].as_str().unwrap_or(MADE_BY_ITS_MODULE)
        ));
        if let Some(summary) = record["summary"].as_str() {
            lines.push(format!("    {summary}"));
        }
    }
    lines
}

/// The comments of each `pub record`: the block of `#` lines directly above it (the block at the
/// top of a file is the file's own), and for a field the `#` lines directly above it and the
/// comment on its line.
fn record_comments(source: &str) -> BTreeMap<String, RecordComments> {
    fn text(comment: &str) -> &str {
        comment.trim().trim_start_matches('#').trim()
    }
    let lines = source.lines().collect::<Vec<_>>();
    let mut records = BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(rest) = line.strip_prefix("pub record ") else {
            continue;
        };
        let name = rest.split([':', '[']).next().unwrap_or_default().trim();
        let generic = rest.find('[').map(|at| {
            line_brackets(&rest[at..])
                .1
                .trim()
                .trim_end_matches(':')
                .to_owned()
        });
        let mut found = RecordComments {
            generic,
            ..RecordComments::default()
        };
        let start = lines[..index]
            .iter()
            .rposition(|above| !above.starts_with('#'))
            .map_or(0, |at| at + 1);
        if start > 0 {
            let block = lines[start..index]
                .iter()
                .map(|above| text(above))
                .filter(|above| !above.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            found.summary = (!block.is_empty()).then_some(block);
        }
        let mut above: Vec<&str> = Vec::new();
        for line in &lines[index + 1..] {
            if line.trim().is_empty() {
                above.clear();
                continue;
            }
            if !line.starts_with([' ', '\t']) {
                break;
            }
            let code = line_brackets(line).1;
            let comment = text(&line[code.len()..]);
            if !comment.is_empty() {
                above.push(comment);
            }
            if let Some((field, ty)) = code.split_once(':') {
                let (field, ty) = (field.trim(), ty.trim());
                let (name, fields) = match field.strip_prefix("priv ") {
                    Some(name) => (name.trim(), &mut found.private),
                    None => (field, &mut found.declared),
                };
                fields.push((name.to_owned(), ty.to_owned()));
                found
                    .lines
                    .push((name.to_owned(), format!("{field}: {ty}")));
                let field = name;
                if !above.is_empty() {
                    found
                        .fields
                        .insert(field.trim().to_owned(), above.join(" "));
                }
                above.clear();
            }
        }
        records.insert(name.to_owned(), found);
    }
    records
}

/// The deprecation markers of a module's public functions: name to (since, replacement). The
/// marker is a comment line in the block of `#` lines directly above `pub fn`.
fn function_deprecations(source: &str) -> BTreeMap<String, (String, String)> {
    let lines = logical_lines(source)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>();
    let mut deprecations = BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(signature) = line.trim_start().strip_prefix("pub fn ") else {
            continue;
        };
        let Some(name) = signature.split('(').next().map(str::trim) else {
            continue;
        };
        let marker = lines[..index]
            .iter()
            .rev()
            .take_while(|above| above.trim_start().starts_with('#'))
            .find_map(|above| parse_deprecation_comment(above));
        if let Some(marker) = marker {
            deprecations.insert(name.to_owned(), marker);
        }
    }
    deprecations
}

fn deprecation_json(since: &str, replacement: &str) -> guion_json::Value {
    guion_json::json!({"since": since, "use": replacement})
}

/// The parameters in the text that follows a declaration's `(`, up to the `)` that closes it.
/// A parameter of function type and a default value have brackets and commas of their own, and
/// a default value may have text that holds them.
fn split_signature_parameters(text: &str) -> Option<Vec<&str>> {
    let mut result = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut after_text = 0;
    for (index, character) in text.char_indices() {
        if index < after_text {
            continue;
        }
        match character {
            '"' => after_text = guion_compiler::scan_text(text.as_bytes(), index).end,
            '[' | '(' | '{' => depth += 1,
            ')' if depth == 0 => {
                if !text[start..index].trim().is_empty() {
                    result.push(text[start..index].trim());
                }
                return Some(result);
            }
            ']' | ')' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                result.push(text[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    None
}

fn list_stdlib_modules(root: &Path) -> Vec<String> {
    fn visit(root: &Path, current: &Path, output: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        let mut entries = entries.filter_map(Result::ok).collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                visit(root, &entry.path(), output);
            } else if kind.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "vr")
            {
                if let Ok(relative) = entry.path().strip_prefix(root) {
                    output.push(
                        relative
                            .with_extension("")
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
    }
    let mut modules = Vec::new();
    visit(root, root, &mut modules);
    modules
}

/// Names of the shipped standard-library modules, sorted. Reads the same root `std:` imports
/// resolve against.
fn shipped_std_module_names() -> Result<Vec<String>, String> {
    let root = compiler_driver::standard_library_root()
        .ok_or_else(|| "no standard-library root was found".to_owned())?;
    let mut names = fs::read_dir(&root)
        .map_err(|error| format!("cannot read {}: {error}", root.display()))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            (path.is_file() && path.extension().is_some_and(|extension| extension == "gu"))
                .then(|| {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                })
                .flatten()
        })
        .collect::<Vec<_>>();
    names.sort();
    Ok(names)
}

/// The public surface of one shipped module: the `guion_api_report` of a program that imports
/// it, narrowed to the functions and records the module itself declares publicly.
fn std_module_report(name: &str) -> Result<guion_json::Value, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let standard_root = compiler_driver::standard_library_root()
        .ok_or_else(|| "no standard-library root was found".to_owned())?;
    let module_text = fs::read_to_string(source_module_path(&standard_root.join(name)))
        .map_err(|error| format!("cannot read std:{name}: {error}"))?;
    let public_functions = function_declarations(&module_text)
        .into_iter()
        .filter(|declaration| declaration.public)
        .map(|declaration| declaration.name)
        .collect::<BTreeSet<_>>();
    let record_names = module_text
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("pub record ")?;
            // `pub record Ready[T]:` declares `Ready`.
            let name = rest.split([':', '[']).next().unwrap_or_default();
            Some(name.trim().to_owned())
        })
        .collect::<BTreeSet<_>>();
    let scratch = env::temp_dir().join(format!(
        "guion-doc-std-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&scratch)
        .map_err(|error| format!("cannot create {}: {error}", scratch.display()))?;
    let entry = scratch.join("main.gu");
    let result = (|| {
        fs::write(
            &entry,
            format!("import \"std:{name}\"\n\nfn main() -> Int:\n    return 0\n"),
        )
        .map_err(|error| format!("cannot write {}: {error}", entry.display()))?;
        let artifact = compile_project(&entry, &scratch)
            .map_err(|error| render_diagnostic(&format!("std:{name}"), &error))?;
        Ok::<_, String>(api_report(&format!("std:{name}"), &scratch, &artifact))
    })();
    let _ = fs::remove_dir_all(&scratch);
    let mut report = result?;
    let identity = format!("std:{name}");
    if let Some(functions) = report["functions"].as_array_mut() {
        functions.retain(|function| {
            function["source"].as_str() == Some(identity.as_str())
                && function["name"]
                    .as_str()
                    .is_some_and(|function| public_functions.contains(function))
        });
    }
    if let Some(records) = report["records"].as_array_mut() {
        records.retain(|record| {
            record["name"]
                .as_str()
                .is_some_and(|record| record_names.contains(record))
        });
    }
    let comments = record_comments(&module_text);
    add_generic_records(&mut report, &comments);
    describe_records(&mut report, &comments);
    let deprecations = function_deprecations(&module_text);
    let summaries = function_summaries(&module_text);
    if let Some(functions) = report["functions"].as_array_mut() {
        for function in functions {
            if let Some(summary) = function["name"]
                .as_str()
                .and_then(|name| summaries.get(name))
            {
                function["summary"] = guion_json::json!(summary);
            }
            let marker = function["name"]
                .as_str()
                .and_then(|name| deprecations.get(name))
                .cloned();
            if let Some((since, replacement)) = marker {
                function["deprecated"] = deprecation_json(&since, &replacement);
            }
        }
    }
    report["python_functions"] = guion_json::json!([]);
    report["builtins"] = guion_json::Value::Array(lsp::module_builtins(name));
    report["enums"] = enum_reports(&module_text);
    // The module's summary: its leading `# std:NAME: ...` comment lines, the first being the
    // one `guion doc --list` shows.
    let summary_prefix = format!("# std:{name}: ");
    let summary = module_text
        .lines()
        .take_while(|line| {
            line.starts_with('#')
                || line.starts_with("import ")
                || line.starts_with("pub import ")
                || line.is_empty()
        })
        .filter_map(|line| line.strip_prefix(summary_prefix.as_str()))
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    if !summary.is_empty() {
        report["summary"] = guion_json::json!(summary);
    }
    Ok(report)
}

/// One line for each shipped module: its name and what it is for. The parts of `std:formula`,
/// which have no summary of their own to list, share one line.
fn std_module_list(known: &[String]) -> Result<String, String> {
    let root = compiler_driver::standard_library_root()
        .ok_or_else(|| "no standard-library root was found".to_owned())?;
    let mut lines = Vec::new();
    for name in known {
        let text = fs::read_to_string(source_module_path(&root.join(name)))
            .map_err(|error| format!("cannot read std:{name}: {error}"))?;
        let prefix = format!("# std:{name}: ");
        let summary = text
            .lines()
            .find_map(|line| line.strip_prefix(prefix.as_str()))
            .unwrap_or_default();
        lines.push(format!("std:{name}  {summary}").trim_end().to_owned());
    }
    Ok(lines.join("\n"))
}

/// The public enums a module declares, each with its variants as they are written.
fn enum_declarations(source: &str) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    let mut open = false;
    for line in source.lines() {
        if let Some(rest) = line.strip_prefix("pub enum ") {
            let name = rest.split([':', '[']).next().unwrap_or_default().trim();
            found.push((name.to_owned(), Vec::new()));
            open = true;
            continue;
        }
        let code = line_brackets(line).1.trim();
        if code.is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            open = false;
        } else if open {
            if let Some((_, variants)) = found.last_mut() {
                variants.push(code.to_owned());
            }
        }
    }
    found
}

/// The forms a `for` header takes, which are not functions and so are in no catalog of them.
const FOR_FORMS: [&str; 2] = ["range", "enumerate"];

/// What `guion doc NAME` says about the built-in types that are not records, the constructors that
/// are not functions and the forms of a `for` header.
fn built_in_type_doc(name: &str) -> Option<&'static str> {
    Some(match name {
        "FileError" => "built in type FileError: the failure of a file or text operation. Read `.code`, `.message`, `.line` and `.column`; `f\"{problem}\"` shows all of it.",
        "JsonError" => "built in type JsonError: the failure of a JSON operation. Read `.code`, `.message`, `.line` and `.column`.",
        "HttpError" => "built in type HttpError: the failure of an HTTP call. Read `.code` and `.message`.",
        "TaskError" => "built in type TaskError: the failure of a task. Read `.code`, `.message` and `.index`.",
        "Result" => "built in type Result[T, E]: `Ok(value)` or `Err(error)`. Take it apart with `match` or `?`; `is_ok`, `unwrap` and `error` test and take.",
        "Option" => "built in type Option[T]: `Some(value)` or `None`. Take it apart with `match`; `is_some` and `unwrap` test and take.",
        "None" => "built in: None, the `Option` that holds no value; `Some(value)` is the other. Where nothing says which Option it is, write the type: `let found: Option[Int] = None`.",
        "range" => "built in, for a `for` header only: `for i in range(end):`, `range(start, end)` or `range(start, end, step)`. From `start` (0) up to `end` and not `end` itself; a negative step counts down. For a list of the same numbers, `list_range(start, end)` or `list_range_step(start, end, step)`. No import needed.",
        "enumerate" => "built in, for a `for` header only: `for index, item in enumerate(items):` numbers the items of a list or set from 0. No import needed.",
        "Unit" => "built in type Unit: no value of interest. Its one value is `()`, as in `Ok(())`.",
        _ => return None,
    })
}

/// `guion doc [--json] NAME`: a word that names no file is a function, a record or part of the
/// language to look up. `None` when the arguments are a file's.
fn doc_by_name(args: &[String]) -> Result<Option<String>, String> {
    let json = args.iter().any(|arg| arg == "--json");
    let words = args
        .iter()
        .filter(|arg| *arg != "--json")
        .cloned()
        .collect::<Vec<_>>();
    // `else if` and `not in` are two words.
    let target = words.join(" ");
    let word = !target.is_empty()
        && target
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    let symbol_in_a_module = target.starts_with("std:") && target.contains('.');
    let topics = syntax_topics::find(&target);
    if !symbol_in_a_module && (Path::new(&target).exists() || !(word || !topics.is_empty())) {
        return Ok(None);
    }
    let text = mcp::doc_text(&target)?;
    Ok(Some(if json {
        guion_json::json!({
            "schema_version": 1,
            "kind": "guion_doc_name",
            "name": target,
            "text": text,
            "syntax": syntax_topics::as_json(topics),
        })
        .to_string()
    } else {
        text
    }))
}

/// `guion doc --search WORD...`: every topic of the language, function, record, enum and built-in whose name or
/// description holds all the words, those whose name does first.
fn doc_search(words: &[String]) -> Result<String, String> {
    const SHOWN: usize = 40;
    let words = words
        .iter()
        .map(|word| word.to_lowercase())
        .collect::<Vec<_>>();
    let root = compiler_driver::standard_library_root()
        .ok_or_else(|| "no standard-library root was found".to_owned())?;
    let mut by_name = Vec::new();
    let mut by_summary = Vec::new();
    // A keyword or sign that is exactly what was searched for comes before everything else.
    let exact = syntax_topics::find(&words.join(" "));
    let syntax_line = |topic: &syntax_topics::Topic| {
        format!(
            "syntax: {}  (guion doc {})  {}",
            topic.name,
            shell_word(topic.name),
            topic.first_sentence()
        )
    };
    let mut consider = |name: &str, line: String, summary: &str| {
        let name = name.to_lowercase();
        if words.iter().all(|word| name.contains(word.as_str())) {
            by_name.push(line);
        } else {
            let text = format!("{name} {}", summary.to_lowercase());
            if words.iter().all(|word| text.contains(word.as_str())) {
                by_summary.push(line);
            }
        }
    };
    for topic in syntax_topics::all() {
        if !exact.iter().any(|found| found.name == topic.name) {
            let names = topic.all_words().collect::<Vec<_>>().join(" ");
            consider(&names, syntax_line(topic), topic.text);
        }
    }
    for (name, signature, summary) in lsp::builtin_entries() {
        let line = format!("built in: {signature}  {summary}");
        consider(&name, line.trim_end().to_owned(), &summary);
    }
    for name in FOR_FORMS {
        let text = built_in_type_doc(name).unwrap_or_default();
        consider(name, format!("{name}: {text}"), text);
    }
    for module in shipped_std_module_names()? {
        let source = fs::read_to_string(source_module_path(&root.join(&module)))
            .map_err(|error| format!("cannot read std:{module}: {error}"))?;
        let summaries = function_summaries(&source);
        let records = record_comments(&source);
        let enums = enum_declarations(&source);
        for (_, line) in logical_lines(&source) {
            let Some(declared) = line.strip_prefix("pub ") else {
                continue;
            };
            let declared = line_brackets(declared).1.trim().trim_end_matches(':');
            let (signature, rest) = if let Some(rest) = declared.strip_prefix("fn ") {
                (rest, rest)
            } else if let Some(rest) = declared
                .strip_prefix("record ")
                .or_else(|| declared.strip_prefix("enum "))
            {
                (declared, rest)
            } else {
                continue;
            };
            let name = rest.split(['(', '[']).next().unwrap_or_default().trim();
            // A record comes with its fields and an enum with its variants.
            let (signature, summary) = if let Some(record) = records
                .get(name)
                .filter(|_| signature.starts_with("record "))
            {
                let fields = record
                    .declared
                    .iter()
                    .map(|(field, ty)| format!("{field}: {ty}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let made = record.construct(name);
                (
                    format!(
                        "{signature} with fields {fields}; make one: {}",
                        made.as_deref().unwrap_or(MADE_BY_ITS_MODULE)
                    ),
                    record.summary.as_deref().unwrap_or_default(),
                )
            } else if let Some((_, variants)) = enums
                .iter()
                .find(|(declared, _)| declared == name && signature.starts_with("enum "))
            {
                (
                    format!(
                        "{signature} with variants {}; make one: {}",
                        variants.join(", "),
                        enum_construct(variants)
                    ),
                    "",
                )
            } else {
                (
                    signature.to_owned(),
                    summaries.get(name).map_or("", String::as_str),
                )
            };
            let line = format!("std:{module}: {signature}  (import \"std:{module}\")  {summary}");
            consider(name, line.trim_end().to_owned(), summary);
        }
    }
    by_name.append(&mut by_summary);
    // The spreadsheet formula engine's internals share many words with everyday names.
    by_name.sort_by_key(|line| line.starts_with("std:formula"));
    by_name.splice(0..0, exact.into_iter().map(syntax_line));
    if by_name.is_empty() {
        return Err(format!(
            "nothing is named or described with `{}`",
            words.join(" ")
        ));
    }
    let more = by_name.len().saturating_sub(SHOWN);
    by_name.truncate(SHOWN);
    if more > 0 {
        by_name.push(format!("and {more} more; add a word to narrow the search"));
    }
    Ok(by_name.join("\n"))
}

/// A name as it is typed in a shell: in quotes when it holds a sign the shell reads itself.
fn shell_word(name: &str) -> String {
    if name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "_-+".contains(character))
    {
        name.to_owned()
    } else {
        format!("'{name}'")
    }
}

/// `guion doc std:NAME [--json]`, `guion doc --list`, `guion doc --syntax [--json]`, `guion doc --search WORD` and
/// `guion doc --all --json`.
fn doc_standard_library(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|arg| arg == "--json");
    let all = args.iter().any(|arg| arg == "--all");
    let targets = args
        .iter()
        .filter(|arg| !arg.starts_with("--"))
        .collect::<Vec<_>>();
    let known = shipped_std_module_names()?;
    if args.first().is_some_and(|arg| arg == "--search") {
        if args.len() < 2 || args[1..].iter().any(|arg| arg.starts_with("--")) {
            return Err("usage: guion doc --search WORD...".into());
        }
        println!("{}", doc_search(&args[1..])?);
        return Ok(ExitCode::SUCCESS);
    }
    if args.iter().any(|arg| arg == "--syntax") {
        if args.iter().any(|arg| arg != "--syntax" && arg != "--json") {
            return Err("usage: guion doc --syntax [--json]".into());
        }
        if json {
            println!(
                "{}",
                guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_syntax",
                    "syntax": syntax_topics::as_json(syntax_topics::all()),
                })
            );
        } else {
            println!("{}", syntax_topics::listing());
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.iter().any(|arg| arg == "--list") {
        if json || all || !targets.is_empty() {
            return Err("usage: guion doc --list".into());
        }
        println!("{}", std_module_list(&known)?);
        println!("{}", syntax_topics::HOW_TO_LIST);
        return Ok(ExitCode::SUCCESS);
    }
    // `--all` with one module is the whole of that module, which is what is printed anyway.
    if all && !(targets.len() == 1 && !json) {
        if !json || !targets.is_empty() {
            return Err("usage: guion doc --all --json".into());
        }
        let mut modules = Vec::new();
        for name in &known {
            let report = std_module_report(name)?;
            let mut functions = report["functions"].as_array().cloned().unwrap_or_default();
            functions.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            let mut records = report["records"].as_array().cloned().unwrap_or_default();
            records.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            modules.push(guion_json::json!({
                "module": name,
                "functions": functions,
                "records": records,
                "builtins": report["builtins"],
                "enums": report["enums"],
            }));
        }
        println!(
            "{}",
            guion_json::json!({
                "schema_version": 1,
                "kind": "guion_std_surface",
                "modules": modules,
                "syntax": syntax_topics::as_json(syntax_topics::all()),
            })
        );
        return Ok(ExitCode::SUCCESS);
    }
    let [target] = targets.as_slice() else {
        return Err(
            "usage: guion doc --search WORD | guion doc NAME (a function, a type or a keyword) | guion doc --syntax [--json] | guion doc [--json] <std:MODULE|source.gu> | guion doc --all --json | guion doc --list (every module, long)".into(),
        );
    };
    let name = target.strip_prefix("std:").unwrap_or_default();
    if !known.iter().any(|module| module == name) {
        let listing = known
            .iter()
            .map(|module| format!("  std:{module}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "unknown standard-library module `{target}`; valid modules:\n{listing}"
        ));
    }
    let report = std_module_report(name)?;
    if json {
        println!("{report}");
    } else {
        println!("{}", std_report_text(&report));
    }
    Ok(ExitCode::SUCCESS)
}

/// The text `guion doc std:NAME` prints.
fn std_report_text(report: &guion_json::Value) -> String {
    let mut lines = vec![format!(
        "API for {}",
        report["source"].as_str().unwrap_or("std")
    )];
    if let Some(summary) = report["summary"].as_str() {
        lines.push(summary.to_owned());
    }
    let has_builtins = report["builtins"]
        .as_array()
        .is_some_and(|builtins| !builtins.is_empty());
    lines.push(format!(
        "To use it: import \"{}\"{}",
        report["source"].as_str().unwrap_or("std"),
        if has_builtins {
            "  (a function marked `built in` needs no import)"
        } else {
            ""
        }
    ));
    for function in report["functions"].as_array().into_iter().flatten() {
        lines.push(api_function_line(function));
        if let Some(summary) = function["summary"].as_str() {
            lines.push(format!("    {summary}"));
        }
    }
    for builtin in report["builtins"].as_array().into_iter().flatten() {
        lines.push(format!(
            "built in: {}",
            builtin["signature"].as_str().unwrap_or("?")
        ));
        if let Some(summary) = builtin["summary"].as_str() {
            lines.push(format!("    {summary}"));
        }
    }
    lines.extend(declaration_lines(report));
    lines.join("\n")
}

fn api_function_line(function: &guion_json::Value) -> String {
    let parameters = function["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|parameter| {
            let default = parameter["default"]
                .as_str()
                .map(|value| format!(" = {value}"))
                .unwrap_or_default();
            format!(
                "{}: {}{default}",
                parameter["name"].as_str().unwrap_or("arg"),
                parameter["type"].as_str().unwrap_or("?")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let effects = function["effects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(guion_json::Value::as_str)
        .collect::<Vec<_>>();
    format!(
        "fn {}({parameters}) -> {}{}",
        function["name"].as_str().unwrap_or("?"),
        function["result"].as_str().unwrap_or("?"),
        if effects.is_empty() {
            String::new()
        } else {
            format!("  effects: {}", effects.join(", "))
        },
    ) + &match (
        function["deprecated"]["since"].as_str(),
        function["deprecated"]["use"].as_str(),
    ) {
        (Some(since), Some(replacement)) => {
            format!("  deprecated since {since}: use {replacement}")
        }
        _ => String::new(),
    }
}

fn api_constant_line(constant: &guion_json::Value) -> String {
    let ty = constant["type"]
        .as_str()
        .map(|ty| format!(": {ty}"))
        .unwrap_or_default();
    format!(
        "constant {}{ty} = {}",
        constant["name"].as_str().unwrap_or("?"),
        constant["value"].as_str().unwrap_or("?")
    )
}

/// What `guion doc FILE.gu` reports: the compiled program, and the records and enums the file
/// itself declares as its source has them. An artifact has no source to read.
fn file_report(path: &str, project_root: &Path, artifact: &Artifact) -> guion_json::Value {
    let mut report = api_report(path, project_root, artifact);
    let source = fs::read_to_string(path).unwrap_or_default();
    // A file shows all of its functions, so it shows the records that are not exported too.
    let source = source
        .lines()
        .map(|line| {
            if line.starts_with("record ") || line.starts_with("enum ") {
                format!("pub {line}\n")
            } else {
                format!("{line}\n")
            }
        })
        .collect::<String>();
    let comments = record_comments(&source);
    add_generic_records(&mut report, &comments);
    describe_records(&mut report, &comments);
    report["enums"] = enum_reports(&source);
    report
}

fn print_api_report_human(report: &guion_json::Value) {
    println!("API for {}", report["source"].as_str().unwrap_or("source"));
    for constant in report["constants"].as_array().into_iter().flatten() {
        println!(
            "{}  ({})",
            api_constant_line(constant),
            constant["source"].as_str().unwrap_or("?")
        );
    }
    if let Some(functions) = report["functions"].as_array() {
        for function in functions {
            println!("{}", api_function_line(function));
        }
    }
    for line in declaration_lines(report) {
        println!("{line}");
    }
    if let Some(host_functions) = report["host_functions"].as_array() {
        for host in host_functions {
            let parameters = host["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|parameter| {
                    format!(
                        "{}: {}",
                        parameter["name"].as_str().unwrap_or("arg"),
                        parameter["type"].as_str().unwrap_or("?")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "host function {}({parameters}) -> {}  (as {}; provided by the embedding application)",
                host["function"].as_str().unwrap_or("?"),
                host["result"].as_str().unwrap_or("?"),
                host["name"].as_str().unwrap_or("?")
            );
        }
    }
    println!("Standard library profile: core");
    for module in report["standard_library"]["available_modules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(guion_json::Value::as_str)
    {
        println!("  std:{module}");
    }
    if let Some(requirements) = report["optional_profiles"].as_array() {
        for requirement in requirements {
            println!(
                "Optional profile required: {}",
                requirement.as_str().unwrap_or("unknown")
            );
        }
    }
}

fn format_source(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut state = FormatState::default();
    let mut lines = normalized
        .lines()
        .map(|line| format_source_line(line, &mut state))
        .collect::<Vec<_>>();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

/// What the formatter carries from a line to the next: inside brackets a statement goes on, so
/// the spacing at the start of a line depends on the token that ended the line before.
#[derive(Default)]
struct FormatState {
    open: usize,
    /// The brackets open so far, each with whether `fn` was written inside it: a `:` directly
    /// inside `[` divides the bounds of a slice unless it belongs to a function written there.
    brackets: Vec<(bool, bool)>,
    previous_slice_colon: bool,
    previous: Option<(String, u8)>,
    previous_sign: bool,
}

fn format_source_line(line: &str, state: &mut FormatState) -> String {
    let indentation_len = line
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    let indentation = &line[..indentation_len];
    let body = &line[indentation_len..];
    if body.is_empty() {
        return String::new();
    }
    let characters = body.chars().collect::<Vec<_>>();
    let mut tokens: Vec<(String, u8)> = Vec::new();
    let mut comment = None;
    let mut cursor = 0;
    while cursor < characters.len() {
        let character = characters[cursor];
        if character.is_whitespace() {
            cursor += 1;
            continue;
        }
        if character == '#' {
            comment = Some(characters[cursor..].iter().collect::<String>());
            break;
        }
        if character == '"' {
            let end = text_end(&characters, cursor);
            tokens.push((characters[cursor..end].iter().collect(), 2));
            cursor = end;
            continue;
        }
        if character.is_ascii_alphabetic() || character == '_' {
            let start = cursor;
            cursor += 1;
            while cursor < characters.len()
                && (characters[cursor].is_ascii_alphanumeric() || characters[cursor] == '_')
            {
                cursor += 1;
            }
            // `f"..."` is one token: the prefix touches the quote.
            if cursor - start == 1
                && characters[start] == 'f'
                && characters.get(cursor) == Some(&'"')
            {
                cursor = text_end(&characters, cursor);
                tokens.push((characters[start..cursor].iter().collect(), 2));
                continue;
            }
            let text = characters[start..cursor].iter().collect::<String>();
            let kind = if matches!(text.as_str(), "and" | "or" | "not") {
                3
            } else {
                1
            };
            tokens.push((text, kind));
            continue;
        }
        if character.is_ascii_digit() {
            let start = cursor;
            cursor += 1;
            let prefixed = character == '0'
                && matches!(
                    characters.get(cursor),
                    Some('x' | 'X' | 'o' | 'O' | 'b' | 'B')
                );
            if prefixed {
                // `0xFF_ff`: the literal is kept exactly as written.
                cursor += 1;
                while cursor < characters.len()
                    && (characters[cursor].is_ascii_alphanumeric() || characters[cursor] == '_')
                {
                    cursor += 1;
                }
                tokens.push((characters[start..cursor].iter().collect(), 1));
                continue;
            }
            let digits = |cursor: &mut usize| {
                while *cursor < characters.len()
                    && (characters[*cursor].is_ascii_digit() || characters[*cursor] == '_')
                {
                    *cursor += 1;
                }
            };
            digits(&mut cursor);
            if cursor < characters.len() && characters[cursor] == '.' {
                cursor += 1;
                digits(&mut cursor);
            }
            if cursor < characters.len() && matches!(characters[cursor], 'e' | 'E') {
                cursor += 1;
                if cursor < characters.len() && matches!(characters[cursor], '+' | '-') {
                    cursor += 1;
                }
                digits(&mut cursor);
            }
            tokens.push((characters[start..cursor].iter().collect(), 1));
            continue;
        }
        let two = if cursor + 1 < characters.len() {
            [character, characters[cursor + 1]]
                .iter()
                .collect::<String>()
        } else {
            String::new()
        };
        let compound = characters
            .get(cursor..cursor + 3)
            .is_some_and(|window| window == ['/', '/', '=']);
        if compound {
            tokens.push(("//=".to_owned(), 3));
            cursor += 3;
        } else if matches!(
            two.as_str(),
            "->" | "==" | "!=" | "<=" | ">=" | "//" | "+=" | "-=" | "*=" | "/=" | "%="
        ) {
            tokens.push((two, 3));
            cursor += 2;
        } else {
            tokens.push((
                character.to_string(),
                if "+-*/%=<>".contains(character) { 3 } else { 4 },
            ));
            cursor += 1;
        }
    }

    let mut formatted = String::from(indentation);
    if state.open == 0 {
        state.previous = None;
        state.previous_sign = false;
        state.previous_slice_colon = false;
        state.brackets.clear();
    }
    let mut previous = state.previous.take();
    // A `-` with no value before it is a sign, and stays against its number or name: `-1`, `x = -y`.
    let mut previous_sign = state.previous_sign;
    let mut previous_slice_colon = state.previous_slice_colon;
    for (index, (text, kind)) in tokens.iter().enumerate() {
        let sign = text == "-"
            && previous
                .as_ref()
                .is_none_or(|(previous_text, previous_kind)| {
                    *previous_kind == 3
                        || matches!(
                            previous_text.as_str(),
                            "(" | "["
                                | ","
                                | ":"
                                | "{"
                                | "return"
                                | "in"
                                | "if"
                                | "while"
                                | "match"
                        )
                });
        // The first token of a line keeps the indentation as it was written.
        if let Some((previous_text, previous_kind)) = previous.as_ref().filter(|_| index > 0) {
            let needs_space = match text.as_str() {
                _ if previous_sign || previous_slice_colon => false,
                // A sign directly after an opening bracket stays against it: `(-1.0)`, `[-1`.
                "-" if sign && matches!(previous_text.as_str(), "(" | "[") => false,
                "," | ")" | "]" | "}" | "." | ":" => false,
                "(" | "[" => {
                    // An opening bracket after an operator, a separator or a keyword that takes a
                    // value starts a new value (`x = []`, `a or (b)`, `return [1]`), so it is
                    // spaced; after a name it is a call, a type argument or an index.
                    (text == "(" && previous_text == "record")
                        || *previous_kind == 3
                        || matches!(
                            previous_text.as_str(),
                            "," | ":" | "return" | "in" | "if" | "while" | "match"
                        )
                }
                _ if matches!(text.as_str(), "and" | "or") => true,
                // Nothing stands off from the bracket that opens it: `(not a)`, `{"a": 1}`.
                _ if matches!(previous_text.as_str(), "(" | "[" | "{") => false,
                _ if *kind == 3 || *previous_kind == 3 => true,
                _ if previous_text == "," || previous_text == ":" => true,
                _ if previous_text == "." => false,
                "{" => true,
                _ => matches!((*previous_kind, *kind), (1, 1) | (1, 2) | (2, 1) | (2, 2)),
            };
            if needs_space && !formatted.chars().last().is_some_and(char::is_whitespace) {
                formatted.push(' ');
            }
        }
        formatted.push_str(text);
        previous = Some((text.clone(), *kind));
        previous_sign = sign;
        previous_slice_colon = text == ":" && matches!(state.brackets.last(), Some((true, false)));
        match text.as_str() {
            "(" | "[" | "{" => {
                state.open += 1;
                state.brackets.push((text == "[", false));
            }
            ")" | "]" | "}" => {
                state.open = state.open.saturating_sub(1);
                state.brackets.pop();
            }
            "fn" => {
                if let Some(bracket) = state.brackets.last_mut() {
                    bracket.1 = true;
                }
            }
            _ => {}
        }
    }
    state.previous = previous;
    state.previous_sign = previous_sign;
    state.previous_slice_colon = previous_slice_colon;
    if let Some(comment) = comment {
        if !formatted.is_empty() && !formatted.chars().last().is_some_and(char::is_whitespace) {
            formatted.push(' ');
        }
        formatted.push_str(&comment);
    }
    formatted
}

fn lint_source(source: &str, source_path: &Path, project_root: &Path) -> Vec<guion_json::Value> {
    let identifiers = source_identifiers(source);
    let mut diagnostics = Vec::new();
    let lines = source.lines().collect::<Vec<_>>();
    for (line_index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        if let Some(declaration) = trimmed.strip_prefix("let ") {
            for name in declared_names(declaration) {
                // A name that starts with `_` says the value is not wanted.
                if !name.starts_with('_')
                    && identifiers
                        .iter()
                        .filter(|(identifier, _)| identifier == name)
                        .count()
                        == 1
                {
                    let kind = if leading == 0 { "constant" } else { "local" };
                    diagnostics.push(lint_diagnostic(
                        "W_UNUSED_LOCAL",
                        format!("{kind} `{name}` is never used"),
                        line_index + 1,
                        leading + 5,
                    ));
                }
            }
        }
        if let Some(import_path) = import_path(trimmed) {
            if let Some(exports) = lint_module_exports(import_path, source_path, project_root, 0) {
                if !exports.is_empty()
                    && exports
                        .iter()
                        .all(|name| !identifiers.iter().any(|(identifier, _)| identifier == name))
                {
                    diagnostics.push(lint_diagnostic(
                        "W_UNUSED_IMPORT",
                        format!("import `{import_path}` provides no symbols used by this module"),
                        line_index + 1,
                        leading + 1,
                    ));
                }
            }
        }
    }
    // Calls to functions that an imported module marks `# deprecated(since X): use NAME`.
    let mut deprecated = BTreeMap::new();
    for line in &lines {
        if let Some(import_path) = import_path(line.trim_start()) {
            deprecated.extend(lint_module_deprecations(
                import_path,
                source_path,
                project_root,
                0,
            ));
        }
    }
    for declaration in function_declarations(source) {
        deprecated.remove(&declaration.name);
    }
    if !deprecated.is_empty() {
        for (line_index, line) in lines.iter().enumerate() {
            for (name, column) in call_sites(line) {
                if let Some((since, replacement)) = deprecated.get(&name) {
                    diagnostics.push(lint_diagnostic(
                        "W_DEPRECATED_CALL",
                        format!("`{name}` is deprecated since {since}: use `{replacement}`"),
                        line_index + 1,
                        column,
                    ));
                }
            }
        }
    }
    let mut terminating_indent: Option<usize> = None;
    for (line_index, line) in logical_lines(source) {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(terminating) = terminating_indent {
            if indent < terminating {
                terminating_indent = None;
            } else if indent == terminating
                && !trimmed.starts_with("else:")
                && !trimmed.starts_with("elif ")
            {
                diagnostics.push(lint_diagnostic(
                    "W_UNREACHABLE_STATEMENT",
                    "statement follows an unconditional exit".into(),
                    line_index + 1,
                    indent + 1,
                ));
                continue;
            } else if indent == terminating {
                terminating_indent = None;
            }
        }
        if trimmed.starts_with("return ")
            || trimmed == "return"
            || trimmed == "break"
            || trimmed == "continue"
        {
            terminating_indent = Some(indent);
        }
    }
    diagnostics.sort_by_key(|diagnostic| {
        (
            diagnostic["line"].as_u64().unwrap_or(0),
            diagnostic["column"].as_u64().unwrap_or(0),
            diagnostic["code"].as_str().unwrap_or("").to_owned(),
        )
    });
    diagnostics
}

fn lint_diagnostic(code: &str, message: String, line: usize, column: usize) -> guion_json::Value {
    guion_json::json!({"code": code, "message": message, "line": line, "column": column, "severity": "warning"})
}

/// The names a `let` or `var` declares: one, or the several that take a tuple apart, where `_`
/// stands for a value that is not wanted.
pub(crate) fn declared_names(declaration: &str) -> Vec<&str> {
    let first = declaration
        .trim_start()
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .next()
        .unwrap_or("");
    let target = declaration.split('=').next().unwrap_or(declaration);
    let names: Vec<&str> = if !target.contains([':', '(', '[']) && target.contains(',') {
        target
            .split(',')
            .map(str::trim)
            .filter(|name| *name != "_")
            .collect()
    } else {
        vec![first]
    };
    names
        .into_iter()
        .filter(|name| !name.is_empty() && *name != "_")
        .collect()
}

/// The characters as `guion_compiler::scan_text` reads them, one byte for each, so that its
/// positions are positions in `characters`.
pub(crate) fn ascii_shape(characters: &[char]) -> Vec<u8> {
    characters
        .iter()
        .map(|character| u8::try_from(*character).unwrap_or(0x80))
        .collect()
}

/// Where the text literal whose opening quote is at `quote` ends, the holes of f-text included.
fn text_end(characters: &[char], quote: usize) -> usize {
    guion_compiler::scan_text(&ascii_shape(characters), quote).end
}

/// Adds the names used in the holes of f-text whose opening quote is at `cursor`, and returns
/// where the text ends.
fn format_text_identifiers(
    characters: &[char],
    cursor: usize,
    line: usize,
    identifiers: &mut Vec<(String, usize)>,
) -> usize {
    let found = guion_compiler::scan_text(&ascii_shape(characters), cursor);
    for hole in found.holes {
        let hole = characters[hole].iter().collect::<String>();
        identifiers.extend(
            source_identifiers(&hole)
                .into_iter()
                .map(|(name, _)| (name, line)),
        );
    }
    found.end
}

fn source_identifiers(source: &str) -> Vec<(String, usize)> {
    let mut identifiers = Vec::new();
    for (line_index, line) in source.lines().enumerate() {
        let characters = line.chars().collect::<Vec<_>>();
        let mut cursor = 0;
        while cursor < characters.len() {
            if characters[cursor] == '#' {
                break;
            }
            if characters[cursor] == '"' {
                cursor = text_end(&characters, cursor);
            } else if characters[cursor].is_ascii_alphabetic() || characters[cursor] == '_' {
                let start = cursor;
                cursor += 1;
                while cursor < characters.len()
                    && (characters[cursor].is_ascii_alphanumeric() || characters[cursor] == '_')
                {
                    cursor += 1;
                }
                let word: String = characters[start..cursor].iter().collect();
                if word == "f" && characters.get(cursor) == Some(&'"') {
                    cursor = format_text_identifiers(
                        &characters,
                        cursor,
                        line_index + 1,
                        &mut identifiers,
                    );
                }
                identifiers.push((word, line_index + 1));
            } else if characters[cursor].is_ascii_digit() {
                // A number literal (`0xFF`, `1_000`, `1e5`) is not an identifier.
                while cursor < characters.len()
                    && (characters[cursor].is_ascii_alphanumeric() || characters[cursor] == '_')
                {
                    cursor += 1;
                }
            } else {
                cursor += 1;
            }
        }
    }
    identifiers
}

fn import_path(line: &str) -> Option<&str> {
    let remainder = line.strip_prefix("import ")?;
    let start = remainder.find('"')? + 1;
    let end = start + remainder[start..].find('"')?;
    Some(&remainder[start..end])
}

/// The public names a module offers its importers: its own `pub fn` and `pub record`
/// declarations plus whatever it re-exports with `pub import`.
fn lint_module_exports(
    import: &str,
    source_path: &Path,
    project_root: &Path,
    depth: usize,
) -> Option<Vec<String>> {
    const MAX_REEXPORT_DEPTH: usize = 8;
    let (module_path, module_source) = lint_import_source(import, source_path, project_root)?;
    let mut exports = Vec::new();
    for line in module_source.lines() {
        let line = line.trim_start();
        if let Some(reexported) = line
            .strip_prefix("pub ")
            .and_then(|rest| import_path(rest.trim_start()))
        {
            if depth < MAX_REEXPORT_DEPTH {
                if let Some(nested) =
                    lint_module_exports(reexported, &module_path, project_root, depth + 1)
                {
                    exports.extend(nested);
                }
            }
            continue;
        }
        let Some(declaration) = line
            .strip_prefix("pub fn ")
            .or_else(|| line.strip_prefix("pub record "))
            .or_else(|| line.strip_prefix("pub let "))
        else {
            continue;
        };
        let name = declaration
            .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .next()?;
        if !name.is_empty() {
            exports.push(name.to_owned());
        }
    }
    Some(exports)
}

/// Deprecation markers of the public functions an import offers, following `pub import`
/// re-exports the way `lint_module_exports` does.
fn lint_module_deprecations(
    import: &str,
    source_path: &Path,
    project_root: &Path,
    depth: usize,
) -> BTreeMap<String, (String, String)> {
    const MAX_REEXPORT_DEPTH: usize = 8;
    let Some((module_path, module_source)) = lint_import_source(import, source_path, project_root)
    else {
        return BTreeMap::new();
    };
    let mut deprecations = function_deprecations(&module_source);
    if depth < MAX_REEXPORT_DEPTH {
        for line in module_source.lines() {
            if let Some(reexported) = line
                .trim_start()
                .strip_prefix("pub ")
                .and_then(|rest| import_path(rest.trim_start()))
            {
                deprecations.extend(lint_module_deprecations(
                    reexported,
                    &module_path,
                    project_root,
                    depth + 1,
                ));
            }
        }
    }
    deprecations
}

/// The names called on one source line, with their 1-based columns: an identifier directly
/// followed by `(` that is not a declaration. Strings and comments are skipped.
fn call_sites(line: &str) -> Vec<(String, usize)> {
    let characters = line.chars().collect::<Vec<_>>();
    let mut calls = Vec::new();
    let mut cursor = 0;
    let mut previous_word = String::new();
    while cursor < characters.len() {
        let character = characters[cursor];
        if character == '#' {
            break;
        }
        if character == '"' {
            cursor = text_end(&characters, cursor);
        } else if character.is_ascii_alphabetic() || character == '_' {
            let start = cursor;
            while cursor < characters.len()
                && (characters[cursor].is_ascii_alphanumeric() || characters[cursor] == '_')
            {
                cursor += 1;
            }
            let word = characters[start..cursor].iter().collect::<String>();
            if characters.get(cursor) == Some(&'(') && previous_word != "fn" {
                calls.push((word.clone(), start + 1));
            }
            previous_word = word;
        } else {
            if !character.is_whitespace() {
                previous_word.clear();
            }
            cursor += 1;
        }
    }
    calls
}

fn lint_import_source(
    import: &str,
    source_path: &Path,
    project_root: &Path,
) -> Option<(std::path::PathBuf, String)> {
    let path = if let Some(relative) = import.strip_prefix("std:") {
        let root = compiler_driver::standard_library_root()?;
        root.join(relative)
    } else if let Some(package_path) = import.strip_prefix("pkg:") {
        let (package, relative) = package_path.split_once('/')?;
        let roots = native_packages::load_locked_roots(project_root).ok()?;
        roots.get(package)?.join(relative)
    } else {
        source_path.parent()?.join(import)
    };
    let path = source_module_path(&path);
    let source = fs::read_to_string(&path).ok()?;
    Some((path, source))
}

fn source_module_path(path: &Path) -> std::path::PathBuf {
    if path.extension().is_some() {
        return path.to_path_buf();
    }
    let guion = path.with_extension("gu");
    let legacy = path.with_extension("vr");
    if guion.is_file() || !legacy.is_file() {
        guion
    } else {
        legacy
    }
}

fn normalize_http_host(input: &str) -> Result<String, String> {
    let host = input.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = !host.is_empty()
        && host.is_ascii()
        && host.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
        });
    if !valid {
        return Err(format!("invalid exact network host `{host}`"));
    }
    Ok(host)
}

/// Whether code reachable from the entry point can write, rename or remove files.
fn entry_writes_files(report: &guion_json::Value) -> bool {
    report["functions"].as_object().is_some_and(|functions| {
        functions.values().any(|function| {
            function["entry_reachable"] == true
                && function["effects"]
                    .as_array()
                    .is_some_and(|effects| effects.iter().any(|e| e == "filesystem.write"))
        })
    })
}

fn file_write_notice(project_root: &std::path::Path) -> String {
    format!(
        "writes files: `guion run` lets this program create, change and remove files under {}",
        project_root.display()
    )
}

fn runtime_policy(root: &std::path::Path) -> Result<HostPolicy, String> {
    let manifest_path = project_manifest_path(root);
    // Programs run by the command line have no instruction limit unless `[runtime]` sets one;
    // embedders keep `HostPolicy::default()`'s bound. An artifact still carries the limit it was
    // built with, and the runtime applies the stricter of the two.
    let cli_default = HostPolicy {
        instruction_limit: u64::MAX,
        ..HostPolicy::default()
    };
    if !manifest_path.is_file() {
        return Ok(cli_default);
    }
    let text = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?;
    let manifest: guion_toml::Value = guion_toml::from_str(&text)
        .map_err(|error| format!("{}: invalid TOML: {error}", manifest_path.display()))?;
    let mut policy = cli_default;
    if let Some(runtime) = manifest.get("runtime") {
        let runtime = runtime
            .as_table()
            .ok_or("guion.toml [runtime] must be a table")?;
        let allowed = [
            "allocation_limit_bytes",
            "call_depth_limit",
            "instruction_limit",
            "max_collection_items",
            "decompress_limit_bytes",
            "max_file_bytes",
            "stdin_line_limit_bytes",
            "max_integer_digits",
            "max_parallelism",
            "max_text_bytes",
            "output_limit_bytes",
        ];
        if let Some(key) = runtime.keys().find(|key| !allowed.contains(&key.as_str())) {
            return Err(format!("unsupported guion.toml [runtime] field `{key}`"));
        }
        policy.instruction_limit =
            runtime_u64(runtime, "instruction_limit", policy.instruction_limit)?;
        policy.allocation_limit_bytes = runtime_usize(
            runtime,
            "allocation_limit_bytes",
            policy.allocation_limit_bytes,
        )?;
        policy.call_depth_limit =
            runtime_usize(runtime, "call_depth_limit", policy.call_depth_limit)?;
        policy.output_limit_bytes =
            runtime_usize(runtime, "output_limit_bytes", policy.output_limit_bytes)?;
        policy.max_integer_digits =
            runtime_usize(runtime, "max_integer_digits", policy.max_integer_digits)?;
        policy.max_text_bytes = runtime_usize(runtime, "max_text_bytes", policy.max_text_bytes)?;
        policy.max_collection_items =
            runtime_usize(runtime, "max_collection_items", policy.max_collection_items)?;
        policy.max_parallelism = runtime_usize(runtime, "max_parallelism", policy.max_parallelism)?;
        if policy.max_parallelism > guion_runtime::MAX_WORKER_CEILING {
            return Err(format!(
                "guion.toml [runtime].max_parallelism must be at most {}",
                guion_runtime::MAX_WORKER_CEILING
            ));
        }
        policy.max_file_bytes = runtime_usize(runtime, "max_file_bytes", policy.max_file_bytes)?;
        policy.stdin_line_limit_bytes = runtime_usize(
            runtime,
            "stdin_line_limit_bytes",
            policy.stdin_line_limit_bytes,
        )?;
        policy.decompress_limit_bytes = runtime_usize(
            runtime,
            "decompress_limit_bytes",
            policy.decompress_limit_bytes,
        )?;
    }
    if let Some(network) = manifest.get("network") {
        let network = network
            .as_table()
            .ok_or("guion.toml [network] must be a table")?;
        let allowed = [
            "hosts",
            "timeout_ms",
            "max_request_bytes",
            "max_response_bytes",
            "max_stream_bytes",
            "max_redirects",
        ];
        if let Some(key) = network.keys().find(|key| !allowed.contains(&key.as_str())) {
            return Err(format!("unsupported guion.toml [network] field `{key}`"));
        }
        let hosts = network
            .get("hosts")
            .and_then(guion_toml::Value::as_array)
            .ok_or("guion.toml [network].hosts must be an array of exact host names")?;
        let hosts = hosts
            .iter()
            .map(|value| {
                let host = value
                    .as_str()
                    .ok_or("guion.toml [network].hosts entries must be strings")?;
                normalize_http_host(host)
            })
            .collect::<Result<Vec<_>, String>>()?;
        policy.http_timeout = Duration::from_millis(runtime_u64(
            network,
            "timeout_ms",
            policy.http_timeout.as_millis() as u64,
        )?);
        policy.max_http_request_bytes =
            runtime_usize(network, "max_request_bytes", policy.max_http_request_bytes)?;
        policy.max_http_response_bytes = runtime_usize(
            network,
            "max_response_bytes",
            policy.max_http_response_bytes,
        )?;
        policy.max_http_stream_bytes =
            runtime_usize(network, "max_stream_bytes", policy.max_http_stream_bytes)?;
        policy.max_http_redirects =
            runtime_nonnegative_usize(network, "max_redirects", policy.max_http_redirects)?;
        if policy.max_http_redirects > 10 {
            return Err("guion.toml [network].max_redirects cannot exceed 10".into());
        }
        policy.allowed_http_hosts = hosts.into_iter().collect();
    }
    if let Some(environment) = manifest.get("environment") {
        let environment = environment
            .as_table()
            .ok_or("guion.toml [environment] must be a table")?;
        if let Some(key) = environment.keys().find(|key| key.as_str() != "variables") {
            return Err(format!(
                "unsupported guion.toml [environment] field `{key}`"
            ));
        }
        let variables = environment
            .get("variables")
            .and_then(guion_toml::Value::as_array)
            .ok_or("guion.toml [environment].variables must be an array of names")?;
        for value in variables {
            let name = value
                .as_str()
                .ok_or("guion.toml [environment].variables entries must be strings")?;
            let mut bytes = name.bytes();
            let first_is_valid = bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_');
            if !first_is_valid || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
                return Err(format!("invalid environment variable name `{name}`"));
            }
            policy.allowed_environment_variables.insert(name.to_owned());
        }
    }
    if let Some(process) = manifest.get("process") {
        let process = process
            .as_table()
            .ok_or("guion.toml [process] must be a table")?;
        let allowed = ["commands", "timeout_ms", "max_output_bytes"];
        if let Some(key) = process.keys().find(|key| !allowed.contains(&key.as_str())) {
            return Err(format!("unsupported guion.toml [process] field `{key}`"));
        }
        let commands = process
            .get("commands")
            .and_then(guion_toml::Value::as_array)
            .ok_or("guion.toml [process].commands must be an array of command names")?;
        for value in commands {
            let name = value
                .as_str()
                .ok_or("guion.toml [process].commands entries must be strings")?;
            validate_command_name(name)?;
            policy.allowed_commands.insert(name.to_owned());
        }
        policy.process_timeout = Duration::from_millis(runtime_u64(
            process,
            "timeout_ms",
            policy.process_timeout.as_millis() as u64,
        )?);
        policy.max_process_output_bytes =
            runtime_usize(process, "max_output_bytes", policy.max_process_output_bytes)?;
    }
    if let Some(sockets) = manifest.get("sockets") {
        let sockets = sockets
            .as_table()
            .ok_or("guion.toml [sockets] must be a table")?;
        let allowed = ["connect", "bind", "timeout_ms", "max_read_bytes"];
        if let Some(key) = sockets.keys().find(|key| !allowed.contains(&key.as_str())) {
            return Err(format!("unsupported guion.toml [sockets] field `{key}`"));
        }
        for (field, target) in [
            ("connect", &mut policy.allowed_connect),
            ("bind", &mut policy.allowed_bind),
        ] {
            let Some(entries) = sockets.get(field) else {
                continue;
            };
            let entries = entries
                .as_array()
                .ok_or_else(|| format!("guion.toml [sockets].{field} must be an array"))?;
            for value in entries {
                let entry = value.as_str().ok_or_else(|| {
                    format!("guion.toml [sockets].{field} entries must be strings")
                })?;
                validate_socket_entry(entry)?;
                target.insert(entry.to_owned());
            }
        }
        policy.max_socket_timeout = Duration::from_millis(runtime_u64(
            sockets,
            "timeout_ms",
            policy.max_socket_timeout.as_millis() as u64,
        )?);
        policy.max_socket_read_bytes =
            runtime_usize(sockets, "max_read_bytes", policy.max_socket_read_bytes)?;
    }
    if let Some(log) = manifest.get("log") {
        let log = log.as_table().ok_or("guion.toml [log] must be a table")?;
        if let Some(key) = log.keys().find(|key| key.as_str() != "level") {
            return Err(format!("unsupported guion.toml [log] field `{key}`"));
        }
        if let Some(level) = log.get("level") {
            let level = level
                .as_str()
                .ok_or("guion.toml [log].level must be a string")?;
            if !["debug", "info", "warn", "error"].contains(&level) {
                return Err(format!(
                    "guion.toml [log].level must be debug, info, warn or error, not `{level}`"
                ));
            }
            policy.log_level = Some(level.to_owned());
        }
    }
    if let Some(clock) = manifest.get("clock") {
        let clock = clock
            .as_table()
            .ok_or("guion.toml [clock] must be a table")?;
        if let Some(key) = clock.keys().find(|key| key.as_str() != "enabled") {
            return Err(format!("unsupported guion.toml [clock] field `{key}`"));
        }
        policy.allow_clock = clock
            .get("enabled")
            .and_then(guion_toml::Value::as_bool)
            .ok_or("guion.toml [clock].enabled must be a boolean")?;
    }
    Ok(policy)
}

/// A socket grant is `host:port` or `host:*` with a non-empty host and no whitespace.
fn validate_socket_entry(entry: &str) -> Result<(), String> {
    let valid = entry.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && !host.chars().any(char::is_whitespace)
            && (port == "*" || port.parse::<u16>().is_ok())
    });
    if valid {
        Ok(())
    } else {
        Err(format!(
            "invalid socket grant `{entry}`; expected HOST:PORT or HOST:*"
        ))
    }
}

/// A granted command is an exact program name or path: non-empty, no NUL, no whitespace.
fn validate_command_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('\0') || name.chars().any(char::is_whitespace) {
        return Err(format!("invalid command name `{name}`"));
    }
    Ok(())
}

fn runtime_usize(
    runtime: &guion_toml::map::Map<String, guion_toml::Value>,
    field: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(value) = runtime.get(field) else {
        return Ok(default);
    };
    let value = value
        .as_integer()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("guion.toml [runtime].{field} must be a positive integer"))?;
    Ok(value)
}

fn runtime_u64(
    runtime: &guion_toml::map::Map<String, guion_toml::Value>,
    field: &str,
    default: u64,
) -> Result<u64, String> {
    let Some(value) = runtime.get(field) else {
        return Ok(default);
    };
    let value = value
        .as_integer()
        .and_then(|value| u64::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("guion.toml [runtime].{field} must be a positive integer"))?;
    Ok(value)
}

fn runtime_nonnegative_usize(
    runtime: &guion_toml::map::Map<String, guion_toml::Value>,
    field: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(value) = runtime.get(field) else {
        return Ok(default);
    };
    value
        .as_integer()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("guion.toml [network].{field} must be a non-negative integer"))
}

fn resolve_target(input: &str) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    use std::path::{Component, Path};
    let requested = Path::new(input);
    if !requested.is_dir() {
        let source = requested.to_path_buf();
        let resolved_source = source.canonicalize().ok();
        let source_parent = resolved_source
            .as_deref()
            .unwrap_or(&source)
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let root = source_parent
            .ancestors()
            .find(|ancestor| project_manifest_path(ancestor).is_file())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| source_parent.to_path_buf());
        return Ok((source, root));
    }
    let root = requested
        .canonicalize()
        .map_err(|error| format!("cannot resolve project directory {input}: {error}"))?;
    let manifest_path = project_manifest_path(&root);
    let manifest = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?;
    let document: guion_toml::Value = guion_toml::from_str(&manifest)
        .map_err(|error| format!("{}: invalid TOML: {error}", manifest_path.display()))?;
    let project = document
        .get("project")
        .and_then(guion_toml::Value::as_table)
        .ok_or_else(|| "guion.toml must contain a [project] table".to_owned())?;
    for field in ["name", "version", "entry"] {
        if project
            .get(field)
            .and_then(guion_toml::Value::as_str)
            .is_none()
        {
            return Err(format!(
                "guion.toml [project] requires text field `{field}`"
            ));
        }
    }
    let entry = project["entry"].as_str().unwrap();
    let entry_path = Path::new(entry);
    if entry_path.is_absolute()
        || entry_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("project entry must be a relative path without `.` or `..` components".into());
    }
    let source = root
        .join(entry_path)
        .canonicalize()
        .map_err(|error| format!("project entry `{entry}` cannot be resolved: {error}"))?;
    if !source.starts_with(&root) || !source.is_file() {
        return Err(format!(
            "project entry `{entry}` is not a file inside the project root"
        ));
    }
    Ok((source, root))
}

/// `guion new DIRECTORY`: a starter project in a folder it makes or in an empty one. A folder that
/// already has files is set up in place: only `guion.toml` and `src/main.gu` are written, each only
/// where there is none, and nothing there is changed.
fn create_project(root: &Path) -> Result<String, String> {
    if root.exists() && !root.is_dir() {
        return Err(format!(
            "project path already exists and is not a folder: {}",
            root.display()
        ));
    }
    let in_place = root.is_dir()
        && fs::read_dir(root)
            .map_err(|error| format!("cannot read {}: {error}", root.display()))?
            .next()
            .is_some();
    let manifest = root.join("guion.toml");
    // A link that leads nowhere is still something that is there.
    if fs::symlink_metadata(&manifest).is_ok() {
        return Err(format!(
            "{} already has a guion.toml, so it is a project already; nothing was changed",
            root.display()
        ));
    }
    let sources = root.join("src");
    if fs::symlink_metadata(&sources).is_ok() && !sources.is_dir() {
        return Err(format!(
            "{} is not a folder; nothing was changed",
            sources.display()
        ));
    }
    fs::create_dir_all(&sources).map_err(|e| format!("cannot create project: {e}"))?;
    // `guion new .` has no name in the path as written.
    let named = match root.file_name() {
        Some(_) => root.to_path_buf(),
        None => root
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", root.display()))?,
    };
    let project_name = project_name(&named);
    let entry = sources.join("main.gu");
    let kept_entry = fs::symlink_metadata(&entry).is_ok();
    if !kept_entry {
        let source = "fn main() -> Int:\n    print(\"Hello, Guion!\")\n    return 0\n\nfn test_starter() -> Unit:\n    assert(1 + 1 == 2)\n";
        write_new_file(&entry, source).map_err(|e| format!("cannot write starter source: {e}"))?;
    }
    write_new_file(
        &manifest,
        &format!(
            "[project]\nname = \"{project_name}\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n"
        ),
    )
    .map_err(|e| format!("cannot write project manifest: {e}"))?;
    if in_place {
        let wrote = if kept_entry {
            "wrote guion.toml and kept the src/main.gu that was there"
        } else {
            "wrote guion.toml and src/main.gu"
        };
        return Ok(format!("set up a project in {}: {wrote}", root.display()));
    }
    write_new_file(
        &root.join("README.md"),
        &format!(
            "# {project_name}\n\nA small Guion project. Start with `guion check`, `guion test`, and `guion run src/main.gu`. Generate API documentation with `guion doc src/main.gu`; the language reference is included with your Guion installation.\n"
        ),
    )
    .map_err(|e| format!("cannot write project guide: {e}"))?;
    Ok(format!("created {}", root.display()))
}

/// Writes a file only where nothing is, a link included.
fn write_new_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// `guion new --lib` writes into a folder it makes or into an empty one, never over anything.
pub(crate) fn refuse_unless_new_or_empty(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    if !root.is_dir() {
        return Err(format!(
            "project path already exists and is not a folder: {}",
            root.display()
        ));
    }
    let mut entries =
        fs::read_dir(root).map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    if entries.next().is_some() {
        return Err(format!(
            "folder is not empty: {}; `guion new --lib` needs a new folder or an empty one",
            root.display()
        ));
    }
    Ok(())
}

fn project_name(path: &std::path::Path) -> String {
    let raw = path
        .file_name()
        .or_else(|| path.parent().and_then(std::path::Path::file_name))
        .unwrap_or_default()
        .to_string_lossy();
    safe_application_id(&raw)
}

fn safe_application_id(raw: &str) -> String {
    let mut result = String::new();
    let mut separator = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if separator && !result.is_empty() {
                result.push('-');
            }
            result.push(ch.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    if result.is_empty() {
        "guion-project".into()
    } else {
        result
    }
}

// Read-only compatibility for pre-rename Veritas projects. New projects,
// packages, locks, and generated state use the Guion names exclusively.
fn project_manifest_path(root: &Path) -> std::path::PathBuf {
    let current = root.join("guion.toml");
    if current.is_file() {
        current
    } else {
        let legacy = root.join("veritas.toml");
        if legacy.is_file() {
            legacy
        } else {
            current
        }
    }
}

fn project_lock_path(root: &Path) -> std::path::PathBuf {
    let current = root.join("guion.lock");
    if current.is_file() {
        current
    } else {
        let legacy = root.join("veritas.lock");
        if legacy.is_file() {
            legacy
        } else {
            current
        }
    }
}

fn project_bridge_root(root: &Path) -> std::path::PathBuf {
    let current = root.join(".guion/python-bridge");
    let legacy = root.join(".veritas/python-bridge");
    if current.exists() || !legacy.exists() {
        current
    } else {
        legacy
    }
}

fn project_identity(root: &Path) -> Result<guion_json::Value, String> {
    let manifest_path = project_manifest_path(root);
    let manifest: guion_toml::Value = guion_toml::from_str(
        &fs::read_to_string(&manifest_path)
            .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?,
    )
    .map_err(|error| format!("{}: invalid TOML: {error}", manifest_path.display()))?;
    let project = manifest
        .get("project")
        .and_then(guion_toml::Value::as_table)
        .ok_or("guion.toml must contain a [project] table")?;
    let name = project
        .get("name")
        .and_then(guion_toml::Value::as_str)
        .ok_or("guion.toml [project].name must be text")?;
    let version = project
        .get("version")
        .and_then(guion_toml::Value::as_str)
        .ok_or("guion.toml [project].version must be text")?;
    let safe_version = version.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_')
    });
    if !safe_version || version.is_empty() || version == "." || version == ".." {
        return Err("guion.toml [project].version must contain only letters, numbers, `.`, `-`, `+`, or `_`".into());
    }
    Ok(guion_json::json!({"name": name, "id": safe_application_id(name), "version": version}))
}

/// `[record] redact = ["host-or-path", ...]` in guion.toml: calls that mention one of these keep
/// their place on a recorded tape but not their results.
fn tape_redactions(project_root: &Path) -> Vec<String> {
    fs::read_to_string(project_root.join("guion.toml"))
        .ok()
        .and_then(|text| guion_toml::from_str(&text).ok())
        .and_then(|manifest| {
            manifest
                .get("record")?
                .get("redact")?
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
        })
        .unwrap_or_default()
}

/// A recording holds everything a program is given and gives, so labelled data would go into it
/// where no rule was asked.
fn refuse_labelled_recording(artifact: &Artifact, recording: bool) -> Result<(), String> {
    if recording && flows::declares_labels(artifact) {
        return Err(
            "--record cannot be used with --terms for a program that labels data: the recording would keep that data in a file the terms are not asked about; run it without one of them"
                .into(),
        );
    }
    Ok(())
}

/// The file a package keeps its tests in, found by `guion test` when it is given no file.
const PACKAGE_TESTS_FILE: &str = "tests.gu";

/// Further test files of a package: `tests_NAME.gu`, run after `tests.gu` in name order.
fn is_extra_tests_file(name: &str) -> bool {
    name.len() > "tests_.gu".len() && name.starts_with("tests_") && name.ends_with(".gu")
}

/// What `guion test` was asked to do.
#[derive(Default)]
struct TestOptions {
    json: bool,
    list: bool,
    /// Only tests whose name contains one of these.
    filters: Vec<String>,
    /// `--record DIR` / `--replay DIR` (true for a replay): one tape per test in DIR.
    tape: Option<(bool, std::path::PathBuf)>,
    /// The data terms every test is held to.
    terms: Option<guion_runtime::LabelRules>,
}

const TEST_USAGE: &str =
    "usage: guion test [--filter TEXT]... [--list] [--json] [--terms FILE] [--record DIR | --replay DIR] [path]";

/// `guion test`: every file that `test_files` finds, each compiled and run on its own, in order.
/// It fails if any of them does.
fn test_command(arguments: &[String]) -> Result<ExitCode, String> {
    // The tests run side by side in this process, each under its own limit.
    guion_runtime::set_live_memory_shared(true);
    let mut options = TestOptions::default();
    let mut path = None;
    let mut remaining = arguments.iter();
    while let Some(argument) = remaining.next() {
        let mut value = |what: &str| {
            remaining
                .next()
                .cloned()
                .ok_or_else(|| format!("`{argument}` needs {what}\n{TEST_USAGE}"))
        };
        match argument.as_str() {
            "--json" => options.json = true,
            "--list" => options.list = true,
            "--filter" => options.filters.push(value("the text to look for")?),
            "--terms" => options.terms = Some(terms::run_rules(&value("a terms file")?)?),
            "--record" | "--replay" => {
                options.tape = Some((argument == "--replay", value("a directory")?.into()));
            }
            option if option.starts_with('-') => {
                return Err(format!("unknown option `{option}`\n{TEST_USAGE}"));
            }
            _ if path.is_some() => {
                return Err(format!(
                    "`guion test` takes one path, and `{argument}` is a second; to run some of the tests, use `--filter {argument}`"
                ));
            }
            _ => path = Some(argument.clone()),
        }
    }
    if options.list && options.json {
        return Err(format!("`--list` has no JSON form\n{TEST_USAGE}"));
    }
    let files = test_files(path)?;
    let only = files.len() == 1;
    let mut passed = true;
    let mut matched = 0;
    for file in &files {
        let outcome = test_file(file, &options);
        // The file's program, machine code and instances are gone.
        pool_alloc::return_free_memory();
        match outcome {
            Ok((ran, good)) => {
                matched += ran;
                passed &= good;
            }
            Err(message) if only => return Err(message),
            Err(message) => {
                eprintln!("{message}");
                passed = false;
            }
        }
    }
    if passed && matched == 0 && !options.filters.is_empty() {
        return Err(format!(
            "no test's name contains `{}`",
            options.filters.join("` or `")
        ));
    }
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// Compiles one test file and runs its tests: how many there were, and whether all passed.
fn test_file(path: &str, options: &TestOptions) -> Result<(usize, bool), String> {
    let (source_path, project_root) = resolve_target(path)?;
    if project_manifest_path(&project_root).is_file() {
        for line in native_packages::refresh_stale_path_dependencies(&project_root, None)? {
            eprintln!("{line}");
        }
    }
    let path = source_path.to_string_lossy().into_owned();
    if path.ends_with(".gut") {
        return Err(format!(
            "{path} is a template: it is compiled to Guion by the project that imports its `.gut.gu` module, so name that project or a `.gu` test file"
        ));
    }
    fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let artifact = compile_project_using(&source_path, &project_root, |entry, root, std, pkg| {
        guion_compiler::compile_tests_with_roots(entry, root, std, pkg)
    })
    .map_err(|error| render_diagnostic(&path, &error))?;
    run_tests(&path, &artifact, &project_root, options)
}

/// The files to test. With no path, or with a directory, that is the directory's `tests.gu` (the
/// file `guion new --lib` writes and the packages in this repository use) and then every
/// `tests_*.gu` beside it, in name order. A directory with none of them is still a project,
/// and is tested as one. A file is taken as it is.
fn test_files(path: Option<String>) -> Result<Vec<String>, String> {
    let named = path.is_some();
    let path = path.unwrap_or_else(|| ".".into());
    let directory = Path::new(&path);
    if !directory.is_dir() {
        return Ok(vec![path]);
    }
    let mut files = Vec::new();
    if directory.join(PACKAGE_TESTS_FILE).is_file() {
        files.push(directory.join(PACKAGE_TESTS_FILE));
    }
    let mut extra = fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry.path().is_file()
                        && entry.file_name().to_str().is_some_and(is_extra_tests_file)
                })
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    extra.sort();
    files.extend(extra);
    if files.is_empty() {
        if !named && !directory.join("guion.toml").is_file() {
            return Err(format!(
                "usage: guion test [path]; no path was given and this directory has no {PACKAGE_TESTS_FILE}, which is where a package keeps its tests"
            ));
        }
        return Ok(vec![path]);
    }
    Ok(files
        .into_iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect())
}

/// `1 test`, `2 tests`.
fn counted(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

/// The lines of the help text about one command.
fn command_help(command: &str) -> Option<String> {
    let mut lines = HELP.lines();
    let first = lines.find(|line| line.split_whitespace().next() == Some(command))?;
    if first.starts_with(' ') || matches!(command, "run" | "new") {
        return None;
    }
    let rest = lines.take_while(|line| line.starts_with(' '));
    let usage = match command {
        "test" => TEST_USAGE.to_owned(),
        _ => match command_options(command) {
            Some(options) => {
                let options = options
                    .iter()
                    .map(|option| format!("[{option}] "))
                    .collect::<String>();
                format!("usage: guion {command} {options}[path]")
            }
            None => String::new(),
        },
    };
    let text = std::iter::once(first).chain(rest).collect::<Vec<_>>();
    Some(
        format!("{}\n{usage}", text.join("\n"))
            .trim_end()
            .to_owned(),
    )
}

/// The options of a command that takes one path. `build`'s `-o` and `--output` take a value.
fn command_options(command: &str) -> Option<&'static [&'static str]> {
    Some(match command {
        "check" | "lint" => &["--json"],
        "fmt" => &["--check"],
        "build" => &["--json", "-o", "--output"],
        "inspect" => &["--json", "--speed", "--grants"],
        "doc" => &["--json", "--all", "--list", "--search", "--syntax"],
        _ => return None,
    })
}

/// Where the path stands among the arguments of a command that takes one, or the end of them when
/// there is none. An option the command does not have is an error, not something to pass over.
fn named_path_index(command: &str, args: &[String]) -> Result<usize, String> {
    let known = command_options(command).unwrap_or_default();
    let mut path = None;
    let mut at = 1;
    while let Some(argument) = args.get(at) {
        if argument.starts_with('-') {
            if !known.contains(&argument.as_str()) {
                return Err(format!(
                    "unknown option `{argument}` for `guion {command}`{}",
                    match known {
                        [] => String::new(),
                        known => format!(" (it takes {})", known.join(", ")),
                    }
                ));
            }
            if matches!(argument.as_str(), "-o" | "--output") {
                at += 1;
            }
        } else if path.is_some() {
            return Err(format!(
                "`guion {command}` takes one path, and `{argument}` is a second"
            ));
        } else {
            path = Some(at);
        }
        at += 1;
    }
    Ok(path.unwrap_or(args.len()))
}

/// Where the program stands among the arguments of `guion run`, or the end of them. What follows it
/// belongs to the program.
fn run_target_index(args: &[String]) -> usize {
    let mut at = 1;
    while let Some(argument) = args.get(at) {
        if !argument.starts_with('-') {
            return at;
        }
        at += match argument.as_str() {
            "--file-root" | "--allow-http-host" | "--allow-command" | "--allow-connect"
            | "--allow-bind" | "--terms" | "--record" | "--replay" | "--replay-strict"
            | "--replay-changed" => 2,
            _ => 1,
        };
    }
    args.len()
}

/// Every `.gu` file under `root`, in path order: hidden folders, build output, links and folders
/// that are projects of their own (with a `guion.toml`) are left out.
fn directory_modules(root: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut found = Vec::new();
    let mut waiting = vec![root.to_path_buf()];
    while let Some(directory) = waiting.pop() {
        let entries = fs::read_dir(&directory)
            .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
            let kind = entry
                .file_type()
                .map_err(|error| format!("cannot read {}: {error}", entry.path().display()))?;
            let path = entry.path();
            if kind.is_dir() {
                let name = entry.file_name();
                let skipped = name.to_string_lossy().starts_with('.')
                    || name == "target"
                    || name == "node_modules"
                    || project_manifest_path(&path).is_file();
                if !skipped {
                    waiting.push(path);
                }
            } else if kind.is_file() && path.extension().is_some_and(|ending| ending == "gu") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// What one test left behind, to be reported in declaration order.
struct TestOutcome {
    stdout: Option<String>,
    stderr: Option<String>,
    /// What the test printed with `print` and with `eprint`.
    program_stdout: String,
    program_stderr: String,
    host_stderr: String,
    failed: bool,
    /// It failed after being refused at a limit, by a stop or by an `Err` value: the run's memory
    /// limit is shared with other tests.
    over_memory: bool,
    json: guion_json::Value,
}

/// Whether the project's tests may run side by side: `[test].parallel` in `guion.toml`, true
/// unless set to false. Tests that share a file or a database name it `false`.
fn tests_may_run_in_parallel(root: &std::path::Path) -> Result<bool, String> {
    let manifest_path = project_manifest_path(root);
    if !manifest_path.is_file() {
        return Ok(true);
    }
    let text = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("cannot read {}: {error}", manifest_path.display()))?;
    let manifest: guion_toml::Value = guion_toml::from_str(&text)
        .map_err(|error| format!("{}: invalid TOML: {error}", manifest_path.display()))?;
    let Some(table) = manifest.get("test") else {
        return Ok(true);
    };
    let table = table
        .as_table()
        .ok_or("guion.toml [test] must be a table")?;
    if let Some(key) = table.keys().find(|key| key.as_str() != "parallel") {
        return Err(format!("unsupported guion.toml [test] field `{key}`"));
    }
    match table.get("parallel") {
        None => Ok(true),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "guion.toml [test].parallel must be a boolean".to_owned()),
    }
}

/// How many tests run at once: every core, or `GUION_TEST_JOBS`; one when the project's
/// `[test].parallel` is false and `GUION_TEST_JOBS` does not say otherwise.
fn test_jobs(tests: usize, parallel: bool) -> usize {
    let wanted = env::var("GUION_TEST_JOBS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|jobs| *jobs > 0)
        .unwrap_or_else(|| {
            if !parallel {
                return 1;
            }
            std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1)
        });
    wanted.min(tests).max(1)
}

#[allow(clippy::too_many_arguments)]
fn run_one_test(
    test: &guion_model::Function,
    path: &str,
    artifact: &Artifact,
    project_root: &std::path::Path,
    prototype: &guion_runtime::Prototype,
    base_policy: &guion_runtime::HostPolicy,
    tape: Option<&(bool, std::path::PathBuf)>,
    replaying: bool,
) -> Result<TestOutcome, String> {
    if !test.parameters.is_empty() || test.result != guion_model::Type::Unit {
        let message = "test functions must have no parameters and return Unit";
        return Ok(TestOutcome {
            stdout: None,
            stderr: Some(format!("FAILED {}: {message}", test.name)),
            program_stdout: String::new(),
            program_stderr: String::new(),
            host_stderr: String::new(),
            failed: true,
            over_memory: false,
            json: guion_json::json!({
                "name": test.name,
                "status": "failed",
                "diagnostic": {
                    "code": "E_TEST_SIGNATURE",
                    "message": message,
                    "trace": []
                }
            }),
        });
    }
    // Each test gets its own private `temp:` folder, removed when the test ends. A replayed
    // test gets no file access at all.
    let scratch = if replaying {
        None
    } else {
        Some(scratch::ScratchDir::create()?)
    };
    let mut policy = base_policy.clone();
    if let Some(folder) = &scratch {
        policy = policy.with_file_root_alias("temp:", folder.path());
    }
    let runtime = match tape {
        Some((replay, directory)) => {
            let file = directory.join(format!("{}.tape", test.name));
            if *replay {
                Runtime::new().with_tape(guion_runtime::TapeMode::Replay(file))
            } else {
                Runtime::new()
                    .with_tape(guion_runtime::TapeMode::Record(file))
                    .with_tape_redactions(tape_redactions(project_root))
            }
        }
        None => Runtime::new(),
    };
    let mut instance = runtime
        .fork(prototype, policy)
        .map_err(|error| render_runtime(path, artifact, &error))?;
    let outcome = instance.invoke(&test.name, vec![]);
    let tape_outcome = instance.finish_tape();
    let outcome = match (outcome, tape_outcome) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    };
    let result = match outcome {
        Ok(_) => TestOutcome {
            stdout: Some(format!("ok {}", test.name)),
            stderr: None,
            program_stdout: String::new(),
            program_stderr: String::new(),
            host_stderr: String::new(),
            failed: false,
            over_memory: false,
            json: guion_json::json!({
                "name": test.name,
                "status": "passed"
            }),
        },
        Err(error) => {
            let trace = error
                .trace
                .iter()
                .map(|span| {
                    let source = artifact
                        .sources
                        .get(span.source_id as usize)
                        .map(String::as_str)
                        .unwrap_or(path);
                    guion_json::json!({
                        "source": source,
                        "line": span.line,
                        "column": span.column
                    })
                })
                .collect::<Vec<_>>();
            let mut diagnostic = guion_json::json!({
                "code": error.code,
                "message": error.message,
                "trace": trace
            });
            if let Some(grant) = &error.grant {
                diagnostic["grant"] = grant_json(grant);
            }
            // The source line goes above the values a failed `assert` reports.
            let mut report = render_runtime(path, artifact, &error);
            let values = report
                .find("\n  left: ")
                .filter(|_| error.code == "R_ASSERTION")
                .unwrap_or(report.len());
            report.insert_str(values, &failed_assertion(artifact, project_root, &error));
            TestOutcome {
                stdout: None,
                stderr: Some(format!("FAILED {}: {report}", test.name)),
                program_stdout: String::new(),
                program_stderr: String::new(),
                host_stderr: String::new(),
                failed: true,
                over_memory: error.code == "R_ALLOCATION_LIMIT"
                    || instance.was_refused_by_a_limit(),
                json: guion_json::json!({
                    "name": test.name,
                    "status": "failed",
                    "diagnostic": diagnostic
                }),
            }
        }
    };
    let mut result = TestOutcome {
        program_stdout: instance.take_output(),
        program_stderr: instance.take_program_stderr(),
        host_stderr: instance.take_host_stderr(),
        ..result
    };
    result.json["program_stdout"] = result.program_stdout.as_str().into();
    result.json["program_stderr"] = result.program_stderr.as_str().into();
    instance.close();
    drop(scratch);
    Ok(result)
}

fn run_tests(
    path: &str,
    artifact: &Artifact,
    project_root: &std::path::Path,
    options: &TestOptions,
) -> Result<(usize, bool), String> {
    let json_report = options.json;
    let tape = options.tape.as_ref();
    if let Some((false, directory)) = tape {
        fs::create_dir_all(directory)
            .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    }
    let tests = artifact
        .functions
        .iter()
        .filter(|function| function.name.starts_with("test_"))
        .filter(|function| {
            options.filters.is_empty()
                || options
                    .filters
                    .iter()
                    .any(|wanted| function.name.contains(wanted.as_str()))
        })
        .collect::<Vec<_>>();
    if options.list {
        for test in &tests {
            println!("{}", test.name);
        }
        return Ok((tests.len(), true));
    }
    let base_policy = if tape.is_some_and(|(replay, _)| *replay) {
        // A replayed test is fed from its tape and gets no access to anything.
        runtime_policy(project_root)?
    } else {
        runtime_policy(project_root)?.with_file_access(project_root, true, true)
    };
    let replaying = tape.is_some_and(|(replay, _)| *replay);
    #[cfg(feature = "python-interop")]
    let base_policy = match env::var_os("GUION_PYTHON") {
        Some(interpreter) => {
            base_policy.with_python(interpreter, std::time::Duration::from_secs(15))
        }
        None => base_policy,
    };
    let base_policy = match &options.terms {
        Some(rules) => {
            refuse_labelled_recording(artifact, tape.is_some_and(|(replay, _)| !replay))?;
            base_policy.with_terms(rules.clone())
        }
        None => base_policy,
    };
    // The program is verified, prepared and compiled to machine code once. Each test then gets
    // a fresh instance (its own limits, state, `temp:` folder and tape) that shares all of it.
    let mut prototype = Runtime::new()
        .load_prototype(artifact.clone(), base_policy.clone())
        .map_err(|error| render_runtime(path, artifact, &error))?;
    prototype.prepare_entries(tests.iter().map(|test| test.name.as_str()));
    // What the compiler and the files tested before this one left in the allocator's chunks (they are
    // never returned) is not what this file's tests hold, so the run limit does not count it.
    pool_alloc::mark_run_start();
    let jobs = test_jobs(tests.len(), tests_may_run_in_parallel(project_root)?);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let abort = std::sync::atomic::AtomicBool::new(false);
    // The run limit is measured on the whole process, so a test can reach it on memory that other
    // tests hold, or that earlier ones left in the allocator. Such a test is run again by itself
    // when the others are done, and that result is the one reported.
    let alone = std::sync::Mutex::new(Vec::<usize>::new());
    let working = std::sync::atomic::AtomicUsize::new(jobs);
    let (sender, receiver) = std::sync::mpsc::channel::<(usize, Result<TestOutcome, String>)>();
    let mut failures = 0usize;
    let mut results = Vec::with_capacity(tests.len());
    let mut fatal: Option<String> = None;
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let sender = sender.clone();
            let (tests, prototype, next, abort, base_policy, alone, working) = (
                &tests,
                &prototype,
                &next,
                &abort,
                &base_policy,
                &alone,
                &working,
            );
            scope.spawn(move || {
                let run = |at: usize| {
                    run_one_test(
                        tests[at],
                        path,
                        artifact,
                        project_root,
                        prototype,
                        base_policy,
                        tape,
                        replaying,
                    )
                };
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if at >= tests.len() || abort.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let outcome = run(at);
                    if tests.len() > 1 && outcome.as_ref().is_ok_and(|outcome| outcome.over_memory)
                    {
                        alone
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(at);
                        continue;
                    }
                    if outcome.is_err() {
                        abort.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    if sender.send((at, outcome)).is_err() {
                        break;
                    }
                }
                // The last worker to finish runs those tests, one at a time.
                if working.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                    let mut again = std::mem::take(
                        &mut *alone
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    );
                    again.sort_unstable();
                    for at in again {
                        pool_alloc::mark_run_start();
                        if sender.send((at, run(at))).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        drop(sender);
        // Reported in declaration order, whichever test finishes first.
        let mut waiting: BTreeMap<usize, Result<TestOutcome, String>> = BTreeMap::new();
        let mut shown = 0usize;
        while let Ok((at, outcome)) = receiver.recv() {
            waiting.insert(at, outcome);
            while let Some(outcome) = waiting.remove(&shown) {
                shown += 1;
                match outcome {
                    Ok(outcome) => {
                        if !json_report {
                            print!("{}", outcome.program_stdout);
                            eprint!("{}", outcome.program_stderr);
                            if let Some(line) = &outcome.stdout {
                                println!("{line}");
                            }
                            if let Some(line) = &outcome.stderr {
                                eprintln!("{line}");
                            }
                        }
                        eprint!("{}", outcome.host_stderr);
                        if outcome.failed {
                            failures += 1;
                        }
                        results.push(outcome.json);
                    }
                    Err(message) => {
                        fatal.get_or_insert(message);
                    }
                }
            }
        }
    });
    if let Some(message) = fatal {
        return Err(message);
    }
    if json_report {
        println!(
            "{}",
            guion_json::json!({
                "schema_version": 1,
                "kind": "guion_test_report",
                "source": path,
                "summary": {
                    "total": tests.len(),
                    "passed": tests.len().saturating_sub(failures),
                    "failed": failures
                },
                "tests": results
            })
        );
    }
    if failures > 0 {
        if json_report {
            return Ok((tests.len(), false));
        }
        return Err(format!(
            "{failures} of {} failed",
            counted(tests.len(), "test")
        ));
    }
    if !json_report {
        println!("{} passed", counted(tests.len(), "test"));
    }
    Ok((tests.len(), true))
}

fn print_cli_diagnostic(code: &str, message: &str) {
    println!(
        "{}",
        guion_json::json!({
            "schema_version": 1,
            "kind": "guion_diagnostic",
            "diagnostic": {
                "code": code,
                "message": message,
            }
        })
    );
}

#[cfg(feature = "python-interop")]
fn print_sync_failure(code: &str, message: &str) {
    println!(
        "{}",
        guion_json::json!({
            "schema_version": 1,
            "kind": "guion_sync_report",
            "status": "failed",
            "diagnostic": {
                "code": code,
                "message": message,
            }
        })
    );
}

#[cfg(feature = "python-interop")]
fn file_sha256(path: &Path) -> Result<String, String> {
    let bytes =
        fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn package_failure_diagnostic(message: &str) -> guion_json::Value {
    if let Some((location, detail)) = message.split_once(": error[") {
        if let Some((code, message)) = detail.split_once("]: ") {
            let mut location_parts = location.rsplitn(3, ':');
            let column = location_parts
                .next()
                .and_then(|part| part.parse::<u32>().ok());
            let line = location_parts
                .next()
                .and_then(|part| part.parse::<u32>().ok());
            let source = location_parts.next();
            if let (Some(column), Some(line), Some(source)) = (column, line, source) {
                return guion_json::json!({
                    "schema_version": 1,
                    "kind": "guion_diagnostic",
                    "diagnostic": {
                        "code": code,
                        "message": message,
                        "source": source,
                        "line": line,
                        "column": column,
                    }
                });
            }
        }
    }
    guion_json::json!({
        "schema_version": 1,
        "kind": "guion_diagnostic",
        "diagnostic": {
            "code": "E_PACKAGE_FAILED",
            "message": message,
        }
    })
}

fn render_diagnostic(path: &str, error: &guion_model::Diagnostic) -> String {
    let mut lines = vec![render_one_diagnostic(path, error)];
    lines.extend(
        error
            .others()
            .iter()
            .map(|other| render_one_diagnostic(path, other)),
    );
    lines.join("\n")
}

fn render_one_diagnostic(path: &str, error: &guion_model::Diagnostic) -> String {
    let source = error.source_name.as_deref().unwrap_or(path);
    format!(
        "{source}:{}:{}: error[{}]: {}{}",
        error.span.line,
        error.span.column,
        error.code,
        error.message,
        error
            .suggestions()
            .iter()
            .map(|candidate| format!("\nhelp: did you mean `{candidate}`?"))
            .collect::<String>()
    )
}

fn render_diagnostic_json(path: &str, error: &guion_model::Diagnostic) -> guion_json::Value {
    let mut report = guion_json::json!({
        "schema_version": 1,
        "kind": "guion_diagnostic",
        "diagnostic": {
            "code": error.code,
            "message": error.message,
            "source": error.source_name.as_deref().unwrap_or(path),
            "line": error.span.line,
            "column": error.span.column
        }
    });
    if !error.suggestions().is_empty() {
        report["diagnostic"]["suggestions"] = guion_json::json!(error.suggestions());
    }
    if !error.others().is_empty() {
        report["others"] = error
            .others()
            .iter()
            .map(|other| render_diagnostic_json(path, other)["diagnostic"].clone())
            .collect::<Vec<_>>()
            .into();
    }
    report
}

fn runtime_diagnostic_json(
    path: &str,
    artifact: &Artifact,
    error: &guion_model::RuntimeError,
) -> guion_json::Value {
    let trace = error
        .trace
        .iter()
        .map(|span| {
            let source = artifact
                .sources
                .get(span.source_id as usize)
                .map(String::as_str)
                .unwrap_or(path);
            guion_json::json!({
                "source": source,
                "line": span.line,
                "column": span.column
            })
        })
        .collect::<Vec<_>>();
    let mut diagnostic = guion_json::json!({
        "code": error.code,
        "message": error.message,
        "trace": trace
    });
    if let Some((used, limit)) = error.step_usage {
        diagnostic["used"] = guion_json::json!(used);
        diagnostic["limit"] = guion_json::json!(limit);
    }
    if let Some(grant) = &error.grant {
        diagnostic["grant"] = grant_json(grant);
    }
    diagnostic
}

/// The machine form of a missing grant: the manifest table, key and value, and the run flag.
fn grant_json(grant: &guion_model::GrantHint) -> guion_json::Value {
    guion_json::json!({
        "table": grant.table,
        "key": grant.key,
        "value": grant.value,
        "flag": if grant.flag.is_empty() {
            guion_json::Value::Null
        } else {
            guion_json::Value::String(grant.flag.clone())
        },
    })
}

/// The source line of an assertion that failed, on a line of its own, or nothing.
fn failed_assertion(
    artifact: &Artifact,
    project_root: &Path,
    error: &guion_model::RuntimeError,
) -> String {
    let line = || {
        let span = error.trace.first()?;
        let name = artifact.sources.get(span.source_id as usize)?;
        if error.code != "R_ASSERTION" || name.starts_with("std:") || name.starts_with("pkg:") {
            return None;
        }
        let source = fs::read_to_string(project_root.join(name)).ok()?;
        let line = source.lines().nth(span.line.checked_sub(1)?)?;
        Some(format!("\n    {}", line.trim()))
    };
    line().unwrap_or_default()
}

fn render_runtime(path: &str, artifact: &Artifact, error: &guion_model::RuntimeError) -> String {
    let source_for = |span: &guion_model::Span| {
        artifact
            .sources
            .get(span.source_id as usize)
            .map(String::as_str)
            .unwrap_or(path)
    };
    let where_ = error
        .trace
        .first()
        .map(|s| format!("{}:{}:{}: ", source_for(s), s.line, s.column))
        .unwrap_or_default();
    // Recursion repeats one place many times: it is shown once, with how many more there were.
    let mut frames = String::new();
    let mut rest = error.trace.iter().skip(1).peekable();
    while let Some(span) = rest.next() {
        let place = format!("{}:{}:{}", source_for(span), span.line, span.column);
        let mut more = 0;
        while rest.peek().is_some_and(|next| {
            next.source_id == span.source_id && next.line == span.line && next.column == span.column
        }) {
            rest.next();
            more += 1;
        }
        frames.push_str(&format!("\n  at {place}"));
        if more > 0 {
            frames.push_str(&format!(" (and {more} more like it)"));
        }
    }
    let fix = error
        .grant
        .as_ref()
        .map(|grant| grant.fix_it())
        .filter(|text| !text.is_empty())
        .map(|text| format!("\n{text}"))
        .unwrap_or_default();
    let fix = if error.code == "R_CALL_DEPTH" {
        format!(
            "{fix}\nto allow deeper calls, set `call_depth_limit` under `[runtime]` in guion.toml"
        )
    } else {
        fix
    };
    format!(
        "{where_}runtime error[{}]: {}{}{}",
        error.code, error.message, fix, frames
    )
}

#[cfg(test)]
mod tests {
    use super::{
        add_runtime_profile, copy_rust_notices, distribution_rust_notices, function_deprecations,
        publish_package_stage,
    };
    use guion_json::json;
    use std::fs;

    #[test]
    fn an_installed_release_gives_packages_its_rust_notices() {
        let base = std::env::temp_dir().join(format!("guion-notices-{}", std::process::id()));
        let licenses = base.join("share/guion/licenses");
        fs::create_dir_all(licenses.join("rust/a-1.0.0")).unwrap();
        fs::write(licenses.join("RUST-DEPENDENCIES.md"), "a 1.0.0\n").unwrap();
        fs::write(licenses.join("rust/a-1.0.0/LICENSE"), "text\n").unwrap();
        fs::create_dir_all(base.join("bin")).unwrap();
        fs::write(base.join("bin/guion"), "").unwrap();
        let app = base.join("app");
        fs::create_dir_all(&app).unwrap();

        let bundle = distribution_rust_notices(&base.join("bin/guion"), &app).unwrap();

        assert!(bundle.is_some());
        assert!(app.join("licenses/rust/a-1.0.0/LICENSE").is_file());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn deprecation_markers_attach_to_the_public_function_below_them() {
        let source = "# deprecated(since 0.3.0): use b\npub fn a() -> Int:\n    return 1\n\n\
                      # deprecated(since 0.3.0): use d\nfn c() -> Int:\n    return 1\n\n\
                      # deprecated(since 0.4.0): use f\n# More about it.\npub fn e() -> Int:\n    return 1\n\n\
                      # deprecated(since 0.4.0): use g h\npub fn bad() -> Int:\n    return 1\n";
        let found = function_deprecations(source);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found["a"], ("0.3.0".to_owned(), "b".to_owned()));
        assert_eq!(found["e"], ("0.4.0".to_owned(), "f".to_owned()));
    }

    #[test]
    fn small_blocks_survive_crossing_threads_through_the_pool_allocator() {
        // One thread claims the owned free lists and the others use thread-local ones; blocks
        // freed on a different thread from the one that made them must stay intact.
        let made_here: Vec<Vec<u64>> = (0..2_000u64)
            .map(|i| vec![i; 1 + (i % 40) as usize])
            .collect();
        let workers: Vec<_> = (0..4u64)
            .map(|worker| {
                std::thread::spawn(move || {
                    (0..2_000u64)
                        .map(|i| vec![worker * 10_000 + i; 1 + (i % 40) as usize])
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let freer = std::thread::spawn(move || {
            for (i, block) in made_here.iter().enumerate() {
                assert!(block.iter().all(|&value| value == i as u64));
            }
        });
        let made_there: Vec<Vec<Vec<u64>>> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        freer.join().unwrap();
        let again: Vec<Vec<u64>> = (0..8_000u64)
            .map(|i| vec![i; 1 + (i % 40) as usize])
            .collect();
        for (worker, blocks) in made_there.iter().enumerate() {
            for (i, block) in blocks.iter().enumerate() {
                assert!(block
                    .iter()
                    .all(|&value| value == worker as u64 * 10_000 + i as u64));
            }
        }
        for (i, block) in again.iter().enumerate() {
            assert!(block.iter().all(|&value| value == i as u64));
        }
    }

    #[test]
    fn runtime_profile_is_only_added_when_enabled() {
        let mut report = json!({"status": "passed"});

        add_runtime_profile(&mut report, None);
        assert!(report.get("runtime_profile").is_none());

        add_runtime_profile(
            &mut report,
            Some(json!({"dynamic_guest_conditional_branch_executions": 3})),
        );
        assert_eq!(
            report["runtime_profile"]["dynamic_guest_conditional_branch_executions"],
            3
        );
    }

    #[test]
    fn copies_and_records_rust_notices_from_the_runtime_distribution() {
        let root = std::env::temp_dir().join(format!(
            "guion rust notices 起点-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let distribution = root.join("distribution");
        let app = root.join("app");
        let licenses = distribution.join("licenses");
        fs::create_dir_all(licenses.join("rust/example-1.2.3")).unwrap();
        fs::write(licenses.join("RUST-DEPENDENCIES.md"), "# Rust notices\n").unwrap();
        fs::write(
            licenses.join("rust/example-1.2.3/LICENSE-MIT"),
            "example license\n",
        )
        .unwrap();
        fs::create_dir_all(&app).unwrap();

        let bundle = copy_rust_notices(&distribution, &app).unwrap().unwrap();

        assert_eq!(
            fs::read_to_string(app.join("licenses/RUST-DEPENDENCIES.md")).unwrap(),
            "# Rust notices\n"
        );
        assert_eq!(
            fs::read_to_string(app.join("licenses/rust/example-1.2.3/LICENSE-MIT")).unwrap(),
            "example license\n"
        );
        assert!(!bundle.inventory_sha256.is_empty());
        assert!(!bundle.files_sha256.is_empty());
        assert!(bundle.files_size_bytes > 0);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn package_publication_never_replaces_an_existing_destination() {
        let root = std::env::temp_dir().join(format!(
            "guion atomic package publication Ω-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stage = root.join("staged package");
        let destination = root.join("final package");
        fs::create_dir_all(&stage).unwrap();
        fs::create_dir_all(&destination).unwrap();
        fs::write(stage.join("new"), "new package").unwrap();
        fs::write(destination.join("racer"), "another process won").unwrap();

        let error = publish_package_stage(&stage, &destination).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read_to_string(destination.join("racer")).unwrap(),
            "another process won"
        );
        assert_eq!(
            fs::read_to_string(stage.join("new")).unwrap(),
            "new package"
        );
        let _ = fs::remove_dir_all(root);
    }
}
