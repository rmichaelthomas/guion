//! WebP: the RIFF container, both codings, alpha and animation.

pub(crate) mod encode;
mod tables;
mod vp8;
mod vp8l;

use crate::{Error, Frame, Image, Layout, Limits, Metadata};

fn le24(d: &[u8], at: usize) -> usize {
    d.get(at..at + 3).map_or(0, |b| {
        usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16
    })
}

/// The chunks of a RIFF body. One that states more than is there ends the list.
fn chunks(mut data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 8 && out.len() < 100_000 {
        let length = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let Some(body) = data.get(8..8usize.saturating_add(length)) else {
            break;
        };
        out.push((&data[..4], body));
        data = data.get(8 + length + (length & 1)..).unwrap_or(&[]);
    }
    out
}

fn contents(data: &[u8]) -> Vec<(&[u8], &[u8])> {
    chunks(data.get(12..).unwrap_or(&[]))
}

/// Alpha kept apart from a lossy picture.
fn alpha_plane(
    data: &[u8],
    width: usize,
    height: usize,
    limits: &Limits,
) -> Result<Vec<u8>, Error> {
    let header = *data
        .first()
        .ok_or_else(|| Error::format("an empty WebP alpha chunk"))?;
    let size = limits.size(width, height, 1)?;
    let mut plane = match header & 3 {
        0 => data
            .get(1..1 + size)
            .ok_or_else(|| Error::format("the WebP alpha is cut short"))?
            .to_vec(),
        1 => {
            let mut bits = vp8l::Bits::new(&data[1..]);
            vp8l::image_stream(&mut bits, width, height, limits)?
                .into_iter()
                .map(|p| (p >> 8) as u8)
                .collect()
        }
        _ => return Err(Error::unsupported("this kind of WebP alpha is not read")),
    };
    let filter = header >> 2 & 3;
    if filter != 0 {
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                let guess = match (x, y) {
                    (0, 0) => 0,
                    (_, 0) => plane[i - 1],
                    (0, _) => plane[i - width],
                    _ => match filter {
                        1 => plane[i - 1],
                        2 => plane[i - width],
                        _ => (i32::from(plane[i - 1]) + i32::from(plane[i - width])
                            - i32::from(plane[i - width - 1]))
                        .clamp(0, 255) as u8,
                    },
                };
                plane[i] = plane[i].wrapping_add(guess);
            }
        }
    }
    Ok(plane)
}

/// The picture of a `VP8 ` or `VP8L` chunk and the `ALPH` chunk that may go with it.
fn picture(found: &[(&[u8], &[u8])], limits: &Limits) -> Result<Image, Error> {
    let chunk = |name: &[u8]| found.iter().find(|c| c.0 == name).map(|c| c.1);
    if let Some(data) = chunk(b"VP8L") {
        let (width, height, alpha, pixels) = vp8l::decode(data, limits)?;
        let layout = if alpha { Layout::Rgba8 } else { Layout::Rgb8 };
        let mut image = Image::blank(width, height, layout, limits)?;
        for (out, p) in image.data.chunks_exact_mut(layout.channels()).zip(pixels) {
            let [a, r, g, b] = p.to_be_bytes();
            out.copy_from_slice(&[r, g, b, a][..layout.channels()]);
        }
        return Ok(image);
    }
    let data = chunk(b"VP8 ").ok_or_else(|| Error::format("a WebP with no picture"))?;
    let decoded = vp8::decode(data, limits)?;
    let Some(alpha) = chunk(b"ALPH") else {
        return Ok(decoded);
    };
    let plane = alpha_plane(alpha, decoded.width, decoded.height, limits)?;
    let mut image = Image::blank(decoded.width, decoded.height, Layout::Rgba8, limits)?;
    for ((out, rgb), a) in image
        .data
        .chunks_exact_mut(4)
        .zip(decoded.data.chunks_exact(3))
        .zip(plane)
    {
        out[..3].copy_from_slice(rgb);
        out[3] = a;
    }
    Ok(image)
}

/// `source` over `under`, as libwebp's animation decoder blends.
fn blend(under: &mut [u8], source: &[u8]) {
    let alpha = u32::from(source[3]);
    if alpha == 255 {
        under.copy_from_slice(source);
        return;
    }
    if alpha == 0 {
        return;
    }
    let below = (u32::from(under[3]) * (256 - alpha)) >> 8;
    let total = alpha + below;
    let scale = (1u32 << 24) / total;
    for c in 0..3 {
        let sum = u32::from(source[c]) * alpha + u32::from(under[c]) * below;
        under[c] = (sum.wrapping_mul(scale) >> 24) as u8;
    }
    under[3] = total as u8;
}

/// Up to `wanted` frames, each the whole canvas as it shows; one for a still picture.
pub(crate) fn frames(data: &[u8], limits: &Limits, wanted: usize) -> Result<Vec<Frame>, Error> {
    let found = contents(data);
    let extended = found.iter().find(|c| c.0 == b"VP8X").map(|c| c.1);
    let animated = extended.is_some_and(|x| x.first().is_some_and(|f| f & 2 != 0));
    if !animated {
        return Ok(vec![Frame {
            image: picture(&found, limits)?,
            delay_ms: 0,
        }]);
    }
    let extended = extended.unwrap_or(&[]);
    let (width, height) = (le24(extended, 4) + 1, le24(extended, 7) + 1);
    let mut canvas = Image::blank(width, height, Layout::Rgba8, limits)?;
    let mut out: Vec<Frame> = Vec::new();
    let mut total = 0usize;
    for &(name, body) in &found {
        if name != b"ANMF" || out.len() >= wanted {
            continue;
        }
        if body.len() < 16 {
            return Err(Error::format("a WebP frame is cut short"));
        }
        let (left, top) = (le24(body, 0) * 2, le24(body, 3) * 2);
        let (w, h) = (le24(body, 6) + 1, le24(body, 9) + 1);
        let delay_ms = le24(body, 12) as u32;
        let flags = body[15];
        if left + w > width || top + h > height {
            return Err(Error::format("a WebP frame is outside the canvas"));
        }
        total = total.saturating_add(canvas.data.len());
        if total > limits.max_bytes {
            return Err(Error::limit());
        }
        let part = picture(&chunks(&body[16..]), limits)?;
        if part.width != w || part.height != h {
            return Err(Error::format("a WebP frame is not the size it says"));
        }
        let step = part.layout.channels();
        for y in 0..h {
            for x in 0..w {
                let mut source = [255; 4];
                source[..step].copy_from_slice(&part.data[(y * w + x) * step..][..step]);
                let at = ((top + y) * width + left + x) * 4;
                let under = &mut canvas.data[at..at + 4];
                if flags & 2 != 0 {
                    under.copy_from_slice(&source);
                } else {
                    blend(under, &source);
                }
            }
        }
        out.push(Frame {
            image: canvas.clone(),
            delay_ms,
        });
        if flags & 1 != 0 {
            for y in top..top + h {
                canvas.data[(y * width + left) * 4..(y * width + left + w) * 4].fill(0);
            }
        }
    }
    if out.is_empty() {
        return Err(Error::format("an animated WebP with no frame"));
    }
    Ok(out)
}

pub(crate) fn metadata(data: &[u8], out: &mut Metadata) {
    for (name, body) in contents(data) {
        match name {
            b"ICCP" => out.icc = body.to_vec(),
            b"XMP " => out.text.push((
                "XML:com.adobe.xmp".into(),
                String::from_utf8_lossy(body).into_owned(),
            )),
            _ => {}
        }
    }
}
