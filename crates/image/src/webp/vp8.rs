//! WebP's lossy coding: a VP8 key frame (RFC 6386), shown as libwebp shows it.

use super::tables::{AC_Q, COEFF_DEFAULT, COEFF_UPDATE, DC_Q, KF_BMODE};
use crate::{Error, Image, Layout, Limits};

fn short() -> Error {
    Error::format("the WebP lossy data is cut short")
}

/// The boolean entropy decoder. Past the end it reads zeros.
struct Bools<'a> {
    data: &'a [u8],
    at: usize,
    value: u32,
    range: u32,
    count: u32,
}

impl<'a> Bools<'a> {
    fn new(data: &'a [u8]) -> Bools<'a> {
        let byte = |i: usize| u32::from(data.get(i).copied().unwrap_or(0));
        Bools {
            data,
            at: 2,
            value: byte(0) << 8 | byte(1),
            range: 255,
            count: 0,
        }
    }

    fn read(&mut self, probability: u8) -> bool {
        let split = 1 + (((self.range - 1) * u32::from(probability)) >> 8);
        let big = split << 8;
        let bit = self.value >= big;
        if bit {
            self.range -= split;
            self.value -= big;
        } else {
            self.range = split;
        }
        while self.range < 128 {
            self.value <<= 1;
            self.range <<= 1;
            self.count += 1;
            if self.count == 8 {
                self.count = 0;
                self.value |= u32::from(self.data.get(self.at).copied().unwrap_or(0));
                self.at += 1;
            }
        }
        bit
    }

    fn flag(&mut self) -> bool {
        self.read(128)
    }

    fn literal(&mut self, bits: u32) -> u32 {
        (0..bits).fold(0, |v, _| v << 1 | u32::from(self.flag()))
    }

    /// A flag, and when it is set a magnitude and a sign.
    fn optional(&mut self, bits: u32) -> i32 {
        if !self.flag() {
            return 0;
        }
        let v = self.literal(bits) as i32;
        if self.flag() {
            -v
        } else {
            v
        }
    }
}

// Prediction modes. The first four are both 16x16 modes and subblock modes.
const DC: u8 = 0;
const TM: u8 = 1;
const VE: u8 = 2;
const HE: u8 = 3;
const LD: u8 = 4;
const RD: u8 = 5;
const VR: u8 = 6;
const VL: u8 = 7;
const HD: u8 = 8;
const HU: u8 = 9;

const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const BANDS: [usize; 16] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7];
const CATEGORIES: [&[u8]; 4] = [
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];

fn submode(bools: &mut Bools<'_>, p: &[u8]) -> u8 {
    if !bools.read(p[0]) {
        DC
    } else if !bools.read(p[1]) {
        TM
    } else if !bools.read(p[2]) {
        VE
    } else if !bools.read(p[3]) {
        if !bools.read(p[4]) {
            HE
        } else if !bools.read(p[5]) {
            RD
        } else {
            VR
        }
    } else if !bools.read(p[6]) {
        LD
    } else if !bools.read(p[7]) {
        VL
    } else if !bools.read(p[8]) {
        HD
    } else {
        HU
    }
}

/// The coefficients of one block from `first`, dequantised into `out`. True when any token but
/// the end was read.
fn coefficients(
    bools: &mut Bools<'_>,
    probabilities: &[u8],
    kind: usize,
    context: usize,
    first: usize,
    dequant: [i32; 2],
    out: &mut [i32],
) -> bool {
    let table = |i: usize, context: usize| {
        let at = ((kind * 8 + BANDS[i]) * 3 + context) * 11;
        &probabilities[at..at + 11]
    };
    let mut i = first;
    let mut p = table(i, context);
    while i < 16 {
        if !bools.read(p[0]) {
            return i > first;
        }
        while !bools.read(p[1]) {
            i += 1;
            if i == 16 {
                return true;
            }
            p = table(i, 0);
        }
        let (value, next) = if !bools.read(p[2]) {
            (1, 1)
        } else {
            let value = if !bools.read(p[3]) {
                if !bools.read(p[4]) {
                    2
                } else {
                    3 + i32::from(bools.read(p[5]))
                }
            } else if !bools.read(p[6]) {
                if !bools.read(p[7]) {
                    5 + i32::from(bools.read(159))
                } else {
                    let high = i32::from(bools.read(165));
                    7 + 2 * high + i32::from(bools.read(145))
                }
            } else {
                let one = usize::from(bools.read(p[8]));
                let zero = usize::from(bools.read(p[9 + one]));
                let category = 2 * one + zero;
                let extra = CATEGORIES[category]
                    .iter()
                    .fold(0, |v, &q| v * 2 + i32::from(bools.read(q)));
                extra + 3 + (8 << category)
            };
            (value, 2)
        };
        let signed = if bools.flag() { -value } else { value };
        // Coefficients are 16 bits, as libwebp keeps them.
        out[ZIGZAG[i]] = i32::from(signed.wrapping_mul(dequant[usize::from(i > 0)]) as i16);
        i += 1;
        if i < 16 {
            p = table(i, next);
        }
    }
    true
}

fn inverse_transform(input: &[i32], plane: &mut [u8], at: usize, stride: usize) {
    // sqrt(2)·cos(pi/8) - 1 and sqrt(2)·sin(pi/8), in 16-bit fractions.
    let cos = |v: i32| v + ((i64::from(v) * 20_091) >> 16) as i32;
    let sin = |v: i32| ((i64::from(v) * 35_468) >> 16) as i32;
    let butterfly = |a: i32, b: i32, c: i32, d: i32| {
        let (e, f) = (a + c, a - c);
        let g = sin(b) - cos(d);
        let h = cos(b) + sin(d);
        [e + h, f + g, f - g, e - h]
    };
    let mut middle = [0i32; 16];
    for x in 0..4 {
        let column = butterfly(input[x], input[x + 4], input[x + 8], input[x + 12]);
        for (y, v) in column.into_iter().enumerate() {
            middle[y * 4 + x] = v;
        }
    }
    for y in 0..4 {
        let row = &middle[y * 4..y * 4 + 4];
        let out = butterfly(row[0], row[1], row[2], row[3]);
        for (x, v) in out.into_iter().enumerate() {
            let pixel = &mut plane[at + y * stride + x];
            *pixel = (i32::from(*pixel) + ((v + 4) >> 3)).clamp(0, 255) as u8;
        }
    }
}

/// The second-order transform of the sixteen DC values, into every sixteenth slot of `out`.
fn inverse_walsh(input: &[i32; 16], out: &mut [i32]) {
    let mut middle = [0i32; 16];
    for x in 0..4 {
        let a = input[x] + input[x + 12];
        let b = input[x + 4] + input[x + 8];
        let c = input[x + 4] - input[x + 8];
        let d = input[x] - input[x + 12];
        middle[x] = a + b;
        middle[x + 4] = c + d;
        middle[x + 8] = a - b;
        middle[x + 12] = d - c;
    }
    for y in 0..4 {
        let row = &middle[y * 4..y * 4 + 4];
        let a = row[0] + row[3];
        let b = row[1] + row[2];
        let c = row[1] - row[2];
        let d = row[0] - row[3];
        for (x, v) in [a + b, c + d, a - b, d - c].into_iter().enumerate() {
            out[(y * 4 + x) * 16] = i32::from(((v + 3) >> 3) as i16);
        }
    }
}

/// A plane of whole macroblocks with a row above, a column to the left and four to the right.
struct Plane {
    data: Vec<u8>,
    stride: usize,
}

impl Plane {
    fn new(width: usize, height: usize) -> Plane {
        let stride = width + 5;
        let mut data = vec![0; stride * (height + 1)];
        data[..stride].fill(127);
        for y in 1..=height {
            data[y * stride] = 129;
        }
        Plane { data, stride }
    }

    /// Where pixel (x, y) is.
    fn at(&self, x: usize, y: usize) -> usize {
        (y + 1) * self.stride + x + 1
    }

    /// Whole-block prediction of a `size` square at (x, y).
    fn predict(&mut self, mode: u8, x: usize, y: usize, size: usize) {
        let at = self.at(x, y);
        let stride = self.stride;
        let above = at - stride;
        match mode {
            DC => {
                let mut sum = 0u32;
                let mut shift = size.trailing_zeros();
                if y > 0 {
                    sum += self.data[above..above + size]
                        .iter()
                        .map(|&v| u32::from(v))
                        .sum::<u32>();
                }
                if x > 0 {
                    sum += (0..size)
                        .map(|r| u32::from(self.data[at + r * stride - 1]))
                        .sum::<u32>();
                }
                if x > 0 && y > 0 {
                    shift += 1;
                }
                let value = if x > 0 || y > 0 {
                    ((sum + (1 << shift >> 1)) >> shift) as u8
                } else {
                    128
                };
                for r in 0..size {
                    self.data[at + r * stride..][..size].fill(value);
                }
            }
            VE => {
                for r in 0..size {
                    self.data.copy_within(above..above + size, at + r * stride);
                }
            }
            HE => {
                for r in 0..size {
                    let value = self.data[at + r * stride - 1];
                    self.data[at + r * stride..][..size].fill(value);
                }
            }
            _ => {
                let corner = i32::from(self.data[above - 1]);
                for r in 0..size {
                    let left = i32::from(self.data[at + r * stride - 1]);
                    for c in 0..size {
                        let value = left + i32::from(self.data[above + c]) - corner;
                        self.data[at + r * stride + c] = value.clamp(0, 255) as u8;
                    }
                }
            }
        }
    }

    /// Prediction of the 4x4 subblock at (x, y), whose four pixels above and to the right are
    /// `right`.
    fn predict_small(&mut self, mode: u8, x: usize, y: usize, right: [u8; 4]) {
        let at = self.at(x, y);
        let stride = self.stride;
        let d = |i: usize| u32::from(self.data[i]);
        let a: [u32; 8] = std::array::from_fn(|i| {
            if i < 4 {
                d(at - stride + i)
            } else {
                u32::from(right[i - 4])
            }
        });
        let l: [u32; 4] = std::array::from_fn(|i| d(at + i * stride - 1));
        let p = d(at - stride - 1);
        // The edge from the bottom left, round the corner, to the top right.
        let e = [l[3], l[2], l[1], l[0], p, a[0], a[1], a[2], a[3]];
        let two = |x: u32, y: u32| (x + y + 1) >> 1;
        let three = |x: u32, y: u32, z: u32| (x + 2 * y + z + 2) >> 2;
        let e2 = |i: usize| two(e[i], e[i + 1]);
        let e3 = |i: usize| three(e[i - 1], e[i], e[i + 1]);
        let a2 = |i: usize| two(a[i], a[i + 1]);
        let a3 = |i: usize| three(a[i - 1], a[i], a[i + 1]);
        // Rows of the block.
        let block: [[u32; 4]; 4] = match mode {
            DC => {
                let sum: u32 = a[..4].iter().chain(&l).sum();
                [[(sum + 4) >> 3; 4]; 4]
            }
            TM => std::array::from_fn(|r| {
                std::array::from_fn(|c| (l[r] as i32 + a[c] as i32 - p as i32).clamp(0, 255) as u32)
            }),
            VE => {
                let row = [three(p, a[0], a[1]), a3(1), a3(2), a3(3)];
                [row; 4]
            }
            HE => [
                [three(p, l[0], l[1]); 4],
                [three(l[0], l[1], l[2]); 4],
                [three(l[1], l[2], l[3]); 4],
                [three(l[2], l[3], l[3]); 4],
            ],
            LD => std::array::from_fn(|r| {
                std::array::from_fn(|c| {
                    let s = r + c;
                    if s < 6 {
                        a3(s + 1)
                    } else {
                        three(a[6], a[7], a[7])
                    }
                })
            }),
            RD => std::array::from_fn(|r| std::array::from_fn(|c| e3(4 - r + c))),
            VR => [
                [e2(4), e2(5), e2(6), e2(7)],
                [e3(4), e3(5), e3(6), e3(7)],
                [e3(3), e2(4), e2(5), e2(6)],
                [e3(2), e3(4), e3(5), e3(6)],
            ],
            VL => [
                [a2(0), a2(1), a2(2), a2(3)],
                [a3(1), a3(2), a3(3), a3(4)],
                [a2(1), a2(2), a2(3), a3(5)],
                [a3(2), a3(3), a3(4), a3(6)],
            ],
            HD => [
                [e2(3), e3(4), e3(5), e3(6)],
                [e2(2), e3(3), e2(3), e3(4)],
                [e2(1), e3(2), e2(2), e3(3)],
                [e2(0), e3(1), e2(1), e3(2)],
            ],
            _ => {
                let (l01, l12, l23) = (two(l[0], l[1]), two(l[1], l[2]), two(l[2], l[3]));
                let (m1, m2) = (three(l[0], l[1], l[2]), three(l[1], l[2], l[3]));
                let m3 = three(l[2], l[3], l[3]);
                [
                    [l01, m1, l12, m2],
                    [l12, m2, l23, m3],
                    [l23, m3, l[3], l[3]],
                    [l[3]; 4],
                ]
            }
        };
        for (r, row) in block.iter().enumerate() {
            for (c, &v) in row.iter().enumerate() {
                self.data[at + r * stride + c] = v as u8;
            }
        }
    }
}

// The loop filter.

struct Strength {
    level: u8,
    interior: i32,
    threshold: i32,
    inner: bool,
}

fn signed(v: u8) -> i32 {
    i32::from(v) - 128
}

fn clamp(v: i32) -> i32 {
    v.clamp(-128, 127)
}

fn unsigned(v: i32) -> u8 {
    (clamp(v) + 128) as u8
}

/// Adjusts the two pixels at the edge; returns what was taken from the far one.
fn common_adjust(data: &mut [u8], at: usize, step: usize, outer: bool) -> i32 {
    let p1 = signed(data[at - 2 * step]);
    let p0 = signed(data[at - step]);
    let q0 = signed(data[at]);
    let q1 = signed(data[at + step]);
    let a = clamp(if outer { clamp(p1 - q1) } else { 0 } + 3 * (q0 - p0));
    let b = clamp(a + 3) >> 3;
    let a = clamp(a + 4) >> 3;
    data[at] = unsigned(q0 - a);
    data[at - step] = unsigned(p0 + b);
    a
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    Simple,
    Macroblock,
    Subblock,
}

/// Filters `length` segments across an edge: `at` is the first pixel after it, `step` crosses
/// it and `along` follows it.
fn edge(
    data: &mut [u8],
    at: usize,
    step: usize,
    along: usize,
    length: usize,
    kind: Filter,
    s: &Strength,
) {
    let level = i32::from(s.level);
    let limit = if kind == Filter::Subblock || kind == Filter::Simple && s.inner {
        level * 2 + s.interior
    } else {
        (level + 2) * 2 + s.interior
    };
    for i in 0..length {
        let at = at + i * along;
        let get = |k: isize| i32::from(data[(at as isize + k * step as isize) as usize]);
        let (p1, p0, q0, q1) = (get(-2), get(-1), get(0), get(1));
        if (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 > limit {
            continue;
        }
        if kind == Filter::Simple {
            common_adjust(data, at, step, true);
            continue;
        }
        let (p3, p2, q2, q3) = (get(-4), get(-3), get(2), get(3));
        let within = |a: i32, b: i32| (a - b).abs() <= s.interior;
        if !(within(p3, p2)
            && within(p2, p1)
            && within(p1, p0)
            && within(q3, q2)
            && within(q2, q1)
            && within(q1, q0))
        {
            continue;
        }
        let varies = (p1 - p0).abs() > s.threshold || (q1 - q0).abs() > s.threshold;
        if kind == Filter::Subblock {
            let a = (common_adjust(data, at, step, varies) + 1) >> 1;
            if !varies {
                data[at + step] = unsigned(q1 - 128 - a);
                data[at - 2 * step] = unsigned(p1 - 128 + a);
            }
        } else if varies {
            common_adjust(data, at, step, true);
        } else {
            let w = clamp(clamp(p1 - q1) + 3 * (q0 - p0));
            for (k, weight) in [27, 18, 9].into_iter().enumerate() {
                let a = clamp((weight * w + 63) >> 7);
                let near = at - (k + 1) * step;
                let far = at + k * step;
                data[far] = unsigned(signed(data[far]) - a);
                data[near] = unsigned(signed(data[near]) + a);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Block {
    segment: u8,
    skip: bool,
    mode: u8,
    /// Whether the luma is predicted subblock by subblock.
    small: bool,
    modes: [u8; 16],
    chroma: u8,
}

struct Header {
    segments: bool,
    update_map: bool,
    absolute: bool,
    quantiser: [i32; 4],
    strength: [i32; 4],
    map_probabilities: [u8; 3],
    simple: bool,
    level: i32,
    sharpness: i32,
    reference_delta: i32,
    small_delta: i32,
}

/// The picture of a `VP8 ` chunk, in RGB.
pub(super) fn decode(data: &[u8], limits: &Limits) -> Result<Image, Error> {
    let start = data.get(..10).ok_or_else(short)?;
    let tag = u32::from(start[0]) | u32::from(start[1]) << 8 | u32::from(start[2]) << 16;
    if tag & 1 != 0 {
        return Err(Error::unsupported(
            "a VP8 stream that does not begin with a key frame",
        ));
    }
    if start[3..6] != [0x9D, 0x01, 0x2A] {
        return Err(Error::format("the WebP lossy start code is missing"));
    }
    let first = (tag >> 5) as usize;
    let width = usize::from(u16::from_le_bytes([start[6], start[7]]) & 0x3FFF);
    let height = usize::from(u16::from_le_bytes([start[8], start[9]]) & 0x3FFF);
    // The planes and the records of the macroblocks together.
    limits.size(width, height, 4)?;
    let (columns, rows) = (width.div_ceil(16), height.div_ceil(16));

    let body = &data[10..];
    let mut bools = Bools::new(body.get(..first).ok_or_else(short)?);
    bools.literal(2); // Colour space and clamping.
    let mut header = Header {
        segments: bools.flag(),
        update_map: false,
        absolute: false,
        quantiser: [0; 4],
        strength: [0; 4],
        map_probabilities: [255; 3],
        simple: false,
        level: 0,
        sharpness: 0,
        reference_delta: 0,
        small_delta: 0,
    };
    if header.segments {
        header.update_map = bools.flag();
        if bools.flag() {
            header.absolute = bools.flag();
            header.quantiser = std::array::from_fn(|_| bools.optional(7));
            header.strength = std::array::from_fn(|_| bools.optional(6));
        }
        if header.update_map {
            header.map_probabilities = std::array::from_fn(|_| {
                if bools.flag() {
                    bools.literal(8) as u8
                } else {
                    255
                }
            });
        }
    }
    header.simple = bools.flag();
    header.level = bools.literal(6) as i32;
    header.sharpness = bools.literal(3) as i32;
    if bools.flag() && bools.flag() {
        let reference: [i32; 4] = std::array::from_fn(|_| bools.optional(6));
        let mode: [i32; 4] = std::array::from_fn(|_| bools.optional(6));
        header.reference_delta = reference[0];
        header.small_delta = mode[0];
    }
    let partition_count = 1usize << bools.literal(2);

    let mut rest = body.get(first..).ok_or_else(short)?;
    let sizes = rest.get(..(partition_count - 1) * 3).ok_or_else(short)?;
    rest = &rest[sizes.len()..];
    let mut partitions = Vec::with_capacity(partition_count);
    for size in sizes.chunks_exact(3) {
        let size = usize::from(size[0]) | usize::from(size[1]) << 8 | usize::from(size[2]) << 16;
        let size = size.min(rest.len());
        partitions.push(Bools::new(&rest[..size]));
        rest = &rest[size..];
    }
    partitions.push(Bools::new(rest));

    let base = bools.literal(7) as i32;
    let deltas: [i32; 5] = std::array::from_fn(|_| bools.optional(4));
    bools.flag(); // Whether the probabilities carry to the next frame.
    let mut probabilities = COEFF_DEFAULT;
    for (p, &update) in probabilities.iter_mut().zip(&COEFF_UPDATE) {
        if bools.read(update) {
            *p = bools.literal(8) as u8;
        }
    }
    let skip_probability = bools.flag().then(|| bools.literal(8) as u8);

    let dequant: [[[i32; 2]; 3]; 4] = std::array::from_fn(|s| {
        let q = match (header.segments, header.absolute) {
            (false, _) => base,
            (true, true) => header.quantiser[s],
            (true, false) => base + header.quantiser[s],
        };
        let dc = |delta: i32| i32::from(DC_Q[(q + delta).clamp(0, 127) as usize]);
        let ac = |delta: i32| i32::from(AC_Q[(q + delta).clamp(0, 127) as usize]);
        [
            [dc(deltas[0]), ac(0)],
            [dc(deltas[1]) * 2, (ac(deltas[2]) * 155 / 100).max(8)],
            [dc(deltas[3]).min(132), ac(deltas[4])],
        ]
    });

    let mut luma = Plane::new(columns * 16, rows * 16);
    let mut chroma = [
        Plane::new(columns * 8, rows * 8),
        Plane::new(columns * 8, rows * 8),
    ];
    let mut blocks: Vec<Block> = Vec::with_capacity(columns * rows);
    // The subblock modes and the non-zero flags along the row above and the column to the left.
    let mut above_modes = vec![DC; columns * 4];
    let mut above_nonzero = vec![[false; 9]; columns];
    let mut coefficient = [0i32; 24 * 16];
    for row in 0..rows {
        let mut left_modes = [DC; 4];
        let mut left_nonzero = [false; 9];
        for column in 0..columns {
            let mut block = Block::default();
            if header.update_map {
                let p = header.map_probabilities;
                block.segment = if !bools.read(p[0]) {
                    u8::from(bools.read(p[1]))
                } else {
                    2 + u8::from(bools.read(p[2]))
                };
            }
            block.skip = skip_probability.is_some_and(|p| bools.read(p));
            block.small = !bools.read(145);
            if block.small {
                for (y, left_mode) in left_modes.iter_mut().enumerate() {
                    for x in 0..4 {
                        let above = usize::from(above_modes[column * 4 + x]);
                        let left = usize::from(*left_mode);
                        let p = &KF_BMODE[(above * 10 + left) * 9..][..9];
                        let mode = submode(&mut bools, p);
                        block.modes[y * 4 + x] = mode;
                        above_modes[column * 4 + x] = mode;
                        *left_mode = mode;
                    }
                }
            } else {
                block.mode = if !bools.read(156) {
                    if !bools.read(163) {
                        DC
                    } else {
                        VE
                    }
                } else if !bools.read(128) {
                    HE
                } else {
                    TM
                };
                above_modes[column * 4..column * 4 + 4].fill(block.mode);
                left_modes = [block.mode; 4];
            }
            block.chroma = if !bools.read(142) {
                DC
            } else if !bools.read(114) {
                VE
            } else if !bools.read(183) {
                HE
            } else {
                TM
            };

            coefficient.fill(0);
            let above = &mut above_nonzero[column];
            let left = &mut left_nonzero;
            let mut any = false;
            if block.skip {
                above[..8].fill(false);
                left[..8].fill(false);
                if !block.small {
                    above[8] = false;
                    left[8] = false;
                }
            } else {
                let tokens = &mut partitions[row % partition_count];
                let q = &dequant[usize::from(block.segment)];
                let (mut kind, mut start) = (3, 0);
                if !block.small {
                    let mut second = [0i32; 16];
                    let context = usize::from(above[8]) + usize::from(left[8]);
                    let found =
                        coefficients(tokens, &probabilities, 1, context, 0, q[1], &mut second);
                    above[8] = found;
                    left[8] = found;
                    any |= found;
                    inverse_walsh(&second, &mut coefficient[..256]);
                    (kind, start) = (0, 1);
                }
                for i in 0..24 {
                    // Four columns of luma, then two of each chroma.
                    let (x, y, q) = if i < 16 {
                        (i % 4, i / 4, q[0])
                    } else {
                        let j = i - 16;
                        (4 + j / 4 * 2 + j % 2, 4 + j / 4 * 2 + j % 4 / 2, q[2])
                    };
                    let (kind, start) = if i < 16 { (kind, start) } else { (2, 0) };
                    let context = usize::from(above[x]) + usize::from(left[y]);
                    let found = coefficients(
                        tokens,
                        &probabilities,
                        kind,
                        context,
                        start,
                        q,
                        &mut coefficient[i * 16..i * 16 + 16],
                    );
                    above[x] = found;
                    left[y] = found;
                    any |= found;
                }
            }
            // A block with nothing coded needs no filtering inside it.
            block.skip = !any;

            let (x, y) = (column * 16, row * 16);
            if block.small {
                // The pixels above and to the right of the macroblock serve its whole right
                // column.
                let far = luma.at(x, y) - luma.stride + 16;
                let right: [u8; 4] = if row == 0 {
                    [127; 4]
                } else if column + 1 == columns {
                    [luma.data[far - 1]; 4]
                } else {
                    std::array::from_fn(|i| luma.data[far + i])
                };
                for i in 0..16 {
                    let (bx, by) = (x + i % 4 * 4, y + i / 4 * 4);
                    let above_right: [u8; 4] = if i % 4 == 3 {
                        right
                    } else if i < 4 && row == 0 {
                        [127; 4]
                    } else {
                        let from = luma.at(bx, by) - luma.stride + 4;
                        std::array::from_fn(|k| luma.data[from + k])
                    };
                    luma.predict_small(block.modes[i], bx, by, above_right);
                    let at = luma.at(bx, by);
                    inverse_transform(&coefficient[i * 16..], &mut luma.data, at, luma.stride);
                }
            } else {
                luma.predict(block.mode, x, y, 16);
                for i in 0..16 {
                    let at = luma.at(x + i % 4 * 4, y + i / 4 * 4);
                    inverse_transform(&coefficient[i * 16..], &mut luma.data, at, luma.stride);
                }
            }
            for (p, plane) in chroma.iter_mut().enumerate() {
                plane.predict(block.chroma, column * 8, row * 8, 8);
                for i in 0..4 {
                    let at = plane.at(column * 8 + i % 2 * 4, row * 8 + i / 2 * 4);
                    let from = (16 + p * 4 + i) * 16;
                    inverse_transform(&coefficient[from..], &mut plane.data, at, plane.stride);
                }
            }
            blocks.push(block);
        }
    }

    if header.level > 0 {
        for (n, block) in blocks.iter().enumerate() {
            let (column, row) = (n % columns, n / columns);
            let mut level = header.level;
            if header.segments {
                let own = header.strength[usize::from(block.segment)];
                level = if header.absolute { own } else { level + own };
            }
            level += header.reference_delta;
            if block.small {
                level += header.small_delta;
            }
            let level = level.clamp(0, 63);
            if level == 0 {
                continue;
            }
            let mut interior = level;
            if header.sharpness > 0 {
                interior >>= if header.sharpness > 4 { 2 } else { 1 };
                interior = interior.min(9 - header.sharpness);
            }
            let mut s = Strength {
                level: level as u8,
                interior: interior.max(1),
                threshold: i32::from(level >= 40) + i32::from(level >= 15),
                inner: false,
            };
            let inner = block.small || !block.skip;
            let kind = |k| if header.simple { Filter::Simple } else { k };
            let planes = if header.simple { 1 } else { 3 };
            for (across, first) in [(true, column > 0), (false, row > 0)] {
                for p in 0..planes {
                    let (plane, size) = match p {
                        0 => (&mut luma, 16),
                        _ => (&mut chroma[p - 1], 8),
                    };
                    let at = plane.at(column * size, row * size);
                    let stride = plane.stride;
                    let (step, along) = if across { (1, stride) } else { (stride, 1) };
                    if first {
                        s.inner = false;
                        let k = kind(Filter::Macroblock);
                        edge(&mut plane.data, at, step, along, size, k, &s);
                    }
                    if inner {
                        s.inner = true;
                        for offset in (4..size).step_by(4) {
                            let k = kind(Filter::Subblock);
                            edge(
                                &mut plane.data,
                                at + offset * step,
                                step,
                                along,
                                size,
                                k,
                                &s,
                            );
                        }
                    }
                }
            }
        }
    }
    to_rgb(&luma, &chroma, width, height, limits)
}

/// One row of chroma for each row of the picture, as libwebp's "fancy" upsampling makes it.
fn upsampled(plane: &Plane, width: usize, near: usize, far: usize, out: &mut [u32]) {
    let half = width.div_ceil(2);
    let at = |y: usize, x: usize| u32::from(plane.data[plane.at(x, y)]);
    out[0] = (3 * at(near, 0) + at(far, 0) + 2) >> 2;
    for x in 1..=(width - 1) / 2 {
        let (tl, l, t, c) = (at(near, x - 1), at(far, x - 1), at(near, x), at(far, x));
        let sum = tl + t + l + c + 8;
        // The diagonals, as they lie seen from the near row.
        let main = (sum + 2 * (t + l)) >> 3;
        let other = (sum + 2 * (tl + c)) >> 3;
        out[2 * x - 1] = (main + tl) >> 1;
        out[2 * x] = (other + t) >> 1;
    }
    if width.is_multiple_of(2) {
        out[width - 1] = (3 * at(near, half - 1) + at(far, half - 1) + 2) >> 2;
    }
}

fn to_rgb(
    luma: &Plane,
    chroma: &[Plane; 2],
    width: usize,
    height: usize,
    limits: &Limits,
) -> Result<Image, Error> {
    let mut image = Image::blank(width, height, Layout::Rgb8, limits)?;
    let mut u = vec![0u32; width];
    let mut v = vec![0u32; width];
    let last = height.div_ceil(2) - 1;
    for (y, out) in image.data.chunks_exact_mut(width * 3).enumerate() {
        // Each row lies a quarter of the way from its nearer row of chroma to the next.
        let near = y / 2;
        let far = if y % 2 == 1 {
            (near + 1).min(last)
        } else {
            near.saturating_sub(1)
        };
        upsampled(&chroma[0], width, near, far, &mut u);
        upsampled(&chroma[1], width, near, far, &mut v);
        let row = &luma.data[luma.at(0, y)..][..width];
        for (x, pixel) in out.chunks_exact_mut(3).enumerate() {
            let scaled = |a: u32, k: i32| (a as i32 * k) >> 8;
            let luminance = scaled(u32::from(row[x]), 19_077);
            let clip = |value: i32| (value >> 6).clamp(0, 255) as u8;
            pixel[0] = clip(luminance + scaled(v[x], 26_149) - 14_234);
            pixel[1] = clip(luminance - scaled(u[x], 6_419) - scaled(v[x], 13_320) + 8_708);
            pixel[2] = clip(luminance + scaled(u[x], 33_050) - 17_685);
        }
    }
    Ok(image)
}
