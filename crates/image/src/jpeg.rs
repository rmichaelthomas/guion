//! JPEG: baseline, extended and progressive, Huffman or arithmetic coding, at 8 and 12 bits. The
//! inverse transform, the upsampling and the colour conversion are libjpeg's (`jidctint.c`,
//! `jdsample.c`, `jdcolor.c`), so the pixels are the ones it makes. A 12-bit sample is given as
//! 16 bits.

use crate::jpeg_arithmetic::{Arithmetic, Conditioning};
use crate::{Error, Image, Layout, Limits, Metadata};
use guion_sort::ColdSort as _;

pub(crate) const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A file with more scans than this is made to waste time.
const MAX_SCANS: usize = 256;

fn damaged(what: &str) -> Error {
    Error::format(format!("the JPEG {what}"))
}

/// The marker segments before and between scans: `(marker, body)`. The callback answers where
/// the data after the segment ends, for a scan.
struct Segments<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Segments<'a> {
    fn next(&mut self) -> Option<(u8, &'a [u8])> {
        loop {
            // Anything before a marker is skipped, as libjpeg does.
            while self.data.get(self.at).is_some_and(|&b| b != 0xFF) {
                self.at += 1;
            }
            while self.data.get(self.at) == Some(&0xFF) {
                self.at += 1;
            }
            let marker = *self.data.get(self.at)?;
            self.at += 1;
            match marker {
                0x00 | 0x01 | 0xD0..=0xD8 => continue,
                0xD9 => return Some((marker, &[])),
                _ => {}
            }
            let length = usize::from(*self.data.get(self.at)?) << 8
                | usize::from(*self.data.get(self.at + 1)?);
            let body = self.data.get(self.at + 2..self.at + length.max(2))?;
            self.at += length.max(2);
            return Some((marker, body));
        }
    }
}

#[derive(Clone)]
struct Huffman {
    /// For each code length, the largest code and where its symbols begin.
    most: [i32; 17],
    offset: [i32; 17],
    symbols: Vec<u8>,
    /// The next 9 bits to (length, symbol); length 0 when the code is longer.
    fast: [(u8, u8); 512],
    /// The next 9 bits to a whole coefficient, when its code and its value fit in them: the
    /// value times 65536, the zeros before it times 256 and the bits used; 0 otherwise.
    whole: [i32; 512],
}

impl Huffman {
    fn new(counts: &[u8], symbols: &[u8]) -> Result<Huffman, Error> {
        let mut table = Huffman {
            most: [-1; 17],
            offset: [0; 17],
            symbols: symbols.to_vec(),
            fast: [(0, 0); 512],
            whole: [0; 512],
        };
        let mut code = 0i32;
        let mut index = 0i32;
        for length in 1..=16 {
            let count = i32::from(counts[length - 1]);
            table.offset[length] = index - code;
            if count > 0 {
                if code + count > 1 << length {
                    return Err(damaged("has a Huffman table with too many codes"));
                }
                if length <= 9 {
                    for i in 0..count {
                        let symbol = symbols[(index + i) as usize];
                        let base = ((code + i) as usize) << (9 - length);
                        for slot in &mut table.fast[base..base + (1 << (9 - length))] {
                            *slot = (length as u8, symbol);
                        }
                    }
                }
                code += count;
                index += count;
                table.most[length] = code - 1;
            }
            code <<= 1;
        }
        for (prefix, slot) in table.whole.iter_mut().enumerate() {
            let (length, symbol) = table.fast[prefix];
            let (zeros, size) = (i32::from(symbol >> 4), u32::from(symbol & 15));
            let used = u32::from(length) + size;
            if length == 0 || size == 0 || used > 9 {
                continue;
            }
            let bits = ((prefix >> (9 - used)) & ((1 << size) - 1)) as i32;
            let value = if bits < 1 << (size - 1) {
                bits - (1 << size) + 1
            } else {
                bits
            };
            *slot = value * 65_536 + zeros * 256 + used as i32;
        }
        Ok(table)
    }
}

/// The bits of a scan. A marker ends them, and zeros follow.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
    /// Zero bytes given past the end; too many means the scan is cut short.
    padded: usize,
}

impl Bits<'_> {
    #[inline]
    fn fill(&mut self) {
        // Four bytes at once while none of them is 0xFF.
        if self.count <= 32 {
            if let Some(&four) = self.data.get(self.at..).and_then(<[u8]>::first_chunk::<4>) {
                let word = u32::from_be_bytes(four);
                let inverted = !word;
                if inverted.wrapping_sub(0x0101_0101) & word & 0x8080_8080 == 0 {
                    self.held |= u64::from(word) << (32 - self.count);
                    self.count += 32;
                    self.at += 4;
                }
            }
        }
        while self.count <= 56 {
            let mut byte = 0;
            match self.data.get(self.at) {
                Some(&0xFF) => {
                    if self.data.get(self.at + 1) == Some(&0) {
                        byte = 0xFF;
                        self.at += 2;
                    } else {
                        self.padded += 1;
                    }
                }
                Some(&b) => {
                    byte = b;
                    self.at += 1;
                }
                None => self.padded += 1,
            }
            self.held |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    fn take(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        if self.count < count {
            self.fill();
        }
        let value = (self.held >> (64 - count)) as u32;
        self.held <<= count;
        self.count -= count;
        value
    }

    fn symbol(&mut self, table: &Huffman) -> Result<u8, Error> {
        if self.count < 16 {
            self.fill();
        }
        let (length, symbol) = table.fast[(self.held >> 55) as usize];
        if length > 0 {
            self.held <<= length;
            self.count -= u32::from(length);
            return Ok(symbol);
        }
        let mut code = 0i32;
        for length in 1..=16 {
            code = code << 1 | self.take(1) as i32;
            if code <= table.most[length] {
                return table
                    .symbols
                    .get((code + table.offset[length]) as usize)
                    .copied()
                    .ok_or_else(|| damaged("has a code its table does not hold"));
            }
        }
        Err(damaged("has a code its table does not hold"))
    }

    /// A value of `size` bits, whose leading bit says its sign.
    fn value(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        let bits = self.take(size) as i32;
        if bits < 1 << (size - 1) {
            bits - (1 << size) + 1
        } else {
            bits
        }
    }

    /// Steps over the restart marker that must come next.
    fn restart(&mut self) {
        self.held = 0;
        self.count = 0;
        self.padded = 0;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            if self.data[self.at] == 0xFF && !matches!(self.data[self.at + 1], 0 | 0xFF) {
                return;
            }
            self.at += 1;
        }
    }
}

#[derive(Clone)]
pub(crate) struct Component {
    pub id: u8,
    pub h: usize,
    pub v: usize,
    pub quantisation: usize,
    /// Blocks across and down, padded to whole MCUs.
    pub across: usize,
    pub down: usize,
    /// Samples the picture really has.
    pub width: usize,
    pub height: usize,
    pub blocks: Vec<i16>,
    /// The table at the time of the component's first scan.
    pub table: Option<[u16; 64]>,
}

pub(crate) struct Frame {
    pub width: usize,
    pub height: usize,
    pub progressive: bool,
    pub arithmetic: bool,
    /// 8 or 12.
    pub precision: u8,
    pub max_h: usize,
    pub max_v: usize,
    pub components: Vec<Component>,
}

fn frame(body: &[u8], marker: u8, limits: &Limits) -> Result<Frame, Error> {
    let progressive = matches!(marker, 0xC2 | 0xCA);
    let arithmetic = marker >= 0xC9;
    let precision = match body.first() {
        Some(8) => 8,
        // The baseline process has 8 bits only.
        Some(12) if marker != 0xC0 => 12,
        _ => {
            return Err(Error::unsupported(
                "a JPEG of 8 or 12 bits a sample is read",
            ));
        }
    };
    let count = usize::from(*body.get(5).ok_or_else(|| damaged("frame is cut short"))?);
    if !matches!(count, 1 | 3 | 4) || body.len() < 6 + count * 3 {
        return Err(Error::unsupported("a JPEG of 1, 3 or 4 components is read"));
    }
    let height = usize::from(body[1]) << 8 | usize::from(body[2]);
    let width = usize::from(body[3]) << 8 | usize::from(body[4]);
    limits.size(width, height, count)?;
    let mut components: Vec<Component> = (0..count)
        .map(|i| Component {
            id: body[6 + i * 3],
            h: usize::from(body[7 + i * 3] >> 4),
            v: usize::from(body[7 + i * 3] & 15),
            quantisation: usize::from(body[8 + i * 3] & 3),
            across: 0,
            down: 0,
            width: 0,
            height: 0,
            blocks: Vec::new(),
            table: None,
        })
        .collect();
    if components
        .iter()
        .any(|c| !(1..=4).contains(&c.h) || !(1..=4).contains(&c.v))
    {
        return Err(damaged("has a sampling factor outside 1 to 4"));
    }
    // One component is not interleaved, so its factors do not matter.
    if count == 1 {
        components[0].h = 1;
        components[0].v = 1;
    }
    let max_h = components.iter().map(|c| c.h).max().unwrap_or(1);
    let max_v = components.iter().map(|c| c.v).max().unwrap_or(1);
    let (mcus_across, mcus_down) = (width.div_ceil(8 * max_h), height.div_ceil(8 * max_v));
    let mut total = 0usize;
    for component in &mut components {
        if max_h % component.h != 0 || max_v % component.v != 0 {
            return Err(Error::unsupported(
                "a JPEG whose sampling factors do not divide is not read",
            ));
        }
        component.across = mcus_across * component.h;
        component.down = mcus_down * component.v;
        component.width = (width * component.h).div_ceil(max_h);
        component.height = (height * component.v).div_ceil(max_v);
        total = total.saturating_add(component.across * component.down * 64);
    }
    if total.saturating_mul(2) > limits.max_bytes {
        return Err(Error::limit());
    }
    for component in &mut components {
        component.blocks = vec![0; component.across * component.down * 64];
    }
    Ok(Frame {
        width,
        height,
        progressive,
        arithmetic,
        precision,
        max_h,
        max_v,
        components,
    })
}

struct Scan {
    /// (component, DC table, AC table).
    parts: Vec<(usize, usize, usize)>,
    start: usize,
    end: usize,
    high: u32,
    low: u32,
}

struct Decoder {
    quantisation: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    /// Arithmetic coding's DC and AC conditioning, by table.
    conditioning: [[Conditioning; 16]; 2],
    restart: usize,
}

impl Decoder {
    fn tables(&mut self, marker: u8, mut body: &[u8]) -> Result<(), Error> {
        match marker {
            0xDB => {
                while let Some((&first, rest)) = body.split_first() {
                    let wide = first >> 4 != 0;
                    let size = if wide { 128 } else { 64 };
                    let values = rest
                        .get(..size)
                        .ok_or_else(|| damaged("has a short quantisation table"))?;
                    let mut table = [0u16; 64];
                    for i in 0..64 {
                        table[ZIGZAG[i]] = if wide {
                            u16::from_be_bytes([values[i * 2], values[i * 2 + 1]])
                        } else {
                            u16::from(values[i])
                        };
                    }
                    self.quantisation[usize::from(first & 3)] = Some(table);
                    body = &rest[size..];
                }
            }
            0xC4 => {
                while let Some((&first, rest)) = body.split_first() {
                    let counts = rest
                        .get(..16)
                        .ok_or_else(|| damaged("has a short Huffman table"))?;
                    let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    let symbols = rest
                        .get(16..16 + total)
                        .filter(|_| total <= 256)
                        .ok_or_else(|| damaged("has a short Huffman table"))?;
                    let table = Some(Huffman::new(counts, symbols)?);
                    let slot = usize::from(first & 3);
                    if first >> 4 == 0 {
                        self.dc[slot] = table;
                    } else {
                        self.ac[slot] = table;
                    }
                    body = &rest[16 + total..];
                }
            }
            0xCC => {
                for &[first, value] in body.as_chunks::<2>().0 {
                    let table = usize::from(first & 15);
                    if first >> 4 == 0 {
                        self.conditioning[0][table].low = value & 15;
                        self.conditioning[0][table].high = value >> 4;
                    } else {
                        self.conditioning[1][table].k = value;
                    }
                }
            }
            0xDD if body.len() >= 2 => {
                self.restart = usize::from(body[0]) << 8 | usize::from(body[1]);
            }
            _ => {}
        }
        Ok(())
    }
}

/// One block of a scan.
#[allow(clippy::too_many_arguments)]
fn block(
    bits: &mut Bits<'_>,
    scan: &Scan,
    progressive: bool,
    dc: Option<&Huffman>,
    ac: Option<&Huffman>,
    predictor: &mut i32,
    run: &mut u32,
    block: &mut [i16],
) -> Result<(), Error> {
    let missing = || damaged("uses a Huffman table it does not define");
    if !progressive {
        let size = u32::from(bits.symbol(dc.ok_or_else(missing)?)?);
        if size > 15 {
            return Err(damaged("has a value that is too long"));
        }
        *predictor = predictor
            .saturating_add(bits.value(size))
            .clamp(-32768, 32767);
        block[0] = *predictor as i16;
        let ac = ac.ok_or_else(missing)?;
        let mut k = 1;
        while k < 64 {
            if bits.count < 16 {
                bits.fill();
            }
            let whole = ac.whole[(bits.held >> 55) as usize];
            if whole != 0 {
                let used = (whole & 255) as u32;
                bits.held <<= used;
                bits.count -= used;
                k += ((whole >> 8) & 255) as usize;
                if k > 63 {
                    return Err(damaged("has a run past the end of a block"));
                }
                block[ZIGZAG[k]] = (whole >> 16) as i16;
                k += 1;
                continue;
            }
            let symbol = bits.symbol(ac)?;
            let (zeros, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if size == 0 {
                if zeros != 15 {
                    break;
                }
                k += 16;
                continue;
            }
            k += zeros;
            if k > 63 {
                return Err(damaged("has a run past the end of a block"));
            }
            block[ZIGZAG[k]] = bits.value(size) as i16;
            k += 1;
        }
        return Ok(());
    }
    if scan.start == 0 {
        if scan.high == 0 {
            let size = u32::from(bits.symbol(dc.ok_or_else(missing)?)?);
            if size > 15 {
                return Err(damaged("has a value that is too long"));
            }
            *predictor = predictor
                .saturating_add(bits.value(size))
                .clamp(-32768, 32767);
            block[0] = (*predictor << scan.low) as i16;
        } else if bits.take(1) != 0 {
            block[0] |= 1 << scan.low;
        }
        return Ok(());
    }
    let ac = ac.ok_or_else(missing)?;
    if scan.high == 0 {
        if *run > 0 {
            *run -= 1;
            return Ok(());
        }
        let mut k = scan.start;
        while k <= scan.end {
            let symbol = bits.symbol(ac)?;
            let (zeros, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if size == 0 {
                if zeros < 15 {
                    *run = (1 << zeros) + bits.take(zeros as u32) - 1;
                    break;
                }
                k += 16;
                continue;
            }
            k += zeros;
            if k > scan.end {
                return Err(damaged("has a run past the end of a block"));
            }
            block[ZIGZAG[k]] = (bits.value(size) << scan.low) as i16;
            k += 1;
        }
        return Ok(());
    }
    // A later bit of values already partly known.
    let (plus, minus) = (1i16 << scan.low, -(1i16 << scan.low));
    let correct = |bits: &mut Bits<'_>, value: &mut i16| {
        if bits.take(1) != 0 && *value & plus == 0 {
            *value = value.wrapping_add(if *value >= 0 { plus } else { minus });
        }
    };
    let mut k = scan.start;
    if *run == 0 {
        while k <= scan.end {
            let symbol = bits.symbol(ac)?;
            let (mut zeros, size) = (i32::from(symbol >> 4), symbol & 15);
            let mut new = 0;
            if size != 0 {
                new = if bits.take(1) != 0 { plus } else { minus };
            } else if zeros != 15 {
                *run = (1 << zeros) + bits.take(zeros as u32);
                break;
            }
            while k <= scan.end {
                let value = &mut block[ZIGZAG[k]];
                if *value != 0 {
                    correct(bits, value);
                } else {
                    zeros -= 1;
                    if zeros < 0 {
                        break;
                    }
                }
                k += 1;
            }
            if new != 0 && k <= scan.end {
                block[ZIGZAG[k]] = new;
            }
            k += 1;
        }
    }
    if *run > 0 {
        while k <= scan.end {
            let value = &mut block[ZIGZAG[k]];
            if *value != 0 {
                correct(bits, value);
            }
            k += 1;
        }
        *run -= 1;
    }
    Ok(())
}

/// What reads the blocks of a scan.
enum Coder<'a> {
    Huffman {
        bits: Bits<'a>,
        predictors: [i32; 4],
        /// Blocks a progressive scan still has nothing new for.
        run: u32,
    },
    Arithmetic(Box<Arithmetic<'a>>),
}

impl Coder<'_> {
    fn restart(&mut self) {
        match self {
            Coder::Huffman {
                bits,
                predictors,
                run,
            } => {
                bits.restart();
                *predictors = [0; 4];
                *run = 0;
            }
            Coder::Arithmetic(coder) => coder.restart(),
        }
    }

    fn block(
        &mut self,
        decoder: &Decoder,
        scan: &Scan,
        progressive: bool,
        (component, dc, ac): (usize, usize, usize),
        out: &mut [i16],
    ) -> Result<(), Error> {
        match self {
            Coder::Huffman {
                bits,
                predictors,
                run,
            } => block(
                bits,
                scan,
                progressive,
                decoder.dc[dc & 3].as_ref(),
                decoder.ac[ac & 3].as_ref(),
                &mut predictors[component],
                run,
                out,
            ),
            Coder::Arithmetic(coder) => {
                let wrong = || damaged("has arithmetic data that cannot be");
                let low = if progressive { scan.low } else { 0 };
                let (start, end) = if progressive {
                    (scan.start, scan.end)
                } else {
                    (0, 63)
                };
                if progressive && scan.high != 0 {
                    if start == 0 {
                        coder.refine_dc(low, out);
                        return Ok(());
                    }
                    return coder
                        .refine_ac(ac, (start, end), low, out)
                        .ok_or_else(wrong);
                }
                if start == 0 {
                    let value = coder
                        .dc(component, dc, decoder.conditioning[0][dc])
                        .ok_or_else(wrong)?;
                    out[0] = (value << low) as i16;
                }
                if end > 0 {
                    coder
                        .ac(
                            ac,
                            decoder.conditioning[1][ac],
                            (start.max(1), end),
                            low,
                            out,
                        )
                        .ok_or_else(wrong)?;
                }
                Ok(())
            }
        }
    }

    /// Whether the data ran out long ago.
    fn cut_short(&self) -> bool {
        match self {
            Coder::Huffman { bits, .. } => bits.padded > 64,
            Coder::Arithmetic(coder) => coder.padded > 64,
        }
    }
}

/// Decodes one scan's data and answers where it ends.
fn scan(
    decoder: &Decoder,
    frame: &mut Frame,
    scan: &Scan,
    data: &[u8],
    at: usize,
) -> Result<usize, Error> {
    let mut coder = if frame.arithmetic {
        Coder::Arithmetic(Box::new(Arithmetic::new(data, at)))
    } else {
        Coder::Huffman {
            bits: Bits {
                data,
                at,
                held: 0,
                count: 0,
                padded: 0,
            },
            predictors: [0; 4],
            run: 0,
        }
    };
    let alone = scan.parts.len() == 1;
    let (across, down) = if alone {
        let c = &frame.components[scan.parts[0].0];
        (c.width.div_ceil(8), c.height.div_ceil(8))
    } else {
        (
            frame.width.div_ceil(8 * frame.max_h),
            frame.height.div_ceil(8 * frame.max_v),
        )
    };
    let progressive = frame.progressive;
    let mut done = 0usize;
    for row in 0..down {
        for column in 0..across {
            if decoder.restart > 0 && done > 0 && done.is_multiple_of(decoder.restart) {
                coder.restart();
            }
            done += 1;
            for &part in &scan.parts {
                let component = &mut frame.components[part.0];
                let (h, v) = if alone {
                    (1, 1)
                } else {
                    (component.h, component.v)
                };
                for dy in 0..v {
                    for dx in 0..h {
                        let x = column * h + dx;
                        let y = row * v + dy;
                        let start = (y * component.across + x) * 64;
                        coder.block(
                            decoder,
                            scan,
                            progressive,
                            part,
                            &mut component.blocks[start..start + 64],
                        )?;
                    }
                }
            }
            if coder.cut_short() {
                return Err(damaged("is cut short"));
            }
        }
    }
    Ok(match coder {
        Coder::Huffman { bits, .. } => bits.at,
        Coder::Arithmetic(coder) => coder.at,
    })
}

pub(crate) const CONST_BITS: u32 = 13;
const PASS1_BITS: u32 = 2;

/// Eight values worked on together, one a column or a row, so that the compiler can use
/// vector instructions.
pub(crate) type Lanes = [i32; 8];

#[inline(always)]
pub(crate) fn both(a: Lanes, b: Lanes, f: impl Fn(i32, i32) -> i32) -> Lanes {
    std::array::from_fn(|i| f(a[i], b[i]))
}

#[inline(always)]
pub(crate) fn add(a: Lanes, b: Lanes) -> Lanes {
    both(a, b, i32::wrapping_add)
}

#[inline(always)]
fn sub(a: Lanes, b: Lanes) -> Lanes {
    both(a, b, i32::wrapping_sub)
}

#[inline(always)]
fn times(a: Lanes, by: i32) -> Lanes {
    std::array::from_fn(|i| a[i].wrapping_mul(by))
}

/// The one-dimensional transform of `jidctint.c`, followed by its rounding shift.
#[inline(always)]
pub(crate) fn transform(v: &[Lanes; 8], shift: u32) -> [Lanes; 8] {
    let z1 = times(add(v[2], v[6]), 4433);
    let tmp2 = sub(z1, times(v[6], 15137));
    let tmp3 = add(z1, times(v[2], 6270));
    let tmp0 = times(add(v[0], v[4]), 1 << CONST_BITS);
    let tmp1 = times(sub(v[0], v[4]), 1 << CONST_BITS);
    let even = [
        add(tmp0, tmp3),
        add(tmp1, tmp2),
        sub(tmp1, tmp2),
        sub(tmp0, tmp3),
    ];
    let z1 = add(v[7], v[1]);
    let z2 = add(v[5], v[3]);
    let z3 = add(v[7], v[3]);
    let z4 = add(v[5], v[1]);
    let z5 = times(add(z3, z4), 9633);
    let t0 = times(v[7], 2446);
    let t1 = times(v[5], 16819);
    let t2 = times(v[3], 25172);
    let t3 = times(v[1], 12299);
    let z1 = times(z1, -7373);
    let z2 = times(z2, -20995);
    let z3 = add(times(z3, -16069), z5);
    let z4 = add(times(z4, -3196), z5);
    let odd = [
        add(add(t0, z1), z3),
        add(add(t1, z2), z4),
        add(add(t2, z2), z3),
        add(add(t3, z1), z4),
    ];
    let round = |x: Lanes| -> Lanes {
        std::array::from_fn(|i| x[i].wrapping_add(1 << (shift - 1)) >> shift)
    };
    [
        round(add(even[0], odd[3])),
        round(add(even[1], odd[2])),
        round(add(even[2], odd[1])),
        round(add(even[3], odd[0])),
        round(sub(even[3], odd[0])),
        round(sub(even[2], odd[1])),
        round(sub(even[1], odd[2])),
        round(sub(even[0], odd[3])),
    ]
}

#[inline(always)]
pub(crate) fn transpose(v: &[Lanes; 8]) -> [Lanes; 8] {
    std::array::from_fn(|row| std::array::from_fn(|column| v[column][row]))
}

/// libjpeg's `jpeg_idct_islow`, written to `out` at rows `stride` apart.
fn inverse(coefficients: &[i16; 64], quantisation: &[u16; 64], out: &mut [u8], stride: usize) {
    let sample = |v: i32| v.saturating_add(128).clamp(0, 255) as u8;
    if coefficients[1..].iter().fold(0, |any, &c| any | c) == 0 {
        let dc = i32::from(coefficients[0]).wrapping_mul(i32::from(quantisation[0]));
        let flat = sample(dc.wrapping_mul(1 << PASS1_BITS).wrapping_add(16) >> 5);
        for row in out.chunks_mut(stride).take(8) {
            row[..8].fill(flat);
        }
        return;
    }
    let input: [Lanes; 8] = std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            i32::from(coefficients[row * 8 + column])
                .wrapping_mul(i32::from(quantisation[row * 8 + column]))
        })
    });
    let work = transform(&input, CONST_BITS - PASS1_BITS);
    let found = transform(&transpose(&work), CONST_BITS + PASS1_BITS + 3);
    for (row, values) in out.chunks_mut(stride).zip(transpose(&found)) {
        for (slot, v) in row[..8].iter_mut().zip(values) {
            *slot = sample(v);
        }
    }
}

/// The samples of a component: `across * 8` by `down * 8`.
fn samples(component: &Component, threads: usize) -> Vec<u8> {
    let width = component.across * 8;
    let mut plane = vec![0u8; width * component.down * 8];
    let table = component.table.unwrap_or([1; 64]);
    let (blocks, _) = component.blocks.as_chunks::<64>();
    let rows = component.down.div_ceil(threads);
    crate::in_parts(&mut plane, rows * width * 8, threads, |part, plane| {
        for (row, blocks) in plane
            .chunks_exact_mut(width * 8)
            .zip(blocks.chunks_exact(component.across).skip(part * rows))
        {
            for (x, block) in blocks.iter().enumerate() {
                inverse(block, &table, &mut row[x * 8..], width);
            }
        }
    });
    plane
}

/// Doubles a row as libjpeg's triangle filter does.
fn double(input: &[u8], out: &mut [u8]) {
    let n = input.len();
    let out = &mut out[..n * 2];
    let (first, rest) = out.split_at_mut(1);
    let (middle, last) = rest.split_at_mut(n * 2 - 2);
    first[0] = input[0];
    last[0] = input[n - 1];
    // The pairs between straddle the samples `i` and `i + 1`.
    for ((pair, &a), &b) in middle.chunks_exact_mut(2).zip(input).zip(&input[1..]) {
        let (a, b) = (u16::from(a), u16::from(b));
        pair[0] = ((a * 3 + b + 2) >> 2) as u8;
        pair[1] = ((b * 3 + a + 1) >> 2) as u8;
    }
}

/// The same filter over the column sums of a row doubled both ways.
fn triangle(sums: &[u16], out: &mut [u8]) {
    let n = sums.len();
    let out = &mut out[..n * 2];
    let (first, rest) = out.split_at_mut(1);
    let (middle, last) = rest.split_at_mut(n * 2 - 2);
    first[0] = ((sums[0] * 4 + 8) >> 4) as u8;
    last[0] = ((sums[n - 1] * 4 + 7) >> 4) as u8;
    for ((pair, &a), &b) in middle.chunks_exact_mut(2).zip(sums).zip(&sums[1..]) {
        pair[0] = ((a * 3 + b + 7) >> 4) as u8;
        pair[1] = ((b * 3 + a + 8) >> 4) as u8;
    }
}

/// A component's samples at the picture's size: row `y` of it.
struct Upsampler {
    plane: Vec<u8>,
    stride: usize,
    width: usize,
    height: usize,
    h: usize,
    v: usize,
}

impl Upsampler {
    fn source(&self, y: usize) -> &[u8] {
        let y = y.min(self.height - 1);
        &self.plane[y * self.stride..y * self.stride + self.width]
    }

    /// `out` has at least `width * h` places.
    fn row(&self, y: usize, out: &mut [u8], sums: &mut Vec<u16>) {
        let near = y / self.v;
        // libjpeg smooths only rows more than two samples wide.
        let smooth = self.width > 2;
        match (self.h, self.v) {
            (1, 1) => out[..self.width].copy_from_slice(self.source(near)),
            (2, 1) if smooth => double(self.source(near), out),
            (1, 2) => {
                let upper = y.is_multiple_of(2);
                let far = if upper {
                    near.saturating_sub(1)
                } else {
                    near + 1
                };
                let bias = if upper { 1 } else { 2 };
                for (i, (&a, &b)) in self.source(near).iter().zip(self.source(far)).enumerate() {
                    out[i] = ((u16::from(a) * 3 + u16::from(b) + bias) >> 2) as u8;
                }
            }
            (2, 2) if smooth => {
                let far = if y.is_multiple_of(2) {
                    near.saturating_sub(1)
                } else {
                    near + 1
                };
                sums.clear();
                sums.extend(
                    self.source(near)
                        .iter()
                        .zip(self.source(far))
                        .map(|(&a, &b)| u16::from(a) * 3 + u16::from(b)),
                );
                triangle(sums, out);
            }
            (h, _) => {
                for (i, &value) in self.source(near).iter().enumerate() {
                    out[i * h..i * h + h].fill(value);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Colour {
    Grey,
    Ycc,
    Rgb,
    Cmyk,
    Ycck,
}

fn clamp(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

/// `jdcolor.c`'s fixed-point YCbCr to RGB.
fn to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (i32::from(y), i32::from(cb) - 128, i32::from(cr) - 128);
    [
        clamp(y + ((91_881 * cr + 32_768) >> 16)),
        clamp(y + ((-22_554 * cb - 46_802 * cr + 32_768) >> 16)),
        clamp(y + ((116_130 * cb + 32_768) >> 16)),
    ]
}

/// A row of YCbCr samples as RGB pixels, a fixed number at a time.
fn ycc_row(y: &[u8], cb: &[u8], cr: &[u8], out: &mut [u8]) {
    const AT_ONCE: usize = 16;
    let (ys, y_rest) = y.as_chunks::<AT_ONCE>();
    let (cbs, cb_rest) = cb.as_chunks::<AT_ONCE>();
    let (crs, cr_rest) = cr.as_chunks::<AT_ONCE>();
    let (outs, out_rest) = out.as_chunks_mut::<{ AT_ONCE * 3 }>();
    for (((y, cb), cr), out) in ys.iter().zip(cbs).zip(crs).zip(outs) {
        let pixels: [[u8; 3]; AT_ONCE] = std::array::from_fn(|i| to_rgb(y[i], cb[i], cr[i]));
        out.copy_from_slice(pixels.as_flattened());
    }
    for (((&y, &cb), &cr), out) in y_rest
        .iter()
        .zip(cb_rest)
        .zip(cr_rest)
        .zip(out_rest.chunks_exact_mut(3))
    {
        out.copy_from_slice(&to_rgb(y, cb, cr));
    }
}

/// One row of the picture from the rows of its components.
fn colour_row(colour: Colour, rows: &[Vec<u8>], out: &mut [u8], width: usize, flip: u8) {
    match colour {
        Colour::Grey => out.copy_from_slice(&rows[0][..width]),
        Colour::Ycc => {
            ycc_row(&rows[0][..width], &rows[1][..width], &rows[2][..width], out);
        }
        Colour::Rgb => {
            for (x, pixel) in out.chunks_exact_mut(3).enumerate() {
                pixel.copy_from_slice(&[rows[0][x], rows[1][x], rows[2][x]]);
            }
        }
        Colour::Cmyk => {
            for (x, pixel) in out.chunks_exact_mut(4).enumerate() {
                for c in 0..4 {
                    pixel[c] = rows[c][x] ^ flip;
                }
            }
        }
        Colour::Ycck => {
            for (x, pixel) in out.chunks_exact_mut(4).enumerate() {
                let rgb = to_rgb(rows[0][x], rows[1][x], rows[2][x]);
                for c in 0..3 {
                    pixel[c] = (255 - rgb[c]) ^ flip;
                }
                pixel[3] = rows[3][x] ^ flip;
            }
        }
    }
}

pub fn decode(data: &[u8], limits: &Limits) -> Result<Image, Error> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return Err(damaged("does not start as one"));
    }
    let mut decoder = Decoder {
        quantisation: [None; 4],
        dc: [None, None, None, None],
        ac: [None, None, None, None],
        conditioning: [[Conditioning::default(); 16]; 2],
        restart: 0,
    };
    let mut segments = Segments { data, at: 2 };
    let mut found: Option<Frame> = None;
    let mut jfif = false;
    let mut adobe = None;
    let mut scans = 0;
    let mut work = 0usize;
    while let Some((marker, body)) = segments.next() {
        match marker {
            0xD9 => break,
            0xC0..=0xC2 | 0xC9 | 0xCA => {
                if found.is_some() {
                    return Err(damaged("has two frames"));
                }
                found = Some(frame(body, marker, limits)?);
            }
            0xC3 | 0xC5..=0xC7 | 0xCB | 0xCD..=0xCF => {
                return Err(Error::unsupported(
                    "lossless and hierarchical JPEG are not read",
                ));
            }
            0xE0 if body.starts_with(b"JFIF\0") => jfif = true,
            0xEE if body.starts_with(b"Adobe") && body.len() >= 12 => adobe = Some(body[11]),
            0xDA => {
                let frame = found
                    .as_mut()
                    .ok_or_else(|| damaged("has no frame header"))?;
                scans += 1;
                // A scan costs at most the whole picture, whatever its own length.
                work = work.saturating_add(frame.width * frame.height / 64);
                if scans > MAX_SCANS || work > 1 << 27 {
                    return Err(Error::limit());
                }
                let count = usize::from(*body.first().ok_or_else(|| damaged("scan is empty"))?);
                if count == 0 || count > frame.components.len() || body.len() < 4 + count * 2 {
                    return Err(damaged("has a scan header that does not fit"));
                }
                let mut parts = Vec::new();
                for i in 0..count {
                    let id = body[1 + i * 2];
                    let index = frame
                        .components
                        .iter()
                        .position(|c| c.id == id)
                        .ok_or_else(|| damaged("scans a component it does not have"))?;
                    if parts.iter().any(|p: &(usize, usize, usize)| p.0 == index) {
                        return Err(damaged("scans a component twice"));
                    }
                    let tables = body[2 + i * 2];
                    parts.push((index, usize::from(tables >> 4), usize::from(tables & 15)));
                    let component = &mut frame.components[index];
                    if component.table.is_none() {
                        component.table = decoder.quantisation[component.quantisation];
                    }
                }
                let tail = &body[1 + count * 2..];
                let header = Scan {
                    parts,
                    start: usize::from(tail[0]),
                    end: usize::from(tail[1]),
                    high: u32::from(tail[2] >> 4),
                    low: u32::from(tail[2] & 15),
                };
                if frame.progressive {
                    let dc = header.start == 0 && header.end == 0;
                    let ac = header.start > 0
                        && header.start <= header.end
                        && header.end <= 63
                        && count == 1;
                    if !(dc || ac) || header.low > 13 || header.high > 13 {
                        return Err(damaged("has a progressive scan that is not allowed"));
                    }
                }
                segments.at = scan(&decoder, frame, &header, data, segments.at)?;
            }
            _ => decoder.tables(marker, body)?,
        }
    }
    let frame = found.ok_or_else(|| damaged("has no frame header"))?;
    if scans == 0 {
        return Err(damaged("has no picture data"));
    }
    assemble(frame, jfif, adobe, limits)
}

fn assemble(frame: Frame, jfif: bool, adobe: Option<u8>, limits: &Limits) -> Result<Image, Error> {
    let ids: Vec<u8> = frame.components.iter().map(|c| c.id).collect();
    let colour = match ids.len() {
        1 => Colour::Grey,
        3 => match adobe {
            _ if jfif => Colour::Ycc,
            Some(0) => Colour::Rgb,
            Some(_) => Colour::Ycc,
            None if ids == b"RGB" => Colour::Rgb,
            None => Colour::Ycc,
        },
        _ => {
            if adobe == Some(2) {
                Colour::Ycck
            } else {
                Colour::Cmyk
            }
        }
    };
    if frame.precision == 12 {
        return crate::jpeg_wide::assemble(frame, colour, limits);
    }
    let layout = match colour {
        Colour::Grey => Layout::Gray8,
        Colour::Ycc | Colour::Rgb => Layout::Rgb8,
        Colour::Cmyk | Colour::Ycck => Layout::Cmyk8,
    };
    let mut image = Image::blank(frame.width, frame.height, layout, limits)?;
    let threads = crate::workers(limits, frame.width * frame.height);
    let planes: Vec<Upsampler> = frame
        .components
        .into_iter()
        .map(|c| Upsampler {
            plane: samples(&c, threads),
            stride: c.across * 8,
            width: c.width,
            height: c.height,
            h: frame.max_h / c.h,
            v: frame.max_v / c.v,
        })
        .collect();
    let wide = frame.width + 8 * frame.max_h;
    let stride = frame.width * layout.bytes_per_pixel();
    // Adobe writes ink as 255 for none.
    let flip = if adobe.is_some() { 255 } else { 0 };
    let band = frame.height.div_ceil(threads);
    let width = frame.width;
    crate::in_parts(&mut image.data, stride * band, threads, |part, out| {
        let mut rows = vec![vec![0u8; wide]; planes.len()];
        let mut sums = Vec::new();
        for (at, out) in out.chunks_exact_mut(stride).enumerate() {
            for (plane, row) in planes.iter().zip(rows.iter_mut()) {
                plane.row(part * band + at, row, &mut sums);
            }
            colour_row(colour, &rows, out, width, flip);
        }
    });
    Ok(image)
}

pub fn metadata(data: &[u8], limits: &Limits, out: &mut Metadata) -> Result<(), Error> {
    let mut segments = Segments { data, at: 2 };
    let mut profile: Vec<(u8, &[u8])> = Vec::new();
    let room = limits.max_bytes.min(16 << 20);
    let mut used = 0usize;
    while let Some((marker, body)) = segments.next() {
        match marker {
            0xD9 | 0xDA => break,
            0xE0 if body.starts_with(b"JFIF\0") && body.len() >= 12 => {
                let per = match body[7] {
                    1 => 1.0,
                    2 => 2.54,
                    _ => continue,
                };
                out.dpi_x = f64::from(u16::from_be_bytes([body[8], body[9]])) * per;
                out.dpi_y = f64::from(u16::from_be_bytes([body[10], body[11]])) * per;
            }
            0xE2 if body.starts_with(b"ICC_PROFILE\0") && body.len() > 14 => {
                profile.push((body[12], &body[14..]));
            }
            0xFE => {
                used = used.saturating_add(body.len());
                if used > room || out.text.len() >= 1000 {
                    return Err(Error::limit());
                }
                out.text
                    .push(("Comment".into(), String::from_utf8_lossy(body).into_owned()));
            }
            _ => {}
        }
    }
    profile.cold_sort_by_key(|p| p.0);
    if profile.iter().map(|p| p.1.len()).sum::<usize>() <= room {
        out.icc = profile.iter().flat_map(|p| p.1.iter().copied()).collect();
    }
    Ok(())
}
