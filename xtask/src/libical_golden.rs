//! `cargo xtask libical-golden`: records what libical 4.0.5 answers through Guion's `resolve_local`
//! and `calendar_parse` into `crates/runtime/tests/fixtures/libical-golden/`, the contract its
//! replacement is held to. It runs only while libical is still in the tree.

use std::path::Path;
use std::process::Command;

pub fn run(root: &Path, _args: &[String]) -> i32 {
    match capture(root) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("libical-golden: {error}");
            1
        }
    }
}

fn capture(root: &Path) -> Result<(), String> {
    crate::tz_data::fetch(root)?;
    let archive = root.join("native/vendor/libical-4.0.5.tar.gz");
    if !archive.exists() {
        return Err("libical is no longer in the tree; the capture cannot be repeated".into());
    }
    let source = root.join("target/libical-golden-src");
    std::fs::create_dir_all(&source).map_err(|error| error.to_string())?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&source)
        .status()
        .map_err(|error| format!("tar: {error}"))?;
    if !status.success() {
        return Err("could not extract the libical archive".into());
    }
    let out = root.join("crates/runtime/tests/fixtures/libical-golden");
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "run",
            "--release",
            "-p",
            "guion-runtime",
            "--example",
            "libical_golden",
            "--",
        ])
        .arg(crate::tz_data::tzdata_dir(root))
        .arg(source.join("libical-4.0.5"))
        .arg(root.join("crates/runtime/tests"))
        .arg(&out)
        .status()
        .map_err(|error| format!("cargo: {error}"))?;
    if !status.success() {
        return Err("the capture program failed".into());
    }
    Ok(())
}
