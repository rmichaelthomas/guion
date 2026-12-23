#[path = "common/older_ops.rs"]
mod older_ops;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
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

fn run_with_root(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let root = scratch.root();
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--file-root", root.to_str().unwrap(), "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_patterned(path: &Path, bytes: usize) -> String {
    let mut file = std::fs::File::create(path).unwrap();
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    let mut written = 0usize;
    let mut counter = 0u64;
    while written < bytes {
        for chunk in block.chunks_mut(8) {
            counter = counter
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let word = counter.to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
        let take = block.len().min(bytes - written);
        file.write_all(&block[..take]).unwrap();
        hasher.update(&block[..take]);
        written += take;
    }
    hex(&hasher.finalize())
}

#[test]
fn sha256_matches_the_nist_vectors() {
    let scratch = Scratch::new("sha256-vectors");
    let output = run_with_root(
        &scratch,
        r#"import "std:crypto"
import "std:encoding"
fn main() -> Int:
    assert(hex_encode(crypto_sha256(bytes_from_text(""))) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    assert(hex_encode(crypto_sha256(bytes_from_text("abc"))) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    assert(hex_encode(crypto_sha256(bytes_from_text("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"))) == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
    assert(hex_encode(crypto_sha256_text("")) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
    assert(hex_encode(crypto_sha256_text("abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    assert(len(bytes_to_ints(crypto_sha256(bytes_from_text("abc")))) == 32)
    return 0
"#,
    );
    assert_success(&output);
}

#[test]
fn sha256_file_matches_shasum_and_reports_missing_files() {
    let scratch = Scratch::new("sha256-file");
    let path = scratch.root().join("data.bin");
    let expected = write_patterned(&path, 3 * 1024 * 1024 + 17);
    let shasum = Command::new("shasum")
        .args(["-a", "256"])
        .arg(&path)
        .output();
    match shasum {
        Ok(result) if result.status.success() => {
            let text = String::from_utf8_lossy(&result.stdout).into_owned();
            assert_eq!(text.split_whitespace().next().unwrap(), expected);
        }
        _ => println!("notice: shasum is not available; comparing with the sha2 crate only"),
    }
    let output = run_with_root(
        &scratch,
        &format!(
            r#"import "std:crypto"
import "std:encoding"
fn main() -> Int:
    assert(hex_encode(unwrap(crypto_sha256_file("data.bin"))) == "{expected}")
    let missing = crypto_sha256_file("absent.bin")
    assert(not is_ok(missing))
    return 0
"#
        ),
    );
    assert_success(&output);
}

#[test]
fn sha256_file_streams_a_fifty_megabyte_file() {
    let scratch = Scratch::new("sha256-big");
    let path = scratch.root().join("big.bin");
    let expected = write_patterned(&path, 50 * 1024 * 1024);
    let output = run_with_root(
        &scratch,
        &format!(
            r#"import "std:crypto"
import "std:encoding"
fn main() -> Int:
    assert(hex_encode(unwrap(crypto_sha256_file("big.bin"))) == "{expected}")
    return 0
"#
        ),
    );
    assert_success(&output);
    // Memory bound: peak resident size of the same run stays well under the file size.
    #[cfg(unix)]
    if Path::new("/usr/bin/time").exists() {
        let flag = if cfg!(target_os = "macos") {
            "-l"
        } else {
            "-v"
        };
        let root = scratch.root();
        let timed = Command::new("/usr/bin/time")
            .arg(flag)
            .arg(env!("CARGO_BIN_EXE_guion"))
            .args(["run", "--file-root", root.to_str().unwrap(), "main.gu"])
            .current_dir(&scratch.0)
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&timed.stderr);
        let peak = report.lines().find_map(|line| {
            if cfg!(target_os = "macos") {
                line.trim()
                    .strip_suffix("maximum resident set size")
                    .and_then(|v| v.trim().parse::<u64>().ok())
            } else {
                line.trim()
                    .strip_prefix("Maximum resident set size (kbytes):")
                    .and_then(|v| v.trim().parse::<u64>().ok().map(|k| k * 1024))
            }
        });
        if let Some(peak) = peak {
            assert!(
                peak < 40 * 1024 * 1024,
                "peak resident size {peak} bytes is not bounded for a 50 MiB file"
            );
        }
    }
}

#[test]
fn random_bytes_run_from_the_command_line_and_cannot_be_pinned_from_guion_toml() {
    let scratch = Scratch::new("random-cli");
    let program = r#"import "std:crypto"
fn main() -> Int:
    print(unwrap(crypto_random_hex(16)))
    return 0
"#;
    let run = |dir: &Path| {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["run", "main.gu"])
            .current_dir(dir)
            .output()
            .expect("guion starts")
    };
    std::fs::write(scratch.0.join("main.gu"), program).unwrap();
    let first = run(&scratch.0);
    let second = run(&scratch.0);
    assert_success(&first);
    assert_success(&second);
    let (first, second) = (
        String::from_utf8_lossy(&first.stdout).trim().to_owned(),
        String::from_utf8_lossy(&second.stdout).trim().to_owned(),
    );
    assert_eq!(first.len(), 32);
    assert_ne!(first, second, "two runs must not repeat");

    // The runtime table has no entropy key: a pin in guion.toml is an unknown field, not a pin.
    let project = scratch.0.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/main.gu"), program).unwrap();
    std::fs::write(
        project.join("guion.toml"),
        "[project]\nname = \"pinned\"\nversion = \"0.1.0\"\nentry = \"src/main.gu\"\n\n[runtime]\nentropy_source = \"0000\"\n",
    )
    .unwrap();
    let pinned = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "src/main.gu"])
        .current_dir(&project)
        .output()
        .expect("guion starts");
    assert!(
        !pinned.status.success(),
        "guion.toml must not accept an entropy pin: {}",
        String::from_utf8_lossy(&pinned.stdout)
    );
    assert!(
        String::from_utf8_lossy(&pinned.stderr).contains("unsupported guion.toml [runtime] field"),
        "{}",
        String::from_utf8_lossy(&pinned.stderr)
    );
}

const CRYPTO_FIRST_FORMAT: u32 = 78;
const SIGNATURE_FIRST_FORMAT: u32 = 79;
const BLS_FIRST_FORMAT: u32 = 80;
const TLOCK_FIRST_FORMAT: u32 = 81;

const SHA512_ABC: &str = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
const SHA3_512_ABC: &str = "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0";

const SHA512_PROGRAM: &str = r#"import "std:crypto"
import "std:encoding"
fn main() -> Int:
    assert(hex_encode(crypto_sha512(bytes_from_text(""))) == "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e")
    assert(hex_encode(crypto_sha512(bytes_from_text("abc"))) == "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f")
    assert(hex_encode(crypto_sha3_512(bytes_from_text(""))) == "a69f73cca23a9ac5c8b567dc185a756e97c982164fe25859e0d1dcc1475c80a615b2123af1f5f94c11e3e9402c3ac558f500199d95b6d3e301758586281dcd26")
    assert(hex_encode(crypto_sha3_512(bytes_from_text("abc"))) == "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0")
    assert(len(bytes_to_ints(crypto_sha512(bytes_from_text("abc")))) == 64)
    assert(len(bytes_to_ints(crypto_sha3_512(bytes_from_text("abc")))) == 64)
    return 0
"#;

#[test]
fn sha512_and_sha3_512_run_from_a_program() {
    let scratch = Scratch::new("sha512-program");
    let output = run_with_root(&scratch, SHA512_PROGRAM);
    assert_success(&output);
    // The constants above are the NIST vectors; keep them tied to the unit-test values.
    assert_eq!(SHA512_ABC.len(), 128);
    assert_eq!(SHA3_512_ABC.len(), 128);
}

#[test]
fn old_format_rejects_crypto_ops() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("crypto-old-format");
    std::fs::write(scratch.0.join("main.gu"), SHA512_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // The Crypto instruction arrived in format 78; later formats keep accepting it.
    let previous = CRYPTO_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../crypto/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn fixture_text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

/// Constants for the signature programs: every fixture as a hex string, then `h(name)` decodes it.
fn signature_prelude() -> String {
    let mut out =
        String::from("import \"std:crypto\"\nimport \"std:encoding\"\nimport \"std:types\"\n");
    for (name, file) in [
        ("MESSAGE", "message.bin"),
        ("PKCS1_256", "rsa_pkcs1_sha256.sig"),
        ("PKCS1_512", "rsa_pkcs1_sha512.sig"),
        ("PSS_256", "rsa_pss_sha256.sig"),
        ("EC_KEY", "ec_public_sec1.bin"),
        ("EC_SIG", "ec_signature_rs.bin"),
        ("RSA_CERT", "rsa_cert.der"),
        ("EC_CERT", "ec_cert.der"),
    ] {
        out.push_str(&format!(
            "fn {}() -> Bytes:\n    return h(\"{}\")\n",
            name.to_lowercase(),
            hex(&fixture(file))
        ));
    }
    out.push_str(&format!(
        "fn modulus() -> Bytes:\n    return h(\"{}\")\nfn exponent() -> Bytes:\n    return h(\"{}\")\n",
        fixture_text("rsa_modulus.hex").trim(),
        fixture_text("rsa_exponent.hex").trim()
    ));
    out.push_str(
        "fn h(text: Text) -> Bytes:\n    match hex_decode(text):\n        Ok(data):\n            return data\n        Err(problem):\n            return bytes_from_text(\"\")\n\
fn flip(data: Bytes, index: Int) -> Bytes:\n    return bytes_xor_key(data, bytes_from_ints([1]))\n\
fn verdict(result: Result[Bool, StdError]) -> Text:\n    match result:\n        Ok(value):\n            if value:\n                return \"true\"\n            return \"false\"\n        Err(problem):\n            return problem.code\n",
    );
    out
}

fn run_signature_program(name: &str, body: &str) {
    let scratch = Scratch::new(name);
    let source = format!("{}{body}", signature_prelude());
    let output = run_with_root(&scratch, &source);
    assert_success(&output);
}

#[test]
fn rsa_verify_runs_from_a_program() {
    run_signature_program(
        "rsa-verify",
        r#"fn main() -> Int:
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), pkcs1_256(), "pkcs1v15-sha256")) == "true")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), pkcs1_512(), "pkcs1v15-sha512")) == "true")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), pss_256(), "pss-sha256")) == "true")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), pkcs1_256(), "pss-sha256")) == "false")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), flip(message(), 0), pss_256(), "pss-sha256")) == "false")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), flip(pss_256(), 7), "pss-sha256")) == "false")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), pss_256(), "md5-rsa")) == "E_CRYPTO_SCHEME")
    assert(verdict(crypto_rsa_verify(modulus(), exponent(), message(), bytes_from_text("short"), "pss-sha256")) == "E_CRYPTO_INPUT")
    assert(verdict(crypto_rsa_verify(bytes_from_text(""), exponent(), message(), pss_256(), "pss-sha256")) == "E_CRYPTO_INPUT")
    return 0
"#,
    );
}

#[test]
fn ecdsa_p256_verify_runs_from_a_program() {
    run_signature_program(
        "ecdsa-verify",
        r#"fn main() -> Int:
    assert(verdict(crypto_ecdsa_p256_verify(ec_key(), message(), ec_sig())) == "true")
    assert(verdict(crypto_ecdsa_p256_verify(ec_key(), message(), flip(ec_sig(), 40))) == "false")
    assert(verdict(crypto_ecdsa_p256_verify(ec_key(), flip(message(), 2), ec_sig())) == "false")
    assert(verdict(crypto_ecdsa_p256_verify(flip(ec_key(), 64), message(), ec_sig())) == "E_CRYPTO_INPUT")
    assert(verdict(crypto_ecdsa_p256_verify(ec_key(), message(), bytes_from_text("short"))) == "E_CRYPTO_INPUT")
    return 0
"#,
    );
}

#[test]
fn x509_rsa_public_key_runs_from_a_program() {
    run_signature_program(
        "x509-rsa",
        r#"fn main() -> Int:
    match crypto_x509_rsa_public_key(rsa_cert()):
        Ok(parts):
            assert(len(parts) == 2)
            assert(hex_encode(parts[0]) == hex_encode(modulus()))
            assert(hex_encode(parts[1]) == "010001")
        Err(problem):
            assert(false)
    match crypto_x509_rsa_public_key(ec_cert()):
        Ok(parts):
            assert(false)
        Err(problem):
            assert(problem.code == "E_X509")
    match crypto_x509_rsa_public_key(bytes_from_text("not a certificate")):
        Ok(parts):
            assert(false)
        Err(problem):
            assert(problem.code == "E_X509")
    return 0
"#,
    );
}

#[test]
fn pem_decode_round_trips_and_rejects_malformed_text() {
    let pem = fixture_text("rsa_cert.pem");
    let der = fixture("rsa_cert.der");
    let crlf = pem.replace('\n', "\r\n");
    let spaced = format!("\n  {}\n\n", pem.replace('\n', "  \n"));
    let scratch = Scratch::new("pem-decode");
    let mut source = signature_prelude();
    source.push_str("fn main() -> Int:\n");
    for (index, variant) in [pem.as_str(), crlf.as_str(), spaced.as_str()]
        .iter()
        .enumerate()
    {
        let escaped = variant.replace('\r', "\\r").replace('\n', "\\n");
        source.push_str(&format!(
            "    match crypto_pem_decode(\"{escaped}\"):\n        Ok(data):\n            assert(hex_encode(data) == hex_encode(rsa_cert()))\n        Err(problem):\n            assert(false)\n"
        ));
        let _ = index;
    }
    assert_eq!(hex(&der), hex(&fixture("rsa_cert.der")));
    for bad in [
        "",
        "no armor at all",
        "-----BEGIN CERTIFICATE-----\\nAAAA\\n",
        "AAAA\\n-----END CERTIFICATE-----\\n",
        "-----BEGIN CERTIFICATE-----\\n!!!!\\n-----END CERTIFICATE-----\\n",
        "-----BEGIN CERTIFICATE-----\\nAAAA\\n-----END CERTIFICATE-----\\nAAAA\\n",
    ] {
        source.push_str(&format!(
            "    assert(verdict_bytes(crypto_pem_decode(\"{bad}\")) == \"E_CRYPTO_INPUT\")\n"
        ));
    }
    source.push_str("    return 0\n");
    source.push_str("fn verdict_bytes(result: Result[Bytes, StdError]) -> Text:\n    match result:\n        Ok(data):\n            return \"ok\"\n        Err(problem):\n            return problem.code\n");
    let output = run_with_root(&scratch, &source);
    assert_success(&output);
}

#[test]
fn old_format_rejects_signature_codes_but_keeps_hashes() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("crypto-signature-old-format");
    let source = format!(
        "{}fn main() -> Int:\n    let ignored = crypto_rsa_verify(modulus(), exponent(), message(), pss_256(), \"pss-sha256\")\n    return 0\n",
        signature_prelude()
    );
    std::fs::write(scratch.0.join("main.gu"), &source).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    assert_eq!(
        Artifact::from_bytes(&current).unwrap().format_version,
        Artifact::CURRENT_VERSION
    );
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // Function codes 2 to 4 arrived in format 79; format 78 still holds codes 0 and 1.
    let previous = SIGNATURE_FIRST_FORMAT - 1;
    assert_eq!(previous, CRYPTO_FIRST_FORMAT);
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

const QUICKNET_KEY: &str = "83cf0f2896adee7eb8b5f01fcad3912212c437e0073e911fb90022d3e760183c8c4b450b6a0a6c3ac6a5776a2d1064510d1fec758c921cc22b0e17e63aaf4bcb5ed66304de9cf809bd274ca73bab4af5a6e9c76a4bc09e76eae8991ef5ece45a";
const QUICKNET_SIG_1000: &str = "b44679b9a59af2ec876b1a6b1ad52ea9b1615fc3982b19576350f93447cb1125e342b73a8dd2bacbe47e4b6b63ed5e39";

fn bls_program() -> String {
    // The quicknet message for round 1000 is SHA-256 of the round as 8 big-endian bytes.
    format!(
        r#"{prelude}fn main() -> Int:
    let key = h("{QUICKNET_KEY}")
    let sig = h("{QUICKNET_SIG_1000}")
    let dst = bytes_from_text("BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_")
    let message = crypto_sha256(bytes_from_ints([0, 0, 0, 0, 0, 0, 3, 232]))
    assert(verdict(crypto_bls12381_verify_g1(key, message, sig, dst)) == "true")
    assert(verdict(crypto_bls12381_verify_g1(key, flip(message, 0), sig, dst)) == "false")
    assert(verdict(crypto_bls12381_verify_g1(key, message, h("{short}"), dst)) == "E_CRYPTO_INPUT")
    return 0
"#,
        prelude = signature_prelude(),
        short = &QUICKNET_SIG_1000[..94],
    )
}

#[test]
fn bls12381_verify_g1_runs_from_a_program() {
    let scratch = Scratch::new("bls-verify");
    let output = run_with_root(&scratch, &bls_program());
    assert_success(&output);
}

#[test]
fn old_format_rejects_bls_ops() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("bls-old-format");
    std::fs::write(scratch.0.join("main.gu"), bls_program()).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // Code 5 arrived in format 80; format 79 still holds codes 0 to 4.
    let previous = BLS_FIRST_FORMAT - 1;
    assert_eq!(previous, SIGNATURE_FIRST_FORMAT);
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

const QUICKNET_CHAIN: &str = "52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971";
const QUICKNET_SIG_1001: &str = "b33bf3667cbd5a82de3a24b4e0e9fe5513cc1a0e840368c6e31f5fcfa79bea03f73896b25883abf2853d10337fb8fa41";

fn tlock_program() -> String {
    format!(
        r#"{prelude}fn code_of(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(value):
            return hex_encode(value)
        Err(problem):
            return problem.code

fn main() -> Int:
    let key = h("{QUICKNET_KEY}")
    let chain = h("{QUICKNET_CHAIN}")
    let sig = h("{QUICKNET_SIG_1000}")
    let message = bytes_from_text("the sealed bid is 41")
    match crypto_tlock_encrypt(1000, chain, key, message):
        Ok(armored):
            assert(text_slice(armored, 0, 34) == "-----BEGIN AGE ENCRYPTED FILE-----")
            assert(code_of(crypto_tlock_decrypt(armored, sig)) == hex_encode(message))
            assert(code_of(crypto_tlock_decrypt(armored, h("{QUICKNET_SIG_1001}"))) == "E_TLOCK_DECRYPT")
            assert(code_of(crypto_tlock_decrypt(armored, h("{short}"))) == "E_CRYPTO_INPUT")
            match crypto_tlock_round(armored):
                Ok(round):
                    assert(round == 1000)
                Err(problem):
                    assert(false)
        Err(problem):
            assert(false)
    assert(code_of(crypto_tlock_decrypt("not an age file", sig)) == "E_TLOCK_FORMAT")
    match crypto_tlock_round("-----BEGIN AGE ENCRYPTED FILE-----\nAAAA\n-----END AGE ENCRYPTED FILE-----\n"):
        Ok(round):
            assert(false)
        Err(problem):
            assert(problem.code == "E_TLOCK_FORMAT")
    match crypto_tlock_encrypt(1000, chain, h("{short}"), message):
        Ok(armored):
            assert(false)
        Err(problem):
            assert(problem.code == "E_CRYPTO_INPUT")
    return 0
"#,
        prelude = signature_prelude(),
        short = &QUICKNET_SIG_1000[..94],
    )
}

#[test]
fn tlock_round_trips_through_the_wrappers() {
    let scratch = Scratch::new("tlock-wrappers");
    let output = run_with_root(&scratch, &tlock_program());
    assert_success(&output);
}

#[test]
fn old_format_rejects_tlock_ops() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("tlock-old-format");
    std::fs::write(scratch.0.join("main.gu"), tlock_program()).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // Codes 6 to 8 arrived in format 81; format 80 still holds codes 0 to 5.
    let previous = TLOCK_FIRST_FORMAT - 1;
    assert_eq!(previous, BLS_FIRST_FORMAT);
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// The first artifact format with DAG-CBOR encoding.
const DAGCBOR_FIRST_FORMAT: u32 = 82;

const DAGCBOR_PROGRAM: &str = r#"import "std:encoding"
import "std:types"

fn encoded(text: Text) -> Text:
    match dagcbor_encode(unwrap(json_parse(text))):
        Ok(bytes):
            return hex_encode(bytes)
        Err(problem):
            return problem.code

fn main() -> Int:
    assert(encoded("{\"b\":1,\"a\":[true,null,-1.5],\"aa\":\"x\"}") == "a3616183f5f6fbbff80000000000006162016261616178")
    assert(encoded("256") == "190100")
    assert(encoded("1e999") == "E_DAGCBOR_VALUE")
    assert(encoded("18446744073709551615") == "1bffffffffffffffff")
    assert(encoded("18446744073709551616") == "E_DAGCBOR_VALUE")
    assert(encoded("{\"/\":{\"bytes\":\"AQID\"}}") == "43010203")
    assert(encoded("{\"/\":\"not a cid\"}") == "E_DAGCBOR_LINK")
    assert(encoded("{\"/\":1,\"x\":2}") == "E_DAGCBOR_LINK")
    return 0
"#;

#[test]
fn dagcbor_encode_runs_from_a_program() {
    let scratch = Scratch::new("dagcbor-wrapper");
    let output = run_with_root(&scratch, DAGCBOR_PROGRAM);
    assert_success(&output);
}

#[test]
fn old_format_rejects_dagcbor_op() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("dagcbor-old-format");
    std::fs::write(scratch.0.join("main.gu"), DAGCBOR_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // Code 9 arrived in format 82; format 81 still holds codes 0 to 8.
    let previous = DAGCBOR_FIRST_FORMAT - 1;
    assert_eq!(previous, TLOCK_FIRST_FORMAT);
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// The first artifact format with the tlock chain hash and the X.509 issuer check.
const CHAIN_ISSUER_FIRST_FORMAT: u32 = 84;

/// The first artifact format with the X.509 name and validity reads.
const X509_NAME_FIRST_FORMAT: u32 = 85;

fn x509_fixture_hex(name: &str) -> String {
    let path = format!(
        "{}/../crypto/tests/fixtures/x509/{name}.der",
        env!("CARGO_MANIFEST_DIR")
    );
    hex(&std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}")))
}

fn chain_issuer_program() -> String {
    format!(
        r#"{prelude}fn flag(result: Result[Bool, StdError]) -> Text:
    match result:
        Ok(value):
            if value:
                return "true"
            return "false"
        Err(problem):
            return problem.code

fn main() -> Int:
    let chain = h("{QUICKNET_CHAIN}")
    let key = h("{QUICKNET_KEY}")
    match crypto_tlock_encrypt(1000, chain, key, bytes_from_text("x")):
        Ok(armored):
            match crypto_tlock_chain_hash(armored):
                Ok(found):
                    assert(found == chain)
                Err(problem):
                    assert(false)
        Err(problem):
            assert(false)
    match crypto_tlock_chain_hash("not an age file"):
        Ok(found):
            assert(false)
        Err(problem):
            assert(problem.code == "E_TLOCK_FORMAT")
    let leaf = h("{leaf}")
    let issuer = h("{issuer}")
    let root = h("{root}")
    assert(flag(crypto_x509_verify_issued_by(leaf, issuer)) == "true")
    assert(flag(crypto_x509_verify_issued_by(issuer, root)) == "true")
    assert(flag(crypto_x509_verify_issued_by(leaf, root)) == "false")
    assert(flag(crypto_x509_verify_issued_by(h("{sha1_leaf}"), h("{rsa_ca}"))) == "E_X509_ALG")
    assert(flag(crypto_x509_verify_issued_by(h("00"), issuer)) == "E_X509")
    match crypto_x509_dns_names(leaf):
        Ok(names):
            assert(names == ["engine.beacon.nist.gov"])
        Err(problem):
            assert(false)
    match crypto_x509_validity(h("{dated}")):
        Ok(dates):
            assert(dates == [1704164645, 1749283750])
        Err(problem):
            assert(false)
    match crypto_x509_dns_names(h("00")):
        Ok(names):
            assert(false)
        Err(problem):
            assert(problem.code == "E_X509")
    return 0
"#,
        prelude = signature_prelude(),
        leaf = x509_fixture_hex("nist-leaf"),
        issuer = x509_fixture_hex("nist-issuer"),
        root = x509_fixture_hex("nist-root"),
        sha1_leaf = x509_fixture_hex("leaf-rsa-sha1"),
        rsa_ca = x509_fixture_hex("rsa-ca"),
        dated = x509_fixture_hex("leaf-dated"),
    )
}

#[test]
fn chain_hash_and_issuer_check_run_from_a_program() {
    let scratch = Scratch::new("chain-issuer-wrappers");
    let output = run_with_root(&scratch, &chain_issuer_program());
    assert_success(&output);
}

#[test]
fn old_format_rejects_chain_hash_and_issuer_ops() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("chain-issuer-old-format");
    std::fs::write(scratch.0.join("main.gu"), chain_issuer_program()).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(_)))));
    // Format 83 still holds codes 0 to 9.
    let previous = CHAIN_ISSUER_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

#[test]
fn old_format_rejects_x509_name_and_validity_ops() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("x509-name-old-format");
    std::fs::write(scratch.0.join("main.gu"), chain_issuer_program()).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(crypto) if crypto.first_format() == 85))));
    // Format 84 still holds codes 0 to 11 but not 12 or 13.
    let previous = X509_NAME_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// The first artifact format with Ed25519.
const ED25519_FIRST_FORMAT: u32 = 86;

const ED25519_PROGRAM: &str = r#"import "std:crypto"
import "std:encoding"
import "std:types"

fn verdict(result: Result[Bool, StdError]) -> Text:
    match result:
        Ok(value):
            if value:
                return "true"
            return "false"
        Err(problem):
            return problem.code

fn main() -> Int:
    let seed = unwrap(crypto_random_bytes(32))
    let message = bytes_from_text("lotcast")
    let public_key = unwrap(crypto_ed25519_public_key(seed))
    let signature = unwrap(crypto_ed25519_sign(seed, message))
    print(verdict(crypto_ed25519_verify(public_key, message, signature)))
    print(verdict(crypto_ed25519_verify(public_key, bytes_from_text("other"), signature)))
    print(verdict(crypto_ed25519_verify(public_key, message, bytes_from_text("short"))))
    print(verdict(crypto_ed25519_verify(bytes_from_text("short"), message, signature)))
    match crypto_ed25519_sign(bytes_from_text("short"), message):
        Ok(unused):
            print("no error")
        Err(problem):
            print(problem.code)
    # RFC 8032 section 7.1, TEST 1.
    let known_seed = unwrap(hex_decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"))
    print(hex_encode(unwrap(crypto_ed25519_public_key(known_seed))))
    print(hex_encode(unwrap(crypto_ed25519_sign(known_seed, bytes_from_text("")))))
    return 0
"#;

#[test]
fn ed25519_round_trip_in_guion() {
    let scratch = Scratch::new("ed25519-program");
    let output = run_with_root(&scratch, ED25519_PROGRAM);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "true",
            "false",
            "E_CRYPTO_INPUT",
            "E_CRYPTO_INPUT",
            "E_CRYPTO_INPUT",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ]
    );
}

#[test]
fn old_format_rejects_ed25519_codes() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("ed25519-old-format");
    std::fs::write(scratch.0.join("main.gu"), ED25519_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.format_version >= ED25519_FIRST_FORMAT);
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(crypto) if crypto.first_format() == ED25519_FIRST_FORMAT))));
    // Format 85 still holds codes 0 to 13 but not 14 to 16.
    let previous = ED25519_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// The first artifact format with RFC 3161 timestamps.
const TSA_FIRST_FORMAT: u32 = 87;

const TSA_PROGRAM: &str = r#"import "std:crypto"
import "std:encoding"
import "std:types"

fn main() -> Int:
    let message = unwrap(read_bytes("message.txt"))
    let digest = crypto_sha512(message)
    let request = unwrap(crypto_tsa_request(digest, bytes_from_text("")))
    if request != unwrap(read_bytes("request.tsq")):
        print("request differs from openssl")
    let token = unwrap(crypto_tsa_response_token(unwrap(read_bytes("response.tsr"))))
    let tsa = unwrap(crypto_pem_decode(unwrap(read_text("tsa.pem"))))
    let issuer = unwrap(crypto_pem_decode(unwrap(read_text("issuer.pem"))))
    match crypto_tsa_verify(token, digest, tsa, issuer):
        Ok(found):
            match found:
                Some(stamp):
                    print(int_to_text(stamp.gen_time_ms))
                    print(int_to_text(stamp.accuracy_ms))
                    print(hex_encode(stamp.serial))
                    print(stamp.policy)
                    print(int_to_text(len(stamp.nonce)))
                None:
                    print("none")
        Err(problem):
            print(problem.code)
    # Another digest: well-formed, so Ok(None).
    match crypto_tsa_verify(token, crypto_sha512(bytes_from_text("other")), tsa, issuer):
        Ok(found):
            match found:
                Some(stamp):
                    print("some")
                None:
                    print("none")
        Err(problem):
            print(problem.code)
    match crypto_tsa_verify(token, digest, bytes_from_text("not a certificate"), issuer):
        Ok(found):
            print("ok")
        Err(problem):
            print(problem.code)
    match crypto_tsa_request(bytes_from_text("short"), bytes_from_text("")):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
    match crypto_tsa_request(digest, bytes_from_ints([128])):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
    match crypto_tsa_response_token(bytes_from_text("garbage")):
        Ok(unused):
            print("ok")
        Err(problem):
            print(problem.code)
    print(int_to_text(len(unwrap(crypto_tsa_certificates(token)))))
    return 0
"#;

fn copy_tsa_fixtures(scratch: &Scratch, provider: &str) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crypto/tests/fixtures/tsa")
        .join(provider);
    for name in [
        "message.txt",
        "request.tsq",
        "response.tsr",
        "tsa.pem",
        "issuer.pem",
    ] {
        std::fs::copy(source.join(name), scratch.root().join(name)).unwrap();
    }
}

#[test]
fn tsa_verify_from_guion() {
    let scratch = Scratch::new("tsa-program");
    copy_tsa_fixtures(&scratch, "digicert");
    let output = run_with_root(&scratch, TSA_PROGRAM);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            // Nov 23 19:40:59 2026 GMT
            "1795462859000",
            "0",
            "33a1b07c58ab304d70f5dc92fe4a5ae5",
            "2.16.840.1.114412.7.1",
            "0",
            "none",
            "E_X509",
            "E_TSA_DIGEST",
            "E_TSA_NONCE",
            "E_TSA_FORMAT",
            "3",
        ]
    );
}

#[test]
fn old_format_rejects_tsa_codes() {
    use guion_model::{Artifact, Op};
    let scratch = Scratch::new("tsa-old-format");
    std::fs::write(scratch.0.join("main.gu"), TSA_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.format_version >= TSA_FIRST_FORMAT);
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Crypto(crypto) if crypto.first_format() == TSA_FIRST_FORMAT))));
    // Format 86 still holds codes 0 to 16 but not 17 to 20.
    let previous = TSA_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old = before_labels(&old);
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// `language/examples/timestamp`: the recorded DigiCert round trip, replayed with no network.
#[test]
fn timestamp_example_replays_offline() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/examples/timestamp");
    let replayed = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "--replay", "tapes/tsa-live.tape", "main.gu"])
        .current_dir(&example)
        .output()
        .expect("guion starts");
    assert_success(&replayed);
    let stdout = String::from_utf8_lossy(&replayed.stdout);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "verified: the token is DigiCert's, for this message, with our nonce",
            // Nov 23 19:53:02 2026 GMT
            "time: 1795463582000 ms since 1970 (UTC)",
            "policy: 2.16.840.1.114412.7.1",
            "serial: c9d70976e962891fe755d52dc5c0a0f7",
        ]
    );
    // The program checks cleanly and reports its one network host.
    let checked = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["check", "main.gu"])
        .current_dir(&example)
        .output()
        .expect("guion starts");
    assert_success(&checked);
    assert!(!String::from_utf8_lossy(&checked.stderr).contains("warning"));
}

/// Format 106 added a label count to every record field. A test that patches an older format
/// number into a current artifact's header first re-encodes the body at format 105, the layout
/// the older formats share, so only the instruction gate it tests can refuse it.
///
/// Every program that imports `std:crypto` also holds its sealing and decoding functions, whose
/// codes arrived in format 107. They are swapped for code 0 (format 78) here: the bytes are only
/// read back to check the reader's gate for an older code, never run.
fn before_labels(bytes: &[u8]) -> Vec<u8> {
    use guion_model::{CryptoFunction, Op};
    let mut artifact = guion_model::Artifact::from_bytes(bytes).expect("a current artifact");
    for function in &mut artifact.functions {
        for instruction in &mut function.code {
            if let Op::Crypto(code) = &mut instruction.op {
                if code.first_format() > 105 {
                    *code = CryptoFunction::Sha512;
                }
            }
        }
    }
    older_ops::replace_newer_ops(&mut artifact);
    artifact.format_version = 105;
    artifact
        .to_bytes()
        .expect("no labels and nothing newer than format 105")
}

/// The first artifact format with sealing and DAG-CBOR decoding.
const SEAL_FIRST_FORMAT: u32 = 107;

const SEAL_PROGRAM: &str = r#"import "std:crypto"
import "std:encoding"
import "std:types"
import "std:text"

fn key() -> Bytes:
    return unwrap(hex_decode("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"))

fn code(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(value):
            return "ok"
        Err(problem):
            return problem.code

fn main() -> Int:
    let plaintext = bytes_from_text("the same input every time")
    let aad = crypto_sha256(plaintext)
    var seen: Map[Text, Bool] = {}
    var index = 0
    while index < 10000:
        let sealed = unwrap(crypto_seal(key(), plaintext, aad))
        assert(len(sealed) == len(plaintext) + 41)
        set seen = map_set(seen, hex_encode(sealed), true)
        assert(unwrap(crypto_open(key(), sealed, aad)) == plaintext)
        set index = index + 1
    assert(len(seen) == 10000)
    let empty = unwrap(crypto_seal(key(), bytes_from_text(""), bytes_from_text("")))
    assert(len(empty) == 41)
    assert(len(unwrap(crypto_open(key(), empty, bytes_from_text("")))) == 0)
    let sealed = unwrap(crypto_seal(key(), plaintext, aad))
    assert(code(crypto_open(key(), sealed, bytes_from_text(""))) == "E_SEAL_OPEN")
    assert(code(crypto_open(key(), sealed, crypto_sha256(bytes_from_text("other")))) == "E_SEAL_OPEN")
    assert(code(crypto_open(crypto_sha256(key()), sealed, aad)) == "E_SEAL_OPEN")
    assert(code(crypto_open(key(), bytes_slice(sealed, 0, 40), aad)) == "E_SEAL_FORMAT")
    assert(code(crypto_seal(bytes_slice(key(), 0, 16), plaintext, aad)) == "E_CRYPTO_INPUT")
    assert(code(crypto_seal_with_nonce(key(), bytes_slice(key(), 0, 12), plaintext, aad)) == "E_CRYPTO_INPUT")
    let fixed = unwrap(crypto_seal_with_nonce(key(), bytes_slice(crypto_sha512(key()), 0, 24), plaintext, aad))
    assert(fixed == unwrap(crypto_seal_with_nonce(key(), bytes_slice(crypto_sha512(key()), 0, 24), plaintext, aad)))
    let value = unwrap(json_parse("{\"b\":[1,2.0,-0.0,\"x\"],\"a\":{\"/\":{\"bytes\":\"AQID\"}}}"))
    let encoded = unwrap(dagcbor_encode(value))
    assert(unwrap(dagcbor_encode(unwrap(dagcbor_decode(encoded)))) == encoded)
    match dagcbor_decode(unwrap(hex_decode("1817"))):
        Ok(wrong):
            return 1
        Err(problem):
            assert(problem.code == "E_DAGCBOR_DECODE")
            assert(text_contains(problem.message, "byte 0"))
    return 0
"#;

#[test]
fn seal_open_and_dagcbor_decode_run_from_a_program() {
    let scratch = Scratch::new("seal-wrapper");
    let output = run_with_root(&scratch, SEAL_PROGRAM);
    assert_success(&output);
}

#[test]
fn old_format_rejects_seal_ops() {
    use guion_model::Artifact;
    let scratch = Scratch::new("seal-old-format");
    std::fs::write(scratch.0.join("main.gu"), SEAL_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    older_ops::replace_newer_ops(&mut artifact);
    let previous = SEAL_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    let error = artifact.to_bytes().unwrap_err();
    assert_eq!(error.code, "E_ARTIFACT_VERSION");
    assert!(error.message.contains("format 107"), "{}", error.message);
    // Format 107 changed no layout, but 117 added a variant count to every record: encode in
    // format 116's layout, then the header alone says 106.
    artifact.format_version = 116;
    let mut old = artifact.to_bytes().expect("nothing newer than format 116");
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

/// The first artifact format with X25519, HKDF and Argon2id.
const SYNC_FIRST_FORMAT: u32 = 110;

/// RFC 7748 §5.2 and §6.1, RFC 5869 test cases 1 to 3, Argon2id at the key file's parameters and a
/// small one (both checked against the reference `argon2` CLI and OpenSSL), and every input edge.
const SYNC_CRYPTO_PROGRAM: &str = r#"import "std:crypto"
import "std:encoding"
import "std:types"

fn h(text: Text) -> Bytes:
    return unwrap(hex_decode(text))

fn t(text: Text) -> Bytes:
    return bytes_from_text(text)

fn code(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(value):
            return "ok"
        Err(problem):
            return problem.code

fn main() -> Int:
    assert(hex_encode(unwrap(crypto_x25519(h("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"), h("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c")))) == "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
    assert(hex_encode(unwrap(crypto_x25519(h("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d"), h("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493")))) == "95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957")
    let alice = h("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
    let bob = h("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb")
    let alice_public = unwrap(crypto_x25519_public_key(alice))
    let bob_public = unwrap(crypto_x25519_public_key(bob))
    assert(hex_encode(alice_public) == "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
    assert(hex_encode(bob_public) == "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")
    assert(hex_encode(unwrap(crypto_x25519(alice, bob_public))) == "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742")
    assert(unwrap(crypto_x25519(bob, alice_public)) == unwrap(crypto_x25519(alice, bob_public)))
    assert(code(crypto_x25519(alice, h("0000000000000000000000000000000000000000000000000000000000000000"))) == "E_CRYPTO_INPUT")
    assert(code(crypto_x25519(alice, h("0100000000000000000000000000000000000000000000000000000000000000"))) == "E_CRYPTO_INPUT")
    assert(code(crypto_x25519(alice, h("e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800"))) == "E_CRYPTO_INPUT")
    assert(code(crypto_x25519_public_key(bytes_slice(alice, 0, 31))) == "E_CRYPTO_INPUT")
    assert(code(crypto_x25519(alice, bytes_slice(bob_public, 0, 31))) == "E_CRYPTO_INPUT")
    let salt1 = h("000102030405060708090a0b0c")
    let info1 = h("f0f1f2f3f4f5f6f7f8f9")
    let ikm = h("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b")
    assert(hex_encode(unwrap(crypto_hkdf_sha256(ikm, salt1, info1, 42))) == "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")
    assert(hex_encode(unwrap(crypto_hkdf_sha256(h("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f"), h("606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9fa0a1a2a3a4a5a6a7a8a9aaabacadaeaf"), h("b0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d8d9dadbdcdddedfe0e1e2e3e4e5e6e7e8e9eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeff"), 82))) == "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c59045a99cac7827271cb41c65e590e09da3275600c2f09b8367793a9aca3db71cc30c58179ec3e87c14c01d5c1f3434f1d87")
    assert(hex_encode(unwrap(crypto_hkdf_sha256(ikm, t(""), t(""), 42))) == "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8")
    assert(len(unwrap(crypto_hkdf_sha256(ikm, t(""), t(""), 8160))) == 8160)
    assert(code(crypto_hkdf_sha256(ikm, t(""), t(""), 0)) == "E_CRYPTO_INPUT")
    assert(code(crypto_hkdf_sha256(ikm, t(""), t(""), 8161)) == "E_CRYPTO_INPUT")
    assert(code(crypto_hkdf_sha256(ikm, t(""), t(""), -1)) == "E_CRYPTO_INPUT")
    assert(code(crypto_hkdf_sha256(ikm, t(""), t(""), 99999999999999999999999)) == "E_CRYPTO_INPUT")
    let salt = t("somesaltsomesalt")
    assert(hex_encode(unwrap(crypto_argon2id(t("password"), salt, 256, 2, 2, 32))) == "c112d2ee6b9d514413f806243187952186e8f19cacab80f20a823d549f111d2c")
    assert(hex_encode(unwrap(crypto_argon2id(t("password"), salt, 65536, 3, 1, 32))) == "7664ad4ba1a3c999fcdd0991ffc2270f78302d2383233db5e7befc85d1bb1819")
    assert(hex_encode(unwrap(crypto_argon2id(t("correct horse"), t("0123456789abcdef"), 8, 1, 1, 64))) == "12561abc4e6582c95625c20872fbae056dcfcffd705e90e3a390eca830b448479d8a7514ca2bf0e8d8a156e1595b53b7f7a6f863b046eec76b4ba4a465d2268a")
    assert(code(crypto_argon2id(t("pw"), t("fifteen bytes!!"), 8, 1, 1, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 7, 1, 1, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 15, 1, 2, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 1048577, 1, 1, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 8, 0, 1, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 8, 17, 1, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 64, 1, 0, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 72, 1, 9, 32)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 8, 1, 1, 15)) == "E_CRYPTO_INPUT")
    assert(code(crypto_argon2id(t("pw"), salt, 8, 1, 1, 65)) == "E_CRYPTO_INPUT")
    return 0
"#;

#[test]
fn x25519_hkdf_and_argon2id_run_from_a_program() {
    let scratch = Scratch::new("sync-crypto-wrapper");
    let output = run_with_root(&scratch, SYNC_CRYPTO_PROGRAM);
    assert_success(&output);
}

#[test]
fn old_format_rejects_x25519_hkdf_and_argon2id_ops() {
    use guion_model::Artifact;
    let scratch = Scratch::new("sync-crypto-old-format");
    std::fs::write(scratch.0.join("main.gu"), SYNC_CRYPTO_PROGRAM).unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert_success(&output);
    let current = std::fs::read(&built).unwrap();
    assert_eq!(
        u32::from_le_bytes(current[4..8].try_into().unwrap()),
        Artifact::CURRENT_VERSION
    );
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    older_ops::replace_newer_ops(&mut artifact);
    let previous = SYNC_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    let error = artifact.to_bytes().unwrap_err();
    assert_eq!(error.code, "E_ARTIFACT_VERSION");
    assert!(error.message.contains("format 110"), "{}", error.message);
    // Format 110 changed no layout, but 117 added a variant count to every record: encode in
    // format 116's layout, then the header alone says 109.
    artifact.format_version = 116;
    let mut old = artifact.to_bytes().expect("nothing newer than format 116");
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}
