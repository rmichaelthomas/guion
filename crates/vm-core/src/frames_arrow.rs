//! `native_arrow_column` (artifact format 118): one column of an Arrow IPC or Feather file from
//! the buffers of all its record batches, built in one pass per batch on the pool's threads.
//!
//! It takes only the well-formed case. Anything a reader has to report (a buffer outside its
//! body or too short, offsets that go down, text that is not UTF-8, an infinity, a buffer that
//! does not unpack) or cannot hold within the run's limits gives `ok` false, and the caller
//! reads the file the long way, which words the error.

use guion_sort::ColdSort as _;
use std::sync::Mutex;

use guion_model::{ArrayData, ArrayValue, RuntimeError, Shared, Span, Value};

use crate::frames_text::Dictionary;
use crate::Budget;

/// The numbers `plan` holds for each batch: body, rows, nulls, codec, and the offset and length
/// of the validity, value (or offsets) and data buffers.
const PLAN: usize = 10;

const INT64: i64 = 0;
const FLOAT64: i64 = 1;
const BOOL: i64 = 2;
const UTF8: i64 = 3;
const LARGE_UTF8: i64 = 4;

/// One buffer of a batch: where it lies in the body, and the length it has once unpacked.
#[derive(Clone, Copy)]
struct Buffer<'a> {
    bytes: &'a [u8],
    /// `Some` for a compressed buffer: the codec, with `bytes` the frame.
    codec: Option<i64>,
    length: usize,
}

impl<'a> Buffer<'a> {
    fn find(body: &'a [u8], codec: i64, offset: i64, length: i64, limit: u64) -> Option<Self> {
        let offset = usize::try_from(offset).ok()?;
        let length = usize::try_from(length).ok()?;
        let bytes = body.get(offset..offset.checked_add(length)?)?;
        if codec < 0 || length == 0 {
            return Some(Buffer {
                bytes,
                codec: None,
                length,
            });
        }
        if length < 8 {
            return None;
        }
        let prefix = i64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"));
        let packed = &bytes[8..];
        if prefix == -1 {
            return Some(Buffer {
                bytes: packed,
                codec: None,
                length: packed.len(),
            });
        }
        if prefix < 0 || prefix as u64 > limit {
            return None;
        }
        Some(Buffer {
            bytes: packed,
            codec: Some(codec),
            length: prefix as usize,
        })
    }

    fn open(&self) -> Option<std::borrow::Cow<'a, [u8]>> {
        let Some(codec) = self.codec else {
            return Some(std::borrow::Cow::Borrowed(self.bytes));
        };
        let limit = self.length as u64;
        let unpacked = if codec == 0 {
            crate::lz4_frame::decompress(self.bytes, limit)
        } else {
            crate::zstd::decompress(self.bytes, limit)
        }
        .ok()?;
        (unpacked.len() == self.length).then_some(std::borrow::Cow::Owned(unpacked))
    }

    fn unpacked_bytes(&self) -> usize {
        if self.codec.is_some() {
            self.length
        } else {
            0
        }
    }
}

struct Batch<'a> {
    rows: usize,
    validity: Option<Buffer<'a>>,
    values: Buffer<'a>,
    data: Buffer<'a>,
}

/// The batches `plan` describes, or `None` when a buffer is missing or too short.
fn batches<'a>(bodies: &'a [Value], plan: &[i64], kind: i64, limit: u64) -> Option<Vec<Batch<'a>>> {
    if !plan.len().is_multiple_of(PLAN) {
        return None;
    }
    let width = match kind {
        INT64 | FLOAT64 => 8,
        UTF8 => 4,
        LARGE_UTF8 => 8,
        BOOL => 0,
        _ => return None,
    };
    let mut found = Vec::with_capacity(plan.len() / PLAN);
    for entry in plan.chunks_exact(PLAN) {
        let Value::Bytes(body) = bodies.get(usize::try_from(entry[0]).ok()?)? else {
            return None;
        };
        let rows = usize::try_from(entry[1]).ok()?;
        if rows > i32::MAX as usize {
            return None;
        }
        let (nulls, codec) = (entry[2], entry[3]);
        let buffer = |at: usize| Buffer::find(body, codec, entry[at], entry[at + 1], limit);
        let mut validity = None;
        if nulls != 0 && rows != 0 {
            let bits = buffer(4)?;
            if bits.length != 0 {
                if bits.length < rows.div_ceil(8) {
                    return None;
                }
                validity = Some(bits);
            }
        }
        let values = buffer(6)?;
        let needed = match kind {
            BOOL => rows.div_ceil(8),
            INT64 | FLOAT64 => rows * width,
            _ if rows == 0 && values.length < width => 0,
            _ => (rows + 1) * width,
        };
        if values.length < needed {
            return None;
        }
        let data = if kind == UTF8 || kind == LARGE_UTF8 {
            buffer(8)?
        } else {
            Buffer {
                bytes: &[],
                codec: None,
                length: 0,
            }
        };
        found.push(Batch {
            rows,
            validity,
            values,
            data,
        });
    }
    Some(found)
}

fn bit(bits: &[u8], at: usize) -> bool {
    bits[at / 8] & (1 << (at % 8)) != 0
}

/// Fills `valid` from the validity bitmap of a batch (every row present without one).
fn fill_valid(batch: &Batch<'_>, valid: &mut [bool]) -> Option<()> {
    match &batch.validity {
        None => valid.fill(true),
        Some(buffer) => {
            let bits = buffer.open()?;
            // Eight rows to a byte; most bytes have every row present.
            for (slots, &byte) in valid.chunks_mut(8).zip(bits.iter()) {
                if byte == u8::MAX {
                    slots.fill(true);
                } else {
                    for (at, slot) in slots.iter_mut().enumerate() {
                        *slot = byte & (1 << at) != 0;
                    }
                }
            }
        }
    }
    Some(())
}

/// Splits `whole` into one slice per batch.
fn split<'a, T>(mut whole: &'a mut [T], batches: &[Batch<'_>]) -> Vec<&'a mut [T]> {
    let mut parts = Vec::with_capacity(batches.len());
    for batch in batches {
        let (part, rest) = whole.split_at_mut(batch.rows);
        parts.push(part);
        whole = rest;
    }
    parts
}

/// Runs `work` for every batch on the pool; `false` when any batch fails.
fn for_each_batch<'a, T: Send>(
    jobs: Vec<(&Batch<'a>, T)>,
    rows: usize,
    work: impl Fn(usize, &Batch<'a>, T) -> Option<()> + Sync,
) -> bool {
    let threads = crate::parallel::threads_for_elements(rows);
    let failed = std::sync::atomic::AtomicBool::new(false);
    let queue = Mutex::new(jobs.into_iter().enumerate());
    crate::parallel::run_on_pool(threads, &|| loop {
        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
        let Some((index, (batch, part))) = next else {
            return;
        };
        if failed.load(std::sync::atomic::Ordering::Relaxed) || work(index, batch, part).is_none() {
            failed.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    !failed.into_inner()
}

#[derive(Default)]
struct Parts {
    ints: Vec<i64>,
    floats: Vec<f64>,
    flags: Vec<bool>,
    codes: Vec<i64>,
    dictionary: Vec<Value>,
    valid: Vec<bool>,
    /// A text column held as offsets and bytes has these instead of codes and a dictionary.
    offsets: Vec<i64>,
    data: Vec<u8>,
}

/// Which form a text column takes (the tens of `kind`): a dictionary and codes; offsets and
/// bytes when at least half of the first `SAMPLED_ROWS` rows are distinct texts and there are
/// that many rows; offsets and bytes whenever they fit.
const DICTIONARY_FORM: i64 = 0;
const FORM_BY_RULE: i64 = 1;
const PACKED_FORM: i64 = 2;
const SAMPLED_ROWS: usize = 65_536;

/// The offsets of a batch of text (checked) and its bytes.
type BatchText<'a> = (Vec<i64>, std::borrow::Cow<'a, [u8]>);

/// Rows `first..first + count` of the offsets buffer `raw` as `count + 1` numbers, checked:
/// not negative, not decreasing and not past the `length` bytes of text.
fn offsets_of(
    raw: &[u8],
    first: usize,
    count: usize,
    wide: bool,
    length: usize,
) -> Option<Vec<i64>> {
    let width = if wide { 8 } else { 4 };
    let raw = raw.get(first * width..(first + count + 1) * width)?;
    let offsets: Vec<i64> = if wide {
        raw.chunks_exact(8)
            .map(|chunk| i64::from_le_bytes(chunk.try_into().expect("eight bytes")))
            .collect()
    } else {
        raw.chunks_exact(4)
            .map(|chunk| i64::from(i32::from_le_bytes(chunk.try_into().expect("four bytes"))))
            .collect()
    };
    let ordered = offsets
        .windows(2)
        .fold(true, |good, pair| good & (pair[1] >= pair[0]));
    (offsets[0] >= 0 && ordered && offsets[count] as u64 <= length as u64).then_some(offsets)
}

fn batch_text<'a>(batch: &Batch<'a>, wide: bool) -> Option<BatchText<'a>> {
    let raw = batch.values.open()?;
    let data = batch.data.open()?;
    let offsets = offsets_of(&raw, 0, batch.rows, wide, data.len())?;
    Some((offsets, data))
}

/// Whether at least half of the first `SAMPLED_ROWS` rows of the column are distinct.
fn mostly_distinct(batches: &[Batch<'_>], wide: bool) -> Option<bool> {
    let mut seen = Dictionary::for_rows(SAMPLED_ROWS);
    let mut sampled = 0;
    for batch in batches {
        if sampled >= SAMPLED_ROWS {
            break;
        }
        if batch.rows == 0 {
            continue;
        }
        let (raw, data) = (batch.values.open()?, batch.data.open()?);
        let count = batch.rows.min(SAMPLED_ROWS - sampled);
        let offsets = offsets_of(&raw, 0, count, wide, data.len())?;
        for row in 0..count {
            let piece = &data[offsets[row] as usize..offsets[row + 1] as usize];
            // A missing row may hold anything, and counts as one text.
            seen.code(std::str::from_utf8(piece).unwrap_or(""));
            sampled += 1;
        }
    }
    Some(seen.ends.len() * 2 >= sampled)
}

/// One batch's text, looked over before the column's buffers are made: its offsets, its bytes
/// and how many of them the present rows hold.
struct Held<'a> {
    offsets: Vec<i64>,
    data: std::borrow::Cow<'a, [u8]>,
    length: usize,
}

/// The most rows of one batch a thread takes at a time: a stream may hold a million rows in one
/// batch, which is then shared out.
const CHUNK_ROWS: usize = 1 << 17;

/// The column as offsets and bytes: the present rows' bytes end to end, a missing row empty.
/// The bytes are copied once, each batch into its own stretch of the result. They are held in
/// an array, which the allocation limit covers (the buffers were charged above), so there is no
/// limit on their size here.
fn packed_text(
    batches: &[Batch<'_>],
    wide: bool,
    rows: usize,
    valid: &mut [bool],
) -> Option<(Vec<i64>, Vec<u8>)> {
    let kept: Mutex<Vec<(usize, Held<'_>)>> = Mutex::new(Vec::new());
    let jobs = batches.iter().zip(split(valid, batches)).collect();
    let ok = for_each_batch(jobs, rows, |index, batch, valid| {
        fill_valid(batch, valid)?;
        let held = if batch.rows == 0 {
            Held {
                offsets: Vec::new(),
                data: std::borrow::Cow::Borrowed(&[]),
                length: 0,
            }
        } else {
            let (offsets, data) = batch_text(batch, wide)?;
            let length = if valid.iter().all(|there| *there) {
                offsets[batch.rows] - offsets[0]
            } else {
                offsets
                    .windows(2)
                    .zip(valid.iter())
                    .filter(|(_, &there)| there)
                    .map(|(ends, _)| ends[1] - ends[0])
                    .sum()
            };
            Held {
                offsets,
                data,
                length: length as usize,
            }
        };
        kept.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((index, held));
        Some(())
    });
    if !ok {
        return None;
    }
    let mut kept = kept.into_inner().unwrap_or_else(|e| e.into_inner());
    kept.cold_sort_by_key(|(index, _)| *index);
    let total: usize = kept.iter().map(|(_, held)| held.length).sum();
    let mut offsets = vec![0i64; rows + 1];
    let mut data = vec![0u8; total];
    let mut jobs = Vec::with_capacity(batches.len());
    let mut ends_left = &mut offsets[1..];
    let mut data_left = data.as_mut_slice();
    let mut valid_left = &*valid;
    let mut base = 0i64;
    for (batch, (_, held)) in batches.iter().zip(&kept) {
        // Each chunk of the batch's rows with the stretches of the result it fills.
        for first in (0..batch.rows).step_by(CHUNK_ROWS) {
            let count = CHUNK_ROWS.min(batch.rows - first);
            let (there, rest) = valid_left.split_at(count);
            valid_left = rest;
            let cut = &held.offsets[first..first + count + 1];
            let length = if count == batch.rows {
                held.length
            } else {
                cut.windows(2)
                    .zip(there)
                    .filter(|(_, &there)| there)
                    .map(|(ends, _)| (ends[1] - ends[0]) as usize)
                    .sum()
            };
            let (ends, rest) = std::mem::take(&mut ends_left).split_at_mut(count);
            ends_left = rest;
            let (out, rest) = std::mem::take(&mut data_left).split_at_mut(length);
            data_left = rest;
            jobs.push((batch, (cut, &*held.data, base, ends, out, there)));
            base += length as i64;
        }
    }
    let ok = for_each_batch(jobs, rows, |_, _, (cut, data, base, ends, out, valid)| {
        if valid.iter().all(|there| *there) {
            let first = cut[0];
            let whole = &data[first as usize..cut[valid.len()] as usize];
            let text = std::str::from_utf8(whole).ok()?;
            for (end, &offset) in ends.iter_mut().zip(&cut[1..]) {
                if !text.is_char_boundary((offset - first) as usize) {
                    return None;
                }
                *end = base + offset - first;
            }
            out.copy_from_slice(whole);
        } else {
            let mut at = 0usize;
            for (row, (&there, end)) in valid.iter().zip(ends.iter_mut()).enumerate() {
                if there {
                    let piece = &data[cut[row] as usize..cut[row + 1] as usize];
                    std::str::from_utf8(piece).ok()?;
                    out[at..at + piece.len()].copy_from_slice(piece);
                    at += piece.len();
                }
                *end = base + at as i64;
            }
        }
        Some(())
    });
    ok.then_some((offsets, data))
}

/// Fills the mask of every batch and opens the buffers `open` gives of each batch that has rows,
/// on the pool.
fn opened<'a, T: Send>(
    batches: &[Batch<'a>],
    rows: usize,
    valid: &mut [bool],
    open: impl Fn(&Batch<'a>) -> Option<T> + Sync,
) -> Option<Vec<T>> {
    let kept: Mutex<Vec<(usize, T)>> = Mutex::new(Vec::new());
    let jobs = batches.iter().zip(split(valid, batches)).collect();
    let ok = for_each_batch(jobs, rows, |index, batch, valid| {
        fill_valid(batch, valid)?;
        if batch.rows != 0 {
            let held = open(batch)?;
            kept.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((index, held));
        }
        Some(())
    });
    if !ok {
        return None;
    }
    let mut kept = kept.into_inner().unwrap_or_else(|e| e.into_inner());
    kept.cold_sort_by_key(|(index, _)| *index);
    Some(kept.into_iter().map(|(_, held)| held).collect())
}

/// One job for each chunk of the rows of each batch: the chunk's first row, what was opened of
/// its batch, and its stretches of the result and of the mask.
type Chunk<'j, 'a, H, T> = (&'j Batch<'a>, (usize, &'j H, &'j mut [T], &'j mut [bool]));

fn cut<'j, 'a, H, T>(
    batches: &'j [Batch<'a>],
    opened: &'j [H],
    mut out: &'j mut [T],
    mut valid: &'j mut [bool],
) -> Vec<Chunk<'j, 'a, H, T>> {
    let mut jobs = Vec::new();
    let with_rows = batches.iter().filter(|batch| batch.rows != 0);
    for (batch, held) in with_rows.zip(opened) {
        for first in (0..batch.rows).step_by(CHUNK_ROWS) {
            let count = CHUNK_ROWS.min(batch.rows - first);
            let (here, rest) = std::mem::take(&mut out).split_at_mut(count);
            out = rest;
            let (there, rest) = std::mem::take(&mut valid).split_at_mut(count);
            valid = rest;
            jobs.push((batch, (first, held, here, there)));
        }
    }
    jobs
}

fn words(bytes: &[u8], rows: usize) -> impl Iterator<Item = [u8; 8]> + '_ {
    bytes[..rows * 8]
        .chunks_exact(8)
        .map(|chunk| chunk.try_into().expect("eight bytes"))
}

fn build(
    batches: &[Batch<'_>],
    kind: i64,
    rows: usize,
    budget: &Budget,
    form: i64,
) -> Option<Parts> {
    if (kind == UTF8 || kind == LARGE_UTF8) && rows > 0 && form != DICTIONARY_FORM {
        let wide = kind == LARGE_UTF8;
        if form == PACKED_FORM
            || (form == FORM_BY_RULE && rows >= SAMPLED_ROWS && mostly_distinct(batches, wide)?)
        {
            let mut valid = vec![true; rows];
            let (offsets, data) = packed_text(batches, wide, rows, &mut valid)?;
            return Some(Parts {
                valid,
                offsets,
                data,
                ..Parts::default()
            });
        }
    }
    let mut parts = Parts {
        valid: vec![true; rows],
        ..Parts::default()
    };
    let ok = match kind {
        INT64 => {
            parts.ints = vec![0; rows];
            let opened = opened(batches, rows, &mut parts.valid, |batch| batch.values.open())?;
            let jobs = cut(batches, &opened, &mut parts.ints, &mut parts.valid);
            for_each_batch(jobs, rows, |_, _, (first, bytes, out, _)| {
                let words = words(&bytes[first * 8..], out.len());
                for (slot, word) in out.iter_mut().zip(words) {
                    *slot = i64::from_le_bytes(word);
                }
                Some(())
            })
        }
        FLOAT64 => {
            parts.floats = vec![0.0; rows];
            let opened = opened(batches, rows, &mut parts.valid, |batch| batch.values.open())?;
            let jobs = cut(batches, &opened, &mut parts.floats, &mut parts.valid);
            for_each_batch(jobs, rows, |_, _, (first, bytes, out, valid)| {
                let words = words(&bytes[first * 8..], out.len());
                for ((slot, there), word) in out.iter_mut().zip(valid.iter_mut()).zip(words) {
                    let value = f64::from_le_bytes(word);
                    if value.is_finite() {
                        *slot = value;
                    } else if value.is_nan() {
                        *there = false;
                    } else if *there {
                        return None;
                    }
                }
                Some(())
            })
        }
        BOOL => {
            parts.flags = vec![false; rows];
            let opened = opened(batches, rows, &mut parts.valid, |batch| batch.values.open())?;
            let jobs = cut(batches, &opened, &mut parts.flags, &mut parts.valid);
            for_each_batch(jobs, rows, |_, _, (first, bytes, out, _)| {
                // A chunk starts at a multiple of eight rows.
                let bytes = &bytes[first / 8..];
                for (at, slot) in out.iter_mut().enumerate() {
                    *slot = bit(bytes, at);
                }
                Some(())
            })
        }
        _ => {
            parts.codes = vec![0; rows];
            let wide = kind == LARGE_UTF8;
            // Each batch's buffers are opened once; the rows are then taken a chunk at a time.
            let opened = opened(batches, rows, &mut parts.valid, |batch| {
                Some((batch.values.open()?, batch.data.open()?))
            })?;
            let jobs = cut(batches, &opened, &mut parts.codes, &mut parts.valid);
            let lengths: Vec<usize> = jobs.iter().map(|(_, (_, _, c, _))| c.len()).collect();
            let kept: Mutex<Vec<(usize, Dictionary)>> = Mutex::new(Vec::new());
            let ok = for_each_batch(jobs, rows, |index, _, (first, held, codes, _)| {
                let (raw, data) = held;
                let ends = offsets_of(raw, first, codes.len(), wide, data.len())?;
                let dictionary = text_codes(&ends, data, codes, budget)?;
                kept.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((index, dictionary));
                Some(())
            });
            if !ok {
                return None;
            }
            // The chunks' dictionaries merged in order, which is the order of first
            // appearance over the whole column.
            let mut kept = kept.into_inner().unwrap_or_else(|e| e.into_inner());
            kept.cold_sort_by_key(|(index, _)| *index);
            let distinct: usize = kept.iter().map(|(_, part)| part.ends.len()).sum();
            let mut whole = Dictionary::for_rows(distinct);
            let remaps: Vec<Vec<i64>> = kept
                .into_iter()
                .map(|(_, part)| {
                    part.hashes
                        .iter()
                        .enumerate()
                        .map(|(code, hash)| whole.code_hashed(part.text(code), *hash))
                        .collect()
                })
                .collect();
            // Then each chunk's codes become the column's, on the pool.
            let mut codes_left = parts.codes.as_mut_slice();
            let mut jobs = Vec::with_capacity(remaps.len());
            let chunked = batches
                .iter()
                .flat_map(|batch| std::iter::repeat_n(batch, batch.rows.div_ceil(CHUNK_ROWS)));
            for ((batch, remap), length) in chunked.zip(&remaps).zip(lengths) {
                let (codes, rest) = std::mem::take(&mut codes_left).split_at_mut(length);
                codes_left = rest;
                jobs.push((batch, (remap, codes)));
            }
            let ok = for_each_batch(jobs, rows, |_, _, (remap, codes)| {
                for slot in codes {
                    *slot = remap[*slot as usize];
                }
                Some(())
            });
            parts.dictionary = (0..whole.ends.len())
                .map(|code| Value::Text(whole.text(code).into()))
                .collect();
            ok
        }
    };
    ok.then_some(parts)
}

/// How many texts `text_codes` remembers by their bytes.
const RECENT: usize = 1 << 13;

/// A text of under 16 bytes at `from..to` as one number, its length in the top byte.
#[inline]
fn short_key(data: &[u8], from: usize, to: usize) -> Option<u128> {
    let length = to.checked_sub(from)?;
    if length >= 16 {
        return None;
    }
    let held = data.get(from..from + 16)?;
    let word = u128::from_le_bytes(held.try_into().expect("sixteen bytes"));
    Some((word & ((1u128 << (8 * length)) - 1)) | ((length as u128) << 120))
}

/// The codes of one chunk of rows, whose offsets into `data` are `cut`, and its dictionary;
/// `None` for text that is wrong.
fn text_codes(cut: &[i64], data: &[u8], codes: &mut [i64], budget: &Budget) -> Option<Dictionary> {
    let mut dictionary = Dictionary::for_rows(codes.len());
    // The rows' bytes are checked as one text, and each row then only for where it is cut.
    let first = cut[0] as usize;
    let whole = std::str::from_utf8(&data[first..cut[codes.len()] as usize]).ok()?;
    // A short text seen lately is found by its bytes, without hashing it as a text. Equal bytes
    // of a whole text met before are a whole text here too.
    let mut recent = vec![(u128::MAX, 0i64); RECENT];
    for (row, slot) in codes.iter_mut().enumerate() {
        if row % 4096 == 0 && budget.is_cancelled() {
            return None;
        }
        let (from, to) = (cut[row] as usize, cut[row + 1] as usize);
        let key = short_key(data, from, to);
        let at = key.map(|key| {
            let folded = (key as u64) ^ ((key >> 64) as u64);
            (folded.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - 13)) as usize
        });
        if let (Some(key), Some(at)) = (key, at) {
            if recent[at].0 == key {
                *slot = recent[at].1;
                continue;
            }
        }
        *slot = dictionary.code(whole.get(from - first..to - first)?);
        if let (Some(key), Some(at)) = (key, at) {
            recent[at] = (key, *slot);
        }
    }
    Some(dictionary)
}

fn record(ok: bool, parts: Parts, span: Span) -> Result<Value, RuntimeError> {
    fn array(data: ArrayData, size: usize, span: Span) -> Result<Value, RuntimeError> {
        ArrayValue::new(vec![size], data)
            .map(|array| Value::Array(Shared::new(array)))
            .map_err(|(code, message)| RuntimeError::new(code, message, span))
    }
    let sizes = (
        parts.ints.len(),
        parts.floats.len(),
        parts.flags.len(),
        parts.codes.len(),
    );
    // No mask when every row is present.
    let every = parts
        .valid
        .chunks(4096)
        .all(|chunk| chunk.iter().fold(true, |all, there| all & there));
    let valid = if every { Vec::new() } else { parts.valid };
    let present = valid.len();
    let packed = (parts.offsets.len(),);
    let packed_bytes = parts.data.len();
    Ok(Value::Record(
        "ColumnParts".into(),
        Shared::new(vec![
            Value::Bool(ok),
            array(ArrayData::I64(parts.ints), sizes.0, span)?,
            array(ArrayData::F64(parts.floats), sizes.1, span)?,
            array(ArrayData::Bool(parts.flags), sizes.2, span)?,
            array(ArrayData::I64(parts.codes), sizes.3, span)?,
            Value::List(Shared::new(parts.dictionary)),
            array(ArrayData::Bool(valid), present, span)?,
            array(ArrayData::I64(parts.offsets), packed.0, span)?,
            array(ArrayData::U8(parts.data), packed_bytes, span)?,
        ]),
    ))
}

/// `(bodies: List[Bytes], plan: Array[i64], kind: Int, limit: Int)`.
pub(crate) fn arrow_column(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let invalid = |what: &str| RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span);
    let Value::List(bodies) = &operands[0] else {
        return Err(invalid("expected List[Bytes]"));
    };
    let Value::Array(plan) = &operands[1] else {
        return Err(invalid("expected Array[i64]"));
    };
    let ArrayData::I64(plan) = &plan.data else {
        return Err(invalid("expected Array[i64]"));
    };
    let (Value::Int(kind), Value::Int(limit)) = (&operands[2], &operands[3]) else {
        return Err(invalid("expected Int"));
    };
    let (kind, limit) = (
        kind.to_i64().unwrap_or(-1),
        limit.to_i64().unwrap_or(0).max(0) as u64,
    );
    let (form, kind) = if kind < 0 {
        (DICTIONARY_FORM, kind)
    } else {
        (kind / 10, kind % 10)
    };
    let Some(batches) = batches(bodies, plan, kind, limit) else {
        return record(false, Parts::default(), span);
    };
    let rows = batches.iter().try_fold(0usize, |total, batch| {
        total
            .checked_add(batch.rows)
            .filter(|n| *n <= i32::MAX as usize)
    });
    let unpacked = batches.iter().fold(0usize, |total, batch| {
        let held = [batch.values, batch.data]
            .iter()
            .chain(batch.validity.iter())
            .map(Buffer::unpacked_bytes)
            .sum::<usize>();
        total.saturating_add(held)
    });
    // Values, mask and, for text, the offsets and dictionary; charged before anything is built.
    let width = match kind {
        BOOL => 2,
        UTF8 | LARGE_UTF8 => 9 + 8 + 32,
        _ => 9,
    };
    let Some(rows) =
        rows.filter(|rows| budget.allocate(rows.saturating_mul(width).saturating_add(unpacked)))
    else {
        return record(false, Parts::default(), span);
    };
    match build(&batches, kind, rows, budget, form) {
        Some(parts) => record(true, parts, span),
        None => record(false, Parts::default(), span),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(rows: i64, offsets: (i64, i64), data: (i64, i64), codec: i64) -> [i64; PLAN] {
        [
            0, rows, 0, codec, 0, 0, offsets.0, offsets.1, data.0, data.1,
        ]
    }

    fn built(body: Vec<u8>, plan: &[i64], kind: i64) -> Option<usize> {
        let bodies = [Value::Bytes(Shared::new(body))];
        let budget = Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
        let found = batches(&bodies, plan, kind, 1 << 20)?;
        let rows = found.iter().map(|batch| batch.rows).sum();
        build(&found, kind, rows, &budget, DICTIONARY_FORM).map(|_| rows)
    }

    /// One batch of more rows than a chunk, with and without missing rows, in both text forms.
    #[test]
    fn a_batch_of_many_chunks_reads_as_its_rows() {
        let rows = CHUNK_ROWS * 2 + 77;
        let word = |row: usize| format!("é{}", row % 1009);
        for missing in [false, true] {
            let mut data = Vec::new();
            let mut offsets = 0i32.to_le_bytes().to_vec();
            for row in 0..rows {
                data.extend_from_slice(word(row).as_bytes());
                offsets.extend_from_slice(&(data.len() as i32).to_le_bytes());
            }
            let mut body = vec![0xffu8; rows.div_ceil(8)];
            if missing {
                body[CHUNK_ROWS / 8] = 0;
            }
            body.resize(body.len().next_multiple_of(8), 0);
            let at_offsets = body.len();
            body.extend_from_slice(&offsets);
            body.resize(body.len().next_multiple_of(8), 0);
            let at_data = body.len();
            body.extend_from_slice(&data);
            let mut plan = plan(
                rows as i64,
                (at_offsets as i64, offsets.len() as i64),
                (at_data as i64, data.len() as i64),
                -1,
            );
            if missing {
                (plan[2], plan[4], plan[5]) = (8, 0, rows.div_ceil(8) as i64);
            }
            let bodies = [Value::Bytes(Shared::new(body))];
            let budget = Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
            let found = batches(&bodies, &plan, UTF8, 1 << 30).expect("a good batch");
            let gone = |row: usize| missing && (CHUNK_ROWS..CHUNK_ROWS + 8).contains(&row);
            let coded = build(&found, UTF8, rows, &budget, DICTIONARY_FORM).expect("codes");
            let packed = build(&found, UTF8, rows, &budget, PACKED_FORM).expect("packed");
            let mut joined = String::new();
            for row in 0..rows {
                assert_eq!(coded.valid[row], !gone(row), "row {row}");
                assert_eq!(packed.valid[row], !gone(row), "row {row}");
                let Value::Text(text) = &coded.dictionary[coded.codes[row] as usize] else {
                    panic!("a dictionary of texts");
                };
                assert_eq!(&**text, word(row), "row {row}");
                if !gone(row) {
                    joined.push_str(&word(row));
                }
                assert_eq!(packed.offsets[row + 1] as usize, joined.len(), "row {row}");
            }
            assert_eq!(packed.data, joined.as_bytes());
        }
    }

    #[test]
    fn a_buffer_that_is_wrong_is_refused() {
        let mut body = Vec::new();
        for offset in [0i32, 1, 3] {
            body.extend_from_slice(&offset.to_le_bytes());
        }
        body.extend_from_slice(b"abc");
        let good = plan(2, (0, 12), (12, 3), -1);
        assert_eq!(built(body.clone(), &good, UTF8), Some(2));
        // Outside the body, too short, past the data, going down, not UTF-8, a huge prefix.
        for wrong in [
            plan(2, (0, 120), (12, 3), -1),
            plan(2, (-1, 12), (12, 3), -1),
            plan(2, (0, 8), (12, 3), -1),
            plan(2, (0, 12), (12, 2), -1),
            plan(2, (0, 12), (12, 3), 0),
        ] {
            assert_eq!(built(body.clone(), &wrong, UTF8), None);
        }
        let mut down = body.clone();
        down[4] = 4;
        assert_eq!(built(down, &good, UTF8), None);
        let mut latin = body.clone();
        latin[13] = 0xff;
        assert_eq!(built(latin, &good, UTF8), None);
        let huge = [i64::MAX.to_le_bytes().as_slice(), b"xx"].concat();
        assert_eq!(built(huge, &plan(1, (0, 10), (0, 0), 0), INT64), None);
    }

    #[test]
    fn an_infinity_is_refused_and_a_nan_is_missing() {
        let body = |values: [f64; 2]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let plan = plan(2, (0, 16), (0, 0), -1);
        assert_eq!(built(body([1.0, f64::NAN]), &plan, FLOAT64), Some(2));
        assert_eq!(built(body([1.0, f64::INFINITY]), &plan, FLOAT64), None);
    }

    /// Short texts that differ only in length, in a NUL or past the eighth byte get codes of
    /// their own, in order of first appearance.
    #[test]
    fn short_texts_have_codes_of_their_own() {
        let words = [
            "",
            "a",
            "a\0",
            "abcdefgh",
            "abcdefghi",
            "abcdefghj",
            "é",
            "a",
            "",
            "abcdefghijklmno",
            "abcdefghijklmnop",
            "abcdefghijklmno",
            "abcdefgh",
        ];
        let mut data = Vec::new();
        let mut cut = vec![0i64];
        for word in words {
            data.extend_from_slice(word.as_bytes());
            cut.push(data.len() as i64);
        }
        data.resize(data.len() + 32, b'x');
        let budget = Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
        let mut codes = vec![0; words.len()];
        let dictionary = text_codes(&cut, &data, &mut codes, &budget).expect("codes");
        for (word, &code) in words.iter().zip(&codes) {
            assert_eq!(dictionary.text(code as usize), *word);
        }
        assert_eq!(codes, [0, 1, 2, 3, 4, 5, 6, 1, 0, 7, 8, 7, 3]);
        // A row cut inside a character is wrong even when its bytes are all there.
        let mut split = vec![0; 2];
        assert!(text_codes(&[0, 1, 2], "é".as_bytes(), &mut split, &budget).is_none());
    }
}
