//! Estimating what each literal costs, from the statistics of a sliding window.

use super::util::fast_log2;

const MIN_UTF8_RATIO: f64 = 0.75;

fn parse_as_utf8(input: &[u8], size: usize) -> (i32, usize) {
    if input[0] & 0x80 == 0 {
        let symbol = i32::from(input[0]);
        if symbol > 0 {
            return (symbol, 1);
        }
    }
    if size > 1 && (input[0] & 0xE0) == 0xC0 && (input[1] & 0xC0) == 0x80 {
        let symbol = (i32::from(input[0] & 0x1F) << 6) | i32::from(input[1] & 0x3F);
        if symbol > 0x7F {
            return (symbol, 2);
        }
    }
    if size > 2
        && (input[0] & 0xF0) == 0xE0
        && (input[1] & 0xC0) == 0x80
        && (input[2] & 0xC0) == 0x80
    {
        let symbol = (i32::from(input[0] & 0x0F) << 12)
            | (i32::from(input[1] & 0x3F) << 6)
            | i32::from(input[2] & 0x3F);
        if symbol > 0x7FF {
            return (symbol, 3);
        }
    }
    if size > 3
        && (input[0] & 0xF8) == 0xF0
        && (input[1] & 0xC0) == 0x80
        && (input[2] & 0xC0) == 0x80
        && (input[3] & 0xC0) == 0x80
    {
        let symbol = (i32::from(input[0] & 0x07) << 18)
            | (i32::from(input[1] & 0x3F) << 12)
            | (i32::from(input[2] & 0x3F) << 6)
            | i32::from(input[3] & 0x3F);
        if symbol > 0xFFFF && symbol <= 0x10FFFF {
            return (symbol, 4);
        }
    }
    (0x110000 | i32::from(input[0]), 1)
}

pub fn is_mostly_utf8(
    data: &[u8],
    pos: usize,
    mask: usize,
    length: usize,
    min_fraction: f64,
) -> bool {
    let mut size_utf8 = 0usize;
    let mut i = 0usize;
    let mut window = [0u8; 4];
    while i < length {
        for (k, w) in window.iter_mut().enumerate() {
            *w = data[(pos + i + k) & mask];
        }
        let (symbol, bytes_read) = parse_as_utf8(&window, length - i);
        i += bytes_read;
        if symbol < 0x110000 {
            size_utf8 += bytes_read;
        }
    }
    size_utf8 as f64 > min_fraction * length as f64
}

fn utf8_position(last: usize, c: usize, clamp: usize) -> usize {
    if c < 128 {
        0
    } else if c >= 192 {
        1.min(clamp)
    } else if last < 0xE0 {
        0
    } else {
        2.min(clamp)
    }
}

fn decide_multi_byte_stats_level(pos: usize, len: usize, mask: usize, data: &[u8]) -> usize {
    let mut counts = [0usize; 3];
    let mut max_utf8 = 1usize;
    let mut last_c = 0usize;
    for i in 0..len {
        let c = data[(pos + i) & mask] as usize;
        counts[utf8_position(last_c, c, 2)] += 1;
        last_c = c;
    }
    if counts[2] < 500 {
        max_utf8 = 1;
    }
    if counts[1] + counts[2] < 25 {
        max_utf8 = 0;
    }
    max_utf8
}

fn estimate_bit_costs_for_literals_utf8(
    pos: usize,
    len: usize,
    mask: usize,
    data: &[u8],
    histogram: &mut [usize],
    cost: &mut [f32],
) {
    let max_utf8 = decide_multi_byte_stats_level(pos, len, mask, data);
    let window_half = 495usize;
    let in_window = window_half.min(len);
    let mut in_window_utf8 = [0usize; 3];
    for h in histogram[..3 * 256].iter_mut() {
        *h = 0;
    }
    {
        let mut last_c = 0usize;
        let mut utf8_pos = 0usize;
        for i in 0..in_window {
            let c = data[(pos + i) & mask] as usize;
            histogram[256 * utf8_pos + c] += 1;
            in_window_utf8[utf8_pos] += 1;
            utf8_pos = utf8_position(last_c, c, max_utf8);
            last_c = c;
        }
    }
    for i in 0..len {
        if i >= window_half {
            let c = if i < window_half + 1 {
                0
            } else {
                data[(pos + i - window_half - 1) & mask] as usize
            };
            let last_c = if i < window_half + 2 {
                0
            } else {
                data[(pos + i - window_half - 2) & mask] as usize
            };
            let utf8_pos2 = utf8_position(last_c, c, max_utf8);
            histogram[256 * utf8_pos2 + data[(pos + i - window_half) & mask] as usize] -= 1;
            in_window_utf8[utf8_pos2] -= 1;
        }
        if i + window_half < len {
            let c = data[(pos + i + window_half - 1) & mask] as usize;
            let last_c = data[(pos + i + window_half - 2) & mask] as usize;
            let utf8_pos2 = utf8_position(last_c, c, max_utf8);
            histogram[256 * utf8_pos2 + data[(pos + i + window_half) & mask] as usize] += 1;
            in_window_utf8[utf8_pos2] += 1;
        }
        let c = if i < 1 {
            0
        } else {
            data[(pos + i - 1) & mask] as usize
        };
        let last_c = if i < 2 {
            0
        } else {
            data[(pos + i - 2) & mask] as usize
        };
        let utf8_pos = utf8_position(last_c, c, max_utf8);
        let masked_pos = (pos + i) & mask;
        let mut histo = histogram[256 * utf8_pos + data[masked_pos] as usize];
        const PROLOGUE_LENGTH: usize = 2000;
        const MULTIPLIER: f64 = 0.35 / 2000.0;
        if histo == 0 {
            histo = 1;
        }
        let mut lit_cost = fast_log2(in_window_utf8[utf8_pos]) - fast_log2(histo);
        lit_cost += 0.02905;
        if lit_cost < 1.0 {
            lit_cost *= 0.5;
            lit_cost += 0.5;
        }
        if i < PROLOGUE_LENGTH {
            lit_cost += 0.35 + MULTIPLIER * i as f64;
        }
        cost[i] = lit_cost as f32;
    }
}

/// Estimates the bit cost of each of `len` literals at `pos` into `cost`.
pub fn estimate_bit_costs_for_literals(
    pos: usize,
    len: usize,
    mask: usize,
    data: &[u8],
    histogram: &mut [usize],
    cost: &mut [f32],
) {
    if is_mostly_utf8(data, pos, mask, len, MIN_UTF8_RATIO) {
        estimate_bit_costs_for_literals_utf8(pos, len, mask, data, histogram, cost);
        return;
    }
    let window_half = 2000usize;
    let mut in_window = window_half.min(len);
    for h in histogram[..256].iter_mut() {
        *h = 0;
    }
    for i in 0..in_window {
        histogram[data[(pos + i) & mask] as usize] += 1;
    }
    for i in 0..len {
        if i >= window_half {
            histogram[data[(pos + i - window_half) & mask] as usize] -= 1;
            in_window -= 1;
        }
        if i + window_half < len {
            histogram[data[(pos + i + window_half) & mask] as usize] += 1;
            in_window += 1;
        }
        let mut histo = histogram[data[(pos + i) & mask] as usize];
        if histo == 0 {
            histo = 1;
        }
        let mut lit_cost = fast_log2(in_window) - fast_log2(histo);
        lit_cost += 0.029;
        if lit_cost < 1.0 {
            lit_cost *= 0.5;
            lit_cost += 0.5;
        }
        cost[i] = lit_cost as f32;
    }
}
