//! Sealing: XChaCha20-Poly1305 authenticated encryption with associated data.
//!
//! A sealed value is `0x01 || nonce (24 bytes) || ciphertext || tag (16 bytes)`. The first byte
//! names the construction, and `0x01` is XChaCha20-Poly1305 as draft-irtf-cfrg-xchacha-03
//! defines it (HChaCha20 on the key and the first 16 nonce bytes, then the RFC 8439 AEAD with the
//! last 8 nonce bytes); every other value is reserved. The nonce is an argument: this crate never
//! draws randomness, so the caller (the `std:crypto` wrapper) draws it.
//!
//! Errors: `E_CRYPTO_INPUT` for a key that is not 32 bytes or a nonce that is not 24;
//! `E_SEAL_FORMAT` for a sealed value shorter than 41 bytes or with an unknown first byte;
//! `E_SEAL_OPEN` when the value does not authenticate under this key and associated data. That
//! last error never says which of them was wrong.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

use crate::CryptoError;

/// The first byte of a sealed value made with XChaCha20-Poly1305.
pub const SEAL_VERSION: u8 = 0x01;
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
/// The shortest sealed value: version, nonce and tag around an empty plaintext.
const MIN_SEALED: usize = 1 + NONCE_LEN + TAG_LEN;

fn cipher(key: &[u8]) -> Result<XChaCha20Poly1305, CryptoError> {
    if key.len() != KEY_LEN {
        return Err(CryptoError::new(
            "E_CRYPTO_INPUT",
            format!("a sealing key is 32 bytes, this one is {}", key.len()),
        ));
    }
    XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| CryptoError::new("E_CRYPTO_INPUT", "a sealing key is 32 bytes"))
}

/// Seals `plaintext` under `key` with `nonce`, binding `aad` without encrypting it.
pub fn seal(
    key: &[u8],
    nonce: &[u8],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = cipher(key)?;
    if nonce.len() != NONCE_LEN {
        return Err(CryptoError::new(
            "E_CRYPTO_INPUT",
            format!("a sealing nonce is 24 bytes, this one is {}", nonce.len()),
        ));
    }
    let body = cipher
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::new("E_CRYPTO_INPUT", "the plaintext is too long to seal"))?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + body.len());
    out.push(SEAL_VERSION);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Opens a value made by [`seal`] under the same key and associated data.
pub fn open(key: &[u8], sealed: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if sealed.len() < MIN_SEALED {
        return Err(CryptoError::new(
            "E_SEAL_FORMAT",
            format!(
                "a sealed value is at least {MIN_SEALED} bytes, this one is {}",
                sealed.len()
            ),
        ));
    }
    if sealed[0] != SEAL_VERSION {
        return Err(CryptoError::new(
            "E_SEAL_FORMAT",
            format!(
                "a sealed value starts with 0x01, this one starts with 0x{:02x}",
                sealed[0]
            ),
        ));
    }
    let cipher = cipher(key)?;
    let nonce = XNonce::from_slice(&sealed[1..1 + NONCE_LEN]);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &sealed[1 + NONCE_LEN..],
                aad,
            },
        )
        .map_err(|_| {
            CryptoError::new(
                "E_SEAL_OPEN",
                "the sealed value does not open with this key and associated data",
            )
        })
}
