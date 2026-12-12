use guion_crypto::{seal, seal_open};

fn unhex(text: &str) -> Vec<u8> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

// draft-irtf-cfrg-xchacha-03 ("XChaCha: eXtended-nonce ChaCha and AEAD_XChaCha20_Poly1305",
// S. Arciszewski, January 2020), Appendix A.3.1 "AEAD_XCHACHA20_POLY1305", copied from
// https://www.ietf.org/archive/id/draft-irtf-cfrg-xchacha-03.txt on 2026-12-12.
const PLAINTEXT: &str = "4c616469657320616e642047656e746c656d656e206f662074686520636c6173
     73206f66202739393a204966204920636f756c64206f6666657220796f75206f
     6e6c79206f6e652074697020666f7220746865206675747572652c2073756e73
     637265656e20776f756c642062652069742e";
const AAD: &str = "50515253c0c1c2c3c4c5c6c7";
const KEY: &str = "808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f";
const IV: &str = "404142434445464748494a4b4c4d4e4f5051525354555657";
const CIPHERTEXT: &str = "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb
     731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452
     2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9
     21f9664c97637da9768812f615c68b13b52e";
const TAG: &str = "c0875924c1c7987947deafd8780acf49";

#[test]
fn draft_xchacha_aead_vector() {
    let sealed = seal(&unhex(KEY), &unhex(IV), &unhex(PLAINTEXT), &unhex(AAD)).unwrap();
    let mut want = vec![0x01];
    want.extend(unhex(IV));
    want.extend(unhex(CIPHERTEXT));
    want.extend(unhex(TAG));
    assert_eq!(sealed, want);
    assert_eq!(
        seal_open(&unhex(KEY), &sealed, &unhex(AAD)).unwrap(),
        unhex(PLAINTEXT)
    );
}

#[test]
fn every_changed_byte_is_refused() {
    let key = [7u8; 32];
    let nonce = [9u8; 24];
    let plaintext: Vec<u8> = (0..64u8).collect();
    let sealed = seal(&key, &nonce, &plaintext, b"hash").unwrap();
    assert_eq!(sealed.len(), 1 + 24 + 64 + 16);
    for position in 0..sealed.len() {
        for flip in [0x01u8, 0x80, 0xff] {
            let mut changed = sealed.clone();
            changed[position] ^= flip;
            let code = seal_open(&key, &changed, b"hash").unwrap_err().code;
            let want = if position == 0 {
                "E_SEAL_FORMAT"
            } else {
                "E_SEAL_OPEN"
            };
            assert_eq!(code, want, "position {position} flip {flip:#x}");
        }
    }
    // Truncation: below 41 bytes is a format error, otherwise it does not open.
    for size in 0..sealed.len() {
        let code = seal_open(&key, &sealed[..size], b"hash").unwrap_err().code;
        let want = if size < 41 {
            "E_SEAL_FORMAT"
        } else {
            "E_SEAL_OPEN"
        };
        assert_eq!(code, want, "size {size}");
    }
}

#[test]
fn wrong_key_or_associated_data_is_refused() {
    let key = [1u8; 32];
    let nonce = [2u8; 24];
    let sealed = seal(&key, &nonce, b"secret", b"").unwrap();
    assert_eq!(seal_open(&key, &sealed, b"").unwrap(), b"secret");
    assert_eq!(
        seal_open(&key, &sealed, b"\0").unwrap_err().code,
        "E_SEAL_OPEN"
    );
    let mut other = key;
    other[31] ^= 1;
    assert_eq!(
        seal_open(&other, &sealed, b"").unwrap_err().code,
        "E_SEAL_OPEN"
    );
    let bound = seal(&key, &nonce, b"secret", b"content-hash-a").unwrap();
    assert_eq!(
        seal_open(&key, &bound, b"content-hash-b").unwrap_err().code,
        "E_SEAL_OPEN"
    );
    // The message never says which input was wrong.
    let wrong_key = seal_open(&other, &bound, b"content-hash-a").unwrap_err();
    let wrong_aad = seal_open(&key, &bound, b"content-hash-b").unwrap_err();
    assert_eq!(wrong_key, wrong_aad);
}

#[test]
fn empty_plaintext_is_41_bytes() {
    let sealed = seal(&[3u8; 32], &[4u8; 24], b"", b"aad").unwrap();
    assert_eq!(sealed.len(), 41);
    assert_eq!(seal_open(&[3u8; 32], &sealed, b"aad").unwrap(), b"");
}

#[test]
fn malformed_inputs() {
    assert_eq!(
        seal(&[0; 31], &[0; 24], b"", b"").unwrap_err().code,
        "E_CRYPTO_INPUT"
    );
    assert_eq!(
        seal(&[0; 33], &[0; 24], b"", b"").unwrap_err().code,
        "E_CRYPTO_INPUT"
    );
    assert_eq!(
        seal(&[0; 32], &[0; 12], b"", b"").unwrap_err().code,
        "E_CRYPTO_INPUT"
    );
    assert_eq!(
        seal(&[0; 32], &[0; 25], b"", b"").unwrap_err().code,
        "E_CRYPTO_INPUT"
    );
    let sealed = seal(&[0; 32], &[0; 24], b"x", b"").unwrap();
    assert_eq!(
        seal_open(&[0; 16], &sealed, b"").unwrap_err().code,
        "E_CRYPTO_INPUT"
    );
    let mut reserved = sealed.clone();
    reserved[0] = 0x02;
    assert_eq!(
        seal_open(&[0; 32], &reserved, b"").unwrap_err().code,
        "E_SEAL_FORMAT"
    );
}
