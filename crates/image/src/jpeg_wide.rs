//! The inverse transform, upsampling and colour conversion of 12-bit JPEG: the same as for 8 bits
//! with libjpeg's scaling for wider samples. The pixels are given as 16 bits a sample.

use crate::jpeg::{transform, transpose, Colour, Frame, Lanes, CONST_BITS};
use crate::{Error, Image, Layout, Limits};

const PASS1_BITS: u32 = 1;

fn inverse(coefficients: &[i16; 64], quantisation: &[u16; 64], out: &mut [u16], stride: usize) {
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
            *slot = v.saturating_add(2048).clamp(0, 4095) as u16;
        }
    }
}

struct Plane {
    samples: Vec<u16>,
    stride: usize,
    width: usize,
    height: usize,
    h: usize,
    v: usize,
}

impl Plane {
    /// Row `y` of the picture from this component, `out.len()` samples.
    fn row(&self, y: usize, out: &mut [u16]) {
        let near = y / self.v;
        let source = |y: usize| {
            let y = y.min(self.height - 1);
            &self.samples[y * self.stride..y * self.stride + self.width]
        };
        let smooth = self.width > 2;
        let vertical = self.v == 2 && (self.h == 1 || self.h == 2 && smooth);
        // Sums of two rows are four times a sample.
        let sums: Vec<u32> = if vertical {
            let far = if y.is_multiple_of(2) {
                near.saturating_sub(1)
            } else {
                near + 1
            };
            source(near)
                .iter()
                .zip(source(far))
                .map(|(&a, &b)| u32::from(a) * 3 + u32::from(b))
                .collect()
        } else {
            source(near).iter().map(|&a| u32::from(a)).collect()
        };
        let last = sums.len() - 1;
        for (x, slot) in out.iter_mut().enumerate() {
            let at = (x / self.h).min(last);
            let beside = if x.is_multiple_of(2) {
                at.saturating_sub(1)
            } else {
                (at + 1).min(last)
            };
            let odd = x % 2 == 1;
            let edge = beside == at;
            *slot = match (self.h, self.v) {
                (2, 1) if smooth && !edge => {
                    (sums[at] * 3 + sums[beside] + if odd { 2 } else { 1 }) / 4
                }
                (1, 2) => (sums[at] + if y.is_multiple_of(2) { 1 } else { 2 }) / 4,
                (2, 2) if smooth => (sums[at] * 3 + sums[beside] + if odd { 7 } else { 8 }) / 16,
                _ => sums[at],
            } as u16;
        }
    }
}

pub(crate) fn assemble(frame: Frame, colour: Colour, limits: &Limits) -> Result<Image, Error> {
    let layout = match colour {
        Colour::Grey => Layout::Gray16,
        Colour::Ycc | Colour::Rgb => Layout::Rgb16,
        Colour::Cmyk | Colour::Ycck => {
            return Err(Error::unsupported(
                "a 12-bit JPEG of four components is not read",
            ));
        }
    };
    let mut image = Image::blank(frame.width, frame.height, layout, limits)?;
    let mut planes = Vec::new();
    for c in frame.components {
        let stride = c.across * 8;
        let mut samples = vec![0u16; stride * c.down * 8];
        let table = c.table.unwrap_or([1; 64]);
        let (blocks, _) = c.blocks.as_chunks::<64>();
        for (row, blocks) in samples
            .chunks_exact_mut(stride * 8)
            .zip(blocks.chunks_exact(c.across))
        {
            for (x, block) in blocks.iter().enumerate() {
                inverse(block, &table, &mut row[x * 8..], stride);
            }
        }
        planes.push(Plane {
            samples,
            stride,
            width: c.width,
            height: c.height,
            h: frame.max_h / c.h,
            v: frame.max_v / c.v,
        });
    }
    let width = frame.width;
    let mut rows = vec![vec![0u16; width]; planes.len()];
    let channels = layout.channels();
    for (y, out) in image
        .data
        .chunks_exact_mut(width * layout.bytes_per_pixel())
        .enumerate()
    {
        for (plane, row) in planes.iter().zip(rows.iter_mut()) {
            plane.row(y, row);
        }
        for (x, pixel) in out.chunks_exact_mut(channels * 2).enumerate() {
            let mut values = [0u16; 3];
            for (value, row) in values.iter_mut().zip(&rows) {
                *value = row[x];
            }
            if matches!(colour, Colour::Ycc) {
                let y = i32::from(values[0]);
                let cb = i32::from(values[1]) - 2048;
                let cr = i32::from(values[2]) - 2048;
                values = [
                    y + ((91_881 * cr + 32_768) >> 16),
                    y + ((-22_554 * cb - 46_802 * cr + 32_768) >> 16),
                    y + ((116_130 * cb + 32_768) >> 16),
                ]
                .map(|v| v.clamp(0, 4095) as u16);
            }
            for (slot, v) in pixel.as_chunks_mut::<2>().0.iter_mut().zip(values) {
                // The high bits again below, so that the brightest stays the brightest.
                *slot = (v << 4 | v >> 8).to_be_bytes();
            }
        }
    }
    Ok(image)
}
