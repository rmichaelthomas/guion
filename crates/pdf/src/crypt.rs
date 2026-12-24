//! The standard security handler (ISO 32000-2 7.6.4), revisions 2 to 6: RC4 with 40 to 128-bit
//! keys, AES-128 and AES-256. MD5 and RC4 are here because nothing else in Guion needs them.

use crate::object::{Dict, Object};
use crate::Error;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use sha2::{Digest, Sha256, Sha384, Sha512};

const PAD: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Method {
    None,
    Rc4,
    Aes128,
    Aes256,
}

pub struct Security {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    pub metadata: bool,
}

/// What the file's `/Encrypt` dictionary asks for.
struct Scheme {
    revision: i64,
    length: usize,
    owner: Vec<u8>,
    user: Vec<u8>,
    permissions: i32,
    metadata: bool,
    id: Vec<u8>,
}

impl Security {
    /// Opens the handler with `password`, tried as the user and then as the owner password.
    pub fn open(encrypt: &Dict, id: &[u8], password: &[u8]) -> Result<Security, Error> {
        if encrypt.get("Filter").as_name() != Some("Standard") {
            return Err(Error::unsupported(
                "the file is encrypted with a security handler other than the standard one",
            ));
        }
        let number = |key: &str| encrypt.get(key).as_int().unwrap_or(0);
        let version = number("V");
        let revision = number("R");
        if !matches!(version, 1 | 2 | 4 | 5) || !(2..=6).contains(&revision) {
            return Err(Error::unsupported(
                "the file uses an encryption version this reader does not know",
            ));
        }
        let string = |key: &str| encrypt.get(key).as_string().unwrap_or(&[]).to_vec();
        let metadata = encrypt.get("EncryptMetadata") != &Object::Bool(false);
        let (strings, streams) = match version {
            1 | 2 => (Method::Rc4, Method::Rc4),
            _ => {
                let filters = encrypt.get("CF").as_dict();
                let method = |key: &str| {
                    let name = encrypt.get(key).as_name().unwrap_or("Identity");
                    if name == "Identity" {
                        return Method::None;
                    }
                    let cfm = filters
                        .and_then(|f| f.get(name).as_dict())
                        .and_then(|f| f.get("CFM").as_name());
                    match cfm {
                        Some("V2") => Method::Rc4,
                        Some("AESV2") => Method::Aes128,
                        Some("AESV3") => Method::Aes256,
                        _ => Method::None,
                    }
                };
                (method("StrF"), method("StmF"))
            }
        };
        let length = match version {
            1 => 5,
            2 => (number("Length").clamp(40, 128) / 8) as usize,
            4 => 16,
            _ => 32,
        };
        let scheme = Scheme {
            revision,
            length,
            owner: string("O"),
            user: string("U"),
            permissions: number("P") as i32,
            metadata,
            id: id.to_vec(),
        };
        let key = if revision >= 5 {
            scheme.key_256(password, &string("OE"), &string("UE"))
        } else {
            scheme.key_md5(password)
        };
        match key {
            Some(key) => Ok(Security {
                key,
                strings,
                streams,
                metadata,
            }),
            None => Err(Error::password(if password.is_empty() {
                "the file needs a password"
            } else {
                "the password is not the file's"
            })),
        }
    }

    fn object_key(&self, id: (u32, u16), method: Method) -> Vec<u8> {
        if method == Method::Aes256 {
            return self.key.clone();
        }
        let mut input = self.key.clone();
        input.extend_from_slice(&id.0.to_le_bytes()[..3]);
        input.extend_from_slice(&id.1.to_le_bytes());
        if method == Method::Aes128 {
            input.extend_from_slice(b"sAlT");
        }
        md5(&input)[..(self.key.len() + 5).min(16)].to_vec()
    }

    fn apply(&self, data: &[u8], id: (u32, u16), method: Method) -> Vec<u8> {
        match method {
            Method::None => data.to_vec(),
            Method::Rc4 => rc4(&self.object_key(id, method), data),
            Method::Aes128 | Method::Aes256 => {
                if data.len() < 32 {
                    return Vec::new();
                }
                let key = self.object_key(id, method);
                let mut out = cbc_decrypt(&key, &data[..16], &data[16..]);
                // PKCS#7: the last byte says how many to drop.
                if let Some(&pad) = out.last() {
                    let keep = out.len().saturating_sub(usize::from(pad.min(16)));
                    out.truncate(keep);
                }
                out
            }
        }
    }

    pub fn string(&self, data: &[u8], id: (u32, u16)) -> Vec<u8> {
        self.apply(data, id, self.strings)
    }

    pub fn stream(&self, data: &[u8], id: (u32, u16)) -> Vec<u8> {
        self.apply(data, id, self.streams)
    }
}

fn padded(password: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let n = password.len().min(32);
    out[..n].copy_from_slice(&password[..n]);
    out[n..].copy_from_slice(&PAD[..32 - n]);
    out
}

impl Scheme {
    /// Algorithms 2 to 7: the file key for revisions 2 to 4, or `None` for a wrong password.
    fn key_md5(&self, password: &[u8]) -> Option<Vec<u8>> {
        if self.owner.len() < 32 || self.user.len() < 16 {
            return None;
        }
        if let Some(key) = self.check_user(&padded(password)) {
            return Some(key);
        }
        // As the owner password: it unlocks the padded user password.
        let mut digest = md5(&padded(password));
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest[..self.length]);
            }
        }
        let owner_key = &digest[..self.length];
        let mut user = self.owner[..32].to_vec();
        if self.revision == 2 {
            user = rc4(owner_key, &user);
        } else {
            for round in (0..20u8).rev() {
                let key: Vec<u8> = owner_key.iter().map(|b| b ^ round).collect();
                user = rc4(&key, &user);
            }
        }
        self.check_user(&padded(&user))
    }

    fn check_user(&self, password: &[u8; 32]) -> Option<Vec<u8>> {
        let mut input = password.to_vec();
        input.extend_from_slice(&self.owner[..32]);
        input.extend_from_slice(&self.permissions.to_le_bytes());
        input.extend_from_slice(&self.id);
        if self.revision >= 4 && !self.metadata {
            input.extend_from_slice(&[0xFF; 4]);
        }
        let mut digest = md5(&input);
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest[..self.length]);
            }
        }
        let key = digest[..self.length].to_vec();
        let matches = if self.revision == 2 {
            rc4(&key, &PAD)[..16] == self.user[..16]
        } else {
            let mut input = PAD.to_vec();
            input.extend_from_slice(&self.id);
            let mut value = md5(&input).to_vec();
            for round in 0..20u8 {
                let round_key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
                value = rc4(&round_key, &value);
            }
            value[..16] == self.user[..16]
        };
        matches.then_some(key)
    }

    /// Algorithm 2.A: the file key for revisions 5 and 6.
    fn key_256(&self, password: &[u8], owner_key: &[u8], user_key: &[u8]) -> Option<Vec<u8>> {
        if self.owner.len() < 48 || self.user.len() < 48 {
            return None;
        }
        let password = &password[..password.len().min(127)];
        let user = &self.user[..48];
        let (salted, wrapped) = if self.hash(password, &user[32..40], &[])[..] == user[..32] {
            (self.hash(password, &user[40..48], &[]), user_key)
        } else if self.hash(password, &self.owner[32..40], user)[..] == self.owner[..32] {
            (self.hash(password, &self.owner[40..48], user), owner_key)
        } else {
            return None;
        };
        (wrapped.len() >= 32).then(|| cbc_decrypt(&salted, &[0; 16], &wrapped[..32]))
    }

    /// Algorithm 2.B (revision 6); revision 5 is one SHA-256.
    fn hash(&self, password: &[u8], salt: &[u8], user: &[u8]) -> Vec<u8> {
        let mut key = Sha256::digest([password, salt, user].concat()).to_vec();
        if self.revision < 6 {
            return key;
        }
        let mut round = 0usize;
        loop {
            let block = [password, &key, user].concat();
            let data = block.repeat(64);
            let encrypted = cbc_encrypt(&key[..16], &key[16..32], &data);
            // The first sixteen bytes as one big number, modulo 3.
            let rest: u32 = encrypted[..16].iter().map(|&b| u32::from(b)).sum::<u32>() % 3;
            key = match rest {
                0 => Sha256::digest(&encrypted).to_vec(),
                1 => Sha384::digest(&encrypted).to_vec(),
                _ => Sha512::digest(&encrypted).to_vec(),
            };
            let last = usize::from(*encrypted.last().unwrap_or(&0));
            round += 1;
            if round >= 64 && last + 32 <= round {
                break;
            }
        }
        key.truncate(32);
        key
    }
}

enum Cipher {
    Small(Box<aes::Aes128>),
    Large(Box<aes::Aes256>),
}

impl Cipher {
    fn new(key: &[u8]) -> Option<Cipher> {
        match key.len() {
            16 => aes::Aes128::new_from_slice(key)
                .ok()
                .map(|c| Cipher::Small(Box::new(c))),
            32 => aes::Aes256::new_from_slice(key)
                .ok()
                .map(|c| Cipher::Large(Box::new(c))),
            _ => None,
        }
    }
}

fn cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Vec<u8> {
    let Some(cipher) = Cipher::new(key) else {
        return Vec::new();
    };
    let mut previous = [0u8; 16];
    previous.copy_from_slice(&iv[..16]);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(16) {
        let mut block = aes::Block::clone_from_slice(chunk);
        match &cipher {
            Cipher::Small(c) => c.decrypt_block(&mut block),
            Cipher::Large(c) => c.decrypt_block(&mut block),
        }
        for (b, p) in block.iter_mut().zip(previous) {
            *b ^= p;
        }
        previous.copy_from_slice(chunk);
        out.extend_from_slice(&block);
    }
    out
}

pub(crate) fn cbc_encrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Vec<u8> {
    let Some(cipher) = Cipher::new(key) else {
        return vec![0; data.len()];
    };
    let mut previous = [0u8; 16];
    previous.copy_from_slice(&iv[..16]);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(16) {
        let mut block = aes::Block::clone_from_slice(chunk);
        for (b, p) in block.iter_mut().zip(previous) {
            *b ^= p;
        }
        match &cipher {
            Cipher::Small(c) => c.encrypt_block(&mut block),
            Cipher::Large(c) => c.encrypt_block(&mut block),
        }
        previous.copy_from_slice(&block);
        out.extend_from_slice(&block);
    }
    out
}

pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut state: [u8; 256] = [0; 256];
    for (i, s) in state.iter_mut().enumerate() {
        *s = i as u8;
    }
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|&byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(state[usize::from(i)]);
            state.swap(usize::from(i), usize::from(j));
            byte ^ state[usize::from(state[usize::from(i)].wrapping_add(state[usize::from(j)]))]
        })
        .collect()
}

/// MD5 (RFC 1321), only for the key derivations old PDF encryption prescribes.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const SHIFTS: [[u32; 4]; 4] = [
        [7, 12, 17, 22],
        [5, 9, 14, 20],
        [4, 11, 16, 23],
        [6, 10, 15, 21],
    ];
    let mut constants = [0u32; 64];
    for (i, k) in constants.iter_mut().enumerate() {
        *k = (((i as f64 + 1.0).sin().abs()) * 4_294_967_296.0).floor() as u32;
    }
    let mut state: [u32; 4] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_le_bytes());
    for chunk in message.chunks_exact(64) {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(chunk.chunks_exact(4)) {
            *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let next = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(constants[i])
                    .wrapping_add(words[g])
                    .rotate_left(SHIFTS[i / 16][i % 4]),
            );
            a = next;
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0u8; 16];
    for (bytes, word) in out.chunks_exact_mut(4).zip(state) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_rc4_match_their_published_vectors() {
        let hex = |d: &[u8]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        let long =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(hex(&md5(long)), "57edf4a22be3c955ac49da2e2107b67a");
        assert_eq!(hex(&rc4(b"Key", b"Plaintext")), "bbf316e8d940af0ad3");
    }
}
