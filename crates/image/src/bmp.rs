//! Windows bitmaps.

use crate::{Error, Image, Layout, Limits, Metadata};

fn le16(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 2)
        .map_or(0, |b| u32::from(u16::from_le_bytes([b[0], b[1]])))
}

fn le32(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn short() -> Error {
    Error::format("the BMP is cut short")
}

/// The sample under `mask`, stretched to 8 bits.
fn masked(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let top = u64::from(mask >> mask.trailing_zeros());
    let v = u64::from((value & mask) >> mask.trailing_zeros());
    ((v * 255 + top / 2) / top) as u8
}

/// Run-length coded indices, bottom row first; what the codes skip stays 0.
fn run_lengths(data: &[u8], width: usize, height: usize, four: bool) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    let (mut x, mut y, mut at) = (0usize, 0usize, 0usize);
    let put = |out: &mut Vec<u8>, x: usize, y: usize, v: u8| {
        if x < width && y < height {
            out[y * width + x] = v;
        }
    };
    while at + 1 < data.len() && y < height {
        let (count, value) = (usize::from(data[at]), data[at + 1]);
        at += 2;
        if count > 0 {
            for i in 0..count.min(width.saturating_sub(x)) {
                let v = if four {
                    if i % 2 == 0 {
                        value >> 4
                    } else {
                        value & 15
                    }
                } else {
                    value
                };
                put(&mut out, x + i, y, v);
            }
            x = x.saturating_add(count);
            continue;
        }
        match value {
            0 => {
                x = 0;
                y += 1;
            }
            1 => break,
            2 => {
                let Some(step) = data.get(at..at + 2) else {
                    break;
                };
                x = x.saturating_add(usize::from(step[0]));
                y += usize::from(step[1]);
                at += 2;
            }
            _ => {
                let n = usize::from(value);
                let bytes = if four { n.div_ceil(2) } else { n };
                for i in 0..n {
                    let Some(&b) = data.get(at + if four { i / 2 } else { i }) else {
                        break;
                    };
                    let v = if !four {
                        b
                    } else if i % 2 == 0 {
                        b >> 4
                    } else {
                        b & 15
                    };
                    put(&mut out, x + i, y, v);
                }
                x = x.saturating_add(n);
                at += bytes + (bytes & 1);
            }
        }
    }
    out
}

pub fn decode(data: &[u8], limits: &Limits) -> Result<Image, Error> {
    let header = le32(data, 14) as usize;
    if !matches!(header, 12 | 40 | 52 | 56 | 64 | 108 | 124) {
        return Err(Error::unsupported(
            "the BMP header is of a kind that is not read",
        ));
    }
    if data.len() < 14 + header {
        return Err(short());
    }
    let core = header == 12;
    let (width, height, bits, compression) = if core {
        (
            le16(data, 18) as i32,
            le16(data, 20) as i32,
            le16(data, 24),
            0,
        )
    } else {
        (
            le32(data, 18) as i32,
            le32(data, 22) as i32,
            le16(data, 28),
            le32(data, 30),
        )
    };
    let top_down = height < 0;
    let (width, height) = (
        usize::try_from(width).map_err(|_| Error::format("a BMP of negative width"))?,
        height.unsigned_abs() as usize,
    );
    if !matches!(bits, 1 | 2 | 4 | 8 | 16 | 24 | 32) {
        return Err(Error::unsupported("the BMP's bits per pixel are not read"));
    }
    let mut masks = match bits {
        16 => [0x7C00, 0x03E0, 0x001F, 0],
        _ => [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0],
    };
    let mut after = 14 + header;
    if matches!(compression, 3 | 6) {
        if !matches!(bits, 16 | 32) {
            return Err(Error::format("a BMP with masks and the wrong depth"));
        }
        // With a 40-byte header the masks follow it.
        for (i, mask) in masks.iter_mut().enumerate().take(3) {
            *mask = le32(data, 54 + i * 4);
        }
        if header >= 56 || compression == 6 {
            masks[3] = le32(data, 66);
        }
        if header == 40 {
            after += if compression == 6 { 16 } else { 12 };
        }
    } else if !matches!(compression, 0..=2) {
        return Err(Error::unsupported("the BMP's compression is not read"));
    }
    let palette_size = if bits <= 8 {
        let stated = if core { 0 } else { le32(data, 46) as usize };
        let all = 1usize << bits;
        if stated == 0 || stated > all {
            all
        } else {
            stated
        }
    } else {
        0
    };
    let entry = if core { 3 } else { 4 };
    let palette = &data[after.min(data.len())..(after + palette_size * entry).min(data.len())];
    let start = le32(data, 10) as usize;
    let pixels = data.get(start..).ok_or_else(short)?;
    let alpha = masks[3] != 0;
    let layout = if alpha { Layout::Rgba8 } else { Layout::Rgb8 };
    let mut image = Image::blank(width, height, layout, limits)?;
    let channels = layout.channels();
    let stride = (width * bits as usize).div_ceil(32) * 4;
    let indices = match compression {
        1 if bits == 8 => Some(run_lengths(pixels, width, height, false)),
        2 if bits == 4 => Some(run_lengths(pixels, width, height, true)),
        1 | 2 => return Err(Error::format("a run-length BMP of the wrong depth")),
        _ => {
            let needed = stride
                .checked_mul(height - 1)
                .and_then(|n| n.checked_add((width * bits as usize).div_ceil(8)))
                .ok_or_else(Error::limit)?;
            if pixels.len() < needed {
                return Err(short());
            }
            None
        }
    };
    let colour = |index: usize| -> Result<[u8; 3], Error> {
        let at = index * entry;
        let c = palette
            .get(at..at + 3)
            .ok_or_else(|| Error::format("a BMP pixel names a colour past the palette"))?;
        Ok([c[2], c[1], c[0]])
    };
    for y in 0..height {
        let row = if top_down { y } else { height - 1 - y };
        let out = &mut image.data[row * width * channels..(row + 1) * width * channels];
        let line = pixels.get(y * stride..).unwrap_or(&[]);
        for (x, pixel) in out.chunks_exact_mut(channels).enumerate() {
            match bits {
                1 | 2 | 4 | 8 => {
                    let index = match &indices {
                        Some(found) => usize::from(found[y * width + x]),
                        None => {
                            let at = x * bits as usize;
                            usize::from(line[at / 8] >> (8 - bits as usize - at % 8))
                                & ((1 << bits) - 1)
                        }
                    };
                    pixel.copy_from_slice(&colour(index)?);
                }
                24 => pixel.copy_from_slice(&[line[x * 3 + 2], line[x * 3 + 1], line[x * 3]]),
                _ => {
                    let value = if bits == 16 {
                        le16(line, x * 2)
                    } else {
                        le32(line, x * 4)
                    };
                    for c in 0..channels {
                        pixel[c] = masked(value, masks[c]);
                    }
                }
            }
        }
    }
    Ok(image)
}

pub fn metadata(data: &[u8], out: &mut Metadata) {
    if le32(data, 14) >= 40 {
        let dpi = |v: u32| (f64::from(v) * 0.0254 * 100.0).round() / 100.0;
        out.dpi_x = dpi(le32(data, 38));
        out.dpi_y = dpi(le32(data, 42));
    }
}

/// 24 bits without alpha; 32 bits with masks and alpha.
pub fn encode(image: &Image, limits: &Limits) -> Result<Vec<u8>, Error> {
    let alpha = image.layout.has_alpha();
    let layout = if alpha { Layout::Rgba8 } else { Layout::Rgb8 };
    let image = crate::ops::convert(image, layout, limits)?;
    let channels = layout.channels();
    let stride = (image.width * channels).div_ceil(4) * 4;
    let header: u32 = if alpha { 108 } else { 40 };
    let size = stride
        .checked_mul(image.height)
        .filter(|&n| n < u32::MAX as usize - 200)
        .ok_or_else(Error::limit)?;
    let start = 14 + header;
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&(start + size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(&(image.width as u32).to_le_bytes());
    out.extend_from_slice(&(image.height as u32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(channels as u16 * 8).to_le_bytes());
    out.extend_from_slice(&u32::from(if alpha { 3u8 } else { 0 }).to_le_bytes());
    out.extend_from_slice(&(size as u32).to_le_bytes());
    for value in [2835u32, 2835, 0, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    if alpha {
        for mask in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
            out.extend_from_slice(&mask.to_le_bytes());
        }
        out.extend_from_slice(b"BGRs");
        out.extend_from_slice(&[0; 48]);
    }
    for row in image.data.chunks_exact(image.width * channels).rev() {
        let before = out.len();
        for p in row.chunks_exact(channels) {
            out.extend_from_slice(&[p[2], p[1], p[0]]);
            if alpha {
                out.push(p[3]);
            }
        }
        out.resize(before + stride, 0);
    }
    Ok(out)
}
