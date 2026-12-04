//! The LZMA range encoder and the price tables the encoder's choices are made with.

use super::model::PROB_INIT;

const fn price_table() -> [u8; 128] {
    let mut table = [0u8; 128];
    let mut i = 8u32;
    while i < 2048 {
        let mut w = i;
        let mut bit_count = 0u32;
        let mut j = 0;
        while j < 4 {
            w *= w;
            bit_count <<= 1;
            while w >= (1 << 16) {
                w >>= 1;
                bit_count += 1;
            }
            j += 1;
        }
        table[(i >> 4) as usize] = (11 * 16 - 15 - bit_count) as u8;
        i += 16;
    }
    table
}

static PRICES: [u8; 128] = price_table();

pub const INFINITY_PRICE: u32 = 1 << 30;

#[inline(always)]
pub fn bit_price(prob: u16, bit: u32) -> u32 {
    u32::from(PRICES[((u32::from(prob) ^ (0u32.wrapping_sub(bit) & 2047)) >> 4) as usize])
}

#[inline(always)]
pub fn bit0_price(prob: u16) -> u32 {
    u32::from(PRICES[(prob >> 4) as usize])
}

#[inline(always)]
pub fn bit1_price(prob: u16) -> u32 {
    u32::from(PRICES[((prob ^ 2047) >> 4) as usize])
}

pub fn bittree_price(probs: &[u16], levels: u32, symbol: u32) -> u32 {
    let mut price = 0;
    let mut symbol = symbol + (1 << levels);
    while symbol != 1 {
        let bit = symbol & 1;
        symbol >>= 1;
        price += bit_price(probs[symbol as usize], bit);
    }
    price
}

pub fn bittree_reverse_price(probs: &[u16], levels: u32, mut symbol: u32) -> u32 {
    let mut price = 0;
    let mut index = 1usize;
    for _ in 0..levels {
        let bit = symbol & 1;
        symbol >>= 1;
        price += bit_price(probs[index], bit);
        index = (index << 1) + bit as usize;
    }
    price
}

pub fn direct_price(bits: u32) -> u32 {
    bits << 4
}

const TOP: u32 = 1 << 24;

pub struct RangeEncoder {
    low: u64,
    range: u32,
    cache: u8,
    cache_size: u64,
    pub out: Vec<u8>,
}

impl RangeEncoder {
    pub fn new() -> RangeEncoder {
        RangeEncoder {
            low: 0,
            range: 0xffff_ffff,
            cache: 0,
            cache_size: 1,
            out: Vec::new(),
        }
    }

    /// Starts a new range-coded piece; what was in `out` stays.
    pub fn reset(&mut self) {
        self.low = 0;
        self.range = 0xffff_ffff;
        self.cache = 0;
        self.cache_size = 1;
    }

    #[inline(always)]
    fn shift_low(&mut self) {
        if (self.low as u32) < 0xff00_0000 || (self.low >> 32) != 0 {
            let carry = (self.low >> 32) as u8;
            let mut byte = self.cache;
            loop {
                self.out.push(byte.wrapping_add(carry));
                byte = 0xff;
                self.cache_size -= 1;
                if self.cache_size == 0 {
                    break;
                }
            }
            self.cache = ((self.low >> 24) & 0xff) as u8;
        }
        self.cache_size += 1;
        self.low = (self.low & 0x00ff_ffff) << 8;
    }

    #[inline(always)]
    pub fn bit(&mut self, prob: &mut u16, bit: u32) {
        let bound = (self.range >> 11) * u32::from(*prob);
        if bit == 0 {
            self.range = bound;
            *prob += (2048 - *prob) >> 5;
        } else {
            self.low += u64::from(bound);
            self.range -= bound;
            *prob -= *prob >> 5;
        }
        if self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    pub fn bittree(&mut self, probs: &mut [u16], levels: u32, symbol: u32) {
        let mut m = 1usize;
        for i in (0..levels).rev() {
            let bit = (symbol >> i) & 1;
            self.bit(&mut probs[m], bit);
            m = (m << 1) + bit as usize;
        }
    }

    pub fn bittree_reverse(&mut self, probs: &mut [u16], levels: u32, mut symbol: u32) {
        let mut m = 1usize;
        for _ in 0..levels {
            let bit = symbol & 1;
            symbol >>= 1;
            self.bit(&mut probs[m], bit);
            m = (m << 1) + bit as usize;
        }
    }

    pub fn direct(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.range >>= 1;
            if (value >> i) & 1 != 0 {
                self.low += u64::from(self.range);
            }
            if self.range < TOP {
                self.range <<= 8;
                self.shift_low();
            }
        }
    }

    /// Writes out what is pending; the piece is complete.
    pub fn flush(&mut self) {
        for _ in 0..5 {
            self.shift_low();
        }
    }

    /// An upper bound of the bytes this piece will have once flushed.
    pub fn pending(&self) -> usize {
        self.out.len() + self.cache_size as usize + 5
    }
}

impl Default for RangeEncoder {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
pub const fn init_prob() -> u16 {
    PROB_INIT
}
