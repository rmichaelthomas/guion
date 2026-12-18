//! X25519 (RFC 7748): Diffie-Hellman on Curve25519.
//!
//! Every function here is pure: the 32-byte seed (the RFC's scalar `k`) arrives as an argument and a
//! Guion program draws it with `crypto_random_bytes(32)`. The seed is clamped as RFC 7748 §5
//! requires, so any 32 bytes are a valid seed. A peer's public key is any 32-byte u-coordinate (the
//! top bit is ignored, as §5 says). A shared secret of all zero bytes means the peer's key was a
//! low-order point; that is refused as `E_CRYPTO_INPUT` and never returned as a secret (§6.1).

use crate::CryptoError;
use x25519_dalek::{PublicKey, StaticSecret};

fn bytes32(value: &[u8], what: &str) -> Result<[u8; 32], CryptoError> {
    value.try_into().map_err(|_| {
        CryptoError::new(
            "E_CRYPTO_INPUT",
            format!("an X25519 {what} is 32 bytes, got {}", value.len()),
        )
    })
}

/// The 32-byte public key (`X25519(k, 9)`) for a 32-byte seed.
pub fn x25519_public_key(seed: &[u8]) -> Result<[u8; 32], CryptoError> {
    let secret = StaticSecret::from(bytes32(seed, "seed")?);
    Ok(PublicKey::from(&secret).to_bytes())
}

/// The 32-byte shared secret `X25519(seed, public_key)`. An all-zero result is `E_CRYPTO_INPUT`.
pub fn x25519(seed: &[u8], public_key: &[u8]) -> Result<[u8; 32], CryptoError> {
    let secret = StaticSecret::from(bytes32(seed, "seed")?);
    let peer = PublicKey::from(bytes32(public_key, "public key")?);
    let shared = secret.diffie_hellman(&peer);
    if !shared.was_contributory() {
        return Err(CryptoError::new(
            "E_CRYPTO_INPUT",
            "the X25519 public key is a low-order point (the shared secret is all zero)",
        ));
    }
    Ok(shared.to_bytes())
}
