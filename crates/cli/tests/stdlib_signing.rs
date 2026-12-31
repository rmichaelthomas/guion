//! RSA and P-256 private keys in `std:crypto` and `std:jwt`: against the `openssl` command, and
//! that no key shows in an error or on a tape.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-sign-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn guion(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(arguments)
            .current_dir(&self.0)
            .env("GUION_NO_PROMPT", "1")
            .output()
            .expect("guion starts")
    }

    fn run(&self, source: &str) -> String {
        std::fs::write(self.0.join("main.gu"), source).unwrap();
        let output = self.guion(&["run", "--file-root", ".", "main.gu"]);
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn openssl(&self, arguments: &[&str]) -> String {
        let output = Command::new("openssl")
            .args(arguments)
            .current_dir(&self.0)
            .output()
            .expect("openssl starts");
        assert!(
            output.status.success(),
            "openssl {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../runtime/tests/fixtures/signing")
        .join(name);
    std::fs::read_to_string(path).unwrap().trim().to_owned()
}

const PREAMBLE: &str = r####"import "std:crypto"
import "std:encoding"
import "std:json"
import "std:jwt"
import "std:text"
import "std:types"

fn pem(path: Text) -> Bytes:
    return unwrap(crypto_pem_decode(unwrap(read_text(path))))

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn say(result: Result[Text, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK")
        Err(problem):
            print(problem.code + " " + problem.message)

fn checked(result: Result[JwtToken, StdError]) -> Unit:
    match result:
        Ok(token):
            print("OK " + token.algorithm + " " + json_stringify(token.claims))
        Err(problem):
            print(problem.code + " " + problem.message)

fn claims() -> Json:
    return json_set(json_object(), "iss", json_text("joe"))

"####;

/// A raw r||s signature as the DER that `openssl dgst` reads.
fn ecdsa_der(raw: &[u8]) -> Vec<u8> {
    let integer = |half: &[u8]| {
        let start = half.iter().position(|byte| *byte != 0).unwrap();
        let mut body = half[start..].to_vec();
        if body[0] >= 128 {
            body.insert(0, 0);
        }
        [vec![2, body.len() as u8], body].concat()
    };
    let body = [integer(&raw[..32]), integer(&raw[32..])].concat();
    [vec![48, body.len() as u8], body].concat()
}

/// Guion signs and `openssl` verifies, then the other way round, with keys `openssl` just made.
/// Also the DER that `jwt_key_from_jwk` writes from a private JWK is a key to `openssl`.
#[test]
fn openssl_and_guion_verify_each_other() {
    if Command::new("openssl").arg("version").output().is_err() {
        eprintln!("skipped: there is no `openssl` command here");
        return;
    }
    let scratch = Scratch::new("openssl");
    let path = |name: &str| scratch.0.join(name);
    std::fs::write(path("message"), "signed on both sides").unwrap();
    scratch.openssl(&["genpkey", "-algorithm", "RSA", "-out", "rsa.pem"]);
    scratch.openssl(&["pkey", "-in", "rsa.pem", "-pubout", "-out", "rsa.pub"]);
    scratch.openssl(&[
        "genpkey",
        "-algorithm",
        "EC",
        "-pkeyopt",
        "ec_paramgen_curve:P-256",
        "-out",
        "ec.pem",
    ]);
    scratch.openssl(&["pkey", "-in", "ec.pem", "-pubout", "-out", "ec.pub"]);
    let schemes = [
        ("pkcs1v15-sha256", "-sha256", false),
        ("pkcs1v15-sha384", "-sha384", false),
        ("pkcs1v15-sha512", "-sha512", false),
        ("pss-sha256", "-sha256", true),
        ("pss-sha384", "-sha384", true),
        ("pss-sha512", "-sha512", true),
    ];
    let pss = |padded: bool| -> Vec<&str> {
        if padded {
            // -1: a salt as long as the digest.
            vec![
                "-sigopt",
                "rsa_padding_mode:pss",
                "-sigopt",
                "rsa_pss_saltlen:-1",
            ]
        } else {
            vec![]
        }
    };
    for (scheme, digest, padded) in schemes {
        let theirs = format!("{scheme}.theirs");
        let mut arguments = vec!["dgst", digest, "-sign", "rsa.pem", "-out", &theirs];
        arguments.extend(pss(padded));
        arguments.push("message");
        scratch.openssl(&arguments);
    }
    let source = PREAMBLE.to_owned()
        + r####"fn main() -> Int:
    let message = unwrap(read_bytes("message"))
    let rsa = pem("rsa.pem")
    let public_key = unwrap(crypto_rsa_public_key(rsa))
    for scheme in ["pkcs1v15-sha256", "pkcs1v15-sha384", "pkcs1v15-sha512", "pss-sha256", "pss-sha384", "pss-sha512"]:
        unwrap(write_bytes(scheme + ".ours", unwrap(crypto_rsa_sign(rsa, message, scheme))))
        print(unwrap(crypto_rsa_verify(public_key[0], public_key[1], message, unwrap(read_bytes(scheme + ".theirs")), scheme)))
    unwrap(write_bytes("ec.ours", unwrap(crypto_ecdsa_p256_sign(pem("ec.pem"), message))))
    unwrap(write_text("rs256.jwt", unwrap(jwt_sign(claims(), "RS256", jwt_rsa_private_key(rsa)))))
    unwrap(write_text("es256.jwt", unwrap(jwt_sign(claims(), "ES256", jwt_es256_private_key(pem("ec.pem"))))))
    unwrap(write_bytes("jwk-rsa.der", key_of(unwrap(read_text("rsa.jwk"))).first))
    unwrap(write_bytes("jwk-ec.der", key_of(unwrap(read_text("ec.jwk"))).first))
    return 0
"####;
    std::fs::write(path("rsa.jwk"), fixture("rfc7515-a2.jwk")).unwrap();
    std::fs::write(path("ec.jwk"), fixture("rfc7515-a3.jwk")).unwrap();
    assert_eq!(scratch.run(&source), "true\n".repeat(6));
    for (scheme, digest, padded) in schemes {
        let ours = format!("{scheme}.ours");
        let mut arguments = vec!["dgst", digest, "-verify", "rsa.pub", "-signature", &ours];
        arguments.extend(pss(padded));
        arguments.push("message");
        assert!(scratch.openssl(&arguments).contains("Verified OK"));
    }
    let raw = std::fs::read(path("ec.ours")).unwrap();
    std::fs::write(path("ec.der"), ecdsa_der(&raw)).unwrap();
    let verify_ec = |signature: &str, message: &str| {
        scratch.openssl(&[
            "dgst",
            "-sha256",
            "-verify",
            "ec.pub",
            "-signature",
            signature,
            message,
        ])
    };
    assert!(verify_ec("ec.der", "message").contains("Verified OK"));
    // The two tokens, whose signature part is unpadded base64url.
    for token in ["rs256", "es256"] {
        let text = std::fs::read_to_string(path(&format!("{token}.jwt"))).unwrap();
        let (input, signature) = text.rsplit_once('.').unwrap();
        std::fs::write(path("input"), input).unwrap();
        let mut standard = signature.replace('-', "+").replace('_', "/");
        while standard.len() % 4 != 0 {
            standard.push('=');
        }
        std::fs::write(path("signature.b64"), standard).unwrap();
        scratch.openssl(&[
            "base64",
            "-d",
            "-A",
            "-in",
            "signature.b64",
            "-out",
            "signature",
        ]);
        let verified = if token == "rs256" {
            scratch.openssl(&[
                "dgst",
                "-sha256",
                "-verify",
                "rsa.pub",
                "-signature",
                "signature",
                "input",
            ])
        } else {
            let raw = std::fs::read(path("signature")).unwrap();
            std::fs::write(path("signature.der"), ecdsa_der(&raw)).unwrap();
            verify_ec("signature.der", "input")
        };
        assert!(verified.contains("Verified OK"));
    }
    scratch.openssl(&[
        "rsa",
        "-inform",
        "DER",
        "-in",
        "jwk-rsa.der",
        "-check",
        "-noout",
    ]);
    scratch.openssl(&[
        "ec",
        "-inform",
        "DER",
        "-in",
        "jwk-ec.der",
        "-check",
        "-noout",
    ]);
}

/// Every algorithm with a private key, from a JWK, verified with the private and the public key;
/// and each way of giving the wrong key.
#[test]
fn tokens_are_signed_with_private_keys_only() {
    let scratch = Scratch::new("tokens");
    let rsa = fixture("rfc7515-a2.jwk");
    let ec = fixture("rfc7515-a3.jwk");
    std::fs::write(scratch.0.join("rsa.jwk"), &rsa).unwrap();
    std::fs::write(scratch.0.join("ec.jwk"), &ec).unwrap();
    let source = PREAMBLE.to_owned()
        + r####"fn without(jwk: Json, names: List[Text]) -> Json:
    var kept = json_object()
    for name in unwrap(json_keys(jwk)):
        var dropped = false
        for other in names:
            if other == name:
                set dropped = true
        if not dropped:
            set kept = json_set(kept, name, json_get(jwk, name))
    return kept

fn refused(jwk: Json) -> Unit:
    match jwt_key_from_jwk(jwk):
        Ok(key):
            say(jwt_sign(claims(), "RS256", key))
        Err(problem):
            print(problem.code + " " + problem.message)

fn main() -> Int:
    let rsa_jwk = unwrap(json_parse(unwrap(read_text("rsa.jwk"))))
    let ec_jwk = unwrap(json_parse(unwrap(read_text("ec.jwk"))))
    let rsa = unwrap(jwt_key_from_jwk(rsa_jwk))
    let ec = unwrap(jwt_key_from_jwk(ec_jwk))
    let rsa_public = unwrap(jwt_key_from_jwk(without(rsa_jwk, ["d", "p", "q", "dp", "dq", "qi"])))
    let ec_public = unwrap(jwt_key_from_jwk(without(ec_jwk, ["d"])))
    let checks = jwt_checks(0, issuer="joe", require_expiry=false)
    for algorithm in ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512"]:
        let token = unwrap(jwt_sign(claims(), algorithm, rsa, header={"kid": "k1"}))
        checked(jwt_verify(token, [algorithm], rsa, checks))
        checked(jwt_verify(token, [algorithm], rsa_public, checks))
        checked(jwt_verify(text_replace(token, ".eyJ", ".eyI"), [algorithm], rsa_public, checks))
    let token = unwrap(jwt_sign(claims(), "ES256", ec))
    checked(jwt_verify(token, ["ES256"], ec, checks))
    checked(jwt_verify(token, ["ES256"], ec_public, checks))
    print("wrong keys")
    say(jwt_sign(claims(), "RS256", rsa_public))
    say(jwt_sign(claims(), "ES256", ec_public))
    say(jwt_sign(claims(), "RS256", ec))
    say(jwt_sign(claims(), "ES256", rsa))
    say(jwt_sign(claims(), "HS256", rsa))
    say(jwt_sign(claims(), "EdDSA", ec))
    say(jwt_sign(claims(), "RS256", jwt_rsa_private_key(ec.first)))
    say(jwt_sign(claims(), "ES256", jwt_es256_private_key(rsa.first)))
    checked(jwt_verify(token, ["ES256"], jwt_es256_private_key(bytes_from_text("key")), checks))
    refused(without(rsa_jwk, ["q"]))
    refused(without(rsa_jwk, ["p"]))
    refused(json_set(rsa_jwk, "q", json_get(rsa_jwk, "p")))
    refused(json_set(rsa_jwk, "dp", json_get(rsa_jwk, "dq")))
    refused(json_set(ec_jwk, "d", json_text("AQAB")))
    say(jwt_sign(claims(), "ES256", key_of(json_stringify(json_set(ec_jwk, "x", json_get(ec_jwk, "y"))))))
    say(jwt_sign(claims(), "ES256", key_of(json_stringify(json_set(ec_jwk, "d", json_get(ec_jwk, "y"))))))
    print(rsa)
    return 0
"####;
    let output = scratch.run(&source);
    let (tokens, wrong) = output.split_once("wrong keys\n").unwrap();
    let mut expected = String::new();
    for algorithm in ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512"] {
        expected += &format!("OK {algorithm} {{\"iss\":\"joe\"}}\n").repeat(2);
        expected += "E_JWT_SIGNATURE the signature does not verify\n";
    }
    expected += &"OK ES256 {\"iss\":\"joe\"}\n".repeat(2);
    assert_eq!(tokens, expected);
    for line in wrong.lines().filter(|line| !line.starts_with("JwtKey(")) {
        assert!(line.starts_with("E_JWT_KEY "), "{line}");
    }
    assert_eq!(wrong.lines().count(), 17, "{wrong}");
    // No run of 8 characters of a secret member shows, in base64url or as the start of its bytes.
    for jwk in [&rsa, &ec] {
        for member in ["d", "p", "q", "dp", "dq", "qi"] {
            let Some((_, rest)) = jwk.split_once(&format!("\"{member}\":\"")) else {
                continue;
            };
            let secret = rest.split('"').next().unwrap();
            assert!(!output.contains(&secret[..8]), "{member} shows");
        }
    }
}

/// A tape records the signature and never the key, and a replay gives the recorded signature
/// though each signing draws new randomness.
#[test]
fn a_tape_holds_the_signature_and_not_the_key() {
    let scratch = Scratch::new("tape");
    let ec = fixture("rfc7515-a3.jwk");
    let source = format!(
        "{PREAMBLE}fn main() -> Int:\n    let key = key_of(\"{}\")\n    print(unwrap(jwt_sign(claims(), \"ES256\", key)))\n    print(hex_encode(unwrap(crypto_ecdsa_p256_sign(key.first, bytes_from_text(\"m\")))))\n    return 0\n",
        ec.replace('"', "\\\"")
    );
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let recorded = scratch.guion(&["run", "--record", "run.tape", "main.gu"]);
    assert!(
        recorded.status.success(),
        "{}",
        String::from_utf8_lossy(&recorded.stderr)
    );
    let again = scratch.guion(&["run", "main.gu"]);
    assert_ne!(again.stdout, recorded.stdout);
    let replayed = scratch.guion(&["run", "--replay", "run.tape", "main.gu"]);
    assert_eq!(
        replayed.stdout,
        recorded.stdout,
        "{}",
        String::from_utf8_lossy(&replayed.stderr)
    );
    let tape = std::fs::read_to_string(scratch.0.join("run.tape")).unwrap();
    assert_eq!(tape.matches("CryptoEcdsaP256Sign").count(), 2, "{tape}");
    // The private scalar: base64url as in the JWK, hexadecimal, base64 inside the DER, and as
    // the list of numbers.
    for shape in [
        "jpsQnnGQ",
        "8e9b109e719098bf",
        "142, 155, 16",
        "142,155,16",
        "jpsQnnGQmL+Y",
    ] {
        assert!(!tape.contains(shape), "{shape}");
    }
}

/// The text of a PEM private key that a program passes on is not written among the arguments of
/// a recorded call.
#[test]
fn a_tape_does_not_show_the_text_of_a_private_key() {
    let scratch = Scratch::new("tape-pem");
    std::fs::write(
        scratch.0.join("main.gu"),
        "fn main() -> Int:\n    match write_text(\"absent/key.pem\", \"-----BEGIN PRIVATE KEY-----\\nMC4CAQAwBQYDK2VwBCIEIhidden\"):\n        Ok(done):\n            print(\"odd\")\n        Err(problem):\n            print(\"refused\")\n    return 0\n",
    )
    .unwrap();
    let recorded = scratch.guion(&["run", "--file-root", ".", "--record", "run.tape", "main.gu"]);
    assert_eq!(String::from_utf8_lossy(&recorded.stdout), "refused\n");
    let tape = std::fs::read_to_string(scratch.0.join("run.tape")).unwrap();
    assert!(tape.contains("<private key>"), "{tape}");
    assert!(!tape.contains("MC4CAQAwBQYDK2Vw"), "{tape}");
}
