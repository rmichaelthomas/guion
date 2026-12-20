//! Every in-memory decompressor stops at what the run's allocation limit still allows, whatever `max_output`
//! says and whatever `[runtime] decompress_limit_bytes` is (1 GiB by default): a small input that expands
//! to more than half the allowance is `E_COMPRESS_LIMIT`, an `Err` the program can handle, and the output is
//! never grown past it. A Parquet file that needs more than the allowance is an `Err` too, not a fault.

use guion_compiler::compile_project_with_roots;
use guion_runtime::{HostPolicy, Runtime};
use std::path::Path;
use std::process::Command;

const ZEROS: usize = 20 * 1024 * 1024;
const LIMIT: usize = 32 * 1024 * 1024;

fn run_guion(source: &str, policy: HostPolicy, root: &Path) -> Result<String, String> {
    std::fs::create_dir_all(root).unwrap();
    let entry = root.join("main.gu");
    std::fs::write(&entry, source).unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(
        &entry,
        root,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let mut runtime = Runtime::new().load(artifact, policy).unwrap();
    runtime
        .invoke("main", vec![])
        .map_err(|error| format!("{} {}", error.code, error.message))?;
    Ok(runtime.take_output())
}

fn python_bombs(root: &Path) {
    let script = format!(
        r#"
import gzip, zlib, bz2, lzma, zipfile, sys
root = sys.argv[1]
data = bytes({ZEROS})
open(root + "/b.gz", "wb").write(gzip.compress(data))
open(root + "/b.zlib", "wb").write(zlib.compress(data))
open(root + "/b.bz2", "wb").write(bz2.compress(data))
open(root + "/b.xz", "wb").write(lzma.compress(data))
with zipfile.ZipFile(root + "/b.zip", "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("big", data)
"#
    );
    let status = Command::new("python3")
        .args(["-I", "-c", &script, root.to_str().unwrap()])
        .status()
        .expect("python3 runs");
    assert!(status.success());
}

#[test]
fn decompressors_stop_at_the_allowance_not_at_the_one_gigabyte_ceiling() {
    let root = std::env::temp_dir().join(format!("guion-decompress-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    python_bombs(&root);
    let zeros = vec![0u8; ZEROS];
    std::fs::write(root.join("b.zst"), guion_vm_core::zstd::compress(&zeros, 3)).unwrap();
    std::fs::write(
        root.join("b.br"),
        guion_vm_core::brotli::compress(&zeros, 5, 22),
    )
    .unwrap();
    std::fs::write(
        root.join("b.lz4"),
        guion_vm_core::lz4_frame::compress(&zeros),
    )
    .unwrap();
    std::fs::write(
        root.join("b.snappy"),
        guion_vm_core::snappy::compress(&zeros),
    )
    .unwrap();
    let source = r#"import "std:compress"
import "std:fs"
import "std:zip"

fn load(name: Text) -> Bytes:
    match read_bytes(name):
        Ok(data):
            return data
        Err(problem):
            return bytes_from_ints([])

fn shown(label: Text, result: Result[Bytes, StdError]) -> Unit:
    match result:
        Ok(data):
            print(label + " ok " + int_to_text(len(data)))
        Err(problem):
            print(label + " " + problem.code)

fn main() -> Unit:
    let huge = 1000000000000
    shown("gzip", gzip_decompress(load("b.gz"), huge))
    shown("zlib", zlib_decompress(load("b.zlib"), huge))
    shown("zstd", zstd_decompress(load("b.zst"), huge))
    shown("snappy", snappy_decompress(load("b.snappy"), huge))
    shown("lz4_frame", lz4_frame_decompress(load("b.lz4"), huge))
    shown("brotli", brotli_decompress(load("b.br"), huge))
    shown("bzip2", bzip2_decompress(load("b.bz2"), huge))
    shown("xz", xz_decompress(load("b.xz"), huge))
    shown("zip", zip_read_entry("b.zip", "big", huge))
"#;
    let policy = HostPolicy {
        file_root: Some(root.clone()),
        allow_file_read: true,
        allocation_limit_bytes: LIMIT,
        ..HostPolicy::default()
    };
    let output = run_guion(source, policy, &root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        output.unwrap(),
        "gzip E_COMPRESS_LIMIT\nzlib E_COMPRESS_LIMIT\nzstd E_COMPRESS_LIMIT\nsnappy E_COMPRESS_LIMIT\n\
         lz4_frame E_COMPRESS_LIMIT\nbrotli E_COMPRESS_LIMIT\nbzip2 E_COMPRESS_LIMIT\nxz E_COMPRESS_LIMIT\n\
         zip E_COMPRESS_LIMIT\n"
    );
}

#[test]
fn an_output_that_fits_the_allowance_still_decompresses() {
    let root = std::env::temp_dir().join(format!("guion-decompress-fits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let small = vec![0u8; 1 << 20];
    std::fs::write(root.join("s.zst"), guion_vm_core::zstd::compress(&small, 3)).unwrap();
    let source = r#"import "std:compress"
import "std:fs"
import "std:zip"

fn main() -> Unit:
    match read_bytes("s.zst"):
        Ok(data):
            match zstd_decompress(data, 1000000000000):
                Ok(out):
                    print("ok " + int_to_text(len(out)))
                Err(problem):
                    print(problem.code)
        Err(problem):
            print("read failed")
"#;
    let policy = HostPolicy {
        file_root: Some(root.clone()),
        allow_file_read: true,
        allocation_limit_bytes: LIMIT,
        ..HostPolicy::default()
    };
    let output = run_guion(source, policy, &root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(output.unwrap(), "ok 1048576\n");
}
