//! Turning a block's sequences and literals into a compressed block: literals section
//! (raw, run-length or Huffman), sequences section (FSE tables chosen per stream), and the
//! entropy state that carries from block to block.

use std::sync::{Arc, OnceLock};

use super::params::Strategy;
use super::seqstore::SeqDef;
use crate::zstd::bits::SliceWriter;
use crate::zstd::entropy::{
    build_huf_table, compress_1x, compress_4x, count_bytes, cross_entropy_cost, entropy_cost,
    fse_normalize_count, fse_optimal_table_log, highbit32, ncount_cost, optimal_huf_log,
    use_low_prob_count, HufCTable,
};
use crate::zstd::fse::{
    write_norm_count, FseEncoder, LL_BASE, LL_BITS, LL_DEFAULT_LOG, LL_DEFAULT_NORM, ML_BASE,
    ML_BITS, ML_DEFAULT_LOG, ML_DEFAULT_NORM, OF_DEFAULT_LOG, OF_DEFAULT_NORM,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Repeat {
    None,
    Check,
    Valid,
}

#[derive(Clone)]
pub struct HufState {
    pub table: HufCTable,
    pub repeat: Repeat,
}

#[derive(Clone)]
pub struct FseState {
    pub encoder: Option<Arc<FseEncoder>>,
    pub repeat: Repeat,
}

/// The entropy tables a block may repeat from the previous compressed block (or a dictionary).
#[derive(Clone)]
pub struct Entropy {
    pub huf: HufState,
    pub ll: FseState,
    pub of: FseState,
    pub ml: FseState,
}

impl Entropy {
    pub fn new() -> Self {
        let none = || FseState {
            encoder: None,
            repeat: Repeat::None,
        };
        Entropy {
            huf: HufState {
                table: HufCTable::empty(),
                repeat: Repeat::None,
            },
            ll: none(),
            of: none(),
            ml: none(),
        }
    }
}

impl Default for Entropy {
    fn default() -> Self {
        Self::new()
    }
}

const MAX_LL: usize = 35;
const MAX_ML: usize = 52;
const MAX_OFF: usize = 31;
const DEFAULT_MAX_OFF: usize = 28;
const LL_FSE_LOG: u32 = 9;
const ML_FSE_LOG: u32 = 9;
const OFF_FSE_LOG: u32 = 8;
const LIT_HUF_LOG: u32 = 11;
const MIN_CBLOCK_SIZE: usize = 2;

const fn build_ll_codes() -> [u8; 64] {
    let mut table = [0u8; 64];
    let mut value = 0;
    while value < 64 {
        let mut code = 0;
        while code < 24 && LL_BASE[code + 1] as usize <= value {
            code += 1;
        }
        table[value] = code as u8;
        value += 1;
    }
    table
}

const fn build_ml_codes() -> [u8; 128] {
    let mut table = [0u8; 128];
    let mut value = 0;
    while value < 128 {
        let mut code = 0;
        while code < 42 && (ML_BASE[code + 1] as usize) - 3 <= value {
            code += 1;
        }
        table[value] = code as u8;
        value += 1;
    }
    table
}

static LL_CODES: [u8; 64] = build_ll_codes();
static ML_CODES: [u8; 128] = build_ml_codes();

#[inline(always)]
pub fn ll_code(length: u32) -> u8 {
    if length > 63 {
        (highbit32(length) + 19) as u8
    } else {
        LL_CODES[length as usize]
    }
}

#[inline(always)]
pub fn ml_code(ml_base: u32) -> u8 {
    if ml_base > 127 {
        (highbit32(ml_base) + 36) as u8
    } else {
        ML_CODES[ml_base as usize]
    }
}

pub fn min_gain(src_size: usize, strategy: Strategy) -> usize {
    let min_log = if strategy >= Strategy::BtUltra {
        strategy.number() - 1
    } else {
        6
    };
    (src_size >> min_log) + 2
}

// ---------------------------------------------------------------------------------------------
// Literals

fn write_raw_literals(out: &mut Vec<u8>, src: &[u8]) {
    let size = src.len();
    let flag_size = 1 + usize::from(size > 31) + usize::from(size > 4095);
    match flag_size {
        1 => out.push((size << 3) as u8),
        2 => out.extend_from_slice(&((1u32 << 2) as u16 + ((size as u16) << 4)).to_le_bytes()),
        _ => out.extend_from_slice(&((3u32 << 2) + ((size as u32) << 4)).to_le_bytes()[..3]),
    }
    out.extend_from_slice(src);
}

fn write_rle_literals(out: &mut Vec<u8>, byte: u8, size: usize) {
    let flag_size = 1 + usize::from(size > 31) + usize::from(size > 4095);
    match flag_size {
        1 => out.push(1 + (size << 3) as u8),
        2 => out.extend_from_slice(&(1u16 + (1 << 2) + ((size as u16) << 4)).to_le_bytes()),
        _ => out.extend_from_slice(&(1u32 + (3 << 2) + ((size as u32) << 4)).to_le_bytes()[..3]),
    }
    out.push(byte);
}

fn min_literals_to_compress(strategy: Strategy, repeat: Repeat) -> usize {
    let shift = (9 - strategy.number()).min(3);
    if repeat == Repeat::Valid {
        6
    } else {
        8usize << shift
    }
}

enum HufOutcome {
    Fail,
    Rle,
    Data(Vec<u8>),
}

fn compress_with_table(
    table: &HufCTable,
    src: &[u8],
    single: bool,
    header: &[u8],
) -> Option<Vec<u8>> {
    // The reference encodes into the whole output buffer and judges the size afterwards; the
    // limit only stops the work early, so it must not be smaller than the streams' own minimum.
    let limit = (src.len().saturating_sub(2))
        .checked_sub(header.len())?
        .max(24);
    let streams = if single {
        compress_1x(table, src, limit)?
    } else {
        compress_4x(table, src, limit)?
    };
    if header.len() + streams.len() >= src.len() - 1 {
        return None;
    }
    let mut out = Vec::with_capacity(header.len() + streams.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&streams);
    Some(out)
}

#[allow(clippy::too_many_arguments)]
fn huf_compress_internal(
    src: &[u8],
    single: bool,
    old: &mut HufCTable,
    repeat: &mut Repeat,
    prefer_repeat: bool,
    optimal_depth: bool,
    suspect: bool,
) -> HufOutcome {
    let use_old = |old: &HufCTable| match compress_with_table(old, src, single, &[]) {
        Some(data) => HufOutcome::Data(data),
        None => HufOutcome::Fail,
    };
    if src.is_empty() {
        return HufOutcome::Fail;
    }
    if prefer_repeat && *repeat == Repeat::Valid {
        return use_old(old);
    }
    const SAMPLE: usize = 4096;
    if suspect && src.len() >= SAMPLE * 10 {
        let mut counts = [0u32; 256];
        let (begin, _) = count_bytes(&src[..SAMPLE], &mut counts);
        let (end, _) = count_bytes(&src[src.len() - SAMPLE..], &mut counts);
        if (begin + end) as usize <= ((2 * SAMPLE) >> 7) + 4 {
            return HufOutcome::Fail;
        }
    }
    let mut counts = [0u32; 256];
    let (largest, max_symbol) = count_bytes(src, &mut counts);
    if largest as usize == src.len() {
        return HufOutcome::Rle;
    }
    if largest as usize <= (src.len() >> 7) + 4 {
        return HufOutcome::Fail;
    }
    if *repeat == Repeat::Check && !old.covers(&counts, max_symbol) {
        *repeat = Repeat::None;
    }
    if prefer_repeat && *repeat != Repeat::None {
        return use_old(old);
    }
    let huf_log = optimal_huf_log(LIT_HUF_LOG, src.len(), max_symbol, &counts, optimal_depth);
    let Some(table) = build_huf_table(&counts, max_symbol, huf_log) else {
        return HufOutcome::Fail;
    };
    let Some(header) = table.write() else {
        return HufOutcome::Fail;
    };
    if *repeat != Repeat::None {
        let old_size = old.estimate_size(&counts, max_symbol);
        let new_size = table.estimate_size(&counts, max_symbol);
        if old_size <= header.len() + new_size || header.len() + 12 >= src.len() {
            return use_old(old);
        }
    }
    if header.len() + 12 >= src.len() {
        return HufOutcome::Fail;
    }
    match compress_with_table(&table, src, single, &header) {
        Some(data) => {
            *repeat = Repeat::None;
            *old = table;
            HufOutcome::Data(data)
        }
        None => HufOutcome::Fail,
    }
}

/// Writes the literals section for `src`, updating `next` to the table the next block may repeat.
pub fn compress_literals(
    out: &mut Vec<u8>,
    src: &[u8],
    prev: &HufState,
    next: &mut HufState,
    strategy: Strategy,
    suspect_uncompressible: bool,
) {
    let size = src.len();
    let lh_size = 3 + usize::from(size >= 1024) + usize::from(size >= 16384);
    let mut single = size < 256;
    *next = prev.clone();
    if size < min_literals_to_compress(strategy, prev.repeat) {
        write_raw_literals(out, src);
        return;
    }
    let mut repeat = prev.repeat;
    let prefer_repeat = strategy < Strategy::Lazy && size <= 1024;
    let optimal_depth = strategy >= Strategy::BtUltra;
    if repeat == Repeat::Valid && lh_size == 3 {
        single = true;
    }
    let outcome = huf_compress_internal(
        src,
        single,
        &mut next.table,
        &mut repeat,
        prefer_repeat,
        optimal_depth,
        suspect_uncompressible,
    );
    let (payload, c_size) = match outcome {
        HufOutcome::Fail => {
            *next = prev.clone();
            write_raw_literals(out, src);
            return;
        }
        HufOutcome::Rle => {
            *next = prev.clone();
            write_rle_literals(out, src[0], size);
            return;
        }
        HufOutcome::Data(data) => {
            let len = data.len();
            (data, len)
        }
    };
    let h_type: u32 = if repeat != Repeat::None { 3 } else { 2 };
    if c_size >= size - min_gain(size, strategy).min(size - 1) {
        *next = prev.clone();
        write_raw_literals(out, src);
        return;
    }
    if h_type == 2 {
        next.repeat = Repeat::Check;
    }
    match lh_size {
        3 => {
            let lhc =
                h_type + (u32::from(!single) << 2) + ((size as u32) << 4) + ((c_size as u32) << 14);
            out.extend_from_slice(&lhc.to_le_bytes()[..3]);
        }
        4 => {
            let lhc = h_type + (2 << 2) + ((size as u32) << 4) + ((c_size as u32) << 18);
            out.extend_from_slice(&lhc.to_le_bytes());
        }
        _ => {
            let lhc = h_type + (3 << 2) + ((size as u32) << 4) + ((c_size as u32) << 22);
            out.extend_from_slice(&lhc.to_le_bytes());
            out.push((c_size >> 10) as u8);
        }
    }
    out.extend_from_slice(&payload);
}

// ---------------------------------------------------------------------------------------------
// Sequences

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Basic = 0,
    Rle = 1,
    Compressed = 2,
    Repeat = 3,
}

fn default_encoder(which: usize) -> Arc<FseEncoder> {
    static TABLES: OnceLock<[Arc<FseEncoder>; 3]> = OnceLock::new();
    TABLES.get_or_init(|| {
        [
            Arc::new(FseEncoder::new(&LL_DEFAULT_NORM, LL_DEFAULT_LOG)),
            Arc::new(FseEncoder::new(&OF_DEFAULT_NORM, OF_DEFAULT_LOG)),
            Arc::new(FseEncoder::new(&ML_DEFAULT_NORM, ML_DEFAULT_LOG)),
        ]
    })[which]
        .clone()
}

struct StreamPlan<'a> {
    which: usize,
    codes: &'a [u8],
    max_symbol_limit: usize,
    fse_log: u32,
    default_norm: &'a [i16],
    default_log: u32,
    default_max: usize,
}

#[allow(clippy::too_many_arguments)]
fn select_encoding_type(
    repeat: &mut Repeat,
    count: &[u32],
    max: usize,
    most_frequent: usize,
    nb_seq: usize,
    fse_log: u32,
    prev: Option<&FseEncoder>,
    default_norm: &[i16],
    default_log: u32,
    default_allowed: bool,
    strategy: Strategy,
) -> Mode {
    if most_frequent == nb_seq {
        *repeat = Repeat::None;
        if default_allowed && nb_seq <= 2 {
            return Mode::Basic;
        }
        return Mode::Rle;
    }
    if strategy < Strategy::Lazy {
        if default_allowed {
            let static_fse_nb_seq_max = 1000;
            let mult = 10 - strategy.number() as usize;
            let base_log = 3;
            let dynamic_fse_nb_seq_min = ((1usize << default_log) * mult) >> base_log;
            if *repeat == Repeat::Valid && nb_seq < static_fse_nb_seq_max {
                return Mode::Repeat;
            }
            if nb_seq < dynamic_fse_nb_seq_min || most_frequent < (nb_seq >> (default_log - 1)) {
                *repeat = Repeat::None;
                return Mode::Basic;
            }
        }
    } else {
        let basic_cost = if default_allowed {
            cross_entropy_cost(default_norm, default_log, count, max)
        } else {
            usize::MAX
        };
        let repeat_cost = match (*repeat != Repeat::None, prev) {
            (true, Some(prev)) => prev.cost_of(count, max).unwrap_or(usize::MAX),
            _ => usize::MAX,
        };
        let n_count_cost = ncount_cost(count, max, nb_seq, fse_log).unwrap_or(usize::MAX / 16);
        let compressed_cost = (n_count_cost << 3) + entropy_cost(count, max, nb_seq);
        if basic_cost <= repeat_cost && basic_cost <= compressed_cost {
            *repeat = Repeat::None;
            return Mode::Basic;
        }
        if repeat_cost <= compressed_cost {
            return Mode::Repeat;
        }
    }
    *repeat = Repeat::Check;
    Mode::Compressed
}

/// Builds one stream's table, appending its description to `header`.
#[allow(clippy::too_many_arguments)]
fn build_stream(
    plan: &StreamPlan,
    prev: &FseState,
    next: &mut FseState,
    nb_seq: usize,
    strategy: Strategy,
    header: &mut Vec<u8>,
    last_count_size: &mut usize,
) -> (Mode, Arc<FseEncoder>) {
    let codes = plan.codes;
    let mut count = [0u32; 53];
    let mut max = plan.max_symbol_limit;
    let mut most_frequent = 0;
    count[..=max].fill(0);
    for &code in codes {
        count[code as usize] += 1;
    }
    while max > 0 && count[max] == 0 {
        max -= 1;
    }
    for &c in &count[..=max] {
        most_frequent = most_frequent.max(c as usize);
    }
    next.repeat = prev.repeat;
    let default_allowed = max <= plan.default_max;
    let mode = select_encoding_type(
        &mut next.repeat,
        &count,
        max,
        most_frequent,
        nb_seq,
        plan.fse_log,
        prev.encoder.as_deref(),
        plan.default_norm,
        plan.default_log,
        default_allowed,
        strategy,
    );
    let encoder = match mode {
        Mode::Rle => {
            header.push(codes[0]);
            Arc::new(FseEncoder::rle(max))
        }
        Mode::Repeat => prev.encoder.clone().expect("repeat needs a previous table"),
        Mode::Basic => default_encoder(plan.which),
        Mode::Compressed => {
            let table_log = fse_optimal_table_log(plan.fse_log, nb_seq, max as u32);
            let mut nb_seq_1 = nb_seq;
            let last = codes[nb_seq - 1] as usize;
            if count[last] > 1 {
                count[last] -= 1;
                nb_seq_1 -= 1;
            }
            let mut norm = [0i16; 53];
            let _ = fse_normalize_count(
                &mut norm,
                table_log,
                &count,
                nb_seq_1,
                max,
                use_low_prob_count(nb_seq_1),
            );
            let bytes = write_norm_count(&norm[..=max], table_log, max);
            *last_count_size = bytes.len();
            header.extend_from_slice(&bytes);
            Arc::new(FseEncoder::new(&norm[..=max], table_log))
        }
    };
    next.encoder = Some(encoder.clone());
    (mode, encoder)
}

struct SeqCodes<'a> {
    seqs: &'a [SeqDef],
    ll_codes: &'a [u8],
    of_codes: &'a [u8],
    ml_codes: &'a [u8],
    ll: &'a FseEncoder,
    of: &'a FseEncoder,
    ml: &'a FseEncoder,
}

/// Writes the interleaved FSE bitstream of all sequences.
fn encode_sequences(out: &mut Vec<u8>, codes: &SeqCodes, limit: usize) -> Option<usize> {
    let SeqCodes {
        seqs,
        ll_codes,
        of_codes,
        ml_codes,
        ll,
        of,
        ml,
    } = *codes;
    let nb_seq = seqs.len();
    let cap = (nb_seq * 14 + 64).min(limit);
    let mut buffer = vec![0u8; cap + 16];
    let mut w = SliceWriter::new(&mut buffer, cap);
    let last = nb_seq - 1;
    let mut state_ml = ml.init_state(ml_codes[last] as usize);
    let mut state_of = of.init_state(of_codes[last] as usize);
    let mut state_ll = ll.init_state(ll_codes[last] as usize);
    w.add(
        u64::from(seqs[last].lit_len),
        u32::from(LL_BITS[ll_codes[last] as usize]),
    );
    w.add(
        u64::from(seqs[last].ml_base),
        u32::from(ML_BITS[ml_codes[last] as usize]),
    );
    w.add(u64::from(seqs[last].off_base), u32::from(of_codes[last]));
    w.flush();
    for n in (0..last).rev() {
        let ll_c = ll_codes[n] as usize;
        let of_c = of_codes[n] as usize;
        let ml_c = ml_codes[n] as usize;
        let ll_bits = u32::from(LL_BITS[ll_c]);
        let ml_bits = u32::from(ML_BITS[ml_c]);
        let of_bits = of_c as u32;
        encode_symbol(of, &mut state_of, of_c, &mut w);
        encode_symbol(ml, &mut state_ml, ml_c, &mut w);
        encode_symbol(ll, &mut state_ll, ll_c, &mut w);
        if of_bits + ml_bits + ll_bits >= 64 - 7 - (9 + 9 + 8) {
            w.flush();
        }
        w.add(u64::from(seqs[n].lit_len), ll_bits);
        w.add(u64::from(seqs[n].ml_base), ml_bits);
        if of_bits + ml_bits + ll_bits > 56 {
            w.flush();
        }
        w.add(u64::from(seqs[n].off_base), of_bits);
        w.flush();
    }
    w.add(u64::from(state_ml.value), ml.log);
    w.add(u64::from(state_of.value), of.log);
    w.add(u64::from(state_ll.value), ll.log);
    w.flush();
    if w.overflowed() {
        return None;
    }
    let size = w.finish_with_sentinel()?;
    out.extend_from_slice(&buffer[..size]);
    Some(size)
}

#[inline(always)]
fn encode_symbol(
    table: &FseEncoder,
    state: &mut crate::zstd::fse::EncodeState,
    symbol: usize,
    w: &mut SliceWriter,
) {
    let (delta_bits, delta_find) = table.transform_of(symbol);
    let nbits_out = (state.value + delta_bits) >> 16;
    w.add(u64::from(state.value), nbits_out);
    let index = (state.value >> nbits_out) as i32 + delta_find;
    state.value = table.state_at(index as usize);
}

/// Encodes a block's literals and sequences. Returns `None` when the result would not be
/// smaller than the raw block (by the reference's margin).
pub fn compress_seqstore(
    seqs: &[SeqDef],
    lits: &[u8],
    prev: &Entropy,
    next: &mut Entropy,
    strategy: Strategy,
    block_size: usize,
    out: &mut Vec<u8>,
) -> Option<usize> {
    let start = out.len();
    let nb_seq = seqs.len();
    let suspect = nb_seq == 0 || lits.len() / nb_seq >= 20;
    compress_literals(out, lits, &prev.huf, &mut next.huf, strategy, suspect);
    if nb_seq < 128 {
        out.push(nb_seq as u8);
    } else if nb_seq < 0x7F00 {
        out.push(((nb_seq >> 8) + 0x80) as u8);
        out.push(nb_seq as u8);
    } else {
        out.push(0xFF);
        out.extend_from_slice(&((nb_seq - 0x7F00) as u16).to_le_bytes());
    }
    if nb_seq == 0 {
        next.ll = prev.ll.clone();
        next.of = prev.of.clone();
        next.ml = prev.ml.clone();
    } else {
        let mut ll_codes = Vec::with_capacity(nb_seq);
        let mut of_codes = Vec::with_capacity(nb_seq);
        let mut ml_codes = Vec::with_capacity(nb_seq);
        for seq in seqs {
            ll_codes.push(ll_code(seq.lit_len));
            of_codes.push(highbit32(seq.off_base) as u8);
            ml_codes.push(ml_code(seq.ml_base));
        }
        let mode_at = out.len();
        out.push(0);
        let mut last_count_size = 0;
        let ll_plan = StreamPlan {
            which: 0,
            codes: &ll_codes,
            max_symbol_limit: MAX_LL,
            fse_log: LL_FSE_LOG,
            default_norm: &LL_DEFAULT_NORM,
            default_log: LL_DEFAULT_LOG,
            default_max: MAX_LL,
        };
        let (ll_mode, ll_enc) = build_stream(
            &ll_plan,
            &prev.ll,
            &mut next.ll,
            nb_seq,
            strategy,
            out,
            &mut last_count_size,
        );
        let of_plan = StreamPlan {
            which: 1,
            codes: &of_codes,
            max_symbol_limit: MAX_OFF,
            fse_log: OFF_FSE_LOG,
            default_norm: &OF_DEFAULT_NORM,
            default_log: OF_DEFAULT_LOG,
            default_max: DEFAULT_MAX_OFF,
        };
        let (of_mode, of_enc) = build_stream(
            &of_plan,
            &prev.of,
            &mut next.of,
            nb_seq,
            strategy,
            out,
            &mut last_count_size,
        );
        let ml_plan = StreamPlan {
            which: 2,
            codes: &ml_codes,
            max_symbol_limit: MAX_ML,
            fse_log: ML_FSE_LOG,
            default_norm: &ML_DEFAULT_NORM,
            default_log: ML_DEFAULT_LOG,
            default_max: MAX_ML,
        };
        let (ml_mode, ml_enc) = build_stream(
            &ml_plan,
            &prev.ml,
            &mut next.ml,
            nb_seq,
            strategy,
            out,
            &mut last_count_size,
        );
        // The count size of the last compressed table, as the reference tracks it.
        let last_is_compressed = [ll_mode, of_mode, ml_mode]
            .iter()
            .rposition(|&mode| mode == Mode::Compressed);
        if last_is_compressed.is_none() {
            last_count_size = 0;
        }
        out[mode_at] = ((ll_mode as u8) << 6) + ((of_mode as u8) << 4) + ((ml_mode as u8) << 2);
        let limit = block_size;
        let produced = encode_sequences(
            out,
            &SeqCodes {
                seqs,
                ll_codes: &ll_codes,
                of_codes: &of_codes,
                ml_codes: &ml_codes,
                ll: &ll_enc,
                of: &of_enc,
                ml: &ml_enc,
            },
            limit,
        );
        let Some(bitstream) = produced else {
            out.truncate(start);
            return None;
        };
        if last_count_size != 0 && last_count_size + bitstream < 4 {
            out.truncate(start);
            return None;
        }
    }
    let size = out.len() - start;
    let max_c_size = block_size - min_gain(block_size, strategy).min(block_size);
    if size >= max_c_size {
        out.truncate(start);
        return None;
    }
    Some(size)
}

pub const MIN_BLOCK_FOR_COMPRESSION: usize = MIN_CBLOCK_SIZE + 3 + 1 + 1;

// ---------------------------------------------------------------------------------------------
// Size estimates, for the post-parse block splitter

/// The literals' encoding type and the table description size the reference's statistics pass
/// settles on (a lighter pass than the one that writes the block).
fn estimate_literals(lits: &[u8], prev: &HufState, strategy: Strategy) -> Option<usize> {
    let size = lits.len();
    let header = 3 + usize::from(size >= 1024) + usize::from(size >= 16384);
    let min_lit_size = if prev.repeat == Repeat::Valid { 6 } else { 63 };
    if size <= min_lit_size {
        return Some(size);
    }
    let mut counts = [0u32; 256];
    let (largest, max_symbol) = count_bytes(lits, &mut counts);
    if largest as usize == size {
        return Some(1);
    }
    if largest as usize <= (size >> 7) + 4 {
        return Some(size);
    }
    let mut repeat = prev.repeat;
    if repeat == Repeat::Check && !prev.table.covers(&counts, max_symbol) {
        repeat = Repeat::None;
    }
    let huf_log = optimal_huf_log(
        LIT_HUF_LOG,
        size,
        max_symbol,
        &counts,
        strategy >= Strategy::BtUltra,
    );
    let table = build_huf_table(&counts, max_symbol, huf_log)?;
    let new_size = table.estimate_size(&counts, max_symbol);
    let description = table.write()?.len();
    let multi_stream = if size >= 256 { 6 } else { 0 };
    if repeat != Repeat::None {
        let old_size = prev.table.estimate_size(&counts, max_symbol);
        if old_size < size && (old_size <= description + new_size || description + 12 >= size) {
            return Some(old_size + multi_stream + header);
        }
    }
    if new_size + description >= size {
        return Some(size);
    }
    Some(new_size + description + multi_stream + header)
}

#[allow(clippy::too_many_arguments)]
fn estimate_stream(
    mode: Mode,
    codes: &[u8],
    encoder: &FseEncoder,
    extra_bits: Option<&[u8]>,
    default_norm: &[i16],
    default_log: u32,
) -> usize {
    let mut count = [0u32; 53];
    let mut max = 0usize;
    for &code in codes {
        count[code as usize] += 1;
        max = max.max(code as usize);
    }
    let mut bits = match mode {
        Mode::Basic => cross_entropy_cost(default_norm, default_log, &count, max),
        Mode::Rle => 0,
        _ => match encoder.cost_of(&count, max) {
            Some(cost) => cost,
            None => return codes.len() * 10,
        },
    };
    for &code in codes {
        bits += match extra_bits {
            Some(table) => usize::from(table[code as usize]),
            None => usize::from(code),
        };
    }
    bits >> 3
}

/// The reference's estimate of what `seqs` and `lits` would compress to as one block, with the
/// tables chosen for them alone. `None` when it cannot be estimated.
pub fn estimate_block_size(
    seqs: &[SeqDef],
    lits: &[u8],
    prev: &Entropy,
    strategy: Strategy,
) -> Option<usize> {
    let literals = estimate_literals(lits, &prev.huf, strategy)?;
    let nb_seq = seqs.len();
    let mut ll_codes = Vec::with_capacity(nb_seq);
    let mut of_codes = Vec::with_capacity(nb_seq);
    let mut ml_codes = Vec::with_capacity(nb_seq);
    for seq in seqs {
        ll_codes.push(ll_code(seq.lit_len));
        of_codes.push(highbit32(seq.off_base) as u8);
        ml_codes.push(ml_code(seq.ml_base));
    }
    let mut next = Entropy::new();
    let mut header = Vec::new();
    let mut last_count_size = 0;
    let (ll_mode, ll_enc) = build_stream(
        &StreamPlan {
            which: 0,
            codes: &ll_codes,
            max_symbol_limit: MAX_LL,
            fse_log: LL_FSE_LOG,
            default_norm: &LL_DEFAULT_NORM,
            default_log: LL_DEFAULT_LOG,
            default_max: MAX_LL,
        },
        &prev.ll,
        &mut next.ll,
        nb_seq,
        strategy,
        &mut header,
        &mut last_count_size,
    );
    let (of_mode, of_enc) = build_stream(
        &StreamPlan {
            which: 1,
            codes: &of_codes,
            max_symbol_limit: MAX_OFF,
            fse_log: OFF_FSE_LOG,
            default_norm: &OF_DEFAULT_NORM,
            default_log: OF_DEFAULT_LOG,
            default_max: DEFAULT_MAX_OFF,
        },
        &prev.of,
        &mut next.of,
        nb_seq,
        strategy,
        &mut header,
        &mut last_count_size,
    );
    let (ml_mode, ml_enc) = build_stream(
        &StreamPlan {
            which: 2,
            codes: &ml_codes,
            max_symbol_limit: MAX_ML,
            fse_log: ML_FSE_LOG,
            default_norm: &ML_DEFAULT_NORM,
            default_log: ML_DEFAULT_LOG,
            default_max: MAX_ML,
        },
        &prev.ml,
        &mut next.ml,
        nb_seq,
        strategy,
        &mut header,
        &mut last_count_size,
    );
    let sequences = estimate_stream(
        of_mode,
        &of_codes,
        &of_enc,
        None,
        &OF_DEFAULT_NORM,
        OF_DEFAULT_LOG,
    ) + estimate_stream(
        ll_mode,
        &ll_codes,
        &ll_enc,
        Some(&LL_BITS),
        &LL_DEFAULT_NORM,
        LL_DEFAULT_LOG,
    ) + estimate_stream(
        ml_mode,
        &ml_codes,
        &ml_enc,
        Some(&ML_BITS),
        &ML_DEFAULT_NORM,
        ML_DEFAULT_LOG,
    ) + header.len()
        + 2
        + usize::from(nb_seq >= 128)
        + usize::from(nb_seq >= 0x7F00);
    Some(literals + sequences + 3)
}
