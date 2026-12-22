//! Data labels and `guion inspect --flows`: where labelled record fields can go, found by the
//! static analysis in `crates/cli/src/flows.rs`, and how `guion terms check` uses it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/flows")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn terms_fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/terms")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn guion(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(std::env::temp_dir())
        .env("GUION_NO_PROMPT", "1")
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn flows(name: &str) -> guion_json::Value {
    let output = guion(&["inspect", "--flows", "--json", &fixture(name)]);
    assert!(
        output.status.success(),
        "{}{}",
        text(&output.stdout),
        text(&output.stderr)
    );
    guion_json::from_str(&text(&output.stdout)).unwrap()
}

/// Every flow as `data kind target confidence path`, sorted.
fn lines(surface: &guion_json::Value) -> Vec<String> {
    let mut lines = surface["flows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|flow| {
            let target = if flow["sink"]["computed"] == true {
                "<computed>".to_owned()
            } else {
                flow["sink"]["target"].as_str().unwrap().to_owned()
            };
            let path = flow["path"]
                .as_array()
                .unwrap()
                .iter()
                .map(|step| step.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(">");
            format!(
                "{} {} {} {} {}",
                flow["data"].as_str().unwrap_or("-"),
                flow["sink"]["kind"].as_str().unwrap(),
                target,
                flow["confidence"].as_str().unwrap(),
                path
            )
        })
        .collect::<Vec<_>>();
    lines.sort();
    lines
}

fn labelled(surface: &guion_json::Value) -> Vec<String> {
    lines(surface)
        .into_iter()
        .filter(|line| !line.starts_with("- "))
        .collect()
}

#[test]
fn a_labelled_field_sent_as_an_http_body_is_proven() {
    let surface = flows("http_body.gu");
    assert_eq!(surface["subject"]["kind"], "guion");
    assert_eq!(surface["subject"]["labels_tracked"], true);
    assert_eq!(
        labelled(&surface),
        ["youth_record network.http api.example.com proven main"]
    );
    let flow = surface["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flow| flow["data"] == "youth_record")
        .unwrap();
    assert!(
        flow["span"]
            .as_str()
            .unwrap()
            .starts_with("http_body.gu:6:"),
        "{flow}"
    );
    assert!(
        flow["origins"][0]
            .as_str()
            .unwrap()
            .starts_with("Participant.first_name at http_body.gu:"),
        "{flow}"
    );
}

#[test]
fn a_field_through_a_helper_names_both_functions() {
    let surface = flows("helper_print.gu");
    assert_eq!(
        labelled(&surface),
        ["youth_record output.write  proven main>announce"]
    );
}

#[test]
fn a_field_into_a_record_into_a_list_into_a_file_write() {
    let surface = flows("record_list_file.gu");
    assert_eq!(
        labelled(&surface),
        ["youth_record filesystem.write out.csv proven main"]
    );
}

#[test]
fn an_unlabelled_field_gives_no_labelled_flow() {
    let surface = flows("unlabelled_field.gu");
    assert!(labelled(&surface).is_empty(), "{:?}", lines(&surface));
    // Two prints, two sites, neither carrying a label.
    assert_eq!(
        lines(&surface),
        ["- output.write  proven main", "- output.write  proven main"]
    );
}

#[test]
fn a_field_through_a_closure_called_by_map_list_is_possible() {
    let surface = flows("closure_map.gu");
    let found = labelled(&surface);
    assert!(
        found.contains(&"youth_record output.stderr  possible main>shout".to_owned()),
        "{found:?}"
    );
    // The count of names that print is not the names themselves, but the analysis joins every
    // operand of map_list into its result, so it says so: possible over-reporting, never under.
    assert!(
        found
            .iter()
            .all(|line| !line.contains(" proven ") || line.contains("output.write")),
        "{found:?}"
    );
}

#[test]
fn recursion_terminates_and_keeps_the_label() {
    let surface = flows("recursion.gu");
    let found = labelled(&surface);
    assert!(
        found.contains(&"youth_record output.write  proven main>countdown".to_owned()),
        "{found:?}"
    );
}

#[test]
fn a_computed_host_cannot_be_told_at_check() {
    let surface = flows("computed_host.gu");
    assert!(
        labelled(&surface).contains(&"youth_record network.http <computed> proven main".to_owned())
    );
    let output = guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &terms_fixture("youth_terms.toml"),
        &fixture("computed_host.gu"),
    ]);
    let result: guion_json::Value = guion_json::from_str(&text(&output.stdout)).unwrap();
    let finding = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| {
            finding["data"] == "youth_record" && finding["sink"]["kind"] == "network.http"
        })
        .unwrap();
    assert_eq!(finding["outcome"], "cannot_tell");
    assert_eq!(finding["reason"], "computed");
}

#[test]
fn a_labelled_value_used_as_a_host_is_reported() {
    let surface = flows("label_as_host.gu");
    assert_eq!(
        labelled(&surface),
        ["youth_record network.http <computed> proven main"]
    );
}

#[test]
fn a_program_without_labels_gets_the_unlabelled_surface() {
    let program = terms_fixture("fetch_literal.gu");
    let output = guion(&["inspect", "--flows", "--json", &program]);
    assert!(output.status.success());
    let surface = text(&output.stdout);
    let value: guion_json::Value = guion_json::from_str(&surface).unwrap();
    assert!(value["subject"].get("labels_tracked").is_none());
    // terms check builds the same surface: its digest is the result's surface_digest.
    let checked = guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &terms_fixture("permit_records.toml"),
        &program,
    ]);
    let result: guion_json::Value = guion_json::from_str(&text(&checked.stdout)).unwrap();
    let digest = {
        use sha2::Digest;
        format!(
            "sha256:{:x}",
            sha2::Sha256::digest(surface.trim_end().as_bytes())
        )
    };
    assert_eq!(result["surface_digest"], digest.as_str());
    let plain = guion(&["inspect", "--flows", &program]);
    assert!(text(&plain.stdout).contains("it declares no labels"));
}

#[test]
fn terms_check_on_a_labelled_program() {
    let permitted = guion(&[
        "terms",
        "check",
        "--json",
        "--terms",
        &terms_fixture("youth_terms.toml"),
        &fixture("permitted_host.gu"),
    ]);
    assert_eq!(
        permitted.status.code(),
        Some(0),
        "{}",
        text(&permitted.stdout)
    );
    let result: guion_json::Value = guion_json::from_str(&text(&permitted.stdout)).unwrap();
    let outcomes = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            format!(
                "{} {} {}",
                finding["data"].as_str().unwrap_or("-"),
                finding["sink"]["kind"].as_str().unwrap(),
                finding["outcome"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(outcomes, ["youth_record network.http permitted"]);

    let refused = guion(&[
        "terms",
        "check",
        "--terms",
        &terms_fixture("youth_terms.toml"),
        &fixture("helper_print.gu"),
    ]);
    assert_eq!(refused.status.code(), Some(1));
    let report = text(&refused.stdout);
    assert!(report.contains("Not covered (1)"), "{report}");
    assert!(
        report.contains("youth_record reaches output.write"),
        "{report}"
    );
    assert!(report.contains("through main > announce"), "{report}");
}

#[test]
fn label_and_labelled_remain_ordinary_names() {
    let output = guion(&["run", &fixture("identifiers.gu")]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "x!\n");
}

fn scratch(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guion-flows-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, source) in files {
        std::fs::write(dir.join(file), source).unwrap();
    }
    dir
}

#[test]
fn undeclared_and_repeated_labels_are_refused() {
    let dir = scratch(
        "unknown",
        &[(
            "main.gu",
            "record P:\n    name: Text labelled secret\n\nfn main() -> Int:\n    return 0\n",
        )],
    );
    let output = guion(&["check", &dir.join("main.gu").to_string_lossy()]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("E_LABEL_UNKNOWN"),
        "{}",
        text(&output.stderr)
    );

    let dir = scratch(
        "duplicate",
        &[(
            "main.gu",
            "label secret\nlabel secret\n\nfn main() -> Int:\n    return 0\n",
        )],
    );
    let output = guion(&["check", &dir.join("main.gu").to_string_lossy()]);
    assert!(
        text(&output.stderr).contains("E_LABEL_DUPLICATE"),
        "{}",
        text(&output.stderr)
    );

    let dir = scratch(
        "twice",
        &[(
            "main.gu",
            "label secret\n\nrecord P:\n    name: Text labelled secret, secret\n\nfn main() -> Int:\n    return 0\n",
        )],
    );
    let output = guion(&["check", &dir.join("main.gu").to_string_lossy()]);
    assert!(
        text(&output.stderr).contains("E_LABEL_DUPLICATE"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn labels_travel_with_imports_and_re_exports() {
    let dir = scratch(
        "imports",
        &[
            ("labels.gu", "label secret\n"),
            ("middle.gu", "pub import \"labels.gu\"\n\npub fn noop() -> Int:\n    return 0\n"),
            (
                "main.gu",
                "import \"middle.gu\"\n\nrecord P:\n    name: Text labelled secret\n\nfn main() -> Int:\n    let p = P(\"a\")\n    print(p.name)\n    return noop()\n",
            ),
            (
                "private.gu",
                "import \"plain.gu\"\n\nrecord P:\n    name: Text labelled secret\n\nfn main() -> Int:\n    return noop()\n",
            ),
            ("plain.gu", "import \"labels.gu\"\n\npub fn noop() -> Int:\n    return 0\n"),
        ],
    );
    let output = guion(&[
        "inspect",
        "--flows",
        "--json",
        &dir.join("main.gu").to_string_lossy(),
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let surface: guion_json::Value = guion_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(labelled(&surface), ["secret output.write  proven main"]);
    // A plain import does not pass the labels it imports on.
    let output = guion(&["check", &dir.join("private.gu").to_string_lossy()]);
    assert!(
        text(&output.stderr).contains("E_LABEL_UNKNOWN"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_labelled_program_builds_to_format_106_and_its_artifact_has_the_same_flows() {
    let dir = scratch("artifact", &[]);
    let artifact = dir.join("http_body.gub");
    let built = guion(&[
        "build",
        &fixture("http_body.gu"),
        "-o",
        &artifact.to_string_lossy(),
    ]);
    assert!(
        built.status.success(),
        "{}{}",
        text(&built.stdout),
        text(&built.stderr)
    );
    let bytes = std::fs::read(&artifact).unwrap();
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        guion_model::Artifact::CURRENT_VERSION
    );
    let from_artifact = guion(&["inspect", "--flows", "--json", &artifact.to_string_lossy()]);
    assert!(
        from_artifact.status.success(),
        "{}",
        text(&from_artifact.stderr)
    );
    let surface: guion_json::Value = guion_json::from_str(&text(&from_artifact.stdout)).unwrap();
    assert_eq!(labelled(&surface), labelled(&flows("http_body.gu")));
}

#[test]
fn what_an_error_message_shows_reaches_stderr() {
    // A failed comparison and a failed `assert` with a message show values, and so does `unwrap`
    // of an `Err`. A plain `assert(flag)` and `unwrap` of an `Option` show none.
    assert_eq!(
        labelled(&flows("shown_in_errors.gu")),
        [
            "youth_record output.stderr  proven main>compares",
            "youth_record output.stderr  proven main>opened",
            "youth_record output.stderr  proven main>says",
            "youth_record output.stderr  proven main>untested",
        ]
    );
}
