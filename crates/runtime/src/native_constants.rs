//! The constants of a program as machine code reads them.
//!
//! The table is made once, when machine code is, and never changes. Machine code holds the
//! address or handle of each constant it uses, so a use of one costs the same whatever its size
//! and entering machine code costs nothing for them. The lists, records, options and results in
//! the table have the layouts an arena gives them; an arena looks a handle up here when it is not
//! one of its own. No list is marked owned, so an update copies it, as the interpreter copies a
//! list the program still holds.

use super::*;
use guion_model::{RecordDefinition, Type};
use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasherDefault;

/// Records of one type laid out one after the other.
struct RecordBlock {
    descriptors: Box<[NativeRecord]>,
    record_index: usize,
}

/// See the module's description.
#[derive(Default)]
pub(crate) struct NativeConstants {
    /// Text and byte literals in the order of the code, then the values that constants hold and
    /// machine code reads by handle: the item at `index` is `NATIVE_CONSTANT_HANDLE_BASE + index`.
    values: Vec<Value>,
    int_lists: AddressedBoxes<NativeIntList>,
    float_lists: AddressedBoxes<NativeFloatList>,
    handle_lists: AddressedBoxes<NativeHandleList>,
    tagged: AddressedBoxes<NativeTaggedValue>,
    /// By the address of the first record.
    records: BTreeMap<usize, RecordBlock>,
    /// The words the lists and records above point at.
    words: Vec<Box<[i64]>>,
    /// The interpreter's list behind each list of the table: a list machine code hands back is
    /// that list, shared.
    origins: HashMap<i64, Value, BuildHasherDefault<AddressHasher>>,
    /// The table's list for the interpreter's, by the address of its storage. The artifact holds
    /// the storage for as long as the table is used, so the address names one list.
    by_storage: HashMap<usize, (Type, i64), BuildHasherDefault<AddressHasher>>,
    /// The maps and records of `values`, by the address of their storage.
    value_handles: HashMap<usize, i64, BuildHasherDefault<AddressHasher>>,
}

impl std::fmt::Debug for NativeConstants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeConstants")
            .field("values", &self.values.len())
            .field("lists", &self.origins.len())
            .finish_non_exhaustive()
    }
}

// SAFETY: the pointers in the table point into the table, whose contents do not change once it is
// made. (Machine code may store `false` in the `owned` mark of a list it reads; the mark is
// `false` already.) The values are the artifact's own, which are switched to atomic counts before
// another thread can reach them.
unsafe impl Send for NativeConstants {}
unsafe impl Sync for NativeConstants {}

impl NativeConstants {
    /// The table of a program's text and byte literals alone.
    pub(crate) fn literals(artifact: &Artifact) -> Self {
        Self {
            values: artifact
                .functions
                .iter()
                .flat_map(|function| function.code.iter())
                .filter_map(|instruction| match &instruction.op {
                    Op::Const(value @ (Value::Text(_) | Value::Bytes(_))) => Some(value.clone()),
                    _ => None,
                })
                .collect(),
            ..Self::default()
        }
    }

    /// The word machine code reads `value` as, adding what it needs to the table. `None` for a
    /// value of a type machine code has no layout for, or with an `Int` past 64 bits.
    #[cfg_attr(not(feature = "jit"), allow(dead_code))]
    pub(crate) fn add(
        &mut self,
        value: &Value,
        ty: &Type,
        records: &[RecordDefinition],
    ) -> Option<i64> {
        match (ty, value) {
            (Type::Int, Value::Int(value)) => value.to_i64(),
            (Type::Float64, Value::Float64(value)) => Some(value.get().to_bits() as i64),
            (Type::Bool, Value::Bool(value)) => Some(i64::from(*value)),
            (Type::List(item), Value::List(_) | Value::Float64List(_)) => {
                self.add_list(value, item, records)
            }
            (Type::Record(name), Value::Record(_, fields)) => {
                let index = records.iter().position(|record| record.name == *name)?;
                if native_record_has_native_layout(&records[index], records) {
                    return self
                        .add_records(std::slice::from_ref(value), index, records)?
                        .first()
                        .copied();
                }
                self.add_value(value, Some(Shared::as_ptr(fields) as usize), ty, records)
            }
            (Type::Map(_), Value::Map(map)) => {
                self.add_value(value, Some(Shared::as_ptr(map) as usize), ty, records)
            }
            (Type::Option(_), Value::OptionNone) => {
                self.add_tagged(NATIVE_TAGGED_OPTION_NONE, None, records)
            }
            (Type::Option(inner), Value::SomeOf(held)) => self.add_tagged(
                NATIVE_TAGGED_OPTION_SOME,
                Some((&held.get(), inner)),
                records,
            ),
            (Type::Result(ok, _), Value::OkOf(held)) => {
                self.add_tagged(NATIVE_TAGGED_RESULT_OK, Some((&held.get(), ok)), records)
            }
            (Type::Result(_, error), Value::ErrOf(held)) => self.add_tagged(
                NATIVE_TAGGED_RESULT_ERR,
                Some((&held.get(), error)),
                records,
            ),
            (Type::Text, Value::Text(_))
            | (Type::Bytes, Value::Bytes(_))
            | (Type::Unit, Value::Unit) => self.add_value(value, None, ty, records),
            _ => None,
        }
    }

    /// Adds a value machine code reads by handle. The lists it holds are added too, so that
    /// reading one out of it makes nothing.
    fn add_value(
        &mut self,
        value: &Value,
        storage: Option<usize>,
        ty: &Type,
        records: &[RecordDefinition],
    ) -> Option<i64> {
        if let Some(handle) = storage.and_then(|storage| self.value_handles.get(&storage)) {
            return Some(*handle);
        }
        let handle =
            NATIVE_CONSTANT_HANDLE_BASE.checked_add(i64::try_from(self.values.len()).ok()?)?;
        self.values.push(value.clone());
        if let Some(storage) = storage {
            self.value_handles.insert(storage, handle);
        }
        // A list with no layout is only read as the interpreter's.
        match (value, ty) {
            (Value::Record(_, fields), Type::Record(name)) => {
                let record = records.iter().find(|record| record.name == *name)?;
                for (held, field) in fields.iter().zip(&record.fields) {
                    if matches!(field.ty, Type::List(_)) {
                        let _ = self.add(held, &field.ty, records);
                    }
                }
            }
            (Value::Map(map), Type::Map(item)) if matches!(**item, Type::List(_)) => {
                for (_, held) in map.iter_unordered() {
                    let _ = self.add(held, item, records);
                }
            }
            _ => {}
        }
        Some(handle)
    }

    fn add_words(&mut self, words: Vec<i64>) -> *mut i64 {
        self.words.push(words.into_boxed_slice());
        // Taken from where the words now are: moving a box invalidates earlier pointers to it.
        self.words
            .last_mut()
            .map_or(std::ptr::null_mut(), |words| words.as_mut_ptr())
    }

    fn add_list(&mut self, list: &Value, item: &Type, records: &[RecordDefinition]) -> Option<i64> {
        let storage = list_storage(list)?;
        if let Some((known, handle)) = self.by_storage.get(&storage) {
            return (known == item).then_some(*handle);
        }
        // What every list of the table is: `inline_storage` says that the items are not in an
        // arena's storage.
        macro_rules! add_descriptor {
            ($lists:ident, $descriptor:ident, $words:expr) => {{
                let words: Vec<i64> = $words;
                let len = words.len();
                let data = self.add_words(words);
                self.$lists.push(Box::new($descriptor {
                    data: data.cast(),
                    len,
                    storage_id: usize::MAX,
                    owned: false,
                    copy_on_write: false,
                    inline_storage: true,
                    row: ROW_FREE,
                    inline: [0; NATIVE_INLINE_LIST_ITEMS],
                }));
                let stored = self.$lists.last_mut()?;
                (&mut **stored as *mut $descriptor) as usize
            }};
        }
        let address = match (item, list) {
            (Type::Float64, Value::Float64List(items)) => add_descriptor!(
                float_lists,
                NativeFloatList,
                items
                    .iter()
                    .map(|item| item.get().to_bits() as i64)
                    .collect()
            ),
            (_, Value::Float64List(_)) => return None,
            (_, Value::List(items)) => {
                let words = match item {
                    Type::Record(name) => {
                        let index = records.iter().position(|record| record.name == *name)?;
                        if native_record_has_native_layout(&records[index], records) {
                            self.add_records(items, index, records)?
                        } else {
                            self.add_each(items, item, records)?
                        }
                    }
                    _ => self.add_each(items, item, records)?,
                };
                match item {
                    Type::Int | Type::Bool => add_descriptor!(int_lists, NativeIntList, words),
                    Type::Float64 => add_descriptor!(float_lists, NativeFloatList, words),
                    _ => add_descriptor!(handle_lists, NativeHandleList, words),
                }
            }
            _ => return None,
        };
        let handle = i64::try_from(address).ok()?;
        self.by_storage.insert(storage, (item.clone(), handle));
        self.origins.insert(handle, list.clone());
        Some(handle)
    }

    fn add_each(
        &mut self,
        items: &[Value],
        ty: &Type,
        records: &[RecordDefinition],
    ) -> Option<Vec<i64>> {
        items
            .iter()
            .map(|item| self.add(item, ty, records))
            .collect()
    }

    /// Lays records of the type at `record_index` out as one block; the address of each.
    fn add_records(
        &mut self,
        items: &[Value],
        record_index: usize,
        records: &[RecordDefinition],
    ) -> Option<Vec<i64>> {
        let definition = records.get(record_index)?;
        let words = native_record_words(definition, records)?;
        let mut fields = Vec::with_capacity(items.len().checked_mul(words)?);
        for item in items {
            let Value::Record(name, values) = item else {
                return None;
            };
            if *name != definition.name || values.len() != definition.fields.len() {
                return None;
            }
            for (value, field) in values.iter().zip(&definition.fields) {
                match native_inline_record(&field.ty, records) {
                    Some(nested) => {
                        encode_inline_native_record(value, nested, records, &mut fields)?
                    }
                    None => fields.push(self.add(value, &field.ty, records)?),
                }
            }
        }
        if fields.len() != items.len() * words {
            return None;
        }
        let data = self.add_words(fields);
        let descriptors: Box<[NativeRecord]> = (0..items.len())
            .map(|index| NativeRecord {
                fields: data.wrapping_add(index * words).cast_const(),
                len: words,
            })
            .collect();
        if descriptors.is_empty() {
            return Some(Vec::new());
        }
        let start = descriptors.as_ptr() as usize;
        self.records.insert(
            start,
            RecordBlock {
                descriptors,
                record_index,
            },
        );
        (0..items.len())
            .map(|index| i64::try_from(start + index * size_of::<NativeRecord>()).ok())
            .collect()
    }

    fn add_tagged(
        &mut self,
        kind: i64,
        held: Option<(&Value, &Type)>,
        records: &[RecordDefinition],
    ) -> Option<i64> {
        let (payload_tag, payload, clone_charge_bytes) = match held {
            None => (0, 0, 0),
            Some((value, ty)) => (
                match ty {
                    Type::Int => 1,
                    Type::Float64 => 2,
                    Type::Bool => 3,
                    _ => 4,
                },
                self.add(value, ty, records)?,
                // Worked out here, since nothing writes to the table once it is made.
                u64::try_from(size_of::<Value>().saturating_add(cloned_value_allocation(value)))
                    .ok()?,
            ),
        };
        self.tagged.push(Box::new(NativeTaggedValue {
            kind,
            payload_tag,
            payload,
            clone_charge_bytes,
        }));
        let stored = self.tagged.last_mut()?;
        i64::try_from((&mut **stored as *mut NativeTaggedValue) as usize)
            .ok()?
            .checked_neg()
    }

    #[inline]
    pub(crate) fn value(&self, handle: i64) -> Option<&Value> {
        let index = usize::try_from(handle.checked_sub(NATIVE_CONSTANT_HANDLE_BASE)?).ok()?;
        self.values.get(index)
    }

    /// The values read by handle, in the order of their handles.
    pub(crate) fn values(&self) -> &[Value] {
        &self.values
    }

    pub(crate) fn int_list(&self, address: usize) -> Option<&NativeIntList> {
        self.int_lists.find_address(address)
    }

    pub(crate) fn float_list(&self, address: usize) -> Option<&NativeFloatList> {
        self.float_lists.find_address(address)
    }

    pub(crate) fn handle_list(&self, address: usize) -> Option<&NativeHandleList> {
        self.handle_lists.find_address(address)
    }

    pub(crate) fn native_record(&self, address: usize) -> Option<(&NativeRecord, usize)> {
        let (start, block) = self.records.range(..=address).next_back()?;
        let offset = address - start;
        if !offset.is_multiple_of(size_of::<NativeRecord>()) {
            return None;
        }
        Some((
            block.descriptors.get(offset / size_of::<NativeRecord>())?,
            block.record_index,
        ))
    }

    pub(crate) fn tagged_value(&self, address: usize) -> Option<&NativeTaggedValue> {
        self.tagged.find_address(address)
    }

    /// Whether `handle` names something of this table.
    pub(crate) fn holds(&self, handle: i64) -> bool {
        if self.value(handle).is_some() || self.origins.contains_key(&handle) {
            return true;
        }
        let Ok(address) = usize::try_from(handle.unsigned_abs()) else {
            return false;
        };
        if handle < 0 {
            self.tagged_value(address).is_some()
        } else {
            self.native_record(address).is_some()
        }
    }

    /// The values of the program, some of them parts of others.
    pub(crate) fn all_values(&self) -> impl Iterator<Item = &Value> {
        self.values.iter().chain(self.origins.values())
    }

    /// The interpreter's list for a list of the table.
    #[inline]
    pub(crate) fn origin(&self, handle: i64) -> Option<&Value> {
        self.origins.get(&handle)
    }

    /// The table's list for the interpreter's `list` of `item`, when it is a constant or part of
    /// one.
    #[inline]
    pub(crate) fn list_handle(&self, list: &Value, item: &Type) -> Option<i64> {
        self.list_handle_at(list_storage(list)?, item)
    }

    /// `list_handle` by the address of the list's storage.
    #[inline]
    pub(crate) fn list_handle_at(&self, storage: usize, item: &Type) -> Option<i64> {
        if self.by_storage.is_empty() {
            return None;
        }
        let (known, handle) = self.by_storage.get(&storage)?;
        (known == item).then_some(*handle)
    }

    /// Whether `list` is a constant or part of one, so that handing it to machine code copies
    /// nothing.
    pub(crate) fn holds_list(&self, list: &Value) -> bool {
        !self.by_storage.is_empty()
            && list_storage(list).is_some_and(|storage| self.by_storage.contains_key(&storage))
    }
}

fn list_storage(list: &Value) -> Option<usize> {
    match list {
        Value::List(items) => Some(Shared::as_ptr(items) as usize),
        Value::Float64List(items) => Some(Shared::as_ptr(items) as usize),
        _ => None,
    }
}
