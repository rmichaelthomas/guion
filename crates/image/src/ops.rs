//! Changing a picture: its layout, its size, which way up it is.

use crate::{Error, Image, Layout, Limits};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// The pixel nearest; blocky, and exact for enlarging by whole numbers.
    Nearest,
    /// Linear over the neighbours, widened when shrinking so that every pixel counts.
    Bilinear,
    /// The mean of the pixels a new pixel covers; a good way to shrink.
    Area,
    /// Lanczos with three lobes; the sharpest.
    Lanczos3,
}

impl Filter {
    pub fn from_name(name: &str) -> Option<Filter> {
        Some(match name {
            "nearest" => Filter::Nearest,
            "bilinear" => Filter::Bilinear,
            "area" => Filter::Area,
            "lanczos3" => Filter::Lanczos3,
            _ => return None,
        })
    }
}

/// The samples of a pixel widened to 16 bits.
fn read(data: &[u8], at: usize, layout: Layout) -> [u32; 4] {
    let mut out = [0u32; 4];
    for (c, slot) in out.iter_mut().enumerate().take(layout.channels()) {
        *slot = if layout.depth() == 1 {
            u32::from(data[at + c]) * 257
        } else {
            u32::from(data[at + c * 2]) << 8 | u32::from(data[at + c * 2 + 1])
        };
    }
    out
}

fn narrow(value: u32) -> u8 {
    ((value * 255 + 32_895) >> 16) as u8
}

/// The weights of Rec. 601, as JPEG and most viewers use.
fn luminance(r: u32, g: u32, b: u32) -> u32 {
    (r * 19_595 + g * 38_470 + b * 7_471 + 0x8000) >> 16
}

/// Grey from colour by luminance, colour from grey by repeating it, alpha added opaque or
/// dropped, and samples widened or rounded.
pub fn convert(image: &Image, layout: Layout, limits: &Limits) -> Result<Image, Error> {
    if image.layout == layout {
        return Ok(image.clone());
    }
    let mut out = Image::blank(image.width, image.height, layout, limits)?;
    let (from, to) = (image.layout.bytes_per_pixel(), layout.bytes_per_pixel());
    for (i, pixel) in out.data.chunks_exact_mut(to).enumerate() {
        let samples = read(&image.data, i * from, image.layout);
        let [r, g, b, a] = match image.layout {
            Layout::Gray8 | Layout::Gray16 => [samples[0], samples[0], samples[0], 65_535],
            Layout::GrayA8 | Layout::GrayA16 => [samples[0], samples[0], samples[0], samples[1]],
            Layout::Rgb8 | Layout::Rgb16 => [samples[0], samples[1], samples[2], 65_535],
            Layout::Rgba8 | Layout::Rgba16 => samples,
            Layout::Cmyk8 => {
                let k = 65_535 - samples[3];
                let ink = |v: u32| ((65_535 - v) as u64 * u64::from(k) / 65_535) as u32;
                [ink(samples[0]), ink(samples[1]), ink(samples[2]), 65_535]
            }
        };
        let values: [u32; 4] = match layout {
            Layout::Gray8 | Layout::Gray16 => [luminance(r, g, b), 0, 0, 0],
            Layout::GrayA8 | Layout::GrayA16 => [luminance(r, g, b), a, 0, 0],
            Layout::Rgb8 | Layout::Rgb16 => [r, g, b, 0],
            Layout::Rgba8 | Layout::Rgba16 => [r, g, b, a],
            Layout::Cmyk8 => {
                let k = 65_535 - r.max(g).max(b);
                let ink = |v: u32| {
                    if k == 65_535 {
                        0
                    } else {
                        ((65_535 - v - k) as u64 * 65_535 / u64::from(65_535 - k)) as u32
                    }
                };
                [ink(r), ink(g), ink(b), k]
            }
        };
        for (c, value) in values.iter().enumerate().take(layout.channels()) {
            if layout.depth() == 1 {
                pixel[c] = narrow(*value);
            } else {
                pixel[c * 2..c * 2 + 2].copy_from_slice(&(*value as u16).to_be_bytes());
            }
        }
    }
    Ok(out)
}

pub fn crop(
    image: &Image,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    limits: &Limits,
) -> Result<Image, Error> {
    let inside = x.checked_add(width).is_some_and(|r| r <= image.width)
        && y.checked_add(height).is_some_and(|b| b <= image.height);
    if width == 0 || height == 0 || !inside {
        return Err(Error::argument("the crop is not inside the image"));
    }
    let mut out = Image::blank(width, height, image.layout, limits)?;
    let pixel = image.layout.bytes_per_pixel();
    for (row, line) in out.data.chunks_exact_mut(width * pixel).enumerate() {
        let start = ((y + row) * image.width + x) * pixel;
        line.copy_from_slice(&image.data[start..start + width * pixel]);
    }
    Ok(out)
}

/// Makes the image whose pixel (x, y) is the source's pixel `from(x, y)`.
fn moved(
    image: &Image,
    width: usize,
    height: usize,
    limits: &Limits,
    from: impl Fn(usize, usize) -> (usize, usize),
) -> Result<Image, Error> {
    let mut out = Image::blank(width, height, image.layout, limits)?;
    let pixel = image.layout.bytes_per_pixel();
    for y in 0..height {
        for x in 0..width {
            let (sx, sy) = from(x, y);
            let source = (sy * image.width + sx) * pixel;
            let target = (y * width + x) * pixel;
            out.data[target..target + pixel].copy_from_slice(&image.data[source..source + pixel]);
        }
    }
    Ok(out)
}

pub fn rotate(image: &Image, degrees: u32, limits: &Limits) -> Result<Image, Error> {
    let (w, h) = (image.width, image.height);
    match degrees % 360 {
        0 => Ok(image.clone()),
        90 => moved(image, h, w, limits, |x, y| (y, h - 1 - x)),
        180 => moved(image, w, h, limits, |x, y| (w - 1 - x, h - 1 - y)),
        270 => moved(image, h, w, limits, |x, y| (w - 1 - y, x)),
        _ => Err(Error::argument("rotation is by 0, 90, 180 or 270 degrees")),
    }
}

pub fn flip(image: &Image, horizontal: bool, limits: &Limits) -> Result<Image, Error> {
    let (w, h) = (image.width, image.height);
    if horizontal {
        moved(image, w, h, limits, |x, y| (w - 1 - x, y))
    } else {
        moved(image, w, h, limits, |x, y| (x, h - 1 - y))
    }
}

/// Undoes an Exif orientation (1 to 8).
pub fn orient(image: Image, orientation: u16, limits: &Limits) -> Result<Image, Error> {
    let (w, h) = (image.width, image.height);
    match orientation {
        2 => flip(&image, true, limits),
        3 => rotate(&image, 180, limits),
        4 => flip(&image, false, limits),
        5 => moved(&image, h, w, limits, |x, y| (y, x)),
        6 => rotate(&image, 90, limits),
        7 => moved(&image, h, w, limits, |x, y| (w - 1 - y, h - 1 - x)),
        8 => rotate(&image, 270, limits),
        _ => Ok(image),
    }
}

/// For each new position along a side, the first old position that counts and the weights.
fn weights(from: usize, to: usize, filter: Filter) -> Vec<(usize, Vec<f32>)> {
    let scale = from as f64 / to as f64;
    let widen = scale.max(1.0);
    let support = widen
        * match filter {
            Filter::Nearest => 0.5,
            Filter::Area => 0.5,
            Filter::Bilinear => 1.0,
            Filter::Lanczos3 => 3.0,
        };
    let kernel = |x: f64| -> f64 {
        let x = x.abs();
        match filter {
            Filter::Nearest | Filter::Area => 0.0,
            Filter::Bilinear => (1.0 - x).max(0.0),
            Filter::Lanczos3 => {
                if x < 1e-9 {
                    1.0
                } else if x < 3.0 {
                    let a = std::f64::consts::PI * x;
                    3.0 * a.sin() * (a / 3.0).sin() / (a * a)
                } else {
                    0.0
                }
            }
        }
    };
    (0..to)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            if filter == Filter::Nearest {
                return ((center as usize).min(from - 1), vec![1.0]);
            }
            if filter == Filter::Area {
                let (low, high) = (i as f64 * scale, (i as f64 + 1.0) * scale);
                let first = (low as usize).min(from - 1);
                let last = (high.ceil() as usize).clamp(first + 1, from);
                let mut found: Vec<f32> = (first..last)
                    .map(|p| (high.min(p as f64 + 1.0) - low.max(p as f64)).max(0.0) as f32)
                    .collect();
                let sum: f32 = found.iter().sum();
                found.iter_mut().for_each(|w| *w /= sum);
                return (first, found);
            }
            let first = ((center - support).floor().max(0.0) as usize).min(from - 1);
            let last = ((center + support).ceil() as usize).clamp(first + 1, from);
            let mut found: Vec<f32> = (first..last)
                .map(|p| kernel((p as f64 + 0.5 - center) / widen) as f32)
                .collect();
            let sum: f32 = found.iter().sum();
            found.iter_mut().for_each(|w| *w /= sum);
            (first, found)
        })
        .collect()
}

/// Colour is weighed by alpha, so what cannot be seen does not tint its neighbours.
pub fn resize(
    image: &Image,
    width: usize,
    height: usize,
    filter: Filter,
    limits: &Limits,
) -> Result<Image, Error> {
    let mut out = Image::blank(width, height, image.layout, limits)?;
    let layout = image.layout;
    let channels = layout.channels();
    let pixel = layout.bytes_per_pixel();
    let alpha = layout.has_alpha().then(|| channels - 1);
    // The middle picture: new width, old height, in floating point.
    let middle = width
        .checked_mul(image.height)
        .and_then(|n| n.checked_mul(channels))
        .filter(|n| n.saturating_mul(4) <= limits.max_bytes)
        .ok_or_else(Error::limit)?;
    let mut held = vec![0f32; middle];
    let across = weights(image.width, width, filter);
    let mut row = vec![0f32; image.width * channels];
    for y in 0..image.height {
        for x in 0..image.width {
            let samples = read(&image.data, (y * image.width + x) * pixel, layout);
            let at = x * channels;
            for c in 0..channels {
                row[at + c] = samples[c] as f32;
            }
            if let Some(a) = alpha {
                let weight = row[at + a] / 65_535.0;
                row[at..at + a].iter_mut().for_each(|v| *v *= weight);
            }
        }
        for (x, (first, found)) in across.iter().enumerate() {
            for c in 0..channels {
                held[(y * width + x) * channels + c] = found
                    .iter()
                    .enumerate()
                    .map(|(i, w)| w * row[(first + i) * channels + c])
                    .sum();
            }
        }
    }
    let down = weights(image.height, height, filter);
    for (y, (first, found)) in down.iter().enumerate() {
        for x in 0..width {
            let mut values = [0f32; 4];
            for (i, w) in found.iter().enumerate() {
                let at = ((first + i) * width + x) * channels;
                for c in 0..channels {
                    values[c] += w * held[at + c];
                }
            }
            if let Some(a) = alpha {
                let weight = values[a] / 65_535.0;
                if weight > 0.0 {
                    values[..a].iter_mut().for_each(|v| *v /= weight);
                }
            }
            let at = (y * width + x) * pixel;
            for (c, value) in values.iter().enumerate().take(channels) {
                let value = value.clamp(0.0, 65_535.0).round() as u32;
                if layout.depth() == 1 {
                    out.data[at + c] = narrow(value);
                } else {
                    out.data[at + c * 2..at + c * 2 + 2]
                        .copy_from_slice(&(value as u16).to_be_bytes());
                }
            }
        }
    }
    Ok(out)
}
