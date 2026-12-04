//! The LZMA range decoder over a byte slice.

#[derive(Clone)]
pub struct RangeDecoder<'a> {
    pub data: &'a [u8],
    pub pos: usize,
    pub range: u32,
    pub code: u32,
}

pub const TOP: u32 = 1 << 24;

impl<'a> RangeDecoder<'a> {
    /// Starts decoding: the first of five initial bytes must be zero. None if the data is
    /// shorter than five bytes, Some(Err) if the first byte is not zero.
    pub fn new(data: &'a [u8]) -> Option<Result<RangeDecoder<'a>, ()>> {
        if data.len() < 5 {
            return None;
        }
        if data[0] != 0 {
            return Some(Err(()));
        }
        Some(Ok(RangeDecoder {
            data,
            pos: 5,
            range: 0xffff_ffff,
            code: u32::from_be_bytes([data[1], data[2], data[3], data[4]]),
        }))
    }

    #[inline(always)]
    pub fn normalize(&mut self) {
        if self.range < TOP {
            self.range <<= 8;
            let b = self.data.get(self.pos).copied().unwrap_or(0);
            self.pos += 1;
            self.code = (self.code << 8) | u32::from(b);
        }
    }

    #[inline(always)]
    pub fn bit(&mut self, p: &mut u16) -> u32 {
        self.normalize();
        let bound = (self.range >> 11) * u32::from(*p);
        if self.code < bound {
            self.range = bound;
            *p += (2048 - *p) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *p -= *p >> 5;
            1
        }
    }

    #[inline(always)]
    pub fn direct(&mut self, count: u32) -> u32 {
        let mut result = 0u32;
        for _ in 0..count {
            self.normalize();
            self.range >>= 1;
            self.code = self.code.wrapping_sub(self.range);
            let mask = 0u32.wrapping_sub(self.code >> 31);
            self.code = self.code.wrapping_add(self.range & mask);
            result = (result << 1).wrapping_add(mask.wrapping_add(1));
        }
        result
    }

    /// True when the data was read past its end.
    #[inline(always)]
    pub fn overrun(&self) -> bool {
        self.pos > self.data.len()
    }

    /// True when the decoder ended cleanly on its last byte.
    pub fn finished(&mut self) -> bool {
        self.normalize();
        self.code == 0 && self.pos == self.data.len()
    }
}
