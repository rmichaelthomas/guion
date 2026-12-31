//! The `std:parquet` column constructors and the `std:tar` in-memory writers: what they write is
//! read back, and the tar files are read by Python's `tarfile` where there is a `python3`.

use std::process::Command;

fn run(name: &str, source: &str) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("guion-builders-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (dir, String::from_utf8(output.stdout).unwrap())
}

#[test]
fn parquet_columns_built_from_values_are_written_and_read_back() {
    let source = r#"import "std:parquet"

fn main() -> Int:
    let age = parquet_int_column("age", [36, 0, 45], [true, false, true])
    let score = parquet_float_column("score", [1.5, 2.0, -3.25])
    let member = parquet_bool_column("member", [true, false, true])
    let city = parquet_text_column("city", ["Oslo", "Rome", "Oslo"])
    let seen = parquet_timestamp_column("seen", [0, 1000000, 2000000], "UTC")
    let raw = parquet_bytes_column("raw", [bytes_from_text("a"), bytes_from_text(""), bytes_from_ints([255, 0])])
    let tags = parquet_list_column("tags", [0, 2, 2, 3], parquet_text_column("element", ["a", "b", "c"]))
    let pairs = parquet_map_column("pairs", [0, 1, 1, 2], parquet_text_column("key", ["x", "y"]), parquet_int_column("value", [1, 2]))
    let point = parquet_struct_column("point", [parquet_int_column("x", [1, 2, 3])], 3)
    print(parquet_write_columns("out.parquet", [age, score, member, city, seen, raw, tags, pairs, point], "zstd"))
    match parquet_read_columns("out.parquet", []):
        Ok(columns):
            for column in columns:
                print(column.name + " " + column.kind)
            print(array_to_list(columns[0].ints))
            print(array_to_list(columns[0].valid))
            print(array_to_list(columns[1].floats))
            print(array_to_list(columns[2].flags))
            for row in range(3):
                print(columns[3].dictionary[array_to_list(columns[3].codes)[row]])
            print(array_to_list(columns[4].ints))
            print(columns[4].dictionary)
            print(columns[5].data)
            print(array_to_list(columns[5].offsets))
            print(array_to_list(columns[6].offsets))
            print(array_to_list(columns[7].offsets))
            print(array_to_list(columns[8].children[0].ints))
        Err(problem):
            print(problem.message)
    return 0
"#;
    let (dir, output) = run("parquet", source);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        output,
        concat!(
            "Ok(3)\n",
            "age i64\n",
            "score f64\n",
            "member bool\n",
            "city text\n",
            "seen timestamp\n",
            "raw bytes\n",
            "tags list\n",
            "pairs map\n",
            "point struct\n",
            "[36, 0, 45]\n",
            "[true, false, true]\n",
            "[1.5, 2, -3.25]\n",
            "[true, false, true]\n",
            "Oslo\n",
            "Rome\n",
            "Oslo\n",
            "[0, 1000000, 2000000]\n",
            "[UTC]\n",
            "Bytes(3)\n",
            "[0, 1, 1, 3]\n",
            "[0, 2, 2, 3]\n",
            "[0, 1, 1, 2]\n",
            "[1, 2, 3]\n",
        )
    );
}

#[test]
fn tar_entries_from_memory_are_read_back_by_guion_and_by_python() {
    let long = "nested/".repeat(20) + "é-long-name.txt";
    let source = r#"import "std:tar"
import "std:compress"

fn main() -> Int:
    let entries = [tar_input("a.txt", bytes_from_text("alpha\n")), tar_input("bin/run", bytes_from_text("x"), 0o755, 1700000000), tar_input("LONG", bytes_from_text("deep")), tar_input("empty", bytes_from_text(""))]
    print(tar_write_entries("plain.tar", entries))
    print(tar_write_entries_compressed("small.tar.gz", entries, "gzip", 9))
    print(is_ok(tar_pack(entries)))
    for name in ["plain.tar", "small.tar.gz"]:
        match tar_list(name):
            Ok(found):
                for entry in found:
                    print(entry)
            Err(problem):
                print(problem.code)
    for bad in ["../up", "/abs", "a/../b", ""]:
        match tar_pack([tar_input(bad, bytes_from_text(""))]):
            Ok(data):
                print("accepted " + bad)
            Err(problem):
                print(problem.code)
    return 0
"#
    .replace("LONG", &long);
    let (dir, output) = run("tar", &source);
    let script = "import tarfile,sys\nfor name in ['plain.tar','small.tar.gz']:\n    with tarfile.open(name) as t:\n        for m in t.getmembers():\n            print(m.name, m.size, oct(m.mode), m.mtime, t.extractfile(m).read())\n";
    if let Ok(read) = Command::new("python3")
        .args(["-X", "utf8", "-c", script])
        .current_dir(&dir)
        .output()
    {
        assert!(
            read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stderr)
        );
        let found = String::from_utf8(read.stdout).unwrap().replace('\r', "");
        let long = "nested/".repeat(20) + "é-long-name.txt";
        let members = format!(
            "a.txt 6 0o644 0 b'alpha\\n'\nbin/run 1 0o755 1700000000 b'x'\n{long} 4 0o644 0 b'deep'\nempty 0 0o644 0 b''\n"
        );
        assert_eq!(found, members.repeat(2));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        output,
        concat!(
            "Ok(4)\n",
            "Ok(4)\n",
            "true\n",
            "a.txt\n",
            "bin/run\n",
            "nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/é-long-name.txt\n",
            "empty\n",
            "a.txt\n",
            "bin/run\n",
            "nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/nested/é-long-name.txt\n",
            "empty\n",
            "E_TAR_UNSAFE_PATH\n",
            "E_TAR_UNSAFE_PATH\n",
            "E_TAR_UNSAFE_PATH\n",
            "E_TAR_UNSAFE_PATH\n",
        )
    );
}
