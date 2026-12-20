//! The `ARROW:schema` entry of a Parquet file's key-value metadata: the Arrow schema a writer such as pyarrow stores
//! (base64 of an Arrow IPC schema message) so that types Parquet has no name for come back as themselves.
//!
//! The reader takes two things from it: a column of `duration` type (Parquet stores it as a plain INT64) and the time zone
//! name of a timestamp. The writer adds the entry when a column holds a duration, as pyarrow does, so pyarrow, pandas and
//! polars read the column back as a duration. Everything read here is bounds-checked: a damaged entry is ignored.

use super::metadata::FileMetaData;
use super::{ColumnView, Kind};
use guion_vm_core::{base64_standard_decode, base64_standard_encode};
use std::cell::Cell;
use std::collections::HashMap;

/// The `offsets` code a duration column carries in a leaf: 20 seconds, 21 milliseconds, 22 microseconds, 23 nanoseconds.
pub const DURATION_BASE: i64 = 20;

/// What the Arrow schema says about one stored column (a leaf of the file's schema).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// The unit of a duration (0 seconds to 3 nanoseconds).
    pub duration: Option<i64>,
    /// The time zone of a timestamp.
    pub zone: Option<String>,
}

const MAX_DEPTH: usize = 64;
const MAX_FIELDS: usize = 1 << 20;

// ---- reading ------------------------------------------------------------------------------

/// A flatbuffer's bytes and the budget for the whole walk. Offsets in a flatbuffer may all point at one place, so bounds on
/// each step do not bound the total work: every table visited, every vector entry followed and every byte of a name copied
/// spends from one budget, set from the length of the entry (an honest schema's tables do not overlap, so it cannot visit
/// more than its own size). When the budget runs out the whole entry is ignored.
struct Fb<'a> {
    bytes: &'a [u8],
    budget: Cell<usize>,
    spent_out: Cell<bool>,
}

impl<'a> Fb<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Fb {
            bytes,
            budget: Cell::new(bytes.len()),
            spent_out: Cell::new(false),
        }
    }
    /// Spends `cost` from the budget; `None` (and the entry is dropped) when it is gone.
    fn spend(&self, cost: usize) -> Option<()> {
        let left = self.budget.get();
        if cost > left {
            self.spent_out.set(true);
            self.budget.set(0);
            return None;
        }
        self.budget.set(left - cost);
        Some(())
    }
    fn u8_at(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }
    fn u16_at(&self, at: usize) -> Option<u16> {
        let bytes = self.bytes.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    fn u32_at(&self, at: usize) -> Option<u32> {
        let bytes = self.bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    /// Where field `id` of the table at `table` is stored, or `None` when the table does not hold it.
    fn field(&self, table: usize, id: usize) -> Option<usize> {
        let back = self.u32_at(table)? as i32;
        let vtable = (table as i64).checked_sub(i64::from(back))?;
        let vtable = usize::try_from(vtable).ok()?;
        let size = self.u16_at(vtable)? as usize;
        let slot = 4 + id * 2;
        if slot + 2 > size {
            return None;
        }
        let offset = self.u16_at(vtable + slot)? as usize;
        if offset == 0 {
            return None;
        }
        table.checked_add(offset)
    }
    /// Follows the offset stored at `at`.
    fn follow(&self, at: usize) -> Option<usize> {
        at.checked_add(self.u32_at(at)? as usize)
    }
    fn table_field(&self, table: usize, id: usize) -> Option<usize> {
        self.follow(self.field(table, id)?)
    }
    /// A name, copied; its bytes are spent from the budget.
    fn string_field(&self, table: usize, id: usize) -> Option<String> {
        let at = self.table_field(table, id)?;
        let len = self.u32_at(at)? as usize;
        let start = at.checked_add(4)?;
        let bytes = self.bytes.get(start..start.checked_add(len)?)?;
        self.spend(len)?;
        String::from_utf8(bytes.to_vec()).ok()
    }
    /// A vector-of-tables field as (where its entries start, how many); no entry is read or collected.
    fn table_vector(&self, table: usize, id: usize) -> Option<(usize, usize)> {
        let at = self.table_field(table, id)?;
        let len = self.u32_at(at)? as usize;
        let first = at.checked_add(4)?;
        if first.checked_add(len.checked_mul(4)?)? > self.bytes.len() {
            return None;
        }
        Some((first, len))
    }
    /// The table the entry `index` of a vector points at; each entry followed spends one from the budget.
    fn entry(&self, first: usize, index: usize) -> Option<usize> {
        self.spend(1)?;
        self.follow(first + index * 4)
    }
}

/// One field's stored columns, in Parquet's order: a list contributes its element, a struct its fields, a map its key and
/// its value. `None` when the field is shaped in a way this does not follow (or the budget is gone).
fn leaves(fb: &Fb<'_>, field: usize, depth: usize, out: &mut Vec<Hint>) -> Option<()> {
    if depth > MAX_DEPTH || out.len() > MAX_FIELDS {
        return None;
    }
    // each table visited
    fb.spend(1)?;
    let kind = fb.field(field, 2).and_then(|at| fb.u8_at(at)).unwrap_or(0);
    match kind {
        // List, LargeList, FixedSizeList, Struct_, Map: the children hold the leaves.
        12 | 16 | 21 | 13 | 17 => {
            let (first, len) = fb.table_vector(field, 5)?;
            if len == 0 {
                return None;
            }
            for index in 0..len {
                let child = fb.entry(first, index)?;
                leaves(fb, child, depth + 1, out)?;
            }
            Some(())
        }
        // Union, run-end-encoded and the types without a leaf of their own.
        14 | 22 | 23 => None,
        18 => {
            let table = fb.table_field(field, 3)?;
            // a Duration's unit defaults to milliseconds
            let unit = fb.field(table, 0).and_then(|at| fb.u16_at(at)).unwrap_or(1);
            out.push(Hint {
                duration: Some(i64::from(unit.min(3))),
                zone: None,
            });
            Some(())
        }
        10 => {
            let zone = fb
                .field(field, 3)
                .and_then(|_| fb.table_field(field, 3))
                .and_then(|table| fb.string_field(table, 1))
                .filter(|zone| !zone.is_empty());
            out.push(Hint {
                duration: None,
                zone,
            });
            Some(())
        }
        _ => {
            out.push(Hint::default());
            Some(())
        }
    }
}

/// The hints of every top-level column named in the file's `ARROW:schema`, by name (the first of a repeated name), each
/// with one entry per stored column. A column the schema describes in a way that does not match is left out; an entry that
/// is damaged, or that walks more than its own size allows, is ignored whole.
pub fn read_hints(meta: &FileMetaData) -> HashMap<String, Vec<Hint>> {
    let mut found = HashMap::new();
    for (key, value) in &meta.key_value {
        if key != "ARROW:schema" {
            continue;
        }
        let Some(bytes) = base64_standard_decode(value.trim()) else {
            continue;
        };
        let fb = Fb::new(&bytes);
        if let Some((first, len)) = schema_fields(&fb) {
            for index in 0..len {
                let Some(field) = fb.entry(first, index) else {
                    break;
                };
                let Some(name) = fb.string_field(field, 0) else {
                    if fb.spent_out.get() {
                        break;
                    }
                    continue;
                };
                let mut hints = Vec::new();
                if leaves(&fb, field, 0, &mut hints).is_some() {
                    found.entry(name).or_insert(hints);
                }
                if fb.spent_out.get() {
                    break;
                }
            }
        }
        if fb.spent_out.get() {
            found.clear();
        }
        break;
    }
    found
}

fn schema_fields(fb: &Fb<'_>) -> Option<(usize, usize)> {
    // An encapsulated message: a continuation marker, the length, then the message; older writers leave the marker out.
    let start = if fb.u32_at(0)? == 0xFFFF_FFFF { 8 } else { 4 };
    let message = fb.follow(start)?;
    // the header is a Schema
    if fb.field(message, 1).and_then(|at| fb.u8_at(at))? != 1 {
        return None;
    }
    let schema = fb.table_field(message, 2)?;
    fb.table_vector(schema, 1)
}

// ---- writing ------------------------------------------------------------------------------

/// A flatbuffer written front to back: a table is written before the tables it points at, and a pointer is patched once
/// its target is written.
struct Out {
    buf: Vec<u8>,
}

enum Slot {
    Ref,
    I16(i16),
    U8(u8),
    I32(i32),
}

impl Out {
    fn align(&mut self, to: usize) {
        while !self.buf.len().is_multiple_of(to) {
            self.buf.push(0);
        }
    }
    /// Writes a table with the given `(field id, slot)` pairs and returns its position and the position of each `Ref`.
    fn table(&mut self, slots: &[(usize, Slot)]) -> (usize, Vec<usize>) {
        let count = slots.iter().map(|(id, _)| id + 1).max().unwrap_or(0);
        // lay the fields out: four-byte ones, then two-byte, then one-byte
        let mut offsets = vec![0u16; count];
        let mut at = 4usize;
        for width in [4usize, 2, 1] {
            for (id, slot) in slots {
                let size = match slot {
                    Slot::Ref | Slot::I32(_) => 4,
                    Slot::I16(_) => 2,
                    Slot::U8(_) => 1,
                };
                if size == width {
                    offsets[*id] = at as u16;
                    at += size;
                }
            }
        }
        let table_size = at.div_ceil(4) * 4;
        let vtable_size = 4 + count * 2;
        // the vtable first, then the table at a position divisible by four (and by eight for none of the fields needs it)
        self.align(4);
        let vtable = self.buf.len();
        self.buf
            .extend_from_slice(&(vtable_size as u16).to_le_bytes());
        self.buf
            .extend_from_slice(&(table_size as u16).to_le_bytes());
        for offset in &offsets {
            self.buf.extend_from_slice(&offset.to_le_bytes());
        }
        self.align(4);
        let table = self.buf.len();
        self.buf
            .extend_from_slice(&((table - vtable) as i32).to_le_bytes());
        self.buf.resize(table + table_size, 0);
        let mut refs = Vec::new();
        for (id, slot) in slots {
            let place = table + offsets[*id] as usize;
            match slot {
                Slot::Ref => refs.push(place),
                Slot::I16(value) => {
                    self.buf[place..place + 2].copy_from_slice(&value.to_le_bytes())
                }
                Slot::U8(value) => self.buf[place] = *value,
                Slot::I32(value) => {
                    self.buf[place..place + 4].copy_from_slice(&value.to_le_bytes())
                }
            }
        }
        (table, refs)
    }
    fn point(&mut self, place: usize, target: usize) {
        let distance = (target - place) as u32;
        self.buf[place..place + 4].copy_from_slice(&distance.to_le_bytes());
    }
    fn string(&mut self, text: &str) -> usize {
        self.align(4);
        let at = self.buf.len();
        self.buf
            .extend_from_slice(&(text.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(text.as_bytes());
        self.buf.push(0);
        at
    }
}

fn unit_of(code: i64) -> i16 {
    // seconds 0, milliseconds 1, microseconds 2, nanoseconds 3
    (code - DURATION_BASE).clamp(0, 3) as i16
}

/// Writes one Arrow field for `view` and returns its table position.
fn write_field(out: &mut Out, view: &ColumnView<'_>, name: &str, nullable: bool) -> usize {
    let unit = view.offsets.first().copied().unwrap_or(0);
    // (type id, the type's own slots)
    let (type_id, type_slots): (u8, Option<Vec<(usize, Slot)>>) = match view.kind {
        Kind::I64 => match unit {
            12 => (9, Some(vec![(0, Slot::I16(2)), (1, Slot::I32(64))])),
            13 => (9, Some(vec![(0, Slot::I16(3)), (1, Slot::I32(64))])),
            DURATION_BASE..=23 => (18, Some(vec![(0, Slot::I16(unit_of(unit)))])),
            _ => (2, Some(vec![(0, Slot::I32(64)), (1, Slot::U8(1))])),
        },
        Kind::F64 => (3, Some(vec![(0, Slot::I16(2))])),
        Kind::Bool => (6, None),
        Kind::Text => (5, None),
        Kind::Bytes => (4, None),
        Kind::Timestamp => {
            let code = match unit {
                1 => 1,
                3 => 3,
                _ => 2,
            };
            let mut slots = vec![(0, Slot::I16(code))];
            if !view.dictionary.is_empty() {
                slots.push((1, Slot::Ref));
            }
            (10, Some(slots))
        }
        Kind::List => (12, None),
        Kind::Struct => (13, None),
        Kind::Map => (17, None),
    };
    let (field, refs) = out.table(&[
        (0, Slot::Ref),
        (1, Slot::U8(u8::from(nullable))),
        (2, Slot::U8(type_id)),
        (3, Slot::Ref),
        (5, Slot::Ref),
    ]);
    let name_at = out.string(name);
    out.point(refs[0], name_at);
    // the type table
    let slots = type_slots.unwrap_or_default();
    let (type_table, type_refs) = out.table(&slots);
    out.point(refs[1], type_table);
    if type_id == 10 {
        if let (Some(zone), Some(place)) = (view.dictionary.first(), type_refs.first()) {
            let at = out.string(zone);
            out.point(*place, at);
        }
    }
    // the children: a vector of field tables
    let kids: Vec<(&ColumnView<'_>, String, bool)> = match view.kind {
        Kind::List => vec![(&view.children[0], "element".to_owned(), true)],
        Kind::Struct => view
            .children
            .iter()
            .map(|child| (child, child.name.to_owned(), true))
            .collect(),
        Kind::Map => vec![(&view.children[0], "key".to_owned(), false)],
        _ => Vec::new(),
    };
    let is_map = view.kind == Kind::Map;
    let child_count = if is_map { 1 } else { kids.len() };
    out.align(4);
    let vector = out.buf.len();
    out.buf
        .extend_from_slice(&(child_count as u32).to_le_bytes());
    let first = out.buf.len();
    out.buf.resize(first + child_count * 4, 0);
    out.point(refs[2], vector);
    if is_map {
        // a map holds one struct "entries" of its key (not nullable) and its value
        let entries = write_entries(out, view);
        out.point(first, entries);
    } else {
        for (index, (child, child_name, nullable)) in kids.iter().enumerate() {
            let at = write_field(out, child, child_name, *nullable);
            out.point(first + index * 4, at);
        }
    }
    field
}

/// The `entries` struct of a map: its key field (not nullable) and its value field.
fn write_entries(out: &mut Out, view: &ColumnView<'_>) -> usize {
    let (field, refs) = out.table(&[
        (0, Slot::Ref),
        (1, Slot::U8(0)),
        (2, Slot::U8(13)),
        (3, Slot::Ref),
        (5, Slot::Ref),
    ]);
    let name_at = out.string("entries");
    out.point(refs[0], name_at);
    let (struct_table, _) = out.table(&[]);
    out.point(refs[1], struct_table);
    out.align(4);
    let vector = out.buf.len();
    out.buf.extend_from_slice(&2u32.to_le_bytes());
    let first = out.buf.len();
    out.buf.resize(first + 8, 0);
    out.point(refs[2], vector);
    let key = write_field(out, &view.children[0], "key", false);
    out.point(first, key);
    let value = write_field(out, &view.children[1], "value", true);
    out.point(first + 4, value);
    field
}

fn has_duration(view: &ColumnView<'_>) -> bool {
    (view.kind == Kind::I64
        && (DURATION_BASE..=23).contains(&view.offsets.first().copied().unwrap_or(0)))
        || view.children.iter().any(has_duration)
}

/// The `ARROW:schema` entry for `columns`, or `None` when no column holds a duration (a file with no such column needs
/// none, and keeps being written as before).
pub fn schema_entry(columns: &[ColumnView<'_>]) -> Option<(String, String)> {
    if !columns.iter().any(has_duration) {
        return None;
    }
    let mut out = Out { buf: vec![0; 4] };
    // Message { version: V5, header_type: Schema, header: Schema }
    let (message, message_refs) = out.table(&[(0, Slot::I16(4)), (1, Slot::U8(1)), (2, Slot::Ref)]);
    let (schema, schema_refs) = out.table(&[(1, Slot::Ref)]);
    out.point(message_refs[0], schema);
    out.align(4);
    let vector = out.buf.len();
    out.buf
        .extend_from_slice(&(columns.len() as u32).to_le_bytes());
    let first = out.buf.len();
    out.buf.resize(first + columns.len() * 4, 0);
    out.point(schema_refs[0], vector);
    for (index, column) in columns.iter().enumerate() {
        let at = write_field(&mut out, column, column.name, true);
        out.point(first + index * 4, at);
    }
    out.buf[0..4].copy_from_slice(&((message) as u32).to_le_bytes());
    out.align(8);
    let mut framed = Vec::with_capacity(out.buf.len() + 8);
    framed.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    framed.extend_from_slice(&(out.buf.len() as u32).to_le_bytes());
    framed.extend_from_slice(&out.buf);
    Some(("ARROW:schema".to_owned(), base64_standard_encode(&framed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(value: &str) -> FileMetaData {
        FileMetaData {
            key_value: vec![("ARROW:schema".to_owned(), value.to_owned())],
            ..FileMetaData::default()
        }
    }

    fn view<'a>(
        name: &'a str,
        kind: Kind,
        offsets: &'a [i64],
        children: Vec<ColumnView<'a>>,
    ) -> ColumnView<'a> {
        ColumnView {
            name,
            kind,
            ints: &[],
            floats: &[],
            flags: &[],
            codes: &[],
            dictionary: Vec::new(),
            valid: &[],
            offsets,
            data: &[],
            children,
        }
    }

    // Written by pyarrow 26 for a: int64, d: duration[ns], z: timestamp[us, US/Pacific], l: list<duration[ms]>,
    // m: map<string, duration[s]>, t: string.
    const PYARROW: &str = "/////zACAAAQAAAAAAAKAAwABgAFAAgACgAAAAABBAAMAAAACAAIAAAABAAIAAAABAAAAAYAAADIAQAAiAEAAEABAADoAAAALAAAAAQAAABg/v//AAABBRAAAAAUAAAABAAAAAAAAAABAAAAdAAAAPj+//+E/v//AAABERQAAAAYAAAABAAAAAEAAAAQAAAAAQAAAG0AAAAg////pP///wAAAA0YAAAAIAAAAAQAAAACAAAAVAAAABQAAAAHAAAAZW50cmllcwBQ////3P7//wAAARIQAAAAGAAAAAQAAAAAAAAABQAAAHZhbHVlAAAADv///wAAAAAQABQACAAAAAcADAAAABAAEAAAAAAAAAUQAAAAFAAAAAQAAAAAAAAAAwAAAGtleQCw////PP///wAAAQwUAAAAGAAAAAQAAAABAAAAEAAAAAEAAABsAAAA2P///2T///8AAAESEAAAABwAAAAEAAAAAAAAAAcAAABlbGVtZW50AAQABAAEAAAAkP///wAAAQoQAAAAHAAAAAQAAAAAAAAAAQAAAHoAAAAIAAwABgAIAAgAAAAAAAIABAAAAAoAAABVUy9QYWNpZmljAADU////AAABEhAAAAAYAAAABAAAAAAAAAABAAAAZAAGAAgABgAGAAAAAAADABAAFAAIAAYABwAMAAAAEAAQAAAAAAABAhAAAAAcAAAABAAAAAAAAAABAAAAYQAAAAgADAAIAAcACAAAAAAAAAFAAAAAAAAAAA==";

    #[test]
    fn reads_what_pyarrow_writes() {
        let hints = read_hints(&meta(PYARROW));
        assert_eq!(hints["a"], vec![Hint::default()]);
        assert_eq!(
            hints["d"],
            vec![Hint {
                duration: Some(3),
                zone: None
            }]
        );
        assert_eq!(
            hints["z"],
            vec![Hint {
                duration: None,
                zone: Some("US/Pacific".into())
            }]
        );
        assert_eq!(
            hints["l"],
            vec![Hint {
                duration: Some(1),
                zone: None
            }]
        );
        assert_eq!(
            hints["m"],
            vec![
                Hint::default(),
                Hint {
                    duration: Some(0),
                    zone: None
                }
            ]
        );
        assert_eq!(hints["t"], vec![Hint::default()]);
    }

    #[test]
    fn a_damaged_entry_is_ignored_at_every_cut_and_flip() {
        let bytes = base64_standard_decode(PYARROW).unwrap();
        for cut in 0..bytes.len() {
            let _ = read_hints(&meta(&base64_standard_encode(&bytes[..cut])));
        }
        for at in 0..bytes.len() {
            for flip in [0xFFu8, 0x80, 0x01] {
                let mut damaged = bytes.clone();
                damaged[at] ^= flip;
                let _ = read_hints(&meta(&base64_standard_encode(&damaged)));
            }
        }
    }

    // ---- hostile shapes: offsets that all point at the same place ----

    /// A field table of type `type_id` named `name`: (table, where its children pointer is).
    fn field_table(
        out: &mut Out,
        type_id: u8,
        name_at: Option<usize>,
        name: &str,
    ) -> (usize, usize) {
        let (table, refs) = out.table(&[
            (0, Slot::Ref),
            (2, Slot::U8(type_id)),
            (3, Slot::Ref),
            (5, Slot::Ref),
        ]);
        let at = name_at.unwrap_or_else(|| out.string(name));
        out.point(refs[0], at);
        // the type table, empty
        let (type_table, _) = out.table(&[]);
        out.point(refs[1], type_table);
        (table, refs[2])
    }

    /// Starts a schema message with `top` entries in its field vector; returns the buffer and where the entries start.
    fn start(top: usize) -> (Out, usize, usize) {
        let mut out = Out { buf: vec![0; 4] };
        let (message, message_refs) =
            out.table(&[(0, Slot::I16(4)), (1, Slot::U8(1)), (2, Slot::Ref)]);
        let (schema, schema_refs) = out.table(&[(1, Slot::Ref)]);
        out.point(message_refs[0], schema);
        out.align(4);
        let vector = out.buf.len();
        out.buf.extend_from_slice(&(top as u32).to_le_bytes());
        let first = out.buf.len();
        out.buf.resize(first + top * 4, 0);
        out.point(schema_refs[0], vector);
        (out, message, first)
    }

    fn vector(out: &mut Out, count: usize) -> (usize, usize) {
        out.align(4);
        let at = out.buf.len();
        out.buf.extend_from_slice(&(count as u32).to_le_bytes());
        let first = out.buf.len();
        out.buf.resize(first + count * 4, 0);
        (at, first)
    }

    fn finish(mut out: Out, message: usize) -> String {
        out.buf[0..4].copy_from_slice(&(message as u32).to_le_bytes());
        out.align(8);
        let mut framed = 0xFFFF_FFFFu32.to_le_bytes().to_vec();
        framed.extend_from_slice(&(out.buf.len() as u32).to_le_bytes());
        framed.extend_from_slice(&out.buf);
        base64_standard_encode(&framed)
    }

    fn fast(entry: &str) -> HashMap<String, Vec<Hint>> {
        let started = std::time::Instant::now();
        let hints = read_hints(&meta(entry));
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "took {:?}",
            started.elapsed()
        );
        hints
    }

    #[test]
    fn many_fields_sharing_one_table_with_a_million_children_are_ignored_quickly() {
        // 100,000 top-level fields, every one pointing at the same struct whose million children are all one leaf
        let (mut out, message, top_first) = start(100_000);
        let (shared, children_ref) = field_table(&mut out, 13, None, "s");
        let (vector_at, kids_first) = vector(&mut out, 1_000_000);
        out.point(children_ref, vector_at);
        let (leaf, _) = field_table(&mut out, 2, None, "x");
        for index in 0..1_000_000 {
            out.point(kids_first + index * 4, leaf);
        }
        for index in 0..100_000 {
            out.point(top_first + index * 4, shared);
        }
        let hints = fast(&finish(out, message));
        assert!(hints.is_empty(), "the entry is ignored whole");
    }

    #[test]
    fn levels_with_huge_child_vectors_cost_no_memory_and_little_time() {
        // 64 nested structs, each with 30,000 children that all point at one leaf except the first, which is the next level
        let levels = 64;
        let width = 30_000;
        let (mut out, message, top_first) = start(1);
        let mut tables = Vec::new();
        let mut vectors = Vec::new();
        for _ in 0..levels {
            let (table, children_ref) = field_table(&mut out, 13, None, "s");
            let (vector_at, first) = vector(&mut out, width);
            out.point(children_ref, vector_at);
            tables.push(table);
            vectors.push(first);
        }
        let (leaf, _) = field_table(&mut out, 2, None, "x");
        for level in 0..levels {
            for index in 0..width {
                let target = if index == 0 && level + 1 < levels {
                    tables[level + 1]
                } else {
                    leaf
                };
                out.point(vectors[level] + index * 4, target);
            }
        }
        out.point(top_first, tables[0]);
        let _ = fast(&finish(out, message));
    }

    #[test]
    fn many_fields_sharing_one_long_name_do_not_copy_it_over_and_over() {
        let (mut out, message, top_first) = start(100_000);
        let name = "n".repeat(1 << 20);
        let (shared, _) = field_table(&mut out, 2, None, &name);
        for index in 0..100_000 {
            out.point(top_first + index * 4, shared);
        }
        let hints = fast(&finish(out, message));
        assert!(hints.is_empty(), "the entry is ignored whole");
    }

    #[test]
    fn a_plain_schema_stays_inside_its_budget() {
        // the budget never refuses an honest schema: many columns, each with its own name
        let ns = [23i64];
        let names: Vec<String> = (0..2000).map(|index| format!("column_{index}")).collect();
        let columns: Vec<ColumnView<'_>> = names
            .iter()
            .map(|name| view(name, Kind::I64, &ns, vec![]))
            .collect();
        let (_, value) = schema_entry(&columns).unwrap();
        assert_eq!(read_hints(&meta(&value)).len(), 2000);
    }

    #[test]
    fn seeded_random_mutations_of_a_real_entry_never_panic_or_stall() {
        let bytes = base64_standard_decode(PYARROW).unwrap();
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let started = std::time::Instant::now();
        for _ in 0..20_000 {
            let mut damaged = bytes.clone();
            for _ in 0..(1 + next() % 6) {
                let at = (next() % damaged.len() as u64) as usize;
                damaged[at] = next() as u8;
            }
            if next() % 4 == 0 {
                let keep = (next() % damaged.len() as u64) as usize;
                damaged.truncate(keep);
            }
            let _ = read_hints(&meta(&base64_standard_encode(&damaged)));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn what_is_written_reads_back() {
        let ns = [23i64];
        let ms = [21i64];
        let secs = [20i64];
        let time = [13i64];
        let leaf_d = view("element", Kind::I64, &ms, vec![]);
        let key = view("key", Kind::Text, &[], vec![]);
        let value = view("value", Kind::I64, &secs, vec![]);
        let columns = vec![
            view("a", Kind::I64, &[], vec![]),
            view("d", Kind::I64, &ns, vec![]),
            view("t", Kind::I64, &time, vec![]),
            view("l", Kind::List, &[], vec![leaf_d]),
            view("m", Kind::Map, &[], vec![key, value]),
            view(
                "s",
                Kind::Struct,
                &[],
                vec![
                    view("x", Kind::I64, &ns, vec![]),
                    view("y", Kind::F64, &[], vec![]),
                ],
            ),
        ];
        let (name, value) = schema_entry(&columns).expect("a duration is present");
        assert_eq!(name, "ARROW:schema");
        let hints = read_hints(&meta(&value));
        assert_eq!(hints["a"], vec![Hint::default()]);
        assert_eq!(
            hints["d"],
            vec![Hint {
                duration: Some(3),
                zone: None
            }]
        );
        assert_eq!(hints["t"], vec![Hint::default()]);
        assert_eq!(
            hints["l"],
            vec![Hint {
                duration: Some(1),
                zone: None
            }]
        );
        assert_eq!(
            hints["m"],
            vec![
                Hint::default(),
                Hint {
                    duration: Some(0),
                    zone: None
                }
            ]
        );
        assert_eq!(
            hints["s"],
            vec![
                Hint {
                    duration: Some(3),
                    zone: None
                },
                Hint::default()
            ]
        );
        assert!(schema_entry(&columns[..1]).is_none());
    }
}
