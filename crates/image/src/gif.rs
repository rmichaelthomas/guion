//! GIF: every frame as it shows, and an encoder with a median-cut palette.

use guion_sort::ColdSort as _;
use std::collections::HashMap;

use crate::{Error, Frame, Image, Layout, Limits, Metadata};

fn le16(d: &[u8], at: usize) -> Option<usize> {
    d.get(at..at + 2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
}

/// The data sub-blocks at `at`, joined, and where they end. A file that stops early gives what
/// there is.
fn sub_blocks(data: &[u8], mut at: usize, keep: bool) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    while let Some(&length) = data.get(at) {
        at += 1;
        if length == 0 {
            break;
        }
        let end = (at + usize::from(length)).min(data.len());
        if keep {
            out.extend_from_slice(&data[at..end]);
        }
        at = end;
    }
    (out, at)
}

struct Picture<'a> {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    interlaced: bool,
    palette: &'a [u8],
    transparent: Option<u8>,
    delay_ms: u32,
    disposal: u8,
    code_size: u8,
    start: usize,
}

struct Walk<'a> {
    data: &'a [u8],
    at: usize,
    global: &'a [u8],
}

impl<'a> Walk<'a> {
    fn new(data: &'a [u8]) -> Result<Walk<'a>, Error> {
        let flags = *data
            .get(10)
            .ok_or_else(|| Error::format("the GIF is cut short"))?;
        let mut at = 13;
        let mut global: &[u8] = &[];
        if flags & 0x80 != 0 {
            let size = 3 << ((flags & 7) + 1);
            global = data
                .get(at..at + size)
                .ok_or_else(|| Error::format("the GIF is cut short"))?;
            at += size;
        }
        Ok(Walk { data, at, global })
    }

    /// The next picture's description, or `None` at the trailer or the end of the file.
    fn next(&mut self) -> Result<Option<Picture<'a>>, Error> {
        let data = self.data;
        let mut transparent = None;
        let mut delay_ms = 0;
        let mut disposal = 0;
        loop {
            match data.get(self.at) {
                Some(0x21) => {
                    let label = data.get(self.at + 1).copied();
                    if label == Some(0xF9) && data.get(self.at + 2) == Some(&4) {
                        if let Some(block) = data.get(self.at + 3..self.at + 7) {
                            disposal = block[0] >> 2 & 7;
                            delay_ms = u32::from(u16::from_le_bytes([block[1], block[2]])) * 10;
                            transparent = (block[0] & 1 != 0).then_some(block[3]);
                        }
                    }
                    self.at = sub_blocks(data, self.at + 2, false).1;
                }
                Some(0x2C) => {
                    let header = data
                        .get(self.at + 1..self.at + 10)
                        .ok_or_else(|| Error::format("the GIF is cut short"))?;
                    let flags = header[8];
                    let mut at = self.at + 10;
                    let mut palette = self.global;
                    if flags & 0x80 != 0 {
                        let size = 3 << ((flags & 7) + 1);
                        palette = data
                            .get(at..at + size)
                            .ok_or_else(|| Error::format("the GIF is cut short"))?;
                        at += size;
                    }
                    let code_size = *data
                        .get(at)
                        .ok_or_else(|| Error::format("the GIF is cut short"))?;
                    let start = at + 1;
                    self.at = sub_blocks(data, start, false).1;
                    return Ok(Some(Picture {
                        left: le16(header, 0).unwrap_or(0),
                        top: le16(header, 2).unwrap_or(0),
                        width: le16(header, 4).unwrap_or(0),
                        height: le16(header, 6).unwrap_or(0),
                        interlaced: flags & 0x40 != 0,
                        palette,
                        transparent,
                        delay_ms,
                        disposal,
                        code_size,
                        start,
                    }));
                }
                Some(0x3B) | None => return Ok(None),
                Some(_) => return Err(Error::format("the GIF has a block of no known kind")),
            }
        }
    }
}

pub(crate) fn has_frames(data: &[u8], wanted: usize) -> bool {
    let Ok(mut walk) = Walk::new(data) else {
        return false;
    };
    (0..wanted).all(|_| matches!(walk.next(), Ok(Some(_))))
}

/// GIF's LZW: variable codes from the low bit up, at most 12 bits.
fn unpack(data: &[u8], code_size: u8, size: usize) -> Result<Vec<u8>, Error> {
    if !(2..=8).contains(&code_size) {
        return Err(Error::format("the GIF's code size is not allowed"));
    }
    let clear = 1u16 << code_size;
    let end = clear + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    for i in 0..clear {
        suffix[usize::from(i)] = i as u8;
    }
    let mut next = end + 1;
    let mut width = u32::from(code_size) + 1;
    let mut previous: Option<u16> = None;
    let mut out = Vec::with_capacity(size);
    let mut stack = Vec::with_capacity(4096);
    let (mut held, mut count, mut at) = (0u32, 0u32, 0usize);
    let mut first = 0u8;
    while out.len() < size {
        while count < width {
            let Some(&byte) = data.get(at) else {
                // A short stream leaves the rest of the picture at colour 0.
                out.resize(size, 0);
                return Ok(out);
            };
            held |= u32::from(byte) << count;
            count += 8;
            at += 1;
        }
        let code = (held & ((1 << width) - 1)) as u16;
        held >>= width;
        count -= width;
        if code == clear {
            next = end + 1;
            width = u32::from(code_size) + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let Some(old) = previous else {
            if code >= clear {
                return Err(Error::format(
                    "the GIF's data begins with a code it has not",
                ));
            }
            first = code as u8;
            out.push(first);
            previous = Some(code);
            continue;
        };
        if code > next {
            return Err(Error::format("the GIF's data names a code it has not"));
        }
        let mut current = code;
        if code == next {
            stack.push(first);
            current = old;
        }
        while current > end {
            stack.push(suffix[usize::from(current)]);
            current = prefix[usize::from(current)];
        }
        first = suffix[usize::from(current)];
        stack.push(first);
        while let Some(byte) = stack.pop() {
            out.push(byte);
        }
        if next < 4096 {
            prefix[usize::from(next)] = old;
            suffix[usize::from(next)] = first;
            next += 1;
            if next == 1 << width && width < 12 {
                width += 1;
            }
        }
        previous = Some(code);
    }
    out.resize(size, 0);
    Ok(out)
}

/// Up to `wanted` frames, each the whole screen as it shows: RGBA, clear where nothing is drawn.
pub fn frames(data: &[u8], limits: &Limits, wanted: usize) -> Result<Vec<Frame>, Error> {
    let screen = (le16(data, 6), le16(data, 8));
    let (Some(mut width), Some(mut height)) = screen else {
        return Err(Error::format("the GIF is cut short"));
    };
    let mut walk = Walk::new(data)?;
    let mut out: Vec<Frame> = Vec::new();
    let mut canvas: Option<Image> = None;
    let mut total = 0usize;
    let mut work = 0usize;
    while out.len() < wanted {
        let Some(picture) = walk.next()? else {
            break;
        };
        // A screen of no size takes the first picture's.
        if canvas.is_none() {
            if width == 0 || height == 0 {
                width = picture.left + picture.width;
                height = picture.top + picture.height;
            }
            canvas = Some(Image::blank(width, height, Layout::Rgba8, limits)?);
        }
        let Some(screen) = canvas.as_mut() else {
            break;
        };
        let size = limits.size(picture.width, picture.height, 1)?;
        total = total.saturating_add(screen.data.len());
        work = work.saturating_add(size);
        if total > limits.max_bytes || work > limits.max_bytes {
            return Err(Error::limit());
        }
        let packed = sub_blocks(data, picture.start, true).0;
        let indices = unpack(&packed, picture.code_size, size)?;
        let saved = (picture.disposal == 3).then(|| screen.data.clone());
        // Where row `i` of the data goes.
        let rows: Vec<usize> = if picture.interlaced {
            [(0, 8), (4, 8), (2, 4), (1, 2)]
                .iter()
                .flat_map(|&(start, step)| (start..picture.height).step_by(step))
                .collect()
        } else {
            (0..picture.height).collect()
        };
        for (i, &row) in rows.iter().enumerate() {
            let y = picture.top + row;
            if y >= height {
                continue;
            }
            for x in 0..picture.width.min(width.saturating_sub(picture.left)) {
                let index = indices[i * picture.width + x];
                if picture.transparent == Some(index) {
                    continue;
                }
                let colour = picture
                    .palette
                    .get(usize::from(index) * 3..usize::from(index) * 3 + 3)
                    .unwrap_or(&[0, 0, 0]);
                let at = (y * width + picture.left + x) * 4;
                screen.data[at..at + 3].copy_from_slice(colour);
                screen.data[at + 3] = 255;
            }
        }
        out.push(Frame {
            image: screen.clone(),
            delay_ms: picture.delay_ms,
        });
        if let Some(saved) = saved {
            screen.data = saved;
        } else if picture.disposal == 2 {
            for y in picture.top..(picture.top + picture.height).min(height) {
                let from = (y * width + picture.left.min(width)) * 4;
                let to = (y * width + (picture.left + picture.width).min(width)) * 4;
                screen.data[from..to].fill(0);
            }
        }
    }
    if out.is_empty() {
        return Err(Error::format("the GIF has no picture"));
    }
    Ok(out)
}

pub fn metadata(data: &[u8], out: &mut Metadata) {
    let Ok(walk) = Walk::new(data) else {
        return;
    };
    let mut at = walk.at;
    while data.get(at) == Some(&0x21) && out.text.len() < 100 {
        let label = data.get(at + 1).copied();
        let (body, end) = sub_blocks(data, at + 2, label == Some(0xFE));
        if label == Some(0xFE) {
            out.text.push((
                "Comment".into(),
                String::from_utf8_lossy(&body[..body.len().min(65_536)]).into_owned(),
            ));
        }
        at = end;
    }
}

/// A palette of at most `colours` for the colours and counts given: the box of colours that is
/// widest along one channel is cut at its median, until there are enough boxes.
fn median_cut(mut found: Vec<([u8; 3], u64)>, colours: usize) -> Vec<[u8; 3]> {
    if found.len() <= colours {
        return found.into_iter().map(|f| f.0).collect();
    }
    // (start, end) spans of `found`.
    let mut boxes = vec![(0usize, found.len())];
    while boxes.len() < colours {
        let widest = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.1 - b.0 > 1)
            .map(|(i, &(start, end))| {
                let span = &found[start..end];
                let (channel, range) = (0..3)
                    .map(|c| {
                        let low = span.iter().map(|f| f.0[c]).min().unwrap_or(0);
                        let high = span.iter().map(|f| f.0[c]).max().unwrap_or(0);
                        (c, high - low)
                    })
                    .max_by_key(|&(_, range)| range)
                    .unwrap_or((0, 0));
                let weight: u64 = span.iter().map(|f| f.1).sum();
                (u64::from(range) * weight, i, channel)
            })
            .max();
        let Some((_, i, channel)) = widest else {
            break;
        };
        let (start, end) = boxes[i];
        found[start..end].cold_sort_by_key(|f| (f.0[channel], f.0));
        let half: u64 = found[start..end].iter().map(|f| f.1).sum::<u64>() / 2;
        let mut seen = 0;
        let mut cut = start;
        while cut < end - 1 && seen + found[cut].1 <= half {
            seen += found[cut].1;
            cut += 1;
        }
        let cut = cut.clamp(start + 1, end - 1);
        boxes[i] = (start, cut);
        boxes.push((cut, end));
    }
    boxes
        .into_iter()
        .map(|(start, end)| {
            let weight: u64 = found[start..end].iter().map(|f| f.1).sum();
            std::array::from_fn(|c| {
                let sum: u64 = found[start..end]
                    .iter()
                    .map(|f| u64::from(f.0[c]) * f.1)
                    .sum();
                ((sum + weight / 2) / weight.max(1)) as u8
            })
        })
        .collect()
}

fn pack(indices: &[u8], code_size: u8, out: &mut Vec<u8>) {
    let clear = 1u16 << code_size;
    let end = clear + 1;
    let mut table: HashMap<(u16, u8), u16> = HashMap::new();
    let mut next = end + 1;
    let mut width = u32::from(code_size) + 1;
    let mut packed = Vec::new();
    let (mut held, mut count) = (0u32, 0u32);
    let mut put = |code: u16, width: u32| {
        held |= u32::from(code) << count;
        count += width;
        while count >= 8 {
            packed.push(held as u8);
            held >>= 8;
            count -= 8;
        }
    };
    put(clear, width);
    let mut current: Option<u16> = None;
    for &index in indices {
        let Some(so_far) = current else {
            current = Some(u16::from(index));
            continue;
        };
        if let Some(&code) = table.get(&(so_far, index)) {
            current = Some(code);
            continue;
        }
        put(so_far, width);
        if next < 4096 {
            table.insert((so_far, index), next);
            if next == 1 << width && width < 12 {
                width += 1;
            }
            next += 1;
        } else {
            put(clear, width);
            table.clear();
            next = end + 1;
            width = u32::from(code_size) + 1;
        }
        current = Some(u16::from(index));
    }
    if let Some(code) = current {
        put(code, width);
        // The decoder adds an entry for this code too, and may widen.
        if next == 1 << width && width < 12 {
            width += 1;
        }
    }
    put(end, width);
    put(0, 7);
    out.push(code_size);
    for block in packed.chunks(255) {
        out.push(block.len() as u8);
        out.extend_from_slice(block);
    }
    out.push(0);
}

/// Frames of one size; each gets its own palette, and pixels less than half opaque are clear.
pub fn encode(frames: &[Frame], loops: u16, limits: &Limits) -> Result<Vec<u8>, Error> {
    let first = frames
        .first()
        .ok_or_else(|| Error::argument("a GIF needs at least one frame"))?;
    let (width, height) = (first.image.width, first.image.height);
    if width > 65_535 || height > 65_535 {
        return Err(Error::argument("a GIF is at most 65,535 pixels a side"));
    }
    let mut out = b"GIF89a".to_vec();
    out.extend_from_slice(&(width as u16).to_le_bytes());
    out.extend_from_slice(&(height as u16).to_le_bytes());
    out.extend_from_slice(&[0x70, 0, 0]);
    if frames.len() > 1 {
        out.extend_from_slice(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01");
        out.extend_from_slice(&loops.to_le_bytes());
        out.push(0);
    }
    let mut total = 0usize;
    for frame in frames {
        if frame.image.width != width || frame.image.height != height {
            return Err(Error::argument("the frames of a GIF are all one size"));
        }
        total = total.saturating_add(width * height * 4);
        if total > limits.max_bytes {
            return Err(Error::limit());
        }
        let image = crate::ops::convert(&frame.image, Layout::Rgba8, limits)?;
        let mut counts: HashMap<[u8; 3], u64> = HashMap::new();
        let mut clear = false;
        for p in image.data.chunks_exact(4) {
            if p[3] < 128 {
                clear = true;
            } else {
                *counts.entry([p[0], p[1], p[2]]).or_default() += 1;
            }
        }
        let mut found: Vec<([u8; 3], u64)> = counts.into_iter().collect();
        found.cold_sort_unstable();
        // A very colourful picture is counted on a coarser grid first.
        if found.len() > 65_536 {
            let mut coarse: HashMap<[u8; 3], u64> = HashMap::new();
            for (colour, count) in found {
                *coarse.entry(colour.map(|c| c & 0xF8 | 4)).or_default() += count;
            }
            found = coarse.into_iter().collect();
            found.cold_sort_unstable();
        }
        let mut palette = median_cut(found, 256 - usize::from(clear));
        let transparent = clear.then_some(palette.len() as u8);
        if clear {
            palette.push([0, 0, 0]);
        }
        let bits = (palette.len().max(2).next_power_of_two().trailing_zeros()).max(1) as u8;
        let mut nearest: HashMap<[u8; 3], u8> = HashMap::new();
        let usable = palette.len() - usize::from(clear);
        let indices: Vec<u8> = image
            .data
            .chunks_exact(4)
            .map(|p| {
                if p[3] < 128 {
                    return transparent.unwrap_or(0);
                }
                let colour = [p[0], p[1], p[2]];
                *nearest.entry(colour).or_insert_with(|| {
                    let distance = |a: &[u8; 3]| -> i32 {
                        (0..3)
                            .map(|c| (i32::from(a[c]) - i32::from(colour[c])).pow(2))
                            .sum()
                    };
                    (0..usable)
                        .min_by_key(|&i| distance(&palette[i]))
                        .unwrap_or(0) as u8
                })
            })
            .collect();
        // A clear pixel over the frame before must show nothing, so clear the screen after.
        let disposal = if clear { 2u8 } else { 1 };
        out.extend_from_slice(&[0x21, 0xF9, 4, disposal << 2 | u8::from(clear)]);
        let delay = (frame.delay_ms / 10).min(65_535) as u16;
        out.extend_from_slice(&delay.to_le_bytes());
        out.extend_from_slice(&[transparent.unwrap_or(0), 0]);
        out.push(0x2C);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(width as u16).to_le_bytes());
        out.extend_from_slice(&(height as u16).to_le_bytes());
        out.push(0x80 | (bits - 1));
        for i in 0..1usize << bits {
            out.extend_from_slice(&palette.get(i).copied().unwrap_or([0, 0, 0]));
        }
        pack(&indices, bits.max(2), &mut out);
    }
    out.push(0x3B);
    Ok(out)
}
