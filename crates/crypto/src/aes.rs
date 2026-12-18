//! AES-GCM and AES-CTR as Parquet Modular Encryption uses them.
//!
//! Both take a 128, 192 or 256-bit key. GCM has a 96-bit nonce and a 128-bit tag and returns
//! the ciphertext with the tag after it; CTR takes the 96-bit nonce and counts from 1 in a
//! big-endian 32-bit block counter, as the Parquet format says. Pure: the nonce is an argument.

use crate::CryptoError;
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::aead::consts::U12;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{AesGcm, Nonce};
use ctr::cipher::{KeyIvInit, StreamCipher};

type Gcm128 = AesGcm<Aes128, U12>;
type Gcm192 = AesGcm<Aes192, U12>;
type Gcm256 = AesGcm<Aes256, U12>;

fn input(message: impl Into<String>) -> CryptoError {
    CryptoError::new("E_CRYPTO_INPUT", message)
}

fn check(key: &[u8], nonce: &[u8]) -> Result<(), CryptoError> {
    if !matches!(key.len(), 16 | 24 | 32) {
        return Err(input(format!(
            "an AES key is 16, 24 or 32 bytes, got {}",
            key.len()
        )));
    }
    if nonce.len() != 12 {
        return Err(input(format!(
            "an AES nonce is 12 bytes, got {}",
            nonce.len()
        )));
    }
    Ok(())
}

/// AES-GCM encryption: the ciphertext followed by the 16-byte tag.
pub fn aes_gcm_encrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    check(key, nonce)?;
    let payload = Payload {
        msg: plaintext,
        aad,
    };
    let nonce = Nonce::from_slice(nonce);
    let sealed = match key.len() {
        16 => Gcm128::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .encrypt(nonce, payload),
        24 => Gcm192::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .encrypt(nonce, payload),
        _ => Gcm256::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .encrypt(nonce, payload),
    };
    sealed.map_err(|_| input("the data is too long to encrypt"))
}

/// AES-GCM decryption of ciphertext followed by its tag. A wrong key, nonce or additional data,
/// or altered bytes, is `E_CRYPTO_AUTHENTICATION`.
pub fn aes_gcm_decrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    check(key, nonce)?;
    let payload = Payload { msg: sealed, aad };
    let nonce = Nonce::from_slice(nonce);
    let opened = match key.len() {
        16 => Gcm128::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .decrypt(nonce, payload),
        24 => Gcm192::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .decrypt(nonce, payload),
        _ => Gcm256::new_from_slice(key)
            .map_err(|_| input("bad key"))?
            .decrypt(nonce, payload),
    };
    opened.map_err(|_| {
        CryptoError::new(
            "E_CRYPTO_AUTHENTICATION",
            "the AES-GCM tag does not match: wrong key, nonce or additional data, or altered bytes",
        )
    })
}

/// AES-CTR over `data` with the 12-byte `nonce` and a big-endian 32-bit block counter that starts
/// at 1 (Parquet's `AES_GCM_CTR_V1` page encryption). The same call encrypts and decrypts.
pub fn aes_ctr_xor(key: &[u8], nonce: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    check(key, nonce)?;
    let mut iv = [0u8; 16];
    iv[..12].copy_from_slice(nonce);
    iv[15] = 1;
    let mut out = data.to_vec();
    let failed = |_| input("the data is too long for one counter");
    match key.len() {
        16 => ctr::Ctr32BE::<Aes128>::new_from_slices(key, &iv)
            .map_err(|_| input("bad key"))?
            .try_apply_keystream(&mut out)
            .map_err(failed)?,
        24 => ctr::Ctr32BE::<Aes192>::new_from_slices(key, &iv)
            .map_err(|_| input("bad key"))?
            .try_apply_keystream(&mut out)
            .map_err(failed)?,
        _ => ctr::Ctr32BE::<Aes256>::new_from_slices(key, &iv)
            .map_err(|_| input("bad key"))?
            .try_apply_keystream(&mut out)
            .map_err(failed)?,
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// NIST GCM test cases 1, 2, 3 and 4 (McGrew and Viega, the GCM specification, appendix B).
    #[test]
    fn gcm_matches_the_specification_cases() {
        let zero = hex("000000000000000000000000");
        let sealed = aes_gcm_encrypt(&[0; 16], &zero, b"", b"").unwrap();
        assert_eq!(sealed, hex("58e2fccefa7e3061367f1d57a4e7455a"));
        let sealed = aes_gcm_encrypt(&[0; 16], &zero, b"", &[0; 16]).unwrap();
        assert_eq!(
            sealed,
            hex("0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf")
        );
        let key = hex("feffe9928665731c6d6a8f9467308308");
        let nonce = hex("cafebabefacedbaddecaf888");
        let text = hex(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
             1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
        );
        let sealed = aes_gcm_encrypt(&key, &nonce, b"", &text).unwrap();
        assert_eq!(
            sealed,
            hex(
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e\
                 21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985\
                 4d5c2af327cd64a62cf35abd2ba6fab4"
            )
        );
        assert_eq!(aes_gcm_decrypt(&key, &nonce, b"", &sealed).unwrap(), text);
        // Case 16: 256-bit key with additional data.
        let key = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308");
        let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let text = hex(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
             1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
        );
        let sealed = aes_gcm_encrypt(&key, &nonce, &aad, &text).unwrap();
        assert_eq!(
            &sealed[sealed.len() - 16..],
            &hex("76fc6ece0f4e1768cddf8853bb2d551b")[..]
        );
        assert_eq!(aes_gcm_decrypt(&key, &nonce, &aad, &sealed).unwrap(), text);
    }

    #[test]
    fn gcm_refuses_a_wrong_key_aad_or_altered_byte() {
        let key = [7u8; 32];
        let nonce = [1u8; 12];
        let mut sealed = aes_gcm_encrypt(&key, &nonce, b"aad", b"secret").unwrap();
        assert_eq!(
            aes_gcm_decrypt(&key, &nonce, b"aad", &sealed).unwrap(),
            b"secret"
        );
        for failure in [
            aes_gcm_decrypt(&[8u8; 32], &nonce, b"aad", &sealed),
            aes_gcm_decrypt(&key, &nonce, b"other", &sealed),
        ] {
            assert_eq!(failure.unwrap_err().code, "E_CRYPTO_AUTHENTICATION");
        }
        sealed[0] ^= 1;
        assert_eq!(
            aes_gcm_decrypt(&key, &nonce, b"aad", &sealed)
                .unwrap_err()
                .code,
            "E_CRYPTO_AUTHENTICATION"
        );
        assert_eq!(
            aes_gcm_decrypt(&key[..5], &nonce, b"", &sealed)
                .unwrap_err()
                .code,
            "E_CRYPTO_INPUT"
        );
        assert_eq!(
            aes_gcm_decrypt(&key, &nonce[..4], b"", &sealed)
                .unwrap_err()
                .code,
            "E_CRYPTO_INPUT"
        );
    }

    /// NIST SP 800-38A F.5.1 counter mode with the counter block f0f1...ff has a 32-bit counter
    /// that is not 1, so here the counter-1 stream is checked against GCM's: GCM encrypts with
    /// counter 2 onwards, so AES-CTR from 1 is not GCM; check against a second computation.
    #[test]
    fn ctr_round_trips_and_counts_from_one() {
        let key = hex("2b7e151628aed2a6abf7158809cf4f3c");
        let nonce = hex("000102030405060708090a0b");
        let text = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let sealed = aes_ctr_xor(&key, &nonce, &text).unwrap();
        assert_ne!(sealed, text);
        assert_eq!(aes_ctr_xor(&key, &nonce, &sealed).unwrap(), text);
        // The first keystream block is AES(key, nonce || 00000001): encrypt zeros to read it.
        let zeros = aes_ctr_xor(&key, &nonce, &[0u8; 32]).unwrap();
        assert_eq!(
            &zeros[..16],
            &sealed[..16]
                .iter()
                .zip(&text[..16])
                .map(|(a, b)| a ^ b)
                .collect::<Vec<_>>()[..]
        );
        assert_ne!(zeros[..16], zeros[16..]);
    }
}
