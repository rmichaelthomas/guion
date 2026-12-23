//! The streaming encoder: the ring buffer, the meta-block decisions and the block pipeline.

use super::backward_references::*;
use super::backward_references_hq::*;
use super::bit_cost::bits_entropy;
use super::bit_stream::*;
use super::fragment::{compress_fragment_fast, OnePassArena};
use super::fragment_two_pass::{compress_fragment_two_pass, TwoPassArena};
use super::hasher::*;
use super::literal_cost::is_mostly_utf8;
use super::metablock::*;
use super::util::*;
use crate::brotli::prefix::literal_context;

const MIN_UTF8_RATIO: f64 = 0.75;
const MAX_INPUT_BLOCK_BITS: u32 = 24;
const MAX_NUM_DELAYED_SYMBOLS: usize = 0x2FFF;
const MAX_STATIC_CONTEXTS: usize = 13;
const CONTEXT_UTF8: u8 = 2;
const CONTEXT_SIGNED: u8 = 3;
const WINDOW_GAP: usize = 16;

/// The encoder settings, as sanitized.
#[derive(Clone)]
struct Params {
    quality: i32,
    lgwin: u32,
    lgblock: u32,
    size_hint: usize,
    large_window: bool,
    dist: DistanceParams,
}

fn wrap_position(position: u64) -> u32 {
    let mut result = position as u32;
    let gb = position >> 30;
    if gb > 2 {
        result = (result & ((1 << 30) - 1)) | ((((gb - 1) & 1) as u32) + 1) << 30;
    }
    result
}

fn compute_lgblock(p: &Params) -> u32 {
    if p.quality == 0 || p.quality == 1 {
        p.lgwin
    } else if p.quality < 4 {
        14
    } else {
        let mut lgblock = 16;
        if p.quality >= 9 && p.lgwin > lgblock {
            lgblock = 18.min(p.lgwin);
        }
        lgblock
    }
}

fn choose_hasher(p: &Params) -> HasherParams {
    let mut h = HasherParams {
        kind: 0,
        bucket_bits: 0,
        block_bits: 0,
        num_last_distances_to_check: 0,
    };
    let q = p.quality;
    if q > 9 {
        h.kind = 10;
    } else if q == 4 && p.size_hint >= (1 << 20) {
        h.kind = 54;
    } else if q < 5 {
        h.kind = q as u32;
    } else if p.lgwin <= 16 {
        h.kind = if q < 7 {
            40
        } else if q < 9 {
            41
        } else {
            42
        };
    } else if p.size_hint >= (1 << 20) && p.lgwin >= 19 {
        h.kind = 6;
        h.block_bits = (q - 1) as u32;
        h.bucket_bits = 15;
        h.num_last_distances_to_check = if q < 7 {
            4
        } else if q < 9 {
            10
        } else {
            16
        };
    } else {
        h.kind = 5;
        h.block_bits = (q - 1) as u32;
        h.bucket_bits = if q < 7 { 14 } else { 15 };
        h.num_last_distances_to_check = if q < 7 {
            4
        } else if q < 9 {
            10
        } else {
            16
        };
    }
    h
}

fn encode_window_bits(lgwin: u32, large_window: bool) -> (u16, u8) {
    if large_window {
        ((((lgwin & 0x3F) << 8) | 0x11) as u16, 14)
    } else if lgwin == 16 {
        (0, 1)
    } else if lgwin == 17 {
        (1, 7)
    } else if lgwin > 17 {
        ((((lgwin - 17) << 1) | 0x01) as u16, 4)
    } else {
        ((((lgwin - 8) << 4) | 0x01) as u16, 7)
    }
}

// ---------------------------------------------------------------------------------------------
// The ring buffer.

struct RingBuffer {
    size: u32,
    mask: u32,
    tail_size: u32,
    total_size: u32,
    cur_size: u32,
    pos: u32,
    /// The bytes of a short first write, which are not repeated after the window.
    first: u32,
    /// Two bytes in front, then the data, then the slack the 8-byte hashing reads into.
    data: Vec<u8>,
}

impl RingBuffer {
    fn new(window_bits: u32, tail_bits: u32) -> Self {
        let size = 1u32 << window_bits;
        let tail_size = 1u32 << tail_bits;
        RingBuffer {
            size,
            mask: size - 1,
            tail_size,
            total_size: size + tail_size,
            cur_size: 0,
            pos: 0,
            first: 0,
            data: Vec::new(),
        }
    }

    fn init_buffer(&mut self, buflen: u32) {
        const SLACK: usize = 7;
        let mut new_data = vec![0u8; 2 + buflen as usize + SLACK];
        if !self.data.is_empty() {
            let n = 2 + self.cur_size as usize + SLACK;
            new_data[..n].copy_from_slice(&self.data[..n]);
        }
        self.data = new_data;
        self.cur_size = buflen;
        self.data[0] = 0;
        self.data[1] = 0;
        for i in 0..SLACK {
            self.data[2 + self.cur_size as usize + i] = 0;
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let n = bytes.len();
        if self.pos == 0 && (n as u32) < self.tail_size {
            self.pos = n as u32;
            self.first = self.pos;
            self.init_buffer(self.pos);
            self.data[2..2 + n].copy_from_slice(bytes);
            return;
        }
        if self.cur_size < self.total_size {
            // Until the data nears the window, a position is its own index and nothing reads
            // past the block being written, so the buffer follows the data and not the window,
            // which can be 2 GiB.
            let at = self.pos as usize;
            let end = at + n;
            let wanted = (end + self.tail_size as usize).next_power_of_two();
            if wanted < self.size as usize {
                if wanted as u32 > self.cur_size {
                    self.init_buffer(wanted as u32);
                }
                self.data[2 + at..2 + end].copy_from_slice(bytes);
                self.pos = end as u32;
                return;
            }
            self.init_buffer(self.total_size);
            let size = self.size as usize;
            self.data[2 + size - 2] = 0;
            self.data[2 + size - 1] = 0;
            self.data[2 + size] = 241;
            // What a whole buffer would have repeated after the window by now.
            let (from, to) = (self.first as usize, at.min(self.tail_size as usize));
            if from < to {
                self.data.copy_within(2 + from..2 + to, 2 + size + from);
            }
        }
        let masked_pos = (self.pos & self.mask) as usize;
        let size = self.size as usize;
        if masked_pos < self.tail_size as usize {
            let p = size + masked_pos;
            let m = n.min(self.tail_size as usize - masked_pos);
            self.data[2 + p..2 + p + m].copy_from_slice(&bytes[..m]);
        }
        if masked_pos + n <= size {
            self.data[2 + masked_pos..2 + masked_pos + n].copy_from_slice(bytes);
        } else {
            let first = n.min(self.total_size as usize - masked_pos);
            self.data[2 + masked_pos..2 + masked_pos + first].copy_from_slice(&bytes[..first]);
            let rest = n - (size - masked_pos);
            self.data[2..2 + rest].copy_from_slice(&bytes[size - masked_pos..]);
        }
        self.data[0] = self.data[2 + size - 2];
        self.data[1] = self.data[2 + size - 1];
        let rb_pos_mask = (1u32 << 31) - 1;
        let not_first_lap = self.pos & (1 << 31) != 0;
        self.pos = (self.pos & rb_pos_mask).wrapping_add((n as u32) & rb_pos_mask);
        if not_first_lap {
            self.pos |= 1 << 31;
        }
    }

    fn buffer(&self) -> &[u8] {
        &self.data[2..]
    }
}

// ---------------------------------------------------------------------------------------------
// The context-modeling decisions.

fn estimate_entropy(population: &[u32]) -> f64 {
    let mut total = 0usize;
    let mut result = 0f64;
    for &p in population {
        total += p as usize;
        result += f64::from(p) * fast_log2(p as usize);
    }
    total as f64 * fast_log2(total) - result
}

static CONTEXT_MAP_CONTINUATION: [u32; 64] = {
    let mut a = [0u32; 64];
    a[0] = 1;
    a[1] = 1;
    a[2] = 2;
    a[3] = 2;
    a
};
static CONTEXT_MAP_SIMPLE_UTF8: [u32; 64] = {
    let mut a = [0u32; 64];
    a[2] = 1;
    a[3] = 1;
    a
};
static CONTEXT_MAP_COMPLEX_UTF8: [u32; 64] = [
    11, 11, 12, 12, 0, 0, 0, 0, 1, 1, 9, 9, 2, 2, 2, 2, 1, 1, 1, 1, 8, 3, 3, 3, 1, 1, 1, 1, 2, 2,
    2, 2, 8, 4, 4, 4, 8, 7, 4, 4, 8, 0, 0, 0, 3, 3, 3, 3, 5, 5, 10, 5, 5, 5, 10, 5, 6, 6, 6, 6, 6,
    6, 6, 6,
];

fn choose_context_map(quality: i32, bigram_histo: &[u32]) -> (usize, Option<&'static [u32; 64]>) {
    let mut monogram_histo = [0u32; 3];
    let mut two_prefix_histo = [0u32; 6];
    for i in 0..9 {
        monogram_histo[i % 3] += bigram_histo[i];
        two_prefix_histo[i % 6] += bigram_histo[i];
    }
    let mut entropy = [0f64; 4];
    entropy[1] = estimate_entropy(&monogram_histo);
    entropy[2] =
        estimate_entropy(&two_prefix_histo[..3]) + estimate_entropy(&two_prefix_histo[3..]);
    entropy[3] = 0.0;
    for i in 0..3 {
        entropy[3] += estimate_entropy(&bigram_histo[3 * i..3 * i + 3]);
    }
    let total = monogram_histo[0] + monogram_histo[1] + monogram_histo[2];
    entropy[0] = 1.0 / f64::from(total);
    entropy[1] *= entropy[0];
    entropy[2] *= entropy[0];
    entropy[3] *= entropy[0];
    if quality < 7 {
        entropy[3] = entropy[1] * 10.0;
    }
    if entropy[1] - entropy[2] < 0.2 && entropy[1] - entropy[3] < 0.2 {
        (1, None)
    } else if entropy[2] - entropy[3] < 0.02 {
        (2, Some(&CONTEXT_MAP_SIMPLE_UTF8))
    } else {
        (3, Some(&CONTEXT_MAP_CONTINUATION))
    }
}

fn should_use_complex_static_context_map(
    input: &[u8],
    mut start_pos: usize,
    length: usize,
    mask: usize,
    size_hint: usize,
) -> bool {
    if size_hint < (1 << 20) {
        return false;
    }
    let end_pos = start_pos + length;
    let mut combined_histo = [0u32; 32];
    let mut context_histo = [0u32; 32 * MAX_STATIC_CONTEXTS];
    let mut total = 0u32;
    while start_pos + 64 <= end_pos {
        let stride_end_pos = start_pos + 64;
        let mut prev2 = input[start_pos & mask];
        let mut prev1 = input[(start_pos + 1) & mask];
        for pos in start_pos + 2..stride_end_pos {
            let literal = input[pos & mask];
            let context = CONTEXT_MAP_COMPLEX_UTF8
                [literal_context(CONTEXT_UTF8, prev1, prev2) as usize]
                as usize;
            total += 1;
            combined_histo[(literal >> 3) as usize] += 1;
            context_histo[(context << 5) + (literal >> 3) as usize] += 1;
            prev2 = prev1;
            prev1 = literal;
        }
        start_pos += 4096;
    }
    let mut entropy = [0f64; 3];
    entropy[1] = estimate_entropy(&combined_histo);
    for i in 0..MAX_STATIC_CONTEXTS {
        entropy[2] += estimate_entropy(&context_histo[i << 5..(i << 5) + 32]);
    }
    entropy[0] = 1.0 / f64::from(total);
    entropy[1] *= entropy[0];
    entropy[2] *= entropy[0];
    !(entropy[2] > 3.0 || entropy[1] - entropy[2] < 0.2)
}

fn decide_over_literal_context_modeling(
    input: &[u8],
    mut start_pos: usize,
    length: usize,
    mask: usize,
    quality: i32,
    size_hint: usize,
) -> (usize, Option<&'static [u32; 64]>) {
    if quality < 5 || length < 64 {
        (1, None)
    } else if should_use_complex_static_context_map(input, start_pos, length, mask, size_hint) {
        (MAX_STATIC_CONTEXTS, Some(&CONTEXT_MAP_COMPLEX_UTF8))
    } else {
        let end_pos = start_pos + length;
        let mut bigram = [0u32; 9];
        const LUT: [usize; 4] = [0, 0, 1, 2];
        while start_pos + 64 <= end_pos {
            let stride_end_pos = start_pos + 64;
            let mut prev = LUT[(input[start_pos & mask] >> 6) as usize] * 3;
            for pos in start_pos + 1..stride_end_pos {
                let literal = input[pos & mask];
                bigram[prev + LUT[(literal >> 6) as usize]] += 1;
                prev = LUT[(literal >> 6) as usize] * 3;
            }
            start_pos += 4096;
        }
        choose_context_map(quality, &bigram)
    }
}

fn should_compress(
    data: &[u8],
    mask: usize,
    last_flush_pos: u64,
    bytes: usize,
    num_literals: usize,
    num_commands: usize,
) -> bool {
    if bytes <= 2 {
        return false;
    }
    if num_commands < (bytes >> 8) + 2 && (num_literals as f64) > 0.99 * bytes as f64 {
        let mut literal_histo = [0u32; 256];
        const SAMPLE_RATE: usize = 13;
        const INV_SAMPLE_RATE: f64 = 1.0 / 13.0;
        const MIN_ENTROPY: f64 = 7.92;
        let bit_cost_threshold = bytes as f64 * MIN_ENTROPY * INV_SAMPLE_RATE;
        let t = bytes.div_ceil(SAMPLE_RATE);
        let mut pos = last_flush_pos as u32;
        for _ in 0..t {
            literal_histo[data[pos as usize & mask] as usize] += 1;
            pos = pos.wrapping_add(SAMPLE_RATE as u32);
        }
        if bits_entropy(&literal_histo) > bit_cost_threshold {
            return false;
        }
    }
    true
}

fn choose_context_mode(quality: i32, data: &[u8], pos: usize, mask: usize, length: usize) -> u8 {
    if quality >= 10 && !is_mostly_utf8(data, pos, mask, length, MIN_UTF8_RATIO) {
        CONTEXT_SIGNED
    } else {
        CONTEXT_UTF8
    }
}

// ---------------------------------------------------------------------------------------------
// The encoder.

/// A streaming Brotli encoder. Feed input with `write`, then call `finish`.
pub struct Encoder {
    params: Params,
    ring: RingBuffer,
    input_pos: u64,
    last_processed_pos: u64,
    last_flush_pos: u64,
    commands: Vec<Command>,
    num_literals: usize,
    last_insert_len: usize,
    dist_cache: [i32; 16],
    saved_dist_cache: [i32; 16],
    prev_byte: u8,
    prev_byte2: u8,
    hasher: Option<Hasher>,
    last_bytes: u16,
    last_bytes_bits: u8,
    is_last_block_emitted: bool,
    finished: bool,
    storage: Vec<u8>,
    table: Vec<i32>,
    one_pass: Option<Box<OnePassArena>>,
    two_pass: Option<Box<TwoPassArena>>,
    command_buf: Vec<u32>,
    literal_buf: Vec<u8>,
    size_hint_set: bool,
}

impl Encoder {
    /// A new encoder. `size_hint` is the expected input length (0 to learn it from the first
    /// write); `quality` is 0 to 11 and `lgwin` 10 to 24, or up to 30 for large-window streams.
    pub fn new(quality: u32, lgwin: u32, size_hint: usize) -> Encoder {
        let quality = quality.min(11) as i32;
        let large_window = lgwin > 24 && quality > 2;
        let max_lgwin = if large_window { 30 } else { 24 };
        let lgwin = lgwin.clamp(10, max_lgwin);
        let mut params = Params {
            quality,
            lgwin,
            lgblock: 0,
            size_hint,
            large_window,
            dist: DistanceParams::new(0, 0, large_window),
        };
        params.lgblock = compute_lgblock(&params);
        params.dist = DistanceParams::new(0, 0, large_window);
        let rb_bits = 1 + params.lgwin.max(params.lgblock);
        let ring = RingBuffer::new(rb_bits, params.lgblock);
        let mut header_lgwin = params.lgwin;
        if quality <= 1 {
            header_lgwin = header_lgwin.max(18);
        }
        let (last_bytes, last_bytes_bits) = encode_window_bits(header_lgwin, large_window);
        let mut dist_cache = [0i32; 16];
        dist_cache[..4].copy_from_slice(&[4, 11, 15, 16]);
        Encoder {
            size_hint_set: size_hint != 0,
            params,
            ring,
            input_pos: 0,
            last_processed_pos: 0,
            last_flush_pos: 0,
            commands: Vec::new(),
            num_literals: 0,
            last_insert_len: 0,
            dist_cache,
            saved_dist_cache: dist_cache,
            prev_byte: 0,
            prev_byte2: 0,
            hasher: None,
            last_bytes,
            last_bytes_bits,
            is_last_block_emitted: false,
            finished: false,
            storage: Vec::new(),
            table: Vec::new(),
            one_pass: if quality == 0 {
                Some(Box::new(OnePassArena::new()))
            } else {
                None
            },
            two_pass: if quality == 1 {
                Some(Box::new(TwoPassArena::new()))
            } else {
                None
            },
            command_buf: Vec::new(),
            literal_buf: Vec::new(),
        }
    }

    fn input_block_size(&self) -> usize {
        1usize << self.params.lgblock
    }

    fn unprocessed(&self) -> u64 {
        self.input_pos - self.last_processed_pos
    }

    fn remaining_block_size(&self) -> usize {
        let delta = self.unprocessed();
        let block = self.input_block_size();
        if delta >= block as u64 {
            0
        } else {
            block - delta as usize
        }
    }

    /// Feeds input; compressed bytes that become ready are appended to `out`.
    pub fn write(&mut self, mut input: &[u8], out: &mut Vec<u8>) {
        debug_assert!(!self.finished);
        if self.params.quality <= 1 {
            let limit = 1usize << self.params.lgwin;
            while !input.is_empty() {
                let block = limit.min(input.len());
                self.compress_fast_block(&input[..block], false, out);
                input = &input[block..];
            }
            return;
        }
        loop {
            let remaining = self.remaining_block_size();
            if remaining != 0 && !input.is_empty() {
                let n = remaining.min(input.len());
                self.copy_input(&input[..n]);
                input = &input[n..];
                continue;
            }
            if remaining == 0 {
                self.update_size_hint(input.len());
                self.encode_data(false, false, out);
                continue;
            }
            break;
        }
    }

    /// Ends the stream.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if self.finished {
            return;
        }
        if self.params.quality <= 1 {
            self.compress_fast_block(&[], true, out);
        } else {
            self.update_size_hint(0);
            self.encode_data(true, true, out);
        }
        self.finished = true;
    }

    fn update_size_hint(&mut self, available_in: usize) {
        if !self.size_hint_set && self.params.size_hint == 0 {
            let delta = self.unprocessed();
            let tail = available_in as u64;
            let limit = 1u64 << 30;
            let total = if delta >= limit || tail >= limit || delta + tail >= limit {
                limit
            } else {
                delta + tail
            };
            self.params.size_hint = total as usize;
        }
    }

    fn compress_fast_block(&mut self, input: &[u8], is_last: bool, out: &mut Vec<u8>) {
        let block_size = input.len();
        let quality = self.params.quality;
        let mut storage_ix = self.last_bytes_bits as usize;
        let need = 2 * block_size + 503;
        if self.storage.len() < need {
            self.storage.resize(need, 0);
        }
        // Slack so the 8-byte reads of the fragment coders stay inside the slice.
        let mut padded = Vec::with_capacity(block_size + 16);
        padded.extend_from_slice(input);
        padded.extend_from_slice(&[0u8; 16]);
        let max_table = if quality == 0 {
            1usize << 15
        } else {
            1usize << 17
        };
        let mut htsize = 256usize;
        while htsize < max_table && htsize < block_size {
            htsize <<= 1;
        }
        if quality == 0 && (htsize & 0xAAAAA) == 0 {
            htsize <<= 1;
        }
        if self.table.len() < htsize {
            self.table.resize(htsize, 0);
        }
        for t in &mut self.table[..htsize] {
            *t = 0;
        }
        self.storage[0] = self.last_bytes as u8;
        self.storage[1] = (self.last_bytes >> 8) as u8;
        if quality == 0 {
            compress_fragment_fast(
                self.one_pass.as_mut().unwrap(),
                &padded,
                block_size,
                is_last,
                &mut self.table[..htsize],
                htsize,
                &mut storage_ix,
                &mut self.storage,
            );
        } else {
            compress_fragment_two_pass(
                self.two_pass.as_mut().unwrap(),
                &padded,
                block_size,
                is_last,
                &mut self.command_buf,
                &mut self.literal_buf,
                &mut self.table[..htsize],
                htsize,
                &mut storage_ix,
                &mut self.storage,
            );
        }
        out.extend_from_slice(&self.storage[..storage_ix >> 3]);
        self.last_bytes = u16::from(self.storage[storage_ix >> 3]);
        self.last_bytes_bits = (storage_ix & 7) as u8;
        self.last_processed_pos = self.input_pos;
        self.input_pos += block_size as u64;
        self.last_processed_pos = self.input_pos;
    }

    fn copy_input(&mut self, input: &[u8]) {
        self.ring.write(input);
        self.input_pos += input.len() as u64;
        if self.ring.pos <= self.ring.mask {
            let at = 2 + self.ring.pos as usize;
            for b in &mut self.ring.data[at..at + 7] {
                *b = 0;
            }
        }
    }

    fn update_last_processed_pos(&mut self) -> bool {
        let wrapped_last = wrap_position(self.last_processed_pos);
        let wrapped_input = wrap_position(self.input_pos);
        self.last_processed_pos = self.input_pos;
        wrapped_input < wrapped_last
    }

    fn reset_hasher(&mut self) {
        let params = choose_hasher(&self.params);
        self.hasher = Some(Hasher::new(
            &params,
            self.params.quality,
            self.params.lgwin,
            false,
            0,
        ));
    }

    fn extend_last_command(&mut self, bytes: &mut u32, wrapped_last_processed_pos: &mut u32) {
        let mask = self.ring.mask as u64;
        let data = self.ring.buffer();
        let max_backward_distance = (1u64 << self.params.lgwin) - WINDOW_GAP as u64;
        let dist = self.params.dist;
        let cmd_dist = self.dist_cache[0] as u64;
        let last = self.commands.last_mut().unwrap();
        let last_copy_len = u64::from(last.copy_len & 0x1FF_FFFF);
        let last_processed_pos = self.last_processed_pos - last_copy_len;
        let max_distance = last_processed_pos.min(max_backward_distance);
        let distance_code = last.restore_distance_code(&dist);
        if (distance_code < 16 || u64::from(distance_code - 15) == cmd_dist)
            && cmd_dist <= max_distance
        {
            while *bytes != 0
                && data[(u64::from(*wrapped_last_processed_pos) & mask) as usize]
                    == data[(u64::from(*wrapped_last_processed_pos).wrapping_sub(cmd_dist) & mask)
                        as usize]
            {
                last.copy_len += 1;
                *bytes -= 1;
                *wrapped_last_processed_pos += 1;
            }
        }
        if distance_code < 16 || u64::from(distance_code - 15) == cmd_dist {
            last.cmd_prefix = get_length_code(
                last.insert_len as usize,
                (last.copy_len & 0x1FF_FFFF) as usize + (last.copy_len >> 25) as usize,
                (last.dist_prefix & 0x3FF) == 0,
            );
        }
    }

    fn encode_data(&mut self, is_last: bool, force_flush: bool, out: &mut Vec<u8>) {
        let delta = self.unprocessed();
        let mut bytes = delta as u32;
        let mut wrapped_last_processed_pos = wrap_position(self.last_processed_pos);
        let mask = self.ring.mask as usize;
        if delta == 0 {
            if self.ring.data.is_empty() {
                if is_last {
                    self.last_bytes |= 3u16 << self.last_bytes_bits;
                    self.last_bytes_bits += 2;
                    out.push(self.last_bytes as u8);
                    if self.last_bytes_bits > 8 {
                        out.push((self.last_bytes >> 8) as u8);
                    }
                    self.is_last_block_emitted = true;
                }
                return;
            } else if !is_last && !force_flush {
                return;
            }
        }
        if self.is_last_block_emitted {
            return;
        }
        if is_last {
            self.is_last_block_emitted = true;
        }
        {
            let want = self.commands.len() + (bytes as usize) / 2 + 1;
            if self.commands.capacity() < want {
                self.commands
                    .reserve(want - self.commands.len() + (bytes as usize) / 4 + 16);
            }
        }
        if self.hasher.is_none() {
            let hp = choose_hasher(&self.params);
            let one_shot = wrapped_last_processed_pos == 0 && is_last;
            self.hasher = Some(Hasher::new(
                &hp,
                self.params.quality,
                self.params.lgwin,
                one_shot,
                bytes as usize,
            ));
        }
        {
            let data = &self.ring.data[2..];
            self.hasher.as_mut().unwrap().stitch_to_previous_block(
                bytes as usize,
                wrapped_last_processed_pos as usize,
                data,
                mask,
            );
        }
        let literal_context_mode = choose_context_mode(
            self.params.quality,
            &self.ring.data[2..],
            wrap_position(self.last_flush_pos) as usize,
            mask,
            (self.input_pos - self.last_flush_pos) as usize,
        );
        if !self.commands.is_empty() && self.last_insert_len == 0 {
            self.extend_last_command(&mut bytes, &mut wrapped_last_processed_pos);
        }
        {
            let params = RefParams {
                quality: self.params.quality,
                lgwin: self.params.lgwin,
                dist: &self.params.dist,
            };
            let data = &self.ring.data[2..];
            let hasher = self.hasher.as_mut().unwrap();
            if self.params.quality == 10 {
                create_zopfli_backward_references(
                    bytes as usize,
                    wrapped_last_processed_pos as usize,
                    data,
                    mask,
                    &params,
                    hasher,
                    &mut self.dist_cache,
                    &mut self.last_insert_len,
                    &mut self.commands,
                    &mut self.num_literals,
                );
            } else if self.params.quality == 11 {
                create_hq_zopfli_backward_references(
                    bytes as usize,
                    wrapped_last_processed_pos as usize,
                    data,
                    mask,
                    &params,
                    hasher,
                    &mut self.dist_cache,
                    &mut self.last_insert_len,
                    &mut self.commands,
                    &mut self.num_literals,
                );
            } else {
                create_backward_references(
                    bytes as usize,
                    wrapped_last_processed_pos as usize,
                    data,
                    mask,
                    &params,
                    hasher,
                    &mut self.dist_cache,
                    &mut self.last_insert_len,
                    &mut self.commands,
                    &mut self.num_literals,
                );
            }
        }
        {
            let max_length = {
                let bits =
                    (1 + self.params.lgwin.max(self.params.lgblock)).min(MAX_INPUT_BLOCK_BITS);
                1usize << bits
            };
            let max_literals = max_length / 8;
            let max_commands = max_length / 8;
            let processed_bytes = (self.input_pos - self.last_flush_pos) as usize;
            let next_input_fits_metablock = processed_bytes + self.input_block_size() <= max_length;
            let should_flush = self.params.quality < 4
                && self.num_literals + self.commands.len() >= MAX_NUM_DELAYED_SYMBOLS;
            if !is_last
                && !force_flush
                && !should_flush
                && next_input_fits_metablock
                && self.num_literals < max_literals
                && self.commands.len() < max_commands
            {
                if self.update_last_processed_pos() {
                    self.reset_hasher();
                }
                return;
            }
        }
        if self.last_insert_len > 0 {
            self.commands
                .push(Command::insert_only(self.last_insert_len));
            self.num_literals += self.last_insert_len;
            self.last_insert_len = 0;
        }
        if !is_last && self.input_pos == self.last_flush_pos {
            return;
        }
        let metablock_size = (self.input_pos - self.last_flush_pos) as usize;
        let need = 2 * metablock_size + 503;
        if self.storage.len() < need {
            self.storage.resize(need, 0);
        }
        let mut storage_ix = self.last_bytes_bits as usize;
        self.storage[0] = self.last_bytes as u8;
        self.storage[1] = (self.last_bytes >> 8) as u8;
        self.write_meta_block_internal(
            metablock_size,
            is_last,
            literal_context_mode,
            &mut storage_ix,
        );
        out.extend_from_slice(&self.storage[..storage_ix >> 3]);
        self.last_bytes = u16::from(self.storage[storage_ix >> 3]);
        self.last_bytes_bits = (storage_ix & 7) as u8;
        self.last_flush_pos = self.input_pos;
        if self.update_last_processed_pos() {
            self.reset_hasher();
        }
        if self.last_flush_pos > 0 {
            self.prev_byte =
                self.ring.data[2 + ((self.last_flush_pos as u32).wrapping_sub(1) as usize & mask)];
        }
        if self.last_flush_pos > 1 {
            self.prev_byte2 =
                self.ring.data[2 + ((self.last_flush_pos as u32).wrapping_sub(2) as usize & mask)];
        }
        self.commands.clear();
        self.num_literals = 0;
        self.saved_dist_cache = self.dist_cache;
    }

    fn write_meta_block_internal(
        &mut self,
        bytes: usize,
        is_last: bool,
        literal_context_mode: u8,
        pos: &mut usize,
    ) {
        let mask = self.ring.mask as usize;
        let wrapped_last_flush_pos = wrap_position(self.last_flush_pos) as usize;
        let params = self.params.clone();
        let data = &self.ring.data[2..];
        let storage = &mut self.storage;
        if bytes == 0 {
            write_bits(2, 3, pos, storage);
            *pos = (*pos + 7) & !7;
            return;
        }
        if !should_compress(
            data,
            mask,
            self.last_flush_pos,
            bytes,
            self.num_literals,
            self.commands.len(),
        ) {
            self.dist_cache[..4].copy_from_slice(&self.saved_dist_cache[..4]);
            store_uncompressed_meta_block(
                is_last,
                data,
                wrapped_last_flush_pos,
                mask,
                bytes,
                pos,
                storage,
            );
            return;
        }
        let last_bytes = u16::from(storage[1]) << 8 | u16::from(storage[0]);
        let last_bytes_bits = *pos;
        let mut block_dist = params.dist;
        if params.quality <= 2 {
            store_meta_block_fast(
                data,
                wrapped_last_flush_pos,
                bytes,
                mask,
                is_last,
                &params.dist,
                &self.commands,
                pos,
                storage,
            );
        } else if params.quality < 4 {
            store_meta_block_trivial(
                data,
                wrapped_last_flush_pos,
                bytes,
                mask,
                is_last,
                &params.dist,
                &self.commands,
                pos,
                storage,
            );
        } else {
            let mut mb = MetaBlockSplit::default();
            if params.quality < 10 {
                let (num_literal_contexts, map) = decide_over_literal_context_modeling(
                    data,
                    wrapped_last_flush_pos,
                    bytes,
                    mask,
                    params.quality,
                    params.size_hint,
                );
                build_meta_block_greedy(
                    data,
                    wrapped_last_flush_pos,
                    mask,
                    self.prev_byte,
                    self.prev_byte2,
                    literal_context_mode,
                    num_literal_contexts,
                    map.map(|m| &m[..]).unwrap_or(&[]),
                    &self.commands,
                    &mut mb,
                );
            } else {
                let mut bp = BuildParams {
                    quality: params.quality,
                    large_window: params.large_window,
                    disable_literal_context_modeling: false,
                    dist: params.dist,
                };
                build_meta_block(
                    data,
                    wrapped_last_flush_pos,
                    mask,
                    &mut bp,
                    self.prev_byte,
                    self.prev_byte2,
                    &mut self.commands,
                    literal_context_mode,
                    &mut mb,
                );
                block_dist = bp.dist;
            }
            optimize_histograms(block_dist.alphabet_size_limit as usize, &mut mb);
            store_meta_block(
                data,
                wrapped_last_flush_pos,
                bytes,
                mask,
                self.prev_byte,
                self.prev_byte2,
                is_last,
                &block_dist,
                literal_context_mode,
                &self.commands,
                &mb,
                pos,
                storage,
            );
        }
        if bytes + 4 < (*pos >> 3) {
            self.dist_cache[..4].copy_from_slice(&self.saved_dist_cache[..4]);
            storage[0] = last_bytes as u8;
            storage[1] = (last_bytes >> 8) as u8;
            *pos = last_bytes_bits;
            store_uncompressed_meta_block(
                is_last,
                data,
                wrapped_last_flush_pos,
                mask,
                bytes,
                pos,
                storage,
            );
        }
    }
}

/// Compresses all of `data` at once.
pub fn compress(data: &[u8], quality: u32, lgwin: u32) -> Vec<u8> {
    let mut enc = Encoder::new(quality, lgwin, 0);
    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    enc.write(data, &mut out);
    enc.finish(&mut out);
    out
}
