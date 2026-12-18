//! X25519 against RFC 7748 §5.2 (the two scalar-multiplication vectors and the iterated vector to
//! 1,000 rounds) and §6.1 (the Diffie-Hellman example), plus every input edge.

use guion_crypto::{x25519, x25519_public_key};

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn rfc7748_section_5_2_scalar_multiplication() {
    for (scalar, u, out) in [
        (
            "a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4",
            "e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c",
            "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552",
        ),
        (
            "4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d",
            "e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493",
            "95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957",
        ),
    ] {
        assert_eq!(hex(&x25519(&unhex(scalar), &unhex(u)).unwrap()), out);
    }
}

#[test]
fn rfc7748_section_5_2_iterated() {
    let mut k = unhex("0900000000000000000000000000000000000000000000000000000000000000");
    let mut u = k.clone();
    for round in 1..=1000 {
        let next = x25519(&k, &u).unwrap().to_vec();
        u = k;
        k = next;
        if round == 1 {
            assert_eq!(
                hex(&k),
                "422c8e7a6227d7bca1350b3e2bb7279f7897b87bb6854b783c60e80311ae3079"
            );
        }
    }
    assert_eq!(
        hex(&k),
        "684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51"
    );
}

#[test]
fn rfc7748_section_6_1_diffie_hellman() {
    let alice = unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let bob = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
    let alice_public = x25519_public_key(&alice).unwrap();
    let bob_public = x25519_public_key(&bob).unwrap();
    assert_eq!(
        hex(&alice_public),
        "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
    );
    assert_eq!(
        hex(&bob_public),
        "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f"
    );
    let shared = "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";
    assert_eq!(hex(&x25519(&alice, &bob_public).unwrap()), shared);
    assert_eq!(hex(&x25519(&bob, &alice_public).unwrap()), shared);
}

#[test]
fn wrong_lengths_are_input_errors() {
    let seed = [7u8; 32];
    for bad in [0usize, 31, 33] {
        assert_eq!(
            x25519_public_key(&vec![1; bad]).unwrap_err().code,
            "E_CRYPTO_INPUT"
        );
        assert_eq!(
            x25519(&vec![1; bad], &[9; 32]).unwrap_err().code,
            "E_CRYPTO_INPUT"
        );
        assert_eq!(
            x25519(&seed, &vec![9; bad]).unwrap_err().code,
            "E_CRYPTO_INPUT"
        );
    }
}

#[test]
fn a_low_order_point_is_refused_never_a_secret() {
    let seed = [7u8; 32];
    // u = 0, u = 1 and the order-8 points listed for Curve25519 all give an all-zero result.
    for point in [
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0100000000000000000000000000000000000000000000000000000000000000",
        "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
        "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    ] {
        let error = x25519(&seed, &unhex(point)).unwrap_err();
        assert_eq!(error.code, "E_CRYPTO_INPUT", "{point}");
    }
}
