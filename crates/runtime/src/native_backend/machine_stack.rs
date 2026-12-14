//! A machine stack sized from the call depth limit, for native recursion.
//!
//! Every native call goes one level deeper and checks the call depth limit before it descends,
//! so native frames on the machine stack are at most `limit - depth` levels of the largest
//! compiled frame. When the limit allows more levels than the thread's own stack is sure to
//! hold, an outermost native call switches to a stack of this thread's own, mapped with a guard
//! page below it, large enough for every level the limit allows plus room for the host code a
//! native function calls (`HOST_MARGIN_BYTES`). A native call made while already on that stack
//! (the host calling machine code again from inside it) first checks that what is left is
//! enough for its own levels; when it is not, the call is not made in machine code and the
//! interpreter, whose frames are not on the machine stack, runs it. The depth limit is then
//! enforced exactly by the depth checks machine code already makes, on either stack.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many threads are running native code on a stack of their own: while none is, a native
/// call needs no look at this thread's state to know it is on the thread's own stack.
static OWN_STACKS: AtomicUsize = AtomicUsize::new(0);

/// The frame record (saved frame pointer and return address) above the frame pointer, which
/// Cranelift's `frame_to_fp_offset` does not count, with room for stack arguments.
pub(crate) const FRAME_RECORD_BYTES: usize = 64;

/// Room left for the host code native functions call at the deepest level: as much as a
/// program's main thread has on its own.
const HOST_MARGIN_BYTES: usize = 8 << 20;

/// Whether this target can run machine code on a stack of its own: Unix and Windows on 64-bit
/// ARM and x86. On Windows the stack is a `VirtualAlloc` mapping with a guard page, and the
/// thread's stack bounds in its TEB are switched with it, so that stack probes and the system's
/// stack overflow handling see the stack the code runs on.
pub(crate) const SUPPORTED: bool = cfg!(all(
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
));

/// The stack bytes a native call at `depth` needs when every level until `limit` may be taken,
/// each level at most `level_bytes`.
pub(crate) fn bytes_needed(depth: usize, limit: usize, level_bytes: usize) -> Option<usize> {
    limit
        .saturating_sub(depth)
        .saturating_add(1)
        .checked_mul(level_bytes)?
        .checked_add(HOST_MARGIN_BYTES)
}

struct MappedStack {
    base: *mut u8,
    length: usize,
    guard: usize,
}

impl Drop for MappedStack {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: `base` and `length` are the mapping `map` made, and nothing runs on it now.
        unsafe {
            libc::munmap(self.base.cast(), self.length);
        }
        #[cfg(windows)]
        // SAFETY: `base` is the allocation `map` made, and nothing runs on it now.
        unsafe {
            windows_sys::Win32::System::Memory::VirtualFree(
                self.base.cast(),
                0,
                windows_sys::Win32::System::Memory::MEM_RELEASE,
            );
        }
    }
}

thread_local! {
    static STACK: RefCell<Option<MappedStack>> = const { RefCell::new(None) };
    /// The lowest usable address of the stack this thread is running native code on, or 0 when
    /// it runs on its own stack.
    static FLOOR: Cell<usize> = const { Cell::new(0) };
}

#[cfg(unix)]
fn map(usable: usize) -> Option<MappedStack> {
    // SAFETY: sysconf has no preconditions.
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
        .ok()
        .filter(|page| *page > 0)?;
    let usable = usable.checked_next_multiple_of(page)?;
    let length = usable.checked_add(page)?;
    #[cfg(target_os = "linux")]
    let flags = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;
    #[cfg(not(target_os = "linux"))]
    let flags = libc::MAP_PRIVATE | libc::MAP_ANON;
    // SAFETY: an anonymous private mapping at an address the system chooses.
    let base = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            length,
            libc::PROT_READ | libc::PROT_WRITE,
            flags,
            -1,
            0,
        )
    };
    if base == libc::MAP_FAILED {
        return None;
    }
    let stack = MappedStack {
        base: base.cast(),
        length,
        guard: page,
    };
    // SAFETY: the first page of the mapping just made becomes the guard.
    if unsafe { libc::mprotect(base, page, libc::PROT_NONE) } != 0 {
        return None;
    }
    Some(stack)
}

#[cfg(windows)]
fn map(usable: usize) -> Option<MappedStack> {
    use windows_sys::Win32::System::Memory::{
        VirtualAlloc, VirtualProtect, MEM_COMMIT, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: `info` is a plain structure GetSystemInfo fills in.
    let page = unsafe {
        let mut info: SYSTEM_INFO = std::mem::zeroed();
        GetSystemInfo(&mut info);
        info.dwPageSize as usize
    };
    if page == 0 {
        return None;
    }
    let usable = usable.checked_next_multiple_of(page)?;
    let length = usable.checked_add(page)?;
    // SAFETY: a fresh committed allocation at an address the system chooses. Committed in full,
    // so a stack probe never meets a page that is only reserved.
    let base = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            length,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if base.is_null() {
        return None;
    }
    let stack = MappedStack {
        base: base.cast(),
        length,
        guard: page,
    };
    let mut old = 0;
    // SAFETY: the first page of the allocation just made becomes the guard: an access to it
    // faults instead of running into whatever lies below.
    if unsafe { VirtualProtect(base, page, PAGE_NOACCESS, &mut old) } == 0 {
        return None;
    }
    Some(stack)
}

#[cfg(not(any(unix, windows)))]
fn map(_usable: usize) -> Option<MappedStack> {
    None
}

/// Whether this thread is running native code on a stack of its own.
#[inline]
pub(crate) fn on_own_stack() -> bool {
    OWN_STACKS.load(Ordering::Relaxed) != 0 && floor_is_set()
}

/// Out of line, so that the thread-local lookup is not made (or hoisted) on every native call.
#[cold]
#[inline(never)]
fn floor_is_set() -> bool {
    FLOOR.with(Cell::get) != 0
}

/// Runs `call` with at least `needed` bytes of machine stack below it, or returns `None` without
/// running it when that cannot be had.
pub(crate) fn with_stack<R>(needed: usize, call: impl FnOnce() -> R) -> Option<R> {
    let here = std::hint::black_box(0_u8);
    let position = std::ptr::addr_of!(here) as usize;
    let floor = FLOOR.with(Cell::get);
    if floor != 0 {
        return (position.saturating_sub(floor) >= needed).then(call);
    }
    if !SUPPORTED {
        return None;
    }
    let top = STACK.with(|slot| {
        let mut slot = slot.borrow_mut();
        // Room for the host frames between this call and a native call made from inside it,
        // which checks for `needed` of its own.
        let size = needed.checked_add(HOST_MARGIN_BYTES)?;
        let large_enough = slot
            .as_ref()
            .is_some_and(|stack| stack.length - stack.guard >= size);
        if !large_enough {
            // The old stack is not in use: nothing runs on it while this thread is on its own.
            *slot = None;
            *slot = Some(map(size)?);
        }
        let stack = slot.as_ref()?;
        Some((
            stack.base as usize + stack.length,
            stack.base as usize + stack.guard,
            stack.base as usize,
        ))
    });
    let (top, floor, base) = top?;
    let mut call = Some(call);
    let mut result = None;
    let mut run = || result = call.take().map(|call| call());
    let mut run: &mut dyn FnMut() = &mut run;
    // Counted before this thread's floor is set, so a nested call on this thread always sees it.
    OWN_STACKS.fetch_add(1, Ordering::Relaxed);
    FLOOR.with(|cell| cell.set(floor));
    // SAFETY: `top` is the 16-byte-aligned end of a live mapping this thread owns, which stays
    // mapped until the call returns (a nested call never replaces it: it sees `FLOOR`).
    unsafe {
        switch_and_call(
            StackBounds { top, floor, base },
            std::ptr::addr_of_mut!(run).cast(),
            trampoline,
        );
    }
    FLOOR.with(|cell| cell.set(0));
    OWN_STACKS.fetch_sub(1, Ordering::Relaxed);
    result
}

/// The stack a call switches to: its 16-byte-aligned top, its lowest usable address (above the
/// guard page) and the start of its allocation.
#[allow(dead_code)]
struct StackBounds {
    top: usize,
    floor: usize,
    base: usize,
}

extern "C" fn trampoline(data: *mut std::ffi::c_void) {
    // SAFETY: `data` is the `&mut dyn FnMut()` `with_stack` passes, live for the call.
    let run = unsafe { &mut *data.cast::<&mut dyn FnMut()>() };
    run();
}

#[cfg(all(unix, target_arch = "aarch64"))]
unsafe fn switch_and_call(
    stack: StackBounds,
    data: *mut std::ffi::c_void,
    function: extern "C" fn(*mut std::ffi::c_void),
) {
    // x20 is callee-saved, so it holds the old stack pointer across the call.
    unsafe {
        std::arch::asm!(
            "mov x20, sp",
            "mov sp, {top}",
            "blr {function}",
            "mov sp, x20",
            top = in(reg) stack.top,
            function = in(reg) function,
            in("x0") data,
            out("x20") _,
            clobber_abi("C"),
        );
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
unsafe fn switch_and_call(
    stack: StackBounds,
    data: *mut std::ffi::c_void,
    function: extern "C" fn(*mut std::ffi::c_void),
) {
    // r12 is callee-saved, so it holds the old stack pointer across the call.
    unsafe {
        std::arch::asm!(
            "mov r12, rsp",
            "mov rsp, {top}",
            "call {function}",
            "mov rsp, r12",
            top = in(reg) stack.top,
            function = in(reg) function,
            in("rdi") data,
            out("r12") _,
            clobber_abi("C"),
        );
    }
}

// On Windows the thread's TEB holds the bounds of its stack (`StackBase` at 0x08, `StackLimit` at
// 0x10, `DeallocationStack` at 0x1478), which stack probes (`__chkstk`) and the system's stack
// overflow handling read. They are set to the new stack for the call and put back after it.
// Untested on Windows: this machine cannot run it; it is checked to compile.

#[cfg(all(windows, target_arch = "x86_64"))]
unsafe fn switch_and_call(
    stack: StackBounds,
    data: *mut std::ffi::c_void,
    function: extern "C" fn(*mut std::ffi::c_void),
) {
    // r12 to r15 are callee-saved: they hold the old stack pointer and TEB bounds across the
    // call. The call gets the 32 bytes of shadow space the Windows x64 convention gives it.
    unsafe {
        std::arch::asm!(
            "mov r12, rsp",
            "mov r13, qword ptr gs:[0x08]",
            "mov r14, qword ptr gs:[0x10]",
            "mov r15, qword ptr gs:[0x1478]",
            "mov qword ptr gs:[0x08], {top}",
            "mov qword ptr gs:[0x10], {floor}",
            "mov qword ptr gs:[0x1478], {base}",
            "mov rsp, {top}",
            "sub rsp, 32",
            "call {function}",
            "mov rsp, r12",
            "mov qword ptr gs:[0x08], r13",
            "mov qword ptr gs:[0x10], r14",
            "mov qword ptr gs:[0x1478], r15",
            top = in(reg) stack.top,
            floor = in(reg) stack.floor,
            base = in(reg) stack.base,
            function = in(reg) function,
            in("rcx") data,
            out("r12") _,
            out("r13") _,
            out("r14") _,
            out("r15") _,
            clobber_abi("C"),
        );
    }
}

#[cfg(all(windows, target_arch = "aarch64"))]
unsafe fn switch_and_call(
    stack: StackBounds,
    data: *mut std::ffi::c_void,
    function: extern "C" fn(*mut std::ffi::c_void),
) {
    // x18 holds the TEB; x20 to x23 are callee-saved and hold the old stack pointer and bounds.
    unsafe {
        std::arch::asm!(
            "mov x20, sp",
            "ldr x21, [x18, #0x08]",
            "ldr x22, [x18, #0x10]",
            "ldr x23, [x18, #0x1478]",
            "str {top}, [x18, #0x08]",
            "str {floor}, [x18, #0x10]",
            "str {base}, [x18, #0x1478]",
            "mov sp, {top}",
            "blr {function}",
            "mov sp, x20",
            "str x21, [x18, #0x08]",
            "str x22, [x18, #0x10]",
            "str x23, [x18, #0x1478]",
            top = in(reg) stack.top,
            floor = in(reg) stack.floor,
            base = in(reg) stack.base,
            function = in(reg) function,
            in("x0") data,
            out("x20") _,
            out("x21") _,
            out("x22") _,
            out("x23") _,
            clobber_abi("C"),
        );
    }
}

#[cfg(not(all(
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
unsafe fn switch_and_call(
    _stack: StackBounds,
    data: *mut std::ffi::c_void,
    function: extern "C" fn(*mut std::ffi::c_void),
) {
    // Never reached: `with_stack` returns before switching where `SUPPORTED` is false.
    function(data);
}
