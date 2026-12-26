//! Thousands of damaged files through every decoder: each gives a picture or an error.

use std::path::Path;

use guion_image::{
    decode, encode_bmp, encode_gif, encode_jpeg, encode_tiff, exif_tags, frames, metadata, probe,
    Frame, Limits,
};

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

fn damaged(seed: &[u8], random: &mut Random) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..1 + random.below(6) {
        if data.is_empty() {
            break;
        }
        // Half the damage goes to the headers, where the sizes and offsets are.
        let at = if random.below(2) == 0 {
            random.below(data.len().min(96))
        } else {
            random.below(data.len())
        };
        match random.below(6) {
            0 => data[at] ^= 1 << random.below(8),
            1 => data[at] = [0, 1, 0x7F, 0x80, 0xFF][random.below(5)],
            2 => data.truncate(at),
            3 => {
                let n = random.below(32) + 1;
                let piece: Vec<u8> = data.iter().skip(at).take(n).copied().collect();
                data.splice(at..at, piece);
            }
            4 => {
                let value = [0u32, 0xFFFF_FFFF, 0x7FFF_FFFF, 65_536, 1 << 28][random.below(5)];
                for (i, byte) in value.to_be_bytes().iter().enumerate() {
                    if let Some(slot) = data.get_mut(at + i) {
                        *slot = *byte;
                    }
                }
            }
            _ => data[at] = random.below(256) as u8,
        }
    }
    data
}

/// Puts right the checksum of every PNG chunk, so that damage reaches what is inside.
fn with_checksums(mut data: Vec<u8>) -> Vec<u8> {
    let mut at = 8;
    while let Some(length) = data.get(at..at + 4) {
        let length = u32::from_be_bytes(length.try_into().unwrap()) as usize;
        let Some(end) = at.checked_add(8 + length).filter(|&e| e + 4 <= data.len()) else {
            break;
        };
        let crc = guion_deflate::crc32(&data[at + 4..end]);
        data[end..end + 4].copy_from_slice(&crc.to_be_bytes());
        at = end + 4;
    }
    data
}

fn read_all(folder: &str, out: &mut Vec<Vec<u8>>) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    out.extend(
        paths
            .iter()
            .filter(|p| p.extension().is_some_and(|x| x != "md" && x != "txt"))
            .map(|p| std::fs::read(p).unwrap()),
    );
}

#[test]
fn damaged_pictures_do_not_panic() {
    let limits = Limits {
        max_pixels: 1 << 18,
        max_bytes: 1 << 22,
        max_frames: 64,
        threads: 2,
    };
    let mut seeds = Vec::new();
    read_all("tests/samples", &mut seeds);
    read_all("tests/pngsuite", &mut seeds);
    // What the samples lack: several frames and pages, run lengths, and box files.
    let image = decode(&seeds[0], false, &limits).unwrap();
    let moving = [0, 1, 2].map(|delay_ms| Frame {
        image: image.clone(),
        delay_ms,
    });
    seeds.push(encode_gif(&moving, 0, &limits).unwrap());
    seeds.push(encode_tiff(&[image.clone(), image.clone()], true).unwrap());
    seeds.push(encode_bmp(&image, &limits).unwrap());
    seeds.push(encode_jpeg(&image, 50, true).unwrap());
    let mut run = b"BM".to_vec();
    run.resize(54, 0);
    run[10] = 62;
    run[14] = 40;
    run[18] = 4;
    run[22] = 2;
    run[28] = 8;
    run[30] = 1;
    run[46] = 2;
    run.extend_from_slice(&[
        0, 0, 0, 0, 255, 255, 255, 0, 4, 1, 0, 0, 0, 4, 0, 1, 0, 1, 0, 1,
    ]);
    seeds.push(run);
    seeds.push(
        b"\0\0\0\x14ftypheic\0\0\0\0mif1\0\0\0\x34meta\0\0\0\0\0\0\0\x28iprp\
          \0\0\0\x20ipco\0\0\0\x14ispe\0\0\0\0\0\0\0\x40\0\0\0\x30\0\0\0\x04irot"
            .to_vec(),
    );
    seeds.push(b"RIFF\x1a\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\x3f\0\0\x2f\0\0".to_vec());
    for seed in &seeds[seeds.len() - 3..] {
        assert!(probe(seed, &limits).is_ok());
    }

    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut cases = 0;
    let mut decoded = 0;
    let each = 20_000 / seeds.len() + 1;
    for (n, seed) in seeds.iter().enumerate() {
        // The samples and the made files carry the formats other than PNG: give them more.
        let each = if n < 18 || n >= seeds.len() - 7 {
            each * 8
        } else {
            each
        };
        for _ in 0..each {
            let mut data = damaged(seed, &mut random);
            if data.starts_with(b"\x89PNG") && random.below(4) != 0 {
                data = with_checksums(data);
            }
            let _ = probe(&data, &limits);
            decoded += usize::from(decode(&data, true, &limits).is_ok());
            let _ = frames(&data, &limits);
            let _ = metadata(&data, &limits);
            let _ = exif_tags(&data);
            cases += 1;
        }
    }
    println!("{cases} damaged pictures, {decoded} still decoded");
    assert!(cases > 30_000, "{cases}");
}
