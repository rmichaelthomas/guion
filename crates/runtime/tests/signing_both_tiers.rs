//! RSA and P-256 signing through `std:crypto` and `std:jwt`, run with machine code on and off.
//! The keys are the published examples of RFC 7515 appendices A.2 and A.3.

use guion_compiler::compile_project_with_roots;
use guion_runtime::{HostPolicy, Runtime};
use std::collections::HashMap;
use std::path::Path;

const PROGRAM: &str = r####"import "std:crypto"
import "std:encoding"
import "std:json"
import "std:jwt"
import "std:text"
import "std:types"

fn key_of(source: Text) -> JwtKey:
    match json_parse(source):
        Ok(value):
            return unwrap(jwt_key_from_jwk(value))
        Err(problem):
            return jwt_hmac_key(bytes_from_text(""))

fn shown(result: Result[Bytes, StdError]) -> Text:
    match result:
        Ok(signature):
            return hex_encode(signature)
        Err(problem):
            return problem.code + " " + problem.message

fn holds(result: Result[Bool, StdError]) -> Text:
    match result:
        Ok(true):
            return "holds"
        Ok(false):
            return "does not hold"
        Err(problem):
            return problem.code

fn answers(rsa_jwk: Text, ec_jwk: Text, input: Text) -> Text:
    let rsa = key_of(rsa_jwk).first
    let ec = key_of(ec_jwk).first
    let message = bytes_from_text(input)
    let public_key = unwrap(crypto_rsa_public_key(rsa))
    let point = unwrap(crypto_ecdsa_p256_public_key(ec))
    var lines = [base64url_encode_unpadded(unwrap(crypto_rsa_sign(rsa, message, "pkcs1v15-sha256")))]
    for scheme in ["pkcs1v15-sha256", "pkcs1v15-sha384", "pkcs1v15-sha512", "pss-sha256", "pss-sha384", "pss-sha512"]:
        let signature = unwrap(crypto_rsa_sign(rsa, message, scheme))
        let again = unwrap(crypto_rsa_sign(rsa, message, scheme))
        set lines = list_push(lines, f"{scheme} {len(signature)} {signature == again} {holds(crypto_rsa_verify(public_key[0], public_key[1], message, signature, scheme))}")
    var made = 0
    for round in range(200):
        let text = bytes_from_text(f"message {round}")
        let signature = unwrap(crypto_ecdsa_p256_sign(ec, text))
        if len(signature) == 64 and holds(crypto_ecdsa_p256_verify(point, text, signature)) == "holds" and holds(crypto_ecdsa_p256_verify(point, message, signature)) == "does not hold":
            set made += 1
    set lines = list_push(lines, f"ecdsa {made} {len(point)}")
    set lines = list_push(lines, shown(crypto_rsa_sign(rsa, message, "pkcs1v15-sha1")))
    set lines = list_push(lines, shown(crypto_rsa_sign(ec, message, "pss-sha256")))
    set lines = list_push(lines, shown(crypto_ecdsa_p256_sign(rsa, message)))
    set lines = list_push(lines, shown(crypto_ecdsa_p256_sign(point, message)))
    set lines = list_push(lines, shown(crypto_rsa_sign(bytes_from_text(""), message, "pss-sha256")))
    return text_join(lines, "\n")

fn main() -> Int:
    return 0
"####;

const EXPECTED: &str = "\
pkcs1v15-sha256 256 true holds
pkcs1v15-sha384 256 true holds
pkcs1v15-sha512 256 true holds
pss-sha256 256 false holds
pss-sha384 256 false holds
pss-sha512 256 false holds
ecdsa 200 65
E_CRYPTO_SCHEME unknown RSA scheme; use \"pkcs1v15-\" or \"pss-\" followed by \"sha256\", \"sha384\" or \"sha512\"
E_CRYPTO_INPUT cannot use the RSA private key: it is a key for another algorithm
E_CRYPTO_INPUT cannot use the P-256 private key: it is not PKCS#8 DER
E_CRYPTO_INPUT cannot use the P-256 private key: it is not PKCS#8 DER
E_CRYPTO_INPUT cannot use the RSA private key: it is not PKCS#8 or PKCS#1 DER";

#[test]
fn both_tiers_sign_and_refuse_alike() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/signing");
    let read = |name: &str| std::fs::read_to_string(fixtures.join(name)).unwrap();
    let jws = read("rfc7515-a2.jws");
    let (input, signature) = jws.trim().rsplit_once('.').unwrap();
    let root = std::env::temp_dir().join(format!("guion-signing-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("main.gu"), PROGRAM).unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact =
        compile_project_with_roots(&root.join("main.gu"), &root, Some(&stdlib), &HashMap::new())
            .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let _ = std::fs::remove_dir_all(&root);
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime
            .load(artifact.clone(), HostPolicy::default())
            .expect("loads");
        let value = instance
            .invoke(
                "answers",
                vec![
                    guion_model::Value::Text(read("rfc7515-a2.jwk").as_str().into()),
                    guion_model::Value::Text(read("rfc7515-a3.jwk").as_str().into()),
                    guion_model::Value::Text(input.into()),
                ],
            )
            .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
        // The first line is the RFC's own RS256 signature, byte for byte.
        assert_eq!(value.to_string(), format!("{signature}\n{EXPECTED}"));
    }
}
