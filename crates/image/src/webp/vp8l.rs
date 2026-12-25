//! WebP's lossless coding (RFC 9649). Pixels are 0xAARRGGBB.

use super::tables::DISTANCE_MAP;
use crate::{Error, Limits};

fn damaged() -> Error {
    Error::format("the WebP lossless data is damaged")
}

/// Bits from the low end of each byte up.
pub(super) struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Bits<'a> {
        Bits {
            data,
            at: 0,
            held: 0,
            count: 0,
        }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.data.get(self.at) else {
                break;
            };
            self.held |= u64::from(byte) << self.count;
            self.count += 8;
            self.at += 1;
        }
    }

    pub(super) fn read(&mut self, n: u32) -> Result<u32, Error> {
        self.fill();
        if n > self.count {
            return Err(Error::format("the WebP lossless data is cut short"));
        }
        let value = (self.held & ((1u64 << n) - 1)) as u32;
        self.held >>= n;
        self.count -= n;
        Ok(value)
    }
}

/// A canonical prefix code: how many symbols have each length, and the symbols in code order.
struct Code {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Code, Error> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length & 15)] += 1;
        }
        counts[0] = 0;
        let used: u32 = counts.iter().map(|&c| u32::from(c)).sum();
        if used == 0 {
            return Err(damaged());
        }
        if used > 1 {
            let mut left = 1i32;
            for &count in &counts[1..] {
                left = left * 2 - i32::from(count);
                if left < 0 {
                    return Err(damaged());
                }
            }
            if left != 0 {
                return Err(damaged());
            }
        }
        let mut offsets = [0u16; 16];
        for i in 1..16 {
            offsets[i] = offsets[i - 1] + counts[i - 1];
        }
        let mut symbols = vec![0u16; used as usize];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                let slot = &mut offsets[usize::from(length & 15)];
                symbols[usize::from(*slot)] = symbol as u16;
                *slot += 1;
            }
        }
        Ok(Code { counts, symbols })
    }

    fn read(&self, bits: &mut Bits<'_>) -> Result<u16, Error> {
        // A code of one symbol takes no bits.
        if self.symbols.len() == 1 {
            return Ok(self.symbols[0]);
        }
        let (mut code, mut first, mut index) = (0u32, 0u32, 0u32);
        for length in 1..16 {
            code |= bits.read(1)?;
            let count = u32::from(self.counts[length]);
            if code < first + count {
                return Ok(self.symbols[(index + code - first) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(damaged())
    }
}

pub(super) const ORDER: [usize; 19] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

fn read_code(bits: &mut Bits<'_>, alphabet: usize) -> Result<Code, Error> {
    let mut lengths = vec![0u8; alphabet];
    if bits.read(1)? == 1 {
        let count = bits.read(1)? + 1;
        let wide = bits.read(1)?;
        let first = bits.read(1 + 7 * wide)? as usize;
        *lengths.get_mut(first).ok_or_else(damaged)? = 1;
        if count == 2 {
            let second = bits.read(8)? as usize;
            *lengths.get_mut(second).ok_or_else(damaged)? = 1;
        }
        return Code::new(&lengths);
    }
    let count = 4 + bits.read(4)? as usize;
    let mut meta = [0u8; 19];
    for &at in ORDER.iter().take(count) {
        meta[at] = bits.read(3)? as u8;
    }
    let meta = Code::new(&meta)?;
    let mut most = if bits.read(1)? == 1 {
        let width = 2 + 2 * bits.read(3)?;
        2 + bits.read(width)? as usize
    } else {
        alphabet
    };
    let mut symbol = 0;
    let mut previous = 8u8;
    while symbol < alphabet && most > 0 {
        most -= 1;
        let code = meta.read(bits)?;
        if code < 16 {
            lengths[symbol] = code as u8;
            symbol += 1;
            if code != 0 {
                previous = code as u8;
            }
            continue;
        }
        let (extra, base, value) = match code {
            16 => (2, 3, previous),
            17 => (3, 3, 0),
            _ => (7, 11, 0),
        };
        let run = base + bits.read(extra)? as usize;
        lengths
            .get_mut(symbol..symbol + run)
            .ok_or_else(damaged)?
            .fill(value);
        symbol += run;
    }
    Code::new(&lengths)
}

fn prefix_value(bits: &mut Bits<'_>, symbol: u32) -> Result<usize, Error> {
    if symbol < 4 {
        return Ok(symbol as usize + 1);
    }
    let extra = (symbol - 2) >> 1;
    let offset = (2 + (symbol & 1)) << extra;
    Ok((offset + bits.read(extra)?) as usize + 1)
}

/// The entropy-coded picture of one level: the whole image, or one of the small ones that
/// describe it.
fn entropy_image(
    bits: &mut Bits<'_>,
    width: usize,
    height: usize,
    top: bool,
) -> Result<Vec<u32>, Error> {
    let cache_bits = if bits.read(1)? == 1 {
        let n = bits.read(4)?;
        if !(1..=11).contains(&n) {
            return Err(damaged());
        }
        n
    } else {
        0
    };
    let mut block = 0;
    let mut groups_of = Vec::new();
    let mut across = 0;
    let mut group_count = 1;
    if top && bits.read(1)? == 1 {
        block = bits.read(3)? + 2;
        across = width.div_ceil(1 << block);
        let down = height.div_ceil(1 << block);
        groups_of = entropy_image(bits, across, down, false)?;
        for pixel in &mut groups_of {
            *pixel = *pixel >> 8 & 0xFFFF;
            group_count = group_count.max(*pixel as usize + 1);
        }
    }
    // Every group takes several bytes to describe.
    if group_count > bits.data.len() / 2 + 1 {
        return Err(damaged());
    }
    let cache_size = if cache_bits > 0 {
        1usize << cache_bits
    } else {
        0
    };
    let mut groups = Vec::new();
    for _ in 0..group_count {
        groups.push([
            read_code(bits, 280 + cache_size)?,
            read_code(bits, 256)?,
            read_code(bits, 256)?,
            read_code(bits, 256)?,
            read_code(bits, 40)?,
        ]);
    }
    let total = width * height;
    let mut out: Vec<u32> = Vec::with_capacity(total);
    let mut cache = vec![0u32; cache_size];
    let remember = |cache: &mut Vec<u32>, pixel: u32| {
        if cache_bits > 0 {
            cache[(0x1e35_a7bd_u32.wrapping_mul(pixel) >> (32 - cache_bits)) as usize] = pixel;
        }
    };
    while out.len() < total {
        let group = if block > 0 {
            let (x, y) = (out.len() % width, out.len() / width);
            &groups[groups_of[(y >> block) * across + (x >> block)] as usize]
        } else {
            &groups[0]
        };
        let symbol = u32::from(group[0].read(bits)?);
        if symbol < 256 {
            let red = u32::from(group[1].read(bits)?);
            let blue = u32::from(group[2].read(bits)?);
            let alpha = u32::from(group[3].read(bits)?);
            let pixel = alpha << 24 | red << 16 | symbol << 8 | blue;
            out.push(pixel);
            remember(&mut cache, pixel);
        } else if symbol < 280 {
            let length = prefix_value(bits, symbol - 256)?;
            let distance_symbol = u32::from(group[4].read(bits)?);
            let code = prefix_value(bits, distance_symbol)?;
            let distance = if code > 120 {
                code - 120
            } else {
                let (x, y) = DISTANCE_MAP[code - 1];
                (isize::from(x) + isize::from(y) * width as isize).max(1) as usize
            };
            if distance > out.len() || length > total - out.len() {
                return Err(damaged());
            }
            for _ in 0..length {
                let pixel = out[out.len() - distance];
                out.push(pixel);
                remember(&mut cache, pixel);
            }
        } else {
            let pixel = *cache.get(symbol as usize - 280).ok_or_else(damaged)?;
            out.push(pixel);
            remember(&mut cache, pixel);
        }
    }
    Ok(out)
}

enum Transform {
    Predict { block: u32, modes: Vec<u32> },
    Colour { block: u32, data: Vec<u32> },
    SubtractGreen,
    Index { bits: u32, palette: Vec<u32> },
}

fn add(a: u32, b: u32) -> u32 {
    let high = (a & 0xFF00_FF00).wrapping_add(b & 0xFF00_FF00);
    let low = (a & 0x00FF_00FF).wrapping_add(b & 0x00FF_00FF);
    high & 0xFF00_FF00 | low & 0x00FF_00FF
}

fn average(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xFEFE_FEFE) >> 1) + (a & b)
}

fn channels(p: u32) -> [i32; 4] {
    p.to_be_bytes().map(i32::from)
}

fn packed(c: [i32; 4]) -> u32 {
    u32::from_be_bytes(c.map(|v| v.clamp(0, 255) as u8))
}

pub(super) fn predicted(mode: u32, left: u32, top: u32, top_right: u32, top_left: u32) -> u32 {
    match mode {
        1 => left,
        2 => top,
        3 => top_right,
        4 => top_left,
        5 => average(average(left, top_right), top),
        6 => average(left, top_left),
        7 => average(left, top),
        8 => average(top_left, top),
        9 => average(top, top_right),
        10 => average(average(left, top_left), average(top, top_right)),
        11 => {
            let (l, t, d) = (channels(left), channels(top), channels(top_left));
            let from_left: i32 = (0..4).map(|i| (t[i] - d[i]).abs()).sum();
            let from_top: i32 = (0..4).map(|i| (l[i] - d[i]).abs()).sum();
            if from_left < from_top {
                left
            } else {
                top
            }
        }
        12 => {
            let (l, t, d) = (channels(left), channels(top), channels(top_left));
            packed(std::array::from_fn(|i| l[i] + t[i] - d[i]))
        }
        13 => {
            let (a, d) = (channels(average(left, top)), channels(top_left));
            packed(std::array::from_fn(|i| a[i] + (a[i] - d[i]) / 2))
        }
        _ => 0xFF00_0000,
    }
}

/// The colour-transform product of two signed bytes.
fn product(t: u32, c: u32) -> u32 {
    ((i32::from(t as u8 as i8) * i32::from(c as u8 as i8)) >> 5) as u32
}

fn undo(transform: &Transform, pixels: Vec<u32>, width: usize, height: usize) -> Vec<u32> {
    let mut pixels = pixels;
    match transform {
        Transform::Predict { block, modes } => {
            let across = width.div_ceil(1 << block);
            for i in 0..pixels.len() {
                let (x, y) = (i % width, i / width);
                let guess = if y == 0 {
                    if x == 0 {
                        0xFF00_0000
                    } else {
                        pixels[i - 1]
                    }
                } else if x == 0 {
                    pixels[i - width]
                } else {
                    let mode = modes[(y >> block) * across + (x >> block)] >> 8 & 15;
                    // At the right edge the pixel up and to the right is this row's first.
                    predicted(
                        mode,
                        pixels[i - 1],
                        pixels[i - width],
                        pixels[i - width + 1],
                        pixels[i - width - 1],
                    )
                };
                pixels[i] = add(pixels[i], guess);
            }
        }
        Transform::Colour { block, data } => {
            let across = width.div_ceil(1 << block);
            for (i, pixel) in pixels.iter_mut().enumerate() {
                let (x, y) = (i % width, i / width);
                let t = data[(y >> block) * across + (x >> block)];
                let green = *pixel >> 8;
                let red = (*pixel >> 16).wrapping_add(product(t, green)) & 255;
                let blue = (*pixel)
                    .wrapping_add(product(t >> 8, green))
                    .wrapping_add(product(t >> 16, red))
                    & 255;
                *pixel = *pixel & 0xFF00_FF00 | red << 16 | blue;
            }
        }
        Transform::SubtractGreen => {
            for pixel in &mut pixels {
                let green = *pixel >> 8 & 255;
                *pixel = add(*pixel, green << 16 | green);
            }
        }
        Transform::Index { bits, palette } => {
            let narrow = width.div_ceil(1 << bits);
            let each = 8 >> bits;
            let mut out = Vec::with_capacity(width * height);
            for y in 0..height {
                for x in 0..width {
                    let packed = pixels[y * narrow + (x >> bits)] >> 8 & 255;
                    let index =
                        packed >> ((x & ((1 << bits) - 1)) as u32 * each) & ((1 << each) - 1);
                    out.push(palette.get(index as usize).copied().unwrap_or(0));
                }
            }
            return out;
        }
    }
    pixels
}

/// The image stream after the header: transforms, then the coded pixels.
pub(super) fn image_stream(
    bits: &mut Bits<'_>,
    width: usize,
    height: usize,
    limits: &Limits,
) -> Result<Vec<u32>, Error> {
    limits.size(width, height, 4)?;
    let mut transforms = Vec::new();
    let mut seen = [false; 4];
    // The width of the coded picture, which colour indexing narrows.
    let mut coded = width;
    while bits.read(1)? == 1 {
        let kind = bits.read(2)? as usize;
        if std::mem::replace(&mut seen[kind], true) {
            return Err(damaged());
        }
        let transform = match kind {
            0 | 1 => {
                let block = bits.read(3)? + 2;
                let data = entropy_image(
                    bits,
                    coded.div_ceil(1 << block),
                    height.div_ceil(1 << block),
                    false,
                )?;
                if kind == 0 {
                    Transform::Predict { block, modes: data }
                } else {
                    Transform::Colour { block, data }
                }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let count = bits.read(8)? as usize + 1;
                let mut palette = entropy_image(bits, count, 1, false)?;
                for i in 1..palette.len() {
                    palette[i] = add(palette[i], palette[i - 1]);
                }
                let narrowing = match count {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                Transform::Index {
                    bits: narrowing,
                    palette,
                }
            }
        };
        let before = coded;
        if let Transform::Index { bits, .. } = &transform {
            coded = coded.div_ceil(1 << bits);
        }
        transforms.push((transform, before));
    }
    let mut pixels = entropy_image(bits, coded, height, true)?;
    for (transform, width) in transforms.iter().rev() {
        pixels = undo(transform, pixels, *width, height);
    }
    Ok(pixels)
}

/// A `VP8L` chunk: its size, whether it says it has alpha, and its pixels.
pub(super) fn decode(
    data: &[u8],
    limits: &Limits,
) -> Result<(usize, usize, bool, Vec<u32>), Error> {
    if data.first() != Some(&0x2F) {
        return Err(damaged());
    }
    let mut bits = Bits::new(&data[1..]);
    let width = bits.read(14)? as usize + 1;
    let height = bits.read(14)? as usize + 1;
    let alpha = bits.read(1)? == 1;
    if bits.read(3)? != 0 {
        return Err(Error::unsupported(
            "this version of WebP lossless is not read",
        ));
    }
    let pixels = image_stream(&mut bits, width, height, limits)?;
    Ok((width, height, alpha, pixels))
}
