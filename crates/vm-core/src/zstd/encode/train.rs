//! Dictionary training: libzstd's default trainer, fastCover with its default search, and the
//! finalization that turns chosen content into a standard dictionary with entropy tables.

use super::block::{compress_seqstore, ll_code, ml_code, MIN_BLOCK_FOR_COMPRESSION};
use super::dict::EncDict;
use super::matcher::hash_at;
use super::params::{cparams_for, DEFAULT_LEVEL};
use super::{compress_with_dictionary, FrameEncoder, BLOCK_SIZE_MAX, WINDOW_START_INDEX};
use crate::compress::{failure, CompressFailure};
use crate::zstd::decode::DICT_MAGIC;
use crate::zstd::entropy::{build_huf_table, fse_normalize_count, highbit32};
use crate::zstd::fse::write_norm_count;
use crate::zstd::xxhash::xxh64;

const DICT_SIZE_MIN: usize = 256;
const F: u32 = 20;
const SPLIT_POINT: f64 = 0.75;
const OFFCODE_MAX: usize = 30;
const HEADER_CAPACITY: usize = 256;
const REP_START: [u32; 3] = [1, 4, 8];

fn argument(message: impl Into<String>) -> CompressFailure {
    failure("E_COMPRESS_ARGUMENT", message)
}

// ---------------------------------------------------------------------------------------------
// Entropy tables from the samples

/// The tables a dictionary starts with, counted over how the samples compress against `content`.
fn analyze_entropy(
    content: &[u8],
    samples: &[&[u8]],
    level: i32,
) -> Result<Vec<u8>, CompressFailure> {
    let offcode_max = highbit32((content.len() + (128 << 10)) as u32) as usize;
    if offcode_max > OFFCODE_MAX {
        return Err(argument(
            "the dictionary content is too large for a dictionary",
        ));
    }
    let mut count_lit = [1u32; 256];
    let mut count_of = vec![1u32; offcode_max + 1];
    let mut count_ml = vec![1u32; 53];
    let mut count_ll = vec![1u32; 36];
    let total: usize = samples.iter().map(|sample| sample.len()).sum();
    let average = total / samples.len().max(1);
    let cp = cparams_for(level, Some(average as u64), content.len());
    let block_max = BLOCK_SIZE_MAX.min(1usize << cp.window_log);
    let mut buf = Vec::with_capacity(content.len() + block_max);
    let mut scratch = Vec::new();
    for sample in samples {
        let size = sample.len().min(block_max);
        if size < MIN_BLOCK_FOR_COMPRESSION {
            continue;
        }
        buf.clear();
        buf.extend_from_slice(content);
        buf.extend_from_slice(&sample[..size]);
        let mut encoder = FrameEncoder::with_state(cp, None, REP_START);
        encoder.load_prefix(&buf, WINDOW_START_INDEX, content.len(), true);
        encoder.parse(&buf, WINDOW_START_INDEX, content.len(), buf.len());
        scratch.clear();
        let mut next = encoder.prev.clone();
        let coded = compress_seqstore(
            &encoder.store.seqs,
            &encoder.store.lits,
            &encoder.prev,
            &mut next,
            cp.strategy,
            size,
            &mut scratch,
        );
        if coded.unwrap_or(0) == 0 {
            continue;
        }
        for &byte in &encoder.store.lits {
            count_lit[usize::from(byte)] += 1;
        }
        for seq in &encoder.store.seqs {
            let of = highbit32(seq.off_base) as usize;
            count_of[of.min(offcode_max)] += 1;
            count_ml[usize::from(ml_code(seq.ml_base))] += 1;
            count_ll[usize::from(ll_code(seq.lit_len))] += 1;
        }
    }

    let mut huf = build_huf_table(&count_lit, 255, 11)
        .ok_or_else(|| argument("the literals cannot be described by a Huffman table"))?;
    if huf.log == 8 {
        // Not compressible: describe a mostly flat but still compressible distribution.
        count_lit[1..256].fill(2);
        count_lit[0] = 4;
        count_lit[253] = 1;
        count_lit[254] = 1;
        huf = build_huf_table(&count_lit, 255, 11)
            .ok_or_else(|| argument("the literals cannot be described by a Huffman table"))?;
    }
    let mut out = huf
        .write()
        .ok_or_else(|| argument("the Huffman table cannot be written"))?;
    let table = |counts: &[u32], log: u32, max_symbol: usize| {
        let sum: usize = counts[..=max_symbol].iter().map(|&n| n as usize).sum();
        let mut norm = vec![0i16; max_symbol + 1];
        fse_normalize_count(&mut norm, log, counts, sum, max_symbol, true)
            .map_err(|_| argument("a symbol histogram cannot be normalized"))?;
        Ok::<Vec<u8>, CompressFailure>(write_norm_count(&norm, log, max_symbol))
    };
    out.extend(table(&count_of, 8, offcode_max)?);
    out.extend(table(&count_ml, 9, 52)?);
    out.extend(table(&count_ll, 9, 35)?);
    for rep in REP_START {
        out.extend_from_slice(&rep.to_le_bytes());
    }
    Ok(out)
}

/// A standard dictionary of at most `capacity` bytes: header, entropy tables, and `content`.
fn finalize(
    capacity: usize,
    content: &[u8],
    samples: &[&[u8]],
    level: i32,
) -> Result<Vec<u8>, CompressFailure> {
    if capacity < content.len() || capacity < DICT_SIZE_MIN {
        return Err(argument("the dictionary size is too small for its content"));
    }
    let mut header = Vec::with_capacity(HEADER_CAPACITY);
    header.extend_from_slice(&DICT_MAGIC.to_le_bytes());
    let random = xxh64(content, 0);
    let id = (random % ((1u64 << 31) - 32768)) as u32 + 32768;
    header.extend_from_slice(&id.to_le_bytes());
    header.extend(analyze_entropy(content, samples, level)?);
    if header.len() > HEADER_CAPACITY {
        return Err(argument(
            "the dictionary's entropy tables do not fit their header",
        ));
    }
    let mut content_len = content.len();
    if header.len() + content_len > capacity {
        content_len = capacity - header.len();
    }
    let min_content = REP_START.iter().copied().max().unwrap_or(0) as usize;
    let padding = if content_len < min_content {
        if header.len() + min_content > capacity {
            return Err(argument(
                "the dictionary size is too small to hold its repeat offsets",
            ));
        }
        min_content - content_len
    } else {
        0
    };
    let mut out = header;
    out.resize(out.len() + padding, 0);
    // A shrunk dictionary keeps the end of its content, where the best segments sit.
    out.extend_from_slice(&content[content.len() - content_len..]);
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// fastCover

struct Context<'a> {
    samples: Vec<&'a [u8]>,
    all: Vec<u8>,
    nb_train: usize,
    nb_dmers: usize,
    d: usize,
    freqs: Vec<u32>,
}

#[inline(always)]
fn hash_dmer(all: &[u8], at: usize, d: usize) -> usize {
    if d == 6 {
        hash_at::<6>(all, at, F)
    } else {
        hash_at::<8>(all, at, F)
    }
}

impl<'a> Context<'a> {
    fn new(samples: &[&'a [u8]], d: usize) -> Result<Self, CompressFailure> {
        let all: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.iter().copied())
            .collect();
        if all.len() < d.max(8) {
            return Err(argument(
                "the samples are too small to train a dictionary on",
            ));
        }
        if all.len() as u64 >= u64::from(u32::MAX) {
            return Err(argument(
                "the samples are too large to train a dictionary on (4 GiB limit)",
            ));
        }
        let nb_train = (samples.len() as f64 * SPLIT_POINT) as usize;
        let nb_test = samples.len() - nb_train;
        if nb_train < 5 {
            return Err(argument(
                "training a dictionary needs at least 7 samples (five to learn from and one to test on)",
            ));
        }
        if nb_test < 1 {
            return Err(argument("training a dictionary needs a sample to test on"));
        }
        let train_size: usize = samples[..nb_train].iter().map(|s| s.len()).sum();
        let mut freqs = vec![0u32; 1 << F];
        let read_length = d.max(8);
        let mut start = 0usize;
        for sample in &samples[..nb_train] {
            let end = start + sample.len();
            let mut at = start;
            while at + read_length <= end {
                freqs[hash_dmer(&all, at, d)] += 1;
                at += 1;
            }
            start = end;
        }
        Ok(Context {
            samples: samples.to_vec(),
            all,
            nb_train,
            nb_dmers: train_size - d.max(8) + 1,
            d,
            freqs,
        })
    }

    /// Picks the highest-scoring window of `k` bytes in `begin..end`; clears the frequencies of
    /// what it takes so the next pick looks for something new.
    fn select_segment(
        &self,
        freqs: &mut [u32],
        begin: usize,
        end: usize,
        k: usize,
        segment_freqs: &mut [u16],
    ) -> (usize, usize, u64) {
        let d = self.d;
        let dmers_in_k = k - d + 1;
        let (mut best_begin, mut best_end, mut best_score) = (0usize, 0usize, 0u64);
        let (mut active_begin, mut active_end, mut score) = (begin, begin, 0u64);
        while active_end < end {
            let index = hash_dmer(&self.all, active_end, d);
            if segment_freqs[index] == 0 {
                score += u64::from(freqs[index]);
            }
            active_end += 1;
            segment_freqs[index] += 1;
            if active_end - active_begin == dmers_in_k + 1 {
                let gone = hash_dmer(&self.all, active_begin, d);
                segment_freqs[gone] -= 1;
                if segment_freqs[gone] == 0 {
                    score -= u64::from(freqs[gone]);
                }
                active_begin += 1;
            }
            if score > best_score {
                best_begin = active_begin;
                best_end = active_end;
                best_score = score;
            }
        }
        while active_begin < end {
            let gone = hash_dmer(&self.all, active_begin, d);
            segment_freqs[gone] -= 1;
            active_begin += 1;
        }
        for position in best_begin..best_end {
            freqs[hash_dmer(&self.all, position, d)] = 0;
        }
        (best_begin, best_end, best_score)
    }

    /// Fills a buffer of `capacity` bytes from the back with the best segments of each epoch;
    /// returns where the content starts.
    fn build(
        &self,
        dict: &mut [u8],
        k: usize,
        freqs: &mut [u32],
        segment_freqs: &mut [u16],
    ) -> usize {
        let capacity = dict.len();
        let min_epoch = k * 10;
        let mut num = (capacity / k).max(1);
        let mut size = self.nb_dmers / num;
        if size < min_epoch {
            size = min_epoch.min(self.nb_dmers);
            num = self.nb_dmers / size;
        }
        let mut tail = capacity;
        let mut zero_run = 0;
        let mut epoch = 0usize;
        while tail > 0 {
            let begin = epoch * size;
            let (seg_begin, seg_end, score) =
                self.select_segment(freqs, begin, begin + size, k, segment_freqs);
            epoch = (epoch + 1) % num;
            if score == 0 {
                zero_run += 1;
                if zero_run >= 10 {
                    break;
                }
                continue;
            }
            zero_run = 0;
            let segment_size = (seg_end - seg_begin + self.d - 1).min(tail);
            if segment_size < self.d {
                break;
            }
            tail -= segment_size;
            dict[tail..tail + segment_size]
                .copy_from_slice(&self.all[seg_begin..seg_begin + segment_size]);
        }
        tail
    }
}

/// The compressed size of the test samples with `dictionary`, plus the dictionary itself.
fn total_compressed_size(
    dictionary: &[u8],
    test: &[&[u8]],
    level: i32,
) -> Result<usize, CompressFailure> {
    let prepared = EncDict::parse(dictionary)?;
    let mut total = dictionary.len();
    for sample in test {
        total += compress_with_dictionary(sample, level, &prepared, false).len();
    }
    Ok(total)
}

/// Trains a dictionary of at most `size` bytes on `samples`, with libzstd's default fastCover
/// search: dmer sizes 6 and 8, forty segment sizes from 50 to 2000, the best by total
/// compressed size of the held-out quarter of the samples.
pub fn train(samples: &[&[u8]], size: usize) -> Result<Vec<u8>, CompressFailure> {
    if samples.is_empty() {
        return Err(argument("training a dictionary needs samples"));
    }
    if size < DICT_SIZE_MIN {
        return Err(argument(format!(
            "a dictionary must be at least {DICT_SIZE_MIN} bytes, not {size}"
        )));
    }
    let level = DEFAULT_LEVEL;
    let (k_min, k_max, steps) = (50usize, 2000usize, 40usize);
    let k_step = ((k_max - k_min) / steps).max(1);
    let mut best: Option<(usize, Vec<u8>)> = None;
    let mut last_error = None;
    for d in [6usize, 8] {
        let context = Context::new(samples, d)?;
        let train = &context.samples[..context.nb_train];
        let test = &context.samples[context.nb_train..];
        let mut segment_freqs = vec![0u16; 1 << F];
        let mut freqs = vec![0u32; 1 << F];
        let mut k = k_min;
        while k <= k_max {
            let current = k;
            k += k_step;
            if current > size || d > current {
                continue;
            }
            freqs.copy_from_slice(&context.freqs);
            segment_freqs.fill(0);
            let mut dict = vec![0u8; size];
            let tail = context.build(&mut dict, current, &mut freqs, &mut segment_freqs);
            let outcome = finalize(size, &dict[tail..], train, level).and_then(|final_dict| {
                total_compressed_size(&final_dict, test, level).map(|total| (total, final_dict))
            });
            match outcome {
                Ok((total, dictionary)) => {
                    if best.as_ref().is_none_or(|(smallest, _)| total < *smallest) {
                        best = Some((total, dictionary));
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    match best {
        Some((_, dictionary)) => Ok(dictionary),
        None => Err(last_error.unwrap_or_else(|| {
            argument("no dictionary could be built from these samples at this size")
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records() -> Vec<Vec<u8>> {
        (0..1000u32)
            .map(|n| {
                format!(
                    "{{\"id\":{n},\"user\":\"user{}\",\"status\":\"{}\",\"tags\":[\"alpha\",\"beta\"],\"score\":{}.{}}}",
                    n * 7 % 311,
                    ["active", "pending", "closed"][(n % 3) as usize],
                    n % 97,
                    n % 10
                )
                .into_bytes()
            })
            .collect()
    }

    #[test]
    fn a_trained_dictionary_is_standard_and_helps() {
        let records = records();
        let views: Vec<&[u8]> = records.iter().map(|r| r.as_slice()).collect();
        let dictionary = train(&views, 4096).unwrap();
        assert!(dictionary.len() <= 4096);
        assert_eq!(&dictionary[..4], &DICT_MAGIC.to_le_bytes());
        let parsed = crate::zstd::decode::Dictionary::parse(&dictionary).unwrap();
        assert!(parsed.entropy.is_some());
        let prepared = EncDict::from_dictionary(&parsed).unwrap();
        let (mut with, mut without) = (0usize, 0usize);
        for record in &records[..200] {
            let packed = compress_with_dictionary(record, 3, &prepared, false);
            let back =
                crate::zstd::decode::decompress(&packed, u64::MAX, Some(&parsed), 27).unwrap();
            assert_eq!(&back, record);
            with += packed.len();
            without += super::super::compress(record, &super::super::Options::default()).len();
        }
        assert!(with * 2 < without, "{with} against {without}");
    }

    #[test]
    fn training_needs_enough_samples() {
        let views: Vec<&[u8]> = vec![b"abcdefghijklmnop"; 4];
        assert!(train(&views, 1024).is_err());
        let views: Vec<&[u8]> = vec![b"abcdefghijklmnop"; 20];
        assert!(train(&views, 100).is_err());
    }
}
