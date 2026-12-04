//! The `.xz` container writer, the `.lzma` writer and raw filter chains: the filters a chain
//! names, run in front of an LZMA2 (or LZMA1) encoder.

use super::filters::{Bcj, BcjKind, Delta};
use super::lzma2enc::{alone_dict_size, cap_dict, dict_prop, Lzma1Stream, Lzma2Encoder, LzmaOpts};
use super::xzdec::{Check, CheckKind};

/// One filter of an encoder's chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterSpec {
    Delta { distance: u32 },
    Bcj { kind: BcjKind, start: u32 },
    Lzma1(LzmaOpts),
    Lzma2(LzmaOpts),
}

fn crc32(data: &[u8]) -> u32 {
    let mut state = !0u32;
    for &b in data {
        state = CRC_TABLE[((state ^ u32::from(b)) & 0xff) as usize] ^ (state >> 8);
    }
    !state
}

const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

fn vli(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[allow(clippy::large_enum_variant)]
enum Pre {
    Delta(Delta),
    Bcj(Bcj),
}

struct Stage {
    pre: Pre,
    held: Vec<u8>,
}

/// The filters in front of the LZMA coder.
struct Front {
    stages: Vec<Stage>,
}

impl Front {
    fn new(filters: &[FilterSpec]) -> Front {
        let mut stages = Vec::new();
        for f in filters {
            match f {
                FilterSpec::Delta { distance } => stages.push(Stage {
                    pre: Pre::Delta(Delta::new(*distance as usize, true)),
                    held: Vec::new(),
                }),
                FilterSpec::Bcj { kind, start } => stages.push(Stage {
                    pre: Pre::Bcj(Bcj::new(*kind, *start, true)),
                    held: Vec::new(),
                }),
                _ => {}
            }
        }
        Front { stages }
    }

    fn feed(&mut self, from: usize, data: &[u8], sink: &mut dyn FnMut(&[u8])) {
        if from == self.stages.len() {
            sink(data);
            return;
        }
        for piece in data.chunks(1 << 16) {
            let stage = &mut self.stages[from];
            stage.held.extend_from_slice(piece);
            let n = match &mut stage.pre {
                Pre::Delta(d) => {
                    d.code(&mut stage.held);
                    stage.held.len()
                }
                Pre::Bcj(b) => b.code(&mut stage.held),
            };
            let done: Vec<u8> = stage.held.drain(..n).collect();
            self.feed(from + 1, &done, sink);
        }
    }

    fn finish(&mut self, sink: &mut dyn FnMut(&[u8])) {
        for i in 0..self.stages.len() {
            let tail = std::mem::take(&mut self.stages[i].held);
            self.feed(i + 1, &tail, sink);
        }
    }
}

/// An `.xz` stream being written.
pub struct XzWriter {
    check: Check,
    check_kind: CheckKind,
    front: Front,
    lzma2: Lzma2Encoder,
    out: Vec<u8>,
    block_header_size: usize,
    uncompressed: u64,
    block_bytes: u64,
    finished: bool,
}

impl XzWriter {
    /// `filters` is the chain in encoding order and must end with `Lzma2`. `known_len` lets the
    /// window shrink for small inputs.
    pub fn new(
        filters: &[FilterSpec],
        check_kind: CheckKind,
        known_len: Option<u64>,
    ) -> Result<XzWriter, String> {
        let mut opts = None;
        for (i, f) in filters.iter().enumerate() {
            let last = i == filters.len() - 1;
            match f {
                FilterSpec::Lzma2(o) if last => opts = Some(*o),
                FilterSpec::Lzma2(_) | FilterSpec::Lzma1(_) => {
                    return Err("an xz filter chain must end with exactly one lzma2 filter".into())
                }
                _ if last => return Err("an xz filter chain must end with an lzma2 filter".into()),
                FilterSpec::Delta { distance } => {
                    if *distance < 1 || *distance > 256 {
                        return Err("the delta distance must be between 1 and 256".into());
                    }
                }
                FilterSpec::Bcj { kind, start } => {
                    if start % kind.alignment() != 0 {
                        return Err(format!(
                            "the start offset of the {} filter must be a multiple of {}",
                            kind.name(),
                            kind.alignment()
                        ));
                    }
                }
            }
        }
        if filters.len() > 4 {
            return Err("an xz filter chain has at most four filters".into());
        }
        let mut opts =
            opts.ok_or_else(|| "an xz filter chain must end with an lzma2 filter".to_string())?;
        opts.validate()?;
        if let Some(n) = known_len {
            opts = cap_dict(opts, n);
        }
        let mut out = Vec::new();
        // Stream header.
        out.extend_from_slice(&[0xfd, b'7', b'z', b'X', b'Z', 0]);
        let flags = [0u8, check_kind.id()];
        out.extend_from_slice(&flags);
        let crc = crc32(&flags);
        out.extend_from_slice(&crc.to_le_bytes());
        // Block header.
        let mut body = vec![0u8, (filters.len() - 1) as u8];
        for f in filters {
            match f {
                FilterSpec::Delta { distance } => {
                    vli(&mut body, 3);
                    vli(&mut body, 1);
                    body.push((*distance - 1) as u8);
                }
                FilterSpec::Bcj { kind, start } => {
                    vli(&mut body, kind.id());
                    if *start == 0 {
                        vli(&mut body, 0);
                    } else {
                        vli(&mut body, 4);
                        body.extend_from_slice(&start.to_le_bytes());
                    }
                }
                FilterSpec::Lzma2(o) => {
                    vli(&mut body, 0x21);
                    vli(&mut body, 1);
                    body.push(dict_prop(o.dict_size));
                }
                FilterSpec::Lzma1(_) => {}
            }
        }
        while (body.len() + 4) % 4 != 0 {
            body.push(0);
        }
        let size = body.len() + 4;
        body[0] = (size / 4 - 1) as u8;
        let crc = crc32(&body);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc.to_le_bytes());
        Ok(XzWriter {
            check: Check::new(check_kind),
            check_kind,
            front: Front::new(filters),
            lzma2: Lzma2Encoder::new(&opts, known_len),
            out,
            block_header_size: size,
            uncompressed: 0,
            block_bytes: 0,
            finished: false,
        })
    }

    pub fn write(&mut self, data: &[u8]) {
        self.check.update(data);
        self.uncompressed += data.len() as u64;
        let lzma2 = &mut self.lzma2;
        self.front.feed(0, data, &mut |d| lzma2.write(d));
        self.block_bytes += self.lzma2.out.len() as u64;
        self.out.append(&mut self.lzma2.out);
    }

    /// Takes what has been produced so far.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let lzma2 = &mut self.lzma2;
        self.front.finish(&mut |d| lzma2.write(d));
        self.lzma2.finish();
        self.block_bytes += self.lzma2.out.len() as u64;
        self.out.append(&mut self.lzma2.out);
    }

    /// Writes the block padding, check, index and footer; call after `finish`.
    pub fn trailer(&mut self) {
        let block_bytes = self.block_bytes;
        let pad = (4 - (block_bytes % 4)) % 4;
        self.out.extend(std::iter::repeat_n(0u8, pad as usize));
        let check = std::mem::replace(&mut self.check, Check::new(self.check_kind));
        self.out.extend_from_slice(&check.finish());
        let unpadded = self.block_header_size as u64 + block_bytes + self.check_kind.size() as u64;
        let mut index = vec![0u8];
        vli(&mut index, 1);
        vli(&mut index, unpadded);
        vli(&mut index, self.uncompressed);
        while index.len() % 4 != 0 {
            index.push(0);
        }
        let crc = crc32(&index);
        index.extend_from_slice(&crc.to_le_bytes());
        let backward = (index.len() / 4 - 1) as u32;
        self.out.extend_from_slice(&index);
        let mut footer = Vec::new();
        footer.extend_from_slice(&backward.to_le_bytes());
        footer.extend_from_slice(&[0, self.check_kind.id()]);
        let crc = crc32(&footer);
        self.out.extend_from_slice(&crc.to_le_bytes());
        self.out.extend_from_slice(&footer);
        self.out.extend_from_slice(b"YZ");
    }
}

/// Compresses `data` into a complete `.xz` file.
pub fn xz_compress(
    data: &[u8],
    filters: &[FilterSpec],
    check: CheckKind,
) -> Result<Vec<u8>, String> {
    let mut w = XzWriter::new(filters, check, Some(data.len() as u64))?;
    w.write(data);
    w.finish();
    w.trailer();
    Ok(w.take())
}

/// Compresses `data` into a `.lzma` file (unknown size, with an end marker).
pub fn alone_compress(data: &[u8], opts: &LzmaOpts) -> Result<Vec<u8>, String> {
    opts.validate()?;
    let opts = cap_dict(*opts, data.len() as u64);
    let mut out = Vec::new();
    out.push(((opts.pb * 5 + opts.lp) * 9 + opts.lc) as u8);
    out.extend_from_slice(&alone_dict_size(opts.dict_size).to_le_bytes());
    out.extend_from_slice(&u64::MAX.to_le_bytes());
    let mut s = Lzma1Stream::new(&opts, Some(data.len() as u64));
    s.write(data);
    s.finish();
    out.append(&mut s.out);
    Ok(out)
}

/// Checks a raw chain and splits it into the filters before the LZMA filter and that filter.
fn split_raw(filters: &[FilterSpec]) -> Result<(&FilterSpec, &[FilterSpec]), String> {
    let (last, rest) = filters
        .split_last()
        .ok_or("a raw filter chain cannot be empty")?;
    if rest.len() > 3 {
        return Err("a filter chain has at most four filters".into());
    }
    for f in rest {
        match f {
            FilterSpec::Lzma1(_) | FilterSpec::Lzma2(_) => {
                return Err("an lzma filter must be the last in a chain".into())
            }
            FilterSpec::Delta { distance } if !(1..=256).contains(distance) => {
                return Err("the delta distance must be between 1 and 256".into())
            }
            FilterSpec::Bcj { kind, start } if start % kind.alignment() != 0 => {
                return Err(format!(
                    "the start offset of the {} filter is not aligned",
                    kind.name()
                ))
            }
            _ => {}
        }
    }
    Ok((last, rest))
}

/// Compresses `data` with a raw chain: the filters, then LZMA1 (with an end marker) or LZMA2.
pub fn raw_compress(data: &[u8], filters: &[FilterSpec]) -> Result<Vec<u8>, String> {
    let (last, rest) = split_raw(filters)?;
    let mut front = Front::new(rest);
    let mut out;
    match last {
        FilterSpec::Lzma2(o) => {
            o.validate()?;
            let o = cap_dict(*o, data.len() as u64);
            let mut e = Lzma2Encoder::new(&o, Some(data.len() as u64));
            front.feed(0, data, &mut |d| e.write(d));
            front.finish(&mut |d| e.write(d));
            e.finish();
            out = std::mem::take(&mut e.out);
        }
        FilterSpec::Lzma1(o) => {
            o.validate()?;
            let o = cap_dict(*o, data.len() as u64);
            let mut s = Lzma1Stream::new(&o, Some(data.len() as u64));
            front.feed(0, data, &mut |d| s.write(d));
            front.finish(&mut |d| s.write(d));
            s.finish();
            out = std::mem::take(&mut s.out);
        }
        _ => return Err("a raw filter chain must end with an lzma filter".into()),
    }
    let _ = &mut out;
    Ok(out)
}

/// Compresses `size` bytes read from `read_piece` through a raw chain into `write_piece`, in
/// pieces: memory is the encoder's window plus one piece, whatever the size.
pub fn raw_compress_pieces<E>(
    size: u64,
    filters: &[FilterSpec],
    read_piece: &mut dyn FnMut(&mut [u8]) -> Result<(), E>,
    write_piece: &mut dyn FnMut(&[u8]) -> Result<(), E>,
) -> Result<Result<u64, String>, E> {
    let (last, rest) = match split_raw(filters) {
        Ok(split) => split,
        Err(message) => return Ok(Err(message)),
    };
    let mut front = Front::new(rest);
    enum Back {
        Two(Lzma2Encoder),
        One(Lzma1Stream),
    }
    let mut back = match last {
        FilterSpec::Lzma2(o) => {
            if let Err(message) = o.validate() {
                return Ok(Err(message));
            }
            Back::Two(Lzma2Encoder::new(&cap_dict(*o, size), Some(size)))
        }
        FilterSpec::Lzma1(o) => {
            if let Err(message) = o.validate() {
                return Ok(Err(message));
            }
            Back::One(Lzma1Stream::new(&cap_dict(*o, size), Some(size)))
        }
        _ => return Ok(Err("a raw filter chain must end with an lzma filter".into())),
    };
    let mut written = 0u64;
    let mut piece = vec![0u8; 1 << 20];
    let mut remaining = size;
    while remaining > 0 {
        let want = remaining.min(piece.len() as u64) as usize;
        read_piece(&mut piece[..want])?;
        remaining -= want as u64;
        match &mut back {
            Back::Two(e) => front.feed(0, &piece[..want], &mut |d| e.write(d)),
            Back::One(s) => front.feed(0, &piece[..want], &mut |d| s.write(d)),
        }
        let out = match &mut back {
            Back::Two(e) => std::mem::take(&mut e.out),
            Back::One(s) => std::mem::take(&mut s.out),
        };
        written += out.len() as u64;
        write_piece(&out)?;
    }
    let out = match &mut back {
        Back::Two(e) => {
            front.finish(&mut |d| e.write(d));
            e.finish();
            std::mem::take(&mut e.out)
        }
        Back::One(s) => {
            front.finish(&mut |d| s.write(d));
            s.finish();
            std::mem::take(&mut s.out)
        }
    };
    written += out.len() as u64;
    write_piece(&out)?;
    Ok(Ok(written))
}

/// The `.lzma` header for `opts` after the dictionary is capped for `size` bytes of input.
pub fn alone_header(opts: &LzmaOpts, size: u64) -> Result<(Vec<u8>, LzmaOpts), String> {
    opts.validate()?;
    let opts = cap_dict(*opts, size);
    let mut out = Vec::new();
    out.push(((opts.pb * 5 + opts.lp) * 9 + opts.lc) as u8);
    out.extend_from_slice(&alone_dict_size(opts.dict_size).to_le_bytes());
    out.extend_from_slice(&u64::MAX.to_le_bytes());
    Ok((out, opts))
}
