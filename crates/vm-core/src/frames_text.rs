//! The text operations of `Op::Frames` (artifact format 114): kernels over the distinct texts of
//! a frames text column (its dictionary), which the package used to visit one at a time in
//! Guion. Each gives what the package's Guion code gave for the same entry: character counts,
//! literal replacement, step slices, regex search, SipHash of the bytes, a dictionary of the
//! distinct texts, and `strftime` of a whole column of instants.

use guion_sort::ColdSort as _;
use std::hash::Hasher;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use guion_model::{ArrayData, ArrayValue, FramesFunction, RuntimeError, Shared, Span, Value};

use crate::{charge_allocation, text_list_allocation, Budget};

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span)
}

pub(crate) fn entries_of(value: &Value, span: Span) -> Result<Vec<&str>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(invalid("expected List[Text]", span));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Text(text) => Ok(text.as_ref()),
            _ => Err(invalid("expected List[Text]", span)),
        })
        .collect()
}

fn text_arg(value: &Value, span: Span) -> Result<String, RuntimeError> {
    match value {
        Value::Text(text) => Ok(text.to_string()),
        _ => Err(invalid("expected Text", span)),
    }
}

fn int_arg(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        Value::Int(n) => n
            .to_i64()
            .ok_or_else(|| invalid("the integer is out of range", span)),
        _ => Err(invalid("expected Int", span)),
    }
}

fn ints_arg(value: &Value, span: Span) -> Result<Vec<i64>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(invalid("expected List[Int]", span));
    };
    items.iter().map(|item| int_arg(item, span)).collect()
}

fn i64_array(items: Vec<i64>) -> Value {
    Value::Array(Shared::new(ArrayValue::vector(ArrayData::I64(items))))
}

/// A fast hash of text bytes: eight bytes a step, multiplied and folded.
#[derive(Default)]
struct TextHasher(u64);

impl Hasher for TextHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut state = self.0 ^ (bytes.len() as u64);
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            let word = u64::from_le_bytes(chunk.try_into().expect("eight bytes"));
            state = (state.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            state = (state.rotate_left(5) ^ u64::from_le_bytes(last))
                .wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = state;
    }

    fn write_u8(&mut self, _byte: u8) {}

    fn finish(&self) -> u64 {
        // A multiply carries bits up, not down, so the low bits (the table slot) must be mixed from the high ones: the last
        // step of MurmurHash3's finalizer.
        let mut hash = self.0;
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^ (hash >> 33)
    }
}

/// The distinct texts seen, in order of first appearance, kept end to end in one buffer, and a
/// table from a text's hash to its code.
pub(crate) struct Dictionary {
    bytes: Vec<u8>,
    pub(crate) ends: Vec<usize>,
    slots: Vec<u32>,
    pub(crate) hashes: Vec<u64>,
    mask: usize,
}

const NO_CODE: u32 = u32::MAX;

fn hash_text(text: &str) -> u64 {
    let mut hasher = TextHasher::default();
    hasher.write(text.as_bytes());
    hasher.finish()
}

impl Dictionary {
    /// A dictionary for about `rows` texts, whose table is big enough that the common case of
    /// many distinct texts never has to grow it.
    pub(crate) fn for_rows(rows: usize) -> Self {
        let size = (rows.saturating_mul(2))
            .clamp(1024, 1 << 23)
            .next_power_of_two();
        Dictionary {
            bytes: Vec::new(),
            ends: Vec::new(),
            slots: vec![NO_CODE; size],
            hashes: Vec::new(),
            mask: size - 1,
        }
    }

    pub(crate) fn text(&self, code: usize) -> &str {
        let start = if code == 0 { 0 } else { self.ends[code - 1] };
        // The buffer holds only whole `str`s, copied end to end.
        // SAFETY: the buffer is only ever extended by whole `str`s, and `ends` holds the
        // boundaries between them.
        unsafe { std::str::from_utf8_unchecked(&self.bytes[start..self.ends[code]]) }
    }

    pub(crate) fn code(&mut self, text: &str) -> i64 {
        self.code_hashed(text, hash_text(text))
    }

    pub(crate) fn code_hashed(&mut self, text: &str, hash: u64) -> i64 {
        let mut at = (hash as usize) & self.mask;
        loop {
            let slot = self.slots[at];
            if slot == NO_CODE {
                break;
            }
            if self.hashes[slot as usize] == hash && self.text(slot as usize) == text {
                return i64::from(slot);
            }
            at = (at + 1) & self.mask;
        }
        let code = self.ends.len();
        self.bytes.extend_from_slice(text.as_bytes());
        self.ends.push(self.bytes.len());
        self.hashes.push(hash);
        self.slots[at] = code as u32;
        if self.ends.len() * 2 > self.mask {
            let size = (self.mask + 1) * 2;
            let mut grown = vec![NO_CODE; size];
            let mask = size - 1;
            for (code, hash) in self.hashes.iter().enumerate() {
                let mut to = (*hash as usize) & mask;
                while grown[to] != NO_CODE {
                    to = (to + 1) & mask;
                }
                grown[to] = code as u32;
            }
            self.slots = grown;
            self.mask = mask;
        }
        code as i64
    }
}

/// The `TextMapping` record of a dictionary and the codes of the texts added to it.
fn mapping_value(
    dictionary: Dictionary,
    codes: Vec<i64>,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let (count, bytes) = (dictionary.ends.len(), dictionary.bytes.len());
    mapping_of(
        count,
        bytes,
        |code| dictionary.text(code),
        codes,
        budget,
        span,
    )
}

/// The `TextMapping` record of `count` distinct texts of `bytes` bytes in all, `text` giving each by
/// its code. The charge is for what the program keeps, not for working tables. The texts are made
/// on several threads when there are many.
fn mapping_of<'a>(
    count: usize,
    bytes: usize,
    text: impl Fn(usize) -> &'a str + Sync,
    codes: Vec<i64>,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    charge_allocation(
        budget,
        text_list_allocation(count, bytes).saturating_add(codes.len().saturating_mul(8)),
        span,
    )?;
    let mut unique = vec![Value::Unit; count];
    let threads = crate::parallel::threads_for_elements(count);
    let made = crate::parallel::for_each_chunk_mut(&mut unique, threads, |first, out| {
        for (at, slot) in out.iter_mut().enumerate() {
            *slot = Value::Text(text(first + at).into());
        }
        Ok::<(), std::convert::Infallible>(())
    });
    match made {
        Ok(()) => {}
        Err(never) => match never {},
    }
    // The texts were made on other threads and are held here alone, so they become this thread's.
    #[cfg(debug_assertions)]
    for value in &mut unique {
        if let Value::Text(text) = value {
            guion_model::SharedText::take_over(text);
        }
    }
    Ok(Value::Record(
        "TextMapping".into(),
        Shared::new(vec![i64_array(codes), Value::List(Shared::new(unique))]),
    ))
}

/// Charges what the call holds while it runs (a hash table), and gives it back when done.
fn working_space(
    budget: &Budget,
    bytes: usize,
    span: Span,
) -> Result<impl FnOnce() + '_, RuntimeError> {
    charge_allocation(budget, bytes, span)?;
    Ok(move || budget.refund_allocation(bytes))
}

/// SipHash-2-4 of `data` under the key `0123456789123456` (little-endian halves).
fn siphash24(data: &[u8]) -> u64 {
    let k0 = u64::from_le_bytes(*b"01234567");
    let k1 = u64::from_le_bytes(*b"89123456");
    let mut v0 = k0 ^ 0x736f6d6570736575;
    let mut v1 = k1 ^ 0x646f72616e646f6d;
    let mut v2 = k0 ^ 0x6c7967656e657261;
    let mut v3 = k1 ^ 0x7465646279746573;
    macro_rules! round {
        () => {
            v0 = v0.wrapping_add(v1);
            v1 = v1.rotate_left(13);
            v1 ^= v0;
            v0 = v0.rotate_left(32);
            v2 = v2.wrapping_add(v3);
            v3 = v3.rotate_left(16);
            v3 ^= v2;
            v0 = v0.wrapping_add(v3);
            v3 = v3.rotate_left(21);
            v3 ^= v0;
            v2 = v2.wrapping_add(v1);
            v1 = v1.rotate_left(17);
            v1 ^= v2;
            v2 = v2.rotate_left(32);
        };
    }
    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        let block = u64::from_le_bytes(chunk.try_into().expect("eight bytes"));
        v3 ^= block;
        round!();
        round!();
        v0 ^= block;
    }
    let mut last = [0u8; 8];
    let rest = chunks.remainder();
    last[..rest.len()].copy_from_slice(rest);
    let block = u64::from_le_bytes(last) | ((data.len() as u64 & 0xff) << 56);
    v3 ^= block;
    round!();
    round!();
    v0 ^= block;
    v2 ^= 0xff;
    round!();
    round!();
    round!();
    round!();
    v0 ^ v1 ^ v2 ^ v3
}

/// The integer mixer of the row hash (`array_hash_mix` of 64 bits).
fn mix(value: u64) -> u64 {
    let mut v = value;
    v ^= v >> 30;
    v = v.wrapping_mul(13787848793156543929);
    v ^= v >> 27;
    v = v.wrapping_mul(10723151780598845931);
    v ^ (v >> 31)
}

/// Python's `str.replace(old, new, count)` (a negative count replaces every occurrence), written
/// to `out`.
pub(crate) fn replace_literal(entry: &str, old: &str, new: &str, count: i64, out: &mut String) {
    if old.is_empty() {
        let mut done = 0i64;
        let mut insert = |out: &mut String| {
            if count < 0 || done < count {
                out.push_str(new);
                done += 1;
            }
        };
        for scalar in entry.chars() {
            insert(out);
            out.push(scalar);
        }
        insert(out);
        return;
    }
    let mut rest = entry;
    let mut done = 0i64;
    while count < 0 || done < count {
        let Some(at) = rest.find(old) else {
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str(new);
        rest = &rest[at + old.len()..];
        done += 1;
    }
    out.push_str(rest);
}

fn clamp_index(value: i64, size: i64) -> i64 {
    let shifted = if value < 0 {
        value.saturating_add(size)
    } else {
        value
    };
    shifted.clamp(0, size)
}

/// `str.slice(start, stop, step)` over the scalars of `entry`, written to `out`.
pub(crate) fn step_slice(
    entry: &str,
    start: Option<i64>,
    stop: Option<i64>,
    step: i64,
    out: &mut String,
) {
    if step == 1 && entry.is_ascii() {
        // One byte a scalar: the slice is a range of bytes.
        let size = entry.len() as i64;
        let low = start.map_or(0, |value| clamp_index(value, size));
        let high = stop.map_or(size, |value| clamp_index(value, size));
        if low < high {
            out.push_str(&entry[low as usize..high as usize]);
        }
        return;
    }
    let chars: Vec<char> = entry.chars().collect();
    let size = chars.len() as i64;
    if step > 0 {
        let low = start.map_or(0, |value| clamp_index(value, size));
        let high = stop.map_or(size, |value| clamp_index(value, size));
        let mut at = low;
        while at < high {
            out.push(chars[at as usize]);
            at = at.saturating_add(step);
        }
        return;
    }
    let mut from = size - 1;
    let mut to = -1i64;
    if let Some(value) = start {
        from = value;
        if from < 0 {
            from = from.saturating_add(size);
        }
        if from >= size {
            from = size - 1;
        }
    }
    if let Some(value) = stop {
        to = value;
        if to < 0 {
            to = to.saturating_add(size);
            if to < -1 {
                to = -1;
            }
        }
    }
    let mut at = from;
    while at > to && at >= 0 {
        out.push(chars[at as usize]);
        at = at.saturating_add(step);
    }
}

const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Whether the format can be written by `format_instants`: every directive known and none that
/// needs a zone (`%z`, `%Z`).
fn directives_supported(format: &str) -> bool {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some(
                    'Y' | 'y' | 'C' | 'm' | 'd' | 'e' | 'H' | 'I' | 'M' | 'S' | 'f' | 'p' | 'a'
                    | 'A' | 'b' | 'h' | 'B' | 'j' | 'U' | 'W' | 'w' | 'u' | 'G' | 'g' | 'V' | '%'
                    | 'n' | 't' | 'F' | 'D' | 'T' | 'X' | 'R' | 'x' | 'c',
                ) => {}
                _ => return false,
            }
        }
    }
    true
}

/// One instant under Python's `strftime` directives in C-locale English, for a year from 0 to
/// 9999 (any other year is left to the package).
fn push_padded(out: &mut String, value: i64, width: usize) {
    let mut digits = [b'0'; 20];
    let mut at = digits.len();
    let mut rest = value;
    while rest > 0 {
        at -= 1;
        digits[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
    let used = digits.len() - at;
    for _ in used..width {
        out.push('0');
    }
    out.push_str(std::str::from_utf8(&digits[at..]).expect("digits"));
}

fn format_one(micros: i64, format: &str, out: &mut String) -> bool {
    use std::fmt::Write;
    let days = micros.div_euclid(86_400_000_000);
    let within = micros.rem_euclid(86_400_000_000);
    let (year, month, day) = civil_from_days(days);
    if !(0..=9999).contains(&year) {
        return false;
    }
    let hour = within / 3_600_000_000;
    let minute = (within / 60_000_000) % 60;
    let second = (within / 1_000_000) % 60;
    let micro = within % 1_000_000;
    let weekday = (days + 3).rem_euclid(7);
    let yday = days - days_from_civil(year, 1, 1) + 1;
    let iso = || {
        let thursday = days - weekday + 3;
        let iso_year = civil_from_days(thursday).0;
        let ordinal = thursday - days_from_civil(iso_year, 1, 1) + 1;
        (iso_year, (ordinal - 1) / 7 + 1)
    };
    let hour12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(d) = chars.next() else {
            return false;
        };
        match d {
            'Y' => {
                // Four digits, as pandas writes a year (`0001`), not the bare number the C library gives.
                push_padded(out, year, 4);
            }
            'y' => {
                push_padded(out, year % 100, 2);
            }
            'C' => {
                push_padded(out, year / 100, 2);
            }
            'm' => {
                push_padded(out, month, 2);
            }
            'd' => {
                push_padded(out, day, 2);
            }
            'e' => {
                if day < 10 {
                    out.push(' ');
                }
                let _ = write!(out, "{day}");
            }
            'H' => {
                push_padded(out, hour, 2);
            }
            'I' => {
                push_padded(out, hour12, 2);
            }
            'M' => {
                push_padded(out, minute, 2);
            }
            'S' => {
                push_padded(out, second, 2);
            }
            'f' => {
                push_padded(out, micro, 6);
            }
            'p' => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            'a' => out.push_str(&DAY_NAMES[weekday as usize][..3]),
            'A' => out.push_str(DAY_NAMES[weekday as usize]),
            'b' | 'h' => out.push_str(&MONTH_NAMES[(month - 1) as usize][..3]),
            'B' => out.push_str(MONTH_NAMES[(month - 1) as usize]),
            'j' => {
                let _ = write!(out, "{yday:03}");
            }
            'U' => {
                let _ = write!(out, "{:02}", (yday - 1 + 7 - (weekday + 1) % 7) / 7);
            }
            'W' => {
                let _ = write!(out, "{:02}", (yday - 1 + 7 - weekday) / 7);
            }
            'w' => {
                let _ = write!(out, "{}", (weekday + 1) % 7);
            }
            'u' => {
                let _ = write!(out, "{}", weekday + 1);
            }
            'G' => {
                let _ = write!(out, "{:04}", iso().0);
            }
            'g' => {
                let _ = write!(out, "{:02}", iso().0 % 100);
            }
            'V' => {
                let _ = write!(out, "{:02}", iso().1);
            }
            '%' => out.push('%'),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'F' => {
                let _ = write!(out, "{year:04}-{month:02}-{day:02}");
            }
            'D' | 'x' => {
                let _ = write!(out, "{month:02}/{day:02}/{:02}", year % 100);
            }
            'T' | 'X' => {
                let _ = write!(out, "{hour:02}:{minute:02}:{second:02}");
            }
            'R' => {
                let _ = write!(out, "{hour:02}:{minute:02}");
            }
            'c' => {
                let _ = write!(
                    out,
                    "{} {} {}{day} {hour:02}:{minute:02}:{second:02} {year}",
                    &DAY_NAMES[weekday as usize][..3],
                    &MONTH_NAMES[(month - 1) as usize][..3],
                    if day < 10 { " " } else { "" },
                );
            }
            _ => return false,
        }
    }
    true
}

/// What one text operation does to an entry, writing the result to the buffer.
type Mapper = Box<dyn Fn(&str, &mut String) + Sync>;

/// The results of a mapper over a run of entries, kept end to end, with a hash for each.
struct MappedChunk {
    bytes: Vec<u8>,
    ends: Vec<usize>,
    hashes: Vec<u64>,
}

impl MappedChunk {
    fn text(&self, at: usize) -> &str {
        let start = if at == 0 { 0 } else { self.ends[at - 1] };
        // SAFETY: the buffer is only ever extended by whole `str`s, and `ends` holds the
        // boundaries between them.
        unsafe { std::str::from_utf8_unchecked(&self.bytes[start..self.ends[at]]) }
    }
}

/// The results of a mapper over every entry: all chunks but the last hold `size` of them.
struct MappedTexts {
    chunks: Vec<MappedChunk>,
    size: usize,
}

impl MappedTexts {
    fn text(&self, at: usize) -> &str {
        self.chunks[at / self.size].text(at % self.size)
    }

    fn hashes(&self) -> impl Iterator<Item = u64> + '_ {
        self.chunks
            .iter()
            .flat_map(|chunk| chunk.hashes.iter().copied())
    }

    /// For each text, the position of the first one equal to it. Each thread takes the texts whose
    /// hash falls in its part, so equal texts always meet in one table, and it goes through them in
    /// order, so the answer does not depend on how many threads there are.
    fn first_positions(&self, threads: usize) -> Vec<AtomicU32> {
        let total: usize = self.chunks.iter().map(|chunk| chunk.ends.len()).sum();
        let first: Vec<AtomicU32> = (0..total).map(|_| AtomicU32::new(0)).collect();
        let parts = threads.max(1) as u64;
        // The high half picks the part and the low bits the slot, so a part's table fills evenly.
        let part_of = |hash: u64| ((hash >> 32) * parts) >> 32;
        let next = AtomicU64::new(0);
        crate::parallel::run_on_pool(threads, &|| loop {
            let part = next.fetch_add(1, Ordering::Relaxed);
            if part >= parts {
                return;
            }
            let held = self.hashes().filter(|hash| part_of(*hash) == part).count();
            let size = held.saturating_mul(2).max(16).next_power_of_two();
            // The position of a text and the high half of its hash; `NO_CODE` marks an empty slot.
            let mut slots = vec![(NO_CODE, 0u32); size];
            for (at, hash) in self.hashes().enumerate() {
                if part_of(hash) != part {
                    continue;
                }
                let tag = (hash >> 32) as u32;
                let mut slot = hash as usize & (size - 1);
                let found = loop {
                    let (held, held_tag) = slots[slot];
                    if held == NO_CODE {
                        slots[slot] = (at as u32, tag);
                        break at as u32;
                    }
                    if held_tag == tag && self.text(held as usize) == self.text(at) {
                        break held;
                    }
                    slot = (slot + 1) & (size - 1);
                };
                first[at].store(found, Ordering::Relaxed);
            }
        });
        first
    }
}

/// `mapper` over every entry, as the distinct results in order of first appearance and the code of
/// each entry's result.
fn map_entries(
    entries: &[&str],
    mapper: &(dyn Fn(&str, &mut String) + Sync),
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let threads = crate::parallel::threads_for_elements(entries.len());
    let size = entries.len().div_ceil(threads.max(1)).max(1);
    let run = |part: &[&str]| -> MappedChunk {
        let mut chunk = MappedChunk {
            bytes: Vec::with_capacity(part.iter().map(|entry| entry.len()).sum::<usize>() + 16),
            ends: Vec::with_capacity(part.len()),
            hashes: Vec::with_capacity(part.len()),
        };
        let mut buffer = String::new();
        for entry in part {
            buffer.clear();
            mapper(entry, &mut buffer);
            chunk.bytes.extend_from_slice(buffer.as_bytes());
            chunk.ends.push(chunk.bytes.len());
            chunk.hashes.push(hash_text(&buffer));
        }
        chunk
    };
    let chunks: Vec<MappedChunk> = if threads <= 1 {
        vec![run(entries)]
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = entries
                .chunks(size)
                .map(|part| scope.spawn(|| run(part)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("a text mapping thread"))
                .collect()
        })
    };
    let texts = MappedTexts { chunks, size };
    let first = texts.first_positions(threads);
    let mut unique: Vec<u32> = Vec::with_capacity(entries.len());
    let mut codes: Vec<i64> = Vec::with_capacity(entries.len());
    let mut bytes = 0;
    for (at, first) in first.into_iter().enumerate() {
        let first = first.into_inner() as usize;
        if first == at {
            codes.push(unique.len() as i64);
            unique.push(at as u32);
            bytes += texts.text(at).len();
        } else {
            codes.push(codes[first]);
        }
    }
    mapping_of(
        unique.len(),
        bytes,
        |code| texts.text(unique[code] as usize),
        codes,
        budget,
        span,
    )
}

/// Runs one text function of `Op::Frames`.
fn bytes_error(code: &str, message: impl Into<String>) -> Value {
    crate::entropy_error_value(code, message.into())
}

/// `native_arrow_text`: the offsets and bytes of a text column, `(dictionary: List[Text],
/// codes: Array[i64], valid: Array[bool], max_bytes: Int)` to `Result[List[Bytes], StdError]`.
/// A missing row is empty. The offsets are little-endian, 32 bits each when the text ends within
/// them and 64 bits each otherwise. A column past `max_bytes`, or with a code outside the
/// The rows `arrow_text` lays out at a time.
const TEXT_RUN: usize = 1 << 16;

/// dictionary, is an `Err`: the caller reads it the long way, which says why.
pub(crate) fn arrow_text(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let entries = entries_of(&operands[0], span)?;
    let (Value::Array(codes), Value::Array(valid)) = (&operands[1], &operands[2]) else {
        return Err(invalid("expected Array", span));
    };
    let (ArrayData::I64(codes), ArrayData::Bool(valid)) = (&codes.data, &valid.data) else {
        return Err(invalid("expected Array[i64] and Array[bool]", span));
    };
    let max = int_arg(&operands[3], span)?.max(0) as u64;
    if valid.len() != codes.len() {
        return Err(invalid("the codes and the mask differ in length", span));
    }
    let refuse =
        |code: &str, message: &str| Ok(Value::ResultErr(Box::new(bytes_error(code, message))));
    let texts: Vec<&[u8]> = entries.iter().map(|entry| entry.as_bytes()).collect();
    // The bytes of each run of rows, which says where the run's text goes.
    let mut totals = Vec::with_capacity(codes.len().div_ceil(TEXT_RUN));
    for (codes, valid) in codes.chunks(TEXT_RUN).zip(valid.chunks(TEXT_RUN)) {
        let mut length = 0usize;
        for (&code, &present) in codes.iter().zip(valid) {
            if present && !texts.is_empty() {
                let Some(entry) = usize::try_from(code).ok().and_then(|at| texts.get(at)) else {
                    return refuse("E_BYTES_RANGE", "a code is outside the entries");
                };
                length = length.saturating_add(entry.len());
            }
        }
        totals.push(length);
    }
    let total = totals
        .iter()
        .fold(0u64, |sum, &length| sum.saturating_add(length as u64));
    let narrow = total <= i32::MAX as u64;
    let width = if narrow { 4 } else { 8 };
    let held = total.saturating_add((codes.len() as u64 + 1) * width as u64);
    if total > max || !usize::try_from(held).is_ok_and(|held| budget.allocate(held)) {
        return refuse("E_BYTES_LIMIT", "the column holds too much text");
    }
    let mut data = vec![0u8; total as usize];
    let mut offsets = vec![0u8; (codes.len() + 1) * width];
    {
        let mut jobs = Vec::with_capacity(totals.len());
        let mut data_left = data.as_mut_slice();
        let mut ends_left = &mut offsets[width..];
        let mut base = 0usize;
        for ((codes, valid), &length) in codes
            .chunks(TEXT_RUN)
            .zip(valid.chunks(TEXT_RUN))
            .zip(&totals)
        {
            let (out, rest) = std::mem::take(&mut data_left).split_at_mut(length);
            data_left = rest;
            let (ends, rest) = std::mem::take(&mut ends_left).split_at_mut(codes.len() * width);
            ends_left = rest;
            jobs.push((codes, valid, base, out, ends));
            base += length;
        }
        let threads = crate::parallel::threads_for_elements(codes.len());
        let queue = std::sync::Mutex::new(jobs.into_iter());
        let texts = &texts;
        crate::parallel::run_on_pool(threads, &|| loop {
            let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
            let Some((codes, valid, base, out, ends)) = next else {
                return;
            };
            let mut at = 0usize;
            for ((&code, &present), end) in
                codes.iter().zip(valid).zip(ends.chunks_exact_mut(width))
            {
                if present && !texts.is_empty() {
                    let entry = texts[code as usize];
                    out[at..at + entry.len()].copy_from_slice(entry);
                    at += entry.len();
                }
                let to = (base + at) as u64;
                if width == 4 {
                    end.copy_from_slice(&(to as u32).to_le_bytes());
                } else {
                    end.copy_from_slice(&to.to_le_bytes());
                }
            }
        });
    }
    Ok(Value::ResultOk(Box::new(Value::List(Shared::new(vec![
        Value::Bytes(offsets.into()),
        Value::Bytes(data.into()),
    ])))))
}

/// `native_bytes_expand`: the bytes between successive offsets for each code, one after another.
pub(crate) fn bytes_expand(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let (Value::Array(offsets), Value::Array(codes)) = (&operands[1], &operands[2]) else {
        return Err(invalid("expected Array[i64]", span));
    };
    let (ArrayData::I64(offsets), ArrayData::I64(codes)) = (&offsets.data, &codes.data) else {
        return Err(invalid("expected Array[i64]", span));
    };
    let refuse =
        |code: &str, message: &str| Ok(Value::ResultErr(Box::new(bytes_error(code, message))));
    let entries = offsets.len().saturating_sub(1);
    for pair in offsets.windows(2) {
        if pair[0] < 0 || pair[1] < pair[0] || pair[1] as u64 > data.len() as u64 {
            return refuse(
                "E_BYTES_RANGE",
                "the offsets decrease or lie outside the bytes",
            );
        }
    }
    let mut total: u64 = 0;
    for code in codes.iter() {
        if *code < 0 || (*code as u64) >= entries as u64 {
            return refuse("E_BYTES_RANGE", "a code is outside the entries");
        }
        let at = *code as usize;
        total += (offsets[at + 1] - offsets[at]) as u64;
        if total > usize::MAX as u64 / 2 {
            return refuse(
                "E_BYTES_LIMIT",
                "the rows need more memory than the allocation limit allows",
            );
        }
    }
    if !budget.allocate(total as usize) {
        return refuse(
            "E_BYTES_LIMIT",
            "the rows need more memory than the allocation limit allows",
        );
    }
    let mut out = Vec::with_capacity(total as usize);
    for code in codes.iter() {
        let at = *code as usize;
        out.extend_from_slice(&data[offsets[at] as usize..offsets[at + 1] as usize]);
    }
    Ok(Value::ResultOk(Box::new(Value::Bytes(out.into()))))
}

/// `native_bits_unpack`: the first `count` bits of the bytes (least significant bit first) as flags.
pub(crate) fn bits_unpack(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Int(count) = &operands[1] else {
        return Err(invalid("expected Int", span));
    };
    let count = match count.to_i64() {
        Some(count) if count >= 0 && (count as u64) <= (data.len() as u64) * 8 => count as usize,
        _ => {
            return Ok(Value::Array(Shared::new(ArrayValue::vector(
                ArrayData::Bool(Vec::new()),
            ))))
        }
    };
    if !budget.allocate(count) {
        return Err(invalid(
            "the flags need more memory than the allocation limit allows",
            span,
        ));
    }
    let mut flags = Vec::with_capacity(count);
    for byte in &data[..count / 8] {
        for bit in 0..8 {
            flags.push(byte >> bit & 1 == 1);
        }
    }
    for at in (count / 8) * 8..count {
        flags.push(data[at / 8] >> (at % 8) & 1 == 1);
    }
    Ok(Value::Array(Shared::new(ArrayValue::vector(
        ArrayData::Bool(flags),
    ))))
}

/// `native_bits_pack`: the flags packed into bytes, least significant bit first.
pub(crate) fn bits_pack(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Array(array) = &operands[0] else {
        return Err(invalid("expected Array[bool]", span));
    };
    let ArrayData::Bool(flags) = &array.data else {
        return Err(invalid("expected Array[bool]", span));
    };
    let size = flags.len().div_ceil(8);
    if !budget.allocate(size) {
        return Err(invalid(
            "the bytes need more memory than the allocation limit allows",
            span,
        ));
    }
    let mut out = Vec::with_capacity(size);
    let mut groups = flags.chunks_exact(8);
    for group in &mut groups {
        let mut byte = 0u8;
        for (bit, flag) in group.iter().enumerate() {
            byte |= u8::from(*flag) << bit;
        }
        out.push(byte);
    }
    let rest = groups.remainder();
    if !rest.is_empty() {
        let mut byte = 0u8;
        for (bit, flag) in rest.iter().enumerate() {
            byte |= u8::from(*flag) << bit;
        }
        out.push(byte);
    }
    Ok(Value::Bytes(out.into()))
}

/// `native_f64_nonfinite_rows`: the rows of little-endian 4- or 8-byte floats that hold a NaN or an
/// infinity (every bit of the exponent set), in order.
pub(crate) fn nonfinite_rows(operands: &[Value], span: Span) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Int(width) = &operands[1] else {
        return Err(invalid("expected Int", span));
    };
    let mut rows = Vec::new();
    match width.to_i64() {
        Some(8) if data.len() % 8 == 0 => {
            for (row, cell) in data.chunks_exact(8).enumerate() {
                if cell[7] & 0x7f == 0x7f && cell[6] & 0xf0 == 0xf0 {
                    rows.push(row as i64);
                }
            }
        }
        Some(4) if data.len() % 4 == 0 => {
            for (row, cell) in data.chunks_exact(4).enumerate() {
                if cell[3] & 0x7f == 0x7f && cell[2] & 0x80 == 0x80 {
                    rows.push(row as i64);
                }
            }
        }
        _ => {}
    }
    Ok(i64_array(rows))
}

/// `native_f64_infinite_rows`: the rows of little-endian 4- or 8-byte floats that hold an infinity (every bit of the exponent set and a
/// mantissa of zero), in order.
pub(crate) fn infinite_rows(operands: &[Value], span: Span) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Int(width) = &operands[1] else {
        return Err(invalid("expected Int", span));
    };
    let mut rows = Vec::new();
    match width.to_i64() {
        Some(8) if data.len() % 8 == 0 => {
            for (row, cell) in data.chunks_exact(8).enumerate() {
                if cell[7] & 0x7f == 0x7f
                    && cell[6] == 0xf0
                    && cell[..6].iter().all(|byte| *byte == 0)
                {
                    rows.push(row as i64);
                }
            }
        }
        Some(4) if data.len() % 4 == 0 => {
            for (row, cell) in data.chunks_exact(4).enumerate() {
                if cell[3] & 0x7f == 0x7f && cell[2] == 0x80 && cell[0] == 0 && cell[1] == 0 {
                    rows.push(row as i64);
                }
            }
        }
        _ => {}
    }
    Ok(i64_array(rows))
}

/// `native_f64_finite_flags`: for each 4- or 8-byte little-endian float, whether it is finite (no NaN, no infinity); any other width, or bytes
/// that are not a whole number of values, give an empty array.
pub(crate) fn finite_flags(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Int(width) = &operands[1] else {
        return Err(invalid("expected Int", span));
    };
    let width = match width.to_i64() {
        Some(width @ (4 | 8)) if data.len() % width as usize == 0 => width as usize,
        _ => {
            return Ok(Value::Array(Shared::new(ArrayValue::vector(
                ArrayData::Bool(Vec::new()),
            ))))
        }
    };
    let count = data.len() / width;
    if !budget.allocate(count) {
        return Err(invalid(
            "the flags need more memory than the allocation limit allows",
            span,
        ));
    }
    let flags: Vec<bool> = if width == 8 {
        data.chunks_exact(8)
            .map(|cell| !(cell[7] & 0x7f == 0x7f && cell[6] & 0xf0 == 0xf0))
            .collect()
    } else {
        data.chunks_exact(4)
            .map(|cell| !(cell[3] & 0x7f == 0x7f && cell[2] & 0x80 == 0x80))
            .collect()
    };
    Ok(Value::Array(Shared::new(ArrayValue::vector(
        ArrayData::Bool(flags),
    ))))
}

/// `native_f64_blank`: the bytes with every NaN and infinity of 4- or 8-byte little-endian floats set to
/// zero (any other width, or bytes that are not a whole number of values, give the bytes as they are).
pub(crate) fn f64_blank(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Int(width) = &operands[1] else {
        return Err(invalid("expected Int", span));
    };
    let width = match width.to_i64() {
        Some(width @ (4 | 8)) if data.len() % width as usize == 0 => width as usize,
        _ => return Ok(Value::Bytes(data.clone())),
    };
    if !budget.allocate(data.len()) {
        return Err(invalid(
            "the bytes need more memory than the allocation limit allows",
            span,
        ));
    }
    let mut out = data.to_vec();
    if width == 8 {
        for cell in out.chunks_exact_mut(8) {
            if cell[7] & 0x7f == 0x7f && cell[6] & 0xf0 == 0xf0 {
                cell.fill(0);
            }
        }
    } else {
        for cell in out.chunks_exact_mut(4) {
            if cell[3] & 0x7f == 0x7f && cell[2] & 0x80 == 0x80 {
                cell.fill(0);
            }
        }
    }
    Ok(Value::Bytes(out.into()))
}

/// `native_bytes_gather`: the `width` bytes at `start + i * stride` of each of `rows` rows, one after
/// another, each value's bytes reversed when `reverse` is set. Every number is checked against the
/// bytes that are there before anything is allocated; a refusal is an `Err` value.
pub(crate) fn bytes_gather(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let number = |value: &Value| match value {
        Value::Int(n) => Ok(n.to_i64()),
        _ => Err(invalid("expected Int", span)),
    };
    let (start, stride, width, rows) = (
        number(&operands[1])?,
        number(&operands[2])?,
        number(&operands[3])?,
        number(&operands[4])?,
    );
    let reverse = matches!(operands[5], Value::Bool(true));
    let refuse = |message: &str| {
        Ok(Value::ResultErr(Box::new(bytes_error(
            "E_BYTES_RANGE",
            message,
        ))))
    };
    let (Some(start), Some(stride), Some(width), Some(rows)) = (start, stride, width, rows) else {
        return refuse("a number is out of range");
    };
    if start < 0 || stride < 0 || width < 0 || rows < 0 {
        return refuse("a start, stride, width or row count is negative");
    }
    let (start, stride, width, rows) = (start as u64, stride as u64, width as u64, rows as u64);
    let total = match width.checked_mul(rows) {
        Some(total) if total <= usize::MAX as u64 => total as usize,
        _ => return refuse("the rows are too many for the width"),
    };
    if rows > 0 {
        let last = (rows - 1)
            .checked_mul(stride)
            .and_then(|span| span.checked_add(start))
            .and_then(|at| at.checked_add(width));
        match last {
            Some(end) if end <= data.len() as u64 => {}
            _ => return refuse("a row lies outside the bytes"),
        }
    }
    if !budget.allocate(total) {
        return Ok(Value::ResultErr(Box::new(bytes_error(
            "E_BYTES_LIMIT",
            "the rows need more memory than the allocation limit allows",
        ))));
    }
    let (start, stride, width) = (start as usize, stride as usize, width as usize);
    let mut out = vec![0u8; total];
    if width > 0 {
        gather_rows(data, start, stride, width, reverse, &mut out);
    }
    Ok(Value::ResultOk(Box::new(Value::Bytes(Shared::new(out)))))
}

/// Fills `out` with the `width` bytes at `start + row * stride` of each row in turn, on several
/// threads for a long column. The caller has checked that every row lies inside `data`.
fn gather_rows(
    data: &[u8],
    start: usize,
    stride: usize,
    width: usize,
    reverse: bool,
    out: &mut [u8],
) {
    let threads = crate::parallel::threads_for_elements(out.len());
    let done: Result<(), std::convert::Infallible> =
        crate::parallel::for_each_chunk_mut(out, threads, |offset, chunk| {
            // A chunk may begin and end inside a row.
            let (mut row, mut within) = (offset / width, offset % width);
            let mut rest = chunk;
            if within == 0 && !reverse && (width == 8 || width == 4) {
                let whole = rest.len() / width;
                let (head, tail) = rest.split_at_mut(whole * width);
                if width == 8 {
                    for (cell, at) in head.chunks_exact_mut(8).zip(row..) {
                        let from = start + at * stride;
                        cell.copy_from_slice(&data[from..from + 8]);
                    }
                } else {
                    for (cell, at) in head.chunks_exact_mut(4).zip(row..) {
                        let from = start + at * stride;
                        cell.copy_from_slice(&data[from..from + 4]);
                    }
                }
                row += whole;
                rest = tail;
            }
            while !rest.is_empty() {
                let take = (width - within).min(rest.len());
                let (cell, tail) = rest.split_at_mut(take);
                let from = start + row * stride;
                if reverse {
                    for (k, byte) in cell.iter_mut().enumerate() {
                        *byte = data[from + width - 1 - within - k];
                    }
                } else {
                    cell.copy_from_slice(&data[from + within..from + within + take]);
                }
                rest = tail;
                row += 1;
                within = 0;
            }
            Ok(())
        });
    let Ok(()) = done;
}

/// Why a chunk of rows could not be read: the invocation was cancelled, or a row is not text in the encoding (the code and message
/// of the error value).
enum TextFailure {
    Cancelled,
    Bad(&'static str, String),
}

/// The codes of the rows `first` to `first + out.len()`, in a dictionary of their own.
#[allow(clippy::too_many_arguments)]
fn text_chunk(
    data: &[u8],
    offsets: &[i64],
    first: usize,
    out: &mut [i64],
    trim: i64,
    encoding: &str,
    utf8: bool,
    latin1: bool,
    budget: &Budget,
) -> (Dictionary, Result<(), TextFailure>) {
    // Fixed-width text columns repeat their values far more often than they are all different, so the table starts small
    // (it doubles when the distinct values need it) and stays in cache.
    let mut dictionary = Dictionary::for_rows(out.len().min(2048));
    let mut scratch = String::new();
    let mut last: Option<(&[u8], i64)> = None;
    for (at, slot) in out.iter_mut().enumerate() {
        let row = first + at;
        let mut cell = &data[offsets[row] as usize..offsets[row + 1] as usize];
        cell = match trim {
            1 => {
                let keep = cell.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
                &cell[..keep]
            }
            2 => {
                let keep = cell
                    .iter()
                    .rposition(|b| *b != 0 && *b != b' ')
                    .map_or(0, |at| at + 1);
                &cell[..keep]
            }
            3 => {
                let keep = cell.iter().position(|b| *b == 0).unwrap_or(cell.len());
                &cell[..keep]
            }
            _ => cell,
        };
        if let Some((before, code)) = last {
            if before == cell {
                *slot = code;
                continue;
            }
        }
        let code = if utf8 {
            match std::str::from_utf8(cell) {
                Ok(text) => dictionary.code(text),
                Err(error) => {
                    return (
                        dictionary,
                        Err(TextFailure::Bad(
                            "E_ENCODING_INVALID",
                            format!(
                                "row {row} is not valid UTF-8 at byte {}",
                                error.valid_up_to()
                            ),
                        )),
                    );
                }
            }
        } else if latin1 {
            if cell.is_ascii() {
                // SAFETY: ASCII is valid UTF-8, and ISO 8859-1 reads an ASCII byte as itself.
                dictionary.code(unsafe { std::str::from_utf8_unchecked(cell) })
            } else {
                scratch.clear();
                scratch.extend(cell.iter().map(|&b| b as char));
                dictionary.code(&scratch)
            }
        } else {
            match crate::csv_table::decode(cell, encoding, crate::csv_table::EncodingErrors::Strict)
            {
                Ok(text) => match String::from_utf8(text) {
                    Ok(text) => dictionary.code(&text),
                    Err(_) => {
                        return (
                            dictionary,
                            Err(TextFailure::Bad(
                                "E_ENCODING_INVALID",
                                format!("row {row} did not decode"),
                            )),
                        );
                    }
                },
                Err(_) => {
                    return (
                        dictionary,
                        Err(TextFailure::Bad(
                            "E_ENCODING_INVALID",
                            format!(
                                "row {row} is not valid {encoding}, or {encoding} is not an encoding"
                            ),
                        )),
                    );
                }
            }
        };
        *slot = code;
        last = Some((cell, code));
        if row % 4096 == 4095 && budget.is_cancelled() {
            return (dictionary, Err(TextFailure::Cancelled));
        }
    }
    (dictionary, Ok(()))
}

/// `native_pickle_texts` (format 116): the texts of a pickled numpy object array, as a `TextMapping` whose codes (-1 for `None`)
/// have the array's shape. Anything else the pickle holds is an `Err` (`E_PICKLE_SHAPE`), and the package reads it generally.
pub(crate) fn pickle_texts(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    pickle_texts_in(data.as_slice(), budget, span)
}

/// The dictionaries of consecutive chunks of rows (first row, row past the last, dictionary) as
/// one, in the order of the rows; `codes` is rewritten to its codes. A negative code stays.
fn merge_dictionaries(mut parts: Vec<(usize, usize, Dictionary)>, codes: &mut [i64]) -> Dictionary {
    parts.cold_sort_by_key(|(first, _, _)| *first);
    let mut parts = parts.into_iter();
    let (_, _, mut dictionary) = parts.next().unwrap_or((0, 0, Dictionary::for_rows(0)));
    for (first, last, part) in parts {
        let mut remap = Vec::with_capacity(part.ends.len());
        for (code, hash) in part.hashes.iter().enumerate() {
            remap.push(dictionary.code_hashed(part.text(code), *hash));
        }
        for slot in &mut codes[first..last] {
            if *slot >= 0 {
                *slot = remap[*slot as usize];
            }
        }
    }
    dictionary
}

/// The same for a pickle held outside a Guion value (`native_pickle_texts_range` reads one from a file, so the 64 MiB a Bytes
/// value may hold does not limit it): the allocation limit does.
pub fn pickle_texts_in(data: &[u8], budget: &Budget, span: Span) -> Result<Value, RuntimeError> {
    let refuse = |message: String| {
        Ok(Value::ResultErr(Box::new(bytes_error(
            "E_PICKLE_SHAPE",
            message,
        ))))
    };
    let (shape, cells) = match crate::frames_hdf::pickle_texts_within(data, Some(budget)) {
        Ok(found) => found,
        Err(message) => return refuse(message),
    };
    let release = working_space(
        budget,
        cells.len().saturating_mul(24).saturating_add(4096),
        span,
    )?;
    // As in `bytes_text_column`: each chunk of items has a dictionary of its own, and the
    // dictionaries are merged in the order of the chunks, which is the order of first appearance.
    let mut codes = vec![-1i64; cells.len()];
    let kept: std::sync::Mutex<Vec<(usize, usize, Dictionary)>> = std::sync::Mutex::new(Vec::new());
    let threads = crate::parallel::threads_for_elements(cells.len());
    let read = crate::parallel::for_each_chunk_mut(&mut codes, threads, |first, out| {
        let length = out.len();
        let mut dictionary = Dictionary::for_rows(length);
        for (code, cell) in out.iter_mut().zip(&cells[first..first + length]) {
            if let Some((start, length)) = cell {
                let bytes = &data[*start as usize..(*start + *length) as usize];
                *code = dictionary.code(std::str::from_utf8(bytes).map_err(|_| ())?);
            }
        }
        kept.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((first, first + length, dictionary));
        Ok::<(), ()>(())
    });
    if read.is_err() {
        release();
        return refuse("a pickled text is not UTF-8".to_owned());
    }
    let dictionary = merge_dictionaries(
        kept.into_inner().unwrap_or_else(|e| e.into_inner()),
        &mut codes,
    );
    release();
    let array = ArrayValue::new(shape, ArrayData::I64(codes))
        .map_err(|(code, message)| RuntimeError::new(code, message, span))?;
    charge_allocation(
        budget,
        text_list_allocation(dictionary.ends.len(), dictionary.bytes.len())
            .saturating_add(array.data.len().saturating_mul(8)),
        span,
    )?;
    let unique = Value::List(Shared::new(
        (0..dictionary.ends.len())
            .map(|code| Value::Text(dictionary.text(code).into()))
            .collect(),
    ));
    Ok(Value::ResultOk(Box::new(Value::Record(
        "TextMapping".into(),
        Shared::new(vec![Value::Array(Shared::new(array)), unique]),
    ))))
}

/// `native_bytes_text_column`: the text between successive offsets as a dictionary and codes.
pub(crate) fn bytes_text_column(
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Bytes(data) = &operands[0] else {
        return Err(invalid("expected Bytes", span));
    };
    let Value::Array(array) = &operands[1] else {
        return Err(invalid("expected Array[i64]", span));
    };
    let ArrayData::I64(offsets) = &array.data else {
        return Err(invalid("expected Array[i64]", span));
    };
    let encoding = text_arg(&operands[2], span)?;
    let trim = int_arg(&operands[3], span)?;
    let refuse =
        |code: &str, message: String| Ok(Value::ResultErr(Box::new(bytes_error(code, message))));
    if !(0..=3).contains(&trim) {
        return refuse("E_BYTES_RANGE", format!("trim {trim} is not 0 to 3"));
    }
    if offsets.is_empty() {
        return refuse("E_BYTES_RANGE", "there are no offsets".to_owned());
    }
    // Every offset is checked before anything is allocated for the rows.
    let mut previous = 0i64;
    for (at, &offset) in offsets.iter().enumerate() {
        if offset < 0 || offset as u64 > data.len() as u64 || (at > 0 && offset < previous) {
            return refuse(
                "E_BYTES_RANGE",
                format!(
                    "offset {at} ({offset}) is outside the {} bytes or before the one before it",
                    data.len()
                ),
            );
        }
        previous = offset;
    }
    let rows = offsets.len() - 1;
    let release = working_space(budget, rows.saturating_mul(64).saturating_add(4096), span)?;
    let utf8 = crate::csv_table::is_utf8(&encoding);
    let latin1 = matches!(
        encoding
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-")
            .as_str(),
        "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" | "l1" | "8859" | "cp819"
    );
    // The rows are read in chunks (one chunk, on this thread, for a short column), each with a dictionary of its own; the dictionaries are
    // then merged in the order of the chunks, which is the order of first appearance in the rows, so the result is the one a single
    // thread gives.
    let threads = crate::parallel::threads_for_elements(rows);
    let mut codes = vec![0i64; rows];
    let kept: std::sync::Mutex<Vec<(usize, usize, Dictionary)>> = std::sync::Mutex::new(Vec::new());
    let read = crate::parallel::for_each_chunk_mut(&mut codes, threads, |first, out| {
        let length = out.len();
        let (dictionary, found) = text_chunk(
            data, offsets, first, out, trim, &encoding, utf8, latin1, budget,
        );
        found?;
        kept.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((first, first + length, dictionary));
        Ok(())
    });
    if let Err(failure) = read {
        release();
        return match failure {
            TextFailure::Cancelled => Err(RuntimeError::new(
                "R_CANCELLED",
                "the invocation was stopped while it read text",
                span,
            )),
            TextFailure::Bad(code, message) => refuse(code, message),
        };
    }
    let dictionary = merge_dictionaries(
        kept.into_inner().unwrap_or_else(|e| e.into_inner()),
        &mut codes,
    );
    let value = mapping_value(dictionary, codes, budget, span);
    release();
    Ok(Value::ResultOk(Box::new(value?)))
}

pub fn run_text(
    function: FramesFunction,
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    match function {
        FramesFunction::TextEntryInts => {
            let entries = entries_of(&operands[0], span)?;
            let op = int_arg(&operands[1], span)?;
            charge_allocation(
                budget,
                entries.len().saturating_mul(8).saturating_add(64),
                span,
            )?;
            let each: fn(&str) -> i64 = match op {
                0 => |entry| entry.chars().count() as i64,
                1 => |entry| mix(siphash24(entry.as_bytes())) as i64,
                _ => return Err(invalid("unknown text operation", span)),
            };
            let threads = crate::parallel::threads_for_elements(entries.len());
            let out: Vec<i64> = if threads <= 1 {
                entries.iter().map(|entry| each(entry)).collect()
            } else {
                let size = entries.len().div_ceil(threads);
                std::thread::scope(|scope| {
                    let handles: Vec<_> = entries
                        .chunks(size)
                        .map(|part| {
                            scope.spawn(move || {
                                part.iter().map(|entry| each(entry)).collect::<Vec<i64>>()
                            })
                        })
                        .collect();
                    let mut out = Vec::with_capacity(entries.len());
                    for handle in handles {
                        out.extend(handle.join().expect("a text thread"));
                    }
                    out
                })
            };
            Ok(i64_array(out))
        }
        FramesFunction::TextEntryMap => {
            let entries = entries_of(&operands[0], span)?;
            let op = int_arg(&operands[1], span)?;
            let first = text_arg(&operands[2], span)?;
            let second = text_arg(&operands[3], span)?;
            let ints = ints_arg(&operands[4], span)?;
            let release = working_space(budget, entries.len().saturating_mul(64), span)?;
            let mapper: Mapper = match (op, ints.as_slice()) {
                (0, [count]) => {
                    let count = *count;
                    Box::new(move |entry, out| replace_literal(entry, &first, &second, count, out))
                }
                (1, [has_start, start, has_stop, stop, step]) => {
                    let start = (*has_start != 0).then_some(*start);
                    let stop = (*has_stop != 0).then_some(*stop);
                    let step = *step;
                    Box::new(move |entry, out| step_slice(entry, start, stop, step, out))
                }
                _ => {
                    release();
                    return Err(invalid("unknown text operation", span));
                }
            };
            let value = map_entries(&entries, &*mapper, budget, span);
            release();
            value
        }
        FramesFunction::TextEntryMask => {
            let entries = entries_of(&operands[0], span)?;
            let pattern = text_arg(&operands[1], span)?;
            let flags = int_arg(&operands[2], span)?;
            charge_allocation(budget, entries.len().saturating_add(64), span)?;
            let compiled = match crate::compile_regex(&pattern, flags, false) {
                Ok(compiled) => compiled,
                Err(failure) => {
                    return Ok(Value::ResultErr(Box::new(Value::Text(
                        failure.message.as_str().into(),
                    ))));
                }
            };
            let mut hits = Vec::with_capacity(entries.len());
            for entry in entries {
                match compiled.is_match_at(entry, 0) {
                    Ok(found) => hits.push(found),
                    Err(error) => {
                        return Ok(Value::ResultErr(Box::new(Value::Text(
                            error.message.as_str().into(),
                        ))));
                    }
                }
            }
            Ok(Value::ResultOk(Box::new(Value::Array(Shared::new(
                ArrayValue::vector(ArrayData::Bool(hits)),
            )))))
        }
        FramesFunction::TextDictionary => {
            let entries = entries_of(&operands[0], span)?;
            let release = working_space(budget, entries.len().saturating_mul(64), span)?;
            let mut dictionary = Dictionary::for_rows(entries.len());
            let codes: Vec<i64> = entries.iter().map(|entry| dictionary.code(entry)).collect();
            let value = mapping_value(dictionary, codes, budget, span);
            release();
            value
        }
        FramesFunction::FormatInstants => {
            let Value::Array(array) = &operands[0] else {
                return Err(invalid("expected Array[i64]", span));
            };
            let ArrayData::I64(micros) = &array.data else {
                return Err(invalid("expected Array[i64]", span));
            };
            let format = text_arg(&operands[1], span)?;
            if !directives_supported(&format) {
                return Ok(Value::OptionNone);
            }
            let release = working_space(budget, micros.len().saturating_mul(64), span)?;
            let mut dictionary = Dictionary::for_rows(micros.len());
            let mut codes = Vec::with_capacity(micros.len());
            let mut text = String::with_capacity(format.len() + 8);
            let mut previous: Option<(i64, i64)> = None;
            for value in micros.iter() {
                // Equal instants repeat in sorted columns; the previous code is reused.
                if let Some((last, code)) = previous {
                    if last == *value {
                        codes.push(code);
                        continue;
                    }
                }
                text.clear();
                if !format_one(*value, &format, &mut text) {
                    release();
                    return Ok(Value::OptionNone);
                }
                let code = dictionary.code(&text);
                previous = Some((*value, code));
                codes.push(code);
            }
            let value = mapping_value(dictionary, codes, budget, span);
            release();
            Ok(Value::OptionSome(Box::new(value?)))
        }
        _ => Err(invalid("not a text function", span)),
    }
}

/// Why bytes and offsets are not a column of texts.
pub(crate) enum Unfit {
    Encoding,
    Offsets,
}

/// `data` as text, when it is UTF-8 and `offsets` go up through it from a row's first character
/// to the next. It is looked at once, in ranges, one a thread.
pub(crate) fn checked_text<'a>(data: &'a [u8], offsets: &[i64]) -> Result<&'a str, Unfit> {
    // Whether a character starts at `at`, as `str::is_char_boundary` answers.
    let boundary = |at: i64| {
        at >= 0
            && data
                .get(at as usize)
                .map_or(at as u64 == data.len() as u64, |&b| (b as i8) >= -0x40)
    };
    let rows = offsets.len().saturating_sub(1);
    let rising = !offsets.is_empty()
        && offsets[0] >= 0
        && offsets[rows] as u64 <= data.len() as u64
        && crate::frames_packed::in_ranges(rows, |range| {
            offsets[range.start..=range.end]
                .windows(2)
                .all(|pair| pair[0] <= pair[1])
        })
        .into_iter()
        .all(|held| held);
    // The bytes of each range of rows are UTF-8 on their own when a character starts at both of
    // its ends; the first and last ranges take what no row names with them. So the whole is.
    let sound = rising
        && boundary(offsets[rows])
        && if rows == 0 {
            std::str::from_utf8(data).is_ok()
        } else {
            crate::frames_packed::in_ranges(rows, |range| {
                let first = if range.start == 0 {
                    0
                } else {
                    offsets[range.start] as usize
                };
                let last = if range.end == rows {
                    data.len()
                } else {
                    offsets[range.end] as usize
                };
                offsets[range.clone()].iter().all(|&at| boundary(at))
                    && std::str::from_utf8(&data[first..last]).is_ok()
            })
            .into_iter()
            .all(|held| held)
        };
    if !sound {
        return Err(if std::str::from_utf8(data).is_err() {
            Unfit::Encoding
        } else {
            Unfit::Offsets
        });
    }
    // SAFETY: the ranges `0..offsets[a]`, `offsets[a]..offsets[b]`, ..., `..data.len()` cover
    // `data` end to end, rising offsets giving no gap, and each was found to be UTF-8 above;
    // UTF-8 strings joined end to end are UTF-8.
    Ok(unsafe { std::str::from_utf8_unchecked(data) })
}

#[cfg(test)]
mod checked_text_tests {
    use super::{checked_text, Unfit};

    /// The check in ranges answers as reading the whole and each offset would.
    #[test]
    fn checked_text_answers_as_the_whole_read() {
        let rows = if cfg!(miri) { 200 } else { 300_000 };
        let mut data = Vec::new();
        let mut offsets = vec![0i64];
        for row in 0..rows {
            data.extend_from_slice(["a", "é€", "", "🎈x"][row % 4].as_bytes());
            offsets.push(data.len() as i64);
        }
        let holds = |data: &[u8], offsets: &[i64]| match checked_text(data, offsets) {
            Ok(text) => {
                assert_eq!(text.as_bytes(), data);
                0
            }
            Err(Unfit::Encoding) => 1,
            Err(Unfit::Offsets) => 2,
        };
        assert_eq!(holds(&data, &offsets), 0);
        assert_eq!(holds(&data, &offsets[3..9]), 0);
        assert_eq!(holds(&data, &[0]), 0);
        assert_eq!(holds(b"", &[0]), 0);
        assert_eq!(holds(&data, &[]), 2);
        for at in [0, 1, rows / 2, rows - 1] {
            let mut bad = data.clone();
            bad[offsets[at] as usize] = 0xff;
            assert_eq!(holds(&bad, &offsets), 1);
            let mut off = offsets.clone();
            off[at] = -1;
            assert_eq!(holds(&data, &off), 2);
            off[at] = data.len() as i64 + 1;
            assert_eq!(holds(&data, &off), 2);
        }
        // the second row is `é€`: one past its first byte is inside a character
        let mut inside = offsets.clone();
        inside[1] += 1;
        assert_eq!(holds(&data, &inside), 2);
        let mut falling = offsets.clone();
        falling.swap(1, 2);
        assert_eq!(holds(&data, &falling), 2);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    /// A million fixed-width cells of a thousand distinct values, read on one thread and on all of them.
    #[test]
    #[ignore]
    fn text_column_of_a_million_rows() {
        let (rows, width) = (1_000_000usize, 16usize);
        let mut data = vec![b' '; rows * width];
        let mut state = 88172645463325252u64;
        for row in 0..rows {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let text = format!("city number {}", state % 1000);
            data[row * width..row * width + text.len()].copy_from_slice(text.as_bytes());
        }
        let offsets: Vec<i64> = (0..=rows).map(|row| (row * width) as i64).collect();
        for (label, encoding, threads) in [
            ("latin-1, one thread", "latin-1", 1usize),
            ("latin-1, all threads", "latin-1", 0),
            ("utf-8, all threads", "utf-8", 0),
        ] {
            let budget = Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
            let operands = [
                Value::Bytes(Shared::new(data.clone())),
                i64_array(offsets.clone()),
                Value::Text(encoding.into()),
                Value::Int(guion_model::BigInt::from_i64(2)),
            ];
            let mut best = std::time::Duration::MAX;
            for _ in 0..7 {
                let start = Instant::now();
                let result = if threads == 0 {
                    bytes_text_column(&operands, &budget, Span::default())
                } else {
                    crate::parallel::with_forced_threads(threads, || {
                        bytes_text_column(&operands, &budget, Span::default())
                    })
                };
                best = best.min(start.elapsed());
                assert!(matches!(result, Ok(Value::ResultOk(_))));
            }
            eprintln!("{label}: {best:?}");
        }
    }

    #[test]
    #[ignore]
    fn distinct_dictionary_cost() {
        let texts: Vec<String> = (0..1_000_000)
            .map(|i| format!("2023-11-14 22:{:02}:{:02}.{:06}", i % 60, (i / 60) % 60, i))
            .collect();
        let start = Instant::now();
        let mut dictionary = Dictionary::for_rows(texts.len());
        let codes: Vec<i64> = texts.iter().map(|t| dictionary.code(t)).collect();
        eprintln!("dictionary {:?}", start.elapsed());
        let start = Instant::now();
        let values: Vec<Value> = (0..dictionary.ends.len())
            .map(|code| Value::Text(dictionary.text(code).into()))
            .collect();
        eprintln!("values {:?}", start.elapsed());
        let start = Instant::now();
        drop(values);
        drop(codes);
        eprintln!("drop {:?}", start.elapsed());
    }
}

#[cfg(test)]
mod chunked_reads {
    use super::*;

    /// `map_entries` against the plain way: a map from text to code, filled in order.
    #[test]
    fn mapped_entries_are_numbered_by_first_appearance_whatever_the_threads() {
        for (rows, distinct) in [
            (0usize, 1u64),
            (1, 1),
            (150_001, 7),
            (150_001, 40_000),
            (150_001, u64::MAX),
        ] {
            let mut random = Random(rows as u64 + 5);
            let entries: Vec<String> = (0..rows)
                .map(|_| format!("é-{}-x", random.next() % distinct))
                .collect();
            let borrowed: Vec<&str> = entries.iter().map(String::as_str).collect();
            let mut known = std::collections::HashMap::new();
            let mut unique = Vec::new();
            let mut codes = Vec::new();
            for entry in &entries {
                let made = entry.replace('-', "/");
                codes.push(*known.entry(made.clone()).or_insert_with(|| {
                    unique.push(Value::Text(made.as_str().into()));
                    unique.len() as i64 - 1
                }));
            }
            let expected = Value::Record(
                "TextMapping".into(),
                Shared::new(vec![i64_array(codes), Value::List(Shared::new(unique))]),
            );
            let mut charges = Vec::new();
            for threads in [1, 2, 5, 8] {
                let budget =
                    Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
                let before = budget.allocation_headroom();
                let made = crate::parallel::with_forced_threads(threads, || {
                    map_entries(
                        &borrowed,
                        &|entry, out| replace_literal(entry, "-", "/", -1, out),
                        &budget,
                        Span::default(),
                    )
                })
                .expect("no runtime error");
                assert!(
                    made == expected,
                    "{rows} rows, {distinct} distinct, {threads} threads"
                );
                charges.push(before - budget.allocation_headroom());
            }
            assert!(
                charges.iter().all(|charge| *charge == charges[0]),
                "{charges:?}"
            );
        }
    }

    /// A xorshift generator, so the inputs are the same on every run.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// The result of `native_bytes_text_column` on `rows` fixed-width cells of random bytes.
    fn read(
        data: Vec<u8>,
        width: usize,
        encoding: &str,
        trim: i64,
        threads: usize,
    ) -> Result<String, String> {
        let rows = data.len() / width;
        let offsets: Vec<i64> = (0..=rows).map(|row| (row * width) as i64).collect();
        let budget = Budget::new(u64::MAX, usize::MAX, crate::CancellationToken::new(), None);
        let operands = [
            Value::Bytes(Shared::new(data)),
            i64_array(offsets),
            Value::Text(encoding.into()),
            Value::Int(guion_model::BigInt::from_i64(trim)),
        ];
        let result = crate::parallel::with_forced_threads(threads, || {
            bytes_text_column(&operands, &budget, Span::default())
        })
        .expect("no runtime error");
        match result {
            Value::ResultOk(mapping) => Ok(format!("{mapping:?}")),
            Value::ResultErr(error) => Err(format!("{error:?}")),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// Cells drawn from a few hundred distinct values, with some noise, mostly short and padded.
    fn cells(seed: u64, rows: usize, width: usize, distinct: u64, ascii: bool) -> Vec<u8> {
        let mut random = Random(seed);
        let mut data = vec![0u8; rows * width];
        for row in 0..rows {
            let value = random.next() % distinct;
            let cell = &mut data[row * width..(row + 1) * width];
            let text = format!("v{value}-{}", value * 31 % 977);
            for (at, byte) in cell.iter_mut().enumerate() {
                *byte = if at < text.len() {
                    text.as_bytes()[at]
                } else if at % 3 == 0 {
                    b' '
                } else {
                    0
                };
            }
            if !ascii && value.is_multiple_of(7) {
                cell[width - 1] = 0xE9;
            }
        }
        data
    }

    #[test]
    fn the_chunked_read_gives_what_one_thread_gives() {
        for (seed, width, distinct, encoding, trim, ascii) in [
            (1, 8, 40, "latin-1", 2, true),
            (2, 12, 1000, "latin-1", 2, false),
            (3, 6, 90_000, "latin-1", 3, true),
            (4, 10, 300, "utf-8", 1, true),
            (5, 9, 2_500, "windows-1252", 2, false),
            (6, 5, 1, "latin-1", 0, true),
        ] {
            let data = cells(seed, 330_000, width, distinct, ascii);
            let one = read(data.clone(), width, encoding, trim, 1);
            for threads in [2, 5, 8] {
                let many = read(data.clone(), width, encoding, trim, threads);
                assert_eq!(one, many, "{encoding} width {width} threads {threads}");
            }
        }
    }

    #[test]
    fn the_first_bad_row_is_the_one_reported_whatever_the_chunks() {
        let mut data = cells(9, 400_000, 8, 50, true);
        // Two bad rows (invalid UTF-8), the lower one in a later chunk than row 0.
        data[8 * 150_000] = 0xFF;
        data[8 * 390_000] = 0xFF;
        let one = read(data.clone(), 8, "utf-8", 2, 1);
        assert!(one
            .as_ref()
            .is_err_and(|message| message.contains("row 150000")));
        for threads in [2, 4, 8] {
            assert_eq!(one, read(data.clone(), 8, "utf-8", 2, threads));
        }
    }
}
