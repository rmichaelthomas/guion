//! The bzip2 encoder: the first run-length stage, a Burrows-Wheeler transform sorted by
//! induced suffix sorting, move-to-front with run-length coding of zeros, and Huffman coding
//! with up to six tables chosen per 50 symbols, refined over four passes, as bzip2 1.0.8 does.
//! The streams are bzip2 streams any reader reads; the bytes are not bzip2's own.

use super::crc;
use super::sais::sais;

const MAX_ALPHA: usize = 258;
const GROUP_SIZE: usize = 50;
const ITERATIONS: usize = 4;
const MAX_CODE_LEN: u8 = 17;
/// Rotations are sorted as suffixes of the block followed by this many bytes of itself; a
/// block in which two rotations agree on this many bytes is sorted the slow way.
const WRAP: usize = 2048;

struct BitWriter {
    acc: u64,
    n: u32,
}

impl BitWriter {
    #[inline(always)]
    fn put(&mut self, out: &mut Vec<u8>, value: u32, len: u32) {
        // `len` is at most 32; the accumulator holds fewer than 8 bits between calls.
        self.acc = (self.acc << len) | u64::from(value);
        self.n += len;
        while self.n >= 8 {
            self.n -= 8;
            out.push((self.acc >> self.n) as u8);
        }
        self.acc &= (1u64 << self.n) - 1;
    }

    fn finish(&mut self, out: &mut Vec<u8>) {
        if self.n > 0 {
            out.push((self.acc << (8 - self.n)) as u8);
            self.acc = 0;
            self.n = 0;
        }
    }
}

pub struct Encoder {
    level: u32,
    block_max: usize,
    block: Vec<u8>,
    in_use: [bool; 256],
    block_crc: u32,
    combined_crc: u32,
    run_ch: i32,
    run_len: u32,
    writer: BitWriter,
    started: bool,
}

impl Encoder {
    pub fn new(level: u32) -> Encoder {
        let block_max = 100_000 * level as usize - 19;
        Encoder {
            level,
            block_max,
            block: Vec::with_capacity(block_max + 64),
            in_use: [false; 256],
            block_crc: 0xffff_ffff,
            combined_crc: 0,
            run_ch: 256,
            run_len: 0,
            writer: BitWriter { acc: 0, n: 0 },
            started: false,
        }
    }

    fn add_run(&mut self) {
        let ch = self.run_ch as u8;
        let len = self.run_len;
        self.block_crc = crc::update_run(self.block_crc, ch, len as usize);
        self.in_use[ch as usize] = true;
        match len {
            1..=3 => {
                for _ in 0..len {
                    self.block.push(ch);
                }
            }
            _ => {
                self.in_use[(len - 4) as usize] = true;
                self.block
                    .extend_from_slice(&[ch, ch, ch, ch, (len - 4) as u8]);
            }
        }
    }

    /// Takes input, writing whole blocks to `out` as they fill.
    pub fn write(&mut self, data: &[u8], out: &mut Vec<u8>) {
        let mut i = 0;
        while i < data.len() {
            if self.block.len() >= self.block_max {
                self.compress_block(out, false);
            }
            let room_end = data.len();
            while i < room_end {
                if self.block.len() >= self.block_max {
                    break;
                }
                let b = data[i];
                i += 1;
                let ch = i32::from(b);
                if ch == self.run_ch && self.run_len < 255 {
                    self.run_len += 1;
                } else {
                    if self.run_ch < 256 {
                        self.add_run();
                    }
                    self.run_ch = ch;
                    self.run_len = 1;
                }
            }
        }
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if self.run_ch < 256 {
            self.add_run();
            self.run_ch = 256;
            self.run_len = 0;
        }
        self.compress_block(out, true);
    }

    fn compress_block(&mut self, out: &mut Vec<u8>, last: bool) {
        if !self.started {
            self.started = true;
            for &b in b"BZh" {
                self.writer.put(out, u32::from(b), 8);
            }
            self.writer.put(out, u32::from(b'0') + self.level, 8);
        }
        if !self.block.is_empty() {
            let block_crc = !self.block_crc;
            self.combined_crc = self.combined_crc.rotate_left(1) ^ block_crc;
            self.write_block(out, block_crc);
            self.block.clear();
            self.in_use = [false; 256];
            self.block_crc = 0xffff_ffff;
        }
        if last {
            let w = &mut self.writer;
            w.put(out, 0x0017_7245, 24);
            w.put(out, 0x0038_5090, 24);
            w.put(out, self.combined_crc, 32);
            w.finish(out);
        }
    }

    fn write_block(&mut self, out: &mut Vec<u8>, block_crc: u32) {
        let n = self.block.len();
        let (last_column, orig_ptr) = bwt(&self.block);

        // Move-to-front with zero runs.
        let mut unseq_to_seq = [0u8; 256];
        let mut n_in_use = 0usize;
        for i in 0..256 {
            if self.in_use[i] {
                unseq_to_seq[i] = n_in_use as u8;
                n_in_use += 1;
            }
        }
        let eob = n_in_use + 1;
        let alpha = n_in_use + 2;
        let mut mtfv: Vec<u16> = Vec::with_capacity(n + 2);
        let mut freq = [0u32; MAX_ALPHA];
        let mut yy = [0u8; 256];
        for (i, y) in yy.iter_mut().enumerate().take(n_in_use) {
            *y = i as u8;
        }
        let mut z_pend = 0u32;
        let flush_run = |z: &mut u32, mtfv: &mut Vec<u16>, freq: &mut [u32; MAX_ALPHA]| {
            if *z > 0 {
                *z -= 1;
                loop {
                    let sym = (*z & 1) as u16;
                    mtfv.push(sym);
                    freq[sym as usize] += 1;
                    if *z < 2 {
                        break;
                    }
                    *z = (*z - 2) / 2;
                }
                *z = 0;
            }
        };
        for &byte in &last_column {
            let ll = unseq_to_seq[byte as usize];
            if yy[0] == ll {
                z_pend += 1;
            } else {
                flush_run(&mut z_pend, &mut mtfv, &mut freq);
                let mut j = 1usize;
                let mut prev = yy[0];
                loop {
                    let here = yy[j];
                    yy[j] = prev;
                    if here == ll {
                        break;
                    }
                    prev = here;
                    j += 1;
                }
                yy[0] = ll;
                mtfv.push((j + 1) as u16);
                freq[j + 1] += 1;
            }
        }
        flush_run(&mut z_pend, &mut mtfv, &mut freq);
        mtfv.push(eob as u16);
        freq[eob] += 1;
        let n_mtf = mtfv.len();

        // Initial tables: split the alphabet into ranges of equal frequency.
        let n_groups = match n_mtf {
            0..=199 => 2,
            200..=599 => 3,
            600..=1199 => 4,
            1200..=2399 => 5,
            _ => 6,
        };
        let mut len = [[0u8; MAX_ALPHA]; 6];
        let mut remaining = n_mtf as i64;
        let mut start = 0usize;
        let mut groups_left = n_groups as i64;
        for t in 0..n_groups {
            let target = remaining / groups_left;
            let mut stop = start as i64 - 1;
            let mut acc = 0i64;
            while acc < target && stop < alpha as i64 - 1 {
                stop += 1;
                acc += i64::from(freq[stop as usize]);
            }
            if stop > start as i64 && t != 0 && t != n_groups - 1 && t % 2 == 1 {
                acc -= i64::from(freq[stop as usize]);
                stop -= 1;
            }
            for v in 0..alpha {
                len[n_groups - 1 - t][v] = if v as i64 >= start as i64 && v as i64 <= stop {
                    0
                } else {
                    15
                };
            }
            start = (stop + 1) as usize;
            remaining -= acc;
            groups_left -= 1;
        }

        let n_selectors = n_mtf.div_ceil(GROUP_SIZE);
        let mut selector = vec![0u8; n_selectors];
        for _ in 0..ITERATIONS {
            let mut rfreq = [[0u32; MAX_ALPHA]; 6];
            for (g, chunk) in mtfv.chunks(GROUP_SIZE).enumerate() {
                let mut cost = [0u32; 6];
                for &sym in chunk {
                    for t in 0..n_groups {
                        cost[t] += u32::from(len[t][sym as usize]);
                    }
                }
                let mut best = 0;
                for t in 1..n_groups {
                    if cost[t] < cost[best] {
                        best = t;
                    }
                }
                selector[g] = best as u8;
                for &sym in chunk {
                    rfreq[best][sym as usize] += 1;
                }
            }
            for t in 0..n_groups {
                make_code_lengths(&mut len[t][..alpha], &rfreq[t][..alpha], MAX_CODE_LEN);
            }
        }

        // Codes.
        let mut code = [[0u32; MAX_ALPHA]; 6];
        for t in 0..n_groups {
            let min = *len[t][..alpha].iter().min().unwrap();
            let max = *len[t][..alpha].iter().max().unwrap();
            let mut vec = 0u32;
            for l in min..=max {
                for i in 0..alpha {
                    if len[t][i] == l {
                        code[t][i] = vec;
                        vec += 1;
                    }
                }
                vec <<= 1;
            }
        }

        // Write the block.
        let w = &mut self.writer;
        w.put(out, 0x31_4159, 24);
        w.put(out, 0x26_5359, 24);
        w.put(out, block_crc, 32);
        w.put(out, 0, 1);
        w.put(out, orig_ptr as u32, 24);
        let mut used16 = 0u32;
        for i in 0..16 {
            if self.in_use[i * 16..i * 16 + 16].iter().any(|&u| u) {
                used16 |= 0x8000 >> i;
            }
        }
        w.put(out, used16, 16);
        for i in 0..16 {
            if used16 & (0x8000 >> i) != 0 {
                let mut bits = 0u32;
                for j in 0..16 {
                    if self.in_use[i * 16 + j] {
                        bits |= 0x8000 >> j;
                    }
                }
                w.put(out, bits, 16);
            }
        }
        w.put(out, n_groups as u32, 3);
        w.put(out, n_selectors as u32, 15);
        let mut order = [0u8, 1, 2, 3, 4, 5];
        for &sel in &selector {
            let j = order.iter().position(|&v| v == sel).unwrap();
            order.copy_within(0..j, 1);
            order[0] = sel;
            for _ in 0..j {
                w.put(out, 1, 1);
            }
            w.put(out, 0, 1);
        }
        for t in 0..n_groups {
            let mut curr = i32::from(len[t][0]);
            w.put(out, curr as u32, 5);
            for i in 0..alpha {
                let target = i32::from(len[t][i]);
                while curr < target {
                    w.put(out, 2, 2);
                    curr += 1;
                }
                while curr > target {
                    w.put(out, 3, 2);
                    curr -= 1;
                }
                w.put(out, 0, 1);
            }
        }
        for (g, chunk) in mtfv.chunks(GROUP_SIZE).enumerate() {
            let t = selector[g] as usize;
            let (lens, codes) = (&len[t], &code[t]);
            for &sym in chunk {
                w.put(out, codes[sym as usize], u32::from(lens[sym as usize]));
            }
        }
    }
}

/// bzip2's own code-length construction: a Huffman tree over the frequencies (a zero counts as
/// one), flattened by halving the weights until no code is longer than `max_len`.
fn make_code_lengths(len: &mut [u8], freq: &[u32], max_len: u8) {
    let alpha = len.len();
    let mut heap = [0usize; MAX_ALPHA + 2];
    let mut weight = [0i64; MAX_ALPHA * 2];
    let mut parent = [0i32; MAX_ALPHA * 2];
    for i in 0..alpha {
        weight[i + 1] = i64::from(freq[i].max(1)) << 8;
    }
    let add = |a: i64, b: i64| -> i64 {
        (a & !0xff).wrapping_add(b & !0xff) | (1 + (a & 0xff).max(b & 0xff))
    };
    loop {
        let mut n_nodes = alpha;
        let mut n_heap = 0usize;
        heap[0] = 0;
        weight[0] = 0;
        parent[0] = -2;
        for i in 1..=alpha {
            parent[i] = -1;
            n_heap += 1;
            heap[n_heap] = i;
            let mut zz = n_heap;
            let tmp = heap[zz];
            while weight[tmp] < weight[heap[zz >> 1]] {
                heap[zz] = heap[zz >> 1];
                zz >>= 1;
            }
            heap[zz] = tmp;
        }
        let down = |heap: &mut [usize], weight: &[i64], n_heap: usize| {
            let mut zz = 1usize;
            let tmp = heap[zz];
            loop {
                let mut yy = zz << 1;
                if yy > n_heap {
                    break;
                }
                if yy < n_heap && weight[heap[yy + 1]] < weight[heap[yy]] {
                    yy += 1;
                }
                if weight[tmp] < weight[heap[yy]] {
                    break;
                }
                heap[zz] = heap[yy];
                zz = yy;
            }
            heap[zz] = tmp;
        };
        while n_heap > 1 {
            let n1 = heap[1];
            heap[1] = heap[n_heap];
            n_heap -= 1;
            down(&mut heap, &weight, n_heap);
            let n2 = heap[1];
            heap[1] = heap[n_heap];
            n_heap -= 1;
            down(&mut heap, &weight, n_heap);
            n_nodes += 1;
            parent[n1] = n_nodes as i32;
            parent[n2] = n_nodes as i32;
            weight[n_nodes] = add(weight[n1], weight[n2]);
            parent[n_nodes] = -1;
            n_heap += 1;
            heap[n_heap] = n_nodes;
            let mut zz = n_heap;
            let tmp = heap[zz];
            while weight[tmp] < weight[heap[zz >> 1]] {
                heap[zz] = heap[zz >> 1];
                zz >>= 1;
            }
            heap[zz] = tmp;
        }
        let mut too_long = false;
        for i in 1..=alpha {
            let mut j = 0u8;
            let mut k = i;
            while parent[k] >= 0 {
                k = parent[k] as usize;
                j += 1;
            }
            len[i - 1] = j;
            if j > max_len {
                too_long = true;
            }
        }
        if !too_long {
            break;
        }
        for w in weight.iter_mut().take(alpha + 1).skip(1) {
            let j = *w >> 8;
            *w = (1 + j / 2) << 8;
        }
    }
}

/// The last column of the sorted rotations of `block`, and the row of the unrotated block.
pub fn bwt(block: &[u8]) -> (Vec<u8>, usize) {
    let n = block.len();
    if n >= 4 * WRAP && !repeats_over_wrap(block) {
        if let Some(found) = bwt_wrapped(block) {
            return found;
        }
    }
    bwt_doubled(block)
}

/// Whether some `WRAP` bytes of the block occur twice (found by sampling: positions whose
/// eight-byte hash has its low six bits clear are anchors, and two anchors whose next 32 bytes
/// agree are compared in full). When they do, the wrapped sort would give up after the work is
/// done, so the block goes straight to the doubled sort. A repeat this misses costs only the
/// wasted wrapped sort.
fn repeats_over_wrap(block: &[u8]) -> bool {
    use std::collections::HashMap;
    let n = block.len();
    let mut seen: HashMap<u64, usize> = HashMap::with_capacity(n / 32);
    let word = |at: usize| u64::from_le_bytes(block[at..at + 8].try_into().expect("eight bytes"));
    for at in 0..n.saturating_sub(WRAP) {
        let h = word(at).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        if (h >> 40) & 31 != 0 {
            continue;
        }
        let key = (0..4).fold(0u64, |acc, k| {
            (acc ^ word(at + 8 * k))
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .rotate_left(23)
        });
        match seen.get(&key) {
            Some(&earlier) if block[earlier..earlier + WRAP] == block[at..at + WRAP] => {
                return true
            }
            Some(_) => {}
            None => {
                seen.insert(key, at);
            }
        }
    }
    false
}

/// Sorts the suffixes of the block followed by its own first `WRAP` bytes. That orders the
/// rotations correctly wherever two of them differ within `WRAP` bytes; when two neighbours do
/// not, it gives up.
fn bwt_wrapped(block: &[u8]) -> Option<(Vec<u8>, usize)> {
    let n = block.len();
    let mut text: Vec<u8> = Vec::with_capacity(n + WRAP);
    text.extend_from_slice(block);
    text.extend_from_slice(&block[..WRAP]);
    let mut s: Vec<u32> = Vec::with_capacity(text.len() + 1);
    s.extend(text.iter().map(|&b| u32::from(b) + 1));
    s.push(0);
    let mut sa = vec![0u32; s.len()];
    sais(&s, &mut sa, 257);
    drop(s);
    let mut order: Vec<u32> = Vec::with_capacity(n);
    order.extend(sa.iter().copied().filter(|&p| (p as usize) < n));
    drop(sa);
    for pair in order.windows(2) {
        let (a, b) = (pair[0] as usize, pair[1] as usize);
        if text[a..a + WRAP] == text[b..b + WRAP] {
            return None;
        }
    }
    Some(last_column(block, &order))
}

/// Sorts the suffixes of the block written twice; the first `n` of them, in order, are the
/// sorted rotations. Linear whatever the block holds.
fn bwt_doubled(block: &[u8]) -> (Vec<u8>, usize) {
    let n = block.len();
    let mut s: Vec<u32> = Vec::with_capacity(2 * n + 1);
    s.extend(block.iter().map(|&b| u32::from(b) + 1));
    s.extend(block.iter().map(|&b| u32::from(b) + 1));
    s.push(0);
    let mut sa = vec![0u32; s.len()];
    sais(&s, &mut sa, 257);
    drop(s);
    let mut order: Vec<u32> = Vec::with_capacity(n);
    order.extend(sa.iter().copied().filter(|&p| (p as usize) < n));
    last_column(block, &order)
}

fn last_column(block: &[u8], order: &[u32]) -> (Vec<u8>, usize) {
    let n = block.len();
    let mut column = Vec::with_capacity(n);
    let mut orig = 0usize;
    for (row, &p) in order.iter().enumerate() {
        let p = p as usize;
        if p == 0 {
            orig = row;
            column.push(block[n - 1]);
        } else {
            column.push(block[p - 1]);
        }
    }
    (column, orig)
}
