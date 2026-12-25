//! `native_packed_text` (Frames function code 65): kernels over a text column held as offsets
//! and bytes, one value after another, with no dictionary. The frames package keeps a column of
//! mostly distinct texts this way. Row `i` is `data[offsets[i]..offsets[i + 1]]`; `present` holds
//! a 0 for a missing row and is empty when no row is missing, and a missing row is empty in
//! every column a kernel makes. Each operation gives what the package's dictionary form gives.

use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

use guion_model::{ArrayData, ArrayValue, RuntimeError, Shared, Span, Value};

use crate::frames_text::{replace_literal, step_slice};
use crate::{AllocationPool, Budget};

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

fn refuse(code: &str, message: impl Into<String>) -> Value {
    Value::ResultErr(Box::new(crate::entropy_error_value(code, message.into())))
}

fn i64_array(items: Vec<i64>) -> Value {
    Value::Array(Shared::new(ArrayValue::vector(ArrayData::I64(items))))
}

fn packed(offsets: Vec<i64>, data: Vec<u8>, ints: Vec<i64>) -> Value {
    Value::ResultOk(Box::new(Value::Record(
        "PackedTexts".into(),
        Shared::new(vec![i64_array(offsets), u8_array(data), i64_array(ints)]),
    )))
}

/// Bytes as an array, which is held by the allocation limit and not by the limit on one
/// `Bytes` value.
fn u8_array(bytes: Vec<u8>) -> Value {
    Value::Array(Shared::new(ArrayValue::vector(ArrayData::U8(bytes))))
}

fn u8_operand(value: &Value, span: Span) -> Result<&[u8], RuntimeError> {
    let Value::Array(array) = value else {
        return Err(invalid("expected Array[u8]", span));
    };
    let ArrayData::U8(items) = &array.data else {
        return Err(invalid("expected Array[u8]", span));
    };
    Ok(items)
}

fn i64_operand(value: &Value, span: Span) -> Result<&[i64], RuntimeError> {
    let Value::Array(array) = value else {
        return Err(invalid("expected Array[i64]", span));
    };
    let ArrayData::I64(items) = &array.data else {
        return Err(invalid("expected Array[i64]", span));
    };
    Ok(items)
}

fn int_of(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        Value::Int(n) => n
            .to_i64()
            .ok_or_else(|| invalid("the integer is out of range", span)),
        _ => Err(invalid("expected Int", span)),
    }
}

/// How many leading rows decide whether a column is mostly distinct.
const SAMPLED_ROWS: usize = 65_536;
const GLANCE_ROWS: usize = 4096;

/// The rows of a packed column, checked.
struct Rows<'a> {
    text: &'a str,
    offsets: &'a [i64],
    present: &'a [i64],
}

impl<'a> Rows<'a> {
    fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    fn get(&self, row: usize) -> &'a str {
        &self.text[self.offsets[row] as usize..self.offsets[row + 1] as usize]
    }

    fn present(&self, row: usize) -> bool {
        self.present.is_empty() || self.present[row] != 0
    }
}

/// Runs `work` on consecutive ranges covering `0..rows`, one a thread, and gives the results in
/// the order of the ranges.
pub(crate) fn in_ranges<T: Send>(
    rows: usize,
    work: impl Fn(std::ops::Range<usize>) -> T + Sync,
) -> Vec<T> {
    let threads = crate::parallel::threads_for_elements(rows).max(1);
    if threads == 1 {
        return vec![work(0..rows)];
    }
    let size = rows.div_ceil(threads).max(1);
    let parts = rows.div_ceil(size);
    let next = AtomicUsize::new(0);
    let done: Vec<Mutex<Option<T>>> = (0..parts).map(|_| Mutex::new(None)).collect();
    crate::parallel::run_on_pool(threads, &|| loop {
        let part = next.fetch_add(1, Ordering::Relaxed);
        if part >= parts {
            return;
        }
        let made = work(part * size..((part + 1) * size).min(rows));
        *done[part].lock().unwrap_or_else(|held| held.into_inner()) = Some(made);
    });
    done.into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|held| held.into_inner())
                .expect("every range is worked")
        })
        .collect()
}

/// The texts a run of rows becomes: the bytes end to end and where each ends.
struct Made {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

/// Puts the runs end to end as offsets and bytes, or `None` when the bytes pass `max`.
fn join_made(parts: Vec<Made>, rows: usize, max: usize) -> Option<(Vec<i64>, Vec<u8>)> {
    let total: usize = parts.iter().map(|part| part.bytes.len()).sum();
    if total > max {
        return None;
    }
    let mut offsets = Vec::with_capacity(rows + 1);
    offsets.push(0i64);
    let mut data = Vec::with_capacity(total);
    for part in parts {
        let base = data.len();
        offsets.extend(part.ends.iter().map(|end| (base + end) as i64));
        data.extend_from_slice(&part.bytes);
    }
    Some((offsets, data))
}

/// A column of `rows` texts, `write` appending each.
fn make_texts(
    rows: usize,
    max: usize,
    write: impl Fn(usize, &mut Vec<u8>, &mut String) + Sync,
) -> Option<(Vec<i64>, Vec<u8>)> {
    let parts = in_ranges(rows, |range| {
        let mut made = Made {
            bytes: Vec::new(),
            ends: Vec::with_capacity(range.len()),
        };
        let mut buffer = String::new();
        for row in range {
            // A column past the limit is refused whole, so no more of it is made.
            if made.bytes.len() <= max {
                write(row, &mut made.bytes, &mut buffer);
            }
            made.ends.push(made.bytes.len());
        }
        made
    });
    join_made(parts, rows, max)
}

fn make_ints(rows: usize, each: impl Fn(usize) -> i64 + Sync) -> Vec<i64> {
    let parts = in_ranges(rows, |range| range.map(&each).collect::<Vec<i64>>());
    let mut out = Vec::with_capacity(rows);
    for part in parts {
        out.extend(part);
    }
    out
}

/// The code of each row by first appearance, and the row each code first appears in. Missing rows
/// take code 0 and name no row.
/// The first row that holds each present row's text (a missing row names itself). The rows are
/// hashed on several threads and the hashes shared out among them by their top bits, so each
/// thread numbers its own texts; nothing is made of a text.
fn first_rows(rows: &Rows<'_>) -> Vec<u32> {
    let count = rows.len();
    let seed = std::collections::hash_map::RandomState::new();
    let parts = in_ranges(count, |range| {
        range
            .map(|row| {
                if rows.present(row) {
                    seed.hash_one(rows.get(row))
                } else {
                    0
                }
            })
            .collect::<Vec<u64>>()
    });
    let mut hashes = Vec::with_capacity(count);
    for part in parts {
        hashes.extend(part);
    }
    let shares = crate::parallel::threads_for_elements(count).clamp(1, 64) as u64;
    let shared: Vec<AtomicU32> = (0..count).map(|row| AtomicU32::new(row as u32)).collect();
    let next = AtomicUsize::new(0);
    crate::parallel::run_on_pool(shares as usize, &|| loop {
        let share = next.fetch_add(1, Ordering::Relaxed) as u64;
        if share >= shares {
            return;
        }
        let mine = |row: usize| rows.present(row) && (hashes[row] >> 40) % shares == share;
        let own = (0..count).filter(|&row| mine(row)).count();
        let mask = (own * 2).max(16).next_power_of_two() - 1;
        let mut slots = vec![u32::MAX; mask + 1];
        for row in (0..count).filter(|&row| mine(row)) {
            let mut at = hashes[row] as usize & mask;
            loop {
                let held = slots[at];
                if held == u32::MAX {
                    slots[at] = row as u32;
                    break;
                }
                let first = held as usize;
                if hashes[first] == hashes[row] && rows.get(first) == rows.get(row) {
                    shared[row].store(held, Ordering::Relaxed);
                    break;
                }
                at = (at + 1) & mask;
            }
        }
    });
    shared.into_iter().map(AtomicU32::into_inner).collect()
}

/// Each row's code by the first appearance of its text (a missing row 0).
fn numbering(rows: &Rows<'_>) -> Vec<i64> {
    let first = first_rows(rows);
    let mut codes = vec![0i64; rows.len()];
    let mut next = 0i64;
    for row in 0..rows.len() {
        if !rows.present(row) {
            continue;
        }
        let held = first[row] as usize;
        if held == row {
            codes[row] = next;
            next += 1;
        } else {
            codes[row] = codes[held];
        }
    }
    codes
}

/// What was last worked out about a column, so that grouping, joining or sorting it again does
/// not work it out again. The column is kept as it was (its bytes, offsets and present rows) and
/// matched by value, so an answer is only ever given for the column it was made from.
///
/// The entries belong to a run's allocation pool: each is charged to it, goes when the run does,
/// and is dropped when a charge would otherwise be refused.
#[derive(Debug)]
pub(crate) struct Kept {
    op: i64,
    data: Vec<u8>,
    offsets: Vec<i64>,
    present: Vec<i64>,
    answer: Vec<i64>,
}

impl Kept {
    fn size(&self) -> usize {
        self.data.len() + (self.offsets.len() + self.present.len() + self.answer.len()) * 8
    }
}

/// The most bytes a run keeps for reuse, however high its limit; under a low one, a quarter of it.
const KEPT_BYTES: usize = 128 << 20;

impl AllocationPool {
    fn kept_list(&self) -> std::sync::MutexGuard<'_, Vec<Kept>> {
        self.kept.lock().unwrap_or_else(|held| held.into_inner())
    }

    pub(crate) fn kept_bytes(&self) -> usize {
        self.kept_bytes.load(Ordering::Relaxed)
    }

    /// Drops the oldest entry and gives its charge back; `false` when there is none.
    fn drop_oldest(&self, kept: &mut Vec<Kept>) -> bool {
        if kept.is_empty() {
            return false;
        }
        let size = kept.remove(0).size();
        self.kept_bytes.fetch_sub(size, Ordering::Relaxed);
        self.give_back(size);
        true
    }

    /// Drops entries until `bytes` can be charged; `false` when they cannot be with none left.
    #[cold]
    pub(crate) fn take_by_dropping_kept(&self, bytes: usize, floor: usize) -> bool {
        if self.kept_bytes() == 0 {
            return false;
        }
        let mut kept = self.kept_list();
        while self.drop_oldest(&mut kept) {
            if self.take_keeping(bytes, floor) {
                return true;
            }
        }
        false
    }

    /// Drops every entry: before a run's allowance is shared out among parallel work, which
    /// could not reach them.
    pub fn drop_kept(&self) {
        let mut kept = self.kept_list();
        while self.drop_oldest(&mut kept) {}
    }

    fn find_kept(&self, op: i64, rows: &Rows<'_>) -> Option<Vec<i64>> {
        let data = rows.text.as_bytes();
        self.kept_list()
            .iter()
            .find(|kept| {
                kept.op == op
                    && kept.offsets == rows.offsets
                    && kept.present == rows.present
                    && kept.data == data
            })
            .map(|kept| kept.answer.clone())
    }

    /// Keeps `answer` for the column if it can be charged, dropping older entries for room.
    fn keep(&self, op: i64, rows: &Rows<'_>, answer: &[i64], floor: usize) {
        // A worker's share goes with the item; nothing is kept in it.
        if self.share_only.load(Ordering::Relaxed) {
            return;
        }
        let data = rows.text.as_bytes();
        let size = data.len() + (rows.offsets.len() + rows.present.len() + answer.len()) * 8;
        let cap = KEPT_BYTES.min(self.limit / 4);
        if size > cap {
            return;
        }
        let mut kept = self.kept_list();
        while self.kept_bytes() + size > cap && self.drop_oldest(&mut kept) {}
        while !self.take_keeping(size, floor) {
            if !self.drop_oldest(&mut kept) {
                return;
            }
        }
        self.kept_bytes.fetch_add(size, Ordering::Relaxed);
        kept.push(Kept {
            op,
            data: data.to_vec(),
            offsets: rows.offsets.to_vec(),
            present: rows.present.to_vec(),
            answer: answer.to_vec(),
        });
    }
}

fn reused(op: i64, rows: &Rows<'_>, budget: &Budget, make: impl FnOnce() -> Vec<i64>) -> Vec<i64> {
    if let Some(answer) = budget.allocation.find_kept(op, rows) {
        return answer;
    }
    let answer = make();
    // A small column costs less to number again than to keep.
    if rows.len() >= SAMPLED_ROWS {
        budget
            .allocation
            .keep(op, rows, &answer, budget.allocation_floor);
    }
    answer
}

fn factorize(rows: &Rows<'_>, budget: &Budget) -> (Vec<i64>, Vec<usize>) {
    let codes = reused(18, rows, budget, || numbering(rows));
    let mut first = Vec::new();
    for (row, &code) in codes.iter().enumerate() {
        if rows.present(row) && code as usize == first.len() {
            first.push(row);
        }
    }
    (codes, first)
}

/// The rank of each row's text among the distinct present texts in byte order (which is the order
/// of code points); a missing row ranks 0.
fn ranks(rows: &Rows<'_>) -> Vec<i64> {
    let mut runs: Vec<Vec<u32>> = in_ranges(rows.len(), |range| {
        let mut run: Vec<u32> = range
            .filter(|&row| rows.present(row))
            .map(|row| row as u32)
            .collect();
        run.sort_unstable_by(|&a, &b| rows.get(a as usize).cmp(rows.get(b as usize)));
        run
    });
    while runs.len() > 1 {
        let mut merged = Vec::with_capacity(runs.len().div_ceil(2));
        let mut pairs = runs.into_iter();
        let mut held = Vec::new();
        while let Some(left) = pairs.next() {
            held.push((left, pairs.next().unwrap_or_default()));
        }
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = held
                .into_iter()
                .map(|(left, right)| {
                    scope.spawn(move || {
                        let mut out = Vec::with_capacity(left.len() + right.len());
                        let (mut i, mut j) = (0, 0);
                        while i < left.len() && j < right.len() {
                            if rows.get(right[j] as usize) < rows.get(left[i] as usize) {
                                out.push(right[j]);
                                j += 1;
                            } else {
                                out.push(left[i]);
                                i += 1;
                            }
                        }
                        out.extend_from_slice(&left[i..]);
                        out.extend_from_slice(&right[j..]);
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("a merging thread"))
                .collect::<Vec<_>>()
        });
        merged.extend(results);
        runs = merged;
    }
    let mut out = vec![0i64; rows.len()];
    let order = runs.pop().unwrap_or_default();
    let mut rank = 0i64;
    for (at, &row) in order.iter().enumerate() {
        if at > 0 && rows.get(order[at - 1] as usize) != rows.get(row as usize) {
            rank += 1;
        }
        out[row as usize] = rank;
    }
    out
}

/// `native_packed_text(op, data, offsets, picks, texts, ints, max_bytes)` to
/// `Result[PackedTexts, StdError]`. The operations:
///
/// - 0 literal replace of `texts[0]` with `texts[1]`, `ints` = `[count]`
/// - 1 step slice, `ints` = `[has_start, start, has_stop, stop, step]`
/// - 2 lowercase, 3 uppercase, 4 strip
/// - 5 the number of characters of each row, in `ints`
/// - 6 holds `texts[0]`, 7 starts with it, 8 ends with it, 9 equals it (0 or 1 in `ints`)
/// - 10 holds a match of the pattern `texts[0]` under the flags `ints[0]` (0 or 1 in `ints`)
/// - 11 the rows `picks` in that order; a pick of -1 gives an empty row
/// - 12 the code of each row by first appearance in `ints`, the distinct texts as the column
/// - 13 the rank of each row's text in code point order, in `ints`
/// - 18 the code of each row by first appearance in `ints`, without the distinct texts
/// - 21 each row read as a timestamp under the format `texts[0]`, in microseconds in `ints` (a
///   missing row 0). An `Err` when a row does not read: the caller words the error.
/// - 14 the column of `texts`, then of its entries at `picks` when `ints` is `[1]` (-1 an empty row)
/// - 16 whether at least half of the first 65,536 rows are distinct texts (0 or 1 in `ints`)
/// - 15 split on `texts[0]` at most `ints[0]` times (negative: every time): the pieces as the
///   column and each row's end among them in `ints` (one more than the rows, the first 0)
///
/// - 17 cells of text into a column: row `i` of `data` cut by `offsets`, its end trimmed by
///   `ints[0]` (as `native_bytes_text_column` trims), read as UTF-8, or as ISO 8859-1 when
///   `ints[1]` is 1. An `Err` when a cell is not UTF-8, or when `ints[2]` is 0 and the column is
///   not mostly distinct (operation 16's rule): the caller reads it into a dictionary.
///
/// For every operation but 11, 14 and 17, `picks` is `present`.
pub(crate) fn packed_text(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let op = int_of(&operands[0], span)?;
    let data = u8_operand(&operands[1], span)?;
    let offsets = i64_operand(&operands[2], span)?;
    let picks = i64_operand(&operands[3], span)?;
    let Value::List(texts) = &operands[4] else {
        return Err(invalid("expected List[Text]", span));
    };
    let texts: Vec<&str> = texts
        .iter()
        .map(|item| match item {
            Value::Text(text) => Ok(text.as_ref()),
            _ => Err(invalid("expected List[Text]", span)),
        })
        .collect::<Result<_, _>>()?;
    let Value::List(ints) = &operands[5] else {
        return Err(invalid("expected List[Int]", span));
    };
    let ints: Vec<i64> = ints
        .iter()
        .map(|item| int_of(item, span))
        .collect::<Result<_, _>>()?;
    let max = usize::try_from(int_of(&operands[6], span)?.max(0)).unwrap_or(usize::MAX);
    let too_much = || refuse("E_BYTES_LIMIT", "the column holds too much text");
    let range = || refuse("E_BYTES_RANGE", "the offsets or the rows are out of range");
    let argument = |at: usize| {
        texts
            .get(at)
            .copied()
            .ok_or_else(|| invalid("a text argument is missing", span))
    };
    let number = |at: usize| {
        ints.get(at)
            .copied()
            .ok_or_else(|| invalid("an integer argument is missing", span))
    };
    let charge = |offsets: &[i64], data: &[u8], ints: &[i64]| {
        budget.allocate(
            data.len()
                .saturating_add(offsets.len().saturating_add(ints.len()).saturating_mul(8)),
        )
    };
    let finish = |offsets: Vec<i64>, data: Vec<u8>, ints: Vec<i64>| {
        if charge(&offsets, &data, &ints) {
            packed(offsets, data, ints)
        } else {
            too_much()
        }
    };
    let texts_out = |made: Option<(Vec<i64>, Vec<u8>)>| match made {
        Some((offsets, data)) => finish(offsets, data, Vec::new()),
        None => too_much(),
    };
    let ints_out = |ints: Vec<i64>| finish(Vec::new(), Vec::new(), ints);

    if op == 14 {
        let gather = number(0).unwrap_or(0) != 0;
        let count = if gather { picks.len() } else { texts.len() };
        if gather
            && picks
                .iter()
                .any(|&at| at >= 0 && at as u64 >= texts.len() as u64)
        {
            // A column without a present row may name entries of an empty list.
            if !texts.is_empty() {
                return Ok(range());
            }
        }
        return Ok(texts_out(make_texts(count, max, |row, out, _| {
            // A pick of -1 (which no index is) gives an empty row.
            let at = if gather { picks[row] as usize } else { row };
            if let Some(text) = texts.get(at) {
                out.extend_from_slice(text.as_bytes());
            }
        })));
    }

    if op == 17 {
        let (trim, latin1, always) = (number(0)?, number(1)? != 0, number(2)? != 0);
        if offsets.is_empty()
            || offsets[0] < 0
            || offsets.windows(2).any(|pair| pair[1] < pair[0])
            || offsets[offsets.len() - 1] as u64 > data.len() as u64
        {
            return Ok(range());
        }
        let count = offsets.len() - 1;
        let cell = |row: usize| -> &[u8] {
            let cell = &data[offsets[row] as usize..offsets[row + 1] as usize];
            let keep = match trim {
                1 => cell.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1),
                2 => cell
                    .iter()
                    .rposition(|b| *b != 0 && *b != b' ')
                    .map_or(0, |at| at + 1),
                3 => cell.iter().position(|b| *b == 0).unwrap_or(cell.len()),
                _ => cell.len(),
            };
            &cell[..keep]
        };
        // A glance at the first rows leaves a column that repeats to the dictionary at once.
        if !always
            && !(crate::csv_table::mostly_distinct(count, GLANCE_ROWS, cell)
                && crate::csv_table::mostly_distinct(count, SAMPLED_ROWS, cell))
        {
            return Ok(refuse(
                "E_DICTIONARY",
                "the column repeats enough for a dictionary",
            ));
        }
        let bad = std::sync::atomic::AtomicBool::new(false);
        let made = make_texts(count, max, |row, out, _| {
            let cell = cell(row);
            if latin1 {
                for &byte in cell {
                    let mut scalar = [0u8; 4];
                    out.extend_from_slice(char::from(byte).encode_utf8(&mut scalar).as_bytes());
                }
            } else if std::str::from_utf8(cell).is_ok() {
                out.extend_from_slice(cell);
            } else {
                bad.store(true, Ordering::Relaxed);
            }
        });
        if bad.into_inner() {
            return Ok(refuse("E_ENCODING_INVALID", "a cell is not UTF-8"));
        }
        return Ok(texts_out(made));
    }

    let text = match crate::frames_text::checked_text(data, offsets) {
        Ok(text) => text,
        Err(crate::frames_text::Unfit::Encoding) => {
            return Ok(refuse(
                "E_ENCODING_INVALID",
                "the bytes are not valid UTF-8",
            ))
        }
        Err(crate::frames_text::Unfit::Offsets) => return Ok(range()),
    };
    let count = offsets.len() - 1;
    if op != 11 && !picks.is_empty() && picks.len() != count {
        return Ok(range());
    }
    let rows = Rows {
        text,
        offsets,
        present: if op == 11 { &[] } else { picks },
    };
    // Each row's text rewritten; a missing row stays empty.
    let rewrite = |change: &(dyn Fn(&str, &mut Vec<u8>, &mut String) + Sync)| {
        texts_out(make_texts(rows.len(), max, |row, out, buffer| {
            if rows.present(row) {
                change(rows.get(row), out, buffer);
            }
        }))
    };
    let flags = |test: &(dyn Fn(&str) -> bool + Sync)| {
        ints_out(make_ints(rows.len(), |row| {
            i64::from(rows.present(row) && test(rows.get(row)))
        }))
    };
    Ok(match op {
        0 => {
            let (old, new, limit) = (argument(0)?, argument(1)?, number(0)?);
            rewrite(&|entry, out, buffer| {
                buffer.clear();
                replace_literal(entry, old, new, limit, buffer);
                out.extend_from_slice(buffer.as_bytes());
            })
        }
        1 => {
            let start = (number(0)? != 0).then_some(number(1)?);
            let stop = (number(2)? != 0).then_some(number(3)?);
            let step = number(4)?;
            if step == 0 {
                return Err(invalid("a slice step is not 0", span));
            }
            rewrite(&|entry, out, buffer| {
                buffer.clear();
                step_slice(entry, start, stop, step, buffer);
                out.extend_from_slice(buffer.as_bytes());
            })
        }
        2 => rewrite(&|entry, out, _| {
            out.extend_from_slice(guion_unicode::case::to_lower(entry, "").as_bytes());
        }),
        3 => rewrite(&|entry, out, _| {
            out.extend_from_slice(guion_unicode::case::to_upper(entry, "").as_bytes());
        }),
        4 => rewrite(&|entry, out, _| out.extend_from_slice(entry.trim().as_bytes())),
        5 => ints_out(make_ints(rows.len(), |row| {
            rows.get(row).chars().count() as i64
        })),
        6 => {
            let needle = argument(0)?;
            flags(&|entry| entry.contains(needle))
        }
        7 => {
            let needle = argument(0)?;
            flags(&|entry| entry.starts_with(needle))
        }
        8 => {
            let needle = argument(0)?;
            flags(&|entry| entry.ends_with(needle))
        }
        9 => {
            let needle = argument(0)?;
            flags(&|entry| entry == needle)
        }
        21 => {
            let Ok(format) = crate::strptime::Format::compile(argument(0)?) else {
                return Ok(refuse("E_TIME_FORMAT", "the format does not read"));
            };
            let bad = std::sync::atomic::AtomicBool::new(false);
            let micros = make_ints(rows.len(), |row| {
                if !rows.present(row) {
                    return 0;
                }
                format.parse(rows.get(row)).unwrap_or_else(|_| {
                    bad.store(true, Ordering::Relaxed);
                    0
                })
            });
            if bad.into_inner() {
                refuse("E_TIME_PARSE", "a row is not a timestamp")
            } else {
                ints_out(micros)
            }
        }
        10 => {
            let compiled = match crate::compile_regex(argument(0)?, number(0)?, false) {
                Ok(compiled) => compiled,
                Err(failure) => return Ok(refuse("E_REGEX", failure.message)),
            };
            // One thread, as over a dictionary: the first row that fails names the error.
            let mut hits = vec![0i64; rows.len()];
            for (row, hit) in hits.iter_mut().enumerate() {
                if rows.present(row) {
                    match compiled.is_match_at(rows.get(row), 0) {
                        Ok(found) => *hit = i64::from(found),
                        Err(error) => return Ok(refuse("E_REGEX", error.message)),
                    }
                }
            }
            ints_out(hits)
        }
        11 => {
            if picks
                .iter()
                .any(|&at| at < -1 || (at >= 0 && at as u64 >= count as u64))
            {
                return Ok(range());
            }
            texts_out(make_texts(picks.len(), max, |row, out, _| {
                if picks[row] >= 0 {
                    out.extend_from_slice(rows.get(picks[row] as usize).as_bytes());
                }
            }))
        }
        12 => {
            let (codes, first) = factorize(&rows, budget);
            match make_texts(first.len(), max, |code, out, _| {
                out.extend_from_slice(rows.get(first[code]).as_bytes());
            }) {
                Some((offsets, data)) => finish(offsets, data, codes),
                None => too_much(),
            }
        }
        13 => ints_out(reused(13, &rows, budget, || ranks(&rows))),
        18 => ints_out(reused(18, &rows, budget, || numbering(&rows))),
        // The pickle of each of the rows from one bound up to the other, a missing row as NaN:
        // what a column of Python objects holds in an HDF5 file.
        20 => {
            let (from, to) = (number(0)?, number(1)?);
            if from < 0 || to < from || to as u64 > count as u64 {
                return Ok(range());
            }
            let from = from as usize;
            texts_out(make_texts(to as usize - from, max, |at, out, _| {
                let row = from + at;
                if rows.present(row) {
                    let text = rows.get(row).as_bytes();
                    out.push(b'X');
                    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
                    out.extend_from_slice(text);
                } else {
                    // BINFLOAT, big-endian, of the quiet NaN
                    out.extend_from_slice(&[b'G', 0x7f, 0xf8, 0, 0, 0, 0, 0, 0]);
                }
            }))
        }
        // For each run of rows between one bound and the next: the rows of its least and its
        // greatest present text in byte order, or -1 and -1.
        19 => {
            if ints.windows(2).any(|pair| pair[1] < pair[0])
                || ints.first().is_some_and(|&at| at < 0)
                || ints.last().is_some_and(|&at| at as u64 > count as u64)
            {
                return Ok(range());
            }
            let extremes = |from: usize, to: usize| {
                let mut found: Option<(usize, usize)> = None;
                for row in (from..to).filter(|&row| rows.present(row)) {
                    let text = rows.get(row);
                    found = Some(match found {
                        None => (row, row),
                        Some((low, high)) => (
                            if text < rows.get(low) { row } else { low },
                            if text > rows.get(high) { row } else { high },
                        ),
                    });
                }
                found.map_or([-1, -1], |(low, high)| [low as i64, high as i64])
            };
            let runs = ints.len().saturating_sub(1);
            // Shared out by rows: a few long runs are as much work as many short ones.
            let found = in_ranges(count, |range| {
                (0..runs)
                    .filter(|&run| {
                        (ints[run] as usize) >= range.start && (ints[run] as usize) < range.end
                    })
                    .flat_map(|run| extremes(ints[run] as usize, ints[run + 1] as usize))
                    .collect::<Vec<i64>>()
            });
            let mut out: Vec<i64> = found.into_iter().flatten().collect();
            // A run that starts where the rows end is empty and in no range.
            out.resize(runs * 2, -1);
            ints_out(out)
        }
        15 => {
            let (separator, limit) = (argument(0)?, number(0)?);
            if separator.is_empty() {
                return Err(invalid("a separator is not empty", span));
            }
            let mut ends = Vec::with_capacity(rows.len() + 1);
            ends.push(0i64);
            let mut pieces: Vec<&str> = Vec::new();
            for row in 0..rows.len() {
                if rows.present(row) {
                    let entry = rows.get(row);
                    match usize::try_from(limit) {
                        Ok(limit) => {
                            pieces.extend(entry.splitn(limit.saturating_add(1), separator))
                        }
                        Err(_) => pieces.extend(entry.split(separator)),
                    }
                }
                ends.push(pieces.len() as i64);
            }
            match make_texts(pieces.len(), max, |at, out, _| {
                out.extend_from_slice(pieces[at].as_bytes());
            }) {
                Some((offsets, data)) => finish(offsets, data, ends),
                None => too_much(),
            }
        }
        16 => {
            let sampled = count.min(SAMPLED_ROWS);
            let mut seen = crate::frames_text::Dictionary::for_rows(sampled);
            for row in 0..sampled {
                seen.code(rows.get(row));
            }
            ints_out(vec![i64::from(seen.ends.len() * 2 >= sampled)])
        }
        _ => return Err(invalid("unknown text operation", span)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(texts: &[String]) -> (String, Vec<i64>) {
        let mut data = String::new();
        let mut offsets = vec![0i64];
        for text in texts {
            data.push_str(text);
            offsets.push(data.len() as i64);
        }
        (data, offsets)
    }

    fn by_map(rows: &Rows<'_>) -> Vec<i64> {
        let mut seen = std::collections::HashMap::new();
        (0..rows.len())
            .map(|row| {
                if !rows.present(row) {
                    return 0;
                }
                let next = seen.len() as i64;
                *seen.entry(rows.get(row).to_owned()).or_insert(next)
            })
            .collect()
    }

    #[test]
    fn numbering_is_by_first_appearance_on_any_number_of_threads() {
        for count in [0usize, 1, 7, 5000, 300_000] {
            for distinct in [1usize, 3, 1000, 1_000_000] {
                let texts: Vec<String> = (0..count)
                    .map(|row| format!("é{}", (row * 7919 + row / 3) % distinct))
                    .collect();
                let (data, offsets) = column(&texts);
                let present: Vec<i64> = (0..count).map(|row| i64::from(row % 11 != 3)).collect();
                for present in [&[][..], &present[..]] {
                    let rows = Rows {
                        text: &data,
                        offsets: &offsets,
                        present,
                    };
                    assert_eq!(numbering(&rows), by_map(&rows), "{count} {distinct}");
                }
            }
        }
    }

    #[test]
    fn a_kept_answer_is_only_given_for_the_same_column() {
        let mut texts: Vec<String> = (0..70_000)
            .map(|row| format!("t{}", row % 50_000))
            .collect();
        let budget = &Budget::new(1, 1 << 30, crate::CancellationToken::new(), None);
        for round in 0..3 {
            let (data, offsets) = column(&texts);
            let rows = Rows {
                text: &data,
                offsets: &offsets,
                present: &[],
            };
            let kept = reused(18, &rows, budget, || numbering(&rows));
            assert_eq!(kept, by_map(&rows), "round {round}");
            assert_eq!(reused(13, &rows, budget, || ranks(&rows)), ranks(&rows));
            // The same length and offsets with other bytes.
            texts[17] = format!("u{}", &texts[17][1..]);
        }
    }

    #[test]
    fn what_is_kept_is_charged_to_the_run_and_dropped_rather_than_refused() {
        const LIMIT: usize = 32 << 20;
        let budget = &Budget::new(1, LIMIT, crate::CancellationToken::new(), None);
        // Each column's entry is about 2.5 MiB, so a quarter of the limit holds three of them.
        let columns: Vec<(Vec<u8>, Vec<i64>)> = (0..12)
            .map(|which| {
                let texts: Vec<String> = (0..70_000)
                    .map(|row| format!("column {which} text {row:08}"))
                    .collect();
                let (data, offsets) = column(&texts);
                (data.into_bytes(), offsets)
            })
            .collect();
        for (data, offsets) in &columns {
            let rows = Rows {
                text: std::str::from_utf8(data).unwrap(),
                offsets,
                present: &[],
            };
            reused(18, &rows, budget, || numbering(&rows));
            let held = budget.allocation.kept_bytes();
            assert!(held > 0 && held <= LIMIT / 4, "{held}");
            assert_eq!(budget.allocation.remaining(), LIMIT - held);
        }
        // A charge the allowance cannot meet beside what is kept drops it, oldest first.
        let held = budget.allocation.kept_bytes();
        assert!(budget.allocate(LIMIT - held / 2));
        assert!(budget.allocation.kept_bytes() < held);
        assert_eq!(
            budget.allocation.remaining() + budget.allocation.kept_bytes(),
            held / 2
        );
        budget.allocation.drop_kept();
        assert_eq!(budget.allocation.kept_bytes(), 0);
        assert_eq!(budget.allocation.remaining(), held / 2);
    }
}
