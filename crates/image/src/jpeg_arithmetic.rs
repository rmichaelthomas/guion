//! The arithmetic coding of JPEG (ITU T.81 annexes D and F), as `jdarith.c` decodes it.

use crate::jpeg::ZIGZAG;

/// The probability states of table D.2: Qe, the state after the less probable and after the more
/// probable symbol, and whether the sense of "more probable" changes.
const STATES: [(u16, u8, u8, bool); 114] = [
    (0x5a1d, 1, 1, true),
    (0x2586, 14, 2, false),
    (0x1114, 16, 3, false),
    (0x080b, 18, 4, false),
    (0x03d8, 20, 5, false),
    (0x01da, 23, 6, false),
    (0x00e5, 25, 7, false),
    (0x006f, 28, 8, false),
    (0x0036, 30, 9, false),
    (0x001a, 33, 10, false),
    (0x000d, 35, 11, false),
    (0x0006, 9, 12, false),
    (0x0003, 10, 13, false),
    (0x0001, 12, 13, false),
    (0x5a7f, 15, 15, true),
    (0x3f25, 36, 16, false),
    (0x2cf2, 38, 17, false),
    (0x207c, 39, 18, false),
    (0x17b9, 40, 19, false),
    (0x1182, 42, 20, false),
    (0x0cef, 43, 21, false),
    (0x09a1, 45, 22, false),
    (0x072f, 46, 23, false),
    (0x055c, 48, 24, false),
    (0x0406, 49, 25, false),
    (0x0303, 51, 26, false),
    (0x0240, 52, 27, false),
    (0x01b1, 54, 28, false),
    (0x0144, 56, 29, false),
    (0x00f5, 57, 30, false),
    (0x00b7, 59, 31, false),
    (0x008a, 60, 32, false),
    (0x0068, 62, 33, false),
    (0x004e, 63, 34, false),
    (0x003b, 32, 35, false),
    (0x002c, 33, 9, false),
    (0x5ae1, 37, 37, true),
    (0x484c, 64, 38, false),
    (0x3a0d, 65, 39, false),
    (0x2ef1, 67, 40, false),
    (0x261f, 68, 41, false),
    (0x1f33, 69, 42, false),
    (0x19a8, 70, 43, false),
    (0x1518, 72, 44, false),
    (0x1177, 73, 45, false),
    (0x0e74, 74, 46, false),
    (0x0bfb, 75, 47, false),
    (0x09f8, 77, 48, false),
    (0x0861, 78, 49, false),
    (0x0706, 79, 50, false),
    (0x05cd, 48, 51, false),
    (0x04de, 50, 52, false),
    (0x040f, 50, 53, false),
    (0x0363, 51, 54, false),
    (0x02d4, 52, 55, false),
    (0x025c, 53, 56, false),
    (0x01f8, 54, 57, false),
    (0x01a4, 55, 58, false),
    (0x0160, 56, 59, false),
    (0x0125, 57, 60, false),
    (0x00f6, 58, 61, false),
    (0x00cb, 59, 62, false),
    (0x00ab, 61, 63, false),
    (0x008f, 61, 32, false),
    (0x5b12, 65, 65, true),
    (0x4d04, 80, 66, false),
    (0x412c, 81, 67, false),
    (0x37d8, 82, 68, false),
    (0x2fe8, 83, 69, false),
    (0x293c, 84, 70, false),
    (0x2379, 86, 71, false),
    (0x1edf, 87, 72, false),
    (0x1aa9, 87, 73, false),
    (0x174e, 72, 74, false),
    (0x1424, 72, 75, false),
    (0x119c, 74, 76, false),
    (0x0f6b, 74, 77, false),
    (0x0d51, 75, 78, false),
    (0x0bb6, 77, 79, false),
    (0x0a40, 77, 48, false),
    (0x5832, 80, 81, true),
    (0x4d1c, 88, 82, false),
    (0x438e, 89, 83, false),
    (0x3bdd, 90, 84, false),
    (0x34ee, 91, 85, false),
    (0x2eae, 92, 86, false),
    (0x299a, 93, 87, false),
    (0x2516, 86, 71, false),
    (0x5570, 88, 89, true),
    (0x4ca9, 95, 90, false),
    (0x44d9, 96, 91, false),
    (0x3e22, 97, 92, false),
    (0x3824, 99, 93, false),
    (0x32b4, 99, 94, false),
    (0x2e17, 93, 86, false),
    (0x56a8, 95, 96, true),
    (0x4f46, 101, 97, false),
    (0x47e5, 102, 98, false),
    (0x41cf, 103, 99, false),
    (0x3c3d, 104, 100, false),
    (0x375e, 99, 93, false),
    (0x5231, 105, 102, false),
    (0x4c0f, 106, 103, false),
    (0x4639, 107, 104, false),
    (0x415e, 103, 99, false),
    (0x5627, 105, 106, true),
    (0x50e7, 108, 107, false),
    (0x4b85, 109, 103, false),
    (0x5597, 110, 109, false),
    (0x504f, 111, 107, false),
    (0x5a10, 110, 111, true),
    (0x5522, 112, 109, false),
    (0x59eb, 112, 111, true),
    (0x5a1d, 113, 113, false),
];

/// The state that stays: probability one half.
const FIXED: u8 = 113;

/// How a table's statistics are conditioned (the DAC marker).
#[derive(Clone, Copy)]
pub(crate) struct Conditioning {
    pub low: u8,
    pub high: u8,
    pub k: u8,
}

impl Default for Conditioning {
    fn default() -> Conditioning {
        Conditioning {
            low: 0,
            high: 1,
            k: 5,
        }
    }
}

/// The state of one scan's decoder.
pub(crate) struct Arithmetic<'a> {
    data: &'a [u8],
    pub at: usize,
    code: i64,
    interval: i64,
    shift: i32,
    /// Zero bytes given past the end of the file.
    pub padded: usize,
    dc: Vec<[u8; 64]>,
    ac: Vec<[u8; 256]>,
    /// Each component's last DC value and the context the next one is read in.
    last: [i32; 4],
    context: [usize; 4],
}

impl<'a> Arithmetic<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Arithmetic<'a> {
        Arithmetic {
            data,
            at,
            code: 0,
            interval: 0,
            shift: -16,
            padded: 0,
            dc: vec![[0; 64]; 16],
            ac: vec![[0; 256]; 16],
            last: [0; 4],
            context: [0; 4],
        }
    }

    /// Steps over the restart marker that must come next and starts afresh.
    pub fn restart(&mut self) {
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                break;
            }
            if self.data[self.at] == 0xFF && !matches!(self.data[self.at + 1], 0 | 0xFF) {
                break;
            }
            self.at += 1;
        }
        *self = Arithmetic::new(self.data, self.at);
    }

    /// The next byte of the scan; zeros from the marker that ends it on.
    fn byte(&mut self) -> u8 {
        match self.data.get(self.at) {
            Some(&0xFF) => {
                let mut next = self.at + 1;
                while self.data.get(next) == Some(&0xFF) {
                    next += 1;
                }
                if self.data.get(next) == Some(&0) {
                    self.at = next + 1;
                    0xFF
                } else {
                    0
                }
            }
            Some(&byte) => {
                self.at += 1;
                byte
            }
            None => {
                self.padded += 1;
                0
            }
        }
    }

    /// One binary decision in the context whose state is `state`.
    fn decide(&mut self, state: &mut u8) -> bool {
        while self.interval < 0x8000 {
            self.shift -= 1;
            if self.shift < 0 {
                let byte = self.byte();
                self.code = (self.code << 8 | i64::from(byte)) & 0xFFFF_FFFF;
                self.shift += 8;
                if self.shift < 0 {
                    self.shift += 1;
                    if self.shift == 0 {
                        self.interval = 0x8000;
                    }
                }
            }
            self.interval <<= 1;
        }
        let held = *state;
        let (qe, after_less, after_more, switch) = STATES[usize::from(held & 0x7F).min(113)];
        let qe = i64::from(qe);
        let sense = held & 0x80;
        let less = sense ^ after_less ^ if switch { 0x80 } else { 0 };
        let more = sense ^ after_more;
        let mut symbol = sense != 0;
        self.interval -= qe;
        let bound = self.interval << self.shift;
        if self.code >= bound {
            self.code -= bound;
            if self.interval < qe {
                *state = more;
            } else {
                *state = less;
                symbol = !symbol;
            }
            self.interval = qe;
        } else if self.interval < 0x8000 {
            if self.interval < qe {
                *state = less;
                symbol = !symbol;
            } else {
                *state = more;
            }
        }
        symbol
    }

    fn fixed(&mut self) -> bool {
        self.decide(&mut { FIXED })
    }

    /// The bits below the leading bit `top`, all read in one context.
    fn below(&mut self, top: i32, state: &mut u8) -> i32 {
        let (mut value, mut bit) = (top, top >> 1);
        while bit != 0 {
            if self.decide(state) {
                value |= bit;
            }
            bit >>= 1;
        }
        value
    }

    /// A component's next DC value (F.2.4.1); `None` when the data cannot be one.
    pub fn dc(&mut self, component: usize, table: usize, how: Conditioning) -> Option<i32> {
        let mut stats = self.dc[table];
        let mut at = self.context[component];
        if !self.decide(&mut stats[at]) {
            self.context[component] = 0;
        } else {
            let negative = self.decide(&mut stats[at + 1]);
            at += 2 + usize::from(negative);
            let mut magnitude = i32::from(self.decide(&mut stats[at]));
            if magnitude != 0 {
                at = 20;
                while self.decide(&mut stats[at]) {
                    magnitude <<= 1;
                    if magnitude == 0x8000 {
                        return None;
                    }
                    at += 1;
                }
            }
            self.context[component] = if magnitude < (1 << how.low) >> 1 {
                0
            } else if magnitude > (1 << how.high) >> 1 {
                12 + usize::from(negative) * 4
            } else {
                4 + usize::from(negative) * 4
            };
            let value = self.below(magnitude, &mut stats[at + 14]) + 1;
            let value = if negative { -value } else { value };
            self.last[component] = (self.last[component] + value) & 0xFFFF;
        }
        self.dc[table] = stats;
        Some(i32::from(self.last[component] as i16))
    }

    /// The size and sign of a coefficient at place `k`, whose first two decisions are at `at`.
    fn coefficient(
        &mut self,
        stats: &mut [u8; 256],
        at: usize,
        k: usize,
        how: Conditioning,
    ) -> Option<i32> {
        let negative = self.fixed();
        let mut at = at + 2;
        let mut magnitude = i32::from(self.decide(&mut stats[at]));
        if magnitude != 0 && self.decide(&mut stats[at]) {
            magnitude <<= 1;
            at = if k <= usize::from(how.k) { 189 } else { 217 };
            while self.decide(&mut stats[at]) {
                magnitude <<= 1;
                if magnitude == 0x8000 {
                    return None;
                }
                at += 1;
            }
        }
        let value = self.below(magnitude, &mut stats[at + 14]) + 1;
        Some(if negative { -value } else { value })
    }

    /// The coefficients of places `start` to `end` of a block, in their first scan.
    pub fn ac(
        &mut self,
        table: usize,
        how: Conditioning,
        (start, end): (usize, usize),
        low: u32,
        block: &mut [i16],
    ) -> Option<()> {
        let mut stats = self.ac[table];
        let mut k = start;
        while k <= end {
            let mut at = 3 * (k - 1);
            if self.decide(&mut stats[at]) {
                break;
            }
            while !self.decide(&mut stats[at + 1]) {
                at += 3;
                k += 1;
                if k > end {
                    return None;
                }
            }
            let value = self.coefficient(&mut stats, at, k, how)?;
            block[ZIGZAG[k]] = (value << low) as i16;
            k += 1;
        }
        self.ac[table] = stats;
        Some(())
    }

    /// A later bit of a DC value.
    pub fn refine_dc(&mut self, low: u32, block: &mut [i16]) {
        if self.fixed() {
            block[0] |= 1 << low;
        }
    }

    /// A later bit of AC values already partly known (G.1.3.3).
    pub fn refine_ac(
        &mut self,
        table: usize,
        (start, end): (usize, usize),
        low: u32,
        block: &mut [i16],
    ) -> Option<()> {
        let mut stats = self.ac[table];
        let (plus, minus) = (1i16 << low, -(1i16 << low));
        // The last place an earlier scan gave a value.
        let known = (1..=end)
            .rev()
            .find(|&k| block[ZIGZAG[k]] != 0)
            .unwrap_or(0);
        let mut k = start;
        while k <= end {
            let mut at = 3 * (k - 1);
            if k > known && self.decide(&mut stats[at]) {
                break;
            }
            loop {
                let value = &mut block[ZIGZAG[k]];
                if *value != 0 {
                    if self.decide(&mut stats[at + 2]) {
                        *value = value.wrapping_add(if *value < 0 { minus } else { plus });
                    }
                    break;
                }
                if self.decide(&mut stats[at + 1]) {
                    *value = if self.fixed() { minus } else { plus };
                    break;
                }
                at += 3;
                k += 1;
                if k > end {
                    return None;
                }
            }
            k += 1;
        }
        self.ac[table] = stats;
        Some(())
    }
}
