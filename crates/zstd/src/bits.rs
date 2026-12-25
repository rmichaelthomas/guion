//! Bit readers and writers for zstd's two stream shapes.
//!
//! The entropy-coded streams (Huffman literals, FSE sequences, FSE-compressed Huffman weights)
//! are written forward, least significant bit first, ending in a single set "sentinel" bit, and
//! read backward from that bit. [`RevReader`] reads them and [`BitWriter`] writes them. The FSE
//! table headers are plain forward bit fields, read by [`FwdReader`].

/// Reads a stream backward from its sentinel bit. The next bits to read sit at the top of
/// `container`.
#[derive(Clone, Copy)]
pub struct RevReader<'a> {
    data: &'a [u8],
    /// Bytes `data[..pos]` have not been loaded into `container` yet.
    pos: usize,
    container: u64,
    /// Valid bits at the top of `container`. Negative once reads ran past the start of the
    /// stream (those reads yield zeros).
    bits: i32,
}

impl<'a> RevReader<'a> {
    /// Starts at the sentinel bit of the last byte. `None` for an empty stream or one whose
    /// last byte is zero (it has no sentinel).
    pub fn new(data: &'a [u8]) -> Option<Self> {
        let last = *data.last()?;
        if last == 0 {
            return None;
        }
        let mut reader = RevReader {
            data,
            pos: data.len(),
            container: 0,
            bits: 0,
        };
        reader.refill();
        // The zero padding above the sentinel and the sentinel itself carry no data.
        reader.consume(8 - (7 - last.leading_zeros()));
        Some(reader)
    }

    /// Loads whole bytes until at least 56 bits are valid, or the stream's start is reached.
    #[inline(always)]
    pub fn refill(&mut self) {
        if self.pos >= 8 {
            let word = u64::from_le_bytes(
                self.data[self.pos - 8..self.pos]
                    .try_into()
                    .expect("eight bytes"),
            );
            let have = self.bits as u32;
            self.container |= word >> have;
            let take = (63 - have) >> 3;
            self.pos -= take as usize;
            self.bits += (take * 8) as i32;
        } else {
            *self = self.refilled_slow();
        }
    }

    #[cold]
    #[inline(never)]
    fn refilled_slow(mut self) -> Self {
        // By value, so that a reader in a loop stays in registers.
        while self.bits <= 56 && self.pos > 0 {
            self.pos -= 1;
            self.container |= u64::from(self.data[self.pos]) << (56 - self.bits);
            self.bits += 8;
        }
        self
    }

    /// The container: the next bits to read are at its top.
    #[inline(always)]
    pub fn top(&self) -> u64 {
        self.container
    }

    /// The next `count` bits (0 to 63) without consuming them.
    #[inline(always)]
    pub fn peek(&self, count: u32) -> u64 {
        (self.container >> 1) >> (63 - count)
    }

    #[inline(always)]
    pub fn consume(&mut self, count: u32) {
        self.container <<= count;
        self.bits -= count as i32;
    }

    /// Reads `count` bits (0 to 56). The caller refills often enough.
    #[inline(always)]
    pub fn read(&mut self, count: u32) -> u64 {
        let value = self.peek(count);
        self.consume(count);
        value
    }

    /// Whether more bits were read than the stream holds.
    #[inline(always)]
    pub fn overran(&self) -> bool {
        self.bits < 0
    }

    /// Whether every bit of the stream has been read, and none past it.
    #[inline(always)]
    pub fn at_start(&self) -> bool {
        self.pos == 0 && self.bits == 0
    }

    /// The reader taken apart into its stream, the bytes not yet loaded, the container and the
    /// bits valid in it, for a loop that keeps them in registers.
    #[inline(always)]
    pub fn into_parts(self) -> (&'a [u8], usize, u64, i32) {
        (self.data, self.pos, self.container, self.bits)
    }

    /// The place reached, as (bytes before the end of the word the next bits sit in, bits of
    /// that word's top already read), for loops that reload a whole word each round. `None`
    /// when reads ran past the start.
    #[inline]
    pub fn word_position(&self) -> Option<(usize, u32)> {
        if self.bits < 0 {
            return None;
        }
        let total = self.pos * 8 + self.bits as usize;
        let end = total.div_ceil(8);
        Some((end, (end * 8 - total) as u32))
    }

    /// The reader positioned where [`word_position`](Self::word_position) said.
    pub fn at_word_position(data: &'a [u8], end: usize, read: u32) -> Self {
        let mut reader = RevReader {
            data,
            pos: end,
            container: 0,
            bits: 0,
        };
        reader.refill();
        reader.consume(read);
        reader
    }

    /// Bits left in the stream, when none were over-read.
    pub fn remaining_bits(&self) -> i64 {
        self.pos as i64 * 8 + i64::from(self.bits)
    }
}

/// Reads little-endian bit fields from the start of a byte slice.
pub struct FwdReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> FwdReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        FwdReader { data, bit: 0 }
    }

    /// Reads `count` bits (at most 32). Bits past the end read as zero; check
    /// [`FwdReader::overran`] afterwards.
    pub fn read(&mut self, count: u32) -> u32 {
        let byte = self.bit >> 3;
        let mut word = [0u8; 8];
        if byte < self.data.len() {
            let take = (self.data.len() - byte).min(8);
            word[..take].copy_from_slice(&self.data[byte..byte + take]);
        }
        let value = (u64::from_le_bytes(word) >> (self.bit & 7)) & ((1u64 << count) - 1);
        self.bit += count as usize;
        value as u32
    }

    pub fn peek(&self, count: u32) -> u32 {
        let byte = self.bit >> 3;
        let mut word = [0u8; 8];
        if byte < self.data.len() {
            let take = (self.data.len() - byte).min(8);
            word[..take].copy_from_slice(&self.data[byte..byte + take]);
        }
        ((u64::from_le_bytes(word) >> (self.bit & 7)) & ((1u64 << count) - 1)) as u32
    }

    pub fn skip(&mut self, count: u32) {
        self.bit += count as usize;
    }

    pub fn overran(&self) -> bool {
        self.bit > self.data.len() * 8
    }

    /// Whole bytes touched so far.
    pub fn bytes_used(&self) -> usize {
        self.bit.div_ceil(8)
    }
}

/// Writes bit fields least significant bit first.
pub struct BitWriter {
    pub bytes: Vec<u8>,
    container: u64,
    count: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        BitWriter {
            bytes: Vec::new(),
            container: 0,
            count: 0,
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        BitWriter {
            bytes: Vec::with_capacity(capacity),
            container: 0,
            count: 0,
        }
    }

    /// Adds the low `bits` bits of `value` (at most 32 at a time; call [`BitWriter::flush`]
    /// between groups so the container never holds more than 64 bits).
    #[inline(always)]
    pub fn add(&mut self, value: u64, bits: u32) {
        self.container |= (value & ((1u64 << bits) - 1)) << self.count;
        self.count += bits;
    }

    /// Moves whole bytes of the container to the output.
    #[inline(always)]
    pub fn flush(&mut self) {
        let whole = (self.count >> 3) as usize;
        self.bytes
            .extend_from_slice(&self.container.to_le_bytes()[..whole]);
        // Shifting by 64 would overflow when no bits remain.
        self.container = if whole == 8 {
            0
        } else {
            self.container >> (whole * 8)
        };
        self.count &= 7;
    }

    /// Ends a backward stream: the sentinel bit, then zero padding to a byte.
    pub fn finish_with_sentinel(mut self) -> Vec<u8> {
        self.add(1, 1);
        self.flush();
        if self.count > 0 {
            self.bytes.push(self.container as u8);
        }
        self.bytes
    }

    /// Ends a forward bit field: zero padding to a byte.
    pub fn finish(mut self) -> Vec<u8> {
        self.flush();
        if self.count > 0 {
            self.bytes.push(self.container as u8);
        }
        self.bytes
    }

    pub fn bit_len(&self) -> usize {
        self.bytes.len() * 8 + self.count as usize
    }
}

/// A forward bit writer over a caller-owned buffer, for the hot encoding loops. The buffer must
/// be at least `limit + 16` bytes; once the output would pass `limit` the writer stops
/// advancing and reports [`SliceWriter::overflowed`].
pub struct SliceWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
    limit: usize,
    container: u64,
    count: u32,
}

impl<'a> SliceWriter<'a> {
    pub fn new(buf: &'a mut [u8], limit: usize) -> Self {
        assert!(buf.len() >= limit + 16);
        SliceWriter {
            buf,
            pos: 0,
            limit,
            container: 0,
            count: 0,
        }
    }

    /// Adds the low `bits` bits of `value`. The container holds at most 63 bits between flushes.
    #[inline(always)]
    pub fn add(&mut self, value: u64, bits: u32) {
        self.container |= (value & ((1u64 << bits) - 1)) << self.count;
        self.count += bits;
    }

    /// Adds `bits` bits of `value`, which the caller guarantees has no higher bits set.
    #[inline(always)]
    pub fn add_clean(&mut self, value: u64, bits: u32) {
        self.container |= value << self.count;
        self.count += bits;
    }

    #[inline(always)]
    pub fn flush(&mut self) {
        let at = self.pos.min(self.limit);
        self.buf[at..at + 8].copy_from_slice(&self.container.to_le_bytes());
        let whole = self.count >> 3;
        self.pos += whole as usize;
        self.container >>= whole * 8;
        self.count &= 7;
    }

    pub fn overflowed(&self) -> bool {
        self.pos > self.limit
    }

    /// Ends a backward stream (sentinel bit, padding) and returns its length, or `None` when it
    /// did not fit in `limit` bytes.
    pub fn finish_with_sentinel(mut self) -> Option<usize> {
        self.add(1, 1);
        self.flush();
        if self.count > 0 {
            let at = self.pos.min(self.limit);
            self.buf[at] = self.container as u8;
            self.pos += 1;
        }
        (self.pos <= self.limit).then_some(self.pos)
    }

    pub fn len(&self) -> usize {
        self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.pos == 0 && self.count == 0
    }
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backward_stream_reads_in_reverse_write_order() {
        let mut writer = BitWriter::new();
        let fields: Vec<(u64, u32)> = (1..40u32)
            .map(|n| ((u64::from(n) * 37) & ((1 << (n % 17)) - 1), n % 17))
            .collect();
        for &(value, bits) in &fields {
            writer.add(value, bits);
            writer.flush();
        }
        let bytes = writer.finish_with_sentinel();
        let mut reader = RevReader::new(&bytes).unwrap();
        for &(value, bits) in fields.iter().rev() {
            reader.refill();
            assert_eq!(reader.read(bits), value);
        }
        assert!(reader.at_start());
        assert!(!reader.overran());
    }

    #[test]
    fn a_stream_without_a_sentinel_is_refused() {
        assert!(RevReader::new(&[]).is_none());
        assert!(RevReader::new(&[1, 0]).is_none());
    }

    #[test]
    fn reading_past_the_start_is_detected() {
        let reader_bytes = BitWriter::new().finish_with_sentinel();
        let mut reader = RevReader::new(&reader_bytes).unwrap();
        assert!(reader.at_start());
        reader.read(1);
        assert!(reader.overran());
    }

    #[test]
    fn forward_fields_round_trip() {
        let mut writer = BitWriter::new();
        writer.add(5, 4);
        writer.add(0x1ff, 9);
        writer.add(1, 1);
        let bytes = writer.finish();
        let mut reader = FwdReader::new(&bytes);
        assert_eq!(reader.read(4), 5);
        assert_eq!(reader.read(9), 0x1ff);
        assert_eq!(reader.read(1), 1);
        assert_eq!(reader.bytes_used(), 2);
    }
}
