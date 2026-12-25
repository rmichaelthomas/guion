//! Kernels the frames package leans on (artifact format 114): the row a forward or backward
//! fill copies from, ranks, running maxima, minima and products, per-group medians and distinct
//! counts, the 64-bit row-hash mixer, and a hash join over raw key arrays. Each gives exactly
//! what the package's Guion code gave for the same input; the package keeps that code in its
//! tests and compares the two on random data.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use guion_model::{ArrayFunction, ArrayValue, ElementType, Value};

use crate::array::{ArrayError, Charge, Element};
use crate::array_compute::{
    array_arg, array_bytes, collect_chunks, element_error, element_key, error, finish, group_codes,
    group_count, hold, i64_items, int_arg, radix_argsort_stable, rank1, KeyMap, Numeric, NONFINITE,
    RADIX_MIN_LEN,
};
use crate::parallel::threads_for_elements;

fn bool_items<'a>(array: &'a ArrayValue, name: &str) -> Result<&'a [bool], ArrayError> {
    let array = rank1(array, name)?;
    match &array.data {
        guion_model::ArrayData::Bool(items) => Ok(items),
        _ => error("R_TYPE_INVALID", format!("{name} needs an Array[bool]")),
    }
}

fn f64_items<'a>(array: &'a ArrayValue, name: &str) -> Result<&'a [f64], ArrayError> {
    let array = rank1(array, name)?;
    match &array.data {
        guion_model::ArrayData::F64(items) => Ok(items),
        _ => error("R_TYPE_INVALID", format!("{name} needs an Array[f64]")),
    }
}

// ---- ffill and bfill -------------------------------------------------------------------------

/// For each row the row to copy: itself when present, else the last (forward) or next (backward)
/// present row within `limit` rows (`limit` below 1: no limit) and `area` (1: only between
/// present rows; 2: only beyond the first and last; 0: anywhere); -1 where nothing fills it.
pub(crate) fn fill_index(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    let name = function.static_guest_name();
    let valid = bool_items(array_arg(args, 0)?, name)?;
    let limit = int_arg(args, 1)?;
    let area = int_arg(args, 2)?;
    if !(0..=2).contains(&area) {
        return error(
            "R_ARRAY_ARGUMENT",
            format!("{name} needs an area of 0, 1 or 2, got {area}"),
        );
    }
    let n = valid.len();
    charge(array_bytes(ElementType::I64, 1, n))?;
    let first = valid
        .iter()
        .position(|present| *present)
        .map_or(-1, |at| at as i64);
    let last = valid
        .iter()
        .rposition(|present| *present)
        .map_or(-1, |at| at as i64);
    let cap = if limit >= 1 { limit } else { n as i128 + 1 };
    let forward = function == ArrayFunction::FfillIndex;
    let mut out = vec![-1i64; n];
    // Fills the rows from `base`, coming from the present row `source` (or none) with `run`
    // missing rows between them.
    let fill = |base: usize, part: &mut [i64], mut source: i64, mut run: i128| {
        let len = part.len();
        for step in 0..len {
            let inside = if forward { step } else { len - 1 - step };
            let at = base + inside;
            if valid[at] {
                source = at as i64;
                run = 0;
                part[inside] = source;
            } else {
                run += 1;
                let position = at as i64;
                let mut allowed = source >= 0 && run <= cap;
                if allowed && area == 1 {
                    allowed = position > first && position < last;
                } else if allowed && area == 2 {
                    allowed = position < first || position > last;
                }
                part[inside] = if allowed { source } else { -1 };
            }
        }
    };
    let threads = crate::parallel::threads_for_elements(n);
    if threads <= 1 {
        fill(0, &mut out, -1, 0);
    } else {
        // Each part starts from what the rows before it (after it, filling backward) left:
        // found in one pass over the parts in the direction of the fill.
        let size = n.div_ceil(threads * 4).max(1);
        let mut parts: Vec<_> = out.chunks_mut(size).enumerate().collect();
        if !forward {
            parts.reverse();
        }
        let (mut source, mut run) = (-1i64, 0i128);
        let mut queued = Vec::with_capacity(parts.len());
        for (index, part) in parts {
            let base = index * size;
            let rows = &valid[base..base + part.len()];
            let len = rows.len();
            queued.push((base, part, source, run));
            let present = if forward {
                rows.iter().rposition(|present| *present)
            } else {
                rows.iter().position(|present| *present)
            };
            match present {
                Some(found) => {
                    source = (base + found) as i64;
                    run = if forward { len - 1 - found } else { found } as i128;
                }
                None => run += len as i128,
            }
        }
        let queue = std::sync::Mutex::new(queued.into_iter());
        crate::parallel::run_on_pool(threads, &|| loop {
            let next = queue.lock().unwrap_or_else(|held| held.into_inner()).next();
            let Some((base, part, source, run)) = next else {
                return;
            };
            fill(base, part, source, run);
        });
    }
    finish(vec![n], out)
}

// ---- rank ------------------------------------------------------------------------------------

/// The stable order of `keys` (equal keys keep their position), as `array_argsort` gives it.
fn argsort_f64(
    keys: &[f64],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Vec<i64>, ArrayError> {
    if keys.len() >= RADIX_MIN_LEN {
        return radix_argsort_stable(keys, charge, held);
    }
    hold(charge, held, keys.len().saturating_mul(8))?;
    let mut indices: Vec<usize> = (0..keys.len()).collect();
    indices.sort_by(|a, b| keys[*a].partial_cmp(&keys[*b]).expect("finite elements"));
    charge(array_bytes(ElementType::I64, 1, keys.len()))?;
    Ok(indices.into_iter().map(|index| index as i64).collect())
}

/// `rank_values` of the frames package without `pct`: the rank of each value among the present
/// ones. The mode is `method + 5 * na_option + 15 * descending`: `method` is 0 average, 1 min,
/// 2 max, 3 first, 4 dense; `na_option` is 0 keep (a missing value is ranked after the present
/// ones, and the caller masks it), 1 top, 2 bottom; `descending` is 1 to rank the largest 1.
pub(crate) fn rank(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_rank";
    let values = f64_items(array_arg(args, 0)?, name)?;
    let valid = bool_items(array_arg(args, 1)?, name)?;
    let mode = int_arg(args, 2)?;
    if !(0..30).contains(&mode) {
        return error(
            "R_ARRAY_ARGUMENT",
            format!("{name} needs a mode from 0 to 29, got {mode}"),
        );
    }
    let method = mode % 5;
    let na_option = (mode / 5) % 3;
    let ascending = mode < 15;
    if values.len() != valid.len() {
        return error(
            "R_ARRAY_SHAPE",
            format!(
                "{name} needs one flag per value, got {} values and {} flags",
                values.len(),
                valid.len()
            ),
        );
    }
    let count = values.len();
    hold(charge, held, count.saturating_mul(24))?;
    // The group of each row: present rows 1, missing rows 0 (top) or 2.
    let group_of = |present: bool| -> u8 {
        if present {
            1
        } else if na_option == 1 {
            0
        } else {
            2
        }
    };
    let key_of = |at: usize| -> f64 {
        let key = if valid[at] { values[at] } else { 0.0 };
        if ascending {
            key
        } else {
            -key
        }
    };
    // Rows by group (present rows are then put in key order), ties by position.
    let mut before: Vec<i64> = Vec::new();
    let mut present: Vec<i64> = Vec::with_capacity(count);
    let mut after: Vec<i64> = Vec::new();
    #[allow(clippy::needless_range_loop)]
    for at in 0..count {
        match group_of(valid[at]) {
            0 => before.push(at as i64),
            1 => present.push(at as i64),
            _ => after.push(at as i64),
        }
    }
    let present_keys: Vec<f64> = present.iter().map(|at| key_of(*at as usize)).collect();
    let by_key = argsort_f64(&present_keys, charge, held)?;
    let mut order: Vec<i64> = Vec::with_capacity(count);
    order.extend(&before);
    order.extend(by_key.iter().map(|position| present[*position as usize]));
    order.extend(&after);
    drop(present);
    charge(array_bytes(ElementType::F64, 1, count))?;
    let mut ranks = vec![0.0f64; count];
    let ordered_group = |position: usize| -> u8 { group_of(valid[order[position] as usize]) };
    let ordered_key = |position: usize| -> f64 { key_of(order[position] as usize) };
    let mut start = 0usize;
    let mut dense = 0i64;
    while start < count {
        let group = ordered_group(start);
        let mut end = start;
        while end + 1 < count
            && ordered_group(end + 1) == group
            && (group != 1 || ordered_key(end + 1) == ordered_key(start))
        {
            end += 1;
        }
        if na_option != 0 || group == 1 {
            dense += 1;
        }
        for at_run in start..=end {
            let rank = match method {
                0 => (start + end + 2) as f64 / 2.0,
                1 => (start + 1) as f64,
                2 => (end + 1) as f64,
                3 => (at_run + 1) as f64,
                _ => dense as f64,
            };
            ranks[order[at_run] as usize] = rank;
        }
        start = end + 1;
    }
    finish(vec![count], ranks)
}

// ---- running extremes and products ---------------------------------------------------------

pub(crate) fn cumulative<T: Numeric>(
    function: ArrayFunction,
    args: &[Value],
    charge: &mut Charge<'_>,
) -> Result<Value, ArrayError> {
    let name = function.static_guest_name();
    let array = rank1(array_arg(args, 0)?, name)?;
    let items = T::items(&array.data);
    charge(array_bytes(T::TYPE, 1, items.len()))?;
    let mut out: Vec<T> = Vec::with_capacity(items.len());
    match function {
        ArrayFunction::Cummax | ArrayFunction::Cummin => {
            let largest = function == ArrayFunction::Cummax;
            let mut best: Option<T> = None;
            for item in items {
                let next = match best {
                    Some(held) if largest && *item < held => held,
                    Some(held) if !largest && *item > held => held,
                    _ => *item,
                };
                best = Some(next);
                out.push(next);
            }
        }
        _ => {
            let mut running = T::from_int(1).expect("1 fits every numeric element type");
            for (index, item) in items.iter().enumerate() {
                running = running
                    .mul(*item)
                    .map_err(|code| element_error(code, name, T::TYPE, index))?;
                out.push(running);
            }
        }
    }
    finish(vec![items.len()], out)
}

// ---- per-group median and distinct count ---------------------------------------------------

fn same_length(name: &str, values: usize, codes: usize) -> Result<(), ArrayError> {
    if values != codes {
        return error(
            "R_ARRAY_SHAPE",
            format!("{name} needs one code per value, got {values} values and {codes} codes"),
        );
    }
    Ok(())
}

/// The median of each group's values (the mean of the two middle values for an even count); a
/// group with no value gives 0.0.
pub(crate) fn group_median(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_group_median";
    let values = f64_items(array_arg(args, 0)?, name)?;
    let codes = i64_items(array_arg(args, 1)?, name)?;
    let groups = group_count(args, 2, name)?;
    same_length(name, values.len(), codes.len())?;
    group_codes(codes, groups, name)?;
    hold(
        charge,
        held,
        values.len().saturating_mul(8) + groups.saturating_mul(16),
    )?;
    charge(array_bytes(ElementType::F64, 1, groups))?;
    let mut starts = vec![0usize; groups + 1];
    for code in codes {
        starts[*code as usize + 1] += 1;
    }
    for group in 0..groups {
        starts[group + 1] += starts[group];
    }
    let mut fill = starts.clone();
    let mut grouped = vec![0.0f64; values.len()];
    for (value, code) in values.iter().zip(codes) {
        let slot = &mut fill[*code as usize];
        grouped[*slot] = *value;
        *slot += 1;
    }
    let mut out = vec![0.0f64; groups];
    for group in 0..groups {
        let slice = &mut grouped[starts[group]..starts[group + 1]];
        let size = slice.len();
        if size == 0 {
            continue;
        }
        let (high_at, low_at) = (size / 2, (size - 1) / 2);
        let by_value = |a: &f64, b: &f64| a.partial_cmp(b).expect("finite elements");
        slice.select_nth_unstable_by(high_at, by_value);
        let high = slice[high_at];
        let low = if low_at == high_at {
            high
        } else {
            slice[..high_at]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let sum = low + high;
        if !sum.is_finite() {
            return error(NONFINITE, format!("{name} is not finite at group {group}"));
        }
        out[group] = sum / 2.0 + 0.0;
    }
    finish(vec![groups], out)
}

/// How many distinct values each group has.
pub(crate) fn group_nunique<T: Element>(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_group_nunique";
    let source = rank1(array_arg(args, 0)?, name)?;
    let values = T::items(&source.data);
    let codes = i64_items(array_arg(args, 1)?, name)?;
    let groups = group_count(args, 2, name)?;
    same_length(name, values.len(), codes.len())?;
    group_codes(codes, groups, name)?;
    charge(array_bytes(ElementType::I64, 1, groups))?;
    let mut seen: KeyMap<(i64, i128), ()> = KeyMap::default();
    let mut counts = vec![0i64; groups];
    for (value, code) in values.iter().zip(codes) {
        let before = seen.len();
        if seen.len() == seen.capacity() {
            hold(charge, held, 64 + seen.len().saturating_mul(32))?;
        }
        seen.insert((*code, element_key(*value)), ());
        if seen.len() > before {
            counts[*code as usize] += 1;
        }
    }
    finish(vec![groups], counts)
}

// ---- the row-hash mixer --------------------------------------------------------------------

/// pandas' integer mixer (a splitmix64 finalizer) over each value read as an unsigned integer
/// of `bits` bits (8, 16, 32 or 64), the result read as signed.
pub(crate) fn hash_mix(args: &[Value], charge: &mut Charge<'_>) -> Result<Value, ArrayError> {
    let name = "array_hash_mix";
    let values = i64_items(array_arg(args, 0)?, name)?;
    let bits = int_arg(args, 1)?;
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return error(
            "R_ARRAY_ARGUMENT",
            format!("{name} needs a width of 8, 16, 32 or 64 bits, got {bits}"),
        );
    }
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    charge(array_bytes(ElementType::I64, 1, values.len()))?;
    let out = collect_chunks::<i64, ArrayError>(
        values.len(),
        threads_for_elements(values.len()),
        |offset, chunk| {
            for (slot, value) in chunk.iter_mut().zip(&values[offset..]) {
                let mut v = (*value as u64) & mask;
                v ^= v >> 30;
                v = v.wrapping_mul(13787848793156543929);
                v ^= v >> 27;
                v = v.wrapping_mul(10723151780598845931);
                v ^= v >> 31;
                slot.write(v as i64);
            }
            Ok(())
        },
    )?;
    finish(vec![values.len()], out)
}

// ---- hash join over raw keys ---------------------------------------------------------------

const EMPTY: u32 = u32::MAX;

/// An open-addressing table from a 64-bit key to the slot of its first occurrence.
struct SlotTable {
    keys: Vec<u64>,
    slots: Vec<u32>,
    mask: usize,
    len: usize,
}

fn spread(key: u64) -> usize {
    let mixed = (key ^ (key >> 32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed ^ (mixed >> 29)) as usize
}

impl SlotTable {
    fn with_capacity(rows: usize) -> Self {
        let size = (rows.max(8) * 2).next_power_of_two();
        SlotTable {
            keys: vec![0; size],
            slots: vec![EMPTY; size],
            mask: size - 1,
            len: 0,
        }
    }

    fn find(&self, key: u64) -> u32 {
        let mut at = spread(key) & self.mask;
        loop {
            let slot = self.slots[at];
            if slot == EMPTY {
                return EMPTY;
            }
            if self.keys[at] == key {
                return slot;
            }
            at = (at + 1) & self.mask;
        }
    }

    fn slot_for(&mut self, key: u64) -> (u32, bool) {
        let mut at = spread(key) & self.mask;
        loop {
            let slot = self.slots[at];
            if slot == EMPTY {
                let made = self.len as u32;
                self.keys[at] = key;
                self.slots[at] = made;
                self.len += 1;
                return (made, true);
            }
            if self.keys[at] == key {
                return (slot, false);
            }
            at = (at + 1) & self.mask;
        }
    }
}

/// The join key of each row as 64 bits: integers by value, floats by value with `-0.0` equal to
/// `0.0`.
fn join_keys<T: Element>(items: &[T]) -> Vec<u64> {
    items
        .iter()
        .map(|item| match item.to_int() {
            Some(int) => int as u64,
            None => (item.to_f64() + 0.0).to_bits(),
        })
        .collect()
}

/// A side of the join: the key of each row as 64 bits.
struct Side {
    keys: Vec<u64>,
}

/// The join of `drive` rows (in order) against `build`: for each drive row the build rows
/// holding its key, in build order; a drive row with none is `(row, -1)` when `keep_unmatched`.
struct Joined {
    drive_rows: Vec<i64>,
    build_rows: Vec<i64>,
    /// For each build row, the slot of its key.
    build_slot: Vec<u32>,
    /// For each slot, whether some drive row matched it.
    reached: Vec<bool>,
}

fn join_sides(
    drive: &Side,
    build: &Side,
    keep_unmatched: bool,
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Joined, ArrayError> {
    let build_rows = build.keys.len();
    // Per build row: its slot (4) and its place in the grouped rows (4); per slot: a count, a
    // start and a fill cursor (24) and a table entry (about 24); per drive row: its slot (4).
    hold(charge, held, build_rows.saturating_mul(64))?;
    hold(charge, held, drive.keys.len().saturating_mul(4))?;
    let mut table = SlotTable::with_capacity(build_rows);
    let mut build_slot = Vec::with_capacity(build_rows);
    let mut counts: Vec<u32> = Vec::new();
    for key in &build.keys {
        let (slot, fresh) = table.slot_for(*key);
        if fresh {
            counts.push(0);
        }
        counts[slot as usize] += 1;
        build_slot.push(slot);
    }
    let slots = counts.len();
    let mut starts = Vec::with_capacity(slots + 1);
    let mut total = 0usize;
    for count in &counts {
        starts.push(total);
        total += *count as usize;
    }
    starts.push(total);
    let mut fill = starts.clone();
    let mut grouped = vec![0u32; total];
    for (row, slot) in build_slot.iter().enumerate() {
        grouped[fill[*slot as usize]] = row as u32;
        fill[*slot as usize] += 1;
    }
    drop(fill);
    // The probe reads the finished table only, so large drives are split across threads.
    let drive_slot = collect_chunks::<u32, ArrayError>(
        drive.keys.len(),
        threads_for_elements(drive.keys.len()),
        |offset, chunk| {
            for (slot, key) in chunk.iter_mut().zip(&drive.keys[offset..]) {
                slot.write(table.find(*key));
            }
            Ok(())
        },
    )?;
    let mut reached = vec![false; slots];
    let mut pairs = 0usize;
    // Every drive row finding exactly one build row (a lookup into a table of unique keys) is
    // by far the commonest join, and its pairs need no counting pass.
    let mut one_each = true;
    for slot in &drive_slot {
        let found = if *slot == EMPTY {
            0
        } else {
            reached[*slot as usize] = true;
            counts[*slot as usize] as usize
        };
        one_each &= found == 1;
        pairs = pairs
            .checked_add(if found == 0 && keep_unmatched {
                1
            } else {
                found
            })
            .ok_or_else(|| {
                (
                    "R_ARRAY_SHAPE",
                    "array_merge_index: the join has too many rows".to_string(),
                )
            })?;
    }
    charge(pairs.saturating_mul(16).saturating_add(64))?;
    if one_each {
        let rows = drive_slot.len();
        let out_drive = collect_chunks::<i64, ArrayError>(
            rows,
            threads_for_elements(rows),
            |offset, chunk| {
                for (at, slot) in chunk.iter_mut().enumerate() {
                    slot.write((offset + at) as i64);
                }
                Ok(())
            },
        )?;
        let out_build = collect_chunks::<i64, ArrayError>(
            rows,
            threads_for_elements(rows),
            |offset, chunk| {
                for (slot, found) in chunk.iter_mut().zip(&drive_slot[offset..]) {
                    slot.write(i64::from(grouped[starts[*found as usize]]));
                }
                Ok(())
            },
        )?;
        return Ok(Joined {
            drive_rows: out_drive,
            build_rows: out_build,
            build_slot,
            reached,
        });
    }
    let mut out_drive = Vec::with_capacity(pairs);
    let mut out_build = Vec::with_capacity(pairs);
    for (row, slot) in drive_slot.iter().enumerate() {
        if *slot != EMPTY {
            let from = starts[*slot as usize];
            let to = starts[*slot as usize + 1];
            for matched in &grouped[from..to] {
                out_drive.push(row as i64);
                out_build.push(i64::from(*matched));
            }
        } else if keep_unmatched {
            out_drive.push(row as i64);
            out_build.push(-1);
        }
    }
    Ok(Joined {
        drive_rows: out_drive,
        build_rows: out_build,
        build_slot,
        reached,
    })
}

/// The row pairs of a merge on one key with no missing values: `left` positions then `right`
/// positions (-1 where a side has no row), in the order of `pair_rows` of the frames package.
/// The mode is 0 inner, 1 left, 2 right or 3 outer.
pub(crate) fn merge_index<T: Element>(
    args: &[Value],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Value, ArrayError> {
    let name = "array_merge_index";
    let left_array = rank1(array_arg(args, 0)?, name)?;
    let right_array = rank1(array_arg(args, 1)?, name)?;
    let left_items = T::items(&left_array.data);
    let right_items = T::items(&right_array.data);
    let mode = int_arg(args, 2)?;
    if !(0..4).contains(&mode) {
        return error(
            "R_ARRAY_ARGUMENT",
            format!("{name} needs a mode from 0 to 3, got {mode}"),
        );
    }
    hold(
        charge,
        held,
        (left_items.len() + right_items.len()).saturating_mul(8),
    )?;
    let left = Side {
        keys: join_keys(left_items),
    };
    let right = Side {
        keys: join_keys(right_items),
    };
    let (left_out, right_out) = if mode == 2 {
        // Every right row, with its left matches in left order.
        let joined = join_sides(&right, &left, true, charge, held)?;
        (joined.build_rows, joined.drive_rows)
    } else {
        let joined = join_sides(&left, &right, mode != 0, charge, held)?;
        let (mut left_out, mut right_out) = (joined.drive_rows, joined.build_rows);
        if mode == 3 {
            // The right rows no left row reached, after the rest, in right order.
            for (row, slot) in joined.build_slot.iter().enumerate() {
                if !joined.reached[*slot as usize] {
                    left_out.push(-1);
                    right_out.push(row as i64);
                }
            }
        }
        (left_out, right_out)
    };
    let pairs = left_out.len();
    charge(array_bytes(ElementType::I64, 1, pairs * 2))?;
    let mut out = left_out;
    out.extend(right_out);
    finish(vec![pairs * 2], out)
}

// ---- a faster factorize --------------------------------------------------------------------

const PARALLEL_FACTORIZE_MIN_ROWS: usize = 1 << 18;
const FACTORIZE_PARTITIONS: usize = 16;

/// The 64 bits an element is grouped by: integers by value, floats by value with `-0.0` equal
/// to `0.0`.
fn group_key<T: Element>(item: T) -> u64 {
    match item.to_int() {
        Some(int) => int as u64,
        None => (item.to_f64() + 0.0).to_bits(),
    }
}

/// Whether more than a quarter of an even sample of 4,096 elements are distinct.
fn many_distinct<T: Element>(items: &[T]) -> bool {
    const SAMPLE: usize = 4096;
    let step = (items.len() / SAMPLE).max(1);
    let mut seen: Vec<u64> = items
        .iter()
        .step_by(step)
        .take(SAMPLE)
        .map(|item| group_key(*item))
        .collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len() > SAMPLE / 4
}

/// `factorize_keys` with the keys split by hash into partitions, each with a table of its own
/// on a thread of the pool. A partition records for each of its rows the first row holding the
/// same key; one pass over those then numbers the keys in order of first appearance, so the
/// codes are those of the one-table loop.
fn factorize_partitioned<T: Element>(
    items: &[T],
    threads: usize,
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Vec<i64>, ArrayError> {
    let mut keys: Vec<u64> = vec![0; items.len()];
    crate::parallel::for_each_chunk_mut::<u64, ()>(&mut keys, threads, |offset, chunk| {
        for (slot, item) in chunk.iter_mut().zip(&items[offset..]) {
            *slot = group_key(*item);
        }
        Ok(())
    })
    .expect("keys cannot fail");
    let first: Vec<AtomicU32> = std::iter::repeat_with(|| AtomicU32::new(0))
        .take(items.len())
        .collect();
    let next = AtomicUsize::new(0);
    crate::parallel::run_on_pool(threads, &|| loop {
        let partition = next.fetch_add(1, Ordering::Relaxed);
        if partition >= FACTORIZE_PARTITIONS {
            return;
        }
        let mut table = FirstRows::new();
        for (row, key) in keys.iter().enumerate() {
            let hash = spread(*key);
            // The partition comes from the top bits of the hash, the slot from the low ones.
            if hash >> (usize::BITS - FACTORIZE_PARTITIONS.trailing_zeros()) == partition {
                first[row].store(table.first_row(*key, hash, row as u32), Ordering::Relaxed);
            }
        }
    });
    drop(keys);
    let mut out: Vec<i64> = Vec::with_capacity(items.len());
    let mut distinct = 0i64;
    for (row, found) in first.iter().enumerate() {
        let found = found.load(Ordering::Relaxed) as usize;
        if found == row {
            out.push(distinct);
            distinct += 1;
        } else {
            out.push(out[found]);
        }
    }
    // The same charge for the table as the one-table loop makes.
    hold(charge, held, (distinct as usize).div_ceil(4096) * 4096 * 48)?;
    Ok(out)
}

/// An open-addressing table from a key to the first row that holds it, the key and row side by
/// side so that a probe reads one cache line.
struct FirstRows {
    slots: Vec<(u64, u32)>,
    len: usize,
}

impl FirstRows {
    fn new() -> Self {
        FirstRows {
            slots: vec![(0, EMPTY); 1024],
            len: 0,
        }
    }

    fn first_row(&mut self, key: u64, hash: usize, row: u32) -> u32 {
        let mask = self.slots.len() - 1;
        let mut at = hash & mask;
        loop {
            let (held, first) = self.slots[at];
            if first == EMPTY {
                self.slots[at] = (key, row);
                self.len += 1;
                if self.len * 2 > mask {
                    self.grow();
                }
                return row;
            }
            if held == key {
                return first;
            }
            at = (at + 1) & mask;
        }
    }

    fn grow(&mut self) {
        let size = self.slots.len() * 2;
        let old = std::mem::replace(&mut self.slots, vec![(0, EMPTY); size]);
        for (key, row) in old {
            if row != EMPTY {
                let mut at = spread(key) & (size - 1);
                while self.slots[at].1 != EMPTY {
                    at = (at + 1) & (size - 1);
                }
                self.slots[at] = (key, row);
            }
        }
    }
}

/// The code of each element in order of first appearance; floats equal by value with `-0.0`
/// equal to `0.0`. Charges the table in blocks as keys are added.
pub(crate) fn factorize_keys<T: Element>(
    items: &[T],
    charge: &mut Charge<'_>,
    held: &mut usize,
) -> Result<Vec<i64>, ArrayError> {
    let threads = crate::parallel::threads_for_elements(items.len()).min(FACTORIZE_PARTITIONS);
    // Partitioning pays when the table is too large for the cache: many distinct keys among
    // many rows. The transient arrays it needs are charged first; a run without the room for
    // them takes the one-table loop below.
    if threads > 1
        && items.len() >= PARALLEL_FACTORIZE_MIN_ROWS
        && items.len() < EMPTY as usize
        && many_distinct(items)
        && hold(charge, held, items.len().saturating_mul(12)).is_ok()
    {
        return factorize_partitioned(items, threads, charge, held);
    }
    let mut keys: Vec<u64> = vec![0; 1024];
    let mut slots: Vec<u32> = vec![EMPTY; 1024];
    let mut mask = 1023usize;
    let mut distinct = 0usize;
    let mut charged_keys = 0usize;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let key = match item.to_int() {
            Some(int) => int as u64,
            None => (item.to_f64() + 0.0).to_bits(),
        };
        let mut at = spread(key) & mask;
        let code = loop {
            let slot = slots[at];
            if slot == EMPTY {
                if distinct >= charged_keys {
                    // 48 bytes a key, as the table was charged key by key before; the table
                    // doubles at half full, so a block never lets it outgrow its charge.
                    let block = 4096usize;
                    hold(charge, held, block * 48)?;
                    charged_keys += block;
                }
                keys[at] = key;
                slots[at] = distinct as u32;
                distinct += 1;
                if distinct * 2 > mask {
                    let size = (mask + 1) * 2;
                    let mut grown_keys = vec![0u64; size];
                    let mut grown_slots = vec![EMPTY; size];
                    let new_mask = size - 1;
                    for (old_at, slot) in slots.iter().enumerate() {
                        if *slot != EMPTY {
                            let mut to = spread(keys[old_at]) & new_mask;
                            while grown_slots[to] != EMPTY {
                                to = (to + 1) & new_mask;
                            }
                            grown_keys[to] = keys[old_at];
                            grown_slots[to] = *slot;
                        }
                    }
                    keys = grown_keys;
                    slots = grown_slots;
                    mask = new_mask;
                }
                break distinct as i64 - 1;
            }
            if keys[at] == key {
                break i64::from(slot);
            }
            at = (at + 1) & mask;
        };
        out.push(code);
    }
    Ok(out)
}

#[cfg(test)]
mod factorize_tests {
    use super::*;
    use crate::parallel::with_forced_threads;

    fn codes<T: Element>(items: &[T], threads: usize) -> (Vec<i64>, usize) {
        let mut charged = 0usize;
        let mut charge = |bytes: usize| {
            charged += bytes;
            Ok(())
        };
        let mut held = 0;
        let out = with_forced_threads(threads, || factorize_keys(items, &mut charge, &mut held))
            .expect("factorize");
        (out, charged)
    }

    #[test]
    fn partitioned_codes_are_those_of_one_table() {
        let mut state = 7u64;
        for spread_of in [u64::MAX, 100_000, 400_000, 7] {
            let items: Vec<i64> = (0..600_000)
                .map(|_| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    ((state >> 7) % spread_of) as i64
                })
                .collect();
            assert_eq!(codes(&items, 1).0, codes(&items, 8).0);
        }
        let floats: Vec<f64> = (0..600_000)
            .map(|at| match at % 5 {
                0 => 0.0,
                1 => -0.0,
                _ => at as f64 / 3.0,
            })
            .collect();
        assert_eq!(codes(&floats, 1).0, codes(&floats, 8).0);
    }

    #[test]
    fn partitioned_factorize_falls_back_when_its_arrays_do_not_fit() {
        let items: Vec<i64> = (0..600_000).collect();
        let mut held = 0;
        let mut charge = |bytes: usize| {
            if bytes == items.len() * 12 {
                Err(("R_ALLOCATION_LIMIT", "no room".to_string()))
            } else {
                Ok(())
            }
        };
        let out = with_forced_threads(8, || factorize_keys(&items, &mut charge, &mut held))
            .expect("factorize");
        assert_eq!(out, items);
    }
}

#[cfg(test)]
mod fill_index_tests {
    use super::*;

    /// The picks are those of one thread, for every limit, area and direction.
    #[test]
    fn threads_do_not_change_the_fill() {
        let n = 200_003;
        let valid: Vec<bool> = (0..n)
            .map(|row| row > 40 && row % 977 < 3 && !(60_000..150_000).contains(&row))
            .collect();
        let array = Value::Array(guion_model::Shared::new(ArrayValue {
            shape: vec![n],
            data: guion_model::ArrayData::Bool(valid),
        }));
        for function in [ArrayFunction::FfillIndex, ArrayFunction::BfillIndex] {
            for limit in [0i64, 1, 5_000] {
                for area in [0i64, 1, 2] {
                    let args = [
                        array.clone(),
                        Value::Int(guion_model::BigInt::from_i64(limit)),
                        Value::Int(guion_model::BigInt::from_i64(area)),
                    ];
                    let run = |threads| {
                        crate::parallel::with_forced_threads(threads, || {
                            let mut charge = |_: usize| Ok(());
                            fill_index(function, &args, &mut charge).expect("fills")
                        })
                    };
                    assert_eq!(run(1), run(7), "{function:?} {limit} {area}");
                }
            }
        }
    }
}
