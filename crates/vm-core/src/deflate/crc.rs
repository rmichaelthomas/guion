//! CRC-32 (the IEEE 802.3 polynomial gzip, zip and PNG use) with slicing-by-8 tables, and
//! Adler-32 (zlib's checksum). Both are written here and need nothing from outside.

const POLY: u32 = 0xEDB8_8320;

const fn build_tables() -> [[u32; 256]; 8] {
    let mut tables = [[0u32; 256]; 8];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { POLY ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        tables[0][n] = c;
        n += 1;
    }
    let mut t = 1;
    while t < 8 {
        let mut n = 0;
        while n < 256 {
            let previous = tables[t - 1][n];
            tables[t][n] = (previous >> 8) ^ tables[0][(previous & 0xff) as usize];
            n += 1;
        }
        t += 1;
    }
    tables
}

static TABLES: [[u32; 256]; 8] = build_tables();

/// `a * b` modulo the CRC polynomial, both in the reflected form the register uses
/// (the coefficient of x^0 is the top bit).
const fn multmodp(a: u32, mut b: u32) -> u32 {
    if a == 0 {
        return 0;
    }
    let mut m = 1u32 << 31;
    let mut p = 0u32;
    loop {
        if a & m != 0 {
            p ^= b;
            if a & (m - 1) == 0 {
                break;
            }
        }
        m >>= 1;
        b = if b & 1 != 0 { (b >> 1) ^ POLY } else { b >> 1 };
    }
    p
}

/// x^(8 * bytes) modulo the polynomial: what a register is multiplied by when `bytes` zero
/// bytes follow it.
const fn x8n(bytes: u64) -> u32 {
    let mut result = 1u32 << 31;
    let mut square = 1u32 << 30;
    let mut n = bytes * 8;
    while n != 0 {
        if n & 1 != 0 {
            result = multmodp(square, result);
        }
        square = multmodp(square, square);
        n >>= 1;
    }
    result
}

/// The bytes each of the four interleaved streams covers.
const STREAM: usize = 1024;

const fn build_shift() -> [[u32; 256]; 4] {
    let factor = x8n(STREAM as u64);
    let mut table = [[0u32; 256]; 4];
    let mut j = 0;
    while j < 4 {
        let mut b = 0;
        while b < 256 {
            table[j][b] = multmodp(factor, (b as u32) << (8 * j));
            b += 1;
        }
        j += 1;
    }
    table
}

/// Multiplication by x^(8 * STREAM): shifts a register past `STREAM` bytes.
static SHIFT: [[u32; 256]; 4] = build_shift();

#[inline(always)]
fn shift_stream(v: u32) -> u32 {
    SHIFT[0][(v & 0xff) as usize]
        ^ SHIFT[1][((v >> 8) & 0xff) as usize]
        ^ SHIFT[2][((v >> 16) & 0xff) as usize]
        ^ SHIFT[3][(v >> 24) as usize]
}

/// One slicing-by-8 step: the register after eight bytes `word` (little endian).
#[inline(always)]
fn step8(reg: u32, word: u64) -> u32 {
    let lo = (word as u32) ^ reg;
    let hi = (word >> 32) as u32;
    TABLES[7][(lo & 0xff) as usize]
        ^ TABLES[6][((lo >> 8) & 0xff) as usize]
        ^ TABLES[5][((lo >> 16) & 0xff) as usize]
        ^ TABLES[4][(lo >> 24) as usize]
        ^ TABLES[3][(hi & 0xff) as usize]
        ^ TABLES[2][((hi >> 8) & 0xff) as usize]
        ^ TABLES[1][((hi >> 16) & 0xff) as usize]
        ^ TABLES[0][(hi >> 24) as usize]
}

/// The register after `data`, from the register `reg` (no inversion applied).
fn run(mut reg: u32, data: &[u8]) -> u32 {
    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        reg = step8(reg, u64::from_le_bytes(chunk.try_into().unwrap()));
    }
    for &byte in chunks.remainder() {
        reg = TABLES[0][((reg ^ u32::from(byte)) & 0xff) as usize] ^ (reg >> 8);
    }
    reg
}

/// Continues a CRC-32 from `crc` (the value of an earlier call, 0 to start) over `data`.
///
/// Long input is read as four interleaved streams, so the table lookups of one stream
/// overlap those of the others, and the four registers are joined by the linearity of the CRC.
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut reg = !crc;
    let mut rest = data;
    while rest.len() >= 4 * STREAM {
        let (block, tail) = rest.split_at(4 * STREAM);
        rest = tail;
        let (a, block) = block.split_at(STREAM);
        let (b, block) = block.split_at(STREAM);
        let (c, d) = block.split_at(STREAM);
        let (mut ra, mut rb, mut rc, mut rd) = (reg, 0u32, 0u32, 0u32);
        let streams = a
            .chunks_exact(8)
            .zip(b.chunks_exact(8))
            .zip(c.chunks_exact(8))
            .zip(d.chunks_exact(8));
        for (((wa, wb), wc), wd) in streams {
            ra = step8(ra, u64::from_le_bytes(wa.try_into().unwrap()));
            rb = step8(rb, u64::from_le_bytes(wb.try_into().unwrap()));
            rc = step8(rc, u64::from_le_bytes(wc.try_into().unwrap()));
            rd = step8(rd, u64::from_le_bytes(wd.try_into().unwrap()));
        }
        reg = shift_stream(shift_stream(shift_stream(ra) ^ rb) ^ rc) ^ rd;
    }
    !run(reg, rest)
}

/// The CRC-32 of `data`.
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

const MOD_ADLER: u32 = 65521;
/// The most bytes summed before the sums are reduced: zlib's NMAX.
const NMAX: usize = 5552;

/// Continues an Adler-32 from `adler` (1 to start) over `data`.
///
/// Each block is read as four interleaved quarters whose sums are independent chains, then
/// joined: a quarter that starts `o` bytes into a block of `N` has each of its bytes weighted by
/// `N - o` more in b than its own sums say.
pub fn adler32_update(adler: u32, data: &[u8]) -> u32 {
    let mut a = u64::from(adler & 0xffff);
    let mut b = u64::from(adler >> 16);
    for block in data.chunks(NMAX) {
        let n = block.len() / 4;
        let (q0, rest) = block.split_at(n);
        let (q1, rest) = rest.split_at(n);
        let (q2, rest) = rest.split_at(n);
        let (q3, tail) = rest.split_at(n);
        let (mut a0, mut a1, mut a2, mut a3) = (0u32, 0u32, 0u32, 0u32);
        let (mut b0, mut b1, mut b2, mut b3) = (0u32, 0u32, 0u32, 0u32);
        for (((&x0, &x1), &x2), &x3) in q0.iter().zip(q1).zip(q2).zip(q3) {
            a0 += u32::from(x0);
            b0 += a0;
            a1 += u32::from(x1);
            b1 += a1;
            a2 += u32::from(x2);
            b2 += a2;
            a3 += u32::from(x3);
            b3 += a3;
        }
        let total = (4 * n) as u64;
        let n = n as u64;
        b += total * a
            + u64::from(b0)
            + u64::from(b1)
            + u64::from(b2)
            + u64::from(b3)
            + 3 * n * u64::from(a0)
            + 2 * n * u64::from(a1)
            + n * u64::from(a2);
        a += u64::from(a0) + u64::from(a1) + u64::from(a2) + u64::from(a3);
        for &byte in tail {
            a += u64::from(byte);
            b += a;
        }
        a %= u64::from(MOD_ADLER);
        b %= u64::from(MOD_ADLER);
    }
    ((b as u32) << 16) | a as u32
}

/// The Adler-32 of `data`.
pub fn adler32(data: &[u8]) -> u32 {
    adler32_update(1, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b""), 1);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn long_input_matches_the_plain_loop() {
        let data: Vec<u8> = (0..100_000u32)
            .map(|n| (n.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        for len in [0usize, 4095, 4096, 4097, 8192, 8193, 50_000, 100_000] {
            let mut reg = !0u32;
            for &byte in &data[..len] {
                reg = TABLES[0][((reg ^ u32::from(byte)) & 0xff) as usize] ^ (reg >> 8);
            }
            assert_eq!(crc32(&data[..len]), !reg, "len {len}");
            let (mut a, mut b) = (1u32, 0u32);
            for &byte in &data[..len] {
                a = (a + u32::from(byte)) % 65521;
                b = (b + a) % 65521;
            }
            assert_eq!(adler32(&data[..len]), (b << 16) | a, "len {len}");
        }
    }

    #[test]
    fn pieces_continue() {
        let data: Vec<u8> = (0..10_000u32).map(|n| (n * 31 % 251) as u8).collect();
        for cut in [0, 1, 7, 8, 9, 5551, 5552, 5553, 9999] {
            assert_eq!(
                crc32_update(crc32(&data[..cut]), &data[cut..]),
                crc32(&data)
            );
            assert_eq!(
                adler32_update(adler32(&data[..cut]), &data[cut..]),
                adler32(&data)
            );
        }
    }
}
