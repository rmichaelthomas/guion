//! Parquet Modular Encryption (`PARE` files): the modules of a file, their additional data, and
//! the framing of each encrypted module.
//!
//! An encrypted module is its length (4 bytes, little endian) followed by that many bytes: a
//! 12-byte nonce, the ciphertext and, for AES-GCM, a 16-byte tag. Footers, column metadata and
//! page headers are always AES-GCM; page bodies are AES-GCM in `AES_GCM_V1` files and AES-CTR
//! (no tag) in `AES_GCM_CTR_V1` files. A module's additional data is the file's AAD prefix, the
//! file's unique id, the module's type and its row group, column and page ordinals (16-bit
//! little endian), as the format says.

use super::metadata::EncryptionAlgorithm;
use super::{Failure, Keys};
use guion_crypto::{aes_ctr_xor, aes_gcm_decrypt, aes_gcm_encrypt};

pub const NONCE: usize = 12;
pub const TAG: usize = 16;

/// The kinds of module, numbered as in the format's `ModuleType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Footer = 0,
    ColumnMetaData = 1,
    DataPage = 2,
    DictionaryPage = 3,
    DataPageHeader = 4,
    DictionaryPageHeader = 5,
}

/// What is known about a file's encryption once its footer is read.
#[derive(Clone, Debug)]
pub struct FileCrypto {
    pub ctr: bool,
    /// The AAD prefix and the file's unique id, joined.
    pub aad_file: Vec<u8>,
    pub footer_key: Option<Vec<u8>>,
    columns: Vec<(String, Vec<u8>)>,
    missing_prefix: bool,
}

fn key_size(key: &[u8]) -> bool {
    matches!(key.len(), 16 | 24 | 32)
}

impl FileCrypto {
    /// The file's crypto from its algorithm and the keys the caller gave.
    pub fn new(algorithm: &EncryptionAlgorithm, keys: &Keys) -> Result<Self, Failure> {
        let missing_prefix = algorithm.supply_aad_prefix && keys.aad_prefix.is_empty();
        let prefix: &[u8] = if algorithm.supply_aad_prefix {
            &keys.aad_prefix
        } else {
            algorithm.aad_prefix.as_deref().unwrap_or(&[])
        };
        if !algorithm.supply_aad_prefix && !keys.aad_prefix.is_empty() && keys.aad_prefix != prefix
        {
            return Err(Failure::key(
                "the AAD prefix given is not the one stored in the file",
            ));
        }
        let mut aad_file = prefix.to_vec();
        aad_file.extend_from_slice(&algorithm.aad_file_unique);
        let footer_key = (!keys.footer.is_empty()).then(|| keys.footer.clone());
        if let Some(key) = &footer_key {
            if !key_size(key) {
                return Err(Failure::key(format!(
                    "the footer key is {} bytes; an AES key is 16, 24 or 32",
                    key.len()
                )));
            }
        }
        for (name, key) in &keys.columns {
            if !key_size(key) {
                return Err(Failure::key(format!(
                    "the key for `{name}` is {} bytes; an AES key is 16, 24 or 32",
                    key.len()
                )));
            }
        }
        Ok(FileCrypto {
            ctr: algorithm.ctr,
            aad_file,
            footer_key,
            columns: keys.columns.clone(),
            missing_prefix,
        })
    }

    /// Fails when the file's AAD prefix is not stored in it and the caller gave none.
    pub fn check_prefix(&self) -> Result<(), Failure> {
        if self.missing_prefix {
            return Err(Failure::key(
                "the file's AAD prefix is not stored in it: pass it as `aad_prefix` in the keys",
            ));
        }
        Ok(())
    }

    /// The key of a column that is encrypted with its own key: by the column's path (`a.b`), or
    /// by its key metadata read as text.
    pub fn column_key(&self, path: &[String], key_metadata: &[u8]) -> Result<Vec<u8>, Failure> {
        let dotted = path.join(".");
        let by_metadata = std::str::from_utf8(key_metadata).unwrap_or("");
        for (name, key) in &self.columns {
            if *name == dotted || (!by_metadata.is_empty() && name == by_metadata) {
                return Ok(key.clone());
            }
        }
        // A key named for a list, a map or a struct opens every column inside it.
        for (name, key) in &self.columns {
            if dotted.len() > name.len()
                && dotted.starts_with(name.as_str())
                && dotted.as_bytes()[name.len()] == b'.'
            {
                return Ok(key.clone());
            }
        }
        Err(Failure::key(format!(
            "column `{dotted}` is encrypted with its own key and none was given for it: add it \
             to the keys under `{dotted}`{}",
            if by_metadata.is_empty() {
                String::new()
            } else {
                format!(" or its key metadata `{by_metadata}`")
            }
        )))
    }

    pub fn aad(&self, module: Module, row_group: i16, column: i16, page: Option<i16>) -> Vec<u8> {
        let mut aad = self.aad_file.clone();
        aad.push(module as u8);
        if module != Module::Footer {
            aad.extend_from_slice(&row_group.to_le_bytes());
            aad.extend_from_slice(&column.to_le_bytes());
            if let Some(page) = page {
                aad.extend_from_slice(&page.to_le_bytes());
            }
        }
        aad
    }
}

/// Splits one framed module off the front of `data`: the module's bytes after the length, and
/// the total bytes taken (length included).
pub fn framed(data: &[u8]) -> Result<(&[u8], usize), Failure> {
    let Some(length) = data.get(..4) else {
        return Err(Failure::format(
            "an encrypted module ends before its length",
        ));
    };
    let length = u32::from_le_bytes(length.try_into().expect("four bytes")) as usize;
    let end = 4usize
        .checked_add(length)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| Failure::format("an encrypted module is longer than its data"))?;
    Ok((&data[4..end], end))
}

fn wrong_key(what: &str) -> Failure {
    Failure::key(format!(
        "{what} did not decrypt: the key, the AAD prefix or the file is wrong"
    ))
}

/// Decrypts an AES-GCM module (the bytes after the length prefix).
pub fn gcm_open(key: &[u8], aad: &[u8], module: &[u8], what: &str) -> Result<Vec<u8>, Failure> {
    if module.len() < NONCE + TAG {
        return Err(Failure::format(format!(
            "{what} is too short to be encrypted"
        )));
    }
    aes_gcm_decrypt(key, &module[..NONCE], aad, &module[NONCE..]).map_err(|_| wrong_key(what))
}

/// Decrypts an AES-CTR module (nonce, then ciphertext).
pub fn ctr_open(key: &[u8], module: &[u8], what: &str) -> Result<Vec<u8>, Failure> {
    if module.len() < NONCE {
        return Err(Failure::format(format!(
            "{what} is too short to be encrypted"
        )));
    }
    aes_ctr_xor(key, &module[..NONCE], &module[NONCE..]).map_err(|_| wrong_key(what))
}

/// Encrypts `plain` as a framed AES-GCM module with the given nonce.
pub fn gcm_seal(
    key: &[u8],
    nonce: &[u8; NONCE],
    aad: &[u8],
    plain: &[u8],
) -> Result<Vec<u8>, Failure> {
    let sealed =
        aes_gcm_encrypt(key, nonce, aad, plain).map_err(|error| Failure::key(error.message))?;
    let mut out = Vec::with_capacity(4 + NONCE + sealed.len());
    out.extend_from_slice(&((NONCE + sealed.len()) as u32).to_le_bytes());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Encrypts `plain` as a framed AES-CTR module with the given nonce.
pub fn ctr_seal(key: &[u8], nonce: &[u8; NONCE], plain: &[u8]) -> Result<Vec<u8>, Failure> {
    let sealed = aes_ctr_xor(key, nonce, plain).map_err(|error| Failure::key(error.message))?;
    let mut out = Vec::with_capacity(4 + NONCE + sealed.len());
    out.extend_from_slice(&((NONCE + sealed.len()) as u32).to_le_bytes());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}
