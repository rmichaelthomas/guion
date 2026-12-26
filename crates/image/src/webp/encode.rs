//! A lossless (`VP8L`) WebP writer: the green channel taken from red and blue, each block of 16
//! by 16 pixels predicted the best of the fourteen ways, repeats as copies, and prefix codes
//! made for the picture.

use super::vp8l::{predicted, ORDER};
use crate::{Error, Image, Layout, Limits};
use guion_sort::ColdSort as _;

const BLOCK_BITS: u32 = 4;
const MAX_LENGTH: usize = 4096;
const MAX_DISTANCE: usize = (1 << 20) - 120;
const HASH_BITS: u32 = 15;

/// Bits from the low end of each byte.
#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Writer {
    fn put(&mut self, value: u32, bits: u32) {
        self.held |= u64::from(value) << self.count;
        self.count += bits;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.held as u8);
        }
        self.out
    }
}

/// The lengths of a prefix code for these counts, none longer than `limit`. At least two symbols
/// get a code, so the code is always a whole one.
fn lengths(counts: &[u32], limit: u8) -> Vec<u8> {
    let mut counts = counts.to_vec();
    let mut used = counts.iter().filter(|&&c| c > 0).count();
    for count in &mut counts {
        if used >= 2 {
            break;
        }
        if *count == 0 {
            *count = 1;
            used += 1;
        }
    }
    loop {
        // Huffman's joining of the two rarest, over sorted leaves and the queue of joins.
        let mut leaves: Vec<(u64, usize)> = counts
            .iter()
            .enumerate()
            .filter(|(_, &c)| c > 0)
            .map(|(i, &c)| (u64::from(c), i))
            .collect();
        leaves.cold_sort_unstable();
        let n = leaves.len();
        let mut weight: Vec<u64> = leaves.iter().map(|l| l.0).collect();
        let mut parent = vec![0usize; 2 * n - 1];
        let (mut leaf, mut join) = (0, n);
        while weight.len() < 2 * n - 1 {
            let mut sum = 0;
            for _ in 0..2 {
                let next = if leaf < n && (join >= weight.len() || weight[leaf] <= weight[join]) {
                    leaf += 1;
                    leaf - 1
                } else {
                    join += 1;
                    join - 1
                };
                sum += weight[next];
                parent[next] = weight.len();
            }
            weight.push(sum);
        }
        let mut depth = vec![0u8; 2 * n - 1];
        for node in (0..2 * n - 2).rev() {
            depth[node] = depth[parent[node]].saturating_add(1);
        }
        if depth[..n].iter().all(|&d| d <= limit) {
            let mut out = vec![0u8; counts.len()];
            for (&(_, symbol), &d) in leaves.iter().zip(&depth) {
                out[symbol] = d;
            }
            return out;
        }
        // Flatter counts give a shallower tree.
        for count in &mut counts {
            if *count > 0 {
                *count = *count / 2 + 1;
            }
        }
    }
}

/// Each symbol's code, its bits reversed to be written from the low end, and its length.
fn codes(lengths: &[u8]) -> Vec<(u16, u8)> {
    let mut count = [0u16; 16];
    for &l in lengths {
        count[usize::from(l)] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    for i in 1..16 {
        next[i] = (next[i - 1] + count[i - 1]) << 1;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                return (0, 0);
            }
            let code = next[usize::from(l)];
            next[usize::from(l)] += 1;
            (code.reverse_bits() >> (16 - l), l)
        })
        .collect()
}

fn put(writer: &mut Writer, codes: &[(u16, u8)], symbol: usize) {
    let (code, length) = codes[symbol];
    writer.put(u32::from(code), u32::from(length));
}

/// A code's lengths, themselves coded.
fn write_code(writer: &mut Writer, lengths_of: &[u8]) {
    // (symbol of the lengths' code, extra bits, how many)
    let mut said: Vec<(usize, u32, u32)> = Vec::new();
    let mut at = 0;
    while at < lengths_of.len() {
        let value = lengths_of[at];
        let mut run = 1;
        while lengths_of.get(at + run) == Some(&value) {
            run += 1;
        }
        at += run;
        if value == 0 {
            while run >= 11 {
                let n = run.min(138);
                said.push((18, n as u32 - 11, 7));
                run -= n;
            }
            if run >= 3 {
                said.push((17, run as u32 - 3, 3));
                run = 0;
            }
        } else {
            said.push((usize::from(value), 0, 0));
            run -= 1;
            while run >= 3 {
                let n = run.min(6);
                said.push((16, n as u32 - 3, 2));
                run -= n;
            }
        }
        for _ in 0..run {
            said.push((usize::from(value), 0, 0));
        }
    }
    let mut counts = [0u32; 19];
    for &(symbol, ..) in &said {
        counts[symbol] += 1;
    }
    let meta = lengths(&counts, 7);
    writer.put(0, 1); // not the short form
    writer.put(19 - 4, 4);
    for &symbol in &ORDER {
        writer.put(u32::from(meta[symbol]), 3);
    }
    writer.put(0, 1); // every symbol's length follows
    let meta = codes(&meta);
    for (symbol, extra, bits) in said {
        put(writer, &meta, symbol);
        writer.put(extra, bits);
    }
}

/// A length or distance as its symbol, extra bits and how many.
fn prefix(value: usize) -> (usize, u32, u32) {
    let v = value - 1;
    if v < 4 {
        return (v, 0, 0);
    }
    let high = v.ilog2();
    let second = v >> (high - 1) & 1;
    let bits = high - 1;
    (
        2 * high as usize + second,
        (v & ((1 << bits) - 1)) as u32,
        bits,
    )
}

enum Token {
    Literal(u32),
    Copy { length: usize, distance: usize },
}

fn tokens(pixels: &[u32], width: usize) -> Vec<Token> {
    let hash = |at: usize| {
        let pair = u64::from(pixels[at]) << 32 | u64::from(pixels[at + 1]);
        (pair.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - HASH_BITS)) as usize
    };
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut previous = vec![usize::MAX; pixels.len()];
    let mut out = Vec::new();
    let mut at = 0;
    let n = pixels.len();
    while at < n {
        let most = MAX_LENGTH.min(n - at);
        let (mut length, mut distance) = (0, 0);
        let mut consider = |from: usize| {
            let found = pixels[from..]
                .iter()
                .zip(&pixels[at..at + most])
                .take_while(|(a, b)| a == b)
                .count();
            if found > length {
                (length, distance) = (found, at - from);
            }
        };
        // The pixel above and the one before cost least to name.
        if at >= width {
            consider(at - width);
        }
        if at >= 1 {
            consider(at - 1);
        }
        if at + 1 < n {
            let mut from = head[hash(at)];
            for _ in 0..32 {
                if from == usize::MAX || at - from > MAX_DISTANCE {
                    break;
                }
                consider(from);
                from = previous[from];
            }
        }
        let step = if length >= 3 {
            out.push(Token::Copy { length, distance });
            length
        } else {
            out.push(Token::Literal(pixels[at]));
            1
        };
        let kept = (at + step).min(n.saturating_sub(1));
        for (i, before) in previous.iter_mut().enumerate().take(kept).skip(at) {
            let h = hash(i);
            *before = head[h];
            head[h] = i;
        }
        at += step;
    }
    out
}

/// The pixels of an image stream, after its transforms: no cache, one set of codes.
fn entropy_image(writer: &mut Writer, pixels: &[u32], width: usize, main: bool) {
    writer.put(0, 1); // no colour cache
    if main {
        writer.put(0, 1); // one set of codes
    }
    let tokens = tokens(pixels, width);
    let distance_code = |distance: usize| {
        if distance == width {
            1
        } else if distance == 1 {
            2
        } else {
            distance + 120
        }
    };
    let mut counts = [
        vec![0u32; 280],
        vec![0; 256],
        vec![0; 256],
        vec![0; 256],
        vec![0; 40],
    ];
    for token in &tokens {
        match *token {
            Token::Literal(p) => {
                let [a, r, g, b] = p.to_be_bytes().map(usize::from);
                for (channel, value) in [g, r, b, a].into_iter().enumerate() {
                    counts[channel][value] += 1;
                }
            }
            Token::Copy { length, distance } => {
                counts[0][256 + prefix(length).0] += 1;
                counts[4][prefix(distance_code(distance)).0] += 1;
            }
        }
    }
    let lengths: Vec<Vec<u8>> = counts.iter().map(|c| lengths(c, 15)).collect();
    for l in &lengths {
        write_code(writer, l);
    }
    let codes: Vec<Vec<(u16, u8)>> = lengths.iter().map(|l| codes(l)).collect();
    for token in tokens {
        match token {
            Token::Literal(p) => {
                let [a, r, g, b] = p.to_be_bytes().map(usize::from);
                for (channel, value) in [g, r, b, a].into_iter().enumerate() {
                    put(writer, &codes[channel], value);
                }
            }
            Token::Copy { length, distance } => {
                let (symbol, extra, bits) = prefix(length);
                put(writer, &codes[0], 256 + symbol);
                writer.put(extra, bits);
                let (symbol, extra, bits) = prefix(distance_code(distance));
                put(writer, &codes[4], symbol);
                writer.put(extra, bits);
            }
        }
    }
}

/// Each channel of `a` less that of `b`, around the circle.
fn minus(a: u32, b: u32) -> u32 {
    let [a, b] = [a.to_be_bytes(), b.to_be_bytes()];
    u32::from_be_bytes(std::array::from_fn(|i| a[i].wrapping_sub(b[i])))
}

/// How far from nothing what is left over is.
fn cost(left: u32) -> u64 {
    left.to_be_bytes()
        .into_iter()
        .map(|b| u64::from((b as i8).unsigned_abs()))
        .sum()
}

/// What is left of each pixel after predicting it, and each block's way of predicting.
fn predict(pixels: &[u32], width: usize, height: usize) -> (Vec<u32>, Vec<u32>) {
    let block = 1usize << BLOCK_BITS;
    let (across, down) = (width.div_ceil(block), height.div_ceil(block));
    let mut modes = vec![0u32; across * down];
    let mut left = vec![0u32; pixels.len()];
    let inner = |i: usize, mode: u32| {
        // At the right edge the pixel up and to the right is this row's first.
        let guess = predicted(
            mode,
            pixels[i - 1],
            pixels[i - width],
            pixels[i - width + 1],
            pixels[i - width - 1],
        );
        minus(pixels[i], guess)
    };
    for by in 0..down {
        for bx in 0..across {
            let places = || {
                (by * block..height.min((by + 1) * block)).flat_map(move |y| {
                    (bx * block..width.min((bx + 1) * block)).map(move |x| (x, y))
                })
            };
            let mode = (0..14u32)
                .min_by_key(|&mode| {
                    places()
                        .filter(|&(x, y)| x > 0 && y > 0)
                        .map(|(x, y)| cost(inner(y * width + x, mode)))
                        .sum::<u64>()
                })
                .unwrap_or(0);
            modes[by * across + bx] = 0xFF00_0000 | mode << 8;
            for (x, y) in places() {
                let i = y * width + x;
                left[i] = match (x, y) {
                    (0, 0) => minus(pixels[i], 0xFF00_0000),
                    (_, 0) => minus(pixels[i], pixels[i - 1]),
                    (0, _) => minus(pixels[i], pixels[i - width]),
                    _ => inner(i, mode),
                };
            }
        }
    }
    (left, modes)
}

/// The picture as a lossless WebP file. Its samples are written at 8 bits.
pub(crate) fn encode(image: &Image, limits: &Limits) -> Result<Vec<u8>, Error> {
    let (width, height) = (image.width, image.height);
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(Error::argument(
            "a WebP is from 1 to 16,384 pixels each way",
        ));
    }
    let rgba = crate::convert(image, Layout::Rgba8, limits)?;
    let mut alpha = false;
    let mut pixels: Vec<u32> = rgba
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            alpha |= a != 255;
            // Red and blue with green taken from them.
            u32::from_be_bytes([a, r.wrapping_sub(g), g, b.wrapping_sub(g)])
        })
        .collect();
    drop(rgba);
    let mut writer = Writer::default();
    writer.put(0x2F, 8);
    writer.put(width as u32 - 1, 14);
    writer.put(height as u32 - 1, 14);
    writer.put(u32::from(alpha), 1);
    writer.put(0, 3); // version
    writer.put(1, 1); // a transform: subtract green
    writer.put(2, 2);
    writer.put(1, 1); // a transform: prediction
    writer.put(0, 2);
    writer.put(BLOCK_BITS - 2, 3);
    let (left, modes) = predict(&pixels, width, height);
    pixels = left;
    entropy_image(&mut writer, &modes, width.div_ceil(1 << BLOCK_BITS), false);
    writer.put(0, 1); // no more transforms
    entropy_image(&mut writer, &pixels, width, true);
    let data = writer.finish();
    let padded = data.len() + data.len() % 2;
    let size = u32::try_from(12 + padded).map_err(|_| Error::limit())?;
    let mut out = Vec::with_capacity(20 + padded);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(b"WEBPVP8L");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out.resize(20 + padded, 0);
    Ok(out)
}
