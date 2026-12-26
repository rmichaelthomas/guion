//! Small-object pool allocator for the `guion` binary.
//!
//! Guion values are built from many short-lived small `Shared`/`String`/`Vec`
//! allocations. This allocator serves requests of up to `MAX_SMALL` bytes from
//! thread-local size-class free lists carved out of large chunks, and forwards
//! everything else to the system allocator. Chunks are never returned to the
//! operating system, so a block may safely be freed by a thread other than the
//! one that allocated it. When most of the memory in chunks is free, a sweep of the free lists
//! finds the chunks nothing lives in and makes them room for blocks of any size (`sweep`), so a
//! program that works through values of one size after another does not hold the sum of them. A thread whose free list grows past `SPILL_LIMIT`
//! hands the excess to a shared list so producer/consumer threads cannot grow
//! memory without bound. A thread that exits hands its free lists and the unused rest of its
//! bump region to the shared state, so the next thread reuses them instead of taking a new chunk.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};

/// Bytes this allocator holds from the system: every small-object chunk (chunks are never
/// returned) plus the large blocks currently allocated. Updated once per chunk or large block,
/// so small allocations stay free of shared atomics.
static HELD_BYTES: AtomicUsize = AtomicUsize::new(0);

/// The bytes this allocator holds from the system (chunks and large blocks).
#[cfg(test)]
pub fn held_bytes() -> usize {
    HELD_BYTES.load(Ordering::Relaxed)
}

/// The bytes of the small-object chunks taken from the system (part of `HELD_BYTES`).
static CHUNK_TOTAL: AtomicUsize = AtomicUsize::new(0);

/// Small blocks allocated minus small blocks freed, in the size of their class, as the threads have
/// reported them: each thread adds what it allocates and subtracts what it frees to a count of its
/// own and reports it here once it passes `REPORT_BYTES`, so a small allocation or free touches no
/// shared atomic. What is wrong at any moment is at most `REPORT_BYTES` for each thread.
static LIVE_SMALL: AtomicIsize = AtomicIsize::new(0);

/// The bytes a thread's own count of small blocks may reach before it is reported.
const REPORT_BYTES: isize = 64 * 1024;

/// The bytes in use: the large blocks allocated and the small blocks allocated and not freed.
/// Unlike `held_bytes` it does not count the room a chunk has left over from blocks freed, which
/// the allocator keeps for the next allocation, so memory that a finished test freed is charged
/// again when a later one uses it, and not before.
pub fn live_bytes() -> usize {
    let large = HELD_BYTES
        .load(Ordering::Relaxed)
        .saturating_sub(CHUNK_TOTAL.load(Ordering::Relaxed));
    large.saturating_add(LIVE_SMALL.load(Ordering::Relaxed).max(0) as usize)
}

/// What the process held when the guest program began to run: the compiler's chunks, which are
/// never returned, and the artifact.
static RUN_BASE: AtomicUsize = AtomicUsize::new(0);

/// What the allocator held from the system (`HELD_BYTES`) when the guest program began to run.
static HELD_BASE: AtomicUsize = AtomicUsize::new(0);

/// Marks the start of a guest run. Compiling the program fills chunks that stay with the
/// process afterwards; they are the compiler's, not the program's, so the limit does not count
/// them. Without this the limit a program is given would depend on how much compiling it took
/// (a cache miss compiles, a hit does not).
pub fn mark_run_start() {
    RUN_BASE.store(live_bytes(), Ordering::Relaxed);
    HELD_BASE.store(HELD_BYTES.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The memory the guest program holds beyond what the process held when it began to run: the larger
/// of two growths, the bytes in use (which charges a later test file for the space of earlier files
/// it uses again) and the bytes held from the system (which charges the chunks a program takes, so
/// a program that fills 16-byte blocks, frees them, and fills 32-byte blocks cannot hold several
/// times its limit, chunks serving only their own size class). What the process held at the start
/// and has freed since (the compiler's data, a test file's leftovers) is not credited to the
/// program: each base follows its value down, so only growth above the lowest point counts.
pub fn held_by_program() -> usize {
    let grown = |now: usize, base: &AtomicUsize| {
        let was = base.load(Ordering::Relaxed);
        if now < was {
            base.store(now, Ordering::Relaxed);
            0
        } else {
            now - was
        }
    };
    let in_use = grown(live_bytes(), &RUN_BASE);
    let held = grown(HELD_BYTES.load(Ordering::Relaxed), &HELD_BASE);
    in_use.max(held)
}

/// The size of a freed block from which its pages go back to the system while
/// `return_freed_pages` is on.
const RETURNED_BLOCK_BYTES: usize = 1024 * 1024;

static RETURN_FREED: AtomicBool = AtomicBool::new(false);

/// While on, a block of `RETURNED_BLOCK_BYTES` or more gives its pages back to the system as
/// it is freed. The system allocator keeps a freed block's pages for the next request of its
/// size, and until one comes they count as memory the process holds: a run that frees one
/// form of a large value to make another turns this on around the free.
pub fn return_freed_pages(on: bool) {
    RETURN_FREED.store(on, Ordering::Relaxed);
}

/// What freeing a block of `RETURNED_BLOCK_BYTES` or more does before the block goes back to
/// the system allocator. Out of line, so that a free of any other block sets up nothing for it.
///
/// # Safety
/// As `return_pages`.
#[cold]
#[inline(never)]
unsafe fn free_large(block: *mut u8, size: usize) {
    if RETURN_FREED.load(Ordering::Relaxed) {
        // SAFETY: the caller's.
        unsafe { return_pages(block, size) };
    }
}

/// Replaces the whole pages inside a block that is about to be freed with pages that hold
/// nothing, so the old ones leave the process.
///
/// # Safety
/// `block` is an allocation of `size` bytes that nothing reads again before it is freed.
#[cfg(target_os = "macos")]
unsafe fn return_pages(block: *mut u8, size: usize) {
    // SAFETY: `sysconf` has no preconditions.
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(0);
    if !page.is_power_of_two() {
        return;
    }
    let start = (block as usize).saturating_add(page - 1) & !(page - 1);
    let end = (block as usize).saturating_add(size) & !(page - 1);
    if end > start {
        // SAFETY: the pages from `start` to `end` lie inside the block. A fixed mapping over
        // them keeps the addresses the allocator's and drops what they held. A failure
        // leaves them as they were.
        unsafe {
            libc::mmap(
                start as *mut libc::c_void,
                end - start,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED,
                -1,
                0,
            );
        }
    }
}

/// Elsewhere the system allocator gives a large block's pages back when it is freed.
#[cfg(not(target_os = "macos"))]
unsafe fn return_pages(_block: *mut u8, _size: usize) {}

/// Gives the system back the pages of blocks the system allocator holds free. Blocks over
/// `MAX_SMALL` are its own, and it keeps the pages of what was freed; `guion test` calls this
/// between files, so that one file's peak is not still resident while the next one runs.
pub fn return_free_memory() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone, and a goal of 0 as much as can be given.
        unsafe { malloc_zone_pressure_relief(ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` has no preconditions.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn note_chunk() {
    HELD_BYTES.fetch_add(CHUNK_BYTES, Ordering::Relaxed);
    CHUNK_TOTAL.fetch_add(CHUNK_BYTES, Ordering::Relaxed);
}

/// Adds `bytes` allocated to the thread's own count of small bytes, and reports the count when it has
/// passed `REPORT_BYTES`.
#[inline(always)]
fn track_alloc(local: &mut Local, bytes: isize) {
    local.delta += bytes;
    if local.delta >= REPORT_BYTES {
        LIVE_SMALL.fetch_add(local.delta, Ordering::Relaxed);
        local.delta = 0;
    }
}

/// Takes `bytes` freed off the thread's own count, and reports the count when it has passed
/// `-REPORT_BYTES`.
#[inline(always)]
fn track_free(local: &mut Local, bytes: isize) {
    local.delta -= bytes;
    if local.delta <= -REPORT_BYTES {
        LIVE_SMALL.fetch_add(local.delta, Ordering::Relaxed);
        local.delta = 0;
    }
}

fn note_large(block: *mut u8, bytes: usize) -> *mut u8 {
    if !block.is_null() {
        HELD_BYTES.fetch_add(bytes, Ordering::Relaxed);
    }
    block
}

const GRANULE: usize = 16;
const MAX_SMALL: usize = 512;
const CLASSES: usize = MAX_SMALL / GRANULE;
const CHUNK_BYTES: usize = 256 * 1024;
const SPILL_LIMIT: usize = 16 * 1024;
/// The most blocks a refill takes from a shared list at once (what a spill leaves behind).
const ADOPT_LIMIT: usize = SPILL_LIMIT / 2;
/// The smallest unused region worth handing on: it must hold its two-word header.
const MIN_REGION: usize = 2 * GRANULE;
/// The free-list length a thread reports once its lists have been handed on. Every later free
/// on that thread exceeds `SPILL_LIMIT` and goes straight to the shared lists.
const RETIRED_COUNT: usize = usize::MAX / 2;

struct Local {
    heads: [*mut u8; CLASSES],
    counts: [usize; CLASSES],
    /// The length at which a class's list spills: `SPILL_LIMIT`, pushed out (doubled) after each
    /// spill that could not take the shared lock and put back after one that did.
    spill_at: [usize; CLASSES],
    bump: *mut u8,
    bump_end: *mut u8,
    /// Small bytes this thread allocated minus freed since it last reported them (`LIVE_SMALL`).
    delta: isize,
    /// The exit guard has been registered (set before registering, so registering, which may
    /// allocate, does not recurse).
    guarded: bool,
    /// The thread's lists have been handed on; it only uses the shared state from now on.
    retired: bool,
    /// The sweep count (`RELIEF`) this thread last saw. When a sweep has run since, the thread
    /// hands its free lists to the shared state at its next refill or spill, so that the next
    /// sweep sees them.
    relief: usize,
}

impl Local {
    const EMPTY: Local = Local {
        heads: [ptr::null_mut(); CLASSES],
        counts: [0; CLASSES],
        spill_at: [SPILL_LIMIT; CLASSES],
        bump: ptr::null_mut(),
        bump_end: ptr::null_mut(),
        delta: 0,
        guarded: false,
        retired: false,
        relief: 0,
    };
}

thread_local! {
    // No destructor: the storage stays valid for the whole of thread teardown, so an allocation
    // or free made by a later destructor can still reach it.
    static LOCAL: UnsafeCell<Local> = const { UnsafeCell::new(Local::EMPTY) };
    static EXIT_GUARD: ExitGuard = const { ExitGuard };
}

/// Hands the thread's memory to the shared state when the thread exits.
struct ExitGuard;

impl Drop for ExitGuard {
    fn drop(&mut self) {
        // SAFETY: this is the exiting thread's own storage and no allocator call is in progress
        // on it; destructors run between allocator calls.
        LOCAL.with(|local| unsafe { retire(&mut *local.get()) });
    }
}

/// Registers the exit guard. Registering a thread-local destructor can allocate, so this runs
/// while no borrow of the lists is live.
#[cold]
fn register_exit_guard() {
    let _ = EXIT_GUARD.try_with(|_| ());
}

/// The free lists of the thread that claimed them with its thread pointer. On macOS every
/// `thread_local!` access is a call into dyld, which costs a measurable share of an
/// allocation-heavy run; the claiming thread (the main thread, which allocates first)
/// reaches its lists with one register read instead.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
struct OwnedLocal(UnsafeCell<Local>);

// SAFETY: only the live thread whose thread pointer is stored in `OWNER` touches the lists,
// and a thread pointer identifies one live thread. A thread pointer is reused only after its
// thread has exited, and thread teardown and creation synchronise, so a new thread with the
// same pointer inherits the lists as the old one left them. The owner never registers an exit
// guard, so its lists are never handed on and a reused pointer never meets a retired `Local`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe impl Sync for OwnedLocal {}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
static OWNED: OwnedLocal = OwnedLocal(UnsafeCell::new(Local::EMPTY));

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
static OWNER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[inline(always)]
fn thread_pointer() -> usize {
    let pointer: usize;
    // SAFETY: reading the thread pointer register has no side effects.
    unsafe {
        std::arch::asm!("mrs {}, tpidrro_el0", out(reg) pointer, options(nomem, nostack, preserves_flags))
    };
    pointer
}

/// Run `action` on the calling thread's free lists.
#[inline(always)]
fn with_local<R>(action: impl FnOnce(&mut Local) -> R) -> R {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let thread = thread_pointer();
        let owner = OWNER.load(Ordering::Relaxed);
        if owner == thread
            || (owner == 0
                && OWNER
                    .compare_exchange(0, thread, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok())
        {
            // SAFETY: as for `OwnedLocal`; the allocator never re-enters itself.
            return action(unsafe { &mut *OWNED.0.get() });
        }
    }
    let local = thread_lists();
    // SAFETY: `thread_lists` returns this thread's storage, which outlives every allocator call
    // on the thread, and only this thread reaches it. The allocator never re-enters itself
    // while this borrow is live.
    action(unsafe { &mut *local })
}

/// This thread's lists, registering the exit guard on first use. `LOCAL` has no destructor, so
/// the returned pointer stays valid for the rest of the thread, teardown included. The guard is
/// registered while no borrow of the lists is live, because registering may allocate.
#[inline(never)]
fn thread_lists() -> *mut Local {
    let local = LOCAL.with(|local| local.get());
    // SAFETY: only this thread reaches its storage, and no other borrow of it is live here.
    if !unsafe { (*local).guarded } {
        unsafe { (*local).guarded = true };
        register_exit_guard();
    }
    local
}

/// What stands at the start of every chunk. A chunk is aligned to its own size, so the header of
/// the chunk a block lies in is found from the block's address.
struct ChunkHeader {
    /// The next chunk in the list of all chunks (`SharedState::chunks`).
    next: *mut ChunkHeader,
    /// Free bytes found in this chunk by the sweep in progress; 0 outside one.
    free: usize,
}

/// The room a chunk has for blocks: all of it but the header, which takes one granule.
const CHUNK_ROOM: usize = CHUNK_BYTES - GRANULE;
const _: () = assert!(std::mem::size_of::<ChunkHeader>() <= GRANULE);

/// A sweep is worth it only when at least this many bytes in chunks are free.
const SWEEP_FREE_BYTES: usize = 8 * 1024 * 1024;

/// The bytes threads have taken to cut into blocks, from new chunks and from regions, since the last
/// sweep. A sweep waits until this is a quarter of the memory in chunks, so its walks cost a bounded
/// share of the work that fills that memory, and a program that only reuses blocks never sweeps.
static ROOM_TAKEN: AtomicUsize = AtomicUsize::new(0);

/// A sweep is in progress; a second one does not start.
static SWEEPING: AtomicBool = AtomicBool::new(false);

/// How many sweeps have started. A sweep sees only the shared free lists and its own thread's,
/// so each one asks the other threads for theirs (`Local::relief`).
static RELIEF: AtomicUsize = AtomicUsize::new(0);

/// A chunk that is not wholly free but has at least this many free bytes is opened by a sweep:
/// its free blocks that lie side by side are joined into regions, room for blocks of any size.
const OPEN_FREE_BYTES: usize = CHUNK_ROOM / 4;

/// The bytes of the map of one opened chunk: a bit for each granule.
const CHUNK_MAP_BYTES: usize = CHUNK_BYTES / GRANULE / 8;

/// The free lists a thread holds before `release_thread_memory` hands them on.
const RELEASE_BYTES: usize = 64 * 1024;

/// The chunk that `block` lies in.
#[inline]
fn chunk_of(block: *mut u8) -> *mut ChunkHeader {
    block
        .map_addr(|address| address & !(CHUNK_BYTES - 1))
        .cast()
}

/// A new chunk from the system, counted, put on `shared`'s list of chunks: the start of its room, or
/// null. When the lock cannot be taken the chunk stays off the list, and is only never swept.
unsafe fn new_chunk(shared: &Shared, spins: usize) -> *mut u8 {
    let chunk =
        unsafe { System.alloc(Layout::from_size_align_unchecked(CHUNK_BYTES, CHUNK_BYTES)) };
    if chunk.is_null() {
        return chunk;
    }
    note_chunk();
    let header = chunk.cast::<ChunkHeader>();
    // SAFETY: the chunk is fresh, aligned and larger than its header.
    unsafe {
        header.write(ChunkHeader {
            next: ptr::null_mut(),
            free: 0,
        });
    }
    let _ = shared.try_with(spins, |state| {
        // SAFETY: as above; the list is only touched under the lock.
        unsafe { (*header).next = state.chunks };
        state.chunks = header;
    });
    unsafe { chunk.add(GRANULE) }
}

struct SharedState {
    heads: [*mut u8; CLASSES],
    /// Every chunk, through its header, so that a sweep can go through them.
    chunks: *mut ChunkHeader,
    /// A stack of unused bump regions left by exited threads. Each region starts with a header
    /// of two words: the next region and the address one past its end.
    regions: *mut u8,
}

struct Shared {
    lock: AtomicBool,
    state: UnsafeCell<SharedState>,
}

// SAFETY: `state` is only touched while `lock` is held.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared {
    lock: AtomicBool::new(false),
    state: UnsafeCell::new(SharedState {
        heads: [ptr::null_mut(); CLASSES],
        chunks: ptr::null_mut(),
        regions: ptr::null_mut(),
    }),
};

impl Shared {
    /// Takes the lock and runs `action`; gives up after `spins` failed attempts and returns `None`.
    fn try_with<R>(&self, spins: usize, action: impl FnOnce(&mut SharedState) -> R) -> Option<R> {
        let mut attempts = 0;
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            attempts += 1;
            if attempts > spins {
                return None;
            }
            std::hint::spin_loop();
        }
        // SAFETY: the spin lock gives exclusive access.
        let result = action(unsafe { &mut *self.state.get() });
        self.lock.store(false, Ordering::Release);
        Some(result)
    }
}

/// How many attempts a thread makes to take the shared lock before it gives up on that one
/// call. Every holder keeps the lock for a few instructions (a refill walks at most
/// `ADOPT_LIMIT` blocks), so this is practically never
/// reached; where a process exit runs thread-local destructors after the other threads were
/// killed, the lock may be held forever by a dead thread. The outcome of giving up depends on
/// the path: a retiring thread leaks its block or lists (already counted in `HELD_BYTES`), a live
/// spill keeps the list on the thread (and backs off before trying again), and a refill takes an
/// extra counted chunk instead of adopting free blocks.
const RETIRE_SPINS: usize = 1 << 22;

pub struct PoolAllocator;

#[inline]
fn class_of(size: usize) -> usize {
    size.max(1).div_ceil(GRANULE) - 1
}

#[inline]
fn is_small(layout: &Layout) -> bool {
    layout.size() <= MAX_SMALL && layout.align() <= GRANULE
}

/// Every free block stores the address of the next free block in its first word.
#[inline]
unsafe fn push(local: &mut Local, class: usize, block: *mut u8) {
    unsafe { push_in(local, class, block, &SHARED, RETIRE_SPINS) }
}

/// `push` against `shared`, waiting at most `spins` attempts when a spill needs its lock.
#[inline]
unsafe fn push_in(local: &mut Local, class: usize, block: *mut u8, shared: &Shared, spins: usize) {
    unsafe { block.cast::<*mut u8>().write(local.heads[class]) };
    local.heads[class] = block;
    local.counts[class] += 1;
    if local.counts[class] > local.spill_at[class] {
        unsafe { spill_from(local, class, shared, spins) };
    }
}

/// `spill` into `shared`, waiting at most `spins` attempts for its lock. If the lock cannot be
/// taken the detached half goes back on the thread's own list (nothing is lost; the next free
/// tries again), so a lock held forever by a thread that no longer runs cannot hang this one.
unsafe fn spill_from(local: &mut Local, class: usize, shared: &Shared, spins: usize) {
    if local.retired {
        unsafe { spill_retired(local, class, shared, spins) };
        return;
    }
    if ptr::eq(shared, &SHARED) && local.relief != RELIEF.load(Ordering::Relaxed) {
        // Everything goes, this list with it.
        unsafe { answer_relief(local, shared, spins) };
        if local.counts[class] <= local.spill_at[class] {
            return;
        }
    }
    let keep = SPILL_LIMIT / 2;
    let mut cursor = local.heads[class];
    for _ in 1..keep {
        cursor = unsafe { cursor.cast::<*mut u8>().read() };
    }
    let detached = unsafe { cursor.cast::<*mut u8>().read() };
    unsafe { cursor.cast::<*mut u8>().write(ptr::null_mut()) };
    let total = local.counts[class];
    local.counts[class] = keep;
    let mut tail = detached;
    loop {
        let next = unsafe { tail.cast::<*mut u8>().read() };
        if next.is_null() {
            break;
        }
        tail = next;
    }
    let handed = shared.try_with(spins, |state| {
        unsafe { tail.cast::<*mut u8>().write(state.heads[class]) };
        state.heads[class] = detached;
    });
    if handed.is_none() {
        // SAFETY: `cursor` is the last block of the kept list; `detached` is its former tail.
        unsafe { cursor.cast::<*mut u8>().write(detached) };
        local.counts[class] = total;
        // Do not wait and walk the list again on the very next free: try again when the list
        // has doubled its threshold. Nothing is lost, the thread just holds more for a while.
        local.spill_at[class] = local.spill_at[class].saturating_mul(2).max(total);
    } else {
        local.spill_at[class] = SPILL_LIMIT;
    }
}

/// A retired thread keeps nothing: the one block just freed goes to `shared`. If its lock cannot
/// be taken within `spins` attempts the block is leaked (it is already counted in `HELD_BYTES`).
unsafe fn spill_retired(local: &mut Local, class: usize, shared: &Shared, spins: usize) {
    let block = local.heads[class];
    local.heads[class] = ptr::null_mut();
    local.counts[class] = RETIRED_COUNT;
    let _ = shared.try_with(spins, |state| {
        // SAFETY: `block` is a free block of this class that no list holds any more.
        unsafe { block.cast::<*mut u8>().write(state.heads[class]) };
        state.heads[class] = block;
    });
}

/// Writes the header of an unused region `[start, end)` and pushes it on the shared stack.
/// The caller holds the shared lock and has checked the region is at least `MIN_REGION` long.
unsafe fn push_region(shared: &mut SharedState, start: *mut u8, end: *mut u8) {
    let header = start.cast::<*mut u8>();
    unsafe {
        header.write(shared.regions);
        header.add(1).write(end);
    }
    shared.regions = start;
}

/// Hands on the unused memory `[start, end)`, whatever its length (a multiple of `GRANULE`): as a
/// region, or as one block when it is too short to be one. Nothing is dropped, because a chunk with
/// bytes missing could never be found wholly free.
unsafe fn give_region(shared: &mut SharedState, start: *mut u8, end: *mut u8) {
    match (end as usize) - (start as usize) {
        0 => {}
        length if length >= MIN_REGION => unsafe { push_region(shared, start, end) },
        length => {
            let class = length / GRANULE - 1;
            // SAFETY: the memory is unused, aligned to `GRANULE`, and holds one block of the class.
            unsafe { start.cast::<*mut u8>().write(shared.heads[class]) };
            shared.heads[class] = start;
        }
    }
}

/// Pops a shared region of at least `size` bytes and returns its start and end. A smaller region
/// met on the way (each is under `MAX_SMALL` bytes) is not dropped: it is cut into blocks of the
/// largest class it holds and pushed on that free list, so it is reused and stays counted.
unsafe fn pop_region(shared: &mut SharedState, size: usize) -> Option<(*mut u8, *mut u8)> {
    while !shared.regions.is_null() {
        let start = shared.regions;
        let header = start.cast::<*mut u8>();
        let (next, end) = unsafe { (header.read(), header.add(1).read()) };
        shared.regions = next;
        let length = (end as usize) - (start as usize);
        if length >= size {
            return Some((start, end));
        }
        // Regions are at least `MIN_REGION` (one class-1 block), so a class always fits.
        let class = (length / GRANULE).min(CLASSES) - 1;
        // SAFETY: the region is unused memory of `length` bytes, aligned to `GRANULE`, and no
        // list holds it; its first `(class + 1) * GRANULE <= length` bytes become one free block.
        unsafe { start.cast::<*mut u8>().write(shared.heads[class]) };
        shared.heads[class] = start;
    }
    None
}

/// Hands the thread's free lists to `shared`, waiting at most `spins` attempts for its lock. The
/// thread keeps its bump region and goes on as before. If the lock cannot be taken the lists
/// stay where they are.
// Out of line: its lists take a frame the path of every free would otherwise set up.
#[cold]
#[inline(never)]
unsafe fn hand_over(local: &mut Local, shared: &Shared, spins: usize) {
    if local.retired {
        return;
    }
    let mut lists = [(ptr::null_mut::<u8>(), ptr::null_mut::<u8>()); CLASSES];
    for (class, list) in lists.iter_mut().enumerate() {
        let head = local.heads[class];
        if !head.is_null() {
            let mut tail = head;
            loop {
                // SAFETY: the list holds valid free blocks of this thread.
                let next = unsafe { tail.cast::<*mut u8>().read() };
                if next.is_null() {
                    break;
                }
                tail = next;
            }
            *list = (head, tail);
        }
    }
    let handed = shared.try_with(spins, |state| {
        for (class, &(head, tail)) in lists.iter().enumerate() {
            if !head.is_null() {
                // SAFETY: `tail` is the last block of a list no one else reaches.
                unsafe { tail.cast::<*mut u8>().write(state.heads[class]) };
                state.heads[class] = head;
            }
        }
    });
    if handed.is_some() {
        local.heads = [ptr::null_mut(); CLASSES];
        local.counts = [0; CLASSES];
        local.spill_at = [SPILL_LIMIT; CLASSES];
    }
}

/// Hands the free lists of the calling thread to the shared state when they hold at least
/// `RELEASE_BYTES`, so that memory a worker thread freed serves the other threads while the
/// worker waits for its next job. A worker calls it when a job ends.
pub fn release_thread_memory() {
    with_local(|local| {
        let held: usize = local
            .counts
            .iter()
            .enumerate()
            .map(|(class, count)| count.saturating_mul((class + 1) * GRANULE))
            .fold(0, usize::saturating_add);
        if !local.retired && held >= RELEASE_BYTES {
            // SAFETY: this is the calling thread's own storage, between allocator calls.
            unsafe { hand_over(local, &SHARED, RETIRE_SPINS) };
        }
    });
}

/// At a refill or a spill: when a sweep has run since this thread last looked, its free lists go
/// to the shared state, where the next sweep finds them.
#[inline]
unsafe fn answer_relief(local: &mut Local, shared: &Shared, spins: usize) {
    if !ptr::eq(shared, &SHARED) {
        return;
    }
    let relief = RELIEF.load(Ordering::Relaxed);
    if local.relief != relief {
        local.relief = relief;
        // SAFETY: as for `hand_over`.
        unsafe { hand_over(local, shared, spins) };
    }
}

/// Hands the exiting thread's free lists and unused bump region to the shared state, and sends
/// every later allocation or free on this thread straight there.
unsafe fn retire(local: &mut Local) {
    unsafe { retire_into(local, &SHARED, RETIRE_SPINS) }
}

/// `retire` into `shared`, waiting at most `spins` attempts for its lock. If the lock cannot be
/// taken the thread's lists and region are leaked: the thread is ending and the memory is
/// already counted in `HELD_BYTES`.
unsafe fn retire_into(local: &mut Local, shared: &Shared, spins: usize) {
    local.retired = true;
    LIVE_SMALL.fetch_add(local.delta, Ordering::Relaxed);
    local.delta = 0;
    let mut lists = [(ptr::null_mut::<u8>(), ptr::null_mut::<u8>()); CLASSES];
    for (class, list) in lists.iter_mut().enumerate() {
        let head = local.heads[class];
        if !head.is_null() {
            let mut tail = head;
            loop {
                let next = unsafe { tail.cast::<*mut u8>().read() };
                if next.is_null() {
                    break;
                }
                tail = next;
            }
            *list = (head, tail);
        }
        local.heads[class] = ptr::null_mut();
        local.counts[class] = RETIRED_COUNT;
    }
    let (start, end) = (local.bump, local.bump_end);
    local.bump = ptr::null_mut();
    local.bump_end = ptr::null_mut();
    let _ = shared.try_with(spins, |state| {
        for (class, &(head, tail)) in lists.iter().enumerate() {
            if !head.is_null() {
                unsafe { tail.cast::<*mut u8>().write(state.heads[class]) };
                state.heads[class] = head;
            }
        }
        unsafe { give_region(state, start, end) };
    });
}

/// A retired thread's allocation from `shared` (a shared free block, else a shared region, else
/// a new chunk held as a shared region), waiting at most `spins` attempts for its lock. If the lock
/// cannot be taken the block comes from a fresh chunk that is not shared (counted in
/// `HELD_BYTES`; the rest of it is leaked): the process may be exiting with the lock held by a
/// thread that no longer runs.
unsafe fn shared_alloc_from(class: usize, shared: &Shared, spins: usize) -> *mut u8 {
    let size = (class + 1) * GRANULE;
    let found = shared.try_with(spins, |state| {
        let block = state.heads[class];
        if !block.is_null() {
            state.heads[class] = unsafe { block.cast::<*mut u8>().read() };
            return Some(block);
        }
        if let Some((start, end)) = unsafe { pop_region(state, size) } {
            unsafe { give_region(state, start.add(size), end) };
            return Some(start);
        }
        None
    });
    if let Some(Some(block)) = found {
        return block;
    }
    let room = unsafe { new_chunk(shared, spins) };
    if room.is_null() {
        return ptr::null_mut();
    }
    if found.is_some() {
        // The lock was taken and nothing was there: share the rest of the chunk.
        let _ = shared.try_with(spins, |state| unsafe {
            push_region(state, room.add(size), room.add(CHUNK_ROOM));
        });
    }
    room
}

#[cold]
unsafe fn refill(local: &mut Local, class: usize) -> *mut u8 {
    unsafe { refill_from(local, class, &SHARED, RETIRE_SPINS) }
}

/// `refill` from `shared`, waiting at most `spins` attempts for each lock take. If the lock
/// cannot be taken nothing is adopted and the block comes from the thread's own region or a
/// fresh chunk (counted in `HELD_BYTES`), so a lock held forever cannot hang this thread.
unsafe fn refill_from(local: &mut Local, class: usize, shared: &Shared, spins: usize) -> *mut u8 {
    if local.retired {
        return unsafe { shared_alloc_from(class, shared, spins) };
    }
    unsafe { answer_relief(local, shared, spins) };
    // At most `ADOPT_LIMIT` blocks are taken, the rest stay shared. Taking the whole list would
    // make the next free spill nearly all of it back, and every refill and spill after that walk
    // it again: a program that freed a million blocks at once would walk a million blocks every
    // few thousand allocations.
    let adopted = shared
        .try_with(spins, |state| {
            let head = state.heads[class];
            if head.is_null() {
                return (head, 0);
            }
            let mut last = head;
            let mut count = 1usize;
            while count < ADOPT_LIMIT {
                let next = unsafe { last.cast::<*mut u8>().read() };
                if next.is_null() {
                    break;
                }
                last = next;
                count += 1;
            }
            state.heads[class] = unsafe { last.cast::<*mut u8>().read() };
            unsafe { last.cast::<*mut u8>().write(ptr::null_mut()) };
            (head, count)
        })
        .unwrap_or((ptr::null_mut(), 0));
    if !adopted.0.is_null() {
        let (adopted, count) = adopted;
        local.heads[class] = unsafe { adopted.cast::<*mut u8>().read() };
        local.counts[class] = count - 1;
        return adopted;
    }
    let size = (class + 1) * GRANULE;
    let left = (local.bump_end as usize) - (local.bump as usize);
    if left < size {
        if left > 0 {
            // What is left is one block of a smaller class.
            let smaller = left / GRANULE - 1;
            // SAFETY: the memory is unused and this thread's, `left` bytes long and aligned.
            unsafe { local.bump.cast::<*mut u8>().write(local.heads[smaller]) };
            local.heads[smaller] = local.bump;
            local.counts[smaller] += 1;
            local.bump = local.bump_end;
        }
        // Prefer the unused region a finished thread left over, or a chunk nothing lives in any
        // more, to a new chunk.
        let mut region = shared
            .try_with(spins, |state| unsafe { pop_region(state, size) })
            .flatten();
        if region.is_none() && ptr::eq(shared, &SHARED) && sweep_is_due() {
            unsafe { sweep(local, shared, spins) };
            region = shared
                .try_with(spins, |state| unsafe { pop_region(state, size) })
                .flatten();
        }
        if let Some((start, end)) = region {
            local.bump = start;
            local.bump_end = end;
        } else {
            let room = unsafe { new_chunk(shared, spins) };
            if room.is_null() {
                return ptr::null_mut();
            }
            local.bump = room;
            local.bump_end = unsafe { room.add(CHUNK_ROOM) };
        }
        ROOM_TAKEN.fetch_add(
            (local.bump_end as usize) - (local.bump as usize),
            Ordering::Relaxed,
        );
    }
    let block = local.bump;
    local.bump = unsafe { block.add(size) };
    block
}

/// Whether enough of the memory in chunks is free, and enough of it was cut into blocks since the last
/// sweep, for another to be worth its walk.
#[cold]
fn sweep_is_due() -> bool {
    let total = CHUNK_TOTAL.load(Ordering::Relaxed);
    if ROOM_TAKEN.load(Ordering::Relaxed) < total / 4 {
        return false;
    }
    let live = LIVE_SMALL.load(Ordering::Relaxed).max(0) as usize;
    let free = total.saturating_sub(live);
    free >= SWEEP_FREE_BYTES && free >= total / 3
}

/// Finds the chunks whose every byte is free and turns each into a region, room for blocks of any
/// size, and opens the chunks that are not wholly free but have `OPEN_FREE_BYTES` free: their
/// free blocks that lie side by side are joined into regions, so a chunk that one value keeps
/// alive serves other sizes with the rest of its room. It counts the free bytes of each chunk
/// from the free lists and regions of the shared state and of this thread, then takes the blocks
/// of those chunks off the lists. What another thread holds in its own lists is not seen, so its
/// blocks stay as they are; the sweep asks every thread to hand its lists on for the next one
/// (`RELIEF`).
///
/// The lists are taken out of the shared state while they are walked, so that no other thread waits
/// for the lock meanwhile; one that finds them empty takes a chunk of its own.
#[cold]
unsafe fn sweep(local: &mut Local, shared: &Shared, spins: usize) {
    if SWEEPING.swap(true, Ordering::Acquire) {
        return;
    }
    local.relief = RELIEF.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let taken = shared.try_with(spins, |state| {
        (
            std::mem::replace(&mut state.heads, [ptr::null_mut(); CLASSES]),
            std::mem::replace(&mut state.regions, ptr::null_mut()),
            state.chunks,
        )
    });
    let Some((mut heads, mut regions, chunks)) = taken else {
        SWEEPING.store(false, Ordering::Release);
        return;
    };
    // SAFETY (all of the walk): the lists hold valid free blocks and regions of chunks of this
    // allocator, reached by nobody else now: the shared ones were taken out under the lock and the
    // others are this thread's. Only a sweep touches `free`, and only one runs at a time. Chunks put
    // on the list of chunks meanwhile go before `chunks`, so the walk from there does not meet them,
    // and no block of theirs is in the lists taken.
    unsafe {
        let count = |mut block: *mut u8, class: usize| {
            while !block.is_null() {
                (*chunk_of(block)).free += (class + 1) * GRANULE;
                block = block.cast::<*mut u8>().read();
            }
        };
        for (class, (&taken, &own)) in heads.iter().zip(&local.heads).enumerate() {
            count(taken, class);
            count(own, class);
        }
        let mut region = regions;
        while !region.is_null() {
            let header = region.cast::<*mut u8>();
            (*chunk_of(region)).free += (header.add(1).read() as usize) - (region as usize);
            region = header.read();
        }
        // The chunks to open get a map each, a bit for each granule, and `free` names the map:
        // `OPENED + n` is the `n`th. `OPENED` is a bit no count of free bytes reaches.
        const OPENED: usize = 1 << (usize::BITS - 1);
        let mut opened = 0usize;
        let mut chunk = chunks;
        while !chunk.is_null() {
            let free = (*chunk).free;
            if (OPEN_FREE_BYTES..CHUNK_ROOM).contains(&free) {
                opened += 1;
            }
            chunk = (*chunk).next;
        }
        let map_layout = Layout::from_size_align_unchecked(opened.max(1) * CHUNK_MAP_BYTES, 8);
        let maps = if opened == 0 {
            ptr::null_mut()
        } else {
            System.alloc_zeroed(map_layout)
        };
        if !maps.is_null() {
            let mut next = 0usize;
            let mut chunk = chunks;
            while !chunk.is_null() {
                let free = (*chunk).free;
                if (OPEN_FREE_BYTES..CHUNK_ROOM).contains(&free) {
                    (*chunk).free = OPENED + next;
                    next += 1;
                }
                chunk = (*chunk).next;
            }
        }
        // Marks the granules of a free block of an opened chunk in the chunk's map.
        let mark = |block: *mut u8, bytes: usize| {
            let chunk = chunk_of(block);
            let index = (*chunk).free - OPENED;
            if index >= opened {
                return;
            }
            let map = maps.add(index * CHUNK_MAP_BYTES);
            let first = (block as usize - chunk as usize) / GRANULE;
            for granule in first..first + bytes / GRANULE {
                *map.add(granule / 8) |= 1 << (granule % 8);
            }
        };
        // Take the blocks and regions of the wholly free and of the opened chunks off the lists.
        // `bytes_of` gives the length of a block of the list.
        let keep = |head: &mut *mut u8, bytes_of: &dyn Fn(*mut u8) -> usize| {
            let mut kept = 0usize;
            let mut block = std::mem::replace(head, ptr::null_mut());
            let mut last: *mut u8 = ptr::null_mut();
            while !block.is_null() {
                let next = block.cast::<*mut u8>().read();
                let free = (*chunk_of(block)).free;
                if free < CHUNK_ROOM {
                    if last.is_null() {
                        *head = block;
                    } else {
                        last.cast::<*mut u8>().write(block);
                    }
                    last = block;
                    kept += 1;
                } else if free >= OPENED {
                    mark(block, bytes_of(block));
                }
                block = next;
            }
            if !last.is_null() {
                last.cast::<*mut u8>().write(ptr::null_mut());
            }
            (kept, last)
        };
        let mut lasts = [ptr::null_mut::<u8>(); CLASSES];
        for class in 0..CLASSES {
            let bytes = (class + 1) * GRANULE;
            lasts[class] = keep(&mut heads[class], &|_| bytes).1;
            local.counts[class] = keep(&mut local.heads[class], &|_| bytes).0;
        }
        let mut last_region = keep(&mut regions, &|region| {
            (region.cast::<*mut u8>().add(1).read() as usize) - (region as usize)
        })
        .1;
        // Every wholly free chunk becomes one region, every run of free granules of an opened
        // chunk a region or, where it is one granule, a block; and the counts go back to 0.
        let mut give = |start: *mut u8, end: *mut u8| {
            if (end as usize) - (start as usize) >= MIN_REGION {
                start.cast::<*mut u8>().write(regions);
                start.cast::<*mut u8>().add(1).write(end);
                regions = start;
                if last_region.is_null() {
                    last_region = start;
                }
            } else {
                start.cast::<*mut u8>().write(heads[0]);
                heads[0] = start;
                if lasts[0].is_null() {
                    lasts[0] = start;
                }
            }
        };
        let mut chunk = chunks;
        while !chunk.is_null() {
            let free = (*chunk).free;
            let base = chunk.cast::<u8>();
            if free == CHUNK_ROOM {
                give(base.add(GRANULE), base.add(CHUNK_BYTES));
            } else if free >= OPENED {
                let map = maps.add((free - OPENED) * CHUNK_MAP_BYTES);
                let granules = CHUNK_BYTES / GRANULE;
                let is_free = |granule: usize| *map.add(granule / 8) & (1 << (granule % 8)) != 0;
                let mut granule = 1;
                while granule < granules {
                    if !is_free(granule) {
                        granule += 1;
                        continue;
                    }
                    let first = granule;
                    while granule < granules && is_free(granule) {
                        granule += 1;
                    }
                    give(base.add(first * GRANULE), base.add(granule * GRANULE));
                }
            }
            (*chunk).free = 0;
            chunk = (*chunk).next;
        }
        if !maps.is_null() {
            System.dealloc(maps, map_layout);
        }
        // If the lock cannot be taken any more the process is exiting, and the lists are leaked.
        let _ = shared.try_with(spins, |state| {
            for class in 0..CLASSES {
                if !lasts[class].is_null() {
                    lasts[class].cast::<*mut u8>().write(state.heads[class]);
                    state.heads[class] = heads[class];
                }
            }
            if !last_region.is_null() {
                last_region.cast::<*mut u8>().write(state.regions);
                state.regions = regions;
            }
        });
    }
    ROOM_TAKEN.store(0, Ordering::Relaxed);
    SWEEPING.store(false, Ordering::Release);
}

unsafe impl GlobalAlloc for PoolAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !is_small(&layout) {
            return note_large(unsafe { System.alloc(layout) }, layout.size());
        }
        let class = class_of(layout.size());
        with_local(|local| {
            track_alloc(local, ((class + 1) * GRANULE) as isize);
            let head = local.heads[class];
            if head.is_null() {
                unsafe { refill(local, class) }
            } else {
                local.heads[class] = unsafe { head.cast::<*mut u8>().read() };
                local.counts[class] -= 1;
                head
            }
        })
    }

    #[inline]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if !is_small(&layout) {
            HELD_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
            if layout.size() >= RETURNED_BLOCK_BYTES {
                // SAFETY: the block is the caller's to free, `layout.size()` bytes long.
                unsafe { free_large(block, layout.size()) };
            }
            return unsafe { System.dealloc(block, layout) };
        }
        let class = class_of(layout.size());
        // SAFETY: `block` is a free block of this class.
        with_local(|local| {
            track_free(local, ((class + 1) * GRANULE) as isize);
            unsafe { push(local, class, block) }
        });
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !is_small(&layout) {
            return note_large(unsafe { System.alloc_zeroed(layout) }, layout.size());
        }
        let block = unsafe { self.alloc(layout) };
        if !block.is_null() {
            unsafe { ptr::write_bytes(block, 0, layout.size()) };
        }
        block
    }

    #[inline]
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (is_small(&layout), is_small(&new_layout)) {
            (false, false) => {
                let moved = unsafe { System.realloc(block, layout, new_size) };
                if !moved.is_null() {
                    HELD_BYTES.fetch_add(new_size, Ordering::Relaxed);
                    HELD_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
                }
                moved
            }
            (true, true) if class_of(layout.size()) == class_of(new_size) => block,
            _ => {
                let replacement = unsafe { self.alloc(new_layout) };
                if !replacement.is_null() {
                    unsafe {
                        ptr::copy_nonoverlapping(block, replacement, layout.size().min(new_size));
                        self.dealloc(block, layout);
                    }
                }
                replacement
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        held_bytes, live_bytes, pop_region, push_in, push_region, refill_from, retire, retire_into,
        shared_alloc_from, spill_from, spill_retired, Local, Shared, SharedState, ADOPT_LIMIT,
        CHUNK_BYTES, CLASSES, LOCAL, SPILL_LIMIT,
    };

    /// A private shared state whose lock is `locked`.
    fn private_shared(locked: bool) -> Shared {
        Shared {
            lock: std::sync::atomic::AtomicBool::new(locked),
            state: std::cell::UnsafeCell::new(SharedState {
                heads: [std::ptr::null_mut(); CLASSES],
                chunks: std::ptr::null_mut(),
                regions: std::ptr::null_mut(),
            }),
        }
    }

    /// `held_bytes` is process-wide and the other tests allocate at the same time, so each test
    /// here re-runs itself alone in a child process and measures there.
    fn isolated(name: &str) -> bool {
        if std::env::var_os("GUION_POOL_ALLOC_ISOLATED").is_some() {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1", "--nocapture"])
            .env("GUION_POOL_ALLOC_ISOLATED", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("test result: ok. 1 passed;"),
            "the child must run exactly the test {name}: {stdout}"
        );
        print!("{stdout}");
        false
    }

    #[test]
    fn a_finished_threads_chunk_is_reused() {
        if !isolated("pool_alloc::tests::a_finished_threads_chunk_is_reused") {
            return;
        }
        // Warm up so the first thread's own chunk is already counted.
        std::thread::spawn(|| drop(std::hint::black_box(vec![1u8; 64])))
            .join()
            .unwrap();
        for keep in [false, true] {
            let before = held_bytes();
            let mut kept = Vec::new();
            for _ in 0..200 {
                let block = std::thread::spawn(|| std::hint::black_box(vec![7u8; 64]))
                    .join()
                    .unwrap();
                if keep {
                    kept.push(block);
                }
            }
            let grown = held_bytes().saturating_sub(before);
            println!("keep={keep}: held bytes grew by {grown}");
            // Kept blocks stay live, so only the chunks, not the blocks, are bounded: 200 kept
            // 64-byte blocks fit in one chunk.
            assert!(
                grown <= 4 * CHUNK_BYTES,
                "keep={keep}: 200 finished threads grew held bytes by {grown}"
            );
            assert!(kept.iter().all(|block| block.iter().all(|&byte| byte == 7)));
        }
    }

    #[test]
    fn memory_freed_on_another_thread_after_its_owner_exited_is_reusable() {
        if !isolated(
            "pool_alloc::tests::memory_freed_on_another_thread_after_its_owner_exited_is_reusable",
        ) {
            return;
        }
        let made = std::thread::spawn(|| {
            (0..1_000u64)
                .map(|i| vec![i; 1 + (i % 30) as usize])
                .collect::<Vec<_>>()
        })
        .join()
        .unwrap();
        // The thread that made these blocks is gone; free them here and from a third thread,
        // then allocate again and check nothing was damaged.
        let (here, there) = made.split_at(500);
        let there = there.to_vec();
        std::thread::spawn(move || drop(there)).join().unwrap();
        for (i, block) in here.iter().enumerate() {
            assert!(block.iter().all(|&value| value == i as u64));
        }
        drop(made);
        // A thread that starts now must find the exited thread's memory through the shared
        // state: it takes no new chunk for the same amount of small allocations.
        let before_fresh = held_bytes();
        std::thread::spawn(|| {
            let again: Vec<Vec<u64>> = (0..1_000u64)
                .map(|i| vec![i; 1 + (i % 30) as usize])
                .collect();
            for (i, block) in again.iter().enumerate() {
                assert!(block.iter().all(|&value| value == i as u64));
            }
        })
        .join()
        .unwrap();
        let fresh_growth = held_bytes().saturating_sub(before_fresh);
        println!("fresh thread grew held bytes by {fresh_growth}");
        assert!(
            fresh_growth < CHUNK_BYTES,
            "fresh thread grew by {fresh_growth}"
        );
        let before = held_bytes();
        for round in 0..50u64 {
            let again: Vec<Vec<u64>> = (0..1_000u64)
                .map(|i| vec![i + round; 1 + (i % 30) as usize])
                .collect();
            for (i, block) in again.iter().enumerate() {
                assert!(block.iter().all(|&value| value == i as u64 + round));
            }
        }
        assert!(held_bytes().saturating_sub(before) <= 4 * CHUNK_BYTES);
    }

    #[test]
    fn a_retiring_thread_that_cannot_take_the_shared_lock_leaks_and_returns() {
        if !isolated(
            "pool_alloc::tests::a_retiring_thread_that_cannot_take_the_shared_lock_leaks_and_returns",
        ) {
            return;
        }
        // The lock is held by "a thread that was killed": retiring must give up, not spin.
        let shared = Shared {
            lock: std::sync::atomic::AtomicBool::new(true),
            state: std::cell::UnsafeCell::new(SharedState {
                heads: [std::ptr::null_mut(); CLASSES],
                chunks: std::ptr::null_mut(),
                regions: std::ptr::null_mut(),
            }),
        };
        let block = Box::leak(Box::new([0usize; 2])).as_mut_ptr().cast::<u8>();
        let mut local = Local::EMPTY;
        local.heads[0] = block;
        local.counts[0] = 1;
        let before = held_bytes();
        // SAFETY: `local` is a private `Local` whose list is one valid, leaked block.
        unsafe { retire_into(&mut local, &shared, 1_000) };
        assert!(local.retired);
        assert!(local.heads.iter().all(|head| head.is_null()));
        assert_eq!(held_bytes(), before);
        // Nothing reached the shared state, and the lock is still the other holder's.
        assert!(shared.lock.load(std::sync::atomic::Ordering::Relaxed));
        // SAFETY: the lock is held by nobody who touches the state in this test.
        let state = unsafe { &*shared.state.get() };
        assert!(state.heads.iter().all(|head| head.is_null()) && state.regions.is_null());
    }

    #[test]
    fn a_retired_thread_that_cannot_take_the_shared_lock_leaks_a_freed_block() {
        if !isolated(
            "pool_alloc::tests::a_retired_thread_that_cannot_take_the_shared_lock_leaks_a_freed_block",
        ) {
            return;
        }
        let shared = private_shared(true);
        let block = Box::leak(Box::new([0usize; 2])).as_mut_ptr().cast::<u8>();
        let mut local = Local::EMPTY;
        local.retired = true;
        local.heads[0] = block;
        local.counts[0] = 1;
        let before = held_bytes();
        // SAFETY: `local` is a private `Local` whose list is one valid, leaked block.
        unsafe { spill_retired(&mut local, 0, &shared, 1_000) };
        assert!(local.heads[0].is_null());
        assert_eq!(held_bytes(), before);
        assert!(shared.lock.load(std::sync::atomic::Ordering::Relaxed));
        // SAFETY: the lock is held by nobody who touches the state in this test.
        let state = unsafe { &*shared.state.get() };
        assert!(state.heads.iter().all(|head| head.is_null()));
        // With the lock free, the same call hands the block on.
        let shared = private_shared(false);
        local.heads[0] = block;
        unsafe { spill_retired(&mut local, 0, &shared, 1_000) };
        let state = unsafe { &*shared.state.get() };
        assert_eq!(state.heads[0], block);
    }

    #[test]
    fn a_retired_thread_that_cannot_take_the_shared_lock_allocates_from_a_fresh_chunk() {
        if !isolated(
            "pool_alloc::tests::a_retired_thread_that_cannot_take_the_shared_lock_allocates_from_a_fresh_chunk",
        ) {
            return;
        }
        let shared = private_shared(true);
        let before = held_bytes();
        // SAFETY: `shared` is private and nothing else frees what it returns.
        let block = unsafe { shared_alloc_from(3, &shared, 1_000) };
        assert!(!block.is_null());
        // SAFETY: the block is 64 bytes of a fresh chunk.
        unsafe { std::ptr::write_bytes(block, 0xAB, 64) };
        assert_eq!(held_bytes(), before + CHUNK_BYTES);
        assert!(shared.lock.load(std::sync::atomic::Ordering::Relaxed));
        // SAFETY: the lock is held by nobody who touches the state in this test.
        let state = unsafe { &*shared.state.get() };
        assert!(state.heads.iter().all(|head| head.is_null()) && state.regions.is_null());
    }

    /// Runs `work` on a spawned thread against `shared` and returns its result, or fails the test
    /// if it takes over a second. On timeout the lock is released so the stuck thread can finish.
    fn within_a_second<R: Send + 'static>(
        shared: &'static Shared,
        work: impl FnOnce(&'static Shared) -> R + Send + 'static,
    ) -> R {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work(shared));
        });
        match receiver.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(result) => result,
            Err(_) => {
                shared
                    .lock
                    .store(false, std::sync::atomic::Ordering::Release);
                panic!("the call kept waiting for the shared lock");
            }
        }
    }

    /// Bytes other threads of the test process may count or give back while a check runs (the
    /// waiting thread and the thread being started and retired). Far below `CHUNK_BYTES`, so a
    /// chunk that went missing or was counted twice still fails.
    const BACKGROUND_BYTES: isize = 16 * 1024;

    /// How far the counted bytes moved since `before`, signed.
    fn held_delta(before: usize) -> isize {
        held_bytes() as isize - before as isize
    }

    /// `delta` is `expected` give or take what other threads did meanwhile.
    fn about(delta: isize, expected: usize) -> bool {
        (delta - expected as isize).abs() < BACKGROUND_BYTES
    }

    /// A 16-byte block straight from the system allocator, so building a list does not touch the
    /// counted pool.
    fn system_block() -> *mut u8 {
        use std::alloc::GlobalAlloc;
        // SAFETY: the layout is valid and non-zero.
        let block = unsafe {
            std::alloc::System.alloc(std::alloc::Layout::from_size_align(16, 16).unwrap())
        };
        assert!(!block.is_null());
        block
    }

    /// A list of `length` blocks in class 0 of `local`.
    fn fill(local: &mut Local, length: usize) {
        for _ in 0..length {
            let block = system_block();
            // SAFETY: `block` is a valid block no list holds.
            unsafe { block.cast::<*mut u8>().write(local.heads[0]) };
            local.heads[0] = block;
            local.counts[0] += 1;
        }
    }

    /// Blocks of `size` bytes, `bytes` in all, each filled with a pattern of its own.
    fn patterned(size: usize, bytes: usize) -> Vec<Vec<u8>> {
        (0..bytes / size)
            .map(|at| vec![(at % 251) as u8; size])
            .collect()
    }

    fn intact(blocks: &[Vec<u8>]) -> bool {
        blocks
            .iter()
            .enumerate()
            .all(|(at, block)| block.iter().all(|&byte| byte == (at % 251) as u8))
    }

    #[test]
    fn memory_freed_by_one_size_serves_the_next() {
        if !isolated("pool_alloc::tests::memory_freed_by_one_size_serves_the_next") {
            return;
        }
        const PHASE: usize = 24 * 1024 * 1024;
        let before = held_bytes();
        // A value that outlives the phases pins only the chunk it lies in.
        let mut kept = Vec::new();
        for size in (16..=512).step_by(16) {
            let blocks = patterned(size, PHASE);
            assert!(intact(&blocks), "blocks of {size} bytes overlap");
            kept.push(blocks[blocks.len() / 2].clone());
        }
        let grown = held_bytes().saturating_sub(before);
        println!("32 phases of {PHASE} bytes grew held bytes by {grown}");
        assert!(grown < 3 * PHASE, "held bytes grew by {grown}");
        assert_eq!(kept.len(), 32);
    }

    /// A chunk that one value keeps alive serves other sizes with the rest of its room: after
    /// 64-byte blocks fill 32 MB and all but one in every chunk are freed, 256-byte blocks of
    /// the same total fit in the room they left.
    #[test]
    fn a_chunk_one_value_keeps_alive_serves_other_sizes() {
        if !isolated("pool_alloc::tests::a_chunk_one_value_keeps_alive_serves_other_sizes") {
            return;
        }
        const BYTES: usize = 32 * 1024 * 1024;
        let before = held_bytes();
        let mut small = patterned(64, BYTES);
        let per_chunk = CHUNK_BYTES / 64;
        // One block in each chunk's worth stays.
        let mut kept = Vec::new();
        for (at, block) in small.drain(..).enumerate() {
            if at % per_chunk == per_chunk / 2 {
                kept.push((at, block));
            }
        }
        let filled = held_bytes().saturating_sub(before);
        // Other sizes, each in turn, as much again: every sweep finds the last size's room.
        for size in [256usize, 128, 512, 48] {
            let blocks = patterned(size, BYTES * 3 / 4);
            assert!(intact(&blocks), "blocks of {size} bytes overlap");
        }
        assert!(kept
            .iter()
            .all(|(at, block)| block.iter().all(|&byte| byte == (at % 251) as u8)));
        let grown = held_bytes().saturating_sub(before);
        println!("{filled} bytes held after the first size, {grown} after four more");
        assert!(
            grown < filled + filled / 2,
            "held bytes grew from {filled} to {grown}"
        );
    }

    /// What a thread that goes on living freed is handed on when it says its job is over, and
    /// another thread then allocates from it without taking new chunks.
    #[test]
    fn a_waiting_thread_releases_what_it_freed() {
        if !isolated("pool_alloc::tests::a_waiting_thread_releases_what_it_freed") {
            return;
        }
        // Fewer blocks of each size than a list holds before it spills, so nothing the worker
        // frees leaves it on its own.
        let make = || -> Vec<Vec<u8>> {
            (16..=512)
                .step_by(16)
                .flat_map(|size| (0..SPILL_LIMIT / 2).map(move |at| vec![(at % 251) as u8; size]))
                .collect()
        };
        let bytes: usize = (16..=512)
            .step_by(16)
            .map(|size| size * (SPILL_LIMIT / 2))
            .sum();
        let (job, jobs) = std::sync::mpsc::channel::<Vec<Vec<u8>>>();
        let (done, finished) = std::sync::mpsc::channel::<()>();
        // The worker frees what it is sent and then waits, as a pool thread does.
        let worker = std::thread::spawn(move || {
            while let Ok(blocks) = jobs.recv() {
                drop(blocks);
                super::release_thread_memory();
                done.send(()).unwrap();
            }
        });
        let blocks = make();
        let before = held_bytes();
        job.send(blocks).unwrap();
        finished.recv().unwrap();
        // The same again, on this thread, while the worker still lives.
        let again = make();
        assert_eq!(again.len(), 32 * (SPILL_LIMIT / 2));
        let grown = held_bytes().saturating_sub(before);
        println!("{bytes} bytes freed by the worker; held bytes grew by {grown}");
        assert!(grown < bytes / 8, "held bytes grew by {grown}");
        drop(job);
        worker.join().unwrap();
    }

    #[test]
    fn threads_that_allocate_and_free_during_sweeps_keep_their_values() {
        if !isolated(
            "pool_alloc::tests::threads_that_allocate_and_free_during_sweeps_keep_their_values",
        ) {
            return;
        }
        let before = held_bytes();
        let (sender, receiver) = std::sync::mpsc::channel::<Vec<Vec<u8>>>();
        let receiver = std::sync::Mutex::new(receiver);
        std::thread::scope(|scope| {
            for worker in 0..4usize {
                let sender = sender.clone();
                scope.spawn(move || {
                    for round in 0..24usize {
                        let size = 16 * (1 + (worker * 7 + round * 5) % 32);
                        let blocks = patterned(size, 6 * 1024 * 1024);
                        assert!(intact(&blocks), "blocks of {size} bytes overlap");
                        // Half are freed by another thread than the one that made them.
                        if round % 2 == 0 {
                            sender.send(blocks).unwrap();
                        }
                    }
                });
            }
            drop(sender);
            for _ in 0..2 {
                let receiver = &receiver;
                scope.spawn(move || loop {
                    let next = receiver.lock().unwrap().recv();
                    let Ok(blocks) = next else { return };
                    assert!(
                        intact(&blocks),
                        "a value changed on its way to another thread"
                    );
                });
            }
        });
        let grown = held_bytes().saturating_sub(before);
        println!("held bytes grew by {grown}");
    }

    #[test]
    fn a_refill_takes_a_bounded_part_of_a_long_shared_list() {
        // A long shared list (as a program that freed a great many blocks at once leaves) is
        // taken a part at a time, so neither the refill nor the next spill walks all of it.
        let shared: &'static Shared = Box::leak(Box::new(private_shared(false)));
        let total = 5 * ADOPT_LIMIT + 3;
        let mut giver = Local::EMPTY;
        fill(&mut giver, total);
        // SAFETY: `shared` is private and unlocked; `giver`'s list is `total` valid blocks.
        unsafe {
            let state = &mut *shared.state.get();
            state.heads[0] = giver.heads[0];
        }
        let mut local = Local::EMPTY;
        let mut taken = 0;
        while taken < total {
            // SAFETY: `local` is private.
            let block = unsafe { refill_from(&mut local, 0, shared, 1_000) };
            assert!(!block.is_null());
            let got = local.counts[0] + 1;
            assert!(got <= ADOPT_LIMIT, "a refill took {got} blocks");
            let mut length = 0;
            let mut cursor = local.heads[0];
            while !cursor.is_null() {
                length += 1;
                // SAFETY: the list is made of valid blocks.
                cursor = unsafe { cursor.cast::<*mut u8>().read() };
            }
            assert_eq!(length, local.counts[0], "the count matches the list");
            taken += got;
            local.heads[0] = std::ptr::null_mut();
            local.counts[0] = 0;
        }
        assert_eq!(taken, total, "every shared block is taken once");
        // SAFETY: nobody else touches the private state.
        assert!(unsafe { &*shared.state.get() }.heads[0].is_null());
    }

    #[test]
    fn spill_and_refill_give_up_when_shared_lock_is_held() {
        if !isolated("pool_alloc::tests::spill_and_refill_give_up_when_shared_lock_is_held") {
            return;
        }
        use std::sync::atomic::Ordering;
        let shared: &'static Shared = Box::leak(Box::new(private_shared(true)));
        let blocks = SPILL_LIMIT + 1;

        // Spill: a live thread with a full list; the lock is held, so the list stays local.
        let (kept, count, grown) = within_a_second(shared, move |shared| {
            let mut local = Local::EMPTY;
            fill(&mut local, blocks);
            let before = held_bytes();
            // SAFETY: `local` is private and its list is `blocks` valid blocks.
            unsafe { spill_from(&mut local, 0, shared, 1_000) };
            let grown = held_delta(before);
            let mut length = 0;
            let mut cursor = local.heads[0];
            while !cursor.is_null() {
                length += 1;
                // SAFETY: the list is made of valid blocks.
                cursor = unsafe { cursor.cast::<*mut u8>().read() };
            }
            (length, local.counts[0], grown)
        });
        assert_eq!(
            (kept, count),
            (blocks, blocks),
            "nothing lost, nothing shared"
        );
        assert!(about(grown, 0), "no counted bytes moved: {grown}");
        // SAFETY: nobody touches the state while the lock is held.
        assert!(unsafe { &*shared.state.get() }
            .heads
            .iter()
            .all(|head| head.is_null()));

        // Refill: nothing can be adopted, so the block comes from a fresh, counted chunk.
        let grown = within_a_second(shared, |shared| {
            let mut local = Local::EMPTY;
            let before = held_bytes();
            // SAFETY: `local` is private.
            let block = unsafe { refill_from(&mut local, 3, shared, 1_000) };
            assert!(!block.is_null());
            assert!(
                !local.bump.is_null(),
                "the rest of the chunk stays with the thread"
            );
            held_delta(before)
        });
        assert!(
            about(grown, CHUNK_BYTES),
            "one fresh chunk counted: {grown}"
        );

        // With the lock free again the same spill hands the surplus on, and the bytes balance.
        shared.lock.store(false, Ordering::Release);
        let (count, grown) = within_a_second(shared, move |shared| {
            let mut local = Local::EMPTY;
            fill(&mut local, blocks);
            let before = held_bytes();
            unsafe { spill_from(&mut local, 0, shared, 1_000) };
            (local.counts[0], held_delta(before))
        });
        assert_eq!(count, SPILL_LIMIT / 2);
        assert!(about(grown, 0), "the bytes balance: {grown}");
        // SAFETY: the lock is free and no call is running.
        assert!(!unsafe { &*shared.state.get() }.heads[0].is_null());
    }

    #[test]
    fn a_failed_spill_backs_off_instead_of_retrying_on_every_free() {
        if !isolated(
            "pool_alloc::tests::a_failed_spill_backs_off_instead_of_retrying_on_every_free",
        ) {
            return;
        }
        use std::sync::atomic::Ordering;
        let shared: &'static Shared = Box::leak(Box::new(private_shared(true)));
        // A long wait per attempt: a free that retried the spill every time would take 1,000
        // waits of tens of milliseconds each.
        let spins = 1 << 16;
        let (count, grown) = within_a_second(shared, move |shared| {
            let mut local = Local::EMPTY;
            fill(&mut local, SPILL_LIMIT);
            let before = held_bytes();
            for _ in 0..1_000 {
                let block = system_block();
                // SAFETY: `block` is a valid block no list holds; `local` is private.
                unsafe { push_in(&mut local, 0, block, shared, spins) };
            }
            (local.counts[0], held_delta(before))
        });
        assert_eq!(
            count,
            SPILL_LIMIT + 1_000,
            "nothing lost while the lock is held"
        );
        assert!(
            about(grown, 0),
            "no counted bytes appeared or vanished: {grown}"
        );

        // With the lock free again the list spills once it passes its pushed-out threshold, the
        // threshold goes back to SPILL_LIMIT, and the bytes still balance.
        shared.lock.store(false, Ordering::Release);
        let (count, spill_at, grown) = within_a_second(shared, move |shared| {
            let mut local = Local::EMPTY;
            fill(&mut local, SPILL_LIMIT);
            let before = held_bytes();
            let block = system_block();
            // First failure to move the threshold is simulated by a held lock.
            shared.lock.store(true, Ordering::Release);
            unsafe { push_in(&mut local, 0, block, shared, 1_000) };
            assert!(
                local.spill_at[0] > SPILL_LIMIT,
                "a failed spill pushes the threshold out"
            );
            shared.lock.store(false, Ordering::Release);
            // Push until the list shrinks: that is the spill that took the lock.
            loop {
                let length = local.counts[0];
                let block = system_block();
                unsafe { push_in(&mut local, 0, block, shared, 1_000) };
                if local.counts[0] < length {
                    break;
                }
            }
            (local.counts[0], local.spill_at[0], held_delta(before))
        });
        assert_eq!(
            count,
            SPILL_LIMIT / 2,
            "the list spilled once the lock was free"
        );
        assert_eq!(
            spill_at, SPILL_LIMIT,
            "a successful spill resets the threshold"
        );
        assert!(about(grown, 0), "the bytes balance: {grown}");
    }

    #[test]
    fn a_region_too_small_for_the_request_is_kept_as_free_blocks() {
        if !isolated("pool_alloc::tests::a_region_too_small_for_the_request_is_kept_as_free_blocks")
        {
            return;
        }
        let small = Box::leak(Box::new([0u128; 3])).as_mut_ptr().cast::<u8>(); // 48 bytes
        let big = Box::leak(Box::new([0u128; 32])).as_mut_ptr().cast::<u8>(); // 512 bytes
        let mut state = SharedState {
            chunks: std::ptr::null_mut(),
            heads: [std::ptr::null_mut(); CLASSES],
            regions: std::ptr::null_mut(),
        };
        let before = held_bytes();
        // SAFETY: both regions are leaked, 16-aligned and at least `MIN_REGION` long.
        unsafe {
            push_region(&mut state, big, big.add(512));
            push_region(&mut state, small, small.add(48));
        }
        // SAFETY: as above; `state` is private.
        let got = unsafe { pop_region(&mut state, 256) };
        assert_eq!(got, Some((big, unsafe { big.add(512) })));
        // The 48-byte region was met first and became one free 48-byte block (class 2).
        assert_eq!(state.heads[2], small);
        assert!(state.regions.is_null());
        assert_eq!(held_bytes(), before);
    }

    #[test]
    fn a_retired_thread_allocates_and_frees_through_the_shared_state() {
        if !isolated(
            "pool_alloc::tests::a_retired_thread_allocates_and_frees_through_the_shared_state",
        ) {
            return;
        }
        std::thread::spawn(|| {
            // Some memory of the thread's own first, so retiring hands lists and a region on.
            let own: Vec<Vec<u8>> = (0..300).map(|i| vec![i as u8; 1 + i % 500]).collect();
            drop(own);
            // SAFETY: this thread's own storage, and no allocator call is in progress.
            LOCAL.with(|local| unsafe { retire(&mut *local.get()) });
            let before = held_bytes();
            for round in 0..40usize {
                let blocks: Vec<Vec<u8>> = (0..400usize)
                    .map(|i| {
                        let size = 1 + (i * 37 + round * 11) % 512;
                        vec![(i + round) as u8; size]
                    })
                    .collect();
                for (i, block) in blocks.iter().enumerate() {
                    assert_eq!(block.len(), 1 + (i * 37 + round * 11) % 512);
                    assert!(block.iter().all(|&byte| byte == (i + round) as u8));
                }
            }
            let grown = held_bytes().saturating_sub(before);
            println!("retired thread grew held bytes by {grown}");
            assert!(grown <= 2 * CHUNK_BYTES, "grew by {grown}");
            // Far more than the shared state holds: new chunks come in through `shared_alloc_from`
            // (the first pass), and what is freed is found again (the second).
            for (pass, expected_chunks) in [(0, 1..=6usize), (1, 0..=0usize)] {
                let before = held_bytes();
                let blocks: Vec<Vec<u8>> = (0..2_000usize)
                    .map(|i| vec![(i + pass) as u8; 496 + i % 16])
                    .collect();
                for (i, block) in blocks.iter().enumerate() {
                    assert!(block.iter().all(|&byte| byte == (i + pass) as u8));
                }
                drop(blocks);
                let chunks = held_bytes().saturating_sub(before) / CHUNK_BYTES;
                println!("pass {pass}: {chunks} new chunks");
                assert!(
                    expected_chunks.contains(&chunks),
                    "pass {pass}: {chunks} chunks"
                );
            }
            // It kept nothing of its own after retiring.
            LOCAL.with(|local| {
                // SAFETY: this thread's own storage, no allocator call in progress.
                let local = unsafe { &*local.get() };
                assert!(local.retired);
                assert!(local.heads.iter().all(|head| head.is_null()));
                assert!(local.bump.is_null());
            });
        })
        .join()
        .unwrap();
    }

    /// `live_bytes` counts the small blocks in use, not the chunks they came from: blocks freed
    /// stop counting while their chunks stay held, and the next ones allocated count again.
    #[test]
    fn live_bytes_follow_blocks_in_use_and_not_chunks() {
        if !isolated("pool_alloc::tests::live_bytes_follow_blocks_in_use_and_not_chunks") {
            return;
        }
        let blocks = 200_000;
        let start = live_bytes();
        let held_start = held_bytes();
        let first: Vec<Box<[u8; 48]>> = (0..blocks).map(|_| Box::new([1u8; 48])).collect();
        let used = live_bytes() - start;
        assert!(used >= blocks * 48 - 262_144, "in use {used}");
        assert!(used <= blocks * 56 + 262_144, "in use {used}");
        drop(first);
        let after_free = live_bytes() - start.min(live_bytes());
        assert!(after_free <= 262_144, "after the free {after_free}");
        // The chunks are still held; allocating again takes them back and is counted again.
        let held_full = held_bytes();
        assert!(held_full + 262_144 >= held_start + blocks * 40);
        let second: Vec<Box<[u8; 48]>> = (0..blocks).map(|_| Box::new([2u8; 48])).collect();
        assert!(held_bytes() - held_full <= 2 * CHUNK_BYTES + blocks * 8);
        let again = live_bytes() - start.min(live_bytes());
        assert!(again >= blocks * 48 - 262_144, "in use again {again}");
        drop(second);
    }
}
