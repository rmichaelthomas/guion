//! Tests from the independent review of the Arrow, Stata and SPSS readers and writers that need a run limit lower than the
//! default (a file or a column bigger than the limit is an `Err` that names it, never an uncatchable fault).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct App(PathBuf);

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("guion starts")
}

/// A project that depends on the package, with `body` as `main` and `runtime` as its `[runtime]` settings.
fn app(name: &str, runtime: &str, body: &str) -> App {
    let dir =
        std::env::temp_dir().join(format!("guion-frames-review-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    let mut source = String::from(
        "import \"pkg:frames/src/lib.gu\"\n\nfn code(result: Result[Frame, StdError]) -> Text:\n    match result:\n        Ok(frame):\n            return \"ok\"\n        Err(problem):\n            return problem.code + \" \" + problem.message\n\nfn written(result: Result[Int, StdError]) -> Text:\n    match result:\n        Ok(size):\n            return \"ok\"\n        Err(problem):\n            return problem.code + \" \" + problem.message\n\nfn main() -> Unit:\n",
    );
    for line in body.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    std::fs::write(dir.join("src/main.gu"), source).unwrap();
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames");
    let added = guion(
        &dir,
        &[
            "add",
            "frames",
            "--path",
            package.to_str().unwrap(),
            "--approve-capabilities",
        ],
    );
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    if !runtime.is_empty() {
        let manifest = dir.join("guion.toml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        text.push_str(&format!("\n[runtime]\n{runtime}\n"));
        std::fs::write(&manifest, text).unwrap();
    }
    App(dir)
}

fn run(app: &App) -> String {
    let ran = guion(&app.0, &["run", "src/main.gu"]);
    format!(
        "{}{}{}",
        ran.status.success(),
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    )
}

/// Finding 5: a text column of 100 MB under an allocation limit of 60 MB is written a batch at a time (it was an `Err` naming the limit
/// while a batch was cut by rows; a batch is cut by its bytes now, so the file is made).
#[test]
fn review_5_writing_a_big_text_column_under_a_limit_is_written_in_batches() {
    let app = app(
        "w5",
        "allocation_limit_bytes = 60000000\nmax_file_bytes = 100000000",
        "var texts: List[Text] = []\nvar at = 0\nwhile at < 200:\n    var piece = int_to_text(at)\n    while len(piece) < 1000:\n        set piece = piece + piece\n    set texts = list_push(texts, piece)\n    set at = at + 1\nvar rows: List[Text] = []\nvar row = 0\nwhile row < 100000:\n    set rows = list_push(rows, texts[row % 200])\n    set row = row + 1\nlet frame = unwrap(frame_new([column_text(\"t\", rows)]))\nprint(written(frame_write_feather(frame, \"out.feather\", \"none\")))",
    );
    let out = run(&app);
    assert!(out.starts_with("true"), "{out}");
    assert!(out.contains("ok"), "{out}");
}

/// Finding 10: a file bigger than the limit, and a small file that unpacks to more than it, are an `Err` naming the limit.
#[test]
fn review_10_reading_more_than_the_limit_is_an_err() {
    // first, with the default limit, a 24 MB file of integers and a small file of zeros that unpacks to 32 MB
    let maker = app(
        "m10",
        "max_file_bytes = 100000000",
        "let big = unwrap(frame_new([column_from_i64(\"a\", array_i64_range(0, 3000000, 1), array_bool_zeros([0]))]))\nprint(written(frame_write_feather(big, \"big.feather\", \"none\")))\nlet zeros = unwrap(frame_new([column_from_i64(\"a\", array_i64_zeros([4000000]), array_bool_zeros([0]))]))\nprint(written(frame_write_feather(zeros, \"bomb.feather\", \"zstd\")))",
    );
    let made = run(&maker);
    assert!(
        made.starts_with("true") && made.matches("ok").count() == 2,
        "{made}"
    );
    let reader = app(
        "r10",
        "allocation_limit_bytes = 20000000\nmax_file_bytes = 100000000",
        "print(code(frame_read_feather(\"big.feather\")))\nprint(code(frame_read_feather(\"bomb.feather\")))",
    );
    for file in ["big.feather", "bomb.feather"] {
        std::fs::copy(maker.0.join(file), reader.0.join(file)).unwrap();
    }
    let out = run(&reader);
    assert!(out.starts_with("true"), "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].contains("allocation limit"), "{out}");
    assert!(
        lines[1].contains("allocation limit") && lines[1].contains("E_FRAME_FORMAT"),
        "{out}"
    );
}
