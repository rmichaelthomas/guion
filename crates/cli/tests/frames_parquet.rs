//! `frame_read_parquet`, `frame_read_parquet_columns` and `frame_write_parquet` through the
//! `frames` package as an application uses it (by path), with the fixtures the package keeps.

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

fn application(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "guion-frames-parquet-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("fx")).unwrap();
    for file in [
        "types.zstd",
        "types.duckdb.default",
        "int96",
        "nested",
        "cut",
        "brotli",
        "binary",
    ] {
        std::fs::copy(
            package().join(format!("fixtures/parquet/{file}.parquet")),
            dir.join(format!("fx/{file}.parquet")),
        )
        .unwrap();
    }
    std::fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/main.gu"), source).unwrap();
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
    dir
}

const PROGRAM: &str = r#"import "pkg:frames/src/lib.gu"

fn code(result: Result[Frame, StdError]) -> Text:
    match result:
        Ok(frame):
            return "ok " + int_to_text(frame_rows(frame))
        Err(problem):
            return problem.code

fn main() -> Unit:
    let frame = unwrap(frame_read_parquet("fx/types.zstd.parquet"))
    print(int_to_text(frame_rows(frame)) + " rows, " + int_to_text(len(frame_columns(frame))) + " columns")
    print(column_kind(unwrap(frame_column(frame, "ts_ns"))) + " " + column_kind(unwrap(frame_column(frame, "dec_38_10"))) + " " + column_kind(unwrap(frame_column(frame, "uuid"))))
    let part = unwrap(frame_read_parquet_columns("fx/types.zstd.parquet", ["id", "bool_missing"]))
    print(frame_names(part))
    print(code(frame_read_parquet_columns("fx/types.zstd.parquet", ["nope"])))
    print(code(frame_read_parquet("fx/nested.parquet")))
    print(code(frame_read_parquet_columns("fx/nested.parquet", ["id", "label"])))
    print(code(frame_read_parquet("fx/brotli.parquet")))
    print(code(frame_read_parquet("fx/cut.parquet")))
    print(code(frame_read_parquet("fx/binary.parquet")))
    print(code(frame_read_parquet("fx/missing.parquet")))
    print(code(frame_read_parquet("fx/int96.parquet")))
    print(unwrap(frame_write_parquet(part, "fx/part.parquet")))
    print(unwrap(frame_write_parquet_with(frame, "fx/all.parquet", "zstd")))
    let back = unwrap(frame_read_parquet("fx/all.parquet"))
    print(frame_names(back) == frame_names(frame))
    print(frame_show(frame_head(unwrap(frame_read_parquet("fx/part.parquet")), 3), 5))
"#;

#[test]
fn an_application_reads_and_writes_parquet_through_frames() {
    let dir = application("run", PROGRAM);
    let ran = guion(&dir, &["run", "src/main.gu", "--approve-capabilities"]);
    let output = text(&ran);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{output}");
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines[0], "3000 rows, 20 columns", "{output}");
    assert_eq!(lines[1], "timestamp f64 text", "{output}");
    assert_eq!(lines[2], "[id, bool_missing]", "{output}");
    assert_eq!(
        &lines[3..11],
        [
            "E_PARQUET_COLUMN",
            // A nested column and a column of bytes read since artifact format 112.
            "ok 10",
            "ok 10",
            "ok 3000",
            "E_PARQUET_FORMAT",
            "ok 3",
            "R_FILE_NOT_FOUND",
            "ok 4",
        ],
        "{output}"
    );
    assert_eq!(lines[11], "3000", "{output}");
    assert_eq!(lines[12], "3000", "{output}");
    assert_eq!(lines[13], "true", "{output}");
    assert!(lines[14].contains("bool_missing"), "{output}");
}
