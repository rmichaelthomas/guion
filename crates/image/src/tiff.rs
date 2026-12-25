//! Baseline TIFF: strips and tiles; no compression, PackBits, LZW, Deflate and the fax codings.

use std::collections::{HashMap, HashSet};

use guion_deflate::{inflate_zlib, zlib_compress};

use crate::probe::Info;
use crate::{Error, Image, Layout, Limits};

struct File<'a> {
    data: &'a [u8],
    big: bool,
}

impl<'a> File<'a> {
    fn new(data: &'a [u8]) -> Result<File<'a>, Error> {
        let big = match data.get(..4) {
            Some(b"II*\0") => false,
            Some(b"MM\0*") => true,
            _ => return Err(Error::format("not a TIFF")),
        };
        Ok(File { data, big })
    }

    fn u16(&self, at: usize) -> Result<u16, Error> {
        let b = self.data.get(at..at.saturating_add(2)).ok_or_else(short)?;
        let b = [b[0], b[1]];
        Ok(if self.big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Result<u32, Error> {
        let b = self.data.get(at..at.saturating_add(4)).ok_or_else(short)?;
        let b = [b[0], b[1], b[2], b[3]];
        Ok(if self.big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    /// The whole-number tags of a directory, and where the next one is.
    fn directory(&self, at: usize) -> Result<(HashMap<u16, Vec<u32>>, usize), Error> {
        let count = usize::from(self.u16(at)?);
        let mut tags = HashMap::new();
        for i in 0..count.min(4096) {
            let entry = at + 2 + i * 12;
            let (tag, kind) = (self.u16(entry)?, self.u16(entry + 2)?);
            let size = match kind {
                1 => 1,
                3 => 2,
                4 => 4,
                _ => continue,
            };
            let count = self.u32(entry + 4)? as usize;
            let length = count.checked_mul(size).ok_or_else(Error::limit)?;
            if length > self.data.len() {
                return Err(short());
            }
            let value = if length <= 4 {
                entry + 8
            } else {
                self.u32(entry + 8)? as usize
            };
            let mut values = Vec::with_capacity(count);
            for k in 0..count {
                values.push(match size {
                    1 => u32::from(*self.data.get(value + k).ok_or_else(short)?),
                    2 => u32::from(self.u16(value + k * 2)?),
                    _ => self.u32(value + k * 4)?,
                });
            }
            tags.insert(tag, values);
        }
        let next = self.u32(at + 2 + count * 12).unwrap_or(0) as usize;
        Ok((tags, next))
    }
}

fn short() -> Error {
    Error::format("the TIFF is cut short")
}

const WIDTH: u16 = 256;
const HEIGHT: u16 = 257;
const BITS: u16 = 258;
const COMPRESSION: u16 = 259;
const PHOTOMETRIC: u16 = 262;
const FILL_ORDER: u16 = 266;
const T4_OPTIONS: u16 = 292;
const STRIP_OFFSETS: u16 = 273;
const SAMPLES: u16 = 277;
const ROWS_PER_STRIP: u16 = 278;
const STRIP_COUNTS: u16 = 279;
const PLANAR: u16 = 284;
const PREDICTOR: u16 = 317;
const COLOR_MAP: u16 = 320;
const TILE_WIDTH: u16 = 322;
const TILE_HEIGHT: u16 = 323;
const TILE_OFFSETS: u16 = 324;
const TILE_COUNTS: u16 = 325;
const EXTRA: u16 = 338;

pub(crate) fn probe(data: &[u8]) -> Option<Info> {
    let file = File::new(data).ok()?;
    let (tags, next) = file.directory(file.u32(4).ok()? as usize).ok()?;
    let one = |tag| tags.get(&tag).and_then(|v| v.first()).copied();
    Some(Info {
        format: "tiff",
        width: one(WIDTH)? as usize,
        height: one(HEIGHT)? as usize,
        bit_depth: one(BITS).unwrap_or(1),
        channels: if one(PHOTOMETRIC) == Some(3) {
            3
        } else {
            one(SAMPLES).unwrap_or(1)
        },
        animated: next != 0,
        orientation: 1,
        adobe: false,
    })
}

/// TIFF's LZW: codes from the high bit down, widening one code early.
fn unlzw(data: &[u8], size: usize) -> Result<Vec<u8>, Error> {
    let mut prefix = vec![0u16; 4096];
    let mut suffix = vec![0u8; 4096];
    for (i, s) in suffix.iter_mut().enumerate().take(256) {
        *s = i as u8;
    }
    let mut next = 258usize;
    let mut width = 9u32;
    let mut previous: Option<usize> = None;
    let mut out = Vec::with_capacity(size);
    let mut stack = Vec::new();
    let (mut held, mut count, mut at) = (0u32, 0u32, 0usize);
    let mut first = 0u8;
    while out.len() < size {
        while count < width {
            let Some(&byte) = data.get(at) else {
                return Ok(out);
            };
            held = held << 8 | u32::from(byte);
            count += 8;
            at += 1;
        }
        let code = (held >> (count - width)) as usize & ((1 << width) - 1);
        count -= width;
        if code == 256 {
            next = 258;
            width = 9;
            previous = None;
            continue;
        }
        if code == 257 {
            break;
        }
        let Some(old) = previous else {
            if code > 255 {
                return Err(Error::format("the TIFF's LZW data is damaged"));
            }
            first = code as u8;
            out.push(first);
            previous = Some(code);
            continue;
        };
        if code > next {
            return Err(Error::format("the TIFF's LZW data is damaged"));
        }
        let mut current = code;
        if code == next {
            stack.push(first);
            current = old;
        }
        while current > 257 {
            stack.push(suffix[current]);
            current = usize::from(prefix[current]);
        }
        first = suffix[current];
        stack.push(first);
        while let Some(byte) = stack.pop() {
            out.push(byte);
        }
        if next < 4096 {
            prefix[next] = old as u16;
            suffix[next] = first;
            next += 1;
            if next + 1 >= 1 << width && width < 12 {
                width += 1;
            }
        }
        previous = Some(code);
    }
    out.truncate(size);
    Ok(out)
}

fn unpack_bits(data: &[u8], size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(size);
    let mut at = 0;
    while at < data.len() && out.len() < size {
        let n = data[at] as i8;
        at += 1;
        if n >= 0 {
            let end = (at + n as usize + 1).min(data.len());
            out.extend_from_slice(&data[at..end]);
            at = end;
        } else if n != -128 {
            let Some(&byte) = data.get(at) else {
                break;
            };
            out.resize(out.len() + (1 - n as isize) as usize, byte);
            at += 1;
        }
    }
    out.truncate(size);
    out
}

fn page(file: &File<'_>, tags: &HashMap<u16, Vec<u32>>, limits: &Limits) -> Result<Image, Error> {
    let one = |tag: u16, otherwise: u32| {
        tags.get(&tag)
            .and_then(|v| v.first())
            .copied()
            .unwrap_or(otherwise)
    };
    let width = one(WIDTH, 0) as usize;
    let height = one(HEIGHT, 0) as usize;
    let samples = one(SAMPLES, 1) as usize;
    let bits = one(BITS, 1) as usize;
    let photometric = one(PHOTOMETRIC, 1);
    let compression = one(COMPRESSION, 1);
    let predictor = one(PREDICTOR, 1);
    let planar = one(PLANAR, 1);
    if tags
        .get(&BITS)
        .is_some_and(|b| b.iter().any(|&v| v as usize != bits))
    {
        return Err(Error::unsupported(
            "a TIFF of mixed sample sizes is not read",
        ));
    }
    if !matches!(bits, 1 | 4 | 8 | 16) || samples == 0 || samples > 8 {
        return Err(Error::unsupported("a TIFF of this depth is not read"));
    }
    if !matches!(compression, 1..=5 | 8 | 32946 | 32773) {
        return Err(Error::unsupported(format!(
            "TIFF compression {compression} is not read"
        )));
    }
    let colours = match photometric {
        0 | 1 => 1,
        2 => 3,
        3 => 1,
        5 => 4,
        _ => {
            return Err(Error::unsupported(format!(
                "TIFF photometric {photometric} is not read"
            )))
        }
    };
    if samples < colours || (photometric == 3 && bits > 8) || (bits < 8 && samples > 1) {
        return Err(Error::format("the TIFF's samples do not fit its colours"));
    }
    let fax = matches!(compression, 2..=4);
    if fax && (bits != 1 || samples != 1) {
        return Err(Error::format("a fax-coded TIFF has one bit to a pixel"));
    }
    // A sample past the colours is alpha when the file says so.
    let alpha = samples > colours
        && tags
            .get(&EXTRA)
            .and_then(|v| v.first())
            .is_some_and(|&v| v == 1 || v == 2)
        && matches!(photometric, 0..=2);
    let deep = if bits == 16 { 2 } else { 1 };
    let layout = match photometric {
        5 if bits == 8 => Layout::Cmyk8,
        5 => return Err(Error::unsupported("16-bit CMYK TIFF is not read")),
        3 => Layout::Rgb8,
        2 => Layout::of(3 + usize::from(alpha), deep),
        _ => Layout::of(1 + usize::from(alpha), deep),
    };
    let mut image = Image::blank(width, height, layout, limits)?;
    let planes = if planar == 2 { samples } else { 1 };
    let in_chunk = if planar == 2 { 1 } else { samples };
    let tiled = tags.contains_key(&TILE_OFFSETS);
    let (chunk_width, chunk_height) = if tiled {
        (one(TILE_WIDTH, 0) as usize, one(TILE_HEIGHT, 0) as usize)
    } else {
        (width, (one(ROWS_PER_STRIP, u32::MAX) as usize).min(height))
    };
    if chunk_width == 0 || chunk_height == 0 {
        return Err(Error::format("the TIFF's strips or tiles have no size"));
    }
    let row_bytes = chunk_width
        .checked_mul(in_chunk * bits)
        .ok_or_else(Error::limit)?
        .div_ceil(8);
    let chunk_bytes = row_bytes
        .checked_mul(chunk_height)
        .filter(|&n| n <= limits.max_bytes)
        .ok_or_else(Error::limit)?;
    let offsets = tags
        .get(if tiled { &TILE_OFFSETS } else { &STRIP_OFFSETS })
        .ok_or_else(|| Error::format("the TIFF has no picture data"))?;
    let counts = tags.get(if tiled { &TILE_COUNTS } else { &STRIP_COUNTS });
    let across = width.div_ceil(chunk_width);
    let down = height.div_ceil(chunk_height);
    let chunks = across
        .checked_mul(down)
        .and_then(|n| n.checked_mul(planes))
        .ok_or_else(Error::limit)?;
    if offsets.len() < chunks {
        return Err(Error::format(
            "the TIFF names fewer strips or tiles than it needs",
        ));
    }
    // The samples of every pixel, at full width.
    let total = width * height * samples;
    let mut values = vec![0u16; limits.size(width, height, samples * 2).map(|_| total)?];
    let mut work = 0usize;
    for (index, &offset) in offsets.iter().enumerate().take(chunks) {
        let plane = index / (across * down);
        let tile = index % (across * down);
        let (x0, y0) = (tile % across * chunk_width, tile / across * chunk_height);
        let rows = if tiled {
            chunk_height
        } else {
            chunk_height.min(height - y0)
        };
        work = work.saturating_add(chunk_bytes);
        if work > limits.max_bytes.saturating_mul(2) {
            return Err(Error::limit());
        }
        let start = offset as usize;
        let length = counts
            .and_then(|c| c.get(index))
            .map_or(rows * row_bytes, |&c| c as usize);
        let packed = file
            .data
            .get(start.min(file.data.len())..start.saturating_add(length).min(file.data.len()))
            .ok_or_else(short)?;
        let wanted = rows * row_bytes;
        let mut plain = match compression {
            2..=4 => crate::ccitt::decode(
                packed,
                compression,
                one(T4_OPTIONS, 0),
                one(FILL_ORDER, 1) == 2,
                chunk_width,
                rows,
            )?,
            1 => packed.to_vec(),
            5 => unlzw(packed, wanted)?,
            32773 => unpack_bits(packed, wanted),
            _ => inflate_zlib(packed, chunk_bytes as u64)
                .map_err(|e| Error::format(format!("the TIFF's data: {}", e.message)))?,
        };
        if plain.len() < wanted {
            return Err(short());
        }
        plain.truncate(wanted);
        for (row, line) in plain.chunks_exact(row_bytes).enumerate() {
            let y = y0 + row;
            if y >= height {
                break;
            }
            let mut before = [0u16; 8];
            for x in 0..chunk_width {
                for (s, last) in before.iter_mut().enumerate().take(in_chunk) {
                    let i = x * in_chunk + s;
                    let mut value = match bits {
                        16 => {
                            let b = [line[i * 2], line[i * 2 + 1]];
                            if file.big {
                                u16::from_be_bytes(b)
                            } else {
                                u16::from_le_bytes(b)
                            }
                        }
                        8 => u16::from(line[i]),
                        4 => u16::from(line[i / 2] >> (4 - i % 2 * 4) & 15),
                        _ => u16::from(line[i / 8] >> (7 - i % 8) & 1),
                    };
                    if predictor == 2 {
                        value = value.wrapping_add(*last);
                        if bits == 8 {
                            value &= 255;
                        }
                        *last = value;
                    }
                    if x0 + x < width {
                        let sample = if planar == 2 { plane } else { s };
                        values[(y * width + x0 + x) * samples + sample] = value;
                    }
                }
            }
        }
    }
    let channels = layout.channels();
    let palette = tags.get(&COLOR_MAP);
    if photometric == 3 && palette.is_none_or(|p| p.len() < 3 << bits) {
        return Err(Error::format("a TIFF palette image without its palette"));
    }
    let max = ((1u32 << bits) - 1) as u16;
    for (pixel, out) in values
        .chunks_exact(samples)
        .zip(image.data.chunks_exact_mut(layout.bytes_per_pixel()))
    {
        if photometric == 3 {
            let map = palette.map_or(&[][..], Vec::as_slice);
            let index = usize::from(pixel[0]);
            for c in 0..3 {
                out[c] = (map[c << bits | index] >> 8) as u8;
            }
            continue;
        }
        for c in 0..channels {
            let mut value = pixel[c];
            // Photometric 0 writes white as zero.
            if photometric == 0 && c == 0 {
                value = max - value.min(max);
            }
            match bits {
                16 => out[c * 2..c * 2 + 2].copy_from_slice(&value.to_be_bytes()),
                8 => out[c] = value as u8,
                _ => out[c] = (value * (255 / max)) as u8,
            }
        }
    }
    Ok(image)
}

/// Up to `wanted` pages in order. A directory that leads back to an earlier one ends the list.
pub fn pages(data: &[u8], limits: &Limits, wanted: usize) -> Result<Vec<Image>, Error> {
    let file = File::new(data)?;
    let mut at = file.u32(4)? as usize;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut total = 0usize;
    while at != 0 && out.len() < wanted && seen.insert(at) {
        let (tags, next) = file.directory(at)?;
        let image = page(&file, &tags, limits)?;
        total = total.saturating_add(image.data.len());
        if total > limits.max_bytes {
            return Err(Error::limit());
        }
        out.push(image);
        at = next;
    }
    if out.is_empty() {
        return Err(Error::format("the TIFF has no picture"));
    }
    Ok(out)
}

/// Little-endian, one strip a page, with horizontal differencing when compressed.
pub fn encode(pages: &[Image], deflate: bool) -> Result<Vec<u8>, Error> {
    if pages.is_empty() {
        return Err(Error::argument("a TIFF needs at least one page"));
    }
    let mut out = b"II*\0\0\0\0\0".to_vec();
    // Where the offset of the next directory is to be written.
    let mut link = 4;
    for image in pages {
        let layout = image.layout;
        let channels = layout.channels();
        let depth = layout.depth();
        let step = layout.bytes_per_pixel();
        let mut data = image.data.clone();
        if depth == 2 {
            data.chunks_exact_mut(2).for_each(|p| p.swap(0, 1));
        }
        let data = if deflate {
            for row in data.chunks_exact_mut(image.width * step) {
                for i in (channels..row.len() / depth).rev() {
                    if depth == 1 {
                        row[i] = row[i].wrapping_sub(row[i - channels]);
                    } else {
                        let at =
                            |k: usize, row: &[u8]| u16::from_le_bytes([row[k * 2], row[k * 2 + 1]]);
                        let value = at(i, row).wrapping_sub(at(i - channels, row));
                        row[i * 2..i * 2 + 2].copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
            zlib_compress(&data, 6)
        } else {
            data
        };
        if out.len().saturating_add(data.len()) > u32::MAX as usize - 1024 {
            return Err(Error::limit());
        }
        let strip = out.len() as u32;
        out.extend_from_slice(&data);
        if !out.len().is_multiple_of(2) {
            out.push(0);
        }
        let photometric = match layout {
            Layout::Cmyk8 => 5,
            _ if channels < 3 => 1,
            _ => 2,
        };
        // BitsPerSample with more than two values is written apart.
        let bits_at = out.len() as u32;
        for _ in 0..channels {
            out.extend_from_slice(&(depth as u16 * 8).to_le_bytes());
        }
        let inline_bits = match channels {
            1 => depth as u32 * 8,
            2 => depth as u32 * 8 * 0x1_0001,
            _ => bits_at,
        };
        let mut entries: Vec<(u16, u16, u32, u32)> = vec![
            (WIDTH, 4, 1, image.width as u32),
            (HEIGHT, 4, 1, image.height as u32),
            (BITS, 3, channels as u32, inline_bits),
            (COMPRESSION, 3, 1, if deflate { 8 } else { 1 }),
            (PHOTOMETRIC, 3, 1, photometric),
            (STRIP_OFFSETS, 4, 1, strip),
            (SAMPLES, 3, 1, channels as u32),
            (ROWS_PER_STRIP, 4, 1, image.height as u32),
            (STRIP_COUNTS, 4, 1, data.len() as u32),
            (PLANAR, 3, 1, 1),
        ];
        if deflate {
            entries.push((PREDICTOR, 3, 1, 2));
        }
        if layout.has_alpha() {
            entries.push((EXTRA, 3, 1, 2));
        }
        let directory = out.len() as u32;
        out[link..link + 4].copy_from_slice(&directory.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        link = out.len();
        out.extend_from_slice(&[0; 4]);
    }
    Ok(out)
}
