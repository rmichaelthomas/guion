//! HKDF-SHA-256 against RFC 5869 Appendix A test cases 1 to 3, Argon2id against RFC 9106 §5.3,
//! and every input edge of both.

use guion_crypto::{argon2id, argon2id_keyed, hkdf_sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn range(from: u8, to: u8) -> Vec<u8> {
    (from..=to).collect()
}

#[test]
fn rfc5869_case_1() {
    let okm = hkdf_sha256(&[0x0b; 22], &range(0x00, 0x0c), &range(0xf0, 0xf9), 42).unwrap();
    assert_eq!(
        hex(&okm),
        "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
    );
}

#[test]
fn rfc5869_case_2() {
    let okm = hkdf_sha256(
        &range(0x00, 0x4f),
        &range(0x60, 0xaf),
        &range(0xb0, 0xff),
        82,
    )
    .unwrap();
    assert_eq!(
        hex(&okm),
        "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c\
         59045a99cac7827271cb41c65e590e09da3275600c2f09b8367793a9aca3db71\
         cc30c58179ec3e87c14c01d5c1f3434f1d87"
    );
}

#[test]
fn rfc5869_case_3() {
    let okm = hkdf_sha256(&[0x0b; 22], &[], &[], 42).unwrap();
    assert_eq!(
        hex(&okm),
        "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8"
    );
}

#[test]
fn hkdf_length_edges() {
    assert_eq!(hkdf_sha256(b"k", b"s", b"i", 1).unwrap().len(), 1);
    assert_eq!(hkdf_sha256(b"k", b"s", b"i", 8160).unwrap().len(), 8160);
    for bad in [0, -1, 8161, i64::MAX, i64::MIN] {
        assert_eq!(
            hkdf_sha256(b"k", b"s", b"i", bad).unwrap_err().code,
            "E_CRYPTO_INPUT"
        );
    }
}

#[test]
fn rfc9106_section_5_3_argon2id() {
    let tag = argon2id_keyed(
        &[0x01; 32],
        &[0x02; 16],
        &[0x03; 8],
        &[0x04; 12],
        32,
        3,
        4,
        32,
    )
    .unwrap();
    assert_eq!(
        hex(&tag),
        "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
    );
}

#[test]
fn argon2id_without_secret_matches_the_keyed_form_with_empty_ones() {
    let plain = argon2id(b"password", b"somesaltsomesalt", 64, 1, 1, 32).unwrap();
    let keyed = argon2id_keyed(b"password", b"somesaltsomesalt", &[], &[], 64, 1, 1, 32).unwrap();
    assert_eq!(plain, keyed);
    assert_ne!(
        plain,
        argon2id(b"passwore", b"somesaltsomesalt", 64, 1, 1, 32).unwrap()
    );
}

#[test]
fn argon2id_edges() {
    let salt = [2u8; 16];
    let ok = |m, t, p, l| argon2id(b"pw", &salt, m, t, p, l);
    // The edges that are allowed.
    assert_eq!(ok(8, 1, 1, 16).unwrap().len(), 16);
    assert_eq!(ok(64, 16, 8, 64).unwrap().len(), 64);
    assert_eq!(argon2id(b"", &[0u8; 16], 8, 1, 1, 32).unwrap().len(), 32);
    // Every refusal is E_CRYPTO_INPUT.
    let refusals = [
        argon2id(b"pw", &[2u8; 15], 8, 1, 1, 32),
        ok(7, 1, 1, 32),
        ok(15, 1, 2, 32),
        ok(1_048_577, 1, 1, 32),
        ok(-1, 1, 1, 32),
        ok(8, 0, 1, 32),
        ok(8, 17, 1, 32),
        ok(64, 1, 0, 32),
        ok(72, 1, 9, 32),
        ok(8, 1, 1, 15),
        ok(8, 1, 1, 65),
        ok(8, 1, 1, -1),
        ok(i64::MAX, 1, 1, 32),
    ];
    for (index, refusal) in refusals.into_iter().enumerate() {
        assert_eq!(
            refusal.unwrap_err().code,
            "E_CRYPTO_INPUT",
            "refusal {index}"
        );
    }
}
