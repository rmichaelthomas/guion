//! Huffman coding of literals: reading and building decoding tables from the weights a block
//! carries, decoding one or four interleaved streams, and (for the encoder) building
//! length-limited codes and writing their weights.

use super::bits::RevReader;
use super::fse::{build_table, read_norm_count, Fallible, FseTable};

pub const MAX_BITS: u32 = 12;
/// The longest code the encoder builds; libzstd's default for literals.
pub const ENCODE_MAX_BITS: u32 = 11;

/// A single-symbol decoding table: entry `(symbol, bits)` for each `max_bits`-bit prefix.
#[derive(Clone)]
pub struct HufTable {
    pub max_bits: u32,
    /// `symbol | (bits << 8)`.
    pub entries: Box<[u16; 4096]>,
    /// The weights the table was built from (symbol 0 up to the last symbol), kept so the
    /// encoder can reuse a dictionary's table.
    pub weights: Vec<u8>,
    /// Built the first time four streams are decoded: for each `max_bits`-bit prefix, the
    /// first symbol, a second symbol when its code fits in the bits left, the bits both take
    /// and how many symbols there are: `s1 | s2 << 8 | bits << 16 | count << 24`.
    pairs: std::cell::OnceCell<Box<[u32; 4096]>>,
}

/// Decodes the FSE-compressed weights of a Huffman tree description.
fn decode_compressed_weights(table: &FseTable, stream: &[u8]) -> Fallible<Vec<u8>> {
    let mut reader = RevReader::new(stream).ok_or("a Huffman weight stream has no end marker")?;
    reader.refill();
    let mut state1 = reader.read(table.log) as usize;
    let mut state2 = reader.read(table.log) as usize;
    let mut weights = Vec::with_capacity(256);
    loop {
        if weights.len() > 255 {
            return Err("a Huffman tree describes more than 255 weights");
        }
        reader.refill();
        let cell = table.cells[state1];
        weights.push(cell.symbol);
        state1 = cell.base as usize + reader.read(u32::from(cell.nbits)) as usize;
        if reader.overran() {
            weights.push(table.cells[state2].symbol);
            break;
        }
        let cell = table.cells[state2];
        weights.push(cell.symbol);
        state2 = cell.base as usize + reader.read(u32::from(cell.nbits)) as usize;
        if reader.overran() {
            weights.push(table.cells[state1].symbol);
            break;
        }
    }
    if weights.len() > 255 {
        return Err("a Huffman tree describes more than 255 weights");
    }
    Ok(weights)
}

/// One round of one stream's fast path: reloads the word the next bits sit in and reads four
/// lookups from it by an offset (7 bits already read plus 4 * 12 fit in 64); a lookup gives two
/// symbols when both codes fit in the bits it looks at. Does nothing and returns false when the
/// stream has no whole word left or the segment has no room for 16 more bytes. The four streams
/// are taken one after another, so each needs few registers, and the processor overlaps them.
#[inline(always)]
fn pair_round(
    pairs: &[u32; 4096],
    data: &[u8],
    place: &mut (usize, u32),
    segment: &mut [u8],
    op: &mut usize,
) -> bool {
    let end = place.0.wrapping_sub((place.1 >> 3) as usize);
    if end < 8 || *op + 16 > segment.len() {
        return false;
    }
    let mut read = place.1 & 7;
    let value = u64::from_le_bytes(data[end - 8..end].try_into().expect("eight bytes"));
    let window: &mut [u8; 16] = (&mut segment[*op..*op + 16])
        .try_into()
        .expect("sixteen bytes");
    let mut at = 0usize;
    for _ in 0..4 {
        let entry = pairs[(value.wrapping_shl(read) >> 52) as usize];
        // The high bits of `read` collect the symbol counts; only its low six bits are used.
        read = read.wrapping_add(entry >> 16);
        at &= 7;
        window[at..at + 2].copy_from_slice(&(entry as u16).to_le_bytes());
        at += (entry >> 24) as usize;
    }
    *op += at;
    *place = (end, read & 63);
    true
}

impl HufTable {
    /// Builds a table from the weights of symbols 0 to n-2; the last symbol's weight is implied.
    pub fn from_weights(listed: &[u8]) -> Fallible<Self> {
        let mut sum: u32 = 0;
        for &weight in listed {
            if u32::from(weight) > MAX_BITS {
                return Err("a Huffman weight is above the maximum code length");
            }
            if weight > 0 {
                sum += 1 << (weight - 1);
            }
        }
        if sum == 0 {
            return Err("a Huffman tree has no symbols");
        }
        let log = 32 - sum.leading_zeros();
        if log > MAX_BITS {
            return Err("a Huffman tree is deeper than the maximum code length");
        }
        let rest = (1u32 << log) - sum;
        if !rest.is_power_of_two() {
            return Err("a Huffman tree's weights do not complete a prefix code");
        }
        let last = 32 - rest.leading_zeros();
        let mut weights = listed.to_vec();
        weights.push(last as u8);
        let mut start = [0u32; 14];
        for &weight in &weights {
            if weight > 0 {
                start[weight as usize] += 1 << (weight - 1);
            }
        }
        let mut next = 0u32;
        for slot in start.iter_mut().skip(1) {
            let width = *slot;
            *slot = next;
            next += width;
        }
        let mut entries = Box::new([0u16; 4096]);
        for (symbol, &weight) in weights.iter().enumerate() {
            if weight == 0 {
                continue;
            }
            let bits = log + 1 - u32::from(weight);
            let width = 1usize << (weight - 1);
            let at = start[weight as usize] as usize;
            start[weight as usize] += width as u32;
            let entry = symbol as u16 | ((bits as u16) << 8);
            entries[at..at + width].fill(entry);
        }
        Ok(HufTable {
            max_bits: log,
            entries,
            weights,
            pairs: std::cell::OnceCell::new(),
        })
    }

    /// Reads a tree description from the front of `input`: its table and the bytes used.
    pub fn read(input: &[u8]) -> Fallible<(Self, usize)> {
        let header = *input.first().ok_or("a Huffman tree description is empty")?;
        if header >= 128 {
            let count = usize::from(header) - 127;
            let bytes = count.div_ceil(2);
            let body = input
                .get(1..1 + bytes)
                .ok_or("a Huffman tree description is cut short")?;
            let mut listed = Vec::with_capacity(count);
            for index in 0..count {
                let byte = body[index / 2];
                listed.push(if index % 2 == 0 { byte >> 4 } else { byte & 15 });
            }
            Ok((Self::from_weights(&listed)?, 1 + bytes))
        } else {
            let size = usize::from(header);
            if size == 0 {
                return Err("a Huffman tree description has no weights");
            }
            let body = input
                .get(1..1 + size)
                .ok_or("a Huffman tree description is cut short")?;
            let (norm, used) = read_norm_count(body, 12, 6)?;
            let table = build_table(&norm)?;
            let listed = decode_compressed_weights(&table, &body[used..])?;
            Ok((Self::from_weights(&listed)?, 1 + size))
        }
    }

    /// Decodes `out.len()` symbols from one stream.
    pub fn decode_1x(&self, stream: &[u8], out: &mut [u8]) -> Fallible<()> {
        let mut reader = RevReader::new(stream).ok_or("a literals stream has no end marker")?;
        let max = self.max_bits;
        let table = &self.entries;
        let mut chunks = out.chunks_exact_mut(4);
        for chunk in &mut chunks {
            reader.refill();
            for slot in chunk.iter_mut() {
                let entry = table[reader.peek(max) as usize];
                reader.consume(u32::from(entry >> 8));
                *slot = entry as u8;
            }
        }
        for slot in chunks.into_remainder() {
            reader.refill();
            let entry = table[reader.peek(max) as usize];
            reader.consume(u32::from(entry >> 8));
            *slot = entry as u8;
        }
        if reader.overran() || !reader.at_start() {
            return Err("a literals stream does not end where its symbols do");
        }
        Ok(())
    }

    fn build_pairs(&self) -> Box<[u32; 4096]> {
        // Indexed by 12 bits whatever the longest code is: a table of fewer bits is read at the
        // prefix of the index.
        let spare = MAX_BITS - self.max_bits;
        let mut pairs = Box::new([0u32; 4096]);
        for (index, slot) in pairs.iter_mut().enumerate() {
            let first = self.entries[index >> spare];
            let first_bits = u32::from(first >> 8);
            let mut bits = first_bits;
            let mut count = 1u32;
            let mut second = 0u32;
            let left = MAX_BITS - first_bits;
            if left > 0 {
                // What follows the first code is known only in its top `left` bits; a code
                // that fits in them is the same whatever the bits after it are.
                let next = self.entries[((index << first_bits) & 0xFFF) >> spare];
                if u32::from(next >> 8) <= left {
                    second = u32::from(next & 0xFF);
                    bits += u32::from(next >> 8);
                    count = 2;
                }
            }
            // The two symbols in the low half; the bits both codes take, then how many symbols.
            // The count sits above the bits so that the bits can be added up with the count
            // riding along: only the low six bits of a sum are ever used.
            *slot = u32::from(first & 0xFF) | (second << 8) | ((bits | (count << 8)) << 16);
        }
        pairs
    }

    /// Decodes four streams whose outputs are consecutive segments of `out`.
    pub fn decode_4x(&self, streams: [&[u8]; 4], out: &mut [u8]) -> Fallible<()> {
        let segment = out.len().div_ceil(4);
        if segment * 3 > out.len() {
            return Err("a four-stream literals section is too short for four streams");
        }
        let (first, rest) = out.split_at_mut(segment);
        let (second, rest) = rest.split_at_mut(segment);
        let (third, fourth) = rest.split_at_mut(segment);
        let mut r0 = RevReader::new(streams[0]).ok_or("a literals stream has no end marker")?;
        let mut r1 = RevReader::new(streams[1]).ok_or("a literals stream has no end marker")?;
        let mut r2 = RevReader::new(streams[2]).ok_or("a literals stream has no end marker")?;
        let mut r3 = RevReader::new(streams[3]).ok_or("a literals stream has no end marker")?;
        let table = &self.entries;
        let mut ops = [0usize; 4];
        // While every stream holds a whole word and room for 16 more bytes, a round reloads the
        // word the next bits sit in and reads four lookups from it by an offset (7 bits already
        // read plus 4 * 12 fit in 64); a lookup gives two symbols when both codes fit in the
        // bits it looks at.
        if let (Some(mut p0), Some(mut p1), Some(mut p2), Some(mut p3)) = (
            r0.word_position(),
            r1.word_position(),
            r2.word_position(),
            r3.word_position(),
        ) {
            let pairs = self.pairs.get_or_init(|| self.build_pairs());
            let mut alive = true;
            while alive {
                alive = pair_round(pairs, streams[0], &mut p0, first, &mut ops[0]);
                alive |= pair_round(pairs, streams[1], &mut p1, second, &mut ops[1]);
                alive |= pair_round(pairs, streams[2], &mut p2, third, &mut ops[2]);
                alive |= pair_round(pairs, streams[3], &mut p3, fourth, &mut ops[3]);
            }
            r0 = RevReader::at_word_position(streams[0], p0.0, p0.1);
            r1 = RevReader::at_word_position(streams[1], p1.0, p1.1);
            r2 = RevReader::at_word_position(streams[2], p2.0, p2.1);
            r3 = RevReader::at_word_position(streams[3], p3.0, p3.1);
        }
        let max = self.max_bits;
        for ((reader, segment_out), op) in [&mut r0, &mut r1, &mut r2, &mut r3]
            .into_iter()
            .zip([first, second, third, fourth])
            .zip(ops)
        {
            let mut chunks = segment_out[op..].chunks_exact_mut(4);
            for chunk in &mut chunks {
                reader.refill();
                for slot in chunk.iter_mut() {
                    let entry = table[reader.peek(max) as usize & 0xFFF];
                    reader.consume(u32::from(entry >> 8));
                    *slot = entry as u8;
                }
            }
            for slot in chunks.into_remainder() {
                reader.refill();
                let entry = table[reader.peek(max) as usize & 0xFFF];
                reader.consume(u32::from(entry >> 8));
                *slot = entry as u8;
            }
        }
        if [&r0, &r1, &r2, &r3]
            .iter()
            .any(|reader| reader.overran() || !reader.at_start())
        {
            return Err("a literals stream does not end where its symbols do");
        }
        Ok(())
    }
}
