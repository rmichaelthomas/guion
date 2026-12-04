//! Traditional PKWARE stream encryption (APPNOTE section 6.1), read only.

use std::io::{self, Read};

const fn build_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static TABLE: [u32; 256] = build_table();

fn crc_byte(crc: u32, byte: u8) -> u32 {
    TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8)
}

pub struct Keys {
    k0: u32,
    k1: u32,
    k2: u32,
}

impl Keys {
    pub fn new(password: &[u8]) -> Keys {
        let mut keys = Keys {
            k0: 305_419_896,
            k1: 591_751_049,
            k2: 878_082_192,
        };
        for byte in password {
            keys.update(*byte);
        }
        keys
    }

    fn update(&mut self, byte: u8) {
        self.k0 = crc_byte(self.k0, byte);
        self.k1 = self
            .k1
            .wrapping_add(self.k0 & 0xFF)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        self.k2 = crc_byte(self.k2, (self.k1 >> 24) as u8);
    }

    pub fn decrypt(&mut self, byte: u8) -> u8 {
        let temp = (self.k2 | 2) as u16;
        let plain = byte ^ ((u32::from(temp) * u32::from(temp ^ 1)) >> 8) as u8;
        self.update(plain);
        plain
    }
}

pub struct Decrypt<R: Read> {
    inner: R,
    keys: Keys,
}

impl<R: Read> Decrypt<R> {
    pub fn new(inner: R, keys: Keys) -> Self {
        Decrypt { inner, keys }
    }
}

impl<R: Read> Read for Decrypt<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let got = self.inner.read(buf)?;
        for byte in &mut buf[..got] {
            *byte = self.keys.decrypt(*byte);
        }
        Ok(got)
    }
}
