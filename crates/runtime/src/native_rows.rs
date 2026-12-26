//! Rows of a list of lists as machine code updates them.
//!
//! `set grid[i][j] = v` takes the row out of the list, updates it and puts it back
//! (`CollectionFunction::TakeItem`). The interpreter counts who holds the list and the row, and
//! copies whichever something else holds too. Machine code finds the same answer from:
//!
//! - the names of the list, and of the row, that the function has (its locals keep holding a list
//!   until a store replaces it, as the interpreter's slots do), compared when it is taken; and
//! - the `row` mark of a row, which says what the lists of rows hold of it.
//!
//! What the two do not settle is left to the interpreter.

use super::*;

/// The list is a row of no list, or of one this does not follow.
pub(crate) const ROW_FREE: u8 = 0;
/// One list of rows holds it, once, and the row is not marked owned while it does.
pub(crate) const ROW_SOLE: u8 = 1;
/// The lists of rows the function can name hold it, however many times they do: they are looked
/// through when it matters.
pub(crate) const ROW_COUNTED: u8 = 2;

/// How many bytes of lists the updates of rows may have copied before a loop that leaves nothing
/// else in the arena looks for ones to let go of.
#[cfg_attr(not(feature = "jit"), allow(dead_code))]
pub(crate) const ROW_COPY_BYTES_DUE: i64 = 1 << 19;

/// Machine code hands over how many names of lists of rows there are, and from this bit up how
/// many of lists of such lists.
pub(crate) const PLANE_NAMES_SHIFT: u32 = 16;

fn name_counts(word: i64) -> (usize, usize) {
    let word = word as usize;
    (
        word & ((1 << PLANE_NAMES_SHIFT) - 1),
        word >> PLANE_NAMES_SHIFT,
    )
}

/// The function's names that may hold a row: lists of rows, and lists of lists of rows.
#[derive(Clone, Copy)]
struct Holders<'a> {
    outers: &'a [i64],
    planes: &'a [i64],
}

struct Hole(NativeIntList);
// SAFETY: nothing writes the descriptor, and its data pointer is null and never followed (the
// list has no items).
unsafe impl Sync for Hole {}

static HOLE: Hole = Hole(NativeIntList {
    data: std::ptr::null_mut(),
    len: 0,
    storage_id: usize::MAX,
    owned: false,
    copy_on_write: false,
    inline_storage: true,
    row: ROW_FREE,
    inline: [0; NATIVE_INLINE_LIST_ITEMS],
});

/// What a list of rows holds where its row was taken out: a list of no items that is not one of
/// the arena's, so a read of it leaves machine code and nothing hands it on.
pub(crate) fn row_hole() -> i64 {
    std::ptr::addr_of!(HOLE.0) as usize as i64
}

/// The descriptor of a row, seen through what every kind of list has in common.
///
/// SAFETY: `row` is a list descriptor the arena holds.
pub(crate) unsafe fn row_header<'a>(row: i64) -> &'a mut NativeIntList {
    unsafe { &mut *(row as usize as *mut NativeIntList) }
}

/// Lists taken out of an arena that is about to be emptied, with their buffers.
pub(crate) struct KeptLists {
    /// The texts the lists of text hold, the new handle of each old one from the mark on (counted
    /// from 1 past the mark, 0 for one that is not kept), and which lists those are.
    texts: Vec<Value>,
    renamed: Vec<i64>,
    text_lists: Addresses,
    first_text: usize,
    ints: Vec<(Box<NativeIntList>, Option<Vec<i64>>)>,
    floats: Vec<(Box<NativeFloatList>, Option<Vec<Float64>>, bool)>,
    outers: Vec<(Box<NativeHandleList>, Option<Vec<i64>>)>,
    /// Small lists that lived in a block of descriptors: they are stored again on their own, so
    /// their handles change.
    moved: Vec<(i64, Box<NativeIntList>)>,
}

type Addresses = std::collections::HashSet<usize, std::hash::BuildHasherDefault<AddressHasher>>;

/// The lists a safepoint keeps, by the kind of descriptor each has. `texts` are among `outers`.
#[derive(Default)]
struct KeptAddresses {
    ints: Addresses,
    floats: Addresses,
    outers: Addresses,
    texts: Addresses,
}

impl NativeListArena {
    /// Counts a copy of a list of `len` items that stays in the arena until a safepoint.
    pub(crate) fn count_row_copy(&mut self, len: usize) {
        let bytes = len.saturating_mul(8).saturating_add(128);
        self.row_copy_bytes = self
            .row_copy_bytes
            .saturating_add(i64::try_from(bytes).unwrap_or(i64::MAX));
    }

    fn is_constant_list(&self, handle: i64) -> bool {
        self.constant_origin(handle).is_some()
    }

    /// Marks that a list of rows holds `row` from now on.
    pub(crate) fn row_enters(&mut self, row: i64) {
        if row == 0 || row == row_hole() || self.is_constant_list(row) {
            return;
        }
        // SAFETY: the arena holds every row that is not a constant.
        let header = unsafe { row_header(row) };
        header.row = match header.row {
            ROW_FREE if header.owned && !header.copy_on_write => ROW_SOLE,
            ROW_FREE => ROW_FREE,
            _ => ROW_COUNTED,
        };
        header.owned = false;
    }

    /// Marks that the list of rows that held `row` lets go of it.
    fn row_leaves(&mut self, row: i64) {
        if row == 0 || row == row_hole() || self.is_constant_list(row) {
            return;
        }
        // SAFETY: as above.
        let header = unsafe { row_header(row) };
        if header.row == ROW_SOLE {
            header.row = ROW_FREE;
            header.owned = true;
        }
    }

    /// Marks every row of `outer` as held by whichever lists the function can name.
    pub(crate) fn rows_are_counted(&mut self, outer: i64) {
        let Some(list) = self.handle_list(outer) else {
            return;
        };
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        let rows = unsafe { std::slice::from_raw_parts(list.data, list.len) }.to_vec();
        for row in rows {
            if row != row_hole() && !self.is_constant_list(row) {
                // SAFETY: the arena holds every row that is not a constant.
                let header = unsafe { row_header(row) };
                header.row = ROW_COUNTED;
                header.owned = false;
            }
        }
    }

    /// Marks the rows of a list just stored from `value`, which nothing outside it holds when
    /// their counts say so.
    pub(crate) fn mark_stored_rows(&mut self, outer: i64, value: &Value) {
        let Value::List(rows) = value else { return };
        let sole = Shared::strong_count(rows) == 1
            && rows.iter().all(|row| match row {
                Value::List(items) => Shared::strong_count(items) == 1,
                Value::Float64List(items) => Shared::strong_count(items) == 1,
                _ => false,
            });
        let Some(list) = self.handle_list(outer) else {
            return;
        };
        // SAFETY: as above.
        let handles = unsafe { std::slice::from_raw_parts(list.data, list.len) }.to_vec();
        for row in handles {
            if !self.is_constant_list(row) {
                // SAFETY: as above.
                let header = unsafe { row_header(row) };
                header.row = if sole { ROW_SOLE } else { ROW_FREE };
                header.owned = false;
            }
        }
    }

    /// The list of rows `outer` copied, as the interpreter copies a list something else holds
    /// before it updates it, charged as one.
    fn copy_rows(&mut self, outer: i64) -> Option<i64> {
        let list = self.handle_list(outer)?;
        // SAFETY: as above.
        let words = unsafe { std::slice::from_raw_parts(list.data, list.len) };
        let mut copied = Vec::new();
        copied.try_reserve_exact(words.len()).ok()?;
        copied.extend_from_slice(words);
        let bytes =
            size_of::<Vec<Value>>().saturating_add(copied.len().saturating_mul(size_of::<Value>()));
        if !self.charge(bytes) {
            return None;
        }
        self.share_rows(&copied);
        self.rows_copied = self.rows_copied.saturating_add(copied.len());
        self.count_row_copy(copied.len());
        let len = copied.len();
        self.store_owned_handle_words(copied, len).ok()
    }

    /// Marks rows a second list holds too. One this does not follow stays that way.
    pub(crate) fn share_rows(&mut self, rows: &[i64]) {
        for row in rows {
            if *row != row_hole() && !self.is_constant_list(*row) {
                // SAFETY: as above.
                let header = unsafe { row_header(*row) };
                if header.row == ROW_SOLE {
                    header.row = ROW_COUNTED;
                }
            }
        }
    }

    /// Whether one of `outers` holds `row`, which was at `index` in the list it was taken from.
    /// `None` when looking has cost more than the copies that made it necessary.
    fn row_is_held(
        &mut self,
        row: i64,
        index: usize,
        first: Option<i64>,
        holders: Holders<'_>,
    ) -> Option<bool> {
        let mut lists: Vec<i64> = Vec::with_capacity(holders.outers.len() + 1);
        for outer in first.iter().chain(holders.outers) {
            if *outer != 0 && !lists.contains(outer) {
                lists.push(*outer);
            }
        }
        if holders.planes.iter().any(|list| *list != 0) {
            let mut seen: Addresses = lists.iter().map(|list| *list as usize).collect();
            for list in holders.planes {
                if *list == 0 || !seen.insert(*list as usize) {
                    continue;
                }
                let list = self.handle_list(*list)?;
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                for rows in unsafe { std::slice::from_raw_parts(list.data, list.len) } {
                    if *rows != row_hole() && seen.insert(*rows as usize) {
                        lists.push(*rows);
                    }
                }
            }
        }
        let rows_of = |arena: &Self, outer: i64| -> Option<(*const i64, usize)> {
            let list = arena.handle_list(outer)?;
            Some((list.data.cast_const(), list.len))
        };
        let mut entries = 0_usize;
        for outer in &lists {
            let (data, len) = rows_of(self, *outer)?;
            entries = entries.saturating_add(len);
            // A copy holds the row where the original does.
            // SAFETY: a descriptor's data holds `len` words while the arena lives.
            if index < len && unsafe { *data.add(index) } == row {
                return Some(true);
            }
        }
        self.rows_searched = self.rows_searched.saturating_add(entries);
        if self.rows_searched
            > self
                .rows_copied
                .saturating_add(entries)
                .saturating_mul(16)
                .saturating_add(4096)
        {
            return None;
        }
        // Every row is counted while the lists are looked through, so the ones held once need no
        // look of their own.
        let mut counts: std::collections::HashMap<
            i64,
            u32,
            std::hash::BuildHasherDefault<AddressHasher>,
        > = Default::default();
        counts.try_reserve(entries).ok()?;
        for outer in &lists {
            let (data, len) = rows_of(self, *outer)?;
            // SAFETY: as above.
            for held in unsafe { std::slice::from_raw_parts(data, len) } {
                *counts.entry(*held).or_default() += 1;
            }
        }
        for (held, count) in &counts {
            if *count == 1 && *held != row_hole() && !self.is_constant_list(*held) {
                // SAFETY: the arena holds every row that is not a constant.
                let header = unsafe { row_header(*held) };
                if header.row == ROW_COUNTED {
                    header.row = ROW_SOLE;
                }
            }
        }
        Some(counts.contains_key(&row))
    }

    /// `TakeItem` on a list of rows: the row at `index`, leaving a hole. `words` starts with the
    /// list, where a copy of it is written, followed by the function's `outers` other names of
    /// lists of rows, its `planes` names of lists of those and then its names of rows.
    fn take_row(
        &mut self,
        words: &mut [i64],
        (outers, planes): (usize, usize),
        index: i64,
    ) -> Option<i64> {
        let (outer, others) = words.split_first_mut()?;
        let (outers, others) = others.split_at(outers);
        let (planes, rows) = others.split_at(planes);
        let index = usize::try_from(index).ok()?;
        let list = self.handle_list(*outer)?;
        if index >= list.len {
            return None;
        }
        if outers.contains(outer)
            || self.is_constant_list(*outer)
            || !self.rows_are_ours(*outer, planes)?
        {
            *outer = self.copy_rows(*outer)?;
        }
        let data = self.handle_list(*outer)?.data;
        // SAFETY: `index` is below the descriptor's length.
        let row = unsafe { std::ptr::replace(data.add(index), row_hole()) };
        if row == row_hole() {
            return None;
        }
        if self.is_constant_list(row) {
            return Some(row);
        }
        // SAFETY: the arena holds every row that is not a constant.
        let mark = unsafe { row_header(row) }.row;
        let held = match mark {
            ROW_SOLE => Some(false),
            ROW_COUNTED => {
                let holders = Holders { outers, planes };
                self.row_is_held(row, index, Some(*outer), holders)
            }
            // A name of the function's holds it, whatever else does.
            _ => rows.contains(&row).then_some(true),
        };
        let Some(held) = held else {
            self.decline_persists = true;
            return None;
        };
        if !held {
            // SAFETY: as above.
            let header = unsafe { row_header(row) };
            header.row = ROW_FREE;
            header.owned = true;
        }
        Some(row)
    }

    /// Whether nothing but the function's names holds the list of rows `outer`, or, where it is an
    /// item of a list of such lists, one of `planes` does. `None` when something the function
    /// cannot name may.
    fn rows_are_ours(&mut self, outer: i64, planes: &[i64]) -> Option<bool> {
        // SAFETY: the arena holds every list that is not a constant.
        let header = unsafe { row_header(outer) };
        if header.owned && !header.copy_on_write {
            return Some(true);
        }
        let ours = if header.copy_on_write || header.row == ROW_FREE || planes.is_empty() {
            None
        } else {
            let holders = Holders {
                outers: planes,
                planes: &[],
            };
            self.row_is_held(outer, usize::MAX, None, holders)
        };
        match ours {
            Some(true) => Some(false),
            Some(false) => {
                // SAFETY: as above.
                let header = unsafe { row_header(outer) };
                header.row = ROW_FREE;
                header.owned = true;
                Some(true)
            }
            None => {
                self.decline_persists = true;
                None
            }
        }
    }

    /// Whether a list of rows still holds `row`, which a local names, before an update of it:
    /// where none of `outers` does, it is marked as the function's own again. `None` when looking
    /// has cost more than it saves.
    fn row_alone(&mut self, row: i64, at: i64, holders: Holders<'_>) -> Option<()> {
        if self.is_constant_list(row) {
            return Some(());
        }
        // SAFETY: the arena holds every row that is not a constant.
        if unsafe { row_header(row) }.row == ROW_FREE {
            return Some(());
        }
        let index = usize::try_from(at).unwrap_or(usize::MAX);
        if !self.row_is_held(row, index, None, holders)? {
            // SAFETY: as above.
            let header = unsafe { row_header(row) };
            header.row = ROW_FREE;
            header.owned = true;
        }
        Some(())
    }

    /// `ListSetLocal` on a list of rows. `words` is as for `take_row`, without the rows.
    fn put_row(&mut self, words: &mut [i64], outers: usize, index: i64, row: i64) -> Option<()> {
        let (outer, others) = words.split_first_mut()?;
        let (outers, planes) = others.split_at(outers);
        let index = usize::try_from(index).ok()?;
        let list = self.handle_list(*outer)?;
        if index >= list.len {
            return None;
        }
        self.record_list_set_operation();
        if outers.contains(outer)
            || self.is_constant_list(*outer)
            || !self.rows_are_ours(*outer, planes)?
        {
            *outer = self.copy_rows(*outer)?;
        } else {
            self.record_list_set_in_place_update();
        }
        self.row_enters(row);
        let data = self.handle_list(*outer)?.data;
        // SAFETY: `index` is below the descriptor's length.
        let old = unsafe { std::ptr::replace(data.add(index), row) };
        self.row_leaves(old);
        Some(())
    }

    /// Notes a list a safepoint keeps, `depth` lists deep, with the lists in it.
    fn keep_list(
        &self,
        list: i64,
        depth: usize,
        items: KeptItems,
        lists: &mut KeptAddresses,
    ) -> Option<()> {
        let address = usize::try_from(list).ok()?;
        if depth == 1 {
            match items {
                KeptItems::Words => lists.ints.insert(address),
                KeptItems::Floats => lists.floats.insert(address),
                KeptItems::Texts => lists.texts.insert(address) && lists.outers.insert(address),
            };
            return Some(());
        }
        let outer = self.handle_list(list)?;
        if !lists.outers.insert(address) {
            return Some(());
        }
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        for row in unsafe { std::slice::from_raw_parts(outer.data, outer.len) } {
            if *row != row_hole() && !self.is_constant_list(*row) {
                self.keep_list(*row, depth - 1, items, lists)?;
            }
        }
        Some(())
    }

    /// The texts made after `mark` that the lists of text `lists` hold, and what each is called
    /// once they are stored again.
    fn kept_texts(&self, lists: &Addresses, mark: &ArenaMark) -> Option<(Vec<i64>, Vec<Value>)> {
        let mut texts = Vec::new();
        let mut renamed = Vec::new();
        if lists.is_empty() {
            return Some((renamed, texts));
        }
        let made = self.values.get(mark.values..)?;
        renamed.try_reserve_exact(made.len()).ok()?;
        renamed.resize(made.len(), 0);
        for address in lists {
            let list = self.handle_list(i64::try_from(*address).ok()?)?;
            // SAFETY: as above.
            for word in unsafe { std::slice::from_raw_parts(list.data, list.len) } {
                if self.constant_value(*word).is_some() {
                    continue;
                }
                let place = usize::try_from(*word).ok()?.checked_sub(1)?;
                let text @ Value::Text(_) = self.values.get(place)? else {
                    return None;
                };
                let Some(name) = place
                    .checked_sub(mark.values)
                    .and_then(|place| renamed.get_mut(place))
                    .filter(|name| **name == 0)
                else {
                    continue;
                };
                texts.try_reserve(1).ok()?;
                texts.push(text.clone());
                *name = i64::try_from(texts.len()).ok()?;
            }
        }
        Some((renamed, texts))
    }

    /// Takes the lists the roots hold, and the rows of those that are lists of rows, out of an
    /// arena that is about to let go of what was made after `mark`. `None`, with the arena as it
    /// was, when one of them is not a list this can carry.
    pub(crate) fn keep_lists(
        &mut self,
        roots: &[[i64; 3]],
        carried: &[bool],
        mark: &ArenaMark,
    ) -> Option<KeptLists> {
        let mut lists = KeptAddresses::default();
        for (root, carry) in roots.iter().zip(carried) {
            let Some((depth, items)) = kept_list_shape(root[1]).filter(|_| *carry) else {
                continue;
            };
            // A list the interpreter handed over as a value is stored again from it.
            if depth > 1 && self.value(root[2]).is_some() {
                continue;
            }
            self.keep_list(root[2], depth, items, &mut lists)?;
        }
        let (renamed, texts) = self.kept_texts(&lists.texts, mark)?;
        let KeptAddresses {
            ints,
            floats,
            outers,
            texts: text_lists,
        } = lists;
        let mut small = Vec::new();
        for address in &ints {
            if self.int_lists.addresses.contains(address) {
                continue;
            }
            if self.small_int_list_since(*address, mark)? {
                small.push(*address);
            }
        }
        if !floats
            .iter()
            .all(|address| self.float_lists.addresses.contains(address))
            || !outers
                .iter()
                .all(|address| self.handle_lists.addresses.contains(address))
        {
            return None;
        }
        let mut kept = KeptLists {
            texts,
            renamed,
            text_lists,
            first_text: mark.values,
            ints: Vec::new(),
            floats: Vec::new(),
            outers: Vec::new(),
            moved: Vec::new(),
        };
        kept.ints.try_reserve(ints.len()).ok()?;
        kept.floats.try_reserve(floats.len()).ok()?;
        kept.outers.try_reserve(outers.len()).ok()?;
        // Nothing has changed until here, and nothing can fail from here on: a list whose buffer
        // is not where its descriptor says does not exist.
        for address in small {
            // SAFETY: `small_int_list_since` found the descriptor in one of the arena's blocks.
            let list = unsafe { &*(address as *const NativeIntList) };
            let mut copied = Box::new(NativeIntList {
                data: std::ptr::null_mut(),
                len: list.len,
                storage_id: usize::MAX,
                owned: list.owned,
                copy_on_write: list.copy_on_write,
                inline_storage: true,
                row: list.row,
                inline: list.inline,
            });
            copied.data = copied.inline.as_mut_ptr();
            kept.moved.push((address as i64, copied));
        }
        for list in self.int_lists.extract(mark.int_lists, &ints) {
            let storage = (!list.inline_storage)
                .then(|| {
                    self.int_storage
                        .get_mut(list.storage_id)
                        .map(std::mem::take)
                })
                .flatten();
            kept.ints.push((list, storage));
        }
        for list in self.float_lists.extract(mark.float_lists, &floats) {
            let storage = (!list.inline_storage)
                .then(|| {
                    self.float_storage
                        .get_mut(list.storage_id)
                        .map(std::mem::take)
                })
                .flatten();
            let boxed = self
                .boxed_float_lists
                .contains(&((&*list as *const NativeFloatList) as usize));
            kept.floats.push((list, storage, boxed));
        }
        for list in self.handle_lists.extract(mark.handle_lists, &outers) {
            let storage = (!list.inline_storage)
                .then(|| {
                    self.handle_storage
                        .get_mut(list.storage_id)
                        .map(std::mem::take)
                })
                .flatten();
            kept.outers.push((list, storage));
        }
        Some(kept)
    }

    /// Puts what `keep_lists` took back into the emptied arena. Only the handles of small lists
    /// that shared a block change, and the roots and rows that name them follow.
    pub(crate) fn restore_kept_lists(&mut self, kept: KeptLists, roots: &mut [[i64; 3]]) {
        for (mut list, storage) in kept.ints {
            if let Some(storage) = storage {
                list.storage_id = self.int_storage.len();
                self.int_storage.push(storage);
                if let Some(stored) = self.int_storage.last_mut() {
                    list.data = stored.as_mut_ptr();
                }
            }
            self.int_lists.push(list);
        }
        for (mut list, storage, boxed) in kept.floats {
            if let Some(storage) = storage {
                list.storage_id = self.float_storage.len();
                self.float_storage.push(storage);
                if let Some(stored) = self.float_storage.last_mut() {
                    list.data = stored.as_mut_ptr().cast::<u64>();
                }
            }
            let address = (&*list as *const NativeFloatList) as usize;
            self.float_lists.push(list);
            if boxed {
                self.boxed_float_lists.insert(address);
            }
        }
        let mut moved: std::collections::HashMap<i64, i64> = Default::default();
        for (before, list) in kept.moved {
            let address = (&*list as *const NativeIntList) as usize as i64;
            self.int_lists.push(list);
            moved.insert(before, address);
        }
        let first = kept.first_text as i64;
        self.values.extend(kept.texts);
        for (mut list, storage) in kept.outers {
            if let Some(storage) = storage {
                list.storage_id = self.handle_storage.len();
                self.handle_storage.push(storage);
                if let Some(stored) = self.handle_storage.last_mut() {
                    list.data = stored.as_mut_ptr();
                }
            }
            let address = (&*list as *const NativeHandleList) as usize;
            if kept.text_lists.contains(&address) {
                // SAFETY: a descriptor's data holds `len` words.
                for word in unsafe { std::slice::from_raw_parts_mut(list.data, list.len) } {
                    let place = usize::try_from(*word - first - 1).ok();
                    if let Some(name) = place.and_then(|place| kept.renamed.get(place)) {
                        *word = first + *name;
                    }
                }
            } else if !moved.is_empty() {
                // SAFETY: a descriptor's data holds `len` words.
                for row in unsafe { std::slice::from_raw_parts_mut(list.data, list.len) } {
                    if let Some(after) = moved.get(row) {
                        *row = *after;
                    }
                }
            }
            self.handle_lists.push(list);
        }
        if !moved.is_empty() {
            for root in roots.iter_mut() {
                if root[1] == NATIVE_SAFEPOINT_INT_LIST_TAG {
                    if let Some(after) = moved.get(&root[2]) {
                        root[2] = *after;
                    }
                }
            }
        }
    }

    /// The list of rows a function hands back, as the interpreter holds it: rows it did not
    /// touch are the rows of the argument they came from, and a row held twice is one value.
    pub(crate) fn rows_result(
        &self,
        handle: i64,
        row: &Type,
        arguments: &[Value],
    ) -> Option<Value> {
        if let Some(list) = self.constant_origin(handle) {
            return Some(list.clone());
        }
        let outer = self.handle_list(handle)?;
        let capacity = if outer.inline_storage {
            outer.len
        } else {
            self.handle_storage.get(outer.storage_id)?.capacity()
        };
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        let handles = unsafe { std::slice::from_raw_parts(outer.data, outer.len) };
        if !self.rows_fit(handles) {
            return None;
        }
        let mut made: std::collections::HashMap<i64, Value> = Default::default();
        let mut rows = Vec::with_capacity(capacity.max(handles.len()));
        for held in handles {
            let argument = self.entry_rows.get(held).and_then(|(argument, at)| {
                match arguments.get(*argument) {
                    Some(Value::List(rows)) => rows.get(*at),
                    _ => None,
                }
            });
            if let Some(value) = argument.or_else(|| made.get(held)) {
                rows.push(value.clone());
                continue;
            }
            let value = self.list_result_value(*held, row)?;
            if !self.is_constant_list(*held) {
                // SAFETY: the arena holds every row that is not a constant.
                if unsafe { row_header(*held) }.row == ROW_COUNTED {
                    made.insert(*held, value.clone());
                }
            }
            rows.push(value);
        }
        Some(Value::List(Shared::new(rows)))
    }

    /// Remembers which argument's rows the rows of `outer` are (see `rows_result`), and that the
    /// function's own name for the argument holds them.
    pub(crate) fn note_entry_rows(&mut self, outer: i64, argument: usize) {
        self.rows_are_counted(outer);
        let Some(list) = self.handle_list(outer) else {
            return;
        };
        // SAFETY: as above.
        let rows = unsafe { std::slice::from_raw_parts(list.data, list.len) }.to_vec();
        for (at, row) in rows.into_iter().enumerate() {
            self.entry_rows.insert(row, (argument, at));
        }
    }
}

/// `TakeItem` on a list of rows for machine code (see `take_row`): 0 when the interpreter must
/// run the function.
pub(crate) unsafe extern "C" fn native_row_take(
    arena: *mut NativeListArena,
    words: *mut i64,
    outers: i64,
    rows: i64,
    index: i64,
) -> i64 {
    if arena.is_null() || words.is_null() {
        return 0;
    }
    // SAFETY: machine code passes the arena of the running call and that many words.
    let names = name_counts(outers);
    let (arena, words) = unsafe {
        (
            &mut *arena,
            std::slice::from_raw_parts_mut(words, 1 + names.0 + names.1 + rows as usize),
        )
    };
    arena.take_row(words, names, index).unwrap_or(0)
}

/// `ListSetLocal` on a list of rows for machine code (see `put_row`): the list the local holds
/// after it, or 0.
pub(crate) unsafe extern "C" fn native_row_put(
    arena: *mut NativeListArena,
    words: *mut i64,
    outers: i64,
    index: i64,
    row: i64,
) -> i64 {
    if arena.is_null() || words.is_null() || row == 0 {
        return 0;
    }
    // SAFETY: as above.
    let (outers, planes) = name_counts(outers);
    let (arena, words) = unsafe {
        (
            &mut *arena,
            std::slice::from_raw_parts_mut(words, 1 + outers + planes),
        )
    };
    match arena.put_row(words, outers, index, row) {
        Some(()) => words[0],
        None => 0,
    }
}

/// Whether a list of rows holds a named row that is about to be updated (see `row_alone`):
/// `words` is the row and then the function's names of lists of rows. 0 when the interpreter must
/// run the function.
pub(crate) unsafe extern "C" fn native_row_alone(
    arena: *mut NativeListArena,
    words: *mut i64,
    outers: i64,
    at: i64,
) -> i64 {
    if arena.is_null() || words.is_null() {
        return 0;
    }
    // SAFETY: machine code passes the arena of the running call and that many words.
    let (outers, planes) = name_counts(outers);
    let (arena, words) = unsafe {
        (
            &mut *arena,
            std::slice::from_raw_parts(words, 1 + outers + planes),
        )
    };
    let (outers, planes) = words[1..].split_at(outers);
    match arena.row_alone(words[0], at, Holders { outers, planes }) {
        Some(()) => 1,
        None => {
            arena.decline_persists = true;
            0
        }
    }
}

/// Marks the rows of a list literal of rows as held by it.
pub(crate) unsafe extern "C" fn native_rows_enter(arena: *mut NativeListArena, outer: i64) -> i64 {
    if arena.is_null() {
        return 0;
    }
    // SAFETY: as above.
    let arena = unsafe { &mut *arena };
    let Some(list) = arena.handle_list(outer) else {
        return 0;
    };
    // SAFETY: a descriptor's data holds `len` words while the arena lives.
    let rows = unsafe { std::slice::from_raw_parts(list.data, list.len) }.to_vec();
    for row in rows {
        arena.row_enters(row);
    }
    outer
}

/// Runs `update` on `list` as the interpreter finds it: a list a second local holds (`held` is
/// not 0) reads as one something else holds, so it is copied and stays as it was.
///
/// SAFETY: `list` is a list descriptor the arena or the program holds.
unsafe fn as_held(
    arena: *mut NativeListArena,
    list: i64,
    held: i64,
    update: impl FnOnce() -> i64,
) -> i64 {
    // SAFETY: every kind of list descriptor has its marks at the same places.
    let owned = held != 0 && unsafe { row_header(list) }.owned;
    if owned {
        // SAFETY: as above. The program's own lists are never owned, so none is written to.
        unsafe { row_header(list) }.owned = false;
    }
    let result = update();
    if owned {
        // SAFETY: as above.
        unsafe { row_header(list) }.owned = true;
    }
    if result != 0 && result != list {
        // SAFETY: as above; the arena is the one of the running call.
        unsafe { (*arena).count_row_copy(row_header(result).len) };
    }
    result
}

/// `set xs = list_push(xs, value)` on a local whose list another local may hold too.
pub(crate) unsafe extern "C" fn native_list_push_held(
    arena: *mut NativeListArena,
    list: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    if arena.is_null() || list == 0 {
        return 0;
    }
    // SAFETY: machine code passes the arena of the running call and one of its lists.
    unsafe {
        as_held(arena, list, held, || {
            native_list_push(arena, list as usize as *mut std::ffi::c_void, value, kind)
        })
    }
}

/// `set xs[index] = value` on a local whose list another local may hold too.
pub(crate) unsafe extern "C" fn native_list_set_held(
    arena: *mut NativeListArena,
    list: i64,
    index: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    if arena.is_null() || list == 0 {
        return 0;
    }
    let pointer = list as usize as *mut std::ffi::c_void;
    // SAFETY: as above.
    unsafe {
        as_held(arena, list, held, || {
            let updated = match kind {
                NATIVE_LIST_FLOAT_KIND => native_list_set_float_local(arena, pointer, index, value),
                NATIVE_LIST_INT_KIND => native_list_set_int_local(arena, pointer, index, value),
                NATIVE_LIST_BOOL_KIND => native_list_set_bool_local(arena, pointer, index, value),
                NATIVE_LIST_HANDLE_KIND.. => {
                    return native_list_set_handle(&mut *arena, list, index, value, kind)
                        .unwrap_or(0);
                }
                _ => std::ptr::null_mut(),
            };
            updated as usize as i64
        })
    }
}

/// What `list_insert` and `list_remove` do to the words of a list.
#[derive(Clone, Copy)]
enum Edit {
    Insert(usize, i64),
    Remove(usize),
}

impl NativeListArena {
    /// The buffer of a list of `kind`, given one of its own first when its items are inline.
    ///
    /// SAFETY: `list` is a descriptor of that kind the arena holds, and is not a constant.
    unsafe fn edit_in_place(&mut self, list: i64, kind: i64, edit: Edit) -> Option<()> {
        macro_rules! edit {
            ($descriptor:ty, $storage:ident, $item:expr, $pointer:expr) => {{
                // SAFETY: as above.
                let descriptor = unsafe { &mut *(list as usize as *mut $descriptor) };
                if descriptor.inline_storage {
                    let len = descriptor.len;
                    if let Edit::Remove(at) = edit {
                        descriptor.inline.copy_within(at + 1..len, at);
                    }
                    let kept = len - usize::from(matches!(edit, Edit::Remove(_)));
                    self.$storage.try_reserve(1).ok()?;
                    let mut moved = Vec::new();
                    // The interpreter's list keeps the room of an item it loses, which the next
                    // insertion is charged by, so the list needs a buffer to have it.
                    moved.try_reserve_exact(len).ok()?;
                    for bits in &descriptor.inline[..kept] {
                        moved.push($item(*bits as i64)?);
                    }
                    descriptor.storage_id = self.$storage.len();
                    descriptor.inline_storage = false;
                    self.$storage.push(moved);
                    if matches!(edit, Edit::Remove(_)) {
                        let storage = self.$storage.last_mut()?;
                        descriptor.data = $pointer(storage.as_mut_ptr());
                        descriptor.len = kept;
                        return Some(());
                    }
                }
                let storage = self.$storage.get_mut(descriptor.storage_id)?;
                match edit {
                    Edit::Insert(at, word) => {
                        storage.try_reserve(1).ok()?;
                        storage.insert(at, $item(word)?);
                    }
                    Edit::Remove(at) => {
                        storage.remove(at);
                    }
                }
                descriptor.data = $pointer(storage.as_mut_ptr());
                descriptor.len = storage.len();
                Some(())
            }};
        }
        match kind {
            NATIVE_LIST_FLOAT_KIND => edit!(
                NativeFloatList,
                float_storage,
                |bits: i64| Float64::new(f64::from_bits(bits as u64)),
                |pointer: *mut Float64| pointer.cast::<u64>()
            ),
            NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
                edit!(NativeIntList, int_storage, |bits: i64| Some(bits), |p| p)
            }
            NATIVE_LIST_HANDLE_KIND => {
                edit!(
                    NativeHandleList,
                    handle_storage,
                    |bits: i64| Some(bits),
                    |p| p
                )
            }
            _ => None,
        }
    }

    /// `list_insert` or `list_remove` on a list, in place when `held` is false and nothing
    /// outside the function holds it, and on a copy otherwise, charged as the interpreter
    /// charges it. Returns the list it leaves. `record_item` says that the value inserted is
    /// the arena's copy of a record of scalars, which a list of records keeps as its item.
    ///
    /// SAFETY: `list` is a descriptor of `kind` the arena or the program holds.
    unsafe fn edit_list(
        &mut self,
        list: i64,
        kind: i64,
        held: bool,
        edit: Edit,
        record_item: bool,
    ) -> Option<i64> {
        // SAFETY: as above.
        let header = unsafe { native_list_header(self, list, kind) }?;
        let (len, capacity) = (header.len, header.capacity);
        let shared = held || !header.owned || header.copy_on_write;
        let rows = kind == NATIVE_LIST_HANDLE_KIND
            && len > 0
            // SAFETY: a descriptor's data holds `len` words while the arena lives.
            && self.is_row(unsafe { *header.data });
        let bytes = |capacity: usize| {
            if header.value_list {
                size_of::<Vec<Value>>().saturating_add(capacity.saturating_mul(size_of::<Value>()))
            } else {
                size_of::<Vec<Float64>>()
                    .saturating_add(capacity.saturating_mul(size_of::<Float64>()))
            }
        };
        let charged = match edit {
            Edit::Insert(at, value) => {
                if at > len || len >= self.max_collection_items {
                    return None;
                }
                let row = kind == NATIVE_LIST_HANDLE_KIND && self.is_row(value);
                // A list of handles takes what a push takes: a text, a record held as a value.
                let fits = row
                    || record_item
                    || if kind == NATIVE_LIST_HANDLE_KIND {
                        crate::handle_item(self, value).is_some()
                    } else {
                        native_list_item_fits(self, kind, value)
                    };
                if !fits {
                    return None;
                }
                if shared || capacity == len {
                    bytes(capacity.saturating_mul(2).max(len.saturating_add(1)).max(4))
                } else {
                    0
                }
            }
            Edit::Remove(at) => {
                if at >= len {
                    return None;
                }
                if shared {
                    bytes(len)
                } else {
                    0
                }
            }
        };
        if charged != 0 && !self.charge(charged) {
            return None;
        }
        let left = if shared {
            // SAFETY: nothing has changed the list since its header was read.
            let words = unsafe { header.words() };
            if rows {
                self.share_rows(&words);
            }
            // The copy holds exactly the items, as the interpreter's does. A list of boxed
            // floats stays one.
            if kind == NATIVE_LIST_FLOAT_KIND && header.value_list {
                self.boxed_float_lists.try_reserve(1).ok()?;
            }
            self.count_row_copy(words.len());
            let copy = native_store_updated_list(self, kind, false, words)?;
            if kind == NATIVE_LIST_FLOAT_KIND && header.value_list {
                self.boxed_float_lists.insert(copy as usize);
            }
            copy
        } else {
            list
        };
        if rows {
            if let Edit::Remove(at) = edit {
                let data = self.handle_list(left)?.data;
                // SAFETY: `at` is below the descriptor's length.
                self.row_leaves(unsafe { *data.add(at) });
            }
        }
        // SAFETY: the list is the arena's own: a constant is never owned, so it was copied.
        unsafe { self.edit_in_place(left, kind, edit) }?;
        match edit {
            Edit::Insert(_, value) if kind == NATIVE_LIST_HANDLE_KIND && self.is_row(value) => {
                self.row_enters(value);
            }
            // The interpreter holds an empty list of any type as a list of boxed values.
            Edit::Remove(_) if kind == NATIVE_LIST_FLOAT_KIND && len == 1 && !header.value_list => {
                if let Some(storage) = self
                    .float_storage
                    .get_mut(self.float_lists.find_address(left as usize)?.storage_id)
                {
                    *storage = Vec::new();
                    let data = storage.as_mut_ptr().cast::<u64>();
                    self.float_lists.find_address_mut(left as usize)?.data = data;
                }
                self.boxed_float_lists.insert(left as usize);
            }
            _ => {}
        }
        Some(left)
    }

    /// Whether `handle` is the descriptor of a list.
    fn is_row(&self, handle: i64) -> bool {
        self.int_list(handle).is_some()
            || self.float_list(handle).is_some()
            || self.handle_list(handle).is_some()
    }
}

/// `list_insert` on a list for machine code: the list it leaves, or 0 when the interpreter must
/// run the function. `held` is not 0 when the function holds the list elsewhere too.
pub(crate) unsafe extern "C" fn native_list_insert(
    arena: *mut NativeListArena,
    list: i64,
    index: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    let (Ok(index), false) = (usize::try_from(index), arena.is_null() || list == 0) else {
        return 0;
    };
    // SAFETY: machine code passes the arena of the running call and one of its lists.
    let arena = unsafe { &mut *arena };
    let record = (kind >= NATIVE_LIST_RECORD_KIND)
        .then(|| usize::try_from(kind - NATIVE_LIST_RECORD_KIND).ok())
        .flatten();
    let value = match record {
        // The list keeps the arena's copy of the record's words, as a push does.
        Some(record) => {
            // SAFETY: as above.
            let fits = unsafe { native_list_header(arena, list, NATIVE_LIST_HANDLE_KIND) }
                .is_some_and(|header| index <= header.len);
            if !fits {
                return 0;
            }
            let Some(kept) = arena.store_native_record_copy(value, record) else {
                return 0;
            };
            // SAFETY: the arena's own copy, just made.
            let words = unsafe { (*(kept as usize as *const NativeRecord)).len };
            arena.count_row_copy(words.saturating_add(2));
            kept
        }
        None => value,
    };
    let kind = kind.min(NATIVE_LIST_HANDLE_KIND);
    // SAFETY: as above.
    unsafe {
        arena.edit_list(
            list,
            kind,
            held != 0,
            Edit::Insert(index, value),
            record.is_some(),
        )
    }
    .unwrap_or(0)
}

/// `list_remove` on a list for machine code, as `native_list_insert`.
pub(crate) unsafe extern "C" fn native_list_remove(
    arena: *mut NativeListArena,
    list: i64,
    index: i64,
    kind: i64,
    held: i64,
) -> i64 {
    let (Ok(index), false) = (usize::try_from(index), arena.is_null() || list == 0) else {
        return 0;
    };
    let kind = kind.min(NATIVE_LIST_HANDLE_KIND);
    // SAFETY: as above.
    unsafe { (*arena).edit_list(list, kind, held != 0, Edit::Remove(index), false) }.unwrap_or(0)
}

/// Whether two values are one map, set, record or list: the same storage.
pub(crate) fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Map(left), Value::Map(right)) => Shared::ptr_eq(left, right),
        (Value::List(left), Value::List(right)) => Shared::ptr_eq(left, right),
        (Value::Float64List(left), Value::Float64List(right)) => Shared::ptr_eq(left, right),
        (Value::Record(_, left), Value::Record(_, right)) => Shared::ptr_eq(left, right),
        _ => false,
    }
}

/// How many values hold the storage of a map, set, record or list.
pub(crate) fn holders(value: &Value) -> usize {
    match value {
        Value::List(items) => Shared::strong_count(items),
        Value::Float64List(items) => Shared::strong_count(items),
        Value::Map(map) => Shared::strong_count(map),
        Value::Record(_, fields) => Shared::strong_count(fields),
        _ => 1,
    }
}

/// Whether `value` is the map or set `target` or holds it anywhere.
pub(crate) fn holds_value(value: &Value, target: &Value, looked_at: &mut usize) -> bool {
    *looked_at = looked_at.saturating_add(1);
    if same_value(value, target) {
        return true;
    }
    // The items of a list and the entries of a map have one type: where the first is a scalar,
    // none holds anything.
    let scalar = |first: Option<&Value>| {
        matches!(
            first,
            None | Some(
                Value::Int(_)
                    | Value::Text(_)
                    | Value::Bool(_)
                    | Value::Float64(_)
                    | Value::Bytes(_)
            )
        )
    };
    match value {
        Value::Map(held) => {
            !scalar(held.iter_unordered().next().map(|(_, value)| value))
                && held
                    .iter_unordered()
                    .any(|(_, value)| holds_value(value, target, looked_at))
        }
        Value::Record(_, fields) => fields
            .iter()
            .any(|value| holds_value(value, target, looked_at)),
        Value::List(items) => {
            !scalar(items.first())
                && items
                    .iter()
                    .any(|value| holds_value(value, target, looked_at))
        }
        Value::OptionSome(value) | Value::ResultOk(value) | Value::ResultErr(value) => {
            holds_value(value, target, looked_at)
        }
        _ => false,
    }
}

/// A map or set with storage of its own.
pub(crate) fn copied_value(value: &Value) -> Value {
    match value {
        Value::Map(map) => Value::Map(Shared::new(map.as_ref().clone())),
        Value::Record(name, fields) => Value::Record(
            name.clone(),
            Shared::new(fields.iter().map(copied_value).collect()),
        ),
        value => value.clone(),
    }
}

/// Before a call to a function that lets go of its names for a map before it updates it: records
/// that `map` is held outside the callee when `found` says so. Returns what `native_unlend` takes
/// back after the call, or -1 when the holders cannot be told and the interpreter must call.
pub(crate) unsafe extern "C" fn native_lend(
    arena: *mut NativeListArena,
    map: i64,
    found: i64,
) -> i64 {
    // SAFETY: machine code passes the arena of the running call.
    let Some(arena) = (unsafe { arena.as_mut() }) else {
        return -1;
    };
    let before = arena.lent.len();
    match arena.value_is_sole(map, found) {
        Some(true) => {}
        Some(false) if arena.lent.try_reserve(1).is_ok() => arena.lent.push(map),
        _ => return -1,
    }
    i64::try_from(before).unwrap_or(-1)
}

/// Takes back what `native_lend` recorded, once the call has returned.
pub(crate) unsafe extern "C" fn native_unlend(arena: *mut NativeListArena, before: i64) -> i64 {
    // SAFETY: as above.
    if let Some(arena) = unsafe { arena.as_mut() } {
        arena.lent.truncate(usize::try_from(before).unwrap_or(0));
    }
    0
}

/// Whether the container `held` (0 for a local that holds nothing yet) holds the map or set
/// `target` anywhere, for an update that would change it.
pub(crate) unsafe extern "C" fn native_holds_value(
    arena: *mut NativeListArena,
    held: i64,
    target: i64,
) -> i64 {
    if arena.is_null() || held == 0 {
        return 0;
    }
    // SAFETY: machine code passes the arena of the running call.
    i64::from(unsafe { &mut *arena }.container_holds(held, target))
}

/// What machine code found of who holds a map or set it is about to update (see
/// `native_backend::emit_rows::emit_value_holders`).
pub(crate) const VALUE_HELD: i64 = 1;
/// A closure may hold it, which machine code cannot see.
pub(crate) const VALUE_MAY_BE_HELD: i64 = 2;
/// Something else holds the map it is an entry of.
pub(crate) const VALUE_PARENT_HELD: i64 = 4;
/// A constant of the program may hold it.
pub(crate) const VALUE_MAY_BE_CONSTANT: i64 = 8;

impl NativeListArena {
    pub(crate) fn container_holds(&mut self, held: i64, target: i64) -> bool {
        let Some(value) = self.value(target) else {
            return false;
        };
        let mut looked_at = 0;
        let found = self.name_holds(held, target, value, &mut looked_at);
        self.holders_searched = self.holders_searched.saturating_add(looked_at);
        found
    }

    /// Whether what a name of the function holds is `value` or holds it anywhere. `target` is the
    /// handle of the value, 0 when it has none.
    pub(crate) fn name_holds(
        &self,
        held: i64,
        target: i64,
        value: &Value,
        looked_at: &mut usize,
    ) -> bool {
        // Held by a value, it is held twice: only the lists and options of machine code hold a
        // handle, which the count does not show.
        let counted = holders(value) > 1;
        let mut pending = vec![held];
        while let Some(handle) = pending.pop() {
            *looked_at += 1;
            if handle == 0 {
                continue;
            }
            if handle == target {
                return true;
            }
            if let Some(list) = self.handle_list(handle) {
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                pending.extend(unsafe { std::slice::from_raw_parts(list.data, list.len) });
            } else if let Some(tagged) = self.tagged_value(handle) {
                if tagged.payload_tag == 4 {
                    pending.push(tagged.payload);
                }
            } else if counted {
                if let Some(held) = self.value(handle) {
                    if holds_value(held, value, looked_at) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether the interpreter would find the map or set at `handle` held once, from what machine
    /// code saw. `None` when that cannot be told, or telling it costs more than it saves.
    pub(crate) fn value_is_sole(&mut self, handle: i64, found: i64) -> Option<bool> {
        if found & VALUE_HELD != 0 || self.lent.contains(&handle) {
            return Some(false);
        }
        let place = usize::try_from(handle.checked_sub(1)?).ok()?;
        let Some(value) = self.values.get(place) else {
            // A constant.
            return Some(false);
        };
        let count = holders(value);
        if count == 1 {
            return Some(true);
        }
        // Values nothing names stay in the arena until a loop turns. The interpreter has let go
        // of them.
        if found & VALUE_MAY_BE_CONSTANT != 0 {
            let mut looked_at = 0;
            let constant = self.constants.as_ref().is_some_and(|constants| {
                constants
                    .all_values()
                    .any(|constant| holds_value(constant, value, &mut looked_at))
            });
            self.holders_searched = self.holders_searched.saturating_add(looked_at);
            if constant {
                return Some(false);
            }
        }
        if found & VALUE_MAY_BE_HELD == 0 {
            return Some(true);
        }
        let value = self.values.get(place)?;
        let left_behind = self
            .values
            .iter()
            .filter(|held| same_value(held, value))
            .count();
        (count == left_behind).then_some(true)
    }

    /// Whether looking through containers has cost more than running the interpreter would.
    fn holders_cost_too_much(&self) -> bool {
        self.holders_searched
            > self
                .values_updated
                .saturating_mul(64)
                .saturating_add(1 << 16)
    }

    /// Counts an update of a map or set, and says whether to go on in machine code.
    pub(crate) fn count_value_update(&mut self) -> Option<()> {
        self.values_updated = self.values_updated.saturating_add(1);
        if self.holders_cost_too_much() {
            self.decline_persists = true;
            return None;
        }
        Some(())
    }

    /// The map at `handle` as an entry `key` of the map at `parent`, when the interpreter would
    /// change it where it is: the entry is its only holder but for the names being updated.
    pub(crate) fn sole_entry(&mut self, handle: i64, parent: i64, key: &str) -> bool {
        let place = handle
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < self.values.len());
        let Some(place) = place else {
            return false;
        };
        let room = match self.value(parent) {
            Some(Value::Map(entries)) => entries.len(),
            _ => return false,
        };
        let child = std::mem::replace(&mut self.values[place], Value::Unit);
        self.forget_dead_holders(&child, 2, room);
        self.values[place] = child;
        let (child, Some(Value::Map(entries))) = (&self.values[place], self.value(parent)) else {
            return false;
        };
        entries
            .get(key)
            .is_some_and(|entry| same_value(entry, child))
            && (holders(child) == 2
                || entries
                    .iter_unordered()
                    .filter(|(_, entry)| same_value(entry, child))
                    .count()
                    == 1)
    }

    /// Takes `value`, which the arena no longer has in its place, out of the places nothing names
    /// any more: what is left of earlier turns of a loop. `living` holders stay. The newest places
    /// are looked at first, and no more of them than copying the map (and `room` items) would
    /// take.
    pub(crate) fn forget_dead_holders(&mut self, value: &Value, living: usize, room: usize) {
        let len = match value {
            Value::Map(map) => map.len(),
            Value::List(items) => items.len(),
            Value::Float64List(items) => items.len(),
            Value::Record(_, fields) => fields.len(),
            _ => return,
        };
        let most = len.saturating_add(room).saturating_mul(4).max(16);
        for held in self.values.iter_mut().rev().take(most) {
            if holders(value) <= living {
                break;
            }
            if same_value(held, value) {
                *held = Value::Unit;
            }
        }
    }

    /// The map at `place`, which nothing names but the function being run, to be changed there:
    /// `None` when something dead still holds it.
    pub(crate) fn sole_map_mut(&mut self, place: usize) -> Option<&mut TextMap> {
        let value = std::mem::replace(self.values.get_mut(place)?, Value::Unit);
        self.forget_dead_holders(&value, 1, 0);
        self.values[place] = value;
        match &mut self.values[place] {
            Value::Map(map) => Shared::get_mut(map),
            _ => None,
        }
    }

    /// Sets `key` in the map at `handle`, which is the entry `entry` of the map at `parent` too,
    /// in both.
    pub(crate) fn set_in_entry(
        &mut self,
        handle: i64,
        parent: i64,
        entry: &str,
        key: &SharedText,
        value: Value,
    ) -> Option<()> {
        let place = |handle: i64| usize::try_from(handle.checked_sub(1)?).ok();
        let (child_place, parent_place) = (place(handle)?, place(parent)?);
        let child = std::mem::replace(self.values.get_mut(child_place)?, Value::Unit);
        let Value::Map(child) = child else {
            return None;
        };
        let child = Value::Map(child);
        self.forget_dead_holders(&child, 2, 0);
        drop(child);
        let Value::Map(entries) = self.values.get_mut(parent_place)? else {
            return None;
        };
        let Value::Map(child) = Shared::make_mut(entries).get_mut(entry)? else {
            return None;
        };
        let values = Shared::make_mut(child);
        if let Some(existing) = values.get_mut(key) {
            *existing = value;
        } else {
            values.insert(SharedText::clone(key), value);
        }
        let child = Value::Map(Shared::clone(child));
        self.values[child_place] = child;
        Some(())
    }
}

impl NativeListArena {
    /// The function of a map or set at one instruction, run on the interpreter's value the arena
    /// holds. One that changes a map or set does it in place when the function holds it nowhere
    /// else, and on a copy otherwise, as the interpreter's holder count has it.
    pub(crate) fn execute_collection_operation(
        &mut self,
        request: &NativeOperationRequest<'_>,
    ) -> Option<i64> {
        let runtime = self.runtime_context.detached()?;
        let function = runtime
            .artifact
            .functions
            .get(usize::try_from(request.function_index).ok()?)?;
        let instruction = function
            .code
            .get(usize::try_from(request.instruction_index).ok()?)?;
        let changed = match &instruction.op {
            Op::Collection(function) | Op::CollectionLocal(function, _) => *function,
            _ => return None,
        };
        let (arguments, tags) = (request.arguments, request.argument_tags);
        if native_backend::native_collection_arguments(changed)? != arguments.len()
            || arguments.len() != tags.len()
            || request.result_tag != 4
        {
            return None;
        }
        let span = instruction.span;
        let tally = runtime.budget.begin_tally();
        if !changed.updates_local() {
            let operand = if changed == guion_model::CollectionFunction::SetFromList {
                self.decode_bridge_list(arguments[0])?.0
            } else {
                self.bridge_handle_argument(arguments, tags, 0)?.clone()
            };
            let outcome = guion_vm_core::read_collection(
                changed,
                vec![operand],
                &runtime.limits,
                &runtime.budget,
                span,
            );
            let charged = tally.charged();
            drop(tally);
            let Ok(value) = outcome else {
                // The interpreter runs the instruction again and raises the error.
                runtime.budget.refund_allocation(charged);
                return None;
            };
            let stored = self.store_collection_items(changed, value, arguments, runtime);
            if stored.is_some() {
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
            } else {
                runtime.budget.refund_allocation(charged);
            }
            return stored;
        }
        let operand = if tags[1] == 4 {
            self.bridge_handle_argument(arguments, tags, 1)?.clone()
        } else {
            self.decode_bridge_value(arguments[1], tags[1])?
        };
        let handle = arguments[0];
        self.count_value_update()?;
        let Some(sole) = self.value_is_sole(handle, arguments[2]) else {
            self.decline_persists = true;
            return None;
        };
        let place = usize::try_from(handle.checked_sub(1)?)
            .ok()
            .filter(|index| sole && *index < self.values.len());
        let mut target = match place {
            Some(index) => {
                let value = std::mem::replace(&mut self.values[index], Value::Unit);
                self.forget_dead_holders(&value, 1, 0);
                if holders(&value) == 1 {
                    value
                } else {
                    // What still holds it is dead: the interpreter changes it where it is.
                    copied_value(&value)
                }
            }
            _ => self.bridge_handle_argument(arguments, tags, 0)?.clone(),
        };
        let outcome = guion_vm_core::update_collection(
            changed,
            &mut target,
            vec![operand],
            &runtime.limits,
            &runtime.budget,
            span,
        );
        let charged = tally.charged();
        drop(tally);
        self.charged_bytes = self.charged_bytes.saturating_add(charged);
        if let Err(error) = outcome {
            // Part of it may be done, so it is raised here and not run again.
            self.host_error = Some(error);
            return None;
        }
        if let Some(index) = place {
            self.values[index] = target;
            return Some(handle);
        }
        let unchanged = match (self.bridge_handle_argument(arguments, tags, 0)?, &target) {
            (Value::Map(before), Value::Map(after)) => Shared::ptr_eq(before, after),
            (Value::Record(_, before), Value::Record(_, after)) => Shared::ptr_eq(before, after),
            _ => false,
        };
        if unchanged {
            return Some(handle);
        }
        self.store_value(target)
    }

    /// The handle of what a function that reads a map or list made: a map, or a list of the type
    /// machine code named.
    fn store_collection_items(
        &mut self,
        function: guion_model::CollectionFunction,
        value: Value,
        arguments: &[i64],
        runtime: &NativeRuntimeContext,
    ) -> Option<i64> {
        if function == guion_model::CollectionFunction::SetFromList {
            return self.store_value(value);
        }
        let Type::List(item) = interned_type(*arguments.get(1)?)? else {
            return None;
        };
        match &*item {
            Type::List(row) => self.store_native_rows(&value, row),
            Type::Record(name) => {
                let index = runtime
                    .artifact
                    .records
                    .iter()
                    .position(|record| record.name == *name)?;
                self.store_native_record_list(&value, index)
            }
            _ => self.store_native_list_owned(&value, &item),
        }
    }

    /// Lets go of the operands that ended with the instruction (see
    /// `native_backend::released_operands`).
    pub(crate) fn release_operands(&mut self, bits: u8, arguments: &[i64]) {
        for (operand, handle) in arguments.iter().enumerate().rev() {
            if bits & (1 << operand) == 0 {
                continue;
            }
            let Some(index) = handle
                .checked_sub(1)
                .and_then(|index| usize::try_from(index).ok())
                .filter(|index| *index < self.values.len())
            else {
                continue;
            };
            if index + 1 == self.values.len() {
                self.values.pop();
            } else {
                self.values[index] = Value::Unit;
            }
        }
    }
}
