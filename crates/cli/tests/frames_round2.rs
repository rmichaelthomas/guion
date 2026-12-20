//! Frames round 2 (artifact format 113) through the `guion` binary: CSV read with options (from a
//! path, in chunks, in other encodings), Parquet row groups and row-group reads, the byte writer,
//! and the time zone and timestamp functions. The cross-checks against pandas, pyarrow and
//! `zoneinfo` are in `evaluation/development/frames/round2`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("guion-frames-round2-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(name: &str, files: &[(&str, &[u8])], source: &str) -> String {
    let dir = scratch(name);
    for (file, content) in files {
        std::fs::write(dir.join(file), content).unwrap();
    }
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = guion(&dir, &["run", "main.gu", "--approve-capabilities"]);
    let result = text(&output);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(output.status.success(), "{name}: {result}");
    result
}

const CSV_HELPERS: &str = r#"import "std:csv"

fn cell(column: CsvColumn, i: Int) -> Text:
    if not array_get(column.valid, i):
        return "NA"
    if column.kind == "i64":
        return int_to_text(array_get(column.ints, i))
    if column.kind == "f64":
        return float_to_text(array_get(column.floats, i))
    if column.kind == "bool":
        if array_get(column.flags, i):
            return "T"
        return "F"
    return column.dictionary[array_get(column.codes, i)]

fn row(columns: List[CsvColumn], i: Int) -> Text:
    var out = ""
    for column in columns:
        set out = out + cell(column, i) + ";"
    return out

fn kinds(columns: List[CsvColumn]) -> Text:
    var out = ""
    for column in columns:
        set out = out + column.name + ":" + column.kind + " "
    return out
"#;

#[test]
fn csv_options_read_a_file_as_pandas_reads_it() {
    let program = format!(
        r##"{CSV_HELPERS}
fn main() -> Unit:
    let options: Map[Text, Text] = {{"sep": ";", "decimal": ",", "thousands": ".", "skiprows": "1", "comment": "#", "na_values": "-", "usecols": csv_list(["id", "price", "ok"]), "true_values": "yes", "false_values": "no"}}
    let columns = unwrap(csv_read_columns_with("data.csv", options))
    print(kinds(columns))
    print(row(columns, 0))
    print(row(columns, 1))
    print(row(columns, 2))
    match csv_read_columns_with("data.csv", {{"sep": "ab"}}):
        Ok(unused):
            print("ok")
        Err(problem):
            print(file_error_code(problem))
    match csv_read_columns_with("data.csv", {{"kind.id": "bool", "sep": ";", "skiprows": "1"}}):
        Ok(unused):
            print("ok")
        Err(problem):
            print(file_error_code(problem))
"##
    );
    let data = "skipped line\nid;name;price;ok\n1;ann;1.234,5;yes\n2;bob;-;no# tail\n# whole line\n3;;99,25;yes\n";
    let output = run("csv-file", &[("data.csv", data.as_bytes())], &program);
    assert_eq!(
        output,
        "id:i64 price:f64 ok:bool \n1;1234.5;T;\n2;NA;F;\n3;99.25;T;\nE_CSV_OPTION\nE_CSV_VALUE\n"
    );
}

#[test]
fn csv_chunks_continue_where_the_last_stopped_and_other_encodings_decode() {
    let program = format!(
        r##"{CSV_HELPERS}
fn main() -> Unit:
    let reader = unwrap(csv_open_columns("rows.csv", {{}}))
    var chunks = 0
    var rows = 0
    var done = false
    while not done:
        match unwrap(csv_next_columns(reader, 3)):
            None:
                set done = true
            Some(columns):
                set chunks = chunks + 1
                set rows = rows + array_shape(columns[0].ints)[0]
                print(row(columns, 0))
    print(int_to_text(chunks) + " chunks, " + int_to_text(rows) + " rows")
    match csv_next_columns(reader, 0):
        Ok(unused):
            print("ok")
        Err(problem):
            print(file_error_code(problem))
    unwrap(fs_close_reader(reader))
    let latin = unwrap(csv_read_columns_with("latin.csv", {{"encoding": "latin-1"}}))
    print(row(latin, 0))
    match csv_read_columns_with("latin.csv", {{}}):
        Ok(unused):
            print("ok")
        Err(problem):
            print(file_error_code(problem))
    let replaced = unwrap(csv_read_columns_with("latin.csv", {{"encoding_errors": "replace"}}))
    print(row(replaced, 0))
"##
    )
    .replace(
        "import \"std:csv\"",
        "import \"std:csv\"\nimport \"std:fs\"",
    );
    let mut rows = String::from("n,sq\n");
    for n in 0..8 {
        rows.push_str(&format!("{n},{}\n", n * n));
    }
    let latin: Vec<u8> = b"name,v\ncaf\xe9,1\n".to_vec();
    let output = run(
        "csv-chunks",
        &[("rows.csv", rows.as_bytes()), ("latin.csv", &latin)],
        &program,
    );
    assert_eq!(
        output,
        "0;0;\n3;9;\n6;36;\n3 chunks, 8 rows\nE_CSV_OPTION\ncaf\u{e9};1;\nR_FILE_UTF8\ncaf\u{fffd};1;\n"
    );
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/frames/fixtures/parquet")
            .join(name),
    )
    .unwrap()
}

#[test]
fn parquet_row_groups_report_statistics_and_read_chosen_groups() {
    let program = r##"import "std:parquet"

fn main() -> Unit:
    let groups = unwrap(parquet_row_groups("types.parquet"))
    print(int_to_text(len(groups)) + " groups")
    let first = groups[0]
    print(int_to_text(first.index) + " " + int_to_text(first.rows) + " " + int_to_text(len(first.columns)))
    for stats in first.columns:
        if stats.name == "id":
            print(stats.kind + " " + int_to_text(stats.nulls) + " " + int_to_text(stats.min_int) + ".." + int_to_text(stats.max_int))
    let every = unwrap(parquet_read_columns("types.parquet", ["id"]))
    let one = unwrap(parquet_read_columns_groups("types.parquet", ["id"], [0, 0]))
    print(int_to_text(array_shape(every[0].ints)[0]) + " " + int_to_text(array_shape(one[0].ints)[0]))
    match parquet_read_columns_groups("types.parquet", ["id"], [len(groups)]):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
    match parquet_read_columns_groups("types.parquet", ["id"], [-1]):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
"##;
    let output = run(
        "parquet-groups",
        &[("types.parquet", &fixture("types.zstd.parquet"))],
        program,
    );
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines[0], "3 groups", "{output}");
    assert!(lines[1].starts_with("0 1000 "), "{output}");
    assert_eq!(lines[2], "i64 0 0..999", "{output}");
    assert_eq!(lines[3], "3000 2000", "{output}");
    assert_eq!(lines[4], "E_PARQUET_ARGUMENT", "{output}");
    assert_eq!(lines[5], "E_PARQUET_ARGUMENT", "{output}");
}

#[test]
fn byte_writers_mix_with_text_and_lz4_frames_round_trip_through_a_file() {
    let program = r##"import "std:fs"
import "std:compress"

fn main() -> Unit:
    let writer = unwrap(fs_open_writer("out.bin"))
    unwrap(fs_write(writer, "head:"))
    unwrap(fs_write_bytes(writer, lz4_frame_compress(bytes_from_text("hello hello hello"))))
    unwrap(fs_write_bytes(writer, bytes_from_text(":tail")))
    unwrap(fs_close_writer(writer))
    let data = unwrap(read_bytes("out.bin"))
    print(int_to_text(len(data)))
    match fs_write_bytes(writer, bytes_from_text("x")):
        Ok(unused):
            print("ok")
        Err(problem):
            print(file_error_code(problem))
"##;
    let dir = scratch("write-bytes");
    std::fs::write(dir.join("main.gu"), program).unwrap();
    let output = guion(&dir, &["run", "main.gu", "--approve-capabilities"]);
    let result = text(&output);
    let written = std::fs::read(dir.join("out.bin")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    // The last call is on a closed writer.
    assert!(result.contains("R_RESOURCE_CLOSED"), "{result}");
    assert!(written.starts_with(b"head:\x04\x22\x4d\x18"), "{written:?}");
    assert!(written.ends_with(b":tail"), "{written:?}");
    assert_eq!(result.lines().next().unwrap(), written.len().to_string());
}

#[test]
fn time_zones_and_batch_timestamps_read_by_one_format() {
    let program = r##"import "std:time"

fn main() -> Unit:
    let at = Instant(1710000000000000)
    print(unwrap(format_instant_with(at, "%Y-%m-%dT%H:%M:%S%z", "America/New_York")))
    print(unwrap(format_instant_with(at, "%F %T %f", "UTC")))
    print(int_to_text(unwrap(time_zone_offset(Instant(1730000000000000), "Europe/London"))))
    let batch = unwrap(time_parse_timestamps(["03/09/24 05:00 PM", "13/09/24 05:00 PM", "03/10/24 12:00 AM"], "%m/%d/%y %I:%M %p"))
    print(int_to_text(array_get(batch.micros, 0)) + " " + int_to_text(array_get(batch.micros, 2)))
    print(int_to_text(batch.first_error) + " " + batch.error_code)
    print(unwrap(format_instant_with(Instant(array_get(batch.micros, 0)), "%A %B %e, %I:%M%p", "Asia/Tokyo")))
    match format_instant_with(at, "%Q", "UTC"):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
    match parse_timestamp_with("2024-02-30", "%Y-%m-%d"):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
"##;
    let output = run("time", &[], program);
    assert_eq!(
        output,
        "2024-03-09T11:00:00-0500\n2024-03-09 16:00:00 000000\n0\n1710003600000000 1710028800000000\n1 E_DATE\nSunday March 10, 02:00AM\nE_TIME_FORMAT\nE_DATE\n"
    );
}

/// A file big enough to be read in pieces on several threads gives the columns the single-threaded
/// read gives, whichever way it comes in (read from the file at several offsets, from bytes, or
/// as one chunk).
#[test]
fn a_large_csv_reads_the_same_in_pieces_and_in_one() {
    let mut data = String::from("id,price,name,note,flag,when\n");
    let mut state = 12345u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state >> 33
    };
    for row in 0..150_000u64 {
        let name = match next() % 6 {
            0 => format!("\"quoted, {row}\""),
            1 => format!("\"two\nlines {row}\""),
            2 => String::new(),
            _ => format!("n{}", next() % 500),
        };
        let price = if next() % 20 == 0 {
            "NA".to_string()
        } else {
            format!("{}.{:02}", next() % 1000, next() % 100)
        };
        let ending = if row % 4 == 0 { "\r\n" } else { "\n" };
        data.push_str(&format!(
            "{row},{price},{name},note {},{},2024-01-{:02}{ending}",
            next() % 10_000,
            if next() % 2 == 0 { "True" } else { "False" },
            1 + next() % 28
        ));
    }
    assert!(data.len() > 6 << 20);
    let source = r#"import "std:csv"

fn main() -> Unit:
    let opts: Map[Text, Text] = {}
    let whole = unwrap(csv_read_columns_with("big.csv", opts))
    let from_bytes = unwrap(csv_read_columns_bytes(unwrap(read_bytes("big.csv")), opts))
    let single: Map[Text, Text] = {"nrows": "150000"}
    let sequential = unwrap(csv_read_columns_with("big.csv", single))
    print(len(whole))
    print(whole == from_bytes)
    print(whole == sequential)
    let reader = unwrap(csv_open_columns("big.csv", opts))
    match unwrap(csv_next_columns(reader, 200000)):
        Some(chunk):
            print(whole == chunk)
        None:
            print("no chunk")
"#;
    let result = run("large-csv", &[("big.csv", data.as_bytes())], source);
    assert_eq!(result, "6\ntrue\ntrue\ntrue\n");
}
