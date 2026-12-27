//! Address-stable list and tagged-value storage shared with JIT code.

use super::*;

// JIT code keeps raw pointers to list descriptors and tagged values. Boxes and
// inline slots plus fixed-capacity overflow chunks keep their addresses stable.
#[allow(clippy::vec_box)]
/// Boxed descriptors with stable addresses and constant-time address membership.
pub(crate) struct AddressedBoxes<T> {
    pub(crate) items: Vec<Box<T>>,
    pub(crate) addresses:
        std::collections::HashSet<usize, std::hash::BuildHasherDefault<AddressHasher>>,
}

#[derive(Default)]
pub(crate) struct AddressHasher(u64);

impl std::hash::Hasher for AddressHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn write_usize(&mut self, value: usize) {
        // The words before count too: a key may be an address and a type.
        self.0 = (self.0.rotate_left(5) ^ (value as u64 >> 3)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_i64(&mut self, value: i64) {
        self.write_usize(value as usize);
    }
}

impl<T> AddressedBoxes<T> {
    pub(crate) fn new() -> Self {
        Self {
            items: Vec::new(),
            addresses: Default::default(),
        }
    }

    pub(crate) fn try_reserve(
        &mut self,
        additional: usize,
    ) -> Result<(), std::collections::TryReserveError> {
        self.items.try_reserve(additional)?;
        self.addresses.try_reserve(additional)
    }

    pub(crate) fn push(&mut self, item: Box<T>) {
        self.items.push(item);
        // Moving a Box into the Vec retags it, which invalidates any pointer taken from it
        // earlier. Take (and expose) the address from the stored Box so the handle's
        // provenance is the one that stays valid.
        if let Some(stored) = self.items.last() {
            self.addresses.insert((&**stored as *const T) as usize);
        }
    }

    /// Takes the descriptor at `address` out, if this holds it. The last descriptor moves into
    /// its place, so a frame's mark (a position in this list) stays valid only when the
    /// descriptor removed was pushed at or after every live mark: `floor` is the most recent
    /// one, and a descriptor below it is left in place.
    pub(crate) fn remove_address(&mut self, address: usize, floor: usize) -> Option<Box<T>> {
        if !self.addresses.contains(&address) {
            return None;
        }
        let position = self
            .items
            .iter()
            .position(|item| (&**item as *const T) as usize == address)?;
        // Taking a descriptor out from below a live frame's mark would move another one into
        // its place and break that mark, so it stays where it is.
        if position < floor {
            return None;
        }
        self.addresses.remove(&address);
        Some(self.items.swap_remove(position))
    }

    /// Takes the descriptors at `wanted` addresses that were pushed at or after position `from`
    /// out, in the order they were pushed. The others at or after `from` move up.
    pub(crate) fn extract<H: std::hash::BuildHasher>(
        &mut self,
        from: usize,
        wanted: &std::collections::HashSet<usize, H>,
    ) -> Vec<Box<T>> {
        let mut taken = Vec::new();
        if wanted.is_empty() || from >= self.items.len() {
            return taken;
        }
        let tail = self.items.split_off(from);
        for item in tail {
            let address = (&*item as *const T) as usize;
            if wanted.contains(&address) {
                self.addresses.remove(&address);
                taken.push(item);
            } else {
                self.items.push(item);
            }
        }
        taken
    }

    /// Drops the last descriptor when `handle` names it: a temporary that died at the
    /// instruction that pushed nothing after it.
    pub(crate) fn pop_if_last(&mut self, handle: i64) {
        let Ok(address) = usize::try_from(handle) else {
            return;
        };
        if self
            .items
            .last()
            .is_some_and(|item| (&**item as *const T) as usize == address)
        {
            self.addresses.remove(&address);
            self.items.pop();
        }
    }

    pub(crate) fn last_mut(&mut self) -> Option<&mut Box<T>> {
        self.items.last_mut()
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.addresses.clear();
    }

    /// Drops every descriptor from position `len` on (the ones pushed after a mark).
    pub(crate) fn truncate(&mut self, len: usize) {
        if len >= self.items.len() {
            return;
        }
        for item in &self.items[len..] {
            self.addresses.remove(&((&**item as *const T) as usize));
        }
        self.items.truncate(len);
    }

    /// Whether the descriptor at `address` was pushed at or after position `from`: `None` when
    /// this does not hold it.
    pub(crate) fn pushed_since(&self, from: usize, address: usize) -> Option<bool> {
        if !self.addresses.contains(&address) {
            return None;
        }
        if from == 0 {
            return Some(true);
        }
        Some(self.items.get(from..).is_some_and(|tail| {
            tail.iter()
                .any(|item| (&**item as *const T) as usize == address)
        }))
    }

    pub(crate) fn find_address_mut(&mut self, address: usize) -> Option<&mut T> {
        if !self.addresses.contains(&address) {
            return None;
        }
        // The address is a live boxed descriptor owned by `items`, and `&mut self` is the only
        // way in.
        Some(unsafe { &mut *(address as *mut T) })
    }

    pub(crate) fn find_address(&self, address: usize) -> Option<&T> {
        if !self.addresses.contains(&address) {
            return None;
        }
        // The address is a live boxed descriptor owned by `items`.
        Some(unsafe { &*(address as *const T) })
    }
}

impl<T> Default for AddressedBoxes<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::ops::Deref for AddressedBoxes<T> {
    type Target = Vec<Box<T>>;

    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

/// Where every store of the arena stood when a function with a caller started, and when it last
/// retired handles. A function's loop safepoint retires the handles made at or after its mark that
/// its live locals do not hold. Everything before the mark belongs to its callers, which keep
/// holding it, so it is left exactly as it is.
///
/// Nothing older than the mark can refer to anything newer: values and records are built from
/// their parts, and the only lists a function appends to are ones it made itself (see
/// `list_local_is_exclusive`), which are newer than its mark.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct ArenaMark {
    pub(crate) values: usize,
    array_views: usize,
    pub(crate) float_lists: usize,
    pub(crate) int_lists: usize,
    pub(crate) handle_lists: usize,
    float_storage: usize,
    int_storage: usize,
    handle_storage: usize,
    native_records: usize,
    record_blocks: usize,
    inline_int_chunks: usize,
    inline_int_last: usize,
    inline_tagged: usize,
    tagged_chunks: usize,
    tagged_last: usize,
    /// Entries made since the mark that a safepoint waits for before it looks at the arena.
    floor: usize,
    /// What `charged_bytes` was when the frame last retired handles.
    charged_at: usize,
}

thread_local! {
    /// How many times a loop safepoint on this thread has retired dead handles.
    static SAFEPOINT_RECLAMATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times a loop safepoint on this thread has retired dead handles, for tests that check
/// a loop really did.
#[doc(hidden)]
pub fn native_safepoint_reclamations() -> u64 {
    SAFEPOINT_RECLAMATIONS.with(std::cell::Cell::get)
}

/// The bytes a frame sets aside for its mark.
#[cfg_attr(not(feature = "jit"), allow(dead_code))]
pub(crate) const ARENA_MARK_BYTES: u32 = size_of::<ArenaMark>() as u32;

/// The lengths of an arena's backing stores, to put back what a staged list added.
#[derive(Clone, Copy)]
struct StagedMarks {
    values: usize,
    int_storage: usize,
    float_storage: usize,
    handle_storage: usize,
}

impl StagedMarks {
    fn of(arena: &NativeListArena) -> Self {
        Self {
            values: arena.values.len(),
            int_storage: arena.int_storage.len(),
            float_storage: arena.float_storage.len(),
            handle_storage: arena.handle_storage.len(),
        }
    }
}

#[derive(Clone, Copy)]
enum StagedKind {
    Floats,
    Ints,
    Handles,
}

/// A list argument in the arena for the length of one call (see `stage_list_argument`).
#[derive(Clone, Copy)]
pub(crate) struct StagedList {
    kind: StagedKind,
    address: usize,
    before: StagedMarks,
    after: StagedMarks,
}

/// Whether running an instruction a second time can be told from running it once: it changes
/// or consumes something outside the program, or reads something that moves on between two
/// reads (the next line of an open file, the time, random bytes, a task's result). Kinds of
/// operation that hold handles or reach outside are counted whole.
fn seen_twice(op: &guion_model::Op) -> bool {
    use guion_model::Op;
    guion_model::is_outside_effect(op)
        || matches!(
            op,
            Op::FileOpenLines
                | Op::FileNextLine
                | Op::FileClose
                | Op::CsvOpen
                | Op::CsvNext
                | Op::UnixTimeMs
                | Op::TimeTodayLocal
                | Op::TimeResolveLocal
                | Op::Sleep
                | Op::RandomBytes
                | Op::RandomSeed
                | Op::Crypto(_)
                | Op::Fs(_)
                | Op::FsWalk
                | Op::Process(_)
                | Op::Frames(_)
                | Op::Parquet(_)
                | Op::Document(_)
                | Op::Archive(_)
                | Op::TogetherExit
                | Op::FirstReady(_)
                | Op::FirstValue(_)
                | Op::LogDefaultLevel
        )
}

pub(crate) struct NativeListArena {
    pub(crate) float_lists: AddressedBoxes<NativeFloatList>,
    /// Arrays held by native code; an array's handle is the address of its descriptor.
    pub(crate) array_views: AddressedBoxes<NativeArrayView>,
    pub(crate) float_storage: Vec<Vec<Float64>>,
    /// Descriptors (by address) of Float64 lists the interpreter holds as a `List` of boxed
    /// values rather than as packed floats: what `map_list`, `filter_list` and a sort give for an
    /// empty result, and what a push onto one keeps. A push onto such a list is charged for the
    /// size of a `Value`, and it is handed back as a `List`.
    pub(crate) boxed_float_lists: std::collections::HashSet<usize>,
    pub(crate) int_lists: AddressedBoxes<NativeIntList>,
    pub(crate) inline_int_lists: Vec<Vec<NativeIntList>>,
    pub(crate) int_storage: Vec<Vec<i64>>,
    pub(crate) handle_lists: AddressedBoxes<NativeHandleList>,
    pub(crate) handle_storage: Vec<Vec<i64>>,
    // Native code holds raw pointers to each descriptor, so each needs a stable address.
    #[allow(clippy::vec_box)]
    pub(crate) native_records: Vec<Box<NativeRecord>>,
    pub(crate) native_record_types: Vec<usize>,
    pub(crate) native_record_fields: Vec<Box<[i64]>>,
    pub(crate) native_record_indices:
        HashMap<i64, usize, std::hash::BuildHasherDefault<AddressHasher>>,
    /// Records of scalars a loop safepoint carried over for a live list, one block per list:
    /// the list's records are copied into one allocation and registered once, by the address
    /// range of their descriptors (`record_block_starts`), not one by one.
    record_blocks: Vec<NativeRecordBlock>,
    record_block_starts: std::collections::BTreeMap<usize, usize>,
    /// How many records the blocks hold.
    record_block_records: usize,
    /// The blocks records pushed onto a list are copied into while they have room (see
    /// `push_record_into_block`), one for each record type: the type and the block's index in
    /// `record_blocks`.
    open_record_blocks: Vec<(usize, usize)>,
    pub(crate) values: Vec<Value>,
    /// Maps handed to a call that something outside the callee still holds (see
    /// `map_releasing_functions`), innermost last.
    pub(crate) lent: Vec<i64>,
    /// The program's constants, which every arena reads in place.
    pub(crate) constants: Option<Arc<NativeConstants>>,
    /// Heap block of `NATIVE_INLINE_TAGGED_VALUES` slots, owned through this raw pointer so that
    /// no reference to the arena (or to a slot) can retag the memory native code writes to.
    /// Freed in `Drop`.
    pub(crate) inline_tagged_base: *mut NativeTaggedValue,
    pub(crate) inline_tagged_value_len: usize,
    pub(crate) tagged_values: Vec<Vec<NativeTaggedValue>>,
    pub(crate) tagged_chunk_starts: std::collections::BTreeMap<usize, usize>,
    pub(crate) native_vm_continuations: Vec<NativeVmContinuationFrame>,
    pub(crate) runtime_context: ContextSlot,
    /// Each record's index and whether it has a native layout, by name, for the artifact last
    /// attached: built once per artifact instead of searching every definition by name for each
    /// record value that crosses into machine code.
    record_lookup: Option<Arc<NativeRecordLookup>>,
    pub(crate) host_error: Option<RuntimeError>,
    /// Set by a helper that declined for a reason that will hold on every later call (see
    /// `native_higher_order`), so the instance can keep the function out of machine code.
    pub(crate) decline_persists: bool,
    /// The bytes of the charge that the memory limit refused the machine code that then gave
    /// up, 0 when it refused none (see `Runtime::forget_refusals`).
    pub(crate) refused_growth: usize,
    /// The bytes of the second form of a value that the memory limit left no room for
    /// (`handover_fits`), 0 when every one fitted.
    pub(crate) handover_refused: std::cell::Cell<usize>,
    /// The function the interpreter entered machine code at, `usize::MAX` where the call is
    /// not one the interpreter runs again when it is given up (`handover_fits`).
    pub(crate) rerun_entry: std::cell::Cell<usize>,
    /// Whether the interpreter may run `rerun_entry` again from its start: 0 not yet asked,
    /// 1 it may, 2 the function can reach an outside effect.
    rerun_known: std::cell::Cell<u8>,
    /// Where the rows of the lists of rows this call was handed came from: the argument and the
    /// place in it. Empty unless the function may hand such rows back (see `native_rows`).
    pub(crate) entry_rows: std::collections::HashMap<
        i64,
        (usize, usize),
        std::hash::BuildHasherDefault<AddressHasher>,
    >,
    /// How many rows copies of lists of rows have shared, and how many were looked through to
    /// find who holds one.
    pub(crate) rows_copied: usize,
    pub(crate) rows_searched: usize,
    /// How many values were looked at to find who holds a map or set, and how many updates of one
    /// asked.
    pub(crate) holders_searched: usize,
    pub(crate) values_updated: usize,
    /// Bytes of the copies those updates made since the last safepoint, read by machine code.
    pub(crate) row_copy_bytes: i64,
    /// Set when machine code updated in place a list it did not make (`list_push` or `list_set`
    /// on a list nothing else held): a list argument it hands back is then not the caller's
    /// value as it was.
    pub(crate) entry_lists_changed: bool,
    /// Written by machine code just before an array kernel or `array_set` assignment whose
    /// holder plan counts holders at run time (`native_backend::ARRAY_PLAN_AT_RUN_TIME`): bit
    /// `k` set when operand `k` (the local, for `array_set`) is held by nothing but the value
    /// the kernel is handed, as the interpreter would find it.
    pub(crate) array_sole_operands: u8,
    pub(crate) budget: *const Budget,
    pub(crate) profile: Option<Arc<RuntimeProfileCounters>>,
    pub(crate) max_collection_items: usize,
    pub(crate) charged_bytes: usize,
    pub(crate) output_limit_bytes: usize,
    pub(crate) initial_output_bytes: usize,
    pub(crate) committed_output_bytes: usize,
    pub(crate) pending_output: String,
    /// Each pending print as (end offset in `pending_output`, bytes), for effect records in order.
    pub(crate) pending_print_bytes: Vec<(usize, usize)>,
    /// Standard-error lines native code printed, each with how much of `pending_output` came before it.
    pub(crate) pending_stderr: Vec<(usize, String, Span)>,
    pub(crate) pending_stderr_bytes: usize,
    /// Bytes this native run has already written to standard output and standard error (see
    /// `flush_if_due`).
    pub(crate) flushed_stdout: usize,
    pub(crate) flushed_stderr: usize,
    /// The first bytes of what was written, kept so a VM replay can be compared with it.
    pub(crate) flushed_stdout_text: Vec<u8>,
    pub(crate) flushed_stderr_text: Vec<u8>,
    pub(crate) last_flush: Option<std::time::Instant>,
    /// Loop backedges left before the next look at held output (see `flush_tick`).
    pub(crate) flush_ticks_left: u32,
    pub(crate) reclaim_floor: usize,
    /// What `charged_bytes` was when the arena was last reclaimed.
    pub(crate) charged_at_reclaim: usize,
    pub(crate) reclamations: u64,
    /// The call depth machine code was entered at. A function running deeper shares this arena
    /// with the frames above it, whose handles it cannot see.
    pub(crate) entry_depth: usize,
    /// How many entries the arena holds that a batch of calls put there for all of its calls (the
    /// captured values of the function it calls), which a call that leaves nothing behind
    /// leaves in place.
    pub(crate) baseline_entries: usize,
    /// Whether those entries are still the ones the batch staged: a reset or a reclamation of
    /// handles ends that.
    pub(crate) baseline_valid: bool,
    /// Descriptors taken out of the arena after a call, kept so the next element's list does not
    /// allocate one (see `stage_small_list`).
    // A descriptor points into its own inline storage, so it stays boxed.
    #[allow(clippy::vec_box)]
    spare_float_lists: Vec<Box<NativeFloatList>>,
    #[allow(clippy::vec_box)]
    spare_int_lists: Vec<Box<NativeIntList>>,
    /// The words a closure's captured lists and text are passed as when machine code calls it
    /// through a function value, by the closure's captured values (held so the address names
    /// them for as long as the entry stays). The entries are the arena's own, and go with them.
    capture_cache: Vec<(Shared<Vec<Value>>, Vec<i64>)>,
    /// The lists of records or results read out of a record's field, by the interpreter's list
    /// they were made from (held, so its address names it while the entry stays): reading the
    /// field again reads the same native list, which is not owned, so an update copies it, as
    /// the interpreter copies the list the record shares. Each entry also keeps how many handle
    /// lists the arena held once the list was made: a safepoint that keeps that many keeps the
    /// list (and the items made before it), and the entry with it. The last number is how many
    /// arena entries the list and its items took.
    pub(crate) field_lists: Vec<(Shared<Vec<Value>>, i64, usize, usize)>,
    /// The same for the lists of whole numbers, flags and floats read out of a record's field.
    pub(crate) scalar_field_lists: Vec<ScalarFieldList>,
    /// How many list items this entry made from lists in record fields (see `entry_work`).
    pub(crate) field_items_made: usize,
    /// The native lists made from the interpreter's lists inside an `Option` or `Result`, by the
    /// value's handle and the list's type, so reading one out twice reads one list.
    adopted_lists: std::collections::HashMap<(i64, i64), i64>,
    /// The same by the storage of the interpreter's list, for a list that is read out of a map
    /// again and again under a new handle each time.
    pub(crate) adopted_storage: AdoptedStorage,
    /// Records a batch of calls reads in place (see `NATIVE_BORROWED_HANDLE_BASE`): the items of
    /// a list that outlives the batch, owned by the caller's arena or by the interpreter's list.
    /// Kept through `reset`, cleared when the entry goes back to its pool.
    borrowed: *const Value,
    borrowed_len: usize,
}

/// A native list of words made from a list a record's field holds: the interpreter's list (held, so
/// its storage names it), the native one, whether its items are flags, and how many Int and Float64
/// lists the arena held once it was made. A safepoint that keeps that many keeps the list.
pub(crate) struct ScalarFieldList {
    pub(crate) held: Value,
    list: i64,
    flags: bool,
    int_lists: usize,
    float_lists: usize,
}

/// Whether two lists of the interpreter's are one list, by their storage.
pub(crate) fn same_list(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::List(left), Value::List(right)) => Shared::ptr_eq(left, right),
        (Value::Float64List(left), Value::Float64List(right)) => Shared::ptr_eq(left, right),
        _ => false,
    }
}

/// `AdoptedList` by the address of the storage and the list's type.
pub(crate) type AdoptedStorage = std::collections::HashMap<
    (usize, i64),
    AdoptedList,
    std::hash::BuildHasherDefault<AddressHasher>,
>;

/// A native list made from a list of the interpreter's, and the entry of the arena that holds the
/// interpreter's list: while it does, no other list can have the same storage.
#[derive(Clone, Copy)]
pub(crate) struct AdoptedList {
    pub(crate) list: i64,
    pub(crate) holder: i64,
}

/// Handles from here up to `NATIVE_CONSTANT_HANDLE_BASE` name a record a batch of calls reads in
/// place, without a copy: the item at `index` of the arena's borrowed records is
/// `NATIVE_BORROWED_HANDLE_BASE + (index << NATIVE_BORROWED_FIELD_BITS)`, and adding `field + 1`
/// names that record's field (a Text field read hands it out this way).
pub(crate) const NATIVE_BORROWED_HANDLE_BASE: i64 = 1_i64 << 59;
pub(crate) const NATIVE_BORROWED_FIELD_BITS: u32 = 12;

const NATIVE_INLINE_TAGGED_VALUES: usize = 8;
/// How many lists read out of record fields the arena remembers at once (`field_lists`).
const MAX_FIELD_LISTS: usize = 64;
/// A list of words this short is made again on each read of its field: that costs less than a look
/// through the ones remembered.
const MIN_SHARED_FIELD_WORDS: usize = 32;

/// How long native code may sit on printed lines before the next print writes them out.
const FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(2);
/// Loop backedges between looks at held output: a tight loop turns over in a few nanoseconds, so
/// this keeps the clock read rare and still bounds the delay to about the flush interval.
const FLUSH_TICK_BACKEDGES: u32 = 256;
/// Printed bytes that are written out at once regardless of the interval.
const FLUSH_BACKLOG_BYTES: usize = 64 * 1024;

/// Arena entries that must accumulate before a loop safepoint attempts to retire dead handles.
const NATIVE_ARENA_RECLAIM_MIN_ENTRIES: usize = 2048;
/// List items an entry must copy into a fresh native frame before its cost is tracked.
pub(crate) const LIST_ITEMS_TRACKED_AT_ENTRY: usize = 4096;
/// Copy-dominated large entries after which VM callers run the function in the VM.
pub(crate) const COPY_DOMINATED_ENTRY_LIMIT: u8 = 8;
/// Safepoint root kind for a `List[Text]` local stored as a native handle list.
pub(crate) const NATIVE_SAFEPOINT_TEXT_LIST_TAG: i64 = 5;
/// Safepoint root kinds for a `List[Int]`/`List[Bool]` and a `List[Float64]` local: the
/// descriptor and its buffer are kept as they are, so a large live list is not copied.
pub(crate) const NATIVE_SAFEPOINT_INT_LIST_TAG: i64 = 6;
pub(crate) const NATIVE_SAFEPOINT_FLOAT_LIST_TAG: i64 = 7;
/// Safepoint root kind for a list of records (of any layout): a handle list stored again from its
/// records, with the room it had.
pub(crate) const NATIVE_SAFEPOINT_RECORD_LIST_TAG: i64 = 8;
/// Safepoint root kind for a list of records of scalars: the list's records are copied into one
/// block (`NativeRecordBlock`) and the list stored again over the copies, with the room it had.
pub(crate) const NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG: i64 = 9;
/// Safepoint root kind for one record of scalars a local holds: the record is copied into a
/// block of its own and the local names the copy.
pub(crate) const NATIVE_SAFEPOINT_SCALAR_RECORD_TAG: i64 = 16;
/// Safepoint root kinds for a list of rows of `Int` or `Bool`, of `Float64` and of `Text`, and for
/// lists of such lists: the lists and their buffers stay where they are.
pub(crate) const NATIVE_SAFEPOINT_INT_ROWS_TAG: i64 = 10;
pub(crate) const NATIVE_SAFEPOINT_FLOAT_ROWS_TAG: i64 = 11;
pub(crate) const NATIVE_SAFEPOINT_TEXT_ROWS_TAG: i64 = 12;
pub(crate) const NATIVE_SAFEPOINT_INT_PLANES_TAG: i64 = 13;
pub(crate) const NATIVE_SAFEPOINT_FLOAT_PLANES_TAG: i64 = 14;
pub(crate) const NATIVE_SAFEPOINT_TEXT_PLANES_TAG: i64 = 15;

/// What the innermost lists of a list a safepoint keeps hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeptItems {
    Words,
    Floats,
    Texts,
}

/// How deep a list a safepoint keeps where it is goes (1 for a list of numbers or text), and what
/// is in it. `None` for a root that is stored again.
pub(crate) fn kept_list_shape(tag: i64) -> Option<(usize, KeptItems)> {
    match tag {
        NATIVE_SAFEPOINT_INT_LIST_TAG => Some((1, KeptItems::Words)),
        NATIVE_SAFEPOINT_FLOAT_LIST_TAG => Some((1, KeptItems::Floats)),
        NATIVE_SAFEPOINT_TEXT_LIST_TAG => Some((1, KeptItems::Texts)),
        NATIVE_SAFEPOINT_INT_ROWS_TAG => Some((2, KeptItems::Words)),
        NATIVE_SAFEPOINT_FLOAT_ROWS_TAG => Some((2, KeptItems::Floats)),
        NATIVE_SAFEPOINT_TEXT_ROWS_TAG => Some((2, KeptItems::Texts)),
        NATIVE_SAFEPOINT_INT_PLANES_TAG => Some((3, KeptItems::Words)),
        NATIVE_SAFEPOINT_FLOAT_PLANES_TAG => Some((3, KeptItems::Floats)),
        NATIVE_SAFEPOINT_TEXT_PLANES_TAG => Some((3, KeptItems::Texts)),
        _ => None,
    }
}

/// Whether `tag` is one of the kinds above for a list of lists.
fn is_kept_rows(tag: i64) -> bool {
    kept_list_shape(tag).is_some_and(|(depth, _)| depth > 1)
}

/// Safepoint root kinds from here up name a type the arena keeps in `intern_type`'s table: a
/// value whose type has a list inside (an `Option` or `Result` of one), materialized by that type
/// and stored again.
pub(crate) const NATIVE_SAFEPOINT_TYPED_BASE: i64 = 64;

/// The `kind` word `native_make_tagged_value` takes to adopt the list an `Option` or `Result`
/// holds as a list machine code can read (`NativeListArena::adopt_list_payload`).
pub(crate) const NATIVE_ADOPT_LIST: i64 = 100;

static INTERNED_TYPES: std::sync::Mutex<Vec<guion_model::Type>> = std::sync::Mutex::new(Vec::new());

/// A number that names `ty` for as long as the process runs; the same type always gets the same
/// number.
#[cfg(feature = "jit")]
pub(crate) fn intern_type(ty: &guion_model::Type) -> i64 {
    let mut table = INTERNED_TYPES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let index = table
        .iter()
        .position(|known| known == ty)
        .unwrap_or_else(|| {
            table.push(ty.clone());
            table.len() - 1
        });
    i64::try_from(index).unwrap_or(0)
}

pub(crate) fn interned_type(index: i64) -> Option<guion_model::Type> {
    INTERNED_TYPES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(usize::try_from(index).ok()?)
        .cloned()
}

/// Records of scalars kept together for one list (see `NativeListArena::record_blocks`): the
/// descriptors and the words they point into, each one allocation.
struct NativeRecordBlock {
    /// Never grown past its capacity, so the descriptors keep their addresses: a block that
    /// records are pushed into (see `NativeListArena::push_record_into_block`) has room
    /// reserved, and only its first `len` descriptors are records.
    descriptors: Vec<NativeRecord>,
    /// Read through the descriptors' pointers; grown, like `descriptors`, only within its
    /// capacity.
    fields: Vec<i64>,
    record_index: usize,
}

impl NativeRecordBlock {
    fn len(&self) -> usize {
        self.descriptors.len()
    }

    fn start(&self) -> usize {
        self.descriptors.as_ptr() as usize
    }

    /// A block of `count` records of `words` words each, from their words in order. `None` when
    /// the words do not make `count` such records or there is no room for the descriptors.
    fn from_fields(
        fields: Vec<i64>,
        count: usize,
        words: usize,
        record_index: usize,
    ) -> Option<Self> {
        if count.checked_mul(words)? != fields.len() {
            return None;
        }
        let base = fields.as_ptr();
        let mut descriptors: Vec<NativeRecord> = Vec::new();
        descriptors.try_reserve_exact(count).ok()?;
        for index in 0..count {
            descriptors.push(NativeRecord {
                // SAFETY: `index * words` is within the block's words (or 0 for an empty record).
                fields: unsafe { base.add(index * words) },
                len: words,
            });
        }
        Some(Self {
            descriptors,
            fields,
            record_index,
        })
    }
}

/// Bytes charged since the last safepoint reclamation that make the next safepoint look at the
/// arena even when few entries have piled up: a few large dead lists are as much to give back as
/// many small ones.
const NATIVE_ARENA_RECLAIM_CHARGED_BYTES: usize = 16 * 1024 * 1024;

/// The entry count at which the next reclamation is due, after one took the arena from `before`
/// entries to `after`. Twice what is live; four times when most of it was live, since a loop
/// whose values mostly stay (a list it keeps growing) would otherwise copy them all again after
/// every small step of growth.
fn next_reclaim_floor(before: usize, after: usize) -> usize {
    let factor = if after.saturating_mul(2) > before {
        4
    } else {
        2
    };
    after
        .saturating_mul(factor)
        .max(NATIVE_ARENA_RECLAIM_MIN_ENTRIES)
}

/// What a safepoint waits for in charged bytes before it retires handles. It grows with what the
/// last reclamation left alive (`floor` is twice that), so a loop that keeps a big list pays for
/// each retirement in proportion to the work between them, not once every 16 MiB.
fn reclaim_charged_threshold(floor: usize) -> usize {
    NATIVE_ARENA_RECLAIM_CHARGED_BYTES.max(floor.saturating_mul(64))
}

pub(crate) struct NativeVmContinuationFrame {
    pub(crate) function_index: usize,
    pub(crate) ip: usize,
    pub(crate) depth: usize,
    pub(crate) call_site: Option<Span>,
    pub(crate) locals: Vec<Value>,
    pub(crate) stack: Vec<Value>,
}

/// The runtime context of the invocation an arena belongs to, held through a raw pointer so that a
/// reference to it (`detached`) is not a borrow of the arena: operations read the context while
/// they change the arena.
pub(crate) struct ContextSlot(*mut NativeRuntimeContext);

impl ContextSlot {
    pub(crate) const fn empty() -> Self {
        Self(std::ptr::null_mut())
    }

    pub(crate) fn as_ref(&self) -> Option<&NativeRuntimeContext> {
        // SAFETY: the pointer is null or the one `set` made from a live box.
        unsafe { self.0.as_ref() }
    }

    /// The context with no tie to this borrow of the slot. The caller keeps it only while the
    /// slot is not set or cleared, which the arena does when an invocation starts and when it is
    /// reset, never while an operation runs.
    pub(crate) fn detached<'a>(&self) -> Option<&'a NativeRuntimeContext> {
        // SAFETY: as in `as_ref`, and the caller's promise above.
        unsafe { self.0.as_ref() }
    }

    pub(crate) fn set(&mut self, context: NativeRuntimeContext) {
        self.clear();
        self.0 = Box::into_raw(Box::new(context));
    }

    pub(crate) fn clear(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from `Box::into_raw` in `set` and is cleared here once.
            drop(unsafe { Box::from_raw(self.0) });
            self.0 = std::ptr::null_mut();
        }
    }
}

impl Drop for ContextSlot {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Record definitions by name: index and whether the record has a native layout. Holds the
/// artifact it describes, so the table is never used for another artifact at the same address.
pub(crate) struct NativeRecordLookup {
    artifact: Arc<Artifact>,
    by_name: HashMap<String, (usize, bool)>,
    /// Per function, which operands of each array instruction the interpreter would hand to
    /// its kernel with a single holder (see `native_backend::array_reuse_plan`); computed on
    /// first use.
    array_plans: Vec<std::sync::OnceLock<Option<Vec<u8>>>>,
    /// Per function, which operands of each text concatenation are temporaries no one else
    /// holds (see `native_backend::text_temporary_operands`); computed on first use.
    text_plans: Vec<std::sync::OnceLock<Vec<u8>>>,
    /// Per function, which operands end with the instruction they are given to
    /// (`native_backend::released_operands`); computed on first use.
    released_plans: Vec<std::sync::OnceLock<Vec<u8>>>,
}

impl NativeRecordLookup {
    fn new(artifact: Arc<Artifact>) -> Self {
        let records = &artifact.records;
        let mut by_name = HashMap::with_capacity(records.len());
        for (index, record) in records.iter().enumerate() {
            by_name
                .entry(record.name.to_string())
                .or_insert((index, native_record_has_native_layout(record, records)));
        }
        let array_plans = (0..artifact.functions.len())
            .map(|_| std::sync::OnceLock::new())
            .collect();
        let released_plans = (0..artifact.functions.len())
            .map(|_| std::sync::OnceLock::new())
            .collect();
        let text_plans = (0..artifact.functions.len())
            .map(|_| std::sync::OnceLock::new())
            .collect();
        Self {
            artifact,
            by_name,
            array_plans,
            text_plans,
            released_plans,
        }
    }

    fn get(&self, name: &str) -> Option<(usize, bool)> {
        self.by_name.get(name).copied()
    }

    /// The holder plan of one array instruction: bit `k` is set when operand `k` has one holder.
    fn array_reuse_bits(&self, function_index: usize, instruction_index: usize) -> Option<u8> {
        let plan = self
            .array_plans
            .get(function_index)?
            .get_or_init(|| {
                let function = self.artifact.functions.get(function_index)?;
                native_backend::array_reuse_plan(function, &self.artifact.functions).ok()
            })
            .as_ref()?;
        plan.get(instruction_index).copied()
    }

    /// Which operands of one instruction the arena lets go of once it has run
    /// (`native_backend::released_operands`).
    fn released_bits(&self, function_index: usize, instruction_index: usize) -> u8 {
        let Some(plan) = self.released_plans.get(function_index) else {
            return 0;
        };
        plan.get_or_init(|| {
            self.artifact
                .functions
                .get(function_index)
                .map(|function| native_backend::released_operands(function, &self.artifact.records))
                .unwrap_or_default()
        })
        .get(instruction_index)
        .copied()
        .unwrap_or(0)
    }

    /// Which operands of one text concatenation are temporaries: bit 0 the left, bit 1 the right.
    fn text_temporary_bits(&self, function_index: usize, instruction_index: usize) -> u8 {
        let Some(plan) = self.text_plans.get(function_index) else {
            return 0;
        };
        plan.get_or_init(|| {
            self.artifact
                .functions
                .get(function_index)
                .map(native_backend::text_temporary_operands)
                .unwrap_or_default()
        })
        .get(instruction_index)
        .copied()
        .unwrap_or(0)
    }
}

#[derive(Clone)]
pub(crate) struct NativeRuntimeContext {
    pub(crate) instance: *mut Instance,
    pub(crate) artifact: Arc<Artifact>,
    pub(crate) budget: Arc<Budget>,
    pub(crate) limits: VmLimits,
}

#[derive(Clone, Copy)]
pub(crate) struct NativeOperationRequest<'a> {
    pub(crate) operation: i64,
    pub(crate) function_index: i64,
    pub(crate) instruction_index: i64,
    pub(crate) depth: i64,
    pub(crate) arguments: &'a [i64],
    pub(crate) argument_tags: &'a [i64],
    pub(crate) result_tag: i64,
}

#[derive(Clone, Copy)]
pub(crate) struct NativeJsonOperationRequest<'a> {
    pub(crate) operation: i64,
    pub(crate) arguments: &'a [i64],
    pub(crate) argument_tags: &'a [i64],
    pub(crate) result_tag: i64,
    pub(crate) span: Span,
    pub(crate) operation_name: &'static str,
    pub(crate) runtime: &'a NativeRuntimeContext,
}

impl Drop for NativeListArena {
    fn drop(&mut self) {
        // Allocated in `new` as a boxed array of `NATIVE_INLINE_TAGGED_VALUES` slots.
        drop(unsafe {
            Box::from_raw(
                self.inline_tagged_base
                    .cast::<[NativeTaggedValue; NATIVE_INLINE_TAGGED_VALUES]>(),
            )
        });
    }
}

impl NativeListArena {
    pub(crate) fn new(
        budget: *const Budget,
        max_collection_items: usize,
        output_limit_bytes: usize,
        initial_output_bytes: usize,
        profile: Option<Arc<RuntimeProfileCounters>>,
    ) -> Self {
        Self {
            float_lists: AddressedBoxes::new(),
            array_views: AddressedBoxes::new(),
            float_storage: Vec::new(),
            boxed_float_lists: std::collections::HashSet::new(),
            int_lists: AddressedBoxes::new(),
            inline_int_lists: Vec::new(),
            int_storage: Vec::new(),
            handle_lists: AddressedBoxes::new(),
            handle_storage: Vec::new(),
            native_records: Vec::new(),
            native_record_types: Vec::new(),
            native_record_fields: Vec::new(),
            native_record_indices: HashMap::default(),
            record_blocks: Vec::new(),
            record_block_starts: std::collections::BTreeMap::new(),
            record_block_records: 0,
            open_record_blocks: Vec::new(),
            values: Vec::new(),
            lent: Vec::new(),
            constants: None,
            inline_tagged_base: Box::into_raw(Box::new(
                [NativeTaggedValue {
                    kind: 0,
                    payload_tag: 0,
                    payload: 0,
                    clone_charge_bytes: 0,
                }; NATIVE_INLINE_TAGGED_VALUES],
            ))
            .cast::<NativeTaggedValue>(),
            inline_tagged_value_len: 0,
            tagged_values: Vec::new(),
            tagged_chunk_starts: std::collections::BTreeMap::new(),
            native_vm_continuations: Vec::new(),
            runtime_context: ContextSlot::empty(),
            record_lookup: None,
            host_error: None,
            entry_lists_changed: false,
            entry_rows: Default::default(),
            rows_copied: 0,
            rows_searched: 0,
            holders_searched: 0,
            values_updated: 0,
            row_copy_bytes: 0,
            array_sole_operands: 0,
            decline_persists: false,
            refused_growth: 0,
            handover_refused: std::cell::Cell::new(0),
            rerun_entry: std::cell::Cell::new(usize::MAX),
            rerun_known: std::cell::Cell::new(0),
            budget,
            profile,
            max_collection_items,
            charged_bytes: 0,
            output_limit_bytes,
            initial_output_bytes,
            committed_output_bytes: 0,
            pending_output: String::new(),
            pending_print_bytes: Vec::new(),
            pending_stderr: Vec::new(),
            pending_stderr_bytes: 0,
            flushed_stdout: 0,
            flushed_stderr: 0,
            flushed_stdout_text: Vec::new(),
            flushed_stderr_text: Vec::new(),
            last_flush: None,
            flush_ticks_left: FLUSH_TICK_BACKEDGES,
            reclaim_floor: NATIVE_ARENA_RECLAIM_MIN_ENTRIES,
            charged_at_reclaim: 0,
            reclamations: 0,
            entry_depth: 0,
            baseline_entries: 0,
            baseline_valid: false,
            spare_float_lists: Vec::new(),
            spare_int_lists: Vec::new(),
            capture_cache: Vec::new(),
            field_lists: Vec::new(),
            scalar_field_lists: Vec::new(),
            field_items_made: 0,
            adopted_lists: std::collections::HashMap::new(),
            adopted_storage: AdoptedStorage::default(),
            borrowed: std::ptr::null(),
            borrowed_len: 0,
        }
    }

    /// Returns the arena to the state `new` builds, keeping the allocations it already owns.
    /// Every field is named, so a field added to the struct must be handled here too. Nothing a
    /// previous call stored (values, handles, pending output, errors, charges) survives.
    pub(crate) fn reset(&mut self) {
        let Self {
            float_lists,
            array_views,
            float_storage,
            boxed_float_lists,
            int_lists,
            inline_int_lists,
            int_storage,
            handle_lists,
            handle_storage,
            native_records,
            native_record_types,
            native_record_fields,
            native_record_indices,
            record_blocks,
            record_block_starts,
            record_block_records,
            open_record_blocks,
            values,
            lent,
            constants,
            inline_tagged_base: _,
            inline_tagged_value_len,
            tagged_values,
            tagged_chunk_starts,
            native_vm_continuations,
            runtime_context,
            // Kept: it is checked against the artifact each time a context is attached.
            record_lookup: _,
            host_error,
            decline_persists,
            refused_growth,
            handover_refused,
            rerun_entry,
            rerun_known,
            entry_lists_changed,
            entry_rows,
            rows_copied,
            rows_searched,
            holders_searched,
            values_updated,
            row_copy_bytes,
            array_sole_operands: _,
            budget: budget_field,
            profile: profile_field,
            max_collection_items: max_items_field,
            charged_bytes,
            output_limit_bytes: output_limit_field,
            initial_output_bytes: initial_output_field,
            committed_output_bytes,
            pending_output,
            pending_print_bytes,
            pending_stderr,
            pending_stderr_bytes,
            flushed_stdout,
            flushed_stderr,
            flushed_stdout_text,
            flushed_stderr_text,
            last_flush,
            flush_ticks_left,
            reclaim_floor,
            charged_at_reclaim,
            reclamations,
            entry_depth,
            baseline_entries,
            baseline_valid,
            spare_float_lists: _,
            spare_int_lists: _,
            capture_cache,
            field_lists,
            scalar_field_lists,
            field_items_made,
            adopted_lists,
            adopted_storage,
            // Kept: a batch sets them once for all of its calls, and its entry clears them when
            // it goes back to the pool (`clear_borrowed`).
            borrowed: _,
            borrowed_len: _,
        } = self;
        capture_cache.clear();
        field_lists.clear();
        scalar_field_lists.clear();
        *field_items_made = 0;
        adopted_lists.clear();
        adopted_storage.clear();
        float_lists.clear();
        boxed_float_lists.clear();
        array_views.clear();
        float_storage.clear();
        int_lists.clear();
        inline_int_lists.clear();
        int_storage.clear();
        handle_lists.clear();
        handle_storage.clear();
        native_records.clear();
        native_record_types.clear();
        native_record_fields.clear();
        native_record_indices.clear();
        // A block is rare: an empty index is left alone rather than cleared on every call.
        open_record_blocks.clear();
        if !record_blocks.is_empty() {
            record_blocks.clear();
            record_block_starts.clear();
            *record_block_records = 0;
        }
        values.clear();
        lent.clear();
        *constants = None;
        *inline_tagged_value_len = 0;
        tagged_values.clear();
        tagged_chunk_starts.clear();
        native_vm_continuations.clear();
        runtime_context.clear();
        *host_error = None;
        *decline_persists = false;
        *refused_growth = 0;
        handover_refused.set(0);
        rerun_entry.set(usize::MAX);
        rerun_known.set(0);
        *entry_lists_changed = false;
        if !entry_rows.is_empty() {
            entry_rows.clear();
        }
        *rows_copied = 0;
        *rows_searched = 0;
        *holders_searched = 0;
        *values_updated = 0;
        *row_copy_bytes = 0;
        *budget_field = std::ptr::null();
        *profile_field = None;
        *max_items_field = 0;
        *charged_bytes = 0;
        *output_limit_field = 0;
        *initial_output_field = 0;
        *committed_output_bytes = 0;
        pending_output.clear();
        pending_print_bytes.clear();
        pending_stderr.clear();
        *pending_stderr_bytes = 0;
        *flushed_stdout = 0;
        *flushed_stderr = 0;
        flushed_stdout_text.clear();
        flushed_stderr_text.clear();
        *last_flush = None;
        *flush_ticks_left = FLUSH_TICK_BACKEDGES;
        *reclaim_floor = NATIVE_ARENA_RECLAIM_MIN_ENTRIES;
        *charged_at_reclaim = 0;
        *reclamations = 0;
        *entry_depth = 0;
        *baseline_entries = 0;
        *baseline_valid = false;
    }

    /// Sets the per-call limits of an arena that was just reset (or is pristine).
    pub(crate) fn bind(
        &mut self,
        budget: *const Budget,
        max_collection_items: usize,
        output_limit_bytes: usize,
        initial_output_bytes: usize,
        profile: Option<Arc<RuntimeProfileCounters>>,
    ) {
        self.budget = budget;
        self.max_collection_items = max_collection_items;
        self.output_limit_bytes = output_limit_bytes;
        self.initial_output_bytes = initial_output_bytes;
        self.profile = profile;
    }

    /// True when a call left nothing in the arena: no handles, charges, output or errors. A
    /// pristine arena needs no reset before the next call.
    #[inline]
    pub(crate) fn is_pristine(&self) -> bool {
        self.pristine_with(0)
    }

    /// `is_pristine` for a batch that holds entries for all of its calls: those stay.
    #[inline]
    pub(crate) fn is_pristine_over_baseline(&self) -> bool {
        self.baseline_valid && self.pristine_with(self.baseline_entries)
    }

    #[inline(always)]
    fn pristine_with(&self, entries: usize) -> bool {
        self.retained_entries() == entries
            && self.charged_bytes == 0
            && self.pending_output.is_empty()
            && self.pending_stderr.is_empty()
            && self.pending_print_bytes.is_empty()
            && self.host_error.is_none()
            && !self.decline_persists
            && self.native_vm_continuations.is_empty()
            && self.committed_output_bytes == 0
            && self.flushed_stdout == 0
            && self.flushed_stderr == 0
            && self.last_flush.is_none()
            && self.flush_ticks_left == FLUSH_TICK_BACKEDGES
            && self.reclamations == 0
            && self.charged_at_reclaim == 0
            && self.reclaim_floor == NATIVE_ARENA_RECLAIM_MIN_ENTRIES
    }

    /// `is_pristine` for a call to a function that prints and reads nothing and runs no loop
    /// safepoint: what such a call can leave behind is entries, charges and an error.
    #[inline]
    pub(crate) fn is_pristine_after_effect_free_call(&self) -> bool {
        self.charged_bytes == 0
            && self.values.is_empty()
            && self.handle_lists.is_empty()
            && self.int_lists.is_empty()
            && self.float_lists.is_empty()
            && self.array_views.is_empty()
            && self.native_records.is_empty()
            && self.record_blocks.is_empty()
            && self.inline_tagged_value_len == 0
            && self.tagged_values.is_empty()
            && self.host_error.is_none()
            && !self.decline_persists
            && self.native_vm_continuations.is_empty()
    }

    /// `is_pristine_after_effect_free_call` for a batch that holds entries for all of its calls:
    /// those stay; anything else, or a reclamation that moved them, does not.
    #[inline]
    pub(crate) fn is_pristine_over_baseline_after_effect_free_call(&self) -> bool {
        self.baseline_valid
            && self.reclamations == 0
            && self.retained_entries() == self.baseline_entries
            && self.charged_bytes == 0
            && self.host_error.is_none()
            && !self.decline_persists
            && self.native_vm_continuations.is_empty()
    }

    /// After an effect-free call whose only trace in the arena is what it charged (a record
    /// local copied, as the interpreter charges): the charges stay with the budget, as a reset
    /// would leave them, and the arena is ready for the next call without one. False, with
    /// nothing changed, when the call left anything else.
    #[inline]
    pub(crate) fn settle_effect_free_charges(&mut self, over_baseline: bool) -> bool {
        if self.charged_bytes == 0 {
            return false;
        }
        let charged = std::mem::replace(&mut self.charged_bytes, 0);
        let clean = if over_baseline {
            self.is_pristine_over_baseline_after_effect_free_call()
        } else {
            self.is_pristine_after_effect_free_call()
        };
        if !clean {
            self.charged_bytes = charged;
        }
        clean
    }

    /// Stores `count` records of scalars of `words` words each, given as their words in order, as
    /// one block and a list of them with room for `capacity`. The words back (or none, once they
    /// were taken into the arena) when the arena cannot.
    pub(crate) fn store_record_words_list(
        &mut self,
        fields: Vec<i64>,
        count: usize,
        words: usize,
        record_index: usize,
        capacity: usize,
    ) -> Result<i64, Vec<i64>> {
        if count.checked_mul(words) != Some(fields.len()) {
            return Err(fields);
        }
        let Some(block) = NativeRecordBlock::from_fields(fields, count, words, record_index) else {
            return Err(Vec::new());
        };
        let Some(pointers) = self.register_record_block(block) else {
            return Err(Vec::new());
        };
        self.store_owned_handle_words(pointers, capacity.max(count))
            .map_err(|_| Vec::new())
    }

    /// True when the arena has grown enough that keeping it for reuse would hold memory.
    pub(crate) fn is_oversized(&self) -> bool {
        self.retained_entries() > 1024
            || self.pending_output.capacity() > 64 * 1024
            || self.flushed_stdout_text.capacity() > 64 * 1024
            || self.flushed_stderr_text.capacity() > 64 * 1024
            || self.float_storage.capacity() > 1024
            || self.int_storage.capacity() > 1024
            || self.handle_storage.capacity() > 1024
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> bool {
        if self.budget.is_null() || !unsafe { (*self.budget).allocate(bytes) } {
            return false;
        }
        self.charged_bytes = self.charged_bytes.saturating_add(bytes);
        true
    }

    /// Whether the memory the process holds leaves room for `bytes` more inside the limit:
    /// asked before a list is made a second time, in the interpreter's form beside machine
    /// code's or the other way round. A list of less than `LIST_GROWTH_CHECK_BYTES` always
    /// fits, and so does any where no probe of the memory held is registered.
    pub(crate) fn second_form_fits(&self, bytes: usize) -> bool {
        bytes < guion_vm_core::LIST_GROWTH_CHECK_BYTES || self.room_holds(bytes)
    }

    #[cold]
    #[inline(never)]
    fn room_holds(&self, bytes: usize) -> bool {
        if self.budget.is_null() {
            return true;
        }
        // SAFETY: a non-null budget outlives the native invocation using this arena.
        unsafe { (*self.budget).live_room() }.is_none_or(|room| bytes <= room)
    }

    /// `handover_fits` for a list of rows, whose rows are counted together.
    pub(crate) fn rows_fit(&self, rows: &[i64]) -> bool {
        let items = rows
            .iter()
            .map(|row| {
                if self.constant_origin(*row).is_some() {
                    0
                } else if let Some(list) = self.int_list(*row) {
                    list.len
                } else if let Some(list) = self.float_list(*row) {
                    list.len / 3
                } else {
                    self.handle_list(*row).map_or(0, |list| list.len)
                }
            })
            .fold(rows.len(), usize::saturating_add);
        self.handover_fits(items.saturating_mul(size_of::<Value>()))
    }

    /// `second_form_fits` for a value machine code hands to the interpreter. One that does
    /// not fit is noted and not made: machine code gives the call up, what it held is freed,
    /// and the interpreter runs the call again from its start, holding the value once. That
    /// is done only where running the call twice shows nothing (`may_run_again`); anywhere
    /// else the value is made beside machine code's.
    pub(crate) fn handover_fits(&self, bytes: usize) -> bool {
        let fits = self.second_form_fits(bytes) || !self.may_run_again();
        if !fits {
            self.handover_refused.set(bytes.max(1));
        }
        fits
    }

    /// Names the function the interpreter enters machine code at, and gives back the one
    /// named before, which the caller names again when the call is over.
    pub(crate) fn enter_rerun_entry(&self, function: usize) -> (usize, u8) {
        (
            self.rerun_entry.replace(function),
            self.rerun_known.replace(0),
        )
    }

    pub(crate) fn leave_rerun_entry(&self, (function, known): (usize, u8)) {
        self.rerun_entry.set(function);
        self.rerun_known.set(known);
    }

    /// Whether the interpreter may run the call machine code is in again from its start: it
    /// was entered from the interpreter, and nothing it can reach would be seen to happen
    /// twice (`seen_twice`; output already written is not written again).
    #[cold]
    #[inline(never)]
    fn may_run_again(&self) -> bool {
        match self.rerun_known.get() {
            1 => return true,
            2 => return false,
            _ => {}
        }
        let entry = self.rerun_entry.get();
        let may = entry != usize::MAX
            && self.runtime_context.as_ref().is_some_and(|context| {
                !guion_model::reaches_instruction(&context.artifact, &[entry], seen_twice)
            });
        self.rerun_known.set(if may { 1 } else { 2 });
        may
    }

    /// After the charge for doubling a full list of `capacity` items was refused: where the
    /// memory the process holds is measured and the list is large, the charge for an eighth
    /// more items, or for as many as half the room left holds (`element` bytes each, as the
    /// interpreter counts them), and that number of items when it was taken. `None` where the
    /// list is small, no probe is registered, not a sixty-fourth more fits, or the charge is
    /// refused too. It is the interpreter's `limit_list_growth`.
    #[cold]
    #[inline(never)]
    pub(crate) fn charge_reduced_growth(
        &mut self,
        capacity: usize,
        element: usize,
    ) -> Option<usize> {
        if self.budget.is_null()
            || capacity.saturating_mul(element) < guion_vm_core::LIST_GROWTH_CHECK_BYTES
        {
            return None;
        }
        // SAFETY: a non-null budget outlives the native invocation using this arena.
        let room = unsafe { (*self.budget).live_room() }?;
        let more = (capacity / 8).min(room / 2 / element.max(1));
        if more == 0 || more < capacity / 64 {
            return None;
        }
        if !self.charge(more.saturating_mul(element)) {
            return None;
        }
        // The push goes on: the charge for doubling that was refused is forgotten.
        // SAFETY: as above.
        unsafe { (*self.budget).take_refused_bytes() };
        Some(more)
    }

    pub(crate) fn retained_entries(&self) -> usize {
        self.values
            .len()
            .saturating_add(self.handle_lists.len())
            .saturating_add(self.int_lists.len())
            .saturating_add(self.float_lists.len())
            .saturating_add(self.array_views.len())
            .saturating_add(self.native_records.len())
            .saturating_add(self.record_block_records)
            .saturating_add(self.inline_tagged_value_len)
            .saturating_add(
                self.tagged_values
                    .iter()
                    .map(Vec::len)
                    .fold(0usize, usize::saturating_add),
            )
    }

    /// How many entries the lists in `field_lists` took that were made once the arena held more
    /// than `handle_lists` handle lists. They are in use, not garbage: a list of 2,048 items or
    /// more would otherwise make a reclamation due by itself, be retired by it, and be made again,
    /// item by item, on the next read. A reclamation waits for as much garbage as there is of them.
    fn field_list_entries_since(&self, handle_lists: usize) -> usize {
        self.field_lists
            .iter()
            .filter(|(_, _, made_by, _)| *made_by > handle_lists)
            .map(|(_, _, _, entries)| *entries)
            .fold(0usize, usize::saturating_add)
    }

    /// Whether enough has piled up since the last reclamation for a safepoint to retire handles.
    pub(crate) fn reclaim_due(&self) -> bool {
        let held = self.field_list_entries_since(0);
        self.retained_entries().saturating_sub(held) >= self.reclaim_floor.max(held)
            || self.charged_bytes.saturating_sub(self.charged_at_reclaim)
                >= reclaim_charged_threshold(self.reclaim_floor)
    }

    /// The mark a function that has callers takes when it starts.
    pub(crate) fn frame_mark(&mut self) -> ArenaMark {
        // Records pushed from here on go to a block of their own, so retiring what the frame
        // made retires them with it.
        self.open_record_blocks.clear();
        ArenaMark {
            values: self.values.len(),
            array_views: self.array_views.items.len(),
            float_lists: self.float_lists.items.len(),
            int_lists: self.int_lists.items.len(),
            handle_lists: self.handle_lists.items.len(),
            float_storage: self.float_storage.len(),
            int_storage: self.int_storage.len(),
            handle_storage: self.handle_storage.len(),
            native_records: self.native_records.len(),
            record_blocks: self.record_blocks.len(),
            inline_int_chunks: self.inline_int_lists.len(),
            inline_int_last: self.inline_int_lists.last().map_or(0, Vec::len),
            inline_tagged: self.inline_tagged_value_len,
            tagged_chunks: self.tagged_values.len(),
            tagged_last: self.tagged_values.last().map_or(0, Vec::len),
            floor: NATIVE_ARENA_RECLAIM_MIN_ENTRIES,
            charged_at: self.charged_bytes,
        }
    }

    /// How many entries the arena holds that were made after `mark`.
    fn entries_since(&self, mark: &ArenaMark) -> usize {
        let mut total = self
            .values
            .len()
            .saturating_sub(mark.values)
            .saturating_add(
                self.array_views
                    .items
                    .len()
                    .saturating_sub(mark.array_views),
            )
            .saturating_add(
                self.float_lists
                    .items
                    .len()
                    .saturating_sub(mark.float_lists),
            )
            .saturating_add(self.int_lists.items.len().saturating_sub(mark.int_lists))
            .saturating_add(
                self.handle_lists
                    .items
                    .len()
                    .saturating_sub(mark.handle_lists),
            )
            .saturating_add(
                self.native_records
                    .len()
                    .saturating_sub(mark.native_records),
            )
            .saturating_add(
                self.record_blocks
                    .get(mark.record_blocks..)
                    .unwrap_or(&[])
                    .iter()
                    .map(NativeRecordBlock::len)
                    .fold(0usize, usize::saturating_add),
            )
            .saturating_add(
                self.inline_tagged_value_len
                    .saturating_sub(mark.inline_tagged),
            );
        for (index, chunk) in self
            .tagged_values
            .iter()
            .enumerate()
            .skip(mark.tagged_chunks.saturating_sub(1))
        {
            let before = if index + 1 == mark.tagged_chunks {
                mark.tagged_last
            } else {
                0
            };
            total = total.saturating_add(chunk.len().saturating_sub(before));
        }
        total
    }

    /// Whether enough has piled up since `mark` for a safepoint to retire handles.
    pub(crate) fn reclaim_due_since(&self, mark: &ArenaMark) -> bool {
        let held = self.field_list_entries_since(mark.handle_lists);
        self.entries_since(mark).saturating_sub(held) >= mark.floor.max(held)
            || self.charged_bytes.saturating_sub(mark.charged_at)
                >= reclaim_charged_threshold(mark.floor)
    }

    /// Whether the tagged value at `handle` was stored after `mark`: `None` when it is not one
    /// this arena holds.
    fn tagged_since(&self, handle: i64, mark: &ArenaMark) -> Option<bool> {
        let address = usize::try_from(handle.checked_neg()?).ok()?;
        let base = self.inline_tagged_base as usize;
        let size = size_of::<NativeTaggedValue>();
        if address >= base && address < base + NATIVE_INLINE_TAGGED_VALUES * size {
            if !(address - base).is_multiple_of(size) {
                return None;
            }
            let index = (address - base) / size;
            return (index < self.inline_tagged_value_len).then_some(index >= mark.inline_tagged);
        }
        let (start, chunk_index) = self.tagged_chunk_starts.range(..=address).next_back()?;
        let offset = address - start;
        if !offset.is_multiple_of(size) {
            return None;
        }
        let index = offset / size;
        if index >= self.tagged_values.get(*chunk_index)?.len() {
            return None;
        }
        Some(
            *chunk_index >= mark.tagged_chunks
                || (*chunk_index + 1 == mark.tagged_chunks && index >= mark.tagged_last),
        )
    }

    /// Whether a root of the given kind was made after `mark` (so this frame has to carry it
    /// over) rather than before it (so it belongs to a caller and stays as it is). `None` when the
    /// root is not something the arena can place, which stops the reclamation.
    /// The record a typed safepoint root names, when it is one machine code holds as a block of
    /// words (a record of scalars and lists of them): it is carried over as its value and stored
    /// again as such a block.
    fn typed_layout_record(&self, tag: i64) -> Option<usize> {
        if tag < NATIVE_SAFEPOINT_TYPED_BASE {
            return None;
        }
        let ty = interned_type(tag - NATIVE_SAFEPOINT_TYPED_BASE)?;
        let records = &self.runtime_context.as_ref()?.artifact.records;
        native_backend::layout_record_index(&ty, records)
    }

    fn root_since(&self, tag: i64, handle: i64, mark: &ArenaMark) -> Option<bool> {
        // A constant belongs to the program.
        if tag >= 4
            && self
                .constants
                .as_ref()
                .is_some_and(|constants| constants.holds(handle))
        {
            return Some(false);
        }
        match tag {
            NATIVE_SAFEPOINT_INT_LIST_TAG => usize::try_from(handle).ok().and_then(|address| {
                self.int_lists
                    .pushed_since(mark.int_lists, address)
                    .or_else(|| self.small_int_list_since(address, mark))
            }),
            NATIVE_SAFEPOINT_FLOAT_LIST_TAG => usize::try_from(handle)
                .ok()
                .and_then(|address| self.float_lists.pushed_since(mark.float_lists, address)),
            NATIVE_SAFEPOINT_TEXT_LIST_TAG
            | NATIVE_SAFEPOINT_RECORD_LIST_TAG
            | NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG => usize::try_from(handle)
                .ok()
                .and_then(|address| self.handle_lists.pushed_since(mark.handle_lists, address)),
            NATIVE_SAFEPOINT_SCALAR_RECORD_TAG => {
                if let Some(index) = self.native_record_indices.get(&handle) {
                    return Some(*index >= mark.native_records);
                }
                if let Some(index) = self.record_block_of(handle) {
                    return Some(index >= mark.record_blocks);
                }
                // Any other record of scalars is not the arena's: a constant, one the
                // interpreter handed over for the call, or one machine code keeps in its frame.
                Some(false)
            }
            rows if is_kept_rows(rows) => self.root_since(4, handle, mark),
            // A record that holds lists and is not the arena's (see above) may still name
            // lists made after the mark, so it is carried over as its value.
            typed if self.typed_layout_record(typed).is_some() => Some(
                self.native_record_indices
                    .get(&handle)
                    .is_none_or(|index| *index >= mark.native_records),
            ),
            typed if typed >= NATIVE_SAFEPOINT_TYPED_BASE => self.root_since(4, handle, mark),
            4 => {
                if native_backend::native_fn_immediate_index(handle).is_some()
                    || Self::borrowed_parts(handle).is_some()
                {
                    return Some(false);
                }
                if let Some(index) = self.native_record_indices.get(&handle) {
                    return Some(*index >= mark.native_records);
                }
                if let Some(block) = self.record_block_of(handle) {
                    return Some(block >= mark.record_blocks);
                }
                if let Ok(address) = usize::try_from(handle) {
                    if self.handle_lists.addresses.contains(&address) {
                        return self.handle_lists.pushed_since(mark.handle_lists, address);
                    }
                }
                if handle < 0 {
                    return self.tagged_since(handle, mark);
                }
                let index = usize::try_from(handle.checked_sub(1)?).ok()?;
                if index < self.values.len() {
                    return Some(index >= mark.values);
                }
                usize::try_from(handle)
                    .ok()
                    .and_then(|address| self.array_views.pushed_since(mark.array_views, address))
            }
            _ => Some(false),
        }
    }

    /// Drops every entry made after `mark`.
    fn truncate_to_mark(&mut self, mark: &ArenaMark) {
        self.capture_cache.clear();
        self.field_lists
            .retain(|(_, _, made_by, _)| *made_by <= mark.handle_lists);
        self.scalar_field_lists.retain(|shared| {
            shared.int_lists <= mark.int_lists && shared.float_lists <= mark.float_lists
        });
        self.adopted_lists.clear();
        self.adopted_storage.clear();
        if !self.boxed_float_lists.is_empty() {
            if let Some(tail) = self.float_lists.items.get(mark.float_lists..) {
                for list in tail {
                    self.boxed_float_lists
                        .remove(&((&**list as *const NativeFloatList) as usize));
                }
            }
        }
        self.float_lists.truncate(mark.float_lists);
        self.array_views.truncate(mark.array_views);
        self.float_storage.truncate(mark.float_storage);
        self.int_lists.truncate(mark.int_lists);
        self.int_storage.truncate(mark.int_storage);
        self.handle_lists.truncate(mark.handle_lists);
        self.handle_storage.truncate(mark.handle_storage);
        if let Some(tail) = self.native_records.get(mark.native_records..) {
            for record in tail {
                let handle = (&**record as *const NativeRecord) as usize;
                if let Ok(handle) = i64::try_from(handle) {
                    self.native_record_indices.remove(&handle);
                }
            }
        }
        self.native_records.truncate(mark.native_records);
        self.native_record_types.truncate(mark.native_records);
        self.native_record_fields.truncate(mark.native_records);
        if let Some(tail) = self.record_blocks.get(mark.record_blocks..) {
            for block in tail {
                self.record_block_starts.remove(&block.start());
                self.record_block_records = self.record_block_records.saturating_sub(block.len());
            }
        }
        self.record_blocks.truncate(mark.record_blocks);
        let blocks = self.record_blocks.len();
        self.open_record_blocks.retain(|(_, open)| *open < blocks);
        self.values.truncate(mark.values);
        self.inline_int_lists.truncate(mark.inline_int_chunks);
        if mark.inline_int_chunks > 0 {
            if let Some(last) = self.inline_int_lists.last_mut() {
                last.truncate(mark.inline_int_last);
            }
        }
        self.inline_tagged_value_len = self.inline_tagged_value_len.min(mark.inline_tagged);
        while self.tagged_values.len() > mark.tagged_chunks {
            if let Some(chunk) = self.tagged_values.pop() {
                self.tagged_chunk_starts.remove(&(chunk.as_ptr() as usize));
            }
        }
        if mark.tagged_chunks > 0 {
            if let Some(last) = self.tagged_values.get_mut(mark.tagged_chunks - 1) {
                last.truncate(mark.tagged_last);
            }
        }
    }

    /// Retire every handle that is not reachable from the supplied live locals.
    ///
    /// `roots` is `(slot, tag, raw handle)` triples. Handles are materialized,
    /// the arena is emptied, and the live values are stored again; the raw
    /// words are rewritten in place. If any root cannot be evacuated the arena
    /// is left untouched. Guest allocation charges are cumulative and unchanged.
    pub(crate) fn reclaim_dead_handles(&mut self, roots: &mut [[i64; 3]]) -> bool {
        if !self.reclaim_due() || !self.native_vm_continuations.is_empty() {
            return false;
        }
        let before = self.retained_entries();
        if !self.reclaim_since(&ArenaMark::default(), roots) {
            return false;
        }
        self.charged_at_reclaim = self.charged_bytes;
        let after = self.retained_entries();
        self.reclaim_floor = next_reclaim_floor(before, after);
        true
    }

    /// `reclaim_dead_handles` for a frame that has callers: only what was made after the frame's
    /// mark is retired, and the roots made before it are left as they are.
    pub(crate) fn reclaim_dead_handles_since(
        &mut self,
        mark: &mut ArenaMark,
        roots: &mut [[i64; 3]],
    ) -> bool {
        if !self.native_vm_continuations.is_empty() || !self.reclaim_due_since(mark) {
            return false;
        }
        let snapshot = *mark;
        let before = self.entries_since(mark);
        if !self.reclaim_since(&snapshot, roots) {
            return false;
        }
        mark.charged_at = self.charged_bytes;
        let after = self.entries_since(mark);
        mark.floor = next_reclaim_floor(before, after);
        true
    }

    /// Retires the handles made after `mark` that `roots` do not hold. False, with the arena
    /// untouched, when a root cannot be placed or carried over.
    fn reclaim_since(&mut self, mark: &ArenaMark, roots: &mut [[i64; 3]]) -> bool {
        // Which roots were made after the mark, and so have to be carried over.
        let mut carried = Vec::with_capacity(roots.len());
        for root in roots.iter() {
            // A constant, or a record a batch reads in place: neither is the arena's to retire.
            // A local that holds nothing yet, or no longer, has nothing to carry.
            if root[2] == 0 || root[2] >= NATIVE_BORROWED_HANDLE_BASE {
                carried.push(false);
                continue;
            }
            match self.root_since(root[1], root[2], mark) {
                Some(since) => carried.push(since),
                None => return false,
            }
        }
        // A carried list a closure also holds stays marked in its new descriptor, so its next
        // update still copies it as the interpreter does.
        let shared: Vec<bool> = roots
            .iter()
            .zip(&carried)
            .map(|(root, carry)| {
                *carry
                    && root[2] < NATIVE_BORROWED_HANDLE_BASE
                    && self
                        .handle_list(root[2])
                        .is_some_and(|list| list.copy_on_write)
            })
            .collect();
        // Lists of numbers and text, and lists of rows of them, are kept as they are: the
        // descriptors and the buffers move out of the arena and back, so the handle words stay
        // valid, two names of one list still name one, and nothing is copied. A list small
        // enough to share a block of descriptors is the exception: its handle changes.
        // They are taken once everything else is known to carry over.
        // The arrays that were held by nothing outside the function stay so: they are stored
        // again below as new views, which would otherwise read as possibly held by a caller, and
        // the next `array_set` on one would copy the whole array (once for every write, when the
        // array is as big as the charge that makes a reclamation due).
        let owned_arrays: Vec<bool> = roots
            .iter()
            .zip(&carried)
            .map(|(root, carry)| {
                *carry
                    && root[1] == 4
                    && root[2] < NATIVE_BORROWED_HANDLE_BASE
                    && usize::try_from(root[2])
                        .ok()
                        .and_then(|address| self.array_views.find_address(address))
                        .is_some_and(|view| view.owned && matches!(view.value, Value::Array(_)))
            })
            .collect();
        let mut live = Vec::with_capacity(roots.len());
        let mut capacities = Vec::with_capacity(roots.len());
        // A list of records of scalars keeps its records as one block, copied here before the
        // arena lets go of them. Two roots naming one list get a copy each, as text lists do.
        let mut blocks: Vec<Option<NativeRecordBlock>> = Vec::with_capacity(roots.len());
        for (root, carry) in roots.iter().zip(&carried) {
            // The room a text list has for pushes, which is what the interpreter's list charges
            // by.
            capacities.push(
                (*carry
                    && matches!(
                        root[1],
                        NATIVE_SAFEPOINT_RECORD_LIST_TAG | NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG
                    ))
                .then(|| self.handle_list(root[2]))
                .flatten()
                .map(|list| {
                    if list.inline_storage {
                        list.len
                    } else {
                        self.handle_storage
                            .get(list.storage_id)
                            .map_or(list.len, Vec::capacity)
                    }
                })
                .unwrap_or(0),
            );
            if *carry && root[1] == NATIVE_SAFEPOINT_SCALAR_RECORD_TAG {
                live.push(None);
                match self.copy_record_block(&[root[2]]) {
                    Some(block) => blocks.push(Some(block)),
                    None => {
                        return false;
                    }
                }
                continue;
            }
            if *carry && root[1] == NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG {
                live.push(None);
                let block = self.handle_list(root[2]).and_then(|list| {
                    // SAFETY: a descriptor's data holds `len` words while the arena lives.
                    let pointers = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                    self.copy_record_block(pointers)
                });
                match block {
                    Some(block) => blocks.push(Some(block)),
                    None => {
                        return false;
                    }
                }
                continue;
            }
            blocks.push(None);
            if *carry && is_kept_rows(root[1]) {
                // Rows machine code made are kept as they are; a list of rows the interpreter
                // handed over is its own value and is stored again as it is.
                if self.value(root[2]).is_none() {
                    live.push(None);
                    continue;
                }
                match self.value(root[2]).cloned() {
                    Some(value) => {
                        live.push(Some(value));
                        continue;
                    }
                    None => {
                        return false;
                    }
                }
            }
            if *carry && root[1] >= NATIVE_SAFEPOINT_TYPED_BASE {
                let value = match self.typed_layout_record(root[1]) {
                    Some(index) => self.materialize_native_record_pointer(root[2], index),
                    None => interned_type(root[1] - NATIVE_SAFEPOINT_TYPED_BASE)
                        .and_then(|ty| self.materialize_native_typed(root[2], &ty)),
                };
                match value {
                    Some(value) => live.push(Some(value)),
                    None => {
                        return false;
                    }
                }
                continue;
            }
            if !carry || !matches!(root[1], 4 | NATIVE_SAFEPOINT_RECORD_LIST_TAG) {
                live.push(None);
                continue;
            }
            match self.materialize_native_value(root[2]) {
                // Any other list at a safepoint is not carried over.
                Some(value)
                    if root[1] == 4
                        && matches!(value, Value::List(_))
                        && !is_array_list(&value) =>
                {
                    return false;
                }
                Some(value) => live.push(Some(value)),
                None => {
                    return false;
                }
            }
        }
        let Some(kept) = self.keep_lists(roots, &carried, mark) else {
            return false;
        };
        self.truncate_to_mark(mark);
        self.baseline_valid = false;
        self.restore_kept_lists(kept, roots);
        // Two names of one map, set or list stay two names of one handle: who holds it is told by
        // comparing them.
        let mut renamed: Vec<(i64, i64)> = Vec::new();
        for (((((root, value), capacity), block), shared), was_owned) in roots
            .iter_mut()
            .zip(live)
            .zip(capacities.iter().copied())
            .zip(blocks)
            .zip(shared)
            .zip(owned_arrays)
        {
            if root[1] == NATIVE_SAFEPOINT_SCALAR_RECORD_TAG {
                let Some(block) = block else { continue };
                let before = root[2];
                if let Some((_, after)) = renamed.iter().find(|(old, _)| *old == before) {
                    root[2] = *after;
                    continue;
                }
                match self
                    .register_record_block(block)
                    .and_then(|pointers| pointers.first().copied())
                {
                    Some(pointer) => {
                        root[2] = pointer;
                        renamed.push((before, pointer));
                        continue;
                    }
                    None => {
                        self.host_error.get_or_insert_with(|| {
                            RuntimeError::new(
                                "R_ALLOCATION_LIMIT",
                                "native arena could not retain a live value",
                                Span::default(),
                            )
                        });
                        return true;
                    }
                }
            }
            if root[1] == NATIVE_SAFEPOINT_SCALAR_RECORD_LIST_TAG {
                let Some(block) = block else { continue };
                let before = root[2];
                if let Some((_, after)) = renamed.iter().find(|(old, _)| *old == before) {
                    root[2] = *after;
                    continue;
                }
                let stored = self
                    .register_record_block(block)
                    .and_then(|pointers| self.store_owned_handle_words(pointers, capacity).ok());
                match stored {
                    Some(handle) => {
                        root[2] = handle;
                        renamed.push((before, handle));
                        continue;
                    }
                    None => {
                        self.host_error.get_or_insert_with(|| {
                            RuntimeError::new(
                                "R_ALLOCATION_LIMIT",
                                "native arena could not retain a live value",
                                Span::default(),
                            )
                        });
                        return true;
                    }
                }
            }
            let Some(value) = value else { continue };
            let before = root[2];
            let named = root[1] == NATIVE_SAFEPOINT_RECORD_LIST_TAG
                || root[1] == 4 && matches!(value, Value::Map(_) | Value::Record(_, _));
            if let Some((_, after)) = renamed.iter().find(|(old, _)| named && *old == before) {
                root[2] = *after;
                continue;
            }
            let stored = if root[1] == NATIVE_SAFEPOINT_RECORD_LIST_TAG {
                match value {
                    Value::List(items) => {
                        let mut encoded = Vec::new();
                        if encoded
                            .try_reserve_exact(items.len().max(capacity))
                            .is_err()
                        {
                            None
                        } else {
                            let mut all = true;
                            for item in items.iter() {
                                match self.encode_native_value(item.clone()) {
                                    Some(handle) => encoded.push(handle),
                                    None => {
                                        all = false;
                                        break;
                                    }
                                }
                            }
                            if all {
                                self.store_owned_handle_words(encoded, capacity).ok()
                            } else {
                                None
                            }
                        }
                    }
                    _ => None,
                }
            } else if is_kept_rows(root[1]) {
                self.store_value(value)
            } else if let Some(index) = self.typed_layout_record(root[1]) {
                match value {
                    Value::Record(name, fields) => {
                        self.store_native_record_value(index, name.to_string(), fields)
                    }
                    _ => None,
                }
            } else if root[1] >= NATIVE_SAFEPOINT_TYPED_BASE {
                self.encode_native_value(value)
            } else if root[1] == 4 && is_array_list(&value) {
                self.store_native_value_list(&value)
            } else {
                self.encode_native_value(value)
            };
            match stored {
                Some(handle) => {
                    root[2] = handle;
                    if named {
                        renamed.push((before, handle));
                    }
                    if shared {
                        self.mark_copy_on_write(handle);
                    }
                    if was_owned {
                        self.mark_array_owned(handle);
                    }
                }
                None => {
                    // Allocation of a handle slot failed after the arena was emptied.
                    self.host_error.get_or_insert_with(|| {
                        RuntimeError::new(
                            "R_ALLOCATION_LIMIT",
                            "native arena could not retain a live value",
                            Span::default(),
                        )
                    });
                    return true;
                }
            }
        }
        // A lent map made after the mark has a new handle, or is gone and lent no longer.
        self.lent.retain_mut(|handle| {
            if usize::try_from(*handle).is_ok_and(|handle| handle <= mark.values) {
                return true;
            }
            match renamed.iter().find(|(old, _)| old == handle) {
                Some((_, after)) => {
                    *handle = *after;
                    true
                }
                None => false,
            }
        });
        self.reclamations = self.reclamations.saturating_add(1);
        SAFEPOINT_RECLAMATIONS.with(|count| count.set(count.get().saturating_add(1)));
        true
    }

    /// `finish_json_value`, with what it charges counted in `charged_bytes`, so that a run that
    /// leaves machine code for the interpreter hands it back with the rest.
    fn finish_json_charged(
        &mut self,
        value: guion_json::Value,
        runtime: &NativeRuntimeContext,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        let tally = runtime.budget.begin_tally();
        let result = finish_json_value(value, &runtime.limits, &runtime.budget, span);
        self.charged_bytes = self.charged_bytes.saturating_add(tally.charged());
        drop(tally);
        result
    }

    pub(crate) fn charge_or_error(&mut self, bytes: usize, span: Span) -> bool {
        if self.charge(bytes) {
            true
        } else {
            self.host_error = Some(if self.budget.is_null() {
                RuntimeError::new(
                    "R_ALLOCATION_LIMIT",
                    format!(
                        "cumulative allocation budget exhausted during this invocation{}",
                        guion_vm_core::ALLOCATION_LIMIT_HINT
                    ),
                    span,
                )
            } else {
                // SAFETY: a non-null budget outlives the native invocation using this arena.
                guion_vm_core::allocation_limit_error(unsafe { &*self.budget }, bytes, span)
            });
            // Raised here, so the machine-code callers above are in its trace.
            false
        }
    }

    /// Makes room for one more value, so the next `store_value` of a value that is not an
    /// array cannot fail.
    pub(crate) fn reserve_value_slot(&mut self) -> Option<()> {
        self.values.try_reserve(1).ok()
    }

    pub(crate) fn store_value(&mut self, value: Value) -> Option<i64> {
        // A function that captures nothing is a word, not an entry.
        if let Value::Function(index) = &value {
            return native_backend::native_fn_immediate(*index);
        }
        if let Value::Array(array) = &value {
            // The macro expands once per element type; the cast is a no-op only for u8.
            #[allow(clippy::unnecessary_cast)]
            let data =
                guion_model::with_array_data!(&array.data, items => items.as_ptr() as *const u8);
            let view = NativeArrayView {
                data,
                len: array.size(),
                value,
                owned: false,
            };
            self.array_views.try_reserve(1).ok()?;
            self.array_views.push(Box::new(view));
            let stored = self.array_views.last_mut()?;
            return i64::try_from(&**stored as *const NativeArrayView as usize).ok();
        }
        self.values.try_reserve(1).ok()?;
        // These are backend handle-table entries. Their producer has already
        // charged any guest-visible value allocation; charging the handle slot
        // here would make the quota depend on whether the VM or JIT ran it.
        self.values.push(value);
        i64::try_from(self.values.len()).ok()
    }

    /// Hands over the array a handle names, leaving the handle empty. Only for an array the
    /// compiled function's holder plan proves is used once more, by the instruction taking it.
    /// Marks the list a handle names as held by something else too (a closure captured it), so
    /// that the next update in place copies it first, as the interpreter does.
    pub(crate) fn mark_copy_on_write(&mut self, handle: i64) {
        let Ok(address) = usize::try_from(handle) else {
            return;
        };
        if let Some(list) = self.int_lists.find_address_mut(address) {
            list.copy_on_write = true;
        } else if let Some(list) = self.float_lists.find_address_mut(address) {
            list.copy_on_write = true;
        } else if let Some(list) = self.handle_lists.find_address_mut(address) {
            list.copy_on_write = true;
        }
    }

    /// The array a kernel's result handle names, shared, or `None` for any other handle.
    #[inline]
    fn array_view_value(&self, handle: i64) -> Option<Value> {
        let view = self
            .array_views
            .find_address(usize::try_from(handle).ok()?)?;
        matches!(view.value, Value::Array(_)).then(|| view.value.clone())
    }

    /// Puts the array `value` in the view `handle` names, in place of what it held (an operand
    /// that died at this instruction), and returns the handle.
    fn refill_array_view(&mut self, handle: i64, value: Value) -> Option<i64> {
        let view = self
            .array_views
            .find_address_mut(usize::try_from(handle).ok()?)?;
        let Value::Array(array) = &value else {
            return None;
        };
        // The macro expands once per element type; the cast is a no-op only for u8.
        #[allow(clippy::unnecessary_cast)]
        let data = guion_model::with_array_data!(&array.data, items => items.as_ptr() as *const u8);
        view.data = data;
        view.len = array.size();
        view.value = value;
        Some(handle)
    }

    /// Takes the array out of its view for a kernel that may overwrite it, as the only holder:
    /// a copy the arena holds elsewhere (the interpreter's argument it entered with) is left
    /// to that holder, and the kernel gets its own, uncharged, as the interpreter's sole
    /// holder would have it.
    fn take_sole_array_value(&mut self, handle: i64) -> Option<Value> {
        let mut value = self.take_array_value(handle)?;
        if let Value::Array(array) = &mut value {
            if Shared::strong_count(array) > 1 {
                *array = Shared::new(array.as_ref().clone());
            }
        }
        Some(value)
    }

    /// The span of instruction `site` (the function's index in the high 32 bits, the
    /// instruction's in the low).
    fn site_span(&self, site: i64) -> Span {
        let function_index = usize::try_from(site >> 32).ok();
        let instruction_index = usize::try_from(site & 0xFFFF_FFFF).ok();
        function_index
            .zip(instruction_index)
            .and_then(|(function_index, instruction_index)| {
                let context = self.runtime_context.as_ref()?;
                let function = context.artifact.functions.get(function_index)?;
                function
                    .code
                    .get(instruction_index)
                    .map(|instruction| instruction.span)
            })
            .unwrap_or_default()
    }

    /// Where machine code's own loop of an element-wise `Array[f64]` kernel with a scalar
    /// (`array_add_scalar` and the like) writes its result, decided as the interpreter's kernel
    /// decides it: over the operand's own buffer when nothing else holds the array, otherwise
    /// into a new array of the same shape, charged first. `flags` bit 0: the holder plan says
    /// the operand is held once and dies here (`array_reuse_plan`); bit 1: its holders were
    /// counted at run time (`array_sole_operands`). Returns the view the loop writes to (the
    /// operand's own view when the result replaces it there), 0 when the charge failed (the
    /// error is raised), or -1 when the kernel itself must run (not an `Array[f64]`, or one
    /// large enough for the kernel to split over threads).
    ///
    /// The loop reads the operand's elements from where they were before this call: a copy
    /// leaves them where they are (something else holds them).
    pub(crate) fn array_f64_target(&mut self, handle: i64, flags: i64, site: i64) -> i64 {
        const KERNEL: i64 = -1;
        let Some(address) = usize::try_from(handle).ok() else {
            return KERNEL;
        };
        let sole_at_run_time = flags & 2 != 0 && self.array_sole_operands & 1 != 0;
        let Some(view) = self.array_views.find_address_mut(address) else {
            return KERNEL;
        };
        let Value::Array(array) = &mut view.value else {
            return KERNEL;
        };
        if !matches!(array.data, guion_model::ArrayData::F64(_))
            || !guion_vm_core::array::native_kernels::one_thread(array.size())
        {
            return KERNEL;
        }
        let taken = flags & 1 != 0 || sole_at_run_time;
        if taken && sole_at_run_time && Shared::strong_count(array) > 1 {
            // Held once as the interpreter counts it; the arena's other hold (the argument it
            // entered with) keeps its own, uncharged.
            *array = Shared::new(array.as_ref().clone());
        }
        if taken && Shared::strong_count(array) == 1 {
            // Overwritten in place; the buffer stays where it is.
            view.owned = true;
            return handle;
        }
        let shape = array.shape.clone();
        let size = array.size();
        let bytes = guion_vm_core::array::native_kernels::result_bytes(
            guion_model::ElementType::F64,
            shape.len(),
            size,
        );
        let span = self.site_span(site);
        if !self.charge_or_error(bytes, span) {
            return 0;
        }
        let Ok(result) =
            guion_model::ArrayValue::new(shape, guion_model::ArrayData::F64(vec![0.0; size]))
        else {
            return KERNEL;
        };
        let value = Value::Array(Shared::new(result));
        let stored = if taken {
            // The operand's view takes the result; its other holder keeps the elements the
            // loop reads.
            self.refill_array_view(handle, value)
        } else {
            self.store_value(value)
        };
        match stored {
            Some(stored) => {
                self.mark_array_owned(stored);
                stored
            }
            None => {
                self.record_bridge_panic(site >> 32, site & 0xFFFF_FFFF);
                0
            }
        }
    }

    /// Raises the error of an element-wise `Array[f64]` kernel whose result in the view
    /// `handle` has an element that is not finite, at the first such element, as the kernel
    /// raises it. Returns 0.
    pub(crate) fn array_f64_raise(&mut self, handle: i64, function: i64, site: i64) -> i64 {
        let index = usize::try_from(handle)
            .ok()
            .and_then(|address| self.array_views.find_address(address))
            .and_then(|view| match &view.value {
                Value::Array(array) => match &array.data {
                    guion_model::ArrayData::F64(items) => {
                        items.iter().position(|item| !item.is_finite())
                    }
                    _ => None,
                },
                _ => None,
            });
        let function = usize::try_from(function)
            .ok()
            .and_then(|index| guion_model::ArrayFunction::ALL.get(index).copied());
        let span = self.site_span(site);
        match (index, function) {
            (Some(index), Some(function)) => {
                let (code, message) =
                    guion_vm_core::array::native_kernels::element_error(function, false, index);
                self.host_error = Some(RuntimeError::new(code, message, span));
            }
            _ => self.record_bridge_panic(site >> 32, site & 0xFFFF_FFFF),
        }
        0
    }

    /// Lets go of the array in the view `handle`: a temporary a kernel only read, at its last
    /// use, or a local's array as a store replaces it (`array_release_on_store`). The interpreter
    /// frees such an array then, too.
    pub(crate) fn array_release(&mut self, handle: i64) {
        let _ = self.take_array_value(handle);
        self.array_views.pop_if_last(handle);
    }

    /// `array_release` for the array a local held before a store replaced it, when nothing else
    /// holds it: `held` says another name in the function holds it, and a view not marked owned
    /// may be held by a caller.
    pub(crate) fn array_release_replaced(&mut self, handle: i64, held: i64) {
        if held != 0 {
            return;
        }
        let owned = usize::try_from(handle)
            .ok()
            .and_then(|address| self.array_views.find_address(address))
            .is_some_and(|view| view.owned && matches!(view.value, Value::Array(_)));
        if owned {
            self.array_release(handle);
        }
    }

    /// Marks the view `handle` names as held by nothing outside the function: an array a
    /// kernel made.
    fn mark_array_owned(&mut self, handle: i64) {
        self.mark_array_view_owned(handle, true);
    }

    pub(crate) fn mark_array_view_owned(&mut self, handle: i64, owned: bool) {
        if let Some(view) = usize::try_from(handle)
            .ok()
            .and_then(|address| self.array_views.find_address_mut(address))
        {
            view.owned = owned;
        }
    }

    fn take_array_value(&mut self, handle: i64) -> Option<Value> {
        let view = self
            .array_views
            .find_address_mut(usize::try_from(handle).ok()?)?;
        matches!(view.value, Value::Array(_))
            .then(|| std::mem::replace(&mut view.value, Value::Unit))
    }

    #[inline]
    pub(crate) fn value(&self, handle: i64) -> Option<&Value> {
        if handle >= NATIVE_BORROWED_HANDLE_BASE {
            return self
                .borrowed_value(handle)
                .or_else(|| self.constant_value(handle));
        }
        let index = usize::try_from(handle.checked_sub(1)?).ok()?;
        self.values.get(index).or_else(|| {
            self.array_views
                .find_address(usize::try_from(handle).ok()?)
                .map(|view| &view.value)
        })
    }

    /// Reads `len` records in place for the calls of a batch: `items` must stay alive and
    /// unchanged until `clear_borrowed`.
    pub(crate) fn set_borrowed(&mut self, items: *const Value, len: usize) {
        self.borrowed = items;
        self.borrowed_len = len;
    }

    pub(crate) fn clear_borrowed(&mut self) {
        self.borrowed = std::ptr::null();
        self.borrowed_len = 0;
    }

    /// The handle of the borrowed record at `index`.
    pub(crate) fn borrowed_handle(index: usize) -> Option<i64> {
        let index = i64::try_from(index).ok()?;
        if index
            >= (NATIVE_CONSTANT_HANDLE_BASE - NATIVE_BORROWED_HANDLE_BASE)
                >> NATIVE_BORROWED_FIELD_BITS
        {
            return None;
        }
        Some(NATIVE_BORROWED_HANDLE_BASE + (index << NATIVE_BORROWED_FIELD_BITS))
    }

    /// The item index and field (0 for the record itself, else the field's index plus one) a
    /// borrowed handle names.
    #[inline]
    pub(crate) fn borrowed_parts(handle: i64) -> Option<(usize, usize)> {
        if !(NATIVE_BORROWED_HANDLE_BASE..NATIVE_CONSTANT_HANDLE_BASE).contains(&handle) {
            return None;
        }
        let offset = handle - NATIVE_BORROWED_HANDLE_BASE;
        Some((
            usize::try_from(offset >> NATIVE_BORROWED_FIELD_BITS).ok()?,
            usize::try_from(offset & ((1 << NATIVE_BORROWED_FIELD_BITS) - 1)).ok()?,
        ))
    }

    #[inline]
    fn borrowed_value(&self, handle: i64) -> Option<&Value> {
        let (index, field) = Self::borrowed_parts(handle)?;
        if index >= self.borrowed_len || self.borrowed.is_null() {
            return None;
        }
        // SAFETY: `set_borrowed`'s caller keeps `borrowed_len` items alive and unchanged while
        // they are set.
        let item = unsafe { &*self.borrowed.add(index) };
        if field == 0 {
            return Some(item);
        }
        match item {
            Value::Record(_, fields) => fields.get(field - 1),
            _ => None,
        }
    }

    pub(crate) fn constant_value(&self, handle: i64) -> Option<&Value> {
        self.constants.as_ref()?.value(handle)
    }

    /// The program's values read by handle (`NATIVE_CONSTANT_HANDLE_BASE` names the first).
    pub(crate) fn constant_values(&self) -> &[Value] {
        self.constants
            .as_ref()
            .map_or(&[], |constants| constants.values())
    }

    /// The interpreter's list when `handle` is a constant list: handing it on shares it.
    #[inline]
    pub(crate) fn constant_origin(&self, handle: i64) -> Option<&Value> {
        self.constants.as_ref()?.origin(handle)
    }

    /// The program's own native list for `list`, when it is a constant or part of one.
    #[inline]
    pub(crate) fn constant_list_handle(&self, list: &Value, item: &Type) -> Option<i64> {
        self.constants.as_ref()?.list_handle(list, item)
    }

    /// Whether the interpreter holds the Float64 list at `handle` as boxed values.
    pub(crate) fn float_list_is_boxed(&self, handle: i64) -> bool {
        self.boxed_float_lists.contains(&(handle as usize))
            || matches!(self.constant_origin(handle), Some(Value::List(_)))
    }

    /// How many slots the interpreter's list has for a list whose items are not in the arena's
    /// storage: as many as its items, except that a constant has the room it was built with.
    pub(crate) fn unstored_list_capacity(&self, handle: i64, len: usize) -> usize {
        match self.constant_origin(handle) {
            Some(Value::List(items)) => items.capacity(),
            Some(Value::Float64List(items)) => items.capacity(),
            _ => len,
        }
    }

    pub(crate) fn handle_list(&self, handle: i64) -> Option<&NativeHandleList> {
        let address = usize::try_from(handle).ok()?;
        self.handle_lists
            .find_address(address)
            .or_else(|| self.constants.as_ref()?.handle_list(address))
    }

    pub(crate) fn native_record(&self, handle: i64) -> Option<(&NativeRecord, usize)> {
        let Some(index) = self.native_record_indices.get(&handle).copied() else {
            let address = usize::try_from(handle).ok()?;
            let Some(block) = self
                .record_block_of(handle)
                .and_then(|index| self.record_blocks.get(index))
            else {
                return self.constants.as_ref()?.native_record(address);
            };
            let offset = address - block.start();
            return Some((
                block.descriptors.get(offset / size_of::<NativeRecord>())?,
                block.record_index,
            ));
        };
        Some((
            self.native_records.get(index)?.as_ref(),
            *self.native_record_types.get(index)?,
        ))
    }

    pub(crate) fn float_list(&self, handle: i64) -> Option<&NativeFloatList> {
        let address = usize::try_from(handle).ok()?;
        self.float_lists
            .find_address(address)
            .or_else(|| self.constants.as_ref()?.float_list(address))
    }

    pub(crate) fn int_list(&self, handle: i64) -> Option<&NativeIntList> {
        let address = usize::try_from(handle).ok()?;
        self.int_lists
            .find_address(address)
            .or_else(|| self.constants.as_ref()?.int_list(address))
            .or_else(|| self.inline_int_list(address))
    }

    /// A small Int list `list_set` copied into one of the arena's chunks of descriptors
    /// (`allocate_inline_int`).
    fn inline_int_list(&self, address: usize) -> Option<&NativeIntList> {
        let size = size_of::<NativeIntList>();
        self.inline_int_lists.iter().find_map(|chunk| {
            let start = chunk.as_ptr() as usize;
            let offset = address.checked_sub(start)?;
            (offset % size == 0)
                .then(|| chunk.get(offset / size))
                .flatten()
        })
    }

    /// Whether the small list at `address` (see `inline_int_list`) was made after `mark`.
    /// `None` when there is none there.
    pub(crate) fn small_int_list_since(&self, address: usize, mark: &ArenaMark) -> Option<bool> {
        let size = size_of::<NativeIntList>();
        self.inline_int_lists
            .iter()
            .enumerate()
            .find_map(|(at, chunk)| {
                let offset = address.checked_sub(chunk.as_ptr() as usize)?;
                let index = offset / size;
                (offset % size == 0 && index < chunk.len()).then_some(
                    at >= mark.inline_int_chunks
                        || (at + 1 == mark.inline_int_chunks && index >= mark.inline_int_last),
                )
            })
    }

    pub(crate) fn store_native_record_value(
        &mut self,
        record_index: usize,
        name: String,
        fields: Shared<Vec<Value>>,
    ) -> Option<i64> {
        let artifact = self.runtime_context.as_ref()?.artifact.clone();
        let records = &artifact.records;
        let definition = records.get(record_index)?;
        let words = native_record_words(definition, records)?;
        if definition.name != name || fields.len() != definition.fields.len() {
            return None;
        }

        let mut encoded_fields = Vec::new();
        encoded_fields.try_reserve_exact(words).ok()?;
        for (value, field) in fields.iter().zip(&definition.fields) {
            if let Some(nested) = native_inline_record(&field.ty, records) {
                encode_inline_native_record(value, nested, records, &mut encoded_fields)?;
                continue;
            }
            let encoded = match (value, &field.ty) {
                (Value::Int(value), Type::Int) => value.to_i64()?,
                (Value::Float64(value), Type::Float64) => value.get().to_bits() as i64,
                (Value::Bool(value), Type::Bool) => i64::from(*value),
                (Value::Float64List(items), Type::List(item)) if **item == Type::Float64 => {
                    self.float_storage.try_reserve(1).ok()?;
                    self.float_lists.try_reserve(1).ok()?;
                    let storage_id = self.float_storage.len();
                    self.float_storage.push(items.as_ref().clone());
                    let storage = self.float_storage.last_mut()?;
                    let descriptor = Box::new(NativeFloatList {
                        data: storage.as_mut_ptr().cast::<u64>(),
                        len: storage.len(),
                        storage_id,
                        owned: false,
                        copy_on_write: false,
                        inline_storage: false,
                        row: ROW_FREE,
                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                    });
                    let address = (&*descriptor as *const NativeFloatList) as usize;
                    self.float_lists.push(descriptor);
                    i64::try_from(address).ok()?
                }
                (Value::List(items), Type::List(item)) if **item == Type::Float64 => {
                    let values: Vec<Float64> = items
                        .iter()
                        .map(|value| match value {
                            Value::Float64(value) => Some(*value),
                            _ => None,
                        })
                        .collect::<Option<_>>()?;
                    if values.len() > self.max_collection_items {
                        return None;
                    }
                    self.float_storage.try_reserve(1).ok()?;
                    self.float_lists.try_reserve(1).ok()?;
                    let storage_id = self.float_storage.len();
                    self.float_storage.push(values);
                    let storage = self.float_storage.last_mut()?;
                    let descriptor = Box::new(NativeFloatList {
                        data: storage.as_mut_ptr().cast::<u64>(),
                        len: storage.len(),
                        storage_id,
                        owned: false,
                        copy_on_write: false,
                        inline_storage: false,
                        row: ROW_FREE,
                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                    });
                    let address = (&*descriptor as *const NativeFloatList) as usize;
                    self.float_lists.push(descriptor);
                    i64::try_from(address).ok()?
                }
                (Value::List(items), Type::List(item))
                    if matches!(**item, Type::Int | Type::Bool) =>
                {
                    let values: Vec<i64> = items
                        .iter()
                        .map(|value| match (value, &**item) {
                            (Value::Int(value), Type::Int) => value.to_i64(),
                            (Value::Bool(value), Type::Bool) => Some(i64::from(*value)),
                            _ => None,
                        })
                        .collect::<Option<_>>()?;
                    if values.len() > self.max_collection_items {
                        return None;
                    }
                    self.int_storage.try_reserve(1).ok()?;
                    self.int_lists.try_reserve(1).ok()?;
                    let storage_id = self.int_storage.len();
                    self.int_storage.push(values);
                    let storage = self.int_storage.last_mut()?;
                    let descriptor = Box::new(NativeIntList {
                        data: storage.as_mut_ptr(),
                        len: storage.len(),
                        storage_id,
                        owned: false,
                        copy_on_write: false,
                        inline_storage: false,
                        row: ROW_FREE,
                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                    });
                    let address = (&*descriptor as *const NativeIntList) as usize;
                    self.int_lists.push(descriptor);
                    i64::try_from(address).ok()?
                }
                _ => return None,
            };
            encoded_fields.push(encoded);
        }

        self.register_native_record(record_index, encoded_fields)
    }

    /// The arena's own copy of the record of scalars a descriptor points at, as a handle. A
    /// descriptor that already is one of this arena's records of that type is its own handle.
    /// The words are copied now: the descriptor may point into memory that is reused. Nothing is
    /// charged here; the record was charged when it was made.
    pub(crate) fn store_native_record_copy(
        &mut self,
        pointer: i64,
        record_index: usize,
    ) -> Option<i64> {
        if let Some((_, stored)) = self.native_record(pointer) {
            return (stored == record_index).then_some(pointer);
        }
        let address = usize::try_from(pointer)
            .ok()
            .filter(|address| *address != 0)?;
        let records = &self.runtime_context.as_ref()?.artifact.records;
        let definition = records.get(record_index)?;
        let words = native_record_words(definition, records)?;
        // SAFETY: the generated code passes a live descriptor of this record type, and the
        // helper runs before the frame that owns it returns.
        let descriptor = unsafe { (address as *const NativeRecord).as_ref()? };
        if descriptor.len != words || (words > 0 && descriptor.fields.is_null()) {
            return None;
        }
        let mut encoded_fields = Vec::new();
        encoded_fields.try_reserve_exact(words).ok()?;
        if words > 0 {
            encoded_fields
                .extend_from_slice(unsafe { std::slice::from_raw_parts(descriptor.fields, words) });
        }
        // A list a record holds is shared with whatever else holds it: the copy does not own
        // it, so nothing appends to it in place.
        let mut offset = 0_usize;
        let list_fields: Vec<Option<i64>> = {
            let mut found = Vec::new();
            for field in &definition.fields {
                match native_inline_record(&field.ty, records) {
                    Some(nested) => offset += native_record_words(nested, records)?,
                    None => {
                        if matches!(field.ty, Type::List(_)) {
                            found.push(encoded_fields.get(offset).copied());
                        }
                        offset += 1;
                    }
                }
            }
            found
        };
        for handle in list_fields.into_iter().flatten() {
            let address = usize::try_from(handle).ok();
            if let Some(list) = address.and_then(|address| self.int_lists.find_address_mut(address))
            {
                list.owned = false;
            } else if let Some(list) =
                address.and_then(|address| self.float_lists.find_address_mut(address))
            {
                list.owned = false;
            }
        }
        self.push_record_into_block(record_index, &encoded_fields)
    }

    /// Copies a record of scalars into the open block of records of its type (opening one when
    /// there is none or it is full) and returns its descriptor's address.
    /// Blocks start at 64 records and double up to 8,192, so a loop that pushes a million
    /// records registers about 130 blocks rather than a million records.
    fn push_record_into_block(&mut self, record_index: usize, words: &[i64]) -> Option<i64> {
        const FIRST_BLOCK_RECORDS: usize = 64;
        const LARGEST_BLOCK_RECORDS: usize = 8192;
        let last = self
            .open_record_blocks
            .iter()
            .find(|(record, _)| *record == record_index)
            .map(|(_, index)| *index);
        let open = last.filter(|index| {
            self.record_blocks.get(*index).is_some_and(|block| {
                block.record_index == record_index
                    && block.descriptors.len() < block.descriptors.capacity()
                    && block.fields.capacity() - block.fields.len() >= words.len()
                    && block
                        .descriptors
                        .first()
                        .is_none_or(|first| first.len == words.len())
            })
        });
        let index = match open {
            Some(index) => index,
            None => {
                let records = last
                    .and_then(|index| self.record_blocks.get(index))
                    .map_or(FIRST_BLOCK_RECORDS, |block| {
                        block.descriptors.capacity().saturating_mul(2)
                    })
                    .clamp(FIRST_BLOCK_RECORDS, LARGEST_BLOCK_RECORDS);
                let mut descriptors = Vec::new();
                descriptors.try_reserve_exact(records).ok()?;
                let mut fields = Vec::new();
                fields
                    .try_reserve_exact(records.checked_mul(words.len())?)
                    .ok()?;
                self.record_blocks.try_reserve(1).ok()?;
                let index = self.record_blocks.len();
                self.record_block_starts
                    .insert(descriptors.as_ptr() as usize, index);
                self.record_blocks.push(NativeRecordBlock {
                    descriptors,
                    fields,
                    record_index,
                });
                self.open_record_blocks
                    .retain(|(record, _)| *record != record_index);
                self.open_record_blocks.push((record_index, index));
                index
            }
        };
        let block = self.record_blocks.get_mut(index)?;
        let offset = block.fields.len();
        // Within the capacity checked above: neither vector moves.
        block.fields.extend_from_slice(words);
        // SAFETY: `offset + words.len()` words are initialized in `fields`.
        let fields = unsafe { block.fields.as_ptr().add(offset) };
        block.descriptors.push(NativeRecord {
            fields,
            len: words.len(),
        });
        let address = block.descriptors.last()? as *const NativeRecord as usize;
        self.record_block_records = self.record_block_records.saturating_add(1);
        i64::try_from(address).ok()
    }

    /// The block a record handle points into, if it names one of a block's descriptors.
    fn record_block_of(&self, handle: i64) -> Option<usize> {
        if self.record_blocks.is_empty() {
            return None;
        }
        let address = usize::try_from(handle).ok()?;
        let (start, index) = self.record_block_starts.range(..=address).next_back()?;
        let offset = address - start;
        let block = self.record_blocks.get(*index)?;
        (offset.is_multiple_of(size_of::<NativeRecord>())
            && offset / size_of::<NativeRecord>() < block.len())
        .then_some(*index)
    }

    /// A copy of the records of scalars `pointers` name, in order, as one block not yet in the
    /// arena (see `register_record_block`). `None` when one is not such a record.
    fn copy_record_block(&self, pointers: &[i64]) -> Option<NativeRecordBlock> {
        let (first, record_index) = match pointers.first() {
            Some(first) => self.native_record(*first)?,
            None => {
                return Some(NativeRecordBlock {
                    descriptors: Vec::new(),
                    fields: Vec::new(),
                    record_index: 0,
                })
            }
        };
        let words = first.len;
        let mut fields: Vec<i64> = Vec::new();
        fields
            .try_reserve_exact(pointers.len().checked_mul(words)?)
            .ok()?;
        for pointer in pointers {
            let address = usize::try_from(*pointer)
                .ok()
                .filter(|address| *address != 0)?;
            // SAFETY: a list of records of scalars holds pointers to live descriptors of one
            // record type, each over `words` words.
            let descriptor = unsafe { &*(address as *const NativeRecord) };
            if descriptor.len != words || (words > 0 && descriptor.fields.is_null()) {
                return None;
            }
            if words > 0 {
                fields.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(descriptor.fields, words)
                });
            }
        }
        NativeRecordBlock::from_fields(fields, pointers.len(), words, record_index)
    }

    /// Puts a block from `copy_record_block` in the arena and returns its records' pointers, in
    /// order. One entry in the block index stands for all of them.
    fn register_record_block(&mut self, block: NativeRecordBlock) -> Option<Vec<i64>> {
        let start = block.start();
        let stride = size_of::<NativeRecord>();
        // Exactly as many slots as records: the list made of them grows (and is charged) when the
        // interpreter's would.
        let mut made = Vec::new();
        made.try_reserve_exact(block.len()).ok()?;
        for index in 0..block.len() {
            made.push(i64::try_from(start + index * stride).ok()?);
        }
        if block.len() == 0 {
            return Some(made);
        }
        self.record_blocks.try_reserve(1).ok()?;
        self.record_block_records = self.record_block_records.saturating_add(block.len());
        self.record_block_starts
            .insert(start, self.record_blocks.len());
        self.record_blocks.push(block);
        Some(made)
    }

    fn register_native_record(
        &mut self,
        record_index: usize,
        encoded_fields: Vec<i64>,
    ) -> Option<i64> {
        self.native_records.try_reserve(1).ok()?;
        self.native_record_types.try_reserve(1).ok()?;
        self.native_record_fields.try_reserve(1).ok()?;
        self.native_record_indices.try_reserve(1).ok()?;
        let fields = encoded_fields.into_boxed_slice();
        let field_count = fields.len();
        // Move the boxed slice into its owner first and take the field pointer from there:
        // a pointer taken before the move would be invalidated when the Box is retagged.
        self.native_record_fields.push(fields);
        let fields_ptr = self.native_record_fields.last()?.as_ptr();
        let descriptor = Box::new(NativeRecord {
            fields: fields_ptr,
            len: field_count,
        });
        let index = self.native_records.len();
        self.native_records.push(descriptor);
        let address = (&**self.native_records.last()? as *const NativeRecord) as usize;
        let handle = i64::try_from(address).ok()?;
        self.native_record_types.push(record_index);
        self.native_record_indices.insert(handle, index);
        Some(handle)
    }

    pub(crate) fn materialize_native_record(&self, handle: i64) -> Option<Value> {
        let (descriptor, record_index) = self.native_record(handle)?;
        self.materialize_native_record_descriptor(descriptor, record_index)
    }

    pub(crate) fn materialize_native_record_pointer(
        &self,
        pointer: i64,
        record_index: usize,
    ) -> Option<Value> {
        if let Some((descriptor, stored_record_index)) = self.native_record(pointer) {
            if stored_record_index != record_index {
                return None;
            }
            return self.materialize_native_record_descriptor(descriptor, record_index);
        }
        let address = usize::try_from(pointer).ok()?;
        if address == 0 {
            return None;
        }
        // Native-layout record pointers tagged by the compiler are either arena
        // descriptors above or stack descriptors emitted by MakeRecord. The
        // generated MapSet callback is synchronous, so the latter remains live
        // for this decode.
        let descriptor = unsafe { (address as *const NativeRecord).as_ref()? };
        self.materialize_native_record_descriptor(descriptor, record_index)
    }

    pub(crate) fn materialize_native_record_descriptor(
        &self,
        descriptor: &NativeRecord,
        record_index: usize,
    ) -> Option<Value> {
        let definition = self
            .runtime_context
            .as_ref()?
            .artifact
            .records
            .get(record_index)?;
        let records = &self.runtime_context.as_ref()?.artifact.records;
        if native_record_words(definition, records) != Some(descriptor.len)
            || (descriptor.len > 0 && descriptor.fields.is_null())
        {
            return None;
        }
        let encoded_fields = if descriptor.len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(descriptor.fields, descriptor.len) }
        };
        let mut fields = Vec::new();
        fields.try_reserve_exact(definition.fields.len()).ok()?;
        let mut offset = 0_usize;
        for field in &definition.fields {
            if let Some(nested) = native_inline_record(&field.ty, records) {
                let words = native_record_words(nested, records)?;
                fields.push(decode_inline_native_record(
                    encoded_fields.get(offset..offset.checked_add(words)?)?,
                    nested,
                    records,
                )?);
                offset += words;
                continue;
            }
            let encoded = encoded_fields.get(offset)?;
            offset += 1;
            let value = match &field.ty {
                Type::Int => Value::Int(BigInt::from_i64(*encoded)),
                Type::Float64 => Value::Float64(Float64::new(f64::from_bits(*encoded as u64))?),
                Type::Bool => Value::Bool(*encoded != 0),
                Type::List(_) if self.constant_origin(*encoded).is_some() => {
                    self.constant_origin(*encoded)?.clone()
                }
                Type::List(item) if **item == Type::Float64 => {
                    let list = if let Some(list) = self.float_list(*encoded) {
                        list
                    } else {
                        let address = usize::try_from(*encoded).ok()?;
                        if address == 0 {
                            return None;
                        }
                        unsafe { (address as *const NativeFloatList).as_ref()? }
                    };
                    if list.len > self.max_collection_items || (list.len > 0 && list.data.is_null())
                    {
                        return None;
                    }
                    let values = if list.len == 0 {
                        Vec::new()
                    } else {
                        unsafe { std::slice::from_raw_parts(list.data, list.len) }
                            .iter()
                            .map(|bits| Float64::new(f64::from_bits(*bits)).map(Value::Float64))
                            .collect::<Option<Vec<_>>>()?
                    };
                    Value::from_list_items(values)
                }
                Type::List(item) if **item == Type::Int || **item == Type::Bool => {
                    let list = if let Some(list) = self.int_list(*encoded) {
                        list
                    } else {
                        let address = usize::try_from(*encoded).ok()?;
                        if address == 0 {
                            return None;
                        }
                        unsafe { (address as *const NativeIntList).as_ref()? }
                    };
                    if list.len > self.max_collection_items || (list.len > 0 && list.data.is_null())
                    {
                        return None;
                    }
                    let values = if list.len == 0 {
                        Vec::new()
                    } else {
                        unsafe { std::slice::from_raw_parts(list.data, list.len) }
                            .iter()
                            .map(|value| {
                                if **item == Type::Int {
                                    Some(Value::Int(BigInt::from_i64(*value)))
                                } else {
                                    Some(Value::Bool(*value != 0))
                                }
                            })
                            .collect::<Option<Vec<_>>>()?
                    };
                    Value::from_list_items(values)
                }
                _ => return None,
            };
            fields.push(value);
        }
        Some(Value::Record(definition.name.clone(), Shared::new(fields)))
    }

    pub(crate) fn tagged_value(&self, handle: i64) -> Option<&NativeTaggedValue> {
        let address = usize::try_from(handle.checked_neg()?).ok()?;
        let base = self.inline_tagged_base;
        (0..self.inline_tagged_value_len)
            .map(|index| base.wrapping_add(index))
            .find(|slot| *slot as usize == address)
            // The slot lies in the live heap block owned by `inline_tagged_base`.
            .map(|slot| unsafe { &*slot })
            .or_else(|| {
                let (start, chunk_index) =
                    self.tagged_chunk_starts.range(..=address).next_back()?;
                let offset = address - start;
                if offset % size_of::<NativeTaggedValue>() != 0 {
                    return None;
                }
                self.tagged_values
                    .get(*chunk_index)?
                    .get(offset / size_of::<NativeTaggedValue>())
            })
            .or_else(|| self.constants.as_ref()?.tagged_value(address))
    }

    pub(crate) fn tagged_clone_charge_bytes(&mut self, handle: i64) -> Option<usize> {
        let address = usize::try_from(handle.checked_neg()?).ok()?;
        let descriptor = address as *mut NativeTaggedValue;
        // Negative handles are issued only for descriptors owned by this arena.
        // Inline slots and overflow chunks stay at fixed addresses for its lifetime.
        let descriptor_value = unsafe { descriptor.read() };
        if descriptor_value.clone_charge_bytes != 0 {
            return usize::try_from(descriptor_value.clone_charge_bytes).ok();
        }
        if descriptor_value.kind == NATIVE_TAGGED_OPTION_NONE {
            return Some(0);
        }
        let payload_bytes =
            self.clone_charge_of(descriptor_value.payload, descriptor_value.payload_tag)?;
        let bytes = size_of::<Value>().saturating_add(payload_bytes);
        let charge = u64::try_from(bytes).unwrap_or(u64::MAX);
        // The generated code has no Rust reference to this descriptor while the
        // callback runs; update only its cached quota field.
        unsafe { std::ptr::addr_of_mut!((*descriptor).clone_charge_bytes).write(charge) };
        Some(bytes)
    }

    /// What the interpreter charges to clone the value `value` with the tag `tag` stands for,
    /// read where it lies: building the value to measure it would cost more than the loop
    /// turn that asks.
    fn clone_charge_of(&mut self, value: i64, tag: i64) -> Option<usize> {
        if matches!(tag, 1..=3) {
            return Some(0);
        }
        if tag == 4 {
            if let Some(constant) = self
                .constant_value(value)
                .or_else(|| self.constant_origin(value))
            {
                return Some(cloned_value_allocation(constant));
            }
            if let Some((_, record)) = self.native_record(value) {
                return self.record_clone_charge(record);
            }
            // A list machine code made is shared by a clone, as the interpreter's is: it
            // allocates nothing.
            if self.int_list(value).is_some()
                || self.float_list(value).is_some()
                || self.handle_list(value).is_some()
            {
                return Some(0);
            }
            if self.tagged_value(value).is_some() {
                return self.tagged_clone_charge_bytes(value);
            }
            return self.value(value).map(cloned_value_allocation);
        }
        if let Some(record) = native_backend::native_record_bridge_index(tag) {
            return self.record_clone_charge(record);
        }
        self.decode_bridge_value(value, tag)
            .map(|value| cloned_value_allocation(&value))
    }

    /// A record clone allocates its name, as `cloned_value_allocation` counts it.
    fn record_clone_charge(&self, record: usize) -> Option<usize> {
        let definition = self
            .runtime_context
            .as_ref()?
            .artifact
            .records
            .get(record)?;
        Some(size_of::<String>().saturating_add(definition.name.len()))
    }

    pub(crate) fn native_value_handle_exists(&self, handle: i64) -> bool {
        self.constant_value(handle).is_some()
            || self.value(handle).is_some()
            || self.handle_list(handle).is_some()
            || self.int_list(handle).is_some()
            || self.float_list(handle).is_some()
            || self.native_record(handle).is_some()
            || self.tagged_value(handle).is_some()
    }

    /// The list an `Option` or `Result` holds, as a list machine code can read: the handle itself
    /// when machine code made the list, otherwise a native copy of the interpreter's list (not
    /// owned, so nothing appends to it in place). `ty` names the list's type (`intern_type`).
    /// Nothing is charged: the list exists already.
    pub(crate) fn adopt_list_payload(&mut self, handle: i64, ty: i64) -> Option<i64> {
        let guion_model::Type::List(item) = interned_type(ty)? else {
            return None;
        };
        let native = match &*item {
            Type::Int | Type::Bool => self.int_list(handle).is_some(),
            Type::Float64 => self.float_list(handle).is_some(),
            Type::Text | Type::List(_) | Type::Record(_) => {
                self.handle_list(handle).is_some() && self.value(handle).is_none()
            }
            _ => return None,
        };
        if native {
            return Some(handle);
        }
        if let Some(adopted) = self.adopted_lists.get(&(handle, ty)) {
            return Some(*adopted);
        }
        let value = self.value(handle)?.clone();
        if let Some(constant) = self.constant_list_handle(&value, &item) {
            return Some(constant);
        }
        if let (Type::Record(_), Value::List(items)) = (&*item, &value) {
            return self.shared_field_list(items, &item);
        }
        let storage = match &value {
            Value::List(items) => Shared::as_ptr(items) as usize,
            Value::Float64List(items) => Shared::as_ptr(items) as usize,
            _ => return None,
        };
        if let Some(adopted) = self.adopted_storage.get(&(storage, ty)) {
            return Some(adopted.list);
        }
        let adopted = match &*item {
            // What the list was read out of holds it too, as it does a plain list.
            Type::List(row) => self.store_native_rows(&value, row).inspect(|list| {
                if self.handle_list(*list).is_some() {
                    // SAFETY: the list was just stored, and is one of handles.
                    unsafe {
                        (*(*list as usize as *mut NativeHandleList)).owned = false;
                    }
                }
            }),
            Type::Int | Type::Bool | Type::Float64 => self.store_native_list(&value, &item, false),
            // A list of texts is stored as one the arena made: this one is held by what it
            // was read out of.
            Type::Text => self
                .store_native_list(&value, &item, false)
                .inspect(|list| {
                    if self.handle_list(*list).is_some() {
                        // SAFETY: the list was just stored, and is one of handles.
                        unsafe {
                            (*(*list as usize as *mut NativeHandleList)).owned = false;
                        }
                    }
                }),
            _ => None,
        }?;
        self.adopted_lists.try_reserve(1).ok()?;
        self.adopted_storage.try_reserve(1).ok()?;
        self.adopted_lists.insert((handle, ty), adopted);
        self.adopted_storage.insert(
            (storage, ty),
            AdoptedList {
                list: adopted,
                holder: handle,
            },
        );
        Some(adopted)
    }

    pub(crate) fn ensure_tagged_capacity(&mut self) -> Option<()> {
        self.ensure_tagged_capacity_for(1)
    }

    pub(crate) fn ensure_tagged_capacity_for(&mut self, additional: usize) -> Option<()> {
        const TAGGED_VALUE_CHUNK_ITEMS: usize = 256;
        let inline_remaining =
            NATIVE_INLINE_TAGGED_VALUES.saturating_sub(self.inline_tagged_value_len);
        let overflow_needed = additional.saturating_sub(inline_remaining);
        let existing_overflow_capacity = self
            .tagged_values
            .last()
            .map_or(0, |chunk| chunk.capacity().saturating_sub(chunk.len()));
        let missing = overflow_needed.saturating_sub(existing_overflow_capacity);
        let chunks_needed = missing.div_ceil(TAGGED_VALUE_CHUNK_ITEMS);
        if chunks_needed == 0 {
            return Some(());
        }
        self.tagged_values.try_reserve(chunks_needed).ok()?;
        for _ in 0..chunks_needed {
            let mut chunk = Vec::new();
            chunk.try_reserve_exact(TAGGED_VALUE_CHUNK_ITEMS).ok()?;
            self.tagged_chunk_starts
                .insert(chunk.as_ptr() as usize, self.tagged_values.len());
            self.tagged_values.push(chunk);
        }
        Some(())
    }

    pub(crate) fn store_tagged_descriptor(&mut self, value: NativeTaggedValue) -> Option<i64> {
        if self.inline_tagged_value_len < NATIVE_INLINE_TAGGED_VALUES {
            let index = self.inline_tagged_value_len;
            // The pointer comes from the heap block's raw base, never from a reference.
            let slot = self.inline_tagged_base.wrapping_add(index);
            unsafe { slot.write(value) };
            self.inline_tagged_value_len += 1;
            return i64::try_from(slot as usize).ok()?.checked_neg();
        }
        self.ensure_tagged_capacity()?;
        let chunk = self.tagged_values.last_mut()?;
        if chunk.len() == chunk.capacity() {
            return None;
        }
        // Write through the buffer's raw pointer so the handed-out address keeps its
        // provenance when the next entry is added; the capacity is fixed, so it never moves.
        let len = chunk.len();
        let slot = unsafe { chunk.as_mut_ptr().add(len) };
        unsafe {
            slot.write(value);
            chunk.set_len(len + 1);
        }
        i64::try_from(slot as usize).ok()?.checked_neg()
    }

    pub(crate) fn encode_native_value(&mut self, value: Value) -> Option<i64> {
        match value {
            Value::ResultOk(value) => {
                self.store_tagged_value(NATIVE_TAGGED_RESULT_OK, Some(*value))
            }
            Value::ResultErr(value) => {
                self.store_tagged_value(NATIVE_TAGGED_RESULT_ERR, Some(*value))
            }
            Value::OptionSome(value) => {
                self.store_tagged_value(NATIVE_TAGGED_OPTION_SOME, Some(*value))
            }
            Value::OptionNone => self.store_tagged_value(NATIVE_TAGGED_OPTION_NONE, None),
            Value::Record(name, fields) => {
                let (record_index, native_layout) =
                    self.record_lookup.as_ref()?.get(name.as_str())?;
                if native_layout {
                    self.store_native_record_value(record_index, name.into(), fields)
                } else {
                    self.store_value(Value::Record(name, fields))
                }
            }
            value => self.store_value(value),
        }
    }

    pub(crate) fn store_tagged_value(&mut self, kind: i64, payload: Option<Value>) -> Option<i64> {
        let (payload_tag, payload) = match payload {
            None => (0, 0),
            Some(Value::Int(value)) => match value.to_i64() {
                Some(value) => (1, value),
                None => (4, self.store_value(Value::Int(value))?),
            },
            Some(Value::Float64(value)) => (2, value.get().to_bits() as i64),
            Some(Value::Bool(value)) => (3, i64::from(value)),
            Some(value) => (4, self.encode_native_value(value)?),
        };
        self.store_tagged_descriptor(NativeTaggedValue {
            kind,
            payload_tag,
            payload,
            // The exact logical clone charge is needed only if guest code clones it.
            clone_charge_bytes: 0,
        })
    }

    pub(crate) fn store_native_tagged_value(
        &mut self,
        kind: i64,
        payload_tag: i64,
        payload: i64,
    ) -> Option<i64> {
        let has_payload = match kind {
            NATIVE_TAGGED_RESULT_OK | NATIVE_TAGGED_RESULT_ERR | NATIVE_TAGGED_OPTION_SOME => true,
            NATIVE_TAGGED_OPTION_NONE if payload_tag == 0 && payload == 0 => false,
            _ => return None,
        };
        // A record of scalars arrives as a descriptor over words that live in generated code's
        // frame; the tagged value keeps a copy the arena owns, as a handle.
        let record_payload = native_backend::native_record_bridge_index(payload_tag)
            .filter(|_| has_payload)
            .and_then(|record_index| self.store_native_record_copy(payload, record_index));
        let (payload_tag, payload) = match (
            native_backend::native_record_bridge_index(payload_tag),
            record_payload,
        ) {
            (Some(_), Some(handle)) if has_payload => (4, handle),
            (Some(_), _) => return None,
            (None, _) => (payload_tag, payload),
        };
        if has_payload {
            let valid_payload = match payload_tag {
                1 => true,
                2 => Float64::new(f64::from_bits(payload as u64)).is_some(),
                3 => true,
                4 => self.native_value_handle_exists(payload),
                _ => false,
            };
            if !valid_payload {
                return None;
            }
        }
        if self.inline_tagged_value_len == NATIVE_INLINE_TAGGED_VALUES {
            self.ensure_tagged_capacity()?;
        }
        if has_payload && !self.charge(size_of::<Value>()) {
            return None;
        }
        let clone_charge_bytes = match (has_payload, payload_tag) {
            // Primitive payload clones have no guest allocation of their own;
            // the wrapper's allocation charge is fully known at construction.
            (true, 1..=3) => u64::try_from(size_of::<Value>()).ok()?,
            _ => 0,
        };
        self.store_tagged_descriptor(NativeTaggedValue {
            kind,
            payload_tag,
            payload,
            clone_charge_bytes,
        })
    }

    pub(crate) fn store_native_arguments(
        &mut self,
        arguments: &[String],
        max_text_bytes: usize,
    ) -> Option<i64> {
        if arguments.len() > self.max_collection_items
            || arguments
                .iter()
                .any(|argument| argument.len() > max_text_bytes)
        {
            return None;
        }

        let mut values = Vec::new();
        values.try_reserve_exact(arguments.len()).ok()?;
        for argument in arguments {
            values.push(Value::Text(argument.clone().into()));
        }

        let mut encoded = Vec::new();
        encoded.try_reserve_exact(arguments.len()).ok()?;
        let first_handle = self.values.len().checked_add(1)?;
        for index in 0..arguments.len() {
            encoded.push(i64::try_from(first_handle.checked_add(index)?).ok()?);
        }
        self.values.try_reserve(arguments.len()).ok()?;
        self.handle_lists.try_reserve(1).ok()?;
        let inline_storage = arguments.len() <= NATIVE_INLINE_LIST_ITEMS;
        if !inline_storage {
            self.handle_storage.try_reserve(1).ok()?;
        }

        let allocation = size_of::<Vec<Value>>()
            .saturating_add(arguments.len().saturating_mul(size_of::<Value>()))
            .saturating_add(arguments.iter().fold(0_usize, |total, argument| {
                total.saturating_add(size_of::<String>().saturating_add(argument.len()))
            }));
        let mut descriptor = Box::new(NativeHandleList {
            data: std::ptr::null_mut(),
            len: arguments.len(),
            storage_id: if inline_storage {
                usize::MAX
            } else {
                self.handle_storage.len()
            },
            owned: true,
            copy_on_write: false,
            inline_storage,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        });
        if inline_storage {
            descriptor.inline[..arguments.len()].copy_from_slice(&encoded);
            descriptor.data = descriptor.inline.as_mut_ptr();
        } else {
            descriptor.data = encoded.as_mut_ptr();
        }

        // If any check or quota charge fails, the caller side-exits before Args.
        // The VM then produces the canonical error and charges the allocation once.
        if !self.charge(allocation) {
            return None;
        }
        self.values.extend(values);
        if !inline_storage {
            self.handle_storage.push(encoded);
        }
        self.handle_lists.push(descriptor);
        let descriptor = self.handle_lists.last_mut()?;
        i64::try_from((&mut **descriptor as *mut NativeHandleList) as usize).ok()
    }

    /// Stores a list read from a record field as the list descriptor native code expects.
    /// Item types without a descriptor encoding return `None`, and the VM replays the read.
    /// The caller has already charged for the list.
    pub(crate) fn store_native_list_field(&mut self, list: &Value, item: &Type) -> Option<i64> {
        self.store_native_list(list, item, false)
    }

    /// `store_native_list_field` for a list a record goes on holding. A list of words is made once
    /// for as long as the arena keeps it, as `shared_field_list` makes the others: a loop that
    /// reads one item of `record.items` each time round would otherwise copy the whole list each
    /// time.
    fn shared_word_list(&mut self, list: &Value, item: &Type) -> Option<i64> {
        let len = match list {
            Value::List(items) => items.len(),
            Value::Float64List(items) => items.len(),
            _ => 0,
        };
        if len < MIN_SHARED_FIELD_WORDS || !matches!(item, Type::Int | Type::Bool | Type::Float64) {
            return self.store_native_list(list, item, false);
        }
        let flags = *item == Type::Bool;
        // Newest last, as in `field_lists`.
        if let Some(at) = self
            .scalar_field_lists
            .iter()
            .rposition(|shared| shared.flags == flags && same_list(&shared.held, list))
        {
            let handle = self.scalar_field_lists[at].list;
            if at < self.scalar_field_lists.len() / 2 {
                self.scalar_field_lists[at..].rotate_left(1);
            }
            return Some(handle);
        }
        let handle = self.store_native_list(list, item, false)?;
        self.field_items_made = self.field_items_made.saturating_add(len);
        // Forgetting a list only means making it again: the arena keeps the one made here.
        if self.scalar_field_lists.len() >= MAX_FIELD_LISTS {
            self.scalar_field_lists.remove(0);
        }
        if self.scalar_field_lists.try_reserve(1).is_ok() {
            self.scalar_field_lists.push(ScalarFieldList {
                held: list.clone(),
                list: handle,
                flags,
                int_lists: self.int_lists.len(),
                float_lists: self.float_lists.len(),
            });
        }
        Some(handle)
    }

    /// Stores a list of words as an Int list the arena owns. The caller has charged for it.
    pub(crate) fn store_owned_int_words(&mut self, words: Vec<i64>) -> Option<i64> {
        self.int_lists.try_reserve(1).ok()?;
        // A list with room to spare keeps its buffer, so the next push is charged as it is for
        // the interpreter's list of that capacity; inline storage holds exactly its items.
        if words.len() <= NATIVE_INLINE_LIST_ITEMS && words.capacity() == words.len() {
            let mut descriptor = Box::new(NativeIntList {
                data: std::ptr::null_mut(),
                len: words.len(),
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            descriptor.inline[..words.len()].copy_from_slice(&words);
            descriptor.data = descriptor.inline.as_mut_ptr();
            self.int_lists.push(descriptor);
        } else {
            self.int_storage.try_reserve(1).ok()?;
            let storage_id = self.int_storage.len();
            self.int_storage.push(words);
            let storage = self.int_storage.last_mut()?;
            self.int_lists.push(Box::new(NativeIntList {
                data: storage.as_mut_ptr(),
                len: storage.len(),
                storage_id,
                owned: true,
                copy_on_write: false,
                inline_storage: false,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            }));
        }
        let descriptor = self.int_lists.last_mut()?;
        i64::try_from((&mut **descriptor as *mut NativeIntList) as usize).ok()
    }

    /// Stores a list of `element` words (Int, Bool or the bits of Float64) as a list the arena
    /// owns; the words come back when it cannot be stored. The caller has charged for it.
    pub(crate) fn store_owned_list_words(
        &mut self,
        words: Vec<i64>,
        element: &Type,
    ) -> Result<i64, Vec<i64>> {
        if *element == Type::Float64 {
            // The interpreter packs the list's boxed items into floats in the buffer they were in,
            // so the packed list has as many slots as that buffer had bytes for; an empty one
            // stays a `List`.
            let capacity = if words.is_empty() {
                0
            } else {
                words
                    .capacity()
                    .saturating_mul(size_of::<Value>() / size_of::<Float64>())
            };
            let mut floats = Vec::new();
            if floats.try_reserve_exact(capacity).is_err()
                || self.float_storage.try_reserve(1).is_err()
                || self.float_lists.try_reserve(1).is_err()
                || (words.is_empty() && self.boxed_float_lists.try_reserve(1).is_err())
            {
                return Err(words);
            }
            for word in &words {
                match Float64::new(f64::from_bits(*word as u64)) {
                    Some(float) => floats.push(float),
                    None => return Err(words),
                }
            }
            let storage_id = self.float_storage.len();
            self.float_storage.push(floats);
            let Some(storage) = self.float_storage.last_mut() else {
                return Err(words);
            };
            let descriptor = Box::new(NativeFloatList {
                data: storage.as_mut_ptr().cast::<u64>(),
                len: storage.len(),
                storage_id,
                owned: true,
                copy_on_write: false,
                inline_storage: false,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            let address = (&*descriptor as *const NativeFloatList) as usize;
            self.float_lists.push(descriptor);
            if words.is_empty() {
                self.boxed_float_lists.insert(address);
            }
            return Ok(address as i64);
        }
        if self.int_lists.try_reserve(1).is_err()
            || (words.len() > NATIVE_INLINE_LIST_ITEMS && self.int_storage.try_reserve(1).is_err())
        {
            return Err(words);
        }
        // Everything that can fail has been reserved.
        Ok(self
            .store_owned_int_words(words)
            .expect("space for the list was reserved"))
    }

    /// Stores a list the operation that made it holds the only reference to, so an update of a
    /// local that holds it is made in place, as it is for a list the interpreter holds once.
    pub(crate) fn store_native_list_owned(&mut self, list: &Value, item: &Type) -> Option<i64> {
        self.store_native_list(list, item, true)
    }

    fn store_native_list(&mut self, list: &Value, item: &Type, owned: bool) -> Option<i64> {
        if !owned {
            if let Some(handle) = self.constant_list_handle(list, item) {
                return Some(handle);
            }
        }
        let items: std::borrow::Cow<'_, [Value]> = match list {
            Value::List(items) => std::borrow::Cow::Borrowed(items.as_slice()),
            Value::Float64List(items) => std::borrow::Cow::Owned(
                items
                    .iter()
                    .copied()
                    .map(Value::Float64)
                    .collect::<Vec<_>>(),
            ),
            _ => return None,
        };
        if items.len() > self.max_collection_items {
            return None;
        }
        // A list the memory limit has no room to hold a second time stays the interpreter's.
        if !self.second_form_fits(items.len().saturating_mul(size_of::<i64>())) {
            return None;
        }
        match item {
            Type::Float64 => {
                // The slots the interpreter's list has, and whether it holds boxed values: the
                // next push is charged by both.
                let (capacity, boxed) = match list {
                    Value::List(items) => (items.capacity(), true),
                    Value::Float64List(items) => (items.capacity(), false),
                    _ => (items.len(), false),
                };
                let mut values = Vec::new();
                values.try_reserve_exact(capacity.max(items.len())).ok()?;
                for value in items.iter() {
                    match value {
                        Value::Float64(value) => values.push(*value),
                        _ => return None,
                    }
                }
                self.float_storage.try_reserve(1).ok()?;
                self.float_lists.try_reserve(1).ok()?;
                if boxed {
                    self.boxed_float_lists.try_reserve(1).ok()?;
                }
                let storage_id = self.float_storage.len();
                self.float_storage.push(values);
                let storage = self.float_storage.last_mut()?;
                let descriptor = Box::new(NativeFloatList {
                    data: storage.as_mut_ptr().cast::<u64>(),
                    len: storage.len(),
                    storage_id,
                    owned,
                    copy_on_write: false,
                    inline_storage: false,
                    row: ROW_FREE,
                    inline: [0; NATIVE_INLINE_LIST_ITEMS],
                });
                let address = (&*descriptor as *const NativeFloatList) as usize;
                self.float_lists.push(descriptor);
                if boxed {
                    self.boxed_float_lists.insert(address);
                }
                i64::try_from(address).ok()
            }
            Type::Int | Type::Bool => {
                let capacity = match list {
                    Value::List(items) => items.capacity(),
                    _ => items.len(),
                };
                let mut values = Vec::new();
                values.try_reserve_exact(capacity.max(items.len())).ok()?;
                for value in items.iter() {
                    values.push(match (value, item) {
                        (Value::Int(value), Type::Int) => value.to_i64()?,
                        (Value::Bool(value), Type::Bool) => i64::from(*value),
                        _ => return None,
                    });
                }
                self.int_storage.try_reserve(1).ok()?;
                self.int_lists.try_reserve(1).ok()?;
                let storage_id = self.int_storage.len();
                self.int_storage.push(values);
                let storage = self.int_storage.last_mut()?;
                let descriptor = Box::new(NativeIntList {
                    data: storage.as_mut_ptr(),
                    len: storage.len(),
                    storage_id,
                    owned,
                    copy_on_write: false,
                    inline_storage: false,
                    row: ROW_FREE,
                    inline: [0; NATIVE_INLINE_LIST_ITEMS],
                });
                let address = (&*descriptor as *const NativeIntList) as usize;
                self.int_lists.push(descriptor);
                i64::try_from(address).ok()
            }
            Type::Text => {
                let texts = items
                    .iter()
                    .map(|value| match value {
                        Value::Text(text) => Some(SharedText::clone(text)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                // The list keeps the room the interpreter's has: a push to it, or to a copy
                // of it, is charged by that room.
                let capacity = match list {
                    Value::List(items) => items.capacity(),
                    _ => items.len(),
                };
                self.store_native_text_list_sized(texts, false, capacity)
            }
            Type::Record(_) | Type::Result(_, _) => {
                let mut encoded = Vec::new();
                encoded.try_reserve_exact(items.len()).ok()?;
                for value in items.into_owned() {
                    let fits = match item {
                        Type::Record(_) => matches!(value, Value::Record(_, _)),
                        _ => matches!(value, Value::ResultOk(_) | Value::ResultErr(_)),
                    };
                    if !fits {
                        return None;
                    }
                    encoded.push(self.encode_native_value(value)?);
                }
                self.handle_lists.try_reserve(1).ok()?;
                let inline_storage = encoded.len() <= NATIVE_INLINE_LIST_ITEMS;
                if !inline_storage {
                    self.handle_storage.try_reserve(1).ok()?;
                }
                let mut descriptor = Box::new(NativeHandleList {
                    data: std::ptr::null_mut(),
                    len: encoded.len(),
                    storage_id: if inline_storage {
                        usize::MAX
                    } else {
                        self.handle_storage.len()
                    },
                    owned: true,
                    copy_on_write: false,
                    inline_storage,
                    row: ROW_FREE,
                    inline: [0; NATIVE_INLINE_LIST_ITEMS],
                });
                if inline_storage {
                    descriptor.inline[..encoded.len()].copy_from_slice(&encoded);
                    descriptor.data = descriptor.inline.as_mut_ptr();
                } else {
                    descriptor.data = encoded.as_mut_ptr();
                    self.handle_storage.push(encoded);
                }
                self.handle_lists.push(descriptor);
                let descriptor = self.handle_lists.last_mut()?;
                i64::try_from((&mut **descriptor as *mut NativeHandleList) as usize).ok()
            }
            _ => None,
        }
    }

    /// Stores `list` (the interpreter's list of `item`) as a list argument for one call: the
    /// descriptor handle native code reads a list parameter through, and what to remove when the
    /// call is over. The descriptor is not owned, so the callee copies before it appends, and the
    /// copy is the callee's alone: it cannot change or keep the caller's list. `None` when the
    /// list has no native encoding (an item past 64 bits, a type with no descriptor, more items
    /// than a collection holds); nothing is left behind then.
    pub(crate) fn stage_list_argument(
        &mut self,
        list: &Value,
        item: &Type,
    ) -> Option<(i64, StagedList)> {
        let kind = match item {
            Type::Float64 => StagedKind::Floats,
            Type::Int | Type::Bool => StagedKind::Ints,
            Type::Text => StagedKind::Handles,
            _ => return None,
        };
        if let Some(staged) = self.stage_small_list(list, item, kind) {
            return Some(staged);
        }
        let before = StagedMarks::of(self);
        let handle = self.store_native_list(list, item, false)?;
        let staged = StagedList {
            kind,
            address: usize::try_from(handle).ok()?,
            before,
            after: StagedMarks::of(self),
        };
        Some((handle, staged))
    }

    /// `stage_list_argument` for a list that fits a descriptor's own storage and has exactly its
    /// items' room (as such a list made by machine code does): no buffer of its own, and the
    /// descriptor comes from the ones earlier calls gave back. `None` leaves the general path to it.
    fn stage_small_list(
        &mut self,
        list: &Value,
        item: &Type,
        kind: StagedKind,
    ) -> Option<(i64, StagedList)> {
        let address = match (item, list) {
            (Type::Float64, Value::Float64List(items))
                if items.len() <= NATIVE_INLINE_LIST_ITEMS
                    && items.capacity() == items.len()
                    && items.len() <= self.max_collection_items =>
            {
                self.float_lists.try_reserve(1).ok()?;
                let mut descriptor = self.spare_float_lists.pop().unwrap_or_else(|| {
                    Box::new(NativeFloatList {
                        data: std::ptr::null_mut(),
                        len: 0,
                        storage_id: usize::MAX,
                        owned: false,
                        copy_on_write: false,
                        inline_storage: true,
                        row: ROW_FREE,
                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                    })
                });
                descriptor.len = items.len();
                descriptor.storage_id = usize::MAX;
                descriptor.owned = false;
                descriptor.inline_storage = true;
                for (slot, value) in descriptor.inline.iter_mut().zip(items.iter()) {
                    *slot = value.get().to_bits();
                }
                descriptor.data = descriptor.inline.as_mut_ptr();
                self.float_lists.push(descriptor);
                let stored = self.float_lists.last_mut()?;
                (&mut **stored as *mut NativeFloatList) as usize
            }
            (Type::Int | Type::Bool, Value::List(items))
                if items.len() <= NATIVE_INLINE_LIST_ITEMS
                    && items.capacity() == items.len()
                    && items.len() <= self.max_collection_items =>
            {
                let mut words = [0_i64; NATIVE_INLINE_LIST_ITEMS];
                for (slot, value) in words.iter_mut().zip(items.iter()) {
                    *slot = match (value, item) {
                        (Value::Int(value), Type::Int) => value.to_i64()?,
                        (Value::Bool(flag), Type::Bool) => i64::from(*flag),
                        _ => return None,
                    };
                }
                self.int_lists.try_reserve(1).ok()?;
                let mut descriptor = self.spare_int_lists.pop().unwrap_or_else(|| {
                    Box::new(NativeIntList {
                        data: std::ptr::null_mut(),
                        len: 0,
                        storage_id: usize::MAX,
                        owned: false,
                        copy_on_write: false,
                        inline_storage: true,
                        row: ROW_FREE,
                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                    })
                });
                descriptor.len = items.len();
                descriptor.storage_id = usize::MAX;
                descriptor.owned = false;
                descriptor.inline_storage = true;
                descriptor.inline = words;
                descriptor.data = descriptor.inline.as_mut_ptr();
                self.int_lists.push(descriptor);
                let stored = self.int_lists.last_mut()?;
                (&mut **stored as *mut NativeIntList) as usize
            }
            _ => return None,
        };
        let marks = StagedMarks::of(self);
        Some((
            i64::try_from(address).ok()?,
            StagedList {
                kind,
                address,
                before: marks,
                after: marks,
            },
        ))
    }

    /// Takes a list staged by `stage_list_argument` back out, so an arena that the call left
    /// alone is as it was. What a call added after the staged list stays for the arena's reset.
    pub(crate) fn unstage_list_argument(&mut self, staged: &StagedList) {
        // A staged list is pushed before any frame of the batch makes a mark, so nothing a mark
        // points past moves when it is removed (the floor is zero).
        match staged.kind {
            StagedKind::Floats => {
                if let Some(descriptor) = self.float_lists.remove_address(staged.address, 0) {
                    if self.spare_float_lists.len() < 4 {
                        self.spare_float_lists.push(descriptor);
                    }
                }
                if !self.boxed_float_lists.is_empty() {
                    self.boxed_float_lists.remove(&staged.address);
                }
                if self.float_storage.len() == staged.after.float_storage {
                    self.float_storage.truncate(staged.before.float_storage);
                }
            }
            StagedKind::Ints => {
                if let Some(descriptor) = self.int_lists.remove_address(staged.address, 0) {
                    if self.spare_int_lists.len() < 4 {
                        self.spare_int_lists.push(descriptor);
                    }
                }
                if self.int_storage.len() == staged.after.int_storage {
                    self.int_storage.truncate(staged.before.int_storage);
                }
            }
            StagedKind::Handles => {
                self.handle_lists.remove_address(staged.address, 0);
                if self.handle_storage.len() == staged.after.handle_storage {
                    self.handle_storage.truncate(staged.before.handle_storage);
                }
                if self.values.len() == staged.after.values {
                    self.values.truncate(staged.before.values);
                }
            }
        }
    }

    /// Stores a value a batch of calls passes to every call as a captured parameter of type `ty`
    /// (a list of Int, Float64, Bool or Text, or a function value) and returns the word
    /// native code reads it as. The entry stays until the arena is reset; `set_baseline` says the
    /// batch's entries are all in. `None` for a value that does not fit the type or has no
    /// encoding.
    /// Whether `ty` is a record whose fields are all scalars (or such records): the layout
    /// machine code holds a record in.
    fn is_scalar_record(&self, ty: &Type) -> bool {
        self.runtime_context.as_ref().is_some_and(|context| {
            native_backend::native_scalar_record_index(ty, &context.artifact.records).is_some()
        })
    }

    pub(crate) fn stage_capture(&mut self, value: &Value, ty: &Type) -> Option<i64> {
        if let Type::List(item) = ty {
            if let Some(handle) = self.constant_list_handle(value, item) {
                return Some(handle);
            }
        }
        match (ty, value) {
            // A list of records of scalars is a handle list of record pointers.
            (Type::List(item), Value::List(_)) if self.is_scalar_record(item) => {
                self.store_native_list(value, item, false)
            }
            // A list of rows is held as the handle list of row descriptors machine code uses,
            // not owned: the closure holds it.
            (Type::List(item), Value::List(_)) if matches!(&**item, Type::List(row) if matches!(**row, Type::Int | Type::Float64 | Type::Bool | Type::Text)) =>
            {
                let Type::List(row) = &**item else {
                    return None;
                };
                let handle = self.store_native_rows(value, row)?;
                if let Some(list) = usize::try_from(handle)
                    .ok()
                    .and_then(|address| self.handle_lists.find_address_mut(address))
                {
                    list.owned = false;
                }
                Some(handle)
            }
            // Any other list of records is machine code's list of records (records of words
            // registered in the arena, any other held as its value), as a call into machine code
            // hands it over; not owned, so the callee copies before it updates it.
            (Type::List(item), Value::List(_)) if matches!(**item, Type::Record(_)) => {
                let Type::Record(name) = &**item else {
                    return None;
                };
                let record_index = self
                    .runtime_context
                    .as_ref()?
                    .artifact
                    .records
                    .iter()
                    .position(|record| record.name == *name)?;
                let handle = self.store_native_record_list(value, record_index)?;
                // SAFETY: the handle names the descriptor just stored.
                unsafe {
                    (*(handle as usize as *mut NativeHandleList)).owned = false;
                }
                Some(handle)
            }
            (Type::List(item), Value::List(_) | Value::Float64List(_)) => self
                .stage_list_argument(value, item)
                .map(|(handle, _)| handle),
            (Type::Fn(_, _), Value::Function(_) | Value::Closure(_, _)) => {
                self.store_value(value.clone())
            }
            // An array is held by its view, which keeps the caller's buffer where it is.
            (Type::Array(element), Value::Array(array)) if array.element() == *element => {
                self.store_value(value.clone())
            }
            // Options and results (of anything, lists included: machine code adopts a list
            // payload when it unwraps one) and records are encoded as the interpreter's own call
            // into machine code encodes them; the other kinds the arena holds as values.
            (Type::Option(_), Value::OptionNone | Value::OptionSome(_))
            | (Type::Result(_, _), Value::ResultOk(_) | Value::ResultErr(_)) => {
                self.encode_native_value(value.clone())
            }
            (Type::Record(name), Value::Record(value_name, _)) if name == value_name => {
                self.encode_native_value(value.clone())
            }
            (Type::Map(_) | Type::IntMap(_), Value::Map(_)) | (Type::Bytes, Value::Bytes(_)) => {
                self.store_value(value.clone())
            }
            _ => None,
        }
    }

    /// The words held for a closure's captured values by an earlier `captured_words`, if any.
    #[inline]
    pub(crate) fn cached_captured_words(&self, captured: &Shared<Vec<Value>>) -> Option<&[i64]> {
        self.capture_cache
            .iter()
            .find(|(held, _)| Shared::ptr_eq(held, captured))
            .map(|(_, words)| words.as_slice())
    }

    /// The words a closure's captured values are passed as to its machine code, from `types`
    /// (the target's leading parameters). A scalar is its word; a list, text or function value
    /// is held in the arena the first time (not owned, so the callee copies before it appends)
    /// and found again by the closure's captured values until the arena is reset or its handles
    /// retired. `None` for a value with no encoding; nothing is passed then and the call goes
    /// through the interpreter.
    pub(crate) fn captured_words(
        &mut self,
        captured: &Shared<Vec<Value>>,
        types: &[Type],
    ) -> Option<Vec<i64>> {
        if captured.len() != types.len() {
            return None;
        }
        if let Some((_, words)) = self
            .capture_cache
            .iter()
            .find(|(held, _)| Shared::ptr_eq(held, captured))
        {
            return Some(words.clone());
        }
        let mut words = Vec::with_capacity(captured.len());
        for (value, ty) in captured.iter().zip(types) {
            let word = match (value, ty) {
                (Value::Int(value), Type::Int) => value.to_i64()?,
                (Value::Float64(value), Type::Float64) => value.get().to_bits() as i64,
                (Value::Bool(value), Type::Bool) => i64::from(*value),
                (Value::Text(_), Type::Text) => self.store_value(value.clone())?,
                _ => self.stage_capture(value, ty)?,
            };
            words.push(word);
        }
        if self.capture_cache.len() >= 16 {
            return Some(words);
        }
        self.capture_cache.push((captured.clone(), words.clone()));
        Some(words)
    }

    /// Records that the entries the arena holds now are the ones a batch of calls keeps for all
    /// of them.
    pub(crate) fn set_baseline(&mut self) {
        self.baseline_entries = self.retained_entries();
        self.baseline_valid = true;
    }

    pub(crate) fn store_native_text_list(&mut self, items: Vec<SharedText>) -> Option<i64> {
        self.store_native_text_list_charged(items, true)
    }

    /// `charge` is false only when re-storing a list whose allocation was already charged.
    pub(crate) fn store_native_text_list_charged(
        &mut self,
        items: Vec<SharedText>,
        charge: bool,
    ) -> Option<i64> {
        self.store_native_text_list_sized(items, charge, 0)
    }

    /// `store_native_text_list_charged` for a list that has room for `capacity` items: a push is
    /// charged for a new buffer only when the list is full, so a list that is stored again must
    /// keep the room it had.
    pub(crate) fn store_native_text_list_sized(
        &mut self,
        items: Vec<SharedText>,
        charge: bool,
        capacity: usize,
    ) -> Option<i64> {
        if items.len() > self.max_collection_items {
            return None;
        }
        let capacity = capacity.max(items.len());
        let allocation = items.iter().fold(
            size_of::<Vec<Value>>().saturating_add(items.len().saturating_mul(size_of::<Value>())),
            |total, item| total.saturating_add(size_of::<String>().saturating_add(item.len())),
        );
        let mut values = Vec::new();
        values.try_reserve_exact(items.len()).ok()?;
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(capacity).ok()?;
        let first_handle = self.values.len().checked_add(1)?;
        for (index, item) in items.into_iter().enumerate() {
            encoded.push(i64::try_from(first_handle.checked_add(index)?).ok()?);
            values.push(Value::Text(item));
        }
        self.values.try_reserve(values.len()).ok()?;
        self.handle_lists.try_reserve(1).ok()?;
        let inline_storage = values.len() <= NATIVE_INLINE_LIST_ITEMS && capacity == values.len();
        if !inline_storage {
            self.handle_storage.try_reserve(1).ok()?;
        }
        let mut descriptor = Box::new(NativeHandleList {
            data: std::ptr::null_mut(),
            len: values.len(),
            storage_id: if inline_storage {
                usize::MAX
            } else {
                self.handle_storage.len()
            },
            owned: true,
            copy_on_write: false,
            inline_storage,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        });
        if inline_storage {
            descriptor.inline[..values.len()].copy_from_slice(&encoded);
            descriptor.data = descriptor.inline.as_mut_ptr();
        } else {
            descriptor.data = encoded.as_mut_ptr();
        }
        if charge && !self.charge(allocation) {
            return None;
        }
        self.values.extend(values);
        if !inline_storage {
            self.handle_storage.push(encoded);
        }
        self.handle_lists.push(descriptor);
        let descriptor = self.handle_lists.last_mut()?;
        i64::try_from((&mut **descriptor as *mut NativeHandleList) as usize).ok()
    }

    /// Stores a list of arrays or of maps as machine code holds it: a handle list of their
    /// handles, with the room the interpreter's list has. Nothing is charged here.
    pub(crate) fn store_native_value_list(&mut self, value: &Value) -> Option<i64> {
        let Value::List(items) = value else {
            return None;
        };
        let mut encoded = Vec::new();
        encoded
            .try_reserve_exact(items.capacity().max(items.len()))
            .ok()?;
        for item in items.iter() {
            encoded.push(self.store_value(item.clone())?);
        }
        self.store_owned_handle_words(encoded, items.capacity())
            .ok()
    }

    /// Stores a list of lists of text as machine code holds it: each row a handle list, and the
    /// outer list a handle list of the rows' descriptors, each with the room the value has.
    pub(crate) fn store_native_rows(&mut self, value: &Value, row_item: &Type) -> Option<i64> {
        let Value::List(rows) = value else {
            return None;
        };
        // As `store_native_list`, for the rows together.
        let words = rows
            .iter()
            .map(|row| match row {
                Value::List(items) => items.len(),
                Value::Float64List(items) => items.len(),
                _ => 0,
            })
            .fold(rows.len(), usize::saturating_add);
        if !self.second_form_fits(words.saturating_mul(size_of::<i64>())) {
            return None;
        }
        let mut encoded = Vec::new();
        encoded
            .try_reserve_exact(rows.capacity().max(rows.len()))
            .ok()?;
        for row in rows.iter() {
            if *row_item != Type::Text {
                encoded.push(self.store_native_list_owned(row, row_item)?);
                continue;
            }
            let Value::List(items) = row else {
                return None;
            };
            let texts = items
                .iter()
                .map(|item| match item {
                    Value::Text(text) => Some(SharedText::clone(text)),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            encoded.push(self.store_native_text_list_sized(texts, false, items.capacity())?);
        }
        let outer = self
            .store_owned_handle_words(encoded, rows.capacity())
            .ok()?;
        self.mark_stored_rows(outer, value);
        Some(outer)
    }

    /// Stores a list of records of scalars as machine code holds it: a handle list of the arena's
    /// own records, with the room the interpreter's list has. Nothing is charged here; the caller
    /// has charged for the list.
    pub(crate) fn store_native_record_list(
        &mut self,
        value: &Value,
        record_index: usize,
    ) -> Option<i64> {
        let Value::List(items) = value else {
            return None;
        };
        if items.len() > self.max_collection_items {
            return None;
        }
        // As `store_native_list`: the list's handles and a word or more for each record.
        if !self.second_form_fits(items.len().saturating_mul(2 * size_of::<i64>())) {
            return None;
        }
        let mut encoded = Vec::new();
        encoded
            .try_reserve_exact(items.capacity().max(items.len()))
            .ok()?;
        // A record of words is registered as a native record, any other is held as a value.
        let native_layout = {
            let artifact = &self.runtime_context.as_ref()?.artifact;
            let name = artifact.records.get(record_index)?.name.clone();
            let (index, native_layout) = self.record_lookup.as_ref()?.get(name.as_str())?;
            if index != record_index {
                return None;
            }
            native_layout
        };
        for item in items.iter() {
            let Value::Record(name, fields) = item else {
                return None;
            };
            if native_layout {
                encoded.push(self.store_native_record_value(
                    record_index,
                    name.to_string(),
                    fields.clone(),
                )?);
            } else {
                let artifact = &self.runtime_context.as_ref()?.artifact;
                if artifact.records.get(record_index)?.name != *name {
                    return None;
                }
                encoded.push(self.store_value(item.clone())?);
            }
        }
        self.store_owned_handle_words(encoded, items.capacity())
            .ok()
    }

    /// The native list of records, results or text a record field holds, made once per list for as
    /// long as the arena keeps it: the interpreter shares the list on every read, so machine
    /// code reads one list too instead of making it again, item by item, on every read. The
    /// list is not owned (the record holds it), so an update copies it, charged from the
    /// interpreter's list's capacity, which the list carries.
    fn shared_field_list(&mut self, items: &Shared<Vec<Value>>, item: &Type) -> Option<i64> {
        if let Some(handle) = self
            .constants
            .as_ref()
            .and_then(|constants| constants.list_handle_at(Shared::as_ptr(items) as usize, item))
        {
            return Some(handle);
        }
        // Newest last: a list read again moves to the end, and the one at the front is the one
        // that makes room.
        if let Some(at) = self
            .field_lists
            .iter()
            .rposition(|(held, _, _, _)| Shared::ptr_eq(held, items))
        {
            let handle = self.field_lists[at].1;
            if at < self.field_lists.len() / 2 {
                self.field_lists[at..].rotate_left(1);
            }
            return Some(handle);
        }
        if items.len() > self.max_collection_items {
            return None;
        }
        let before = self.retained_entries();
        let handle = if *item == Type::Text {
            self.store_native_list(&Value::List(Shared::clone(items)), item, true)?
        } else {
            match self.shared_scalar_record_list(items, item) {
                Some(handle) => handle,
                None => self.shared_field_list_items(items, item)?,
            }
        };
        self.field_items_made = self.field_items_made.saturating_add(items.len());
        // SAFETY: the handle names the descriptor just stored.
        unsafe {
            (*(handle as usize as *mut NativeHandleList)).owned = false;
        }
        // Forgetting a list only means making it again: the arena keeps the one made here.
        if self.field_lists.len() >= MAX_FIELD_LISTS {
            self.field_lists.remove(0);
        }
        if self.field_lists.try_reserve(1).is_ok() {
            let made_by = self.handle_lists.len();
            let entries = self.retained_entries().saturating_sub(before);
            self.field_lists
                .push((Shared::clone(items), handle, made_by, entries));
        }
        Some(handle)
    }

    /// A list of records of scalars (nested ones included) as one block of their words, as a
    /// list machine code builds keeps them: one allocation for the records instead of one each.
    fn shared_scalar_record_list(
        &mut self,
        items: &Shared<Vec<Value>>,
        item: &Type,
    ) -> Option<i64> {
        let Type::Record(name) = item else {
            return None;
        };
        let artifact = self.runtime_context.as_ref()?.artifact.clone();
        let records = &artifact.records;
        let record_index = records.iter().position(|record| record.name == *name)?;
        let definition = &records[record_index];
        let (index, native_layout) = self.record_lookup.as_ref()?.get(name.as_str())?;
        if index != record_index || !native_layout {
            return None;
        }
        let words = native_backend::native_inline_record(item, records)
            .and_then(|record| native_backend::native_record_words(record, records))?;
        let mut fields = Vec::new();
        fields
            .try_reserve_exact(items.len().checked_mul(words)?)
            .ok()?;
        for value in items.iter() {
            native_backend::encode_inline_native_record(value, definition, records, &mut fields)?;
        }
        if fields.len() != items.len().checked_mul(words)? {
            return None;
        }
        self.store_record_words_list(fields, items.len(), words, record_index, items.capacity())
            .ok()
    }

    /// A list of records or results, item by item, as a call into machine code hands one over.
    fn shared_field_list_items(&mut self, items: &Shared<Vec<Value>>, item: &Type) -> Option<i64> {
        let mut encoded = Vec::new();
        encoded
            .try_reserve_exact(items.capacity().max(items.len()))
            .ok()?;
        for value in items.iter() {
            let fits = match item {
                Type::Record(_) => matches!(value, Value::Record(_, _)),
                _ => matches!(value, Value::ResultOk(_) | Value::ResultErr(_)),
            };
            if !fits {
                return None;
            }
            encoded.push(self.encode_native_value(value.clone())?);
        }
        self.store_owned_handle_words(encoded, items.capacity())
            .ok()
    }

    /// Stores handles as a handle list the arena owns. `capacity` is the number of slots the
    /// interpreter's list has; a list that is not exactly full keeps a buffer of its own, because
    /// the next push is charged by that room.
    pub(crate) fn store_owned_handle_words(
        &mut self,
        mut encoded: Vec<i64>,
        capacity: usize,
    ) -> Result<i64, Vec<i64>> {
        let len = encoded.len();
        let capacity = capacity.max(len);
        let inline_storage = len <= NATIVE_INLINE_LIST_ITEMS && capacity == len;
        if self.handle_lists.try_reserve(1).is_err()
            || (!inline_storage
                && (self.handle_storage.try_reserve(1).is_err()
                    || (encoded.capacity() < capacity
                        && encoded.try_reserve_exact(capacity - len).is_err())))
        {
            return Err(encoded);
        }
        let mut descriptor = Box::new(NativeHandleList {
            data: std::ptr::null_mut(),
            len,
            storage_id: if inline_storage {
                usize::MAX
            } else {
                self.handle_storage.len()
            },
            owned: true,
            copy_on_write: false,
            inline_storage,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        });
        if inline_storage {
            descriptor.inline[..len].copy_from_slice(&encoded);
            descriptor.data = descriptor.inline.as_mut_ptr();
        } else {
            descriptor.data = encoded.as_mut_ptr();
            self.handle_storage.push(encoded);
        }
        self.handle_lists.push(descriptor);
        let descriptor = self
            .handle_lists
            .last_mut()
            .expect("the descriptor was just pushed");
        Ok((&mut **descriptor as *mut NativeHandleList) as usize as i64)
    }

    /// A list of rows as the interpreter holds it, from the handle list of row descriptors that
    /// machine code made; `row` is the type of a row's items (the rows of Int, Float64, Bool and
    /// Text have different descriptors, and a list of Bool and one of Int look alike).
    pub(crate) fn materialize_native_rows(&self, handle: i64, row: &Type) -> Option<Value> {
        if let Some(list) = self.constant_origin(handle) {
            return Some(list.clone());
        }
        let outer = self.handle_list(handle)?;
        let encoded = unsafe { std::slice::from_raw_parts(outer.data, outer.len) };
        if !self.rows_fit(encoded) {
            return None;
        }
        let mut rows = Vec::with_capacity(encoded.len());
        for row_handle in encoded {
            rows.push(match row {
                _ if self.constant_origin(*row_handle).is_some() => {
                    self.constant_origin(*row_handle)?.clone()
                }
                Type::Text => self.materialize_native_value(*row_handle)?,
                Type::Int | Type::Bool => {
                    let list = self.int_list(*row_handle)?;
                    let items = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                    Value::List(Shared::new(
                        items
                            .iter()
                            .map(|item| {
                                if *row == Type::Bool {
                                    Value::Bool(*item != 0)
                                } else {
                                    Value::Int(BigInt::from_i64(*item))
                                }
                            })
                            .collect(),
                    ))
                }
                Type::Float64 => self
                    .decode_bridge_list(*row_handle)
                    .map(|(value, _)| value)?,
                _ => return None,
            });
        }
        Some(Value::List(Shared::new(rows)))
    }

    /// The value a closure captures, from the word machine code holds it as: `tag` is the bridge
    /// tag of the stack slot (a scalar, a handle, or a native-layout record's pointer) and `ty` the
    /// type of the parameter of the closure's function that receives it. `None` for a value that
    /// cannot be rebuilt here; the interpreter then makes the closure.
    pub(crate) fn materialize_native_capture(
        &self,
        word: i64,
        tag: i64,
        ty: &guion_model::Type,
    ) -> Option<Value> {
        match tag {
            1..=3 => self.decode_bridge_value(word, tag),
            4 => self.materialize_native_typed(word, ty),
            _ => self.decode_bridge_value(word, tag),
        }
    }

    /// The value a higher-order operation carries (a fold's accumulator), from the word machine
    /// code holds it as: a scalar, a record (a pointer to its words, or an arena value) or any
    /// other value by its type.
    pub(crate) fn materialize_native_carried(
        &self,
        word: i64,
        ty: &guion_model::Type,
    ) -> Option<Value> {
        use guion_model::Type;
        match ty {
            Type::Int => self.decode_bridge_value(word, 1),
            Type::Float64 => self.decode_bridge_value(word, 2),
            Type::Bool => self.decode_bridge_value(word, 3),
            Type::Record(name) => {
                let records = &self.runtime_context.as_ref()?.artifact.records;
                let index = records.iter().position(|record| record.name == *name)?;
                if native_record_has_native_layout(&records[index], records) {
                    self.materialize_native_record_pointer(word, index)
                } else {
                    self.materialize_native_value(word)
                }
            }
            _ => self.materialize_native_typed(word, ty),
        }
    }

    pub(crate) fn materialize_native_value(&self, handle: i64) -> Option<Value> {
        if let Some(index) = native_backend::native_fn_immediate_index(handle) {
            return Some(Value::Function(index));
        }
        if let Some(value) = self
            .constant_value(handle)
            .or_else(|| self.constant_origin(handle))
        {
            return Some(value.clone());
        }
        if self.native_record(handle).is_some() {
            return self.materialize_native_record(handle);
        }
        if let Some(list) = self.handle_list(handle) {
            let encoded = unsafe { std::slice::from_raw_parts(list.data, list.len) };
            // As many slots as the native list has, which is what the interpreter's list would
            // have: the capacity decides when the next push is charged for a new buffer.
            let capacity = if list.inline_storage {
                encoded.len()
            } else {
                self.handle_storage
                    .get(list.storage_id)
                    .map_or(encoded.len(), Vec::capacity)
                    .max(encoded.len())
            };
            if !self.handover_fits(capacity.saturating_mul(size_of::<Value>())) {
                return None;
            }
            let mut values = Vec::with_capacity(capacity);
            for value in encoded {
                values.push(self.materialize_native_value(*value)?);
            }
            return Some(Value::List(Shared::new(values)));
        }
        let Some(tagged) = self.tagged_value(handle) else {
            return self.value(handle).cloned();
        };
        let (kind, payload_tag, payload) = (tagged.kind, tagged.payload_tag, tagged.payload);
        if kind == NATIVE_TAGGED_OPTION_NONE {
            return Some(Value::OptionNone);
        }
        let payload = match payload_tag {
            1 => Value::Int(BigInt::from_i64(payload)),
            2 => Value::Float64(Float64::new(f64::from_bits(payload as u64))?),
            3 => Value::Bool(payload != 0),
            4 => self.materialize_native_value(payload)?,
            _ => return None,
        };
        match kind {
            NATIVE_TAGGED_RESULT_OK => Some(Value::ResultOk(Box::new(payload))),
            NATIVE_TAGGED_RESULT_ERR => Some(Value::ResultErr(Box::new(payload))),
            NATIVE_TAGGED_OPTION_SOME => Some(Value::OptionSome(Box::new(payload))),
            _ => None,
        }
    }

    /// The interpreter's value for a handle machine code returned, given the type the function
    /// declares. A list of Int and a list of Bool (or a list of rows of each) hold the same
    /// words, and a `Result` or `Option` wraps whatever its payload is, so the payload is read by
    /// its type: a list of rows inside one is the handle list of row descriptors machine code
    /// made, which has no value of its own.
    pub(crate) fn materialize_native_typed(
        &self,
        handle: i64,
        ty: &guion_model::Type,
    ) -> Option<Value> {
        use guion_model::Type;
        match ty {
            Type::Result(ok, error) => {
                let (kind, payload_tag, payload) = self.tagged_parts(handle)?;
                let inner = if kind == NATIVE_TAGGED_RESULT_ERR {
                    error
                } else {
                    ok
                };
                let payload = self.materialize_tagged_payload(payload_tag, payload, inner)?;
                match kind {
                    NATIVE_TAGGED_RESULT_OK => Some(Value::ResultOk(Box::new(payload))),
                    NATIVE_TAGGED_RESULT_ERR => Some(Value::ResultErr(Box::new(payload))),
                    _ => None,
                }
            }
            Type::Option(inner) => {
                let (kind, payload_tag, payload) = self.tagged_parts(handle)?;
                if kind == NATIVE_TAGGED_OPTION_NONE {
                    return Some(Value::OptionNone);
                }
                let payload = self.materialize_tagged_payload(payload_tag, payload, inner)?;
                (kind == NATIVE_TAGGED_OPTION_SOME).then(|| Value::OptionSome(Box::new(payload)))
            }
            Type::List(item) if matches!(&**item, Type::List(row) if matches!(**row, Type::Int | Type::Float64 | Type::Bool | Type::Text)) =>
            {
                let Type::List(row) = &**item else {
                    return None;
                };
                if self.handle_list(handle).is_some() && self.value(handle).is_none() {
                    self.materialize_native_rows(handle, row)
                } else {
                    self.materialize_native_value(handle)
                }
            }
            Type::List(item)
                if matches!(
                    **item,
                    Type::Int | Type::Float64 | Type::Bool | Type::Text | Type::Record(_)
                ) && (self.int_list(handle).is_some()
                    || self.float_list(handle).is_some()
                    || self.handle_list(handle).is_some()) =>
            {
                self.list_result_value(handle, item)
            }
            _ => self.materialize_native_value(handle),
        }
    }

    fn tagged_parts(&self, handle: i64) -> Option<(i64, i64, i64)> {
        let tagged = self.tagged_value(handle)?;
        Some((tagged.kind, tagged.payload_tag, tagged.payload))
    }

    fn materialize_tagged_payload(
        &self,
        payload_tag: i64,
        payload: i64,
        ty: &guion_model::Type,
    ) -> Option<Value> {
        match payload_tag {
            1 => Some(Value::Int(BigInt::from_i64(payload))),
            2 => Some(Value::Float64(Float64::new(f64::from_bits(
                payload as u64,
            ))?)),
            3 => Some(Value::Bool(payload != 0)),
            4 => self.materialize_native_typed(payload, ty),
            _ => None,
        }
    }

    /// The interpreter's value for a list a native function returned: its items, with room for as
    /// many as the buffer the function built it in has, as the interpreter's own list would.
    pub(crate) fn list_result_value(&self, handle: i64, item: &guion_model::Type) -> Option<Value> {
        if let Some(list) = self.constant_origin(handle) {
            return Some(list.clone());
        }
        match item {
            guion_model::Type::Float64 => {
                let list = self.float_list(handle)?;
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                let words = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                let capacity = if list.inline_storage {
                    list.len
                } else {
                    self.float_storage.get(list.storage_id)?.capacity()
                };
                let boxed = self.boxed_float_lists.contains(&(handle as usize));
                let each = if boxed {
                    size_of::<Value>()
                } else {
                    size_of::<Float64>()
                };
                if !self.handover_fits(capacity.max(words.len()).saturating_mul(each)) {
                    return None;
                }
                if boxed {
                    let mut values = Vec::with_capacity(capacity.max(words.len()));
                    for bits in words {
                        values.push(Value::Float64(Float64::new(f64::from_bits(*bits))?));
                    }
                    return Some(Value::List(Shared::new(values)));
                }
                let mut values = Vec::with_capacity(capacity.max(words.len()));
                for bits in words {
                    values.push(Float64::new(f64::from_bits(*bits))?);
                }
                Some(Value::Float64List(Shared::new(values)))
            }
            guion_model::Type::Int | guion_model::Type::Bool => {
                let list = self.int_list(handle)?;
                // SAFETY: as above.
                let words = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                let capacity = if list.inline_storage {
                    list.len
                } else {
                    self.int_storage.get(list.storage_id)?.capacity()
                };
                if !self.handover_fits(capacity.max(words.len()).saturating_mul(size_of::<Value>()))
                {
                    return None;
                }
                let mut values = Vec::with_capacity(capacity.max(words.len()));
                for word in words {
                    values.push(if *item == guion_model::Type::Bool {
                        Value::Bool(*word != 0)
                    } else {
                        Value::Int(BigInt::from_i64(*word))
                    });
                }
                Some(Value::List(Shared::new(values)))
            }
            guion_model::Type::Text | guion_model::Type::Record(_) => {
                let list = self.handle_list(handle)?;
                // SAFETY: a descriptor's data holds `len` handles while the arena lives.
                let encoded = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                let capacity = if list.inline_storage {
                    list.len
                } else {
                    self.handle_storage.get(list.storage_id)?.capacity()
                };
                // The list's own slots, and what each item takes beside its slot.
                if !self.handover_fits(
                    capacity
                        .max(encoded.len())
                        .saturating_mul(size_of::<Value>())
                        .saturating_add(encoded.len().saturating_mul(self.item_form_bytes(item))),
                ) {
                    return None;
                }
                let mut values = Vec::with_capacity(capacity.max(encoded.len()));
                for value in encoded {
                    values.push(self.materialize_native_value(*value)?);
                }
                Some(Value::List(Shared::new(values)))
            }
            _ => None,
        }
    }

    /// `list_result_value` for the list a call from the interpreter returned, which the arena
    /// has no more use for. A large list of `Float64` hands over the buffer it was built in.
    /// Any other large list that the memory limit has no room to hold twice is made in the
    /// buffer it was built in (`hand_over_words`), and one the limit has no room for at all is
    /// refused before anything is made (`handover_fits`).
    pub(crate) fn take_list_result(
        &mut self,
        handle: i64,
        item: &guion_model::Type,
    ) -> Option<Value> {
        use guion_model::Type;
        const CHECKED: usize = guion_vm_core::LIST_GROWTH_CHECK_BYTES;
        if self.constant_origin(handle).is_some() {
            return self.list_result_value(handle, item);
        }
        match item {
            Type::Float64 if !self.boxed_float_lists.contains(&(handle as usize)) => {
                let list = self.float_list(handle)?;
                let (data, len, storage_id) = (list.data, list.len, list.storage_id);
                if list.inline_storage
                    || len.saturating_mul(size_of::<Float64>()) < CHECKED
                    || !self.float_storage.get(storage_id).is_some_and(|storage| {
                        storage.as_ptr().cast::<u64>() == data.cast_const()
                            && len <= storage.capacity()
                    })
                {
                    return self.list_result_value(handle, item);
                }
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                let words = unsafe { std::slice::from_raw_parts(data, len) };
                if words.iter().any(|bits| !f64::from_bits(*bits).is_finite()) {
                    return None;
                }
                let mut values = std::mem::take(self.float_storage.get_mut(storage_id)?);
                // SAFETY: the buffer is the descriptor's, which holds `len` items machine code
                // wrote, each a finite number's bits.
                unsafe { values.set_len(len) };
                // SAFETY: the handle was found to be a descriptor of this arena.
                let list = unsafe { &mut *(handle as usize as *mut NativeFloatList) };
                list.len = 0;
                list.inline_storage = true;
                list.storage_id = usize::MAX;
                list.data = list.inline.as_mut_ptr().cast();
                Some(Value::Float64List(Shared::new(values)))
            }
            Type::Int | Type::Bool => {
                let list = self.int_list(handle)?;
                let (data, len, storage_id) = (list.data, list.len, list.storage_id);
                let held = match self.int_storage.get(storage_id) {
                    Some(storage)
                        if !list.inline_storage
                            && len.saturating_mul(size_of::<Value>()) >= CHECKED
                            && storage.as_ptr() == data.cast_const()
                            && len <= storage.capacity() =>
                    {
                        storage.capacity()
                    }
                    _ => return self.list_result_value(handle, item),
                };
                // With room for both forms the list is made beside the buffer, which costs
                // less than moving the buffer's pages.
                if self.second_form_fits(held.saturating_mul(size_of::<Value>())) {
                    return self.list_result_value(handle, item);
                }
                let capacity = self.handover_capacity(held, len, 0)?;
                let mut words = std::mem::take(self.int_storage.get_mut(storage_id)?);
                // SAFETY: the buffer is the descriptor's, which holds `len` items machine code
                // wrote.
                unsafe { words.set_len(len) };
                // SAFETY: the handle was found to be a descriptor of this arena.
                let list = unsafe { &mut *(handle as usize as *mut NativeIntList) };
                list.len = 0;
                list.inline_storage = true;
                list.storage_id = usize::MAX;
                list.data = list.inline.as_mut_ptr();
                let boolean = *item == Type::Bool;
                let values = hand_over_words(words, capacity, |word| {
                    Some(if boolean {
                        Value::Bool(word != 0)
                    } else {
                        Value::Int(BigInt::from_i64(word))
                    })
                })?;
                Some(Value::List(Shared::new(values)))
            }
            Type::Text | Type::Record(_) => {
                let list = self.handle_list(handle)?;
                let (data, len, storage_id) = (list.data, list.len, list.storage_id);
                let held = match self.handle_storage.get(storage_id) {
                    Some(storage)
                        if !list.inline_storage
                            && len.saturating_mul(size_of::<Value>()) >= CHECKED
                            && storage.as_ptr() == data.cast_const()
                            && len <= storage.capacity() =>
                    {
                        storage.capacity()
                    }
                    _ => return self.list_result_value(handle, item),
                };
                let each = self.item_form_bytes(item);
                // As for a list of `Int`.
                if self.second_form_fits(
                    held.saturating_mul(size_of::<Value>())
                        .saturating_add(len.saturating_mul(each)),
                ) {
                    return self.list_result_value(handle, item);
                }
                let capacity = self.handover_capacity(held, len, each)?;
                let mut words = std::mem::take(self.handle_storage.get_mut(storage_id)?);
                // SAFETY: as for a list of `Int`.
                unsafe { words.set_len(len) };
                // SAFETY: the handle was found to be a descriptor of this arena.
                let list = unsafe { &mut *(handle as usize as *mut NativeHandleList) };
                list.len = 0;
                list.inline_storage = true;
                list.storage_id = usize::MAX;
                list.data = list.inline.as_mut_ptr();
                let values =
                    hand_over_words(words, capacity, |word| self.materialize_native_value(word))?;
                Some(Value::List(Shared::new(values)))
            }
            _ => self.list_result_value(handle, item),
        }
    }

    /// The slots the interpreter's list is given when the buffer of `held` slots that holds
    /// its `len` items is handed over: as many as the buffer has, or `len` where the memory
    /// limit has no room for the spare ones, or `None` where it has no room for the list
    /// (`handover_fits`). `each` is what an item takes beyond its slot.
    fn handover_capacity(&self, held: usize, len: usize, each: usize) -> Option<usize> {
        // What the interpreter's list takes beyond what the buffer gives back.
        let more = |capacity: usize| {
            capacity
                .saturating_mul(size_of::<Value>())
                .saturating_add(len.saturating_mul(each))
                .saturating_sub(held.saturating_mul(size_of::<i64>()))
        };
        if self.second_form_fits(more(held)) {
            Some(held)
        } else if self.handover_fits(more(len)) {
            Some(len)
        } else {
            None
        }
    }

    /// What an item of a list takes in the interpreter beyond its slot in the list: a record's
    /// name and fields. An estimate, for `handover_fits`.
    fn item_form_bytes(&self, item: &guion_model::Type) -> usize {
        let guion_model::Type::Record(name) = item else {
            return 0;
        };
        self.runtime_context
            .as_ref()
            .and_then(|context| {
                context
                    .artifact
                    .records
                    .iter()
                    .find(|record| record.name == *name)
            })
            .map_or(0, |record| {
                record
                    .fields
                    .len()
                    .saturating_mul(size_of::<Value>())
                    .saturating_add(2 * size_of::<String>())
                    .saturating_add(name.len())
            })
    }

    pub(crate) fn decode_continuation_value(&self, raw: i64, tag: i64) -> Option<Value> {
        match tag {
            0 => Some(Value::Unit),
            1 => Some(Value::Int(BigInt::from_i64(raw))),
            2 => Some(Value::Float64(Float64::new(f64::from_bits(raw as u64))?)),
            3 => Some(Value::Bool(raw != 0)),
            4 => self.materialize_native_value(raw),
            _ => None,
        }
    }

    pub(crate) fn append_native_continuation(
        &mut self,
        frame: NativeVmContinuationFrame,
        caller_ip: Option<usize>,
    ) -> bool {
        if let Some(caller_ip) = caller_ip {
            let Some(child) = self.native_vm_continuations.last_mut() else {
                return false;
            };
            let Some(span) = self
                .runtime_context
                .as_ref()
                .and_then(|context| context.artifact.functions.get(frame.function_index))
                .and_then(|function| function.code.get(caller_ip))
                .map(|instruction| instruction.span)
            else {
                self.native_vm_continuations.clear();
                return false;
            };
            child.call_site = Some(span);
        } else if !self.native_vm_continuations.is_empty() {
            self.native_vm_continuations.clear();
            return false;
        }
        self.native_vm_continuations.push(frame);
        true
    }

    #[inline]
    pub(crate) fn bridge_handle_argument<'a>(
        &'a self,
        arguments: &[i64],
        argument_tags: &[i64],
        index: usize,
    ) -> Option<&'a Value> {
        if *argument_tags.get(index)? != 4 {
            return None;
        }
        let handle = *arguments.get(index)?;
        self.constant_value(handle).or_else(|| self.value(handle))
    }

    /// Reads a list operand of the machine-code tier: the VM value and the item type of the
    /// descriptor the handle points at. `None` when the handle is not a descriptor this knows.
    pub(crate) fn decode_bridge_list(&self, handle: i64) -> Option<(Value, guion_model::Type)> {
        // A constant is handed on as it is, except a list of Bool, which is read as the words
        // any other list of Bool is.
        match self.constant_origin(handle) {
            Some(list @ Value::Float64List(_)) => {
                return Some((list.clone(), guion_model::Type::Float64));
            }
            Some(list @ Value::List(items)) => {
                let item = match items.first() {
                    Some(Value::Int(_)) => Some(guion_model::Type::Int),
                    Some(Value::Text(_)) => Some(guion_model::Type::Text),
                    _ => None,
                };
                if let Some(item) = item {
                    return Some((list.clone(), item));
                }
            }
            _ => {}
        }
        if let Some(list) = self.int_list(handle) {
            let items = unsafe { std::slice::from_raw_parts(list.data, list.len) };
            if !self.handover_fits(items.len().saturating_mul(size_of::<Value>())) {
                return None;
            }
            let values = items
                .iter()
                .map(|item| Value::Int(BigInt::from_i64(*item)))
                .collect();
            return Some((Value::List(Shared::new(values)), guion_model::Type::Int));
        }
        if let Some(list) = self.float_list(handle) {
            let items = unsafe { std::slice::from_raw_parts(list.data, list.len) };
            if !self.handover_fits(items.len().saturating_mul(size_of::<Float64>())) {
                return None;
            }
            let values = items
                .iter()
                .map(|bits| Float64::new(f64::from_bits(*bits)))
                .collect::<Option<Vec<_>>>()?;
            let value = if values.is_empty() {
                Value::List(Shared::new(Vec::new()))
            } else {
                Value::Float64List(Shared::new(values))
            };
            return Some((value, guion_model::Type::Float64));
        }
        if self.handle_list(handle).is_some() {
            let value = self.materialize_native_value(handle)?;
            return Some((value, guion_model::Type::Text));
        }
        None
    }

    pub(crate) fn decode_bridge_arguments(
        &self,
        arguments: &[i64],
        argument_tags: &[i64],
    ) -> Option<Vec<Value>> {
        arguments
            .iter()
            .zip(argument_tags)
            .map(|(value, tag)| self.decode_bridge_value(*value, *tag))
            .collect()
    }

    pub(crate) fn attach_runtime_context(
        &mut self,
        instance: *mut Instance,
        artifact: Arc<Artifact>,
        constants: Arc<NativeConstants>,
        budget: Arc<Budget>,
        limits: VmLimits,
    ) {
        self.constants = Some(constants);
        if !self
            .record_lookup
            .as_ref()
            .is_some_and(|lookup| Arc::ptr_eq(&lookup.artifact, &artifact))
        {
            self.record_lookup = Some(Arc::new(NativeRecordLookup::new(Arc::clone(&artifact))));
        }
        self.runtime_context.set(NativeRuntimeContext {
            instance,
            artifact,
            budget,
            limits,
        });
    }

    /// The operations of text-heavy loops (`text_length`, `text_find`, `text_slice`, text
    /// equality and concatenation), answered without entering the large general dispatcher.
    /// `Some(result)` is the final answer. `None` means this path does not apply (a non-ASCII
    /// slice, a failed check) and the general dispatcher runs the operation, which raises or
    /// declines it exactly as before: nothing here changes the arena before it succeeds.
    #[inline]
    fn execute_hot_text_operation(&mut self, request: &NativeOperationRequest<'_>) -> Option<i64> {
        let arguments = request.arguments;
        let tags = request.argument_tags;
        if arguments.len() != tags.len() {
            return None;
        }
        let runtime = self.runtime_context.detached()?;
        match request.operation {
            native_backend::NATIVE_BRIDGE_TEXT_LENGTH => {
                if tags != [4] || request.result_tag != 1 {
                    return None;
                }
                match self.bridge_handle_argument(arguments, tags, 0)? {
                    Value::Text(text) => i64::try_from(text.char_count()).ok(),
                    Value::Map(map) => i64::try_from(map.len()).ok(),
                    Value::Bytes(bytes) => i64::try_from(bytes.len()).ok(),
                    _ => None,
                }
            }
            native_backend::NATIVE_BRIDGE_TEXT_FIND => {
                if tags != [4, 4, 1] || request.result_tag != 1 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, tags, 0)? else {
                    return None;
                };
                let Value::Text(needle) = self.bridge_handle_argument(arguments, tags, 1)? else {
                    return None;
                };
                let from = usize::try_from(arguments[2]).ok()?;
                match guion_vm_core::text_find_scalar(text, needle, from)? {
                    Some(index) => i64::try_from(index).ok(),
                    None => Some(-1),
                }
            }
            native_backend::NATIVE_BRIDGE_GET_FIELD => {
                self.hot_value_record_field(request, runtime)
            }
            native_backend::NATIVE_BRIDGE_MAKE_RECORD => {
                self.hot_make_value_record(request, runtime)
            }
            native_backend::NATIVE_BRIDGE_TEXT_EQUAL => {
                if tags != [4, 4] || request.result_tag != 3 {
                    return None;
                }
                let function_index = usize::try_from(request.function_index).ok()?;
                let instruction_index = usize::try_from(request.instruction_index).ok()?;
                let op = &runtime
                    .artifact
                    .functions
                    .get(function_index)?
                    .code
                    .get(instruction_index)?
                    .op;
                if !matches!(op, Op::Equal | Op::NotEqual) {
                    return None;
                }
                // Text compares in place, and so do two records the arena holds as values
                // (by the interpreter's own equality, on the values both handles name).
                let equal = match (
                    self.bridge_handle_argument(arguments, tags, 0)?,
                    self.bridge_handle_argument(arguments, tags, 1)?,
                ) {
                    (Value::Text(left), Value::Text(right)) => left == right,
                    (left @ Value::Record(_, _), right @ Value::Record(_, _)) => left == right,
                    _ => return None,
                };
                Some(i64::from(equal == matches!(op, Op::Equal)))
            }
            native_backend::NATIVE_BRIDGE_TEXT_CONCAT => {
                if tags != [4, 4] || request.result_tag != 4 {
                    return None;
                }
                let temporaries = self.text_temporaries(request);
                if temporaries & 4 != 0 {
                    let span = runtime
                        .artifact
                        .functions
                        .get(usize::try_from(request.function_index).ok()?)?
                        .code
                        .get(usize::try_from(request.instruction_index).ok()?)?
                        .span;
                    return self.append_text_to_local(
                        arguments,
                        tags,
                        runtime.limits.max_text_bytes,
                        temporaries,
                        span,
                    );
                }
                // Room for the value first, so a store that cannot happen is never charged.
                self.values.try_reserve(1).ok()?;
                let budget = self.budget;
                let Value::Text(left) = self.bridge_handle_argument(arguments, tags, 0)? else {
                    return None;
                };
                let Value::Text(right) = self.bridge_handle_argument(arguments, tags, 1)? else {
                    return None;
                };
                let text_bytes = left.len().saturating_add(right.len());
                if text_bytes > runtime.limits.max_text_bytes {
                    return None;
                }
                // `return a + b` lets the function's names for `a` go first, so the interpreter
                // extends a growable text that nothing else holds and charges only `b`; who
                // else holds it cannot be told here, so the interpreter makes that one. What it
                // makes where it cannot extend is growable.
                let returned = runtime
                    .artifact
                    .functions
                    .get(usize::try_from(request.function_index).ok()?)?
                    .code
                    .get(usize::try_from(request.instruction_index).ok()? + 1)
                    .is_some_and(|next| matches!(next.op, Op::Return));
                if returned && left.appends_in_place() {
                    return None;
                }
                // The charge before the text is made, so a text that does not fit is refused
                // while only its operands exist. It is `charge`, taken while the operands are
                // still read.
                let charged = size_of::<String>().saturating_add(text_bytes);
                // SAFETY: a non-null budget outlives the native invocation using this arena.
                if budget.is_null() || !unsafe { (*budget).allocate(charged) } {
                    return None;
                }
                // The interpreter's concatenation: one allocation of exactly the two lengths.
                let text = if returned {
                    SharedText::concat(left, right, guion_vm_core::TEXT_APPEND_MIN_CAPACITY, true)
                } else {
                    SharedText::concat(left, right, 0, false)
                };
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
                // An operand made just before for this concatenation alone (the digits of an
                // f-text hole, an earlier piece of the same chain) is dead now. The interpreter
                // frees it here; so does machine code, when it is the arena's last entry, so a
                // loop that builds text does not leave a dead text per piece for the next
                // safepoint to free.
                if temporaries & 2 != 0 {
                    self.pop_last_value(arguments[1]);
                }
                if temporaries & 1 != 0 {
                    self.pop_last_value(arguments[0]);
                }
                self.store_value(Value::Text(text))
            }
            native_backend::NATIVE_BRIDGE_NUMBER_TO_TEXT => {
                // An Int that fits a word, written without a passing `String`: the digits and
                // the charge of the interpreter's conversion. A Float64 goes the general way.
                if tags != [1] || request.result_tag != 4 {
                    return None;
                }
                let mut digits = [0_u8; 20];
                let text = SharedText::from(int_word_digits(arguments[0], &mut digits));
                self.values.try_reserve(1).ok()?;
                if !self.charge(size_of::<String>().saturating_add(text.len())) {
                    return None;
                }
                self.store_value(Value::Text(text))
            }
            native_backend::NATIVE_BRIDGE_TEXT_SLICE => {
                if tags != [4, 1, 1] || request.result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, tags, 0)? else {
                    return None;
                };
                let text = SharedText::clone(text);
                let start = usize::try_from(arguments[1]).ok()?;
                let end = usize::try_from(arguments[2]).ok()?;
                // Only ASCII text, where a scalar index is a byte index; the general path
                // walks the scalars of anything else.
                if start > end || end > text.len() || text.char_count() != text.len() {
                    return None;
                }
                self.values.try_reserve(1).ok()?;
                let value = if start == 0 && end == text.len() {
                    Value::Text(text)
                } else {
                    let sliced = SharedText::from(&text[start..end]);
                    if !self.charge(size_of::<String>().saturating_add(sliced.len())) {
                        return None;
                    }
                    Value::Text(sliced)
                };
                self.store_value(value)
            }
            _ => None,
        }
    }

    /// A field of a record the arena holds as a value (one with a Text, list or Array field),
    /// read in place: a scalar comes back as its word, Text as a handle. A Text field of a
    /// record a batch reads in place is handed out by its own borrowed handle, so nothing is
    /// copied or stored. Anything else (a list field, a field whose copy is charged, an Int past
    /// 64 bits) goes the general way.
    #[inline]
    fn hot_value_record_field(
        &mut self,
        request: &NativeOperationRequest<'_>,
        runtime: &NativeRuntimeContext,
    ) -> Option<i64> {
        if request.argument_tags != [4] {
            return None;
        }
        let function_index = usize::try_from(request.function_index).ok()?;
        let instruction_index = usize::try_from(request.instruction_index).ok()?;
        let Op::GetField(record_index, field_index) = &runtime
            .artifact
            .functions
            .get(function_index)?
            .code
            .get(instruction_index)?
            .op
        else {
            return None;
        };
        let handle = request.arguments[0];
        let Value::Record(name, fields) =
            self.constant_value(handle).or_else(|| self.value(handle))?
        else {
            return None;
        };
        let definition = runtime.artifact.records.get(*record_index)?;
        if *name != definition.name {
            return None;
        }
        match (fields.get(*field_index)?, request.result_tag) {
            (Value::Int(value), 1) => value.to_i64(),
            (Value::Float64(value), 2) => Some(value.get().to_bits() as i64),
            (Value::Bool(value), 3) => Some(i64::from(*value)),
            (Value::Text(text), 4) => {
                if let Some((index, 0)) = Self::borrowed_parts(handle) {
                    if *field_index + 1 < (1 << NATIVE_BORROWED_FIELD_BITS) {
                        let field = i64::try_from(*field_index + 1).ok()?;
                        return Self::borrowed_handle(index).map(|record| record + field);
                    }
                }
                let text = SharedText::clone(text);
                self.store_value(Value::Text(text))
            }
            // A list of records or results: the native list made once for the interpreter's
            // list (sharing it is not charged, as the interpreter's clone of it is not).
            (Value::List(items), 4) => match &definition.fields.get(*field_index)?.ty {
                Type::List(item) if matches!(**item, Type::Record(_) | Type::Result(_, _)) => {
                    let items = Shared::clone(items);
                    let item = (**item).clone();
                    self.shared_field_list(&items, &item)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// A record literal of a record the arena holds as a value, made from its fields' words
    /// and stored as one: what the general bridge does, without asking which layout the record
    /// has (it has none) for every record made.
    #[inline]
    fn hot_make_value_record(
        &mut self,
        request: &NativeOperationRequest<'_>,
        runtime: &NativeRuntimeContext,
    ) -> Option<i64> {
        if request.result_tag != 4 {
            return None;
        }
        let function_index = usize::try_from(request.function_index).ok()?;
        let instruction_index = usize::try_from(request.instruction_index).ok()?;
        let instruction = runtime
            .artifact
            .functions
            .get(function_index)?
            .code
            .get(instruction_index)?;
        if let Op::MakeMap(count) = instruction.op {
            return self.make_map(request, count, instruction.span, runtime);
        }
        let Op::MakeRecord(record_index, count) = &instruction.op else {
            return None;
        };
        if *count != request.arguments.len() {
            return None;
        }
        let records = &runtime.artifact.records;
        let definition = records.get(*record_index)?;
        if native_record_has_native_layout(definition, records) {
            return None;
        }
        let values = self.decode_bridge_arguments(request.arguments, request.argument_tags)?;
        let charge_bytes = size_of::<Vec<Value>>()
            .saturating_add(values.len().saturating_mul(size_of::<Value>()))
            .saturating_add(definition.name.len());
        self.values.try_reserve(1).ok()?;
        if !self.charge_or_error(charge_bytes, instruction.span) {
            return None;
        }
        self.store_value(Value::Record(definition.name.clone(), Shared::new(values)))
    }

    /// A map literal of `count` entries, a key and a value each. `None`, with nothing charged,
    /// where the interpreter would fail: a key written twice, or a value past the limits.
    fn make_map(
        &mut self,
        request: &NativeOperationRequest<'_>,
        count: usize,
        span: Span,
        runtime: &NativeRuntimeContext,
    ) -> Option<i64> {
        if count.checked_mul(2)? != request.arguments.len()
            || count > runtime.limits.max_collection_items
        {
            return None;
        }
        let mut entries = TextMap::new();
        let mut bytes = TextMap::ACCOUNTED_HEADER_BYTES
            .saturating_add(count.saturating_mul(size_of::<(String, Value)>()));
        for at in 0..count {
            let Value::Text(key) =
                self.bridge_handle_argument(request.arguments, request.argument_tags, at * 2)?
            else {
                return None;
            };
            let key = SharedText::clone(key);
            let value = self.decode_bridge_value(
                request.arguments[at * 2 + 1],
                request.argument_tags[at * 2 + 1],
            )?;
            bytes = bytes
                .saturating_add(key.len())
                .saturating_add(size_of::<String>() + size_of::<Value>() * 2);
            if entries.insert(key, value).is_some() {
                return None;
            }
        }
        let map = Value::Map(Shared::new(entries));
        if guion_vm_core::stored_limit_error(&map, &runtime.limits, span).is_some() {
            return None;
        }
        self.values.try_reserve(1).ok()?;
        if !self.charge(bytes) {
            return None;
        }
        self.store_value(map)
    }

    /// The temporary bits of the text concatenation `request` names (see
    /// `NativeRecordLookup::text_temporary_bits`).
    fn text_temporaries(&self, request: &NativeOperationRequest<'_>) -> u8 {
        let (Ok(function), Ok(instruction)) = (
            usize::try_from(request.function_index),
            usize::try_from(request.instruction_index),
        ) else {
            return 0;
        };
        self.record_lookup.as_ref().map_or(0, |lookup| {
            lookup.text_temporary_bits(function, instruction)
        })
    }

    /// `set s = s + piece` (or `return s + piece`) on a text local machine code owns (see
    /// `native_backend::text_local_owned`): what the interpreter does. When the local's text is
    /// growable and held only by the local, the piece is appended in place and only its bytes
    /// are charged; otherwise the two are copied into new growable text with room for more,
    /// charged as a new text. The local's own entry is reused, so the arena does not grow with
    /// each append. `None`, with nothing changed, leaves the instruction to the interpreter.
    fn append_text_to_local(
        &mut self,
        arguments: &[i64],
        tags: &[i64],
        max_text_bytes: usize,
        temporaries: u8,
        span: Span,
    ) -> Option<i64> {
        let (left, right) = (arguments[0], arguments[1]);
        // The local's entry, when the left handle names one of the arena's values (a constant
        // is not one).
        let own = usize::try_from(left)
            .ok()
            .filter(|handle| *handle >= 1 && *handle <= self.values.len())
            .map(|handle| handle - 1);
        let (total, in_place) = {
            let Value::Text(text) = self.bridge_handle_argument(arguments, tags, 0)? else {
                return None;
            };
            let Value::Text(piece) = self.bridge_handle_argument(arguments, tags, 1)? else {
                return None;
            };
            // `s + s` reads the text twice: the interpreter sees it held twice and copies.
            let in_place = left != right && own.is_some() && text.appends_in_place();
            (text.len().saturating_add(piece.len()), in_place)
        };
        if total > max_text_bytes {
            return None;
        }
        let piece = match self.bridge_handle_argument(arguments, tags, 1)? {
            Value::Text(piece) => SharedText::clone(piece),
            _ => return None,
        };
        if in_place {
            let own = own?;
            // Raised here: the interpreter, handed the text back, would see it held twice and
            // ask for a whole new text instead of the piece.
            if !self.charge_or_error(piece.len(), span) {
                return None;
            }
            let budget = self.budget;
            let Some(Value::Text(text)) = self.values.get_mut(own) else {
                return None;
            };
            // Where the text has the room, nothing grows; near the limit it grows by less
            // than doubling.
            if !SharedText::try_append_fitting(text, &piece)
                && !Self::append_text_sparing(text, &piece, budget)
            {
                return None;
            }
            drop(piece);
            if temporaries & 2 != 0 {
                self.pop_last_value(right);
            }
            return Some(left);
        }
        // Charged before it is made, as the interpreter charges it.
        self.values.try_reserve(1).ok()?;
        if !self.charge(size_of::<String>().saturating_add(total)) {
            return None;
        }
        let text = match self.bridge_handle_argument(arguments, tags, 0)? {
            Value::Text(text) => {
                SharedText::concat(text, &piece, guion_vm_core::TEXT_APPEND_MIN_CAPACITY, true)
            }
            _ => return None,
        };
        drop(piece);
        if temporaries & 2 != 0 {
            self.pop_last_value(right);
        }
        match own.and_then(|own| self.values.get_mut(own)) {
            Some(slot) => {
                *slot = Value::Text(text);
                Some(left)
            }
            None => self.store_value(Value::Text(text)),
        }
    }

    /// Appends to a text that must grow for it, by what the memory held leaves to spare.
    #[inline(never)]
    fn append_text_sparing(text: &mut SharedText, piece: &str, budget: *const Budget) -> bool {
        let spare = || {
            if budget.is_null() {
                usize::MAX
            } else {
                // SAFETY: a non-null budget outlives the native invocation using this arena.
                unsafe { (*budget).growth_spare() }
            }
        };
        SharedText::try_append_sparing(text, piece, &spare)
    }

    /// Drops the value `handle` names when it is the arena's last entry: a temporary that the
    /// instruction consuming it was its only reader. Anything else is left alone.
    fn pop_last_value(&mut self, handle: i64) {
        if usize::try_from(handle).is_ok_and(|handle| handle != 0 && handle == self.values.len()) {
            self.values.pop();
        }
    }

    pub(crate) fn execute_native_operation(
        &mut self,
        request: NativeOperationRequest<'_>,
    ) -> Option<i64> {
        if request.operation == native_backend::NATIVE_BRIDGE_ARRAY {
            return self.execute_array_operation(&request);
        }
        if native_backend::releases_operands(request.operation) {
            let (function, instruction, arguments) = (
                request.function_index,
                request.instruction_index,
                request.arguments,
            );
            let result = self.execute_native_operation_kept(request)?;
            let bits = self.record_lookup.as_ref().map_or(0, |lookup| {
                match (usize::try_from(function), usize::try_from(instruction)) {
                    (Ok(function), Ok(instruction)) => lookup.released_bits(function, instruction),
                    _ => 0,
                }
            });
            if bits != 0 {
                self.release_operands(bits, arguments);
            }
            return Some(result);
        }
        self.execute_native_operation_kept(request)
    }

    /// `execute_native_operation` but for letting go of the operands that end with it.
    fn execute_native_operation_kept(
        &mut self,
        request: NativeOperationRequest<'_>,
    ) -> Option<i64> {
        if request.operation == native_backend::NATIVE_BRIDGE_COLLECTION {
            return self.execute_collection_operation(&request);
        }
        let had_error = self.host_error.is_some();
        if let Some(result) = self.execute_hot_text_operation(&request) {
            return Some(result);
        }
        // A fast path that raised (a record literal past the allocation limit) has done what
        // the general one would.
        if !had_error && self.host_error.is_some() {
            return None;
        }
        self.execute_native_operation_general(request)
    }

    /// An array kernel or `array_set` assignment for machine code: the general path's lookups,
    /// kept out of its large frame, since a loop of small kernels crosses here on every call.
    #[inline(never)]
    fn execute_array_operation(&mut self, request: &NativeOperationRequest<'_>) -> Option<i64> {
        let NativeOperationRequest {
            function_index,
            instruction_index,
            arguments,
            argument_tags,
            result_tag,
            ..
        } = *request;
        if arguments.len() != argument_tags.len() {
            return None;
        }
        let runtime = self.runtime_context.detached()?;
        let function_index = usize::try_from(function_index).ok()?;
        let instruction_index = usize::try_from(instruction_index).ok()?;
        let function = runtime.artifact.functions.get(function_index)?;
        let instruction = function.code.get(instruction_index)?;
        if native_backend::native_bridge_operation(&instruction.op)?
            != native_backend::NATIVE_BRIDGE_ARRAY
        {
            return None;
        }
        match &instruction.op {
            Op::ArraySetLocal(_) => {
                if arguments.len() != 3 || argument_tags[0] != 4 || result_tag != 4 {
                    return None;
                }
                // The holder plan proves the local is the array's only holder, so the
                // interpreter updates it in place and charges nothing.
                let held = self
                    .record_lookup
                    .as_ref()?
                    .array_reuse_bits(function_index, instruction_index)?;
                let at_run_time = held & native_backend::ARRAY_PLAN_AT_RUN_TIME != 0;
                if held & 1 == 0 && !at_run_time {
                    return None;
                }
                let mut array = if !at_run_time {
                    self.take_array_value(arguments[0])?
                } else if self.array_sole_operands & 1 != 0 {
                    self.take_sole_array_value(arguments[0])?
                } else {
                    // Something else holds the array: the interpreter charges a whole copy,
                    // and the update makes it (the view keeps the array for its other names).
                    let shared = self.array_view_value(arguments[0])?;
                    let Value::Array(array) = &shared else {
                        return None;
                    };
                    // Raised here: the interpreter, handed the array on leaving machine code,
                    // would hold it once and charge nothing.
                    let bytes = guion_vm_core::array_allocation(array);
                    if !self.charge_or_error(bytes, instruction.span) {
                        return None;
                    }
                    shared
                };
                let index = self.decode_bridge_value(arguments[1], argument_tags[1])?;
                let value = self.decode_bridge_value(arguments[2], argument_tags[2])?;
                if let Err((code, message)) =
                    guion_vm_core::array::set_local(&mut array, &index, &value)
                {
                    self.host_error = Some(RuntimeError::new(code, message, instruction.span));
                    return None;
                }
                let stored = self.encode_bridge_value(array, 4);
                match stored {
                    Some(handle) => self.mark_array_owned(handle),
                    // The array is gone from its handle, so the instruction cannot run again.
                    None => {
                        self.record_bridge_panic(function_index as i64, instruction_index as i64)
                    }
                }
                stored
            }
            Op::Array(function, element) => {
                let arity = function.arity();
                if arguments.len() != arity {
                    return None;
                }
                let held = self
                    .record_lookup
                    .as_ref()?
                    .array_reuse_bits(function_index, instruction_index)?;
                let mut operands = [Value::Unit, Value::Unit, Value::Unit];
                let mut taken = false;
                let mut counted_at_run_time = false;
                let mut taken_handles = [None; 3];
                let mut release_after = [None; 3];
                for (slot, operand) in operands.iter_mut().enumerate().take(arity) {
                    *operand = if argument_tags[slot] != 4 {
                        self.decode_bridge_value(arguments[slot], argument_tags[slot])?
                    } else if held & (native_backend::ARRAY_PLAN_AT_RUN_TIME << slot) != 0 {
                        // The holders were counted at run time. Any error is raised here: the
                        // interpreter, handed the operands on leaving machine code, would count
                        // their holders differently.
                        counted_at_run_time = true;
                        if self.array_sole_operands & (1 << slot) != 0 {
                            taken = true;
                            taken_handles[slot] = Some(arguments[slot]);
                            self.take_sole_array_value(arguments[slot])?
                        } else {
                            self.array_view_value(arguments[slot])?
                        }
                    } else if held & (1 << slot) != 0
                        && crate::native_backend::array_reuse_operands(*function).contains(&slot)
                    {
                        // The interpreter finds this array held once, so its kernel may
                        // overwrite it; the handle is dead after this instruction, so the
                        // arena lets go of its hold on the value.
                        taken = true;
                        taken_handles[slot] = Some(arguments[slot]);
                        self.take_array_value(arguments[slot])?
                    } else if held & (1 << slot) != 0 {
                        // The kernel only reads this last use of a temporary. It stays in
                        // the arena until the instruction has succeeded, so that leaving
                        // machine code (a result that does not fit a handle) can replay it,
                        // and is let go of then.
                        release_after[slot] = Some(arguments[slot]);
                        match self.array_view_value(arguments[slot]) {
                            Some(array) => array,
                            None => {
                                self.decode_bridge_value(arguments[slot], argument_tags[slot])?
                            }
                        }
                    } else if let Some(array) = self.array_view_value(arguments[slot]) {
                        // An array a kernel made: read from its view before any other kind of
                        // handle is looked for.
                        array
                    } else if let Some((list, _)) = self.decode_bridge_list(arguments[slot]) {
                        // A shape, the items of `array_from_list`, the parts of `array_concat`.
                        list
                    } else {
                        self.decode_bridge_value(arguments[slot], argument_tags[slot])?
                    };
                }
                // The charge is taken straight from the budget, as the interpreter does, and
                // counted so a replay in the interpreter can give it back.
                // The kernel charges only through `charge` and gives back only through
                // `release`, so the two count what it charged without a tally.
                let budget: &guion_vm_core::Budget = &runtime.budget;
                let span = instruction.span;
                let mut limit_message = None;
                let counted = std::cell::Cell::new(0_i64);
                let mut charge = |bytes: usize| {
                    if budget.allocate(bytes) {
                        counted.set(counted.get().saturating_add(bytes as i64));
                        Ok(())
                    } else {
                        limit_message = Some(
                            guion_vm_core::allocation_limit_error(budget, bytes, span).message,
                        );
                        Err(("R_ALLOCATION_LIMIT", String::new()))
                    }
                };
                let mut release = |bytes: usize| {
                    budget.refund_allocation(bytes);
                    counted.set(counted.get().saturating_sub(bytes as i64));
                };
                let outcome = guion_vm_core::array::apply(
                    *function,
                    *element,
                    &mut operands[..arity],
                    &mut charge,
                    &mut release,
                );
                let charged = usize::try_from(counted.get()).unwrap_or(0);
                if let Err((code, message)) = &outcome {
                    // A kernel that overwrites an operand it was handed cannot be run again, and
                    // one that ran out of allocation budget must not be: the interpreter holds
                    // the operand differently once machine code has been left, so the same
                    // instruction run again may find it unshared and charge nothing. Either
                    // way the error is raised here, as the interpreter raises it.
                    if taken || counted_at_run_time || *code == "R_ALLOCATION_LIMIT" {
                        self.charged_bytes = self.charged_bytes.saturating_add(charged);
                        let message = limit_message.unwrap_or_else(|| message.clone());
                        self.host_error = Some(RuntimeError::new(*code, message, span));
                        return None;
                    }
                    // Any other error (an index outside the array) leaves machine code, and the
                    // interpreter runs the same instruction and raises it. What the kernel
                    // charged before it failed goes back first, since the interpreter charges it
                    // again.
                    budget.refund_allocation(charged);
                    return None;
                }
                let value = outcome.ok()?;
                if !matches!(value, Value::Array(_)) {
                    if let Some(error) =
                        guion_vm_core::value_limit_error(&value, &runtime.limits, span)
                    {
                        if taken {
                            self.charged_bytes = self.charged_bytes.saturating_add(charged);
                            self.host_error = Some(error);
                        } else {
                            budget.refund_allocation(charged);
                        }
                        return None;
                    }
                }
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
                let array_result = matches!(value, Value::Array(_));
                let stored = match &value {
                    Value::List(_) | Value::Float64List(_) => {
                        let item = match function.signature(*element).1 {
                            guion_model::Type::List(item) => Some(*item),
                            _ => None,
                        };
                        item.filter(|_| result_tag == 4)
                            .and_then(|item| self.store_native_list_owned(&value, &item))
                    }
                    // An array result goes into the view of an operand that dies here, when
                    // there is one, instead of a new view: the kernel's loop then allocates no
                    // view and leaves none for the next safepoint to free.
                    Value::Array(_) if result_tag == 4 => {
                        let spare = taken_handles
                            .iter()
                            .chain(release_after.iter())
                            .flatten()
                            .copied()
                            .next();
                        match spare {
                            Some(handle) => {
                                for released in release_after.iter_mut() {
                                    if *released == Some(handle) {
                                        *released = None;
                                    }
                                }
                                self.refill_array_view(handle, value)
                            }
                            None => self.encode_bridge_value(value, result_tag),
                        }
                    }
                    _ => self.encode_bridge_value(value, result_tag),
                };
                if let Some(handle) = stored {
                    for handle in release_after.into_iter().flatten() {
                        let _ = self.take_array_value(handle);
                        self.array_views.pop_if_last(handle);
                    }
                    if array_result {
                        self.mark_array_owned(handle);
                    }
                }
                if stored.is_none() && taken {
                    // An operand is gone from its handle, so the instruction cannot run again.
                    self.record_bridge_panic(function_index as i64, instruction_index as i64);
                }
                stored
            }
            _ => None,
        }
    }

    #[inline(never)]
    /// The microseconds of an `Instant` argument, whether it crossed as an arena handle or as the
    /// descriptor of a native-layout record.
    fn native_instant_argument(
        &self,
        arguments: &[i64],
        argument_tags: &[i64],
        slot: usize,
    ) -> Option<i64> {
        if argument_tags.get(slot) != Some(&4) {
            return None;
        }
        if let Some(Value::Record(name, fields)) =
            self.bridge_handle_argument(arguments, argument_tags, slot)
        {
            if name != "Instant" || fields.len() != 1 {
                return None;
            }
            let Value::Int(microseconds) = &fields[0] else {
                return None;
            };
            return microseconds.to_i64();
        }
        let address = usize::try_from(arguments[slot]).ok()?;
        if address == 0 {
            return None;
        }
        // Native-layout Instant records are passed as stable descriptors owned by the active
        // JIT invocation. Other representations use arena handles, decoded above.
        let record = unsafe { (address as *const NativeRecord).as_ref()? };
        if record.len != 1 || record.fields.is_null() {
            return None;
        }
        Some(unsafe { *record.fields })
    }

    fn execute_native_operation_general(
        &mut self,
        request: NativeOperationRequest<'_>,
    ) -> Option<i64> {
        let NativeOperationRequest {
            operation,
            function_index,
            instruction_index,
            depth,
            arguments,
            argument_tags,
            result_tag,
        } = request;
        if arguments.len() != argument_tags.len() {
            return None;
        }
        // The context is set once per entry by `attach_runtime_context` and cleared only when
        // the arena is reset, neither of which happens while an operation runs; it is read
        // through the slot's pointer, so the `&mut self` calls below do not overlap a borrow of
        // the field, and no `Arc` is cloned per operation.
        let runtime = self.runtime_context.detached()?;
        let function_index = usize::try_from(function_index).ok()?;
        let instruction_index = usize::try_from(instruction_index).ok()?;
        let function = runtime.artifact.functions.get(function_index)?;
        let instruction = function.code.get(instruction_index)?;
        if native_backend::native_bridge_operation(&instruction.op)? != operation {
            return None;
        }
        let value = match &instruction.op {
            Op::Show(_) | Op::Format(_) => {
                if guion_vm_core::show_arity(&instruction.op) != Some(arguments.len())
                    || result_tag != 4
                {
                    return None;
                }
                let operands = arguments
                    .iter()
                    .zip(argument_tags)
                    .map(|(argument, tag)| self.decode_bridge_value(*argument, *tag))
                    .collect::<Option<Vec<_>>>()?;
                let before = runtime.budget.allocation.remaining();
                let outcome = guion_vm_core::apply_show(
                    &instruction.op,
                    &operands,
                    &runtime.limits,
                    runtime.budget.as_ref(),
                    instruction.span,
                );
                let after = runtime.budget.allocation.remaining();
                self.charged_bytes = self
                    .charged_bytes
                    .saturating_add(before.saturating_sub(after));
                // An error leaves machine code, and the interpreter raises it.
                return self.encode_bridge_value(outcome.ok()?, result_tag);
            }
            Op::List(function) => {
                let function = *function;
                if arguments.len() != function.arity()
                    || !native_backend::native_list_function(function)
                {
                    return None;
                }
                if function == guion_model::ListFunction::Slice {
                    if let Some(result) =
                        self.slice_record_list(arguments, argument_tags, runtime, result_tag)
                    {
                        return result;
                    }
                }
                if function == guion_model::ListFunction::Concat {
                    if let Some(result) =
                        self.concat_record_lists(arguments, argument_tags, runtime, result_tag)
                    {
                        return result;
                    }
                }
                // The element kind of the result is the kind of the first list operand, found
                // from the descriptor that handle points at; `list_range` makes `Int`s.
                let mut kind = guion_model::Type::Int;
                let mut operands = Vec::with_capacity(arguments.len());
                for (slot, argument) in arguments.iter().enumerate() {
                    let operand = if argument_tags[slot] == 4
                        && !matches!(
                            (function, slot),
                            (guion_model::ListFunction::Contains, 1)
                                | (guion_model::ListFunction::IndexOf, 1)
                                | (guion_model::ListFunction::Count, 1)
                        ) {
                        let (value, item) = self.decode_bridge_list(*argument)?;
                        if slot == 0 {
                            kind = item;
                        }
                        value
                    } else {
                        self.decode_bridge_value(*argument, argument_tags[slot])?
                    };
                    operands.push(operand);
                }
                // The charge is taken straight from the budget, as the interpreter does, and
                // counted so a replay in the interpreter can give it back.
                let tally = runtime.budget.begin_tally();
                let outcome = guion_vm_core::apply_list_function(
                    function,
                    operands,
                    &runtime.limits,
                    runtime.budget.as_ref(),
                    guion_model::Span::default(),
                );
                let charged = tally.charged();
                drop(tally);
                // Any error (an index outside the list, a limit) leaves machine code, and the
                // interpreter runs the same instruction and raises it; what the function charged
                // before it failed goes back first, since the interpreter charges it again.
                if outcome.is_err() {
                    runtime.budget.refund_allocation(charged);
                    return None;
                }
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
                let value = outcome.ok()?;
                return match value {
                    Value::List(_) | Value::Float64List(_) => {
                        let item = match function {
                            guion_model::ListFunction::Range
                            | guion_model::ListFunction::RangeStep => guion_model::Type::Int,
                            _ => kind,
                        };
                        if result_tag != 4 {
                            return None;
                        }
                        self.store_native_list_owned(&value, &item)
                    }
                    value => self.encode_bridge_value(value, result_tag),
                };
            }
            Op::Index => {
                if arguments.len() != 2 || argument_tags != [4, 4] {
                    return None;
                }
                let Value::Map(map) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let value = map.get_text(key)?.clone();
                if !self.charge(cloned_value_allocation(&value)) {
                    return None;
                }
                return self.encode_bridge_value(value, result_tag);
            }
            Op::MapSet => {
                if arguments.len() != native_backend::MAP_SET_ARGUMENTS
                    || argument_tags[0] != 4
                    || argument_tags[1] != 4
                    || (!matches!(argument_tags[2], 1..=4)
                        && native_backend::native_list_bridge_type(argument_tags[2]).is_none()
                        && native_backend::native_record_bridge_index(argument_tags[2]).is_none())
                    || argument_tags[3] != 1
                    || argument_tags[4] != 4
                    || argument_tags[5] != 4
                    || result_tag != 4
                {
                    return None;
                }
                if !matches!(
                    self.bridge_handle_argument(arguments, argument_tags, 0)?,
                    Value::Map(_)
                ) {
                    return None;
                }
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let key = SharedText::clone(key);
                let value = if let Some(record_index) =
                    native_backend::native_record_bridge_index(argument_tags[2])
                {
                    let record = runtime.artifact.records.get(record_index)?;
                    if !native_record_has_native_layout(record, &runtime.artifact.records) {
                        return None;
                    }
                    self.materialize_native_record_pointer(arguments[2], record_index)?
                } else if let Some(ty) = native_backend::native_list_bridge_type(argument_tags[2]) {
                    self.materialize_native_typed(arguments[2], &interned_type(ty)?)?
                } else if argument_tags[2] == 4 {
                    self.bridge_handle_argument(arguments, argument_tags, 2)?
                        .clone()
                } else {
                    self.decode_bridge_value(arguments[2], argument_tags[2])?
                };
                self.count_value_update()?;
                let map_handle = arguments[0];
                let Some(sole) = self.value_is_sole(map_handle, arguments[3]) else {
                    self.decline_persists = true;
                    return None;
                };
                // The map is an entry of another that is about to be given it back: the
                // interpreter changes it in both when nothing else holds either.
                let mut entry = None;
                let mut sole = sole;
                let parent = arguments[4];
                if sole && parent != 0 {
                    let Value::Text(name) =
                        self.bridge_handle_argument(arguments, argument_tags, 5)?
                    else {
                        return None;
                    };
                    let name = SharedText::clone(name);
                    let parent_held = if arguments[3] & crate::native_rows::VALUE_PARENT_HELD == 0 {
                        arguments[3]
                            & (crate::native_rows::VALUE_MAY_BE_HELD
                                | crate::native_rows::VALUE_MAY_BE_CONSTANT)
                    } else {
                        crate::native_rows::VALUE_HELD
                    };
                    if self.sole_entry(map_handle, parent, &name)
                        && self.value_is_sole(parent, parent_held) == Some(true)
                    {
                        entry = Some((parent, name));
                    } else if self.container_holds(parent, map_handle) {
                        sole = false;
                    }
                }
                let place = map_handle
                    .checked_sub(1)
                    .and_then(|index| usize::try_from(index).ok());
                // Another value under a key the map has: one lookup, and nothing to charge.
                if sole
                    && entry.is_none()
                    && key.len() <= runtime.limits.max_text_bytes
                    && guion_vm_core::stored_limit_error(&value, &runtime.limits, instruction.span)
                        .is_none()
                {
                    if let Some(existing) = place
                        .and_then(|place| self.sole_map_mut(place))
                        .and_then(|map| map.get_text_mut(&key))
                    {
                        *existing = value;
                        return Some(map_handle);
                    }
                }
                let (contains_key, map_len, clone_allocation) = {
                    let Value::Map(map) =
                        self.bridge_handle_argument(arguments, argument_tags, 0)?
                    else {
                        return None;
                    };
                    let contains_key = map.contains_text(&key);
                    let clone_allocation = if sole {
                        if contains_key {
                            0
                        } else {
                            size_of::<(String, Value)>().saturating_add(key.len())
                        }
                    } else {
                        map_clone_allocation(map, Some(&key), &value)
                    };
                    (contains_key, map.len(), clone_allocation)
                };
                if !contains_key && map_len >= runtime.limits.max_collection_items {
                    return None;
                }
                if key.len() > runtime.limits.max_text_bytes
                    || guion_vm_core::stored_limit_error(&value, &runtime.limits, instruction.span)
                        .is_some()
                    || !self.charge(clone_allocation)
                {
                    return None;
                }
                if let Some((parent, name)) = entry {
                    self.set_in_entry(map_handle, parent, &name, &key, value)?;
                    return Some(map_handle);
                }
                let sole_map = place
                    .filter(|_| sole)
                    .and_then(|place| self.sole_map_mut(place));
                if let Some(values) = sole_map {
                    if let Some(existing) = values.get_mut(&key) {
                        *existing = value;
                    } else {
                        values.insert(key, value);
                    }
                    return Some(map_handle);
                }
                let Value::Map(map) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let mut updated = map.as_ref().clone();
                if let Some(existing) = updated.get_text_mut(&key) {
                    *existing = value;
                } else {
                    updated.insert(key, value);
                }
                return self.store_value(Value::Map(Shared::new(updated)));
            }
            Op::JsonSetLocal(_) => {
                if arguments.len() != 4 || argument_tags != [4, 4, 4, 3] || result_tag != 4 {
                    return None;
                }
                let profile = runtime.budget.runtime_profile.clone();
                let host_started = profile.as_ref().map(|_| Instant::now());
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let key = key.to_string();
                let Value::Json(value) =
                    self.bridge_handle_argument(arguments, argument_tags, 2)?
                else {
                    return None;
                };
                let value = Shared::clone(value);
                if key.len() > runtime.limits.max_text_bytes {
                    return None;
                }

                let object_handle = arguments[0];
                let object_index = object_handle
                    .checked_sub(1)
                    .and_then(|index| usize::try_from(index).ok())
                    .filter(|index| self.values.get(*index).is_some());
                let unique_target = arguments[3] != 0 && object_index.is_some();
                let (field_count, contains_key, copied_bytes, shared) = {
                    let Value::Json(object) =
                        self.bridge_handle_argument(arguments, argument_tags, 0)?
                    else {
                        return None;
                    };
                    let fields = object.as_object()?;
                    let copied_bytes = if unique_target {
                        shared_json_set_local_allocation(object, &key)
                    } else {
                        // Native locals carry arena handles, so aliases do not
                        // increment the reference count as VM locals do. Add one
                        // logical reference while estimating the COW charge.
                        let aliased = Shared::clone(object);
                        shared_json_set_local_allocation(&aliased, &key)
                    };
                    let shared = !unique_target
                        || Shared::strong_count(object) > 1
                        || matches!(
                            object.as_ref(),
                            SharedJson::Object(values) if Shared::strong_count(values) > 1
                        );
                    (
                        fields.len(),
                        fields.contains_key(key.as_str()),
                        copied_bytes,
                        shared,
                    )
                };
                if !contains_key && field_count >= runtime.limits.max_collection_items {
                    return None;
                }
                if !self.charge(copied_bytes) {
                    return None;
                }

                let updated_handle = if unique_target {
                    let index = object_index?;
                    let Value::Json(object) = self.values.get_mut(index)? else {
                        return None;
                    };
                    Shared::make_mut(object)
                        .as_object_mut()?
                        .insert(guion_model::SharedText::from(key.as_str()), value);
                    object_handle
                } else {
                    let Value::Json(mut object) = self
                        .bridge_handle_argument(arguments, argument_tags, 0)?
                        .clone()
                    else {
                        return None;
                    };
                    Shared::make_mut(&mut object)
                        .as_object_mut()?
                        .insert(guion_model::SharedText::from(key.as_str()), value);
                    self.store_value(Value::Json(object))?
                };

                if let Some(error) = self
                    .bridge_handle_argument(&[updated_handle], &[4], 0)
                    .and_then(|updated| {
                        guion_vm_core::value_limit_error(updated, &runtime.limits, instruction.span)
                    })
                {
                    self.host_error = Some(error);
                    record_native_host_operation(
                        profile.as_ref(),
                        host_started,
                        opcode_profile_name(&instruction.op),
                    );
                    return None;
                }
                if let Some(profile) = &profile {
                    profile.record_json_set(if shared { copied_bytes } else { 0 });
                }
                record_native_host_operation(
                    profile.as_ref(),
                    host_started,
                    opcode_profile_name(&instruction.op),
                );
                return Some(updated_handle);
            }
            Op::JsonPushLocal(_) => {
                if arguments.len() != 3 || argument_tags != [4, 4, 3] || result_tag != 4 {
                    return None;
                }
                let profile = runtime.budget.runtime_profile.clone();
                let host_started = profile.as_ref().map(|_| Instant::now());
                let Value::Json(value) =
                    self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let value = Shared::clone(value);

                let array_handle = arguments[0];
                let array_index = array_handle
                    .checked_sub(1)
                    .and_then(|index| usize::try_from(index).ok())
                    .filter(|index| self.values.get(*index).is_some());
                let unique_target = arguments[2] != 0 && array_index.is_some();
                let (array_len, copied_bytes) = {
                    let Value::Json(array) =
                        self.bridge_handle_argument(arguments, argument_tags, 0)?
                    else {
                        return None;
                    };
                    let items = array.as_array()?;
                    let copied_bytes = if unique_target {
                        shared_json_push_local_allocation(array)
                    } else {
                        // Arena handles do not increase reference counts for aliases
                        // held in native locals. Model the VM's shared local.
                        let aliased = Shared::clone(array);
                        shared_json_push_local_allocation(&aliased)
                    };
                    (items.len(), copied_bytes)
                };
                if array_len >= runtime.limits.max_collection_items {
                    return None;
                }
                if !self.charge(copied_bytes) {
                    return None;
                }

                let updated_handle = if unique_target {
                    let index = array_index?;
                    let Value::Json(array) = self.values.get_mut(index)? else {
                        return None;
                    };
                    Shared::make_mut(array).as_array_mut()?.push(value);
                    array_handle
                } else {
                    let Value::Json(mut array) = self
                        .bridge_handle_argument(arguments, argument_tags, 0)?
                        .clone()
                    else {
                        return None;
                    };
                    Shared::make_mut(&mut array).as_array_mut()?.push(value);
                    self.store_value(Value::Json(array))?
                };

                if let Some(error) = self
                    .bridge_handle_argument(&[updated_handle], &[4], 0)
                    .and_then(|updated| {
                        guion_vm_core::value_limit_error(updated, &runtime.limits, instruction.span)
                    })
                {
                    self.host_error = Some(error);
                    record_native_host_operation(
                        profile.as_ref(),
                        host_started,
                        opcode_profile_name(&instruction.op),
                    );
                    return None;
                }
                record_native_host_operation(
                    profile.as_ref(),
                    host_started,
                    opcode_profile_name(&instruction.op),
                );
                return Some(updated_handle);
            }
            Op::JsonInt => {
                if arguments.len() != 1 || argument_tags != [1] || result_tag != 4 {
                    return None;
                }
                let integer = BigInt::from_i64(arguments[0]);
                if integer.digit_count() > runtime.limits.max_integer_digits {
                    return None;
                }
                let parsed =
                    guion_json::from_str::<guion_json::Value>(&integer.to_string()).ok()?;
                let value = match self.finish_json_charged(parsed, runtime, instruction.span) {
                    Ok(value) => value,
                    Err(error) => {
                        self.host_error = Some(error);
                        return None;
                    }
                };
                return self.store_value(value);
            }
            Op::MapHas => {
                if arguments.len() != 2 || argument_tags != [4, 4] || result_tag != 3 {
                    return None;
                }
                let Value::Map(map) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                return Some(i64::from(map.contains_text(key)));
            }
            Op::JsonText => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                if text.len() > runtime.limits.max_text_bytes {
                    return None;
                }
                let value = match self.finish_json_charged(
                    guion_json::Value::String(text.to_string()),
                    runtime,
                    instruction.span,
                ) {
                    Ok(value) => value,
                    Err(error) => {
                        self.host_error = Some(error);
                        return None;
                    }
                };
                return self.store_value(value);
            }
            Op::JsonObject => {
                if !arguments.is_empty() || result_tag != 4 {
                    return None;
                }
                let value = match self.finish_json_charged(
                    guion_json::Value::Object(guion_json::Map::new()),
                    runtime,
                    instruction.span,
                ) {
                    Ok(value) => value,
                    Err(error) => {
                        self.host_error = Some(error);
                        return None;
                    }
                };
                return self.store_value(value);
            }
            // Text concatenation is made by `execute_hot_text_operation` alone, and one it
            // declines is the interpreter's.
            Op::Add => return None,
            Op::Equal | Op::NotEqual => {
                if arguments.len() != 2 || argument_tags[0] != argument_tags[1] || result_tag != 3 {
                    return None;
                }
                // Records go by the interpreter's own equality, on the values both handles
                // stand for; text compares in place.
                let equal = if argument_tags == [4, 4] {
                    match (
                        self.bridge_handle_argument(arguments, argument_tags, 0)?,
                        self.bridge_handle_argument(arguments, argument_tags, 1)?,
                    ) {
                        (Value::Text(left), Value::Text(right)) => left == right,
                        (left @ Value::Record(_, _), right @ Value::Record(_, _)) => left == right,
                        _ => return None,
                    }
                } else {
                    let values = self.decode_bridge_arguments(arguments, argument_tags)?;
                    matches!(values.as_slice(), [left @ Value::Record(_, _), right] if left == right)
                };
                return Some(i64::from(if matches!(&instruction.op, Op::Equal) {
                    equal
                } else {
                    !equal
                }));
            }
            Op::PrintErr => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let text = text.clone();
                let output_bytes = text.len().saturating_add(1);
                let instance = unsafe { &mut *runtime.instance };
                // Held with the stdout prints until the function completes: a native function that
                // falls back to the VM is replayed from its start, and what it already wrote could
                // not be taken back.
                if instance
                    .program_output_bytes()
                    .saturating_add(self.pending_output.len())
                    .saturating_add(self.pending_stderr_bytes)
                    .saturating_add(output_bytes)
                    > self.output_limit_bytes
                    || !self.charge(output_bytes)
                {
                    return None;
                }
                let mut rendered = String::with_capacity(output_bytes);
                rendered.push_str(&text);
                rendered.push('\n');
                self.pending_stderr_bytes = self.pending_stderr_bytes.saturating_add(output_bytes);
                self.pending_stderr
                    .push((self.pending_output.len(), rendered, instruction.span));
                if !self.flush_if_due() {
                    return None;
                }
                return Some(0);
            }
            Op::Args => {
                if result_tag != 4 || !arguments.is_empty() {
                    return None;
                }
                let instance = unsafe { &*runtime.instance };
                return self.store_native_arguments(
                    &instance.policy.arguments,
                    instance.policy.max_text_bytes,
                );
            }
            Op::MakeTypedMap(_) => {
                if !arguments.is_empty() || result_tag != 4 {
                    return None;
                }
                let allocation = TextMap::ACCOUNTED_HEADER_BYTES;
                if !self.charge(allocation) {
                    return None;
                }
                return self.store_value(Value::Map(Shared::new(TextMap::new())));
            }
            Op::MapKeys => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Map(map) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let mut keys = Vec::new();
                keys.try_reserve_exact(map.len()).ok()?;
                keys.extend(map.keys().cloned());
                return self.store_native_text_list(keys);
            }
            Op::TextChars => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let character_count = text.char_count();
                if character_count > self.max_collection_items {
                    return None;
                }
                let mut characters = Vec::new();
                characters.try_reserve_exact(character_count).ok()?;
                characters.extend(text.chars().map(guion_vm_core::shared_text_scalar));
                return self.store_native_text_list(characters);
            }
            Op::TextSlice => {
                if arguments.len() != 3 || argument_tags != [4, 1, 1] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let text = SharedText::clone(text);
                let start = usize::try_from(arguments[1]).ok()?;
                let end = usize::try_from(arguments[2]).ok()?;
                if start > end {
                    return None;
                }

                let mut scalar_index = 0;
                let mut byte_start = (start == 0).then_some(0);
                let mut byte_end = (end == 0).then_some(0);
                let mut reached_end = false;
                for (byte_index, _) in text.char_indices() {
                    if scalar_index == start {
                        byte_start = Some(byte_index);
                    }
                    if scalar_index == end {
                        byte_end = Some(byte_index);
                        reached_end = true;
                        break;
                    }
                    scalar_index += 1;
                }
                if byte_start.is_none() && start == scalar_index {
                    byte_start = Some(text.len());
                }
                if byte_end.is_none() && end == scalar_index {
                    byte_end = Some(text.len());
                }
                if end > scalar_index {
                    return None;
                }
                let byte_start = byte_start?;
                let byte_end = byte_end?;

                self.values.try_reserve(1).ok()?;
                let value = if start == 0 && !reached_end {
                    Value::Text(text)
                } else {
                    let sliced = SharedText::from(&text[byte_start..byte_end]);
                    if !self.charge(size_of::<String>().saturating_add(sliced.len())) {
                        return None;
                    }
                    Value::Text(sliced)
                };
                return self.store_value(value);
            }
            Op::Length => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 1 {
                    return None;
                }
                return match self.bridge_handle_argument(arguments, argument_tags, 0)? {
                    Value::Text(text) => i64::try_from(text.char_count()).ok(),
                    Value::Bytes(bytes) => i64::try_from(bytes.len()).ok(),
                    _ => None,
                };
            }
            Op::TextFind => {
                if arguments.len() != 3 || argument_tags != [4, 4, 1] || result_tag != 1 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(needle) =
                    self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let from = usize::try_from(arguments[2]).ok()?;
                // A start past the end replays in the VM, which reports R_INDEX_BOUNDS.
                return match guion_vm_core::text_find_scalar(text, needle, from)? {
                    Some(index) => i64::try_from(index).ok(),
                    None => Some(-1),
                };
            }
            Op::TextSplit => {
                if arguments.len() != 2 || argument_tags != [4, 4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(delimiter) =
                    self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let fields: Vec<SharedText> = if delimiter.is_empty() {
                    vec![SharedText::clone(text)]
                } else {
                    let offsets = guion_vm_core::text_match_offsets(
                        text,
                        delimiter,
                        self.max_collection_items.saturating_sub(1),
                    )?;
                    let mut fields = Vec::with_capacity(offsets.len() + 1);
                    let mut start = 0;
                    for offset in offsets {
                        fields.push(SharedText::from(&text[start..offset]));
                        start = offset + delimiter.len();
                    }
                    fields.push(SharedText::from(&text[start..]));
                    fields
                };
                return self.store_native_text_list(fields);
            }
            Op::TextReplace => {
                if arguments.len() != 3 || argument_tags != [4, 4, 4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(needle) =
                    self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let Value::Text(replacement) =
                    self.bridge_handle_argument(arguments, argument_tags, 2)?
                else {
                    return None;
                };
                let count = if needle.is_empty() {
                    0
                } else {
                    guion_vm_core::text_match_count(text, needle)
                };
                let value = if count == 0 {
                    Value::Text(SharedText::clone(text))
                } else {
                    let total = (text.len() - count * needle.len())
                        .saturating_add(count.saturating_mul(replacement.len()));
                    if total > runtime.limits.max_text_bytes {
                        return None;
                    }
                    let replaced =
                        guion_vm_core::text_replace_all(text, needle, replacement, total);
                    if !self.charge(total) {
                        return None;
                    }
                    Value::Text(replaced)
                };
                self.values.try_reserve(1).ok()?;
                return self.store_value(value);
            }
            Op::NumberToText => {
                // An Int that fits a word; the same digits, and the same charge, as the
                // interpreter's conversion.
                if arguments.len() != 1 || !matches!(argument_tags, [1] | [2]) || result_tag != 4 {
                    return None;
                }
                let text = if argument_tags[0] == 2 {
                    // A Float64 shows as the shortest text that reads back as the same number,
                    // as `print` and the interpreter's conversion write it.
                    SharedText::from(
                        guion_vm_core::float_to_text(f64::from_bits(arguments[0] as u64)).as_str(),
                    )
                } else {
                    SharedText::from(arguments[0].to_string().as_str())
                };
                if !self.charge(size_of::<String>().saturating_add(text.len())) {
                    return None;
                }
                self.values.try_reserve(1).ok()?;
                return self.store_value(Value::Text(text));
            }
            Op::TextLower | Op::TextUpper => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let output = if matches!(instruction.op, Op::TextUpper) {
                    guion_unicode::case::to_upper(text, "")
                } else {
                    guion_unicode::case::to_lower(text, "")
                };
                // Over the text limit is an error the interpreter raises when it runs the same
                // instruction.
                if output.len() > runtime.limits.max_text_bytes || !self.charge(output.len()) {
                    return None;
                }
                self.values.try_reserve(1).ok()?;
                return self.store_value(Value::Text(output.into()));
            }
            Op::TextTrim => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let trimmed = text.trim();
                let value = if trimmed.len() == text.len() {
                    Value::Text(SharedText::clone(text))
                } else {
                    let trimmed = SharedText::from(trimmed);
                    if !self.charge(size_of::<String>().saturating_add(trimmed.len())) {
                        return None;
                    }
                    Value::Text(trimmed)
                };
                self.values.try_reserve(1).ok()?;
                return self.store_value(value);
            }
            Op::TextJoin => {
                if arguments.len() != 2 || argument_tags != [4, 4] || result_tag != 4 {
                    return None;
                }
                let Value::List(values) = self.materialize_native_value(arguments[0])? else {
                    return None;
                };
                let Value::Text(delimiter) =
                    self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let joined = guion_vm_core::text_join_checked(
                    &values,
                    delimiter,
                    runtime.limits.max_collection_items,
                    runtime.limits.max_text_bytes,
                )?;
                if !self.charge(joined.len()) {
                    return None;
                }
                return self.store_value(Value::Text(SharedText::from(joined)));
            }
            Op::JsonGet => {
                if arguments.len() != 2 || argument_tags != [4, 4] || result_tag != 4 {
                    return None;
                }
                let Value::Json(document) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                let value = document.as_object()?.get(key.as_ref())?.clone();
                return self.store_value(Value::Json(value));
            }
            Op::JsonStringify => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Json(value) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let text = guion_json::to_string(value.as_ref()).ok()?;
                if text.len() > runtime.limits.max_text_bytes {
                    return None;
                }
                let allocation = size_of::<String>().saturating_add(text.len());
                if !self.charge(allocation) {
                    return None;
                }
                return self.store_value(Value::Text(text.into()));
            }
            Op::JsonParse | Op::JsonTryGet | Op::JsonTryText | Op::JsonTryInt => {
                return self.execute_native_json_operation(NativeJsonOperationRequest {
                    operation,
                    arguments,
                    argument_tags,
                    result_tag,
                    span: instruction.span,
                    operation_name: opcode_profile_name(&instruction.op),
                    runtime,
                });
            }
            Op::FileNextLine => {
                return self.execute_native_file_next_line(
                    arguments,
                    argument_tags,
                    result_tag,
                    instruction.span,
                    opcode_profile_name(&instruction.op),
                    runtime,
                );
            }
            Op::FileOpenLines => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let profile = runtime.budget.runtime_profile.clone();
                let host_started = profile.as_ref().map(|_| Instant::now());
                let Value::Text(path) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let path = path.to_string();
                self.values.try_reserve(1).ok()?;
                self.ensure_tagged_capacity_for(1)?;
                let instance = unsafe { runtime.instance.as_mut()? };
                let resolved =
                    match host_file_path(&instance.policy, &path, false, instruction.span) {
                        Ok(resolved) => resolved,
                        Err(error) => {
                            let value =
                                self.encode_bridge_value(file_error_result(error), result_tag);
                            record_native_host_operation(
                                profile.as_ref(),
                                host_started,
                                opcode_profile_name(&instruction.op),
                            );
                            return value;
                        }
                    };
                let effect = instance.begin_effect(EffectKind::FileRead, path.as_str());
                let result = match instance.readers.open_lines(resolved) {
                    Ok(handle) => {
                        instance.finish_effect(effect, EffectOutcome::Returned);
                        let (owner, id) = handle.parts();
                        Value::ResultOk(Box::new(Value::NativeResource(Shared::new(
                            NativeResourceValue::new("FileReader", owner, id),
                        ))))
                    }
                    Err(error) => {
                        instance.finish_effect(effect, EffectOutcome::ReturnedError);
                        let code = match error.kind {
                            stdlib_data::ReaderErrorKind::InvalidUtf8 => "R_FILE_UTF8",
                            stdlib_data::ReaderErrorKind::Limit => "R_FILE_LIMIT",
                            stdlib_data::ReaderErrorKind::ForeignOwner => "R_RESOURCE_OWNER",
                            stdlib_data::ReaderErrorKind::Closed => "R_RESOURCE_CLOSED",
                            stdlib_data::ReaderErrorKind::Stale => "R_RESOURCE_STALE",
                            stdlib_data::ReaderErrorKind::Mode => "R_RESOURCE_MODE",
                            stdlib_data::ReaderErrorKind::Io => "R_FILE_READ",
                            stdlib_data::ReaderErrorKind::Exists => "R_FILE_EXISTS",
                        };
                        file_error_result(RuntimeError::new(code, error.message, instruction.span))
                    }
                };
                let value = self.encode_bridge_value(result, result_tag);
                record_native_host_operation(
                    profile.as_ref(),
                    host_started,
                    opcode_profile_name(&instruction.op),
                );
                return value;
            }
            Op::FileClose => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let profile = runtime.budget.runtime_profile.clone();
                let host_started = profile.as_ref().map(|_| Instant::now());
                let value = self.bridge_handle_argument(arguments, argument_tags, 0)?;
                let handle = match runtime_reader_handle(value, instruction.span) {
                    Ok(handle) => handle,
                    Err(error) => {
                        self.host_error = Some(error);
                        record_native_host_operation(
                            profile.as_ref(),
                            host_started,
                            opcode_profile_name(&instruction.op),
                        );
                        return None;
                    }
                };
                self.values.try_reserve(1).ok()?;
                self.ensure_tagged_capacity_for(1)?;
                let instance = unsafe { runtime.instance.as_mut()? };
                let result = match instance.readers.close(handle) {
                    Ok(()) => Value::ResultOk(Box::new(Value::Unit)),
                    Err(error) => {
                        let error = reader_runtime_error(
                            error.kind,
                            error.message,
                            error.line,
                            error.column,
                            instruction.span,
                        );
                        if error.code == "R_FILE_LIMIT" {
                            self.host_error = Some(error);
                            record_native_host_operation(
                                profile.as_ref(),
                                host_started,
                                opcode_profile_name(&instruction.op),
                            );
                            return None;
                        }
                        file_error_result(error)
                    }
                };
                let value = self.encode_bridge_value(result, result_tag);
                record_native_host_operation(
                    profile.as_ref(),
                    host_started,
                    opcode_profile_name(&instruction.op),
                );
                return value;
            }
            Op::TextCollapseWhitespace => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Some(output) = stdlib_services::text_collapse_whitespace_if_changed(text)
                else {
                    return Some(arguments[0]);
                };
                if output.len() > runtime.limits.max_text_bytes || !self.charge(output.len()) {
                    return None;
                }
                return self.store_value(Value::Text(output.into()));
            }
            Op::TimeParseTimestamp => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let profile = runtime.budget.runtime_profile.clone();
                let host_started = profile.as_ref().map(|_| Instant::now());
                let Value::Text(text) = self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                if text.len() > runtime.limits.max_text_bytes {
                    return None;
                }
                let parsed = stdlib_data::parse_timestamp(text);
                let result = match parsed {
                    Ok(microseconds) => Value::ResultOk(Box::new(Value::Record(
                        "Instant".into(),
                        Shared::new(vec![Value::Int(BigInt::from_i64(microseconds))]),
                    ))),
                    Err(error) => file_error_result(RuntimeError::new(
                        error.code,
                        error.message,
                        instruction.span,
                    )),
                };
                let value = self.encode_bridge_value(result, result_tag);
                record_native_host_operation(
                    profile.as_ref(),
                    host_started,
                    opcode_profile_name(&instruction.op),
                );
                return value;
            }
            Op::TimeFormatUtc => {
                if arguments.len() != 1 || argument_tags != [4] || result_tag != 4 {
                    return None;
                }
                let instant_microseconds = if let Some(Value::Record(name, fields)) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)
                {
                    if name != "Instant" || fields.len() != 1 {
                        return None;
                    }
                    let Value::Int(microseconds) = &fields[0] else {
                        return None;
                    };
                    microseconds.to_i64()?
                } else {
                    let address = usize::try_from(arguments[0]).ok()?;
                    if address == 0 {
                        return None;
                    }
                    // Native-layout Instant records are passed as stable descriptors
                    // owned by the active JIT invocation. Other representations use
                    // arena handles and are decoded by bridge_handle_argument above.
                    let record = unsafe { (address as *const NativeRecord).as_ref()? };
                    if record.len != 1 || record.fields.is_null() {
                        return None;
                    }
                    unsafe { *record.fields }
                };
                let text = stdlib_data::format_utc(stdlib_data::Instant {
                    unix_microseconds: instant_microseconds,
                });
                if text.len() > runtime.limits.max_text_bytes {
                    return None;
                }
                let allocation = size_of::<String>().saturating_add(text.len());
                if !self.charge(allocation) {
                    return None;
                }
                return self.store_value(Value::Text(text.into()));
            }
            // `XmlRows` reads a document of the instance: it goes to the host with the XML operations.
            Op::Frames(function) if *function != guion_model::FramesFunction::XmlRows => {
                let function = *function;
                if !native_backend::native_frames_function(function)
                    || arguments.len() != function.arity()
                    || result_tag != 4
                {
                    return None;
                }
                let mut operands = Vec::with_capacity(arguments.len());
                for (slot, expected) in function.operand_types().iter().enumerate() {
                    let operand = match expected {
                        guion_model::Type::Record(name) if name == "Instant" => {
                            let microseconds =
                                self.native_instant_argument(arguments, argument_tags, slot)?;
                            Value::Record(
                                "Instant".into(),
                                Shared::new(vec![Value::Int(BigInt::from_i64(microseconds))]),
                            )
                        }
                        guion_model::Type::Text => {
                            if argument_tags[slot] != 4 {
                                return None;
                            }
                            match self.bridge_handle_argument(arguments, argument_tags, slot)? {
                                Value::Text(text) => Value::Text(text.clone()),
                                _ => return None,
                            }
                        }
                        // Bytes and maps are held as arena handles, as text is.
                        guion_model::Type::Bytes
                        | guion_model::Type::Map(_)
                        | guion_model::Type::IntMap(_) => {
                            if argument_tags[slot] != 4 {
                                return None;
                            }
                            let value =
                                self.bridge_handle_argument(arguments, argument_tags, slot)?;
                            match (expected, value) {
                                (guion_model::Type::Bytes, Value::Bytes(_))
                                | (
                                    guion_model::Type::Map(_) | guion_model::Type::IntMap(_),
                                    Value::Map(_),
                                ) => value.clone(),
                                _ => return None,
                            }
                        }
                        // Scalars, lists and arrays cross as the machine-code tier holds them.
                        guion_model::Type::Int
                        | guion_model::Type::Float64
                        | guion_model::Type::Bool
                        | guion_model::Type::List(_)
                        | guion_model::Type::Array(_) => {
                            self.decode_bridge_value(arguments[slot], argument_tags[slot])?
                        }
                        _ => return None,
                    };
                    operands.push(operand);
                }
                // The charge is taken straight from the budget, as the interpreter does, and
                // counted so a replay in the interpreter can give it back.
                // The ceiling on what a part may unpack to, as the interpreter gives it.
                let instance = unsafe { &*runtime.instance };
                let ceiling = runtime
                    .budget
                    .decompress_ceiling(instance.policy.decompress_limit_bytes as u64);
                let tally = runtime.budget.begin_tally();
                let outcome = guion_vm_core::frames_host::run_frames(
                    function,
                    operands,
                    &runtime.limits,
                    ceiling,
                    runtime.budget.as_ref(),
                    instruction.span,
                );
                let charged = tally.charged();
                drop(tally);
                // An error (a limit) leaves machine code, and the interpreter runs the same
                // instruction and raises it; what was charged goes back first.
                let Ok(value) = outcome else {
                    runtime.budget.refund_allocation(charged);
                    return None;
                };
                self.charged_bytes = self.charged_bytes.saturating_add(charged);
                return self.encode_bridge_value(value, result_tag);
            }
            Op::GetField(record_index, field_index) => {
                let Value::Record(name, fields) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let definition = runtime.artifact.records.get(*record_index)?;
                if name != &definition.name {
                    return None;
                }
                let field = fields.get(*field_index)?.clone();
                if !self.charge_or_error(cloned_value_allocation(&field), instruction.span) {
                    return None;
                }
                // Machine code dereferences a list as a descriptor, so a list field must come
                // back as one, not as an arena handle.
                if let Type::List(item) = &definition.fields.get(*field_index)?.ty {
                    if result_tag != 4 {
                        return None;
                    }
                    if let (Type::Record(_) | Type::Result(_, _) | Type::Text, Value::List(items)) =
                        (&**item, &field)
                    {
                        return self.shared_field_list(items, item);
                    }
                    return self.shared_word_list(&field, item);
                }
                field
            }
            Op::MakeRecord(record_index, count) => {
                if *count != arguments.len() {
                    return None;
                }
                let values = self.decode_bridge_arguments(arguments, argument_tags)?;
                let definition = runtime.artifact.records.get(*record_index)?;
                let charge_bytes = size_of::<Vec<Value>>()
                    .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                    .saturating_add(definition.name.len());
                if !self.charge_or_error(charge_bytes, instruction.span) {
                    return None;
                }
                Value::Record(definition.name.clone(), Shared::new(values))
            }
            Op::Frames(guion_model::FramesFunction::XmlRows)
            | Op::Xml(_)
            | Op::Charset(_)
            | Op::JsonTryGetText
            | Op::JsonTryGetInt
            | Op::TextParseInt
            | Op::TextParseFloat
            | Op::Fs(_)
            | Op::Codec(_)
            | Op::BytesFromText
            | Op::BytesJoin
            | Op::BytesFromInts
            | Op::Regex(_)
            | Op::MapGetOption
            | Op::JsonNull
            | Op::FileErrorCode
            | Op::FileErrorMessage
            | Op::FileErrorLine
            | Op::FileErrorColumn => {
                if arguments.len() != native_backend::native_host_arity(&instruction.op)? {
                    return None;
                }
                let mut stack = self.decode_bridge_arguments(arguments, argument_tags)?;
                // An operation can move a reader or write to a document, so nothing may send
                // the instruction back to the interpreter once it has run.
                self.values.try_reserve(2).ok()?;
                self.ensure_tagged_capacity_for(2)?;
                let tally = runtime.budget.begin_tally();
                let mut locals = Vec::new();
                let budget = runtime.budget.as_ref();
                let mut result = match &instruction.op {
                    // These are the interpreter's own loop's, not its host's.
                    Op::Codec(codec) => guion_vm_core::run_codec(
                        *codec,
                        std::mem::take(&mut stack),
                        &runtime.limits,
                        budget,
                        instruction.span,
                    )
                    .map(|value| stack.push(value)),
                    Op::BytesFromText => {
                        guion_vm_core::run_bytes_from_text(stack.pop()?, budget, instruction.span)
                            .map(|value| stack.push(value))
                    }
                    Op::Regex(regex) => guion_vm_core::run_regex(
                        *regex,
                        std::mem::take(&mut stack),
                        budget,
                        instruction.span,
                    )
                    .map(|value| stack.push(value)),
                    Op::BytesFromInts => guion_vm_core::run_bytes_from_ints(
                        stack.pop()?,
                        &runtime.limits,
                        budget,
                        instruction.span,
                    )
                    .map(|value| stack.push(value)),
                    Op::BytesJoin => guion_vm_core::run_bytes_join(
                        stack.pop()?,
                        &runtime.limits,
                        budget,
                        instruction.span,
                    )
                    .map(|value| stack.push(value)),
                    // SAFETY: as for the other host operations below.
                    _ => unsafe {
                        VmHost::host_op(
                            &mut *runtime.instance,
                            HostOpContext {
                                instruction,
                                function,
                                stack: &mut stack,
                                locals: &mut locals,
                                budget: &runtime.budget,
                                depth: usize::try_from(depth).ok()?,
                            },
                        )
                    },
                };
                self.charged_bytes = self.charged_bytes.saturating_add(tally.charged());
                drop(tally);
                if result.is_ok() && guion_vm_core::host_result_needs_limit_check(&instruction.op) {
                    if let Some(error) = stack.last().and_then(|value| {
                        guion_vm_core::value_limit_error(value, &runtime.limits, instruction.span)
                    }) {
                        result = Err(error);
                    }
                }
                if let Err(error) = result {
                    self.host_error = Some(error);
                    return None;
                }
                if stack.len() != 1 {
                    return None;
                }
                let value = stack.pop()?;
                let stored = if matches!(value, Value::List(_)) {
                    // Machine code reads a list as a descriptor.
                    let result_type = native_backend::native_host_result(&instruction.op)?;
                    let guion_model::Type::List(item) = result_type else {
                        return None;
                    };
                    self.store_native_list_field(&value, &item)
                } else {
                    self.encode_bridge_value(value, result_tag)
                };
                if stored.is_none() {
                    self.record_bridge_panic(
                        i64::try_from(function_index).unwrap_or(0),
                        i64::try_from(instruction_index).unwrap_or(0),
                    );
                }
                return stored;
            }
            _ => {
                let mut stack = self.decode_bridge_arguments(arguments, argument_tags)?;
                // These bridged host operations do not access guest locals. Avoid
                // allocating a frame-sized local vector for each native callback.
                let mut locals = Vec::new();
                let tally = runtime.budget.begin_tally();
                // This native invocation is synchronous. NativeCode is held through a
                // cloned Arc, so the callback is the only Instance access while JIT
                // code is running.
                let result = unsafe {
                    VmHost::host_op(
                        &mut *runtime.instance,
                        HostOpContext {
                            instruction,
                            function,
                            stack: &mut stack,
                            locals: &mut locals,
                            budget: &runtime.budget,
                            depth: usize::try_from(depth).ok()?,
                        },
                    )
                };
                self.charged_bytes = self.charged_bytes.saturating_add(tally.charged());
                drop(tally);
                if let Err(error) = result {
                    self.host_error = Some(error);
                    return None;
                }
                if stack.len() != 1 {
                    return None;
                }
                return self.encode_bridge_value(stack.pop()?, result_tag);
            }
        };
        self.encode_bridge_value(value, result_tag)
    }

    pub(crate) fn execute_native_json_operation(
        &mut self,
        request: NativeJsonOperationRequest<'_>,
    ) -> Option<i64> {
        let NativeJsonOperationRequest {
            operation,
            arguments,
            argument_tags,
            result_tag,
            span,
            operation_name,
            runtime,
        } = request;
        if result_tag != 4 {
            return None;
        }
        // Reserve backend bookkeeping before parsing or charging guest output.
        self.values.try_reserve(1).ok()?;
        if self.inline_tagged_value_len == NATIVE_INLINE_TAGGED_VALUES {
            self.ensure_tagged_capacity_for(1)?;
        }
        let profile = runtime.budget.runtime_profile.clone();
        let host_started = profile.as_ref().map(|_| Instant::now());
        let (kind, payload) = match operation {
            native_backend::NATIVE_BRIDGE_JSON_PARSE => {
                if arguments.len() != 1 || argument_tags != [4] {
                    return None;
                }
                let Value::Text(source) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                if source.len() > runtime.limits.max_text_bytes {
                    let constant_span = arguments
                        .first()
                        .and_then(|handle| handle.checked_sub(NATIVE_CONSTANT_HANDLE_BASE))
                        .and_then(|index| usize::try_from(index).ok())
                        .and_then(|index| {
                            runtime
                                .artifact
                                .functions
                                .iter()
                                .flat_map(|function| function.code.iter())
                                .filter(|instruction| {
                                    matches!(
                                        &instruction.op,
                                        Op::Const(Value::Text(_) | Value::Bytes(_))
                                    )
                                })
                                .nth(index)
                                .map(|instruction| instruction.span)
                        });
                    let constant_error = constant_span.and_then(|constant_span| {
                        guion_vm_core::value_limit_error_at_boundary(
                            &Value::Text(source.clone()),
                            &runtime.limits,
                            constant_span,
                        )
                    });
                    self.host_error = Some(constant_error.unwrap_or_else(|| {
                        RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "JSON input exceeds the configured byte limit",
                            span,
                        )
                    }));
                    record_native_host_operation(profile.as_ref(), host_started, operation_name);
                    return None;
                }
                let parse_started = runtime
                    .budget
                    .runtime_profile
                    .as_ref()
                    .map(|_| Instant::now());
                let parsed = parse_unique_measured_json(source, runtime.limits.max_integer_digits);
                if let (Some(profile), Some(started)) =
                    (&runtime.budget.runtime_profile, parse_started)
                {
                    profile.record_json_parse(
                        started.elapsed().as_nanos().min(u64::MAX as u128) as u64
                    );
                }
                match parsed {
                    Ok((value, metrics)) => {
                        let tally = runtime.budget.begin_tally();
                        let parsed = finish_measured_json(
                            value,
                            &metrics,
                            &runtime.limits,
                            runtime.budget.as_ref(),
                            span,
                        );
                        self.charged_bytes = self.charged_bytes.saturating_add(tally.charged());
                        drop(tally);
                        match parsed {
                            Ok(Value::Json(value)) => {
                                (native_backend::NATIVE_TAGGED_RESULT_OK, Value::Json(value))
                            }
                            Ok(_) => return None,
                            Err(error) => {
                                self.host_error = Some(error);
                                record_native_host_operation(
                                    profile.as_ref(),
                                    host_started,
                                    operation_name,
                                );
                                return None;
                            }
                        }
                    }
                    Err(JsonDecodeError::Parse(error)) => (
                        native_backend::NATIVE_TAGGED_RESULT_ERR,
                        Value::JsonError(Box::new(JsonErrorValue {
                            code: "R_JSON_PARSE".into(),
                            message: error.to_string(),
                            line: error.line(),
                            column: error.column(),
                        })),
                    ),
                    Err(JsonDecodeError::DuplicateKey { key, line, column }) => (
                        native_backend::NATIVE_TAGGED_RESULT_ERR,
                        Value::JsonError(Box::new(JsonErrorValue {
                            code: "R_JSON_DUPLICATE_KEY".into(),
                            message: format!("JSON object contains duplicate key `{key}`"),
                            line,
                            column,
                        })),
                    ),
                }
            }
            native_backend::NATIVE_BRIDGE_JSON_TRY_GET => {
                if arguments.len() != 2 || argument_tags != [4, 4] {
                    return None;
                }
                let Value::Json(document) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                let Value::Text(key) = self.bridge_handle_argument(arguments, argument_tags, 1)?
                else {
                    return None;
                };
                if key.len() > runtime.limits.max_text_bytes {
                    return None;
                }
                match stdlib_data::json_try_get(document, key) {
                    Ok(value) => (native_backend::NATIVE_TAGGED_RESULT_OK, Value::Json(value)),
                    Err(error) => (
                        native_backend::NATIVE_TAGGED_RESULT_ERR,
                        Value::JsonError(Box::new(error)),
                    ),
                }
            }
            native_backend::NATIVE_BRIDGE_JSON_TRY_TEXT => {
                if arguments.len() != 1 || argument_tags != [4] {
                    return None;
                }
                let Value::Json(document) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                match stdlib_data::json_try_text(document.as_ref()) {
                    Ok(text) => (
                        native_backend::NATIVE_TAGGED_RESULT_OK,
                        Value::Text(text.into()),
                    ),
                    Err(error) => (
                        native_backend::NATIVE_TAGGED_RESULT_ERR,
                        Value::JsonError(Box::new(error)),
                    ),
                }
            }
            native_backend::NATIVE_BRIDGE_JSON_TRY_INT => {
                if arguments.len() != 1 || argument_tags != [4] {
                    return None;
                }
                let Value::Json(document) =
                    self.bridge_handle_argument(arguments, argument_tags, 0)?
                else {
                    return None;
                };
                match stdlib_data::json_try_int(document.as_ref()) {
                    Ok(integer) if integer.digit_count() <= runtime.limits.max_integer_digits => {
                        (native_backend::NATIVE_TAGGED_RESULT_OK, Value::Int(integer))
                    }
                    Ok(_) => return None,
                    Err(error) => (
                        native_backend::NATIVE_TAGGED_RESULT_ERR,
                        Value::JsonError(Box::new(error)),
                    ),
                }
            }
            _ => return None,
        };

        if let Value::Text(text) = &payload {
            let bytes = size_of::<String>().saturating_add(text.len());
            if !self.charge(bytes) {
                return None;
            }
        }
        let value = self.store_tagged_value(kind, Some(payload))?;
        record_native_host_operation(profile.as_ref(), host_started, operation_name);
        Some(value)
    }

    pub(crate) fn execute_native_file_next_line(
        &mut self,
        arguments: &[i64],
        argument_tags: &[i64],
        result_tag: i64,
        span: Span,
        operation_name: &'static str,
        runtime: &NativeRuntimeContext,
    ) -> Option<i64> {
        if result_tag != 4 || arguments.len() != 1 || argument_tags != [4] {
            return None;
        }
        let profile = runtime.budget.runtime_profile.clone();
        let host_started = profile.as_ref().map(|_| Instant::now());
        let value = self.bridge_handle_argument(arguments, argument_tags, 0)?;
        let handle = match runtime_reader_handle(value, span) {
            Ok(handle) => handle,
            Err(error) => {
                record_native_host_operation(profile.as_ref(), host_started, operation_name);
                self.host_error = Some(error);
                return None;
            }
        };

        // A file read advances the reader. Reserve all result storage first so
        // arena pressure cannot force a VM retry after consuming a line.
        self.values.try_reserve(1).ok()?;
        self.ensure_tagged_capacity_for(2)?;
        let instance = unsafe { runtime.instance.as_mut()? };
        let line = instance.readers.next_line(handle);
        let result = match line {
            Ok(Some(line)) => {
                Value::ResultOk(Box::new(Value::OptionSome(Box::new(Value::Record(
                    instance
                        .readers
                        .line_record_name(&instance.artifact.records),
                    Shared::new(vec![
                        Value::Int(BigInt::from_usize(line.number)),
                        Value::Text(line.text),
                    ]),
                )))))
            }
            Ok(None) => Value::ResultOk(Box::new(Value::OptionNone)),
            Err(error) => file_error_result(reader_runtime_error(
                error.kind,
                error.message,
                error.line,
                error.column,
                span,
            )),
        };
        let value = self.encode_bridge_value(result, result_tag)?;
        record_native_host_operation(profile.as_ref(), host_started, operation_name);
        Some(value)
    }

    pub(crate) fn decode_bridge_value(&self, value: i64, tag: i64) -> Option<Value> {
        match tag {
            1 => Some(Value::Int(BigInt::from_i64(value))),
            2 => Some(Value::Float64(Float64::new(f64::from_bits(value as u64))?)),
            3 => Some(Value::Bool(value != 0)),
            4 => self.materialize_native_value(value),
            _ if native_backend::native_list_bridge_type(tag).is_some() => {
                let ty = interned_type(native_backend::native_list_bridge_type(tag)?)?;
                self.materialize_native_typed(value, &ty)
            }
            _ => {
                let record_index = native_backend::native_record_bridge_index(tag)?;
                let records = &self.runtime_context.as_ref()?.artifact.records;
                if !native_record_has_native_layout(records.get(record_index)?, records) {
                    return None;
                }
                self.materialize_native_record_pointer(value, record_index)
            }
        }
    }

    pub(crate) fn encode_bridge_value(&mut self, value: Value, tag: i64) -> Option<i64> {
        match (tag, value) {
            (1, Value::Int(value)) => value.to_i64(),
            (2, Value::Float64(value)) => Some(value.get().to_bits() as i64),
            (3, Value::Bool(value)) => Some(i64::from(value)),
            // Storing a handle is backend bookkeeping. Guest allocation limits
            // are charged by the operation that produced `value`.
            (4, value) => self.encode_native_value(value),
            _ => None,
        }
    }

    pub(crate) fn record_bridge_panic(&mut self, function_index: i64, instruction_index: i64) {
        if self.host_error.is_some() {
            return;
        }
        let span = usize::try_from(function_index)
            .ok()
            .and_then(|function_index| {
                let context = self.runtime_context.as_ref()?;
                let function = context.artifact.functions.get(function_index)?;
                function
                    .code
                    .get(usize::try_from(instruction_index).ok()?)
                    .map(|instruction| instruction.span)
            })
            .unwrap_or_default();
        self.host_error = Some(RuntimeError::new(
            "R_NATIVE_BRIDGE",
            "native value bridge failed while executing a verified operation",
            span,
        ));
    }

    pub(crate) fn allocate_inline_int(
        &mut self,
        source: &[i64],
        index: usize,
        value: i64,
    ) -> *mut std::ffi::c_void {
        const CHUNK_SIZE: usize = 256;
        let mut inline = [0; NATIVE_INLINE_LIST_ITEMS];
        inline[..source.len()].copy_from_slice(source);
        inline[index] = value;
        if self
            .inline_int_lists
            .last()
            .is_none_or(|chunk| chunk.len() == chunk.capacity())
        {
            self.inline_int_lists.push(Vec::with_capacity(CHUNK_SIZE));
        }
        // Each chunk is filled only up to its fixed capacity. Moving its Vec
        // header never moves the backing allocation referenced by JIT code.
        let chunk = self.inline_int_lists.last_mut().unwrap();
        let len = chunk.len();
        // Derive the pointer from the buffer's raw base, not from a reference that the next
        // `last_mut()` would invalidate. `chunk` has spare capacity, so nothing reallocates.
        let descriptor = unsafe { chunk.as_mut_ptr().add(len) };
        unsafe {
            descriptor.write(NativeIntList {
                data: std::ptr::null_mut(),
                len: source.len(),
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline,
            });
            chunk.set_len(len + 1);
            (*descriptor).data = std::ptr::addr_of_mut!((*descriptor).inline).cast::<i64>();
        }
        descriptor.cast()
    }

    pub(crate) fn record_list_set_operation(&self) {
        if let Some(profile) = &self.profile {
            profile.record_list_set_operation();
        }
    }

    pub(crate) fn record_list_set_in_place_update(&self) {
        if let Some(profile) = &self.profile {
            profile.record_list_set_in_place_update();
        }
    }

    pub(crate) fn record_list_set_copy(&self, elements: usize, bytes: usize) {
        if let Some(profile) = &self.profile {
            profile.record_list_set_copy(elements, bytes);
        }
    }

    pub(crate) fn record_record_charge(&self, bytes: usize) {
        if let Some(profile) = &self.profile {
            profile.record_record_charge(bytes);
        }
    }

    pub(crate) fn record_guest_conditional_branch(&self) {
        if let Some(profile) = &self.profile {
            profile.record_guest_conditional_branch();
        }
    }

    /// `list_slice` over a list of records: `Some(result)` when the list holds records (the
    /// result is `None` for a slice the interpreter must raise an error for), `None` when it does
    /// not and the general path runs. Machine code's list (a handle list) is sliced by its words,
    /// sharing the records as the interpreter's slice shares nothing it need not copy; the
    /// interpreter's list is sliced as values. The charge is the interpreter's: the new list.
    fn slice_record_list(
        &mut self,
        arguments: &[i64],
        argument_tags: &[i64],
        runtime: &NativeRuntimeContext,
        result_tag: i64,
    ) -> Option<Option<i64>> {
        if argument_tags != [4, 1, 1] || result_tag != 4 {
            return None;
        }
        let list = arguments[0];
        let is_record = |this: &Self, handle: i64| {
            this.native_record(handle).is_some()
                || matches!(this.value(handle), Some(Value::Record(_, _)))
        };
        let (length, first_record) = match (self.handle_list(list), self.value(list)) {
            (Some(descriptor), None) => {
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
                (
                    words.len(),
                    words.first().map(|word| is_record(self, *word)),
                )
            }
            (_, Some(Value::List(items))) => (
                items.len(),
                items
                    .first()
                    .map(|item| matches!(item, Value::Record(_, _))),
            ),
            _ => return None,
        };
        if first_record != Some(true) {
            return None;
        }
        let (Ok(start), Ok(end)) = (usize::try_from(arguments[1]), usize::try_from(arguments[2]))
        else {
            return Some(None);
        };
        if start > end || end > length {
            return Some(None);
        }
        let bytes = size_of::<Vec<Value>>()
            .saturating_add((end - start).saturating_mul(size_of::<Value>()));
        let tally = runtime.budget.begin_tally();
        let charged = runtime.budget.allocate(bytes);
        let counted = tally.charged();
        drop(tally);
        if !charged {
            runtime.budget.refund_allocation(counted);
            return Some(None);
        }
        let stored = match self.handle_list(list) {
            Some(descriptor) if self.value(list).is_none() => {
                // SAFETY: as above.
                let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
                let sliced = words[start..end].to_vec();
                self.store_owned_handle_words(sliced, end - start).ok()
            }
            _ => match self.value(list) {
                Some(Value::List(items)) => {
                    let sliced = Value::List(Shared::new(items[start..end].to_vec()));
                    let index = match items.first() {
                        Some(Value::Record(name, _)) => self.record_lookup.as_ref()?.get(name)?.0,
                        _ => return Some(None),
                    };
                    self.store_native_record_list(&sliced, index)
                }
                _ => None,
            },
        };
        if stored.is_none() {
            runtime.budget.refund_allocation(counted);
            return Some(None);
        }
        self.charged_bytes = self.charged_bytes.saturating_add(counted);
        Some(stored)
    }

    /// The words of a list of records (machine code's handle list as it is, the interpreter's
    /// list stored as one), and whether its first item is a record (`None` for an empty list).
    /// `None` when `list` is neither.
    fn record_list_words(&mut self, list: i64) -> Option<(Vec<i64>, Option<bool>)> {
        if self.value(list).is_none() {
            let descriptor = self.handle_list(list)?;
            // SAFETY: a descriptor's data holds `len` words while the arena lives.
            let words =
                unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) }.to_vec();
            let first = words.first().map(|word| {
                self.native_record(*word).is_some()
                    || matches!(self.value(*word), Some(Value::Record(_, _)))
            });
            return Some((words, first));
        }
        let Some(Value::List(items)) = self.value(list) else {
            return None;
        };
        let index = match items.first() {
            None => return Some((Vec::new(), None)),
            Some(Value::Record(name, _)) => self.record_lookup.as_ref()?.get(name)?.0,
            Some(_) => return Some((Vec::new(), Some(false))),
        };
        let items = Value::List(items.clone());
        let stored = self.store_native_record_list(&items, index)?;
        let descriptor = self.handle_list(stored)?;
        // SAFETY: as above.
        let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) }.to_vec();
        Some((words, Some(true)))
    }

    /// `list_push(xs, v)` that hands back a list, on a list of records or `Bytes` a local of the
    /// function still holds: the interpreter copies such a list, and so does this, into a new
    /// list with the room the items take, charged as the interpreter charges its copy. `None`
    /// where the interpreter must run the push (a limit, a list this cannot read).
    pub(crate) fn push_copied_handle_list(&mut self, list: i64, value: i64) -> Option<i64> {
        let mut words = if self.value(list).is_none() {
            let descriptor = self.handle_list(list)?;
            // SAFETY: a descriptor's data holds `len` words while the arena lives.
            unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) }.to_vec()
        } else {
            let Some(Value::List(items)) = self.value(list) else {
                return None;
            };
            let items = items.clone();
            let mut words = Vec::new();
            words.try_reserve_exact(items.len()).ok()?;
            for item in items.iter() {
                words.push(self.encode_native_value(item.clone())?);
            }
            words
        };
        if words.len() >= self.max_collection_items {
            return None;
        }
        let bytes = size_of::<Vec<Value>>().saturating_add(
            words
                .len()
                .saturating_add(1)
                .saturating_mul(size_of::<Value>()),
        );
        words.try_reserve_exact(1).ok()?;
        if !self.charge(bytes) {
            return None;
        }
        words.push(value);
        let capacity = words.len();
        self.store_owned_handle_words(words, capacity).ok()
    }

    /// `list_concat` of two lists of records, when the operands are such lists (`Some`; the
    /// result is `None` where the interpreter must raise an error), `None` when they are not and
    /// the general path runs. The new list shares the records, as the interpreter's does, and
    /// the charge is the interpreter's: the new list.
    fn concat_record_lists(
        &mut self,
        arguments: &[i64],
        argument_tags: &[i64],
        runtime: &NativeRuntimeContext,
        result_tag: i64,
    ) -> Option<Option<i64>> {
        if argument_tags != [4, 4] || result_tag != 4 {
            return None;
        }
        let (mut words, left) = self.record_list_words(arguments[0])?;
        let (right_words, right) = self.record_list_words(arguments[1])?;
        // Two empty lists say nothing of their items, and the general path makes an empty list.
        if left == Some(false) || right == Some(false) || (left.is_none() && right.is_none()) {
            return None;
        }
        let total = words.len().saturating_add(right_words.len());
        if total > runtime.limits.max_collection_items {
            return Some(None);
        }
        let bytes =
            size_of::<Vec<Value>>().saturating_add(total.saturating_mul(size_of::<Value>()));
        let tally = runtime.budget.begin_tally();
        let charged = runtime.budget.allocate(bytes);
        let counted = tally.charged();
        drop(tally);
        if !charged || words.try_reserve_exact(right_words.len()).is_err() {
            runtime.budget.refund_allocation(counted);
            return Some(None);
        }
        words.extend_from_slice(&right_words);
        let Ok(stored) = self.store_owned_handle_words(words, total) else {
            runtime.budget.refund_allocation(counted);
            return Some(None);
        };
        self.charged_bytes = self.charged_bytes.saturating_add(counted);
        Some(Some(stored))
    }

    /// The value of a record or list of records `print` was handed (see `native_print_kind`).
    fn printed_record_value(&self, value: i64, kind: i64) -> Option<Value> {
        let (list, index) = if kind >= native_backend::NATIVE_PRINT_RECORD_LIST_BASE {
            (true, kind - native_backend::NATIVE_PRINT_RECORD_LIST_BASE)
        } else {
            (false, kind - native_backend::NATIVE_PRINT_RECORD_BASE)
        };
        let index = usize::try_from(index).ok()?;
        let records = &self.runtime_context.as_ref()?.artifact.records;
        let definition = records.get(index)?;
        let record = guion_model::Type::Record(definition.name.to_string());
        if list {
            return self
                .materialize_native_typed(value, &guion_model::Type::List(Box::new(record)));
        }
        if native_record_has_native_layout(definition, records) {
            self.materialize_native_record_pointer(value, index)
        } else {
            self.constant_value(value)
                .or_else(|| self.value(value))
                .filter(|held| matches!(held, Value::Record(name, _) if *name == definition.name))
                .cloned()
        }
    }

    pub(crate) fn print(&mut self, value: i64, kind: i64) -> bool {
        // Output is held in `pending_output` until the native function completes (or resumes in
        // the VM at a continuation); a deoptimization that replays the function drops it.
        let rendered = match kind {
            1 => value.to_string(),
            2 => {
                let Some(value) = Float64::new(f64::from_bits(value as u64)) else {
                    return false;
                };
                value.get().to_string()
            }
            3 if value == 0 => "false".to_owned(),
            3 if value == 1 => "true".to_owned(),
            4 => match self.constant_value(value).or_else(|| self.value(value)) {
                Some(Value::Text(text)) => text.to_string(),
                _ => return false,
            },
            native_backend::NATIVE_PRINT_MAP => {
                match self.constant_value(value).or_else(|| self.value(value)) {
                    Some(map @ Value::Map(_)) => map.to_string(),
                    _ => return false,
                }
            }
            // A list of scalars or text, or a list of such lists, rendered the same way.
            kind if native_backend::native_print_list_type(kind).is_some() => {
                let Some(printed) = native_backend::native_print_list_type(kind)
                    .and_then(|ty| self.materialize_native_typed(value, &ty))
                else {
                    return false;
                };
                printed.to_string()
            }
            // A record or a list of records, rendered from the interpreter's value as its
            // `print` renders it.
            kind if kind >= native_backend::NATIVE_PRINT_RECORD_BASE => {
                let Some(printed) = self.printed_record_value(value, kind) else {
                    return false;
                };
                printed.to_string()
            }
            _ => return false,
        };
        let bytes = rendered.len().saturating_add(1);
        if self
            .initial_output_bytes
            .saturating_add(self.committed_output_bytes)
            .saturating_add(self.pending_output.len())
            .saturating_add(self.pending_stderr_bytes)
            .saturating_add(bytes)
            > self.output_limit_bytes
            || !self.charge(bytes)
        {
            return false;
        }
        self.pending_output.push_str(&rendered);
        self.pending_output.push('\n');
        self.pending_print_bytes
            .push((self.pending_output.len(), bytes));
        self.flush_if_due()
    }

    /// Called at the backedges of loops in functions that print. Looks at held output once every
    /// `FLUSH_TICK_BACKEDGES` calls and writes it when it has waited at least `FLUSH_INTERVAL`, so a
    /// line printed just after another is never held for the length of a long loop. Returns false
    /// when writing failed (the error is kept as the host error).
    pub(crate) fn flush_tick(&mut self) -> bool {
        self.flush_ticks_left = self.flush_ticks_left.saturating_sub(1);
        if self.flush_ticks_left > 0 {
            return true;
        }
        self.flush_ticks_left = FLUSH_TICK_BACKEDGES;
        if self.pending_output.is_empty() && self.pending_stderr.is_empty() {
            return true;
        }
        self.flush_if_due()
    }

    /// Under streaming output (`guion run`), writes what native code has printed so far when it is
    /// time to: the first print, one at least `FLUSH_INTERVAL` after the last write, or a large
    /// backlog. Without this a long native loop would hold every line until the function returned.
    /// Writing early is sound because the VM drops the replayed copy of what was written if the
    /// function later falls back (`Instance::replay_skip_stdout`). A write that fails (closed pipe)
    /// is kept as the host error and the native run stops.
    fn flush_if_due(&mut self) -> bool {
        let Some(context) = self.runtime_context.as_ref() else {
            return true;
        };
        // SAFETY: the instance outlives the arena that was attached to it.
        let instance = unsafe { &mut *context.instance };
        if !instance.policy.streaming_output {
            return true;
        }
        let backlog = self
            .pending_output
            .len()
            .saturating_add(self.pending_stderr_bytes);
        let due = backlog >= FLUSH_BACKLOG_BYTES
            || self
                .last_flush
                .is_none_or(|flushed| flushed.elapsed() >= FLUSH_INTERVAL);
        if !due {
            return true;
        }
        match instance.commit_native_output(self) {
            Ok(()) => {
                // The clock is read here, where `due` consults it, and not on the final commit
                // of a call (nothing runs after that one).
                self.last_flush = Some(std::time::Instant::now());
                true
            }
            Err(error) => {
                self.host_error = Some(error);
                false
            }
        }
    }
}

/// A list whose items are all arrays.
fn is_array_list(value: &Value) -> bool {
    matches!(value, Value::List(items)
        if !items.is_empty() && items.iter().all(|item| matches!(item, Value::Array(_))))
}

/// The decimal digits of `value`, as the interpreter writes an Int, in `buffer`.
fn int_word_digits(value: i64, buffer: &mut [u8; 20]) -> &str {
    let mut magnitude = value.unsigned_abs();
    let mut start = buffer.len();
    loop {
        start -= 1;
        buffer[start] = b'0' + (magnitude % 10) as u8;
        magnitude /= 10;
        if magnitude == 0 {
            break;
        }
    }
    if value < 0 {
        start -= 1;
        buffer[start] = b'-';
    }
    // SAFETY: only ASCII digits and a sign were written.
    unsafe { std::str::from_utf8_unchecked(&buffer[start..]) }
}

/// The interpreter's list of `capacity` slots for the items machine code held as `words`, each
/// made by `make`, in the buffer the words are in: the buffer is given room for the list's
/// slots, which the system does without a second copy of a large one, and the items are made
/// from the last to the first, each over words already read. `None` when an item cannot be
/// made or the buffer cannot be given the room.
fn hand_over_words(
    mut words: Vec<i64>,
    capacity: usize,
    mut make: impl FnMut(i64) -> Option<Value>,
) -> Option<Vec<Value>> {
    const WORDS: usize = size_of::<Value>() / size_of::<i64>();
    const {
        assert!(size_of::<Value>() == WORDS * size_of::<i64>());
        assert!(align_of::<Value>() == align_of::<i64>());
    }
    let len = words.len();
    let capacity = capacity.max(len);
    let wanted = capacity.checked_mul(WORDS)?;
    words.shrink_to(wanted);
    words.try_reserve_exact(wanted.saturating_sub(len)).ok()?;
    if words.capacity() != wanted {
        // Not the buffer of a list of `capacity` values: the list is made beside it.
        let mut values = Vec::new();
        values.try_reserve_exact(capacity).ok()?;
        for word in words {
            values.push(make(word)?);
        }
        return Some(values);
    }
    let mut words = std::mem::ManuallyDrop::new(words);
    let source = words.as_mut_ptr();
    let target = source.cast::<Value>();
    for at in (0..len).rev() {
        // SAFETY: `at` is below the length, and no value has been written over word `at`:
        // value `v` covers the words from `WORDS * v`, which is above `at` for every `v`
        // above `at`.
        let word = unsafe { source.add(at).read() };
        let Some(value) = make(word) else {
            // SAFETY: the values above `at` were written and nothing else holds them; the
            // buffer is the vector's, which is put back together to be freed.
            unsafe {
                for made in at + 1..len {
                    target.add(made).drop_in_place();
                }
                drop(Vec::from_raw_parts(source, 0, wanted));
            }
            return None;
        };
        // SAFETY: the buffer has room for `capacity` values, and word `at` has been read.
        unsafe { target.add(at).write(value) };
    }
    // SAFETY: the buffer holds `len` values, and was allocated with the size and alignment
    // of `capacity` of them (`wanted` words of the same alignment).
    Some(unsafe { Vec::from_raw_parts(target, len, capacity) })
}

#[cfg(test)]
mod handover_tests {
    use super::*;

    #[test]
    fn a_list_is_handed_over_in_the_buffer_it_was_built_in() {
        for (len, spare, capacity) in [(0, 0, 0), (1, 0, 1), (5, 3, 8), (5, 30, 5), (300, 212, 512)]
        {
            let mut words: Vec<i64> = Vec::with_capacity(len + spare);
            words.extend((0..len as i64).map(|word| word * 3 - 7));
            let values = hand_over_words(words, capacity, |word| {
                Some(Value::Text(SharedText::from(format!("item {word}"))))
            })
            .expect("every item is made");
            assert!(values.capacity() >= capacity.max(len));
            assert_eq!(values.len(), len);
            for (at, value) in values.iter().enumerate() {
                assert_eq!(
                    *value,
                    Value::Text(SharedText::from(format!("item {}", at as i64 * 3 - 7)))
                );
            }
        }
    }

    #[test]
    fn an_item_that_cannot_be_made_leaves_nothing_behind() {
        for failing in [0_i64, 4, 9] {
            let words: Vec<i64> = (0..10).collect();
            let made = hand_over_words(words, 16, |word| {
                (word != failing).then(|| Value::Text(SharedText::from(format!("item {word}"))))
            });
            assert!(made.is_none());
        }
    }
}
