//! `std:encoding` CIDs: `cid_v1` (multibase text), `cid_v1_bytes` (the binary CID DAG-CBOR tag 42
//! carries), `cid_parse` and `cid_from_bytes`. The expected CIDs were computed independently with
//! Python's `hashlib` and `base64` (sha2-256 of the bytes, then `b` + lower-case base32 of
//! 0x01, the codec, 0x12 0x20 and the digest); the empty-map one is the well-known CID of the
//! DAG-CBOR empty map.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-cid-{name}-{}", std::process::id()));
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

fn run(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output: Output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn cids_in_text_and_binary_agree_with_independent_vectors() {
    let out = run(
        "vectors",
        r#"import "std:encoding"
import "std:crypto"

fn main() -> Int:
    let empty = crypto_sha256(unwrap(dagcbor_encode(json_object())))
    print(cid_v1(113, 18, empty))
    print(hex_encode(cid_v1_bytes(113, 18, empty)))
    let hello = crypto_sha256(bytes_from_text("hello"))
    print(cid_v1(85, 18, hello))
    print(hex_encode(cid_v1_bytes(85, 18, hello)))
    let parts = unwrap(cid_from_bytes(cid_v1_bytes(113, 18, empty)))
    print(f"{parts.version} {parts.codec} {parts.hash_code} {hex_encode(parts.digest)}")
    let again = unwrap(cid_parse(cid_v1(113, 18, empty)))
    print(again == parts)
    # A codec above 127 takes a two-byte varint; the binary form is the text form's base32 body.
    let wide = cid_v1_bytes(300, 18, empty)
    print(hex_encode(bytes_slice(wide, 0, 5)))
    print("b" + base32_lower_encode(wide) == cid_v1(300, 18, empty))
    # The binary CID is what DAG-CBOR writes after tag 42 and its 0x00.
    let link = json_set(json_object(), "/", json_text(cid_v1(113, 18, empty)))
    let encoded = unwrap(dagcbor_encode(link))
    print(bytes_slice(encoded, len(encoded) - len(cid_v1_bytes(113, 18, empty)), len(encoded)) == cid_v1_bytes(113, 18, empty))
    return 0
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "bafyreigbtj4x7ip5legnfznufuopl4sg4knzc2cof6duas4b3q2fy6swua"
    );
    assert_eq!(
        lines[1],
        "01711220c19a797fa1fd590cd2e5b42d1cf5f246e29b91684e2f87404b81dc345c7a56a0"
    );
    assert_eq!(
        lines[2],
        "bafkreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq"
    );
    assert_eq!(
        lines[3],
        "015512202cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert_eq!(
        lines[4],
        "1 113 18 c19a797fa1fd590cd2e5b42d1cf5f246e29b91684e2f87404b81dc345c7a56a0"
    );
    assert_eq!(lines[5], "true");
    assert_eq!(lines[6], "01ac021220");
    assert_eq!(lines[7], "true");
    assert_eq!(lines[8], "true");
}

#[test]
fn cid_from_bytes_and_cid_parse_refuse_the_same_things() {
    let out = run(
        "errors",
        r#"import "std:encoding"
import "std:types"

fn code(result: Result[CidParts, StdError]) -> Text:
    match result:
        Ok(parts):
            return "ok"
        Err(problem):
            return problem.code + ": " + problem.message

fn main() -> Int:
    let digest = bytes_from_ints([1, 2, 3, 4])
    let good = cid_v1_bytes(113, 18, digest)
    print(code(cid_from_bytes(good)))
    # CIDv0 (a bare sha2-256 multihash) is version 18 to this reader.
    print(code(cid_from_bytes(bytes_join([bytes_from_ints([18, 32]), bytes_from_ints([0, 0])]))))
    print(code(cid_from_bytes(bytes_from_ints([]))))
    print(code(cid_from_bytes(bytes_slice(good, 0, len(good) - 1))))
    print(code(cid_from_bytes(bytes_join([good, bytes_from_ints([0])]))))
    # A varint with a trailing zero group is not canonical.
    print(code(cid_from_bytes(bytes_from_ints([129, 0, 113, 18, 0]))))
    print(code(cid_parse("B" + text_slice(cid_v1(113, 18, digest), 1, 14))))
    print(code(cid_parse("b!!")))
    print(code(cid_parse("b" + base32_lower_encode(bytes_slice(good, 0, len(good) - 1)))))
    return 0
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "ok");
    assert_eq!(
        lines[1],
        "E_CID: only CIDv1 is supported, this is version 18"
    );
    assert!(
        lines[2].starts_with("E_CID: CID has a bad varint"),
        "{}",
        lines[2]
    );
    assert_eq!(
        lines[3],
        "E_CID: CID digest length does not match its length field"
    );
    assert_eq!(
        lines[4],
        "E_CID: CID digest length does not match its length field"
    );
    assert!(
        lines[5].starts_with("E_CID: CID has a bad varint"),
        "{}",
        lines[5]
    );
    assert_eq!(
        lines[6],
        "E_CID: CID text must start with the multibase prefix b"
    );
    assert!(
        lines[7].starts_with("E_CID: CID text is not base32"),
        "{}",
        lines[7]
    );
    assert_eq!(
        lines[8],
        "E_CID: CID digest length does not match its length field"
    );
}
