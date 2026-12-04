//! The LZMA2 encoder: chunks of LZMA data (or stored bytes where LZMA does not help) over one
//! match finder, and the `LzmaOpts` that choose how hard to look.

use super::lzmaenc::{EncParams, Lzma1Encoder, Run, CHUNK_MAX, LOOP_INPUT_MAX, OPTS};
use super::matchfinder::{MatchFinder, MfKind};
use super::model::{pos_slot_of, MATCH_LEN_MAX};

const UNCOMPRESSED_MAX: usize = 1 << 21;
pub const DICT_SIZE_MIN: u32 = 4096;
pub const DICT_SIZE_MAX: u32 = (1 << 30) + (1 << 29);

/// The options of an LZMA1 or LZMA2 encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LzmaOpts {
    pub dict_size: u32,
    pub lc: u32,
    pub lp: u32,
    pub pb: u32,
    pub fast: bool,
    pub nice_len: u32,
    pub mf: MfKind,
    pub depth: u32,
}

impl LzmaOpts {
    /// What xz's preset `level` (0 to 9) means, with the extreme flag.
    pub fn from_preset(level: u32, extreme: bool) -> Option<LzmaOpts> {
        if level > 9 {
            return None;
        }
        const POW2: [u32; 10] = [18, 20, 21, 22, 22, 23, 23, 24, 25, 26];
        let mut o = LzmaOpts {
            dict_size: 1 << POW2[level as usize],
            lc: 3,
            lp: 0,
            pb: 2,
            fast: true,
            nice_len: 273,
            mf: MfKind::Bt4,
            depth: 0,
        };
        if level <= 3 {
            o.fast = true;
            o.mf = if level == 0 { MfKind::Hc3 } else { MfKind::Hc4 };
            o.nice_len = if level <= 1 { 128 } else { 273 };
            o.depth = [4, 8, 24, 48][level as usize];
        } else {
            o.fast = false;
            o.mf = MfKind::Bt4;
            o.nice_len = match level {
                4 => 16,
                5 => 32,
                _ => 64,
            };
            o.depth = 0;
        }
        if extreme {
            o.fast = false;
            o.mf = MfKind::Bt4;
            if level == 3 || level == 5 {
                o.nice_len = 192;
                o.depth = 0;
            } else {
                o.nice_len = 273;
                o.depth = 512;
            }
        }
        Some(o)
    }

    /// Checks the options the way liblzma does; the text names what is wrong.
    pub fn validate(&self) -> Result<(), String> {
        if self.lc > 4 || self.lp > 4 || self.lc + self.lp > 4 {
            return Err("lc and lp must each be at most 4 and add up to at most 4".into());
        }
        if self.pb > 4 {
            return Err("pb must be at most 4".into());
        }
        if self.nice_len < 2 || self.nice_len > 273 {
            return Err("nice_len must be between 2 and 273".into());
        }
        if self.dict_size < DICT_SIZE_MIN || self.dict_size > DICT_SIZE_MAX {
            return Err(format!(
                "the dictionary size must be between {DICT_SIZE_MIN} and {DICT_SIZE_MAX}"
            ));
        }
        Ok(())
    }

    pub fn params(&self) -> EncParams {
        EncParams {
            lc: self.lc,
            lp: self.lp,
            pb: self.pb,
            dict_size: self.dict_size,
            fast: self.fast,
            nice_len: self.nice_len.max(self.mf.hash_bytes()),
            mf: self.mf,
            depth: self.depth,
        }
    }
}

/// The LZMA2 dictionary-size property byte for a dictionary of `dict_size` bytes.
pub fn dict_prop(dict_size: u32) -> u8 {
    let mut d = dict_size.max(DICT_SIZE_MIN);
    d -= 1;
    d |= d >> 2;
    d |= d >> 3;
    d |= d >> 4;
    d |= d >> 8;
    d |= d >> 16;
    if d == u32::MAX {
        40
    } else {
        (pos_slot_of(d + 1) - 24) as u8
    }
}

/// The dictionary size a `.lzma` header names for `dict_size`.
pub fn alone_dict_size(dict_size: u32) -> u32 {
    let mut d = dict_size.wrapping_sub(1);
    d |= d >> 2;
    d |= d >> 3;
    d |= d >> 4;
    d |= d >> 8;
    d |= d >> 16;
    if d != u32::MAX {
        d = d.saturating_add(1);
    }
    d
}

/// The size of the window for a dictionary, or less when the whole input is known and smaller.
pub fn window_capacity(dict_size: u32, known_len: Option<u64>) -> usize {
    let before = OPTS;
    let after = LOOP_INPUT_MAX;
    let reserve = (before + MATCH_LEN_MAX + after) / 2 + (1 << 19);
    let full = before + dict_size as usize + after + reserve;
    match known_len {
        Some(n) if (n as usize) < full => (n as usize).max(1),
        _ => full,
    }
}

/// The options with the dictionary cut down to what an input of `len` bytes can use.
pub fn cap_dict(mut opts: LzmaOpts, len: u64) -> LzmaOpts {
    let want = len
        .max(u64::from(DICT_SIZE_MIN))
        .min(u64::from(opts.dict_size));
    opts.dict_size = want as u32;
    opts
}

pub struct Lzma2Encoder {
    lzma: Box<Lzma1Encoder>,
    pub mf: MatchFinder,
    need_properties: bool,
    need_state_reset: bool,
    need_dictionary_reset: bool,
    in_chunk: bool,
    chunk_uncompressed: usize,
    pub out: Vec<u8>,
}

impl Lzma2Encoder {
    pub fn new(opts: &LzmaOpts, known_len: Option<u64>) -> Lzma2Encoder {
        let params = opts.params();
        let mf = MatchFinder::new(
            params.mf,
            params.dict_size,
            params.nice_len,
            params.depth,
            OPTS,
            LOOP_INPUT_MAX,
            window_capacity(params.dict_size, known_len),
        );
        Lzma2Encoder {
            lzma: Lzma1Encoder::new(params, false),
            mf,
            need_properties: true,
            need_state_reset: false,
            need_dictionary_reset: true,
            in_chunk: false,
            chunk_uncompressed: 0,
            out: Vec::new(),
        }
    }

    pub fn write(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let space = self.mf.space();
            if space.is_empty() {
                self.process(false);
                if self.mf.space().is_empty() {
                    // Cannot happen: the window always has room once the parser has caught up.
                    break;
                }
                continue;
            }
            let n = space.len().min(data.len());
            space[..n].copy_from_slice(&data[..n]);
            self.mf.added(n);
            data = &data[n..];
            self.process(false);
        }
    }

    pub fn finish(&mut self) {
        self.mf.eof = true;
        self.process(true);
    }

    fn process(&mut self, finish: bool) {
        loop {
            if !self.in_chunk {
                let unencoded = self.mf.write_pos - (self.mf.read_pos - self.mf.read_ahead);
                if unencoded == 0 {
                    if finish {
                        self.out.push(0);
                    }
                    return;
                }
                if self.need_state_reset {
                    self.lzma.reset();
                }
                self.chunk_uncompressed = 0;
                self.in_chunk = true;
            }
            let left = UNCOMPRESSED_MAX - self.chunk_uncompressed;
            let limit = if left < MATCH_LEN_MAX {
                0
            } else {
                self.mf.read_pos - self.mf.read_ahead + left - MATCH_LEN_MAX
            };
            let read_start = self.mf.read_pos - self.mf.read_ahead;
            let run = self.lzma.run(&mut self.mf, limit, finish);
            self.chunk_uncompressed += self.mf.read_pos - self.mf.read_ahead - read_start;
            if let Run::NeedInput = run {
                return;
            }
            self.in_chunk = false;
            let compressed = self.lzma.rc.out.len();
            if compressed >= self.chunk_uncompressed {
                self.chunk_uncompressed += self.mf.read_ahead;
                self.mf.read_ahead = 0;
                let end = self.mf.read_pos;
                let start = end - self.chunk_uncompressed;
                let mut at = start;
                while at < end {
                    let n = (end - at).min(CHUNK_MAX);
                    self.out
                        .push(if self.need_dictionary_reset { 1 } else { 2 });
                    self.need_dictionary_reset = false;
                    self.out.push(((n - 1) >> 8) as u8);
                    self.out.push((n - 1) as u8);
                    self.out.extend_from_slice(&self.mf.buf[at..at + n]);
                    at += n;
                }
                self.need_state_reset = true;
            } else {
                let size = self.chunk_uncompressed - 1;
                let csize = compressed - 1;
                if self.need_properties {
                    self.out.push(
                        if self.need_dictionary_reset {
                            0xe0
                        } else {
                            0xc0
                        } + (size >> 16) as u8,
                    );
                } else {
                    self.out
                        .push(if self.need_state_reset { 0xa0 } else { 0x80 } + (size >> 16) as u8);
                }
                self.out.push((size >> 8) as u8);
                self.out.push(size as u8);
                self.out.push((csize >> 8) as u8);
                self.out.push(csize as u8);
                if self.need_properties {
                    let p = self.lzma.params;
                    self.out.push(((p.pb * 5 + p.lp) * 9 + p.lc) as u8);
                }
                self.need_properties = false;
                self.need_state_reset = false;
                self.need_dictionary_reset = false;
                self.out.extend_from_slice(&self.lzma.rc.out);
            }
            self.lzma.rc.out.clear();
            self.lzma.rc.reset();
        }
    }
}

/// An LZMA1 stream (as in `.lzma` files) over a match finder, with an end marker.
pub struct Lzma1Stream {
    lzma: Box<Lzma1Encoder>,
    pub mf: MatchFinder,
    pub out: Vec<u8>,
}

impl Lzma1Stream {
    pub fn new(opts: &LzmaOpts, known_len: Option<u64>) -> Lzma1Stream {
        let params = opts.params();
        let mf = MatchFinder::new(
            params.mf,
            params.dict_size,
            params.nice_len,
            params.depth,
            OPTS,
            LOOP_INPUT_MAX,
            window_capacity(params.dict_size, known_len),
        );
        Lzma1Stream {
            lzma: Lzma1Encoder::new(params, true),
            mf,
            out: Vec::new(),
        }
    }

    pub fn write(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let space = self.mf.space();
            if space.is_empty() {
                self.run(false);
                if self.mf.space().is_empty() {
                    break;
                }
                continue;
            }
            let n = space.len().min(data.len());
            space[..n].copy_from_slice(&data[..n]);
            self.mf.added(n);
            data = &data[n..];
            self.run(false);
        }
    }

    fn run(&mut self, finish: bool) {
        let _ = self.lzma.run(&mut self.mf, usize::MAX, finish);
        self.out.extend_from_slice(&self.lzma.rc.out);
        self.lzma.rc.out.clear();
    }

    pub fn finish(&mut self) {
        self.mf.eof = true;
        self.run(true);
    }
}
