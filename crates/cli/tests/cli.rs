mod common;

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    thread,
};

/// What a package calls its launcher and its runtime on this system.
const LAUNCHER: &str = if cfg!(windows) { "run.cmd" } else { "run" };
const RUNTIME: &str = if cfg!(windows) { "guion.exe" } else { "guion" };

#[test]
fn misplaced_option_and_result_constructors_are_reported_at_the_source_line() {
    let dir = std::env::temp_dir().join(format!(
        "guion-constructor-context-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _cleanup = RemoveDirOnDrop(dir.clone());
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        // Nothing says which Option `None` is.
        (
            "option.gu",
            "record Box:\n    value: Int\n\nfn main() -> Int:\n    let unknown = None\n    return 0\n",
            "E_OPTION_CONSTRUCTOR_CONTEXT",
            "option.gu:5:",
        ),
        // `Ok` where an Int is expected.
        (
            "result.gu",
            "fn wrap() -> Option[Int]:\n    return Some(Ok(1))\n\nfn main() -> Int:\n    return 0\n",
            "E_RESULT_CONSTRUCTOR_CONTEXT",
            "result.gu:2:",
        ),
    ];
    for (name, source, code, location) in cases {
        std::fs::write(dir.join(name), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["run", name])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(code), "{stderr}");
        assert!(stderr.contains(location), "{stderr}");
    }
}

#[test]
fn version_reports_artifact_and_pinned_timezone_data_versions() {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("--version")
        .output()
        .expect("start Guion version command");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "guion {} (artifact format {}, timezone data {})\n",
            env!("CARGO_PKG_VERSION"),
            guion_model::Artifact::CURRENT_VERSION,
            guion_runtime::stdlib_services::IANA_TZDB_VERSION
        )
    );
}

/// The site prints `guion --version` from `site/src/content/cli.json`. Its own check runs only
/// where a release binary is built, so a format bump once left the site three formats behind;
/// this runs with every `cargo test`.
#[test]
fn site_cli_version_line_matches_the_binary() {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("--version")
        .output()
        .expect("start Guion version command");
    let cli: guion_json::Value = guion_json::from_str(
        &std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../site/src/content/cli.json"),
        )
        .expect("site/src/content/cli.json exists"),
    )
    .expect("cli.json parses");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        cli["version"].as_str().unwrap(),
        "update `version` in site/src/content/cli.json and rebuild the site with `node site/tools/build.mjs`"
    );
}

#[test]
fn help_lists_every_command_and_exits_successfully() {
    for flag in ["--help", "-h", "help"] {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .arg(flag)
            .output()
            .expect("start Guion help command");
        assert!(output.status.success(), "{flag}");
        let text = String::from_utf8(output.stdout).unwrap();
        let usage = text.lines().next().unwrap();
        for command in usage
            .trim_start_matches("usage: guion <")
            .split(['|', '>'])
            .take_while(|name| !name.contains(' '))
        {
            assert!(
                text.lines()
                    .skip(1)
                    .any(|line| line.split_whitespace().next() == Some(command)
                        || line.contains(command)),
                "{flag} does not describe `{command}`"
            );
        }
        assert!(usage.contains("|cache>"), "usage names the cache command");
    }
    let unknown = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("no-such-command")
        .output()
        .expect("start Guion with an unknown command");
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("|cache>"));
}

#[test]
fn temporal_resolver_api_and_example_are_discoverable_to_agents() {
    let repository = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let time = fs::read_to_string(repository.join("language/stdlib/time.gu")).unwrap();
    assert!(time.contains("pub fn resolve_local"));
    assert!(time.contains("pub fn time_zone_data_version"));
    let host_api = fs::read_to_string(repository.join("language/host-api.md")).unwrap();
    assert!(host_api.contains("resolve_local"));
    assert!(host_api.contains("fold"));
    assert!(host_api.contains("gap"));
    assert!(host_api.contains("2026c"));

    let index: guion_json::Value =
        guion_json::from_slice(&fs::read(repository.join("docs/agents/index.json")).unwrap())
            .unwrap();
    let example = index["examples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|example| example["id"] == "native_temporal_resolution")
        .expect("agent index registers native temporal example");
    let source_path = example["source"].as_str().unwrap();
    let source = fs::read_to_string(repository.join(source_path)).unwrap();
    assert!(source.contains("resolve_local"));
    assert!(source.contains("resolution.kind == \"fold\""));
    assert!(source.contains("time_zone_data_version"));
}

#[test]
fn typed_http_response_example_compiles_through_the_cli_without_network_access() {
    let repository = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let example = repository.join("docs/agents/examples/http_request.gu");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", example.to_str().unwrap()])
        .output()
        .expect("start Guion check command");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "python-interop")]
fn python3_path() -> String {
    let output = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn new_creates_a_guion_project_using_guion_names() {
    let base = std::env::temp_dir().join(format!("guion-new-smoke-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let project = base.join("hello-guion");

    let created = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["new", project.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(
        created.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&created.stdout),
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(project.join("src/main.gu").is_file());
    assert!(project.join("guion.toml").is_file());
    assert!(!project.join("src/main.vr").exists());
    assert!(!project.join("veritas.toml").exists());
    let source = fs::read_to_string(project.join("src/main.gu")).unwrap();
    assert!(source.contains("Hello, Guion!"));
    let guide = fs::read_to_string(project.join("README.md")).unwrap();
    assert!(guide.contains("guion check"));
    assert!(guide.contains("src/main.gu"));
    let _ = fs::remove_dir_all(base);
}

#[test]
fn legacy_veritas_project_names_remain_readable_during_the_transition() {
    let base = std::env::temp_dir().join(format!("guion-legacy-project-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(
        base.join("veritas.toml"),
        "[project]\nname = \"legacy-project\"\nversion = \"0.1.0\"\nentry = \"src/main.vr\"\n",
    )
    .unwrap();
    fs::write(
        base.join("src/main.vr"),
        "fn main() -> Int:\n    print(\"legacy input works\")\n    return 0\n",
    )
    .unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", base.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "legacy input works\n");
    let _ = fs::remove_dir_all(base);
}

struct RemoveDirOnDrop(std::path::PathBuf);

impl Drop for RemoveDirOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn source_cache_project(name: &str) -> (std::path::PathBuf, RemoveDirOnDrop) {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let project = std::env::temp_dir().join(format!(
        "guion-source-cache-{}-{}-{}",
        std::process::id(),
        name,
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&project);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"source-cache-test\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    (project.clone(), RemoveDirOnDrop(project))
}

fn run_source_cache(project: &std::path::Path, flags: &[&str]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_guion"));
    command.args(["run", "--json"]);
    command.args(flags);
    command.arg(project);
    command.output().unwrap()
}

#[cfg(feature = "python-interop")]
#[test]
fn sync_json_reports_arguments_and_missing_python_configuration() {
    let base = std::env::temp_dir().join(format!("guion-json-sync-{}", std::process::id()));
    let project = base.join("plain project");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"sync-json-test\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(project.join("main.gu"), "fn main() -> Int:\n    return 0\n").unwrap();

    let no_python = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--json", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(no_python.status.code(), Some(1));
    assert!(no_python.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&no_python.stdout).unwrap();
    assert_eq!(report["kind"], "guion_sync_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["status"], "failed");
    assert_eq!(report["diagnostic"]["code"], "E_SYNC_CONFIGURATION");

    let missing = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--json", base.join("missing").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(report["kind"], "guion_sync_report");
    assert_eq!(report["diagnostic"]["code"], "E_PROJECT_NOT_FOUND");

    let args = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--json"])
        .output()
        .unwrap();
    assert_eq!(args.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&args.stdout).unwrap();
    assert_eq!(report["diagnostic"]["code"], "E_SYNC_ARGUMENT");
    let _ = fs::remove_dir_all(base);
}

#[cfg(all(unix, feature = "python-interop"))]
#[test]
fn failed_dependency_update_preserves_the_previous_locked_environment() {
    let base = std::env::temp_dir().join(format!(
        "guion-sync-update-recovery-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bridge = base.join(".guion/python-bridge");
    fs::create_dir_all(bridge.join(".venv/bin")).unwrap();
    fs::write(
        base.join("guion.toml"),
        "[project]\nname = \"sync-recovery\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[python]\nversion = \"3.14.8\"\ndependencies = [\"requests==2.32.5\"]\n",
    )
    .unwrap();
    fs::write(base.join("main.gu"), "fn main() -> Int:\n    return 0\n").unwrap();
    let old_uv_lock = "version = 1\npackage = \"previous working dependency graph\"\n";
    let old_guion_lock = "format_version = 1\nmanifest_sha256 = \"previous manifest\"\n";
    fs::write(bridge.join("uv.lock"), old_uv_lock).unwrap();
    fs::write(base.join("guion.lock"), old_guion_lock).unwrap();
    fs::write(bridge.join(".venv/bin/keep-me"), "previous environment\n").unwrap();
    let fake_uv = base.join("fake-uv");
    fs::write(
        &fake_uv,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf 'uv 0.13.4\\n'; exit 0; fi\nif [ \"$1\" = \"lock\" ]; then shift; while [ \"$#\" -gt 0 ]; do if [ \"$1\" = \"--project\" ]; then shift; printf 'version = 1\\npackage = \\\"failed update candidate\\\"\\n' > \"$1/uv.lock\"; exit 0; fi; shift; done; fi\nif [ \"$1\" = \"sync\" ]; then printf 'simulated dependency installation failure\\n' >&2; exit 17; fi\nexit 99\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(&fake_uv).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&fake_uv, permissions).unwrap();

    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--update", "--json"])
        .arg(&base)
        .env("GUION_UV", &fake_uv)
        .output()
        .unwrap();
    assert_eq!(report.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["diagnostic"]["code"], "E_DEPENDENCY_INSTALL_FAILED");
    assert_eq!(
        fs::read_to_string(bridge.join("uv.lock")).unwrap(),
        old_uv_lock
    );
    assert_eq!(
        fs::read_to_string(base.join("guion.lock")).unwrap(),
        old_guion_lock
    );
    assert_eq!(
        fs::read_to_string(bridge.join(".venv/bin/keep-me")).unwrap(),
        "previous environment\n"
    );
    let _ = fs::remove_dir_all(base);
}

#[cfg(all(unix, feature = "python-interop"))]
#[test]
fn successful_dependency_update_commits_new_environment_and_matching_locks() {
    let base = std::env::temp_dir().join(format!(
        "guion-sync-update-commit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bridge = base.join(".guion/python-bridge");
    fs::create_dir_all(bridge.join(".venv/bin")).unwrap();
    fs::write(
        base.join("guion.toml"),
        "[project]\nname = \"sync-commit\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[python]\nversion = \"3.14.8\"\ndependencies = [\"requests==2.32.5\"]\n",
    )
    .unwrap();
    fs::write(base.join("main.gu"), "fn main() -> Int:\n    return 0\n").unwrap();
    fs::write(bridge.join("uv.lock"), "package = \"old\"\n").unwrap();
    fs::write(base.join("guion.lock"), "manifest_sha256 = \"old\"\n").unwrap();
    fs::write(bridge.join(".venv/bin/old-python"), "old environment\n").unwrap();
    let fake_uv = base.join("fake-uv");
    fs::write(
        &fake_uv,
        r##"#!/bin/sh
if [ "$1" = "--version" ]; then printf 'uv 0.13.4\n'; exit 0; fi
project=''
for arg in "$@"; do if [ "$previous" = "--project" ]; then project="$arg"; fi; previous="$arg"; done
if [ "$1" = "lock" ]; then printf 'version = 1\npackage = \"updated dependency graph\"\n' > "$project/uv.lock"; exit 0; fi
if [ "$1" = "sync" ]; then
  mkdir -p "$project/.venv/bin"
  cat > "$project/.venv/bin/python3" <<'PYTHON'
#!/bin/sh
printf '%s\n' 'Python 3.14.8'
PYTHON
  chmod 755 "$project/.venv/bin/python3"
  exit 0
fi
exit 99
"##,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(&fake_uv).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&fake_uv, permissions).unwrap();

    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--update", "--json"])
        .arg(&base)
        .env("GUION_UV", &fake_uv)
        .output()
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stdout)
    );
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["status"], "succeeded");
    assert_eq!(report["updated"], true);
    let committed_uv_lock = fs::read_to_string(bridge.join("uv.lock")).unwrap();
    assert!(committed_uv_lock.contains("updated dependency graph"));
    assert!(report["lock_sha256"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));
    assert!(report["bridge_lock_sha256"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));
    assert!(bridge.join(".venv/bin/python3").is_file());
    assert!(!bridge.join(".venv/bin/old-python").exists());
    let launched = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json"])
        .arg(&base)
        .env("GUION_UV", &fake_uv)
        .output()
        .unwrap();
    assert!(
        launched.status.success(),
        "{}",
        String::from_utf8_lossy(&launched.stdout)
    );
    let run_report: guion_json::Value = guion_json::from_slice(&launched.stdout).unwrap();
    assert_eq!(run_report["status"], "passed");
    let _ = fs::remove_dir_all(base);
}

#[cfg(not(feature = "python-interop"))]
#[test]
fn core_doctor_json_reports_disabled_python_interop() {
    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    assert!(report.status.success());
    assert!(report.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["kind"], "guion_doctor_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["python_interop"], "disabled");
    assert!(report["message"].as_str().is_some());
}

#[cfg(feature = "python-interop")]
#[test]
fn doctor_json_reports_native_and_python_interop_readiness() {
    let missing_uv =
        std::env::temp_dir().join(format!("guion-doctor-missing-uv-{}", std::process::id()));
    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doctor", "--json"])
        .env("GUION_UV", &missing_uv)
        .env_remove("GUION_PYTHON")
        .output()
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    assert!(report.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["kind"], "guion_doctor_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["runtime"]["status"], "available");
    assert_eq!(report["capabilities"]["pure_guion"], true);
    assert_eq!(report["capabilities"]["python_calls"], false);
    assert_eq!(report["python"]["sidecar_mode"], "not_configured");
    assert_eq!(report["managed_toolchain"]["status"], "unavailable");
    assert_eq!(
        report["managed_toolchain"]["diagnostic"]["code"],
        "E_UV_NOT_FOUND"
    );

    let explicit_python = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doctor", "--json"])
        .env("GUION_UV", &missing_uv)
        .env("GUION_PYTHON", "/opt/custom/python3")
        .output()
        .unwrap();
    assert!(explicit_python.status.success());
    let report: guion_json::Value = guion_json::from_slice(&explicit_python.stdout).unwrap();
    assert_eq!(report["capabilities"]["python_calls"], true);
    assert_eq!(report["python"]["sidecar_mode"], "explicit");
    assert_eq!(report["python"]["interpreter"], "/opt/custom/python3");
}

#[cfg(all(target_os = "macos", feature = "python-interop"))]
#[test]
fn run_json_reports_python_native_images_loaded_dynamically() {
    let base = std::env::temp_dir().join(format!(
        "guion-run-native-images-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    let source_c = base.join("probe.c");
    let library = base.join("libguion_cli_probe.dylib");
    fs::write(&source_c, "int guion_probe(void) { return 7; }\n").unwrap();
    let status = Command::new("cc")
        .args(["-dynamiclib", "-o"])
        .arg(&library)
        .arg(&source_c)
        .status()
        .unwrap();
    assert!(status.success());
    let python_module = base.join("native_loader.py");
    fs::write(
        &python_module,
        "import ctypes\ndef load(path):\n    return ctypes.CDLL(path).guion_probe()\n",
    )
    .unwrap();
    let source = base.join("main.gu");
    fs::write(
        &source,
        "extern python \"native_loader:load\" fn load_native(path: Text) -> Int\n\nfn main() -> Int:\n    return load_native(args()[0])\n",
    )
    .unwrap();
    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json"])
        .arg(&source)
        .arg(&library)
        .env("GUION_PYTHON", python3_path())
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        report.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&report.stdout)
    );
    assert!(
        report.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["kind"], "guion_run_report");
    assert_eq!(
        report["python_native_image_observation"],
        "macos_dyld_snapshot"
    );
    let library = fs::canonicalize(library).unwrap();
    assert!(report["python_native_images"].as_array().unwrap().contains(
        &guion_json::Value::String(library.to_string_lossy().into_owned())
    ));
    let _ = fs::remove_dir_all(base);
}

#[cfg(all(target_os = "macos", feature = "python-interop"))]
#[test]
fn run_json_keeps_python_native_images_observed_before_a_call_failure() {
    let base = std::env::temp_dir().join(format!(
        "guion-run-native-image-failure-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&base).unwrap();
    let source_c = base.join("probe.c");
    let library = base.join("libguion_cli_failure_probe.dylib");
    fs::write(&source_c, "int guion_probe(void) { return 7; }\n").unwrap();
    let status = Command::new("cc")
        .args(["-dynamiclib", "-o"])
        .arg(&library)
        .arg(&source_c)
        .status()
        .unwrap();
    assert!(status.success());
    fs::write(
        base.join("native_loader.py"),
        "import ctypes\ndef load_then_fail(path):\n    ctypes.CDLL(path)\n    raise RuntimeError('failure after load')\n",
    )
    .unwrap();
    let source = base.join("main.gu");
    fs::write(
        &source,
        "extern python \"native_loader:load_then_fail\" fn load_native(path: Text) -> Int\n\nfn main() -> Int:\n    return load_native(args()[0])\n",
    )
    .unwrap();
    let report = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json"])
        .arg(&source)
        .arg(&library)
        .env("GUION_PYTHON", python3_path())
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(report.status.code(), Some(1));
    assert!(
        report.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["status"], "failed");
    assert_eq!(report["diagnostic"]["code"], "R_PYTHON_CALL");
    assert_eq!(
        report["python_native_image_observation"],
        "macos_dyld_snapshot"
    );
    let library = fs::canonicalize(library).unwrap();
    assert!(report["python_native_images"].as_array().unwrap().contains(
        &guion_json::Value::String(library.to_string_lossy().into_owned())
    ));
    let _ = fs::remove_dir_all(base);
}

#[test]
fn package_json_reports_package_identity_verification_and_argument_failures() {
    let base = std::env::temp_dir().join(format!("guion-json-package-{}", std::process::id()));
    let project = base.join("project with spaces");
    let package = base.join("output app");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"json-package-test\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    print(\"packaged\")\n    return 0\n",
    )
    .unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            "--json",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}",
        String::from_utf8_lossy(&packaged.stderr)
    );
    assert!(packaged.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&packaged.stdout).unwrap();
    assert_eq!(report["kind"], "guion_package_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["directory"], package.to_string_lossy().as_ref());
    assert_eq!(report["package_schema_version"], 2);
    assert_eq!(
        report["artifact_sha256"],
        guion_json::from_slice::<guion_json::Value>(
            &fs::read(package.join("PACKAGE.json")).unwrap()
        )
        .unwrap()["artifact_sha256"]
    );
    assert_eq!(
        report["package_metadata_sha256"],
        format!(
            "{:x}",
            Sha256::digest(fs::read(package.join("PACKAGE.json")).unwrap())
        )
    );

    let verified = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", "--json", package.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    assert!(verified.stderr.is_empty());
    let verification: guion_json::Value = guion_json::from_slice(&verified.stdout).unwrap();
    assert_eq!(verification["kind"], "guion_package_verification_report");
    assert_eq!(verification["status"], "verified");

    fs::write(package.join("app.gub"), b"tampered artifact").unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", "--json", package.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(rejected.status.code(), Some(1));
    assert!(rejected.stderr.is_empty());
    let diagnostic: guion_json::Value = guion_json::from_slice(&rejected.stdout).unwrap();
    assert_eq!(diagnostic["diagnostic"]["code"], "E_PACKAGE_VERIFY_FAILED");

    let existing_output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            "--json",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(existing_output.status.code(), Some(1));
    assert!(existing_output.stderr.is_empty());
    let diagnostic: guion_json::Value = guion_json::from_slice(&existing_output.stdout).unwrap();
    assert_eq!(diagnostic["diagnostic"]["code"], "E_PACKAGE_OUTPUT_EXISTS");

    {
        #[cfg(unix)]
        use std::os::unix::fs::symlink;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file as symlink;

        let dangling = base.join("dangling package link");
        symlink(base.join("not created"), &dangling).unwrap();
        let rejected = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args([
                "package",
                "--json",
                project.to_str().unwrap(),
                "--output",
                dangling.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stderr.is_empty());
        let diagnostic: guion_json::Value = guion_json::from_slice(&rejected.stdout).unwrap();
        assert_eq!(diagnostic["diagnostic"]["code"], "E_PACKAGE_OUTPUT_EXISTS");
        assert!(fs::symlink_metadata(&dangling)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&dangling).unwrap(), base.join("not created"));
    }

    // Windows drops a space at the end of a folder's name.
    let unicode_package = base.join(if cfg!(windows) {
        "deliveries Ω/ Guion café"
    } else {
        "deliveries Ω / Guion café"
    });
    let unicode_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            "--json",
            project.to_str().unwrap(),
            "--output",
            unicode_package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        unicode_build.status.success(),
        "{}",
        String::from_utf8_lossy(&unicode_build.stderr)
    );
    let unicode_verified = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "verify-package",
            "--json",
            unicode_package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        unicode_verified.status.success(),
        "{}",
        String::from_utf8_lossy(&unicode_verified.stderr)
    );
    assert_eq!(
        guion_json::from_slice::<guion_json::Value>(&unicode_verified.stdout).unwrap()["status"],
        "verified"
    );
    let unicode_launch = Command::new(unicode_package.join(LAUNCHER))
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        unicode_launch.status.success(),
        "{}",
        String::from_utf8_lossy(&unicode_launch.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&unicode_launch.stdout),
        "packaged\n"
    );

    let missing = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["package", "--json", base.join("missing").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stderr.is_empty());
    let diagnostic: guion_json::Value = guion_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(diagnostic["kind"], "guion_diagnostic");
    assert_eq!(diagnostic["diagnostic"]["code"], "E_PROJECT_NOT_FOUND");

    let broken_project = base.join("broken project");
    fs::create_dir_all(&broken_project).unwrap();
    fs::write(
        broken_project.join("guion.toml"),
        "[project]\nname = \"broken-json-package\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(
        broken_project.join("main.gu"),
        "fn main() -> Int:\n    return missing_name\n",
    )
    .unwrap();
    let broken = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            "--json",
            broken_project.to_str().unwrap(),
            "--output",
            base.join("broken package").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(broken.status.code(), Some(1));
    assert!(broken.stderr.is_empty());
    let diagnostic: guion_json::Value = guion_json::from_slice(&broken.stdout).unwrap();
    assert_eq!(diagnostic["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert_eq!(diagnostic["diagnostic"]["line"], 2);
    let _ = fs::remove_dir_all(base);
}

#[test]
fn package_builds_a_relocatable_app_with_declared_resources() {
    let base = std::env::temp_dir().join(format!("guion-package-{}", std::process::id()));
    let project = base.join("project");
    let output_dir = base.join("out");
    let package = output_dir.join("greeting-app");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir_all(project.join("assets")).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"greeting-app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[package]\nresources = [\"assets/greeting.txt\", \"assets/unused.txt\"]\n",
    )
    .unwrap();
    fs::write(
        project.join("src/main.gu"),
        "fn main() -> Int:\n    print(unwrap(read_text(\"assets/greeting.txt\")))\n    return 0\n",
    )
    .unwrap();
    fs::write(
        project.join("assets/greeting.txt"),
        "Hello from the package!\n",
    )
    .unwrap();
    fs::write(project.join("assets/unused.txt"), "Unused package data.\n").unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}",
        String::from_utf8_lossy(&packaged.stderr)
    );
    assert_eq!(
        fs::read_to_string(package.join("assets/greeting.txt")).unwrap(),
        "Hello from the package!\n"
    );
    assert!(package.join("app.gub").is_file());
    assert!(package.join(RUNTIME).is_file());
    let package_report: guion_json::Value =
        guion_json::from_slice(&fs::read(package.join("PACKAGE.json")).unwrap()).unwrap();
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    assert_eq!(
        package_report["target"],
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
    );
    assert_eq!(
        package_report["artifact_sha256"],
        digest(&fs::read(package.join("app.gub")).unwrap())
    );
    assert_eq!(
        package_report["runtime_sha256"],
        digest(&fs::read(package.join(RUNTIME)).unwrap())
    );
    assert_eq!(
        package_report["resources"][0]["path"],
        "assets/greeting.txt"
    );
    assert_eq!(
        package_report["resources"][0]["sha256"],
        digest(&fs::read(package.join("assets/greeting.txt")).unwrap())
    );
    let verified = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", package.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );

    fs::remove_dir_all(&project).unwrap();
    let launched = Command::new(package.join(LAUNCHER))
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        launched.status.success(),
        "{}",
        String::from_utf8_lossy(&launched.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&launched.stdout),
        "Hello from the package!\n\n"
    );
    fs::write(package.join("assets/unused.txt"), "corrupted\n").unwrap();
    let fast_launch = Command::new(package.join(LAUNCHER))
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        fast_launch.status.success(),
        "{}",
        String::from_utf8_lossy(&fast_launch.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&fast_launch.stdout),
        "Hello from the package!\n\n"
    );
    let rejected = Command::new(package.join(LAUNCHER))
        .env("GUION_VERIFY_PACKAGE", "1")
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("resource integrity check failed"));
    assert!(String::from_utf8_lossy(&rejected.stdout).is_empty());
    let _ = fs::remove_dir_all(base);
}

#[test]
fn packaged_cli_can_read_inputs_from_its_invocation_directory() {
    let base =
        std::env::temp_dir().join(format!("guion-package-input-root-{}", std::process::id()));
    let project = base.join("project");
    let package = base.join("bundle");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"input-root\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    let values = args()\n    print(unwrap(read_text(values[0])))\n    unwrap(write_text(values[1], \"saved output\\n\"))\n    return 0\n",
    )
    .unwrap();
    fs::write(base.join("input.txt"), "caller data\n").unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}{}",
        String::from_utf8_lossy(&packaged.stdout),
        String::from_utf8_lossy(&packaged.stderr)
    );

    let launched = Command::new(package.join(LAUNCHER))
        .current_dir(&base)
        .args(["input.txt", "output.txt"])
        .output()
        .unwrap();
    assert!(
        launched.status.success(),
        "{}{}",
        String::from_utf8_lossy(&launched.stdout),
        String::from_utf8_lossy(&launched.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&launched.stdout), "caller data\n\n");
    assert_eq!(
        fs::read_to_string(base.join("output.txt")).unwrap(),
        "saved output\n"
    );
    let _ = fs::remove_dir_all(base);
}

#[test]
fn package_rejects_python_calls_instead_of_emitting_a_broken_bundle() {
    let base = std::env::temp_dir().join(format!("guion-package-python-{}", std::process::id()));
    let project = base.join("project");
    let output = base.join("bundle");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"python-app\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(
        project.join("main.gu"),
        "extern python \"math:sqrt\" fn square_root(value: Float64) -> Float64\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!packaged.status.success());
    assert!(
        String::from_utf8_lossy(&packaged.stderr).contains("no managed [python] project to bundle")
    );
    assert!(!output.exists());
    let _ = fs::remove_dir_all(base);
}

#[test]
fn package_rejects_resources_that_collide_with_runtime_files() {
    let base = std::env::temp_dir().join(format!("guion-package-collision-{}", std::process::id()));
    let project = base.join("project");
    let output = base.join("bundle");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"collision-app\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[package]\nresources = [\"app.gub\"]\n",
    )
    .unwrap();
    fs::write(project.join("main.gu"), "fn main() -> Int:\n    return 0\n").unwrap();
    fs::write(
        project.join("app.gub"),
        "this must not overwrite the compiled artifact",
    )
    .unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!packaged.status.success());
    assert!(String::from_utf8_lossy(&packaged.stderr).contains("reserved by the package runtime"));
    assert!(!output.exists());
    let _ = fs::remove_dir_all(base);
}

#[cfg(feature = "python-interop")]
fn copy_project_without_managed_environment(
    source: &std::path::Path,
    destination: &std::path::Path,
) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".guion" || entry.file_name() == ".veritas" {
            continue;
        }
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_project_without_managed_environment(&source_path, &destination_path);
        } else if kind.is_file() {
            fs::copy(source_path, destination_path).unwrap();
        } else {
            panic!(
                "unsupported project fixture entry: {}",
                source_path.display()
            );
        }
    }
}

#[cfg(feature = "python-interop")]
#[test]
fn package_bundles_python_runtime_and_dependencies_for_offline_relocated_run() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let source_project = root.join("../../evaluation/development/feed_inbox");
    let base = std::env::temp_dir().join(format!(
        "guion package 起点 python run-{}",
        std::process::id()
    ));
    let package = base.join("initial");
    let project = base.join("feed-inbox-source");
    let relocated = base.join("moved").join("feed-inbox");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let uv = std::env::var("GUION_UV")
        .expect("set GUION_UV to the pinned uv executable for this package test");
    copy_project_without_managed_environment(&source_project, &project);
    let synced = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--update"])
        .arg(&project)
        .env("GUION_UV", &uv)
        .output()
        .unwrap();
    assert!(
        synced.status.success(),
        "{}{}",
        String::from_utf8_lossy(&synced.stdout),
        String::from_utf8_lossy(&synced.stderr)
    );

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["package", project.to_str().unwrap(), "--output", "initial"])
        .current_dir(&base)
        .env("GUION_UV", &uv)
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}",
        String::from_utf8_lossy(&packaged.stderr)
    );
    assert!(package.join("python").is_dir());
    assert!(package.join("toolchains/uv").is_file());
    assert!(package.join(".uv-cache").is_dir());
    assert!(package.join(".guion/python-bridge/uv.lock").is_file());
    assert!(package.join("examples/sample-feed.xml").is_file());
    assert!(package.join("feed_inbox.py").is_file());
    assert!(!package.join("main.gu").exists());
    let package_metadata: guion_json::Value =
        guion_json::from_slice(&fs::read(package.join("PACKAGE.json")).unwrap()).unwrap();
    assert_eq!(package_metadata["schema_version"], 2);
    assert!(package_metadata["python_runtime"]["python_runtime_sha256"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));
    assert!(
        package_metadata["python_runtime"]["python_runtime_size_bytes"]
            .as_u64()
            .is_some_and(|size| size > 0)
    );
    assert!(package_metadata["python_runtime"]["python_cache_sha256"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));
    assert!(
        package_metadata["python_runtime"]["python_cache_size_bytes"]
            .as_u64()
            .is_some_and(|size| size > 0)
    );
    for entry in fs::read_dir(package.join("python")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_symlink() {
            assert!(
                !fs::read_link(entry.path()).unwrap().is_absolute(),
                "Python runtime link must be relocatable: {}",
                entry.path().display()
            );
        }
    }

    fs::create_dir_all(relocated.parent().unwrap()).unwrap();
    fs::rename(&package, &relocated).unwrap();
    let launched = Command::new(relocated.join(LAUNCHER))
        .args(["import-feed", "examples/sample-feed.xml"])
        .current_dir(&base)
        .env_remove("UV_PYTHON_INSTALL_DIR")
        .env_remove("UV_CACHE_DIR")
        .env_remove("UV_OFFLINE")
        .output()
        .unwrap();
    assert!(
        launched.status.success(),
        "{}",
        String::from_utf8_lossy(&launched.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&launched.stdout),
        "New items:\n2\nTotal items:\n2\n"
    );
    assert_eq!(
        fs::read_to_string(base.join("inbox.json"))
            .unwrap()
            .matches("https://example.test/")
            .count(),
        2
    );
    assert!(!relocated.join("inbox.json").exists());
    let repeated = Command::new(relocated.join(LAUNCHER))
        .arg("summary")
        .current_dir(&base)
        .env_remove("GUION_UV")
        .env_remove("UV_PYTHON_INSTALL_DIR")
        .env_remove("UV_CACHE_DIR")
        .env_remove("UV_OFFLINE")
        .output()
        .unwrap();
    assert!(
        repeated.status.success(),
        "{}",
        String::from_utf8_lossy(&repeated.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&repeated.stdout),
        "Items:\n2\nUnread:\n2\nRead:\n0\n"
    );
    let _ = fs::remove_dir_all(base);
}

#[cfg(feature = "python-interop")]
#[test]
fn package_runs_compiled_python_wheels_after_relocation_without_python_setup() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let source_project = root.join("../../evaluation/development/python_interop");
    let base =
        std::env::temp_dir().join(format!("guion native package 起点-{}", std::process::id()));
    let package = base.join("first package/python interop");
    let project = base.join("python-interop-source");
    let relocated = base.join("relocated apps/python interop");
    let _ = fs::remove_dir_all(&base);
    let uv = std::env::var("GUION_UV")
        .expect("set GUION_UV to the pinned uv executable for this package test");
    fs::create_dir_all(&base).unwrap();
    copy_project_without_managed_environment(&source_project, &project);
    let synced = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["sync", "--update"])
        .arg(&project)
        .env("GUION_UV", &uv)
        .output()
        .unwrap();
    assert!(
        synced.status.success(),
        "{}{}",
        String::from_utf8_lossy(&synced.stdout),
        String::from_utf8_lossy(&synced.stderr)
    );

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .env("GUION_UV", &uv)
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}",
        String::from_utf8_lossy(&packaged.stderr)
    );
    assert!(!package.join("main.gu").exists());
    assert!(package.join("toolchains/uv").is_file());
    assert!(package.join(".guion/python-bridge/uv.lock").is_file());
    let artifact = guion_model::Artifact::from_bytes(&fs::read(package.join("app.gub")).unwrap())
        .expect("packaged artifact should be valid");
    assert_eq!(
        artifact.format_version,
        guion_model::Artifact::CURRENT_VERSION,
        "native-wheel packaging must use the current artifact format"
    );
    let metadata: guion_json::Value =
        guion_json::from_slice(&fs::read(package.join("PACKAGE.json")).unwrap()).unwrap();
    assert_eq!(metadata["python_runtime"]["version"], "3.14.8");
    assert_eq!(metadata["python_runtime"]["uv_version"], "0.13.4");
    println!(
        "validated artifact format {}; managed CPython {}; uv {}; embedded runtime {} bytes; offline Python cache {} bytes",
        artifact.format_version,
        metadata["python_runtime"]["version"].as_str().unwrap(),
        metadata["python_runtime"]["uv_version"].as_str().unwrap(),
        metadata["python_runtime"]["python_runtime_size_bytes"].as_u64().unwrap(),
        metadata["python_runtime"]["python_cache_size_bytes"].as_u64().unwrap(),
    );
    assert!(metadata["python_runtime"]["python_runtime_size_bytes"]
        .as_u64()
        .is_some_and(|size| size > 0));
    let dependency_report: guion_json::Value =
        guion_json::from_slice(&fs::read(package.join("PYTHON-DEPENDENCIES.json")).unwrap())
            .unwrap();
    let packages = dependency_report["packages"].as_array().unwrap();
    assert!(packages.iter().any(|record| {
        record["name"] == "pip"
            && record["environment"] == "managed-interpreter"
            && record["license_status"] == "complete"
            && !record["license_files"].as_array().unwrap().is_empty()
    }));
    for required in ["numpy", "orjson", "requests"] {
        let record = packages
            .iter()
            .find(|record| record["name"] == required)
            .unwrap_or_else(|| panic!("dependency report is missing {required}"));
        assert_eq!(record["license_status"], "complete");
        assert!(!record["license_files"].as_array().unwrap().is_empty());
    }
    let runtime_components = dependency_report["runtime_components"].as_array().unwrap();
    for required in ["CPython", "uv", "Tcl/Tk"] {
        let component = runtime_components
            .iter()
            .find(|record| record["name"] == required)
            .unwrap_or_else(|| panic!("dependency report is missing runtime component {required}"));
        assert!(!component["license_files"].as_array().unwrap().is_empty());
    }
    let native_report: guion_json::Value =
        guion_json::from_slice(&fs::read(package.join("NATIVE-DEPENDENCIES.json")).unwrap())
            .unwrap();
    let cached_native_images = native_report["cached_images"]
        .as_array()
        .expect("native report should enumerate images in offline wheel-cache trees");
    let cached_numpy = cached_native_images
        .iter()
        .find(|image| {
            image["path"]
                .as_str()
                .is_some_and(|path| path.contains(".uv-cache/archive-v") && path.contains("numpy"))
        })
        .expect("offline wheel cache should record NumPy native images");
    assert_eq!(cached_numpy["owner"]["kind"], "python_distribution");
    assert_eq!(cached_numpy["owner"]["name"], "numpy");
    assert!(cached_numpy["owner"]["record"]
        .as_str()
        .is_some_and(|path| package.join(path).is_file()));
    assert!(cached_numpy["sha256"].as_str().is_some());
    assert!(!native_report["images"].as_array().unwrap().is_empty());
    assert!(native_report["unresolved"].as_array().unwrap().is_empty());
    assert!(native_report["unattributed_images"]
        .as_array()
        .unwrap()
        .is_empty());
    let native_python_images = native_report["images"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|image| image["path"].as_str().unwrap().contains("site-packages"))
        .collect::<Vec<_>>();
    assert!(!native_python_images.is_empty());
    for image in native_python_images {
        assert_eq!(image["owner"]["kind"], "python_distribution");
        assert!(!image["owner"]["name"]
            .as_str()
            .unwrap_or_default()
            .is_empty());
        assert!(!image["owner"]["license_files"]
            .as_array()
            .unwrap()
            .is_empty());
        let owner = &image["owner"];
        let distribution = packages
            .iter()
            .find(|package| {
                package["name"] == owner["name"]
                    && package["version"] == owner["version"]
                    && package["environment"] == owner["environment"]
            })
            .expect("native owner must exist in Python dependency inventory");
        assert_eq!(owner["license_files"], distribution["license_files"]);
    }
    let bundled_libraries = native_report["bundled_libraries"].as_array().unwrap();
    assert!(bundled_libraries.iter().any(|path| path
        .as_str()
        .unwrap()
        .to_ascii_lowercase()
        .contains("libtcl")));
    assert!(bundled_libraries.iter().any(|path| {
        let path = path.as_str().unwrap().to_ascii_lowercase();
        path.contains("libtk") || path.contains("libtcl9tk")
    }));
    let native_image = native_report["images"]
        .as_array()
        .unwrap()
        .iter()
        .find(|image| image["path"].as_str().unwrap().contains("orjson"))
        .unwrap()["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let license_relative = packages
        .iter()
        .find(|record| record["name"] == "orjson")
        .unwrap()["license_files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(package.join(&license_relative).is_file());

    fs::create_dir_all(relocated.parent().unwrap()).unwrap();
    fs::rename(&package, &relocated).unwrap();
    for _ in 0..2 {
        let launched = Command::new(relocated.join(LAUNCHER))
            .current_dir(&base)
            .env_remove("GUION_UV")
            .env_remove("GUION_PYTHON")
            .env_remove("UV_PYTHON_INSTALL_DIR")
            .env_remove("UV_CACHE_DIR")
            .env_remove("UV_OFFLINE")
            .output()
            .unwrap();
        assert!(
            launched.status.success(),
            "{}",
            String::from_utf8_lossy(&launched.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&launched.stdout),
            "15\n9007199254741000\n3\npython-requests/2.32.5\n"
        );
    }
    let original_license = fs::read(relocated.join(&license_relative)).unwrap();
    fs::write(relocated.join(&license_relative), "tampered license\n").unwrap();
    let rejected_license = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", relocated.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!rejected_license.status.success());
    assert!(String::from_utf8_lossy(&rejected_license.stderr)
        .contains("Python dependency license integrity check failed"));
    fs::write(relocated.join(&license_relative), original_license).unwrap();
    let original_native = fs::read(relocated.join(&native_image)).unwrap();
    fs::write(relocated.join(&native_image), b"tampered native image\n").unwrap();
    let rejected_native = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", relocated.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!rejected_native.status.success());
    assert!(String::from_utf8_lossy(&rejected_native.stderr)
        .contains("native image integrity check failed"));
    fs::write(relocated.join(&native_image), original_native).unwrap();
    let native_report_path = relocated.join("NATIVE-DEPENDENCIES.json");
    let package_metadata_path = relocated.join("PACKAGE.json");
    let original_native_report = fs::read(&native_report_path).unwrap();
    let original_package_metadata = fs::read(&package_metadata_path).unwrap();
    let mut modified_report: guion_json::Value =
        guion_json::from_slice(&original_native_report).unwrap();
    let owner_image = modified_report["images"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|image| image["path"].as_str().unwrap().contains("site-packages"))
        .unwrap();
    owner_image["owner"]["name"] = guion_json::Value::String("forged-owner".into());
    let modified_report_bytes = guion_json::to_vec_pretty(&modified_report).unwrap();
    fs::write(&native_report_path, &modified_report_bytes).unwrap();
    let mut modified_metadata: guion_json::Value =
        guion_json::from_slice(&original_package_metadata).unwrap();
    modified_metadata["native_dependency_report_sha256"] =
        guion_json::Value::String(format!("{:x}", Sha256::digest(&modified_report_bytes)));
    fs::write(
        &package_metadata_path,
        guion_json::to_vec_pretty(&modified_metadata).unwrap(),
    )
    .unwrap();
    let rejected_owner = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", relocated.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!rejected_owner.status.success());
    assert!(String::from_utf8_lossy(&rejected_owner.stderr).contains("owner forged-owner"));
    fs::write(&native_report_path, original_native_report).unwrap();
    fs::write(&package_metadata_path, original_package_metadata).unwrap();
    let python_gitignore = relocated.join("python/.gitignore");
    let original_python_gitignore = fs::read(&python_gitignore).ok();
    fs::write(&python_gitignore, "tampered runtime tree\n").unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", relocated.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("Python runtime integrity check failed")
    );
    if let Some(contents) = original_python_gitignore {
        fs::write(&python_gitignore, contents).unwrap();
    } else {
        fs::remove_file(&python_gitignore).unwrap();
    }
    fs::write(
        relocated.join(".uv-cache/tampered-cache-entry"),
        "tampered cache\n",
    )
    .unwrap();
    let rejected_cache = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["verify-package", relocated.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!rejected_cache.status.success());
    assert!(String::from_utf8_lossy(&rejected_cache.stderr)
        .contains("offline Python cache integrity check failed"));
    let _ = fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn package_launcher_uses_and_cleans_a_temporary_uv_cache_when_bundle_is_read_only() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;

    let base = std::env::temp_dir().join(format!(
        "guion readonly package cache-{}",
        std::process::id()
    ));
    let project = base.join("project");
    let package = base.join("package");
    let tmp = base.join("tmp");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&tmp).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"readonly-package\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n",
    )
    .unwrap();
    fs::write(project.join("main.gu"), "fn main() -> Int:\n    return 0\n").unwrap();

    let packaged = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "package",
            project.to_str().unwrap(),
            "--output",
            package.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "{}{}",
        String::from_utf8_lossy(&packaged.stdout),
        String::from_utf8_lossy(&packaged.stderr)
    );

    let toolchains = package.join("toolchains");
    fs::create_dir_all(&toolchains).unwrap();
    let fake_uv = toolchains.join("uv");
    fs::write(&fake_uv, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_uv, fs::Permissions::from_mode(0o555)).unwrap();
    fs::create_dir_all(package.join(".uv-cache")).unwrap();
    fs::write(
        package.join("guion"),
        "#!/bin/sh\nset -eu\nprintf '%s\\n' \"${UV_CACHE_DIR:?}\"\ntouch \"$UV_CACHE_DIR/write-probe\"\n",
    )
    .unwrap();
    fs::set_permissions(package.join("guion"), fs::Permissions::from_mode(0o555)).unwrap();
    fs::set_permissions(package.join(".uv-cache"), fs::Permissions::from_mode(0o555)).unwrap();
    fs::set_permissions(&package, fs::Permissions::from_mode(0o555)).unwrap();

    let mut launcher = Command::new(package.join(LAUNCHER));
    launcher.env("TMPDIR", &tmp);
    if unsafe { libc::geteuid() } == 0 {
        // Root can still write through mode 0555, so execute the read-only
        // bundle check as an unprivileged UID in root-run containers.
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o1777)).unwrap();
        launcher.uid(65534).gid(65534);
    }
    let launched = launcher.output().unwrap();

    fs::set_permissions(&package, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(package.join(".uv-cache"), fs::Permissions::from_mode(0o755)).unwrap();

    assert!(
        launched.status.success(),
        "{}",
        String::from_utf8_lossy(&launched.stderr)
    );
    let cache = std::path::PathBuf::from(
        String::from_utf8(launched.stdout)
            .unwrap()
            .trim()
            .to_owned(),
    );
    assert!(
        cache.starts_with(&tmp),
        "cache was not outside the package: {cache:?}"
    );
    assert!(!cache.starts_with(&package));
    assert!(
        !cache.exists(),
        "temporary cache was not cleaned up: {cache:?}"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn project_network_manifest_grants_only_the_listed_host() {
    let listener = common::listen().unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfeed")
            .unwrap();
    });
    let dir = std::env::temp_dir().join(format!("guion-network-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"network-test\"\nversion = \"0.1.0\"\n\n[network]\nhosts = [\"127.0.0.1\"]\ntimeout_ms = 2000\nmax_response_bytes = 64\nmax_redirects = 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.gu"),
        format!(
            "fn main() -> Int:\n    let response = http_get(\"http://{address}/\")\n    if is_ok(response):\n        print(unwrap(response))\n        return 0\n    else:\n        let failure = error(response)\n        print(http_error_code(failure))\n        return 1\n"
        ),
    )
    .unwrap();
    let output = common::output(
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["run", dir.join("main.gu").to_str().unwrap()]),
    )
    .unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "feed\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_accepts_an_explicit_one_invocation_http_host_grant() {
    let listener = common::listen().unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(body_start) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let header_end = body_start + 4;
                let headers = String::from_utf8_lossy(&request[..body_start]).to_ascii_lowercase();
                let content_length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= header_end + content_length {
                    break;
                }
            }
        }
        let mut response = b"HTTP/1.1 201 Created\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
        response.extend_from_slice(&[0, 0xff, 0x80, b'v']);
        stream.write_all(&response).unwrap();
        request
    });
    let dir = std::env::temp_dir().join(format!("guion-cli-http-grant-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(
        &file,
        format!(
            "import \"std:types\"\n\nfn main() -> Int:\n    let response = http_request_bytes(\"POST\", \"http://{address}/feed\", {{\"content-type\": \"application/octet-stream\"}}, bytes_from_ints([0, 255, 128]), 1000)\n    if is_ok(response):\n        let value = unwrap(response)\n        if value.status == 201 and value.body == bytes_from_ints([0, 255, 128, 118]):\n            return 0\n    return 1\n"
        ),
    )
    .unwrap();
    let output = common::output(Command::new(env!("CARGO_BIN_EXE_guion")).args([
        "run",
        "--allow-http-host",
        "127.0.0.1",
        file.to_str().unwrap(),
    ]))
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = server.join().unwrap();
    assert!(request.windows(3).any(|window| window == [0, 0xff, 0x80]));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn inspect_json_explains_exact_http_grants_for_runtime_urls() {
    let dir = std::env::temp_dir().join(format!("guion-inspect-network-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(
        &file,
        "fn main() -> Int:\n    let result = http_get(\"http://example.invalid/feed\")\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["network_grant"]["required_for_entry"], true);
    assert_eq!(report["network_grant"]["manifest_key"], "[network].hosts");
    assert_eq!(
        report["network_grant"]["run_option"],
        "guion run --allow-http-host HOST"
    );
    assert_eq!(
        report["network_grant"]["runtime_supplied_urls_require_an_explicit_hostname_grant"],
        true
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn clock_grant_is_reported_and_can_be_enabled_by_manifest_or_run_option() {
    let dir = std::env::temp_dir().join(format!("guion-cli-clock-grant-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(
        &file,
        "import \"std:time\"\n\nfn main() -> Int:\n    let current = today_local()\n    if current.year > 1970:\n        return 0\n    else:\n        return 1\n",
    )
    .unwrap();

    let denied = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("R_CLOCK_DENIED"));

    let granted = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--allow-clock", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        granted.status.success(),
        "{}",
        String::from_utf8_lossy(&granted.stderr)
    );

    let inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(inspect.status.success());
    let report: guion_json::Value = guion_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(report["clock_grant"]["required_for_entry"], true);
    assert_eq!(report["clock_grant"]["manifest_key"], "[clock].enabled");
    assert_eq!(
        report["clock_grant"]["run_option"],
        "guion run --allow-clock"
    );

    fs::write(dir.join("guion.toml"), "[clock]\nenabled = true\n").unwrap();
    let manifest_granted = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        manifest_granted.status.success(),
        "{}",
        String::from_utf8_lossy(&manifest_granted.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_executes_a_source_file_and_surfaces_source_errors() {
    let dir = std::env::temp_dir().join(format!("guion-cli-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(&file, "fn main() -> Int:\n    print(6 * 7)\n    return 0\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");

    fs::write(&file, "fn main() -> Int:\n    return missing\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_NAME_UNKNOWN"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn source_run_cache_hits_repeated_graph_and_invalidates_direct_and_transitive_edits() {
    let (project, _cleanup) = source_cache_project("graph");
    fs::write(
        project.join("main.gu"),
        "import \"helper.gu\"\n\nfn main() -> Int:\n    print(message())\n    return 0\n",
    )
    .unwrap();
    fs::write(
        project.join("helper.gu"),
        "import \"leaf.gu\"\n\npub fn message() -> Text:\n    return leaf_message()\n",
    )
    .unwrap();
    fs::write(
        project.join("leaf.gu"),
        "pub fn leaf_message() -> Text:\n    return \"before\"\n",
    )
    .unwrap();

    let first = run_source_cache(&project, &[]);
    assert!(
        first.status.success(),
        "stdout: {}; stderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr),
    );
    let first: guion_json::Value = guion_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["source_cache"], "miss");
    assert_eq!(first["program_stdout"], "before\n");

    let repeated = run_source_cache(&project, &[]);
    assert!(
        repeated.status.success(),
        "{}",
        String::from_utf8_lossy(&repeated.stderr)
    );
    let repeated: guion_json::Value = guion_json::from_slice(&repeated.stdout).unwrap();
    assert_eq!(repeated["source_cache"], "hit");
    assert_eq!(repeated["program_stdout"], "before\n");

    fs::write(
        project.join("helper.gu"),
        "import \"leaf.gu\"\n\npub fn message() -> Text:\n    return \"direct edit\"\n",
    )
    .unwrap();
    let direct = run_source_cache(&project, &[]);
    assert!(
        direct.status.success(),
        "{}",
        String::from_utf8_lossy(&direct.stderr)
    );
    let direct: guion_json::Value = guion_json::from_slice(&direct.stdout).unwrap();
    assert_eq!(direct["source_cache"], "miss");
    assert_eq!(direct["program_stdout"], "direct edit\n");

    fs::write(
        project.join("helper.gu"),
        "import \"leaf.gu\"\n\npub fn message() -> Text:\n    return leaf_message()\n",
    )
    .unwrap();
    fs::write(
        project.join("leaf.gu"),
        "pub fn leaf_message() -> Text:\n    return \"transitive edit\"\n",
    )
    .unwrap();
    let transitive = run_source_cache(&project, &[]);
    assert!(
        transitive.status.success(),
        "{}",
        String::from_utf8_lossy(&transitive.stderr)
    );
    let transitive: guion_json::Value = guion_json::from_slice(&transitive.stdout).unwrap();
    assert_eq!(transitive["source_cache"], "miss");
    assert_eq!(transitive["program_stdout"], "transitive edit\n");
}

#[test]
fn source_run_cache_invalidates_manifest_lock_and_standard_library_changes() {
    let (project, _cleanup) = source_cache_project("inputs");
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    print(1)\n    return 0\n",
    )
    .unwrap();
    let first = run_source_cache(&project, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first: guion_json::Value = guion_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["source_cache"], "miss");

    let granted_clock = run_source_cache(&project, &["--allow-clock"]);
    assert!(
        granted_clock.status.success(),
        "stdout: {}; stderr: {}",
        String::from_utf8_lossy(&granted_clock.stdout),
        String::from_utf8_lossy(&granted_clock.stderr),
    );
    let granted_clock: guion_json::Value = guion_json::from_slice(&granted_clock.stdout).unwrap();
    assert_eq!(granted_clock["source_cache"], "miss");

    let mut manifest = fs::read_to_string(project.join("guion.toml")).unwrap();
    manifest = manifest.replace("0.1.0", "0.1.1");
    fs::write(project.join("guion.toml"), manifest).unwrap();
    let changed_manifest = run_source_cache(&project, &[]);
    assert!(
        changed_manifest.status.success(),
        "{}",
        String::from_utf8_lossy(&changed_manifest.stderr)
    );
    let changed_manifest: guion_json::Value =
        guion_json::from_slice(&changed_manifest.stdout).unwrap();
    assert_eq!(changed_manifest["source_cache"], "miss");

    fs::write(
        project.join("guion.lock"),
        "format_version = 1\nmanifest_sha256 = \"changed\"\n",
    )
    .unwrap();
    let changed_lock = run_source_cache(&project, &[]);
    assert!(
        changed_lock.status.success(),
        "stdout: {}; stderr: {}",
        String::from_utf8_lossy(&changed_lock.stdout),
        String::from_utf8_lossy(&changed_lock.stderr),
    );
    let changed_lock: guion_json::Value = guion_json::from_slice(&changed_lock.stdout).unwrap();
    assert_eq!(changed_lock["source_cache"], "miss");

    let (stdlib_project, _stdlib_cleanup) = source_cache_project("stdlib");
    let standard = stdlib_project.join("standard");
    fs::create_dir_all(&standard).unwrap();
    fs::write(
        standard.join("greeting.gu"),
        "pub fn greeting() -> Text:\n    return \"one\"\n",
    )
    .unwrap();
    fs::write(
        stdlib_project.join("main.gu"),
        "import \"std:greeting\"\n\nfn main() -> Int:\n    print(greeting())\n    return 0\n",
    )
    .unwrap();
    let stdlib_first = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", stdlib_project.to_str().unwrap()])
        .env("GUION_STDLIB_ROOT", &standard)
        .output()
        .unwrap();
    assert!(
        stdlib_first.status.success(),
        "{}",
        String::from_utf8_lossy(&stdlib_first.stderr)
    );
    let stdlib_first: guion_json::Value = guion_json::from_slice(&stdlib_first.stdout).unwrap();
    assert_eq!(stdlib_first["source_cache"], "miss");
    let stdlib_repeat = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", stdlib_project.to_str().unwrap()])
        .env("GUION_STDLIB_ROOT", &standard)
        .output()
        .unwrap();
    assert!(
        stdlib_repeat.status.success(),
        "{}",
        String::from_utf8_lossy(&stdlib_repeat.stderr)
    );
    let stdlib_repeat: guion_json::Value = guion_json::from_slice(&stdlib_repeat.stdout).unwrap();
    assert_eq!(stdlib_repeat["source_cache"], "hit");
    fs::write(
        standard.join("greeting.gu"),
        "pub fn greeting() -> Text:\n    return \"two\"\n",
    )
    .unwrap();
    let changed_stdlib = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", stdlib_project.to_str().unwrap()])
        .env("GUION_STDLIB_ROOT", &standard)
        .output()
        .unwrap();
    assert!(
        changed_stdlib.status.success(),
        "{}",
        String::from_utf8_lossy(&changed_stdlib.stderr)
    );
    let changed_stdlib: guion_json::Value = guion_json::from_slice(&changed_stdlib.stdout).unwrap();
    assert_eq!(changed_stdlib["source_cache"], "miss");
    assert_eq!(changed_stdlib["program_stdout"], "two\n");

    // A standard-library module the program never imports is not hashed on every run: an edit
    // that keeps its size is still a hit, while adding a module (a new listing) misses.
    let stdlib_run = || {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["run", "--json", stdlib_project.to_str().unwrap()])
            .env("GUION_STDLIB_ROOT", &standard)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        guion_json::from_slice::<guion_json::Value>(&output.stdout).unwrap()
    };
    fs::write(
        standard.join("unused.gu"),
        "pub fn unused() -> Int:\n    return 1\n",
    )
    .unwrap();
    let added = stdlib_run();
    assert_eq!(added["source_cache"], "miss");
    assert_eq!(stdlib_run()["source_cache"], "hit");
    fs::write(
        standard.join("unused.gu"),
        "pub fn unused() -> Int:\n    return 2\n",
    )
    .unwrap();
    let same_size = stdlib_run();
    assert_eq!(same_size["source_cache"], "hit");
    assert_eq!(same_size["program_stdout"], "two\n");
    fs::write(
        standard.join("unused.gu"),
        "pub fn unused() -> Int:\n    return 12\n",
    )
    .unwrap();
    assert_eq!(stdlib_run()["source_cache"], "miss");
}

#[test]
fn source_run_cache_rejects_corrupt_entries_and_project_root_symlink_escape() {
    let (project, _cleanup) = source_cache_project("corrupt");
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    print(42)\n    return 0\n",
    )
    .unwrap();
    let first = run_source_cache(&project, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let cache_file = project.join(".guion/cache/source-run.cache");
    assert!(cache_file.is_file());
    fs::write(&cache_file, b"forged cache bytes").unwrap();
    let rebuilt = run_source_cache(&project, &[]);
    assert!(
        rebuilt.status.success(),
        "{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    let rebuilt: guion_json::Value = guion_json::from_slice(&rebuilt.stdout).unwrap();
    assert_eq!(rebuilt["source_cache"], "miss");
    assert_eq!(rebuilt["program_stdout"], "42\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let (escaped, _escaped_cleanup) = source_cache_project("symlink");
        fs::write(
            escaped.join("main.gu"),
            "fn main() -> Int:\n    print(7)\n    return 0\n",
        )
        .unwrap();
        let outside = escaped.with_extension("outside-cache");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(escaped.join(".guion")).unwrap();
        symlink(&outside, escaped.join(".guion/cache")).unwrap();
        let run = run_source_cache(&escaped, &[]);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let report: guion_json::Value = guion_json::from_slice(&run.stdout).unwrap();
        assert_eq!(report["source_cache"], "disabled");
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }
}

#[test]
fn source_run_cache_no_cache_concurrent_writers_and_clean_are_bounded() {
    let (project, _cleanup) = source_cache_project("controls");
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    print(9)\n    return 0\n",
    )
    .unwrap();
    let first = run_source_cache(&project, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let cache_file = project.join(".guion/cache/source-run.cache");
    let original_cache = fs::read(&cache_file).unwrap();

    let bypass = run_source_cache(&project, &["--no-cache"]);
    assert!(
        bypass.status.success(),
        "{}",
        String::from_utf8_lossy(&bypass.stderr)
    );
    let bypass: guion_json::Value = guion_json::from_slice(&bypass.stdout).unwrap();
    assert_eq!(bypass["source_cache"], "bypassed");
    assert_eq!(fs::read(&cache_file).unwrap(), original_cache);

    let left = project.clone();
    let right = project.clone();
    let a = thread::spawn(move || run_source_cache(&left, &[]));
    let b = thread::spawn(move || run_source_cache(&right, &[]));
    for output in [a.join().unwrap(), b.join().unwrap()] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let after = run_source_cache(&project, &[]);
    assert!(
        after.status.success(),
        "{}",
        String::from_utf8_lossy(&after.stderr)
    );
    let after: guion_json::Value = guion_json::from_slice(&after.stdout).unwrap();
    assert_eq!(after["source_cache"], "hit");
    assert!(fs::metadata(&cache_file).unwrap().len() <= 128 * 1024 * 1024);

    let other_cache = project.join(".guion/cache/other.cache");
    fs::write(&other_cache, b"keep unrelated cache").unwrap();
    let cleaned = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["cache", "clean", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        cleaned.status.success(),
        "{}",
        String::from_utf8_lossy(&cleaned.stderr)
    );
    assert!(!cache_file.exists());
    assert_eq!(fs::read(&other_cache).unwrap(), b"keep unrelated cache");
    assert!(project.join("main.gu").is_file());
}

#[test]
fn run_json_exposes_opt_in_compile_and_runtime_phase_timings() {
    let (project, _cleanup) = source_cache_project("phase-timings");
    fs::write(
        project.join("main.gu"),
        "fn main() -> Int:\n    print(42)\n    return 0\n",
    )
    .unwrap();

    let profiled = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", "--no-cache", project.to_str().unwrap()])
        .env("GUION_PHASE_TIMINGS", "1")
        .output()
        .unwrap();
    assert!(
        profiled.status.success(),
        "stdout: {}; stderr: {}",
        String::from_utf8_lossy(&profiled.stdout),
        String::from_utf8_lossy(&profiled.stderr),
    );
    let profiled: guion_json::Value = guion_json::from_slice(&profiled.stdout).unwrap();
    assert_eq!(profiled["program_stdout"], "42\n");
    assert_eq!(profiled["source_cache"], "bypassed");
    for phase in [
        "artifact_runtime_load_ns",
        "program_execute_ns",
        "cli_to_report_excluding_process_startup_ns",
    ] {
        assert!(
            profiled["phase_timings_ns"][phase].as_u64().is_some(),
            "missing phase {phase}"
        );
    }
    assert!(profiled["phase_timings_ns"]["initial_embedded_seed_validation_ns"].is_null());
    let compiler_pipeline = &profiled["phase_timings_ns"]["compiler_pipeline"];
    assert_eq!(compiler_pipeline["compiler_backend"], "rust");
    assert!(compiler_pipeline["rust_compiler_compile_ns"]
        .as_u64()
        .is_some());
    assert!(compiler_pipeline["compile_program_ns"].as_u64().is_some());
    let modules = compiler_pipeline["modules"]
        .as_array()
        .expect("profiled compilation reports its resolved source modules");
    assert_eq!(modules.len(), 1);
    assert_eq!(modules[0]["source_name"], "main.gu");
    assert!(modules[0]["parse_ns"].as_u64().is_some());

    let ordinary = run_source_cache(&project, &[]);
    assert!(ordinary.status.success());
    let ordinary: guion_json::Value = guion_json::from_slice(&ordinary.stdout).unwrap();
    assert!(ordinary.get("phase_timings_ns").is_none());
}

#[test]
fn inspect_json_reports_transitive_runtime_and_opaque_python_effects() {
    let dir = std::env::temp_dir().join(format!("guion-inspect-effects-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(
        &file,
        "extern python \"math:sqrt\" fn square_root(value: Float64) -> Float64\n\nfn load(path: Text) -> Text:\n    return unwrap(read_text(path))\n\nfn main() -> Int:\n    print(load(\"input.txt\"))\n    let value = square_root(4.0)\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "guion_inspection_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(
        report["functions"]["main"]["effects"],
        guion_json::json!(["filesystem.read", "output.write", "python.opaque"])
    );
    assert_eq!(
        report["functions"]["load"]["effects"],
        guion_json::json!(["filesystem.read"])
    );
    assert_eq!(report["python_calls"][0]["effect"], "opaque_external");
    assert_eq!(
        report["capability_claim"],
        "static_bytecode_reachability_not_sandbox"
    );
    let human = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(human.status.success());
    let human_report = String::from_utf8_lossy(&human.stdout);
    assert!(human_report.contains("capabilities (static reachability; not a sandbox)"));
    assert!(human_report.contains("filesystem.read, output.write, python.opaque"));
    assert!(human_report.contains("Python declarations are opaque external effects"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn agent_failure_path_recipe_reports_four_expected_failures() {
    let base = std::env::temp_dir().join(format!("guion-agent-failures-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let work = base.join("work");
    let grant = base.join("grant");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&grant).unwrap();
    let source = work.join("failure_paths.gu");
    fs::write(
        &source,
        include_str!("../../../docs/agents/examples/failure_paths.gu"),
    )
    .unwrap();

    for mode in [
        "missing-file",
        "denied-http",
        "sqlite-escape",
        "worker-failure",
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_guion"));
        command.arg("run");
        if mode == "sqlite-escape" {
            command.args(["--file-root", grant.to_str().unwrap()]);
        }
        let output = command
            .arg(source.to_str().unwrap())
            .arg(mode)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "mode={mode}; stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        match mode {
            "missing-file" => assert_eq!(stdout.trim(), "R_FILE_NOT_FOUND"),
            "denied-http" => assert_eq!(stdout.trim(), "R_NETWORK_DENIED"),
            "sqlite-escape" => assert_eq!(stdout.trim(), "E_SQLITE_PATH"),
            "worker-failure" => {
                let lines = stdout.lines().collect::<Vec<_>>();
                assert_eq!(
                    lines.len(),
                    5,
                    "worker failure should report index, code, and message"
                );
                assert_eq!(lines[0], "1");
                assert_eq!(lines[1], "R_ASSERTION");
                assert!(!lines[2].is_empty());
                // The failed comparison's two sides end the message.
                assert_eq!(&lines[3..], ["  left: 2", "  right: 2"]);
            }
            _ => unreachable!(),
        }
    }

    assert!(!base.join("outside.sqlite3").exists());
    let _ = fs::remove_dir_all(base);
}

#[test]
fn agent_sqlite_recipe_handles_success_and_read_parse_open_query_failures() {
    let base = std::env::temp_dir().join(format!("guion-agent-sqlite-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let work = base.join("work");
    let grant = base.join("grant");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&grant).unwrap();
    let source = work.join("sqlite_toml.gu");
    let original = include_str!("../../../docs/agents/examples/sqlite_toml.gu");

    let run_case = |source_text: &str, settings: Option<&str>, block_database_open: bool| {
        let _ = fs::remove_file(grant.join("agent-recipes.sqlite3"));
        let _ = fs::remove_dir_all(grant.join("agent-recipes.sqlite3"));
        if let Some(settings) = settings {
            fs::write(work.join("settings.toml"), settings).unwrap();
        } else {
            let _ = fs::remove_file(work.join("settings.toml"));
        }
        if block_database_open {
            fs::create_dir(grant.join("agent-recipes.sqlite3")).unwrap();
        }
        fs::write(&source, source_text).unwrap();
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args([
                "run",
                "--file-root",
                grant.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };

    let success = run_case(original, Some("[app]\nname = \"Guion agents\"\n"), false);
    assert!(
        success.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&success.stdout),
        String::from_utf8_lossy(&success.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&success.stdout), "Guion agents\n");

    let missing = run_case(original, None, false);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("R_FILE_NOT_FOUND"));

    let malformed = run_case(original, Some("[app\nname = \"broken\"\n"), false);
    assert_eq!(malformed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&malformed.stderr).contains("E_TOML_PARSE"));

    let open_failure = run_case(original, Some("[app]\nname = \"Guion agents\"\n"), true);
    assert_eq!(open_failure.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&open_failure.stderr).contains("E_SQLITE_OPEN"));

    let query_failure = original.replace(
        "SELECT name FROM runs ORDER BY rowid DESC LIMIT 1",
        "SELECT missing_column FROM runs ORDER BY rowid DESC LIMIT 1",
    );
    let query = run_case(
        &query_failure,
        Some("[app]\nname = \"Guion agents\"\n"),
        false,
    );
    assert_eq!(query.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&query.stderr).contains("E_SQLITE_QUERY"));

    let _ = fs::remove_dir_all(base);
}

#[test]
fn inspect_json_compares_reachable_effects_with_manifest_grants() {
    let base = std::env::temp_dir().join(format!("guion-inspect-grants-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let source = base.join("main.gu");
    fs::write(
        &source,
        "fn fetch(url: Text) -> Result[Json, HttpError]:\n    let headers: Map[Text, Text] = {}\n    return http_request(\"GET\", url, headers, \"\")\n\nfn unused_clock() -> Int:\n    return unix_time_ms()\n\nfn main() -> Int:\n    let url = args()[0]\n    let response = fetch(url)\n    let marker = write_text(\"inspect-marker.txt\", \"ran\")\n    if is_ok(response):\n        return 0\n    return 1\n",
    )
    .unwrap();
    fs::write(
        base.join("guion.toml"),
        "[project]\nname = \"inspect-grants\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[network]\nhosts = [\"api.example.test\"]\n\n[clock]\nenabled = true\n",
    )
    .unwrap();

    let inspect = || {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["inspect", "--json", source.to_str().unwrap()])
            .output()
            .unwrap()
    };
    let output = inspect();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert!(report["required_effects"]
        .as_array()
        .unwrap()
        .contains(&guion_json::json!("network.http")));
    assert!(report["required_effects"]
        .as_array()
        .unwrap()
        .contains(&guion_json::json!("filesystem.write")));
    assert!(!report["required_effects"]
        .as_array()
        .unwrap()
        .contains(&guion_json::json!("clock.read")));
    assert_eq!(report["manifest_grants"]["provenance"], "guion.toml");
    assert_eq!(
        report["manifest_grants"]["network_hosts"],
        guion_json::json!(["api.example.test"])
    );
    assert_eq!(
        report["grant_assessment"]["network_http"],
        "present_but_target_dynamic"
    );
    assert_eq!(report["grant_assessment"]["clock_read"], "not_required");
    assert_eq!(
        report["grant_assessment"]["caller_cli_grants"],
        "not_supplied_to_inspect"
    );
    assert!(
        !base.join("inspect-marker.txt").exists(),
        "inspection must not run the program"
    );

    fs::write(
        base.join("guion.toml"),
        "[project]\nname = \"inspect-grants\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[network]\nhosts = []\n",
    )
    .unwrap();
    let output = inspect();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["grant_assessment"]["network_http"], "missing");

    fs::remove_file(base.join("guion.toml")).unwrap();
    let output = inspect();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["grant_assessment"]["network_http"],
        "unknown_external_runner"
    );

    let artifact = base.join("main.gub");
    let built = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            source.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let outside = base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let detached_artifact = outside.join("main.gub");
    fs::copy(&artifact, &detached_artifact).unwrap();
    let inspected = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", detached_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(
        report["manifest_grants"]["provenance"],
        "artifact_without_project_manifest"
    );
    assert_eq!(
        report["grant_assessment"]["network_http"],
        "unknown_external_runner"
    );
    let _ = fs::remove_dir_all(base);
}

#[test]
fn project_import_compiles_the_module_graph_and_calls_only_public_functions() {
    let dir = std::env::temp_dir().join(format!("guion-modules-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"module-test\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    let value = Offset(3)\n    print(twice(value.amount + 18))\n    return 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/math.gu"),
        "import \"helpers.gu\"\n\npub record Offset:\n    amount: Int\n\nfn hidden(value: Int) -> Int:\n    return value + 1\n\npub fn twice(value: Int) -> Int:\n    return scale(value)\n\npub fn divide() -> Int:\n    return 1 / 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/helpers.gu"),
        "pub fn scale(value: Int) -> Int:\n    return value * 2\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");

    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    print(hidden(21))\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_NAME_UNKNOWN"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    return scale(21)\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_NAME_UNKNOWN"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/math.gu"),
        "pub fn broken() -> Int:\n    return missing\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("src/math.gu"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_NAME_UNKNOWN"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    return divide()\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/math.gu"),
        "pub fn divide() -> Int:\n    return 1 / 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("src/math.gu"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("R_DIV_ZERO"));

    let artifact = dir.join("modules.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            dir.to_str().unwrap(),
            "-o",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_file(dir.join("src/main.gu")).unwrap();
    fs::remove_file(dir.join("src/math.gu")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("src/math.gu"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"math.gu\"\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/math.gu"),
        "import \"main.gu\"\n\nfn helper() -> Int:\n    return 1\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_MODULE_CYCLE"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"../outside.gu\"\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_IMPORT_PATH"));

    fs::write(
        dir.join("src/main.gu"),
        "import \"large.gu\"\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/large.gu"),
        format!("{}\n", " ".repeat(8 * 1024 * 1024)),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("E_MODULE_SIZE"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn build_defaults_to_the_guion_artifact_extension() {
    let base = std::env::temp_dir().join(format!("guion-default-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let source = base.join("main.gu");
    fs::write(
        &source,
        "fn main() -> Int:\n    print(\"default artifact\")\n    return 0\n",
    )
    .unwrap();

    let built = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let artifact = source.with_extension("gub");
    assert!(
        artifact.is_file(),
        "default output should be {}",
        artifact.display()
    );
    assert!(
        !source.with_extension("vrb").exists(),
        "new builds must not write a Veritas-named artifact"
    );

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "default artifact\n");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn build_json_reports_artifact_identity_and_source_diagnostics() {
    let base = std::env::temp_dir().join(format!("guion-json-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let source = base.join("main.gu");
    let artifact = base.join("built app.gub");
    fs::write(&source, "fn main() -> Int:\n    return 0\n").unwrap();

    let built = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            "--json",
            source.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(built.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&built.stdout).unwrap();
    assert_eq!(report["kind"], "guion_build_report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["source"], source.to_string_lossy().as_ref());
    assert_eq!(report["artifact"], artifact.to_string_lossy().as_ref());
    assert_eq!(
        report["artifact_format"],
        guion_model::Artifact::CURRENT_VERSION
    );
    assert_eq!(
        report["artifact_size_bytes"],
        fs::metadata(&artifact).unwrap().len()
    );
    assert_eq!(
        report["artifact_sha256"],
        format!("{:x}", Sha256::digest(fs::read(&artifact).unwrap()))
    );
    assert!(report["source_sha256"].as_str().is_some());
    assert_eq!(report["compiler_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        report["target"],
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
    );

    fs::write(&source, "fn main() -> Int:\n    return missing_name\n").unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            "--json",
            source.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stderr.is_empty());
    let diagnostic: guion_json::Value = guion_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(diagnostic["kind"], "guion_diagnostic");
    assert_eq!(diagnostic["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert_eq!(diagnostic["diagnostic"]["line"], 2);
    let _ = fs::remove_dir_all(base);
}

#[test]
fn assemble_ir_creates_a_runnable_versioned_artifact() {
    let base = std::env::temp_dir().join(format!("guion-assemble-ir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let ir = base.join("program.gui.json");
    let artifact = base.join("program.gub");
    fs::write(
        &ir,
        r#"{
            "schema": "guion-bytecode-ir/v1",
            "source_name": "generated.gu",
            "entry": "main",
            "functions": [{
                "name": "main",
                "parameters": [],
                "result": "Int",
                "local_count": 0,
                "code": [
                    {"op": "ConstInt", "value": "42"},
                    {"op": "Return"}
                ]
            }]
        }"#,
    )
    .unwrap();

    let assembled = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "assemble-ir",
            ir.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        assembled.status.success(),
        "{}",
        String::from_utf8_lossy(&assembled.stderr)
    );
    assert_eq!(
        fs::read(&artifact).unwrap().get(..4),
        Some(b"VRTA".as_slice())
    );

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(42));
    assert!(run.stderr.is_empty());
    let _ = fs::remove_dir_all(base);
}

#[test]
fn assemble_ir_rejects_unknown_opcodes_without_creating_an_artifact() {
    let base =
        std::env::temp_dir().join(format!("guion-assemble-ir-invalid-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let ir = base.join("bad.gui.json");
    let artifact = base.join("bad.gub");
    fs::write(
        &ir,
        r#"{"schema":"guion-bytecode-ir/v1","entry":"main","functions":[{"name":"main","parameters":[],"result":"Int","local_count":0,"code":[{"op":"MagicSpeedup"}]}]}"#,
    )
    .unwrap();
    let assembled = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "assemble-ir",
            ir.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(assembled.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&assembled.stderr).contains("unsupported IR opcode `MagicSpeedup`")
    );
    assert!(!artifact.exists());
    let _ = fs::remove_dir_all(base);
}

#[test]
fn assemble_ir_resolves_symbolic_control_flow_labels() {
    let base = std::env::temp_dir().join(format!("guion-ir-labels-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let ir = base.join("loop.gui.json");
    let artifact = base.join("loop.gub");
    fs::write(
        &ir,
        r#"{"schema":"guion-bytecode-ir/v1","entry":"main","functions":[{"name":"main","parameters":[],"result":"Int","local_count":1,"code":[{"op":"ConstInt","value":"0"},{"op":"Store","local":0},{"op":"Label","id":10},{"op":"Load","local":0},{"op":"ConstInt","value":"3"},{"op":"Less"},{"op":"JumpIfFalse","label_id":20},{"op":"Load","local":0},{"op":"ConstInt","value":"1"},{"op":"Add"},{"op":"Store","local":0},{"op":"Jump","label_id":10},{"op":"Label","id":20},{"op":"Load","local":0},{"op":"Return"}]}]}"#,
    )
    .unwrap();
    let assembled = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "assemble-ir",
            ir.to_str().unwrap(),
            "--output",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        assembled.status.success(),
        "{}",
        String::from_utf8_lossy(&assembled.stderr)
    );
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(3));
    let _ = fs::remove_dir_all(base);
}

#[test]
fn mutable_json_array_append_fits_a_bounded_allocation_budget() {
    let dir = std::env::temp_dir().join(format!("guion-json-append-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"json-append-budget\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nallocation_limit_bytes = 64000000\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.gu"),
        "fn main() -> Int:\n    var values = json_array()\n    var cursor = 0\n    while cursor < 2500:\n        set values = json_push(values, json_int(cursor))\n        set cursor = cursor + 1\n    print(json_len(values))\n    return 0\n",
    )
    .unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "2500\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn build_creates_a_portable_artifact_that_runs_without_source() {
    let dir = std::env::temp_dir().join(format!("guion-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    let artifact = dir.join("bundle.gub");
    fs::write(
        &source,
        "fn main() -> Int:\n    print(999999999999999999999999999999 + 1)\n    return 0\n",
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            source.to_str().unwrap(),
            "-o",
            artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    fs::remove_file(&source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1000000000000000000000000000000\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_preserves_output_produced_before_a_runtime_error() {
    let dir = std::env::temp_dir().join(format!("guion-partial-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(&file, "fn divide(a: Int, b: Int) -> Int:\n    return a / b\n\nfn main() -> Int:\n    print(\"started\")\n    return divide(1, 0)\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "started\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("R_DIV_ZERO"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_and_inspect_say_plainly_when_a_program_writes_files() {
    let dir = std::env::temp_dir().join(format!("guion-writes-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let writer = dir.join("writer.gu");
    let reader = dir.join("reader.gu");
    fs::write(&writer, "fn save() -> Unit:\n    let r = write_text(\"out.txt\", \"hi\")\n\nfn main() -> Int:\n    save()\n    return 0\n").unwrap();
    fs::write(
        &reader,
        "fn main() -> Int:\n    let t = read_text(\"out.txt\")\n    return 0\n",
    )
    .unwrap();
    let guion = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    for command in ["check", "inspect"] {
        assert!(guion(&[command, writer.to_str().unwrap()]).contains(
            "writes files: `guion run` lets this program create, change and remove files under"
        ));
        assert!(!guion(&[command, reader.to_str().unwrap()]).contains("writes files"));
    }
    let report: guion_json::Value =
        guion_json::from_str(&guion(&["check", "--json", writer.to_str().unwrap()])).unwrap();
    assert_eq!(report["writes_files"], true);
    let report: guion_json::Value =
        guion_json::from_str(&guion(&["check", "--json", reader.to_str().unwrap()])).unwrap();
    assert_eq!(report["writes_files"], false);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn new_refuses_to_overwrite_an_existing_project() {
    let dir = std::env::temp_dir().join(format!("guion-new-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let original = dir.join("keep.txt");
    fs::write(&original, "preserve").unwrap();
    let new = || {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["new", dir.to_str().unwrap()])
            .output()
            .unwrap()
    };
    // The folder has files, so the project is set up beside them.
    assert!(new().status.success());
    assert_eq!(fs::read_to_string(&original).unwrap(), "preserve");
    // It is a project now, and what was written is not written again.
    fs::write(dir.join("src/main.gu"), "# mine\n").unwrap();
    assert!(!new().status.success());
    assert_eq!(
        fs::read_to_string(dir.join("src/main.gu")).unwrap(),
        "# mine\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn new_creates_a_runnable_project_without_requiring_python_naming() {
    let parent = std::env::temp_dir().join(format!("guion-new-ok-{}", std::process::id()));
    let project = parent.join("hello world");
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir_all(&parent).unwrap();
    let created = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["new", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let manifest = fs::read_to_string(project.join("guion.toml")).unwrap();
    assert!(manifest.contains("name = \"hello-world\""), "{manifest}");
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "Hello, Guion!\n");
    let tests = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        tests.status.success(),
        "{}",
        String::from_utf8_lossy(&tests.stderr)
    );
    assert!(String::from_utf8_lossy(&tests.stdout).contains("1 test passed"));
    let _ = fs::remove_dir_all(parent);
}

#[test]
fn project_manifest_rejects_entry_path_escape() {
    let parent = std::env::temp_dir().join(format!("guion-manifest-{}", std::process::id()));
    let project = parent.join("project");
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"escape\"\nversion = \"0.1.0\"\nentry = \"../outside.gu\"\n",
    )
    .unwrap();
    fs::write(
        parent.join("outside.gu"),
        "fn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", project.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("relative path"));
    let _ = fs::remove_dir_all(parent);
}

#[test]
fn project_runtime_manifest_enforces_the_allocation_budget() {
    let dir = std::env::temp_dir().join(format!("guion-runtime-policy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"runtime-policy\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nallocation_limit_bytes = 1024\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.gu"),
        "fn main() -> Int:\n    var index = 0\n    while index < 40:\n        let text = \"12345678\" + \"abcdefgh\"\n        set index = index + 1\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("R_ALLOCATION_LIMIT"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn built_artifact_carries_runtime_limits_when_moved_outside_project() {
    let base = std::env::temp_dir().join(format!("guion-portable-policy-{}", std::process::id()));
    let project = base.join("project");
    let detached = base.join("detached");
    let artifact = project.join("src/main.gub");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir_all(&detached).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"portable-policy\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nallocation_limit_bytes = 1024\n",
    )
    .unwrap();
    fs::write(
        project.join("src/main.gu"),
        "fn main() -> Int:\n    var index = 0\n    while index < 40:\n        let text = \"12345678\" + \"abcdefgh\"\n        set index = index + 1\n    return 0\n",
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", project.join("src/main.gu").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let moved_artifact = detached.join("program.gub");
    fs::copy(&artifact, &moved_artifact).unwrap();
    let inspected = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", moved_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    assert!(String::from_utf8_lossy(&inspected.stdout).contains("allocation_limit_bytes: 1024"));
    let report = String::from_utf8_lossy(&inspected.stdout);
    let source_digest = report
        .lines()
        .find_map(|line| line.strip_prefix("source sha256: "))
        .expect("inspect reports the source digest");
    assert_eq!(source_digest.len(), 64);
    assert!(source_digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(report.contains("python dependency locks: absent"));
    let repeated_artifact = detached.join("repeat.gub");
    let repeated_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "--output",
            repeated_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(repeated_build.status.success());
    assert_eq!(
        fs::read(&artifact).unwrap(),
        fs::read(&repeated_artifact).unwrap()
    );
    fs::write(
        project.join("src/main.gu"),
        "fn main() -> Int:\n    print(1)\n    var index = 0\n    while index < 40:\n        let text = \"12345678\" + \"abcdefgh\"\n        set index = index + 1\n    return 0\n",
    )
    .unwrap();
    let rebuilt_artifact = detached.join("rebuilt.gub");
    let rebuilt = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "--output",
            rebuilt_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rebuilt.status.success(),
        "{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    let rebuilt_inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", rebuilt_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(rebuilt_inspect.status.success());
    let rebuilt_report = String::from_utf8_lossy(&rebuilt_inspect.stdout);
    let rebuilt_digest = rebuilt_report
        .lines()
        .find_map(|line| line.strip_prefix("source sha256: "))
        .expect("inspect reports the rebuilt source digest");
    assert_ne!(source_digest, rebuilt_digest);
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", moved_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("R_ALLOCATION_LIMIT"));
    let _ = fs::remove_dir_all(&base);
}

#[cfg(feature = "python-interop")]
#[test]
fn build_metadata_tracks_python_lock_changes() {
    let base = std::env::temp_dir().join(format!("guion-lock-digest-{}", std::process::id()));
    let project = base.join("project");
    let bridge = project.join(".guion/python-bridge");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir_all(&bridge).unwrap();
    fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"lock-digest\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[python]\nversion = \"3.14.8\"\ndependencies = [\"requests==2.32.5\"]\n",
    )
    .unwrap();
    fs::write(
        project.join("src/main.gu"),
        "import \"helper.gu\"\nfn main() -> Int:\n    return helper()\n",
    )
    .unwrap();
    fs::write(
        project.join("src/helper.gu"),
        "pub fn helper() -> Int:\n    return 0\n",
    )
    .unwrap();
    fs::write(
        project.join("guion.lock"),
        "format_version = 1\nmanifest_sha256 = \"abc\"\n",
    )
    .unwrap();
    fs::write(bridge.join("uv.lock"), "version = 1\npackage = \"one\"\n").unwrap();

    let first_artifact = base.join("first.gub");
    let first_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "-o",
            first_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        first_build.status.success(),
        "{}",
        String::from_utf8_lossy(&first_build.stderr)
    );
    let first_inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", first_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(first_inspect.status.success());
    let first_report = String::from_utf8_lossy(&first_inspect.stdout);
    let first_digest = first_report
        .lines()
        .find_map(|line| line.strip_prefix("python dependency locks: "))
        .expect("inspect reports dependency lock identity");
    assert_eq!(first_digest.len(), 64);
    let first_source_digest = first_report
        .lines()
        .find_map(|line| line.strip_prefix("source sha256: "))
        .expect("inspect reports source graph identity")
        .to_owned();

    fs::write(bridge.join("uv.lock"), "version = 1\npackage = \"two\"\n").unwrap();
    let second_artifact = base.join("second.gub");
    let second_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "-o",
            second_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        second_build.status.success(),
        "{}",
        String::from_utf8_lossy(&second_build.stderr)
    );
    let second_inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", second_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(second_inspect.status.success());
    let second_report = String::from_utf8_lossy(&second_inspect.stdout);
    let second_digest = second_report
        .lines()
        .find_map(|line| line.strip_prefix("python dependency locks: "))
        .expect("inspect reports updated dependency lock identity");
    assert_ne!(first_digest, second_digest);
    let second_source_digest = second_report
        .lines()
        .find_map(|line| line.strip_prefix("source sha256: "))
        .expect("inspect reports unchanged source graph identity");
    assert_eq!(first_source_digest, second_source_digest);

    fs::write(
        project.join("src/helper.gu"),
        "pub fn helper() -> Int:\n    return 1\n",
    )
    .unwrap();
    let source_changed_artifact = base.join("source-changed.gub");
    let source_changed_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "-o",
            source_changed_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        source_changed_build.status.success(),
        "{}",
        String::from_utf8_lossy(&source_changed_build.stderr)
    );
    let source_changed_inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", source_changed_artifact.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(source_changed_inspect.status.success());
    let source_changed_report = String::from_utf8_lossy(&source_changed_inspect.stdout);
    let source_changed_digest = source_changed_report
        .lines()
        .find_map(|line| line.strip_prefix("source sha256: "))
        .expect("inspect reports changed source graph identity");
    assert_ne!(first_source_digest, source_changed_digest);
    fs::remove_file(project.join("guion.lock")).unwrap();
    let incomplete_build = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args([
            "build",
            project.join("src/main.gu").to_str().unwrap(),
            "-o",
            base.join("incomplete.gub").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        incomplete_build.status.success(),
        "{}",
        String::from_utf8_lossy(&incomplete_build.stderr)
    );
    let incomplete_inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", base.join("incomplete.gub").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(incomplete_inspect.status.success());
    let incomplete_report = String::from_utf8_lossy(&incomplete_inspect.stdout);
    let incomplete_digest = incomplete_report
        .lines()
        .find_map(|line| line.strip_prefix("python dependency locks: "))
        .expect("inspect reports the remaining dependency lock identity");
    assert_ne!(second_digest, incomplete_digest);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn formatter_normalizes_line_endings_and_trailing_space_without_losing_comments_or_strings() {
    let dir = std::env::temp_dir().join(format!("guion-fmt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "# keep this comment\r\nfn main() -> Int:  \r\n    print(\"two spaces  \" )  \r\n    return 0\r\n\r\n",
    )
    .unwrap();
    let formatted = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["fmt", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        formatted.status.success(),
        "{}",
        String::from_utf8_lossy(&formatted.stderr)
    );
    let text = fs::read_to_string(&source).unwrap();
    assert!(text.starts_with("# keep this comment\n"));
    assert!(text.contains("two spaces  "));
    assert!(text.ends_with("return 0\n"));
    let checked = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["fmt", "--check", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn fmt_spaces_an_opening_bracket_that_starts_a_value() {
    let dir = std::env::temp_dir().join(format!("guion-fmt-brackets-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    let body = "fn main() -> Int:\n    let xs: List[Int] = []\n    let ys: List[List[Int]] = [[1], [2, 3]]\n    if len(xs) == 0 or (len(ys) > 1 and not (len(xs) > 0)):\n        return len(ys[0])\n    return len([1, 2])\n";
    fs::write(&source, body).unwrap();
    let formatted = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["fmt", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        formatted.status.success(),
        "{}",
        String::from_utf8_lossy(&formatted.stderr)
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), body);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn fmt_keeps_function_types_literals_and_signs_tight() {
    let dir = std::env::temp_dir().join(format!("guion-fmt-fn-signs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    let body = "fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x)\n\nfn main() -> Int:\n    let g: fn(Int) -> Int = fn(x: Int) -> Int: x - 1\n    let a: Float64 = (-1.0)\n    let xs: List[Int] = [-1, -2, 3 - 4]\n    let b = apply(g, -1) - xs[0] - -2\n    return b + len([-1, (-3)]) - 1\n";
    fs::write(&source, body).unwrap();
    let formatted = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["fmt", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        formatted.status.success(),
        "{}",
        String::from_utf8_lossy(&formatted.stderr)
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), body);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "python-interop")]
#[test]
fn cli_runs_typed_python_imports_only_when_an_interpreter_is_explicitly_configured() {
    let dir = std::env::temp_dir().join(format!("guion-python-cli-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "extern python \"math:factorial\" fn factorial(value: Int) -> Int\n\nfn main() -> Int:\n    print(factorial(20))\n    return 0\n",
    )
    .unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", source.to_str().unwrap()])
        .env_remove("GUION_PYTHON")
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("R_PYTHON_UNCONFIGURED"));

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", source.to_str().unwrap()])
        .env("GUION_PYTHON", python3_path())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "2432902008176640000\n"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cli_file_capabilities_are_limited_to_the_source_directory() {
    let dir = std::env::temp_dir().join(format!("guion-cli-files-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("input.txt"), "local data").unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"files\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    let source = dir.join("src/main.gu");
    fs::write(
        &source,
        "fn main() -> Int:\n    print(unwrap(read_text(\"input.txt\")))\n    return 0\n",
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "local data\n");
    fs::write(
        &source,
        "fn main() -> Int:\n    let result = read_text(\"../outside.txt\")\n    assert(not is_ok(result))\n    print(file_error_code(error(result)))\n    return 0\n",
    )
    .unwrap();
    let escaped = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        escaped.status.success(),
        "{}",
        String::from_utf8_lossy(&escaped.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&escaped.stdout), "R_HOST_DENIED\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_passes_user_arguments_to_guion_source() {
    let dir = std::env::temp_dir().join(format!("guion-cli-args-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("args.gu");
    fs::write(
        &source,
        "fn main() -> Int:\n    let values = args()\n    print(values[0])\n    return 0\n",
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", source.to_str().unwrap(), "hello world", "é"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hello world\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_maps_main_results_to_process_exit_statuses() {
    let dir = std::env::temp_dir().join(format!("guion-cli-exit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let unit_source = dir.join("unit.gu");
    fs::write(&unit_source, "fn main() -> Unit:\n    print(\"unit\")\n").unwrap();
    let unit = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", unit_source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(unit.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&unit.stdout), "unit\n");

    let int_source = dir.join("int.gu");
    fs::write(&int_source, "fn main() -> Int:\n    return 23\n").unwrap();
    let int = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", int_source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(int.status.code(), Some(23));

    fs::write(&int_source, "fn main() -> Int:\n    return 256\n").unwrap();
    let invalid = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", int_source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("outside 0..255"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_runs_discovered_source_tests_and_fails_on_assertions() {
    let dir = std::env::temp_dir().join(format!("guion-tests-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(&source, "fn main() -> Int:\n    return 0\n\nfn test_sum() -> Unit:\n    assert(1 + 1 == 2)\n\nfn test_text() -> Unit:\n    assert(\"a\" + \"b\" == \"ab\")\n").unwrap();
    let passed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        passed.status.success(),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
    assert!(String::from_utf8_lossy(&passed.stdout).contains("2 tests passed"));
    fs::write(
        &source,
        "fn main() -> Int:\n    return 0\n\nfn test_failure() -> Unit:\n    assert(false)\n",
    )
    .unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("R_ASSERTION"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn doc_json_reports_function_record_and_python_signatures() {
    let base = std::env::temp_dir().join(format!("guion-doc-json-{}", std::process::id()));
    let source = base.join("api.gu");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    fs::write(
        &source,
        "record Point:\n    x: Int\n    y: Int\n\nextern python \"builtins:pow\" fn power(base: Int, exp: Int, mod: Int) -> Int\n\nfn translate(point: Point, dx: Int, dy: Int) -> Point:\n    return Point(point.x + dx, point.y + dy)\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doc", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "guion_api_report");
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["functions"][0]["name"], "translate");
    assert_eq!(report["functions"][0]["parameters"][0]["type"], "Point");
    assert_eq!(report["records"][0]["name"], "Point");
    assert_eq!(report["records"][0]["fields"][0]["name"], "x");
    assert_eq!(report["python_functions"][0]["name"], "power");
    assert_eq!(
        report["python_functions"][0]["parameters"][1]["name"],
        "exp"
    );
    assert_eq!(report["python_functions"][0]["module"], "builtins");
    let human = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doc", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout)
        .contains("fn translate(point: Point, dx: Int, dy: Int) -> Point"));
    let _ = fs::remove_dir_all(base);
}

#[test]
fn test_json_report_is_machine_readable_on_success_and_failure() {
    let dir = std::env::temp_dir().join(format!("guion-json-test-report-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "fn main() -> Int:\n    return 0\n\nfn test_first() -> Unit:\n    assert(1 + 1 == 2)\n\nfn test_second() -> Unit:\n    assert(2 + 2 == 4)\n",
    )
    .unwrap();
    let passed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", source.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(passed.status.success());
    let report: guion_json::Value = guion_json::from_slice(&passed.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["kind"], "guion_test_report");
    assert_eq!(report["summary"]["total"], 2);
    assert_eq!(report["summary"]["passed"], 2);
    assert_eq!(report["summary"]["failed"], 0);
    assert_eq!(report["tests"][0]["name"], "test_first");
    assert_eq!(report["tests"][0]["status"], "passed");
    assert!(String::from_utf8_lossy(&passed.stderr).is_empty());

    fs::write(
        &source,
        "fn main() -> Int:\n    return 0\n\nfn test_failure() -> Unit:\n    assert(false)\n",
    )
    .unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", source.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let report: guion_json::Value = guion_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["summary"]["failed"], 1);
    assert_eq!(report["tests"][0]["status"], "failed");
    assert_eq!(report["tests"][0]["diagnostic"]["code"], "R_ASSERTION");
    assert_eq!(
        report["tests"][0]["diagnostic"]["trace"][0]["source"],
        "main.gu"
    );
    assert!(report["tests"][0]["diagnostic"]["trace"][0]["line"]
        .as_u64()
        .is_some());
    assert!(String::from_utf8_lossy(&failed.stderr).is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_json_reports_compiler_success_and_source_diagnostics() {
    let dir = std::env::temp_dir().join(format!("guion-json-check-report-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(&source, "fn main() -> Int:\n    return 0\n").unwrap();

    let passed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", source.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(passed.status.success());
    let report: guion_json::Value = guion_json::from_slice(&passed.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["kind"], "guion_check_report");
    assert_eq!(report["status"], "passed");
    assert_eq!(report["function_count"], 1);

    fs::write(&source, "fn main() -> Int:\n    return missing_name\n").unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", source.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["kind"], "guion_diagnostic");
    assert_eq!(report["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert_eq!(report["diagnostic"]["source"], "main.gu");
    assert!(report["diagnostic"]["line"].as_u64().is_some());
    assert!(report["diagnostic"]["column"].as_u64().is_some());
    assert!(String::from_utf8_lossy(&failed.stderr).is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_json_report_captures_program_output_status_and_runtime_failure() {
    let dir = std::env::temp_dir().join(format!("guion-json-run-report-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "fn sum_to(n: Int) -> Int:\n    var total = 0\n    var i = n\n    while i > 0:\n        set total = total + i\n        set i = i - 1\n    return total\n\nfn main() -> Int:\n    print(\"hello\")\n    eprint(\"duplicate id\")\n    print(sum_to(5))\n    return 23\n",
    )
    .unwrap();

    let passed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(passed.status.code(), Some(23));
    let report: guion_json::Value = guion_json::from_slice(&passed.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["kind"], "guion_run_report");
    assert_eq!(report["status"], "passed");
    assert_eq!(report["program_stdout"], "hello\n15\n");
    assert_eq!(report["program_stderr"], "duplicate id\n");
    assert_eq!(report["effects"][0]["kind"], "program_output");
    assert_eq!(report["effects"][0]["outcome"], "returned");
    assert_eq!(report["effects"][0]["target"], "6 bytes");
    assert_eq!(report["effects"][0]["target_truncated"], false);
    assert_eq!(report["effects"][1]["kind"], "program_error_output");
    assert_eq!(report["effects"][1]["target"], "13 bytes");
    assert_eq!(report["omitted_effects"], 0);
    assert_eq!(report["native_backend"]["compiled_functions"][0], "sum_to");
    assert_eq!(report["native_backend"]["calls"], 1);
    assert_eq!(report["native_backend"]["deoptimizations"], 0);
    assert_eq!(
        report["native_backend"]["deoptimization_sites"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(report["exit_code"], 23);
    assert!(String::from_utf8_lossy(&passed.stderr).is_empty());

    fs::write(
        &source,
        "fn main() -> Int:\n    print(\"before failure\")\n    return 1 / 0\n",
    )
    .unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(report["kind"], "guion_run_report");
    assert_eq!(report["status"], "failed");
    assert_eq!(report["program_stdout"], "before failure\n");
    assert_eq!(report["diagnostic"]["code"], "R_DIV_ZERO");
    assert_eq!(report["diagnostic"]["trace"][0]["source"], "main.gu");
    assert!(String::from_utf8_lossy(&failed.stderr).is_empty());

    fs::write(&source, "fn main() -> Int:\n    return missing_name\n").unwrap();
    let compile_failed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(compile_failed.status.code(), Some(1));
    let report: guion_json::Value = guion_json::from_slice(&compile_failed.stdout).unwrap();
    assert_eq!(report["kind"], "guion_diagnostic");
    assert_eq!(report["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert_eq!(report["diagnostic"]["source"], "main.gu");
    assert!(String::from_utf8_lossy(&compile_failed.stderr).is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn parallel_map_reuses_one_native_backend_across_workers() {
    let dir = std::env::temp_dir().join(format!(
        "guion-parallel-native-reuse-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "fn work(count: Int) -> Int:\n    var index = 0\n    var total = 0\n    while index < count:\n        set total = total + index % 97\n        set index = index + 1\n    return total\n\nfn main() -> Int:\n    let tasks = [200, 200, 200, 200]\n    let outcome = parallel_map(tasks, work, 2)\n    if is_ok(outcome):\n        let results = unwrap(outcome)\n        print(results[0])\n        print(results[1])\n        print(results[2])\n        print(results[3])\n    return 0\n",
    )
    .unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(0));
    let report: guion_json::Value = guion_json::from_slice(&run.stdout).unwrap();
    assert_eq!(report["program_stdout"], "9327\n9327\n9327\n9327\n");
    assert_eq!(report["native_backend"]["compilations"], 1);
    assert!(report["native_backend"]["calls"].as_u64().unwrap() >= 4);
    assert_eq!(report["native_backend"]["deoptimizations"], 0);
    assert!(String::from_utf8_lossy(&run.stderr).is_empty());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn native_lowering_coalesces_straight_line_bytecode() {
    let dir = std::env::temp_dir().join(format!(
        "guion-native-block-coalescing-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "fn add(left: Int, right: Int) -> Int:\n    return left + right\n\nfn main() -> Int:\n    print(add(20, 22))\n    return 0\n",
    )
    .unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(0));
    let report: guion_json::Value = guion_json::from_slice(&run.stdout).unwrap();
    assert_eq!(report["program_stdout"], "42\n");
    let native = &report["native_backend"];
    let instructions = native["bytecode_instructions"].as_u64().unwrap();
    let blocks = native["bytecode_blocks"].as_u64().unwrap();
    let ir_blocks = native["cranelift_ir_blocks"].as_u64().unwrap();
    let ir_instructions = native["cranelift_ir_instructions"].as_u64().unwrap();
    let profile = native["compile_profile"]["functions"].as_array().unwrap();
    assert!(instructions >= 6);
    assert!(blocks > 0 && blocks < instructions);
    assert!(ir_blocks >= blocks);
    assert!(ir_instructions >= instructions);
    assert_eq!(profile.len(), 2);
    assert!(profile.iter().any(|entry| entry["name"] == "add"));
    assert!(String::from_utf8_lossy(&run.stderr).is_empty());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn run_json_step_limit_report_carries_used_and_limit() {
    let dir = std::env::temp_dir().join(format!("guion-json-step-limit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"step-limit\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[runtime]\ninstruction_limit = 500\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.gu"),
        "fn main() -> Int:\n    var i = 0\n    while true:\n        set i = i + 1\n    return i\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--json", "main.gu"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let diagnostic = &report["diagnostic"];
    assert_eq!(diagnostic["code"], "R_STEP_LIMIT");
    assert_eq!(diagnostic["limit"], 500);
    assert_eq!(diagnostic["used"], 500);
    assert!(diagnostic["message"]
        .as_str()
        .unwrap()
        .contains("`instruction_limit` under `[runtime]`"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn loop_jump_fixture_passes_guion_test() {
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/loop_jumps/main.gu");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", fixture.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("7 tests passed"));
}

#[test]
fn outside_jsonl_summary_report_helpers_pass_guion_test() {
    // The outside summarizer ranks its report with `sort_by`: by path name, and separately by
    // count descending with ties kept in path order.
    let program = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/outside/jsonl-summary/src/report_test.gu");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", program.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("3 tests passed"));
}

#[test]
fn break_outside_a_loop_is_rejected_by_check_with_e_no_loop() {
    let dir = std::env::temp_dir().join(format!("guion-no-loop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.gu");
    fs::write(&source, "fn main() -> Int:\n    break\n    return 0\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("E_NO_LOOP"), "{stderr}");
    assert!(stderr.contains("`break` outside a loop"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

fn guion_doc(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("doc")
        .args(args)
        .output()
        .unwrap()
}

/// Shipped standard-library module names, read from the same directory the CLI resolves
/// `std:` imports against.
fn shipped_std_modules() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let mut names = fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            (path.extension().is_some_and(|ext| ext == "gu"))
                .then(|| path.file_stem().unwrap().to_string_lossy().into_owned())
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

// http_types is a record-only module; every other module must expose a public function.
const RECORD_ONLY_STD_MODULES: &[&str] = &["http_types"];

#[test]
fn doc_std_json_lists_json_get_text_safe() {
    let output = guion_doc(&["std:json", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "guion_api_report");
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["source"], "std:json");
    let names = report["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|function| function["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(
        names.contains(&"json_get_text_safe".to_owned()),
        "{names:?}"
    );
    assert!(!names.contains(&"main".to_owned()));
    // The flag position of the existing syntax also works.
    let leading = guion_doc(&["--json", "std:json"]);
    assert!(leading.status.success());
    assert_eq!(leading.stdout, output.stdout);
    let human = guion_doc(&["std:json"]);
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout)
        .contains("fn json_get_text_safe(value: Json, key: Text) -> Result[Text, JsonError]"));
}

#[test]
fn doc_std_nope_lists_valid_modules() {
    let output = guion_doc(&["std:nope"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown standard-library module `std:nope`"),
        "{stderr}"
    );
    for module in shipped_std_modules() {
        assert!(
            stderr.contains(&format!("std:{module}")),
            "{module} in {stderr}"
        );
    }
    assert!(output.stdout.is_empty());
}

#[test]
fn doc_walks_every_shipped_std_module() {
    let modules = shipped_std_modules();
    assert!(modules.len() >= 27, "{modules:?}");
    for module in modules {
        let output = guion_doc(&[&format!("std:{module}")]);
        assert!(
            output.status.success(),
            "std:{module}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.starts_with(&format!("API for std:{module}\n")),
            "{text}"
        );
        if !RECORD_ONLY_STD_MODULES.contains(&module.as_str()) {
            assert!(
                text.lines().any(|line| line.starts_with("fn ")),
                "std:{module}: {text}"
            );
        }
    }
}

#[test]
fn every_std_module_documents() {
    for module in shipped_std_modules() {
        let output = guion_doc(&[&format!("std:{module}"), "--json"]);
        assert!(
            output.status.success(),
            "std:{module}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
        let key = if RECORD_ONLY_STD_MODULES.contains(&module.as_str()) {
            "records"
        } else {
            "functions"
        };
        assert!(
            !report[key].as_array().unwrap().is_empty(),
            "std:{module} has no {key}"
        );
    }
}

#[test]
fn doc_all_json_is_sorted_and_covers_every_module() {
    let output = guion_doc(&["--all", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["kind"], "guion_std_surface");
    assert_eq!(report["schema_version"], 1);
    let modules = report["modules"].as_array().unwrap();
    let names = modules
        .iter()
        .map(|module| module["module"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(names, shipped_std_modules());
    for module in modules {
        let function_names = module["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|function| function["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        let mut sorted = function_names.clone();
        sorted.sort();
        assert_eq!(function_names, sorted, "{}", module["module"]);
    }
    let again = guion_doc(&["--all", "--json"]);
    assert_eq!(again.stdout, output.stdout);
}

fn check_unknown_call(name: &str, extra: &[&str], source: &str) -> std::process::Output {
    let dir = std::env::temp_dir().join(format!("guion-suggest-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.gu");
    fs::write(&path, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("check")
        .args(extra)
        .arg(&path)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(dir);
    output
}

#[test]
fn check_prints_a_help_line_for_a_near_miss_call_name() {
    let output = check_unknown_call(
        "text",
        &[],
        "fn iterate(n: Int) -> Int:\n    return n\n\nfn main() -> Int:\n    return iterat(1)\n",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "error[E_NAME_UNKNOWN]: unknown function `iterat`\nhelp: did you mean `iterate`?"
        ),
        "{stderr}"
    );
}

#[test]
fn check_json_reports_suggestions_only_when_there_are_candidates() {
    let with = check_unknown_call(
        "json",
        &["--json"],
        "fn iterate(n: Int) -> Int:\n    return n\n\nfn main() -> Int:\n    return iterat(1)\n",
    );
    let report: guion_json::Value = guion_json::from_slice(&with.stdout).unwrap();
    assert_eq!(report["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert_eq!(
        report["diagnostic"]["suggestions"],
        guion_json::json!(["iterate"])
    );
    let without = check_unknown_call(
        "json-none",
        &["--json"],
        "fn main() -> Int:\n    return qzxwv(1)\n",
    );
    let report: guion_json::Value = guion_json::from_slice(&without.stdout).unwrap();
    assert_eq!(report["diagnostic"]["code"], "E_NAME_UNKNOWN");
    assert!(report["diagnostic"].get("suggestions").is_none());
    let stderr = String::from_utf8_lossy(&without.stderr);
    assert!(!stderr.contains("help:"), "{stderr}");
}

/// The mistakes agents made on real tasks, each with what the message must tell them.
#[test]
fn compile_errors_name_what_was_meant() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "std-name",
            "fn f(a: Text) -> Text:\n    return trim(a)\n",
            &["unknown function `trim`", "did you mean `text_trim`?"],
        ),
        (
            "record-import",
            "fn f(r: FileReader) -> Int:\n    return len(unwrap(unwrap(csv_next(r))).fields)\n",
            &["record type `CsvRow` is not imported", "add `import \"std:csv\"`"],
        ),
        (
            "type-import",
            "fn f(r: CsvRow) -> Int:\n    return 1\n",
            &["unknown type `CsvRow`", "add `import \"std:csv\"`"],
        ),
        (
            "type-spelling",
            "fn f(r: List[Foo]) -> Int:\n    return 1\n",
            &["unknown type `List[Foo]`"],
        ),
        (
            "field",
            "record P:\n    name: Text\n    size: Int\n\nfn f(p: P) -> Int:\n    return p.sizes\n",
            &["no field `sizes`; its fields are name, size", "did you mean `size`?"],
        ),
        (
            "enum-field",
            "enum Cell:\n    Number(value: Int)\n    Empty\n\nfn f(c: Cell) -> Int:\n    return c.kind\n",
            &["`Cell` is an enum", "whose arms are Number(value), Empty"],
        ),
        (
            "index",
            "fn f(a: Option[List[Int]]) -> Int:\n    return a[0]\n",
            &["this is Option[List[Int]]", "`match` or `unwrap`"],
        ),
        (
            "array-len",
            "fn f(a: Array[i64]) -> Int:\n    return len(a)\n",
            &["help: for an Array", "`array_shape(value)`", "`array_to_list(value)`"],
        ),
        (
            "std-error-arity",
            "import \"std:http_types\"\n\nfn f() -> StdError:\n    return StdError(\"a\", \"b\")\n",
            &[
                "expects 5 fields, got 2",
                "help: `std_error(code, message)`",
                "import \"std:types\"",
            ],
        ),
        (
            "brace-escape",
            "fn f() -> Text:\n    return \"\\{}\"\n",
            &["a brace is written as it is"],
        ),
        (
            "unicode-escape",
            "fn f() -> Text:\n    return \"\\u0041\"\n",
            &["such as `\\u{00e9}`"],
        ),
        (
            "other-escape",
            "fn f() -> Text:\n    return \"\\q\"\n",
            &["escape `\\q`; the escapes are `\\n`"],
        ),
    ];
    for (name, source, wanted) in cases {
        let source = format!("{source}\nfn main() -> Int:\n    return 0\n");
        let output = check_unknown_call(name, &[], &source);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{name}");
        for text in *wanted {
            assert!(stderr.contains(text), "{name}: {text} not in {stderr}");
        }
    }
    // `case` is still a name that may be called.
    let output = check_unknown_call(
        "case-name",
        &[],
        "fn case(a: Int) -> Unit:\n    print(a)\n\nfn main() -> Int:\n    case(1)\n    return 0\n",
    );
    assert!(output.status.success());
}

/// Every name offered in place of another language's exists.
#[test]
fn the_names_offered_for_familiar_ones_exist() {
    for name in [
        "abs",
        "append",
        "float",
        "int",
        "length",
        "lowercase",
        "open",
        "parse_float",
        "parse_int",
        "push",
        "size",
        "sorted",
        "str",
        "string",
        "strip",
        "to_string",
        "uppercase",
    ] {
        let source = format!("fn main() -> Int:\n    {name}(1)\n    return 0\n");
        let output = check_unknown_call("familiar", &[], &source);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let offered: Vec<&str> = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("help: did you mean `"))
            .filter_map(|line| line.strip_suffix("`?"))
            .collect();
        assert!(!offered.is_empty(), "{name}: {stderr}");
        for offer in offered {
            let source = format!("fn main() -> Int:\n    {offer}()\n    return 0\n");
            let output = check_unknown_call("offered", &[], &source);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !stderr.contains("unknown function") || stderr.contains("it is in `std:"),
                "{name}: {stderr}"
            );
        }
    }
}

fn run_probe_tests(file: &str, passed: &str) {
    let program = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/outside/probes/src")
        .join(file);
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["test", program.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(passed),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn evaluator_probe_a_loop_that_exits_with_break_passes_guion_test() {
    run_probe_tests("break_loop_test.gu", "2 tests passed");
}

#[test]
fn evaluator_probe_a_report_sorted_by_a_text_key_passes_guion_test() {
    run_probe_tests("sorted_by_text_test.gu", "2 tests passed");
}

#[test]
fn evaluator_probe_a_user_defined_higher_order_function_passes_guion_test() {
    run_probe_tests("higher_order_test.gu", "3 tests passed");
}

#[test]
fn forming_a_function_value_attributes_its_effects_to_the_forming_function() {
    let dir = std::env::temp_dir().join(format!("guion-fn-effects-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.gu");
    fs::write(
        &file,
        "fn writer_fn(x: Int) -> Int:\n    print(x)\n    return x\n\nfn pure_fn(x: Int) -> Int:\n    return x + 1\n\nfn former() -> Int:\n    let f = writer_fn\n    return 0\n\nfn caller(f: fn(Int) -> Int) -> Int:\n    return f(1)\n\nfn fold2(f: fn(Int, Int) -> Int, x: Int, y: Int) -> Int:\n    return f(x, y)\n\nfn passes_by_name() -> Int:\n    return caller(writer_fn)\n\nfn passes_a_pure_name() -> Int:\n    return caller(pure_fn)\n\nfn main() -> Int:\n    let a = former()\n    return passes_a_pure_name()\n",
    )
    .unwrap();
    let inspect = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        inspect.status.success(),
        "{}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&inspect.stdout).unwrap();
    let writer = guion_json::json!(["output.write"]);
    let none = guion_json::json!([]);
    // Forming the value is enough; nothing calls it.
    assert_eq!(report["functions"]["former"]["effects"], writer);
    // Passing the name attributes the effect to the passer; the callee that only calls
    // through its parameter reports none.
    assert_eq!(report["functions"]["passes_by_name"]["effects"], writer);
    assert_eq!(report["functions"]["caller"]["effects"], none);
    assert_eq!(report["functions"]["passes_a_pure_name"]["effects"], none);
    // `main` reaches `former`, so it reports the effect too.
    assert_eq!(report["functions"]["main"]["effects"], writer);

    let human = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("output.write"));

    let doc = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doc", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        doc.status.success(),
        "{}",
        String::from_utf8_lossy(&doc.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&doc.stdout).unwrap();
    let functions = report["functions"].as_array().unwrap();
    let find = |name: &str| {
        functions
            .iter()
            .find(|function| function["name"] == name)
            .unwrap_or_else(|| panic!("{name} is documented"))
    };
    assert_eq!(find("former")["effects"], writer);
    assert_eq!(find("passes_by_name")["effects"], writer);
    assert_eq!(find("caller")["effects"], none);
    assert_eq!(find("caller")["parameters"][0]["name"], "f");
    assert_eq!(find("caller")["parameters"][0]["type"], "fn(Int) -> Int");
    // A parameter of function type does not hide the names of the parameters after it.
    assert_eq!(find("fold2")["parameters"][0]["name"], "f");
    assert_eq!(
        find("fold2")["parameters"][0]["type"],
        "fn(Int, Int) -> Int"
    );
    assert_eq!(find("fold2")["parameters"][1]["name"], "x");
    assert_eq!(find("fold2")["parameters"][2]["name"], "y");
    let _ = fs::remove_dir_all(dir);
}

// `std:types` re-exports `StdError` from `std:http_types` with `pub import`, so a module that
// names only `StdError` uses the import.
#[test]
fn lint_counts_symbols_re_exported_through_pub_import_as_used() {
    let dir = std::env::temp_dir().join(format!(
        "guion-lint-reexport-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _cleanup = RemoveDirOnDrop(dir.clone());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("reexport.gu"),
        "import \"std:types\"\n\nfn describe(problem: StdError) -> Text:\n    return problem.code\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["lint", "reexport.gu"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{report}");
    assert!(!report.contains("W_UNUSED_IMPORT"), "{report}");
}

const HOST_PROGRAM: &str = "extern host \"app:lookup\" fn lookup(id: Int) -> Text\n\nfn load(path: Text) -> Text:\n    return unwrap(read_text(path))\n\nfn title(id: Int) -> Text:\n    return lookup(id)\n\nfn main() -> Int:\n    print(load(\"input.txt\"))\n    print(title(7))\n    return 0\n";

fn host_scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("guion-host-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn inspect_json_reports_transitive_runtime_and_host_effects() {
    let dir = host_scratch("inspect");
    let file = dir.join("main.gu");
    fs::write(&file, HOST_PROGRAM).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["functions"]["main"]["effects"],
        guion_json::json!(["filesystem.read", "host.call", "output.write"])
    );
    assert_eq!(
        report["functions"]["title"]["effects"],
        guion_json::json!(["host.call"])
    );
    assert_eq!(
        report["functions"]["load"]["host_calls"],
        guion_json::json!([])
    );
    assert_eq!(
        report["functions"]["main"]["host_calls"],
        guion_json::json!(["app:lookup"])
    );
    assert_eq!(report["host_calls"][0]["function"], "app:lookup");
    assert_eq!(report["host_calls"][0]["effect"], "host.call");
    assert_eq!(report["host_calls"][0]["parameters"][0]["name"], "id");
    assert_eq!(report["host_calls"][0]["parameters"][0]["type"], "Int");
    assert_eq!(report["host_calls"][0]["result"], "Text");
    assert_eq!(report["host_calls"][0]["reachable_from_entry"], true);
    assert_eq!(report["python_calls"], guion_json::json!([]));
    let human = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(human.status.success());
    let human = String::from_utf8_lossy(&human.stdout);
    assert!(human.contains("host.call"), "{human}");
    assert!(human.contains("[host: app:lookup]"), "{human}");
    assert!(
        human.contains("extern host app:lookup as lookup(Int) -> Text (host function)"),
        "{human}"
    );
    assert!(!human.contains("python-interop"), "{human}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn doc_json_reports_host_function_signatures() {
    let dir = host_scratch("doc");
    let source = dir.join("api.gu");
    fs::write(&source, HOST_PROGRAM).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doc", "--json", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["host_functions"][0]["function"], "app:lookup");
    assert_eq!(report["host_functions"][0]["name"], "lookup");
    assert_eq!(report["host_functions"][0]["parameters"][0]["name"], "id");
    assert_eq!(report["host_functions"][0]["result"], "Text");
    assert_eq!(report["python_functions"], guion_json::json!([]));
    assert_eq!(report["optional_profiles"], guion_json::json!([]));
    let title = report["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|function| function["name"] == "title")
        .unwrap();
    assert_eq!(title["host_calls"], guion_json::json!(["app:lookup"]));
    let human = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["doc", source.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout)
        .contains("host function app:lookup(id: Int) -> Text"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_succeeds_and_reports_the_host_effect_but_run_and_test_fail_unavailable() {
    let dir = host_scratch("run");
    let source = dir.join("main.gu");
    fs::write(
        &source,
        "extern host \"app:lookup\" fn lookup(id: Int) -> Text\n\nfn main() -> Int:\n    print(\"before\")\n    print(lookup(7))\n    return 0\n\nfn test_lookup() -> Unit:\n    assert(lookup(1) == \"x\")\n\nfn test_plain() -> Unit:\n    assert(1 + 1 == 2)\n",
    )
    .unwrap();
    let guion = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .current_dir(&dir)
            .env("GUION_NO_PROMPT", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let checked = guion(&["check", "main.gu"]);
    assert!(checked.status.success());
    let stdout = String::from_utf8_lossy(&checked.stdout);
    assert!(stdout.contains("effect host.call: app:lookup"), "{stdout}");
    let json = guion(&["check", "main.gu", "--json"]);
    assert!(json.status.success());
    let json: guion_json::Value = guion_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["effects"], guion_json::json!(["host.call"]));
    assert_eq!(json["host_calls"], guion_json::json!(["app:lookup"]));

    let built = guion(&["build", "main.gu", "-o", "main.gub"]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );

    for target in ["main.gu", "main.gub"] {
        let ran = guion(&["run", target]);
        assert!(!ran.status.success());
        let stderr = String::from_utf8_lossy(&ran.stderr);
        assert!(stderr.contains("R_HOST_CALL_UNAVAILABLE"), "{stderr}");
        assert!(stderr.contains("app:lookup"), "{stderr}");
        assert!(
            stderr.contains("run by an application that provides it"),
            "{stderr}"
        );
        assert!(String::from_utf8_lossy(&ran.stdout).contains("before"));
    }

    let tested = guion(&["test", "main.gu"]);
    assert!(!tested.status.success());
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&tested.stdout),
        String::from_utf8_lossy(&tested.stderr)
    );
    assert!(all.contains("R_HOST_CALL_UNAVAILABLE"), "{all}");
    assert!(all.contains("app:lookup"), "{all}");
    assert!(all.contains("test_plain"), "{all}");

    let grants = guion(&["inspect", "--grants", "--json", "main.gu"]);
    assert!(grants.status.success());
    let grants: guion_json::Value = guion_json::from_slice(&grants.stdout).unwrap();
    assert_eq!(grants["needs"][0]["effect"], "host_function");
    assert_eq!(grants["needs"][0]["target"], "app:lookup");
    assert_eq!(grants["needs"][0]["granted"], false);
    assert_eq!(grants["needs"][0]["grant"], guion_json::Value::Null);
    assert_eq!(grants["missing"], guion_json::json!([]));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_manifest_host_entry_does_not_make_the_command_line_provide_the_function() {
    let dir = host_scratch("manifest");
    fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[capabilities]\nhost = [\"app:lookup\"]\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.gu"),
        "extern host \"app:lookup\" fn lookup(id: Int) -> Text\n\nfn main() -> Int:\n    print(lookup(7))\n    return 0\n",
    )
    .unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(&dir)
        .env("GUION_NO_PROMPT", "1")
        .args(["run", "main.gu"])
        .output()
        .unwrap();
    assert!(!ran.status.success());
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert!(stderr.contains("R_HOST_CALL_UNAVAILABLE"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

// The two example programs the host function documentation shows are checked and inspected
// from the files themselves, and the `host_calls` excerpt on the page is what inspect prints.
#[test]
fn the_documented_host_function_examples_check_and_inspect() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let guion = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    for (path, names) in [
        (
            "language/examples/host_functions.gu",
            vec!["shop:price_of", "shop:record_total"],
        ),
        (
            "docs/browser-wasm-abi/examples/host-call.gu",
            vec!["app:fetch_title", "app:save_note"],
        ),
    ] {
        let checked = guion(&["check", path]);
        assert!(
            checked.status.success(),
            "{path}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
        let inspected = guion(&["inspect", "--json", path]);
        assert!(inspected.status.success(), "{path}");
        let report: guion_json::Value = guion_json::from_slice(&inspected.stdout).unwrap();
        let found: Vec<&str> = report["host_calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| call["function"].as_str().unwrap())
            .collect();
        assert_eq!(found, names, "{path}");
        assert!(report["required_effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "host.call"));
        // `guion run` provides no host function.
        let ran = guion(&["run", path]);
        assert!(!ran.status.success());
        assert!(
            String::from_utf8_lossy(&ran.stderr).contains("R_HOST_CALL_UNAVAILABLE"),
            "{path}"
        );
    }
    let report: guion_json::Value = guion_json::from_slice(
        &guion(&[
            "inspect",
            "--json",
            "docs/browser-wasm-abi/examples/host-call.gu",
        ])
        .stdout,
    )
    .unwrap();
    let excerpt = guion_json::to_string_pretty(&guion_json::json!({
        "host_calls": report["host_calls"]
    }))
    .unwrap();
    let page = fs::read_to_string(root.join("docs/host-functions.md")).unwrap();
    assert!(
        page.contains(&format!("```json\n{excerpt}\n```")),
        "docs/host-functions.md must show the host_calls of `guion inspect --json`"
    );
}

#[test]
fn doc_lists_the_built_ins_a_module_is_imported_for() {
    let doc = |module: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["doc", module])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let http = doc("std:http");
    for name in [
        "http_get(",
        "http_request(",
        "http_request_bytes(",
        "http_request_with_timeout(",
        "http_response_text(",
    ] {
        assert!(http.contains(&format!("built in: {name}")), "{http}");
    }
    assert!(doc("std:json").contains("built in: json_parse(Text) -> "));
    assert!(doc("std:text").contains("built in: text_slice("));
    assert!(!doc("std:fs").contains("native"));
}

#[test]
fn doc_prints_what_the_source_says_about_a_record() {
    let said = |args: &[&str]| {
        let output = guion_doc(args);
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    for text in [said(&["RegexMatch"]), said(&["std:regex"])] {
        // The comment above the record, and the one beside a field.
        assert!(
            text.contains("\n    A match: the whole matched text"),
            "{text}"
        );
        assert!(
            text.contains("\n    groups: List[Option[RegexGroup]]  # Capture groups only: `groups[0]` is group 1"),
            "{text}"
        );
    }
    // Comments above a field.
    let limits = said(&["DocumentLimits"]);
    assert!(
        limits.contains("  # All parts of a package decompressed."),
        "{limits}"
    );
    // A generic record is listed, and a file's own heading is not a record's comment.
    assert!(said(&["std:process"]).contains(
        "record Ready[T]:\n    index: Int\n    value: T\nmake one: Ready(index, value)\n"
    ));
    assert!(said(&["Ready"]).contains(
        "record Ready[T]:\n    index: Int\n    value: T\nmake one: Ready(index, value)\n"
    ));
    let error = said(&["std:http_types"]);
    assert!(!error.contains("\n    std:http_types:"), "{error}");
    let report: guion_json::Value =
        guion_json::from_slice(&guion_doc(&["std:regex", "--json"]).stdout).unwrap();
    let found = report["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["name"] == "RegexMatch")
        .unwrap();
    assert!(found["summary"].as_str().unwrap().contains("group 1 first"));
    assert!(found["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field["name"] == "groups" && field["summary"].is_string()));
}
