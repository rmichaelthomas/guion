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

/// `frames_version()` is written by hand in the source; it follows the manifest.
#[test]
fn frames_version_is_the_manifest_version() {
    let read = |name: &str| std::fs::read_to_string(package().join(name)).expect(name);
    let manifest = read("guion.toml");
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = "))
        .expect("the manifest has a version");
    assert!(
        read("src/lib.gu").contains(&format!(
            "pub fn frames_version() -> Text:\n    return {version}\n"
        )),
        "frames_version() returns {version}"
    );
}

/// A copy of the package in a temporary folder, removed when dropped. The package's tests write
/// files under `fixtures/`, and other tests copy the package while they run.
struct Copied(PathBuf);

impl Copied {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-frames-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        copy_tree(&package(), &dir);
        Copied(dir)
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    // What an earlier `guion test` by hand left behind is not part of the package.
    let written = from.ends_with("_written");
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else if !written || entry.file_name() == "README" {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn package_tests_pass() {
    let copied = Copied::new("tests");
    let tested = guion(&copied.0, &["test", "tests.gu"]);
    assert!(tested.status.success(), "{}", text(&tested));
    assert!(
        text(&tested).contains("1466 tests passed"),
        "{}",
        text(&tested)
    );
}

/// Every tests file runs once, `tests.gu` first and the others in name order, and each passes the
/// number of tests listed here. A file that is not listed fails the test. Running one named file
/// or a directory argument is `test_discovery.rs`'s subject.
#[test]
fn guion_test_with_no_path_runs_every_tests_file_in_name_order() {
    let expected = [
        ("tests.gu", 1466),
        ("tests_arrow.gu", 233),
        ("tests_arrow_big.gu", 2),
        ("tests_arrow_big_file.gu", 1),
        ("tests_arrow_options.gu", 348),
        ("tests_arrow_text_native.gu", 2),
        ("tests_cat.gu", 6),
        ("tests_cells_native.gu", 6),
        ("tests_display.gu", 75),
        ("tests_docio.gu", 42),
        ("tests_docio_pandas.gu", 65),
        ("tests_frame.gu", 1086),
        ("tests_hdf5.gu", 8),
        ("tests_hdf5_big.gu", 2),
        ("tests_hdf5_chunks.gu", 6),
        ("tests_hdf5_damaged.gu", 16),
        ("tests_hdf5_filters_write.gu", 19),
        ("tests_hdf5_hardlinks.gu", 6),
        ("tests_hdf5_hostile.gu", 20),
        ("tests_hdf5_huge_fixed.gu", 1),
        ("tests_hdf5_huge_table.gu", 1),
        ("tests_hdf5_huge_text.gu", 2),
        ("tests_hdf5_lzf.gu", 5),
        ("tests_hdf5_more.gu", 36),
        ("tests_hdf5_multi.gu", 208),
        ("tests_hdf5_nbit.gu", 102),
        ("tests_hdf5_pandas.gu", 54),
        ("tests_hdf5_preserve.gu", 6),
        ("tests_hdf5_random.gu", 160),
        ("tests_hdf5_select.gu", 77),
        ("tests_hdf5_store.gu", 9),
        ("tests_hdf5_szip.gu", 60),
        ("tests_hdf5_v1.gu", 3),
        ("tests_hdf5_where.gu", 183),
        ("tests_hdf5_write.gu", 45),
        ("tests_html_native.gu", 2),
        ("tests_html_random.gu", 28),
        ("tests_json_nan.gu", 43),
        ("tests_kernels.gu", 15),
        ("tests_orc.gu", 229),
        ("tests_orc_big.gu", 9),
        ("tests_orc_chunks.gu", 3),
        ("tests_orc_damaged.gu", 120),
        ("tests_packed_text.gu", 18),
        ("tests_packed_text_big.gu", 10),
        ("tests_parquet_big.gu", 3),
        ("tests_parquet_filters.gu", 2),
        ("tests_parquet_nan.gu", 28),
        ("tests_parquet_units.gu", 57),
        ("tests_read_by_ranges.gu", 15),
        ("tests_review.gu", 38),
        ("tests_review_5a.gu", 10),
        ("tests_review_5a_c.gu", 28),
        ("tests_review_5a_d.gu", 26),
        ("tests_review_5a_d_random.gu", 13),
        ("tests_review_clipboard.gu", 2),
        ("tests_review_excel.gu", 19),
        ("tests_review_html.gu", 10),
        ("tests_review_parquet.gu", 15),
        ("tests_review_sql.gu", 7),
        ("tests_review_xml.gu", 5),
        ("tests_sas.gu", 128),
        ("tests_spss.gu", 213),
        ("tests_spss_options.gu", 544),
        ("tests_stata.gu", 173),
        ("tests_stata_big.gu", 2),
        ("tests_stata_big_text.gu", 1),
        ("tests_stata_options.gu", 254),
        ("tests_style.gu", 149),
        ("tests_style_excel.gu", 8),
        ("tests_textio.gu", 387),
        ("tests_time.gu", 81),
        ("tests_tzio.gu", 7),
        ("tests_units.gu", 2154),
        ("tests_wide_text.gu", 13),
        ("tests_workbook.gu", 4),
        ("tests_write_permissions.gu", 31),
        ("tests_xls.gu", 129),
        ("tests_xlsb.gu", 86),
        ("tests_xlsx_native.gu", 3),
        ("tests_xml_native.gu", 2),
    ];
    let mut present: Vec<String> = std::fs::read_dir(package())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("tests_") && name.ends_with(".gu"))
        .collect();
    present.sort();
    present.insert(0, "tests.gu".to_string());
    let listed: Vec<&str> = expected.iter().map(|(file, _)| *file).collect();
    assert_eq!(present, listed);

    let copied = Copied::new("all-tests");
    let tested = guion(&copied.0, &["test"]);
    let all = text(&tested);
    assert!(tested.status.success(), "{all}");
    let counts: Vec<usize> = all
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let count = line
                .strip_suffix(" tests passed")
                .or_else(|| line.strip_suffix(" test passed"))?;
            count.parse().ok()
        })
        .collect();
    let wanted: Vec<usize> = expected.iter().map(|(_, count)| *count).collect();
    assert_eq!(counts, wanted, "{listed:?}");
}

/// A server that answers GET with the bytes of the fixture the path names, until `stop` is set.
fn serve_fixtures(
    root: std::path::PathBuf,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (u16, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            let line = String::from_utf8_lossy(&request);
            let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            match std::fs::read(root.join(path.trim_start_matches('/'))) {
                Ok(body) => {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                }
                Err(_) => {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        }
    });
    (port, handle)
}

#[test]
fn every_binary_reader_reads_an_address() {
    let readers = [
        ("frame_read_excel", "binary/xls_basic.xls"),
        ("frame_read_excel", "binary/xlsb_basic.xlsb"),
        ("frame_read_stata", "binary/stata/real/haven_types.dta"),
        ("frame_read_spss", "binary/spss/in/base_c0b.sav"),
        ("frame_read_feather", "binary/arrow/basic_none.feather"),
        ("frame_read_parquet", "parquet/binary.parquet"),
    ];
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (port, server) = serve_fixtures(package().join("fixtures"), stop.clone());
    let dir = std::env::temp_dir().join(format!("guion-frames-url-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("guion.toml"),
        "[project]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n",
    )
    .unwrap();
    let mut source = String::from("import \"pkg:frames/src/lib.gu\"\nimport \"std:text\"\n\nfn show(label: Text, got: Result[Frame, StdError]) -> Unit:\n    match got:\n        Ok(frame):\n            print(label + \" rows \" + int_to_text(frame_rows(frame)))\n        Err(problem):\n            print(label + \" \" + problem.code + \" \" + problem.message)\n\nfn main() -> Unit:\n");
    for (call, file) in readers {
        source.push_str(&format!(
            "    show(\"{file}\", {call}(\"http://127.0.0.1:{port}/{file}\"))\n"
        ));
    }
    source.push_str(&format!(
        "    show(\"sas.gz\", frame_read_sas(\"http://127.0.0.1:{port}/binary/sas/basic_32leraw.sas7bdat.gz\", sas_read_options()))\n    show(\"gone\", frame_read_excel(\"http://127.0.0.1:{port}/nope.xls\"))\n    show(\"gone2\", frame_read_excel(\"http://127.0.0.1:{port}/nope.xlsb\"))\n"
    ));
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
    let ran = guion(
        &dir,
        &["run", "--allow-http-host", "127.0.0.1", "src/main.gu"],
    );
    let shown = text(&ran);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ran.status.success(), "{shown}");
    for (_, file) in readers {
        assert!(
            shown.contains(&format!("{file} rows ")),
            "{file} not read:\n{shown}"
        );
    }
    assert!(shown.contains("sas.gz rows 5"), "{shown}");
    assert!(shown.contains("gone E_FRAME_FORMAT"), "{shown}");
    assert!(shown.contains("the server answered 404"), "{shown}");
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
