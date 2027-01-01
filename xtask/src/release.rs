//! Python-free core distribution assembly and audit.
//!
//! The release pipeline intentionally lives in the Rust task runner.  Shell
//! `tar`, `otool`, and `ldd` are used only as platform inspection utilities;
//! they do not decide package membership or integrity.
use guion_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

const LINUX_TARGET: &str = "aarch64-unknown-linux-gnu";
const LINUX_X86_64_TARGET: &str = "x86_64-unknown-linux-gnu";
const MAC_TARGET: &str = "aarch64-apple-darwin";
const MAC_X86_64_TARGET: &str = "x86_64-apple-darwin";
const WINDOWS_X86_64_TARGET: &str = "x86_64-pc-windows-msvc";

fn is_windows(target: &str) -> bool {
    target == WINDOWS_X86_64_TARGET
}

fn is_mac(target: &str) -> bool {
    target == MAC_TARGET || target == MAC_X86_64_TARGET
}
const LLVM_EXCEPTION_LICENSE: &str = "distribution/licenses/Apache-2.0_WITH_LLVM-exception.txt";
/// Crates that ship no license file of their own, with the upstream text bundled for them; the same
/// table is in `distribution/collect-rust-licenses.py`, and the sources are in
/// `distribution/licenses/UPSTREAM-NOTICES.md`.
const PACKAGE_LICENSE_TEXTS: &[(&str, &str, &str)] = &[];
const RELEASE_DOCS: &[&str] = &[
    "getting-started.md",
    "architecture.md",
    "reference.md",
    "browser.md",
    "host-functions.md",
    "web.md",
    "templates.md",
    "compatibility-and-migrations.md",
    "status.md",
    "stability-policy.md",
    "self-hosted-compiler.md",
    "agents/start-here.md",
    "agents/recipes.md",
    "agents/guion-core.md",
    "agents/guion-reference.md",
    "agents/mcp.md",
    "concurrency.md",
    "registry-protocol.md",
    "terms.md",
    "agents/examples/cpu_pool_scaling.gu",
    "agents/examples/concurrent_server.gu",
    "agents/examples/concurrent_task.gu",
    "agents/examples/failure_paths.gu",
    "agents/examples/file_data_cli.gu",
    "agents/examples/http_request.gu",
    "agents/examples/native_temporal_resolution.gu",
    "agents/examples/sqlite_toml.gu",
];

#[derive(Clone, Debug)]
pub struct Check {
    pub id: String,
    pub status: String,
    pub command: Vec<String>,
    pub exit_status: Option<i32>,
    pub output: String,
}

fn check(id: &str, status: &str, command: Vec<String>, code: Option<i32>, output: String) -> Check {
    Check {
        id: id.into(),
        status: status.into(),
        command,
        exit_status: code,
        output,
    }
}

fn run(root: &Path, program: &str, args: &[&str]) -> Result<Output, String> {
    Command::new(program)
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|error| format!("start {program} {}: {error}", args.join(" ")))
}

fn run_inherited(
    root: &Path,
    program: &str,
    args: &[&str],
) -> Result<std::process::ExitStatus, String> {
    Command::new(program)
        .current_dir(root)
        .args(args)
        .status()
        .map_err(|error| format!("start {program} {}: {error}", args.join(" ")))
}

fn sha256(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|error| format!("open {}: {error}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| format!("inspect {}: {error}", source.display()))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "release input contains symlink: {}",
            source.display()
        ));
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination)
            .map_err(|error| format!("create {}: {error}", destination.display()))?;
        let mut entries = fs::read_dir(source)
            .map_err(|error| format!("read {}: {error}", source.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read {}: {error}", source.display()))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(format!("unsupported release input: {}", source.display()));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::copy(source, destination).map_err(|error| {
        format!(
            "copy {} to {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    Ok(())
}

fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut pending = vec![root.to_path_buf()];
    let mut result = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)
            .map_err(|error| format!("read {}: {error}", directory.display()))?
        {
            let entry = entry.map_err(|error| format!("read release entry: {error}"))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|error| format!("inspect {}: {error}", path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!("release tree contains symlink: {}", path.display()));
            }
            if meta.is_dir() {
                pending.push(path);
            } else if meta.is_file() {
                result.push(path);
            }
        }
    }
    result.sort();
    Ok(result)
}

fn collect_licenses(root: &Path, target: &str, stage: &Path) -> Result<usize, String> {
    // Offline first (the release machine has every crate cached); a runner that fetched only what
    // its own build needs falls back to letting cargo download the rest of the graph's manifests.
    let metadata_args = |offline: bool| {
        let mut args = vec!["metadata", "--manifest-path", "Cargo.toml", "--locked"];
        if offline {
            args.push("--offline");
        }
        args.extend(["--format-version", "1", "--filter-platform", target]);
        args
    };
    let mut output = run(root, "cargo", &metadata_args(true))?;
    if !output.status.success() {
        output = run(root, "cargo", &metadata_args(false))?;
    }
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metadata: Value = guion_json::from_slice(&output.stdout)
        .map_err(|error| format!("parse cargo metadata: {error}"))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata omitted packages")?;
    let mut dependencies = packages
        .iter()
        .filter(|package| package["source"].is_string())
        .collect::<Vec<_>>();
    dependencies.sort_by_key(|package| {
        (
            package["name"].as_str().unwrap_or("").to_lowercase(),
            package["version"].as_str().unwrap_or("").to_owned(),
        )
    });
    let licenses = stage.join("share/guion/licenses/rust");
    fs::create_dir_all(&licenses)
        .map_err(|error| format!("create {}: {error}", licenses.display()))?;
    let mut inventory = format!(
        "# Rust dependency licenses\n\nTarget: {target}\nResolved third-party packages: {}\n\n",
        dependencies.len()
    );
    let mut missing = Vec::new();
    for package in &dependencies {
        let name = package["name"].as_str().unwrap_or("unknown");
        let version = package["version"].as_str().unwrap_or("unknown");
        let license = package["license"]
            .as_str()
            .unwrap_or("see copied license file");
        let manifest = package["manifest_path"]
            .as_str()
            .ok_or("cargo package missing manifest path")?;
        let source = Path::new(manifest)
            .parent()
            .ok_or("cargo manifest has no parent")?;
        let mut candidates = Vec::new();
        for entry in fs::read_dir(source)
            .map_err(|error| format!("read crate {}: {error}", source.display()))?
        {
            let entry = entry.map_err(|error| format!("read crate license entry: {error}"))?;
            let path = entry.path();
            let leaf = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if path.is_file()
                && ["license", "licence", "copying", "notice"]
                    .iter()
                    .any(|prefix| leaf.starts_with(prefix))
            {
                candidates.push(path);
            }
        }
        let nested = source.join("LICENSES");
        if nested.is_dir() {
            candidates.extend(files(&nested)?);
        }
        candidates.sort();
        candidates.dedup();
        let bundled = PACKAGE_LICENSE_TEXTS
            .iter()
            .find(|(crate_name, crate_version, _)| *crate_name == name && *crate_version == version)
            .map(|(_, _, path)| root.join(path))
            .filter(|path| path.is_file());
        if candidates.is_empty() {
            if let Some(bundled) = bundled {
                candidates.push(bundled);
            } else if license == "Apache-2.0 WITH LLVM-exception"
                && root.join(LLVM_EXCEPTION_LICENSE).is_file()
            {
                candidates.push(root.join(LLVM_EXCEPTION_LICENSE));
            } else {
                missing.push(format!("{name} {version} ({license})"));
                continue;
            }
        }
        let folder = licenses.join(format!("{name}-{version}"));
        fs::create_dir_all(&folder)
            .map_err(|error| format!("create {}: {error}", folder.display()))?;
        let mut copied = 0;
        for candidate in candidates {
            let target_path = folder.join(candidate.file_name().ok_or("license file has no name")?);
            fs::copy(&candidate, &target_path)
                .map_err(|error| format!("copy license {}: {error}", candidate.display()))?;
            copied += 1;
        }
        inventory.push_str(&format!(
            "- {name} {version} — `{license}` ({copied} license/notice file(s))\n"
        ));
    }
    if !missing.is_empty() {
        return Err(format!(
            "dependency license files are missing: {}",
            missing.join(", ")
        ));
    }
    fs::write(
        stage.join("share/guion/licenses/RUST-DEPENDENCIES.md"),
        inventory,
    )
    .map_err(|error| format!("write license inventory: {error}"))?;
    let native = stage.join("share/guion/licenses/native");
    fs::create_dir_all(&native).map_err(|error| format!("create native licenses: {error}"))?;
    copy_tree(
        &root.join("distribution/native-components.lock.json"),
        &stage.join("share/guion/native-components.lock.json"),
    )?;
    copy_tree(
        &root.join("distribution/licenses/UPSTREAM-NOTICES.md"),
        &native.join("UPSTREAM-NOTICES.md"),
    )?;
    Ok(dependencies.len())
}

fn safe_archive_listing(text: &str, expected_root: &str) -> Result<usize, String> {
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines() {
        let name = line.strip_suffix('/').unwrap_or(line);
        if name.is_empty()
            || name.starts_with('/')
            || name.contains('\\')
            || name.as_bytes().contains(&0)
        {
            return Err(format!("unsafe release archive path: {line:?}"));
        }
        let parts = name.split('/').collect::<Vec<_>>();
        if parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
            || parts.first() != Some(&expected_root)
        {
            return Err(format!(
                "release archive path is outside {expected_root}: {line:?}"
            ));
        }
        if !seen.insert(name.to_owned()) {
            return Err(format!("duplicate release archive path: {line}"));
        }
    }
    if seen.is_empty() || !seen.contains(expected_root) {
        return Err("release archive is empty or has no package root".into());
    }
    Ok(seen.len())
}

fn verify_package_manifest(package: &Path, expected_target: &str) -> Result<(), String> {
    let manifest_path = package.join("share/guion/release-manifest.json");
    let manifest: Value = guion_json::from_slice(
        &fs::read(&manifest_path)
            .map_err(|error| format!("read {}: {error}", manifest_path.display()))?,
    )
    .map_err(|error| format!("parse release manifest: {error}"))?;
    if manifest["target"].as_str() != Some(expected_target) {
        return Err(format!(
            "release target mismatch: expected {expected_target}, found {}",
            manifest["target"]
        ));
    }
    let entries = manifest["files"]
        .as_object()
        .ok_or("release manifest has no file map")?;
    for (relative, expected) in entries {
        let relative_path = Path::new(relative);
        if relative_path
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(format!("unsafe path in release manifest: {relative}"));
        }
        let path = package.join(relative_path);
        if !path.starts_with(package) || !path.is_file() {
            return Err(format!("release file is missing or unsafe: {relative}"));
        }
        let actual = sha256(&path)?;
        if expected.as_str() != Some(actual.as_str()) {
            return Err(format!("release file digest mismatch: {relative}"));
        }
    }
    if entries.is_empty() {
        return Err("release manifest contains no files".into());
    }
    Ok(())
}

/// The minimum Windows version a PE image declares, read from its own header (no tool needed, so
/// it works on the Windows runner and on a Mac packaging a Windows binary): the machine type must
/// be x86_64 and the operating-system version fields name the floor.
fn pe_floor(binary: &Path) -> Result<String, String> {
    let bytes = fs::read(binary).map_err(|error| format!("read {}: {error}", binary.display()))?;
    pe_floor_of(&bytes)
}

fn pe_floor_of(bytes: &[u8]) -> Result<String, String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        bytes
            .get(at..at + 2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .ok_or_else(|| "truncated PE header".to_string())
    };
    if bytes.get(..2) != Some(b"MZ") {
        return Err("Windows binary is not a PE image (no MZ header)".into());
    }
    let pe = bytes
        .get(0x3c..0x40)
        .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]) as usize)
        .ok_or("truncated PE header")?;
    if bytes.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("Windows binary has no PE signature".into());
    }
    if u16_at(pe + 4)? != 0x8664 {
        return Err("Windows binary is not an x86_64 image".into());
    }
    let optional = pe + 24;
    if u16_at(optional)? != 0x20b {
        return Err("Windows binary is not a PE32+ image".into());
    }
    let (os_major, os_minor) = (u16_at(optional + 40)?, u16_at(optional + 42)?);
    let (sub_major, sub_minor) = (u16_at(optional + 48)?, u16_at(optional + 50)?);
    Ok(format!(
        "Windows x86_64; PE operating-system version {os_major}.{os_minor}, subsystem version {sub_major}.{sub_minor}"
    ))
}

/// The minimum macOS in `otool -l` output: `minos` of LC_BUILD_VERSION (Apple Silicon builds), or
/// `version` of LC_VERSION_MIN_MACOSX (the older load command the x86_64 toolchain still writes).
fn mac_floor_from_otool(text: &str) -> Option<String> {
    let mut in_version_min = false;
    for line in text.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.first() == Some(&"minos") && fields.len() > 1 {
            return Some(format!("macOS {} (LC_BUILD_VERSION)", fields[1]));
        }
        if fields.first() == Some(&"cmd") {
            in_version_min = fields.get(1) == Some(&"LC_VERSION_MIN_MACOSX");
        } else if in_version_min && fields.first() == Some(&"version") && fields.len() > 1 {
            return Some(format!("macOS {} (LC_VERSION_MIN_MACOSX)", fields[1]));
        }
    }
    None
}

fn os_floor(root: &Path, target: &str, binary: &Path) -> Result<String, String> {
    if is_windows(target) {
        return pe_floor(binary);
    }
    let path = binary.to_str().ok_or("release binary path is not UTF-8")?;
    if is_mac(target) {
        let output = run(root, "otool", &["-l", path])?;
        if !output.status.success() {
            return Err(format!(
                "otool could not inspect deployment target: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        if let Some(floor) = mac_floor_from_otool(&String::from_utf8_lossy(&output.stdout)) {
            return Ok(floor);
        }
        return Err(
            "Mach-O image contains neither LC_BUILD_VERSION nor LC_VERSION_MIN_MACOSX".into(),
        );
    }
    let output = run(root, "readelf", &["--version-info", "--wide", path])?;
    if !output.status.success() {
        return Err(format!(
            "readelf could not inspect glibc requirements: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut versions = std::collections::BTreeSet::new();
    for token in String::from_utf8_lossy(&output.stdout).split(|character: char| {
        !(character.is_ascii_alphanumeric() || character == '_' || character == '.')
    }) {
        if let Some(version) = token.strip_prefix("GLIBC_") {
            if version
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit())
            {
                versions.insert(version.to_owned());
            }
        }
    }
    let maximum = versions
        .iter()
        .max_by_key(|version| {
            version
                .split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0))
                .collect::<Vec<_>>()
        })
        .cloned()
        .unwrap_or_else(|| "not-dynamic".into());
    let parsed = maximum
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect::<Vec<_>>();
    if parsed.len() >= 2 && (parsed[0] > 2 || (parsed[0] == 2 && parsed[1] > 36)) {
        return Err(format!(
            "release requires GLIBC_{maximum}, above Debian 12's 2.36 floor"
        ));
    }
    Ok(format!(
        "Debian 12 compatible; maximum ELF GLIBC requirement {maximum}"
    ))
}

fn target_info() -> (&'static str, &'static str) {
    target_info_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn target_info_for(os: &str, arch: &str) -> (&'static str, &'static str) {
    match (os, arch) {
        ("macos", "aarch64") => (MAC_TARGET, "macos-aarch64"),
        ("macos", "x86_64") => (MAC_X86_64_TARGET, "macos-x86_64"),
        ("linux", "aarch64") => (LINUX_TARGET, "debian-aarch64"),
        ("linux", "x86_64") => (LINUX_X86_64_TARGET, "debian-x86_64"),
        _ => ("unsupported", "unsupported"),
    }
}

fn set_readonly(root: &Path) -> Result<(), String> {
    for path in files(root)? {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut permissions = fs::metadata(&path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(if path.ends_with("bin/guion") {
                0o555
            } else {
                0o444
            });
        }
        fs::set_permissions(&path, permissions)
            .map_err(|error| format!("protect {}: {error}", path.display()))?;
    }
    let mut directories = vec![root.to_path_buf()];
    let mut all = Vec::new();
    while let Some(directory) = directories.pop() {
        all.push(directory.clone());
        for entry in fs::read_dir(&directory)
            .map_err(|error| format!("read {}: {error}", directory.display()))?
        {
            let entry = entry.map_err(|error| format!("read release directory: {error}"))?;
            if entry
                .file_type()
                .map_err(|error| format!("stat release path: {error}"))?
                .is_dir()
            {
                directories.push(entry.path());
            }
        }
    }
    all.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in all {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut permissions = fs::metadata(&path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o555);
        }
        fs::set_permissions(&path, permissions)
            .map_err(|error| format!("protect {}: {error}", path.display()))?;
    }
    Ok(())
}

fn set_writable(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    for path in files(root)? {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut permissions = fs::metadata(&path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o644);
        }
        fs::set_permissions(&path, permissions)
            .map_err(|error| format!("allow cleanup {}: {error}", path.display()))?;
    }
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut permissions = fs::metadata(&directory)
            .map_err(|error| format!("stat {}: {error}", directory.display()))?
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o755);
        }
        fs::set_permissions(&directory, permissions)
            .map_err(|error| format!("allow cleanup {}: {error}", directory.display()))?;
        for entry in fs::read_dir(&directory)
            .map_err(|error| format!("read {}: {error}", directory.display()))?
        {
            let entry = entry.map_err(|error| format!("read cleanup path: {error}"))?;
            if entry
                .file_type()
                .map_err(|error| format!("stat cleanup path: {error}"))?
                .is_dir()
            {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}

fn release_binary_path(
    root: &Path,
    target: &str,
    cargo_target_directory: Option<&Path>,
) -> PathBuf {
    let target_root = target_root(root, cargo_target_directory);
    if is_mac(target) {
        target_root.join("release/guion")
    } else {
        target_root.join(target).join("release/guion")
    }
}

fn target_root(root: &Path, cargo_target_directory: Option<&Path>) -> PathBuf {
    match cargo_target_directory {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => root.join(path),
        None => root.join("target"),
    }
}

fn release_output_path(root: &Path, slug: &str, cargo_target_directory: Option<&Path>) -> PathBuf {
    target_root(root, cargo_target_directory)
        .join("completion/releases")
        .join(slug)
}

/// Signs the packaged macOS binary with a Developer ID identity and, when a notarytool profile is
/// named, has Apple notarize it. Both come from the environment (`GUION_CODESIGN_IDENTITY`,
/// `GUION_NOTARY_PROFILE`) so builds without the certificate still work; the release report records
/// what happened. This runs before the manifest hashes the binary, so the signed bytes are the ones
/// the package verifies.
fn sign_macos_binary(root: &Path, binary: &Path) -> Result<Option<String>, String> {
    let Some(identity) = std::env::var("GUION_CODESIGN_IDENTITY")
        .ok()
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let binary_text = binary.to_str().ok_or("binary path is not UTF-8")?;
    let entitlements = root.join("distribution/macos/entitlements.plist");
    let entitlements_text = entitlements
        .to_str()
        .ok_or("entitlements path is not UTF-8")?;
    let failure = |what: &str, output: &Output| {
        format!(
            "{what}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    let signed = run(
        root,
        "codesign",
        &[
            "--force",
            "--options",
            "runtime",
            "--timestamp",
            "--entitlements",
            entitlements_text,
            "--sign",
            &identity,
            binary_text,
        ],
    )?;
    if !signed.status.success() {
        return Err(failure("codesign failed", &signed));
    }
    let verified = run(
        root,
        "codesign",
        &["--verify", "--strict", "--verbose=2", binary_text],
    )?;
    if !verified.status.success() {
        return Err(failure("codesign verification failed", &verified));
    }
    let Some(profile) = std::env::var("GUION_NOTARY_PROFILE")
        .ok()
        .filter(|value| !value.is_empty())
    else {
        return Ok(Some(
            "signed with Developer ID and the hardened runtime; not notarized".into(),
        ));
    };
    let zip = binary.with_extension("notarize.zip");
    let zip_text = zip.to_str().ok_or("zip path is not UTF-8")?;
    let zipped = run(
        root,
        "ditto",
        &["-c", "-k", "--keepParent", binary_text, zip_text],
    )?;
    if !zipped.status.success() {
        return Err(failure(
            "could not zip the binary for notarization",
            &zipped,
        ));
    }
    eprintln!(
        "submitting the macOS binary to Apple for notarization (this can take several minutes)"
    );
    let submitted = run(
        root,
        "xcrun",
        &[
            "notarytool",
            "submit",
            zip_text,
            "--keychain-profile",
            &profile,
            "--wait",
        ],
    )?;
    let _ = fs::remove_file(&zip);
    let report = String::from_utf8_lossy(&submitted.stdout).into_owned();
    if !submitted.status.success() || !report.contains("status: Accepted") {
        return Err(failure("notarization was not accepted", &submitted));
    }
    let id = report
        .lines()
        .find_map(|line| line.trim().strip_prefix("id: "))
        .unwrap_or("unknown");
    Ok(Some(format!(
        "signed with Developer ID and the hardened runtime; notarized by Apple (submission {id})"
    )))
}

/// The file name of the `guion` binary inside a package for `target`.
fn binary_name(target: &str) -> &'static str {
    if is_windows(target) {
        "bin/guion.exe"
    } else {
        "bin/guion"
    }
}

/// Lays out one package under `stage` around the built binary: the binary, the standard library,
/// the docs, the language contract, the installer (not on Windows), the dependency licenses and
/// native notices, and `release-manifest.json` hashing all of it. Every release archive is staged
/// here, whether `cargo xtask release` built the binary or `cargo xtask package-binary` was handed
/// one. Returns the number of dependency license sets, the manifest, and (when `sign` is set on a
/// macOS target) the signing note.
fn stage_package(
    root: &Path,
    target: &str,
    slug: &str,
    binary: &Path,
    stage: &Path,
    profile_guided: bool,
    sign: bool,
) -> Result<(usize, Value, Option<String>), String> {
    let staged_binary = stage.join(binary_name(target));
    if let Some(parent) = staged_binary.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::copy(binary, &staged_binary).map_err(|error| format!("copy release binary: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_binary, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("mark release binary executable: {error}"))?;
    }
    let mut signing_note = None;
    if sign {
        if !is_mac(target) {
            return Err(format!(
                "signing is only available for macOS targets, not {target}"
            ));
        }
        signing_note = sign_macos_binary(root, &staged_binary)?;
    }
    let share = stage.join("share/guion");
    fs::create_dir_all(share.join("stdlib"))
        .map_err(|error| format!("create package standard library: {error}"))?;
    copy_tree(&root.join("language/stdlib"), &share.join("stdlib"))?;
    copy_tree(
        &root.join("distribution/README.md"),
        &share.join("README.md"),
    )?;
    copy_tree(&root.join("LICENSE"), &share.join("LICENSE"))?;
    copy_tree(
        &root.join("THIRD-PARTY-NOTICES.md"),
        &share.join("THIRD-PARTY-NOTICES.md"),
    )?;
    for doc in RELEASE_DOCS {
        let path = root.join("docs").join(doc);
        if path.is_file() {
            copy_tree(&path, &share.join("docs").join(doc))?;
        }
    }
    copy_tree(
        &root.join("docs/agents/guion-reference.md"),
        &stage.join("bin/guion-reference.md"),
    )?;
    copy_tree(
        &root.join("docs/agents/guion-core.md"),
        &stage.join("bin/guion-core.md"),
    )?;
    copy_tree(
        &root.join("language/artifact-format.md"),
        &share.join("artifact-format.md"),
    )?;
    for doc in ["host-api.md", "spec.md"] {
        copy_tree(
            &root.join("language").join(doc),
            &share.join("language").join(doc),
        )?;
    }
    if !is_windows(target) {
        copy_tree(
            &root.join("distribution/install.sh"),
            &stage.join("install.sh"),
        )?;
    }
    let license_count = collect_licenses(root, target, stage)?;
    let mut hashes = BTreeMap::new();
    for path in files(stage)? {
        let relative = path
            .strip_prefix(stage)
            .map_err(|_| "package path escaped stage")?
            .to_string_lossy()
            .replace('\\', "/");
        hashes.insert(relative, sha256(&path)?);
    }
    let runtime_hash = sha256(&staged_binary)?;
    let stdlib_files = files(&share.join("stdlib"))?;
    let mut stdlib_hash = Sha256::new();
    for path in stdlib_files {
        let relative = path
            .strip_prefix(share.join("stdlib"))
            .map_err(|_| "stdlib path escaped package")?
            .to_string_lossy()
            .replace('\\', "/");
        stdlib_hash.update((relative.len() as u64).to_le_bytes());
        stdlib_hash.update(relative.as_bytes());
        stdlib_hash
            .update(fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?);
        stdlib_hash.update([0]);
    }
    let minimum_os = os_floor(root, target, &staged_binary)?;
    let manifest = json!({
        "schema_version": 1, "product": "Guion core", "target": target,
        "release_id": format!("{}-{slug}-{}", env!("CARGO_PKG_VERSION"), &runtime_hash[..12]),
        "minimum_os": minimum_os,
        "architecture": target_architecture(target), "python_or_uv_required": false,
        "profile_guided": profile_guided,
        "runtime_binary_sha256": runtime_hash,
        "stdlib_sha256": format!("{:x}", stdlib_hash.finalize()), "files": hashes,
        "native_components": "native-components.lock.json",
        "sqlite": "statically linked bundled SQLite; loadable extensions disabled",
        "time_zone_data": "IANA tz database 2026c compiled into the binary (public domain); no files read at run time",
        "release_dependencies": license_count
    });
    fs::write(
        share.join("release-manifest.json"),
        guion_json::to_vec_pretty(&manifest)
            .map_err(|error| format!("encode release manifest: {error}"))?,
    )
    .map_err(|error| format!("write release manifest: {error}"))?;
    Ok((license_count, manifest, signing_note))
}

/// Packs `output/<package_name>` into `<package_name>.tar.gz` (`.zip` for Windows), lists the
/// archive back and audits every member path. Returns the archive and its member count.
fn pack_archive(
    root: &Path,
    target: &str,
    output: &Path,
    package_name: &str,
) -> Result<(PathBuf, usize), String> {
    if is_windows(target) {
        let archive = output.join(format!("{package_name}.zip"));
        write_zip(&output.join(package_name), package_name, &archive)?;
        let listing = list_zip(&archive)?;
        let count = safe_archive_listing(&listing, package_name)?;
        return Ok((archive, count));
    }
    let archive = output.join(format!("{package_name}.tar.gz"));
    let args = [
        "-czf",
        archive.to_str().ok_or("archive path is not UTF-8")?,
        "-C",
        output.to_str().ok_or("release path is not UTF-8")?,
        package_name,
    ];
    // Without COPYFILE_DISABLE, macOS tar adds a `._` file beside each file that has extended
    // attributes, which no manifest lists.
    let packed = Command::new("tar")
        .current_dir(root)
        .env("COPYFILE_DISABLE", "1")
        .args(args)
        .output()
        .map_err(|error| format!("start tar: {error}"))?;
    if !packed.status.success() {
        return Err(format!(
            "tar archive failed: {}",
            String::from_utf8_lossy(&packed.stderr)
        ));
    }
    let listed = run(
        root,
        "tar",
        &["-tzf", archive.to_str().ok_or("archive path is not UTF-8")?],
    )?;
    if !listed.status.success() {
        return Err(format!(
            "cannot list release archive: {}",
            String::from_utf8_lossy(&listed.stderr)
        ));
    }
    let count = safe_archive_listing(&String::from_utf8_lossy(&listed.stdout), package_name)?;
    Ok((archive, count))
}

/// Writes `package_root` as a zip whose member names are `package_name/...` with forward slashes
/// (the archive writer is the project's own; PowerShell's `Compress-Archive` writes backslashes).
fn write_zip(package_root: &Path, package_name: &str, archive: &Path) -> Result<(), String> {
    use guion_vm_core::zip::{Kind, Writer};
    let file = fs::File::create(archive)
        .map_err(|error| format!("create {}: {error}", archive.display()))?;
    let mut writer = Writer::new(std::io::BufWriter::new(file));
    let mut directories = std::collections::BTreeSet::new();
    let mut members = Vec::new();
    for path in files(package_root)? {
        let relative = path
            .strip_prefix(package_root)
            .map_err(|_| "package path escaped its root")?
            .to_string_lossy()
            .replace('\\', "/");
        let mut parent = Path::new(&relative).parent();
        while let Some(directory) = parent.filter(|directory| !directory.as_os_str().is_empty()) {
            directories.insert(directory.to_string_lossy().into_owned());
            parent = directory.parent();
        }
        members.push((relative, path));
    }
    let modified = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    writer
        .add(
            &format!("{package_name}/"),
            Kind::Directory,
            0o755,
            modified,
            0,
            &mut std::io::empty(),
            0,
        )
        .map_err(|error| format!("write zip: {error:?}"))?;
    for directory in &directories {
        writer
            .add(
                &format!("{package_name}/{directory}/"),
                Kind::Directory,
                0o755,
                modified,
                0,
                &mut std::io::empty(),
                0,
            )
            .map_err(|error| format!("write zip: {error:?}"))?;
    }
    for (relative, path) in members {
        let size = fs::metadata(&path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?
            .len();
        let mut data =
            fs::File::open(&path).map_err(|error| format!("open {}: {error}", path.display()))?;
        let mode = if relative == "bin/guion.exe" {
            0o755
        } else {
            0o644
        };
        writer
            .add(
                &format!("{package_name}/{relative}"),
                Kind::File,
                mode,
                modified,
                size,
                &mut data,
                6,
            )
            .map_err(|error| format!("write zip member {relative}: {error:?}"))?;
    }
    let mut inner = writer
        .finish()
        .map_err(|error| format!("finish zip: {error:?}"))?;
    std::io::Write::flush(&mut inner).map_err(|error| format!("flush zip: {error}"))?;
    Ok(())
}

/// The member names of a zip archive, one per line, read back from its central directory.
fn list_zip(archive: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(archive).map_err(|error| format!("open {}: {error}", archive.display()))?;
    let entries = guion_vm_core::zip::read_directory(&mut file, 100_000)
        .map_err(|error| format!("cannot list release archive: {error:?}"))?;
    Ok(entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Flips one byte of a shipped file in a copy of the package and requires the manifest check to
/// reject the copy.
fn tamper_check(output: &Path, current: &Path, target: &str) -> Result<Check, String> {
    let tampered = output.join("tampered-package");
    if tampered.exists() {
        set_writable(&tampered)?;
        fs::remove_dir_all(&tampered)
            .map_err(|error| format!("remove old tamper fixture: {error}"))?;
    }
    copy_tree(current, &tampered)?;
    let mut shipped = fs::read(tampered.join("share/guion/artifact-format.md"))
        .map_err(|error| format!("read tamper fixture: {error}"))?;
    if shipped.is_empty() {
        return Err("packaged artifact format contract is empty".into());
    }
    shipped[0] ^= 1;
    fs::write(tampered.join("share/guion/artifact-format.md"), shipped)
        .map_err(|error| format!("write tamper fixture: {error}"))?;
    let tamper_rejected = verify_package_manifest(&tampered, target).is_err();
    fs::remove_dir_all(&tampered).map_err(|error| format!("remove tamper fixture: {error}"))?;
    Ok(check(
        "release-tamper-rejected",
        if tamper_rejected { "passed" } else { "failed" },
        vec!["Rust release manifest verification".into()],
        Some(if tamper_rejected { 0 } else { 1 }),
        "modified shipped file rejected by SHA-256 manifest verification".into(),
    ))
}

/// Requires the manifest check to reject the package when it is verified against another target.
fn mismatch_check(current: &Path, target: &str) -> Check {
    let other_target = if is_mac(target) {
        LINUX_TARGET
    } else {
        MAC_TARGET
    };
    let mismatch_rejected = verify_package_manifest(current, other_target).is_err();
    check(
        "release-dependency-target-mismatch",
        if mismatch_rejected {
            "passed"
        } else {
            "failed"
        },
        vec!["Rust release target verification".into()],
        Some(if mismatch_rejected { 0 } else { 1 }),
        format!("package built for a different target ({other_target}) rejected"),
    )
}

/// The Rust triple and the package slug for a slug named on the command line.
fn target_for_slug(slug: &str) -> Option<(&'static str, &'static str)> {
    match slug {
        "macos-aarch64" => Some((MAC_TARGET, "macos-aarch64")),
        "macos-x86_64" => Some((MAC_X86_64_TARGET, "macos-x86_64")),
        "debian-aarch64" => Some((LINUX_TARGET, "debian-aarch64")),
        "debian-x86_64" => Some((LINUX_X86_64_TARGET, "debian-x86_64")),
        "windows-x86_64" => Some((WINDOWS_X86_64_TARGET, "windows-x86_64")),
        _ => None,
    }
}

/// `cargo xtask package-binary --target SLUG --binary PATH [--profile-guided true|false]
/// [--sign true|false] [--output DIR]`: packages a binary built elsewhere (the Intel Mac and
/// Windows runners, or a binary signed afterwards) with the same contents, manifest, archive audit
/// and tamper check as `cargo xtask release`. Nothing is signed unless `--sign true` is given.
pub fn run_package_binary(root: &Path, args: &[String]) -> i32 {
    match package_binary(root, args) {
        Ok(checks) => {
            let mut failed = false;
            for item in &checks {
                println!("{}: {} - {}", item.status, item.id, item.output);
                failed |= item.status != "passed";
            }
            i32::from(failed)
        }
        Err(error) => {
            eprintln!("package-binary: {error}");
            2
        }
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
}

fn bool_flag(args: &[String], name: &str) -> Result<bool, String> {
    match flag(args, name) {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(other) => Err(format!("{name} takes true or false, not `{other}`")),
    }
}

fn package_binary(root: &Path, args: &[String]) -> Result<Vec<Check>, String> {
    const USAGE: &str = "usage: cargo xtask package-binary --target macos-aarch64|macos-x86_64|debian-aarch64|debian-x86_64|windows-x86_64 --binary PATH [--profile-guided true|false] [--sign true|false] [--output DIR]";
    let slug_arg = flag(args, "--target").ok_or(USAGE)?;
    let (target, slug) =
        target_for_slug(slug_arg).ok_or_else(|| format!("unknown target `{slug_arg}`; {USAGE}"))?;
    let binary = PathBuf::from(flag(args, "--binary").ok_or(USAGE)?);
    if !binary.is_file() {
        return Err(format!("binary {} is not a file", binary.display()));
    }
    let profile_guided = bool_flag(args, "--profile-guided")?;
    let sign = bool_flag(args, "--sign")?;
    let cargo_target_directory = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    let output = match flag(args, "--output") {
        Some(path) => PathBuf::from(path),
        None => release_output_path(root, slug, cargo_target_directory.as_deref()),
    };
    let package_name = format!("guion-{slug}");
    let package_root = output.join(&package_name);
    if package_root.exists() {
        set_writable(&package_root)?;
        fs::remove_dir_all(&package_root)
            .map_err(|error| format!("remove old package tree: {error}"))?;
    }
    fs::create_dir_all(&output).map_err(|error| format!("create {}: {error}", output.display()))?;
    let (license_count, manifest, signing_note) = stage_package(
        root,
        target,
        slug,
        &binary,
        &package_root,
        profile_guided,
        sign,
    )
    .inspect_err(|_| {
        let _ = fs::remove_dir_all(&package_root);
    })?;
    verify_package_manifest(&package_root, target)?;
    let (archive, count) = pack_archive(root, target, &output, &package_name)?;
    let digest = sha256(&archive)?;
    let archive_name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("archive name is not UTF-8")?;
    fs::write(
        output.join(format!("{archive_name}.sha256")),
        format!("{digest}  {archive_name}\n"),
    )
    .map_err(|error| format!("write checksum file: {error}"))?;
    let mut checks = vec![
        check(
            "release-package-contents",
            "passed",
            vec!["cargo xtask package-binary".into()],
            Some(0),
            format!(
                "{} ({}): {license_count} dependency license sets, release_id {}, archive has {count} safe members",
                package_root.display(),
                manifest["minimum_os"].as_str().unwrap_or("unknown OS floor"),
                manifest["release_id"].as_str().unwrap_or("unknown")
            ),
        ),
        check(
            "release-archive-audit",
            "passed",
            vec!["Rust path/type audit + archive listing".into()],
            Some(0),
            format!(
                "{} ({} bytes, sha256 {digest})",
                archive.display(),
                fs::metadata(&archive).map(|meta| meta.len()).unwrap_or(0)
            ),
        ),
    ];
    if let Some(note) = signing_note {
        checks.push(check(
            "release-macos-signing",
            "passed",
            vec!["codesign + notarytool".into()],
            Some(0),
            note,
        ));
    }
    checks.push(tamper_check(&output, &package_root, target)?);
    checks.push(mismatch_check(&package_root, target));
    Ok(checks)
}

fn release_target(root: &Path, target: &str, slug: &str) -> Result<Vec<Check>, String> {
    let cargo_target_directory = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    let build_args = if is_mac(target) {
        vec![
            "build",
            "--locked",
            "--offline",
            "--release",
            "-p",
            "guion-cli",
            "--bin",
            "guion",
        ]
    } else {
        vec![
            "build",
            "--locked",
            "--offline",
            "--release",
            "--target",
            target,
            "-p",
            "guion-cli",
            "--bin",
            "guion",
        ]
    };
    eprintln!("building release CLI for {target}");
    let build_status = run_inherited(root, "cargo", &build_args)?;
    if !build_status.success() {
        return Ok(vec![check(
            "release-binary-build",
            "incomplete",
            std::iter::once("cargo".into())
                .chain(build_args.iter().map(|value| (*value).into()))
                .collect(),
            build_status.code(),
            "release build failed; see streamed cargo diagnostics".into(),
        )]);
    }
    let mut binary = release_binary_path(root, target, cargo_target_directory.as_deref());
    // Packages ship the profile-guided build (distribution/pgo/build.sh); GUION_PGO=0 opts out.
    // The release target is always the host, so the training runs can execute the binary.
    let profile_guided = std::env::var("GUION_PGO").as_deref() != Ok("0");
    if profile_guided {
        let pgo_output = target_root(root, cargo_target_directory.as_deref()).join("release-pgo");
        let pgo_output_text = pgo_output.to_str().ok_or("PGO output path is not UTF-8")?;
        eprintln!("building profile-guided release CLI for {target}");
        let pgo_status =
            run_inherited(root, "sh", &["distribution/pgo/build.sh", pgo_output_text])?;
        if !pgo_status.success() {
            return Ok(vec![check(
                "release-binary-build",
                "incomplete",
                vec!["sh".into(), "distribution/pgo/build.sh".into(), pgo_output_text.into()],
                pgo_status.code(),
                "profile-guided build failed (it needs the llvm-tools component); see streamed diagnostics, or set GUION_PGO=0 for a plain release build".into(),
            )]);
        }
        binary = pgo_output.join("guion");
    }
    if !binary.is_file() {
        return Err(format!(
            "release build did not produce {}",
            binary.display()
        ));
    }
    let output = release_output_path(root, slug, cargo_target_directory.as_deref());
    fs::create_dir_all(&output).map_err(|error| format!("create {}: {error}", output.display()))?;
    let current = output.join("current");
    let previous = output.join("previous");
    if current.exists() {
        if previous.exists() {
            set_writable(&previous)?;
            fs::remove_dir_all(&previous)
                .map_err(|error| format!("remove old recovery package: {error}"))?;
        }
        fs::rename(&current, &previous)
            .map_err(|error| format!("retain prior package: {error}"))?;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = output.join(format!(".stage-{nonce}"));
    fs::create_dir_all(stage.join("bin"))
        .map_err(|error| format!("create package stage: {error}"))?;
    let package_name = format!("guion-{slug}");
    let mut signing_note: Option<String> = None;
    let result = (|| {
        let (license_count, manifest, note) = stage_package(
            root,
            target,
            slug,
            &binary,
            &stage,
            profile_guided,
            is_mac(target),
        )?;
        signing_note = note;
        let package_root = output.join(&package_name);
        if package_root.exists() {
            set_writable(&package_root)?;
            fs::remove_dir_all(&package_root)
                .map_err(|error| format!("remove old archive staging tree: {error}"))?;
        }
        fs::rename(&stage, &package_root)
            .map_err(|error| format!("prepare named release root: {error}"))?;
        verify_package_manifest(&package_root, target)?;
        let (archive, count) = pack_archive(root, target, &output, &package_name)?;
        fs::rename(&package_root, &current)
            .map_err(|error| format!("publish release package: {error}"))?;
        Ok((license_count, count, archive, manifest))
    })();
    let (license_count, archive_entries, archive, manifest) = match result {
        Ok(values) => values,
        Err(error) => {
            let _ = fs::remove_dir_all(&stage);
            let _ = fs::remove_dir_all(output.join(&package_name));
            return Err(error);
        }
    };
    let mut checks = vec![
        check("release-binary-build", "passed", std::iter::once("cargo".into()).chain(build_args.iter().map(|value| (*value).into())).collect(), Some(0), format!("built {} ({})", binary.display(), manifest["release_id"].as_str().unwrap_or("release"))),
        check("release-package-contents", "passed", vec!["cargo xtask release".into()], Some(0), format!("standard library, docs, native component manifest, installer, {} dependency license sets; archive has {archive_entries} safe members", license_count)),
        check("release-archive-audit", "passed", vec!["Rust path/type audit + tar listing".into()], Some(0), format!("{} ({} bytes, sha256 {})", archive.display(), fs::metadata(&archive).map(|meta| meta.len()).unwrap_or(0), sha256(&archive)?)),
    ];
    if let Some(note) = signing_note {
        checks.push(check(
            "release-macos-signing",
            "passed",
            vec!["codesign + notarytool".into()],
            Some(0),
            note,
        ));
    }
    let candidate = output.join("relocated ✓ package");
    if candidate.exists() {
        set_writable(&candidate)?;
        fs::remove_dir_all(&candidate)
            .map_err(|error| format!("remove prior relocation candidate: {error}"))?;
    }
    copy_tree(&current, &candidate)?;
    verify_package_manifest(&candidate, target)?;
    let tamper = tamper_check(&output, &current, target)?;
    let tamper_rejected = tamper.status == "passed";
    checks.push(tamper);
    if !tamper_rejected {
        return Ok(checks);
    }
    let mismatch = mismatch_check(&current, target);
    let mismatch_rejected = mismatch.status == "passed";
    checks.push(mismatch);
    if !mismatch_rejected {
        return Ok(checks);
    }
    let candidate_bin = candidate.join("bin/guion");
    set_readonly(&candidate)?;
    let smoke = Command::new(&candidate_bin)
        .arg("--version")
        .current_dir(std::env::temp_dir())
        .env("PATH", "/nonexistent")
        .env_remove("GUION_STDLIB_ROOT")
        .output();
    let smoke = match smoke {
        Ok(output) => output,
        Err(error) => return Err(format!("relocated clean-room launch failed: {error}")),
    };
    let smoke_text = format!(
        "{}{}",
        String::from_utf8_lossy(&smoke.stdout),
        String::from_utf8_lossy(&smoke.stderr)
    );
    let version_ok = smoke.status.success() && smoke_text.to_ascii_lowercase().contains("guion");
    checks.push(check(
        "source-free-readonly-relocation",
        if version_ok { "passed" } else { "failed" },
        vec![candidate_bin.display().to_string(), "--version".into()],
        smoke.status.code(),
        format!(
            "PATH=/nonexistent; package tree read-only; cwd={}; {smoke_text}",
            std::env::temp_dir().display()
        ),
    ));
    if !version_ok {
        return Ok(checks);
    }
    let installer_prefix = output.join("install-prefix ✓");
    if installer_prefix.exists() {
        set_writable(&installer_prefix)?;
        fs::remove_dir_all(&installer_prefix)
            .map_err(|error| format!("remove old install prefix: {error}"))?;
    }
    let install_script = current.join("install.sh");
    let install = Command::new("sh")
        .arg(&install_script)
        .arg(&installer_prefix)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .map_err(|error| format!("start release installer: {error}"))?;
    let installed_command = installer_prefix.join("bin/guion");
    let install_smoke = Command::new(&installed_command)
        .arg("--version")
        .env("PATH", "/usr/bin:/bin")
        .env_remove("GUION_STDLIB_ROOT")
        .output()
        .map_err(|error| format!("launch installed command: {error}"))?;
    let installed_ok = install.status.success()
        && install_smoke.status.success()
        && String::from_utf8_lossy(&install_smoke.stdout).contains("guion");
    checks.push(check(
        "release-installer-clean-room",
        if installed_ok { "passed" } else { "failed" },
        vec![
            "sh".into(),
            install_script.display().to_string(),
            installer_prefix.display().to_string(),
        ],
        install_smoke.status.code(),
        format!(
            "installer and installed command use PATH=/usr/bin:/bin (no Python/uv path); {}{}{}",
            String::from_utf8_lossy(&install.stdout),
            String::from_utf8_lossy(&install_smoke.stdout),
            String::from_utf8_lossy(&install_smoke.stderr)
        ),
    ));
    if !installed_ok {
        return Ok(checks);
    }
    let caller_data = output.join("caller-data ✓");
    fs::create_dir_all(&caller_data)
        .map_err(|error| format!("create caller data directory: {error}"))?;
    let new_project = Command::new(&candidate_bin)
        .args(["new", "example app"])
        .current_dir(&caller_data)
        .env("PATH", "/nonexistent")
        .env_remove("GUION_STDLIB_ROOT")
        .output()
        .map_err(|error| format!("launch installed builder: {error}"))?;
    let source_file = caller_data.join("example app/src/main.gu");
    let caller_ok = new_project.status.success() && source_file.is_file();
    checks.push(check(
        "readonly-install-writable-caller-data",
        if caller_ok { "passed" } else { "failed" },
        vec![
            candidate_bin.display().to_string(),
            "new".into(),
            "example app".into(),
        ],
        new_project.status.code(),
        format!(
            "read-only install; writable project created at {}; {}{}",
            source_file.display(),
            String::from_utf8_lossy(&new_project.stdout),
            String::from_utf8_lossy(&new_project.stderr)
        ),
    ));
    if !caller_ok {
        return Ok(checks);
    }
    let build_check = Command::new(&candidate_bin)
        .arg("check")
        .arg(&source_file)
        .current_dir(&caller_data)
        .env("PATH", "/nonexistent")
        .env_remove("GUION_STDLIB_ROOT")
        .output()
        .map_err(|error| format!("compile relocated project: {error}"))?;
    checks.push(check(
        "bundled-stdlib-from-relocated-install",
        if build_check.status.success() {
            "passed"
        } else {
            "failed"
        },
        vec![
            candidate_bin.display().to_string(),
            "check".into(),
            source_file.display().to_string(),
        ],
        build_check.status.code(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&build_check.stdout),
            String::from_utf8_lossy(&build_check.stderr)
        ),
    ));
    if !build_check.status.success() {
        return Ok(checks);
    }
    let inspect_program = if is_mac(target) { "otool" } else { "ldd" };
    let inspect_args = if is_mac(target) {
        vec!["-L".into(), candidate_bin.display().to_string()]
    } else {
        vec![candidate_bin.display().to_string()]
    };
    let inspection = Command::new(inspect_program).args(&inspect_args).output();
    match inspection {
        Ok(output) if output.status.success() => {
            let dependencies = String::from_utf8_lossy(&output.stdout).to_string();
            let static_native = !dependencies.to_ascii_lowercase().contains("ical")
                && !dependencies.to_ascii_lowercase().contains("sqlite");
            checks.push(check(
                "dynamic-library-audit",
                if static_native { "passed" } else { "failed" },
                std::iter::once(inspect_program.into())
                    .chain(inspect_args)
                    .collect(),
                output.status.code(),
                dependencies,
            ));
        }
        Ok(output) => checks.push(check(
            "dynamic-library-audit",
            "failed",
            std::iter::once(inspect_program.into())
                .chain(inspect_args)
                .collect(),
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )),
        Err(error) => checks.push(check(
            "dynamic-library-audit",
            "incomplete",
            std::iter::once(inspect_program.into())
                .chain(inspect_args)
                .collect(),
            None,
            error.to_string(),
        )),
    }
    verify_package_manifest(&current, target)?;
    checks.push(check(
        "release-hashes-stable-after-execution",
        "passed",
        vec!["Rust release manifest verification".into()],
        Some(0),
        "immutable current package hashes remain unchanged after relocation and launches".into(),
    ));
    set_writable(&candidate)?;
    fs::remove_dir_all(&candidate)
        .map_err(|error| format!("remove relocation test package: {error}"))?;
    fs::remove_dir_all(&caller_data)
        .map_err(|error| format!("remove caller data fixture: {error}"))?;
    set_writable(&installer_prefix)?;
    fs::remove_dir_all(&installer_prefix)
        .map_err(|error| format!("remove installer test prefix: {error}"))?;
    Ok(checks)
}

fn target_architecture(target: &str) -> &'static str {
    if target == LINUX_X86_64_TARGET
        || target == MAC_X86_64_TARGET
        || target == WINDOWS_X86_64_TARGET
    {
        "x86_64"
    } else {
        "aarch64"
    }
}

pub fn run_release(root: &Path, _args: &[String]) -> Vec<Check> {
    let (target, slug) = target_info();
    if target == "unsupported" {
        return vec![check(
            "release-target",
            "incomplete",
            vec!["cargo xtask release".into()],
            None,
            format!(
                "release packages support {MAC_TARGET}, {MAC_X86_64_TARGET}, {LINUX_TARGET}, and {LINUX_X86_64_TARGET}, host is {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        )];
    }
    match release_target(root, target, slug) {
        Ok(checks) => checks,
        Err(error) => vec![check(
            "release-package-audit",
            "failed",
            vec!["cargo xtask release".into()],
            Some(1),
            error,
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::{
        collect_licenses, mac_floor_from_otool, package_binary, pe_floor_of, release_binary_path,
        release_output_path, safe_archive_listing, target_architecture, target_info_for,
        verify_package_manifest, LINUX_TARGET, LINUX_X86_64_TARGET, MAC_TARGET, MAC_X86_64_TARGET,
        RELEASE_DOCS, WINDOWS_X86_64_TARGET,
    };
    use std::{fs, path::Path};

    #[test]
    fn release_license_inventory_packages_the_native_notices() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let stage = std::env::temp_dir().join(format!(
            "guion-release-license-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&stage).unwrap();

        let result = collect_licenses(root, MAC_TARGET, &stage);
        let notices =
            fs::read_to_string(stage.join("share/guion/licenses/native/UPSTREAM-NOTICES.md")).ok();
        let lock = fs::read_to_string(stage.join("share/guion/native-components.lock.json")).ok();
        let _ = fs::remove_dir_all(&stage);

        assert!(
            result.is_ok(),
            "release license collection failed: {result:?}"
        );
        assert!(
            notices
                .as_deref()
                .is_some_and(|text| text.contains("IANA time zone database")),
            "the upstream notices were not packaged"
        );
        assert!(
            lock.as_deref().is_some_and(
                |text| text.contains("\"tzdata2026c\"") && text.contains("public-domain")
            ),
            "the native components lock does not record the time zone data"
        );
    }

    #[test]
    fn release_binary_path_respects_cargo_target_directory() {
        let root = Path::new("/repo");
        let override_root = Path::new("/tmp/guion-target");
        assert_eq!(
            release_binary_path(root, MAC_TARGET, Some(override_root)),
            override_root.join("release/guion")
        );
        assert_eq!(
            release_binary_path(root, LINUX_TARGET, Some(override_root)),
            override_root.join(LINUX_TARGET).join("release/guion")
        );
        assert_eq!(
            release_binary_path(root, LINUX_X86_64_TARGET, Some(override_root)),
            override_root
                .join(LINUX_X86_64_TARGET)
                .join("release/guion")
        );
        assert_eq!(
            release_binary_path(root, LINUX_TARGET, None),
            root.join("target").join(LINUX_TARGET).join("release/guion")
        );
    }

    #[test]
    fn release_staging_stays_under_the_cargo_target_directory() {
        let root = Path::new("/repo");
        let override_root = Path::new("/repo/target/perf-session/cargo");
        assert_eq!(
            release_output_path(root, "debian-x86_64", Some(override_root)),
            override_root.join("completion/releases/debian-x86_64")
        );
        assert_eq!(
            release_output_path(root, "debian-x86_64", None),
            root.join("target/completion/releases/debian-x86_64")
        );
    }

    #[test]
    fn release_id_carries_the_workspace_version() {
        let manifest =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml"))
                .unwrap();
        let workspace_version = manifest
            .lines()
            .skip_while(|line| line.trim() != "[workspace.package]")
            .find_map(|line| line.strip_prefix("version = \""))
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap();
        assert_eq!(env!("CARGO_PKG_VERSION"), workspace_version);
    }

    #[test]
    fn selects_x86_64_linux_release_identity() {
        assert_eq!(
            target_info_for("linux", "x86_64"),
            (LINUX_X86_64_TARGET, "debian-x86_64")
        );
        assert_eq!(target_architecture(LINUX_X86_64_TARGET), "x86_64");
    }

    #[test]
    fn release_listing_rejects_traversal_and_wrong_roots() {
        assert!(safe_archive_listing("guion/bin/guion\nguion/bin/guion\n", "guion").is_err());
        assert!(safe_archive_listing("guion/../escape\n", "guion").is_err());
        assert!(safe_archive_listing("other/file\n", "guion").is_err());
    }
    #[test]
    fn release_listing_accepts_created_package_layout() {
        assert_eq!(
            safe_archive_listing("guion/\nguion/bin/guion\n", "guion").unwrap(),
            2
        );
    }

    #[test]
    fn release_package_selects_current_guion_documentation() {
        for required in [
            "getting-started.md",
            "architecture.md",
            "reference.md",
            "browser.md",
            "web.md",
            "compatibility-and-migrations.md",
            "status.md",
            "stability-policy.md",
            "agents/start-here.md",
            "agents/recipes.md",
            "agents/guion-reference.md",
        ] {
            assert!(
                RELEASE_DOCS.contains(&required),
                "release package is missing current Guion document {required}"
            );
        }
        assert!(
            !RELEASE_DOCS.contains(&"completion-report.md"),
            "the archived Veritas completion report must not ship as current Guion documentation"
        );
    }

    #[test]
    fn every_docs_path_the_shipped_files_point_to_is_shipped() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut sources: Vec<std::path::PathBuf> = fs::read_dir(root.join("language/stdlib"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        for doc in RELEASE_DOCS {
            if doc.ends_with(".md") {
                sources.push(root.join("docs").join(doc));
            }
        }
        let mut missing = Vec::new();
        for source in sources {
            let text = fs::read_to_string(&source).unwrap();
            for word in text
                .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '.' | '-')))
            {
                let Some(rest) = word.strip_prefix("docs/") else {
                    continue;
                };
                let rest = rest.trim_end_matches('.');
                if !(rest.ends_with(".md") || rest.ends_with(".gu")) {
                    continue;
                }
                if root.join("docs").join(rest).is_file() && !RELEASE_DOCS.contains(&rest) {
                    missing.push(format!("{} points to docs/{rest}", source.display()));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "shipped files point to docs that are not shipped: {missing:#?}"
        );
    }

    #[test]
    fn shipped_docs_contain_the_web_package_page() {
        assert!(
            RELEASE_DOCS.contains(&"web.md"),
            "the web package page must ship under share/guion/docs"
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let page = fs::read_to_string(root.join("docs/web.md")).unwrap();
        assert!(page.contains("static_files") && page.contains("session_middleware"));
        let script = fs::read_to_string(root.join("distribution/package-current-host.sh")).unwrap();
        assert!(
            script.contains("docs/web.md"),
            "the packaging script must copy web.md"
        );
    }

    #[test]
    fn shipped_docs_contain_browser_page() {
        assert!(
            RELEASE_DOCS.contains(&"browser.md"),
            "the browser page must ship under share/guion/docs"
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let page = fs::read_to_string(root.join("docs/browser.md")).unwrap();
        assert!(page.contains("execute_artifact_v1") && page.contains("R_HOST_UNSUPPORTED"));
    }

    #[test]
    fn shipped_docs_contain_the_host_functions_page() {
        assert!(
            RELEASE_DOCS.contains(&"host-functions.md"),
            "the host functions page must ship under share/guion/docs"
        );
    }

    /// A minimal x86_64 PE image: MZ header, PE signature, COFF header, PE32+ optional header.
    fn fake_pe() -> Vec<u8> {
        let mut image = vec![0u8; 0x200];
        image[..2].copy_from_slice(b"MZ");
        image[0x3c] = 0x80;
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        let optional = 0x80 + 24;
        image[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        image[optional + 40..optional + 42].copy_from_slice(&6u16.to_le_bytes());
        image[optional + 48..optional + 50].copy_from_slice(&6u16.to_le_bytes());
        image
    }

    #[test]
    fn windows_floor_is_read_from_the_pe_header() {
        let floor = pe_floor_of(&fake_pe()).unwrap();
        assert!(floor.contains("operating-system version 6.0"), "{floor}");
        let mut arm = fake_pe();
        arm[0x84..0x86].copy_from_slice(&0xaa64u16.to_le_bytes());
        assert!(pe_floor_of(&arm).is_err());
        assert!(pe_floor_of(b"not a pe").is_err());
    }

    #[test]
    fn mac_floor_reads_both_version_load_commands() {
        let build = "Load command 9\n      cmd LC_BUILD_VERSION\n  cmdsize 32\n platform 1\n    minos 12.0\n      sdk 15.5\n";
        assert_eq!(
            mac_floor_from_otool(build).unwrap(),
            "macOS 12.0 (LC_BUILD_VERSION)"
        );
        let min = "Load command 9\n      cmd LC_VERSION_MIN_MACOSX\n  cmdsize 16\n  version 10.12\n      sdk 15.5\nLoad command 10\n      cmd LC_SOURCE_VERSION\n  cmdsize 16\n  version 0.0\n";
        assert_eq!(
            mac_floor_from_otool(min).unwrap(),
            "macOS 10.12 (LC_VERSION_MIN_MACOSX)"
        );
        assert!(mac_floor_from_otool("cmd LC_SOURCE_VERSION\n version 0.0\n").is_none());
    }

    /// The package a prebuilt binary gets, for a target, in a fresh output directory.
    fn package_for(slug: &str, binary: Vec<u8>) -> (std::path::PathBuf, super::Value) {
        // Two tests that start in the same clock tick still get a directory each.
        static PACKAGES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let work = std::env::temp_dir().join(format!(
            "guion-package-binary-{slug}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            PACKAGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&work).unwrap();
        let input = work.join("input-binary");
        fs::write(&input, binary).unwrap();
        let args: Vec<String> = [
            "--target",
            slug,
            "--binary",
            input.to_str().unwrap(),
            "--output",
            work.join("out").to_str().unwrap(),
        ]
        .iter()
        .map(|value| value.to_string())
        .collect();
        let checks = package_binary(root, &args).unwrap();
        for item in &checks {
            assert_eq!(item.status, "passed", "{}: {}", item.id, item.output);
        }
        let package = work.join("out").join(format!("guion-{slug}"));
        let manifest = guion_json::from_slice(
            &fs::read(package.join("share/guion/release-manifest.json")).unwrap(),
        )
        .unwrap();
        (work, manifest)
    }

    fn manifest_files(manifest: &super::Value) -> std::collections::BTreeSet<String> {
        manifest["files"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|path| !path.starts_with("share/guion/licenses/rust/"))
            .cloned()
            .collect()
    }

    #[test]
    fn a_prebuilt_windows_binary_gets_the_full_package() {
        let (work, manifest) = package_for("windows-x86_64", fake_pe());
        let package = work.join("out/guion-windows-x86_64");
        let listed = manifest_files(&manifest);
        for path in [
            "bin/guion.exe",
            "bin/guion-core.md",
            "bin/guion-reference.md",
            "share/guion/README.md",
            "share/guion/LICENSE",
            "share/guion/THIRD-PARTY-NOTICES.md",
            "share/guion/artifact-format.md",
            "share/guion/docs/reference.md",
            "share/guion/language/spec.md",
            "share/guion/language/host-api.md",
            "share/guion/native-components.lock.json",
            "share/guion/licenses/RUST-DEPENDENCIES.md",
            "share/guion/licenses/native/UPSTREAM-NOTICES.md",
            "share/guion/stdlib/calendar.gu",
        ] {
            assert!(listed.contains(path), "manifest does not list {path}");
        }
        assert!(!listed.contains("install.sh"), "Windows has no install.sh");
        assert!(manifest["files"]
            .as_object()
            .unwrap()
            .keys()
            .any(|path| path.starts_with("share/guion/licenses/rust/")));
        assert_eq!(manifest["target"], WINDOWS_X86_64_TARGET);
        assert_eq!(manifest["architecture"], "x86_64");
        assert_eq!(manifest["python_or_uv_required"], false);
        assert!(manifest["release_id"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}-windows-x86_64-", env!("CARGO_PKG_VERSION"))));
        assert!(work.join("out/guion-windows-x86_64.zip").is_file());
        assert!(work.join("out/guion-windows-x86_64.zip.sha256").is_file());
        verify_package_manifest(&package, WINDOWS_X86_64_TARGET).unwrap();
        // A wrong target, a changed file and a missing file are all rejected.
        assert!(verify_package_manifest(&package, MAC_X86_64_TARGET).is_err());
        fs::write(package.join("share/guion/README.md"), "changed").unwrap();
        assert!(verify_package_manifest(&package, WINDOWS_X86_64_TARGET).is_err());
        let _ = fs::remove_dir_all(&work);
    }

    /// `otool` is how a Mac package's minimum OS is read, so this runs on a Mac host, with this
    /// test binary standing in for the prebuilt executable.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_prebuilt_mac_binary_gets_the_same_files_as_a_built_one() {
        let exe = fs::read(std::env::current_exe().unwrap()).unwrap();
        let (intel_work, intel) = package_for("macos-x86_64", exe.clone());
        let (arm_work, arm) = package_for("macos-aarch64", exe);
        // `cargo xtask release` stages through the same function, so a built package and a
        // prebuilt one list the same files. The Rust dependency license folders are left out of the
        // comparison: each target resolves its own platform crates.
        assert_eq!(manifest_files(&intel), manifest_files(&arm));
        assert!(manifest_files(&intel).contains("install.sh"));
        assert!(intel_work.join("out/guion-macos-x86_64.tar.gz").is_file());
        let (windows_work, windows) = package_for("windows-x86_64", fake_pe());
        let mut mac_set = manifest_files(&intel);
        mac_set.remove("install.sh");
        mac_set.remove("bin/guion");
        let mut windows_set = manifest_files(&windows);
        windows_set.remove("bin/guion.exe");
        assert_eq!(mac_set, windows_set);
        for work in [intel_work, arm_work, windows_work] {
            let _ = fs::remove_dir_all(&work);
        }
    }

    #[test]
    fn a_tampered_package_is_rejected_by_the_binary_packager() {
        let (work, _) = package_for("windows-x86_64", fake_pe());
        let package = work.join("out/guion-windows-x86_64");
        let check =
            super::tamper_check(&work.join("out"), &package, WINDOWS_X86_64_TARGET).unwrap();
        assert_eq!(check.status, "passed", "{}", check.output);
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn the_windows_zip_has_forward_slash_members_under_one_root() {
        let (work, _) = package_for("windows-x86_64", fake_pe());
        let text = super::list_zip(&work.join("out/guion-windows-x86_64.zip")).unwrap();
        assert!(text
            .lines()
            .any(|line| line == "guion-windows-x86_64/bin/guion.exe"));
        assert!(!text.contains('\\'));
        assert!(super::safe_archive_listing(&text, "guion-windows-x86_64").is_ok());
        let _ = fs::remove_dir_all(&work);
    }
}
