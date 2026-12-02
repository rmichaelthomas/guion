//! `fs_open_writer`, `fs_write` and `fs_close_writer` in `std:fs` (artifact format 94): a file
//! written a piece at a time, the counterpart of `fs_open_lines`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-fsw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        Scratch(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("root")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn guion(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(dir)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn run(scratch: &Scratch, source: &str, extra: &[&str]) -> Output {
    let program = scratch.0.join("main.gu");
    std::fs::write(&program, source).unwrap();
    let root = scratch.root();
    let mut args = vec!["run", "--file-root", root.to_str().unwrap()];
    args.extend_from_slice(extra);
    args.push(program.to_str().unwrap());
    guion(&scratch.0.join("elsewhere"), &args)
}

#[test]
fn writes_pieces_in_order_and_reads_back() {
    let scratch = Scratch::new("basic");
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    unwrap(fs_write(writer, "alpha\n"))
    unwrap(fs_write(writer, ""))
    unwrap(fs_write(writer, "beta \u{e9}\n"))
    unwrap(fs_close_writer(writer))
    print(unwrap(read_text("out.txt")))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "alpha\nbeta \u{e9}\n\n");
}

#[test]
fn opening_again_empties_the_file() {
    let scratch = Scratch::new("truncate");
    std::fs::write(scratch.root().join("out.txt"), "old old old").unwrap();
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    unwrap(fs_write(writer, "new"))
    unwrap(fs_close_writer(writer))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        std::fs::read_to_string(scratch.root().join("out.txt")).unwrap(),
        "new"
    );
}

#[test]
fn a_file_larger_than_the_text_limit_streams_with_default_limits() {
    let scratch = Scratch::new("large");
    // 40 writes of 1 MiB: 40 MiB, over max_text_bytes and max_file_bytes (16 MiB each).
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    var piece = "0123456789abcdef"
    var doubled = 0
    while doubled < 16:
        set piece = piece + piece
        set doubled = doubled + 1
    let writer = unwrap(fs_open_writer("big.txt"))
    var i = 0
    while i < 40:
        unwrap(fs_write(writer, piece))
        set i = i + 1
    unwrap(fs_close_writer(writer))
    print(unwrap(fs_size("big.txt")))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "41943040\n");
}

#[test]
fn one_write_over_the_file_limit_is_refused() {
    let scratch = Scratch::new("limit");
    std::fs::write(
        scratch.root().join("guion.toml"),
        "[project]\nname = \"w\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[runtime]\nmax_file_bytes = 600\n",
    )
    .unwrap();
    std::fs::write(
        scratch.root().join("main.gu"),
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    var piece = "x"
    var doubled = 0
    while doubled < 9:
        set piece = piece + piece
        set doubled = doubled + 1
    unwrap(fs_write(writer, piece))
    unwrap(fs_write(writer, piece + piece))
    return 0
"#,
    )
    .unwrap();
    let output = guion(&scratch.root(), &["run", "--file-root", ".", "main.gu"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("R_FILE_LIMIT"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn using_a_closed_writer_is_an_error_value() {
    let scratch = Scratch::new("closed");
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    unwrap(fs_close_writer(writer))
    match fs_write(writer, "late"):
        Ok(_):
            print("wrote")
        Err(problem):
            print(file_error_code(problem))
    match fs_close_writer(writer):
        Ok(_):
            print("closed")
        Err(problem):
            print(file_error_code(problem))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "R_RESOURCE_CLOSED\nR_RESOURCE_CLOSED\n");
}

#[test]
fn paths_stay_inside_the_file_root_and_missing_directories_are_errors() {
    let scratch = Scratch::new("confined");
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    match fs_open_writer("../escape.txt"):
        Ok(_):
            print("opened")
        Err(problem):
            print(file_error_code(problem))
    match fs_open_writer("no-such-dir/out.txt"):
        Ok(_):
            print("opened")
        Err(problem):
            print(file_error_code(problem))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "R_HOST_DENIED\nR_FILE_WRITE\n");
    assert!(!scratch.0.join("escape.txt").exists());
}

#[test]
fn a_writer_left_open_is_flushed_when_the_program_ends() {
    let scratch = Scratch::new("left-open");
    let output = run(
        &scratch,
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    unwrap(fs_write(writer, "kept"))
    return 0
"#,
        &[],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        std::fs::read_to_string(scratch.root().join("out.txt")).unwrap(),
        "kept"
    );
}

#[test]
fn inspect_reports_filesystem_write() {
    let scratch = Scratch::new("inspect");
    let program = scratch.0.join("main.gu");
    std::fs::write(
        &program,
        r#"import "std:fs"
fn main() -> Int:
    let writer = unwrap(fs_open_writer("out.txt"))
    unwrap(fs_write(writer, "x"))
    unwrap(fs_close_writer(writer))
    return 0
"#,
    )
    .unwrap();
    let output = guion(
        &scratch.0.join("elsewhere"),
        &["inspect", program.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("filesystem.write"),
        "{}",
        stdout(&output)
    );
}
