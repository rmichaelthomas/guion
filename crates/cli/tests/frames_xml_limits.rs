//! The native walks behind `read_xml` and `read_html` meet the runtime's limits where the reading
//! in Guion does: each case runs both and compares the fault or the result.

use std::path::{Path, PathBuf};
use std::process::Command;

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames")
}

fn copy_sources(to: &Path) {
    std::fs::create_dir_all(to.join("src")).unwrap();
    for entry in std::fs::read_dir(package().join("src")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join("src").join(entry.file_name())).unwrap();
    }
}

/// What a run prints, or the code of the fault that ends it.
fn run(dir: &Path, limit: &str, xml: &str, reader: &str) -> String {
    // The document is read from a file, so that a low text limit meets the reading and not the
    // program's own text.
    std::fs::write(dir.join("part.xml"), xml).unwrap();
    let manifest = std::fs::read_to_string(package().join("guion.toml")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        format!("{manifest}\n[runtime]\n{limit}\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("case.gu"),
        format!(
            "import \"src/xml_io.gu\"\nimport \"src/lib.gu\"\n\nfn main() -> Unit:\n    match {reader}(unwrap(read_bytes(\"part.xml\")), xml_read_options()):\n        Ok(frame):\n            print(\"Ok \" + int_to_text(frame_rows(frame)) + \"x\" + int_to_text(len(frame_columns(frame))))\n        Err(problem):\n            print(\"Err \" + problem.code)\n"
        ),
    )
    .unwrap();
    outcome(dir)
}

/// What `case.gu` in `dir` prints, or the code of the fault that ends it.
fn outcome(dir: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "case.gu"])
        .current_dir(dir)
        .output()
        .expect("guion starts");
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return printed;
    }
    let failed = String::from_utf8_lossy(&output.stderr);
    let code = failed
        .split_once("error[")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(code, _)| code.to_owned());
    code.unwrap_or_else(|| panic!("no error code in {failed}"))
}

#[test]
fn native_xml_rows_meet_the_limits_where_the_guion_reading_does() {
    let dir = std::env::temp_dir().join(format!("guion-xml-limits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_sources(&dir);

    let small = "<r><row a='1'><b>2</b></row></r>".to_owned();
    let many_rows = format!("<r>{}</r>", "<row><a>1</a></row>".repeat(30));
    let many_children = format!("<r><row>{}</row></r>", "<a>1</a>".repeat(30));
    let many_attributes = "<r><row a='' b='' c='' d='' e='' f=''/></r>".to_owned();
    let many_names = format!(
        "<r>{}</r>",
        (0..30)
            .map(|i| format!("<row><n{i}>1</n{i}></row>"))
            .collect::<String>()
    );
    let long_text = format!(
        "<r><row><a><![CDATA[{0}]]><![CDATA[{0}]]></a></row></r>",
        "a".repeat(3000)
    );
    let cases = [
        ("max_collection_items = 1000000", &small, "Ok 1x2"),
        ("max_collection_items = 20", &small, "Ok 1x2"),
        (
            "max_collection_items = 20",
            &many_rows,
            "R_COLLECTION_LIMIT",
        ),
        (
            "max_collection_items = 20",
            &many_children,
            "R_COLLECTION_LIMIT",
        ),
        (
            "max_collection_items = 20",
            &many_attributes,
            "R_COLLECTION_LIMIT",
        ),
        (
            "max_collection_items = 20",
            &many_names,
            "R_COLLECTION_LIMIT",
        ),
        ("max_text_bytes = 5000", &long_text, "R_TEXT_LIMIT"),
    ];
    for (limit, xml, expected) in cases {
        let native = run(&dir, limit, xml, "frame_read_xml_bytes");
        let plain = run(&dir, limit, xml, "xml_read_reference");
        assert_eq!(native, plain, "{limit}: {xml}");
        assert!(native.starts_with(expected), "{limit}: {native}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What reading the page's tables prints, or the code of the fault that ends it.
fn run_html(dir: &Path, limit: &str, page: &str, reader: &str) -> String {
    std::fs::write(dir.join("page.html"), page).unwrap();
    let manifest = std::fs::read_to_string(package().join("guion.toml")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        format!("{manifest}\n[runtime]\n{limit}\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("case.gu"),
        format!(
            "import \"src/html.gu\"\nimport \"src/lib.gu\"\n\nfn main() -> Unit:\n    match {reader}(unwrap(text_from_bytes(unwrap(read_bytes(\"page.html\")))), html_read_options()):\n        Ok(frames):\n            for frame in frames:\n                print(\"Ok \" + int_to_text(frame_rows(frame)) + \"x\" + int_to_text(len(frame_columns(frame))))\n        Err(problem):\n            print(\"Err \" + problem.code)\n"
        ),
    )
    .unwrap();
    outcome(dir)
}

#[test]
fn native_html_tables_meet_the_limits_where_the_guion_reading_does() {
    let dir = std::env::temp_dir().join(format!("guion-html-limits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_sources(&dir);

    let table = |inner: &str| format!("<table>{inner}</table>");
    let small = table("<tr><th>a</th></tr><tr><td>1</td></tr>");
    let wide_span = table("<tr><td colspan='500'>a</td></tr>");
    let long_text = table(&format!(
        "<tr><td><b>{0}</b><b>{0}</b></td></tr>",
        "a".repeat(3000)
    ));
    let cases = [
        ("max_collection_items = 1000000", &small, "Ok 1x1"),
        ("max_collection_items = 1000", &small, "Ok 1x1"),
        // the parsed page has a handful of nodes; only the span passes the limit
        (
            "max_collection_items = 200",
            &wide_span,
            "R_COLLECTION_LIMIT",
        ),
        ("max_text_bytes = 5000", &long_text, "R_ALLOCATION_LIMIT"),
    ];
    for (limit, page, expected) in cases {
        let native = run_html(&dir, limit, page, "frames_read_html_text");
        let plain = run_html(&dir, limit, page, "frames_read_html_reference");
        assert_eq!(native, plain, "{limit}: {page}");
        assert!(native.starts_with(expected), "{limit}: {native}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
