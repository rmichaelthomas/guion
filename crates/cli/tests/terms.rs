//! `guion terms`: terms written by a data owner, checked against what a program can do. The
//! checking itself is the `terms` package's; these tests drive the command end to end, always
//! from a directory outside any project, so the embedded checker cannot lean on the checkout.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/terms")
}

fn fixture(name: &str) -> String {
    fixtures().join(name).to_string_lossy().into_owned()
}

/// A scratch directory outside the repository, removed when dropped.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("guion-terms-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn guion(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .current_dir(&self.dir)
            .env("GUION_NO_PROMPT", "1")
            .env_remove("GUION_STDLIB_ROOT")
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> guion_json::Value {
    guion_json::from_str(&stdout(output)).unwrap_or_else(|error| {
        panic!("not JSON ({error}): {}\n{}", stdout(output), stderr(output))
    })
}

fn outcomes(result: &guion_json::Value, kind: &str) -> Vec<String> {
    result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["sink"]["kind"] == kind)
        .map(|finding| finding["outcome"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_literal_host_the_terms_permit_passes() {
    let scratch = Scratch::new("permit");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &fixture("permit_records.toml"),
        &fixture("fetch_literal.gu"),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let result = json(&output);
    assert_eq!(outcomes(&result, "network.http"), ["permitted"]);
    let finding = &result["findings"].as_array().unwrap()[0];
    assert_eq!(finding["sink"]["target"], "records.example.org");
    assert_eq!(finding["sink"]["computed"], false);
    assert_eq!(finding["rule"]["because"], "The system of record we chose.");
    assert_eq!(result["subject"]["kind"], "guion");
    assert_eq!(result["subject"]["name"], "fetch_literal.gu");
    assert_eq!(result["guion_version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn a_literal_host_the_terms_do_not_permit_fails() {
    let scratch = Scratch::new("no-permit");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("permit_other.toml"),
        &fixture("fetch_literal.gu"),
    ]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Not covered (1)"), "{text}");
    assert!(
        text.contains("unlabelled data reaches network.http records.example.org"),
        "{text}"
    );
    assert!(text.contains("Unsigned."), "{text}");
}

#[test]
fn a_computed_host_cannot_be_told_and_strict_fails_on_it() {
    let scratch = Scratch::new("computed");
    let args = [
        "terms",
        "check",
        "--json",
        "--terms",
        &fixture("permit_records.toml"),
        &fixture("fetch_computed.gu"),
    ];
    let output = scratch.guion(&args);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let result = json(&output);
    assert_eq!(outcomes(&result, "network.http"), ["cannot_tell"]);
    let finding = &result["findings"].as_array().unwrap()[0];
    assert_eq!(finding["sink"]["computed"], true);
    assert_eq!(finding["reason"], "computed");
    let mut strict = args.to_vec();
    strict.insert(2, "--strict");
    assert_eq!(scratch.guion(&strict).status.code(), Some(1));
}

#[test]
fn a_forbid_shows_its_because() {
    let scratch = Scratch::new("forbid");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("forbid_stderr.toml"),
        &fixture("logs_error.gu"),
    ]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("Forbidden (1)"), "{text}");
    assert!(
        text.contains("unlabelled data reaches output.stderr"),
        "{text}"
    );
    assert!(
        text.contains("through report, at logs_error.gu:2:5"),
        "{text}"
    );
    assert!(
        text.contains("forbid 1: Nothing we hold lands in error logs."),
        "{text}"
    );
}

#[test]
fn conflicting_terms_are_refused() {
    let scratch = Scratch::new("conflict");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("conflict.toml"),
        &fixture("fetch_literal.gu"),
    ]);
    assert_eq!(output.status.code(), Some(2));
    let text = stderr(&output);
    assert!(text.contains("E_TERMS_CONFLICT line 11:"), "{text}");
    assert!(
        text.contains("Terms belong to the data owner; a program cannot change them."),
        "{text}"
    );
    let validated = scratch.guion(&["terms", "validate", &fixture("conflict.toml")]);
    assert_eq!(validated.status.code(), Some(1));
    let valid = scratch.guion(&["terms", "validate", &fixture("youth_terms.toml")]);
    assert_eq!(valid.status.code(), Some(0), "{}", stderr(&valid));
    assert!(stdout(&valid).contains("the terms are valid"));
}

#[test]
fn label_rules_cannot_decide_unlabelled_flows() {
    let scratch = Scratch::new("labels");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &fixture("youth_terms.toml"),
        &fixture("fetch_literal.gu"),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let result = json(&output);
    assert_eq!(outcomes(&result, "network.http"), ["cannot_tell"]);
    assert_eq!(
        result["findings"].as_array().unwrap()[0]["reason"],
        "unlabelled"
    );
}

#[test]
fn a_declared_surface_is_stated_not_verified() {
    let scratch = Scratch::new("declared");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("youth_terms.toml"),
        "--surface",
        &fixture("surface_declared.json"),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("stated by Example Survey Vendor, not verified: youth_record goes to network.http survey.example.net"),
        "{text}"
    );
    assert!(text.contains("Cannot tell (1)"), "{text}");
}

#[test]
fn the_checker_package_has_no_capabilities_and_no_effects() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/terms");
    let manifest = std::fs::read_to_string(root.join("guion.toml")).unwrap();
    let table = manifest
        .split("[capabilities]")
        .nth(1)
        .expect("a [capabilities] table");
    assert!(
        table
            .lines()
            .all(|line| line.trim().is_empty() || line.trim().starts_with('#')),
        "[capabilities] must stay empty: {table}"
    );
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["inspect", "--json"])
        .arg(root.join("src/lib.gu"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let report = json(&output);
    let functions = report["functions"].as_object().unwrap();
    // Every entry the CLI and the browser call: each `pub fn` of src/lib.gu. What they can reach
    // is what the checker can do; an unused standard-library function compiled in beside them
    // (`crypto_sha256_file`, say) is never called.
    let lib = std::fs::read_to_string(root.join("src/lib.gu")).unwrap();
    let entries = lib
        .lines()
        .filter_map(|line| line.strip_prefix("pub fn "))
        .map(|rest| rest.split('(').next().unwrap())
        .collect::<Vec<_>>();
    assert!(entries.contains(&"check_json") && entries.contains(&"validate"));
    for name in entries {
        let function = &functions[name];
        assert_eq!(
            function["effects"].as_array().unwrap().len(),
            0,
            "{name} has effects: {}",
            function["effects"]
        );
    }
}
