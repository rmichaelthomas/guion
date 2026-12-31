//! Signing with RSA and P-256 private keys, for `std:crypto`.
//!
//! All arithmetic on a private key is in `ring`, whose private-key code is written to take the
//! same time whatever the key is; nothing here computes with one. The `rsa` and `p256` crates in
//! `guion-crypto` only verify with public keys. `ring` draws the randomness for PSS salts and
//! ECDSA nonces from the operating system and takes no other source, so
//! `HostPolicy::entropy_source` does not reach it.
//!
//! A message made here says what is wrong with a key and never holds a byte of it.
use guion_crypto::{CryptoError, RsaScheme};
use guion_model::{CryptoFunction, Shared, Value};
use ring::error::KeyRejected;
use ring::rand::{SecureRandom, SystemRandom};
use ring::rsa::PublicKeyComponents;
use ring::signature::{
    EcdsaKeyPair, KeyPair, RsaEncoding, RsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING,
    RSA_PKCS1_SHA256, RSA_PKCS1_SHA384, RSA_PKCS1_SHA512, RSA_PSS_SHA256, RSA_PSS_SHA384,
    RSA_PSS_SHA512,
};

fn refused(message: impl Into<String>) -> CryptoError {
    CryptoError::new("E_CRYPTO_INPUT", message)
}

/// What `ring` found wrong with a key, in plain words.
fn key_problem(kind: &str, problem: KeyRejected) -> CryptoError {
    let reason = match problem.to_string().as_str() {
        "InvalidEncoding" if kind == "RSA" => "it is not PKCS#8 or PKCS#1 DER",
        "InvalidEncoding" => "it is not PKCS#8 DER",
        "WrongAlgorithm" => "it is a key for another algorithm",
        "VersionNotSupported" => {
            "its version, or its use of more than two primes, is not supported"
        }
        "PublicKeyIsMissing" => "it does not hold its public key",
        "TooSmall" => "it is too small; the modulus must be 2048 to 4096 bits",
        "TooLarge" => "it is too large; the modulus must be 2048 to 4096 bits",
        "PrivateModulusLenNotMultipleOf512Bits" => "its primes are not a multiple of 512 bits long",
        "InconsistentComponents" => "its parts do not belong together",
        "InvalidComponent" => "one of its parts is out of range",
        _ => "it was refused",
    };
    refused(format!("cannot use the {kind} private key: {reason}"))
}

/// An RSA key from PKCS#8 (`BEGIN PRIVATE KEY`) or PKCS#1 (`BEGIN RSA PRIVATE KEY`) DER.
fn rsa_key(der: &[u8]) -> Result<RsaKeyPair, CryptoError> {
    RsaKeyPair::from_pkcs8(der)
        .or_else(|problem| {
            if problem.to_string() == "InvalidEncoding" {
                RsaKeyPair::from_der(der)
            } else {
                Err(problem)
            }
        })
        .map_err(|problem| key_problem("RSA", problem))
}

/// A P-256 key from PKCS#8 (`BEGIN PRIVATE KEY`) DER that holds the public key too.
fn p256_key(der: &[u8], random: &SystemRandom) -> Result<EcdsaKeyPair, CryptoError> {
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, random)
        .map_err(|problem| sign_problem(random, key_problem("P-256", problem)))
}

/// `otherwise`, unless the operating system has no randomness to give.
fn sign_problem(random: &SystemRandom, otherwise: CryptoError) -> CryptoError {
    if random.fill(&mut [0u8; 32]).is_err() {
        return CryptoError::new(
            "E_ENTROPY_UNAVAILABLE",
            "the operating system gave no randomness",
        );
    }
    otherwise
}

fn rsa_sign(der: &[u8], message: &[u8], scheme: &str) -> Result<Vec<u8>, CryptoError> {
    let encoding: &'static dyn RsaEncoding = match RsaScheme::from_name(scheme)? {
        RsaScheme::Pkcs1v15Sha256 => &RSA_PKCS1_SHA256,
        RsaScheme::Pkcs1v15Sha384 => &RSA_PKCS1_SHA384,
        RsaScheme::Pkcs1v15Sha512 => &RSA_PKCS1_SHA512,
        RsaScheme::PssSha256 => &RSA_PSS_SHA256,
        RsaScheme::PssSha384 => &RSA_PSS_SHA384,
        RsaScheme::PssSha512 => &RSA_PSS_SHA512,
    };
    let key = rsa_key(der)?;
    let random = SystemRandom::new();
    let mut signature = vec![0u8; key.public().modulus_len()];
    key.sign(encoding, &random, message, &mut signature)
        .map_err(|_| {
            sign_problem(
                &random,
                refused("cannot use the RSA private key: its parts do not belong together"),
            )
        })?;
    Ok(signature)
}

fn p256_sign(der: &[u8], message: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let random = SystemRandom::new();
    let key = p256_key(der, &random)?;
    let signature = key
        .sign(&random, message)
        .map_err(|_| sign_problem(&random, refused("the P-256 private key did not sign")))?;
    Ok(signature.as_ref().to_vec())
}

fn bytes(data: Vec<u8>) -> Value {
    Value::Bytes(Shared::new(data))
}

/// Runs a function for which `CryptoFunction::needs_host` holds. The verifier has checked the
/// operand types; `None` means they are wrong all the same.
pub(crate) fn run(
    function: CryptoFunction,
    operands: &[Value],
) -> Option<Result<Value, CryptoError>> {
    Some(match (function, operands) {
        (
            CryptoFunction::RsaSign,
            [Value::Bytes(key), Value::Bytes(message), Value::Text(scheme)],
        ) => rsa_sign(key, message, scheme.as_ref()).map(bytes),
        (CryptoFunction::EcdsaP256Sign, [Value::Bytes(key), Value::Bytes(message)]) => {
            p256_sign(key, message).map(bytes)
        }
        (CryptoFunction::RsaPublicKey, [Value::Bytes(key)]) => rsa_key(key).map(|key| {
            let public: PublicKeyComponents<Vec<u8>> = key.public().into();
            Value::List(Shared::new(vec![bytes(public.n), bytes(public.e)]))
        }),
        (CryptoFunction::EcdsaP256PublicKey, [Value::Bytes(key)]) => {
            p256_key(key, &SystemRandom::new()).map(|key| bytes(key.public_key().as_ref().to_vec()))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PKCS1: &[u8] = include_bytes!("../tests/fixtures/signing/rfc7515-a2.pkcs1.der");
    const PKCS8: &[u8] = include_bytes!("../tests/fixtures/signing/rfc7515-a2.pkcs8.der");
    const EC: &[u8] = include_bytes!("../tests/fixtures/signing/rfc7515-a3.pkcs8.der");

    /// The digests of what `openssl dgst -sha… -sign` (OpenSSL 4.1.1) writes for this key.
    #[test]
    fn pkcs1v15_signatures_are_the_ones_openssl_makes() {
        for (scheme, digest) in [
            (
                "pkcs1v15-sha256",
                "1d62f3990c4fd07c995697a1c1a4675312653ab7c648a932678925ba70ed7796",
            ),
            (
                "pkcs1v15-sha384",
                "38a43ac0787e126b877f75c3eb851e8d8b941cd9c15a687dfb824fc2a43ccc10",
            ),
            (
                "pkcs1v15-sha512",
                "a3bc8b650b000ecb4216e467ee9089fb100045feb3307e4e2d732f72809d1880",
            ),
        ] {
            for key in [PKCS1, PKCS8] {
                use sha2::Digest;
                let signature = rsa_sign(key, b"Guion signs this", scheme).unwrap();
                assert_eq!(format!("{:x}", sha2::Sha256::digest(&signature)), digest);
            }
        }
    }

    /// Keys with bytes changed, cut short or lengthened: each is refused with a typed error or
    /// still signs, and nothing panics.
    #[test]
    fn ten_thousand_damaged_keys_are_refused_without_a_panic() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let mut refused = 0;
        for round in 0..10_002 {
            let whole = [PKCS1, PKCS8, EC][round % 3];
            let mut key = whole.to_vec();
            match next(4) {
                0 => key.truncate(next(whole.len())),
                1 => key.extend((0..=next(8)).map(|byte| byte as u8)),
                _ => {
                    for _ in 0..=next(3) {
                        // Half of the changes fall on the headers at the start.
                        let within = if next(2) == 0 { 48 } else { whole.len() };
                        let at = next(within);
                        key[at] = next(256) as u8;
                    }
                }
            }
            let outcome = if round % 3 == 2 {
                p256_sign(&key, b"message")
            } else {
                rsa_sign(&key, b"message", "pss-sha256")
            };
            if let Err(error) = outcome {
                assert_eq!(error.code, "E_CRYPTO_INPUT", "{}", error.message);
                refused += 1;
            }
        }
        assert!(refused > 9_000, "{refused} refused");
    }
}
