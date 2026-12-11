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

/// A scratch key file the test owns, so no test touches the real `~/.config/guion`.
fn signing(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(&scratch.dir)
        .env("GUION_TERMS_KEY", scratch.dir.join("keys/terms-key.pk8"))
        .args(args)
        .output()
        .unwrap()
}

fn signed_result(scratch: &Scratch) -> (String, String) {
    let output = signing(
        scratch,
        &[
            "terms",
            "check",
            "--sign",
            "--terms",
            &fixture("permit_records.toml"),
            &fixture("fetch_literal.gu"),
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report = stderr(&output);
    assert!(report.contains("created a signing key at "), "{report}");
    assert!(report.contains("Signed with key "), "{report}");
    let key = signing(scratch, &["terms", "key"]);
    assert!(key.status.success());
    (stdout(&output), stdout(&key).trim().to_owned())
}

#[test]
fn a_signed_result_verifies_and_a_tampered_one_does_not() {
    let scratch = Scratch::new("sign");
    let (signed, public_key) = signed_result(&scratch);
    assert_eq!(public_key.len(), 64);
    let value: guion_json::Value = guion_json::from_str(&signed).unwrap();
    assert_eq!(value["signed"], 1);
    assert_eq!(value["signature"]["alg"], "ed25519");
    assert_eq!(value["signature"]["public_key"], public_key.as_str());
    assert_eq!(value["result"]["findings"][0]["outcome"], "permitted");
    let file = scratch.dir.join("result.json");
    std::fs::write(&file, &signed).unwrap();
    let file = file.to_string_lossy().into_owned();

    let verified = signing(&scratch, &["terms", "verify", &file]);
    assert_eq!(
        verified.status.code(),
        Some(0),
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
    let with_key = signing(
        &scratch,
        &["terms", "verify", "--public-key", &public_key, &file],
    );
    assert_eq!(with_key.status.code(), Some(0));
    // Whitespace and key order are not part of what was signed.
    let pretty = scratch.dir.join("pretty.json");
    std::fs::write(&pretty, signed.replace(",\"", ", \"")).unwrap();
    assert_eq!(
        signing(&scratch, &["terms", "verify", &pretty.to_string_lossy()])
            .status
            .code(),
        Some(0)
    );

    let wrong_key = "11".repeat(32);
    let other = signing(
        &scratch,
        &["terms", "verify", "--public-key", &wrong_key, &file],
    );
    assert_eq!(other.status.code(), Some(1));
    assert!(stdout(&other).contains("not the expected key"));

    let tampered = scratch.dir.join("tampered.json");
    std::fs::write(
        &tampered,
        signed.replace("\"outcome\":\"permitted\"", "\"outcome\":\"forbidden\""),
    )
    .unwrap();
    assert_ne!(std::fs::read_to_string(&tampered).unwrap(), signed);
    let refused = signing(&scratch, &["terms", "verify", &tampered.to_string_lossy()]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(stdout(&refused).contains("does not verify"));

    let bare = signing(
        &scratch,
        &["terms", "verify", &fixture("surface_declared.json")],
    );
    assert_eq!(bare.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn the_signing_key_is_private_and_never_printed() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("key");
    let (signed, _) = signed_result(&scratch);
    let path = scratch.dir.join("keys/terms-key.pk8");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let key = std::fs::read(&path).unwrap();
    // An Ed25519 PKCS#8 v2 document holds the 32-byte private seed after a fixed 16-byte header.
    let seed = &key[16..48];
    let seed_hex = seed
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut everything = signed.clone();
    for args in [
        vec!["terms", "key"],
        vec!["terms", "verify", "missing.json"],
    ] {
        let output = signing(&scratch, &args);
        everything.push_str(&stdout(&output));
        everything.push_str(&stderr(&output));
    }
    assert!(!everything.contains(&seed_hex));
    assert!(!everything
        .to_ascii_uppercase()
        .contains(&seed_hex.to_ascii_uppercase()));
}

#[test]
fn diff_reports_new_destinations_and_terms_changes() {
    let scratch = Scratch::new("diff");
    let result = |terms: &str, program: &str| {
        let output = scratch.guion(&[
            "terms",
            "check",
            "--json",
            "--terms",
            &fixture(terms),
            &fixture(program),
        ]);
        let file = scratch.dir.join(format!("{terms}-{program}.json"));
        std::fs::write(&file, stdout(&output)).unwrap();
        file.to_string_lossy().into_owned()
    };
    let logs = result("permit_records.toml", "logs_error.gu");
    let fetches = result("permit_records.toml", "fetch_literal.gu");
    let same = scratch.guion(&["terms", "diff", &fetches, &fetches]);
    assert_eq!(same.status.code(), Some(0));
    assert!(stdout(&same).contains("No widening."));

    let widened = scratch.guion(&["terms", "diff", "--json", &logs, &fetches]);
    assert_eq!(widened.status.code(), Some(1));
    let diff = json(&widened);
    assert_eq!(diff["widening"], true);
    assert_eq!(diff["new_targets"][0]["target"], "records.example.org");

    let other_terms = result("permit_other.toml", "fetch_literal.gu");
    let changed = scratch.guion(&["terms", "diff", &fetches, &other_terms]);
    let text = stdout(&changed);
    assert!(
        text.contains("The terms changed between these results"),
        "{text}"
    );
    assert!(text.contains("permitted -> not covered"), "{text}");
    assert_eq!(changed.status.code(), Some(0), "{text}");
}

#[test]
fn a_cutter_catalog_is_checked_as_may_reach() {
    let scratch = Scratch::new("cutter");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("youth_terms_systems.toml"),
        "--cutter",
        &fixture("cutter_catalog.json"),
        "--system",
        "records_app",
    ]);
    let report = stdout(&output);
    // The importing card sends to a host no rule permits: labelled data is refused unless
    // permitted, and its stderr output is forbidden for everything.
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert!(report.contains("may reach"), "{report}");
    assert!(!report.contains(" flows "), "{report}");
    assert!(report.contains("unmapped kind `d1`"), "{report}");

    let json = scratch.guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &fixture("youth_terms_systems.toml"),
        "--cutter",
        &fixture("cutter_catalog.json"),
        "--system",
        "records_app",
    ]);
    let result: guion_json::Value = guion_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(result["subject"]["kind"], "cutter");
    let mut outcomes = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            format!(
                "{} {} {} {}",
                finding["path"][0].as_str().unwrap_or("?"),
                finding["data"].as_str().unwrap_or("-"),
                finding["sink"]["kind"].as_str().unwrap(),
                finding["outcome"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>();
    outcomes.sort();
    assert_eq!(
        outcomes,
        [
            "src/report.ts youth_record network.http not_covered",
            "src/report.ts youth_record output.stderr forbidden",
            "src/routes/participants.ts youth_record network.http permitted",
            "src/store.ts - process.environment permitted",
            "src/store.ts - unmapped cannot_tell",
        ]
    );
}

#[test]
fn cutter_needs_a_system_the_terms_name() {
    let scratch = Scratch::new("cutter-system");
    let output = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("youth_terms_systems.toml"),
        "--cutter",
        &fixture("cutter_catalog.json"),
        "--system",
        "elsewhere",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(report.contains("[systems.elsewhere]"), "{report}");
    let alone = scratch.guion(&[
        "terms",
        "check",
        "--terms",
        &fixture("youth_terms_systems.toml"),
        "--cutter",
        &fixture("cutter_catalog.json"),
    ]);
    assert_eq!(alone.status.code(), Some(2));
}

#[test]
fn explain_writes_the_terms_as_sentences() {
    let scratch = Scratch::new("explain");
    let output = scratch.guion(&["terms", "explain", &fixture("youth_terms.toml")]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Youth records may be sent over the web to records.example.org, because The system of record we chose."),
        "{text}"
    );
    assert!(!text.contains("network.http"), "{text}");
    let invalid = scratch.guion(&["terms", "explain", &fixture("conflict.toml")]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(stderr(&invalid).contains("E_TERMS_CONFLICT"));
}
