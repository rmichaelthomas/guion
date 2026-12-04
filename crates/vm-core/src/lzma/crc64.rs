//! CRC-64 (ECMA-182, reflected) as the `.xz` format uses it, and the `.xz` CRC-32 over the
//! shared table of the deflate module.

const POLY: u64 = 0xc96c_5795_d787_0f42;

const fn tables() -> [[u64; 256]; 8] {
    let mut t = [[0u64; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u64;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ POLY } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 8 {
        let mut i = 0;
        while i < 256 {
            let p = t[n - 1][i];
            t[n][i] = (p >> 8) ^ t[0][(p & 0xff) as usize];
            i += 1;
        }
        n += 1;
    }
    t
}

static TABLES: [[u64; 256]; 8] = tables();

/// Updates a running (not yet inverted) CRC-64 with `data`.
pub fn update(mut crc: u64, data: &[u8]) -> u64 {
    let t = &TABLES;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let x = crc ^ u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        crc = t[7][(x & 255) as usize]
            ^ t[6][((x >> 8) & 255) as usize]
            ^ t[5][((x >> 16) & 255) as usize]
            ^ t[4][((x >> 24) & 255) as usize]
            ^ t[3][((x >> 32) & 255) as usize]
            ^ t[2][((x >> 40) & 255) as usize]
            ^ t[1][((x >> 48) & 255) as usize]
            ^ t[0][(x >> 56) as usize];
    }
    for &b in chunks.remainder() {
        crc = (crc >> 8) ^ t[0][((crc as u8) ^ b) as usize];
    }
    crc
}

/// The CRC-64 of `data`.
#[cfg(test)]
pub fn crc64(data: &[u8]) -> u64 {
    !update(!0, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_value() {
        // CRC-64/XZ check value.
        assert_eq!(crc64(b"123456789"), 0x995d_c9bb_df19_39fa);
    }
}
