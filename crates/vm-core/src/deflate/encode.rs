//! The deflate encoder (RFC 1951), levels 0 to 9, on zlib's strategy: a 32 KiB window, hash
//! chains of three-byte strings, `deflate_fast` for levels 1 to 3 and `deflate_slow` (lazy
//! matching) for levels 4 to 9, the same configuration table, and blocks that are stored, fixed
//! or dynamic by exact cost. It follows the algorithms of zlib 1.3 (Jean-loup Gailly and Mark
//! Adler, the zlib license) and is written here in safe Rust.

use super::tables::*;

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const W_SIZE: usize = 1 << 15;
const W_MASK: usize = W_SIZE - 1;
const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const HASH_SHIFT: usize = HASH_BITS.div_ceil(MIN_MATCH);
const MIN_LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
const MAX_DIST: usize = W_SIZE - MIN_LOOKAHEAD;
const TOO_FAR: usize = 4096;
const LIT_BUFSIZE: usize = 1 << 14;
const SYM_END: usize = LIT_BUFSIZE - 1;
const WINDOW_SIZE: usize = 2 * W_SIZE;
const MAX_STORED: usize = 65535;

#[derive(Clone, Copy)]
enum Kind {
    Stored,
    Fast,
    Slow,
}

struct Config {
    good: usize,
    lazy: usize,
    nice: usize,
    chain: usize,
    kind: Kind,
}

const CONFIG: [Config; 10] = [
    Config {
        good: 0,
        lazy: 0,
        nice: 0,
        chain: 0,
        kind: Kind::Stored,
    },
    Config {
        good: 4,
        lazy: 4,
        nice: 8,
        chain: 4,
        kind: Kind::Fast,
    },
    Config {
        good: 4,
        lazy: 5,
        nice: 16,
        chain: 8,
        kind: Kind::Fast,
    },
    Config {
        good: 4,
        lazy: 6,
        nice: 32,
        chain: 32,
        kind: Kind::Fast,
    },
    Config {
        good: 4,
        lazy: 4,
        nice: 16,
        chain: 16,
        kind: Kind::Slow,
    },
    Config {
        good: 8,
        lazy: 16,
        nice: 32,
        chain: 32,
        kind: Kind::Slow,
    },
    Config {
        good: 8,
        lazy: 16,
        nice: 128,
        chain: 128,
        kind: Kind::Slow,
    },
    Config {
        good: 8,
        lazy: 32,
        nice: 128,
        chain: 256,
        kind: Kind::Slow,
    },
    Config {
        good: 32,
        lazy: 128,
        nice: 258,
        chain: 1024,
        kind: Kind::Slow,
    },
    Config {
        good: 32,
        lazy: 258,
        nice: 258,
        chain: 4096,
        kind: Kind::Slow,
    },
];

/// A tree node: `fc` is the frequency while the tree is built and the code afterwards; `dl` is
/// the parent while the tree is built and the code length afterwards.
#[derive(Clone, Copy, Default)]
struct Node {
    fc: u16,
    dl: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Literal,
    Distance,
    BitLength,
}

pub struct Deflater {
    kind: Kind,
    max_chain: usize,
    max_lazy: usize,
    good_match: usize,
    nice_match: usize,

    window: Vec<u8>,
    prev: Vec<u16>,
    head: Vec<u16>,
    ins_h: usize,
    block_start: isize,
    match_length: usize,
    prev_match: usize,
    match_available: bool,
    strstart: usize,
    match_start: usize,
    lookahead: usize,
    prev_length: usize,
    insert: usize,

    // Stored mode (level 0) collects up to one block here.
    stored: Vec<u8>,

    // Symbols of the block being built: distance (0 for a literal) and literal or length.
    sym_dist: Vec<u16>,
    sym_lc: Vec<u8>,
    dyn_ltree: [Node; HEAP_SIZE],
    dyn_dtree: [Node; 2 * D_CODES + 1],
    bl_tree: [Node; 2 * BL_CODES + 1],
    l_max_code: usize,
    d_max_code: usize,
    bl_max_code: usize,
    bl_count: [u16; MAX_BITS + 1],
    heap: [usize; HEAP_SIZE],
    heap_len: usize,
    heap_max: usize,
    depth: [u8; HEAP_SIZE],
    opt_len: i64,
    static_len: i64,

    bi_buf: u64,
    bi_valid: u32,
    /// Compressed bytes not yet taken by the caller.
    pub out: Vec<u8>,
}

impl Deflater {
    /// A new encoder at `level` (0 to 9).
    pub fn new(level: u32) -> Deflater {
        let level = (level as usize).min(9);
        let config = &CONFIG[level];
        let mut d = Deflater {
            kind: config.kind,
            max_chain: config.chain,
            max_lazy: config.lazy,
            good_match: config.good,
            nice_match: config.nice,
            window: Vec::new(),
            prev: Vec::new(),
            head: Vec::new(),
            ins_h: 0,
            block_start: 0,
            match_length: MIN_MATCH - 1,
            prev_match: 0,
            match_available: false,
            strstart: 0,
            match_start: 0,
            lookahead: 0,
            prev_length: MIN_MATCH - 1,
            insert: 0,
            stored: Vec::new(),
            sym_dist: Vec::new(),
            sym_lc: Vec::new(),
            dyn_ltree: [Node::default(); HEAP_SIZE],
            dyn_dtree: [Node::default(); 2 * D_CODES + 1],
            bl_tree: [Node::default(); 2 * BL_CODES + 1],
            l_max_code: 0,
            d_max_code: 0,
            bl_max_code: 0,
            bl_count: [0; MAX_BITS + 1],
            heap: [0; HEAP_SIZE],
            heap_len: 0,
            heap_max: 0,
            depth: [0; HEAP_SIZE],
            opt_len: 0,
            static_len: 0,
            bi_buf: 0,
            bi_valid: 0,
            out: Vec::new(),
        };
        if level > 0 {
            d.window = vec![0u8; WINDOW_SIZE + 16];
            d.prev = vec![0u16; W_SIZE];
            d.head = vec![0u16; HASH_SIZE];
            d.sym_dist = Vec::with_capacity(SYM_END);
            d.sym_lc = Vec::with_capacity(SYM_END);
            d.init_block();
        }
        d
    }

    // ----- bit output ---------------------------------------------------------------------

    #[inline(always)]
    fn send_bits(&mut self, value: u32, length: u32) {
        self.bi_buf |= u64::from(value) << self.bi_valid;
        self.bi_valid += length;
        if self.bi_valid >= 32 {
            self.out
                .extend_from_slice(&(self.bi_buf as u32).to_le_bytes());
            self.bi_buf >>= 32;
            self.bi_valid -= 32;
        }
    }

    fn bi_windup(&mut self) {
        let mut valid = self.bi_valid;
        let mut buf = self.bi_buf;
        while valid > 0 {
            self.out.push(buf as u8);
            buf >>= 8;
            valid = valid.saturating_sub(8);
        }
        self.bi_buf = 0;
        self.bi_valid = 0;
    }

    fn stored_block(&mut self, data: &[u8], last: bool) {
        self.send_bits(u32::from(last), 3);
        self.bi_windup();
        let len = data.len() as u16;
        self.out.extend_from_slice(&len.to_le_bytes());
        self.out.extend_from_slice(&(!len).to_le_bytes());
        self.out.extend_from_slice(data);
    }

    // ----- trees --------------------------------------------------------------------------

    fn init_block(&mut self) {
        for node in &mut self.dyn_ltree[..L_CODES] {
            node.fc = 0;
        }
        for node in &mut self.dyn_dtree[..D_CODES] {
            node.fc = 0;
        }
        for node in &mut self.bl_tree[..BL_CODES] {
            node.fc = 0;
        }
        self.dyn_ltree[END_BLOCK].fc = 1;
        self.opt_len = 0;
        self.static_len = 0;
        self.sym_dist.clear();
        self.sym_lc.clear();
    }

    fn tree_mut(&mut self, which: Which) -> &mut [Node] {
        match which {
            Which::Literal => &mut self.dyn_ltree[..],
            Which::Distance => &mut self.dyn_dtree[..],
            Which::BitLength => &mut self.bl_tree[..],
        }
    }

    fn smaller(tree: &[Node], depth: &[u8], n: usize, m: usize) -> bool {
        tree[n].fc < tree[m].fc || (tree[n].fc == tree[m].fc && depth[n] <= depth[m])
    }

    fn pqdownheap(&mut self, which: Which, mut k: usize) {
        let v = self.heap[k];
        let mut j = k << 1;
        let heap_len = self.heap_len;
        // Split borrows: the tree, the heap and the depths are separate fields.
        let tree: &[Node] = match which {
            Which::Literal => &self.dyn_ltree[..],
            Which::Distance => &self.dyn_dtree[..],
            Which::BitLength => &self.bl_tree[..],
        };
        let depth = &self.depth;
        let heap = &mut self.heap;
        while j <= heap_len {
            if j < heap_len && Self::smaller(tree, depth, heap[j + 1], heap[j]) {
                j += 1;
            }
            if Self::smaller(tree, depth, v, heap[j]) {
                break;
            }
            heap[k] = heap[j];
            k = j;
            j <<= 1;
        }
        heap[k] = v;
    }

    fn build_tree(&mut self, which: Which) {
        let (elems, has_stree) = match which {
            Which::Literal => (L_CODES, true),
            Which::Distance => (D_CODES, true),
            Which::BitLength => (BL_CODES, false),
        };
        let mut max_code: isize = -1;
        self.heap_len = 0;
        self.heap_max = HEAP_SIZE;
        for n in 0..elems {
            if self.tree_mut(which)[n].fc != 0 {
                self.heap_len += 1;
                self.heap[self.heap_len] = n;
                max_code = n as isize;
                self.depth[n] = 0;
            } else {
                self.tree_mut(which)[n].dl = 0;
            }
        }
        while self.heap_len < 2 {
            let node = if max_code < 2 {
                max_code += 1;
                max_code as usize
            } else {
                0
            };
            self.heap_len += 1;
            self.heap[self.heap_len] = node;
            self.tree_mut(which)[node].fc = 1;
            self.depth[node] = 0;
            self.opt_len -= 1;
            if has_stree {
                let len = match which {
                    Which::Literal => TABLES.static_ltree[node].1,
                    _ => TABLES.static_dtree[node].1,
                };
                self.static_len -= i64::from(len);
            }
        }
        let max_code = max_code as usize;
        match which {
            Which::Literal => self.l_max_code = max_code,
            Which::Distance => self.d_max_code = max_code,
            Which::BitLength => self.bl_max_code = max_code,
        }
        let mut n = self.heap_len / 2;
        while n >= 1 {
            self.pqdownheap(which, n);
            n -= 1;
        }
        let mut node = elems;
        loop {
            let n = self.heap[1];
            self.heap[1] = self.heap[self.heap_len];
            self.heap_len -= 1;
            self.pqdownheap(which, 1);
            let m = self.heap[1];
            self.heap_max -= 1;
            self.heap[self.heap_max] = n;
            self.heap_max -= 1;
            self.heap[self.heap_max] = m;
            let freq = {
                let tree = self.tree_mut(which);
                let sum = tree[n].fc.wrapping_add(tree[m].fc);
                tree[node].fc = sum;
                tree[n].dl = node as u16;
                tree[m].dl = node as u16;
                sum
            };
            let _ = freq;
            self.depth[node] = self.depth[n].max(self.depth[m]) + 1;
            self.heap[1] = node;
            node += 1;
            self.pqdownheap(which, 1);
            if self.heap_len < 2 {
                break;
            }
        }
        self.heap_max -= 1;
        self.heap[self.heap_max] = self.heap[1];
        self.gen_bitlen(which, max_code);
        self.gen_codes(which, max_code);
    }

    fn gen_bitlen(&mut self, which: Which, max_code: usize) {
        let (extra, base, max_length): (&[u8], usize, usize) = match which {
            Which::Literal => (&EXTRA_LBITS[..], LITERALS + 1, MAX_BITS),
            Which::Distance => (&EXTRA_DBITS[..], 0, MAX_BITS),
            Which::BitLength => (&EXTRA_BLBITS[..], 0, 7),
        };
        for count in &mut self.bl_count {
            *count = 0;
        }
        let root = self.heap[self.heap_max];
        let mut overflow = 0i32;
        let mut opt_len = self.opt_len;
        let mut static_len = self.static_len;
        {
            let tree: &mut [Node] = match which {
                Which::Literal => &mut self.dyn_ltree[..],
                Which::Distance => &mut self.dyn_dtree[..],
                Which::BitLength => &mut self.bl_tree[..],
            };
            tree[root].dl = 0;
            for h in self.heap_max + 1..HEAP_SIZE {
                let n = self.heap[h];
                let mut bits = tree[tree[n].dl as usize].dl as usize + 1;
                if bits > max_length {
                    bits = max_length;
                    overflow += 1;
                }
                tree[n].dl = bits as u16;
                if n > max_code {
                    continue;
                }
                self.bl_count[bits] += 1;
                let xbits = if n >= base {
                    usize::from(extra[n - base])
                } else {
                    0
                };
                let f = i64::from(tree[n].fc);
                opt_len += f * (bits + xbits) as i64;
                match which {
                    Which::Literal => {
                        static_len += f * (i64::from(TABLES.static_ltree[n].1) + xbits as i64)
                    }
                    Which::Distance => {
                        static_len += f * (i64::from(TABLES.static_dtree[n].1) + xbits as i64)
                    }
                    Which::BitLength => {}
                }
            }
        }
        self.opt_len = opt_len;
        self.static_len = static_len;
        if overflow == 0 {
            return;
        }
        loop {
            let mut bits = max_length - 1;
            while self.bl_count[bits] == 0 {
                bits -= 1;
            }
            self.bl_count[bits] -= 1;
            self.bl_count[bits + 1] += 2;
            self.bl_count[max_length] -= 1;
            overflow -= 2;
            if overflow <= 0 {
                break;
            }
        }
        let mut h = HEAP_SIZE;
        let mut opt_len = self.opt_len;
        for bits in (1..=max_length).rev() {
            let mut n = self.bl_count[bits];
            while n != 0 {
                h -= 1;
                let m = self.heap[h];
                if m > max_code {
                    continue;
                }
                let tree: &mut [Node] = match which {
                    Which::Literal => &mut self.dyn_ltree[..],
                    Which::Distance => &mut self.dyn_dtree[..],
                    Which::BitLength => &mut self.bl_tree[..],
                };
                if tree[m].dl as usize != bits {
                    opt_len += (bits as i64 - i64::from(tree[m].dl)) * i64::from(tree[m].fc);
                    tree[m].dl = bits as u16;
                }
                n -= 1;
            }
        }
        self.opt_len = opt_len;
    }

    fn gen_codes(&mut self, which: Which, max_code: usize) {
        let mut next_code = [0u16; MAX_BITS + 1];
        let mut code = 0u32;
        for bits in 1..=MAX_BITS {
            code = (code + u32::from(self.bl_count[bits - 1])) << 1;
            next_code[bits] = code as u16;
        }
        let tree = self.tree_mut(which);
        for n in 0..=max_code {
            let len = tree[n].dl as usize;
            if len == 0 {
                continue;
            }
            tree[n].fc = bi_reverse(u32::from(next_code[len]), len as u32) as u16;
            next_code[len] += 1;
        }
    }

    fn scan_tree(&mut self, which: Which, max_code: usize) {
        let mut prevlen: i32 = -1;
        let mut nextlen = i32::from(self.tree_mut(which)[0].dl);
        let mut count = 0;
        let (mut max_count, mut min_count) = if nextlen == 0 { (138, 3) } else { (7, 4) };
        self.tree_mut(which)[max_code + 1].dl = 0xffff;
        for n in 0..=max_code {
            let curlen = nextlen;
            nextlen = i32::from(self.tree_mut(which)[n + 1].dl);
            count += 1;
            if count < max_count && curlen == nextlen {
                continue;
            } else if count < min_count {
                self.bl_tree[curlen as usize].fc += count as u16;
            } else if curlen != 0 {
                if curlen != prevlen {
                    self.bl_tree[curlen as usize].fc += 1;
                }
                self.bl_tree[16].fc += 1;
            } else if count <= 10 {
                self.bl_tree[17].fc += 1;
            } else {
                self.bl_tree[18].fc += 1;
            }
            count = 0;
            prevlen = curlen;
            if nextlen == 0 {
                max_count = 138;
                min_count = 3;
            } else if curlen == nextlen {
                max_count = 6;
                min_count = 3;
            } else {
                max_count = 7;
                min_count = 4;
            }
        }
    }

    #[inline(always)]
    fn send_code_bl(&mut self, symbol: usize) {
        let node = self.bl_tree[symbol];
        self.send_bits(u32::from(node.fc), u32::from(node.dl));
    }

    fn send_tree(&mut self, which: Which, max_code: usize) {
        let mut prevlen: i32 = -1;
        let mut nextlen = i32::from(self.tree_mut(which)[0].dl);
        let mut count = 0;
        let (mut max_count, mut min_count) = if nextlen == 0 { (138, 3) } else { (7, 4) };
        for n in 0..=max_code {
            let curlen = nextlen;
            nextlen = i32::from(self.tree_mut(which)[n + 1].dl);
            count += 1;
            if count < max_count && curlen == nextlen {
                continue;
            } else if count < min_count {
                for _ in 0..count {
                    self.send_code_bl(curlen as usize);
                }
            } else if curlen != 0 {
                if curlen != prevlen {
                    self.send_code_bl(curlen as usize);
                    count -= 1;
                }
                self.send_code_bl(16);
                self.send_bits(count as u32 - 3, 2);
            } else if count <= 10 {
                self.send_code_bl(17);
                self.send_bits(count as u32 - 3, 3);
            } else {
                self.send_code_bl(18);
                self.send_bits(count as u32 - 11, 7);
            }
            count = 0;
            prevlen = curlen;
            if nextlen == 0 {
                max_count = 138;
                min_count = 3;
            } else if curlen == nextlen {
                max_count = 6;
                min_count = 3;
            } else {
                max_count = 7;
                min_count = 4;
            }
        }
    }

    fn build_bl_tree(&mut self) -> usize {
        self.scan_tree(Which::Literal, self.l_max_code);
        self.scan_tree(Which::Distance, self.d_max_code);
        self.build_tree(Which::BitLength);
        let mut max_blindex = BL_CODES - 1;
        while max_blindex >= 3 {
            if self.bl_tree[usize::from(BL_ORDER[max_blindex])].dl != 0 {
                break;
            }
            max_blindex -= 1;
        }
        self.opt_len += 3 * (max_blindex as i64 + 1) + 5 + 5 + 4;
        max_blindex
    }

    fn send_all_trees(&mut self, lcodes: usize, dcodes: usize, blcodes: usize) {
        self.send_bits(lcodes as u32 - 257, 5);
        self.send_bits(dcodes as u32 - 1, 5);
        self.send_bits(blcodes as u32 - 4, 4);
        for rank in 0..blcodes {
            let len = self.bl_tree[usize::from(BL_ORDER[rank])].dl;
            self.send_bits(u32::from(len), 3);
        }
        self.send_tree(Which::Literal, lcodes - 1);
        self.send_tree(Which::Distance, dcodes - 1);
    }

    fn compress_block(&mut self, fixed: bool) {
        let count = self.sym_lc.len();
        let ltree = self.dyn_ltree;
        let dtree = self.dyn_dtree;
        for i in 0..count {
            let mut dist = usize::from(self.sym_dist[i]);
            let mut lc = usize::from(self.sym_lc[i]);
            if dist == 0 {
                let (code, len) = if fixed {
                    let (c, l) = TABLES.static_ltree[lc];
                    (u32::from(c), u32::from(l))
                } else {
                    (u32::from(ltree[lc].fc), u32::from(ltree[lc].dl))
                };
                self.send_bits(code, len);
            } else {
                let code = usize::from(TABLES.length_code[lc]);
                let symbol = code + LITERALS + 1;
                let (c, l) = if fixed {
                    let (c, l) = TABLES.static_ltree[symbol];
                    (u32::from(c), u32::from(l))
                } else {
                    (u32::from(ltree[symbol].fc), u32::from(ltree[symbol].dl))
                };
                self.send_bits(c, l);
                let extra = u32::from(EXTRA_LBITS[code]);
                if extra != 0 {
                    lc -= usize::from(TABLES.base_length[code]);
                    self.send_bits(lc as u32, extra);
                }
                dist -= 1;
                let code = d_code(dist);
                let (c, l) = if fixed {
                    let (c, l) = TABLES.static_dtree[code];
                    (u32::from(c), u32::from(l))
                } else {
                    (u32::from(dtree[code].fc), u32::from(dtree[code].dl))
                };
                self.send_bits(c, l);
                let extra = u32::from(EXTRA_DBITS[code]);
                if extra != 0 {
                    dist -= usize::from(TABLES.base_dist[code]);
                    self.send_bits(dist as u32, extra);
                }
            }
        }
        let (c, l) = if fixed {
            let (c, l) = TABLES.static_ltree[END_BLOCK];
            (u32::from(c), u32::from(l))
        } else {
            (
                u32::from(ltree[END_BLOCK].fc),
                u32::from(ltree[END_BLOCK].dl),
            )
        };
        self.send_bits(c, l);
    }

    /// Writes the symbols collected so far as one block: stored, fixed or dynamic, whichever
    /// is shortest.
    fn flush_block(&mut self, last: bool) {
        let stored_len = (self.strstart as isize - self.block_start) as usize;
        let stored_ok = self.block_start >= 0;
        self.build_tree(Which::Literal);
        self.build_tree(Which::Distance);
        let max_blindex = self.build_bl_tree();
        let mut opt_lenb = ((self.opt_len + 3 + 7) >> 3) as usize;
        let static_lenb = ((self.static_len + 3 + 7) >> 3) as usize;
        if static_lenb <= opt_lenb {
            opt_lenb = static_lenb;
        }
        if stored_len + 4 <= opt_lenb && stored_ok {
            let start = self.block_start as usize;
            let data = self.window[start..start + stored_len].to_vec();
            self.stored_block(&data, last);
        } else if static_lenb == opt_lenb {
            self.send_bits((1 << 1) + u32::from(last), 3);
            self.compress_block(true);
        } else {
            self.send_bits((2 << 1) + u32::from(last), 3);
            self.send_all_trees(self.l_max_code + 1, self.d_max_code + 1, max_blindex + 1);
            self.compress_block(false);
        }
        self.init_block();
        if last {
            self.bi_windup();
        }
        self.block_start = self.strstart as isize;
    }

    #[inline(always)]
    fn tally_lit(&mut self, c: u8) -> bool {
        self.sym_dist.push(0);
        self.sym_lc.push(c);
        self.dyn_ltree[usize::from(c)].fc += 1;
        self.sym_lc.len() == SYM_END
    }

    #[inline(always)]
    fn tally_dist(&mut self, dist: usize, len: usize) -> bool {
        self.sym_dist.push(dist as u16);
        self.sym_lc.push(len as u8);
        let dist = dist - 1;
        self.dyn_ltree[usize::from(TABLES.length_code[len]) + LITERALS + 1].fc += 1;
        self.dyn_dtree[d_code(dist)].fc += 1;
        self.sym_lc.len() == SYM_END
    }

    // ----- the window and the matcher -----------------------------------------------------

    fn slide_hash(&mut self) {
        for entry in self.head.iter_mut() {
            *entry = entry.saturating_sub(W_SIZE as u16);
        }
        for entry in self.prev.iter_mut() {
            *entry = entry.saturating_sub(W_SIZE as u16);
        }
    }

    #[inline(always)]
    fn update_hash(h: usize, c: u8) -> usize {
        ((h << HASH_SHIFT) ^ usize::from(c)) & HASH_MASK
    }

    #[inline(always)]
    fn insert_string(&mut self, position: usize) -> usize {
        self.ins_h = Self::update_hash(self.ins_h, self.window[position + MIN_MATCH - 1]);
        let head = self.head[self.ins_h];
        self.prev[position & W_MASK] = head;
        self.head[self.ins_h] = position as u16;
        usize::from(head)
    }

    fn fill_window(&mut self, input: &mut &[u8]) {
        loop {
            let mut more = WINDOW_SIZE - self.lookahead - self.strstart;
            if self.strstart >= W_SIZE + MAX_DIST {
                self.window.copy_within(W_SIZE..W_SIZE + W_SIZE - more, 0);
                self.match_start = self.match_start.wrapping_sub(W_SIZE);
                self.strstart -= W_SIZE;
                self.block_start -= W_SIZE as isize;
                if self.insert > self.strstart {
                    self.insert = self.strstart;
                }
                self.slide_hash();
                more += W_SIZE;
            }
            if input.is_empty() {
                break;
            }
            let n = more.min(input.len());
            let at = self.strstart + self.lookahead;
            self.window[at..at + n].copy_from_slice(&input[..n]);
            *input = &input[n..];
            self.lookahead += n;
            if self.lookahead + self.insert >= MIN_MATCH {
                let mut str_ = self.strstart - self.insert;
                self.ins_h = usize::from(self.window[str_]);
                self.ins_h = Self::update_hash(self.ins_h, self.window[str_ + 1]);
                while self.insert > 0 {
                    self.ins_h = Self::update_hash(self.ins_h, self.window[str_ + MIN_MATCH - 1]);
                    self.prev[str_ & W_MASK] = self.head[self.ins_h];
                    self.head[self.ins_h] = str_ as u16;
                    str_ += 1;
                    self.insert -= 1;
                    if self.lookahead + self.insert < MIN_MATCH {
                        break;
                    }
                }
            }
            if !(self.lookahead < MIN_LOOKAHEAD && !input.is_empty()) {
                break;
            }
        }
    }

    fn longest_match(&mut self, mut cur_match: usize) -> usize {
        let mut chain_length = self.max_chain;
        let strstart = self.strstart;
        let mut best_len = self.prev_length;
        let mut nice_match = self.nice_match;
        let limit = strstart.saturating_sub(MAX_DIST);
        if self.prev_length >= self.good_match {
            chain_length >>= 2;
        }
        if nice_match > self.lookahead {
            nice_match = self.lookahead;
        }
        let window = &self.window[..];
        let prev = &self.prev[..];
        let scan = &window[strstart..strstart + MAX_MATCH + 8];
        let mut scan_end1 = scan[best_len - 1];
        let mut scan_end = scan[best_len];
        let mut match_start = self.match_start;
        loop {
            let candidate = &window[cur_match..cur_match + MAX_MATCH + 8];
            if candidate[best_len] == scan_end
                && candidate[best_len - 1] == scan_end1
                && candidate[0] == scan[0]
                && candidate[1] == scan[1]
            {
                let len = common_prefix(scan, candidate);
                if len > best_len {
                    match_start = cur_match;
                    best_len = len;
                    if len >= nice_match {
                        break;
                    }
                    scan_end1 = scan[best_len - 1];
                    scan_end = scan[best_len];
                }
            }
            cur_match = usize::from(prev[cur_match & W_MASK]);
            if cur_match <= limit {
                break;
            }
            chain_length -= 1;
            if chain_length == 0 {
                break;
            }
        }
        self.match_start = match_start;
        best_len.min(self.lookahead)
    }

    // ----- strategies ---------------------------------------------------------------------

    fn flush_block_only(&mut self, last: bool) {
        self.flush_block(last);
    }

    /// Returns true when the block finished (the stream is complete).
    fn deflate_fast(&mut self, input: &mut &[u8], finish: bool) {
        loop {
            if self.lookahead < MIN_LOOKAHEAD {
                self.fill_window(input);
                if self.lookahead < MIN_LOOKAHEAD && !finish {
                    return;
                }
                if self.lookahead == 0 {
                    break;
                }
            }
            let mut hash_head = 0;
            if self.lookahead >= MIN_MATCH {
                hash_head = self.insert_string(self.strstart);
            }
            if hash_head != 0 && self.strstart - hash_head <= MAX_DIST {
                self.match_length = self.longest_match(hash_head);
            }
            let flush;
            if self.match_length >= MIN_MATCH {
                flush = self.tally_dist(
                    self.strstart - self.match_start,
                    self.match_length - MIN_MATCH,
                );
                self.lookahead -= self.match_length;
                if self.match_length <= self.max_lazy && self.lookahead >= MIN_MATCH {
                    self.match_length -= 1;
                    loop {
                        self.strstart += 1;
                        self.insert_string(self.strstart);
                        self.match_length -= 1;
                        if self.match_length == 0 {
                            break;
                        }
                    }
                    self.strstart += 1;
                } else {
                    self.strstart += self.match_length;
                    self.match_length = 0;
                    self.ins_h = usize::from(self.window[self.strstart]);
                    self.ins_h = Self::update_hash(self.ins_h, self.window[self.strstart + 1]);
                }
            } else {
                flush = self.tally_lit(self.window[self.strstart]);
                self.lookahead -= 1;
                self.strstart += 1;
            }
            if flush {
                self.flush_block_only(false);
            }
        }
        self.insert = if self.strstart < MIN_MATCH - 1 {
            self.strstart
        } else {
            MIN_MATCH - 1
        };
        if finish {
            self.flush_block_only(true);
            return;
        }
        if !self.sym_lc.is_empty() {
            self.flush_block_only(false);
        }
    }

    fn deflate_slow(&mut self, input: &mut &[u8], finish: bool) {
        loop {
            if self.lookahead < MIN_LOOKAHEAD {
                self.fill_window(input);
                if self.lookahead < MIN_LOOKAHEAD && !finish {
                    return;
                }
                if self.lookahead == 0 {
                    break;
                }
            }
            let mut hash_head = 0;
            if self.lookahead >= MIN_MATCH {
                hash_head = self.insert_string(self.strstart);
            }
            self.prev_length = self.match_length;
            self.prev_match = self.match_start;
            self.match_length = MIN_MATCH - 1;
            if hash_head != 0
                && self.prev_length < self.max_lazy
                && self.strstart - hash_head <= MAX_DIST
            {
                self.match_length = self.longest_match(hash_head);
                if self.match_length <= 5
                    && self.match_length == MIN_MATCH
                    && self.strstart - self.match_start > TOO_FAR
                {
                    self.match_length = MIN_MATCH - 1;
                }
            }
            if self.prev_length >= MIN_MATCH && self.match_length <= self.prev_length {
                let max_insert = self.strstart + self.lookahead - MIN_MATCH;
                let flush = self.tally_dist(
                    self.strstart - 1 - self.prev_match,
                    self.prev_length - MIN_MATCH,
                );
                self.lookahead -= self.prev_length - 1;
                self.prev_length -= 2;
                loop {
                    self.strstart += 1;
                    if self.strstart <= max_insert {
                        self.insert_string(self.strstart);
                    }
                    self.prev_length -= 1;
                    if self.prev_length == 0 {
                        break;
                    }
                }
                self.match_available = false;
                self.match_length = MIN_MATCH - 1;
                self.strstart += 1;
                if flush {
                    self.flush_block_only(false);
                }
            } else if self.match_available {
                let flush = self.tally_lit(self.window[self.strstart - 1]);
                if flush {
                    self.flush_block_only(false);
                }
                self.strstart += 1;
                self.lookahead -= 1;
            } else {
                self.match_available = true;
                self.strstart += 1;
                self.lookahead -= 1;
            }
        }
        if self.match_available {
            self.tally_lit(self.window[self.strstart - 1]);
            self.match_available = false;
        }
        self.insert = if self.strstart < MIN_MATCH - 1 {
            self.strstart
        } else {
            MIN_MATCH - 1
        };
        if finish {
            self.flush_block_only(true);
            return;
        }
        if !self.sym_lc.is_empty() {
            self.flush_block_only(false);
        }
    }

    // ----- the interface ------------------------------------------------------------------

    /// Compresses `input`, appending what is ready to `self.out`.
    /// Presets the window with `dictionary` (zlib's `deflateSetDictionary`): only its last 32 KiB
    /// matters. Call it before any data is written. A stored stream has no window and ignores it.
    pub fn set_dictionary(&mut self, dictionary: &[u8]) {
        if matches!(self.kind, Kind::Stored) {
            return;
        }
        let dictionary = if dictionary.len() >= W_SIZE {
            &dictionary[dictionary.len() - W_SIZE..]
        } else {
            dictionary
        };
        let mut input = dictionary;
        self.fill_window(&mut input);
        while self.lookahead >= MIN_MATCH {
            let mut position = self.strstart;
            let mut n = self.lookahead - (MIN_MATCH - 1);
            while n > 0 {
                self.ins_h = Self::update_hash(self.ins_h, self.window[position + MIN_MATCH - 1]);
                self.prev[position & W_MASK] = self.head[self.ins_h];
                self.head[self.ins_h] = position as u16;
                position += 1;
                n -= 1;
            }
            self.strstart = position;
            self.lookahead = MIN_MATCH - 1;
            let mut empty: &[u8] = &[];
            self.fill_window(&mut empty);
        }
        self.strstart += self.lookahead;
        self.block_start = self.strstart as isize;
        self.insert = self.lookahead;
        self.lookahead = 0;
        self.match_length = MIN_MATCH - 1;
        self.prev_length = MIN_MATCH - 1;
        self.match_available = false;
    }

    pub fn write(&mut self, mut input: &[u8]) {
        match self.kind {
            Kind::Stored => {
                while self.stored.len() + input.len() > MAX_STORED {
                    let take = MAX_STORED - self.stored.len();
                    if self.stored.is_empty() {
                        let block = &input[..MAX_STORED];
                        self.stored_block(block, false);
                        input = &input[MAX_STORED..];
                    } else {
                        let mut block = std::mem::take(&mut self.stored);
                        block.extend_from_slice(&input[..take]);
                        self.stored_block(&block, false);
                        block.clear();
                        self.stored = block;
                        input = &input[take..];
                    }
                }
                self.stored.extend_from_slice(input);
            }
            Kind::Fast => self.deflate_fast(&mut input, false),
            Kind::Slow => self.deflate_slow(&mut input, false),
        }
    }

    /// Ends the stream: the last block is written and the output is byte aligned.
    pub fn finish(&mut self) {
        match self.kind {
            Kind::Stored => {
                let block = std::mem::take(&mut self.stored);
                self.stored_block(&block, true);
            }
            Kind::Fast => {
                let mut empty: &[u8] = &[];
                self.deflate_fast(&mut empty, true);
            }
            Kind::Slow => {
                let mut empty: &[u8] = &[];
                self.deflate_slow(&mut empty, true);
            }
        }
    }
}

/// The length of the common prefix of `a` and `b`, at most 258, comparing eight bytes at a time.
/// Both slices hold at least 264 bytes.
#[inline(always)]
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let mut i = 0;
    while i < MAX_MATCH {
        let x = u64::from_le_bytes(a[i..i + 8].try_into().unwrap());
        let y = u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let diff = x ^ y;
        if diff != 0 {
            return (i + (diff.trailing_zeros() >> 3) as usize).min(MAX_MATCH);
        }
        i += 8;
    }
    MAX_MATCH
}
