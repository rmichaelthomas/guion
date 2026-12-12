//! base32 lower, varints, base58btc, multibase and did:key in `std:encoding` (written in Guion, no
//! new instruction). External vectors are cited where they are used.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-mf-{name}-{}", std::process::id()));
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

const PRELUDE: &str = r#"import "std:encoding"
import "std:crypto"
import "std:types"
import "std:random"

fn code_text(result: Result[Text, StdError]) -> Text:
    match result:
        Ok(value):
            return value
        Err(problem):
            return problem.code

fn code_bytes(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(value):
            return hex_encode(value)
        Err(problem):
            return problem.code

fn code_ints(result: Result[List[Int], StdError]) -> Text:
    match result:
        Ok(value):
            return f"{value[0]},{value[1]}"
        Err(problem):
            return problem.code

fn h(text: Text) -> Bytes:
    return unwrap(hex_decode(text))
"#;

/// draft-msporny-base58-03 ("The Base58 Encoding Scheme"), section 5 "Test Vectors", read at
/// https://datatracker.ietf.org/doc/html/draft-msporny-base58-03 on 2026-12-12. The third vector
/// is the draft's leading-zero case.
#[test]
fn base58btc_draft_vectors() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    assert(base58btc_encode(bytes_from_text(\"Hello World!\")) == \"2NEpo7TZRRrLZSi2U\")
    assert(base58btc_encode(bytes_from_text(\"The quick brown fox jumps over the lazy dog.\")) == \"USm3fpXnKG5EUBx2ndxBDMPVciP5hGey2Jh4NDv6gmeo1LkMeiKrLJUUBk6Z\")
    assert(base58btc_encode(h(\"0000287fb4cd\")) == \"11233QC4\")
    assert(unwrap(base58btc_decode(\"2NEpo7TZRRrLZSi2U\")) == bytes_from_text(\"Hello World!\"))
    assert(unwrap(base58btc_decode(\"USm3fpXnKG5EUBx2ndxBDMPVciP5hGey2Jh4NDv6gmeo1LkMeiKrLJUUBk6Z\")) == bytes_from_text(\"The quick brown fox jumps over the lazy dog.\"))
    assert(code_bytes(base58btc_decode(\"11233QC4\")) == \"0000287fb4cd\")
    # Leading zero bytes are leading 1s, one each; the empty string is empty.
    assert(base58btc_encode(h(\"\")) == \"\")
    assert(base58btc_encode(h(\"00\")) == \"1\")
    assert(base58btc_encode(h(\"000000\")) == \"111\")
    assert(code_bytes(base58btc_decode(\"111\")) == \"000000\")
    assert(code_bytes(base58btc_decode(\"\")) == \"\")
    # Characters outside the alphabet, the four look-alikes included.
    assert(code_bytes(base58btc_decode(\"0\")) == \"E_BASE58\")
    assert(code_bytes(base58btc_decode(\"O\")) == \"E_BASE58\")
    assert(code_bytes(base58btc_decode(\"I\")) == \"E_BASE58\")
    assert(code_bytes(base58btc_decode(\"l\")) == \"E_BASE58\")
    assert(code_bytes(base58btc_decode(\"2NEpo 7\")) == \"E_BASE58\")
    assert(code_bytes(base58btc_decode(\"2NEpo+\")) == \"E_BASE58\")
    return 0
"
    );
    run("base58", &source);
}

/// The did:key Method v0.9 (W3C CCG, https://w3c-ccg.github.io/did-key-spec/), section "Test
/// Vectors", subsections "Ed25519" and "Ed25519 with X25519", read on 2026-12-12. The page gives the
/// identifiers only, so the vectors check that each decodes to a 32-byte key with multicodec 0xed01
/// and re-encodes to the same identifier.
#[test]
fn did_key_spec_vectors_and_refusals() {
    let source = format!(
        "{PRELUDE}
fn round(did: Text) -> Text:
    let key = unwrap(did_key_ed25519_public_key(did))
    assert(len(key) == 32)
    return unwrap(did_key_from_ed25519(key))

fn main() -> Int:
    for did in [\"did:key:z6Mkf5rGMoatrSj1f4CyvuHBeXJELe9RPdzo2PKGNCKVtZxP\", \"did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK\"]:
        assert(round(did) == did)
    # The X25519 key of the second vector (multicodec 0xec) is not an Ed25519 key.
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:z6LSj72tK8brWgZja8NLRwPigth2T9QRiG1uH9oKZuKjdh9p\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK#z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:b6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:web:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:z\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2do\")) == \"E_DID_KEY\")
    assert(code_bytes(did_key_ed25519_public_key(\"did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2do0\")) == \"E_DID_KEY\")
    # 0xed 0x01 and 33 bytes, 0xed 0x00 and 32 bytes: wrong length, wrong codec.
    let long_key = \"did:key:z\" + base58btc_encode(bytes_join([h(\"ed01\"), h(\"00\"), crypto_sha256(h(\"\"))]))
    assert(code_bytes(did_key_ed25519_public_key(long_key)) == \"E_DID_KEY\")
    let wrong_codec = \"did:key:z\" + base58btc_encode(bytes_join([h(\"ed00\"), crypto_sha256(h(\"\"))]))
    assert(code_bytes(did_key_ed25519_public_key(wrong_codec)) == \"E_DID_KEY\")
    assert(code_text(did_key_from_ed25519(h(\"00\"))) == \"E_CRYPTO_INPUT\")
    # A key from a seed, as a did:key and back, verifies a signature made with that seed.
    var index = 0
    while index < 50:
        let seed = crypto_sha256(bytes_from_text(f\"seed {{index}}\"))
        let public_key = unwrap(crypto_ed25519_public_key(seed))
        let did = unwrap(did_key_from_ed25519(public_key))
        assert(text_slice(did, 0, 12) == \"did:key:z6Mk\")
        let message = bytes_from_text(f\"message {{index}}\")
        let signature = unwrap(crypto_ed25519_sign(seed, message))
        let back = unwrap(did_key_ed25519_public_key(did))
        assert(unwrap(crypto_ed25519_verify(back, message, signature)))
        assert(not unwrap(crypto_ed25519_verify(back, bytes_from_text(\"other\"), signature)))
        set index = index + 1
    return 0
"
    );
    run("didkey", &source);
}

#[test]
fn multibase_and_varints() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    assert(code_text(multibase_encode(\"base58btc\", bytes_from_text(\"Hello World!\"))) == \"z2NEpo7TZRRrLZSi2U\")
    assert(code_text(multibase_encode(\"base32\", bytes_from_text(\"foobar\"))) == \"bmzxw6ytboi\")
    assert(code_text(multibase_encode(\"base64\", bytes_from_text(\"x\"))) == \"E_MULTIBASE\")
    assert(code_bytes(multibase_decode(\"z2NEpo7TZRRrLZSi2U\")) == hex_encode(bytes_from_text(\"Hello World!\")))
    assert(code_bytes(multibase_decode(\"bmzxw6ytboi\")) == hex_encode(bytes_from_text(\"foobar\")))
    assert(code_bytes(multibase_decode(\"mZm9vYmFy\")) == \"E_MULTIBASE\")
    assert(code_bytes(multibase_decode(\"BMZXW6YTBOI\")) == \"E_MULTIBASE\")
    assert(code_bytes(multibase_decode(\"\")) == \"E_MULTIBASE\")
    assert(code_bytes(multibase_decode(\"z0\")) == \"E_MULTIBASE\")
    assert(code_bytes(multibase_decode(\"bm\")) == \"E_MULTIBASE\")
    assert(code_bytes(base32_lower_decode(\"MZXQ\")) == \"E_BASE32\")
    # varints: multiformats unsigned-varint examples (1, 127, 128, 255, 300, 16384).
    assert(code_ints(varint_decode(h(\"01\"), 0)) == \"1,1\")
    assert(code_ints(varint_decode(h(\"7f\"), 0)) == \"127,1\")
    assert(code_ints(varint_decode(h(\"8001\"), 0)) == \"128,2\")
    assert(code_ints(varint_decode(h(\"ff01\"), 0)) == \"255,2\")
    assert(code_ints(varint_decode(h(\"ac02\"), 0)) == \"300,2\")
    assert(code_ints(varint_decode(h(\"808001\"), 0)) == \"16384,3\")
    assert(code_ints(varint_decode(h(\"00ac02\"), 1)) == \"300,3\")
    assert(code_ints(varint_decode(h(\"ffffffffffffffff7f\"), 0)) == \"9223372036854775807,9\")
    assert(code_ints(varint_decode(h(\"8000\"), 0)) == \"E_VARINT\")
    assert(code_ints(varint_decode(h(\"ff\"), 0)) == \"E_VARINT\")
    assert(code_ints(varint_decode(h(\"ffffffffffffffffff01\"), 0)) == \"E_VARINT\")
    assert(code_ints(varint_decode(h(\"01\"), 1)) == \"E_VARINT\")
    assert(code_ints(varint_decode(h(\"01\"), -1)) == \"E_VARINT\")
    var value = 0
    while value < 70000:
        let read = unwrap(varint_decode(varint_encode(value), 0))
        assert(read[0] == value)
        set value = value + 7
    return 0
"
    );
    run("multibase", &source);
}

#[test]
fn ten_thousand_seeded_round_trips() {
    let source = format!(
        "{PRELUDE}
fn main() -> Int:
    var rng = random_new(58)
    var count = 0
    while count < 10000:
        let size_draw = random_next_range(rng, 0, 65)
        set rng = size_draw.rng
        let zeros_draw = random_next_range(rng, 0, 5)
        set rng = zeros_draw.rng
        var octets: List[Int] = []
        var index = 0
        while index < size_draw.value:
            if index < zeros_draw.value:
                set octets = list_push(octets, 0)
            else:
                let byte = random_next_range(rng, 0, 256)
                set rng = byte.rng
                set octets = list_push(octets, byte.value)
            set index = index + 1
        let data = bytes_from_ints(octets)
        assert(unwrap(base58btc_decode(base58btc_encode(data))) == data)
        assert(unwrap(multibase_decode(unwrap(multibase_encode(\"base58btc\", data)))) == data)
        assert(unwrap(multibase_decode(unwrap(multibase_encode(\"base32\", data)))) == data)
        set count = count + 1
    print(f\"{{count}}\")
    return 0
"
    );
    assert_eq!(run("random", &source).trim(), "10000");
}
