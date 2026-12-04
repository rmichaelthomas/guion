//! The CRC-32 bzip2 uses: polynomial 0x04c11db7, most significant bit first, started from all
//! ones and inverted at the end. Eight bytes at a time.

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04c1_1db7
            } else {
                c << 1
            };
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
            t[n][i] = (p << 8) ^ t[0][(p >> 24) as usize];
            i += 1;
        }
        n += 1;
    }
    t
}

static TABLES: [[u32; 256]; 8] = tables();

/// Updates a running (not yet inverted) CRC with `data`.
pub fn update(mut crc: u32, data: &[u8]) -> u32 {
    let t = &TABLES;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let x = crc ^ u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        let y = u32::from_be_bytes([c[4], c[5], c[6], c[7]]);
        crc = t[7][(x >> 24) as usize]
            ^ t[6][((x >> 16) & 255) as usize]
            ^ t[5][((x >> 8) & 255) as usize]
            ^ t[4][(x & 255) as usize]
            ^ t[3][(y >> 24) as usize]
            ^ t[2][((y >> 16) & 255) as usize]
            ^ t[1][((y >> 8) & 255) as usize]
            ^ t[0][(y & 255) as usize];
    }
    for &b in chunks.remainder() {
        crc = (crc << 8) ^ t[0][((crc >> 24) as u8 ^ b) as usize];
    }
    crc
}

/// Updates a running CRC with `count` copies of `byte`.
pub fn update_run(mut crc: u32, byte: u8, count: usize) -> u32 {
    for _ in 0..count {
        crc = (crc << 8) ^ TABLES[0][((crc >> 24) as u8 ^ byte) as usize];
    }
    crc
}

/// The CRC-32 of `data`, as a bzip2 block records it.
pub fn crc32(data: &[u8]) -> u32 {
    !update(0xffff_ffff, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_value() {
        // CRC-32/BZIP2 check value.
        assert_eq!(crc32(b"123456789"), 0xfc89_1918);
        let long: Vec<u8> = (0..1000u32).map(|n| (n * 7) as u8).collect();
        let mut slow = 0xffff_ffffu32;
        for &b in &long {
            slow = (slow << 8) ^ TABLES[0][((slow >> 24) as u8 ^ b) as usize];
        }
        assert_eq!(crc32(&long), !slow);
    }
}
