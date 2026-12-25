//! A reader that runs into the run's memory limit says so: it does not call a good file damaged. And
//! `guion test` reruns a test that was refused memory, however the refusal reached it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames")
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// An application that depends on the package, removed when dropped.
struct App {
    dir: PathBuf,
    manifest: String,
}

impl App {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-limits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("guion.toml"),
            "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
        )
        .unwrap();
        App {
            dir,
            manifest: String::new(),
        }
    }

    fn add_frames(&mut self) {
        std::fs::write(
            self.dir.join("src/main.gu"),
            "fn main() -> Unit:\n    print(0)\n",
        )
        .unwrap();
        let added = guion(
            &self.dir,
            &[
                "add",
                "frames",
                "--path",
                package().to_str().unwrap(),
                "--approve-capabilities",
            ],
        );
        assert!(added.status.success(), "{}", text(&added));
        self.manifest = std::fs::read_to_string(self.dir.join("guion.toml")).unwrap();
    }

    fn run(&self, source: &str, limit: Option<usize>) -> String {
        let limits = limit.map_or(String::new(), |bytes| {
            format!("\n[runtime]\nallocation_limit_bytes = {bytes}\n")
        });
        std::fs::write(
            self.dir.join("guion.toml"),
            format!("{}{limits}", self.manifest),
        )
        .unwrap();
        std::fs::write(self.dir.join("src/main.gu"), source).unwrap();
        let ran = guion(&self.dir, &["run", "src/main.gu"]);
        assert!(ran.status.success(), "{}", text(&ran));
        String::from_utf8_lossy(&ran.stdout).into_owned()
    }

    fn read(&self, call: &str, limit: Option<usize>) -> String {
        let source = format!(
            "import \"pkg:frames/src/lib.gu\"\n\nfn main() -> Unit:\n    match {call}:\n        Ok(frame):\n            print(frame_rows(frame))\n        Err(problem):\n            print(problem.code + \" \" + problem.message)\n"
        );
        self.run(&source, limit)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A `.sav` file of one text column of 248 bytes, uncompressed: the package has no SPSS writer.
fn spss_file(rows: i32) -> Vec<u8> {
    let mut out = b"$FL2".to_vec();
    out.extend(format!("{:<60}", "@(#) SPSS").bytes());
    for number in [2_i32, 32, 0, 0, rows] {
        out.extend(number.to_le_bytes());
    }
    out.extend(100.0_f64.to_le_bytes());
    out.extend(b"01 Jan 2601:00:00");
    out.extend([b' '; 64]);
    out.extend([0; 3]);
    let format = (1_i32 << 16) | (248 << 8);
    for number in [2_i32, 248, 0, 0, format, format] {
        out.extend(number.to_le_bytes());
    }
    out.extend(b"T       ");
    for _ in 0..30 {
        for number in [2_i32, -1, 0, 0, 0, 0] {
            out.extend(number.to_le_bytes());
        }
        out.extend([b' '; 8]);
    }
    for number in [999_i32, 0] {
        out.extend(number.to_le_bytes());
    }
    for row in 0..rows {
        out.extend(format!("{:<248}", format!("{row}:{}", "a".repeat(200))).bytes());
    }
    out
}

const WRITE: &str = r#"import "pkg:frames/src/lib.gu"
import "std:text"

fn main() -> Unit:
    var ids: List[Int] = []
    var texts: List[Text] = []
    var filler = "abcdefghij"
    while len(filler) < 300:
        set filler = filler + "abcdefghij"
    var k = 0
    while k < 100000:
        set ids = list_push(ids, k)
        set texts = list_push(texts, int_to_text(k) + ":" + filler)
        set k = k + 1
    let frame = unwrap(frame_new([column_i64("id", ids), column_text("t", texts)]))
    let o = stata_write_options()
    let wide = StataWriteOptions(117, o.convert_dates, false, "little", o.time_stamp, "", o.variable_labels, o.value_labels, [])
    print(is_ok(frame_write_stata_with(frame, "wide.dta", wide)))
    print(is_ok(frame_write_orc(frame, "wide.orc")))
    print(is_ok(frame_write_hdf(frame, "wide.h5", "t")))
    var numbers: List[Int] = []
    set k = 0
    while k < 600000:
        set numbers = list_push(numbers, k)
        set k = k + 1
    let columns = unwrap(frame_new([column_i64("a", numbers), column_i64("b", numbers)]))
    print(is_ok(frame_write_feather(columns, "packed.feather", "lz4")))
"#;

#[test]
fn a_reader_at_the_memory_limit_does_not_call_a_good_file_damaged() {
    let mut app = App::new("readers");
    app.add_frames();
    assert_eq!(app.run(WRITE, None), "true\ntrue\ntrue\ntrue\n");
    std::fs::write(app.dir.join("wide.sav"), spss_file(100_000)).unwrap();
    for (call, limit, code) in [
        (
            "frame_read_stata(\"wide.dta\")",
            40_000_000,
            "E_BYTES_LIMIT",
        ),
        ("frame_read_spss(\"wide.sav\")", 32_000_000, "E_BYTES_LIMIT"),
        (
            "frame_read_hdf(\"wide.h5\", \"t\")",
            40_000_000,
            "E_FRAME_FORMAT HDF5: the pickled array of `/t/block1_values` is",
        ),
        (
            "frame_read_feather(\"packed.feather\")",
            8_000_000,
            "E_COMPRESS_LIMIT",
        ),
    ] {
        let said = app.read(call, Some(limit));
        assert!(said.starts_with(code), "{call}: {said}");
    }
    // ORC counts what a column will hold before it builds it, against the limit and not the file.
    let said = app.read("frame_read_orc(\"wide.orc\")", Some(40_000_000));
    assert!(
        said.starts_with("E_FRAME_FORMAT ORC: column 2 holds more than"),
        "{said}"
    );
    // A buffer that says it is one byte shorter than it is, is damage and not the limit.
    let path = app.dir.join("packed.feather");
    let mut bytes = std::fs::read(&path).unwrap();
    let frame_at = bytes
        .windows(4)
        .position(|at| at == [0x04, 0x22, 0x4d, 0x18])
        .unwrap();
    let said = i64::from_le_bytes(bytes[frame_at - 8..frame_at].try_into().unwrap());
    bytes[frame_at - 8..frame_at].copy_from_slice(&(said - 1).to_le_bytes());
    std::fs::write(&path, bytes).unwrap();
    let said = app.read("frame_read_feather(\"packed.feather\")", None);
    assert!(
        said.starts_with("E_FRAME_FORMAT Arrow: a compressed buffer does not unpack"),
        "{said}"
    );
}

/// The test fails on every run; each run adds a letter to a file, so two letters mean that
/// `guion test` ran it again by itself.
#[test]
fn a_test_refused_memory_by_an_err_value_runs_again_alone() {
    let app = App::new("rerun");
    std::fs::write(
        app.dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nallocation_limit_bytes = 20000000\n",
    )
    .unwrap();
    let ran = |name: &str, body: &str| {
        format!(
            "fn test_{name}() -> Unit:\n    let _written = write_text(\"{name}.txt\", held(\"{name}.txt\") + \"x\")\n{body}    assert(false)\n\n"
        )
    };
    let gathered = "    let taken = native_bytes_gather(bytes_from_text(\"abcdefgh\"), 0, 0, 8, 100000000, false)\n    assert(refused(taken))\n";
    let unpacked = "    let packed = packed_of(6000000)\n    let held = bytes_from_text(text_repeat(\"b\", 7000000))\n    assert(refused(zlib_decompress(packed, 6000000)))\n    assert(len(held) > 0)\n";
    std::fs::write(
        app.dir.join("src/main.gu"),
        format!(
            "import \"std:fs\"\nimport \"std:text\"\nimport \"std:compress\"\n\nfn refused(made: Result[Bytes, StdError]) -> Bool:\n    match made:\n        Ok(_bytes):\n            return false\n        Err(_problem):\n            return true\n\nfn packed_of(length: Int) -> Bytes:\n    return zlib_compress(bytes_from_text(text_repeat(\"a\", length)))\n\nfn held(path: Text) -> Text:\n    match fs_read_text(path):\n        Ok(text):\n            return text\n        Err(_none):\n            return \"\"\n\nfn main() -> Unit:\n    print(0)\n\n{}{}{}",
            ran("gather", gathered),
            ran("unpack", unpacked),
            ran("plain", "")
        ),
    )
    .unwrap();
    let tested = guion(&app.dir, &["test", "src/main.gu"]);
    assert!(!tested.status.success(), "{}", text(&tested));
    for (name, runs) in [("gather", "xx"), ("unpack", "xx"), ("plain", "x")] {
        let held = std::fs::read_to_string(app.dir.join(format!("{name}.txt")))
            .unwrap_or_else(|error| panic!("{name}: {error}\n{}", text(&tested)));
        assert_eq!(held, runs, "{name}: {}", text(&tested));
    }
}

/// A column of distinct texts past the default limit on one value stays held as offsets and
/// bytes through the readers that a run with higher limits may give a bigger file.
#[test]
fn a_json_lines_file_and_an_arrow_stream_of_packed_text_past_the_default_value_limit() {
    let mut app = App::new("packed-big");
    app.add_frames();
    let source = r#"import "pkg:frames/src/lib.gu"
import "pkg:frames/src/arrow_ipc.gu"

fn word(i: Int) -> Text:
    return "row-" + int_to_text(1000000 + i) + "-abcdefgh-xyz"

fn check(back: Frame) -> Unit:
    let column = unwrap(frame_column(back, "name"))
    assert(column_packed(column))
    assert(column_len(column) == 720000)
    assert(column_cell_text(column, 0) == word(0))
    assert(column_cell_text(column, 719999) == word(719999))
    assert(array_sum(column_ints(unwrap(column_text_len(column)))) == 720000 * 24)
    print("read " + int_to_text(column_len(column)))

fn main() -> Unit:
    var texts: List[Text] = []
    for i in range(0, 720000):
        set texts = list_push(texts, word(i))
    let frame = unwrap(frame_new([unwrap(column_as_packed(column_text("name", texts)))]))
    assert(unwrap(frame_write_jsonl(frame, "temp:big.jsonl")) == 720000)
    check(unwrap(frame_read_jsonl("temp:big.jsonl")))
    check(unwrap(frame_read_arrow_stream(unwrap(frame_write_arrow_stream(frame)))))
"#;
    std::fs::write(
        app.dir.join("guion.toml"),
        format!(
            "{}\n[runtime]\nmax_file_bytes = 100000000\nallocation_limit_bytes = 4000000000\ninstruction_limit = 10000000000\n",
            app.manifest
        ),
    )
    .unwrap();
    std::fs::write(app.dir.join("src/main.gu"), source).unwrap();
    let ran = guion(&app.dir, &["run", "src/main.gu"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "read 720000\nread 720000\n"
    );
}
