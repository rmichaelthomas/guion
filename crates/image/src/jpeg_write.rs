//! A baseline JPEG encoder with libjpeg's quantisation tables and quality scale, its integer
//! forward transform (`jfdctint.c`) and the Huffman tables of the standard's annex K.

use crate::jpeg::ZIGZAG;
use crate::{Error, Image, Layout};

/// The tables of annex K, in natural order.
const LUMA: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

const DC_LUMA_COUNTS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHROMA_COUNTS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_SYMBOLS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA_COUNTS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_CHROMA_COUNTS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
const AC_LUMA_SYMBOLS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_CHROMA_SYMBOLS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// Symbol to (code, length).
fn codes(counts: &[u8; 16], symbols: &[u8]) -> [(u16, u8); 256] {
    let mut out = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut at = 0;
    for length in 1..=16u8 {
        for _ in 0..counts[usize::from(length) - 1] {
            out[usize::from(symbols[at])] = (code, length);
            code += 1;
            at += 1;
        }
        code <<= 1;
    }
    out
}

fn scaled(base: &[u16; 64], quality: u32) -> [u16; 64] {
    let quality = quality.clamp(1, 100);
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    std::array::from_fn(|i| ((u32::from(base[i]) * scale + 50) / 100).clamp(1, 255) as u16)
}

struct Writer {
    out: Vec<u8>,
    held: u32,
    count: u32,
}

impl Writer {
    fn put(&mut self, value: u32, length: u32) {
        self.held = self.held << length | (value & ((1 << length) - 1));
        self.count += length;
        while self.count >= 8 {
            let byte = (self.held >> (self.count - 8)) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
            self.count -= 8;
        }
        self.held &= (1 << self.count) - 1;
    }

    fn finish(&mut self) {
        if self.count > 0 {
            let fill = 8 - self.count;
            self.put((1 << fill) - 1, fill);
        }
    }

    fn marker(&mut self, marker: u8, body: &[u8]) {
        self.out.extend_from_slice(&[0xFF, marker]);
        self.out
            .extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        self.out.extend_from_slice(body);
    }
}

const CONST_BITS: i32 = 13;
const PASS1_BITS: i32 = 2;

fn forward(block: &mut [i32; 64]) {
    let descale = |x: i32, n: i32| (x + (1 << (n - 1))) >> n;
    for pass in 0..2 {
        for line in 0..8 {
            let at = |i: usize| {
                if pass == 0 {
                    line * 8 + i
                } else {
                    i * 8 + line
                }
            };
            let d: [i32; 8] = std::array::from_fn(|i| block[at(i)]);
            let (tmp0, tmp7) = (d[0] + d[7], d[0] - d[7]);
            let (tmp1, tmp6) = (d[1] + d[6], d[1] - d[6]);
            let (tmp2, tmp5) = (d[2] + d[5], d[2] - d[5]);
            let (tmp3, tmp4) = (d[3] + d[4], d[3] - d[4]);
            let (tmp10, tmp13) = (tmp0 + tmp3, tmp0 - tmp3);
            let (tmp11, tmp12) = (tmp1 + tmp2, tmp1 - tmp2);
            let shift = if pass == 0 {
                CONST_BITS - PASS1_BITS
            } else {
                CONST_BITS + PASS1_BITS
            };
            if pass == 0 {
                block[at(0)] = (tmp10 + tmp11) << PASS1_BITS;
                block[at(4)] = (tmp10 - tmp11) << PASS1_BITS;
            } else {
                block[at(0)] = descale(tmp10 + tmp11, PASS1_BITS);
                block[at(4)] = descale(tmp10 - tmp11, PASS1_BITS);
            }
            let z1 = (tmp12 + tmp13) * 4433;
            block[at(2)] = descale(z1 + tmp13 * 6270, shift);
            block[at(6)] = descale(z1 - tmp12 * 15137, shift);
            let z1 = tmp4 + tmp7;
            let z2 = tmp5 + tmp6;
            let z3 = tmp4 + tmp6;
            let z4 = tmp5 + tmp7;
            let z5 = (z3 + z4) * 9633;
            let (tmp4, tmp5) = (tmp4 * 2446, tmp5 * 16819);
            let (tmp6, tmp7) = (tmp6 * 25172, tmp7 * 12299);
            let (z1, z2) = (-z1 * 7373, -z2 * 20995);
            let (z3, z4) = (-z3 * 16069 + z5, -z4 * 3196 + z5);
            block[at(7)] = descale(tmp4 + z1 + z3, shift);
            block[at(5)] = descale(tmp5 + z2 + z4, shift);
            block[at(3)] = descale(tmp6 + z2 + z3, shift);
            block[at(1)] = descale(tmp7 + z1 + z4, shift);
        }
    }
}

struct Plane {
    samples: Vec<u8>,
    width: usize,
    height: usize,
}

impl Plane {
    /// The block at (x, y), with the last row and column repeated past the edge.
    fn block(&self, x: usize, y: usize) -> [i32; 64] {
        std::array::from_fn(|i| {
            let sx = (x * 8 + i % 8).min(self.width - 1);
            let sy = (y * 8 + i / 8).min(self.height - 1);
            i32::from(self.samples[sy * self.width + sx]) - 128
        })
    }

    /// Halves both ways with libjpeg's alternating rounding.
    fn halved(&self) -> Plane {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut samples = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let at = |dx: usize, dy: usize| {
                    let sx = (x * 2 + dx).min(self.width - 1);
                    let sy = (y * 2 + dy).min(self.height - 1);
                    u32::from(self.samples[sy * self.width + sx])
                };
                let bias = 1 + (x as u32 & 1);
                samples.push(((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + bias) >> 2) as u8);
            }
        }
        Plane {
            samples,
            width,
            height,
        }
    }
}

struct Tables {
    dc: [(u16, u8); 256],
    ac: [(u16, u8); 256],
    quantisation: [u16; 64],
}

fn encode_block(writer: &mut Writer, mut block: [i32; 64], tables: &Tables, predictor: &mut i32) {
    forward(&mut block);
    let quantised: [i32; 64] = std::array::from_fn(|i| {
        // The transform's output is 8 times the true coefficient.
        let divisor = i32::from(tables.quantisation[i]) * 8;
        let value = block[i];
        let magnitude = (value.abs() + divisor / 2) / divisor;
        magnitude * value.signum()
    });
    let put_value = |writer: &mut Writer, code: (u16, u8), value: i32, size: u32| {
        writer.put(u32::from(code.0), u32::from(code.1));
        if size > 0 {
            let bits = if value < 0 { value - 1 } else { value };
            writer.put(bits as u32, size);
        }
    };
    let size_of = |v: i32| 32 - v.unsigned_abs().leading_zeros();
    let difference = quantised[0] - *predictor;
    *predictor = quantised[0];
    let size = size_of(difference);
    put_value(writer, tables.dc[size as usize], difference, size);
    let mut zeros = 0;
    for &at in &ZIGZAG[1..] {
        let value = quantised[at];
        if value == 0 {
            zeros += 1;
            continue;
        }
        while zeros > 15 {
            put_value(writer, tables.ac[0xF0], 0, 0);
            zeros -= 16;
        }
        let size = size_of(value);
        put_value(writer, tables.ac[(zeros << 4 | size) as usize], value, size);
        zeros = 0;
    }
    if zeros > 0 {
        put_value(writer, tables.ac[0], 0, 0);
    }
}

/// Grey and colour are written; alpha is dropped and 16 bits are rounded to 8.
pub fn encode(image: &Image, quality: u32, subsample: bool) -> Result<Vec<u8>, Error> {
    if image.width > 65_535 || image.height > 65_535 {
        return Err(Error::argument("a JPEG is at most 65,535 pixels a side"));
    }
    if image.layout == Layout::Cmyk8 {
        return Err(Error::argument(
            "a CMYK image is not written as JPEG; convert it first",
        ));
    }
    let channels = image.layout.channels();
    let depth = image.layout.depth();
    let step = image.layout.bytes_per_pixel();
    let grey = channels < 3;
    let count = image.width * image.height;
    let sample = |pixel: usize, channel: usize| -> u8 {
        let at = pixel * step + channel * depth;
        if depth == 1 {
            image.data[at]
        } else {
            let v = u32::from(image.data[at]) << 8 | u32::from(image.data[at + 1]);
            ((v * 255 + 32_895) >> 16) as u8
        }
    };
    let plane = |samples: Vec<u8>| Plane {
        samples,
        width: image.width,
        height: image.height,
    };
    let mut planes = Vec::new();
    if grey {
        planes.push(plane((0..count).map(|i| sample(i, 0)).collect()));
    } else {
        // jccolor.c's fixed-point RGB to YCbCr.
        let mut ycc = [
            Vec::with_capacity(count),
            Vec::with_capacity(count),
            Vec::with_capacity(count),
        ];
        for i in 0..count {
            let (r, g, b) = (
                i32::from(sample(i, 0)),
                i32::from(sample(i, 1)),
                i32::from(sample(i, 2)),
            );
            let chroma = (128 << 16) + 32_767;
            ycc[0].push(((19_595 * r + 38_470 * g + 7_471 * b + 32_768) >> 16) as u8);
            ycc[1].push(((-11_059 * r - 21_709 * g + 32_768 * b + chroma) >> 16) as u8);
            ycc[2].push(((32_768 * r - 27_439 * g - 5_329 * b + chroma) >> 16) as u8);
        }
        planes.extend(ycc.map(plane));
    }
    let subsample = subsample && !grey;
    if subsample {
        planes[1] = planes[1].halved();
        planes[2] = planes[2].halved();
    }
    let tables = [
        Tables {
            dc: codes(&DC_LUMA_COUNTS, &DC_SYMBOLS),
            ac: codes(&AC_LUMA_COUNTS, &AC_LUMA_SYMBOLS),
            quantisation: scaled(&LUMA, quality),
        },
        Tables {
            dc: codes(&DC_CHROMA_COUNTS, &DC_SYMBOLS),
            ac: codes(&AC_CHROMA_COUNTS, &AC_CHROMA_SYMBOLS),
            quantisation: scaled(&CHROMA, quality),
        },
    ];
    let mut writer = Writer {
        out: vec![0xFF, 0xD8],
        held: 0,
        count: 0,
    };
    writer.marker(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    for (slot, table) in tables.iter().enumerate().take(if grey { 1 } else { 2 }) {
        let mut body = vec![slot as u8];
        body.extend(ZIGZAG.iter().map(|&at| table.quantisation[at] as u8));
        writer.marker(0xDB, &body);
    }
    let mut frame = vec![8];
    frame.extend_from_slice(&(image.height as u16).to_be_bytes());
    frame.extend_from_slice(&(image.width as u16).to_be_bytes());
    frame.push(planes.len() as u8);
    for i in 0..planes.len() {
        let factors = if i == 0 && subsample { 0x22 } else { 0x11 };
        frame.extend_from_slice(&[i as u8 + 1, factors, u8::from(i > 0)]);
    }
    writer.marker(0xC0, &frame);
    let huffman: [(u8, &[u8; 16], &[u8]); 4] = [
        (0x00, &DC_LUMA_COUNTS, &DC_SYMBOLS),
        (0x10, &AC_LUMA_COUNTS, &AC_LUMA_SYMBOLS),
        (0x01, &DC_CHROMA_COUNTS, &DC_SYMBOLS),
        (0x11, &AC_CHROMA_COUNTS, &AC_CHROMA_SYMBOLS),
    ];
    for &(class, counts, symbols) in huffman.iter().take(if grey { 2 } else { 4 }) {
        let mut body = vec![class];
        body.extend_from_slice(counts);
        body.extend_from_slice(symbols);
        writer.marker(0xC4, &body);
    }
    let mut scan = vec![planes.len() as u8];
    for i in 0..planes.len() {
        scan.extend_from_slice(&[i as u8 + 1, if i == 0 { 0x00 } else { 0x11 }]);
    }
    scan.extend_from_slice(&[0, 63, 0]);
    writer.marker(0xDA, &scan);

    let unit = if subsample { 16 } else { 8 };
    let luma_blocks = unit / 8;
    let mut predictors = [0i32; 3];
    for row in 0..image.height.div_ceil(unit) {
        for column in 0..image.width.div_ceil(unit) {
            for (i, plane) in planes.iter().enumerate() {
                let side = if i == 0 { luma_blocks } else { 1 };
                for dy in 0..side {
                    for dx in 0..side {
                        let block = plane.block(column * side + dx, row * side + dy);
                        encode_block(
                            &mut writer,
                            block,
                            &tables[usize::from(i > 0)],
                            &mut predictors[i],
                        );
                    }
                }
            }
        }
    }
    writer.finish();
    writer.out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(writer.out)
}
