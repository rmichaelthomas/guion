//! PNG and APNG.

use guion_deflate::{crc32, inflate_zlib, zlib_compress};

use crate::{Error, Frame, Image, Layout, Limits, Metadata};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn be32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    checked: bool,
}

/// The chunks up to `IEND`. A critical chunk with a wrong checksum is an error; an ancillary one
/// is left for its reader to skip.
fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>, Error> {
    if !data.starts_with(SIGNATURE) {
        return Err(Error::format("not a PNG: the signature is wrong"));
    }
    let mut at = SIGNATURE.len();
    let mut out = Vec::new();
    loop {
        let length = be32(data, at) as usize;
        let body = data
            .get(at + 4..(at + 8).saturating_add(length))
            .filter(|_| at + 12 <= data.len() && length <= data.len() - at - 12)
            .ok_or_else(|| Error::format("the PNG is cut short"))?;
        let kind = [body[0], body[1], body[2], body[3]];
        let checked = crc32(body) == be32(data, at + 8 + length);
        // A capital first letter marks a chunk a reader may not do without.
        if !checked && kind[0].is_ascii_uppercase() {
            return Err(Error::format(format!(
                "the checksum of the {} chunk is wrong",
                String::from_utf8_lossy(&kind)
            )));
        }
        out.push(Chunk {
            kind,
            data: &body[4..],
            checked,
        });
        if &kind == b"IEND" {
            return Ok(out);
        }
        if out.len() > 1_000_000 {
            return Err(Error::limit());
        }
        at += 12 + length;
    }
}

#[derive(Clone, Copy)]
struct Header {
    width: usize,
    height: usize,
    depth: usize,
    colour: u8,
    interlaced: bool,
}

impl Header {
    fn read(chunks: &[Chunk<'_>]) -> Result<Header, Error> {
        let first = chunks
            .first()
            .filter(|c| &c.kind == b"IHDR" && c.data.len() == 13)
            .ok_or_else(|| Error::format("the PNG does not begin with its header"))?
            .data;
        let header = Header {
            width: be32(first, 0) as usize,
            height: be32(first, 4) as usize,
            depth: usize::from(first[8]),
            colour: first[9],
            interlaced: first[12] == 1,
        };
        let allowed: &[usize] = match header.colour {
            0 => &[1, 2, 4, 8, 16],
            3 => &[1, 2, 4, 8],
            2 | 4 | 6 => &[8, 16],
            _ => {
                return Err(Error::format(
                    "the PNG has a colour type that is not defined",
                ))
            }
        };
        if !allowed.contains(&header.depth) || first[10] != 0 || first[11] != 0 || first[12] > 1 {
            return Err(Error::format(
                "the PNG header holds values that are not allowed",
            ));
        }
        if header.width == 0
            || header.height == 0
            || header.width > 1 << 30
            || header.height > 1 << 30
        {
            return Err(Error::format("the PNG's size is not allowed"));
        }
        Ok(header)
    }

    fn channels(&self) -> usize {
        match self.colour {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    /// Bytes of a row of `width` pixels as stored, without the filter byte.
    fn row_bytes(&self, width: usize) -> usize {
        (width * self.channels() * self.depth).div_ceil(8)
    }
}

/// Where a pass of Adam7 starts and how far apart its pixels are.
const PASSES: [(usize, usize, usize, usize); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

fn passes(header: &Header) -> Vec<(usize, usize, usize, usize, usize, usize)> {
    let steps: &[(usize, usize, usize, usize)] = if header.interlaced {
        &PASSES
    } else {
        &[(0, 0, 1, 1)]
    };
    steps
        .iter()
        .map(|&(x, y, dx, dy)| {
            let width = (header.width + dx - 1 - x) / dx;
            let height = (header.height + dy - 1 - y) / dy;
            (x, y, dx, dy, width, height)
        })
        .filter(|p| p.4 > 0 && p.5 > 0)
        .collect()
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// The filters that look left, over pixels of `N` bytes: a fixed size keeps the bytes of a
/// pixel together in registers.
fn unfilter_left<const N: usize>(filter: u8, row: &mut [u8], before: &[u8]) {
    let (row, _) = row.as_chunks_mut::<N>();
    let (before, _) = before.as_chunks::<N>();
    let mut left = [0u8; N];
    let mut corner = [0u8; N];
    match filter {
        1 => {
            for pixel in row {
                left = std::array::from_fn(|i| pixel[i].wrapping_add(left[i]));
                *pixel = left;
            }
        }
        3 => {
            for (pixel, above) in row.iter_mut().zip(before) {
                left = std::array::from_fn(|i| {
                    let mean = (u16::from(left[i]) + u16::from(above[i])) >> 1;
                    pixel[i].wrapping_add(mean as u8)
                });
                *pixel = left;
            }
        }
        _ => {
            for (pixel, above) in row.iter_mut().zip(before) {
                left = std::array::from_fn(|i| {
                    pixel[i].wrapping_add(paeth(left[i], above[i], corner[i]))
                });
                *pixel = left;
                corner = *above;
            }
        }
    }
}

/// Undoes a row's filter. `step` is the bytes of a pixel, and the row is a whole number of
/// them.
fn unfilter(filter: u8, row: &mut [u8], before: &[u8], step: usize) -> Result<(), Error> {
    match filter {
        0 => {}
        2 => {
            for (value, above) in row.iter_mut().zip(before) {
                *value = value.wrapping_add(*above);
            }
        }
        1 | 3 | 4 => match step {
            1 => unfilter_left::<1>(filter, row, before),
            2 => unfilter_left::<2>(filter, row, before),
            3 => unfilter_left::<3>(filter, row, before),
            4 => unfilter_left::<4>(filter, row, before),
            6 => unfilter_left::<6>(filter, row, before),
            _ => unfilter_left::<8>(filter, row, before),
        },
        _ => return Err(Error::format("a PNG row has a filter that is not defined")),
    }
    Ok(())
}

struct Colours<'a> {
    palette: &'a [u8],
    transparency: Option<&'a [u8]>,
}

/// The layout the pixels come out in: depths under 8 widen to 8, a palette becomes colour, and
/// `tRNS` becomes alpha.
fn layout(header: &Header, colours: &Colours<'_>) -> Layout {
    let depth = if header.depth == 16 { 2 } else { 1 };
    let alpha = usize::from(colours.transparency.is_some());
    match header.colour {
        0 => Layout::of(1 + alpha, depth),
        2 => Layout::of(3 + alpha, depth),
        3 => Layout::of(3 + alpha, 1),
        4 => Layout::of(2, depth),
        _ => Layout::of(4, depth),
    }
}

/// One stored pixel of a row, written out in the output layout.
fn expand(
    header: &Header,
    colours: &Colours<'_>,
    row: &[u8],
    x: usize,
    out: &mut [u8],
) -> Result<(), Error> {
    let raw = |channel: usize| -> u16 {
        let i = x * header.channels() + channel;
        match header.depth {
            16 => u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]),
            8 => u16::from(row[i]),
            depth => {
                let bit = i * depth;
                u16::from((row[bit / 8] >> (8 - depth - bit % 8)) & ((1 << depth) - 1))
            }
        }
    };
    // What fills a byte: 255 over the largest value of the depth.
    let scale = if header.depth < 8 {
        255 / ((1u16 << header.depth) - 1)
    } else {
        1
    };
    let wide = header.depth == 16;
    let mut put = |channel: usize, value: u16| {
        if wide {
            out[channel * 2..channel * 2 + 2].copy_from_slice(&value.to_be_bytes());
        } else {
            out[channel] = value as u8;
        }
    };
    let full = if wide { u16::MAX } else { 255 };
    match header.colour {
        3 => {
            let index = usize::from(raw(0));
            let entry = colours
                .palette
                .get(index * 3..index * 3 + 3)
                .ok_or_else(|| Error::format("a PNG pixel names a colour past the palette"))?;
            for (c, &value) in entry.iter().enumerate() {
                put(c, u16::from(value));
            }
            if let Some(alphas) = colours.transparency {
                put(3, u16::from(alphas.get(index).copied().unwrap_or(255)));
            }
        }
        0 | 2 => {
            let channels = header.channels();
            let mut clear = colours.transparency.is_some();
            for c in 0..channels {
                let value = raw(c);
                put(c, value * scale);
                if let Some(key) = colours.transparency {
                    let wanted = key
                        .get(c * 2..c * 2 + 2)
                        .map(|k| u16::from_be_bytes([k[0], k[1]]));
                    clear &= wanted == Some(value);
                }
            }
            if colours.transparency.is_some() {
                put(channels, if clear { 0 } else { full });
            }
        }
        _ => {
            for c in 0..header.channels() {
                put(c, raw(c));
            }
        }
    }
    Ok(())
}

/// The pixels of one compressed stream of the header's size.
fn picture(
    header: &Header,
    colours: &Colours<'_>,
    compressed: &[u8],
    limits: &Limits,
) -> Result<Image, Error> {
    let layout = layout(header, colours);
    let mut image = Image::blank(header.width, header.height, layout, limits)?;
    let passes = passes(header);
    let expected: usize = passes
        .iter()
        .map(|p| (header.row_bytes(p.4) + 1) * p.5)
        .sum();
    let raw = inflate_zlib(compressed, expected as u64)
        .map_err(|e| Error::format(format!("the PNG's data: {}", e.message)))?;
    if raw.len() < expected {
        return Err(Error::format("the PNG has less data than its size needs"));
    }
    let step = (header.channels() * header.depth).div_ceil(8);
    let pixel = layout.bytes_per_pixel();
    // Whole bytes a sample and nothing to look up: the rows are the pixels.
    let plain =
        matches!(header.depth, 8 | 16) && header.colour != 3 && colours.transparency.is_none();
    let mut at = 0;
    for (x0, y0, dx, dy, width, height) in passes {
        let bytes = header.row_bytes(width);
        let mut before = vec![0u8; bytes];
        let mut row = vec![0u8; bytes];
        for y in 0..height {
            let filter = raw[at];
            row.copy_from_slice(&raw[at + 1..at + 1 + bytes]);
            at += bytes + 1;
            unfilter(filter, &mut row, &before, step)?;
            let line = (y0 + y * dy) * header.width;
            if plain && dx == 1 {
                let target = (line + x0) * pixel;
                image.data[target..target + bytes].copy_from_slice(&row);
            } else {
                for x in 0..width {
                    let target = (line + x0 + x * dx) * pixel;
                    expand(
                        header,
                        colours,
                        &row,
                        x,
                        &mut image.data[target..target + pixel],
                    )?;
                }
            }
            std::mem::swap(&mut row, &mut before);
        }
    }
    Ok(image)
}

fn colours<'a>(header: &Header, chunks: &[Chunk<'a>]) -> Result<Colours<'a>, Error> {
    let find = |kind: &[u8; 4]| {
        chunks
            .iter()
            .find(|c| &c.kind == kind && c.checked)
            .map(|c| c.data)
    };
    let palette = find(b"PLTE").unwrap_or(&[]);
    if header.colour == 3 && (palette.is_empty() || palette.len() % 3 != 0 || palette.len() > 768) {
        return Err(Error::format("a PNG palette image without a whole palette"));
    }
    let transparency = find(b"tRNS").filter(|_| matches!(header.colour, 0 | 2 | 3));
    Ok(Colours {
        palette,
        transparency,
    })
}

fn data_of(chunks: &[Chunk<'_>]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for chunk in chunks {
        if &chunk.kind == b"IDAT" {
            out.extend_from_slice(chunk.data);
        }
    }
    if out.is_empty() {
        return Err(Error::format("the PNG has no image data"));
    }
    Ok(out)
}

pub fn decode(data: &[u8], limits: &Limits) -> Result<Image, Error> {
    let chunks = chunks(data)?;
    let header = Header::read(&chunks)?;
    let colours = colours(&header, &chunks)?;
    picture(&header, &colours, &data_of(&chunks)?, limits)
}

struct Control {
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    delay_ms: u32,
    dispose: u8,
    blend: u8,
    data: Vec<u8>,
}

/// The frames of an animated PNG, each as the whole picture shows while it is up. A PNG that is
/// not animated is one frame.
pub fn frames(data: &[u8], limits: &Limits) -> Result<Vec<Frame>, Error> {
    let chunks = chunks(data)?;
    let header = Header::read(&chunks)?;
    let colours = colours(&header, &chunks)?;
    let animated = chunks.iter().any(|c| &c.kind == b"acTL" && c.checked);
    let mut controls: Vec<Control> = Vec::new();
    if animated {
        for chunk in &chunks {
            match &chunk.kind {
                b"fcTL" if chunk.data.len() == 26 => {
                    if controls.len() >= limits.max_frames {
                        return Err(Error::limit());
                    }
                    let d = chunk.data;
                    let numerator = u32::from(u16::from_be_bytes([d[20], d[21]]));
                    let denominator = u32::from(u16::from_be_bytes([d[22], d[23]]));
                    controls.push(Control {
                        width: be32(d, 4) as usize,
                        height: be32(d, 8) as usize,
                        x: be32(d, 12) as usize,
                        y: be32(d, 16) as usize,
                        delay_ms: numerator * 1000
                            / if denominator == 0 { 100 } else { denominator },
                        dispose: d[24],
                        blend: d[25],
                        data: Vec::new(),
                    });
                }
                // The default picture is the first frame when its control comes before it.
                b"IDAT" => {
                    if controls.len() == 1 {
                        controls[0].data.extend_from_slice(chunk.data);
                    }
                }
                b"fdAT" if chunk.data.len() >= 4 => {
                    if let Some(control) = controls.last_mut() {
                        control.data.extend_from_slice(&chunk.data[4..]);
                    }
                }
                _ => {}
            }
        }
    }
    if controls.is_empty() {
        let image = picture(&header, &colours, &data_of(&chunks)?, limits)?;
        return Ok(vec![Frame { image, delay_ms: 0 }]);
    }
    let layout = layout(&header, &colours);
    let pixel = layout.bytes_per_pixel();
    let mut canvas = Image::blank(header.width, header.height, layout, limits)?;
    let mut total = 0usize;
    let mut out = Vec::new();
    for control in controls {
        let inside = control
            .x
            .checked_add(control.width)
            .is_some_and(|r| r <= header.width)
            && control
                .y
                .checked_add(control.height)
                .is_some_and(|b| b <= header.height);
        if !inside || control.width == 0 || control.height == 0 {
            return Err(Error::format("an animation frame outside the picture"));
        }
        total = total.saturating_add(canvas.data.len());
        if total > limits.max_bytes {
            return Err(Error::limit());
        }
        let part = picture(
            &Header {
                width: control.width,
                height: control.height,
                ..header
            },
            &colours,
            &control.data,
            limits,
        )?;
        let saved = (control.dispose == 2).then(|| canvas.data.clone());
        for y in 0..control.height {
            for x in 0..control.width {
                let target = ((control.y + y) * header.width + control.x + x) * pixel;
                let source = (y * control.width + x) * pixel;
                let new = &part.data[source..source + pixel];
                if control.blend == 1 && layout.has_alpha() {
                    over(
                        &mut canvas.data[target..target + pixel],
                        new,
                        layout.depth(),
                    );
                } else {
                    canvas.data[target..target + pixel].copy_from_slice(new);
                }
            }
        }
        out.push(Frame {
            image: canvas.clone(),
            delay_ms: control.delay_ms,
        });
        if let Some(saved) = saved {
            canvas.data = saved;
        } else if control.dispose == 1 {
            for y in 0..control.height {
                let start = ((control.y + y) * header.width + control.x) * pixel;
                canvas.data[start..start + control.width * pixel].fill(0);
            }
        }
    }
    Ok(out)
}

/// Puts `new` over `old`, both with alpha.
fn over(old: &mut [u8], new: &[u8], depth: usize) {
    let max: u64 = if depth == 1 { 255 } else { 65_535 };
    let get = |p: &[u8], c: usize| {
        if depth == 1 {
            u64::from(p[c])
        } else {
            u64::from(u16::from_be_bytes([p[c * 2], p[c * 2 + 1]]))
        }
    };
    let channels = new.len() / depth;
    let a = get(new, channels - 1);
    let below = get(old, channels - 1) * (max - a) / max;
    let total = a + below;
    for c in 0..channels {
        let value = if c == channels - 1 {
            total
        } else {
            (get(new, c) * a + get(old, c) * below + total / 2)
                .checked_div(total)
                .unwrap_or(0)
        };
        if depth == 1 {
            old[c] = value as u8;
        } else {
            old[c * 2..c * 2 + 2].copy_from_slice(&(value as u16).to_be_bytes());
        }
    }
}

fn latin1(data: &[u8]) -> String {
    data.iter().map(|&b| char::from(b)).collect()
}

pub fn metadata(data: &[u8], limits: &Limits, out: &mut Metadata) -> Result<(), Error> {
    let room = limits.max_bytes.min(16 << 20);
    let mut used = 0usize;
    for chunk in chunks(data)?.iter().filter(|c| c.checked) {
        let d = chunk.data;
        match &chunk.kind {
            b"gAMA" if d.len() == 4 => out.gamma = f64::from(be32(d, 0)) / 100_000.0,
            b"sRGB" if d.len() == 1 => out.srgb_intent = i32::from(d[0]),
            b"pHYs" if d.len() == 9 && d[8] == 1 => {
                out.dpi_x = (f64::from(be32(d, 0)) * 0.0254 * 100.0).round() / 100.0;
                out.dpi_y = (f64::from(be32(d, 4)) * 0.0254 * 100.0).round() / 100.0;
            }
            b"iCCP" => {
                let Some(end) = d.iter().position(|&b| b == 0) else {
                    continue;
                };
                let Some(packed) = d.get(end + 2..) else {
                    continue;
                };
                if let Ok(profile) = inflate_zlib(packed, room as u64) {
                    out.icc_name = latin1(&d[..end]);
                    out.icc = profile;
                }
            }
            b"tEXt" | b"zTXt" | b"iTXt" => {
                let Some(end) = d.iter().position(|&b| b == 0) else {
                    continue;
                };
                let key = latin1(&d[..end]);
                let rest = &d[end + 1..];
                let value = match &chunk.kind {
                    b"tEXt" => latin1(rest),
                    b"zTXt" => match rest.get(1..).map(|p| inflate_zlib(p, room as u64)) {
                        Some(Ok(text)) => latin1(&text),
                        _ => continue,
                    },
                    _ => {
                        let Some((&compressed, rest)) = rest.split_first() else {
                            continue;
                        };
                        // Method, language tag and translated keyword precede the text.
                        let mut parts = rest.get(1..).unwrap_or(&[]).splitn(3, |&b| b == 0);
                        let text = parts.nth(2).unwrap_or(&[]);
                        if compressed == 1 {
                            match inflate_zlib(text, room as u64) {
                                Ok(text) => String::from_utf8_lossy(&text).into_owned(),
                                Err(_) => continue,
                            }
                        } else {
                            String::from_utf8_lossy(text).into_owned()
                        }
                    }
                };
                used = used.saturating_add(key.len() + value.len());
                if used > room || out.text.len() >= 1000 {
                    return Err(Error::limit());
                }
                out.text.push((key, value));
            }
            _ => {}
        }
    }
    Ok(())
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let sum = crc32(&out[start..]);
    out.extend_from_slice(&sum.to_be_bytes());
}

/// Each row is written with the filter whose output has the smallest sum of magnitudes.
pub fn encode(image: &Image, level: u32) -> Result<Vec<u8>, Error> {
    let layout = image.layout;
    let colour = match layout {
        Layout::Gray8 | Layout::Gray16 => 0,
        Layout::Rgb8 | Layout::Rgb16 => 2,
        Layout::GrayA8 | Layout::GrayA16 => 4,
        Layout::Rgba8 | Layout::Rgba16 => 6,
        Layout::Cmyk8 => return Err(Error::argument("PNG has no CMYK; convert the image first")),
    };
    if image.width > 1 << 30 || image.height > 1 << 30 {
        return Err(Error::limit());
    }
    let step = layout.bytes_per_pixel();
    let stride = image.width * step;
    let mut filtered = Vec::with_capacity((stride + 1) * image.height);
    let mut before = vec![0u8; stride];
    let mut trial = vec![0u8; stride];
    let mut best = vec![0u8; stride];
    for row in image.data.chunks_exact(stride) {
        let mut chosen = (u64::MAX, 0u8);
        for filter in 0..5u8 {
            for i in 0..stride {
                let left = if i >= step { row[i - step] } else { 0 };
                let corner = if i >= step { before[i - step] } else { 0 };
                let guess = match filter {
                    0 => 0,
                    1 => left,
                    2 => before[i],
                    3 => ((u16::from(left) + u16::from(before[i])) / 2) as u8,
                    _ => paeth(left, before[i], corner),
                };
                trial[i] = row[i].wrapping_sub(guess);
            }
            let cost = trial
                .iter()
                .map(|&b| u64::from((b as i8).unsigned_abs()))
                .sum();
            if cost < chosen.0 {
                chosen = (cost, filter);
                std::mem::swap(&mut best, &mut trial);
            }
        }
        filtered.push(chosen.1);
        filtered.extend_from_slice(&best);
        before.copy_from_slice(row);
    }
    let mut out = SIGNATURE.to_vec();
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(image.width as u32).to_be_bytes());
    header.extend_from_slice(&(image.height as u32).to_be_bytes());
    header.extend_from_slice(&[(layout.depth() * 8) as u8, colour, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib_compress(&filtered, level.min(9)));
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}
