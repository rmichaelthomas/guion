//! `cargo xtask tz-data`: fetches the pinned IANA time zone database release (checking each archive
//! against a recorded SHA-256), compiles it with Guion's own reader of the `zic` source format, and
//! writes the tables `crates/tz` compiles in.
//!
//! Sources, pinned to release 2026c (both in the public domain):
//!   - https://data.iana.org/time-zones/releases/tzdata2026c.tar.gz (the rules)
//!   - https://data.iana.org/time-zones/releases/tzcode2026c.tar.gz (reference `zic`, used only by
//!     the verification script to check the tables; never shipped)
//!
//! Usage: `cargo xtask tz-data [fetch|generate|check]` (default `generate`, which fetches first).

use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The IANA release everything is pinned to.
pub const TZDB_VERSION: &str = "2026c";

pub struct Source {
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    /// Directory (under inputs/) the archive is extracted into.
    pub extract: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        file: "tzdata2026c.tar.gz",
        url: "https://data.iana.org/time-zones/releases/tzdata2026c.tar.gz",
        sha256: "e4a178a4477f3d0ea77cc31828ff72aa38feff8d61aa13e7e99e142e9d902be4",
        extract: "tzdata",
    },
    Source {
        file: "tzcode2026c.tar.gz",
        url: "https://data.iana.org/time-zones/releases/tzcode2026c.tar.gz",
        sha256: "b1cffc3ace4c4c7cd0efba2f7add86ec3d0b79da48bcf03582671fd3c8feace8",
        extract: "tzcode",
    },
];

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("generate");
    let result = match mode {
        "fetch" => fetch(root),
        other => Err(format!(
            "unknown mode `{other}`; use fetch, generate or check"
        )),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("tz-data: {error}");
            1
        }
    }
}

pub fn inputs_dir(root: &Path) -> PathBuf {
    root.join("crates/tz/inputs")
}

/// The extracted rules of the pinned release.
pub fn tzdata_dir(root: &Path) -> PathBuf {
    inputs_dir(root).join("tzdata")
}

/// The extracted reference code of the pinned release.
pub fn tzcode_dir(root: &Path) -> PathBuf {
    inputs_dir(root).join("tzcode")
}

/// Downloads any missing archive, checks each against its SHA-256 and extracts it.
pub fn fetch(root: &Path) -> Result<(), String> {
    let inputs = inputs_dir(root);
    fs::create_dir_all(&inputs).map_err(|error| error.to_string())?;
    for source in SOURCES {
        let path = inputs.join(source.file);
        if !path.exists() {
            eprintln!("downloading {}", source.url);
            let status = Command::new("curl")
                .args(["-fsSL", "--retry", "3", "-o"])
                .arg(&path)
                .arg(source.url)
                .status()
                .map_err(|error| format!("curl: {error}"))?;
            if !status.success() {
                return Err(format!("could not download {}", source.url));
            }
        }
        let bytes = fs::read(&path).map_err(|error| error.to_string())?;
        let digest = sha256_hex(&bytes);
        if digest != source.sha256 {
            return Err(format!(
                "{} has SHA-256 {digest}, expected {}",
                source.file, source.sha256
            ));
        }
        let target = inputs.join(source.extract);
        let marker = target.join(".extracted");
        if !marker.exists() {
            fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            let status = Command::new("tar")
                .arg("-xzf")
                .arg(&path)
                .arg("-C")
                .arg(&target)
                .status()
                .map_err(|error| format!("tar: {error}"))?;
            if !status.success() {
                return Err(format!("could not extract {}", source.file));
            }
            fs::write(&marker, source.sha256).map_err(|error| error.to_string())?;
        }
    }
    let version = fs::read_to_string(tzdata_dir(root).join("version"))
        .map_err(|error| format!("tzdata version file: {error}"))?;
    if version.trim() != TZDB_VERSION {
        return Err(format!(
            "tzdata archive reports version {}, expected {TZDB_VERSION}",
            version.trim()
        ));
    }
    Ok(())
}
