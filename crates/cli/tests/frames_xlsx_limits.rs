//! The native scans behind `read_excel` meet the runtime's limits where the reading in Guion
//! does: each case runs both and compares the fault or the result.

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
fn run(dir: &Path, limit: &str, xml: &str, call: &str) -> String {
    // The part is read from a file, so that a low text limit meets the reading and not the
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
            "import \"src/excel.gu\"\nimport \"std:fs\"\n\nfn main() -> Unit:\n    print({call})\n"
        ),
    )
    .unwrap();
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
fn native_scans_meet_the_limits_where_the_guion_reading_does() {
    let dir = std::env::temp_dir().join(format!("guion-xlsx-limits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_sources(&dir);

    let row = |cells: String| format!("<w><row>{cells}</row></w>");
    let many_numbers = row("<c><v>1</v></c>".repeat(30));
    let many_strings = row("<c t='str'><v>a</v></c>".repeat(30));
    let tall = "<w><row r='25'><c><v>1</v></c></row></w>".to_owned();
    let small = row("<c><v>1</v></c>".to_owned());
    let long_value = row(format!(
        "<c><v><![CDATA[{0}]]><![CDATA[{0}]]></v></c>",
        "1".repeat(3000)
    ));
    let digits = row(format!("<c s='{}'><v>1</v></c>", "1".repeat(60)));
    let attributes = row("<c a='' b='' c='' d='' e='' f=''/>".to_owned());
    let table = format!("<sst>{}</sst>", "<si><t>a</t></si>".repeat(30));
    let long_string = format!("<sst><si><t>{0}</t><t>{0}</t></si></sst>", "a".repeat(3000));

    let sheets = [
        ("max_collection_items = 1000000", &small, "Ok 1x1"),
        ("max_collection_items = 20", &small, "Ok 1x1"),
        (
            "max_collection_items = 20",
            &many_numbers,
            "R_COLLECTION_LIMIT",
        ),
        (
            "max_collection_items = 20",
            &many_strings,
            "R_COLLECTION_LIMIT",
        ),
        ("max_collection_items = 20", &tall, "Err E_FRAME_FORMAT"),
        (
            "max_collection_items = 20",
            &attributes,
            "R_COLLECTION_LIMIT",
        ),
        ("max_text_bytes = 5000", &long_value, "R_TEXT_LIMIT"),
        ("max_integer_digits = 40", &digits, "R_INTEGER_LIMIT"),
    ];
    let sheet = |native: bool| {
        format!("excel_sheet_scan_text(unwrap(read_bytes(\"part.xml\")), [0], [], {native})")
    };
    let strings = |native: bool| {
        format!("excel_strings_scan_text(unwrap(read_bytes(\"part.xml\")), {native})")
    };
    for (limit, xml, expected) in sheets {
        let native = run(&dir, limit, xml, &sheet(true));
        let plain = run(&dir, limit, xml, &sheet(false));
        assert_eq!(native, plain, "{limit}: {xml}");
        assert!(native.starts_with(expected), "{limit}: {native}");
    }
    let tables = [
        ("max_collection_items = 20", &table, "R_COLLECTION_LIMIT"),
        ("max_text_bytes = 5000", &long_string, "R_TEXT_LIMIT"),
    ];
    for (limit, xml, expected) in tables {
        let native = run(&dir, limit, xml, &strings(true));
        let plain = run(&dir, limit, xml, &strings(false));
        assert_eq!(native, plain, "{limit}: {xml}");
        assert!(native.starts_with(expected), "{limit}: {native}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
