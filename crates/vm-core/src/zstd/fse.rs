//! Finite State Entropy: normalized counts, decoding tables, encoding tables, and the cost model
//! the encoder uses to pick between table modes.

use super::bits::{BitWriter, FwdReader};

pub const LL_MAX_SYMBOL: usize = 35;
pub const ML_MAX_SYMBOL: usize = 52;
pub const OF_MAX_SYMBOL: usize = 31;
pub const LL_MAX_LOG: u32 = 9;
pub const ML_MAX_LOG: u32 = 9;
pub const OF_MAX_LOG: u32 = 8;
pub const LL_DEFAULT_LOG: u32 = 6;
pub const ML_DEFAULT_LOG: u32 = 6;
pub const OF_DEFAULT_LOG: u32 = 5;

pub const LL_DEFAULT_NORM: [i16; 36] = [
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
pub const ML_DEFAULT_NORM: [i16; 53] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];
pub const OF_DEFAULT_NORM: [i16; 29] = [
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];

pub const LL_BITS: [u8; 36] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11,
    12, 13, 14, 15, 16,
];
pub const LL_BASE: [u32; 36] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64,
    0x80, 0x100, 0x200, 0x400, 0x800, 0x1000, 0x2000, 0x4000, 0x8000, 0x10000,
];
pub const ML_BITS: [u8; 53] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
];
pub const ML_BASE: [u32; 53] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31, 32, 33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 0x83, 0x103, 0x203,
    0x403, 0x803, 0x1003, 0x2003, 0x4003, 0x8003, 0x10003,
];

/// One cell of a decoding table: read `nbits` bits and add them to `base` to get the next state.
#[derive(Clone, Copy, Default)]
pub struct FseCell {
    pub base: u16,
    pub nbits: u8,
    pub symbol: u8,
}

#[derive(Clone)]
pub struct FseTable {
    pub cells: Vec<FseCell>,
    pub log: u32,
}

/// Normalized counts: `counts[symbol]` is its share of `1 << log`, or -1 for a symbol that is
/// "less than one" and takes one cell at the top of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormCount {
    pub counts: Vec<i16>,
    pub log: u32,
}

pub type Fallible<T> = Result<T, &'static str>;

/// Reads a normalized-count header: returns the counts and the bytes the header occupied.
pub fn read_norm_count(
    input: &[u8],
    max_symbol: usize,
    max_log: u32,
) -> Fallible<(NormCount, usize)> {
    let mut bits = FwdReader::new(input);
    let log = bits.read(4) + 5;
    if log > max_log {
        return Err("an FSE table's accuracy log is above the limit for its stream");
    }
    let mut remaining: i32 = (1 << log) + 1;
    let mut threshold: i32 = 1 << log;
    let mut nbits = log + 1;
    let mut counts: Vec<i16> = Vec::with_capacity(max_symbol + 1);
    let mut previous_zero = false;
    while remaining > 1 && counts.len() <= max_symbol {
        if previous_zero {
            // A run of zero counts: two bits each, a value of 3 continues the run.
            loop {
                let run = bits.read(2);
                if counts.len() + run as usize > max_symbol + 1 {
                    return Err("an FSE table names a symbol above the stream's maximum");
                }
                counts.extend(std::iter::repeat_n(0, run as usize));
                if run != 3 {
                    break;
                }
            }
            if counts.len() > max_symbol {
                break;
            }
            if bits.overran() {
                return Err("an FSE table header ends early");
            }
        }
        let max = (2 * threshold - 1) - remaining;
        let low = bits.peek(nbits - 1) as i32;
        let mut count;
        if low < max {
            count = low;
            bits.skip(nbits - 1);
        } else {
            count = bits.peek(nbits) as i32;
            if count >= threshold {
                count -= max;
            }
            bits.skip(nbits);
        }
        count -= 1;
        remaining -= count.abs();
        counts.push(count as i16);
        previous_zero = count == 0;
        while remaining < threshold {
            nbits -= 1;
            threshold >>= 1;
        }
        if bits.overran() {
            return Err("an FSE table header ends early");
        }
    }
    if remaining != 1 {
        return Err("an FSE table's counts do not add up to its size");
    }
    if counts.len() > max_symbol + 1 {
        return Err("an FSE table names a symbol above the stream's maximum");
    }
    Ok((NormCount { counts, log }, bits.bytes_used()))
}

impl NormCount {
    pub fn from_slice(counts: &[i16], log: u32) -> Self {
        NormCount {
            counts: counts.to_vec(),
            log,
        }
    }
}

/// Builds the decoding table of `norm`.
pub fn build_table(norm: &NormCount) -> Fallible<FseTable> {
    let log = norm.log;
    let size = 1usize << log;
    let mut cells = vec![FseCell::default(); size];
    let mut next = [0u16; 256];
    let mut high = size - 1;
    for (symbol, &count) in norm.counts.iter().enumerate() {
        if count == -1 {
            cells[high].symbol = symbol as u8;
            high = high.saturating_sub(1);
            next[symbol] = 1;
        } else {
            next[symbol] = count as u16;
        }
    }
    let step = (size >> 1) + (size >> 3) + 3;
    let mask = size - 1;
    let mut position = 0usize;
    for (symbol, &count) in norm.counts.iter().enumerate() {
        for _ in 0..count.max(0) {
            cells[position].symbol = symbol as u8;
            position = (position + step) & mask;
            while position > high {
                position = (position + step) & mask;
            }
        }
    }
    if position != 0 {
        return Err("an FSE table's symbols do not fill its cells");
    }
    for cell in cells.iter_mut() {
        let symbol = cell.symbol as usize;
        let state = next[symbol];
        next[symbol] += 1;
        let nbits = log - (31 - u32::from(state).leading_zeros());
        cell.nbits = nbits as u8;
        cell.base = ((u32::from(state) << nbits) - size as u32) as u16;
    }
    Ok(FseTable { cells, log })
}

/// A decoding table of one repeated symbol: no bits are ever read.
pub fn rle_table(symbol: u8) -> FseTable {
    FseTable {
        cells: vec![FseCell {
            base: 0,
            nbits: 0,
            symbol,
        }],
        log: 0,
    }
}

/// The table a sequence stream's predefined mode names.
pub fn predefined_table(counts: &[i16], log: u32) -> FseTable {
    build_table(&NormCount::from_slice(counts, log))
        .expect("the predefined distributions are valid")
}

/// A sequence-decoding cell: the symbol's extra-bits count and baseline are folded in.
#[derive(Clone, Copy, Default)]
pub struct SeqCell {
    pub base_state: u16,
    pub nbits: u8,
    pub extra_bits: u8,
    pub value_base: u32,
}

/// Sequence tables are padded to the largest size any of them has, so an index masked to the
/// table's own size needs no bounds check.
pub const SEQ_CELLS: usize = 512;

#[derive(Clone)]
pub struct SeqTable {
    pub cells: Box<[SeqCell; SEQ_CELLS]>,
    pub log: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SeqKind {
    Literals,
    Offsets,
    Matches,
}

impl SeqTable {
    pub fn from_fse(table: &FseTable, kind: SeqKind) -> Fallible<Self> {
        let mut cells = Box::new([SeqCell::default(); SEQ_CELLS]);
        for (slot, cell) in cells.iter_mut().zip(&table.cells) {
            let symbol = cell.symbol as usize;
            let (extra_bits, value_base) = match kind {
                SeqKind::Literals => {
                    if symbol > LL_MAX_SYMBOL {
                        return Err("a literal-length table names a symbol above 35");
                    }
                    (LL_BITS[symbol], LL_BASE[symbol])
                }
                SeqKind::Matches => {
                    if symbol > ML_MAX_SYMBOL {
                        return Err("a match-length table names a symbol above 52");
                    }
                    (ML_BITS[symbol], ML_BASE[symbol])
                }
                SeqKind::Offsets => {
                    if symbol > OF_MAX_SYMBOL {
                        return Err("an offset table names a symbol above 31");
                    }
                    (symbol as u8, 1u32 << symbol)
                }
            };
            *slot = SeqCell {
                base_state: cell.base,
                nbits: cell.nbits,
                extra_bits,
                value_base,
            };
        }
        Ok(SeqTable {
            cells,
            log: table.log,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Encoding

/// The tables an encoder needs to push one symbol through a stream of states.
#[derive(Clone)]
pub struct FseEncoder {
    pub log: u32,
    /// Per symbol: `(delta_nb_bits, delta_find_state)`.
    transform: Vec<(u32, i32)>,
    /// Next-state table, indexed through `delta_find_state`.
    states: Vec<u16>,
    /// The normalized counts it was built from, kept for cost estimates.
    pub norm: Vec<i16>,
}

#[derive(Clone, Copy)]
pub struct EncodeState {
    pub value: u32,
}

impl FseEncoder {
    pub fn new(counts: &[i16], log: u32) -> Self {
        let size = 1usize << log;
        let mut cumul = vec![0u32; counts.len() + 1];
        let mut table_symbol = vec![0u8; size];
        let mut high = size - 1;
        for (symbol, &count) in counts.iter().enumerate() {
            if count == -1 {
                cumul[symbol + 1] = cumul[symbol] + 1;
                table_symbol[high] = symbol as u8;
                high = high.saturating_sub(1);
            } else {
                cumul[symbol + 1] = cumul[symbol] + count as u32;
            }
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mask = size - 1;
        let mut position = 0usize;
        for (symbol, &count) in counts.iter().enumerate() {
            for _ in 0..count.max(0) {
                table_symbol[position] = symbol as u8;
                position = (position + step) & mask;
                while position > high {
                    position = (position + step) & mask;
                }
            }
        }
        let mut states = vec![0u16; size];
        let mut fill = cumul.clone();
        for (state, &symbol) in table_symbol.iter().enumerate() {
            let slot = &mut fill[symbol as usize];
            states[*slot as usize] = (size + state) as u16;
            *slot += 1;
        }
        let mut transform = vec![(0u32, 0i32); counts.len()];
        let mut total = 0i32;
        for (symbol, &count) in counts.iter().enumerate() {
            match count {
                0 => {
                    transform[symbol].0 = ((log + 1) << 16) - size as u32;
                }
                1 | -1 => {
                    transform[symbol] = ((log << 16) - size as u32, total - 1);
                    total += 1;
                }
                _ => {
                    let max_bits_out = log - (31 - (count as u32 - 1).leading_zeros());
                    let min_state_plus = (count as u32) << max_bits_out;
                    transform[symbol] =
                        ((max_bits_out << 16) - min_state_plus, total - count as i32);
                    total += i32::from(count);
                }
            }
        }
        FseEncoder {
            log,
            transform,
            states,
            norm: counts.to_vec(),
        }
    }

    /// A table of a single repeated symbol: no bits are ever written.
    pub fn rle(symbol: usize) -> Self {
        let mut norm = vec![0i16; symbol + 1];
        norm[symbol] = 1;
        FseEncoder {
            log: 0,
            transform: vec![(0, 0); symbol + 1],
            states: vec![0, 0],
            norm,
        }
    }

    #[inline(always)]
    pub fn state_at(&self, index: usize) -> u32 {
        u32::from(self.states[index])
    }

    /// The most bits encoding `symbol` can take (the table log plus one for absent symbols).
    pub fn max_nb_bits(&self, symbol: usize) -> u32 {
        match self.transform.get(symbol) {
            Some(&(delta, _)) => (delta + 0xFFFF) >> 16,
            None => self.log + 1,
        }
    }

    #[inline(always)]
    pub fn transform_of(&self, symbol: usize) -> (u32, i32) {
        self.transform[symbol]
    }

    /// The state to start from for the first symbol encoded (the last symbol of the data).
    #[inline(always)]
    pub fn init_state(&self, symbol: usize) -> EncodeState {
        let (delta_bits, delta_find) = self.transform[symbol];
        let nbits_out = (delta_bits + (1 << 15)) >> 16;
        let value = (nbits_out << 16) - delta_bits;
        let index = (value >> nbits_out) as i32 + delta_find;
        EncodeState {
            value: u32::from(self.states[index as usize]),
        }
    }

    /// Encodes `symbol`, adding the bits the previous state needs to `writer`.
    #[inline(always)]
    pub fn encode(&self, state: &mut EncodeState, symbol: usize, writer: &mut BitWriter) {
        let (delta_bits, delta_find) = self.transform[symbol];
        let nbits_out = (state.value + delta_bits) >> 16;
        writer.add(u64::from(state.value), nbits_out);
        let index = (state.value >> nbits_out) as i32 + delta_find;
        state.value = u32::from(self.states[index as usize]);
    }

    /// Writes the final state: the decoder's first read.
    #[inline(always)]
    pub fn flush_state(&self, state: &EncodeState, writer: &mut BitWriter) {
        writer.add(u64::from(state.value), self.log);
    }
}

/// Writes the header describing `counts` (normalized to `1 << log`).
pub fn write_norm_count(counts: &[i16], log: u32, max_symbol: usize) -> Vec<u8> {
    let mut writer = BitWriter::new();
    let table_size = 1i32 << log;
    writer.add(u64::from(log - 5), 4);
    let mut remaining = table_size + 1;
    let mut threshold = table_size;
    let mut nbits = log + 1;
    let mut symbol = 0usize;
    let mut previous_zero = false;
    while symbol <= max_symbol && remaining > 1 {
        if previous_zero {
            let start = symbol;
            while symbol <= max_symbol && counts[symbol] == 0 {
                symbol += 1;
            }
            if symbol > max_symbol {
                break;
            }
            let mut run = symbol - start;
            while run >= 3 {
                writer.add(3, 2);
                run -= 3;
                writer.flush();
            }
            writer.add(run as u64, 2);
            writer.flush();
        }
        let count = i32::from(counts[symbol]);
        symbol += 1;
        let max = (2 * threshold - 1) - remaining;
        remaining -= count.abs();
        let mut value = count + 1;
        if value >= threshold {
            value += max;
        }
        writer.add(value as u64, nbits - u32::from(value < max));
        writer.flush();
        previous_zero = value == 1;
        while remaining < threshold {
            nbits -= 1;
            threshold >>= 1;
        }
    }
    writer.finish()
}
