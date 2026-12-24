//! What a picture's header says, without decoding it.

use crate::{exif, Error, Limits};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// "png", "jpeg", "gif", "bmp", "tiff", "webp", "heic" or "avif".
    pub format: &'static str,
    /// As stored, before any orientation.
    pub width: usize,
    pub height: usize,
    /// Bits of a sample.
    pub bit_depth: u32,
    /// Samples of a pixel; 0 when the header does not say. A palette counts as its colours.
    pub channels: u32,
    pub animated: bool,
    /// Exif orientation, 1 to 8.
    pub orientation: u16,
    /// A JPEG with Adobe's APP14 marker, whose CMYK samples are written inverted.
    pub adobe: bool,
}

fn be16(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 2)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
}

fn be32(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

fn le16(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
}

fn le24(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 3)
        .map(|b| usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16)
}

fn le32(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// The boxes of an ISO base media file: (type, body).
fn boxes(data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 8 <= data.len() && out.len() < 1000 {
        let mut size = be32(data, at).unwrap_or(0);
        let mut header = 8;
        if size == 1 {
            let high = be32(data, at + 8).unwrap_or(0);
            size = if high == 0 {
                be32(data, at + 12).unwrap_or(0)
            } else {
                usize::MAX
            };
            header = 16;
        } else if size == 0 {
            size = data.len() - at;
        }
        if size < header {
            break;
        }
        let end = at.saturating_add(size).min(data.len());
        let Some(body) = data.get(at + header..end) else {
            break;
        };
        out.push((&data[at + 4..at + 8], body));
        at = end;
    }
    out
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).into_iter().find(|b| b.0 == kind).map(|b| b.1)
}

/// HEIC and AVIF: the largest picture the property boxes describe, which is the primary one in
/// files whose other pictures are thumbnails and tiles.
fn isobmff(data: &[u8]) -> Option<Info> {
    let brands = child(data, b"ftyp")?;
    let mut found = brands.chunks_exact(4).enumerate().filter(|(i, _)| *i != 1);
    let format = found.find_map(|(_, brand)| match brand {
        b"avif" | b"avis" => Some("avif"),
        b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" => Some("heic"),
        _ => None,
    });
    let format = match format {
        Some(format) => format,
        // `mif1` alone is HEIF, which in practice is HEIC.
        None if brands.starts_with(b"mif1") => "heic",
        None => return None,
    };
    let meta = child(data, b"meta")?.get(4..)?;
    let properties = child(child(meta, b"iprp")?, b"ipco")?;
    let mut best: Option<(usize, usize)> = None;
    let mut turned = false;
    let mut depth = 8;
    for (kind, body) in boxes(properties) {
        match kind {
            b"ispe" => {
                let (w, h) = (be32(body, 4)?, be32(body, 8)?);
                if best.is_none_or(|(bw, bh)| w.saturating_mul(h) > bw.saturating_mul(bh)) {
                    best = Some((w, h));
                }
            }
            b"irot" => turned = body.first().is_some_and(|b| b & 1 != 0),
            b"pixi" => depth = u32::from(*body.get(5).unwrap_or(&8)),
            _ => {}
        }
    }
    let (mut width, mut height) = best?;
    if turned {
        std::mem::swap(&mut width, &mut height);
    }
    Some(Info {
        format,
        width,
        height,
        bit_depth: depth,
        channels: 0,
        animated: false,
        orientation: 1,
        adobe: false,
    })
}

fn webp(data: &[u8]) -> Option<Info> {
    let info = |width, height, channels, animated| {
        Some(Info {
            format: "webp",
            width,
            height,
            bit_depth: 8,
            channels,
            animated,
            orientation: 1,
            adobe: false,
        })
    };
    match data.get(12..16)? {
        b"VP8 " => {
            if data.get(23..26)? != [0x9D, 0x01, 0x2A] {
                return None;
            }
            info(le16(data, 26)? & 0x3FFF, le16(data, 28)? & 0x3FFF, 3, false)
        }
        b"VP8L" => {
            let bits = le32(data, 21)?;
            let alpha = bits >> 28 & 1;
            info(
                (bits & 0x3FFF) + 1,
                (bits >> 14 & 0x3FFF) + 1,
                3 + alpha as u32,
                false,
            )
        }
        b"VP8X" => {
            let flags = *data.get(20)?;
            info(
                le24(data, 24)? + 1,
                le24(data, 27)? + 1,
                3 + u32::from(flags >> 4 & 1),
                flags & 2 != 0,
            )
        }
        _ => None,
    }
}

fn png(data: &[u8]) -> Option<Info> {
    if data.get(12..16)? != b"IHDR" {
        return None;
    }
    let colour = *data.get(25)?;
    let mut animated = false;
    let mut at = 8;
    while let (Some(length), Some(kind)) = (be32(data, at), data.get(at + 4..at + 8)) {
        if kind == b"acTL" {
            animated = true;
        }
        if kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        at = at.saturating_add(12).saturating_add(length);
    }
    Some(Info {
        format: "png",
        width: be32(data, 16)?,
        height: be32(data, 20)?,
        bit_depth: u32::from(*data.get(24)?),
        channels: match colour {
            0 => 1,
            4 => 2,
            6 => 4,
            _ => 3,
        },
        animated,
        orientation: 1,
        adobe: false,
    })
}

fn jpeg(data: &[u8]) -> Option<Info> {
    let mut at = 2;
    let mut adobe = false;
    loop {
        while *data.get(at)? != 0xFF {
            at += 1;
        }
        while *data.get(at)? == 0xFF {
            at += 1;
        }
        let marker = data[at];
        at += 1;
        match marker {
            0x00 | 0x01 | 0xD0..=0xD8 => continue,
            0xD9 | 0xDA => return None,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Some(Info {
                    format: "jpeg",
                    height: be16(data, at + 3)?,
                    width: be16(data, at + 5)?,
                    bit_depth: u32::from(*data.get(at + 2)?),
                    channels: u32::from(*data.get(at + 7)?),
                    animated: false,
                    orientation: 1,
                    adobe,
                });
            }
            _ => {
                adobe |= marker == 0xEE;
                at = at.saturating_add(be16(data, at)?.max(2));
            }
        }
    }
}

fn bmp(data: &[u8]) -> Option<Info> {
    let header = le32(data, 14)?;
    let (width, height, bits) = if header == 12 {
        (le16(data, 18)?, le16(data, 20)?, le16(data, 24)?)
    } else {
        let height = le32(data, 22)? as u32 as i32;
        (
            le32(data, 18)?,
            height.unsigned_abs() as usize,
            le16(data, 28)?,
        )
    };
    Some(Info {
        format: "bmp",
        width,
        height,
        bit_depth: if bits >= 24 { 8 } else { bits as u32 },
        channels: if bits == 32 { 4 } else { 3 },
        animated: false,
        orientation: 1,
        adobe: false,
    })
}

/// Reads the header only.
pub fn probe(data: &[u8], _limits: &Limits) -> Result<Info, Error> {
    let found = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(data)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        jpeg(data)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        le16(data, 6)
            .zip(le16(data, 8))
            .map(|(width, height)| Info {
                format: "gif",
                width,
                height,
                bit_depth: 8,
                channels: 3,
                // Told by looking for a second picture.
                animated: crate::gif::has_frames(data, 2),
                orientation: 1,
                adobe: false,
            })
    } else if data.starts_with(b"BM") {
        bmp(data)
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        crate::tiff::probe(data)
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        webp(data)
    } else if data.get(4..8) == Some(b"ftyp") {
        isobmff(data)
    } else {
        None
    };
    let mut info = found.ok_or_else(|| {
        Error::unsupported("the bytes are not an image of a kind that is recognised")
    })?;
    info.orientation = exif::orientation(data);
    Ok(info)
}

/// The TIFF-shaped Exif block of a file, wherever its format keeps it.
pub(crate) fn exif_block(data: &[u8]) -> Option<&[u8]> {
    if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        return Some(data);
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2;
        while data.get(at) == Some(&0xFF) {
            let marker = *data.get(at + 1)?;
            if marker == 0xFF {
                at += 1;
                continue;
            }
            if marker == 0xDA || marker == 0xD9 {
                break;
            }
            let length = be16(data, at + 2)?;
            let body = data.get(at + 4..at + 2 + length)?;
            if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
                return body.get(6..);
            }
            at += 2 + length;
        }
        return None;
    }
    if data.starts_with(b"\x89PNG") {
        let mut at = 8;
        while let (Some(length), Some(kind)) = (be32(data, at), data.get(at + 4..at + 8)) {
            if kind == b"eXIf" {
                return data.get(at + 8..(at + 8).checked_add(length)?);
            }
            if kind == b"IEND" {
                break;
            }
            at = at.checked_add(12)?.checked_add(length)?;
        }
        return None;
    }
    if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        let mut at = 12;
        while let (Some(kind), Some(length)) = (data.get(at..at + 4), le32(data, at + 4)) {
            if kind == b"EXIF" {
                let body = data.get(at + 8..(at + 8).checked_add(length)?)?;
                return Some(body.strip_prefix(b"Exif\0\0").unwrap_or(body));
            }
            at = at.checked_add(8 + (length & 1))?.checked_add(length)?;
        }
    }
    None
}
