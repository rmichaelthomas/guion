//! Key derivation: HKDF-SHA-256 (RFC 5869) and Argon2id (RFC 9106).
//!
//! Both are pure and deterministic. Argon2id allocates `memory_kib` KiB for the duration of the
//! call; how much is the caller's choice, inside the bounds below.

use crate::CryptoError;
use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use sha2::Sha256;

/// The longest HKDF-SHA-256 output: 255 blocks of 32 bytes (RFC 5869 §2.3).
pub const HKDF_SHA256_MAX_LENGTH: usize = 255 * 32;
/// The shortest Argon2id salt accepted (RFC 9106 §3.1 recommends 16 bytes).
pub const ARGON2ID_MIN_SALT: usize = 16;
/// The largest Argon2id memory accepted: 1 GiB.
pub const ARGON2ID_MAX_MEMORY_KIB: u32 = 1_048_576;
/// The most Argon2id passes accepted.
pub const ARGON2ID_MAX_PASSES: u32 = 16;
/// The most Argon2id lanes accepted.
pub const ARGON2ID_MAX_LANES: u32 = 8;
/// The shortest and longest Argon2id output accepted, in bytes.
pub const ARGON2ID_LENGTH: std::ops::RangeInclusive<usize> = 16..=64;

fn input(message: impl Into<String>) -> CryptoError {
    CryptoError::new("E_CRYPTO_INPUT", message)
}

/// HKDF-SHA-256: extract with `salt` (empty means 32 zero bytes, as RFC 5869 §2.2 says, which
/// HMAC treats identically), then expand with `info` to `length` bytes, 1 to 8160.
pub fn hkdf_sha256(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    length: i64,
) -> Result<Vec<u8>, CryptoError> {
    let length = usize::try_from(length)
        .ok()
        .filter(|length| (1..=HKDF_SHA256_MAX_LENGTH).contains(length))
        .ok_or_else(|| {
            input(format!(
                "an HKDF-SHA-256 length is 1 to {HKDF_SHA256_MAX_LENGTH} bytes, got {length}"
            ))
        })?;
    let mut out = vec![0u8; length];
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut out)
        .map_err(|_| input("HKDF-SHA-256 expansion failed"))?;
    Ok(out)
}

/// Argon2id version 0x13 with no secret and no associated data, the form `std:crypto` offers.
pub fn argon2id(
    passphrase: &[u8],
    salt: &[u8],
    memory_kib: i64,
    passes: i64,
    lanes: i64,
    length: i64,
) -> Result<Vec<u8>, CryptoError> {
    argon2id_keyed(
        passphrase,
        salt,
        &[],
        &[],
        memory_kib,
        passes,
        lanes,
        length,
    )
}

/// Argon2id version 0x13 with an optional secret `K` and associated data `X` (RFC 9106 §3.1),
/// so the RFC's own test vector can be checked. The bounds are `argon2id`'s.
#[allow(clippy::too_many_arguments)]
pub fn argon2id_keyed(
    passphrase: &[u8],
    salt: &[u8],
    secret: &[u8],
    associated: &[u8],
    memory_kib: i64,
    passes: i64,
    lanes: i64,
    length: i64,
) -> Result<Vec<u8>, CryptoError> {
    if salt.len() < ARGON2ID_MIN_SALT {
        return Err(input(format!(
            "an Argon2id salt is at least {ARGON2ID_MIN_SALT} bytes, got {}",
            salt.len()
        )));
    }
    let lanes = u32::try_from(lanes)
        .ok()
        .filter(|lanes| (1..=ARGON2ID_MAX_LANES).contains(lanes))
        .ok_or_else(|| {
            input(format!(
                "Argon2id lanes are 1 to {ARGON2ID_MAX_LANES}, got {lanes}"
            ))
        })?;
    let memory = u32::try_from(memory_kib)
        .ok()
        .filter(|memory| (8 * lanes..=ARGON2ID_MAX_MEMORY_KIB).contains(memory))
        .ok_or_else(|| {
            input(format!(
                "Argon2id memory is 8 x lanes ({}) to {ARGON2ID_MAX_MEMORY_KIB} KiB, got {memory_kib}",
                8 * lanes
            ))
        })?;
    let passes = u32::try_from(passes)
        .ok()
        .filter(|passes| (1..=ARGON2ID_MAX_PASSES).contains(passes))
        .ok_or_else(|| {
            input(format!(
                "Argon2id passes are 1 to {ARGON2ID_MAX_PASSES}, got {passes}"
            ))
        })?;
    let length = usize::try_from(length)
        .ok()
        .filter(|length| ARGON2ID_LENGTH.contains(length))
        .ok_or_else(|| {
            input(format!(
                "an Argon2id output is {} to {} bytes, got {length}",
                ARGON2ID_LENGTH.start(),
                ARGON2ID_LENGTH.end()
            ))
        })?;
    let mut builder = argon2::ParamsBuilder::new();
    builder
        .m_cost(memory)
        .t_cost(passes)
        .p_cost(lanes)
        .output_len(length);
    if !associated.is_empty() {
        builder.data(
            argon2::AssociatedData::new(associated)
                .map_err(|_| input("Argon2id associated data is too long"))?,
        );
    }
    let params: Params = builder
        .build()
        .map_err(|error| input(format!("Argon2id parameters refused: {error}")))?;
    let hasher = if secret.is_empty() {
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
    } else {
        Argon2::new_with_secret(secret, Algorithm::Argon2id, Version::V0x13, params)
            .map_err(|error| input(format!("Argon2id secret refused: {error}")))?
    };
    let mut out = vec![0u8; length];
    hasher
        .hash_password_into(passphrase, salt, &mut out)
        .map_err(|error| input(format!("Argon2id failed: {error}")))?;
    Ok(out)
}
