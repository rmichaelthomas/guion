//! The `frames` package checks and passes its own tests, and an application can depend on it
//! by path.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames")
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("guion starts")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn package_checks_cleanly() {
    let checked = guion(&package(), &["check", "tests.gu"]);
    assert!(checked.status.success(), "{}", text(&checked));
    assert!(!text(&checked).contains("warning"), "{}", text(&checked));
}

#[test]
fn package_tests_pass() {
    let tested = guion(&package(), &["test", "tests.gu"]);
    assert!(tested.status.success(), "{}", text(&tested));
    assert!(
        text(&tested).contains("1466 tests passed"),
        "{}",
        text(&tested)
    );
}

#[test]
fn guion_test_with_no_path_runs_every_tests_file_in_name_order() {
    let tested = guion(&package(), &["test"]);
    assert!(tested.status.success(), "{}", text(&tested));
    let all = text(&tested);
    let first = all.find("1466 tests passed").expect("tests.gu ran");
    let second = all.find("1084 tests passed").expect("tests_frame.gu ran");
    let third = all.find("15 tests passed").expect("tests_kernels.gu ran");
    assert!(first < second && second < third, "{all}");
    let mut named = guion(&package(), &["test", "."]);
    assert!(named.status.success(), "{}", text(&named));
    named = guion(&package(), &["test", "tests_frame.gu"]);
    assert!(
        text(&named).contains("1084 tests passed"),
        "{}",
        text(&named)
    );
    named = guion(&package(), &["test", "tests_kernels.gu"]);
    assert!(text(&named).contains("15 tests passed"), "{}", text(&named));
    // The other tests files, each by its own count (a whole line, so "73 tests passed" is not
    // found inside a larger count).
    for (file, count) in [
        ("tests_textio.gu", 387),
        ("tests_display.gu", 75),
        ("tests_style.gu", 149),
        ("tests_style_excel.gu", 8),
        ("tests_review.gu", 38),
        ("tests_review_5a.gu", 10),
        ("tests_review_clipboard.gu", 2),
        ("tests_review_excel.gu", 19),
        ("tests_review_html.gu", 10),
        ("tests_html_random.gu", 28),
        ("tests_review_parquet.gu", 15),
        ("tests_review_sql.gu", 7),
        ("tests_review_xml.gu", 5),
        ("tests_docio.gu", 42),
        ("tests_docio_pandas.gu", 65),
        ("tests_cat.gu", 6),
        ("tests_parquet_nan.gu", 28),
        ("tests_json_nan.gu", 43),
        ("tests_cells_native.gu", 5),
        ("tests_time.gu", 81),
        ("tests_tzio.gu", 7),
        ("tests_xls.gu", 91),
        ("tests_xlsb.gu", 69),
        ("tests_sas.gu", 125),
        ("tests_arrow.gu", 228),
        ("tests_stata.gu", 173),
        ("tests_spss.gu", 213),
    ] {
        named = guion(&package(), &["test", file]);
        assert!(named.status.success(), "{file}: {}", text(&named));
        let line = format!("{count} tests passed");
        assert!(
            text(&named).lines().any(|found| found.trim() == line),
            "{file}: expected `{line}`\n{}",
            text(&named)
        );
        assert!(all.lines().any(|found| found.trim() == line), "{all}");
    }
}

#[test]
fn an_application_uses_the_package_by_path() {
    let dir = std::env::temp_dir().join(format!("guion-frames-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/main.gu"),
        "import \"pkg:frames/src/lib.gu\"\n\nfn main() -> Unit:\n    let frame = unwrap(frame_new([column_i64(\"a\", [1, 2, 3])]))\n    print(frame_rows(frame))\n",
    )
    .unwrap();
    let added = guion(
        &dir,
        &[
            "add",
            "frames",
            "--path",
            package().to_str().unwrap(),
            "--approve-capabilities",
        ],
    );
    assert!(added.status.success(), "{}", text(&added));
    let ran = guion(&dir, &["run", "src/main.gu"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "3\n");
    let _ = std::fs::remove_dir_all(&dir);
}
