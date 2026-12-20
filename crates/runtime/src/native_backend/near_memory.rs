//! Memory for machine code that stays within reach of itself, for x86-64.
//!
//! A call from one compiled function to another holds the distance as a signed 32-bit number, so
//! the two must lie within 2 GiB of each other. Cranelift's own provider maps every function
//! wherever the system likes, and a process that maps gigabytes meanwhile (a stack for deep
//! recursion, a large array on another thread) can push two functions further apart than that,
//! at which Cranelift panics. Here a program's code lies in one reserved range of addresses,
//! shorter than that reach. Reserving takes no memory: pages are made usable as code arrives,
//! and what is left of the range is given back when the code is finished.
//!
//! On 64-bit ARM a call that does not reach goes through a stub Cranelift writes after the
//! function, so Cranelift's provider serves there.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cranelift_jit::{BranchProtection, JITMemoryKind, JITMemoryProvider};
use cranelift_module::{ModuleError, ModuleResult};

/// The range asked for first, half of a call's reach; where a limit on address space refuses it,
/// smaller ones are tried, down to `LEAST_RANGE`.
const RANGE: usize = 1 << 30;
const LEAST_RANGE: usize = 32 << 20;

/// Pages are made usable this many bytes at a time, so that small functions share the call.
const STEP: usize = 256 << 10;

#[derive(Clone, Copy, PartialEq)]
enum Use {
    Code,
    ReadOnly,
    Writable,
}

/// Neighbouring allocations of one use: whole pages from `start`, filled up to `end`.
struct Run {
    usage: Use,
    start: usize,
    end: usize,
}

pub(crate) struct NearMemory {
    base: *mut u8,
    /// Bytes of the range still reserved.
    length: usize,
    /// Bytes from `base` that can be written.
    usable: usize,
    page: usize,
    runs: Vec<Run>,
    finished: bool,
    /// Set when an allocation found no room: functions are then missing that others call.
    ran_out: Arc<AtomicBool>,
}

// SAFETY: the range belongs to this value alone, and the pointers it hands out are Cranelift's
// to use from whichever thread holds the module.
unsafe impl Send for NearMemory {}

impl NearMemory {
    /// Reserves a range, or `None` when the system gives not even the smallest.
    pub(crate) fn new(ran_out: Arc<AtomicBool>) -> Option<Self> {
        let mut length = RANGE;
        while length >= LEAST_RANGE {
            if let Some(memory) = Self::with_length(length, ran_out.clone()) {
                return Some(memory);
            }
            length /= 2;
        }
        None
    }

    fn with_length(length: usize, ran_out: Arc<AtomicBool>) -> Option<Self> {
        let page = system::page_size()?;
        let length = length.checked_next_multiple_of(page)?;
        Some(Self {
            base: system::reserve(length)?,
            length,
            usable: 0,
            page,
            runs: Vec::new(),
            finished: false,
            ran_out,
        })
    }

    /// The offset of `size` new bytes for `usage`, usable for writing, or `None` without room.
    fn place(&mut self, size: usize, align: usize, usage: Use) -> Option<io::Result<usize>> {
        if self.finished || align > self.page {
            return None;
        }
        let filled = self.runs.last().map_or(0, |run| run.end);
        let same = self.runs.last().is_some_and(|run| run.usage == usage);
        // Another use starts on a page of its own, since protection is by the page.
        let start = filled.checked_next_multiple_of(if same { align } else { self.page })?;
        let end = start.checked_add(size).filter(|end| *end <= self.length)?;
        if end > self.usable {
            let wanted = end.checked_next_multiple_of(STEP)?.min(self.length);
            // SAFETY: both offsets are page multiples within the range this value reserved.
            let made =
                unsafe { system::make_writable(self.base.add(self.usable), wanted - self.usable) };
            if let Err(error) = made {
                return Some(Err(error));
            }
            self.usable = wanted;
        }
        if same {
            self.runs.last_mut()?.end = end;
        } else {
            self.runs.push(Run { usage, start, end });
        }
        Some(Ok(start))
    }
}

impl JITMemoryProvider for NearMemory {
    fn allocate(&mut self, size: usize, align: u64, kind: JITMemoryKind) -> io::Result<*mut u8> {
        let usage = match kind {
            JITMemoryKind::Executable => Use::Code,
            JITMemoryKind::ReadOnly => Use::ReadOnly,
            JITMemoryKind::Writable => Use::Writable,
        };
        let placed = usize::try_from(align)
            .ok()
            .filter(|align| align.is_power_of_two())
            .and_then(|align| self.place(size, align, usage))
            .unwrap_or_else(|| Err(io::Error::from(io::ErrorKind::OutOfMemory)));
        match placed {
            // SAFETY: `place` answers with an offset within the range.
            Ok(offset) => Ok(unsafe { self.base.add(offset) }),
            Err(error) => {
                self.ran_out.store(true, Ordering::Relaxed);
                Err(error)
            }
        }
    }

    unsafe fn free_memory(&mut self) {
        if self.length > 0 {
            // SAFETY: the caller promises that nothing uses the range any more.
            unsafe { system::release(self.base, self.length) };
        }
        self.length = 0;
        self.usable = 0;
        self.runs.clear();
        self.finished = true;
    }

    /// Protects what was allocated and gives the rest of the range back. Guion finishes a module
    /// once, so there is nothing to allocate after this.
    fn finalize(&mut self, _branch_protection: BranchProtection) -> ModuleResult<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        let failed = |err| ModuleError::Allocation { err };
        for run in &self.runs {
            if run.usage == Use::Writable || run.start == run.end {
                continue;
            }
            let length = run.end.next_multiple_of(self.page) - run.start;
            // SAFETY: the run's whole pages lie in the usable part of the range, and no other
            // use shares them. An x86-64 processor sees code written before this without a
            // cache flush.
            unsafe { system::protect(self.base.add(run.start), length, run.usage == Use::Code) }
                .map_err(failed)?;
        }
        let filled = self.runs.last().map_or(0, |run| run.end);
        let kept = filled.next_multiple_of(self.page);
        if kept < self.length {
            // SAFETY: nothing was ever handed out above `kept`.
            unsafe { system::give_back_tail(self.base, kept, self.length) };
            self.length = if cfg!(windows) { self.length } else { kept };
        }
        Ok(())
    }
}

impl Drop for NearMemory {
    /// Finished code stays mapped, as with Cranelift's provider, because a function pointer may
    /// outlive the module. A module that never finished ran nothing.
    fn drop(&mut self) {
        if !self.finished {
            // SAFETY: no address in the range was ever given out as a function.
            unsafe { self.free_memory() };
        }
    }
}

#[cfg(unix)]
mod system {
    use std::io;

    pub(super) fn page_size() -> Option<usize> {
        // SAFETY: sysconf has no preconditions.
        usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
            .ok()
            .filter(|page| page.is_power_of_two())
    }

    pub(super) fn reserve(length: usize) -> Option<*mut u8> {
        // SAFETY: a fresh mapping at an address the system chooses, with no access.
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        (base != libc::MAP_FAILED).then_some(base.cast())
    }

    unsafe fn set(at: *mut u8, length: usize, access: libc::c_int) -> io::Result<()> {
        // SAFETY: the caller passes whole pages of a mapping it owns.
        if unsafe { libc::mprotect(at.cast(), length, access) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) unsafe fn make_writable(at: *mut u8, length: usize) -> io::Result<()> {
        // SAFETY: as the caller promises.
        unsafe { set(at, length, libc::PROT_READ | libc::PROT_WRITE) }
    }

    pub(super) unsafe fn protect(at: *mut u8, length: usize, code: bool) -> io::Result<()> {
        let execute = if code { libc::PROT_EXEC } else { 0 };
        // SAFETY: as the caller promises.
        unsafe { set(at, length, libc::PROT_READ | execute) }
    }

    pub(super) unsafe fn give_back_tail(base: *mut u8, kept: usize, length: usize) {
        // SAFETY: the caller owns the mapping and uses nothing above `kept`.
        unsafe { libc::munmap(base.add(kept).cast(), length - kept) };
    }

    pub(super) unsafe fn release(base: *mut u8, length: usize) {
        // SAFETY: as the caller promises.
        unsafe { libc::munmap(base.cast(), length) };
    }
}

#[cfg(windows)]
mod system {
    use std::io;

    use windows_sys::Win32::System::Memory::{
        VirtualAlloc, VirtualFree, VirtualProtect, MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE,
        MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};

    pub(super) fn page_size() -> Option<usize> {
        // SAFETY: `info` is a plain structure GetSystemInfo fills in.
        let page = unsafe {
            let mut info: SYSTEM_INFO = std::mem::zeroed();
            GetSystemInfo(&mut info);
            info.dwPageSize as usize
        };
        page.is_power_of_two().then_some(page)
    }

    pub(super) fn reserve(length: usize) -> Option<*mut u8> {
        // SAFETY: a fresh reservation at an address the system chooses, with no memory behind it.
        let base = unsafe { VirtualAlloc(std::ptr::null(), length, MEM_RESERVE, PAGE_NOACCESS) };
        (!base.is_null()).then_some(base.cast())
    }

    pub(super) unsafe fn make_writable(at: *mut u8, length: usize) -> io::Result<()> {
        // SAFETY: the caller passes whole pages of a reservation it owns.
        if unsafe { VirtualAlloc(at.cast(), length, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) unsafe fn protect(at: *mut u8, length: usize, code: bool) -> io::Result<()> {
        let access = if code {
            PAGE_EXECUTE_READ
        } else {
            PAGE_READONLY
        };
        let mut old = 0;
        // SAFETY: the caller passes whole committed pages it owns.
        if unsafe { VirtualProtect(at.cast(), length, access, &mut old) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// A reservation is released only as a whole, so this returns the memory and keeps the
    /// addresses, which cost nothing.
    pub(super) unsafe fn give_back_tail(base: *mut u8, kept: usize, length: usize) {
        // SAFETY: the caller owns the reservation and uses nothing above `kept`.
        unsafe { VirtualFree(base.add(kept).cast(), length - kept, MEM_DECOMMIT) };
    }

    pub(super) unsafe fn release(base: *mut u8, _length: usize) {
        // SAFETY: `base` is the reservation's own address, as the caller promises.
        unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(length: usize) -> (NearMemory, Arc<AtomicBool>) {
        let ran_out = Arc::new(AtomicBool::new(false));
        let memory = NearMemory::with_length(length, ran_out.clone()).expect("a range");
        (memory, ran_out)
    }

    #[test]
    fn allocations_are_aligned_apart_and_writable_in_one_range() {
        let (mut memory, ran_out) = memory(RANGE);
        let mut last_end = memory.base as usize;
        for size in (1..4000).step_by(7) {
            let at = memory
                .allocate(size, 16, JITMemoryKind::Executable)
                .unwrap();
            assert_eq!(at as usize % 16, 0);
            assert!(at as usize >= last_end);
            // SAFETY: `size` bytes were just allocated at `at`.
            unsafe { at.write_bytes(0xc3, size) };
            last_end = at as usize + size;
        }
        assert!(last_end - (memory.base as usize) < RANGE);
        assert!(!ran_out.load(Ordering::Relaxed));
    }

    #[test]
    fn finished_code_runs_and_other_uses_keep_their_access() {
        let (mut memory, _) = memory(RANGE);
        let data = memory.allocate(8, 8, JITMemoryKind::Writable).unwrap();
        let code = memory.allocate(6, 16, JITMemoryKind::Executable).unwrap();
        let constant = memory.allocate(8, 8, JITMemoryKind::ReadOnly).unwrap();
        // SAFETY: the three allocations above, still writable. The code is `mov eax, 42; ret`.
        unsafe {
            code.copy_from([0xb8, 42, 0, 0, 0, 0xc3].as_ptr(), 6);
            constant.cast::<u64>().write(7);
        }
        memory.finalize(BranchProtection::None).unwrap();
        // SAFETY: `code` is a finished function of no arguments, `data` is still writable.
        unsafe {
            let function: extern "C" fn() -> i32 = std::mem::transmute(code);
            assert_eq!(function(), 42);
            data.cast::<u64>().write(9);
            assert_eq!(
                constant.cast::<u64>().read() + data.cast::<u64>().read(),
                16
            );
        }
        assert!(memory.allocate(1, 1, JITMemoryKind::Executable).is_err());
        // SAFETY: nothing above is used again.
        unsafe { memory.free_memory() };
    }

    #[test]
    fn a_full_range_is_an_error_that_is_remembered() {
        let (mut memory, ran_out) = memory(1 << 20);
        memory
            .allocate(1 << 20, 16, JITMemoryKind::Executable)
            .unwrap();
        assert!(!ran_out.load(Ordering::Relaxed));
        assert!(memory.allocate(1, 1, JITMemoryKind::Executable).is_err());
        assert!(ran_out.load(Ordering::Relaxed));
    }
}
