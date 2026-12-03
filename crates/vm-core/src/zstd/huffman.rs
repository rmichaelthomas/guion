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
        let shift = 64 - self.max_bits;
        let table = &self.entries;
        let rounds = fourth.len() / 4;
        let mut lanes = first
            .chunks_exact_mut(4)
            .zip(second.chunks_exact_mut(4))
            .zip(third.chunks_exact_mut(4))
            .zip(fourth.chunks_exact_mut(4));
        // Four symbols per stream per round: 4 * 12 bits fit in the 56 a refill guarantees.
        for _ in 0..rounds {
            let (((o0, o1), o2), o3) = lanes.next().expect("rounds fit the segments");
            r0.refill();
            r1.refill();
            r2.refill();
            r3.refill();
            for step in 0..4 {
                let e0 = table[(r0.top() >> shift) as usize & 0xFFF];
                let e1 = table[(r1.top() >> shift) as usize & 0xFFF];
                let e2 = table[(r2.top() >> shift) as usize & 0xFFF];
                let e3 = table[(r3.top() >> shift) as usize & 0xFFF];
                r0.consume(u32::from(e0 >> 8));
                r1.consume(u32::from(e1 >> 8));
                r2.consume(u32::from(e2 >> 8));
                r3.consume(u32::from(e3 >> 8));
                o0[step] = e0 as u8;
                o1[step] = e1 as u8;
                o2[step] = e2 as u8;
                o3[step] = e3 as u8;
            }
        }
        let at = rounds * 4;
        let max = self.max_bits;
        for (reader, segment_out) in [&mut r0, &mut r1, &mut r2, &mut r3]
            .into_iter()
            .zip([first, second, third, fourth])
        {
            for slot in segment_out[at..].iter_mut() {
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
