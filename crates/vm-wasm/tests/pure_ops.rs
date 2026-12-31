//! Pure host operations in the browser VM. Each program runs through the wasm ABI and through the
//! native runtime, and the two must give the same transcript, error codes included. These are the
//! operations that once answered `R_HOST_UNSUPPORTED` in the browser though they need no host.

use guion_compiler::compile_project_with_roots;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::PathBuf;

#[path = "common/dump.rs"]
mod dump;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn gub_project(name: &str, source: &str) -> Vec<u8> {
    let dir =
        std::env::temp_dir().join(format!("guion-vm-wasm-pure-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let stdlib = repository().join("language/stdlib");
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{name} does not compile: {error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Text(String),
    Int(String),
    Error(String),
}

fn native(artifact: &[u8], entry: &str) -> Outcome {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut runtime = Runtime::new()
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match runtime.invoke(entry, Vec::new()) {
        Ok(Value::Text(text)) => Outcome::Text(text.to_string()),
        Ok(Value::Int(value)) => Outcome::Int(value.to_string()),
        Ok(other) => panic!("unexpected native value {other:?}"),
        Err(error) => Outcome::Error(error.code),
    }
}

fn browser(artifact: &[u8], entry: &str) -> Outcome {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": entry, "arguments": [],
        "capabilities": [], "limits": {"steps": 5_000_000u64, "allowRaisedSteps": true},
    });
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        artifact,
        request.to_string().as_bytes(),
    ))
    .unwrap();
    if response["ok"] == true {
        let value = &response["value"];
        match value["type"].as_str().unwrap() {
            "Text" => Outcome::Text(value["value"].as_str().unwrap().to_owned()),
            "Int" => Outcome::Int(value["value"].as_str().unwrap().to_owned()),
            other => panic!("unexpected browser value type {other}"),
        }
    } else {
        Outcome::Error(response["code"].as_str().unwrap().to_owned())
    }
}

/// Runs `entry` natively and in the browser; both must give the same outcome, and a transcript
/// must contain every expected fragment (so each case is pinned to a value, not just to agreement).
fn agree(name: &str, source: &str, entry: &str, fragments: &[&str]) {
    let artifact = gub_project(name, source);
    dump::dump_case(
        &format!("pure-{name}"),
        &artifact,
        &guion_json::json!({
            "abi": {"major": 1, "minor": 0}, "entry": entry, "arguments": [],
            "capabilities": [], "limits": {"steps": 5_000_000u64, "allowRaisedSteps": true},
        })
        .to_string(),
    );
    let native_run = native(&artifact, entry);
    let browser_run = browser(&artifact, entry);
    assert_eq!(
        browser_run, native_run,
        "{name}: browser differs from native"
    );
    let Outcome::Text(transcript) = native_run else {
        panic!("{name}: expected a transcript, got {native_run:?}");
    };
    for fragment in fragments {
        assert!(
            transcript.contains(fragment),
            "{name}: `{fragment}` missing from {transcript}"
        );
    }
}

#[test]
fn browser_file_error_accessors_and_numeric_parsing_match_native() {
    agree(
        "file-errors",
        r#"import "std:text"
fn describe(result: Result[Int, FileError]) -> Text:
    match result:
        Ok(value):
            return "ok " + int_to_text(value)
        Err(problem):
            return file_error_code(problem) + "@" + int_to_text(file_error_line(problem)) + ":" + int_to_text(file_error_column(problem)) + " " + file_error_message(problem)

fn describe_float(result: Result[Float64, FileError]) -> Text:
    match result:
        Ok(value):
            return "ok " + float_to_text(value)
        Err(problem):
            return file_error_code(problem) + " " + file_error_message(problem)

fn transcript() -> Text:
    return describe(text_parse_int("42")) + "|" + describe(text_parse_int("-17")) + "|" + describe(text_parse_int("4x")) + "|" + describe(text_parse_int("123456789012345678901234567890")) + "|" + describe_float(text_parse_float("2.5")) + "|" + describe_float(text_parse_float("nope")) + "|" + describe_float(text_parse_float("1e999"))

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "ok 42|ok -17|E_INT_PARSE@",
            " expected a signed base-10 integer|ok 123456789012345678901234567890|ok 2.5|",
            "E_FLOAT_PARSE expected a decimal floating-point number|E_FLOAT_PARSE floating-point value must be finite",
        ],
    );
}

#[test]
fn browser_option_lookups_csv_semver_cli_and_time_match_native() {
    agree(
        "data-library",
        r#"import "std:collections"
import "std:csv"
import "std:semver"
import "std:cli"
import "std:time"
import "std:text"

fn show_option(value: Option[Text]) -> Text:
    match value:
        Some(found):
            return "some " + found
        None:
            return "none"

fn show_date(result: Result[Date, FileError]) -> Text:
    match result:
        Ok(date):
            return int_to_text(date.year) + "-" + int_to_text(date.month) + "-" + int_to_text(date.day)
        Err(problem):
            return file_error_code(problem)

fn show_instant(result: Result[Instant, FileError]) -> Text:
    match result:
        Ok(instant):
            return format_utc(instant) + " " + format_utc_date(instant) + " " + int_to_text(instant.unix_microseconds)
        Err(problem):
            return file_error_code(problem)

fn show_version(result: Result[SemVer, FileError]) -> Text:
    match result:
        Ok(version):
            return version.major + "." + version.minor + "." + version.patch + "/" + text_join(version.prerelease, ".")
        Err(problem):
            return file_error_code(problem)

fn compare(left: Text, right: Text) -> Text:
    return int_to_text(compare_versions(unwrap(parse_version(left)), unwrap(parse_version(right))))

fn show_cli(result: Result[CliArgs, FileError]) -> Text:
    match result:
        Ok(parsed):
            return text_join(parsed.positionals, ",") + "/" + text_join(unwrap(map_get(parsed.values, "name")), ",")
        Err(problem):
            return file_error_code(problem)

fn show_csv(result: Result[Text, FileError]) -> Text:
    match result:
        Ok(encoded):
            return encoded
        Err(problem):
            return file_error_code(problem)

fn transcript() -> Text:
    let names = ["a", "b"]
    let counts = {"x": "1"}
    let options = [CliOption("name", true, true, false)]
    return show_option(list_get_text(names, 1)) + "|" + show_option(list_get_text(names, 2)) + "|" + show_option(list_get_text(names, -1)) + "|" + show_option(map_get_text(counts, "x")) + "|" + show_option(map_get_text(counts, "y")) + "\n" + show_csv(csv_encode_rows([["a", "b,c"], ["say \"hi\"", "d"]])) + "\n" + show_date(parse_date("2026-11-25")) + "|" + show_date(parse_date("2026-13-01")) + "|" + show_instant(parse_timestamp("2026-11-25T10:30:00Z")) + "|" + show_instant(parse_timestamp("nope")) + "\n" + show_version(parse_version("1.2.3-rc.1+b5")) + "|" + show_version(parse_version("1.2")) + "|" + compare("1.0.0", "1.0.0-rc.1") + "|" + compare("1.0.0", "2.0.0") + "|" + compare("1.0.0", "1.0.0+x") + "\n" + show_cli(parse_cli(["--name", "a", "p", "--name", "b"], options)) + "|" + show_cli(parse_cli(["--bogus"], options)) + "|" + time_zone_data_version()

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "some b|none|none|some 1|none\n",
            "a,\"b,c\"\n\"say \"\"hi\"\"\",d\n",
            "2026-11-25|",
            "|2026-11-25T10:30:00",
            "1.2.3/rc.1|",
            "|1|-1|0\n",
            "p/a,b|",
        ],
    );
}

#[test]
fn browser_core_count_is_one() {
    let artifact = gub_project(
        "core-count",
        "import \"std:process\"\nfn count() -> Int:\n    return core_count()\nfn main() -> Int:\n    return 0\n",
    );
    assert_eq!(browser(&artifact, "count"), Outcome::Int("1".to_owned()));
}

#[test]
fn browser_unicode_text_functions_match_native() {
    agree(
        "unicode-text",
        r#"import "std:text"

fn normalized(value: Text, form: Text) -> Text:
    match text_normalize(value, form):
        Ok(done):
            return int_to_text(len(done))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    return text_casefold("Stra\u{df}e \u{130} SIGMA \u{3a3}") + "|" + text_collapse_whitespace("  a \t b\n\nc  ") + "|" + normalized("e\u{301}", "NFC") + normalized("\u{e9}", "NFD") + normalized("x", "NFX")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["strasse i\u{307} sigma \u{3c3}|a b c|12E_NORMALIZATION_FORM"],
    );
}

#[test]
fn browser_hmac_sha256_matches_native_and_rfc_4231() {
    agree(
        "hmac",
        r#"import "std:crypto"
import "std:encoding"

fn yes(value: Bool) -> Text:
    if value:
        return "true"
    return "false"

fn transcript() -> Text:
    let key = bytes_from_text("Jefe")
    let body = bytes_from_text("what do ya want for nothing?")
    let tag = crypto_hmac_sha256(key, body)
    let ok = crypto_verify_hmac_sha256(key, body, tag)
    let bad = crypto_verify_hmac_sha256(key, body, bytes_from_text("nope"))
    return hex_encode(tag) + "|" + yes(ok) + "|" + yes(bad)

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843|true|false"],
    );
}

#[test]
fn browser_gzip_and_zlib_match_native() {
    agree(
        "compress",
        r#"import "std:compress"
import "std:encoding"

fn failure(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return "ok"
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let data = bytes_from_text("hello hello hello hello")
    let gz = gzip_compress(data)
    let zl = zlib_compress(data)
    let first = gzip_decompress(gz, 1000)
    let second = zlib_decompress(zl, 1000)
    return failure(gzip_decompress(gz, 5)) + "|" + failure(zlib_decompress(bytes_from_text("junk"), 100)) + "|" + failure(gzip_decompress(gz, -1)) + "|" + failure(first) + "|" + failure(second) + "|" + text_from_bytes_lossy(unwrap(first)) + "|" + text_from_bytes_lossy(unwrap(second))

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "E_COMPRESS_LIMIT|E_COMPRESS_CORRUPT|",
            "|E_COMPRESS_ARGUMENT|ok|ok|hello hello hello hello|hello hello hello hello",
        ],
    );
}

#[test]
fn browser_zstd_snappy_and_lz4_match_native() {
    agree(
        "compress-codecs",
        r##"import "std:compress"
import "std:encoding"

fn failure(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return "ok"
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let data = bytes_from_text("hello hello hello hello, snappy and lz4 and zstd!")
    let z = zstd_compress(data)
    let s = snappy_compress(data)
    let l = lz4_compress(data)
    let back = text_from_bytes_lossy(unwrap(zstd_decompress(z, 1000))) + "|" + text_from_bytes_lossy(unwrap(snappy_decompress(s, 1000))) + "|" + text_from_bytes_lossy(unwrap(lz4_decompress(l, 1000)))
    let limits = failure(zstd_decompress(z, 5)) + " " + failure(snappy_decompress(s, 5)) + " " + failure(lz4_decompress(l, 5))
    let arguments = failure(zstd_decompress(z, -1)) + " " + failure(snappy_decompress(s, -1)) + " " + failure(lz4_decompress(l, -1))
    let junk = failure(zstd_decompress(bytes_from_text("junk"), 100)) + " " + failure(snappy_decompress(bytes_from_text(""), 100)) + " " + failure(lz4_decompress(bytes_from_text(""), 100))
    return back + "#" + limits + "#" + arguments + "#" + junk

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "hello hello hello hello, snappy and lz4 and zstd!|hello hello hello hello, snappy and lz4 and zstd!|hello hello hello hello, snappy and lz4 and zstd!#",
            "#E_COMPRESS_LIMIT E_COMPRESS_LIMIT E_COMPRESS_LIMIT#E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT#E_COMPRESS_CORRUPT E_COMPRESS_TRUNCATED E_COMPRESS_TRUNCATED",
        ],
    );
}

#[test]
fn browser_zstd_levels_dictionaries_parallel_and_long_match_native() {
    agree(
        "compress-zstd-levels",
        r##"import "std:compress"
import "std:encoding"

fn hex_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(data)
        Err(problem):
            return problem.code

fn sample(n: Int) -> Bytes:
    return bytes_from_text("record " + int_to_text(n) + ": the quick brown fox jumps over the lazy dog, id=" + int_to_text(n * 7919 % 1000) + ";")

fn transcript() -> Text:
    let data = bytes_from_text("hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!")
    let low = hex_of(zstd_compress_level(data, 1))
    let mid = hex_of(zstd_compress_level(data, 3))
    let high = hex_of(zstd_compress_level(data, 19))
    let round = text_from_bytes_lossy(unwrap(zstd_decompress(unwrap(zstd_compress_level(data, 19)), 1000)))
    let parallel = hex_of(zstd_compress_parallel(data, 7, 3))
    let long = hex_of(zstd_compress_long(data, 5, 12))
    let window = text_from_bytes_lossy(unwrap(zstd_decompress_window(unwrap(zstd_compress_long(data, 5, 12)), 1000, 12)))
    let samples = [sample(1), sample(2), sample(3), sample(4), sample(5), sample(6), sample(7), sample(8), sample(9), sample(10), sample(11), sample(12)]
    let dictionary = hex_of(zstd_train_dictionary(samples, 512))
    let errors = hex_of(zstd_compress_level(data, 0)) + " " + hex_of(zstd_compress_level(data, 20)) + " " + hex_of(zstd_compress_long(data, 3, 9)) + " " + hex_of(zstd_decompress_window(unwrap(zstd_compress_level(data, 3)), 1000, 40))
    return low + "#" + mid + "#" + high + "#" + round + "#" + parallel + "#" + long + "#" + window + "#" + dictionary + "#" + errors

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "#hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!#",
            "E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT",
        ],
    );
}

#[test]
fn browser_deflate_matches_native() {
    agree(
        "compress-deflate",
        r##"import "std:compress"
import "std:encoding"

fn hex_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(data)
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let data = bytes_from_text("hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!")
    var streams = ""
    var level = 0
    while level <= 9:
        set streams = streams + hex_of(deflate_compress(data, level)) + "," + hex_of(zlib_compress_level(data, level)) + "," + hex_of(gzip_compress_level(data, level)) + ";"
        set level = level + 1
    let round = text_from_bytes_lossy(unwrap(deflate_decompress(unwrap(deflate_compress(data, 9)), 1000)))
    let sums = int_to_text(crc32(data)) + " " + int_to_text(adler32(data)) + " " + int_to_text(crc32_update(crc32(bytes_slice(data, 0, 7)), bytes_slice(data, 7, 100)) - crc32(bytes_slice(data, 0, 100)))
    let errors = hex_of(deflate_compress(data, 10)) + " " + hex_of(deflate_decompress(unwrap(deflate_compress(data, 6)), 5)) + " " + hex_of(deflate_decompress(bytes_from_text(""), 100))
    let dictionary = bytes_from_text("the quick brown fox jumps over the lazy dog; hello hello")
    var dicts = ""
    var dl = 0
    while dl <= 9:
        set dicts = dicts + hex_of(zlib_compress_with_dictionary(data, dictionary, dl)) + "," + hex_of(deflate_compress_with_dictionary(data, dictionary, dl)) + ";"
        set dl = dl + 1
    let packed = unwrap(zlib_compress_with_dictionary(data, dictionary, 6))
    let back = text_from_bytes_lossy(unwrap(zlib_decompress_with_dictionary(packed, dictionary, 1000))) + "|" + text_from_bytes_lossy(unwrap(deflate_decompress_with_dictionary(unwrap(deflate_compress_with_dictionary(data, dictionary, 6)), dictionary, 1000)))
    let dict_errors = hex_of(zlib_decompress_with_dictionary(packed, bytes_from_text("other"), 1000)) + " " + hex_of(zlib_decompress(packed, 1000)) + " " + hex_of(zlib_decompress_with_dictionary(packed, dictionary, 5)) + " " + hex_of(zlib_compress_with_dictionary(data, dictionary, 10))
    return streams + "#" + round + "#" + sums + "#" + errors + "#" + dicts + "#" + back + "#" + dict_errors

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "#hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!#",
            "#E_COMPRESS_ARGUMENT E_COMPRESS_LIMIT E_COMPRESS_TRUNCATED#",
            "E_COMPRESS_CORRUPT E_COMPRESS_CORRUPT E_COMPRESS_LIMIT E_COMPRESS_ARGUMENT",
        ],
    );
}

#[test]
fn browser_zip_bytes_functions_match_native() {
    agree(
        "zip-bytes",
        r##"import "std:zip"
import "std:encoding"
import "std:crypto"

fn describe(result: Result[List[ZipEntry], StdError]) -> Text:
    match result:
        Ok(entries):
            var out = ""
            for e in entries:
                set out = out + e.name + "|" + int_to_text(e.size) + "|" + e.method + "|" + e.kind + "|" + int_to_text(e.mode) + "|" + int_to_text(e.modified) + "|" + e.comment + ";"
            return out
        Err(problem):
            return problem.code

fn hex_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(crypto_sha256(data)) + "/" + int_to_text(len(data))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let entries = [ZipInput("a.txt", bytes_from_text("alpha alpha alpha alpha"), 0, 0, "first"), ZipInput("d/", bytes_from_text(""), 0, 0, ""), ZipInput("d/b.txt", bytes_from_text("beta beta beta beta beta beta beta beta"), 493, 1700000000, "second \u{e9}")]
    let stored = zip_pack_comment(entries, 0, "archive comment")
    let packed = zip_pack_comment(entries, 6, "archive comment")
    let plain = zip_pack(entries, 9)
    var out = hex_of(stored) + "#" + hex_of(packed) + "#" + hex_of(plain) + "#"
    set out = out + describe(zip_list_bytes(unwrap(packed))) + "#" + unwrap(zip_comment_bytes(unwrap(packed))) + "#"
    set out = out + hex_of(zip_read_entry_bytes(unwrap(packed), "d/b.txt", 1000)) + "#" + hex_of(zip_read_entry_bytes(unwrap(packed), "d/b.txt", 5)) + "#" + hex_of(zip_read_entry_bytes(unwrap(packed), "missing", 5)) + "#"
    let encrypted = unwrap(hex_decode("504b03040a00090000009b2c845dd21b9af5190000000d00000005001c00612e7478745554090003f6c1126bf6c1126b75780b000104f50100000400000000ff4316363c5c92e86dea890447ea31dc25b60845dc35ef510f504b0708d21b9af5190000000d000000504b01021e030a00090000009b2c845dd21b9af5190000000d000000050018000000000001000000a48100000000612e7478745554050003f6c1126b75780b000104f50100000400000000504b050600000000010001004b000000680000000000"))
    set out = out + hex_of(zip_read_entry_bytes_password(encrypted, "a.txt", 100, "hunter2")) + "#" + hex_of(zip_read_entry_bytes_password(encrypted, "a.txt", 100, "wrong")) + "#" + hex_of(zip_read_entry_bytes(encrypted, "a.txt", 100)) + "#"
    set out = out + hex_of(zip_pack([ZipInput("../x", bytes_from_text("x"), 0, 0, "")], 6)) + "#" + describe(zip_list_bytes(bytes_from_text("not a zip file at all, just some text")))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "archive comment",
            "E_ZIP_PASSWORD",
            "E_ZIP_PATH",
            "E_COMPRESS_LIMIT",
            "E_ZIP_NOT_FOUND",
            "E_ZIP_FORMAT",
            "d/b.txt|",
        ],
    );
}

#[test]
fn browser_bzip2_and_xz_match_native() {
    agree(
        "compress-bzip2-xz",
        r##"import "std:compress"
import "std:encoding"
import "std:crypto"
import "std:zip"

fn sample(size: Int) -> Bytes:
    var parts: List[Bytes] = []
    var n = 0
    var total = 0
    while total < size:
        let piece = bytes_from_text("record " + int_to_text(n) + ": the quick brown fox jumps over the lazy dog, id=" + int_to_text(n * 7919 % 1000) + ";\n")
        set parts = list_push(parts, piece)
        set total = total + len(piece)
        set n = n + 1
    return bytes_join(parts)

fn code_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(crypto_sha256(data))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let data = sample(60000)
    var out = ""
    for level in [1, 5, 9]:
        let packed = unwrap(bzip2_compress_level(data, level))
        let back = unwrap(bzip2_decompress(packed, 100000))
        set out = out + "bz" + int_to_text(level) + ":" + int_to_text(len(packed)) + ":" + hex_encode(crypto_sha256(packed)) + ":" + hex_encode(crypto_sha256(back)) + "|"
    for preset in [0, 3, 6, 9]:
        let packed = unwrap(xz_compress_preset(data, preset, preset == 3, "crc64"))
        let back = unwrap(xz_decompress(packed, 100000))
        set out = out + "xz" + int_to_text(preset) + ":" + int_to_text(len(packed)) + ":" + hex_encode(crypto_sha256(packed)) + ":" + hex_encode(crypto_sha256(back)) + "|"
    set out = out + code_of(xz_compress_filters(data, "delta:dist=4,lzma2:preset=2", "sha256")) + "|"
    set out = out + code_of(xz_compress_filters(data, "x86,lzma2:preset=1", "crc32")) + "|"
    set out = out + code_of(lzma_alone_compress(data, 4, false)) + "|"
    set out = out + code_of(lzma_raw_compress(data, "lzma2:preset=3")) + "|"
    let ent = ZipInput("a.txt", data, 420, 315532800, "")
    set out = out + code_of(zip_pack_method([ent], "bzip2", 6, "")) + "|" + code_of(zip_pack_method([ent], "lzma", 6, "")) + "|"
    set out = out + code_of(xz_decompress(bytes_from_text("nope"), 100)) + "," + code_of(bzip2_decompress(bytes_from_text("nope"), 100)) + "," + code_of(bzip2_compress_level(data, 0)) + "," + code_of(xz_decompress_memlimit(xz_compress(data), 100000, 1))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "bz1:",
            "bz9:",
            "xz0:",
            "xz9:",
            "E_COMPRESS_MEMLIMIT",
            "E_COMPRESS_ARGUMENT",
        ],
    );
}

#[test]
fn browser_brotli_matches_native() {
    agree(
        "compress-brotli",
        r##"import "std:compress"
import "std:encoding"

fn hex_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(data)
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let data = bytes_from_text("hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!")
    let best = hex_encode(brotli_compress(data))
    let fast = hex_of(brotli_compress_level(data, 0, 16))
    let two = hex_of(brotli_compress_level(data, 1, 10))
    let mid = hex_of(brotli_compress_level(data, 5, 22))
    let wide = brotli_compress_level(data, 6, 26)
    let round = text_from_bytes_lossy(unwrap(brotli_decompress(brotli_compress(data), 1000)))
    let window = text_from_bytes_lossy(unwrap(brotli_decompress_window(unwrap(wide), 1000, 26)))
    let refused = hex_of(brotli_decompress(unwrap(wide), 1000))
    let errors = hex_of(brotli_compress_level(data, 12, 22)) + " " + hex_of(brotli_compress_level(data, 5, 9)) + " " + hex_of(brotli_decompress(brotli_compress(data), 5)) + " " + hex_of(brotli_decompress(brotli_compress(data), -1)) + " " + hex_of(brotli_decompress(bytes_from_text(""), 100))
    return best + "#" + fast + "#" + two + "#" + mid + "#" + round + "#" + window + "#" + refused + "#" + errors

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "#hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!#hello hello hello hello, the quick brown fox jumps over the lazy dog; the quick brown fox again and again, hello hello hello!#",
            "#E_COMPRESS_ARGUMENT E_COMPRESS_ARGUMENT E_COMPRESS_LIMIT E_COMPRESS_ARGUMENT E_COMPRESS_TRUNCATED",
        ],
    );
}

#[test]
fn browser_brotli_large_inputs_match_native() {
    agree(
        "compress-brotli-large",
        r##"import "std:compress"
import "std:encoding"
import "std:crypto"

fn sample(size: Int) -> Bytes:
    var parts: List[Bytes] = []
    var n = 0
    var total = 0
    while total < size:
        let piece = bytes_from_text("record " + int_to_text(n) + ": the quick brown fox jumps over the lazy dog, id=" + int_to_text(n * 7919 % 1000) + ";\n")
        set parts = list_push(parts, piece)
        set total = total + len(piece)
        set n = n + 1
    return bytes_join(parts)

fn digest(quality: Int, window: Int, data: Bytes) -> Text:
    let packed = unwrap(brotli_compress_level(data, quality, window))
    let back = unwrap(brotli_decompress(packed, 10000000))
    return int_to_text(quality) + "/" + int_to_text(window) + ":" + int_to_text(len(packed)) + ":" + hex_encode(crypto_sha256(packed)) + ":" + hex_encode(crypto_sha256(back))

fn transcript() -> Text:
    let data = sample(120000)
    var out = ""
    for quality in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]:
        set out = out + digest(quality, 18 + quality % 5, data) + "|"
    return out + hex_encode(crypto_sha256(data))

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["0/18:", "|11/"],
    );
}

#[test]
fn browser_yaml_and_toml_match_native() {
    agree(
        "yaml-toml",
        r#"import "std:yaml"
import "std:toml"
import "std:json"
import "std:types"

fn yaml_text(source: Text) -> Text:
    match yaml_parse(source):
        Ok(value):
            return json_stringify(value)
        Err(problem):
            return problem.code + "@" + int_to_text(problem.line) + ":" + int_to_text(problem.column)

fn yes(value: Bool) -> Text:
    if value:
        return "true"
    return "false"

fn toml_text(source: Text) -> Text:
    match toml_parse(source):
        Err(problem):
            return problem.code
        Ok(document):
            let title = unwrap(toml_get_text(document, ["title"]))
            let port = unwrap(toml_get_int(document, ["server", "port"]))
            let debug = unwrap(toml_get_bool(document, ["server", "debug"]))
            let has_missing = toml_has(document, ["nope"])
            let put = toml_put_text(document, ["server", "name"], "edge")
            let more = toml_put_int(document, ["server", "workers"], 4)
            let flag = toml_put_bool(document, ["server", "tls"], true)
            return title + "|" + int_to_text(port) + "|" + yes(debug) + "|" + yes(has_missing) + "|" + toml_render(document)

fn transcript() -> Text:
    return yaml_text("a: 1\nb: [x, true]\n") + "|" + yaml_text("a: [") + "|" + toml_text("title = \"t\"\n[server]\nport = 8080\ndebug = false\n") + "|" + toml_text("= broken")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "{\"a\":1,\"b\":[\"x\",true]}|YAML_SYNTAX@1:4|t|8080|false|false|title = \"t\"",
            "name = \"edge\"\nworkers = 4\ntls = true\n|E_TOML_PARSE",
        ],
    );
}

#[test]
fn browser_toml_text_lists_and_keys_match_native() {
    agree(
        "toml-lists",
        r#"import "std:toml"
import "std:text"
import "std:types"

fn show(result: Result[List[Text], StdError]) -> Text:
    match result:
        Ok(items):
            return "[" + text_join(items, "|") + "]"
        Err(problem):
            return problem.code + ": " + problem.message

fn transcript() -> Text:
    let document = unwrap(toml_parse("top = 1\nkeep = [\"a\", \"b\"]\nbad = [1]\n[rule.y]\nn = 1\n[rule.x]\nn = 2\n"))
    return show(toml_get_text_list(document, ["keep"])) + show(toml_get_text_list(document, ["bad"])) + show(toml_get_text_list(document, ["top"])) + show(toml_keys(document, [])) + show(toml_keys(document, ["rule"])) + show(toml_keys(document, ["top"]))

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "[a|b]E_TOML_TYPE: bad[0] must be textE_TOML_TYPE: top must be an array of text[top|keep|bad|rule][y|x]E_TOML_TYPE: top must be a table",
        ],
    );
}

#[test]
fn browser_http_response_accessors_match_native() {
    agree(
        "http-response",
        r#"import "std:http"
import "std:json"
import "std:encoding"

fn response(body: Bytes) -> HttpResponse:
    return HttpResponse(200, {}, body)

fn show_text(result: Result[Text, HttpError]) -> Text:
    match result:
        Ok(value):
            return "text " + value
        Err(problem):
            return http_error_code(problem) + " " + http_error_message(problem)

fn show_json(result: Result[Json, StdError]) -> Text:
    match result:
        Ok(value):
            return "json " + json_stringify(value)
        Err(problem):
            return problem.code

fn transcript() -> Text:
    return show_text(http_response_text(response(bytes_from_text("hello")))) + "|" + show_text(http_response_text(response(bytes_from_ints([255])))) + "|" + show_json(http_response_json(response(bytes_from_text("{\"a\": 1}")))) + "|" + show_json(http_response_json(response(bytes_from_text("{"))))

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["text hello|R_HTTP_ENCODING HTTP response body is not valid UTF-8|json {\"a\":1}|R_JSON_PARSE"],
    );
}

#[test]
fn browser_json_column_and_pairs_operations_match_native() {
    agree(
        "json-columns",
        r#"import "std:json"
import "std:text"

fn ints(values: List[Int]) -> Text:
    var out = ""
    var index = 0
    while index < len(values):
        set out = out + int_to_text(values[index]) + ","
        set index = index + 1
    return out

fn projected(source: Text) -> Text:
    match json_project_columns(source, ["rows"], ["score"]):
        Ok(value):
            return json_stringify(value)
        Err(problem):
            return json_error_code(problem)

fn transcript() -> Text:
    let rows = unwrap(json_parse("[{\"n\":9007199254740993,\"kind\":\"b\"},{\"n\":-7,\"kind\":\"a\"},{\"n\":12,\"kind\":\"b\"}]"))
    let categories = json_text_categories(rows, "kind")
    let groups = {"x": ["1", "2"], "y": ["3"]}
    return ints(json_int_column(rows, "n")) + "|" + ints(json_as_int_list(json_get(categories, "codes"))) + "|" + json_stringify(json_get(categories, "labels")) + "|" + json_stringify(json_text_categories_values(json_array())) + "|" + json_stringify_pairs(groups, "k", "v") + "|" + projected("{\"rows\":[{\"score\":1.5}]}") + "|" + projected("{")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "9007199254740993,-7,12,|0,1,0,|[\"b\",\"a\"]|",
            "[{\"k\":\"x\",\"v\":\"1\"},{\"k\":\"x\",\"v\":\"2\"},{\"k\":\"y\",\"v\":\"3\"}]|",
        ],
    );
}

/// Column operations fail the same way in both VMs when the data has the wrong shape.
#[test]
fn browser_json_column_errors_match_native() {
    for (name, body, code) in [
        (
            "int-column-type",
            "len(json_int_column(unwrap(json_parse(\"[{\\\"n\\\":1.5}]\")), \"n\"))",
            "R_JSON_TYPE",
        ),
        (
            "int-list-type",
            "len(json_as_int_list(unwrap(json_parse(\"[1, 2.5]\"))))",
            "R_JSON_TYPE",
        ),
    ] {
        let artifact = gub_project(
            name,
            &format!("import \"std:json\"\nfn run() -> Int:\n    return {body}\nfn main() -> Int:\n    return 0\n"),
        );
        let expected = Outcome::Error(code.to_owned());
        assert_eq!(native(&artifact, "run"), expected, "native {name}");
        assert_eq!(browser(&artifact, "run"), expected, "browser {name}");
    }
}

/// `try_map_list` runs in the browser and gives a `TaskError` for an item that faults, so the
/// accessors on it must run there too.
#[test]
fn browser_task_error_accessors_match_native() {
    agree(
        "task-errors",
        r#"import "std:text"

fn inverse(x: Int) -> Int:
    assert(x > 0)
    return 10 + x

fn describe(result: Result[Int, TaskError]) -> Text:
    match result:
        Ok(value):
            return "ok " + int_to_text(value)
        Err(problem):
            return task_code(problem) + "@" + int_to_text(task_index(problem)) + " " + task_message(problem)

fn transcript() -> Text:
    let results = try_map_list([5, 0, 2], inverse)
    return describe(results[0]) + "|" + describe(results[1]) + "|" + describe(results[2])

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "ok 15|R_ASSERTION@1 assertion failed\n  left: 0\n  right: 0|",
            "ok 12",
        ],
    );
}

/// Everything that needs a host capability still answers `R_HOST_UNSUPPORTED` in the browser, one
/// operation per class listed in `docs/browser.md`.
#[test]
fn host_capability_operations_stay_unsupported_in_the_browser() {
    let cases: [(&str, &str); 29] = [
        ("args", "let value = args()"),
        ("env", "let value = env(\"HOME\")"),
        ("read_text", "let value = read_text(\"a\")"),
        ("write_text", "let value = write_text(\"a\", \"b\")"),
        ("fs_walk", "let value = fs_walk(\".\")"),
        ("file_open_lines", "let value = file_open_lines(\"a\")"),
        (
            "csv_read_columns",
            "let value = csv_read_columns(\"a\", {})",
        ),
        (
            "http_get",
            "let value = http_get(\"http://example.invalid\")",
        ),
        ("unix_time_ms", "let value = unix_time_ms()"),
        ("time_today_local", "let value = time_today_local()"),
        (
            "crypto_random_bytes",
            "let value = native_crypto_random_bytes(4)",
        ),
        (
            "crypto_rsa_sign",
            "let value = native_crypto_rsa_sign(bytes_from_text(\"a\"), bytes_from_text(\"b\"), \"pss-sha256\")",
        ),
        (
            "crypto_ecdsa_p256_sign",
            "let value = native_crypto_ecdsa_p256_sign(bytes_from_text(\"a\"), bytes_from_text(\"b\"))",
        ),
        (
            "crypto_rsa_public_key",
            "let value = native_crypto_rsa_public_key(bytes_from_text(\"a\"))",
        ),
        (
            "crypto_ecdsa_p256_public_key",
            "let value = native_crypto_ecdsa_p256_public_key(bytes_from_text(\"a\"))",
        ),
        ("stdin", "let value = native_stdin_read_line()"),
        ("eprint", "eprint(\"x\")"),
        ("sqlite_open", "let value = native_sqlite_open(\"a\")"),
        ("log_append", "let value = native_log_append(\"a\", \"b\")"),
        (
            "log_default_level",
            "let value = native_log_default_level()",
        ),
        ("fs_exists", "let value = native_fs_exists(\"a\")"),
        (
            "process_run",
            "let value = native_process_run(\"a\", [], \"\")",
        ),
        (
            "net_tcp_listen",
            "let value = native_net_tcp_listen(\"127.0.0.1\", 0)",
        ),
        (
            "tls_connect",
            "let value = native_tls_connect(\"a\", 1, 1, \"b\")",
        ),
        ("parquet_schema", "let value = native_parquet_schema(\"a\")"),
        ("parquet_rows", "let value = native_parquet_rows(\"a\")"),
        (
            "parquet_read_columns",
            "let value = native_parquet_read_columns(\"a\", [])",
        ),
        (
            "parquet_read_columns_bytes",
            "let value = native_parquet_read_columns_bytes(bytes_from_text(\"a\"), [])",
        ),
        (
            "parquet_write_columns",
            "let value = native_parquet_write_columns(\"a\", [], \"none\")",
        ),
    ];
    for (name, body) in cases {
        let artifact = gub_project(
            &format!("unsupported-{name}"),
            &format!(
                "fn run() -> Int:\n    {body}\n    return 0\nfn main() -> Int:\n    return 0\n"
            ),
        );
        assert_eq!(
            browser(&artifact, "run"),
            Outcome::Error("R_HOST_UNSUPPORTED".to_owned()),
            "{name}"
        );
    }
}

/// The keyed Parquet functions read and write files, like the older ones.
#[test]
fn keyed_parquet_operations_are_unsupported_in_the_browser() {
    for (name, body) in [
        ("schema", "let value = parquet_schema_with(\"a\", parquet_keys_none())"),
        ("rows", "let value = parquet_rows_with(\"a\", parquet_keys_none())"),
        ("read", "let value = parquet_read_columns_with(\"a\", [], parquet_keys_none())"),
        (
            "read-bytes",
            "let value = parquet_read_columns_bytes_with(bytes_from_text(\"a\"), [], parquet_keys_none())",
        ),
        (
            "write",
            "let value = parquet_write_columns_with(\"a\", [], \"none\", parquet_keys_none())",
        ),
    ] {
        let artifact = gub_project(
            &format!("keyed-parquet-{name}"),
            &format!(
                "import \"std:parquet\"\nfn run() -> Int:\n    {body}\n    return 0\nfn main() -> Int:\n    return 0\n"
            ),
        );
        assert_eq!(
            browser(&artifact, "run"),
            Outcome::Error("R_HOST_UNSUPPORTED".to_owned()),
            "{name}"
        );
    }
}

/// Resolving a local time and reading a calendar need no host: Guion's own time zone data and
/// iCalendar reader are in the module.
#[test]
fn browser_local_times_and_calendars_match_native() {
    agree(
        "local-times",
        r#"import "std:time"
import "std:calendar"

fn transcript() -> Text:
    let fold = resolve_local(LocalDateTime(2026, 11, 1, 1, 30, 0, 0), "America/New_York")
    let unknown = resolve_local(LocalDateTime(2026, 1, 1, 0, 0, 0, 0), "Nowhere")
    let events = calendar_parse("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Paris:20260701T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    let bad = calendar_parse("nothing")
    return to_text(fold) + "|" + to_text(unknown) + "|" + to_text(events) + "|" + to_text(bad)

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["fold", "E_TIMEZONE_UNKNOWN", "Europe/Paris", "E_ICAL"],
    )
}

#[test]
fn browser_list_toolkit_matches_native() {
    agree(
        "list-toolkit",
        r#"import "std:text"

fn show(xs: List[Int]) -> Text:
    var out = "["
    for x in xs:
        set out = out + int_to_text(x) + ","
    return out + "]"

fn show_option(value: Option[Int]) -> Text:
    if is_some(value):
        return "some " + int_to_text(unwrap(value))
    return "none"

fn show_float_option(value: Option[Float64]) -> Text:
    if is_some(value):
        return "some " + float_to_text(unwrap(value))
    return "none"

fn yes(value: Bool) -> Text:
    if value:
        return "true"
    return "false"

fn transcript() -> Text:
    let xs = [5, 3, 9, 3]
    let empty: List[Int] = []
    let fs = [2.5, -1.5, 4.0]
    let words = ["b", "a", "b"]
    return show(list_slice(xs, 1, 3)) + "|" + show(xs + [7]) + "|" + show(list_concat(xs, empty)) + "|" + show(list_reverse(xs)) + "|" + yes(list_contains(xs, 9)) + yes(list_contains(words, "z")) + "|" + show_option(list_index_of(xs, 3)) + "|" + show_option(list_index_of(xs, 4)) + "|" + int_to_text(list_count(xs, 3)) + "|" + show(list_range(0, 4)) + "|" + show(list_range_step(10, 0, -4)) + "|" + int_to_text(list_sum(xs)) + "|" + float_to_text(list_sum(fs)) + "|" + show_option(list_min(xs)) + "|" + show_option(list_max(empty)) + "|" + show_float_option(list_min(fs)) + "|" + show_float_option(list_max(fs)) + "|" + show(list_argsort(xs)) + "|" + show(list_argsort(words)) + "|" + show(list_take(xs, list_argsort(xs))) + "|" + show(sort(xs))

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "[3,9,]|[5,3,9,3,7,]|[5,3,9,3,]|[3,9,3,5,]|truefalse|some 1|none|2|[0,1,2,3,]|[10,6,2,]|20|",
            "|some 3|none|some -1.5|some 4|[1,3,0,2,]|[1,0,2,]|[3,3,5,9,]|[3,3,5,9,]",
        ],
    );
}

#[test]
fn browser_list_toolkit_errors_match_native() {
    for (name, call) in [
        ("slice-order", "list_slice([1, 2, 3], 2, 1)"),
        ("slice-range", "list_slice([1, 2, 3], 0, 9)"),
        ("take-index", "list_take([1, 2, 3], [3])"),
        ("range-step", "list_range_step(0, 4, 0)"),
        ("range-limit", "list_range(0, 100000000)"),
    ] {
        let source = format!("fn main() -> Int:\n    return len({call})\n");
        let artifact = gub_project(name, &source);
        let native_run = native(&artifact, "main");
        let browser_run = browser(&artifact, "main");
        assert!(
            matches!(native_run, Outcome::Error(_)),
            "{name}: expected an error, got {native_run:?}"
        );
        assert_eq!(
            browser_run, native_run,
            "{name}: browser differs from native"
        );
    }
}

// The expected microseconds are pandas 3.1.1 `to_datetime(format=...)` values, printed by
// evaluation/development/frames/expected_dates.py; the errors are the codes parse_timestamp_with
// gives where pandas raises. 2023-366 is the one case pandas accepts (as 2024-01-01) and this rejects.
#[test]
fn browser_parse_timestamp_with_matches_native_and_pandas() {
    agree(
        "parse-timestamp-with",
        r#"import "std:text"
import "std:time"

fn show(value: Text, format: Text) -> Text:
    match parse_timestamp_with(value, format):
        Ok(instant):
            return int_to_text(instant.unix_microseconds)
        Err(problem):
            return problem.code

fn transcript() -> Text:
    var out: List[Text] = []
    set out = list_push(out, show("03/01/2024 10:20", "%m/%d/%Y %H:%M"))
    set out = list_push(out, show("3/5/2024 7:08", "%m/%d/%Y %H:%M"))
    set out = list_push(out, show("2024-03-01T10:20:30.5+02:00", "%Y-%m-%dT%H:%M:%S.%f%z"))
    set out = list_push(out, show("2024-03-01T10:20:30.123456Z", "%Y-%m-%dT%H:%M:%S.%f%z"))
    set out = list_push(out, show("1 mar 2024", "%d %b %Y"))
    set out = list_push(out, show("2024-366", "%Y-%j"))
    set out = list_push(out, show("2024-03", "%Y-%m"))
    set out = list_push(out, show("3/5/1969 23:59:59 -0530", "%m/%d/%Y %H:%M:%S %z"))
    set out = list_push(out, show("2024-03-01 -05:30", "%Y-%m-%d %z"))
    set out = list_push(out, show("2000-02-29", "%Y-%m-%d"))
    set out = list_push(out, show("1900-02-29", "%Y-%m-%d"))
    set out = list_push(out, show("2024-13-01", "%Y-%m-%d"))
    set out = list_push(out, show("2024-03-01 24:00", "%Y-%m-%d %H:%M"))
    set out = list_push(out, show("2024-03-01x", "%Y-%m-%d"))
    set out = list_push(out, show("2024/03/01", "%Y-%m-%d"))
    set out = list_push(out, show("0001-01-01", "%Y-%m-%d"))
    set out = list_push(out, show("9999-12-31 23:59:59", "%Y-%m-%d %H:%M:%S"))
    set out = list_push(out, show("2023-366", "%Y-%j"))
    set out = list_push(out, show("2024-03-01", "%m-%d"))
    set out = list_push(out, show("2024-03-01", "%Y-%q"))
    return text_join(out, ",")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["1709288400000000,1709622480000000,1709281230500000,1709288430123456,1709251200000000,1735603200000000,1709251200000000,-25986601000000,1709271000000000,951782400000000,E_DATE,E_DATE,E_TIME,E_TIME_PARSE,E_TIME_PARSE,-62135596800000000,253402300799000000,E_DATE,E_TIME_FORMAT,E_TIME_FORMAT"],
    );
}

// `data/utc_parts.txt` is printed by evaluation/development/frames/expected_utc_parts.py from
// Python's datetime: 342 instants (year 1 to 9999, before and after 1970, leap days, day and year
// turns), then the expected `year-month-day hour:minute:second.microsecond isoweekday` of each.
#[test]
fn browser_utc_datetime_and_weekday_match_native_and_python() {
    let data = include_str!("data/utc_parts.txt");
    let mut lines = data.lines();
    let instants = lines.next().unwrap();
    let expected = lines.next().unwrap();
    let source = format!(
        r#"import "std:text"
import "std:time"

fn transcript() -> Text:
    let instants: List[Int] = [{instants}]
    var out: List[Text] = []
    var i = 0
    while i < len(instants):
        let instant = Instant(instants[i])
        let p = utc_datetime(instant)
        set out = list_push(out, int_to_text(p.year) + "-" + int_to_text(p.month) + "-" + int_to_text(p.day) + " " + int_to_text(p.hour) + ":" + int_to_text(p.minute) + ":" + int_to_text(p.second) + "." + int_to_text(p.microsecond) + " " + int_to_text(utc_weekday(instant)))
        set i = i + 1
    return text_join(out, ",")

fn main() -> Int:
    return 0
"#
    );
    agree("utc-datetime", &source, "transcript", &[expected]);
}

// `json_keys_in_order` runs in the browser VM with the keys, order and error codes of the native
// runtime.
#[test]
fn browser_json_keys_in_order_matches_native() {
    agree(
        "json-keys-in-order",
        r#"import "std:json"
import "std:text"

fn keys_of(text: Text) -> Text:
    match json_keys_in_order(text):
        Ok(keys):
            return "[" + text_join(keys, "|") + "]"
        Err(problem):
            return json_error_code(problem)

fn transcript() -> Text:
    return keys_of("{\"b\":1,\"a\":{\"z\":2,\"y\":[{\"q\":1}]},\"c\":\"},{\\\"k\\\":\"}") + keys_of(" {} ") + keys_of("{\"\\u00e9\":1,\"B\":2}") + keys_of("[1]") + keys_of("{\"a\":1,\"a\":2}") + keys_of("{\"a\"")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["[b|a|c][][\u{e9}|B]R_JSON_TYPER_JSON_DUPLICATE_KEYR_JSON_PARSE"],
    );
}

// `text_contains` and `text_index_of` run in the browser VM with the answers of the native runtime,
// and both agree with `text_find` on every case.
#[test]
fn browser_text_contains_and_index_of_match_native() {
    agree(
        "text-search",
        r#"import "std:text"

fn flag(value: Bool) -> Text:
    if value:
        return "true"
    return "false"

fn show(value: Text, needle: Text) -> Text:
    let found = text_find(value, needle, 0)
    var index = "none"
    match text_index_of(value, needle):
        Some(at):
            set index = int_to_text(at)
        None:
            set index = "none"
    var agrees = "ok"
    if text_contains(value, needle) != (found >= 0):
        set agrees = "CONTAINS-DISAGREES"
    if found >= 0 and index != int_to_text(found):
        set agrees = "INDEX-DISAGREES"
    if found < 0 and index != "none":
        set agrees = "INDEX-DISAGREES"
    return flag(text_contains(value, needle)) + ":" + index + ":" + int_to_text(found) + ":" + agrees

fn transcript() -> Text:
    return show("banana", "ban") + "|" + show("banana", "nan") + "|" + show("banana", "ana") + "|" + show("banana", "a") + "|" + show("banana", "x") + "|" + show("banana", "") + "|" + show("", "") + "|" + show("", "a") + "|" + show("ab", "abc") + "|" + show("banana", "nana") + "|" + show("banana", "bananas") + "|" + show("naïve café", "é") + "|" + show("naïve café", "café") + "|" + show("naïve café", "ïve") + "|" + show("a🙂b🙂c", "🙂c") + "|" + show("a🙂b🙂c", "b🙂") + "|" + show("ïïx", "x") + "|" + show("ïïx", "ïx")

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["true:0:0:ok|true:2:2:ok|true:1:1:ok|true:1:1:ok|false:none:-1:ok|true:0:0:ok|true:0:0:ok|false:none:-1:ok|false:none:-1:ok|true:2:2:ok|false:none:-1:ok|true:9:9:ok|true:6:6:ok|true:2:2:ok|true:3:3:ok|true:2:2:ok|true:2:2:ok|true:1:1:ok"],
    );
}

// `json_stringify_ascii`, `json_stringify_with` and `json_reformat` run in the browser VM with the
// text and the errors of the native runtime.
#[test]
fn browser_json_writer_options_match_native() {
    agree(
        "json-writer-options",
        r#"import "std:json"

fn shown(result: Result[Text, JsonError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return json_error_code(problem)

fn transcript() -> Text:
    let doc = unwrap(json_parse("{\"b\":[1,2.5,\"é\\n日😀\\u007f\"],\"a\":{},\"c\":[]}"))
    var out = json_stringify_ascii(doc) + "|"
    set out = out + json_stringify_with(doc, None, false, true, ", ", ": ") + "|"
    set out = out + json_stringify_with(doc, Some(2), true, true, ",", ": ") + "|"
    set out = out + shown(json_reformat("{\"b\":1,\"a\":[{\"z\":1,\"y\":2}]}", Some(1), true, false, ",", ": ")) + "|"
    let parsed = unwrap(json_parse("{\"b\":1,\"a\":[{\"z\":1,\"y\":2}]}"))
    let built = json_set(json_set(unwrap(json_parse("{}")), "q", json_int(1)), "c", json_int(2))
    set out = out + json_stringify_with(parsed, None, false, false, ",", ":") + "|" + json_stringify_with(built, None, false, false, ",", ":") + "|" + json_stringify_with(built, None, false, true, ",", ":") + "|"
    match json_keys_ordered(built):
        Ok(keys):
            set out = out + keys[0] + keys[1] + "|"
        Err(problem):
            set out = out + json_error_code(problem) + "|"
    match json_keys_ordered(json_int(1)):
        Ok(keys):
            set out = out + "ok|"
        Err(problem):
            set out = out + json_error_code(problem) + "|"
    set out = out + shown(json_reformat("{\"b\":1,\"a\":2}", None, false, true, ", ", ": ")) + "|"
    set out = out + shown(json_reformat("{\"a\":1,\"a\":2}", None, false, false, ",", ":")) + "|"
    set out = out + shown(json_reformat("[1,", None, false, false, ",", ":"))
    return out

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["{\"a\":{},\"b\":[1,2.5,\"\\u00e9\\n\\u65e5\\ud83d\\ude00\\u007f\"],\"c\":[]}|{\"a\": {}, \"b\": [1, 2.5, \"é\\n日😀\u{7f}\"], \"c\": []}|{\n  \"a\": {},\n  \"b\": [\n    1,\n    2.5,\n    \"\\u00e9\\n\\u65e5\\ud83d\\ude00\\u007f\"\n  ],\n  \"c\": []\n}|{\n \"b\": 1,\n \"a\": [\n  {\n   \"z\": 1,\n   \"y\": 2\n  }\n ]\n}|{\"b\":1,\"a\":[{\"z\":1,\"y\":2}]}|{\"q\":1,\"c\":2}|{\"c\":2,\"q\":1}|qc|R_JSON_TYPE|{\"a\": 2, \"b\": 1}|R_JSON_DUPLICATE_KEY|R_JSON_PARSE"],
    );
}

#[test]
fn browser_complete_toml_matches_native() {
    agree(
        "toml-complete",
        r##"import "std:toml"
import "std:json"
import "std:types"
import "std:time"

fn show(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn transcript() -> Text:
    let document = unwrap(toml_parse("# c\nf = 1.5\nx = nan\nwhen = 1979-05-27T07:32:00Z\n[[srv]]\nname = \"a\"\n[[srv]]\nname = \"b\"\n"))
    var out = show(toml_kind(document, ["srv"])) + "|" + show(toml_kind(document, ["nope"])) + "|" + toml_version(document)
    match toml_get_float(document, ["x"]):
        Ok(value):
            set out = out + "|float"
        Err(problem):
            set out = out + "|" + problem.code
    match toml_get_instant(document, ["when"]):
        Ok(instant):
            set out = out + "|" + int_to_text(instant.unix_microseconds)
        Err(problem):
            set out = out + "|" + problem.code
    match toml_to_tagged_json(document):
        Ok(value):
            set out = out + "|" + json_stringify(value)
        Err(problem):
            set out = out + "|" + problem.code
    match toml_parse_version("t = {\n a = 1,\n}\n", "1.0"):
        Ok(other):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    let a = toml_put_json(document, ["opts", "extra"], unwrap(json_parse("{\"a\": [1, {\"b\": 2}]}")))
    let b = toml_put_float(document, ["opts", "ratio"], 0.25)
    let c = toml_remove(document, ["srv", "0"])
    return out + "|" + toml_render(document)

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "array-of-tables|ERR E_TOML_MISSING|1.1|E_TOML_FLOAT|296638320000000|",
            "|E_TOML_PARSE|# c\nf = 1.5",
            "[opts]\nratio = 0.25\n\n[opts.extra]\na = [1, { b = 2 }]\n",
        ],
    );
}

#[test]
fn browser_unicode_matches_native() {
    agree(
        "unicode",
        r##"import "std:unicode"
import "std:types"
import "std:text"

fn show(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn flag(result: Result[Bool, StdError]) -> Text:
    match result:
        Ok(value):
            if value:
                return "yes"
            return "no"
        Err(problem):
            return "ERR " + problem.code

fn number(result: Result[Int, StdError]) -> Text:
    match result:
        Ok(value):
            return int_to_text(value)
        Err(problem):
            return "ERR " + problem.code

fn pieces(items: List[Text]) -> Text:
    return text_join(items, "|")

fn offsets(items: List[Int]) -> Text:
    var out: List[Text] = []
    for item in items:
        set out = list_push(out, int_to_text(item))
    return text_join(out, ",")

fn key(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(bytes):
            return int_to_text(len(bytes))
        Err(problem):
            return "ERR " + problem.code

fn transcript() -> Text:
    let mixed = "Stra\u{DF}e \u{130}stanbul \u{3A3}\u{39F}\u{3A3} e\u{301}\u{1F468}\u{200D}\u{1F469} \u{65E5}\u{672C}\u{8A9E} A. B. one-two"
    var parts: List[Text] = []
    set parts = list_push(parts, unicode_casefold(mixed))
    set parts = list_push(parts, unicode_casefold_simple(mixed))
    set parts = list_push(parts, unicode_casefold_turkic(mixed))
    set parts = list_push(parts, unicode_collapse_whitespace("a \t\n b"))
    set parts = list_push(parts, show(unicode_normalize("e\u{301}\u{FB01}", "NFKC")))
    set parts = list_push(parts, flag(unicode_is_normalized("e\u{301}", "NFC")))
    set parts = list_push(parts, unicode_lower(mixed) + "#" + unicode_upper(mixed) + "#" + unicode_title(mixed))
    set parts = list_push(parts, unicode_lower_in(mixed, "tr") + "#" + unicode_upper_in(mixed, "tr") + "#" + unicode_title_in("ijsland", "lt"))
    set parts = list_push(parts, flag(Ok(unicode_caseless_equal("Stra\u{DF}e", "STRASSE"))) + flag(Ok(unicode_compat_caseless_equal("\u{FB01}", "FI"))))
    set parts = list_push(parts, pieces(unicode_graphemes(mixed)))
    set parts = list_push(parts, pieces(unicode_words(mixed)))
    set parts = list_push(parts, pieces(unicode_sentences(mixed)))
    set parts = list_push(parts, pieces(unicode_line_pieces(mixed)))
    set parts = list_push(parts, offsets(unicode_grapheme_breaks(mixed)) + "#" + offsets(unicode_word_breaks(mixed)) + "#" + offsets(unicode_sentence_breaks(mixed)) + "#" + offsets(unicode_line_breaks(mixed)) + "#" + offsets(unicode_mandatory_breaks("a\nb\r\nc")))
    set parts = list_push(parts, pieces(unicode_wrap(mixed, 9)))
    set parts = list_push(parts, int_to_text(unicode_width(mixed)))
    set parts = list_push(parts, flag(unicode_property(0x41, "alphabetic")) + show(unicode_property_value(0x41, "script")) + show(unicode_category(0x1F600)) + show(unicode_script(0x65E5)) + show(unicode_numeric(0x2155)) + show(unicode_east_asian_width(0xFF21)))
    set parts = list_push(parts, show(unicode_name(0x1F600)) + "#" + show(unicode_lookup("GREEK SMALL LETTER ALPHA")) + "#" + show(unicode_name(-5)) + "#" + show(unicode_lookup("NO SUCH NAME")))
    set parts = list_push(parts, number(unicode_compare("\u{E4}", "z", "sv")) + number(unicode_compare("\u{E4}", "z", "de")) + number(unicode_compare("a2", "a10", "en-u-kn-true")) + number(unicode_compare("a", "A", "en-u-kf-upper")) + number(unicode_compare("\u{4E2D}", "\u{6587}", "zh-u-co-pinyin")) + number(unicode_compare("a", "b", "en-u-co-bogus")))
    set parts = list_push(parts, key(unicode_sort_key(mixed, "root")) + "," + key(unicode_sort_key(mixed, "ja")) + "," + key(unicode_sort_key("x", "!")))
    set parts = list_push(parts, unicode_version() + "#" + int_to_text(len(unicode_locales())))
    return pieces(parts)

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "strasse",
            "18.0.0",
            "ERR E_UNICODE_CODE_POINT",
            "ERR E_UNICODE_NAME",
            "GRINNING FACE",
        ],
    );
}

#[test]
fn browser_xml_text_encodings_and_mime_match_native() {
    agree(
        "xml-charset-mime",
        r##"import "std:xml"
import "std:encoding"
import "std:mime"
import "std:types"

fn code(result: Result[XmlDocument, StdError]) -> Text:
    match result:
        Ok(document):
            return "ok"
        Err(problem):
            return problem.code

fn decoded(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return problem.code

fn tree() -> Result[Text, StdError]:
    let document = xml_parse(encoding_utf8_encode("<a x='1'>\n  <b>t&amp;</b>\n</a>"))?
    let root = xml_root(document)
    let b = xml_child_elements(document, root, "", "b")[0]
    let set = xml_set_attribute(document, b, XmlName("", "y", ""), "2<")?
    let c = xml_append_element(document, root, XmlName("", "c", ""))?
    let text = xml_text(document, b)
    return Ok(text + "|" + text_from_bytes_lossy(xml_render(document)))

fn stream() -> Result[Text, StdError]:
    let reader = xml_reader(encoding_utf8_encode("<r><i n='1'/><skip><deep/></skip><i n='2'>v</i></r>"), xml_limits_default())?
    var out = ""
    var going = true
    while going:
        let event = xml_next(reader)?
        if event.kind == "eof":
            set going = false
        else if event.kind == "start" and event.name.local == "skip":
            let skipped = xml_skip(reader)?
        else:
            set out = out + event.kind + ":" + event.name.local + " "
    return Ok(out)

fn written() -> Result[Text, StdError]:
    let writer = xml_writer()
    let start = xml_write_start(writer, XmlName("", "w", ""), [XmlAttribute(XmlName("", "q", ""), "\"&")])
    let body = xml_write_text(writer, "<ok>")
    let end = xml_write_end(writer)?
    return Ok(text_from_bytes_lossy(xml_writer_finish(writer)?))

fn mail() -> Result[Text, StdError]:
    let message = mime_parse(encoding_utf8_encode("Subject: =?utf-8?q?caf=C3=A9?=\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nna=EFve\r\n--b\r\nContent-Type: text/html\r\n\r\n<p>x</p>\r\n--b--\r\n"), mime_limits_default())?
    return Ok(unwrap(mime_header(message.headers, "subject")) + "|" + unwrap(mime_body_plain(message)) + "|" + int_to_text(len(message.parts)))

fn show(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let sjis = bytes_from_ints([130, 160, 130, 162])
    return show(tree()) + "#" + show(stream()) + "#" + show(written()) + "#" + code(xml_parse(encoding_utf8_encode("<a></b>"))) + "|" + code(xml_parse(encoding_utf8_encode("<!DOCTYPE a [<!ENTITY e 'x'>]><a/>"))) + "#" + decoded(encoding_decode(sjis, "shift_jis")) + "|" + decoded(encoding_decode_strict(bytes_from_ints([255, 255]), "utf-8")) + "|" + decoded(encoding_name("latin1")) + "|" + decoded(encoding_name("nope")) + "|" + text_from_bytes_lossy(quoted_printable_encode(encoding_utf8_encode("é=\n"))) + "|" + text_from_bytes_lossy(quoted_printable_decode(encoding_utf8_encode("a=3Db=\r\nc"))) + "#" + show(mail())

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "t&|<a x='1'>\n  <b y=\"2&lt;\">t&amp;</b>\n<c/></a>#",
            "start:r start:i end:i start:i text: end:i end:r #",
            "<w q=\"&quot;&amp;\">&lt;ok&gt;</w>#",
            "E_XML_PARSE|E_XML_DOCTYPE#",
            "あい|E_ENCODING_INVALID|windows-1252|E_ENCODING_LABEL|",
            "|E_ENCODING_LABEL|=C3=A9=3D=0A|a=bc#café|naïve|3",
        ],
    );
}

#[test]
fn browser_multiformats_and_merge_match_native() {
    agree(
        "multiformats-merge",
        r##"import "std:encoding"
import "std:merge"
import "std:json"
import "std:types"

fn show(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(text):
            return text
        Err(problem):
            return problem.code

fn hex_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return hex_encode(data)
        Err(problem):
            return problem.code

fn text_of(seq: Fugue) -> Text:
    var out = ""
    for slice in fugue_slices(seq):
        set out = out + slice.content
    return out

fn merged() -> Result[Text, StdError]:
    let base = fugue_insert_at(fugue_new(), 0, ElementId("a", 0), 3, "abc")?
    let left = fugue_insert_at(base.seq, 1, ElementId("b", 0), 2, "xy")?
    let right = fugue_insert_at(base.seq, 1, ElementId("c", 0), 2, "pq")?
    let gone = fugue_remove_at(right.seq, 0, 1)?
    var one = left.seq
    for op in right.inserts:
        set one = fugue_apply_insert(one, op)?
    for op in gone.removes:
        set one = fugue_apply_remove(one, op)?
    var two = base.seq
    for op in gone.removes:
        set two = fugue_apply_remove(two, op)?
    for op in right.inserts:
        set two = fugue_apply_insert(two, op)?
    for op in left.inserts:
        set two = fugue_apply_insert(two, op)?
    return Ok(text_of(one) + "=" + text_of(two) + "|" + int_to_text(fugue_length(two)) + "|" + int_to_text(fugue_pending(two)))

fn clocks() -> Result[Text, StdError]:
    let sent = hlc_send(hlc_zero("n1"), 1000)?
    let got = hlc_receive(hlc_zero("n2"), sent, 1000, 10)?
    let early = hlc_from_text(hlc_to_text(got))?
    let kept = lww_merge(LwwValue(json_int(1), sent), LwwValue(json_int(2), got))
    return Ok(hlc_to_text(got) + "|" + int_to_text(hlc_compare(early, got)) + "|" + json_stringify(kept.value))

fn transcript() -> Text:
    let hello = bytes_from_text("Hello World!")
    let key = unwrap(hex_decode("2e6fcce36701dc791488e0d0b1745cc1e33a4c1c9fcc41c63bd343dbbe0970e6"))
    let varint = varint_decode(varint_encode(300), 0)
    var pair = ""
    match varint:
        Ok(parts):
            set pair = int_to_text(parts[0]) + "," + int_to_text(parts[1])
        Err(problem):
            set pair = problem.code
    return base58btc_encode(hello) + "|" + hex_of(base58btc_decode("0OIl")) + "|" + show(multibase_encode("base32", hello)) + "|" + hex_of(multibase_decode("f00")) + "|" + pair + "|" + show(did_key_from_ed25519(key)) + "#" + show(merged()) + "#" + show(clocks())

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["2NEpo7TZRRrLZSi2U|E_BASE58|bjbswy3dpeblw64tmmqqq|E_MULTIBASE|300,2|did:key:z6Mk"],
    );
}

#[test]
fn browser_orders_bool_values_as_native_does() {
    agree(
        "bool-order",
        r#"fn show(a: Bool, b: Bool) -> Text:
    var out = ""
    if a < b:
        set out = out + "<"
    if a <= b:
        set out = out + "L"
    if a > b:
        set out = out + ">"
    if a >= b:
        set out = out + "G"
    return out + "."

fn transcript() -> Text:
    return show(false, false) + show(false, true) + show(true, false) + show(true, true)

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["LG.<L.>G.LG."],
    );
}

#[test]
fn browser_searches_bytes_as_native_does() {
    agree(
        "bytes-search",
        r#"import "std:bytes"

fn b(text: Text) -> Bytes:
    return bytes_from_text(text)

fn transcript() -> Text:
    let d = b("abcabcab")
    var out = int_to_text(bytes_find(d, b("ab"), 1)) + "|" + int_to_text(bytes_find(d, b("zz"), 0))
    set out = out + "|" + int_to_text(bytes_find_last(d, b("ab"), 7)) + "|" + int_to_text(bytes_find_last(d, b(""), 4))
    set out = out + "|" + int_to_text(bytes_find_any(d, b("cx"), 0)) + "|" + int_to_text(bytes_find_any(d, b("qrstu"), 0))
    set out = out + "|" + int_to_text(bytes_count(d, b("ab"))) + "|" + int_to_text(bytes_count(d, b("")))
    set out = out + "|" + int_to_text(len(bytes_split(d, b("c")))) + "|" + text_from_bytes_lossy(bytes_replace(d, b("bc"), b("-")))
    return out

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["3|-1|3|4|2|-1|3|9|3|a-a-ab"],
    );
}

#[test]
fn browser_frames_round_two_pure_operations_match_native() {
    agree(
        "frames-round-two",
        r##"import "std:time"
import "std:compress"
import "std:csv"
import "std:encoding"

fn kinds(columns: List[CsvColumn]) -> Text:
    var out = ""
    for column in columns:
        set out = out + column.name + ":" + column.kind + " "
    return out

fn transcript() -> Text:
    let at = Instant(1710000000000000)
    let paris = unwrap(time_local_datetime(at, "Europe/Paris"))
    var out = int_to_text(paris.hour) + ":" + int_to_text(paris.minute) + "|" + int_to_text(unwrap(time_zone_offset(at, "Asia/Kolkata"))) + "|" + int_to_text(unwrap(time_zone_offset(at, "-08:00")))
    set out = out + "|" + unwrap(format_instant_with(at, "%a %d %b %Y %I:%M %p %z %j", "Europe/Paris"))
    match time_local_datetime(at, "Nowhere/Land"):
        Ok(local):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    let batch = unwrap(time_parse_timestamps(["2024-03-10 14:30:05", "bad", "1999-12-31 23:59:59"], "%Y-%m-%d %H:%M:%S"))
    set out = out + "|" + int_to_text(array_get(batch.micros, 0)) + "," + int_to_text(array_get(batch.micros, 2)) + "," + int_to_text(batch.first_error) + "," + batch.error_code
    match time_parse_timestamps(["x"], "%Q"):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    set out = out + "|" + int_to_text(unwrap(parse_timestamp_with("1940528", "%Y%m%d")).unix_microseconds)
    set out = out + "|" + int_to_text(unwrap(parse_timestamp_with("Mon, 3 JUN 24 9:05 pm", "%a, %d %b %y %I:%M %p")).unix_microseconds)
    let frame = lz4_frame_compress(bytes_from_text("hello hello hello hello"))
    set out = out + "|" + text_slice(hex_encode(frame), 0, 8) + "," + text_from_bytes_lossy(unwrap(lz4_frame_decompress(frame, 1000)))
    match lz4_frame_decompress(frame, 5):
        Ok(unused):
            set out = out + ",ok"
        Err(problem):
            set out = out + "," + problem.code
    match lz4_frame_decompress(bytes_from_text("not a frame"), 100):
        Ok(unused):
            set out = out + ",ok"
        Err(problem):
            set out = out + "," + problem.code
    let options: Map[Text, Text] = {"sep": ";", "decimal": ","}
    let columns = unwrap(csv_read_columns_bytes(bytes_from_text("a;b;c\n1,5;x;3\n2,25;NA;4\n"), options))
    set out = out + "|" + kinds(columns) + float_to_text(array_get(columns[0].floats, 1))
    match csv_read_columns_bytes(bytes_from_text("a\n1\n"), {"nope": "1"}):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + file_error_code(problem)
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "17:0|19800|-28800|Sat 09 Mar 2024 05:00 PM +0100 069|E_TIMEZONE_UNKNOWN|",
            "1710081005000000,946684799000000,1,E_TIME_PARSE|E_TIME_FORMAT|",
            "-933984000000000|1717448700000000|04224d18,hello hello hello hello,E_COMPRESS_LIMIT,E_COMPRESS_CORRUPT|",
            "a:f64 b:text c:i64 2.25|E_CSV_OPTION",
        ],
    );
}

/// The column kernels of `frames` (format 118, codes 58 to 61) answer in the browser VM as
/// native does.
#[test]
fn browser_column_kernels_match_native() {
    agree(
        "frames-column-kernels",
        r##"import "std:types"

fn transcript() -> Text:
    let values = array_f64([2.5, 0.5, 4.0, 1.0])
    let found = native_moments(values)
    var out = float_to_text(array_get(found, 0)) + " " + float_to_text(array_get(found, 4)) + " " + float_to_text(array_get(found, 5))
    set out = out + "|" + float_to_text(array_get(native_round_even(values, 1.0, true), 0))
    set out = out + "|" + float_to_text(array_sum(native_running_extreme(values, array_bool_full([4], true), true)))
    let body = bytes_from_text("abcdefgh")
    let parts = native_arrow_column([body], array_i64([0, 1, 0, -1, 0, 0, 0, 8, 0, 0]), 0, 1000)
    set out = out + "|" + int_to_text(array_size(parts.ints))
    let short = native_arrow_column([body], array_i64([0, 2, 0, -1, 0, 0, 0, 8, 0, 0]), 0, 1000)
    if not short.ok:
        set out = out + "|refused"
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["2 0.5 4|2|13|1|refused"],
    );
}

/// The native worksheet and shared-strings scans of `frames` (format 118) are pure, so the browser
/// VM answers as native does.
#[test]
fn browser_xlsx_scans_match_native() {
    agree(
        "frames-xlsx",
        r##"import "std:types"

fn transcript() -> Text:
    let limits = [1073741824, 512, 1024, 4096, 16777216, 10000000]
    let table = unwrap(native_xlsx_shared_strings(bytes_from_text("<sst><si><t>a</t></si><si><r><t>b</t></r><rPh><t>x</t></rPh></si></sst>"), limits))
    var out = table[0] + table[1] + int_to_text(len(table))
    let part = "<w><row r='2'><c r='B2' s='1'><v>45000.5</v></c><c t='inlineStr'><is><t>in</t></is></c><c t='s'><v>1</v></c></row></w>"
    let found = unwrap(native_xlsx_sheet(bytes_from_text(part), limits, [0, 1], table, 1000))
    set out = out + "|" + int_to_text(found.rows) + "x" + int_to_text(found.cols) + ":" + int_to_text(array_size(found.kinds))
    set out = out + ":" + int_to_text(array_to_list(array_to_i64(found.kinds))[3]) + float_to_text(array_get(found.values, 3)) + found.strings[0]
    match native_xlsx_sheet(bytes_from_text("<w><c t='s'><v>9</v></c></w>"), limits, [], table, 1000):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    match native_xlsx_shared_strings(bytes_from_text("<sst>"), limits):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["ab2|2x4:8:445000.5in|E_FRAME_FORMAT|E_XML_PARSE"],
    );
}

/// The native row walk of `read_xml` (format 118) reads a document of the instance, so the browser
/// VM answers as native does.
#[test]
fn browser_xml_rows_match_native() {
    agree(
        "frames-xml-rows",
        r##"import "std:types"
import "std:xml"
import "std:text"

fn transcript() -> Text:
    let doc = unwrap(xml_parse(bytes_from_text("<r><row a='1'><b> 2 </b></row><row><c>x</c></row></r>")))
    let found = unwrap(native_xml_rows(doc, native_xml_children(doc, xml_root(doc).id), false, false, false, 100))
    var out = int_to_text(found.rows) + ":" + text_join(found.names, ",")
    for column in found.cells:
        set out = out + "|" + text_join(column, ",")
    match native_xml_rows(doc, native_xml_children(doc, xml_root(doc).id), false, false, false, 2):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["2:a,b,c|1,|2,|,x|E_FRAME_PARSE"],
    );
}

/// The native table walk of `read_html` (format 118) is pure, so the browser VM answers as native does.
#[test]
fn browser_html_table_cells_match_native() {
    agree(
        "frames-html-table",
        r##"import "std:types"
import "std:text"

fn transcript() -> Text:
    let nodes = unwrap(native_html_parse(bytes_from_text("<table><tr><th>a</th></tr><tr><td colspan='2'><a href='u'> x </a></td></tr></table>")))
    let none: List[Int] = []
    let tables = unwrap(native_html_table(nodes.tag, nodes.text, nodes.parent, nodes.first, nodes.next, nodes.attr_start, nodes.attr_count, nodes.attr_name, nodes.attr_value, -1, true, none, 0, none, false, 100))
    let found = unwrap(native_html_table(nodes.tag, nodes.text, nodes.parent, nodes.first, nodes.next, nodes.attr_start, nodes.attr_count, nodes.attr_name, nodes.attr_value, tables.tables[0], true, none, 0, none, true, 100))
    var out = int_to_text(found.rows) + "x" + int_to_text(found.width)
    for column in found.texts:
        set out = out + "|" + text_join(column, ",")
    for column in found.links:
        set out = out + "|" + text_join(column, ",")
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["2x2|x|x|u|u"],
    );
}

/// The offsets and bytes of an Arrow text column (format 118) are pure, so the browser VM answers
/// as native does.
#[test]
fn browser_arrow_text_matches_native() {
    agree(
        "frames-arrow-text",
        r##"fn transcript() -> Text:
    let parts = unwrap(native_arrow_text(["ab", "é"], array_i64([1, 0, 1]), array_bool([true, true, false]), 2147483647))
    return int_to_text(len(parts[0])) + "," + int_to_text(len(parts[1])) + "," + text_from_bytes_lossy(parts[1])

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["16,4,éab"],
    );
}

/// The operations on a text column held as offsets and bytes (format 118) are pure, so the browser
/// VM answers as native does, on its one thread.
#[test]
fn browser_packed_text_matches_native() {
    agree(
        "frames-packed-text",
        r##"record PackedTexts:
    offsets: Array[i64]
    data: Array[u8]
    ints: Array[i64]

fn transcript() -> Text:
    let none = array_i64_zeros([0])
    let made = unwrap(native_packed_text(14, array_u8_zeros([0]), array_i64([0]), none, ["b-b", "é", "a-a"], [0], 1000))
    let replaced = unwrap(native_packed_text(0, made.data, made.offsets, none, ["-", "/"], [-1], 1000))
    let ranked = unwrap(native_packed_text(13, replaced.data, replaced.offsets, none, [], [], 1000))
    return text_from_bytes_lossy(array_to_bytes(replaced.data)) + "," + int_to_text(array_get(ranked.ints, 0)) + int_to_text(array_get(ranked.ints, 1)) + int_to_text(array_get(ranked.ints, 2))

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["b/béa/a,120"],
    );
}

/// Text cells read as a typed column (the delimited-file reader's rules) and a tolerant HTML tree: both pure, so
/// the browser VM answers as native does.
#[test]
fn browser_text_parse_column_and_html_parse_match_native() {
    agree(
        "frames-text-parse-html",
        r##"import "std:csv"
import "std:types"

fn describe(parts: List[CsvColumn]) -> Text:
    let part = parts[0]
    var out = part.name + ":" + part.kind
    if part.kind == "i64":
        set out = out + ":" + int_to_text(array_get(part.ints, 0)) + int_to_text(array_get(part.ints, 2))
    if part.kind == "f64":
        set out = out + ":" + float_to_text(array_get(part.floats, 0))
    if part.kind == "text":
        set out = out + ":" + part.dictionary[0]
    set out = out + ":" + int_to_text(array_size(part.valid))
    return out

fn transcript() -> Text:
    let none: Map[Text, Text] = {}
    var out = describe(unwrap(native_text_parse_column("a", ["1", "NA", "3"], none)))
    set out = out + "|" + describe(unwrap(native_text_parse_column("b", ["1.5", "2", ""], none)))
    set out = out + "|" + describe(unwrap(native_text_parse_column("c", ["x", "y", "x"], none)))
    set out = out + "|" + describe(unwrap(native_text_parse_column("d", ["1,5", "2,5"], {"decimal": ","})))
    match native_text_parse_column("e", ["1"], {"nope": "1"}):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + file_error_code(problem)
    let page = unwrap(native_html_parse(bytes_from_text("<table><tr><td>a&amp;b<td class=x>2</table>")))
    set out = out + "|" + page.tag[0] + "," + page.tag[2] + "," + page.tag[4] + "," + page.text[5] + "," + int_to_text(len(page.tag)) + "," + page.attr_name[0] + page.attr_value[0]
    var deep = ""
    var at = 0
    while at < 600:
        set deep = deep + "<div>"
        set at = at + 1
    match native_html_parse(bytes_from_text(deep)):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["a:i64:13:3|b:f64:1.5:3|c:text:x:3|d:f64:1.5:2|E_CSV_OPTION|"],
    );
}

/// `native_runtime_limit` gives a reader the run's own limits (code 24), and the HTML tree reads character references
/// from the full table, windows-1252 for 128 to 159 and a leading `<` as text: the browser VM answers as native does.
#[test]
fn browser_runtime_limit_and_html_references_match_native() {
    agree(
        "frames-runtime-limit",
        r##"import "std:text"
import "std:types"

fn transcript() -> Text:
    # The browser VM runs with smaller limits than a native run, so only what holds in both is compared.
    var out = int_to_text(native_runtime_limit("nothing"))
    if native_runtime_limit("collection_items") > 0 and native_runtime_limit("file_bytes") > 0 and native_runtime_limit("allocation_bytes") > 0 and native_runtime_limit("text_bytes") > 0:
        set out = out + "|positive"
    let page = unwrap(native_html_parse(bytes_from_text("<p>&hearts; &#150; &AMP; &notit; &#x1F600;</p><p><5</p>")))
    var texts: List[Text] = []
    for text in page.text:
        if text != "":
            set texts = list_push(texts, text)
    # libxml2's tree: no row implied for a td, a tr ends a td, a script's text is kept, CDATA is a comment, `</` at the end is text.
    let lxml = unwrap(native_html_parse(bytes_from_text("<table><td>a<tr><td>b</table><script>s<t</script><![CDATA[c>d]]>e</")))
    return out + "|" + text_join(texts, ",") + "|" + text_join(lxml.tag, ",") + "|" + text_join(lxml.text, ",")

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "-1|positive|",
            "\u{2665} \u{2013} & \u{ac}it; \u{1f600}",
            "<5",
            "#document,table,td,#text,tr,td,#text,script,#text,#text|,,,a,,,b,,s<t,d]]>e</",
        ],
    );
}

/// `native_bytes_gather` and `native_bytes_text_column` (codes 25 and 26) read the rows of a binary table as the
/// native runtime does: strided values, reversed for big-endian, text between offsets in an encoding with trimming,
/// and an `Err` (never a fault) for a range or a byte that is not there.
#[test]
fn browser_bytes_gather_and_text_column_match_native() {
    agree(
        "frames-bytes-gather-text",
        r##"import "std:text"
import "std:types"

record TextMapping:
    codes: Array[i64]
    unique: List[Text]

fn sum_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return int_to_text(array_sum(array_i32_from_bytes(data)))
        Err(problem):
            return problem.code

fn mapping(result: Result[TextMapping, StdError]) -> Text:
    match result:
        Ok(found):
            return text_join(found.unique, ",") + "/" + int_to_text(array_get(found.codes, 0)) + int_to_text(array_get(found.codes, array_size(found.codes) - 1))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let table = bytes_from_ints([1, 0, 0, 0, 9, 9, 2, 0, 0, 0, 9, 9, 3, 0, 0, 0, 9, 9])
    var out = sum_of(native_bytes_gather(table, 0, 6, 4, 3, false))
    set out = out + "|" + sum_of(native_bytes_gather(table, 0, 6, 4, 4, false))
    set out = out + "|" + sum_of(native_bytes_gather(table, 0 - 1, 6, 4, 3, false))
    set out = out + "|" + sum_of(native_bytes_gather(table, 0, 6, 4, 9223372036854775807, false))
    set out = out + "|" + sum_of(native_bytes_gather(bytes_from_ints([0, 0, 0, 1, 0, 0, 0, 2]), 0, 4, 4, 2, true))
    set out = out + "|" + sum_of(native_bytes_gather(table, 0, 6, 0, 3, false))
    let text = bytes_from_ints([97, 98, 32, 0, 0, 99, 100, 0, 97, 98, 233, 32])
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 5, 8, 12]), "latin-1", 2))
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 5, 8, 12]), "utf-8", 2))
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 5, 8, 12]), "cp1252", 3))
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 5, 8, 99]), "latin-1", 0))
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 8, 5, 12]), "latin-1", 0))
    set out = out + "|" + mapping(native_bytes_text_column(text, array_i64([0, 5]), "no-such", 0))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &[
            "6|E_BYTES_RANGE|E_BYTES_RANGE|E_BYTES_RANGE|3|0|",
            "ab,cd,abé/02",
            "E_ENCODING_INVALID",
        ],
    );
}

/// `native_sas_expand` and `native_sas_pages` (codes 27 and 28) expand SAS rows and walk a data set's pages as the
/// native runtime does, and answer an `Err` (never a fault) for a place, a copy or a page that is not what it says.
#[test]
fn browser_sas_expand_and_pages_match_native() {
    agree(
        "frames-sas-expand-pages",
        r##"import "std:types"

fn shown(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return int_to_text(len(data)) + ":" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(data))))
        Err(problem):
            return problem.code

fn pages(result: Result[Array[i64], StdError]) -> Text:
    match result:
        Ok(found):
            return "n" + int_to_text(array_size(found))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    # SASYZCR2: three literals, then five bytes from three back; a run of eight x; a copy from before the row
    let rdc = bytes_from_ints([16, 0, 97, 98, 99, 80, 0, 128, 0, 5, 120, 32, 0, 97, 98, 64, 0])
    var out = shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 8, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([7]), array_i64([4]), 8, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([11]), array_i64([6]), 7, 2))
    # a row as long as the row is a plain copy
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 7, 1))
    # places outside the data, sizes that do not match, unknown methods
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([15]), array_i64([7]), 7, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0 - 1]), array_i64([7]), 7, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 9, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7, 1]), 7, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 0 - 1, 2))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 7, 3))
    set out = out + "|" + shown(native_sas_expand(rdc, array_i64([0]), array_i64([7]), 9223372036854775807, 2))
    # one 64-byte page after an 8-byte header with no subheaders; a pointer past the page; a layout that is nonsense
    let blank = array_to_bytes(array_u8_zeros([72]))
    set out = out + "|" + pages(native_sas_pages(blank, 8, 64, 16, 4, 12, 1))
    set out = out + "|" + pages(native_sas_pages(blank, 8, 0, 16, 4, 12, 1))
    set out = out + "|" + pages(native_sas_pages(blank, 8, 64, 16, 4, 12, 7))
    set out = out + "|" + pages(native_sas_pages(blank, 100, 64, 16, 4, 12, 1))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["8:783|8:960|E_SAS_ROW|7:390|E_SAS_ROW|E_SAS_ROW|E_SAS_ROW|E_SAS_ROW|E_SAS_ROW|E_SAS_ROW|E_BYTES_LIMIT|n5|E_SAS_PAGE|n5|E_SAS_PAGE"],
    );
}

/// `native_f64_nonfinite_rows`, `native_bits_unpack`, `native_bits_pack`, `native_bytes_expand`, `native_f64_blank`, `native_f64_infinite_rows` and `native_f64_finite_flags` (codes 29 to 35) give
/// the browser VM the same answers as the native runtime, including the empty array for a width, a count or a size that
/// is not valid and the `Err` of a code or an offset that is not there.
#[test]
fn browser_float_bit_and_expand_functions_match_native() {
    agree(
        "frames-float-bits-expand",
        r##"import "std:types"

fn rows(found: Array[i64]) -> Text:
    var out = "r"
    var at = 0
    while at < array_size(found):
        set out = out + "," + int_to_text(array_get(found, at))
        set at = at + 1
    return out

fn flags(found: Array[bool]) -> Text:
    var out = "b"
    var at = 0
    while at < array_size(found):
        if array_get(found, at):
            set out = out + "1"
        else:
            set out = out + "0"
        set at = at + 1
    return out

fn shown(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return int_to_text(len(data)) + ":" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(data))))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let doubles = bytes_from_ints([0, 0, 0, 0, 0, 0, 248, 63, 0, 0, 0, 0, 0, 0, 248, 127, 0, 0, 0, 0, 0, 0, 4, 64, 0, 0, 0, 0, 0, 0, 240, 127, 0, 0, 0, 0, 0, 0, 240, 255])
    var out = rows(native_f64_nonfinite_rows(doubles, 8))
    let singles = bytes_from_ints([0, 0, 192, 63, 0, 0, 192, 127, 0, 0, 32, 64])
    set out = out + "|" + rows(native_f64_nonfinite_rows(singles, 4))
    set out = out + "|" + rows(native_f64_nonfinite_rows(doubles, 3))
    set out = out + "|" + rows(native_f64_nonfinite_rows(bytes_from_ints([1, 2, 3]), 8))
    let bits = bytes_from_ints([5, 1])
    set out = out + "|" + flags(native_bits_unpack(bits, 9))
    set out = out + "|" + flags(native_bits_unpack(bits, 17))
    set out = out + "|" + flags(native_bits_unpack(bits, 0 - 1))
    set out = out + "|" + int_to_text(len(native_bits_pack(native_bits_unpack(bits, 9)))) + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(native_bits_pack(native_bits_unpack(bits, 9))))))
    let data = bytes_from_ints([97, 98, 99, 100, 101])
    set out = out + "|" + shown(native_bytes_expand(data, array_i64([0, 2, 5]), array_i64([1, 0, 1])))
    set out = out + "|" + shown(native_bytes_expand(data, array_i64([0, 2, 5]), array_i64([2])))
    set out = out + "|" + shown(native_bytes_expand(data, array_i64([0, 2, 5]), array_i64([0 - 1])))
    set out = out + "|" + shown(native_bytes_expand(data, array_i64([0, 6]), array_i64([0])))
    set out = out + "|" + shown(native_bytes_expand(data, array_i64([3, 2]), array_i64([0])))
    set out = out + "|" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(native_f64_blank(doubles, 8)))))
    set out = out + "|" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(native_f64_blank(singles, 4)))))
    set out = out + "|" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(native_f64_blank(doubles, 3)))))
    set out = out + "|" + rows(native_f64_infinite_rows(doubles, 8))
    set out = out + "|" + rows(native_f64_infinite_rows(singles, 4))
    set out = out + "|" + rows(native_f64_infinite_rows(doubles, 3))
    set out = out + "|" + flags(native_f64_finite_flags(doubles, 8))
    set out = out + "|" + flags(native_f64_finite_flags(singles, 4))
    set out = out + "|" + flags(native_f64_finite_flags(doubles, 3))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["r,1,3,4|r,1|r|r|b101000001|b|b|26|8:795|E_BYTES_RANGE|E_BYTES_RANGE|E_BYTES_RANGE|E_BYTES_RANGE|379|351|1616|r,3,4|r|r|b10100|b101|b"],
    );
}

/// `native_lzo_decompress`, `native_blosc_decompress`, `native_lzf_decompress` and `native_pickle_texts`, `native_lzo_compress` and `native_blosc_compress` (codes 47 to 52, format 116) give the browser VM the same answers as
/// the native runtime, the `Err` of damaged data and of a wrong stated size included.
#[test]
fn browser_lzo_and_blosc_functions_match_native() {
    agree(
        "frames-lzo-blosc",
        r##"import "std:types"

record TextMapping:
    codes: Array[i64]
    unique: List[Text]

fn shown(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return int_to_text(len(data)) + ":" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(data))))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let lzo = bytes_from_ints([25, 97, 98, 99, 100, 101, 102, 103, 104, 17, 0, 0])
    var out = shown(native_lzo_decompress(lzo, 8))
    set out = out + "|" + shown(native_lzo_decompress(lzo, 7))
    set out = out + "|" + shown(native_lzo_decompress(bytes_from_ints([25, 97]), 8))
    set out = out + "|" + shown(native_lzo_decompress(lzo, 0 - 1))
    set out = out + "|" + shown(native_lzo_decompress(bytes_from_ints([]), 0))
    let blosc = bytes_from_ints([2, 1, 2, 1, 4, 0, 0, 0, 4, 0, 0, 0, 20, 0, 0, 0, 1, 2, 3, 4])
    set out = out + "|" + shown(native_blosc_decompress(blosc, 4))
    set out = out + "|" + shown(native_blosc_decompress(blosc, 5))
    set out = out + "|" + shown(native_blosc_decompress(bytes_from_ints([1, 2, 3]), 4))
    let lzf = bytes_from_ints([2, 97, 98, 99, 96, 2, 0, 33])
    set out = out + "|" + shown(native_lzf_decompress(lzf, 9))
    set out = out + "|" + shown(native_lzf_decompress(lzf, 8))
    set out = out + "|" + shown(native_lzf_decompress(bytes_from_ints([32, 5]), 3))
    set out = out + "|" + shown(native_lzf_decompress(bytes_from_ints([]), 0))
    let pickle = bytes_from_ints([128, 3, 99, 110, 117, 109, 112, 121, 46, 95, 99, 111, 114, 101, 46, 109, 117, 108, 116, 105, 97, 114, 114, 97, 121, 10, 95, 114, 101, 99, 111, 110, 115, 116, 114, 117, 99, 116, 10, 113, 0, 99, 110, 117, 109, 112, 121, 10, 110, 100, 97, 114, 114, 97, 121, 10, 113, 1, 75, 0, 133, 113, 2, 67, 1, 98, 113, 3, 135, 113, 4, 82, 113, 5, 40, 75, 1, 75, 3, 133, 113, 6, 99, 110, 117, 109, 112, 121, 10, 100, 116, 121, 112, 101, 10, 113, 7, 88, 2, 0, 0, 0, 79, 56, 113, 8, 137, 136, 135, 113, 9, 82, 113, 10, 40, 75, 3, 88, 1, 0, 0, 0, 124, 113, 11, 78, 78, 78, 74, 255, 255, 255, 255, 74, 255, 255, 255, 255, 75, 63, 116, 113, 12, 98, 137, 93, 113, 13, 40, 88, 2, 0, 0, 0, 97, 98, 113, 14, 78, 104, 14, 101, 116, 113, 15, 98, 46])
    match native_pickle_texts(pickle):
        Ok(mapped):
            set out = out + "|" + int_to_text(array_sum(mapped.codes)) + ":" + int_to_text(len(mapped.unique)) + ":" + int_to_text(array_size(mapped.codes))
        Err(problem):
            set out = out + "|" + problem.code
    match native_pickle_texts(bytes_from_ints([128, 5, 78, 46])):
        Ok(mapped):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + problem.code
    var items: List[Int] = []
    var n = 0
    while n < 50:
        set items = list_push(items, 1)
        set items = list_push(items, 2)
        set items = list_push(items, 3)
        set items = list_push(items, 4)
        set n = n + 1
    let sample = bytes_from_ints(items)
    match native_lzo_compress(sample):
        Ok(packed):
            set out = out + "|" + shown(native_lzo_decompress(packed, 200))
        Err(problem):
            set out = out + "|" + problem.code
    for codec in [0, 1, 3, 4, 5, 9]:
        match native_blosc_compress(sample, 4, 5, codec, true):
            Ok(packed):
                set out = out + "|" + shown(native_blosc_decompress(packed, 200))
            Err(problem):
                set out = out + "|" + problem.code
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["8:804|E_LZO_DATA|E_LZO_DATA|E_LZO_DATA|E_LZO_DATA|4:10|E_BLOSC_DATA|E_BLOSC_DATA|9:816|E_LZF_DATA|E_LZF_DATA|0:0|-1:1:3|E_PICKLE_SHAPE|200:500|200:500|200:500|200:500|200:500|200:500|E_BLOSC_ARGUMENT"],
    );
}

/// The ORC run-length kernels (codes 36 to 46, artifact format 116) give the browser VM the same answers as the native
/// runtime: values written and read back, runs of both versions, and the `Err` of a count the bytes cannot hold, a stream
/// cut short or a decimal that loses digits or has too many.
#[test]
fn browser_orc_kernels_match_native() {
    agree(
        "frames-orc-kernels",
        r##"import "std:types"

fn ints_text(result: Result[Array[i64], StdError]) -> Text:
    match result:
        Ok(found):
            var out = "i"
            var at = 0
            while at < array_size(found):
                set out = out + "," + int_to_text(array_get(found, at))
                set at = at + 1
            return out
        Err(problem):
            return problem.code

fn bytes_text(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(data):
            return int_to_text(len(data)) + ":" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(data))))
        Err(problem):
            return problem.code

fn transcript() -> Text:
    let values = array_i64([5, 5, 5, 5, 5, 1, 2, 3, 4, 100, 7, 0 - 3, 0 - 9, 0 - 9, 0 - 9, 40000, 123456789012])
    let packed = native_orc_rle_encode(values, 2)
    var out = ints_text(native_orc_rle_decode(packed, 17, 3))
    set out = out + "|" + int_to_text(len(packed))
    set out = out + "|" + ints_text(native_orc_rle_decode(packed, 18, 3))
    set out = out + "|" + ints_text(native_orc_rle_decode(bytes_from_ints([253, 1, 2, 3]), 3, 2))
    set out = out + "|" + ints_text(native_orc_rle_decode(bytes_from_ints([1, 0, 14, 254, 2, 4]), 6, 2))
    set out = out + "|" + ints_text(native_orc_rle_decode(bytes_from_ints([1]), 4, 3))
    set out = out + "|" + ints_text(native_orc_rle_decode(bytes_from_ints([1]), 0 - 1, 3))
    let flags = array_bool([true, false, true, true, false, false, false, false, true, true])
    let boolean = native_orc_bool_encode(flags)
    set out = out + "|" + int_to_text(len(boolean)) + ":" + int_to_text(array_sum(array_to_i64(array_u8_from_bytes(boolean))))
    let raw = bytes_from_ints([9, 9, 9, 9, 9, 9, 1, 2, 3])
    let runs = native_orc_byte_rle_encode(raw)
    set out = out + "|" + bytes_text(native_orc_byte_rle_decode(runs, 9))
    set out = out + "|" + bytes_text(native_orc_byte_rle_decode(runs, 99))
    set out = out + "|" + bytes_text(native_orc_byte_rle_decode(bytes_from_ints([253, 1]), 3))
    let wide = bytes_from_ints([2, 4, 3])
    set out = out + "|" + bytes_text(native_orc_decimals_decode(wide, array_i64([2, 3, 0]), 3, 10))
    set out = out + "|" + bytes_text(native_orc_decimals_decode(wide, array_i64([2, 3, 0]), 1, 10))
    set out = out + "|" + bytes_text(native_orc_decimals_decode(wide, array_i64([2, 3, 0]), 3, 1))
    set out = out + "|" + bytes_text(native_orc_decimals_decode(wide, array_i64([2, 3, 0, 0]), 3, 10))
    match native_orc_decimals_decode(wide, array_i64([2, 3, 0]), 3, 10):
        Ok(made):
            set out = out + "|" + bytes_text(native_orc_decimals_encode(made))
            set out = out + "|" + bytes_text(native_orc_decimals_range(made, 3))
        Err(problem):
            set out = out + "|" + problem.code
    set out = out + "|" + bytes_text(native_orc_decimals_range(bytes_from_ints([1, 2, 3]), 3))
    let words = bytes_from_text("abcdefghij")
    let by_int = native_orc_bloom_build(0, array_i64([1, 2, 3]), bytes_from_ints([]), array_i64([]), 128, 3)
    let by_text = native_orc_bloom_build(1, array_i64([]), words, array_i64([0, 4, 10]), 128, 3)
    set out = out + "|" + bytes_text(by_int) + "|" + bytes_text(by_text)
    set out = out + "|" + bytes_text(native_orc_bloom_build(0, array_i64([1]), bytes_from_ints([]), array_i64([]), 100, 3))
    set out = out + "|" + bytes_text(native_orc_bloom_build(1, array_i64([]), words, array_i64([0, 11]), 128, 3))
    let spread_i = unwrap(native_orc_spread_i64(array_i64([7, 8]), array_bool([true, false, true, false])))
    set out = out + "|" + int_to_text(array_size(spread_i)) + ":" + int_to_text(array_get(spread_i, 0)) + int_to_text(array_get(spread_i, 1)) + int_to_text(array_get(spread_i, 2)) + int_to_text(array_get(spread_i, 3))
    let spread_f = unwrap(native_orc_spread_f64(array_f64([1.5, 1.5]), array_bool([false, true, true])))
    set out = out + "|" + int_to_text(array_size(spread_f)) + ":" + int_to_text(array_sum(array_to_i64(array_mul_scalar(spread_f, 2.0))))
    set out = out + "|" + ints_text(native_orc_spread_i64(array_i64([]), array_bool([true, true])))
    set out = out + "|" + ints_text(native_orc_spread_i64(array_i64([1, 2, 3]), array_bool([true, true])))
    set out = out + "|" + ints_text(native_orc_spread_i64(array_i64([]), array_bool([false, false])))
    return out

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["i,5,5,5,5,5,1,2,3,4,100,7,-3,-9,-9,-9,40000,123456789012|25|E_ORC_STREAM|i,-1,1,-2|i,7,7,7,7,1,2|E_ORC_STREAM|E_ORC_STREAM|3:622|9:60|E_ORC_STREAM|E_ORC_STREAM|48:3878|E_ORC_DECIMAL|E_ORC_DECIMAL|E_ORC_STREAM|4:214|12:534|E_ORC_DECIMAL|16:378|16:73|E_ORC_STREAM|E_ORC_STREAM|4:7080|3:6|E_ORC_STREAM|E_ORC_STREAM|i,0,0"],
    );
}

/// The Frames operations that touch files answer `R_HOST_UNSUPPORTED`, as their neighbours do.
#[test]
fn frames_round_two_file_operations_are_unsupported_in_the_browser() {
    for (name, body) in [
        (
            "csv-with",
            "let value = csv_read_columns_with(\"a.csv\", {\"sep\": \",\"})",
        ),
        (
            "csv-open",
            "let value = csv_open_columns(\"a.csv\", {\"sep\": \",\"})",
        ),
        ("row-groups", "let value = parquet_row_groups(\"a\")"),
        (
            "sqlite-columns",
            "let value = sqlite_query_columns(unwrap(sqlite_begin_read(unwrap(sqlite_open(\"a.db\")))), \"SELECT 1\", [])",
        ),
        (
            "read-groups",
            "let value = parquet_read_columns_groups(\"a\", [], [0])",
        ),
    ] {
        let artifact = gub_project(
            &format!("frames-file-{name}"),
            &format!(
                "import \"std:csv\"\nimport \"std:parquet\"\nimport \"std:sqlite\"\nfn run() -> Int:\n    {body}\n    return 0\nfn main() -> Int:\n    return 0\n"
            ),
        );
        assert_eq!(
            browser(&artifact, "run"),
            Outcome::Error("R_HOST_UNSUPPORTED".to_owned()),
            "{name}"
        );
    }
    // The writer and the chunk reader need a handle a file operation made, so the browser VM
    // never reaches them; the calls are refused the same way.
    let artifact = gub_project(
        "frames-file-write-bytes",
        "import \"std:fs\"\nfn run() -> Int:\n    let writer = unwrap(fs_open_writer(\"a\"))\n    let value = fs_write_bytes(writer, bytes_from_text(\"x\"))\n    return 0\nfn main() -> Int:\n    return 0\n",
    );
    assert_eq!(
        browser(&artifact, "run"),
        Outcome::Error("R_HOST_UNSUPPORTED".to_owned())
    );
}

#[test]
fn browser_frames_json_reader_and_row_writer_match_native() {
    agree(
        "frames-json",
        r##"import "std:csv"

fn kinds(columns: List[CsvColumn]) -> Text:
    var out = ""
    for column in columns:
        set out = out + column.name + ":" + column.kind + " "
    return out

fn transcript() -> Text:
    let empty: Map[Text, Text] = {}
    let columns = unwrap(native_json_read_columns(bytes_from_text("[{\"a\":1,\"b\":\"x\",\"c\":1.5},{\"a\":null,\"b\":\"y\",\"c\":2,\"d\":[1]}]"), empty))
    var out = kinds(columns) + int_to_text(array_size(columns[0].ints)) + "," + int_to_text(array_count(columns[0].valid))
    let lines: Map[Text, Text] = {"lines": "true", "nrows": "1"}
    let first = unwrap(native_json_read_columns(bytes_from_text("{\"k\":true}\n{\"k\":false}\n"), lines))
    set out = out + "|" + kinds(first) + int_to_text(array_size(first[0].flags))
    match native_json_read_columns(bytes_from_text("[{\"a\":1,\"a\":2}]"), empty):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + file_error_code(problem)
    match native_json_read_columns(bytes_from_text("[1,"), empty):
        Ok(unused):
            set out = out + "|ok"
        Err(problem):
            set out = out + "|" + file_error_code(problem)
    let rows = native_render_rows([array_i64([0, 2, -1, 3, 2, 1, -1, -1, -1, 0, 3, -1, 0, -1, -1, 1, 1, -1, -1, -1, 2, 2]), array_i64([7, 8]), array_i64([1, 0])], [array_f64([0.5, 2.0])], [array_bool([true, true]), array_bool([true, false]), array_bool_full([2], true)], [[], [], ["p", "q"]], ["[", "]", ",", ";", "NA", "", "", ""])
    return out + "|" + rows

fn main() -> Int:
    return 0
"##,
        "transcript",
        &["a:i64 b:text c:f64 d:json 2,1|k:bool 1|E_JSON_DUPLICATE|E_JSON_SHAPE|[7,0.5,q];[8,NA,p];"],
    );
}

/// Format 117: enum names, `to_text`, f-text formats and the text padding functions give the
/// same text in the browser VM, and a failed `assert` with values stops both with its code.
#[test]
fn browser_shows_values_as_native() {
    let source = r#"
enum Shape:
    Circle(r: Int)
    Dot

fn transcript() -> Text:
    let price = 1234.5
    let shapes = [Circle(1), Dot]
    return f"{shapes}|{price:>10,.2f}|{7:03}|{true:^6}|" + to_text(Some(Dot)) + format_float(2.675, 2) + text_repeat("-", 3) + text_pad_left("a", 3) + text_pad_right("b", 3)

fn fails() -> Text:
    assert(Circle(3) == Dot, "shapes")
    return "passed"

fn main() -> Int:
    return 0
"#;
    agree(
        "show-values",
        source,
        "transcript",
        &["[Circle(1), Dot]|  1,234.50|007| true |Some(Dot)2.67---  ab  "],
    );
    let artifact = gub_project("show-values-assert", source);
    assert_eq!(
        browser(&artifact, "fails"),
        Outcome::Error("R_ASSERTION".to_owned())
    );
    assert_eq!(native(&artifact, "fails"), browser(&artifact, "fails"));
}

#[test]
fn browser_html_calendar_contact_and_day_functions_match_native() {
    agree(
        "html",
        r#"import "std:html"
import "std:calendar"
import "std:vcard"
import "std:time"

fn transcript() -> Text:
    let page = unwrap(html_parse(bytes_from_text("<meta charset=windows-1252><ul><li class=a>x<li>y</ul>")))
    let found = unwrap(html_select(page, html_document_node(page), "li.a + li"))
    let clean = unwrap(html_sanitize("<p onclick=a()>k<script>s</script><img src=https://t.example/p>"))
    let event = calendar_event("u", "s", calendar_on(Date(2026, 3, 1)), calendar_on(date_add_months(Date(2026, 3, 1), 1)))
    let timed = calendar_event("v", "t", unwrap(calendar_at(LocalDateTime(2026, 7, 1, 9, 0, 0, 0), "Europe/Paris")), unwrap(calendar_at(LocalDateTime(2026, 7, 1, 10, 0, 0, 0), "Europe/Paris")))
    let calendar = unwrap(calendar_write(calendar_new([event, timed]), Instant(0)))
    let cards = unwrap(vcard_write([vcard_new("Ann; B")]))
    return html_render(page) + "|" + html_text(page, found[0]) + "|" + clean.html + "|" + unwrap(html_to_text("<p>a</p><p>b &amp; c</p>")) + "|" + html_decode_entities("&notin;&amp") + "|" + html_encode_entities("<é>") + "|" + calendar + "|" + cards

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "<li class=\"a\">x</li>",
            "|y|<p>k<img></p>|a\n\nb & c|∉&|",
            "DTEND;VALUE=DATE:20260401",
            "BEGIN:VTIMEZONE",
            "FN:Ann; B",
        ],
    )
}

#[test]
fn browser_pdf_reading_matches_native() {
    agree(
        "pdf-read",
        r#"import "std:pdf"

fn build() -> Result[Bytes, StdError]:
    var w = pdf_new()
    let font = pdf_alloc(w)
    set w = pdf_set(font.writer, font.number, "<</Type /Font /Subtype /Type1 /BaseFont /Times-Roman>>")?
    let stream = pdf_alloc(w)
    set w = pdf_set_stream(stream.writer, stream.number, "", bytes_from_text("BT /F1 12 Tf 72 700 Td (first line) Tj 0 -14 Td (second) Tj ET"), true)?
    let page = pdf_alloc(w)
    let pages = pdf_alloc(page.writer)
    set w = pdf_set(pages.writer, page.number, f"<</Type /Page /Parent {pdf_ref(pages.number)} /MediaBox [0 0 200 800] /Contents {pdf_ref(stream.number)} /Resources <</Font <</F1 {pdf_ref(font.number)}>>>>>>")?
    set w = pdf_set(w, pages.number, f"<</Type /Pages /Kids [{pdf_ref(page.number)}] /Count 1>>")?
    let catalog = pdf_alloc(w)
    set w = pdf_set(catalog.writer, catalog.number, f"<</Type /Catalog /Pages {pdf_ref(pages.number)}>>")?
    let file = pdf_finish(w, catalog.number, 0, bytes_from_text("0123456789abcdef"))?
    return Ok(file.bytes)

fn problem() -> Text:
    match pdf_info(bytes_from_text("junk")):
        Err(e):
            return e.code
        Ok(c):
            return c.version

fn transcript() -> Text:
    let data = unwrap(build())
    let runs = unwrap(pdf_page_runs(data, 1))
    return f"{unwrap(pdf_page_texts(data))}|{runs[1].y}|{runs[0].font}|{problem()}"

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["first line\nsecond", "|686|Times-Roman|E_PDF_READ"],
    )
}

#[test]
fn browser_document_reading_matches_native() {
    agree(
        "document-read",
        r#"import "std:document"
import "std:types"

fn transcript() -> Text:
    let rtf = bytes_from_text("{\\rtf1\\ansi One \\b two\\b0\\par Three\\cell Four\\cell\\row}")
    let found = unwrap(document_read(rtf))
    var problem = ""
    match document_read(bytes_from_text("junk")):
        Err(e):
            set problem = e.code
        Ok(d):
            set problem = d.format
    return f"{document_to_html(found)}|{problem}"

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["<p>One <strong>two</strong></p>\n<table>\n<tr><td><p>Three</p>\n</td><td><p>Four</p>\n</td></tr>\n</table>\n", "|E_DOCUMENT_UNSUPPORTED"],
    )
}

#[test]
fn browser_image_work_matches_native() {
    agree(
        "image-work",
        r#"import "std:image"
import "std:types"

fn transcript() -> Text:
    let image = Image(2, 2, "rgb8", bytes_from_text("abcdefghijkl"))
    let jpeg = unwrap(image_encode_jpeg(image, 100, false))
    let back = unwrap(image_decode(unwrap(image_encode_png(unwrap(image_resize(image, 4, 4, "nearest"))))))
    let info = unwrap(image_probe(jpeg))
    var problem = ""
    match image_decode(bytes_from_text("junk")):
        Err(e):
            set problem = e.code
        Ok(found):
            set problem = found.layout
    return f"{info.format} {info.width} {back.width} {len(back.pixels)}|{problem}"

fn main() -> Int:
    return 0
"#,
        "transcript",
        &["jpeg 2 4 48|E_IMAGE_UNSUPPORTED"],
    )
}

#[test]
fn browser_office_text_work_matches_native() {
    agree(
        "office-text-work",
        r#"import "std:document"
import "std:types"

fn transcript() -> Text:
    var bold = office_run("The lease")
    set bold.format = {"bold": "true"}
    let heading = office_block("heading", [bold])
    var body = office_run(" & its terms")
    set body.kind = "page-break"
    let document = office_text([heading, office_block("paragraph", [office_run("Rent"), body, office_run("due")])])
    var out = ""
    for format in ["docx", "odt"]:
        let data = unwrap(office_text_write(document, format))
        let read = unwrap(office_text_read(data))
        set out = out + format + " " + int_to_text(len(data)) + " " + to_text(unwrap(office_text_write(read, format)) == data)
        for loss in office_text_losses(document, format):
            set out = out + " loses " + loss
        for block in read.blocks:
            for run in block.runs:
                set out = out + " " + block.kind + ":" + run.kind + ":" + run.text
        set out = out + "|"
    match office_text_write(document, "rtf"):
        Err(problem):
            set out = out + problem.code
        Ok(data):
            set out = out + "written"
    match office_text_read(bytes_from_text("junk")):
        Err(problem):
            set out = out + "|" + problem.code
        Ok(found):
            set out = out + "|read"
    return out

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "docx ",
            "odt ",
            " true",
            ":The lease",
            "loses page-break",
            "|E_DOCUMENT_UNSUPPORTED|E_DOCUMENT_",
        ],
    )
}

#[test]
fn browser_workbook_work_matches_native() {
    agree(
        "workbook-work",
        r#"import "std:workbook"
import "std:types"

fn transcript() -> Text:
    let cells = [
        cell_new(0, 0, TextCell("Fee")),
        cell_new(1, 0, NumberCell(1250.5)),
        cell_new(2, 0, DateCell("2026-03-05")),
        cell_formula(3, 0, "SUM(A2:A2)"),
    ]
    let book = workbook_new([sheet_new("Fees", cells)])
    var out = ""
    for data in [unwrap(workbook_write(book)), unwrap(workbook_write_ods(book))]:
        let read = unwrap(workbook_read(data))
        set out = out + read.format + " " + int_to_text(len(data))
        for cell in read.sheets[0].cells:
            set out = out + " " + cell_address(cell.row, cell.column) + "=" + cell_value_text(cell.value) + cell.formula
        set out = out + "|"
    var problem = ""
    match workbook_read(bytes_from_text("junk")):
        Err(e):
            set problem = e.code
        Ok(found):
            set problem = found.format
    return out + problem

fn main() -> Int:
    return 0
"#,
        "transcript",
        &[
            "xlsx ",
            "ods ",
            " A1=Fee A2=1250.5 A3=2026-03-05 A4=SUM(A2:A2)|",
            "|E_WORKBOOK_UNSUPPORTED",
        ],
    )
}
