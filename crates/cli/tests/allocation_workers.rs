//! The allocation limit holds for work on other threads and for decompression: the peak resident size of the
//! process stays near the limit, measured with `/usr/bin/time` as `stdlib_compress.rs` does, and on Windows from
//! the finished process.
//!
//! * `parallel_map` workers share the run's one allowance (each item is counted in order, as if run one after
//!   the other); eight workers each holding 40 MB no longer reach 320 MB under a 100 MB limit.
//! * A 45 KB zstd frame that expands to 1.5 GB, read with a huge `max_output`, stops at the allowance (an
//!   `E_COMPRESS_LIMIT` the program can handle), not at the 1 GiB `decompress_limit_bytes`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `source` under `allocation_limit_bytes` and returns its output and its peak resident size in bytes.
fn run_measured(scratch: &Path, source: &str, limit: usize) -> (String, u64) {
    run_measured_with(scratch, source, limit, "[\"read\"]")
}

/// The same, with the project's `files` grant given.
fn run_measured_with(scratch: &Path, source: &str, limit: usize, files: &str) -> (String, u64) {
    std::fs::write(scratch.join("main.gu"), source).unwrap();
    std::fs::write(
        scratch.join("guion.toml"),
        format!("[project]\nname = \"w\"\nversion = \"0.1.0\"\nentry = \"main.gu\"\n\n[capabilities]\nfiles = {files}\n\n[runtime]\nallocation_limit_bytes = {limit}\nmax_parallelism = 8\n"),
    )
    .unwrap();
    run_and_peak(scratch)
}

#[cfg(windows)]
fn run_and_peak(scratch: &Path) -> (String, u64) {
    use std::os::windows::io::AsRawHandle;

    /// `PROCESS_MEMORY_COUNTERS`.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        page_faults: u32,
        peak_working_set: usize,
        others: [usize; 7],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            size: u32,
        ) -> i32;
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(scratch)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut().unwrap(), &mut output).unwrap();
    child.wait().unwrap();
    let mut counters = Counters {
        size: std::mem::size_of::<Counters>() as u32,
        ..Counters::default()
    };
    // SAFETY: the handle stays open while `child` lives, which a finished process's counters
    // outlast, and `counters` is as large as `size` says.
    let read = unsafe {
        K32GetProcessMemoryInfo(child.as_raw_handle().cast(), &mut counters, counters.size)
    };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    (output, counters.peak_working_set as u64)
}

#[cfg(not(windows))]
fn run_and_peak(scratch: &Path) -> (String, u64) {
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let timed = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(scratch)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&timed.stderr).into_owned();
    let peak = report
        .lines()
        .find_map(|line| {
            if cfg!(target_os = "macos") {
                line.trim()
                    .strip_suffix("maximum resident set size")
                    .and_then(|value| value.trim().parse::<u64>().ok())
            } else {
                line.trim()
                    .strip_prefix("Maximum resident set size (kbytes):")
                    .and_then(|value| value.trim().parse::<u64>().ok().map(|kib| kib * 1024))
            }
        })
        .unwrap_or_else(|| panic!("a peak resident size is reported: {report}"));
    (String::from_utf8_lossy(&timed.stdout).into_owned(), peak)
}

#[test]
fn parallel_map_workers_stay_inside_the_runs_allowance() {
    let scratch = Scratch::new("allocation-workers-pmap");
    let source = r#"import "std:text"

fn hold(n: Int) -> Int:
    var items: List[Text] = []
    var i = 0
    while i < 500000:
        set items = list_push(items, "thread item " + int_to_text(i * n))
        set i = i + 1
    var spin = 0
    var k = 0
    while k < 8000000:
        set spin = spin + k
        set k = k + 1
    return len(items) + spin % 2

fn main() -> Int:
    let r = parallel_map([1, 2, 3, 4, 5, 6, 7, 8], hold, 8)
    if is_ok(r):
        print("pmap ok")
    else:
        print("pmap err " + task_code(error(r)))
    return 0
"#;
    let limit = 100_000_000;
    let (output, peak) = run_measured(&scratch.0, source, limit);
    println!("peak {peak} bytes under a limit of {limit}");
    // each item holds about 40 MB and runs alone against the allowance, so the call succeeds
    assert_eq!(output.trim(), "pmap ok");
    // eight workers at once held about 450 MB before the workers shared the allowance
    assert!(
        peak < 260_000_000,
        "peak {peak} bytes is far over the limit {limit}"
    );
}

#[test]
fn parallel_map_items_that_write_files_share_the_runs_allowance() {
    let scratch = Scratch::new("allocation-workers-pmap-effect");
    // The same items, but each also writes a file, so none can be run again: they draw on one pool
    // between them instead of each having the whole limit.
    let source = r#"import "std:text"

fn hold(n: Int) -> Int:
    var items: List[Text] = []
    var i = 0
    while i < 500000:
        set items = list_push(items, "thread item " + int_to_text(i * n))
        set i = i + 1
    var spin = 0
    var k = 0
    while k < 8000000:
        set spin = spin + k
        set k = k + 1
    write_text("out_" + int_to_text(n) + ".txt", "held " + int_to_text(len(items)))
    return len(items) + spin % 2

fn main() -> Int:
    let r = parallel_map([1, 2, 3, 4, 5, 6, 7, 8], hold, 8)
    if is_ok(r):
        print("pmap ok")
    else:
        print("pmap err " + task_code(error(r)))
    return 0
"#;
    let limit = 100_000_000;
    let (output, peak) = run_measured_with(&scratch.0, source, limit, "[\"read\", \"write\"]");
    println!(
        "{} peak {peak} bytes under a limit of {limit}",
        output.trim()
    );
    // which item is refused depends on timing, but the run as a whole never holds more than the limit
    assert!(output.trim().starts_with("pmap "), "{output}");
    // eight items held at once before they shared the pool
    assert!(
        peak < 260_000_000,
        "peak {peak} bytes is far over the limit {limit}"
    );
}

#[test]
fn a_zstd_bomb_stops_at_the_allowance_with_an_error_the_program_can_handle() {
    let scratch = Scratch::new("allocation-workers-zstd");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/zstd_bomb_1500000000_zeros.zst"),
        scratch.0.join("bomb.zst"),
    )
    .unwrap();
    let source = r#"import "std:compress"
import "std:fs"

fn main() -> Int:
    match read_bytes("bomb.zst"):
        Ok(data):
            match zstd_decompress(data, 1000000000000):
                Ok(out):
                    print("ok " + int_to_text(len(out)))
                Err(problem):
                    print(problem.code)
        Err(problem):
            print("read failed")
    return 0
"#;
    let (output, peak) = run_measured(&scratch.0, source, 100_000_000);
    println!("peak {peak} bytes");
    assert_eq!(output.trim(), "E_COMPRESS_LIMIT");
    // the buffer grew to 1.1 GB before the output was checked
    assert!(peak < 250_000_000, "peak {peak} bytes");
}
