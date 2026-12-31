//! The Brotli decoder (RFC 7932), with the large-window extension: meta-blocks, prefix codes,
//! block types, context modeling, distance codes and the static dictionary with its transforms.
//! It decodes straight into the output, counts what it produces against a ceiling and never
//! panics on any input.

use super::dict;
use super::huffman;
use super::prefix::*;
use super::tables_gen::CONTEXT_LOOKUP;
use crate::compress::{failure, CompressFailure};
use std::io::Read;

/// The window the plain format allows, as a power of two.
pub const DEFAULT_MAX_WINDOW_LOG: u32 = 24;
pub const LARGE_MAX_WINDOW_LOG: u32 = 30;

fn corrupt(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_CORRUPT", message)
}

fn truncated(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_TRUNCATED", message)
}

fn limit_failure(limit: u64) -> CompressFailure {
    crate::compress::limit_failure(limit)
}

// ---------------------------------------------------------------------------------------------
// Input

/// Where the compressed bytes come from: one chunk at a time.
pub trait Source {
    /// The bytes of the current chunk.
    fn chunk(&self) -> &[u8];
    /// Replaces the chunk with the next one. False at the end of the input (or on an error the
    /// source keeps for the caller).
    fn advance(&mut self) -> bool;
}

pub struct SliceSource<'a> {
    data: &'a [u8],
}

impl<'a> SliceSource<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        SliceSource { data }
    }
}

impl Source for SliceSource<'_> {
    #[inline(always)]
    fn chunk(&self) -> &[u8] {
        self.data
    }

    fn advance(&mut self) -> bool {
        self.data = &[];
        false
    }
}

const READ_CHUNK: usize = 64 * 1024;

/// Reads from an `io::Read` through a fixed buffer.
pub struct ReadSource<R: Read> {
    reader: R,
    buffer: Vec<u8>,
    len: usize,
    pub io_error: Option<std::io::Error>,
}

impl<R: Read> ReadSource<R> {
    pub fn new(reader: R) -> Self {
        ReadSource {
            reader,
            buffer: vec![0; READ_CHUNK],
            len: 0,
            io_error: None,
        }
    }
}

impl<R: Read> Source for ReadSource<R> {
    #[inline(always)]
    fn chunk(&self) -> &[u8] {
        &self.buffer[..self.len]
    }

    fn advance(&mut self) -> bool {
        loop {
            match self.reader.read(&mut self.buffer) {
                Ok(count) => {
                    self.len = count;
                    return count > 0;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.len = 0;
                    self.io_error = Some(error);
                    return false;
                }
            }
        }
    }
}

/// A bit reader: bits come least significant first. Reading past the end of the input sets
/// `over` and yields zero bits.
struct Bits<S: Source> {
    src: S,
    pos: usize,
    acc: u64,
    nbits: u32,
    over: bool,
}

impl<S: Source> Bits<S> {
    fn new(src: S) -> Self {
        Bits {
            src,
            pos: 0,
            acc: 0,
            nbits: 0,
            over: false,
        }
    }

    /// Loads bytes until at least 56 bits are held, or the input ends.
    #[inline(always)]
    fn fill(&mut self) {
        if self.nbits > 32 {
            return;
        }
        let chunk = self.src.chunk();
        if let Some(word) = chunk.get(self.pos..self.pos + 8) {
            let word = u64::from_le_bytes(word.try_into().expect("8 bytes"));
            self.acc |= word << self.nbits;
            let bytes = (63 - self.nbits) >> 3;
            self.pos += bytes as usize;
            self.nbits += bytes << 3;
        } else {
            self.fill_slow();
        }
    }

    /// Like `fill`, but always loads, so that at least 56 bits are held unless the input ends.
    #[inline(always)]
    fn fill_full(&mut self) {
        let chunk = self.src.chunk();
        if let Some(word) = chunk.get(self.pos..self.pos + 8) {
            let word = u64::from_le_bytes(word.try_into().expect("8 bytes"));
            self.acc |= word << self.nbits;
            let bytes = (63 - self.nbits) >> 3;
            self.pos += bytes as usize;
            self.nbits += bytes << 3;
        } else {
            self.fill_slow();
        }
    }

    #[cold]
    #[inline(never)]
    fn fill_slow(&mut self) {
        while self.nbits <= 56 {
            let chunk = self.src.chunk();
            if self.pos < chunk.len() {
                self.acc |= u64::from(chunk[self.pos]) << self.nbits;
                self.pos += 1;
                self.nbits += 8;
            } else if self.src.advance() {
                self.pos = 0;
            } else {
                break;
            }
        }
    }

    #[inline(always)]
    fn peek(&self, count: u32) -> u64 {
        self.acc & ((1u64 << count) - 1)
    }

    #[inline(always)]
    fn consume(&mut self, count: u32) {
        if count > self.nbits {
            self.over = true;
            self.nbits = 0;
            self.acc = 0;
        } else {
            self.acc >>= count;
            self.nbits -= count;
        }
    }

    /// Reads `count` bits (0 to 32).
    #[inline(always)]
    fn read(&mut self, count: u32) -> u32 {
        self.fill();
        let value = self.peek(count) as u32;
        self.consume(count);
        value
    }

    /// Drops the bits up to the next byte boundary; false if any was not zero.
    fn align(&mut self) -> bool {
        let extra = self.nbits & 7;
        let clean = self.peek(extra) == 0;
        self.consume(extra);
        clean
    }

    /// Takes `count` whole bytes (after `align`) and appends them to `out`.
    fn take_bytes(&mut self, mut count: usize, out: &mut Vec<u8>) {
        while count > 0 && self.nbits >= 8 {
            out.push(self.acc as u8);
            self.acc >>= 8;
            self.nbits -= 8;
            count -= 1;
        }
        if count > 0 {
            self.acc = 0;
        }
        while count > 0 {
            let chunk = self.src.chunk();
            if self.pos >= chunk.len() {
                if self.src.advance() {
                    self.pos = 0;
                    continue;
                }
                self.over = true;
                return;
            }
            let step = count.min(chunk.len() - self.pos);
            out.extend_from_slice(&chunk[self.pos..self.pos + step]);
            self.pos += step;
            count -= step;
        }
    }

    /// Skips `count` whole bytes (after `align`).
    fn skip_bytes(&mut self, mut count: usize) {
        while count > 0 && self.nbits >= 8 {
            self.acc >>= 8;
            self.nbits -= 8;
            count -= 1;
        }
        if count > 0 {
            self.acc = 0;
        }
        while count > 0 {
            let chunk = self.src.chunk();
            if self.pos >= chunk.len() {
                if self.src.advance() {
                    self.pos = 0;
                    continue;
                }
                self.over = true;
                return;
            }
            let step = count.min(chunk.len() - self.pos);
            self.pos += step;
            count -= step;
        }
    }

    /// Whether any input remains after the bits read (call after `align`).
    fn has_more(&mut self) -> bool {
        if self.nbits > 0 {
            return true;
        }
        loop {
            if self.pos < self.src.chunk().len() {
                return true;
            }
            if self.src.advance() {
                self.pos = 0;
            } else {
                return false;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Prefix code groups

/// A set of prefix codes of one alphabet, as decoding tables sharing one vector.
#[derive(Default)]
struct Group {
    table: Vec<u32>,
    roots: Vec<u32>,
}

impl Group {
    #[inline(always)]
    fn root(&self, index: usize) -> usize {
        self.roots[index] as usize
    }
}

const CODE_LENGTH_ORDER: [usize; 18] =
    [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const CL_PREFIX_LENGTH: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 4, 2, 2, 2, 3, 2, 2, 2, 4];
const CL_PREFIX_VALUE: [u8; 16] = [0, 4, 3, 2, 0, 4, 3, 1, 0, 4, 3, 2, 0, 4, 3, 5];

fn bit_length(value: u32) -> u32 {
    32 - value.leading_zeros()
}

// ---------------------------------------------------------------------------------------------
// The decoder

/// Zeroed bytes kept after the output, for the sixteen-byte copies.
const OUT_SLACK: usize = 32;

struct Context<'a, S: Source> {
    bits: Bits<S>,
    /// The output so far in `out[..pos]`; the rest is zeroed room, so a copy can run past its end.
    out: Vec<u8>,
    pos: usize,
    /// A word of the static dictionary after its transform.
    scratch: Vec<u8>,
    /// Bytes already handed to the sink and dropped from `out`.
    flushed: u64,
    sink: Option<&'a mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>>,
    limit: u64,
    max_window_log: u32,
    window_bits: u32,
    dist_rb: [i32; 4],
    dist_rb_idx: i32,
    mtf: [u8; 256],
}

/// A decoded meta-block header that carries prefix codes.
struct Block {
    num_block_types: [u32; 3],
    block_length: [u32; 3],
    block_type_rb: [[u32; 2]; 3],
    type_group: [Group; 3],
    len_group: [Group; 3],
    context_modes: Vec<u8>,
    context_map: Vec<u8>,
    dist_context_map: Vec<u8>,
    literal: Group,
    /// The root of the literal table for each context of each literal block type.
    literal_roots: Vec<u32>,
    command: Group,
    distance: Group,
    npostfix: u32,
    ndirect: u32,
    dist_extra_bits: Vec<u8>,
    dist_offset: Vec<u32>,
}

impl<S: Source> Context<'_, S> {
    fn total(&self) -> u64 {
        self.flushed + self.pos as u64
    }

    fn format_error(&self, message: &str) -> CompressFailure {
        if self.bits.over {
            truncated("the Brotli data ends before the stream is complete")
        } else {
            corrupt(format!("the Brotli data is not valid: {message}"))
        }
    }

    fn check_input(&self) -> Result<(), CompressFailure> {
        if self.bits.over {
            Err(truncated(
                "the Brotli data ends before the stream is complete",
            ))
        } else {
            Ok(())
        }
    }

    // --- stream header -----------------------------------------------------------------

    fn read_window_bits(&mut self) -> Result<(), CompressFailure> {
        let large_allowed = self.max_window_log > DEFAULT_MAX_WINDOW_LOG;
        if self.bits.read(1) == 0 {
            self.window_bits = 16;
        } else {
            let n = self.bits.read(3);
            if n != 0 {
                self.window_bits = 17 + n;
            } else {
                let n = self.bits.read(3);
                if n == 1 {
                    if !large_allowed {
                        return Err(self.format_error(
                            "the stream uses the large-window extension; read it with brotli_decompress_window and a larger window",
                        ));
                    }
                    if self.bits.read(1) == 1 {
                        return Err(self.format_error("the window size header is invalid"));
                    }
                    let wbits = self.bits.read(6);
                    if !(10..=LARGE_MAX_WINDOW_LOG).contains(&wbits) {
                        return Err(self.format_error("the window size header is invalid"));
                    }
                    self.window_bits = wbits;
                } else if n != 0 {
                    self.window_bits = 8 + n;
                } else {
                    self.window_bits = 17;
                }
            }
        }
        self.check_input()?;
        if self.window_bits > self.max_window_log {
            return Err(corrupt(format!(
                "the Brotli stream asks for a window of 2^{} bytes, over the limit of 2^{}",
                self.window_bits, self.max_window_log
            )));
        }
        Ok(())
    }

    // --- prefix codes ------------------------------------------------------------------

    fn read_var_len_u8(&mut self) -> u32 {
        if self.bits.read(1) == 0 {
            return 0;
        }
        let n = self.bits.read(3);
        if n == 0 {
            return 1;
        }
        (1 << n) + self.bits.read(n)
    }

    /// Reads one prefix code over `alphabet_max` symbols (of which `limit` may be used) and
    /// appends its table to `table`; returns its root.
    fn read_prefix_code(
        &mut self,
        alphabet_max: u32,
        limit: u32,
        table: &mut Vec<u32>,
    ) -> Result<usize, CompressFailure> {
        let hskip = self.bits.read(2);
        if hskip == 1 {
            return self.read_simple_code(alphabet_max, limit, table);
        }
        // Code lengths of the code length code.
        let mut cl_lens = [0u8; 18];
        let mut space = 32i32;
        let mut num_codes = 0;
        for &index in &CODE_LENGTH_ORDER[hskip as usize..] {
            self.bits.fill();
            let at = self.bits.peek(4) as usize;
            self.bits.consume(u32::from(CL_PREFIX_LENGTH[at]));
            let value = CL_PREFIX_VALUE[at];
            cl_lens[index] = value;
            if value != 0 {
                space -= 32 >> value;
                num_codes += 1;
                if space <= 0 {
                    break;
                }
            }
        }
        self.check_input()?;
        if !(num_codes == 1 || space == 0) {
            return Err(self.format_error("the code length code is not a complete prefix code"));
        }
        let mut cl_table = Vec::new();
        let cl_root = if num_codes == 1 {
            let symbol = cl_lens.iter().position(|&len| len != 0).unwrap_or(0);
            huffman::build_single(&mut cl_table, symbol as u32)
        } else {
            huffman::build(&mut cl_table, &cl_lens)
        };
        // The code lengths of the symbols.
        let mut lens = vec![0u8; limit as usize];
        let mut symbol = 0usize;
        let mut prev_len = 8u8;
        let mut repeat = 0u32;
        let mut repeat_len = 0u8;
        let mut space = 32768i32;
        while symbol < limit as usize && space > 0 {
            self.bits.fill();
            let (code_len, used) = huffman::decode(&cl_table, cl_root, self.bits.peek(15));
            self.bits.consume(used);
            if self.bits.over {
                break;
            }
            if code_len < 16 {
                repeat = 0;
                if code_len != 0 {
                    lens[symbol] = code_len as u8;
                    prev_len = code_len as u8;
                    space -= 32768 >> code_len;
                }
                symbol += 1;
            } else {
                let extra_bits = if code_len == 16 { 2 } else { 3 };
                let new_len = if code_len == 16 { prev_len } else { 0 };
                let delta = self.bits.peek(extra_bits) as u32;
                self.bits.consume(extra_bits);
                if repeat_len != new_len {
                    repeat = 0;
                    repeat_len = new_len;
                }
                let old = repeat;
                if repeat > 0 {
                    repeat -= 2;
                    repeat <<= extra_bits;
                }
                repeat += delta + 3;
                let step = (repeat - old) as usize;
                if symbol + step > limit as usize {
                    space = -1;
                    break;
                }
                if repeat_len != 0 {
                    for slot in &mut lens[symbol..symbol + step] {
                        *slot = repeat_len;
                    }
                    space -= (step as i32) << (15 - repeat_len);
                }
                symbol += step;
            }
        }
        self.check_input()?;
        if space != 0 {
            return Err(self.format_error("a prefix code is not complete"));
        }
        Ok(huffman::build(table, &lens))
    }

    fn read_simple_code(
        &mut self,
        alphabet_max: u32,
        limit: u32,
        table: &mut Vec<u32>,
    ) -> Result<usize, CompressFailure> {
        let num = self.bits.read(2) as usize;
        let max_bits = bit_length(alphabet_max - 1);
        let mut symbols = [0u32; 4];
        for slot in symbols.iter_mut().take(num + 1) {
            let value = self.bits.read(max_bits);
            if value >= limit {
                return Err(
                    self.format_error("a simple prefix code names a symbol outside its alphabet")
                );
            }
            *slot = value;
        }
        self.check_input()?;
        for i in 0..num {
            for k in i + 1..=num {
                if symbols[i] == symbols[k] {
                    return Err(self.format_error("a simple prefix code repeats a symbol"));
                }
            }
        }
        let mut num = num;
        if num == 3 {
            num += self.bits.read(1) as usize;
        }
        let mut lens = vec![0u8; limit as usize];
        match num {
            0 => return Ok(huffman::build_single(table, symbols[0])),
            1 => {
                lens[symbols[0] as usize] = 1;
                lens[symbols[1] as usize] = 1;
            }
            2 => {
                lens[symbols[0] as usize] = 1;
                lens[symbols[1] as usize] = 2;
                lens[symbols[2] as usize] = 2;
            }
            3 => {
                for &symbol in &symbols {
                    lens[symbol as usize] = 2;
                }
            }
            _ => {
                lens[symbols[0] as usize] = 1;
                lens[symbols[1] as usize] = 2;
                lens[symbols[2] as usize] = 3;
                lens[symbols[3] as usize] = 3;
            }
        }
        self.check_input()?;
        Ok(huffman::build(table, &lens))
    }

    fn read_group(
        &mut self,
        alphabet_max: u32,
        limit: u32,
        count: u32,
    ) -> Result<Group, CompressFailure> {
        let mut group = Group::default();
        for _ in 0..count {
            let mut table = std::mem::take(&mut group.table);
            let root = self.read_prefix_code(alphabet_max, limit, &mut table);
            group.table = table;
            group.roots.push(root? as u32);
        }
        Ok(group)
    }

    fn read_one(&mut self, alphabet: u32) -> Result<Group, CompressFailure> {
        self.read_group(alphabet, alphabet, 1)
    }

    #[inline(always)]
    fn read_symbol(&mut self, group: &Group, index: usize) -> u32 {
        self.bits.fill();
        let (symbol, used) = huffman::decode(&group.table, group.root(index), self.bits.peek(15));
        self.bits.consume(used);
        symbol
    }

    fn read_block_length(&mut self, group: &Group) -> u32 {
        let code = self.read_symbol(group, 0) as usize;
        let code = code.min(NUM_BLOCK_LEN_SYMBOLS - 1);
        BLOCK_LEN_BASE[code] + self.bits.read(u32::from(BLOCK_LEN_EXTRA_BITS[code]))
    }

    fn read_context_map(&mut self, size: usize) -> Result<(Vec<u8>, u32), CompressFailure> {
        let num_trees = self.read_var_len_u8() + 1;
        let mut map = vec![0u8; size];
        if num_trees <= 1 {
            return Ok((map, num_trees));
        }
        let max_run = if self.bits.read(1) == 1 {
            self.bits.read(4) + 1
        } else {
            0
        };
        let alphabet = num_trees + max_run;
        let group = self.read_one(alphabet)?;
        let mut index = 0usize;
        while index < size {
            let code = self.read_symbol(&group, 0);
            if self.bits.over {
                return Err(self.format_error("a context map is cut short"));
            }
            if code == 0 {
                index += 1;
            } else if code > max_run {
                map[index] = (code - max_run) as u8;
                index += 1;
            } else {
                let reps = (self.bits.read(code) + (1 << code)) as usize;
                if index + reps > size {
                    return Err(self.format_error("a context map repeat runs past its end"));
                }
                index += reps;
            }
        }
        if self.bits.read(1) == 1 {
            self.inverse_move_to_front(&mut map);
        }
        self.check_input()?;
        Ok((map, num_trees))
    }

    fn inverse_move_to_front(&mut self, values: &mut [u8]) {
        for (slot, value) in self.mtf.iter_mut().enumerate() {
            *value = slot as u8;
        }
        for value in values.iter_mut() {
            let index = *value as usize;
            let found = self.mtf[index];
            *value = found;
            self.mtf.copy_within(0..index, 1);
            self.mtf[0] = found;
        }
    }

    // --- meta-block header -------------------------------------------------------------

    fn read_block_header(&mut self) -> Result<Block, CompressFailure> {
        let mut block = Block {
            num_block_types: [1; 3],
            block_length: [1 << 24; 3],
            block_type_rb: [[1, 0]; 3],
            type_group: Default::default(),
            len_group: Default::default(),
            context_modes: Vec::new(),
            context_map: Vec::new(),
            dist_context_map: Vec::new(),
            literal: Group::default(),
            literal_roots: Vec::new(),
            command: Group::default(),
            distance: Group::default(),
            npostfix: 0,
            ndirect: 0,
            dist_extra_bits: Vec::new(),
            dist_offset: Vec::new(),
        };
        for category in 0..3 {
            let types = self.read_var_len_u8() + 1;
            block.num_block_types[category] = types;
            if types >= 2 {
                block.type_group[category] = self.read_one(types + 2)?;
                block.len_group[category] = self.read_one(NUM_BLOCK_LEN_SYMBOLS as u32)?;
                block.block_length[category] = self.read_block_length(&block.len_group[category]);
            }
        }
        self.check_input()?;
        let bits = self.bits.read(6);
        block.npostfix = bits & 3;
        block.ndirect = (bits >> 2) << block.npostfix;
        block.context_modes = (0..block.num_block_types[0])
            .map(|_| self.bits.read(2) as u8)
            .collect();
        self.check_input()?;
        let (map, literal_trees) =
            self.read_context_map((block.num_block_types[0] as usize) << LITERAL_CONTEXT_BITS)?;
        block.context_map = map;
        let large = self.window_bits > DEFAULT_MAX_WINDOW_LOG;
        let mut alphabet_max =
            distance_alphabet_size(block.npostfix, block.ndirect, MAX_DISTANCE_BITS);
        let mut alphabet_limit = alphabet_max;
        if large {
            let (limit, _) =
                distance_code_limit(MAX_ALLOWED_DISTANCE, block.npostfix, block.ndirect);
            alphabet_max =
                distance_alphabet_size(block.npostfix, block.ndirect, LARGE_MAX_DISTANCE_BITS);
            alphabet_limit = limit;
        }
        let (map, distance_trees) =
            self.read_context_map((block.num_block_types[2] as usize) << DISTANCE_CONTEXT_BITS)?;
        block.dist_context_map = map;
        block.literal = self.read_group(
            NUM_LITERAL_SYMBOLS as u32,
            NUM_LITERAL_SYMBOLS as u32,
            literal_trees,
        )?;
        block.literal_roots = block
            .context_map
            .iter()
            .map(|&tree| {
                block
                    .literal
                    .roots
                    .get(usize::from(tree))
                    .copied()
                    .unwrap_or(0)
            })
            .collect();
        block.command = self.read_group(
            NUM_COMMAND_SYMBOLS as u32,
            NUM_COMMAND_SYMBOLS as u32,
            block.num_block_types[1],
        )?;
        block.distance = self.read_group(alphabet_max, alphabet_limit, distance_trees)?;
        // Distance code lookup.
        let size = alphabet_limit as usize;
        block.dist_extra_bits = vec![0; size];
        block.dist_offset = vec![0; size];
        let postfix = 1usize << block.npostfix;
        let mut i = NUM_DISTANCE_SHORT_CODES as usize;
        for j in 0..block.ndirect {
            if i < size {
                block.dist_offset[i] = j + 1;
            }
            i += 1;
        }
        let mut bits = 1u32;
        let mut half = 0u32;
        while i < size {
            let base = block.ndirect + ((((2 + half) << bits) - 4) << block.npostfix) + 1;
            for j in 0..postfix {
                if i < size {
                    block.dist_extra_bits[i] = bits as u8;
                    block.dist_offset[i] = base.wrapping_add(j as u32);
                }
                i += 1;
            }
            bits += half;
            half ^= 1;
        }
        Ok(block)
    }

    // --- the commands ------------------------------------------------------------------

    fn switch_block(&mut self, block: &mut Block, category: usize) -> Result<(), CompressFailure> {
        let types = block.num_block_types[category];
        if types <= 1 {
            return Err(self.format_error("a block ends where no other block type exists"));
        }
        let mut block_type = self.read_symbol(&block.type_group[category], 0);
        block.block_length[category] = self.read_block_length(&block.len_group[category]);
        let rb = &mut block.block_type_rb[category];
        if block_type == 1 {
            block_type = rb[1] + 1;
        } else if block_type == 0 {
            block_type = rb[0];
        } else {
            block_type -= 2;
        }
        if block_type >= types {
            block_type -= types;
        }
        rb[0] = rb[1];
        rb[1] = block_type;
        self.check_input()
    }

    fn flush_if_needed(&mut self) -> Result<(), CompressFailure> {
        if self.sink.is_none() {
            return Ok(());
        }
        let window = 1usize << self.window_bits.min(30);
        let trim_at = (window * 2).max(4 << 20);
        if self.pos >= trim_at {
            self.flush_to(window)?;
        }
        Ok(())
    }

    /// Hands all but the last `keep` bytes to the sink.
    fn flush_to(&mut self, keep: usize) -> Result<(), CompressFailure> {
        if self.sink.is_none() || self.pos <= keep {
            return Ok(());
        }
        let cut = self.pos - keep;
        if let Some(sink) = self.sink.as_mut() {
            sink(&self.out[..cut])?;
        }
        self.out.copy_within(cut..self.pos, 0);
        self.pos = keep;
        self.flushed += cut as u64;
        Ok(())
    }

    fn decode_compressed(&mut self, mut remaining: i64) -> Result<(), CompressFailure> {
        let mut block = self.read_block_header()?;
        let max_backward = (1usize << self.window_bits) - WINDOW_GAP;
        let mut lit_type = block.block_type_rb[0][1];
        let mut cmd_tree = block.block_type_rb[1][1] as usize;
        let mut dist_ctx_base = (block.block_type_rb[2][1] as usize) << DISTANCE_CONTEXT_BITS;
        loop {
            // Insert and copy length.
            if block.block_length[1] == 0 {
                self.switch_block(&mut block, 1)?;
                cmd_tree = block.block_type_rb[1][1] as usize;
            }
            self.bits.fill_full();
            let (cmd_symbol, cmd_used) = huffman::decode(
                &block.command.table,
                block.command.root(cmd_tree),
                self.bits.peek(15),
            );
            self.bits.consume(cmd_used);
            let cmd_code = cmd_symbol as usize;
            let lut = CMD_LUT[cmd_code.min(NUM_COMMAND_SYMBOLS - 1)];
            let mut distance_code = i64::from(lut.distance_code);
            let mut distance_context: usize;
            let mut insert_len = i64::from(lut.insert_offset);
            let insert_bits = u32::from(lut.insert_extra_bits);
            let copy_bits = u32::from(lut.copy_extra_bits);
            let copy_len;
            if insert_bits + copy_bits <= 40 {
                // At least 56 bits were loaded and the command symbol took at most 15.
                insert_len += self.bits.peek(insert_bits) as i64;
                self.bits.consume(insert_bits);
                copy_len = (lut.copy_offset + self.bits.peek(copy_bits) as u32) as usize;
                self.bits.consume(copy_bits);
            } else {
                insert_len += i64::from(self.bits.read(insert_bits));
                copy_len = (lut.copy_offset + self.bits.read(copy_bits)) as usize;
            }
            block.block_length[1] -= 1;
            self.check_input()?;

            if insert_len > 0 {
                remaining -= insert_len;
                if remaining < 0 {
                    return Err(corrupt("the Brotli data is not valid: a command runs past the end of its meta-block"));
                }
                if self.total().saturating_add(insert_len as u64) > self.limit {
                    return Err(limit_failure(self.limit));
                }
                self.ensure(insert_len as usize);
                let mut left = insert_len as u64;
                let mut p1 = if self.pos >= 1 {
                    self.out[self.pos - 1]
                } else {
                    0
                };
                let mut p2 = if self.pos >= 2 {
                    self.out[self.pos - 2]
                } else {
                    0
                };
                while left > 0 {
                    if block.block_length[0] == 0 {
                        self.switch_block(&mut block, 0)?;
                        lit_type = block.block_type_rb[0][1];
                    }
                    let mode = block.context_modes[lit_type as usize] as usize & 3;
                    let slice_base = (lit_type as usize) << LITERAL_CONTEXT_BITS;
                    let lut_base = mode << 9;
                    let take = (block.block_length[0] as u64).min(left) as u32;
                    let literal = &block.literal;
                    let count = take as usize;
                    let base = self.pos;
                    let dst = &mut self.out[base..base + count];
                    let bits = &mut self.bits;
                    let mut at = 0usize;
                    // Three literals (at most 45 bits) for each load of the bit buffer.
                    while at + 3 <= count {
                        bits.fill_full();
                        for slot in &mut dst[at..at + 3] {
                            let context = CONTEXT_LOOKUP[lut_base + p1 as usize]
                                | CONTEXT_LOOKUP[lut_base + 256 + p2 as usize];
                            let root = block.literal_roots[slice_base + context as usize] as usize;
                            let (symbol, used) =
                                huffman::decode(&literal.table, root, bits.peek(15));
                            bits.consume(used);
                            p2 = p1;
                            p1 = symbol as u8;
                            *slot = p1;
                        }
                        at += 3;
                    }
                    while at < count {
                        bits.fill();
                        let context = CONTEXT_LOOKUP[lut_base + p1 as usize]
                            | CONTEXT_LOOKUP[lut_base + 256 + p2 as usize];
                        let root = block.literal_roots[slice_base + context as usize] as usize;
                        let (symbol, used) = huffman::decode(&literal.table, root, bits.peek(15));
                        bits.consume(used);
                        p2 = p1;
                        p1 = symbol as u8;
                        dst[at] = p1;
                        at += 1;
                    }
                    self.pos += count;
                    block.block_length[0] -= take;
                    left -= u64::from(take);
                    self.check_input()?;
                }
                if remaining <= 0 {
                    return self.finish_block(remaining);
                }
            }

            // Distance.
            if distance_code >= 0 {
                distance_context = if distance_code != 0 { 0 } else { 1 };
                self.dist_rb_idx -= 1;
                distance_code = i64::from(self.dist_rb[(self.dist_rb_idx & 3) as usize]);
            } else {
                if block.block_length[2] == 0 {
                    self.switch_block(&mut block, 2)?;
                    dist_ctx_base = (block.block_type_rb[2][1] as usize) << DISTANCE_CONTEXT_BITS;
                }
                let tree = block.dist_context_map[dist_ctx_base + lut.context as usize] as usize;
                let code = self.read_symbol(&block.distance, tree) as usize;
                block.block_length[2] -= 1;
                distance_context = 0;
                if code < 16 {
                    distance_code = code as i64;
                    self.take_from_ring(&mut distance_code, &mut distance_context);
                } else {
                    if code >= block.dist_extra_bits.len() {
                        return Err(self.format_error("a distance code is outside its alphabet"));
                    }
                    let extra = u32::from(block.dist_extra_bits[code]);
                    let value = if extra > 0 { self.read_wide(extra) } else { 0 };
                    distance_code =
                        i64::from(block.dist_offset[code]) + ((value as i64) << block.npostfix);
                }
            }
            self.check_input()?;
            let max_distance = (self.total().min(max_backward as u64)) as i64;
            if distance_code > max_distance {
                // A word of the static dictionary, with a transform.
                if distance_code > i64::from(MAX_ALLOWED_DISTANCE) {
                    return Err(corrupt(
                        "the Brotli data is not valid: a distance is too large",
                    ));
                }
                if !(MIN_DICTIONARY_WORD_LENGTH..=MAX_DICTIONARY_WORD_LENGTH).contains(&copy_len) {
                    return Err(corrupt("the Brotli data is not valid: a reference reaches before the start of the data"));
                }
                let shift = dict::size_bits(copy_len);
                let address = (distance_code - max_distance - 1) as usize;
                let word_index = address & ((1usize << shift) - 1);
                let transform = address >> shift;
                // The ring of recent distances is not changed by a dictionary word.
                self.dist_rb_idx += distance_context as i32;
                if shift == 0 || transform >= dict::NUM_TRANSFORMS {
                    return Err(corrupt(
                        "the Brotli data is not valid: a dictionary reference is out of range",
                    ));
                }
                let word = dict::word(copy_len, word_index);
                self.scratch.clear();
                let length = dict::transform_into(&mut self.scratch, word, transform);
                self.ensure(length);
                self.out[self.pos..self.pos + length].copy_from_slice(&self.scratch);
                self.pos += length;
                if length == 0 && distance_code <= 120 {
                    return Err(corrupt(
                        "the Brotli data is not valid: a dictionary word transforms to nothing",
                    ));
                }
                remaining -= length as i64;
            } else {
                self.dist_rb[(self.dist_rb_idx & 3) as usize] = distance_code as i32;
                self.dist_rb_idx += 1;
                remaining -= copy_len as i64;
                let distance = distance_code as usize;
                self.copy_back(distance, copy_len)?;
            }
            if self.total() > self.limit {
                return Err(limit_failure(self.limit));
            }
            if remaining <= 0 {
                return self.finish_block(remaining);
            }
            self.flush_if_needed()?;
        }
    }

    fn finish_block(&mut self, remaining: i64) -> Result<(), CompressFailure> {
        if remaining < 0 {
            return Err(corrupt(
                "the Brotli data is not valid: a command runs past the end of its meta-block",
            ));
        }
        Ok(())
    }

    /// Reads up to 32 bits.
    #[inline(always)]
    fn read_wide(&mut self, count: u32) -> u32 {
        if count <= 24 {
            return self.bits.read(count);
        }
        let low = self.bits.read(16);
        let high = self.bits.read(count - 16);
        low | (high << 16)
    }

    #[inline(always)]
    fn take_from_ring(&mut self, distance_code: &mut i64, distance_context: &mut usize) {
        let code = *distance_code as i32;
        if code <= 3 {
            let offset = code - 3;
            *distance_context = (1 >> code) as usize;
            *distance_code = i64::from(self.dist_rb[((self.dist_rb_idx - offset) & 3) as usize]);
            self.dist_rb_idx -= *distance_context as i32;
        } else {
            let (base, index_delta) = if code < 10 {
                (code - 4, 3)
            } else {
                (code - 10, 2)
            };
            let delta = ((0x0060_5142u32 >> (4 * base)) & 0xF) as i32 - 3;
            let value = self.dist_rb[((self.dist_rb_idx + index_delta) & 3) as usize] + delta;
            *distance_code = if value <= 0 {
                0x7FFF_FFFF
            } else {
                i64::from(value)
            };
        }
    }

    /// Appends `length` bytes copied from `distance` bytes back.
    #[inline(always)]
    fn copy_back(&mut self, distance: usize, length: usize) -> Result<(), CompressFailure> {
        if distance > self.pos {
            return Err(corrupt(
                "the Brotli data is not valid: a reference reaches before the start of the data",
            ));
        }
        self.ensure(length);
        let pos = self.pos;
        let start = pos - distance;
        if distance >= 16 {
            // Sixteen bytes at a time, running up to fifteen bytes past the end into the room
            // `ensure` keeps; a source 16 or more bytes back has been written before it is read.
            let mut done = 0;
            while done < length {
                self.out
                    .copy_within(start + done..start + done + 16, pos + done);
                done += 16;
            }
        } else {
            // The pattern of the last `distance` bytes repeats; each step copies what is there.
            let mut done = 0;
            while done < length {
                let step = (distance + done).min(length - done);
                self.out.copy_within(start..start + step, pos + done);
                done += step;
            }
        }
        self.pos = pos + length;
        Ok(())
    }

    /// Makes room for `extra` more bytes after `pos`, and a little past them.
    #[inline(always)]
    fn ensure(&mut self, extra: usize) {
        if self.pos + extra + OUT_SLACK > self.out.len() {
            self.grow(extra);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, extra: usize) {
        let wanted = (self.pos + extra + OUT_SLACK)
            .max(self.out.len() * 2)
            .max(1 << 16);
        self.out.resize(wanted, 0);
    }

    // --- meta-blocks -------------------------------------------------------------------

    fn run(&mut self) -> Result<u64, CompressFailure> {
        self.read_window_bits()?;
        while !self.meta_block()? {}
        self.finish()?;
        self.flush_to(0)?;
        Ok(self.total())
    }

    /// Decodes one meta-block; `true` after the last.
    fn meta_block(&mut self) -> Result<bool, CompressFailure> {
        let last = self.bits.read(1) == 1;
        if last && self.bits.read(1) == 1 {
            self.check_input()?;
            return Ok(true);
        }
        let nibbles_code = self.bits.read(2);
        let mut remaining: i64;
        let mut metadata = false;
        if nibbles_code == 3 {
            metadata = true;
            if self.bits.read(1) != 0 {
                return Err(self.format_error("a reserved bit is set"));
            }
            let size_bytes = self.bits.read(2);
            remaining = 0;
            for i in 0..size_bytes {
                let byte = self.bits.read(8);
                if i + 1 == size_bytes && size_bytes > 1 && byte == 0 {
                    return Err(self.format_error("a metadata length has a leading zero byte"));
                }
                remaining |= i64::from(byte) << (8 * i);
            }
            if size_bytes > 0 {
                remaining += 1;
            }
        } else {
            let nibbles = nibbles_code + 4;
            remaining = 0;
            for i in 0..nibbles {
                let nibble = self.bits.read(4);
                if i + 1 == nibbles && nibbles > 4 && nibble == 0 {
                    return Err(self.format_error("a meta-block length has a leading zero nibble"));
                }
                remaining |= i64::from(nibble) << (4 * i);
            }
            remaining += 1;
        }
        let mut uncompressed = false;
        if !metadata && !last {
            uncompressed = self.bits.read(1) == 1;
        }
        self.check_input()?;
        if metadata || uncompressed {
            if !self.bits.align() {
                return Err(self.format_error("padding bits before raw data are not zero"));
            }
            if metadata {
                self.bits.skip_bytes(remaining as usize);
            } else {
                if self.total().saturating_add(remaining as u64) > self.limit {
                    return Err(limit_failure(self.limit));
                }
                let mut chunk = Vec::new();
                let mut left = remaining as usize;
                while left > 0 {
                    let step = left.min(1 << 20);
                    chunk.clear();
                    self.bits.take_bytes(step, &mut chunk);
                    self.ensure(chunk.len());
                    self.out[self.pos..self.pos + chunk.len()].copy_from_slice(&chunk);
                    self.pos += chunk.len();
                    left -= step;
                    self.check_input()?;
                    self.flush_if_needed()?;
                }
            }
            self.check_input()?;
        } else {
            self.decode_compressed(remaining)?;
            self.flush_if_needed()?;
        }
        Ok(last)
    }

    /// Checks that nothing follows the last meta-block.
    fn finish(&mut self) -> Result<(), CompressFailure> {
        if !self.bits.align() {
            return Err(self.format_error("padding bits at the end of the stream are not zero"));
        }
        self.check_input()?;
        if self.bits.has_more() {
            return Err(failure(
                "E_COMPRESS_TRAILING_DATA",
                "data follows the end of the Brotli stream",
            ));
        }
        Ok(())
    }
}

fn new_context<'a, S: Source>(
    src: S,
    limit: u64,
    max_window_log: u32,
    sink: Option<&'a mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>>,
) -> Context<'a, S> {
    Context {
        bits: Bits::new(src),
        out: Vec::new(),
        pos: 0,
        scratch: Vec::new(),
        flushed: 0,
        sink,
        limit,
        max_window_log,
        window_bits: 0,
        dist_rb: [16, 15, 11, 4],
        dist_rb_idx: 0,
        mtf: [0; 256],
    }
}

/// Decompresses one Brotli stream, producing at most `limit` bytes.
pub fn decompress(
    data: &[u8],
    limit: u64,
    max_window_log: u32,
) -> Result<Vec<u8>, CompressFailure> {
    let mut context = new_context(SliceSource::new(data), limit, max_window_log, None);
    context.run()?;
    context.out.truncate(context.pos);
    Ok(context.out)
}

/// Decompresses the stream read from `reader`, handing the output to `sink` as it is produced
/// and keeping only a window of it. The second value is the reader's own error when reading
/// failed (the failure then reports truncation).
pub fn decompress_stream<R: Read>(
    reader: R,
    limit: u64,
    max_window_log: u32,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut context = new_context(ReadSource::new(reader), limit, max_window_log, Some(sink));
    let result = context.run();
    let io_error = context.bits.src.io_error.take();
    let result = match (result, &io_error) {
        (Err(_), Some(error)) => Err(failure(
            "E_COMPRESS_IO",
            format!("the Brotli data could not be read: {error}"),
        )),
        (result, _) => result,
    };
    (result, io_error)
}

/// [`decompress_stream`] for data that arrives slowly: each meta-block is handed to `sink` once the
/// whole of it has been read, before more is asked for. (The decoder above looks up to seven bytes
/// ahead, which a sender that waits may not have sent.) What has come of a meta-block is decoded
/// again when more has, at most once for each eighth it has grown by when it is large.
pub fn decompress_arriving<R: Read>(
    mut reader: R,
    limit: u64,
    max_window_log: u32,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    /// Below this a meta-block is tried again with every read.
    const SMALL: usize = 16 * 1024;
    let mut input: Vec<u8> = Vec::new();
    let mut chunk = vec![0; READ_CHUNK];
    let mut ended = false;
    // Where the next meta-block begins, in bits, and the decoder's state there.
    let mut at = 0usize;
    let mut out = Vec::new();
    let (mut pos, mut flushed, mut window_bits) = (0, 0, 0);
    let (mut dist_rb, mut dist_rb_idx) = ([16, 15, 11, 4], 0);
    let mut started = false;
    let mut done = false;
    let mut next_try = 1;
    loop {
        while !ended && input.len() < next_try {
            match reader.read(&mut chunk) {
                Ok(0) => ended = true,
                Ok(count) => input.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let found = failure(
                        "E_COMPRESS_IO",
                        format!("the Brotli data could not be read: {error}"),
                    );
                    return (Err(found), Some(error));
                }
            }
        }
        let mut context = new_context(SliceSource::new(&input), limit, max_window_log, None);
        context.bits.pos = at / 8;
        context.bits.read((at % 8) as u32);
        context.out = std::mem::take(&mut out);
        context.pos = pos;
        context.flushed = flushed;
        context.window_bits = window_bits;
        context.dist_rb = dist_rb;
        context.dist_rb_idx = dist_rb_idx;
        let mut attempt = || {
            if done {
                return context.finish().map(|()| true);
            }
            if !started {
                context.read_window_bits()?;
            }
            context.meta_block()
        };
        let result = attempt();
        let short = context.bits.over && !ended;
        // `finish` looks past the end, which only the end of the input can answer.
        let waiting = done && !ended && result.is_ok();
        if short || waiting {
            out = std::mem::take(&mut context.out);
            // The room after the output is zeroed, as the decoder expects it.
            out[pos..].fill(0);
            next_try = if input.len() < SMALL {
                input.len() + 1
            } else {
                input.len() + input.len() / 8
            };
            continue;
        }
        let last = match result {
            Ok(last) => last,
            Err(error) => return (Err(error), None),
        };
        if done {
            return (Ok(context.flushed + context.pos as u64), None);
        }
        started = true;
        done = last;
        at = context.bits.pos * 8 - context.bits.nbits as usize;
        window_bits = context.window_bits;
        dist_rb = context.dist_rb;
        dist_rb_idx = context.dist_rb_idx;
        if context.pos > pos {
            if let Err(error) = sink(&context.out[pos..context.pos]) {
                return (Err(error), None);
            }
        }
        // Keep a window of history, dropping it in large steps.
        let window = 1usize << window_bits.min(30);
        pos = context.pos;
        flushed = context.flushed;
        out = std::mem::take(&mut context.out);
        if pos >= (window * 2).max(4 << 20) {
            let cut = pos - window;
            out.copy_within(cut..pos, 0);
            pos = window;
            flushed += cut as u64;
            out[pos..].fill(0);
        }
        input.drain(..at / 8);
        at %= 8;
        next_try = 1;
    }
}
