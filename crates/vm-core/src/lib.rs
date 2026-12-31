//! Portable core of the Guion production bytecode VM.
//!
//! This crate owns the instruction loop, frame stack, value semantics, call-depth and
//! instruction budgets, and the artifact verifier. Everything that touches the outside
//! world is requested through [`VmHost`]; `guion-runtime` implements it with the native
//! filesystem, database, HTTP, calendar, and process services, and [`PortableHost`]
//! implements it for environments such as WebAssembly by rejecting those operations.

use guion_model::{
    Artifact, BigInt, CodecFunction, CryptoFunction, ExternalFunction, FileErrorValue, Float64,
    FsFunction, HttpErrorValue, JsonErrorValue, MathFunction, Op, RegexFunction, RuntimeError,
    ShareAcrossThreads, Shared, SharedJson, SharedText, Span, TaskErrorValue, TextMap, Type, Value,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet, VecDeque},
    fmt::Write as _,
    mem::size_of,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Instant,
};

pub use coop::{BlockAction, ItemUsage, OffloadItem, OffloadRequest, TaskExit, STEPS_PER_MS};
pub mod array;
mod array_compute;
mod array_frames;
pub mod brotli;
#[allow(
    clippy::needless_range_loop,
    clippy::manual_memcpy,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
pub mod bzip2;
mod collection_host;
mod coop;
mod intbits;
pub mod json_decode;
mod json_host;
pub mod labels;
mod list_host;
mod persist;
mod show;
pub use collection_host::{
    list_bytes, map_copy_bytes, read_collection, run_collection_instruction, update_collection,
};
pub use json_host::run_json_instruction;
pub use list_host::{apply_list_function, run_list_instruction};
pub use show::{apply_show, assertion_error, show_arity};
mod text_host;
pub use text_host::{run_radix_instruction, run_text_case_instruction};
pub mod compress;
#[allow(clippy::too_many_arguments)]
pub mod compress_ops;
mod constant_host;
pub use constant_host::ConstantHost;
pub mod csv_table;
pub mod data;
pub use guion_deflate as deflate;
mod frames_arrow;
mod frames_hdf;
mod frames_hdf_pack;
pub mod frames_host;
mod frames_html_table;
mod frames_json;
mod frames_kernels;
mod frames_orc;
mod frames_packed;
mod frames_sas;
mod frames_text;
mod frames_xlsx;
mod frames_xml;
pub use frames_text::pickle_texts_in;
pub mod lz4;
pub mod lz4_frame;
#[allow(
    clippy::needless_range_loop,
    clippy::manual_memcpy,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
pub mod lzma;
mod pure_host;
pub mod snappy;
pub mod strptime;
pub use pure_host::{
    entropy_error_value, file_error_result, http_error, run_pure_instruction,
    runtime_service_resource, runtime_text_path, service_error_value, service_result_value,
    PureServices, HTTP_TEXT_LIMIT,
};
pub mod json_projection;
pub mod json_try;
mod matmul;
pub mod ordering;
pub mod parallel;
pub use parallel::{run_beside_pool, run_on_pool};
pub mod calendar_host;
pub mod document_host;
pub mod html_host;
mod register;

/// The longest function the register interpreter runs in its caller's frame.
pub const INLINED_CALL_INSTRUCTIONS: usize = register::INLINE_MAX_INSTRUCTIONS;
pub mod services;
pub mod toml_json;
mod verify;
pub mod xml_host;
pub mod yaml;
pub mod zip;
pub mod zstd;
pub use persist::{SharedSlots, SharedStack};
pub use verify::{stack_shapes, verify, FlowState, StackShape};

pub use register::{
    build_register_programs, inlined_call_counts, RegisterProgram, RegisterPrograms,
};

/// Byte offsets of every `TEXT_INDEX_STRIDE`th scalar of the text most recently searched,
/// so repeated `text_find` calls over one long text seek in constant time instead of
/// rescanning from the start. The cache holds the text alive, so its address cannot be reused.
struct TextScalarIndex {
    text: SharedText,
    ascii: bool,
    scalars: usize,
    checkpoints: Vec<usize>,
    /// The scalar and byte position of the last match, so a search that moves forward
    /// from it walks only the scalars in between.
    cursor: (usize, usize),
    /// The searcher for the needle most recently looked for in this text.
    finder: Option<guion_bytes_search::Finder>,
}

const TEXT_INDEX_STRIDE: usize = 64;
/// Room reserved when appending to a text local first makes it growable.
pub const TEXT_APPEND_MIN_CAPACITY: usize = 32;
/// Texts shorter than this are scanned directly; indexing them would cost more than it saves.
const TEXT_INDEX_MIN_BYTES: usize = 4096;

thread_local! {
    static TEXT_INDEX_CACHE: std::cell::RefCell<Option<TextScalarIndex>> =
        const { std::cell::RefCell::new(None) };
}

impl TextScalarIndex {
    fn new(text: &SharedText) -> Self {
        let ascii = text.is_ascii();
        let mut checkpoints = Vec::new();
        let mut scalars = text.len();
        if !ascii {
            scalars = 0;
            for (byte_index, _) in text.char_indices() {
                if scalars.is_multiple_of(TEXT_INDEX_STRIDE) {
                    checkpoints.push(byte_index);
                }
                scalars += 1;
            }
        }
        Self {
            text: SharedText::clone(text),
            ascii,
            scalars,
            checkpoints,
            cursor: (0, 0),
            finder: None,
        }
    }

    fn byte_offset(&self, scalar: usize) -> Option<usize> {
        if scalar > self.scalars {
            return None;
        }
        if self.ascii || scalar == self.scalars {
            return Some(if self.ascii { scalar } else { self.text.len() });
        }
        let (mut base_scalar, mut base) = (
            scalar - scalar % TEXT_INDEX_STRIDE,
            self.checkpoints[scalar / TEXT_INDEX_STRIDE],
        );
        if (base_scalar..=scalar).contains(&self.cursor.0) {
            (base_scalar, base) = self.cursor;
        }
        self.text[base..]
            .char_indices()
            .nth(scalar - base_scalar)
            .map(|(offset, _)| base + offset)
    }

    fn find(&mut self, needle: &str, from: usize) -> Option<Option<usize>> {
        let byte_start = self.byte_offset(from)?;
        if self
            .finder
            .as_ref()
            .is_none_or(|finder| finder.needle() != needle.as_bytes())
        {
            self.finder = Some(guion_bytes_search::Finder::new(needle));
        }
        let finder = self.finder.as_ref().expect("finder was just stored");
        let Some(offset) = finder.find(&self.text.as_bytes()[byte_start..]) else {
            return Some(None);
        };
        let found = if self.ascii {
            from + offset
        } else {
            from + self.text[byte_start..byte_start + offset].chars().count()
        };
        self.cursor = (found, byte_start + offset);
        Some(Some(found))
    }
}

/// Finds `needle` in `text` at or after the Unicode scalar index `from`.
/// Returns `None` when `from` is past the end, `Some(None)` when there is no
/// match, and the scalar index of the first match otherwise.
pub fn text_find_scalar(text: &SharedText, needle: &str, from: usize) -> Option<Option<usize>> {
    if text.len() >= TEXT_INDEX_MIN_BYTES {
        return TEXT_INDEX_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if !cache
                .as_ref()
                .is_some_and(|index| SharedText::ptr_eq(&index.text, text))
            {
                // The cache outlives the program on this thread and keeps a reference to the
                // text, which other threads may hold too, so it is counted atomically.
                text.share_across_threads();
                *cache = Some(TextScalarIndex::new(text));
            }
            cache
                .as_mut()
                .expect("text scalar index was just stored")
                .find(needle, from)
        });
    }
    let ascii = text.char_count() == text.len();
    let byte_start = if ascii || from == 0 {
        (from <= text.len()).then_some(from)?
    } else {
        match text.char_indices().nth(from) {
            Some((byte_index, _)) => byte_index,
            None if text.char_count() == from => text.len(),
            None => return None,
        }
    };
    let haystack = &text.as_bytes()[byte_start..];
    // A one-byte needle (a separator) is the common case; skip building a substring searcher.
    let found = match needle.as_bytes() {
        [byte] if haystack.len() <= 32 => haystack.iter().position(|candidate| candidate == byte),
        [byte] => guion_bytes_search::find_byte(*byte, haystack),
        needle => guion_bytes_search::find(haystack, needle),
    };
    Some(found.map(|offset| {
        if ascii {
            from + offset
        } else {
            from + text[byte_start..byte_start + offset].chars().count()
        }
    }))
}

/// The Unicode scalar at `index` as its own text, or `None` past the end. ASCII text is
/// indexed by byte, and ASCII scalars share one immortal text each.
pub fn text_scalar_at(text: &SharedText, index: usize) -> Option<SharedText> {
    let scalar = if text.char_count() == text.len() {
        text.as_bytes().get(index).map(|&byte| char::from(byte))
    } else {
        text.chars().nth(index)
    };
    scalar.map(shared_text_scalar)
}

/// The byte range of the scalars `start..end` (with `start <= end`), or `None` when `end` is
/// past the end. ASCII text is indexed by byte.
pub fn text_scalar_range(text: &SharedText, start: usize, end: usize) -> Option<(usize, usize)> {
    let length = text.char_count();
    if end > length {
        return None;
    }
    if length == text.len() {
        return Some((start, end));
    }
    let byte_at = |scalar: usize| {
        text.char_indices()
            .nth(scalar)
            .map_or(text.len(), |(byte, _)| byte)
    };
    let byte_start = byte_at(start);
    let byte_end = byte_start
        + text[byte_start..]
            .char_indices()
            .nth(end - start)
            .map_or(text.len() - byte_start, |(byte, _)| byte);
    Some((byte_start, byte_end))
}

/// Byte offsets of the non-overlapping matches of a non-empty `needle`, left to right, or
/// `None` when there are more than `limit` of them.
pub fn text_match_offsets(text: &str, needle: &str, limit: usize) -> Option<Vec<usize>> {
    let mut offsets = Vec::new();
    for offset in guion_bytes_search::find_iter(text.as_bytes(), needle.as_bytes()) {
        if offsets.len() == limit {
            return None;
        }
        offsets.push(offset);
    }
    Some(offsets)
}

/// The fields between the delimiter matches at `offsets`, as `text.split(delimiter)` would.
pub fn text_split_at(text: &str, offsets: &[usize], delimiter_len: usize) -> Vec<Value> {
    let mut fields = Vec::with_capacity(offsets.len() + 1);
    let mut start = 0;
    for &offset in offsets {
        fields.push(Value::Text(SharedText::from(&text[start..offset])));
        start = offset + delimiter_len;
    }
    fields.push(Value::Text(SharedText::from(&text[start..])));
    fields
}

/// The number of non-overlapping matches of a non-empty `needle`.
pub fn text_match_count(text: &str, needle: &str) -> usize {
    guion_bytes_search::find_iter(text.as_bytes(), needle.as_bytes()).count()
}

/// `text` with every match of a non-empty `needle` replaced, as `text.replace(needle,
/// replacement)` would; `total` is the result length in bytes.
pub fn text_replace_all(text: &str, needle: &str, replacement: &str, total: usize) -> SharedText {
    let mut replaced = String::with_capacity(total);
    let mut start = 0;
    for offset in guion_bytes_search::find_iter(text.as_bytes(), needle.as_bytes()) {
        replaced.push_str(&text[start..offset]);
        replaced.push_str(replacement);
        start = offset + needle.len();
    }
    replaced.push_str(&text[start..]);
    SharedText::from(replaced)
}

/// Joins a `List[Text]` value, or returns `None` when an item is not text or the result
/// would exceed the item or text-size ceilings. Callers report the specific error.
pub fn text_join_checked(
    values: &[Value],
    delimiter: &str,
    max_collection_items: usize,
    max_text_bytes: usize,
) -> Option<String> {
    if values.len() > max_collection_items {
        return None;
    }
    let mut total = delimiter
        .len()
        .checked_mul(values.len().saturating_sub(1))?;
    for value in values {
        let Value::Text(text) = value else {
            return None;
        };
        total = total.checked_add(text.len())?;
    }
    if total > max_text_bytes {
        return None;
    }
    let mut joined = String::with_capacity(total);
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            joined.push_str(delimiter);
        }
        if let Value::Text(text) = value {
            joined.push_str(text);
        }
    }
    Some(joined)
}

/// The guest allocation charged for a `List[Text]` of `count` items whose text totals
/// `text_bytes`. Native code charges the same amount when it stores such a list.
pub fn text_list_allocation(count: usize, text_bytes: usize) -> usize {
    size_of::<Vec<Value>>()
        .saturating_add(count.saturating_mul(size_of::<Value>() + size_of::<String>()))
        .saturating_add(text_bytes)
}

pub fn shared_text_scalar(scalar: char) -> SharedText {
    if !scalar.is_ascii() {
        return SharedText::from(scalar.to_string());
    }

    static ASCII_SCALARS: OnceLock<[OnceLock<SharedText>; 128]> = OnceLock::new();
    let scalars = ASCII_SCALARS.get_or_init(|| std::array::from_fn(|_| OnceLock::new()));
    SharedText::clone(
        scalars[scalar as usize]
            .get_or_init(|| SharedText::immortal(scalar.encode_utf8(&mut [0; 4]))),
    )
}

/// Size and depth limits the shared VM enforces while executing guest code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VmLimits {
    pub allocation_limit_bytes: usize,
    pub call_depth_limit: usize,
    pub output_limit_bytes: usize,
    pub max_integer_digits: usize,
    pub max_text_bytes: usize,
    pub max_collection_items: usize,
    pub max_file_bytes: usize,
}

impl Default for VmLimits {
    fn default() -> Self {
        Self {
            allocation_limit_bytes: DEFAULT_ALLOCATION_LIMIT_BYTES,
            call_depth_limit: 128,
            output_limit_bytes: 1_000_000,
            max_integer_digits: 4096,
            max_text_bytes: 1_000_000,
            max_collection_items: 100_000,
            max_file_bytes: 1_000_000,
        }
    }
}

pub const DEFAULT_ALLOCATION_LIMIT_BYTES: usize = 256 * 1024 * 1024;

/// Which program output stream a `print` instruction writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// Mutable view of the executing frame handed to [`VmHost::host_op`].
pub struct HostOpContext<'a> {
    pub instruction: &'a guion_model::Instruction,
    pub function: &'a guion_model::Function,
    pub stack: &'a mut Vec<Value>,
    pub locals: &'a mut Vec<Value>,
    pub budget: &'a Arc<Budget>,
    pub depth: usize,
}

/// Services the shared VM requests from whatever environment embeds it.
pub trait VmHost {
    /// Whether only values are built and compared here: the operations of arrays, patterns and
    /// cryptography are then left out of the interpreter made for this host.
    const VALUES_ONLY: bool = false;
    /// Whether this host can follow data labels (`labels`). Where it cannot, the interpreter made
    /// for it has no copy of the run loop that does.
    const LABELS: bool = false;

    /// What this run follows labels with; `None` when it has no data terms.
    fn labels(&mut self) -> Option<&mut labels::LabelState> {
        None
    }
    /// The instruction on top of `stack` is an effect: refuse it when the data terms do.
    fn check_label_effect(
        &mut self,
        frame: &labels::FrameLabels,
        instruction: &guion_model::Instruction,
        stack: &[Value],
    ) -> Result<(), RuntimeError> {
        let _ = (frame, instruction, stack);
        Ok(())
    }

    fn artifact(&self) -> &Arc<Artifact>;
    /// Register form of the functions that run. Hosts that do not build it return `None`.
    fn register_programs(&self) -> Option<Arc<RegisterPrograms>> {
        None
    }
    fn limits(&self) -> VmLimits;
    /// Extra cancellation signal checked before every instruction.
    fn externally_cancelled(&self) -> bool {
        false
    }
    /// Bytes already written to program stdout and stderr in this invocation.
    fn program_output_bytes(&self) -> usize;
    fn write_program_output(
        &mut self,
        stream: OutputStream,
        text: &str,
        span: Span,
    ) -> Result<(), RuntimeError>;
    /// Whether `start_frame` for this function, past the depth check, would only build a VM
    /// frame from the arguments (`new_vm_frame`). The VM then runs such a callee itself without
    /// going back to the frame loop. The default, `false`, always goes through `start_frame`.
    fn starts_vm_frame_directly(&self, _index: usize) -> bool {
        false
    }
    /// Begin a call. Hosts may run the callee natively and return its value directly.
    fn start_frame(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        budget: &Arc<Budget>,
        call_site: Option<Span>,
    ) -> Result<FrameStart, RuntimeError>;
    /// Execute an instruction the portable core does not implement itself. The host must
    /// either perform it (adjusting the stack as the instruction requires) or return an error.
    fn host_op(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError>;
    /// Answer a call to a function the embedder provides (`extern host`). The arguments have
    /// been checked against the declaration. Return the value, or `Pending` to pause the run
    /// until the embedder resumes it. The default provides no host functions.
    fn host_call(
        &mut self,
        external: &ExternalFunction,
        args: &[Value],
        span: Span,
    ) -> Result<HostCallAnswer, RuntimeError> {
        let _ = args;
        Err(host_call_unavailable_error(external, span))
    }
    /// Whether the host operation that just ran could not finish and must be run again once
    /// something has changed (it left its operands on the stack). Hosts that never wait
    /// return `false`.
    fn take_block_request(&mut self) -> Option<usize> {
        None
    }
    /// A run is blocked: either run what can unblock it and return `Retry`, or, when the run is a
    /// task's own call stack (`suspendable`), return `Suspend` to hand its frames back.
    fn on_blocked(&mut self, suspendable: bool, span: Span) -> Result<BlockAction, RuntimeError> {
        let _ = suspendable;
        Err(RuntimeError::new(
            "R_HOST_UNSUPPORTED",
            "this host cannot wait",
            span,
        ))
    }
}

/// How the embedder answers a host call.
pub enum HostCallAnswer {
    /// The value is ready now.
    Value(Value),
    /// The embedder will answer later; pause the run.
    Pending,
}

/// `namespace:function`, the name a program and its embedder know a host function by.
pub fn host_function_name(external: &ExternalFunction) -> String {
    format!("{}:{}", external.module, external.callable)
}

/// The error for a host call the embedder does not provide.
#[cold]
pub fn host_call_unavailable_error(external: &ExternalFunction, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_HOST_CALL_UNAVAILABLE",
        format!(
            "host function `{}` is not provided by this host; the program must be run by an application that provides it",
            host_function_name(external)
        ),
        span,
    )
}

#[cold]
fn host_call_argument_error(
    external: &ExternalFunction,
    args: &[Value],
    artifact: &Artifact,
    limits: &VmLimits,
    span: Span,
) -> Option<RuntimeError> {
    for (index, (value, ty)) in args.iter().zip(&external.parameters).enumerate() {
        if !value_matches(value, ty, &artifact.records) {
            return Some(RuntimeError::new(
                "R_CALL_TYPE",
                format!(
                    "argument {} of host function `{}` does not match its declared type {ty:?}",
                    index + 1,
                    host_function_name(external)
                ),
                span,
            ));
        }
        if let Some(error) = value_limit_error_at_boundary(value, limits, span) {
            return Some(error);
        }
    }
    None
}

/// Check what the embedder answered against the declared result type and the value limits.
#[cold]
fn host_call_result_error(
    external: &ExternalFunction,
    value: &Value,
    artifact: &Artifact,
    limits: &VmLimits,
    span: Span,
) -> Option<RuntimeError> {
    if !value_matches(value, &external.result, &artifact.records) {
        return Some(RuntimeError::new(
            "R_CALL_TYPE",
            format!(
                "host function `{}` returned a value that does not match its declared result type {:?}",
                host_function_name(external),
                external.result
            ),
            span,
        ));
    }
    value_limit_error_at_boundary(value, limits, span)
}

/// What `Return` refuses about the value a function returns, if anything.
///
/// Checking every item of a returned list or map on every return makes each call cost as much as
/// the collection is large. The items were checked when they went in (the verifier types every
/// operation, and each collection update and host result is limit-checked), so a collection is
/// checked here by its own kind and size only. A record is checked the same way: its name and
/// field count, its scalar fields' limits and its collections' sizes, not what they hold.
#[inline]
fn returned_value_error(
    result: &Value,
    f: &guion_model::Function,
    records: &[guion_model::RecordDefinition],
    limits: &VmLimits,
    span: Span,
) -> Option<RuntimeError> {
    let shallow = matches!(
        (result, &f.result),
        (Value::List(_), Type::List(_)) | (Value::Map(_), Type::Map(_) | Type::IntMap(_))
    );
    if shallow {
        return collection_size_error(result, limits, span);
    }
    if holds_record(result) {
        if !value_matches_shallow(result, &f.result, records) {
            return Some(RuntimeError::new(
                "R_RETURN_INVALID",
                "function returned a value with an invalid type",
                span,
            ));
        }
        return stored_value_limit_error(result, limits, span);
    }
    if !value_matches(result, &f.result, records) {
        return Some(RuntimeError::new(
            "R_RETURN_INVALID",
            "function returned a value with an invalid type",
            span,
        ));
    }
    value_limit_error(result, limits, span)
}

/// Build the interpreter frame for a call after the caller has checked depth limits.
#[inline]
pub fn new_vm_frame(
    artifact: &Artifact,
    index: usize,
    args: Vec<Value>,
    depth: usize,
    call_site: Option<Span>,
) -> VmFrame {
    let f = &artifact.functions[index];
    let mut locals = args;
    locals.resize_with(f.local_count, || Value::Unit);
    VmFrame {
        function_index: index,
        depth,
        call_site,
        locals,
        stack: Vec::new(),
        ip: 0,
        labels: None,
    }
}

/// `value` as `print` shows it, cut after 500 bytes, for an error message.
fn shown_value(value: &Value) -> String {
    struct Short(String);
    impl std::fmt::Write for Short {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            const MOST: usize = 500;
            let room = MOST - self.0.len();
            if text.len() <= room {
                self.0.push_str(text);
                return Ok(());
            }
            let cut = (0..=room)
                .rev()
                .find(|&at| text.is_char_boundary(at))
                .unwrap_or(0);
            self.0.push_str(&text[..cut]);
            Err(std::fmt::Error)
        }
    }
    let mut short = Short(String::new());
    if std::fmt::Write::write_fmt(&mut short, format_args!("{value}")).is_err() {
        short.0.push_str("...");
    }
    short.0
}

/// Reject a call that would exceed the configured depth.
#[inline]
pub fn check_call_depth(
    artifact: &Artifact,
    limits: &VmLimits,
    index: usize,
    depth: usize,
) -> Result<(), RuntimeError> {
    if depth >= limits.call_depth_limit {
        return Err(RuntimeError::new(
            "R_CALL_DEPTH",
            format!("call depth exceeds {}", limits.call_depth_limit),
            artifact.functions[index]
                .code
                .first()
                .map(|i| i.span)
                .unwrap_or_default(),
        ));
    }
    Ok(())
}

/// Drive a frame and all of its callees to completion.
pub fn run_frames<H: VmHost>(
    host: &mut H,
    initial: VmFrame,
    budget: Arc<Budget>,
) -> Result<Value, RuntimeError> {
    run_frames_with_stack(host, vec![initial], budget)
}

/// Drive an already active VM call stack to completion. A host call the embedder answers later
/// cannot be waited for from here: use [`run_frames_resumable`] for that.
pub fn run_frames_with_stack<H: VmHost>(
    host: &mut H,
    frames: Vec<VmFrame>,
    budget: Arc<Budget>,
) -> Result<Value, RuntimeError> {
    match drive_frames(host, frames, &budget, false)? {
        LoopExit::Finished(value) => Ok(value),
        LoopExit::Blocked { .. } => Err(RuntimeError::new(
            "R_HOST_CALL_NESTED",
            "a blocked run cannot be paused here",
            Span::default(),
        )),
        LoopExit::Suspended {
            mut frames,
            external,
            span,
            ..
        } => {
            let name = host_function_name(&host.artifact().externals[external]);
            let mut error = RuntimeError::new(
                "R_HOST_CALL_NESTED",
                format!(
                    "host function `{name}` answered later, but it was called from code that cannot pause (a callback, a sort key, a parallel worker or native code); answer it immediately"
                ),
                span,
            );
            let top = frames.pop().expect("a suspended run has frames");
            append_guest_call_trace(&mut error, top.call_site, &frames);
            Err(error)
        }
    }
}

/// How a run that may pause ended.
pub enum RunOutcome {
    Finished(Value),
    /// The run is paused at a host call the embedder will answer.
    Suspended(Suspension),
}

/// A run paused at a host call. It holds the call stack and the budget it was running under.
pub struct Suspension {
    frames: Vec<VmFrame>,
    budget: Arc<Budget>,
    external: usize,
    args: Vec<Value>,
    span: Span,
}

impl Suspension {
    /// The declaration being called.
    pub fn external<'a>(&self, artifact: &'a Artifact) -> &'a ExternalFunction {
        &artifact.externals[self.external]
    }

    pub fn external_index(&self) -> usize {
        self.external
    }

    /// Whether the run paused so the page can run the items of a `parallel_map` on workers
    /// (continue with [`PortableHost::resume_offload`]); such a pause names no declaration.
    pub fn is_offload(&self) -> bool {
        self.external == coop::OFFLOAD
    }

    /// Continue a run paused for workers; the host holds their outcomes.
    pub(crate) fn resume_offload<H: VmHost>(
        self,
        host: &mut H,
    ) -> Result<RunOutcome, RuntimeError> {
        let externally_cancelled = host.externally_cancelled();
        if self.budget.is_cancelled() || externally_cancelled {
            let mut frames = self.frames;
            let mut error = cancelled_error(&self.budget, externally_cancelled, self.span);
            let top = frames.pop().expect("a suspended run has frames");
            append_guest_call_trace(&mut error, top.call_site, &frames);
            return Err(error);
        }
        match drive_frames(host, self.frames, &self.budget, false)? {
            LoopExit::Finished(value) => Ok(RunOutcome::Finished(value)),
            LoopExit::Blocked { .. } => Err(RuntimeError::new(
                "R_HOST_CALL_NESTED",
                "a blocked run cannot be paused here",
                Span::default(),
            )),
            LoopExit::Suspended {
                frames,
                external,
                args,
                span,
            } => Ok(RunOutcome::Suspended(Suspension {
                frames,
                budget: self.budget,
                external,
                args,
                span,
            })),
        }
    }

    pub fn arguments(&self) -> &[Value] {
        &self.args
    }

    /// Where the call is in the source.
    pub fn span(&self) -> Span {
        self.span
    }

    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }

    /// Continue with the embedder's answer: the value is checked against the declared result
    /// and pushed where the call was, or the error is raised at the call.
    pub fn resume<H: VmHost>(
        mut self,
        host: &mut H,
        answer: Result<Value, RuntimeError>,
    ) -> Result<RunOutcome, RuntimeError> {
        let span = self.span;
        let fail = |mut error: RuntimeError, frames: &mut Vec<VmFrame>| {
            let top = frames.pop().expect("a suspended run has frames");
            append_guest_call_trace(&mut error, top.call_site, frames);
            error
        };
        let externally_cancelled = host.externally_cancelled();
        if self.budget.is_cancelled() || externally_cancelled {
            let error = cancelled_error(&self.budget, externally_cancelled, span);
            return Err(fail(error, &mut self.frames));
        }
        let mut value = match answer {
            Ok(value) => value,
            Err(mut error) => {
                if error.trace.first().copied().unwrap_or_default() == Span::default() {
                    error.trace = vec![span];
                } else if !error.trace.contains(&span) {
                    error.trace.push(span);
                }
                return Err(fail(error, &mut self.frames));
            }
        };
        let artifact = Arc::clone(host.artifact());
        let limits = host.limits();
        if let Some(error) = host_call_result_error(
            &artifact.externals[self.external],
            &value,
            &artifact,
            &limits,
            span,
        ) {
            return Err(fail(error, &mut self.frames));
        }
        adopt_record_names(&mut value, &artifact.records);
        self.frames
            .last_mut()
            .expect("a suspended run has frames")
            .stack
            .push(value);
        match drive_frames(host, self.frames, &self.budget, false)? {
            LoopExit::Finished(value) => Ok(RunOutcome::Finished(value)),
            LoopExit::Blocked { .. } => Err(RuntimeError::new(
                "R_HOST_CALL_NESTED",
                "a blocked run cannot be paused here",
                Span::default(),
            )),
            LoopExit::Suspended {
                frames,
                external,
                args,
                span,
            } => Ok(RunOutcome::Suspended(Suspension {
                frames,
                budget: self.budget,
                external,
                args,
                span,
            })),
        }
    }
}

/// Drive an active VM call stack until it finishes or pauses at a host call.
pub fn run_frames_resumable<H: VmHost>(
    host: &mut H,
    frames: Vec<VmFrame>,
    budget: Arc<Budget>,
) -> Result<RunOutcome, RuntimeError> {
    match drive_frames(host, frames, &budget, false)? {
        LoopExit::Finished(value) => Ok(RunOutcome::Finished(value)),
        LoopExit::Blocked { .. } => Err(RuntimeError::new(
            "R_HOST_CALL_NESTED",
            "a blocked run cannot be paused here",
            Span::default(),
        )),
        LoopExit::Suspended {
            frames,
            external,
            args,
            span,
        } => Ok(RunOutcome::Suspended(Suspension {
            frames,
            budget,
            external,
            args,
            span,
        })),
    }
}

/// Why the frame loop stopped.
enum LoopExit {
    Finished(Value),
    /// A task's call stack that cannot go on until something else has run.
    Blocked {
        frames: Vec<VmFrame>,
    },
    Suspended {
        /// The whole call stack, innermost last; the innermost is past the host call.
        frames: Vec<VmFrame>,
        external: usize,
        args: Vec<Value>,
        span: Span,
    },
}

/// Run a task's call stack until it ends or cannot go on; the frames of one that cannot are
/// handed back to continue later.
pub fn run_task_frames<H: VmHost>(
    host: &mut H,
    frames: Vec<VmFrame>,
    budget: Arc<Budget>,
) -> Result<TaskExit, RuntimeError> {
    match drive_frames(host, frames, &budget, true)? {
        LoopExit::Finished(value) => Ok(TaskExit::Finished(value)),
        LoopExit::Blocked { frames } => Ok(TaskExit::Blocked(frames)),
        LoopExit::Suspended { span, .. } => Err(RuntimeError::new(
            "R_HOST_CALL_NESTED",
            "a task cannot wait for a host function answered later; answer it immediately",
            span,
        )),
    }
}

fn drive_frames<H: VmHost>(
    host: &mut H,
    frames: Vec<VmFrame>,
    budget: &Arc<Budget>,
    suspendable: bool,
) -> Result<LoopExit, RuntimeError> {
    if H::LABELS && host.labels().is_some() {
        return run_frames_with_labels(host, frames, budget, suspendable);
    }
    if !H::VALUES_ONLY && budget.runtime_profile.is_some() {
        run_frames_with_stack_profiled::<true, false, _>(host, frames, budget, suspendable)
    } else {
        run_frames_with_stack_profiled::<false, false, _>(host, frames, budget, suspendable)
    }
}

/// `run_frames_with_stack_profiled` in the copy of the run loop that follows data labels.
fn run_frames_with_labels<H: VmHost>(
    host: &mut H,
    mut frames: Vec<VmFrame>,
    budget: &Arc<Budget>,
    suspendable: bool,
) -> Result<LoopExit, RuntimeError> {
    let outer = host.labels().map(|state| {
        let outer = state.enter();
        for frame in frames.iter_mut().filter(|frame| frame.labels.is_none()) {
            let (parameters, locals) = state.functions()[frame.function_index];
            frame.labels = Some(state.first_frame(parameters, locals));
        }
        outer
    });
    let result =
        run_frames_with_stack_profiled::<false, true, _>(host, frames, budget, suspendable);
    if let (Some(state), Some(outer)) = (host.labels(), outer) {
        if let Err(error) = &result {
            state.error_raised(error);
        }
        state.leave(outer, matches!(result, Ok(LoopExit::Finished(_))));
    }
    result
}

fn run_frames_with_stack_profiled<const PROFILED: bool, const TRACKED: bool, H: VmHost>(
    host: &mut H,
    mut frames: Vec<VmFrame>,
    budget: &Arc<Budget>,
    suspendable: bool,
) -> Result<LoopExit, RuntimeError> {
    assert!(!frames.is_empty(), "guest frame stack must not be empty");
    let fast_host_forwarders = host
        .artifact()
        .functions
        .iter()
        .map(fast_host_forwarder)
        .collect::<Vec<_>>();
    let artifact = Arc::clone(host.artifact());
    let register_programs = if PROFILED || TRACKED {
        None
    } else {
        host.register_programs()
    };
    let shared = VmRunShared {
        artifact: &artifact,
        limits: host.limits(),
        registers: register_programs.as_deref(),
        fast_host_forwarders: &fast_host_forwarders,
        nest_calls: !PROFILED,
    };
    let mut pool = VmVecPool::default();
    loop {
        let frame = frames.pop().expect("guest frame stack is non-empty");
        let current_call_site = frame.call_site;
        let mut instruction_fuel = InstructionFuel::new(budget);
        let step = execute_vm_frame_with_forwarders::<PROFILED, TRACKED, _>(
            host,
            frame,
            budget,
            &shared,
            &mut pool,
            &mut instruction_fuel,
            0,
        );
        drop(instruction_fuel);
        frames.extend(pool.spilled.drain(..).rev());
        match step {
            Err(mut error) => {
                append_guest_call_trace(&mut error, current_call_site, &frames);
                return Err(error);
            }
            Ok(VmStep::HostCall {
                frame,
                external,
                args,
                span,
            }) => {
                frames.push(frame);
                if external == coop::BLOCKED {
                    match host.on_blocked(suspendable, span) {
                        Ok(BlockAction::Retry) => continue,
                        Ok(BlockAction::Suspend) => return Ok(LoopExit::Blocked { frames }),
                        Err(mut error) => {
                            let top = frames.pop().expect("a blocked run has frames");
                            append_guest_call_trace(&mut error, top.call_site, &frames);
                            return Err(error);
                        }
                    }
                }
                return Ok(LoopExit::Suspended {
                    frames,
                    external,
                    args,
                    span,
                });
            }
            Ok(VmStep::Return(value)) => {
                if let Some(parent) = frames.last_mut() {
                    parent.stack.push(value);
                    if TRACKED {
                        if let Some(state) = host.labels() {
                            state.call_returned();
                        }
                    }
                } else {
                    return Ok(LoopExit::Finished(value));
                }
            }
            Ok(VmStep::Call {
                mut frame,
                target,
                args,
                span,
            }) => match host.start_frame(
                target,
                args,
                frame.depth.saturating_add(1),
                budget,
                Some(span),
            ) {
                Ok(FrameStart::Returned(value)) => {
                    frame.stack.push(value);
                    frames.push(frame);
                }
                Ok(FrameStart::Vm(mut child)) => {
                    if TRACKED {
                        label_called_frame(host, frame.labels.as_deref(), &mut child);
                    }
                    frames.push(frame);
                    frames.push(child);
                }
                Ok(FrameStart::VmFrames(children)) => {
                    frames.push(frame);
                    frames.extend(children);
                }
                Err(mut error) => {
                    error.trace.push(span);
                    append_guest_call_trace(&mut error, frame.call_site, &frames);
                    return Err(error);
                }
            },
        }
    }
}

/// Give a called function's frame the labels of its arguments, which `caller` still holds.
#[inline]
fn label_called_frame<H: VmHost>(
    host: &mut H,
    caller: Option<&labels::FrameLabels>,
    child: &mut VmFrame,
) {
    if let (Some(state), Some(caller)) = (host.labels(), caller) {
        let (parameters, locals) = state.functions()[child.function_index];
        child.labels = Some(state.called_frame(caller, parameters, locals));
    }
}

/// Run one frame until it returns or calls another function.
pub fn execute_vm_frame<H: VmHost>(
    host: &mut H,
    frame: VmFrame,
    budget: Arc<Budget>,
) -> Result<VmStep, RuntimeError> {
    let fast_host_forwarders = host
        .artifact()
        .functions
        .iter()
        .map(fast_host_forwarder)
        .collect::<Vec<_>>();
    let artifact = Arc::clone(host.artifact());
    let register_programs = host.register_programs();
    let profiled = budget.runtime_profile.is_some();
    let shared = VmRunShared {
        artifact: &artifact,
        limits: host.limits(),
        registers: if profiled {
            None
        } else {
            register_programs.as_deref()
        },
        fast_host_forwarders: &fast_host_forwarders,
        nest_calls: false,
    };
    let mut pool = VmVecPool::default();
    let mut instruction_fuel = InstructionFuel::new(&budget);
    if profiled {
        execute_vm_frame_with_forwarders::<true, false, _>(
            host,
            frame,
            &budget,
            &shared,
            &mut pool,
            &mut instruction_fuel,
            0,
        )
    } else {
        execute_vm_frame_with_forwarders::<false, false, _>(
            host,
            frame,
            &budget,
            &shared,
            &mut pool,
            &mut instruction_fuel,
            0,
        )
    }
}

#[derive(Clone, Copy)]
enum LoadFastPath<'a> {
    Probe(bool),
    Unwrap(&'a Value),
    RecordField(&'a Value),
    ListIndex(&'a Value),
}

#[derive(Clone, Copy)]
struct TextCharsConcatFastPath {
    result_consumer_ip: usize,
    required_characters: usize,
}

fn text_chars_concat_fast_path(
    code: &[guion_model::Instruction],
    text_chars_ip: usize,
) -> Option<TextCharsConcatFastPath> {
    if !matches!(
        code.get(text_chars_ip).map(|instruction| &instruction.op),
        Some(Op::TextChars)
    ) {
        return None;
    }
    let Some(Op::Store(characters_slot)) = code
        .get(text_chars_ip + 1)
        .map(|instruction| &instruction.op)
    else {
        return None;
    };

    let mut cursor = text_chars_ip + 2;
    let mut required_characters = 0usize;
    loop {
        if matches!(
            code.get(cursor).map(|instruction| &instruction.op),
            Some(Op::Store(_) | Op::Print)
        ) {
            break;
        }
        if !matches!(
            code.get(cursor).map(|instruction| &instruction.op),
            Some(Op::Load(slot)) if slot == characters_slot
        ) {
            return None;
        }
        cursor += 1;
        if !matches!(
            code.get(cursor).map(|instruction| &instruction.op),
            Some(Op::Const(Value::Int(index)))
                if index.to_usize() == Some(required_characters)
        ) {
            return None;
        }
        cursor += 1;
        if !matches!(
            code.get(cursor).map(|instruction| &instruction.op),
            Some(Op::Index)
        ) {
            return None;
        }
        cursor += 1;
        if required_characters > 0 {
            if !matches!(
                code.get(cursor).map(|instruction| &instruction.op),
                Some(Op::Add)
            ) {
                return None;
            }
            cursor += 1;
        }
        required_characters += 1;
        if required_characters > 64 {
            return None;
        }
    }

    if required_characters < 2 || cursor >= code.len() {
        return None;
    }
    Some(TextCharsConcatFastPath {
        result_consumer_ip: cursor,
        required_characters,
    })
}

/// Per-run state that every frame entry reads, resolved once so calls and returns do
/// not touch reference counts or rebuild it.
struct VmRunShared<'r> {
    artifact: &'r Arc<Artifact>,
    limits: VmLimits,
    registers: Option<&'r RegisterPrograms>,
    fast_host_forwarders: &'r [Option<FastHostForwarder>],
    /// Whether a call may run its callee in place (see `NESTED_CALL_LIMIT`). Only the frame loop
    /// allows it: it puts back the frames such a call leaves (`VmVecPool::spilled`).
    nest_calls: bool,
}

/// How many calls deep the VM runs callees in place, inside the caller's own execution, before
/// a call goes back to the frame loop. Each level holds one native stack frame of the
/// interpreter; the loop runs the next callee from a fresh native stack.
const NESTED_CALL_LIMIT: usize = 12;

/// Emptied frame vectors kept for the next call, so a call does not allocate.
#[derive(Default)]
struct VmVecPool {
    free: Vec<Vec<Value>>,
    /// Callers whose callee, run in place, stopped at a call or a host call the frame loop must
    /// handle: innermost first. The frame loop puts them back under the frame it was handed.
    spilled: Vec<VmFrame>,
}

const VM_VEC_POOL_ENTRIES: usize = 64;
const VM_VEC_POOL_MAX_CAPACITY: usize = 256;

impl VmVecPool {
    #[inline]
    fn take(&mut self, capacity: usize) -> Vec<Value> {
        match self.free.pop() {
            Some(mut values) => {
                values.reserve(capacity);
                values
            }
            None => Vec::with_capacity(capacity),
        }
    }

    #[inline]
    fn give(&mut self, mut values: Vec<Value>) {
        if self.free.len() < VM_VEC_POOL_ENTRIES
            && values.capacity() > 0
            && values.capacity() <= VM_VEC_POOL_MAX_CAPACITY
        {
            values.clear();
            self.free.push(values);
        }
    }
}

fn execute_vm_frame_with_forwarders<const PROFILED: bool, const TRACKED: bool, H: VmHost>(
    host: &mut H,
    frame: VmFrame,
    budget: &Arc<Budget>,
    shared: &VmRunShared<'_>,
    pool: &mut VmVecPool,
    instruction_fuel: &mut InstructionFuel<'_>,
    nest: usize,
) -> Result<VmStep, RuntimeError> {
    let VmFrame {
        function_index,
        depth,
        call_site,
        mut locals,
        mut stack,
        mut ip,
        labels,
    } = frame;
    // Known to be `None` where labels are not followed, so that copy of the loop neither keeps the
    // slot nor has code to drop it.
    let mut labels = if TRACKED {
        labels
    } else {
        debug_assert!(labels.is_none());
        std::mem::forget(labels);
        None
    };
    let artifact = shared.artifact;
    let limits = &shared.limits;
    let fast_host_forwarders = shared.fast_host_forwarders;
    let f = &artifact.functions[function_index];
    if stack.capacity() == 0 {
        stack = pool.take(0);
    }
    let profile_sample = if PROFILED {
        budget
            .runtime_profile
            .as_ref()
            .filter(|profile| profile.should_sample_vm_frame())
            .map(|profile| VmFrameProfileTimer::new(Arc::clone(profile), &f.name))
    } else {
        None
    };
    let mut previous_profiled_instruction: Option<(usize, &'static str)> = None;
    // Parallel workers charge fuel exactly, one atomic at a time, which this form does not; they
    // stay on the stack interpreter.
    let registers = shared
        .registers
        .filter(|_| !H::VALUES_ONLY && instruction_fuel.reserve_locally)
        .and_then(|programs| programs.get(function_index, artifact))
        .filter(|program| program.usable_under(limits));
    // The stack interpreter takes at least one instruction after this form hands back.
    let mut stay_on_stack = false;
    // Cancellation is polled on frame entry, on every taken backward jump and after every host
    // operation: code between two polls is straight-line, so it stops soon after a cancellation.
    let mut poll_cancellation = true;
    loop {
        if poll_cancellation {
            poll_cancellation = false;
            if budget.is_cancelled() || host.externally_cancelled() {
                return Err(cancelled_error(
                    budget,
                    host.externally_cancelled(),
                    f.code.first().map(|i| i.span).unwrap_or_default(),
                ));
            }
        }
        if let Some(program) = registers.filter(|_| !H::VALUES_ONLY) {
            if !stay_on_stack {
                if let Some(pc) = program.entry(ip) {
                    instruction_fuel.top_up();
                    let exit = register::run_registers(
                        program,
                        pc as usize,
                        register::RegisterRun {
                            host: &mut *host,
                            artifact,
                            function: f,
                            locals: &mut locals,
                            stack: &mut stack,
                            fuel: &mut *instruction_fuel,
                            budget,
                            limits,
                            depth,
                            shared,
                            pool: &mut *pool,
                            nest,
                        },
                    )?;
                    ip = exit.ip;
                    poll_cancellation = exit.poll_cancellation;
                    if let Some(step) = exit.step {
                        // As for a callee run in place below that stops at a call.
                        pool.spilled.push(VmFrame {
                            function_index,
                            depth,
                            call_site,
                            locals,
                            stack,
                            ip,
                            labels,
                        });
                        return Ok(*step);
                    }
                    stay_on_stack = true;
                    continue;
                }
            }
            stay_on_stack = false;
        }
        if ip >= f.code.len() {
            return Err(RuntimeError::new(
                "R_NO_RETURN",
                format!("function `{}` reached the end without returning", f.name),
                f.code.last().map(|i| i.span).unwrap_or_default(),
            ));
        }
        if !instruction_fuel.consume() {
            return Err(step_limit_error(budget, f.code[ip].span));
        }
        if PROFILED {
            if let Some(profile) = &budget.runtime_profile {
                if profile.detailed_counters_enabled() {
                    let current_opcode = opcode_profile_name(&f.code[ip].op);
                    profile.record_opcode_execution(current_opcode);
                    if let Some((previous_ip, previous_opcode)) = previous_profiled_instruction {
                        if previous_ip.checked_add(1) == Some(ip) {
                            profile.record_opcode_transition(
                                &f.name,
                                previous_opcode,
                                current_opcode,
                            );
                        }
                    }
                    previous_profiled_instruction = Some((ip, current_opcode));
                    if let Op::Call(target, _) = &f.code[ip].op {
                        if let Some(callee) = artifact.functions.get(*target) {
                            profile.record_function_call(&callee.name);
                        }
                    }
                }
                if profile.detailed_counters_enabled() {
                    profile
                        .vm_interpreter_instructions
                        .fetch_add(1, Ordering::Relaxed);
                }
                if let Some(sample) = &profile_sample {
                    sample.record_instruction();
                }
            }
        }
        let instruction_ref = &f.code[ip];
        ip += 1;
        if TRACKED {
            if let Some(labels) = labels.as_deref_mut() {
                let effect = host
                    .labels()
                    .is_some_and(|state| state.reach(function_index, ip - 1, labels));
                if effect {
                    host.check_label_effect(labels, instruction_ref, &stack)?;
                }
            }
        }
        macro_rules! push_stack {
            ($value:expr) => {{
                let value = $value;
                if stack.len() == stack.capacity() {
                    let next_capacity = if stack.capacity() == 0 {
                        4
                    } else {
                        stack.capacity().saturating_mul(2)
                    };
                    stack.reserve_exact(next_capacity.saturating_sub(stack.len()));
                }
                stack.push(value);
            }};
        }
        macro_rules! pop {
            () => {
                stack.pop().ok_or_else(|| {
                    RuntimeError::new(
                        "R_STACK_INVALID",
                        "verified bytecode stack underflow",
                        instruction_ref.span,
                    )
                })?
            };
        }
        // Both operands inline: `$compute` yields the result, or None to take the general
        // path. Inline operands own nothing and an inline result needs no digit check
        // or allocation charge, so the slower handler is skipped.
        macro_rules! small_int_binary {
            ($compute:expr) => {
                if let [.., Value::Int(left), Value::Int(right)] = stack.as_slice() {
                    if let (Some(left), Some(right)) = (left.small(), right.small()) {
                        let compute: fn(i64, i64) -> Option<Value> = $compute;
                        if limits.max_integer_digits >= 19 {
                            if let Some(result) = compute(left, right) {
                                std::mem::forget(stack.pop());
                                std::mem::forget(stack.pop());
                                stack.push(result);
                                continue;
                            }
                        }
                    }
                }
            };
        }
        macro_rules! record_skipped_instruction {
            ($instruction_ip:expr, $skipped:expr) => {{
                if PROFILED {
                    if let Some(profile) = &budget.runtime_profile {
                        if profile.detailed_counters_enabled() {
                            let current_opcode = opcode_profile_name(&$skipped.op);
                            profile.record_opcode_execution(current_opcode);
                            if let Some((previous_ip, previous_opcode)) =
                                previous_profiled_instruction
                            {
                                if previous_ip.checked_add(1) == Some($instruction_ip) {
                                    profile.record_opcode_transition(
                                        &f.name,
                                        previous_opcode,
                                        current_opcode,
                                    );
                                }
                            }
                            previous_profiled_instruction = Some(($instruction_ip, current_opcode));
                            if let Op::Call(target, _) = &$skipped.op {
                                if let Some(callee) = artifact.functions.get(*target) {
                                    profile.record_function_call(&callee.name);
                                }
                            }
                            profile
                                .vm_interpreter_instructions
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        if let Some(sample) = &profile_sample {
                            sample.record_instruction();
                        }
                    }
                }
            }};
        }
        let instruction = instruction_ref;
        match &instruction.op {
            Op::Load(slot) => {
                let value = &locals[*slot];
                let next_op = f.code.get(ip);
                let fast_path = next_op.and_then(|next| match (&next.op, value) {
                    (Op::IsOk, Value::ResultOk(_)) => Some(LoadFastPath::Probe(true)),
                    (Op::IsOk, Value::ResultErr(_)) => Some(LoadFastPath::Probe(false)),
                    (Op::IsSome, Value::OptionSome(_)) => Some(LoadFastPath::Probe(true)),
                    (Op::IsSome, Value::OptionNone) => Some(LoadFastPath::Probe(false)),
                    (Op::Unwrap, Value::ResultOk(payload) | Value::OptionSome(payload)) => {
                        Some(LoadFastPath::Unwrap(payload.as_ref()))
                    }
                    (Op::GetField(record_index, field_index), Value::Record(name, fields)) => {
                        let record = artifact.records.get(*record_index)?;
                        if name.as_str() != record.name.as_str() {
                            return None;
                        }
                        let expected_field = record.fields.get(*field_index)?;
                        let field = fields.get(*field_index)?;
                        value_matches_shallow(field, &expected_field.ty, &artifact.records)
                            .then_some(LoadFastPath::RecordField(field))
                    }
                    (Op::Const(Value::Int(index)), Value::List(items)) => {
                        if index.digit_count() > limits.max_integer_digits {
                            return None;
                        }
                        let index_ip = ip.checked_add(1)?;
                        if !matches!(&f.code.get(index_ip)?.op, Op::Index) {
                            return None;
                        }
                        let index = index.to_usize()?;
                        let field = items.get(index)?;
                        Some(LoadFastPath::ListIndex(field))
                    }
                    _ => None,
                });
                if let (Some(next), Some(fast_path)) = (next_op, fast_path) {
                    charge_allocation(
                        budget.as_ref(),
                        cloned_value_allocation(value),
                        instruction_ref.span,
                    )?;
                    if !instruction_fuel.consume() {
                        return Err(step_limit_error(budget, next.span));
                    }
                    record_skipped_instruction!(ip, next);
                    if let LoadFastPath::ListIndex(field) = fast_path {
                        let index_ip = ip + 1;
                        let index_instruction = &f.code[index_ip];
                        if !instruction_fuel.consume() {
                            return Err(step_limit_error(budget, index_instruction.span));
                        }
                        record_skipped_instruction!(index_ip, index_instruction);
                        charge_allocation(
                            budget.as_ref(),
                            cloned_value_allocation(field),
                            index_instruction.span,
                        )?;
                        if PROFILED {
                            if let Some(profile) = &budget.runtime_profile {
                                profile
                                    .vm_list_index_load_fast_paths
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        ip += 2;
                        push_stack!(field.clone());
                        continue;
                    }
                    if let LoadFastPath::RecordField(field) = fast_path {
                        // Preserve both logical clone charges while skipping the temporary record
                        // name clone and stack value for this adjacent Load -> GetField pair.
                        charge_allocation(
                            budget.as_ref(),
                            cloned_value_allocation(field),
                            next.span,
                        )?;
                    }
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            match fast_path {
                                LoadFastPath::Probe(_) => {
                                    profile
                                        .vm_result_option_probe_fast_paths
                                        .fetch_add(1, Ordering::Relaxed);
                                }
                                LoadFastPath::Unwrap(_) => {
                                    profile
                                        .vm_result_option_unwrap_fast_paths
                                        .fetch_add(1, Ordering::Relaxed);
                                }
                                LoadFastPath::RecordField(_) => {
                                    profile
                                        .vm_record_field_load_fast_paths
                                        .fetch_add(1, Ordering::Relaxed);
                                }
                                LoadFastPath::ListIndex(_) => unreachable!(
                                    "list index fast path is handled before one-op paths"
                                ),
                            }
                        }
                    }
                    let result = match fast_path {
                        LoadFastPath::Probe(value) => Value::Bool(value),
                        LoadFastPath::Unwrap(value) => value.clone(),
                        LoadFastPath::RecordField(value) => value.clone(),
                        LoadFastPath::ListIndex(_) => {
                            unreachable!("list index fast path is handled before one-op paths")
                        }
                    };
                    ip += 1;
                    push_stack!(result);
                    continue;
                }
                charge_allocation(
                    budget.as_ref(),
                    cloned_value_allocation_fast(value),
                    instruction_ref.span,
                )?;
                push_stack!(clone_value_fast(value));
                continue;
            }
            Op::Store(slot) => {
                let value = stack.pop().ok_or_else(|| {
                    RuntimeError::new(
                        "R_STACK_INVALID",
                        "verified bytecode stack underflow",
                        instruction_ref.span,
                    )
                })?;
                drop_value_fast(std::mem::replace(&mut locals[*slot], value));
                continue;
            }
            Op::Const(v) => {
                if let Some(error) = value_limit_error_at_boundary(v, limits, instruction.span) {
                    return Err(error);
                }
                charge_allocation(
                    budget.as_ref(),
                    cloned_value_allocation_fast(v),
                    instruction.span,
                )?;
                push_stack!(clone_value_fast(v))
            }
            Op::Constant(constant) => {
                // Its sizes are known, so a use within the limits costs the same whatever its size.
                if !constant_within_limits(constant, limits) {
                    if let Some(error) =
                        value_limit_error_at_boundary(&constant.value, limits, instruction.span)
                    {
                        return Err(error);
                    }
                }
                charge_allocation(
                    budget.as_ref(),
                    cloned_value_allocation_fast(&constant.value),
                    instruction.span,
                )?;
                push_stack!(clone_value_fast(&constant.value))
            }
            Op::Pop => {
                pop!();
            }
            Op::Add => {
                small_int_binary!(|a, b| a.checked_add(b).map(|v| Value::Int(BigInt::from_i64(v))));
                let b = pop!();
                let a = pop!();
                let v = match (a, b) {
                    (Value::Int(x), Value::Int(y)) => Value::Int(&x + &y),
                    (Value::Float64(x), Value::Float64(y)) => {
                        let value = Float64::new(x.get() + y.get()).ok_or_else(|| {
                            RuntimeError::new(
                                "R_FLOAT_NONFINITE",
                                "Float64 operation produced a non-finite value",
                                instruction.span,
                            )
                        })?;
                        Value::Float64(value)
                    }
                    (Value::Text(mut x), Value::Text(y)) => {
                        if x.len().saturating_add(y.len()) > limits.max_text_bytes {
                            return Err(RuntimeError::new(
                                "R_TEXT_LIMIT",
                                "text value exceeds the configured byte limit",
                                instruction.span,
                            ));
                        }
                        // `set s = s + piece` stores straight back into the local it read.
                        // Releasing the local's reference first lets the append extend the
                        // text in place, so building text this way stays linear. Other
                        // concatenations produce ordinary single-allocation text.
                        let mut appending = match f.code.get(ip).map(|next| &next.op) {
                            Some(Op::Store(slot)) => matches!(
                                &locals[*slot],
                                Value::Text(local) if SharedText::ptr_eq(local, &x)
                            )
                            .then_some(*slot),
                            _ => None,
                        };
                        // `return s + piece` ends the function, so a local still holding the
                        // text (usually the parameter) is dead and is released the same way.
                        if appending.is_none()
                            && matches!(f.code.get(ip).map(|next| &next.op), Some(Op::Return))
                        {
                            for local in locals.iter_mut() {
                                if matches!(local, Value::Text(current) if SharedText::ptr_eq(current, &x))
                                {
                                    drop_value_fast(std::mem::replace(local, Value::Unit));
                                }
                            }
                            appending = Some(usize::MAX);
                        }
                        if let Some(slot) = appending {
                            if slot != usize::MAX {
                                drop_value_fast(std::mem::replace(&mut locals[slot], Value::Unit));
                            }
                            // The budget counts the appended bytes, as a fresh concatenation
                            // counts its length, so it does not depend on how text grows.
                            // Where the text has the room, nothing grows.
                            if SharedText::try_append_fitting(&mut x, &y) {
                                charge_allocation(budget.as_ref(), y.len(), instruction.span)?;
                                push_stack!(Value::Text(x));
                                continue;
                            }
                            // Near the limit the text grows by less than doubling.
                            // A large piece is charged before the text grows to take it.
                            let ahead =
                                y.len() >= SharedText::SPARING_GROWTH_BYTES && x.appends_in_place();
                            if ahead {
                                charge_allocation(budget.as_ref(), y.len(), instruction.span)?;
                            }
                            if SharedText::try_append_sparing(&mut x, &y, &|| budget.growth_spare())
                            {
                                if !ahead {
                                    charge_allocation(budget.as_ref(), y.len(), instruction.span)?;
                                }
                                push_stack!(Value::Text(x));
                                continue;
                            }
                            if ahead {
                                budget.refund_allocation(y.len());
                            }
                        }
                        // Charged before it is made: a text that does not fit is refused
                        // while only its operands exist.
                        let bytes = size_of::<String>()
                            .saturating_add(x.len())
                            .saturating_add(y.len());
                        charge_allocation(budget.as_ref(), bytes, instruction.span)?;
                        push_stack!(Value::Text(if appending.is_some() {
                            SharedText::concat(&x, &y, TEXT_APPEND_MIN_CAPACITY, true)
                        } else {
                            SharedText::concat(&x, &y, 0, false)
                        }));
                        continue;
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "invalid operands for addition",
                            instruction.span,
                        ));
                    }
                };
                if let Some(error) = value_limit_error(&v, limits, instruction.span) {
                    return Err(error);
                }
                charge_allocation(budget.as_ref(), new_value_allocation(&v), instruction.span)?;
                push_stack!(v);
            }
            Op::Subtract => {
                small_int_binary!(|a, b| a.checked_sub(b).map(|v| Value::Int(BigInt::from_i64(v))));
                let b = pop!();
                let a = pop!();
                let v = match (a, b) {
                    (Value::Int(x), Value::Int(y)) => Value::Int(&x - &y),
                    (Value::Float64(x), Value::Float64(y)) => {
                        Value::Float64(Float64::new(x.get() - y.get()).ok_or_else(|| {
                            RuntimeError::new(
                                "R_FLOAT_NONFINITE",
                                "Float64 operation produced a non-finite value",
                                instruction.span,
                            )
                        })?)
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "invalid operands for subtraction",
                            instruction.span,
                        ));
                    }
                };
                if let Some(error) = value_limit_error(&v, limits, instruction.span) {
                    return Err(error);
                }
                charge_allocation(budget.as_ref(), new_value_allocation(&v), instruction.span)?;
                push_stack!(v);
            }
            Op::Multiply => {
                small_int_binary!(|a, b| a.checked_mul(b).map(|v| Value::Int(BigInt::from_i64(v))));
                let b = pop!();
                let a = pop!();
                let v = match (a, b) {
                    (Value::Int(x), Value::Int(y)) => Value::Int(&x * &y),
                    (Value::Float64(x), Value::Float64(y)) => {
                        Value::Float64(Float64::new(x.get() * y.get()).ok_or_else(|| {
                            RuntimeError::new(
                                "R_FLOAT_NONFINITE",
                                "Float64 operation produced a non-finite value",
                                instruction.span,
                            )
                        })?)
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "invalid operands for multiplication",
                            instruction.span,
                        ));
                    }
                };
                if let Some(error) = value_limit_error(&v, limits, instruction.span) {
                    return Err(error);
                }
                charge_allocation(budget.as_ref(), new_value_allocation(&v), instruction.span)?;
                push_stack!(v);
            }
            Op::Divide => {
                let right = pop!();
                let left = pop!();
                let (Value::Float64(left), Value::Float64(right)) = (left, right) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "Float64 division requires Float64 operands",
                        instruction.span,
                    ));
                };
                if right.get() == 0.0 {
                    return Err(RuntimeError::new(
                        "R_DIV_ZERO",
                        "division by zero",
                        instruction.span,
                    ));
                }
                let value = Float64::new(left.get() / right.get()).ok_or_else(|| {
                    RuntimeError::new(
                        "R_FLOAT_NONFINITE",
                        "Float64 operation produced a non-finite value",
                        instruction.span,
                    )
                })?;
                push_stack!(Value::Float64(value));
            }
            Op::FloatSqrt => {
                let Value::Float64(value) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sqrt requires a Float64 value",
                        instruction.span,
                    ));
                };
                if value.get() < 0.0 {
                    return Err(RuntimeError::new(
                        "R_MATH_DOMAIN",
                        "sqrt is undefined for negative values",
                        instruction.span,
                    ));
                }
                let result = Float64::new(value.get().sqrt()).ok_or_else(|| {
                    RuntimeError::new(
                        "R_FLOAT_NONFINITE",
                        "sqrt produced a non-finite Float64 value",
                        instruction.span,
                    )
                })?;
                push_stack!(Value::Float64(result));
            }
            Op::IntegerDivide | Op::FloorDivide | Op::Remainder => {
                match instruction.op {
                    Op::IntegerDivide => small_int_binary!(|a, b| {
                        a.checked_div(b).map(|q| Value::Int(BigInt::from_i64(q)))
                    }),
                    Op::FloorDivide => small_int_binary!(|a, b| {
                        let (q, r) = (a.checked_div(b)?, a.checked_rem(b)?);
                        let adjust = r != 0 && (a < 0) != (b < 0);
                        Some(Value::Int(BigInt::from_i64(if adjust { q - 1 } else { q })))
                    }),
                    _ => small_int_binary!(|a, b| {
                        let r = a.checked_rem(b)?;
                        let adjust = r != 0 && (a < 0) != (b < 0);
                        Some(Value::Int(BigInt::from_i64(if adjust { r + b } else { r })))
                    }),
                }
                let right = pop!();
                let left = pop!();
                let (Value::Int(left), Value::Int(right)) = (left, right) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "integer division requires Int operands",
                        instruction.span,
                    ));
                };
                if right.is_zero() {
                    return Err(RuntimeError::new(
                        "R_DIV_ZERO",
                        "integer division by zero",
                        instruction.span,
                    ));
                }
                let (quotient, remainder) = if matches!(instruction.op, Op::IntegerDivide) {
                    left.trunc_div_rem(&right).expect("nonzero divisor checked")
                } else {
                    left.floor_div_rem(&right).expect("nonzero divisor checked")
                };
                let value = if matches!(instruction.op, Op::Remainder) {
                    remainder
                } else {
                    quotient
                };
                let value = Value::Int(value);
                if let Some(error) = value_limit_error(&value, limits, instruction.span) {
                    return Err(error);
                }
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Negate => {
                let value = match pop!() {
                    Value::Int(x) => Value::Int(&BigInt::zero() - &x),
                    Value::Float64(x) => {
                        Value::Float64(Float64::new(-x.get()).ok_or_else(|| {
                            RuntimeError::new(
                                "R_FLOAT_NONFINITE",
                                "Float64 operation produced a non-finite value",
                                instruction.span,
                            )
                        })?)
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "invalid operand for negation",
                            instruction.span,
                        ));
                    }
                };
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Not => {
                if let Value::Bool(x) = pop!() {
                    push_stack!(Value::Bool(!x));
                } else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid operand for not",
                        instruction.span,
                    ));
                }
            }
            Op::MakeList(count) => {
                if *count > limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "list exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    size_of::<Vec<Value>>()
                        .saturating_add(count.saturating_mul(size_of::<Value>())),
                    instruction.span,
                )?;
                let mut values = Vec::with_capacity(*count);
                for _ in 0..*count {
                    values.push(pop!());
                }
                values.reverse();
                push_stack!(Value::from_list_items(values));
            }
            Op::MakeTypedList(Type::Float64) => {
                charge_allocation(budget.as_ref(), size_of::<Vec<Float64>>(), instruction.span)?;
                push_stack!(Value::Float64List(Shared::new(Vec::new())));
            }
            Op::MakeTypedList(_) => {
                charge_allocation(budget.as_ref(), size_of::<Vec<Value>>(), instruction.span)?;
                push_stack!(Value::List(Shared::new(Vec::new())));
            }
            Op::MakeMap(count) => {
                if *count > limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "map exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    TextMap::ACCOUNTED_HEADER_BYTES
                        .saturating_add(count.saturating_mul(size_of::<(String, Value)>())),
                    instruction.span,
                )?;
                let mut values = TextMap::new();
                let mut entries = Vec::with_capacity(*count);
                for _ in 0..*count {
                    let value = pop!();
                    let key = match pop!() {
                        Value::Text(key) => key,
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "map key must be Text",
                                instruction.span,
                            ));
                        }
                    };
                    entries.push((key, value));
                }
                for (key, value) in entries.into_iter().rev() {
                    charge_allocation(
                        budget.as_ref(),
                        key.len()
                            .saturating_add(size_of::<String>() + size_of::<Value>() * 2),
                        instruction.span,
                    )?;
                    if values.insert(SharedText::clone(&key), value).is_some() {
                        return Err(RuntimeError::new(
                            "R_MAP_DUPLICATE_KEY",
                            format!("duplicate map key `{key}`"),
                            instruction.span,
                        ));
                    }
                }
                let map = Value::Map(Shared::new(values));
                if let Some(error) = stored_limit_error(&map, limits, instruction.span) {
                    return Err(error);
                }
                push_stack!(map);
            }
            Op::MakeTypedMap(_) => {
                charge_allocation(
                    budget.as_ref(),
                    TextMap::ACCOUNTED_HEADER_BYTES,
                    instruction.span,
                )?;
                push_stack!(Value::Map(Shared::new(TextMap::new())));
            }
            Op::MakeRecord(record_index, count) => {
                let record = host.artifact().records.get(*record_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_ARTIFACT_INVALID",
                        "record constructor references a missing definition",
                        instruction.span,
                    )
                })?;
                if *count != record.fields.len() {
                    return Err(RuntimeError::new(
                        "R_ARTIFACT_INVALID",
                        "record constructor has an invalid field count",
                        instruction.span,
                    ));
                }
                let record_bytes = size_of::<Vec<Value>>()
                    .saturating_add(count.saturating_mul(size_of::<Value>()))
                    .saturating_add(record.name.len());
                charge_allocation(budget.as_ref(), record_bytes, instruction.span)?;
                budget.record_record_charge(record_bytes);
                let mut fields = Vec::with_capacity(*count);
                for _ in 0..*count {
                    fields.push(pop!());
                }
                fields.reverse();
                push_stack!(Value::Record(record.name.clone(), Shared::new(fields)));
            }
            Op::GetField(record_index, field_index) => {
                let record = host.artifact().records.get(*record_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_ARTIFACT_INVALID",
                        "field access references a missing record definition",
                        instruction.span,
                    )
                })?;
                let Some(expected_field) = record.fields.get(*field_index) else {
                    return Err(RuntimeError::new(
                        "R_ARTIFACT_INVALID",
                        "field access references a missing record field",
                        instruction.span,
                    ));
                };
                let Value::Record(name, fields) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "field access requires a record value",
                        instruction.span,
                    ));
                };
                if name.as_str() != record.name.as_str() {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "field access record type does not match",
                        instruction.span,
                    ));
                }
                let value = fields.get(*field_index).cloned().ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "record value has the wrong number of fields",
                        instruction.span,
                    )
                })?;
                if !value_matches_shallow(&value, &expected_field.ty, &host.artifact().records) {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "record field value has the wrong type",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::MapKeys => match pop!() {
                Value::Map(values) => {
                    let allocation = values.iter_unordered().fold(
                        size_of::<Vec<Value>>()
                            .saturating_add(values.len().saturating_mul(size_of::<Value>())),
                        |total, (key, _)| total.saturating_add(size_of::<String>() + key.len()),
                    );
                    charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                    let keys = values
                        .keys()
                        .map(|key| Value::Text(SharedText::clone(key)))
                        .collect::<Vec<_>>();
                    push_stack!(Value::List(Shared::new(keys)));
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map keys requires a Map",
                        instruction.span,
                    ));
                }
            },
            Op::MapRecordGet(record_index, field_index, nested) => {
                let nested_key = if *nested {
                    Some(match pop!() {
                        Value::Text(key) => key,
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "map_record_get nested key must be Text",
                                instruction.span,
                            ));
                        }
                    })
                } else {
                    None
                };
                let key = match pop!() {
                    Value::Text(key) => key,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_record_get key must be Text",
                            instruction.span,
                        ));
                    }
                };
                let values = match pop!() {
                    Value::Map(values) => values,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_record_get first argument must be a Map",
                            instruction.span,
                        ));
                    }
                };
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_get references a missing record type",
                        instruction.span,
                    )
                })?;
                let field = record.fields.get(*field_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_get references a missing record field",
                        instruction.span,
                    )
                })?;
                let entry = match (values.get_text(&key), nested_key.as_deref()) {
                    (Some(Value::Record(name, fields)), None) => Some((name, fields)),
                    (Some(Value::Map(inner)), Some(inner_key)) => match inner.get(inner_key) {
                        Some(Value::Record(name, fields)) => Some((name, fields)),
                        _ => None,
                    },
                    _ => None,
                };
                let Some((record_name, fields)) = entry else {
                    return Err(RuntimeError::new(
                        "R_MAP_KEY",
                        format!("map_record_get key `{key}` is missing or is not a record"),
                        instruction.span,
                    ));
                };
                if record_name.as_str() != record.name.as_str() {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_get record type does not match the declared Map value",
                        instruction.span,
                    ));
                }
                let value = fields.get(*field_index).cloned().ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_get record is missing a declared field",
                        instruction.span,
                    )
                })?;
                if !value_matches_shallow(&value, &field.ty, &artifact.records) {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_get field value does not match its declared type",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    cloned_value_allocation(&value),
                    instruction.span,
                )?;
                if PROFILED {
                    if let Some(profile) = &budget.runtime_profile {
                        profile.record_map_record_get();
                    }
                }
                push_stack!(value);
            }
            Op::MapRecordSet(record_index, field_index, nested) => {
                let value = pop!();
                let nested_key = if *nested {
                    Some(match pop!() {
                        Value::Text(key) => key,
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "map_record_set nested key must be Text",
                                instruction.span,
                            ));
                        }
                    })
                } else {
                    None
                };
                let key = match pop!() {
                    Value::Text(key) => key,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_record_set key must be Text",
                            instruction.span,
                        ));
                    }
                };
                let values = match pop!() {
                    Value::Map(values) => values,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_record_set first argument must be a Map",
                            instruction.span,
                        ));
                    }
                };
                let record = artifact.records.get(*record_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_set references a missing record type",
                        instruction.span,
                    )
                })?;
                let field = record.fields.get(*field_index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_set references a missing record field",
                        instruction.span,
                    )
                })?;
                if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                    return Err(error);
                }
                let entry = match (values.get_text(&key), nested_key.as_deref()) {
                    (Some(Value::Record(name, fields)), None) => Some((name, fields)),
                    (Some(Value::Map(inner)), Some(inner_key)) => match inner.get(inner_key) {
                        Some(Value::Record(name, fields)) => Some((name, fields)),
                        _ => None,
                    },
                    _ => None,
                };
                let Some((record_name, fields)) = entry else {
                    return Err(RuntimeError::new(
                        "R_MAP_KEY",
                        format!("map_record_set key `{key}` is missing or is not a record"),
                        instruction.span,
                    ));
                };
                if record_name.as_str() != record.name.as_str()
                    || fields.get(*field_index).is_none()
                {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_set record does not match its declared type",
                        instruction.span,
                    ));
                }
                if !value_matches_shallow(&value, &field.ty, &artifact.records) {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_record_set value does not match the record field type",
                        instruction.span,
                    ));
                }
                let local_store_slot = match f.code.get(ip).map(|next| &next.op) {
                    Some(Op::Store(slot))
                        if locals.get(*slot).is_some_and(|local| {
                            matches!(local, Value::Map(current) if Shared::ptr_eq(current, &values))
                        }) =>
                    {
                        Some(*slot)
                    }
                    _ => None,
                };
                if let Some(slot) = local_store_slot {
                    drop(values);
                    let local = locals.get_mut(slot).ok_or_else(|| {
                        RuntimeError::new(
                            "R_LOCAL_UNINITIALIZED",
                            "map_record_set assignment targets an uninitialized local",
                            instruction.span,
                        )
                    })?;
                    let Value::Map(items) = local else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_record_set assignment target must be a Map",
                            instruction.span,
                        ));
                    };
                    let map_shared = Shared::strong_count(items) > 1;
                    let mut map_copy_bytes = if map_shared {
                        map_clone_allocation(items.as_ref(), None, &Value::Unit)
                    } else {
                        0
                    };
                    let (record_fields_shared, record_field_count) = if let Some(inner_key) =
                        nested_key.as_deref()
                    {
                        let Some(Value::Map(inner)) = items.get_text(&key) else {
                            return Err(RuntimeError::new(
                                "R_MAP_KEY",
                                format!("map_record_set key `{key}` is missing or is not a Map"),
                                instruction.span,
                            ));
                        };
                        let Some(Value::Record(_, fields)) = inner.get(inner_key) else {
                            return Err(RuntimeError::new(
                                "R_MAP_KEY",
                                format!("map_record_set nested key `{inner_key}` is missing or is not a record"),
                                instruction.span,
                            ));
                        };
                        let inner_shared = Shared::strong_count(inner) > 1;
                        let fields_shared = Shared::strong_count(fields) > 1;
                        let inner_will_copy = map_shared || inner_shared;
                        if inner_will_copy {
                            map_copy_bytes = map_copy_bytes.saturating_add(map_clone_allocation(
                                inner.as_ref(),
                                None,
                                &Value::Unit,
                            ));
                        }
                        (map_shared || inner_will_copy || fields_shared, fields.len())
                    } else {
                        let Some(Value::Record(_, fields)) = items.get_text(&key) else {
                            return Err(RuntimeError::new(
                                "R_MAP_KEY",
                                format!("map_record_set key `{key}` is missing or is not a record"),
                                instruction.span,
                            ));
                        };
                        (map_shared || Shared::strong_count(fields) > 1, fields.len())
                    };
                    let record_copy_bytes = if record_fields_shared {
                        size_of::<Vec<Value>>()
                            .saturating_add(record_field_count.saturating_mul(size_of::<Value>()))
                    } else {
                        0
                    };
                    charge_allocation(
                        budget.as_ref(),
                        map_copy_bytes.saturating_add(record_copy_bytes),
                        instruction.span,
                    )?;
                    let map = Shared::make_mut(items);
                    let fields = if let Some(inner_key) = nested_key.as_deref() {
                        let Some(Value::Map(inner)) = map.get_mut(key.as_ref()) else {
                            unreachable!("map_record_set outer map was checked before mutation")
                        };
                        let inner = Shared::make_mut(inner);
                        let Some(Value::Record(_, fields)) = inner.get_mut(inner_key) else {
                            unreachable!("map_record_set inner map was checked before mutation")
                        };
                        fields
                    } else {
                        let Some(Value::Record(_, fields)) = map.get_mut(key.as_ref()) else {
                            unreachable!("map_record_set target was checked before mutation")
                        };
                        fields
                    };
                    Shared::make_mut(fields)[*field_index] = value;
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            profile.record_map_record_set(map_copy_bytes, record_copy_bytes);
                        }
                    }
                    let updated = Value::Map(Shared::clone(items));
                    push_stack!(updated);
                    continue;
                }
                let mut map_copy_bytes = map_clone_allocation(values.as_ref(), None, &Value::Unit);
                let mut record_fields = None;
                if let Some(inner_key) = nested_key.as_deref() {
                    let Some(Value::Map(inner)) = values.get_text(&key) else {
                        unreachable!("map_record_set target was checked before mutation")
                    };
                    let Some(Value::Record(_, fields)) = inner.get(inner_key) else {
                        unreachable!("map_record_set target was checked before mutation")
                    };
                    map_copy_bytes = map_copy_bytes.saturating_add(map_clone_allocation(
                        inner.as_ref(),
                        None,
                        &Value::Unit,
                    ));
                    record_fields = Some(fields.len());
                } else if let Some(Value::Record(_, fields)) = values.get_text(&key) {
                    record_fields = Some(fields.len());
                }
                let record_copy_bytes = record_fields.map_or(0, |count| {
                    size_of::<Vec<Value>>().saturating_add(count.saturating_mul(size_of::<Value>()))
                });
                charge_allocation(
                    budget.as_ref(),
                    map_copy_bytes.saturating_add(record_copy_bytes),
                    instruction.span,
                )?;
                let mut updated = values.as_ref().clone();
                let fields = if let Some(inner_key) = nested_key.as_deref() {
                    let Some(Value::Map(inner)) = updated.get_mut(key.as_ref()) else {
                        unreachable!("map_record_set cloned outer map must retain nested map")
                    };
                    let inner = Shared::make_mut(inner);
                    let Some(Value::Record(_, fields)) = inner.get_mut(inner_key) else {
                        unreachable!("map_record_set cloned inner map must retain record")
                    };
                    fields
                } else {
                    let Some(Value::Record(_, fields)) = updated.get_mut(key.as_ref()) else {
                        unreachable!("map_record_set cloned map must retain record")
                    };
                    fields
                };
                Shared::make_mut(fields)[*field_index] = value;
                let map = Value::Map(Shared::new(updated));
                if let Some(error) = stored_limit_error(&map, limits, instruction.span) {
                    return Err(error);
                }
                if PROFILED {
                    if let Some(profile) = &budget.runtime_profile {
                        profile.record_map_record_set(map_copy_bytes, record_copy_bytes);
                    }
                }
                push_stack!(map);
            }
            Op::MapSet => {
                let value = pop!();
                let key = match pop!() {
                    Value::Text(key) => key,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_set key must be Text",
                            instruction.span,
                        ));
                    }
                };
                let mut values = match pop!() {
                    Value::Map(values) => values,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_set first argument must be a Map",
                            instruction.span,
                        ));
                    }
                };
                // `return map_set(counts, ...)` ends the function, so a local still holding
                // this map (usually the parameter) is dead. Release it so the update below can
                // run in place when nobody else shares the map.
                if matches!(f.code.get(ip).map(|next| &next.op), Some(Op::Return))
                    && Shared::strong_count(&values) > 1
                {
                    for local in locals.iter_mut() {
                        if matches!(local, Value::Map(current) if Shared::ptr_eq(current, &values))
                        {
                            drop_value_fast(std::mem::replace(local, Value::Unit));
                            if Shared::strong_count(&values) == 1 {
                                break;
                            }
                        }
                    }
                }
                let local_store_slot = match f.code.get(ip).map(|next| &next.op) {
                        Some(Op::Store(slot))
                            if locals.get(*slot).is_some_and(|local| {
                                matches!(local, Value::Map(current) if Shared::ptr_eq(current, &values))
                            }) =>
                        {
                            Some(*slot)
                        }
                        _ => None,
                    };
                if let Some((child_slot, parent_slot, parent_key)) =
                    local_store_slot.and_then(|child_slot| {
                        unique_pending_nested_map_writeback_target(
                            &f.code, ip, child_slot, &locals, &values,
                        )
                        .map(|(parent_slot, parent_key)| (child_slot, parent_slot, parent_key))
                    })
                {
                    let contains_key = values.contains_text(&key);
                    if !contains_key && values.len() >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "map exceeds the configured item limit",
                            instruction.span,
                        ));
                    }
                    if key.len() > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "map key exceeds the configured text limit",
                            instruction.span,
                        ));
                    }
                    let allocation = if contains_key {
                        0
                    } else {
                        size_of::<(String, Value)>().saturating_add(key.len())
                    };
                    charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                    if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                        return Err(error);
                    }

                    // This child update is followed only by the proven parent writeback.
                    // With unique parent/child ownership, updating the nested map now is
                    // observationally equivalent to the two persistent map_set calls.
                    drop(values);
                    let old_child = std::mem::replace(
                        locals.get_mut(child_slot).ok_or_else(|| {
                            RuntimeError::new(
                                "R_LOCAL_UNINITIALIZED",
                                "nested map update targets an uninitialized local",
                                instruction.span,
                            )
                        })?,
                        Value::Unit,
                    );
                    drop(old_child);
                    let updated = {
                        let parent_local = locals.get_mut(parent_slot).ok_or_else(|| {
                            RuntimeError::new(
                                "R_LOCAL_UNINITIALIZED",
                                "nested map parent is uninitialized",
                                instruction.span,
                            )
                        })?;
                        let Value::Map(parent_arc) = parent_local else {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "nested map update parent must be a Map",
                                instruction.span,
                            ));
                        };
                        let parent_values = Shared::get_mut(parent_arc).expect(
                            "nested writeback parent uniqueness was checked before mutation",
                        );
                        let Some(Value::Map(inner_arc)) =
                            parent_values.get_mut(parent_key.as_ref())
                        else {
                            unreachable!("nested writeback child was checked before mutation")
                        };
                        let inner_values = Shared::get_mut(inner_arc).expect(
                            "nested writeback child uniqueness was checked before mutation",
                        );
                        replace_map_value(inner_values, &key, value);
                        Value::Map(Shared::clone(inner_arc))
                    };
                    locals[child_slot] = updated.clone();
                    stack.push(updated);
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            profile.record_map_set(true, 0);
                        }
                    }
                    continue;
                }
                if let Some((parent_slot, parent_key)) =
                    unique_nested_map_update_target(&f.code, ip, &stack, &locals, &values)
                {
                    let contains_key = values.contains_text(&key);
                    if !contains_key && values.len() >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "map exceeds the configured item limit",
                            instruction.span,
                        ));
                    }
                    if key.len() > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "map key exceeds the configured text limit",
                            instruction.span,
                        ));
                    }
                    let allocation = if contains_key {
                        0
                    } else {
                        size_of::<(String, Value)>().saturating_add(key.len())
                    };
                    charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                    if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                        return Err(error);
                    }

                    // The parent map is unique apart from its local and stack handles, and
                    // this child map is unique apart from its parent entry and this value.
                    // The following MapSet/Store writes the child back to that same parent,
                    // so the intermediate child update can preserve value semantics without
                    // cloning the entire nested map.
                    drop(stack.pop()); // parent key; copied above
                    drop(stack.pop()); // parent map; its local is now the unique owner
                    drop(values); // only the parent entry owns the child after this point
                    let parent_local = locals.get_mut(parent_slot).ok_or_else(|| {
                        RuntimeError::new(
                            "R_LOCAL_UNINITIALIZED",
                            "nested map update targets an uninitialized local",
                            instruction.span,
                        )
                    })?;
                    let Value::Map(parent_arc) = parent_local else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "nested map update parent must be a Map",
                            instruction.span,
                        ));
                    };
                    let nested_result = {
                        let parent_values = Shared::get_mut(parent_arc)
                            .expect("nested update parent uniqueness was checked before mutation");
                        let Some(Value::Map(inner_arc)) =
                            parent_values.get_mut(parent_key.as_ref())
                        else {
                            unreachable!("nested update target was checked before mutation")
                        };
                        let inner_values = Shared::get_mut(inner_arc)
                            .expect("nested update child uniqueness was checked before mutation");
                        replace_map_value(inner_values, &key, value);
                        Value::Map(Shared::clone(inner_arc))
                    };
                    let parent_result = Value::Map(Shared::clone(parent_arc));
                    stack.push(parent_result);
                    stack.push(Value::Text(parent_key));
                    stack.push(nested_result);
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            profile.record_map_set(true, 0);
                        }
                    }
                    continue;
                }
                if let Some(slot) = local_store_slot {
                    // The compiler emits Store immediately after this expression when a
                    // mutable local is assigned its own map_set result. Drop the temporary
                    // load before copy-on-write so a unique local can update in place.
                    drop(values);
                    let local = locals.get_mut(slot).ok_or_else(|| {
                        RuntimeError::new(
                            "R_LOCAL_UNINITIALIZED",
                            "map_set assignment targets an uninitialized local",
                            instruction.span,
                        )
                    })?;
                    let Value::Map(items) = local else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_set assignment target must be a Map",
                            instruction.span,
                        ));
                    };
                    // Updating an existing key of a unique map charges nothing: one lookup is enough.
                    if key.len() <= limits.max_text_bytes {
                        if let Some(existing) =
                            Shared::get_mut(items).and_then(|entries| entries.get_mut(key.as_ref()))
                        {
                            if let Some(error) =
                                stored_limit_error(&value, limits, instruction.span)
                            {
                                return Err(error);
                            }
                            *existing = value;
                            if PROFILED {
                                if let Some(profile) = &budget.runtime_profile {
                                    profile.record_map_set(true, 0);
                                }
                            }
                            push_stack!(Value::Map(Shared::clone(items)));
                            continue;
                        }
                    }
                    let contains_key = items.contains_key(key.as_ref());
                    if !contains_key && items.len() >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "map exceeds the configured item limit",
                            instruction.span,
                        ));
                    }
                    if key.len() > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "map key exceeds the configured text limit",
                            instruction.span,
                        ));
                    }
                    let shared = Shared::strong_count(items) > 1;
                    let allocation = if shared {
                        map_clone_allocation(items.as_ref(), Some(key.as_ref()), &value)
                    } else if contains_key {
                        0
                    } else {
                        size_of::<(String, Value)>().saturating_add(key.len())
                    };
                    charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                    if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                        return Err(error);
                    }
                    replace_map_value(Shared::make_mut(items), &key, value);
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            profile.record_map_set(!shared, if shared { allocation } else { 0 });
                        }
                    }
                    push_stack!(Value::Map(Shared::clone(items)));
                    continue;
                }
                if !values.contains_text(&key) && values.len() >= limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "map exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                if key.len() > limits.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "map key exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                if Shared::strong_count(&values) == 1 {
                    // Sole owner: update in place, charging only what a unique map is charged.
                    let contains_key = values.contains_text(&key);
                    let allocation = if contains_key {
                        0
                    } else {
                        size_of::<(String, Value)>().saturating_add(key.len())
                    };
                    charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                    if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                        return Err(error);
                    }
                    replace_map_value(Shared::make_mut(&mut values), &key, value);
                    if PROFILED {
                        if let Some(profile) = &budget.runtime_profile {
                            profile.record_map_set(true, 0);
                        }
                    }
                    push_stack!(Value::Map(values));
                    continue;
                }
                let map_clone_bytes =
                    map_clone_allocation(values.as_ref(), Some(key.as_ref()), &value);
                charge_allocation(budget.as_ref(), map_clone_bytes, instruction.span)?;
                let mut updated = values.as_ref().clone();
                replace_map_value(&mut updated, &key, value);
                if PROFILED {
                    if let Some(profile) = &budget.runtime_profile {
                        profile.record_map_set(false, map_clone_bytes);
                    }
                }
                let map = Value::Map(Shared::new(updated));
                if let Some(error) = stored_limit_error(&map, limits, instruction.span) {
                    return Err(error);
                }
                push_stack!(map);
            }
            Op::MapHas => {
                let key = match pop!() {
                    Value::Text(key) => key,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_has key must be Text",
                            instruction.span,
                        ));
                    }
                };
                let values = match pop!() {
                    Value::Map(values) => values,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "map_has first argument must be a Map",
                            instruction.span,
                        ));
                    }
                };
                push_stack!(Value::Bool(values.contains_text(&key)));
            }
            Op::Length => {
                let len = match pop!() {
                    Value::List(values) => values.len(),
                    Value::Float64List(values) => values.len(),
                    Value::Map(values) => values.len(),
                    Value::Bytes(values) => values.len(),
                    Value::Text(values) => values.char_count(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "len requires a List, Map, Bytes, or Text",
                            instruction.span,
                        ));
                    }
                };
                push_stack!(Value::Int(BigInt::parse(&len.to_string()).unwrap()));
            }
            Op::TextChars => {
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_chars requires Text",
                            instruction.span,
                        ));
                    }
                };
                let text_chars_ip = ip - 1;
                if let Some(fast_path) = text_chars_concat_fast_path(&f.code, text_chars_ip) {
                    let mut character_count = 0usize;
                    let mut scalar_byte_lengths = [0usize; 64];
                    let mut prefix_byte_lengths = [0usize; 64];
                    let mut prefix_bytes = 0usize;
                    for scalar in text
                        .chars()
                        .take(limits.max_collection_items.saturating_add(1))
                    {
                        if character_count < fast_path.required_characters {
                            let scalar_bytes = scalar.len_utf8();
                            scalar_byte_lengths[character_count] = scalar_bytes;
                            prefix_bytes = prefix_bytes.saturating_add(scalar_bytes);
                            prefix_byte_lengths[character_count] = prefix_bytes;
                        }
                        character_count = character_count.saturating_add(1);
                        if character_count > limits.max_collection_items {
                            return Err(RuntimeError::new(
                                "R_COLLECTION_LIMIT",
                                "text_chars result exceeds the configured item limit",
                                instruction.span,
                            ));
                        }
                    }
                    if character_count >= fast_path.required_characters {
                        let text_chars_allocation = size_of::<Vec<Value>>()
                            .saturating_add(character_count.saturating_mul(size_of::<Value>()))
                            .saturating_add(character_count.saturating_mul(size_of::<String>()))
                            .saturating_add(text.len());
                        charge_allocation(
                            budget.as_ref(),
                            text_chars_allocation,
                            instruction_ref.span,
                        )?;

                        let mut indexed_characters = 0usize;
                        let mut additions = 0usize;
                        for skipped_ip in text_chars_ip + 1..fast_path.result_consumer_ip {
                            if budget.is_cancelled() || host.externally_cancelled() {
                                return Err(cancelled_error(
                                    budget,
                                    host.externally_cancelled(),
                                    f.code.first().map(|i| i.span).unwrap_or_default(),
                                ));
                            }
                            let skipped_instruction = &f.code[skipped_ip];
                            if !instruction_fuel.consume() {
                                return Err(step_limit_error(budget, skipped_instruction.span));
                            }
                            record_skipped_instruction!(skipped_ip, skipped_instruction);
                            match &skipped_instruction.op {
                                Op::Load(_) => {
                                    // Cloning the immutable character list has a zero-byte
                                    // logical charge, but still records the same budget event.
                                    charge_allocation(budget.as_ref(), 0, skipped_instruction.span)?;
                                }
                                Op::Const(value) => {
                                    charge_allocation(
                                        budget.as_ref(),
                                        cloned_value_allocation(value),
                                        skipped_instruction.span,
                                    )?;
                                }
                                Op::Index => {
                                    let scalar_bytes = scalar_byte_lengths[indexed_characters];
                                    indexed_characters += 1;
                                    charge_allocation(
                                        budget.as_ref(),
                                        size_of::<String>().saturating_add(scalar_bytes),
                                        skipped_instruction.span,
                                    )?;
                                }
                                Op::Add => {
                                    additions += 1;
                                    let bytes = prefix_byte_lengths[additions];
                                    if bytes > limits.max_text_bytes {
                                        return Err(RuntimeError::new(
                                            "R_TEXT_LIMIT",
                                            "text value exceeds the configured byte limit",
                                            skipped_instruction.span,
                                        ));
                                    }
                                    charge_allocation(
                                        budget.as_ref(),
                                        size_of::<String>().saturating_add(bytes),
                                        skipped_instruction.span,
                                    )?;
                                }
                                Op::Store(_) => {}
                                _ => unreachable!(
                                    "text character concat fast path only skips its verified pattern"
                                ),
                            }
                        }

                        let mut joined = String::with_capacity(
                            prefix_byte_lengths[fast_path.required_characters - 1],
                        );
                        for scalar in text.chars().take(fast_path.required_characters) {
                            joined.push(scalar);
                        }
                        let value = Value::Text(SharedText::from(joined));
                        if PROFILED {
                            if let Some(profile) = &budget.runtime_profile {
                                profile
                                    .vm_text_chars_concat_fast_paths
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        ip = fast_path.result_consumer_ip;
                        push_stack!(value);
                        continue;
                    }
                }
                let count = text.char_count();
                if count > limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "text_chars result exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                let allocation = text.chars().fold(
                    size_of::<Vec<Value>>()
                        .saturating_add(count.saturating_mul(size_of::<Value>())),
                    |total, scalar| total.saturating_add(size_of::<String>() + scalar.len_utf8()),
                );
                charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                let values = text
                    .chars()
                    .map(|scalar| Value::Text(shared_text_scalar(scalar)))
                    .collect::<Vec<_>>();
                push_stack!(Value::from_list_items(values));
            }
            Op::TextSlice => {
                let end = match pop!() {
                    Value::Int(index) => index.to_usize().ok_or_else(|| {
                        RuntimeError::new(
                            "R_INDEX_INVALID",
                            "text slice bounds must be non-negative machine-sized integers",
                            instruction.span,
                        )
                    })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_slice end bound must be Int",
                            instruction.span,
                        ));
                    }
                };
                let start = match pop!() {
                    Value::Int(index) => index.to_usize().ok_or_else(|| {
                        RuntimeError::new(
                            "R_INDEX_INVALID",
                            "text slice bounds must be non-negative machine-sized integers",
                            instruction.span,
                        )
                    })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_slice start bound must be Int",
                            instruction.span,
                        ));
                    }
                };
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_slice requires Text",
                            instruction.span,
                        ));
                    }
                };
                if start > end {
                    return Err(RuntimeError::new(
                        "R_INDEX_BOUNDS",
                        format!("text slice start {start} exceeds end {end}"),
                        instruction.span,
                    ));
                }
                let Some((byte_start, byte_end)) = text_scalar_range(&text, start, end) else {
                    return Err(RuntimeError::new(
                        "R_INDEX_BOUNDS",
                        format!(
                            "text slice range {start}..{end} is out of bounds for length {}",
                            text.char_count()
                        ),
                        instruction.span,
                    ));
                };
                if byte_start == 0 && byte_end == text.len() {
                    push_stack!(Value::Text(text));
                    continue;
                }
                let sliced = &text[byte_start..byte_end];
                let value = Value::Text(SharedText::from(sliced));
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::TextJoin => {
                let delimiter = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_join_native requires Text delimiter",
                            instruction.span,
                        ));
                    }
                };
                let values = match pop!() {
                    Value::List(values) => values,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_join_native requires List[Text]",
                            instruction.span,
                        ));
                    }
                };
                if values.len() > limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "text_join_native exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                let separator_bytes = delimiter
                    .len()
                    .checked_mul(values.len().saturating_sub(1))
                    .ok_or_else(|| {
                        RuntimeError::new(
                            "R_ALLOCATION_LIMIT",
                            "joined text length overflow",
                            instruction.span,
                        )
                    })?;
                let mut total = separator_bytes;
                for value in values.iter() {
                    let Value::Text(text) = value else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_join_native requires List[Text]",
                            instruction.span,
                        ));
                    };
                    total = total.checked_add(text.len()).ok_or_else(|| {
                        RuntimeError::new(
                            "R_ALLOCATION_LIMIT",
                            "joined text length overflow",
                            instruction.span,
                        )
                    })?;
                    if total > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_ALLOCATION_LIMIT",
                            "joined text exceeds the configured text limit",
                            instruction.span,
                        ));
                    }
                }
                charge_allocation(budget.as_ref(), total, instruction.span)?;
                let mut joined = String::with_capacity(total);
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        joined.push_str(&delimiter);
                    }
                    if let Value::Text(text) = value {
                        joined.push_str(text);
                    }
                }
                push_stack!(Value::Text(SharedText::from(joined)));
            }
            Op::TextFind => {
                let from = match pop!() {
                    Value::Int(index) => index.to_usize().ok_or_else(|| {
                        RuntimeError::new(
                            "R_INDEX_INVALID",
                            "text_find start must be a non-negative machine-sized integer",
                            instruction.span,
                        )
                    })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_find start must be Int",
                            instruction.span,
                        ));
                    }
                };
                let needle = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_find requires Text needle",
                            instruction.span,
                        ));
                    }
                };
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_find requires Text",
                            instruction.span,
                        ));
                    }
                };
                let found = text_find_scalar(&text, &needle, from).ok_or_else(|| {
                    RuntimeError::new(
                        "R_INDEX_BOUNDS",
                        format!("text_find start {from} is past the end of the text"),
                        instruction.span,
                    )
                })?;
                let found = match found {
                    Some(index) => BigInt::from_usize(index),
                    None => BigInt::from_i64(-1),
                };
                push_stack!(Value::Int(found));
            }
            Op::TextSplit => {
                let delimiter = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_split_native requires Text delimiter",
                            instruction.span,
                        ));
                    }
                };
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_split_native requires Text",
                            instruction.span,
                        ));
                    }
                };
                if delimiter.is_empty() {
                    charge_allocation(
                        budget.as_ref(),
                        text_list_allocation(1, text.len()),
                        instruction.span,
                    )?;
                    push_stack!(Value::from_list_items(vec![Value::Text(text)]));
                    continue;
                }
                let Some(offsets) = text_match_offsets(
                    &text,
                    &delimiter,
                    limits.max_collection_items.saturating_sub(1),
                ) else {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "text_split result exceeds the configured item limit",
                        instruction.span,
                    ));
                };
                let count = offsets.len() + 1;
                let field_bytes = text.len() - (count - 1) * delimiter.len();
                charge_allocation(
                    budget.as_ref(),
                    text_list_allocation(count, field_bytes),
                    instruction.span,
                )?;
                push_stack!(Value::from_list_items(text_split_at(
                    &text,
                    &offsets,
                    delimiter.len()
                )));
            }
            Op::TextReplace => {
                let replacement = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_replace_native requires Text replacement",
                            instruction.span,
                        ));
                    }
                };
                let needle = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_replace_native requires Text needle",
                            instruction.span,
                        ));
                    }
                };
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_replace_native requires Text",
                            instruction.span,
                        ));
                    }
                };
                let count = if needle.is_empty() {
                    0
                } else {
                    text_match_count(&text, &needle)
                };
                if count == 0 {
                    push_stack!(Value::Text(text));
                    continue;
                }
                let total = (text.len() - count * needle.len())
                    .saturating_add(count.saturating_mul(replacement.len()));
                if total > limits.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_ALLOCATION_LIMIT",
                        "replaced text exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                charge_allocation(budget.as_ref(), total, instruction.span)?;
                push_stack!(Value::Text(text_replace_all(
                    &text,
                    &needle,
                    &replacement,
                    total
                )));
            }
            Op::TextTrim => {
                let text = match pop!() {
                    Value::Text(text) => text,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "text_trim_native requires Text",
                            instruction.span,
                        ));
                    }
                };
                let trimmed = text.trim();
                if trimmed.len() == text.len() {
                    push_stack!(Value::Text(text));
                    continue;
                }
                let value = Value::Text(SharedText::from(trimmed));
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Array(function, element) if !H::VALUES_ONLY => {
                let arity = function.arity();
                let mut args = [Value::Unit, Value::Unit, Value::Unit];
                for slot in (0..arity).rev() {
                    args[slot] = pop!();
                }
                let span = instruction.span;
                // `set a = array_<fn>(a, ...)` stores straight back into the local it read.
                // Releasing that local first leaves the kernel the only owner, so it can
                // update the buffer in place; a variable that also holds the array keeps it.
                // This relies on `Store` coming right after `Op::Array`; if they don't match, the only loss is the optimisation.
                if let (Some(Op::Store(slot)), Value::Array(operand)) =
                    (f.code.get(ip).map(|next| &next.op), &args[0])
                {
                    if matches!(&locals[*slot], Value::Array(local) if Shared::ptr_eq(local, operand))
                    {
                        drop_value_fast(std::mem::replace(&mut locals[*slot], Value::Unit));
                    }
                }
                let mut charge = |bytes: usize| {
                    charge_allocation(budget.as_ref(), bytes, span)
                        .map_err(|error| ("R_ALLOCATION_LIMIT", error.message))
                };
                let mut release = |bytes: usize| budget.refund_allocation(bytes);
                let result = array::apply(
                    *function,
                    *element,
                    &mut args[..arity],
                    &mut charge,
                    &mut release,
                )
                .map_err(|(code, message)| RuntimeError::new(code, message, span))?;
                if !matches!(result, Value::Array(_)) {
                    if let Some(error) = value_limit_error(&result, limits, span) {
                        return Err(error);
                    }
                }
                push_stack!(result);
            }
            Op::ArraySetLocal(slot) if !H::VALUES_ONLY => {
                let value = pop!();
                let index = pop!();
                let span = instruction.span;
                let local = locals.get_mut(*slot).ok_or_else(|| {
                    RuntimeError::new(
                        "R_LOCAL_UNINITIALIZED",
                        "array_set assignment targets an uninitialized local",
                        span,
                    )
                })?;
                if let Value::Array(array) = &*local {
                    if Shared::strong_count(array) > 1 {
                        charge_allocation(budget.as_ref(), array_allocation(array), span)?;
                    }
                }
                array::set_local(local, &index, &value)
                    .map_err(|(code, message)| RuntimeError::new(code, message, span))?;
            }
            Op::Math(function) => {
                let function = *function;
                let right = if function.arity() == 2 {
                    match pop!() {
                        Value::Float64(value) => Some(value.get()),
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "math functions require Float64 values",
                                instruction.span,
                            ));
                        }
                    }
                } else {
                    None
                };
                let Value::Float64(left) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "math functions require Float64 values",
                        instruction.span,
                    ));
                };
                let result = apply_math(function, left.get(), right.unwrap_or(0.0)).map_err(
                    |(code, message)| RuntimeError::new(code, message, instruction.span),
                )?;
                push_stack!(Value::Float64(result));
            }
            Op::Codec(function) if !H::VALUES_ONLY => {
                let function = *function;
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                push_stack!(run_codec(
                    function,
                    operands,
                    limits,
                    budget.as_ref(),
                    instruction.span
                )?);
            }
            Op::Crypto(function) if !H::VALUES_ONLY && !function.needs_host() => {
                let function = *function;
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                let value = apply_crypto(function, operands).map_err(|(code, message)| {
                    RuntimeError::new(code, message, instruction.span)
                })?;
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Regex(function) if !H::VALUES_ONLY => {
                let function = *function;
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                push_stack!(run_regex(
                    function,
                    operands,
                    budget.as_ref(),
                    instruction.span
                )?);
            }
            Op::IntToFloat => {
                let Value::Int(value) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "int_to_float requires an Int value",
                        instruction.span,
                    ));
                };
                let converted = match value.small() {
                    Some(small) => Float64::new(small as f64),
                    None => value.to_string().parse::<f64>().ok().and_then(Float64::new),
                }
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_FLOAT_NONFINITE",
                        "Int is too large to convert to Float64",
                        instruction.span,
                    )
                })?;
                push_stack!(Value::Float64(converted));
            }
            Op::FloatToInt => {
                let Value::Float64(value) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "float_to_int requires a Float64 value",
                        instruction.span,
                    ));
                };
                push_stack!(Value::Int(float_to_bigint(value.get())));
            }
            Op::NumberToText => {
                let text = match pop!() {
                    Value::Int(value) => value.to_string(),
                    Value::Float64(value) => float_to_text(value.get()),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "number-to-text conversion requires an Int or Float64 value",
                            instruction.span,
                        ));
                    }
                };
                let value = Value::Text(SharedText::from(text.as_str()));
                charge_allocation(
                    budget.as_ref(),
                    new_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::RandomMix => {
                let Value::Int(state) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "random_mix requires an Int state",
                        instruction.span,
                    ));
                };
                push_stack!(Value::Int(BigInt::from_u64(splitmix64_mix(
                    bigint_low_u64(&state)
                ))));
            }
            Op::RandomSeed | Op::RandomAdvance | Op::RandomBits | Op::RandomUnitFloat => {
                let Value::Int(state) = pop!() else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "random instructions require an Int state",
                        instruction.span,
                    ));
                };
                let bits = bigint_low_u64(&state);
                push_stack!(match &instruction.op {
                    Op::RandomSeed => Value::Int(BigInt::from_i64(bits as i64)),
                    Op::RandomAdvance => {
                        Value::Int(BigInt::from_i64(bits.wrapping_add(SPLITMIX64_GAMMA) as i64))
                    }
                    Op::RandomBits => Value::Int(BigInt::from_i64(splitmix64_mix(bits) as i64)),
                    _ => Value::Float64(random_unit_float(bits)),
                });
            }
            Op::RandomBelow => {
                let (Value::Int(span), Value::Int(state)) = (pop!(), pop!()) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "random_below requires Int operands",
                        instruction.span,
                    ));
                };
                let Some(span) = random_span(&span) else {
                    return Err(RuntimeError::new(
                        "R_RANDOM_RANGE",
                        "a random range must hold between 1 and 2^64 values",
                        instruction.span,
                    ));
                };
                let value = match random_below(bigint_low_u64(&state), span) {
                    Some(value) => BigInt::from_u64(value),
                    None => BigInt::from_i64(-1),
                };
                push_stack!(Value::Int(value));
            }
            Op::BytesFromInts => {
                let values = pop!();
                push_stack!(run_bytes_from_ints(
                    values,
                    limits,
                    budget.as_ref(),
                    instruction.span
                )?);
            }
            Op::BytesFromText => {
                let text = pop!();
                push_stack!(run_bytes_from_text(
                    text,
                    budget.as_ref(),
                    instruction.span
                )?);
            }
            Op::BytesJoin => {
                let values = pop!();
                push_stack!(run_bytes_join(
                    values,
                    limits,
                    budget.as_ref(),
                    instruction.span
                )?);
            }
            Op::Float64Bits => match pop!() {
                Value::Float64(value) => {
                    push_stack!(Value::Int(BigInt::from_u64(value.get().to_bits())))
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "float64_bits requires Float64",
                        instruction.span,
                    ));
                }
            },
            Op::Index => {
                let index = pop!();
                let values = pop!();
                match (values, index) {
                    (Value::Float64List(items), Value::Int(index)) => {
                        let index = index.to_usize().ok_or_else(|| {
                            RuntimeError::new(
                                "R_INDEX_INVALID",
                                "list index must be a non-negative machine-sized integer",
                                instruction.span,
                            )
                        })?;
                        let value =
                            items
                                .get(index)
                                .copied()
                                .map(Value::Float64)
                                .ok_or_else(|| {
                                    RuntimeError::new(
                                        "R_INDEX_BOUNDS",
                                        format!(
                                            "list index {index} is out of range for length {}",
                                            items.len()
                                        ),
                                        instruction.span,
                                    )
                                })?;
                        charge_allocation(
                            budget.as_ref(),
                            cloned_value_allocation(&value),
                            instruction.span,
                        )?;
                        push_stack!(value);
                    }
                    (Value::List(items), Value::Int(index)) => {
                        let index = index.to_usize().ok_or_else(|| {
                            RuntimeError::new(
                                "R_INDEX_INVALID",
                                "list index must be a non-negative machine-sized integer",
                                instruction.span,
                            )
                        })?;
                        let value = items.get(index).cloned().ok_or_else(|| {
                            RuntimeError::new(
                                "R_INDEX_BOUNDS",
                                format!(
                                    "list index {index} is out of range for length {}",
                                    items.len()
                                ),
                                instruction.span,
                            )
                        })?;
                        charge_allocation(
                            budget.as_ref(),
                            cloned_value_allocation(&value),
                            instruction.span,
                        )?;
                        push_stack!(value);
                    }
                    (Value::Map(items), Value::Text(key)) => {
                        let value = items.get_text(&key).cloned().ok_or_else(|| {
                            RuntimeError::new(
                                "R_MAP_KEY_MISSING",
                                format!("map has no key `{key}`"),
                                instruction.span,
                            )
                        })?;
                        charge_allocation(
                            budget.as_ref(),
                            cloned_value_allocation(&value),
                            instruction.span,
                        )?;
                        push_stack!(value);
                    }
                    (Value::Text(text), Value::Int(index)) => {
                        let index = index.to_usize().ok_or_else(|| {
                            RuntimeError::new(
                                "R_INDEX_INVALID",
                                "text index must be a non-negative machine-sized integer",
                                instruction.span,
                            )
                        })?;
                        let value = text_scalar_at(&text, index).ok_or_else(|| {
                            RuntimeError::new(
                                "R_INDEX_BOUNDS",
                                format!(
                                    "text index {index} is out of range for length {}",
                                    text.char_count()
                                ),
                                instruction.span,
                            )
                        })?;
                        let value = Value::Text(value);
                        charge_allocation(
                            budget.as_ref(),
                            new_value_allocation(&value),
                            instruction.span,
                        )?;
                        push_stack!(value);
                    }
                    (Value::List(_), _) => {
                        return Err(RuntimeError::new(
                            "R_INDEX_INVALID",
                            "list index must be Int",
                            instruction.span,
                        ));
                    }
                    (Value::Float64List(_), _) => {
                        return Err(RuntimeError::new(
                            "R_INDEX_INVALID",
                            "list index must be Int",
                            instruction.span,
                        ));
                    }
                    (Value::Map(_), _) => {
                        return Err(RuntimeError::new(
                            "R_INDEX_INVALID",
                            "map index must be Text",
                            instruction.span,
                        ));
                    }
                    (Value::Text(_), _) => {
                        return Err(RuntimeError::new(
                            "R_INDEX_INVALID",
                            "text index must be Int",
                            instruction.span,
                        ));
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "index requires a List, Map, or Text",
                            instruction.span,
                        ));
                    }
                }
            }
            Op::ListPush => {
                let value = pop!();
                let mut list_value = pop!();
                // `return list_push(xs, ...)` ends the function, so a local still holding this
                // list (usually the parameter) is dead. Release it so a list nobody else shares
                // is extended in place instead of copied.
                if matches!(f.code.get(ip).map(|next| &next.op), Some(Op::Return)) {
                    if let Value::List(shared) = &list_value {
                        if Shared::strong_count(shared) > 1 {
                            for local in locals.iter_mut() {
                                if matches!(local, Value::List(current) if Shared::ptr_eq(current, shared))
                                {
                                    drop_value_fast(std::mem::replace(local, Value::Unit));
                                    if Shared::strong_count(shared) == 1 {
                                        break;
                                    }
                                }
                            }
                        }
                    } else if let Value::Float64List(shared) = &list_value {
                        if Shared::strong_count(shared) > 1 {
                            for local in locals.iter_mut() {
                                if matches!(local, Value::Float64List(current) if Shared::ptr_eq(current, shared))
                                {
                                    drop_value_fast(std::mem::replace(local, Value::Unit));
                                    if Shared::strong_count(shared) == 1 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Value::List(shared) = &mut list_value {
                    // Sole owner of a non-empty list: extend it in place. Items already in the
                    // list were checked when they were created, so only the pushed value is.
                    if !shared.is_empty()
                        && shared.len() < limits.max_collection_items
                        && Shared::strong_count(shared) == 1
                    {
                        charge_allocation(budget.as_ref(), size_of::<Value>(), instruction.span)?;
                        if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                            return Err(error);
                        }
                        let items = Shared::make_mut(shared);
                        if items.len() == items.capacity() {
                            limit_list_growth(items, budget.as_ref());
                        }
                        items.push(value);
                        push_stack!(list_value);
                        continue;
                    }
                }
                if let (Value::Float64List(shared), Value::Float64(_)) = (&mut list_value, &value) {
                    if shared.len() < limits.max_collection_items
                        && Shared::strong_count(shared) == 1
                    {
                        charge_allocation(budget.as_ref(), size_of::<Float64>(), instruction.span)?;
                        let Value::Float64(value) = value else {
                            unreachable!()
                        };
                        let items = Shared::make_mut(shared);
                        if items.len() == items.capacity() {
                            limit_list_growth(items, budget.as_ref());
                        }
                        items.push(value);
                        push_stack!(list_value);
                        continue;
                    }
                }
                let items = match &list_value {
                    Value::List(items) => items.len(),
                    Value::Float64List(items) => items.len(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "list_push first argument must be a List",
                            instruction.span,
                        ));
                    }
                };
                if items >= limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "list exceeds the configured item limit",
                        instruction.span,
                    ));
                }
                let copy_bytes = match &list_value {
                    Value::Float64List(_) => size_of::<Vec<Float64>>().saturating_add(
                        items.saturating_add(1).saturating_mul(size_of::<Float64>()),
                    ),
                    _ => size_of::<Vec<Value>>()
                        .saturating_add(items.saturating_add(1).saturating_mul(size_of::<Value>())),
                };
                charge_allocation(budget.as_ref(), copy_bytes, instruction.span)?;
                let list = match list_value {
                    Value::List(items) => {
                        let mut updated = items.as_ref().clone();
                        updated.push(value);
                        Value::from_list_items(updated)
                    }
                    Value::Float64List(items) => {
                        let Value::Float64(value) = value else {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "list_push value must match the list item type",
                                instruction.span,
                            ));
                        };
                        let mut updated = items.as_ref().clone();
                        updated.push(value);
                        Value::Float64List(Shared::new(updated))
                    }
                    _ => unreachable!("list type checked above"),
                };
                if let Some(error) = stored_limit_error(&list, limits, instruction.span) {
                    return Err(error);
                }
                push_stack!(list);
            }
            Op::ListPushLocal(slot) => {
                let value = pop!();
                // Items already in the list passed this check when they were created, so
                // checking the pushed value keeps each push constant-time.
                if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                    return Err(error);
                }
                let local = locals.get_mut(*slot).ok_or_else(|| {
                    RuntimeError::new(
                        "R_LOCAL_UNINITIALIZED",
                        "list_push assignment targets an uninitialized local",
                        instruction.span,
                    )
                })?;
                match local {
                    Value::List(items) => {
                        let len = items.len();
                        if len >= limits.max_collection_items {
                            return Err(RuntimeError::new(
                                "R_COLLECTION_LIMIT",
                                "list exceeds the configured item limit",
                                instruction.span,
                            ));
                        }
                        let shared = Shared::strong_count(items) > 1;
                        let reserved = if !shared && items.capacity() == len {
                            limit_list_growth(Shared::make_mut(items), budget.as_ref())
                        } else {
                            0
                        };
                        charge_allocation(budget.as_ref(), reserved, instruction.span)?;
                        let capacity = items.capacity();
                        let allocation = if shared || capacity == len {
                            let grown_capacity =
                                capacity.saturating_mul(2).max(len.saturating_add(1)).max(4);
                            size_of::<Vec<Value>>()
                                .saturating_add(grown_capacity.saturating_mul(size_of::<Value>()))
                        } else {
                            0
                        };
                        charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                        Shared::make_mut(items).push(value);
                    }
                    Value::Float64List(items) => {
                        let Value::Float64(value) = value else {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "list_push value must match the List item type",
                                instruction.span,
                            ));
                        };
                        let len = items.len();
                        if len >= limits.max_collection_items {
                            return Err(RuntimeError::new(
                                "R_COLLECTION_LIMIT",
                                "list exceeds the configured item limit",
                                instruction.span,
                            ));
                        }
                        let shared = Shared::strong_count(items) > 1;
                        let reserved = if !shared && items.capacity() == len {
                            limit_list_growth(Shared::make_mut(items), budget.as_ref())
                        } else {
                            0
                        };
                        charge_allocation(budget.as_ref(), reserved, instruction.span)?;
                        let capacity = items.capacity();
                        let allocation = if shared || capacity == len {
                            let grown_capacity =
                                capacity.saturating_mul(2).max(len.saturating_add(1)).max(4);
                            size_of::<Vec<Float64>>()
                                .saturating_add(grown_capacity.saturating_mul(size_of::<Float64>()))
                        } else {
                            0
                        };
                        charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                        Shared::make_mut(items).push(value);
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "list_push assignment target must be a List",
                            instruction.span,
                        ));
                    }
                }
            }
            Op::ListSet => {
                let value = pop!();
                let index = match pop!() {
                    Value::Int(index) => index.to_usize().ok_or_else(|| {
                        RuntimeError::new(
                            "R_LIST_INDEX",
                            "list_set index must be a non-negative machine-sized integer",
                            instruction.span,
                        )
                    })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_LIST_INDEX",
                            "list_set index must be Int",
                            instruction.span,
                        ));
                    }
                };
                let mut list_value = pop!();
                // `return list_set(xs, ...)` ends the function, so a local still holding this
                // list is dead. Release it so an unshared list is updated in place.
                if matches!(f.code.get(ip).map(|next| &next.op), Some(Op::Return)) {
                    let shared_count = match &list_value {
                        Value::List(shared) => Some(Shared::strong_count(shared)),
                        Value::Float64List(shared) => Some(Shared::strong_count(shared)),
                        _ => None,
                    };
                    if shared_count.is_some_and(|count| count > 1) {
                        for local in locals.iter_mut() {
                            let same = match (&list_value, &*local) {
                                (Value::List(a), Value::List(b)) => Shared::ptr_eq(a, b),
                                (Value::Float64List(a), Value::Float64List(b)) => {
                                    Shared::ptr_eq(a, b)
                                }
                                _ => false,
                            };
                            if same {
                                drop_value_fast(std::mem::replace(local, Value::Unit));
                                let count = match &list_value {
                                    Value::List(shared) => Shared::strong_count(shared),
                                    Value::Float64List(shared) => Shared::strong_count(shared),
                                    _ => 1,
                                };
                                if count == 1 {
                                    break;
                                }
                            }
                        }
                    }
                }
                let len = match &list_value {
                    Value::List(items) => items.len(),
                    Value::Float64List(items) => items.len(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "list_set first argument must be a List",
                            instruction.span,
                        ));
                    }
                };
                if index >= len {
                    return Err(RuntimeError::new(
                        "R_LIST_INDEX",
                        format!("list_set index {index} is out of range for length {}", len),
                        instruction.span,
                    ));
                }
                budget.record_list_set_operation();
                // Sole owner: replace the item in place. The other items were checked when
                // they were created, so only the new value is.
                match &mut list_value {
                    Value::List(shared) if Shared::strong_count(shared) == 1 => {
                        if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                            return Err(error);
                        }
                        Shared::make_mut(shared)[index] = value;
                        push_stack!(list_value);
                        continue;
                    }
                    Value::Float64List(shared)
                        if Shared::strong_count(shared) == 1
                            && matches!(value, Value::Float64(_)) =>
                    {
                        let Value::Float64(value) = value else {
                            unreachable!()
                        };
                        Shared::make_mut(shared)[index] = value;
                        push_stack!(list_value);
                        continue;
                    }
                    _ => {}
                }
                let copy_bytes = match &list_value {
                    Value::Float64List(_) => size_of::<Vec<Float64>>()
                        .saturating_add(len.saturating_mul(size_of::<Float64>())),
                    _ => size_of::<Vec<Value>>()
                        .saturating_add(len.saturating_mul(size_of::<Value>())),
                };
                charge_allocation(budget.as_ref(), copy_bytes, instruction.span)?;
                let list = match list_value {
                    Value::List(items) => {
                        let mut updated = items.as_ref().clone();
                        updated[index] = value;
                        Value::from_list_items(updated)
                    }
                    Value::Float64List(items) => {
                        let Value::Float64(value) = value else {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "list_set value must match the list item type",
                                instruction.span,
                            ));
                        };
                        let mut updated = items.as_ref().clone();
                        updated[index] = value;
                        Value::Float64List(Shared::new(updated))
                    }
                    _ => unreachable!("list type checked above"),
                };
                budget.record_list_set_copy(len, copy_bytes);
                if let Some(error) = stored_limit_error(&list, limits, instruction.span) {
                    return Err(error);
                }
                push_stack!(list);
            }
            Op::ListSetLocal(slot) => {
                let value = pop!();
                let index = match pop!() {
                    Value::Int(index) => index.to_usize().ok_or_else(|| {
                        RuntimeError::new(
                            "R_LIST_INDEX",
                            "list_set index must be a non-negative machine-sized integer",
                            instruction.span,
                        )
                    })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_LIST_INDEX",
                            "list_set index must be Int",
                            instruction.span,
                        ));
                    }
                };
                // The other items passed this check when they were created, so checking the
                // stored value keeps each in-place update constant-time.
                if let Some(error) = stored_limit_error(&value, limits, instruction.span) {
                    return Err(error);
                }
                let local = locals.get_mut(*slot).ok_or_else(|| {
                    RuntimeError::new(
                        "R_LOCAL_UNINITIALIZED",
                        "list_set assignment targets an uninitialized local",
                        instruction.span,
                    )
                })?;
                let len = match local {
                    Value::List(items) => items.len(),
                    Value::Float64List(items) => items.len(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "list_set assignment target must be a List",
                            instruction.span,
                        ));
                    }
                };
                if index >= len {
                    return Err(RuntimeError::new(
                        "R_LIST_INDEX",
                        format!("list_set index {index} is out of range for length {}", len),
                        instruction.span,
                    ));
                }
                budget.record_list_set_operation();
                match local {
                    Value::List(items) => {
                        let needs_copy = Shared::strong_count(items) > 1;
                        let copy_bytes = size_of::<Vec<Value>>()
                            .saturating_add(len.saturating_mul(size_of::<Value>()));
                        if needs_copy {
                            charge_allocation(budget.as_ref(), copy_bytes, instruction.span)?;
                        }
                        Shared::make_mut(items)[index] = value;
                        if needs_copy {
                            budget.record_list_set_copy(len, copy_bytes);
                        } else {
                            budget.record_list_set_in_place_update();
                        }
                    }
                    Value::Float64List(items) => {
                        let Value::Float64(value) = value else {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "list_set value must match the list item type",
                                instruction.span,
                            ));
                        };
                        let needs_copy = Shared::strong_count(items) > 1;
                        let copy_bytes = size_of::<Vec<Float64>>()
                            .saturating_add(len.saturating_mul(size_of::<Float64>()));
                        if needs_copy {
                            charge_allocation(budget.as_ref(), copy_bytes, instruction.span)?;
                        }
                        Shared::make_mut(items)[index] = value;
                        if needs_copy {
                            budget.record_list_set_copy(len, copy_bytes);
                        } else {
                            budget.record_list_set_in_place_update();
                        }
                    }
                    _ => unreachable!("list type checked above"),
                }
            }
            Op::Equal | Op::NotEqual => {
                if matches!(instruction.op, Op::Equal) {
                    small_int_binary!(|a, b| Some(Value::Bool(a == b)));
                } else {
                    small_int_binary!(|a, b| Some(Value::Bool(a != b)));
                }
                let b = pop!();
                let a = pop!();
                let eq = a == b;
                push_stack!(Value::Bool(if matches!(instruction.op, Op::Equal) {
                    eq
                } else {
                    !eq
                }));
            }
            Op::Less | Op::LessEqual | Op::Greater | Op::GreaterEqual => {
                match instruction.op {
                    Op::Less => small_int_binary!(|a, b| Some(Value::Bool(a < b))),
                    Op::LessEqual => small_int_binary!(|a, b| Some(Value::Bool(a <= b))),
                    Op::Greater => small_int_binary!(|a, b| Some(Value::Bool(a > b))),
                    _ => small_int_binary!(|a, b| Some(Value::Bool(a >= b))),
                }
                let b = pop!();
                let a = pop!();
                let ord = match (&a, &b) {
                    (Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
                    (Value::Float64(x), Value::Float64(y)) => x.get().partial_cmp(&y.get()),
                    (Value::Text(x), Value::Text(y)) => Some(x.cmp(y)),
                    (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
                    _ => None,
                }
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid operands for comparison",
                        instruction.span,
                    )
                })?;
                let value = match instruction.op {
                    Op::Less => ord.is_lt(),
                    Op::LessEqual => !ord.is_gt(),
                    Op::Greater => ord.is_gt(),
                    Op::GreaterEqual => !ord.is_lt(),
                    _ => unreachable!(),
                };
                push_stack!(Value::Bool(value));
            }
            Op::Jump(target) => {
                if PROFILED {
                    if let Some(profile) = &budget.runtime_profile {
                        if *target < ip {
                            profile.record_function_loop_backedge(function_index);
                            if let Some(profile) = &profile_sample {
                                profile.record_loop_backedge();
                            }
                        }
                    }
                }
                poll_cancellation = *target < ip;
                ip = *target;
            }
            Op::JumpIfFalse(target) => {
                if let Value::Bool(c) = pop!() {
                    budget.record_guest_conditional_branch();
                    if !c {
                        if PROFILED {
                            if let Some(profile) = &budget.runtime_profile {
                                if *target < ip {
                                    profile.record_function_loop_backedge(function_index);
                                    if let Some(profile) = &profile_sample {
                                        profile.record_loop_backedge();
                                    }
                                }
                            }
                        }
                        poll_cancellation = *target < ip;
                        ip = *target;
                    }
                } else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "conditional jump requires Bool",
                        instruction.span,
                    ));
                }
            }
            Op::Call(target, argc) => {
                if *argc
                    == fast_host_forwarders
                        .get(*target)
                        .and_then(|forwarder| *forwarder)
                        .map(|forwarder| forwarder.argument_count)
                        .unwrap_or(usize::MAX)
                    && stack.len() >= *argc
                {
                    if let Some(forwarder) =
                        fast_host_forwarders.get(*target).and_then(|value| *value)
                    {
                        if let Err(mut error) =
                            check_call_depth(artifact, limits, *target, depth.saturating_add(1))
                        {
                            error.trace.push(instruction.span);
                            return Err(error);
                        }
                        let child_started = if PROFILED {
                            profile_sample.as_ref().map(|_| Instant::now())
                        } else {
                            None
                        };
                        let forwarder_result = execute_fast_host_forwarder::<PROFILED, _>(
                            FastHostForwarderExecution {
                                host,
                                artifact,
                                target: *target,
                                forwarder,
                                stack: &mut stack,
                                locals: &mut locals,
                                budget,
                                instruction_fuel: &mut *instruction_fuel,
                                depth: depth.saturating_add(1),
                            },
                        );
                        if let (Some(sample), Some(started)) = (&profile_sample, child_started) {
                            sample.record_child_duration(started.elapsed());
                        }
                        match forwarder_result {
                            Ok(value) => {
                                push_stack!(value);
                                continue;
                            }
                            Err(mut error) => {
                                error.trace.push(instruction.span);
                                return Err(error);
                            }
                        }
                    }
                }
                // A local whose value is dead once the call starts must not keep a second
                // reference alive: it would force the callee to copy a collection it could
                // update in place. The call's result is stored straight back into one local
                // (`set m = f(m, ...)`), or the function returns it, which ends every local.
                match f.code.get(ip).map(|next| &next.op) {
                    Some(Op::Store(slot)) => {
                        if let Some(local) = locals.get_mut(*slot) {
                            if matches!(
                                local,
                                Value::Map(_)
                                    | Value::List(_)
                                    | Value::Float64List(_)
                                    | Value::Text(_)
                            ) {
                                drop_value_fast(std::mem::replace(local, Value::Unit));
                            }
                        }
                    }
                    Some(Op::Return) => {
                        for local in locals.iter_mut() {
                            if matches!(
                                local,
                                Value::Map(_)
                                    | Value::List(_)
                                    | Value::Float64List(_)
                                    | Value::Text(_)
                            ) {
                                drop_value_fast(std::mem::replace(local, Value::Unit));
                            }
                        }
                    }
                    _ => {}
                }
                let local_count = artifact
                    .functions
                    .get(*target)
                    .map_or(*argc, |callee| callee.local_count);
                let mut call_args = pool.take(local_count.max(*argc));
                for _ in 0..*argc {
                    call_args.push(pop!());
                }
                call_args.reverse();
                if shared.nest_calls
                    && nest < NESTED_CALL_LIMIT
                    && host.starts_vm_frame_directly(*target)
                {
                    // What the frame loop would do for this call, without leaving this
                    // execution: the depth check, the frame `start_frame` would build, and on
                    // return the value pushed and the caller re-entered with a cancellation poll.
                    // The fuel reservation carries over, as the loop would hand the caller's back
                    // and take it again for the callee.
                    let span = instruction.span;
                    let callee_depth = depth.saturating_add(1);
                    if let Err(mut error) =
                        check_call_depth(artifact, limits, *target, callee_depth)
                    {
                        error.trace.push(span);
                        return Err(error);
                    }
                    let mut callee =
                        new_vm_frame(artifact, *target, call_args, callee_depth, Some(span));
                    if TRACKED {
                        label_called_frame(host, labels.as_deref(), &mut callee);
                    }
                    match execute_vm_frame_with_forwarders::<PROFILED, TRACKED, _>(
                        host,
                        callee,
                        budget,
                        shared,
                        pool,
                        instruction_fuel,
                        nest + 1,
                    ) {
                        Ok(VmStep::Return(value)) => {
                            stack.push(value);
                            if TRACKED {
                                if let Some(state) = host.labels() {
                                    state.call_returned();
                                }
                            }
                            poll_cancellation = true;
                            stay_on_stack = false;
                            continue;
                        }
                        Ok(step) => {
                            pool.spilled.push(VmFrame {
                                function_index,
                                depth,
                                call_site,
                                locals,
                                stack,
                                ip,
                                labels,
                            });
                            return Ok(step);
                        }
                        Err(mut error) => {
                            error.trace.push(span);
                            return Err(error);
                        }
                    }
                }
                return Ok(VmStep::Call {
                    frame: VmFrame {
                        function_index,
                        depth,
                        call_site,
                        locals,
                        stack,
                        ip,
                        labels,
                    },
                    target: *target,
                    args: call_args,
                    span: instruction.span,
                });
            }
            Op::MakeFn(target) => {
                push_stack!(Value::Function(*target));
            }
            Op::MakeClosure(target, captured) => {
                let mut values = Vec::with_capacity(*captured);
                for _ in 0..*captured {
                    values.push(pop!());
                }
                values.reverse();
                push_stack!(Value::Closure(*target, Shared::new(values)));
            }
            Op::CallFn(argc) => {
                // The index is only meaningful in the artifact that made it, and a worker or a
                // host can hand a function a value built elsewhere, so it is checked here.
                let (target, captured) = match pop!() {
                    Value::Function(index)
                        if artifact
                            .functions
                            .get(index)
                            .is_some_and(|callee| callee.parameters.len() == *argc) =>
                    {
                        (index, None)
                    }
                    Value::Closure(index, values)
                        if artifact.functions.get(index).is_some_and(|callee| {
                            callee.parameters.len() == values.len() + *argc
                        }) =>
                    {
                        (index, Some(values))
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_FN_INVALID",
                            "function value does not name a function of this program",
                            instruction.span,
                        ));
                    }
                };
                let local_count = artifact.functions[target].local_count;
                let captured_count = captured.as_ref().map_or(0, |values| values.len());
                let mut call_args = pool.take(local_count.max(captured_count + *argc));
                if let Some(values) = &captured {
                    call_args.extend(values.iter().cloned());
                }
                let first_argument = call_args.len();
                for _ in 0..*argc {
                    call_args.push(pop!());
                }
                call_args[first_argument..].reverse();
                return Ok(VmStep::Call {
                    frame: VmFrame {
                        function_index,
                        depth,
                        call_site,
                        locals,
                        stack,
                        ip,
                        labels,
                    },
                    target,
                    args: call_args,
                    span: instruction.span,
                });
            }
            Op::Assert => match pop!() {
                Value::Bool(true) => push_stack!(Value::Unit),
                Value::Bool(false) => {
                    return Err(RuntimeError::new(
                        "R_ASSERTION",
                        "assertion failed",
                        instruction.span,
                    ));
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "assert requires Bool",
                        instruction.span,
                    ));
                }
            },
            Op::Show(_) | Op::Format(_) => {
                let arity = show_arity(&instruction.op).unwrap_or(0);
                let value = if arity == 2 {
                    let right = pop!();
                    let left = pop!();
                    apply_show(
                        &instruction.op,
                        &[left, right],
                        limits,
                        budget.as_ref(),
                        instruction.span,
                    )?
                } else {
                    let value = pop!();
                    apply_show(
                        &instruction.op,
                        &[value],
                        limits,
                        budget.as_ref(),
                        instruction.span,
                    )?
                };
                push_stack!(value);
            }
            Op::AssertFail { operands, message } => {
                let message = if *message { Some(pop!()) } else { None };
                let operands = if *operands {
                    let right = pop!();
                    Some((pop!(), right))
                } else {
                    None
                };
                return Err(assertion_error(
                    operands.as_ref().map(|(left, right)| (left, right)),
                    message.as_ref(),
                    &host.artifact().records,
                    instruction.span,
                ));
            }
            Op::AssertValues => {
                let holds = pop!();
                let right = pop!();
                let left = pop!();
                if !matches!(holds, Value::Bool(true)) {
                    return Err(assertion_error(
                        Some((&left, &right)),
                        None,
                        &host.artifact().records,
                        instruction.span,
                    ));
                }
            }
            Op::IsOk => match pop!() {
                Value::ResultOk(_) => push_stack!(Value::Bool(true)),
                Value::ResultErr(_) => push_stack!(Value::Bool(false)),
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "is_ok requires Result",
                        instruction.span,
                    ));
                }
            },
            Op::IsSome => match pop!() {
                Value::OptionSome(_) => push_stack!(Value::Bool(true)),
                Value::OptionNone => push_stack!(Value::Bool(false)),
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "is_some requires Option",
                        instruction.span,
                    ));
                }
            },
            Op::Unwrap => match pop!() {
                Value::ResultOk(value) => push_stack!(*value),
                Value::OptionSome(value) => push_stack!(*value),
                Value::ResultErr(error) => {
                    return Err(RuntimeError::new(
                        "R_RESULT_UNWRAP",
                        format!("cannot unwrap an Err result: {}", shown_value(&error)),
                        instruction.span,
                    ));
                }
                Value::OptionNone => {
                    return Err(RuntimeError::new(
                        "R_OPTION_UNWRAP",
                        "cannot unwrap None",
                        instruction.span,
                    ));
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "unwrap requires Result or Option",
                        instruction.span,
                    ));
                }
            },
            Op::GetError => match pop!() {
                Value::ResultErr(value) => push_stack!(*value),
                Value::ResultOk(_) => {
                    return Err(RuntimeError::new(
                        "R_RESULT_ERROR",
                        "cannot get the error from an Ok result",
                        instruction.span,
                    ));
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "error requires Result",
                        instruction.span,
                    ));
                }
            },
            Op::MakeOk => {
                let value = pop!();
                charge_allocation(budget.as_ref(), size_of::<Value>(), instruction.span)?;
                push_stack!(Value::ResultOk(Box::new(value)));
            }
            Op::MakeErr => {
                let value = pop!();
                charge_allocation(budget.as_ref(), size_of::<Value>(), instruction.span)?;
                push_stack!(Value::ResultErr(Box::new(value)));
            }
            Op::MakeNone => push_stack!(Value::OptionNone),
            Op::MakeSome => {
                let value = pop!();
                charge_allocation(budget.as_ref(), size_of::<Value>(), instruction.span)?;
                push_stack!(Value::OptionSome(Box::new(value)));
            }
            Op::TryResult => match pop!() {
                Value::ResultOk(value) => push_stack!(*value),
                Value::ResultErr(error) => return Ok(VmStep::Return(Value::ResultErr(error))),
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "`?` requires Result",
                        instruction.span,
                    ));
                }
            },
            Op::Print | Op::PrintErr => {
                let v = pop!();
                let remaining_output = limits
                    .output_limit_bytes
                    .saturating_sub(host.program_output_bytes());
                let mut rendered = LimitedString::new(remaining_output);
                if writeln!(&mut rendered, "{v}").is_err() {
                    return Err(RuntimeError::new(
                        "R_OUTPUT_LIMIT",
                        "program output exceeds the configured limit",
                        instruction.span,
                    ));
                }
                charge_allocation(budget.as_ref(), rendered.value.len(), instruction.span)?;
                let stream = if matches!(&instruction.op, Op::PrintErr) {
                    OutputStream::Stderr
                } else {
                    OutputStream::Stdout
                };
                let host_started = if PROFILED {
                    profile_sample.as_ref().map(|_| Instant::now())
                } else {
                    None
                };
                let output_result =
                    host.write_program_output(stream, &rendered.value, instruction.span);
                if let (Some(sample), Some(started)) = (&profile_sample, host_started) {
                    sample.record_host_duration(started.elapsed());
                }
                output_result?;
            }
            Op::Return => {
                let result = pop!();
                if let Some(error) = returned_value_error(
                    &result,
                    f,
                    &host.artifact().records,
                    limits,
                    instruction.span,
                ) {
                    return Err(error);
                }
                pool.give(locals);
                pool.give(stack);
                if TRACKED {
                    if let Some(state) = host.labels() {
                        state.give_back(labels);
                    }
                }
                return Ok(VmStep::Return(result));
            }
            Op::HostCall(index, argc) => {
                instruction_fuel.flush();
                let span = instruction.span;
                let external = artifact.externals.get(*index).ok_or_else(|| {
                    RuntimeError::new(
                        "R_STACK_INVALID",
                        "host call references a missing declaration",
                        span,
                    )
                })?;
                let mut call_args = Vec::with_capacity(*argc);
                for _ in 0..*argc {
                    call_args.push(pop!());
                }
                call_args.reverse();
                if let Some(error) =
                    host_call_argument_error(external, &call_args, artifact, limits, span)
                {
                    return Err(error);
                }
                match host.host_call(external, &call_args, span)? {
                    HostCallAnswer::Value(mut value) => {
                        if let Some(error) =
                            host_call_result_error(external, &value, artifact, limits, span)
                        {
                            return Err(error);
                        }
                        adopt_record_names(&mut value, &artifact.records);
                        push_stack!(value);
                        poll_cancellation = true;
                    }
                    HostCallAnswer::Pending => {
                        return Ok(VmStep::HostCall {
                            frame: VmFrame {
                                function_index,
                                depth,
                                call_site,
                                locals,
                                stack,
                                ip,
                                labels,
                            },
                            external: *index,
                            args: call_args,
                            span,
                        });
                    }
                }
            }
            _ => {
                instruction_fuel.flush();
                let host_started = if PROFILED {
                    profile_sample.as_ref().map(|_| Instant::now())
                } else {
                    None
                };
                let host_result = host.host_op(HostOpContext {
                    instruction,
                    function: f,
                    stack: &mut stack,
                    locals: &mut locals,
                    budget,
                    depth,
                });
                if let (Some(sample), Some(started)) = (&profile_sample, host_started) {
                    sample.record_host_duration(started.elapsed());
                }
                host_result?;
                if let Some(external) = host.take_block_request() {
                    if TRACKED {
                        if let Some(labels) = labels.as_deref_mut() {
                            labels.retry();
                        }
                    }
                    // The instruction could not finish: run it again when the frame resumes,
                    // and do not charge the attempt.
                    budget.refund(1);
                    return Ok(VmStep::HostCall {
                        frame: VmFrame {
                            function_index,
                            depth,
                            call_site,
                            locals,
                            stack,
                            ip: ip - 1,
                            labels,
                        },
                        external,
                        args: Vec::new(),
                        span: instruction.span,
                    });
                }
                // A host operation can stop early on cancellation, leaving no result behind.
                poll_cancellation = true;
                if budget.is_cancelled() || host.externally_cancelled() {
                    continue;
                }
                if host_result_needs_limit_check(&instruction.op) {
                    if let Some(result) = stack.last() {
                        if let Some(error) = value_limit_error(result, limits, instruction.span) {
                            return Err(error);
                        }
                    }
                }
            }
        }
    }
}

/// These operations were reached through forwarding wrappers whose return applied the
/// value limits; the check stays now that they are called directly. `CsvNext` checks its own
/// row, where it knows the shape.
#[doc(hidden)]
pub fn host_result_needs_limit_check(op: &Op) -> bool {
    matches!(
        op,
        Op::JsonTryGet
            | Op::JsonTryIndex
            | Op::JsonTryGetText
            | Op::JsonTryGetInt
            | Op::JsonTryText
            | Op::JsonTryInt
            | Op::JsonTryBool
            | Op::JsonTryFloat
            | Op::FileNextLine
            | Op::TextParseInt
            | Op::TextParseFloat
            | Op::TextCollapseWhitespace
            | Op::TimeParseTimestamp
            | Op::TimeFormatUtc
            | Op::TimeFormatUtcDate
            | Op::HttpResponseJson
    )
}

#[derive(Clone, Copy)]
struct FastHostForwarder {
    argument_count: usize,
    host_operation_ip: usize,
}

struct FastHostForwarderExecution<'a, 'fuel, H: VmHost> {
    host: &'a mut H,
    artifact: &'a Artifact,
    target: usize,
    forwarder: FastHostForwarder,
    stack: &'a mut Vec<Value>,
    locals: &'a mut Vec<Value>,
    budget: &'a Arc<Budget>,
    instruction_fuel: &'a mut InstructionFuel<'fuel>,
    depth: usize,
}

fn fast_host_forwarder(function: &guion_model::Function) -> Option<FastHostForwarder> {
    let argument_count = function.parameters.len();
    if function.local_count != argument_count || function.code.len() != argument_count + 2 {
        return None;
    }
    for (slot, instruction) in function.code.iter().take(argument_count).enumerate() {
        if !matches!(instruction.op, Op::Load(loaded) if loaded == slot) {
            return None;
        }
    }
    let host_operation_ip = argument_count;
    let host_operation = &function.code[host_operation_ip].op;
    let expected_arguments = match host_operation {
        Op::JsonTryGet | Op::JsonTryIndex | Op::JsonTryGetText | Op::JsonTryGetInt => 2,
        Op::JsonTryText
        | Op::JsonTryInt
        | Op::JsonTryBool
        | Op::JsonTryFloat
        | Op::FileNextLine
        | Op::CsvNext
        | Op::TextParseInt
        | Op::TextParseFloat
        | Op::TextCollapseWhitespace
        | Op::TimeParseTimestamp
        | Op::TimeFormatUtc
        | Op::TimeFormatUtcDate
        | Op::HttpResponseJson
        | Op::MakeSome => 1,
        Op::MakeNone => 0,
        _ => return None,
    };
    if expected_arguments != argument_count
        || !matches!(
            function.code.last().map(|instruction| &instruction.op),
            Some(Op::Return)
        )
    {
        return None;
    }
    Some(FastHostForwarder {
        argument_count,
        host_operation_ip,
    })
}

/// The host operation a tiny forwarding function applies to its own parameters, when
/// the function is exactly `Load 0..n; <host operation>; Return`.
pub fn forwarded_host_operation(function: &guion_model::Function) -> Option<Op> {
    fast_host_forwarder(function)
        .map(|forwarder| function.code[forwarder.host_operation_ip].op.clone())
}

fn execute_fast_host_forwarder<const PROFILED: bool, H: VmHost>(
    execution: FastHostForwarderExecution<'_, '_, H>,
) -> Result<Value, RuntimeError> {
    let FastHostForwarderExecution {
        host,
        artifact,
        target,
        forwarder,
        stack,
        locals,
        budget,
        instruction_fuel,
        depth,
    } = execution;
    let function = artifact.functions.get(target).ok_or_else(|| {
        RuntimeError::new(
            "R_CALL_TARGET",
            "function call target is outside the artifact",
            Span::default(),
        )
    })?;
    let argument_start = stack
        .len()
        .checked_sub(forwarder.argument_count)
        .ok_or_else(|| {
            RuntimeError::new(
                "R_STACK_UNDERFLOW",
                "function call has fewer stack values than arguments",
                function
                    .code
                    .first()
                    .map(|instruction| instruction.span)
                    .unwrap_or_default(),
            )
        })?;
    let profile_sample = if PROFILED {
        budget
            .runtime_profile
            .as_ref()
            .filter(|profile| profile.should_sample_vm_frame())
            .map(|profile| VmFrameProfileTimer::new(Arc::clone(profile), &function.name))
    } else {
        None
    };
    for (ip, instruction) in function.code.iter().enumerate() {
        if budget.is_cancelled() || host.externally_cancelled() {
            return Err(cancelled_error(
                budget,
                host.externally_cancelled(),
                instruction.span,
            ));
        }
        if !instruction_fuel.consume() {
            return Err(step_limit_error(budget, instruction.span));
        }
        if PROFILED {
            if let Some(profile) = &budget.runtime_profile {
                if profile.detailed_counters_enabled() {
                    profile.record_opcode_execution(opcode_profile_name(&instruction.op));
                    profile
                        .vm_interpreter_instructions
                        .fetch_add(1, Ordering::Relaxed);
                }
                if let Some(sample) = &profile_sample {
                    sample.record_instruction();
                }
            }
        }
        if ip < forwarder.argument_count {
            if !matches!(instruction.op, Op::Load(_)) {
                unreachable!("forwarder descriptor only accepts parameter loads")
            }
            // The caller's arguments already occupy the stack positions used by the host
            // operation; avoid cloning and pushing another copy of each value.
        } else if ip == forwarder.host_operation_ip {
            match &instruction.op {
                Op::MakeNone => stack.push(Value::OptionNone),
                Op::MakeSome => {
                    let value = stack.pop().ok_or_else(|| {
                        RuntimeError::new(
                            "R_STACK_UNDERFLOW",
                            "option constructor is missing its value",
                            instruction.span,
                        )
                    })?;
                    charge_allocation(budget, size_of::<Value>(), instruction.span)?;
                    stack.push(Value::OptionSome(Box::new(value)));
                }
                _ => {
                    instruction_fuel.flush();
                    let host_started = if PROFILED {
                        profile_sample.as_ref().map(|_| Instant::now())
                    } else {
                        None
                    };
                    let host_result = host.host_op(HostOpContext {
                        instruction,
                        function,
                        stack,
                        locals,
                        budget,
                        depth,
                    });
                    if let (Some(sample), Some(started)) = (&profile_sample, host_started) {
                        sample.record_host_duration(started.elapsed());
                    }
                    host_result?;
                }
            }
        } else {
            let result = stack.pop().ok_or_else(|| {
                RuntimeError::new(
                    "R_STACK_UNDERFLOW",
                    "forwarding function returned without a value",
                    instruction.span,
                )
            })?;
            if !value_matches(&result, &function.result, &artifact.records) {
                return Err(RuntimeError::new(
                    "R_RETURN_INVALID",
                    "function returned a value with an invalid type",
                    instruction.span,
                ));
            }
            if let Some(error) = value_limit_error(&result, &host.limits(), instruction.span) {
                return Err(error);
            }
            stack.truncate(argument_start);
            return Ok(result);
        }
    }
    Err(RuntimeError::new(
        "R_NO_RETURN",
        format!(
            "function `{}` reached the end without a return",
            function.name
        ),
        function
            .code
            .last()
            .map(|instruction| instruction.span)
            .unwrap_or_default(),
    ))
}

fn unique_nested_map_update_target(
    code: &[guion_model::Instruction],
    next_ip: usize,
    stack: &[Value],
    locals: &[Value],
    inner: &Shared<TextMap>,
) -> Option<(usize, SharedText)> {
    let Some(Op::MapSet) = code.get(next_ip).map(|instruction| &instruction.op) else {
        return None;
    };
    let Some(Op::Store(parent_slot)) = code.get(next_ip + 1).map(|instruction| &instruction.op)
    else {
        return None;
    };
    let [.., Value::Map(parent), Value::Text(parent_key)] = stack else {
        return None;
    };
    let Some(Value::Map(local_parent)) = locals.get(*parent_slot) else {
        return None;
    };
    if !Shared::ptr_eq(parent, local_parent)
        || Shared::strong_count(parent) != 2
        || Shared::strong_count(inner) != 2
        || !matches!(parent.get(parent_key.as_ref()), Some(Value::Map(child)) if Shared::ptr_eq(child, inner))
    {
        return None;
    }
    Some((*parent_slot, SharedText::clone(parent_key)))
}

fn unique_pending_nested_map_writeback_target(
    code: &[guion_model::Instruction],
    child_store_ip: usize,
    child_slot: usize,
    locals: &[Value],
    inner: &Shared<TextMap>,
) -> Option<(usize, SharedText)> {
    let Some(Op::Store(stored_child)) = code.get(child_store_ip).map(|instruction| &instruction.op)
    else {
        return None;
    };
    if *stored_child != child_slot {
        return None;
    }

    // The only instructions allowed between storing the updated child and the
    // outer map_set are unconditional branch joins. Reject any expression that
    // could observe either local before the parent writeback.
    let mut ip = child_store_ip.checked_add(1)?;
    let mut writeback = None;
    for _ in 0..16 {
        match &code.get(ip)?.op {
            Op::Jump(target) => ip = *target,
            Op::Load(parent_slot) if *parent_slot != child_slot => {
                let parent_key = match &code.get(ip + 1)?.op {
                    Op::Load(key_slot) => match locals.get(*key_slot)? {
                        Value::Text(key) => SharedText::clone(key),
                        _ => return None,
                    },
                    Op::Const(Value::Text(key)) => SharedText::clone(key),
                    _ => return None,
                };
                if !matches!(code.get(ip + 2).map(|instruction| &instruction.op), Some(Op::Load(slot)) if *slot == child_slot)
                    || !matches!(
                        code.get(ip + 3).map(|instruction| &instruction.op),
                        Some(Op::MapSet)
                    )
                    || !matches!(code.get(ip + 4).map(|instruction| &instruction.op), Some(Op::Store(slot)) if *slot == *parent_slot)
                {
                    return None;
                }
                writeback = Some((*parent_slot, parent_key));
                break;
            }
            _ => return None,
        }
    }
    let (parent_slot, parent_key) = writeback?;

    let Some(Value::Map(local_child)) = locals.get(child_slot) else {
        return None;
    };
    let Some(Value::Map(parent)) = locals.get(parent_slot) else {
        return None;
    };
    if !Shared::ptr_eq(local_child, inner)
        || Shared::strong_count(parent) != 1
        || Shared::strong_count(inner) != 3
    {
        return None;
    }
    let mut matching_key = None;
    for (key, value) in parent.iter() {
        if matches!(value, Value::Map(child) if Shared::ptr_eq(child, inner))
            && matching_key.replace(&**key).is_some()
        {
            return None;
        }
    }
    if matching_key != Some(parent_key.as_ref()) {
        return None;
    }
    Some((parent_slot, parent_key))
}

#[derive(Debug, Default)]
pub struct CopySizeBucket {
    pub copies: AtomicUsize,
    pub estimated_copy_bytes: AtomicUsize,
}

#[derive(Debug, Default)]
pub struct RuntimeProfileCounters {
    sampled_mode: AtomicBool,
    host_operation_events: AtomicUsize,
    pub allocation_charge_events: AtomicUsize,
    pub estimated_allocation_gross_bytes: AtomicUsize,
    pub estimated_allocation_refunded_bytes: AtomicUsize,
    pub list_set_operations: AtomicUsize,
    pub list_set_in_place_updates: AtomicUsize,
    pub list_set_copy_on_write_copies: AtomicUsize,
    pub list_set_estimated_copy_bytes: AtomicUsize,
    pub list_set_copy_size_histogram: [CopySizeBucket; 4],
    pub record_charge_events: AtomicUsize,
    pub record_estimated_bytes: AtomicUsize,
    pub dynamic_guest_conditional_branches: AtomicUsize,
    pub vm_interpreter_instructions: AtomicUsize,
    pub vm_interpreter_frames: AtomicUsize,
    pub vm_sampled_frames: AtomicUsize,
    pub vm_sampled_instructions: AtomicUsize,
    pub vm_sampled_nanoseconds: AtomicU64,
    pub vm_result_option_probe_fast_paths: AtomicUsize,
    pub vm_result_option_unwrap_fast_paths: AtomicUsize,
    pub vm_record_field_load_fast_paths: AtomicUsize,
    pub vm_list_index_load_fast_paths: AtomicUsize,
    pub vm_text_chars_concat_fast_paths: AtomicUsize,
    pub json_parse_nanoseconds: AtomicU64,
    pub json_metrics_nanoseconds: AtomicU64,
    pub opcode_executions: Mutex<BTreeMap<&'static str, u64>>,
    pub opcode_transition_counts: Mutex<BTreeMap<String, u64>>,
    pub function_call_counts: Mutex<BTreeMap<String, u64>>,
    function_profile_names: OnceLock<Vec<String>>,
    function_loop_backedge_counts: OnceLock<Vec<AtomicU64>>,
    sampled_function_counts: Mutex<BTreeMap<String, SampledFunctionProfile>>,
    pub host_operation_counts: Mutex<BTreeMap<&'static str, u64>>,
    pub host_operation_nanoseconds: Mutex<BTreeMap<&'static str, u64>>,
    pub map_set_operations: AtomicUsize,
    pub map_set_in_place_updates: AtomicUsize,
    pub map_set_copy_on_write_copies: AtomicUsize,
    pub map_set_estimated_copy_bytes: AtomicUsize,
    pub map_record_get_operations: AtomicUsize,
    pub map_record_set_operations: AtomicUsize,
    pub map_record_set_in_place_updates: AtomicUsize,
    pub map_record_set_copy_on_write_copies: AtomicUsize,
    pub map_record_set_estimated_map_copy_bytes: AtomicUsize,
    pub map_record_set_estimated_record_copy_bytes: AtomicUsize,
    pub json_set_operations: AtomicUsize,
    pub json_set_copy_on_write_copies: AtomicUsize,
    pub json_set_estimated_copy_bytes: AtomicUsize,
}

#[derive(Debug, Default)]
struct SampledFunctionProfile {
    sampled_frames: u64,
    sampled_instructions: u64,
    sampled_loop_backedges: u64,
    sampled_wall_nanoseconds: u64,
    sampled_host_nanoseconds: u64,
    sampled_child_nanoseconds: u64,
    sampled_guest_nanoseconds: u64,
}

const VM_PROFILE_SAMPLE_RATE_FRAMES: u64 = 1024;

#[inline]
fn vm_profile_sample_hash(frame_index: u64) -> u64 {
    let mut value = frame_index.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

impl RuntimeProfileCounters {
    pub fn initialize_function_profiles(&self, function_names: Vec<String>) {
        let backedges = function_names.iter().map(|_| AtomicU64::new(0)).collect();
        let _ = self.function_profile_names.set(function_names);
        let _ = self.function_loop_backedge_counts.set(backedges);
    }

    pub fn set_sampled_mode(&self, sampled: bool) {
        self.sampled_mode.store(sampled, Ordering::Relaxed);
    }

    #[inline]
    pub fn detailed_counters_enabled(&self) -> bool {
        !self.sampled_mode.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn should_sample_host_operation(&self) -> bool {
        if self.detailed_counters_enabled() {
            return true;
        }
        let event_index = self.host_operation_events.fetch_add(1, Ordering::Relaxed) as u64;
        event_index == 0
            || vm_profile_sample_hash(event_index) & (VM_PROFILE_SAMPLE_RATE_FRAMES - 1) == 0
    }

    #[inline]
    pub fn record_opcode_execution(&self, name: &'static str) {
        if !self.detailed_counters_enabled() {
            return;
        }
        *self
            .opcode_executions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(name)
            .or_default() += 1;
    }

    #[inline]
    pub fn record_opcode_transition(
        &self,
        function_name: &str,
        previous: &'static str,
        current: &'static str,
    ) {
        if !self.detailed_counters_enabled() {
            return;
        }
        let key = format!("{function_name}::{previous}->{current}");
        *self
            .opcode_transition_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key)
            .or_default() += 1;
    }

    #[inline]
    pub fn record_function_call(&self, name: &str) {
        if !self.detailed_counters_enabled() {
            return;
        }
        *self
            .function_call_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(name.to_owned())
            .or_default() += 1;
    }

    #[inline]
    pub fn should_sample_vm_frame(&self) -> bool {
        let frame_index = self.vm_interpreter_frames.fetch_add(1, Ordering::Relaxed) as u64;
        frame_index == 0
            || vm_profile_sample_hash(frame_index) & (VM_PROFILE_SAMPLE_RATE_FRAMES - 1) == 0
    }

    #[inline]
    pub fn record_vm_sample(
        &self,
        function_name: &str,
        instructions: usize,
        loop_backedges: usize,
        wall_nanoseconds: u64,
        host_nanoseconds: u64,
        child_nanoseconds: u64,
    ) {
        let host_nanoseconds = host_nanoseconds.min(wall_nanoseconds);
        let child_nanoseconds = child_nanoseconds.min(wall_nanoseconds - host_nanoseconds);
        let guest_nanoseconds = wall_nanoseconds
            .saturating_sub(host_nanoseconds)
            .saturating_sub(child_nanoseconds);
        self.vm_sampled_frames.fetch_add(1, Ordering::Relaxed);
        self.vm_sampled_instructions
            .fetch_add(instructions, Ordering::Relaxed);
        self.vm_sampled_nanoseconds
            .fetch_add(wall_nanoseconds, Ordering::Relaxed);
        let mut sampled_functions = self
            .sampled_function_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let function = sampled_functions
            .entry(function_name.to_owned())
            .or_default();
        function.sampled_frames += 1;
        function.sampled_instructions += instructions as u64;
        function.sampled_loop_backedges += loop_backedges as u64;
        function.sampled_wall_nanoseconds += wall_nanoseconds;
        function.sampled_host_nanoseconds += host_nanoseconds;
        function.sampled_child_nanoseconds += child_nanoseconds;
        function.sampled_guest_nanoseconds += guest_nanoseconds;
    }

    #[inline]
    pub fn record_function_loop_backedge(&self, function_index: usize) {
        if let Some(count) = self
            .function_loop_backedge_counts
            .get()
            .and_then(|counts| counts.get(function_index))
        {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn record_host_operation(&self, name: &'static str, nanoseconds: u64) {
        *self
            .host_operation_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(name)
            .or_default() += 1;
        *self
            .host_operation_nanoseconds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(name)
            .or_default() += nanoseconds;
    }

    #[inline]
    pub fn record_json_parse(&self, nanoseconds: u64) {
        self.json_parse_nanoseconds
            .fetch_add(nanoseconds, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_json_metrics(&self, nanoseconds: u64) {
        self.json_metrics_nanoseconds
            .fetch_add(nanoseconds, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_map_set(&self, in_place: bool, copied_bytes: usize) {
        self.map_set_operations.fetch_add(1, Ordering::Relaxed);
        if in_place {
            self.map_set_in_place_updates
                .fetch_add(1, Ordering::Relaxed);
        } else {
            self.map_set_copy_on_write_copies
                .fetch_add(1, Ordering::Relaxed);
            self.map_set_estimated_copy_bytes
                .fetch_add(copied_bytes, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn record_map_record_get(&self) {
        self.map_record_get_operations
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_map_record_set(&self, map_copy_bytes: usize, record_copy_bytes: usize) {
        self.map_record_set_operations
            .fetch_add(1, Ordering::Relaxed);
        if map_copy_bytes == 0 && record_copy_bytes == 0 {
            self.map_record_set_in_place_updates
                .fetch_add(1, Ordering::Relaxed);
        } else {
            self.map_record_set_copy_on_write_copies
                .fetch_add(1, Ordering::Relaxed);
            self.map_record_set_estimated_map_copy_bytes
                .fetch_add(map_copy_bytes, Ordering::Relaxed);
            self.map_record_set_estimated_record_copy_bytes
                .fetch_add(record_copy_bytes, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn record_json_set(&self, copied_bytes: usize) {
        self.json_set_operations.fetch_add(1, Ordering::Relaxed);
        if copied_bytes > 0 {
            self.json_set_copy_on_write_copies
                .fetch_add(1, Ordering::Relaxed);
            self.json_set_estimated_copy_bytes
                .fetch_add(copied_bytes, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn record_allocation_charge(&self, bytes: usize) {
        self.allocation_charge_events
            .fetch_add(1, Ordering::Relaxed);
        self.estimated_allocation_gross_bytes
            .fetch_add(bytes, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_allocation_refund(&self, bytes: usize) {
        self.estimated_allocation_refunded_bytes
            .fetch_add(bytes, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_list_set_operation(&self) {
        self.list_set_operations.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_list_set_in_place_update(&self) {
        self.list_set_in_place_updates
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_list_set_copy(&self, elements: usize, bytes: usize) {
        self.list_set_copy_on_write_copies
            .fetch_add(1, Ordering::Relaxed);
        self.list_set_estimated_copy_bytes
            .fetch_add(bytes, Ordering::Relaxed);
        let bucket = match elements {
            0..=8 => &self.list_set_copy_size_histogram[0],
            9..=32 => &self.list_set_copy_size_histogram[1],
            33..=128 => &self.list_set_copy_size_histogram[2],
            _ => &self.list_set_copy_size_histogram[3],
        };
        bucket.copies.fetch_add(1, Ordering::Relaxed);
        bucket
            .estimated_copy_bytes
            .fetch_add(bytes, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_record_charge(&self, bytes: usize) {
        self.record_charge_events.fetch_add(1, Ordering::Relaxed);
        self.record_estimated_bytes
            .fetch_add(bytes, Ordering::Relaxed);
    }

    #[inline]
    pub fn record_guest_conditional_branch(&self) {
        self.dynamic_guest_conditional_branches
            .fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn to_json(&self) -> guion_json::Value {
        let sampled_mode = self.sampled_mode.load(Ordering::Relaxed);
        let gross_bytes = self
            .estimated_allocation_gross_bytes
            .load(Ordering::Relaxed);
        let refunded_bytes = self
            .estimated_allocation_refunded_bytes
            .load(Ordering::Relaxed);
        let copy_size_bucket = |bucket: &CopySizeBucket| {
            guion_json::json!({
                "copies": bucket.copies.load(Ordering::Relaxed),
                "estimated_copy_bytes": bucket.estimated_copy_bytes.load(Ordering::Relaxed),
            })
        };
        let opcode_executions = self
            .opcode_executions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, count)| ((*name).to_owned(), guion_json::json!(count)))
            .collect::<guion_json::Map<_, _>>();
        let opcode_transition_counts = self
            .opcode_transition_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, count)| (name.clone(), guion_json::json!(count)))
            .collect::<guion_json::Map<_, _>>();
        let function_call_counts = self
            .function_call_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, count)| (name.clone(), guion_json::json!(count)))
            .collect::<guion_json::Map<_, _>>();
        let function_loop_backedge_counts = match (
            self.function_profile_names.get(),
            self.function_loop_backedge_counts.get(),
        ) {
            (Some(names), Some(counts)) => names
                .iter()
                .zip(counts)
                .filter_map(|(name, count)| {
                    let count = count.load(Ordering::Relaxed);
                    (count > 0).then(|| (name.clone(), guion_json::json!(count)))
                })
                .collect::<guion_json::Map<_, _>>(),
            _ => guion_json::Map::new(),
        };
        let sampled_functions = self
            .sampled_function_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, counts)| {
                (
                    name.clone(),
                    guion_json::json!({
                        "sampled_frames": counts.sampled_frames,
                        "sampled_instructions": counts.sampled_instructions,
                        "sampled_loop_backedges": counts.sampled_loop_backedges,
                        "sampled_wall_nanoseconds": counts.sampled_wall_nanoseconds,
                        "sampled_host_nanoseconds": counts.sampled_host_nanoseconds,
                        "sampled_child_nanoseconds": counts.sampled_child_nanoseconds,
                        "sampled_guest_nanoseconds": counts.sampled_guest_nanoseconds,
                    }),
                )
            })
            .collect::<guion_json::Map<_, _>>();
        let host_operation_counts = self
            .host_operation_counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, count)| ((*name).to_owned(), guion_json::json!(count)))
            .collect::<guion_json::Map<_, _>>();
        let host_operation_nanoseconds = self
            .host_operation_nanoseconds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(name, nanos)| ((*name).to_owned(), guion_json::json!(nanos)))
            .collect::<guion_json::Map<_, _>>();
        guion_json::json!({
            "scope": "latest guest invocation",
            "profile_detail": if sampled_mode { "sampled" } else { "detailed" },
            "estimated_guest_allocation_budget_charges": {
                "successful_events": self.allocation_charge_events.load(Ordering::Relaxed),
                "estimated_gross_bytes": gross_bytes,
                "estimated_refunded_bytes": refunded_bytes,
                "estimated_net_bytes": gross_bytes.saturating_sub(refunded_bytes),
            },
            "list_set": {
                "operations": self.list_set_operations.load(Ordering::Relaxed),
                "in_place_updates": self.list_set_in_place_updates.load(Ordering::Relaxed),
                "copy_on_write_copies": self.list_set_copy_on_write_copies.load(Ordering::Relaxed),
                "estimated_copy_bytes": self.list_set_estimated_copy_bytes.load(Ordering::Relaxed),
                "copy_size_histogram": {
                    "unit": "elements",
                    "buckets": {
                        "0-8": copy_size_bucket(&self.list_set_copy_size_histogram[0]),
                        "9-32": copy_size_bucket(&self.list_set_copy_size_histogram[1]),
                        "33-128": copy_size_bucket(&self.list_set_copy_size_histogram[2]),
                        "129+": copy_size_bucket(&self.list_set_copy_size_histogram[3]),
                    },
                },
            },
            "record_charges": {
                "events": self.record_charge_events.load(Ordering::Relaxed),
                "estimated_bytes": self.record_estimated_bytes.load(Ordering::Relaxed),
            },
            "dynamic_guest_conditional_branch_executions": self.dynamic_guest_conditional_branches.load(Ordering::Relaxed),
            "opcode_executions": opcode_executions,
            "opcode_transition_counts": opcode_transition_counts,
            "function_call_counts": function_call_counts,
            "function_loop_backedge_counts": function_loop_backedge_counts,
            "vm_interpreter": {
                "instructions": if sampled_mode {
                    guion_json::Value::Null
                } else {
                    guion_json::json!(self.vm_interpreter_instructions.load(Ordering::Relaxed))
                },
                "instructions_are_sampled": sampled_mode,
                "frames": self.vm_interpreter_frames.load(Ordering::Relaxed),
                "sampled_frames": self.vm_sampled_frames.load(Ordering::Relaxed),
                "sampled_instructions": self.vm_sampled_instructions.load(Ordering::Relaxed),
                "sampled_nanoseconds": self.vm_sampled_nanoseconds.load(Ordering::Relaxed),
                "sample_rate_frames": VM_PROFILE_SAMPLE_RATE_FRAMES,
                "result_option_probe_fast_paths": self
                    .vm_result_option_probe_fast_paths
                    .load(Ordering::Relaxed),
                "result_option_unwrap_fast_paths": self
                    .vm_result_option_unwrap_fast_paths
                    .load(Ordering::Relaxed),
                "record_field_load_fast_paths": self
                    .vm_record_field_load_fast_paths
                    .load(Ordering::Relaxed),
                "list_index_load_fast_paths": self
                    .vm_list_index_load_fast_paths
                    .load(Ordering::Relaxed),
                "text_chars_concat_fast_paths": self
                    .vm_text_chars_concat_fast_paths
                    .load(Ordering::Relaxed),
                "sampled_wall_time_is_inclusive_of_host_operations": true,
                "sampled_functions": sampled_functions,
            },
            "host_operations": {
                "timings_are_sampled": sampled_mode,
                "sample_rate_operations": if sampled_mode { VM_PROFILE_SAMPLE_RATE_FRAMES } else { 1 },
                "counts": host_operation_counts,
                "inclusive_nanoseconds": host_operation_nanoseconds,
            },
            "json_phase_nanoseconds": {
                "parse_and_reserved_key_handling": self.json_parse_nanoseconds.load(Ordering::Relaxed),
                "post_parse_metrics_traversal": self.json_metrics_nanoseconds.load(Ordering::Relaxed),
            },
            "map_set": {
                "operations": self.map_set_operations.load(Ordering::Relaxed),
                "in_place_updates": self.map_set_in_place_updates.load(Ordering::Relaxed),
                "copy_on_write_copies": self.map_set_copy_on_write_copies.load(Ordering::Relaxed),
                "estimated_copy_bytes": self.map_set_estimated_copy_bytes.load(Ordering::Relaxed),
            },
            "map_record_update": {
                "reads": self.map_record_get_operations.load(Ordering::Relaxed),
                "operations": self.map_record_set_operations.load(Ordering::Relaxed),
                "in_place_updates": self.map_record_set_in_place_updates.load(Ordering::Relaxed),
                "copy_on_write_copies": self.map_record_set_copy_on_write_copies.load(Ordering::Relaxed),
                "estimated_map_copy_bytes": self.map_record_set_estimated_map_copy_bytes.load(Ordering::Relaxed),
                "estimated_record_copy_bytes": self.map_record_set_estimated_record_copy_bytes.load(Ordering::Relaxed),
            },
            "json_set": {
                "operations": self.json_set_operations.load(Ordering::Relaxed),
                "copy_on_write_copies": self.json_set_copy_on_write_copies.load(Ordering::Relaxed),
                "estimated_copy_bytes": self.json_set_estimated_copy_bytes.load(Ordering::Relaxed),
            },
            "metric_limits": {
                "allocation": "estimated guest-data budget charges, not host allocator calls",
                "branches": "executed guest conditional branches, not hardware branch-misprediction counts",
                "vm_sampled_time": "sampled wall time includes host calls and inline fast-forwarded guest children; sampled_functions subtracts both to estimate exclusive guest time; deterministic hash sampling targets one in 1024 frames and always includes the first frame; attribution only, not final benchmark timing",
                "vm_instruction_counts": if sampled_mode { "exact instruction count omitted in sampled mode; sampled_instructions records selected frames" } else { "exact executed instruction count" },
                "opcode_counts": if sampled_mode { "exact opcode counts are omitted in sampled mode; use detailed mode" } else { "exact executed opcode counts" },
                "opcode_transitions": if sampled_mode { "opcode transitions are omitted in sampled mode; use detailed mode" } else { "exact adjacent opcode transitions attributed to the current function" },
                "function_calls": if sampled_mode { "exact function call counts are omitted in sampled mode; use detailed mode" } else { "exact function call counts" },
                "host_operation_time": if sampled_mode { "sampled inclusive time at the host-op boundary; counts and time are sampled together; nested parse/metrics timers overlap and must not be summed" } else { "inclusive time at host-op boundary; nested parse/metrics timers overlap and must not be summed" },
            },
        })
    }
}

struct VmFrameProfileTimer {
    profile: Arc<RuntimeProfileCounters>,
    function_name: String,
    started: Instant,
    instructions: Cell<usize>,
    loop_backedges: Cell<usize>,
    host_nanoseconds: Cell<u64>,
    child_nanoseconds: Cell<u64>,
}

impl VmFrameProfileTimer {
    fn new(profile: Arc<RuntimeProfileCounters>, function_name: &str) -> Self {
        Self {
            profile,
            function_name: function_name.to_owned(),
            started: Instant::now(),
            instructions: Cell::new(0),
            loop_backedges: Cell::new(0),
            host_nanoseconds: Cell::new(0),
            child_nanoseconds: Cell::new(0),
        }
    }

    #[inline]
    fn record_instruction(&self) {
        self.instructions.set(self.instructions.get() + 1);
    }

    #[inline]
    fn record_loop_backedge(&self) {
        self.loop_backedges.set(self.loop_backedges.get() + 1);
    }

    #[inline]
    fn record_host_duration(&self, duration: std::time::Duration) {
        let elapsed = duration.as_nanos().min(u64::MAX as u128) as u64;
        self.host_nanoseconds
            .set(self.host_nanoseconds.get().saturating_add(elapsed));
    }

    #[inline]
    fn record_child_duration(&self, duration: std::time::Duration) {
        let elapsed = duration.as_nanos().min(u64::MAX as u128) as u64;
        self.child_nanoseconds
            .set(self.child_nanoseconds.get().saturating_add(elapsed));
    }
}

impl Drop for VmFrameProfileTimer {
    fn drop(&mut self) {
        let loop_backedges = self.loop_backedges.get();
        self.profile.record_vm_sample(
            &self.function_name,
            self.instructions.get(),
            loop_backedges,
            self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            self.host_nanoseconds.get(),
            self.child_nanoseconds.get(),
        );
    }
}

pub fn opcode_profile_name(op: &Op) -> &'static str {
    match op {
        Op::Const(_) => "Const",
        Op::Constant(_) => "Constant",
        Op::Load(_) => "Load",
        Op::Store(_) => "Store",
        Op::Pop => "Pop",
        Op::Add => "Add",
        Op::Subtract => "Subtract",
        Op::Multiply => "Multiply",
        Op::Negate => "Negate",
        Op::Not => "Not",
        Op::Equal => "Equal",
        Op::NotEqual => "NotEqual",
        Op::Less => "Less",
        Op::LessEqual => "LessEqual",
        Op::Greater => "Greater",
        Op::GreaterEqual => "GreaterEqual",
        Op::Jump(_) => "Jump",
        Op::JumpIfFalse(_) => "JumpIfFalse",
        Op::Call(_, _) => "Call",
        Op::Print => "Print",
        Op::PrintErr => "PrintErr",
        Op::Return => "Return",
        Op::Length => "Length",
        Op::Index => "Index",
        Op::MakeList(_) => "MakeList",
        Op::MakeMap(_) => "MakeMap",
        Op::MakeTypedList(_) => "MakeTypedList",
        Op::MakeTypedMap(_) => "MakeTypedMap",
        Op::MapKeys => "MapKeys",
        Op::MapSet => "MapSet",
        Op::MapRecordGet(_, _, _) => "MapRecordGet",
        Op::MapRecordSet(_, _, _) => "MapRecordSet",
        Op::MapHas => "MapHas",
        Op::ListPush => "ListPush",
        Op::ListPushLocal(_) => "ListPushLocal",
        Op::ListSet => "ListSet",
        Op::ListSetLocal(_) => "ListSetLocal",
        Op::ArraySetLocal(_) => "ArraySetLocal",
        Op::Divide => "Divide",
        Op::FloatSqrt => "FloatSqrt",
        Op::JsonAsFloat => "JsonAsFloat",
        Op::IntegerDivide => "IntegerDivide",
        Op::FloorDivide => "FloorDivide",
        Op::Remainder => "Remainder",
        Op::MakeRecord(_, _) => "MakeRecord",
        Op::GetField(_, _) => "GetField",
        Op::ParallelMap(_) => "ParallelMap",
        Op::ReadText => "ReadText",
        Op::WriteText => "WriteText",
        Op::WriteTextAtomic => "WriteTextAtomic",
        Op::ReadBytes => "ReadBytes",
        Op::WriteBytes => "WriteBytes",
        Op::Args => "Args",
        Op::ArgsFrom => "ArgsFrom",
        Op::Assert => "Assert",
        Op::Show(function) => function.op_name(),
        Op::Format(_) => "Format",
        Op::AssertFail { .. } => "AssertFail",
        Op::AssertValues => "AssertValues",
        Op::IsOk => "IsOk",
        Op::Unwrap => "Unwrap",
        Op::GetError => "GetError",
        Op::TaskIndex => "TaskIndex",
        Op::TaskCode => "TaskCode",
        Op::TaskMessage => "TaskMessage",
        Op::PythonCall(_, _) => "PythonCall",
        Op::PythonCallKw(_, _, _) => "PythonCallKw",
        Op::HostCall(_, _) => "HostCall",
        Op::HttpGet => "HttpGet",
        Op::JsonParse => "JsonParse",
        Op::JsonStringify => "JsonStringify",
        Op::JsonStringifyPairs => "JsonStringifyPairs",
        Op::JsonNull => "JsonNull",
        Op::JsonBool => "JsonBool",
        Op::JsonInt => "JsonInt",
        Op::JsonFloat => "JsonFloat",
        Op::JsonText => "JsonText",
        Op::JsonArray => "JsonArray",
        Op::JsonObject => "JsonObject",
        Op::JsonPush => "JsonPush",
        Op::JsonSet => "JsonSet",
        Op::JsonGet => "JsonGet",
        Op::JsonIndex => "JsonIndex",
        Op::JsonHas => "JsonHas",
        Op::JsonLength => "JsonLength",
        Op::JsonAsText => "JsonAsText",
        Op::JsonAsInt => "JsonAsInt",
        Op::JsonAsBool => "JsonAsBool",
        Op::JsonIsNull => "JsonIsNull",
        Op::JsonIntColumn => "JsonIntColumn",
        Op::JsonTextCategories => "JsonTextCategories",
        Op::JsonAsIntList => "JsonAsIntList",
        Op::JsonProjectColumns => "JsonProjectColumns",
        Op::JsonTextCategoriesValues => "JsonTextCategoriesValues",
        Op::JsonPushLocal(_) => "JsonPushLocal",
        Op::JsonSetLocal(_) => "JsonSetLocal",
        Op::JsonErrorMessage => "JsonErrorMessage",
        Op::JsonErrorLine => "JsonErrorLine",
        Op::JsonErrorColumn => "JsonErrorColumn",
        Op::JsonErrorCode => "JsonErrorCode",
        Op::FileErrorCode => "FileErrorCode",
        Op::FileErrorMessage => "FileErrorMessage",
        Op::FileErrorLine => "FileErrorLine",
        Op::FileErrorColumn => "FileErrorColumn",
        Op::HttpErrorCode => "HttpErrorCode",
        Op::HttpErrorMessage => "HttpErrorMessage",
        Op::MakeNone => "MakeNone",
        Op::MakeSome => "MakeSome",
        Op::IsSome => "IsSome",
        Op::MakeOk => "MakeOk",
        Op::MakeErr => "MakeErr",
        Op::TryResult => "TryResult",
        Op::HttpRequest => "HttpRequest",
        Op::HttpRequestWithTimeout => "HttpRequestWithTimeout",
        Op::HttpRequestBytes => "HttpRequestBytes",
        Op::Environment => "Environment",
        Op::TextChars => "TextChars",
        Op::TextSlice => "TextSlice",
        Op::TextJoin => "TextJoin",
        Op::TextFind => "TextFind",
        Op::TextSplit => "TextSplit",
        Op::TextReplace => "TextReplace",
        Op::TextTrim => "TextTrim",
        Op::Math(function) => function.op_name(),
        Op::List(function) => function.op_name(),
        Op::Collection(function) => function.op_name(),
        Op::CollectionLocal(function, _) => function.local_op_name(),
        Op::Array(function, _) => function.op_name(),
        Op::Codec(function) => function.op_name(),
        Op::Crypto(function) => function.op_name(),
        Op::Fs(function) => function.op_name(),
        Op::Regex(function) => function.op_name(),
        Op::Xml(function) => function.op_name(),
        Op::Html(function) => function.op_name(),
        Op::Document(function) => function.op_name(),
        Op::Charset(function) => function.op_name(),
        Op::Parquet(function) => function.op_name(),
        Op::Frames(function) => function.op_name(),
        Op::Zstd(function) => function.op_name(),
        Op::Brotli(function) => function.op_name(),
        Op::Deflate(function) => function.op_name(),
        Op::Archive(function) => function.op_name(),
        Op::Bzip2(function) => function.op_name(),
        Op::Xz(function) => function.op_name(),
        Op::Process(function) => function.op_name(),
        Op::Net(function) => function.op_name(),
        Op::Tls(function) => function.op_name(),
        Op::HttpStream(function) => function.op_name(),
        Op::IntToFloat => "IntToFloat",
        Op::FloatToInt => "FloatToInt",
        Op::NumberToText => "NumberToText",
        Op::RandomMix => "RandomMix",
        Op::RandomSeed => "RandomSeed",
        Op::RandomAdvance => "RandomAdvance",
        Op::RandomBits => "RandomBits",
        Op::RandomUnitFloat => "RandomUnitFloat",
        Op::RandomBelow => "RandomBelow",
        Op::BytesFromInts => "BytesFromInts",
        Op::BytesFromText => "BytesFromText",
        Op::BytesJoin => "BytesJoin",
        Op::Float64Bits => "Float64Bits",
        Op::FileOpenLines => "FileOpenLines",
        Op::FileNextLine => "FileNextLine",
        Op::FileClose => "FileClose",
        Op::CsvOpen => "CsvOpen",
        Op::CsvNext => "CsvNext",
        Op::CsvEncode => "CsvEncode",
        Op::CsvReadColumns => "CsvReadColumns",
        Op::SortNatural => "SortNatural",
        Op::SortByKey(_) => "SortByKey",
        Op::MakeFn(_) => "MakeFn",
        Op::MakeClosure(..) => "MakeClosure",
        Op::CallFn(_) => "CallFn",
        Op::RandomBytes => "RandomBytes",
        Op::Sleep => "Sleep",
        Op::TextLower => "TextLower",
        Op::TextUpper => "TextUpper",
        Op::JsonKeys => "JsonKeys",
        Op::JsonKeysInOrder => "JsonKeysInOrder",
        Op::FileOpenWriter => "FileOpenWriter",
        Op::FileWrite => "FileWrite",
        Op::FileCloseWriter => "FileCloseWriter",
        Op::ZstdCompress => "ZstdCompress",
        Op::ZstdDecompress => "ZstdDecompress",
        Op::SnappyCompress => "SnappyCompress",
        Op::SnappyDecompress => "SnappyDecompress",
        Op::Lz4Compress => "Lz4Compress",
        Op::Lz4Decompress => "Lz4Decompress",
        Op::ParquetSchema => "ParquetSchema",
        Op::ParquetRows => "ParquetRows",
        Op::ParquetReadColumns => "ParquetReadColumns",
        Op::ParquetReadColumnsBytes => "ParquetReadColumnsBytes",
        Op::ParquetWriteColumns => "ParquetWriteColumns",
        Op::JsonStringifyPretty => "JsonStringifyPretty",
        Op::JsonStringifyWith => "JsonStringifyWith",
        Op::JsonReformat => "JsonReformat",
        Op::JsonKeysOrdered => "JsonKeysOrdered",
        Op::TomlParseWith => "TomlParseWith",
        Op::TomlGetJson => "TomlGetJson",
        Op::TomlPutJson => "TomlPutJson",
        Op::TomlRemove => "TomlRemove",
        Op::TomlFromJson => "TomlFromJson",
        Op::TomlKind => "TomlKind",
        Op::TomlGetFloat => "TomlGetFloat",
        Op::TomlGetDatetime => "TomlGetDatetime",
        Op::TomlPutFloat => "TomlPutFloat",
        Op::TomlPutDatetime => "TomlPutDatetime",
        Op::TomlVersion => "TomlVersion",
        Op::TomlLen => "TomlLen",
        Op::TomlGetInstant => "TomlGetInstant",
        Op::UnicodeCase => "UnicodeCase",
        Op::UnicodeIsNormalized => "UnicodeIsNormalized",
        Op::UnicodeSegments => "UnicodeSegments",
        Op::UnicodeWidth => "UnicodeWidth",
        Op::UnicodeProperty => "UnicodeProperty",
        Op::UnicodeFlag => "UnicodeFlag",
        Op::UnicodeLookup => "UnicodeLookup",
        Op::UnicodeCompare => "UnicodeCompare",
        Op::UnicodeSortKey => "UnicodeSortKey",
        Op::UnicodeCaselessEq => "UnicodeCaselessEq",
        Op::UnicodeVersion => "UnicodeVersion",
        Op::UnicodeLocales => "UnicodeLocales",
        Op::UnicodeBidiLevels => "UnicodeBidiLevels",
        Op::UnicodeBidiReorder => "UnicodeBidiReorder",
        Op::IntToTextRadix => "IntToTextRadix",
        Op::TextParseIntRadix => "TextParseIntRadix",
        Op::StdinReadLine => "StdinReadLine",
        Op::StdinReadAll => "StdinReadAll",
        Op::HigherOrder(_) => "HigherOrder",
        Op::TogetherEnter => "TogetherEnter",
        Op::TogetherExit => "TogetherExit",
        Op::TaskWait => "TaskWait",
        Op::TaskWaitWithin => "TaskWaitWithin",
        Op::ChannelNew(_) => "ChannelNew",
        Op::ChannelSend => "ChannelSend",
        Op::ChannelReceive => "ChannelReceive",
        Op::ChannelClose => "ChannelClose",
        Op::FirstReady(_) => "FirstReady",
        Op::FirstValue(_) => "FirstValue",
        Op::JsonTryGet => "JsonTryGet",
        Op::JsonTryIndex => "JsonTryIndex",
        Op::JsonTryText => "JsonTryText",
        Op::JsonTryInt => "JsonTryInt",
        Op::JsonTryBool => "JsonTryBool",
        Op::JsonTryFloat => "JsonTryFloat",
        Op::JsonTryGetText => "JsonTryGetText",
        Op::JsonTryGetInt => "JsonTryGetInt",
        Op::TimeParseDate => "TimeParseDate",
        Op::TimeParseTimestamp => "TimeParseTimestamp",
        Op::TimeFormatUtc => "TimeFormatUtc",
        Op::TimeFormatUtcDate => "TimeFormatUtcDate",
        Op::UnixTimeMs => "UnixTimeMs",
        Op::TimeTodayLocal => "TimeTodayLocal",
        Op::TimeResolveLocal => "TimeResolveLocal",
        Op::TimeZoneDataVersion => "TimeZoneDataVersion",
        Op::SemVerParse => "SemVerParse",
        Op::SemVerCompare => "SemVerCompare",
        Op::CliParse => "CliParse",
        Op::FsWalk => "FsWalk",
        Op::ListGetOption => "ListGetOption",
        Op::MapGetOption => "MapGetOption",
        Op::TextParseInt => "TextParseInt",
        Op::TextParseFloat => "TextParseFloat",
        Op::SortBy(_) => "SortBy",
        Op::SortByIntKey(_) => "SortByIntKey",
        Op::MergeSortedByIntKey(_) => "MergeSortedByIntKey",
        Op::TextCaseFold => "TextCaseFold",
        Op::TextCollapseWhitespace => "TextCollapseWhitespace",
        Op::TextNormalize => "TextNormalize",
        Op::CryptoHmacSha256 => "CryptoHmacSha256",
        Op::CryptoVerifyHmacSha256 => "CryptoVerifyHmacSha256",
        Op::SqliteOpen => "SqliteOpen",
        Op::SqliteBegin => "SqliteBegin",
        Op::SqliteBeginRead => "SqliteBeginRead",
        Op::LogAppend => "LogAppend",
        Op::LogDefaultLevel => "LogDefaultLevel",
        Op::GzipCompress => "GzipCompress",
        Op::GzipDecompress => "GzipDecompress",
        Op::ZlibCompress => "ZlibCompress",
        Op::ZlibDecompress => "ZlibDecompress",
        Op::YamlParse => "YamlParse",
        Op::SqliteExecute => "SqliteExecute",
        Op::SqliteQuery => "SqliteQuery",
        Op::SqliteCommit => "SqliteCommit",
        Op::SqliteRollback => "SqliteRollback",
        Op::SqliteClose => "SqliteClose",
        Op::TomlParse => "TomlParse",
        Op::TomlHas => "TomlHas",
        Op::TomlGetText => "TomlGetText",
        Op::TomlGetTextList => "TomlGetTextList",
        Op::TomlKeys => "TomlKeys",
        Op::TomlGetInt => "TomlGetInt",
        Op::TomlGetBool => "TomlGetBool",
        Op::TomlPutText => "TomlPutText",
        Op::TomlPutInt => "TomlPutInt",
        Op::TomlPutBool => "TomlPutBool",
        Op::TomlRender => "TomlRender",
        Op::CalendarParse => "CalendarParse",
        Op::HttpResponseText => "HttpResponseText",
        Op::HttpResponseJson => "HttpResponseJson",
    }
}

/// A cloneable, one-invocation cancellation signal for [`Instance::invoke_with_cancellation`].
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    pub cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

pub struct VmFrame {
    pub function_index: usize,
    pub depth: usize,
    pub call_site: Option<Span>,
    pub locals: Vec<Value>,
    pub stack: Vec<Value>,
    pub ip: usize,
    /// The labels of the locals and the stack, in a run with data terms.
    pub labels: Option<Box<labels::FrameLabels>>,
}

pub enum FrameStart {
    Returned(Value),
    Vm(VmFrame),
    /// Resume a native call chain as a VM stack, ordered outermost to innermost.
    VmFrames(Vec<VmFrame>),
}

pub enum VmStep {
    Call {
        frame: VmFrame,
        target: usize,
        args: Vec<Value>,
        span: Span,
    },
    Return(Value),
    /// The embedder will answer a host call later. `frame` is past the call instruction with
    /// the arguments already popped.
    HostCall {
        frame: VmFrame,
        external: usize,
        args: Vec<Value>,
        span: Span,
    },
}

pub fn append_guest_call_trace(
    error: &mut RuntimeError,
    call_site: Option<Span>,
    ancestors: &[VmFrame],
) {
    if let Some(span) = call_site {
        error.trace.push(span);
    }
    for frame in ancestors.iter().rev() {
        if let Some(span) = frame.call_site {
            error.trace.push(span);
        }
    }
}

/// The allocation allowance one invocation and its parallel workers draw from. While no
/// workers share it, one thread updates it with plain loads and stores, as an atomic
/// read-modify-write on every allocation costs a locked instruction on x86_64.
#[derive(Debug)]
pub struct AllocationPool {
    remaining: AtomicUsize,
    limit: usize,
    /// Parallel operations currently sharing this pool with worker threads.
    sharers: AtomicUsize,
    /// Charge tallies in progress (see `Budget::begin_tally`).
    tallies: AtomicUsize,
    /// The least the allowance has been, as read just before a refund; `low_water` combines it
    /// with the current allowance. A parallel item's peak charge is read from it.
    low: AtomicUsize,
    /// Whether a charge or an instruction was ever refused under this allowance, or under the
    /// allowance of a parallel call made while it was in force.
    refused: AtomicBool,
    /// Whether a parallel call was made while this allowance was in force.
    nested: AtomicBool,
    /// Whether this allowance is one worker's share of a parallel call. It is not refilled from
    /// what the process holds, as every worker would be given the whole limit that way: a worker
    /// that needs more than its share is refused and its item runs again after the others.
    share_only: AtomicBool,
    /// Whether this allowance is one item's of a parallel call, so that the memory the process
    /// holds is no measure of it: it holds what the other items have made too.
    held_apart: AtomicBool,
    /// Numberings of packed text columns kept for this run, oldest first. Their bytes are charged
    /// to this pool, and they are dropped before a charge is refused.
    kept: std::sync::Mutex<Vec<frames_packed::Kept>>,
    /// The bytes charged for `kept`.
    kept_bytes: AtomicUsize,
    /// Whether machine code is running under this allowance: its charges are measured.
    measured: AtomicBool,
    /// The part of the allowance set aside while machine code runs: `remaining` then holds
    /// only what may be charged before the allowance is next compared with the memory the
    /// process holds, and the charge that runs it out makes the comparison (`take_parked`).
    /// A charge that fits costs nothing more for it. 0 when no comparison is due: machine
    /// code is not running, there is nothing to compare with (no probe, a worker's share),
    /// or worker threads share the pool.
    parked: AtomicUsize,
    /// The least the whole allowance was up to the last change of `parked`, and what parallel
    /// calls committed: `low` counts `remaining` alone since then.
    low_before: AtomicUsize,
    /// The bytes machine code may still charge before the next comparison, as it was when
    /// machine code was last left: what the interpreter charges in between does not count.
    /// `usize::MAX` where there is nothing to compare with.
    unchecked: AtomicUsize,
    /// The bytes of the last charge that was refused, 0 when none was since it was last
    /// cleared (`Budget::take_refused_bytes`).
    last_refused: AtomicUsize,
}

/// The bytes charged between two comparisons of the allowance with the memory held: a 32nd of
/// the limit, between 256 KiB and 4 MiB. What a charge leaves out (the spare room of a list
/// that doubles, the room an allocator keeps) is found within this much charging.
fn live_check_step(limit: usize) -> usize {
    (limit / 32).clamp(256 * 1024, 4 * 1024 * 1024)
}

thread_local! {
    /// The net bytes this thread has charged to any pool while a tally was running.
    static CHARGE_TALLY: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[inline]
fn tally_add(bytes: i64) {
    CHARGE_TALLY.with(|tally| tally.set(tally.get().wrapping_add(bytes)));
}

/// Counts what the current thread charges to a budget between its creation and `charged`.
/// Unlike a before/after reading of the pool, it leaves out what other threads charge to the
/// same pool meanwhile and what a refill from live memory adds back.
pub struct ChargeTally<'a> {
    pool: &'a AllocationPool,
    start: i64,
}

impl ChargeTally<'_> {
    /// The net bytes this thread has charged since the tally began.
    pub fn charged(&self) -> usize {
        let now = CHARGE_TALLY.with(|tally| tally.get());
        usize::try_from(now.wrapping_sub(self.start)).unwrap_or(0)
    }
}

impl Drop for ChargeTally<'_> {
    fn drop(&mut self) {
        self.pool.tallies.fetch_sub(1, Ordering::Relaxed);
    }
}

static LIVE_MEMORY_PROBE: std::sync::OnceLock<fn() -> usize> = std::sync::OnceLock::new();

/// Registers a measure of the memory the process holds now. With one registered, the
/// allocation limit bounds memory in use rather than the total ever allocated: running out of
/// the per-allocation estimate asks the probe, refills the allowance to the limit minus what
/// is held, and fails only when what is held reaches the limit. Without one (the default for
/// embedders) the estimate is a cumulative budget. Only the first registration counts.
pub fn set_live_memory_probe(probe: fn() -> usize) {
    let _ = LIVE_MEMORY_PROBE.set(probe);
}

static THREAD_MEMORY_RELEASE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Registers what a worker thread calls when a job of its ends, to hand the memory it freed
/// to the other threads (an allocator that keeps free lists for each thread). Only the first
/// registration counts.
pub fn set_thread_memory_release(release: fn()) {
    let _ = THREAD_MEMORY_RELEASE.set(release);
}

/// Hands on the memory this thread freed, where a release is registered.
pub fn release_thread_memory() {
    if let Some(release) = THREAD_MEMORY_RELEASE.get() {
        release();
    }
}

static FREED_PAGE_RETURN: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// Registers what makes large blocks give their pages back to the system as they are freed
/// (on) and stops it (off), for an allocator under which a freed block's pages stay with the
/// process until a request of its size comes. Only the first registration counts.
pub fn set_freed_page_return(switch: fn(bool)) {
    let _ = FREED_PAGE_RETURN.set(switch);
}

/// Runs `free` with large blocks giving their pages back to the system as they are freed,
/// where that is registered: for a megabyte or more of one form of a value that the run is
/// about to make again in another.
pub fn returning_freed_pages<R>(free: impl FnOnce() -> R) -> R {
    match FREED_PAGE_RETURN.get() {
        Some(switch) => {
            switch(true);
            let freed = free();
            switch(false);
            freed
        }
        None => free(),
    }
}

/// The memory the process holds, when a probe is registered.
pub fn live_memory() -> Option<usize> {
    LIVE_MEMORY_PROBE.get().map(|probe| probe())
}

static LIVE_MEMORY_SHARED: AtomicBool = AtomicBool::new(false);

/// Says the process runs several programs at once, each under its own limit (`guion test`
/// runs its tests side by side). The memory the process holds is then no measure of one of
/// them, so growth is not held to it and machine code's charges are not compared with it;
/// each program is held by its charges, refilled from the memory held as before.
pub fn set_live_memory_shared(shared: bool) {
    LIVE_MEMORY_SHARED.store(shared, Ordering::Relaxed);
}

/// The memory this run holds, where the process holds no other run's (`live_memory`, unless
/// `set_live_memory_shared` said otherwise).
pub fn run_live_memory() -> Option<usize> {
    if LIVE_MEMORY_SHARED.load(Ordering::Relaxed) {
        None
    } else {
        live_memory()
    }
}

impl AllocationPool {
    pub fn new(limit: usize) -> Self {
        Self::with_remaining(limit, limit)
    }

    /// An allowance of `remaining` bytes under a configured `limit`: the allowance one item of
    /// a parallel call draws from.
    pub fn with_remaining(limit: usize, remaining: usize) -> Self {
        Self {
            remaining: AtomicUsize::new(remaining),
            limit,
            sharers: AtomicUsize::new(0),
            tallies: AtomicUsize::new(0),
            low: AtomicUsize::new(remaining),
            refused: AtomicBool::new(false),
            nested: AtomicBool::new(false),
            share_only: AtomicBool::new(false),
            held_apart: AtomicBool::new(false),
            kept: std::sync::Mutex::new(Vec::new()),
            kept_bytes: AtomicUsize::new(0),
            measured: AtomicBool::new(false),
            parked: AtomicUsize::new(0),
            low_before: AtomicUsize::new(usize::MAX),
            last_refused: AtomicUsize::new(0),
            unchecked: AtomicUsize::new(if LIVE_MEMORY_PROBE.get().is_some() {
                live_check_step(limit)
            } else {
                usize::MAX
            }),
        }
    }

    /// Makes this allowance a worker's share: see `share_only`.
    pub fn hold_apart(&self) {
        self.held_apart.store(true, Ordering::Relaxed);
    }

    /// `run_live_memory`, where it measures this allowance.
    fn own_live_memory(&self) -> Option<usize> {
        if self.held_apart.load(Ordering::Relaxed) {
            None
        } else {
            run_live_memory()
        }
    }

    pub fn limit_to_share(&self) {
        self.share_only.store(true, Ordering::Relaxed);
        self.unchecked.store(usize::MAX, Ordering::Relaxed);
        self.unpark();
    }

    /// Notes that a parallel call was made under this allowance.
    pub fn note_nested(&self) {
        self.nested.store(true, Ordering::Relaxed);
    }

    /// Whether a parallel call was made under this allowance.
    pub fn had_nested(&self) -> bool {
        self.nested.load(Ordering::Relaxed)
    }

    /// The least the allowance has been since this pool was made.
    pub fn low_water(&self) -> usize {
        self.low
            .load(Ordering::Relaxed)
            .min(self.remaining.load(Ordering::Relaxed))
            .saturating_add(self.parked.load(Ordering::Relaxed))
            .min(self.low_before.load(Ordering::Relaxed))
    }

    /// Divides the allowance anew: `left` to charge from and `parked` set aside. Only the
    /// thread that runs under the pool does it, and never while worker threads share it.
    fn repark(&self, left: usize, parked: usize) {
        self.low_before
            .fetch_min(self.low_water(), Ordering::Relaxed);
        self.remaining.store(left, Ordering::Relaxed);
        self.parked.store(parked, Ordering::Relaxed);
        self.low.store(left, Ordering::Relaxed);
    }

    /// Puts what was set aside back into the allowance charges are taken from.
    fn unpark(&self) {
        let parked = self.parked.load(Ordering::Relaxed);
        if parked != 0 {
            let left = self.remaining.load(Ordering::Relaxed);
            self.repark(left.saturating_add(parked), 0);
        }
    }

    /// Notes that a limit refused something under this allowance.
    #[cold]
    pub fn note_refusal(&self) {
        self.refused.store(true, Ordering::Relaxed);
    }

    /// Whether a limit ever refused something under this allowance.
    pub fn was_refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }

    /// Takes the net charge of the items of a parallel call that were committed in index order.
    /// `peak` is the most those items held at once beyond what the pool held when the call began
    /// (the lower items' net charges and then the item's own peak), so the pool's low-water
    /// mark shows it. The committed charges fit by construction.
    pub fn commit_parallel(&self, started_at: usize, net: usize, peak: usize, refused: bool) {
        let left = self.remaining.load(Ordering::Relaxed);
        if net > left {
            // More than the part charges are taken from: the part set aside pays too.
            self.unpark();
        }
        let left = self.remaining.load(Ordering::Relaxed);
        self.remaining
            .store(left.saturating_sub(net), Ordering::Relaxed);
        // What the workers used is charged here, on the thread that made the call, so a tally
        // that thread holds (machine code's count of what a function charged) counts it.
        if self.tallies.load(Ordering::Relaxed) != 0 {
            tally_add(net.min(i64::MAX as usize) as i64);
        }
        self.low_before
            .fetch_min(started_at.saturating_sub(peak), Ordering::Relaxed);
        if refused {
            self.note_refusal();
        }
    }

    /// The whole allowance: what charges are taken from and what is set aside.
    pub fn remaining(&self) -> usize {
        self.remaining
            .load(Ordering::Relaxed)
            .saturating_add(self.parked.load(Ordering::Relaxed))
    }

    /// Mark the pool as shared with worker threads; call it before starting them. Nothing
    /// stays set aside while they charge it.
    pub fn begin_sharing(&self) {
        if self.sharers.load(Ordering::Relaxed) == 0 {
            self.unpark();
        }
        self.sharers.fetch_add(1, Ordering::Relaxed);
    }

    /// Call it after every worker started since `begin_sharing` has been joined.
    pub fn end_sharing(&self) {
        if self.sharers.fetch_sub(1, Ordering::Relaxed) == 1
            && self.measured.load(Ordering::Relaxed)
        {
            self.park_unchecked();
        }
    }

    /// Sets aside all but what machine code may charge before the next comparison.
    fn park_unchecked(&self) {
        let unchecked = self.unchecked.load(Ordering::Relaxed);
        let left = self.remaining.load(Ordering::Relaxed);
        // Nothing to compare with, or less left than may go unchecked: no comparison.
        if left > unchecked && self.parked.load(Ordering::Relaxed) == 0 {
            self.repark(unchecked, left - unchecked);
        }
    }

    #[inline]
    fn take(&self, bytes: usize, floor: usize) -> bool {
        self.try_take(bytes, floor)
            || self.take_parked(bytes, floor)
            || self.refill_from_live_memory(bytes, floor)
            || self.take_by_dropping_kept(bytes, floor)
    }

    #[inline]
    fn try_take(&self, bytes: usize, floor: usize) -> bool {
        if self.sharers.load(Ordering::Relaxed) == 0 {
            let left = self.remaining.load(Ordering::Relaxed);
            if bytes > left.saturating_sub(floor) {
                return false;
            }
            self.remaining.store(left - bytes, Ordering::Relaxed);
            return true;
        }
        self.remaining
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                (bytes <= left.saturating_sub(floor)).then(|| left - bytes)
            })
            .is_ok()
    }

    /// `take` without giving up anything kept for reuse.
    fn take_keeping(&self, bytes: usize, floor: usize) -> bool {
        self.try_take(bytes, floor)
            || self.take_parked(bytes, floor)
            || self.refill_from_live_memory(bytes, floor)
    }

    /// Starts or stops measuring the charges made under this allowance (machine code is
    /// entered or left), and says whether they were measured before. What was left to charge
    /// before the next comparison is carried from one stretch of machine code to the next.
    #[inline]
    fn measure(&self, on: bool) -> bool {
        let was = self.measured.load(Ordering::Relaxed);
        if was != on {
            self.measured.store(on, Ordering::Relaxed);
            if self.sharers.load(Ordering::Relaxed) == 0 {
                if on {
                    self.park_unchecked();
                } else if self.parked.load(Ordering::Relaxed) != 0 {
                    self.unchecked
                        .store(self.remaining.load(Ordering::Relaxed), Ordering::Relaxed);
                    self.unpark();
                }
            }
        }
        was
    }

    /// A charge found less than it needs in `remaining` while part of the allowance is set
    /// aside: machine code has charged a `live_check_step` since the last comparison. Lowers
    /// the allowance to the limit minus the memory actually held when the charges made so far
    /// left more than that, sets aside all but the next step, then retries. Machine code
    /// charges what the interpreter would for the same values and holds them in an arena that
    /// takes room of its own, so its charges fall short of what it holds, and the process
    /// would hold more than the limit until the allowance ran out.
    #[cold]
    fn take_parked(&self, bytes: usize, floor: usize) -> bool {
        let parked = self.parked.load(Ordering::Relaxed);
        if parked == 0 || self.sharers.load(Ordering::Relaxed) != 0 {
            return false;
        }
        let whole = self
            .remaining
            .load(Ordering::Relaxed)
            .saturating_add(parked);
        let Some(held) = self.own_live_memory() else {
            self.repark(whole, 0);
            self.unchecked.store(usize::MAX, Ordering::Relaxed);
            return self.try_take(bytes, floor);
        };
        self.divide(whole.min(self.limit.saturating_sub(held)), bytes, floor);
        self.try_take(bytes, floor)
    }

    /// Divides an allowance of `whole` so that a charge of `bytes` above `floor` and a
    /// `live_check_step` after it are taken before the next comparison.
    fn divide(&self, whole: usize, bytes: usize, floor: usize) {
        let left = whole.min(
            bytes
                .saturating_add(floor)
                .saturating_add(live_check_step(self.limit)),
        );
        self.repark(left, whole - left);
    }

    /// Resets the allowance to the limit minus the memory actually held, then retries.
    #[cold]
    fn refill_from_live_memory(&self, bytes: usize, floor: usize) -> bool {
        if self.share_only.load(Ordering::Relaxed) {
            return false;
        }
        let Some(held) = live_memory() else {
            return false;
        };
        let refilled = self.limit.saturating_sub(held);
        let measured = self.measured.load(Ordering::Relaxed);
        if self.sharers.load(Ordering::Relaxed) == 0 {
            let whole = self.remaining().max(refilled);
            if measured {
                // The allowance is what the memory held leaves: the next comparison is a
                // step away.
                self.divide(whole, bytes, floor);
            } else {
                self.repark(whole, 0);
            }
        } else {
            self.remaining.fetch_max(refilled, Ordering::Relaxed);
        }
        if !measured {
            self.unchecked
                .store(live_check_step(self.limit), Ordering::Relaxed);
        }
        self.try_take(bytes, floor)
    }

    /// The limit this pool enforces.
    pub fn limit(&self) -> usize {
        self.limit
    }

    #[inline]
    fn give_back(&self, bytes: usize) {
        if self.sharers.load(Ordering::Relaxed) == 0 {
            let left = self.remaining.load(Ordering::Relaxed);
            if left < self.low.load(Ordering::Relaxed) {
                self.low.store(left, Ordering::Relaxed);
            }
            self.remaining
                .store(left.saturating_add(bytes), Ordering::Relaxed);
        } else {
            let before = self.remaining.fetch_add(bytes, Ordering::Relaxed);
            self.low.fetch_min(before, Ordering::Relaxed);
        }
    }
}

/// A value alone on its cache line. Workers write the shared instruction count often and read
/// the fields beside it (the cancellation flags) at every loop iteration; without the padding
/// each write evicts the line the others are reading.
#[repr(align(64))]
#[derive(Debug, Default)]
pub struct CachePadded<T>(pub T);

impl<T> CachePadded<T> {
    pub const fn new(value: T) -> Self {
        Self(value)
    }
}

impl<T> std::ops::Deref for CachePadded<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

pub struct Budget {
    pub remaining: CachePadded<AtomicU64>,
    /// The configured instruction ceiling, kept only to name it in `R_STEP_LIMIT`.
    pub instruction_limit: u64,
    pub allocation: Arc<AllocationPool>,
    pub allocation_floor: usize,
    pub cancellation: CancellationToken,
    pub local_cancellation: Option<Arc<AtomicBool>>,
    pub runtime_profile: Option<Arc<RuntimeProfileCounters>>,
}

const INSTRUCTION_FUEL_RESERVATION: u64 = 4096;

struct InstructionFuel<'a> {
    budget: &'a Budget,
    remaining: u64,
    reserve_locally: bool,
}

impl<'a> InstructionFuel<'a> {
    fn new(budget: &'a Budget) -> Self {
        Self {
            budget,
            remaining: 0,
            // Parallel workers share a bounded child budget. They take fuel in blocks like any
            // other run: one atomic operation per instruction made four workers slower than one.
            // What a worker has not used when it stops is handed back to the shared budget.
            reserve_locally: true,
        }
    }

    #[inline]
    fn consume(&mut self) -> bool {
        // `remaining` stays zero under exact atomic charging, so one test covers both.
        if self.remaining != 0 {
            self.remaining -= 1;
            return true;
        }
        self.consume_slow()
    }

    #[cold]
    fn consume_slow(&mut self) -> bool {
        if !self.reserve_locally {
            return self.budget.consume();
        }
        self.remaining = self.budget.reserve(INSTRUCTION_FUEL_RESERVATION);
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }

    /// Reserve more fuel once the local reservation has run out.
    #[inline]
    fn top_up(&mut self) {
        if self.remaining == 0 && self.reserve_locally {
            self.remaining = self.budget.reserve(INSTRUCTION_FUEL_RESERVATION);
        }
    }

    #[inline]
    fn flush(&mut self) {
        if self.remaining != 0 {
            self.budget.refund(self.remaining);
            self.remaining = 0;
        }
    }
}

impl Drop for InstructionFuel<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

pub struct LimitedString {
    pub value: String,
    pub max_bytes: usize,
}

impl LimitedString {
    #[inline]
    pub fn new(max_bytes: usize) -> Self {
        Self {
            value: String::new(),
            max_bytes,
        }
    }
}

impl std::fmt::Write for LimitedString {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        if text.len() > self.max_bytes.saturating_sub(self.value.len()) {
            return Err(std::fmt::Error);
        }
        self.value.push_str(text);
        Ok(())
    }
}

impl Budget {
    #[inline]
    pub fn new(
        instruction_limit: u64,
        allocation_limit: usize,
        cancellation: CancellationToken,
        runtime_profile: Option<Arc<RuntimeProfileCounters>>,
    ) -> Self {
        Self {
            remaining: CachePadded::new(AtomicU64::new(instruction_limit)),
            instruction_limit,
            allocation: Arc::new(AllocationPool::new(allocation_limit)),
            allocation_floor: 0,
            cancellation,
            local_cancellation: None,
            runtime_profile,
        }
    }

    /// Instructions consumed so far: the configured ceiling less what remains. Fuel a native
    /// or parallel section reserved and gave back is not counted.
    #[inline]
    pub fn steps_used(&self) -> u64 {
        self.instruction_limit
            .saturating_sub(self.remaining.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
            || self
                .local_cancellation
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
    #[inline]
    pub fn consume(&self) -> bool {
        self.remaining
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                if left > 0 {
                    Some(left - 1)
                } else {
                    None
                }
            })
            .is_ok()
    }

    #[inline]
    pub fn reserve(&self, requested: u64) -> u64 {
        self.remaining
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                let reserved = left.min(requested);
                Some(left - reserved)
            })
            .map(|left| left.min(requested))
            .unwrap_or(0)
    }

    #[inline]
    pub fn refund(&self, count: u64) {
        self.remaining.fetch_add(count, Ordering::Relaxed);
    }
    #[inline]
    pub fn reserve_parallel(&self) -> u64 {
        let mut remaining = self.remaining.load(Ordering::Relaxed);
        loop {
            let reserved = remaining.saturating_mul(3) / 4;
            match self.remaining.compare_exchange_weak(
                remaining,
                remaining - reserved,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return reserved,
                Err(actual) => remaining = actual,
            }
        }
    }

    /// Says whether machine code runs under this budget from now on, and returns what was
    /// said before. While it does, its charges are compared with the memory held as they add
    /// up, where a probe of it is registered. Turning it on forgets the last refused charge.
    #[inline]
    pub fn measure_charges(&self, on: bool) -> bool {
        if on && self.allocation.last_refused.load(Ordering::Relaxed) != 0 {
            self.allocation.last_refused.store(0, Ordering::Relaxed);
        }
        self.allocation.measure(on)
    }

    /// Whether machine code is running under this budget (`measure_charges`).
    #[inline]
    pub fn charges_measured(&self) -> bool {
        self.allocation.measured.load(Ordering::Relaxed)
    }

    /// The bytes of the last charge this budget refused since machine code was entered or
    /// this was last called, and 0 when it refused none. It is forgotten.
    pub fn take_refused_bytes(&self) -> usize {
        let refused = self.allocation.last_refused.load(Ordering::Relaxed);
        if refused != 0 {
            self.allocation.last_refused.store(0, Ordering::Relaxed);
        }
        refused
    }

    #[inline]
    pub fn allocate(&self, bytes: usize) -> bool {
        // A zero-byte charge never changes the remaining budget and always fits.
        if bytes == 0 {
            return true;
        }
        let allocated = self.allocation.take(bytes, self.allocation_floor);
        if !allocated {
            self.allocation.note_refusal();
            self.allocation.last_refused.store(bytes, Ordering::Relaxed);
        }
        if allocated {
            if self.allocation.tallies.load(Ordering::Relaxed) != 0 {
                tally_add(bytes as i64);
            }
            if let Some(profile) = &self.runtime_profile {
                profile.record_allocation_charge(bytes);
            }
        }
        allocated
    }

    /// Charges `bytes` if they fit, without noting a refusal when they do not: for work that can
    /// do without (a read-ahead), where running out is not the program's limit being reached.
    pub fn try_allocate(&self, bytes: usize) -> bool {
        if bytes == 0 {
            return true;
        }
        let allocated = self.allocation.take_keeping(bytes, self.allocation_floor);
        if allocated {
            if self.allocation.tallies.load(Ordering::Relaxed) != 0 {
                tally_add(bytes as i64);
            }
            if let Some(profile) = &self.runtime_profile {
                profile.record_allocation_charge(bytes);
            }
        }
        allocated
    }

    /// How many more bytes this run may hold: what its allowance has left, or the limit less what the
    /// process holds when a probe is registered (the allowance is refilled to that when it runs out).
    /// Output that grows in a buffer the budget does not see (a decompressor's) is stopped by this.
    pub fn allocation_headroom(&self) -> usize {
        let remaining = self.allocation.remaining();
        let refilled = live_memory()
            .map(|held| self.allocation.limit().saturating_sub(held))
            .unwrap_or(0);
        remaining
            .max(refilled)
            // What is kept for reuse is given up when it is needed.
            .saturating_add(self.allocation.kept_bytes())
            .saturating_sub(self.allocation_floor)
    }

    /// The bytes this run may still hold by the memory the process holds now, when a probe is
    /// registered: what a growth step is measured against before it is taken.
    pub fn live_room(&self) -> Option<usize> {
        self.allocation.own_live_memory().map(|held| {
            self.allocation
                .limit()
                .saturating_sub(held)
                .saturating_sub(self.allocation_floor)
        })
    }

    /// The bytes a growing text or list may reserve beyond what it needs: half the room the
    /// memory held leaves, or any number where no probe is registered.
    pub fn growth_spare(&self) -> usize {
        self.live_room().map_or(usize::MAX, |room| room / 2)
    }

    /// The most bytes an in-memory decompression may produce under this run: `ceiling`, and half of
    /// `allocation_headroom` (the output buffer grows by doubling, and the value made from it is charged
    /// again, so half is what lets both fit inside the limit).
    pub fn decompress_ceiling(&self, ceiling: u64) -> u64 {
        ceiling.min((self.allocation_headroom() / 2) as u64)
    }

    /// Starts counting the bytes this thread charges to the allocation pool.
    pub fn begin_tally(&self) -> ChargeTally<'_> {
        self.allocation.tallies.fetch_add(1, Ordering::Relaxed);
        ChargeTally {
            pool: &self.allocation,
            start: CHARGE_TALLY.with(|tally| tally.get()),
        }
    }

    #[inline]
    pub fn refund_allocation(&self, bytes: usize) {
        self.allocation.give_back(bytes);
        if self.allocation.tallies.load(Ordering::Relaxed) != 0 {
            tally_add(-(bytes as i64));
        }
        if let Some(profile) = &self.runtime_profile {
            profile.record_allocation_refund(bytes);
        }
    }

    #[inline]
    pub fn record_list_set_operation(&self) {
        if let Some(profile) = &self.runtime_profile {
            profile.record_list_set_operation();
        }
    }

    #[inline]
    pub fn record_list_set_in_place_update(&self) {
        if let Some(profile) = &self.runtime_profile {
            profile.record_list_set_in_place_update();
        }
    }

    #[inline]
    pub fn record_list_set_copy(&self, elements: usize, bytes: usize) {
        if let Some(profile) = &self.runtime_profile {
            profile.record_list_set_copy(elements, bytes);
        }
    }

    #[inline]
    pub fn record_record_charge(&self, bytes: usize) {
        if let Some(profile) = &self.runtime_profile {
            profile.record_record_charge(bytes);
        }
    }

    #[inline]
    pub fn record_guest_conditional_branch(&self) {
        if let Some(profile) = &self.runtime_profile {
            profile.record_guest_conditional_branch();
        }
    }

    #[inline]
    pub fn parallel_allocation_floor(&self) -> usize {
        let remaining = self.allocation.remaining();
        let available = remaining.saturating_sub(self.allocation_floor);
        remaining.saturating_sub(available.saturating_mul(3) / 4)
    }
}

#[inline(always)]
pub fn charge_allocation(budget: &Budget, bytes: usize, span: Span) -> Result<(), RuntimeError> {
    if bytes == 0 || budget.allocate(bytes) {
        Ok(())
    } else {
        Err(allocation_limit_error(budget, bytes, span))
    }
}

/// Types `sort` orders naturally and `sort_by` accepts as keys.
pub fn is_sort_key_type(ty: &Type) -> bool {
    matches!(ty, Type::Text | Type::Int | Type::Float64)
}

/// Said at the end of every allocation-limit message, so the person who hits the limit
/// learns which setting raises it.
pub const ALLOCATION_LIMIT_HINT: &str =
    "; raise `allocation_limit_bytes` under `[runtime]` in guion.toml";

/// Said at the end of every step-limit message, so the person who hits the limit
/// learns which setting raises it.
pub const STEP_LIMIT_HINT: &str = "; raise `instruction_limit` under `[runtime]` in guion.toml";

/// The `R_CANCELLED` error, worded for its cause: the invocation's own cancellation token, its
/// deadline or the instance closing (`external`) is "invocation was cancelled"; otherwise the
/// flag that the tasks of one parallel scope share was set because a sibling failed.
#[cold]
pub fn cancelled_error(budget: &Budget, external: bool, span: Span) -> RuntimeError {
    let message = if external || budget.cancellation.is_cancelled() {
        "invocation was cancelled"
    } else {
        "parallel task was cancelled after a sibling failed"
    };
    RuntimeError::new("R_CANCELLED", message, span)
}

/// The `R_STEP_LIMIT` error. Raised only once the budget has run dry, so everything the
/// ceiling allowed has been used; `used` is the ceiling less what the budget still holds.
#[cold]
pub fn step_limit_error(budget: &Budget, span: Span) -> RuntimeError {
    // The workers of one `parallel_map` share a budget. Once one has found it dry, the others
    // stop at their next check instead of running on over fuel that siblings hand back.
    if let Some(flag) = &budget.local_cancellation {
        flag.store(true, Ordering::Release);
    }
    budget.allocation.note_refusal();
    let limit = budget.instruction_limit;
    let used = limit.saturating_sub(budget.remaining.load(Ordering::Relaxed));
    let mut error = RuntimeError::new(
        "R_STEP_LIMIT",
        format!("instruction budget exhausted: {used} instructions used of {limit} allowed{STEP_LIMIT_HINT}"),
        span,
    );
    error.step_usage = Some((used, limit));
    error
}

#[cold]
pub fn allocation_limit_error(budget: &Budget, bytes: usize, span: Span) -> RuntimeError {
    let remaining = budget.allocation.remaining();
    let message = match live_memory() {
        Some(held) => format!(
            "memory limit reached: {held} bytes in use of {} allowed (requested {bytes} more){ALLOCATION_LIMIT_HINT}",
            budget.allocation.limit()
        ),
        None => format!(
            "cumulative allocation budget exhausted during this invocation (requested {bytes} bytes; {remaining} remain){ALLOCATION_LIMIT_HINT}"
        ),
    };
    RuntimeError::new("R_ALLOCATION_LIMIT", message, span)
}

/// The size of list storage from which a push that must grow it looks at the memory held.
pub const LIST_GROWTH_CHECK_BYTES: usize = 1024 * 1024;

/// Before a push grows a full list of `LIST_GROWTH_CHECK_BYTES` or more: where the memory the
/// process holds leaves less than twice the room that doubling takes, the list is given room
/// for an eighth more items, or for as many as half the room left holds, and the push that
/// follows finds room and does not double. Returns the bytes reserved, for the caller to
/// charge. Where not even a sixty-fourth more fits, the list is left as it is, and the charge
/// for doubling it meets the limit. Nothing happens where no probe of the memory held is
/// registered.
#[inline]
pub fn limit_list_growth<T>(items: &mut Vec<T>, budget: &Budget) -> usize {
    let bytes = items.capacity().saturating_mul(size_of::<T>());
    if bytes >= LIST_GROWTH_CHECK_BYTES {
        grow_list_within_room(items, budget, bytes)
    } else {
        0
    }
}

#[cold]
fn grow_list_within_room<T>(items: &mut Vec<T>, budget: &Budget, doubling: usize) -> usize {
    let Some(room) = budget.live_room() else {
        return 0;
    };
    if doubling <= room / 2 {
        return 0;
    }
    let capacity = items.capacity();
    let fitting = room / 2 / size_of::<T>().max(1);
    let more = (capacity / 8).min(fitting);
    if more < capacity / 64 {
        return 0;
    }
    // A failure leaves the list as it is, and the push reports it.
    let _ = items.try_reserve_exact(more);
    (items.capacity() - capacity).saturating_mul(size_of::<T>())
}

/// The clone charge for the common values, without a call.
#[inline(always)]
pub fn cloned_value_allocation_fast(value: &Value) -> usize {
    match value {
        Value::Int(_) | Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => 0,
        Value::Json(_) | Value::Map(_) | Value::List(_) | Value::Text(_) => 0,
        // As `cloned_payload_allocation` charges a record.
        Value::Record(name, _) => size_of::<String>().saturating_add(name.len()),
        // As `cloned_value_allocation` charges one wrapper around a scalar or shared data:
        // the wrapper.
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner)
            if matches!(
                **inner,
                Value::Int(_)
                    | Value::Bool(_)
                    | Value::Float64(_)
                    | Value::Unit
                    | Value::OptionNone
                    | Value::Json(_)
                    | Value::Map(_)
                    | Value::List(_)
                    | Value::Text(_)
            ) =>
        {
            size_of::<Value>()
        }
        _ => cloned_value_allocation(value),
    }
}

/// `Value::clone` for the common values, without a call.
#[inline(always)]
fn clone_value_fast(value: &Value) -> Value {
    match value {
        Value::Int(int) => match int.small() {
            Some(small) => Value::Int(BigInt::from_i64(small)),
            None => value.clone(),
        },
        Value::Bool(flag) => Value::Bool(*flag),
        Value::Float64(float) => Value::Float64(*float),
        Value::Text(text) => Value::Text(SharedText::clone(text)),
        Value::Json(json) => Value::Json(Shared::clone(json)),
        Value::Map(map) => Value::Map(Shared::clone(map)),
        Value::List(items) => Value::List(Shared::clone(items)),
        Value::Record(name, fields) => Value::Record(name.clone(), Shared::clone(fields)),
        _ => value.clone(),
    }
}

/// Drop a value, skipping the drop call when it owns nothing.
#[inline(always)]
fn drop_value_fast(value: Value) {
    let owns_nothing = match &value {
        Value::Int(int) => int.small().is_some(),
        Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => true,
        _ => false,
    };
    if owns_nothing {
        std::mem::forget(value);
    }
}

/// Whether nothing inside a constant is larger than the runtime's limits allow.
#[inline]
pub fn constant_within_limits(constant: &guion_model::Constant, limits: &VmLimits) -> bool {
    constant.extent.collection_items <= limits.max_collection_items
        && constant.extent.text_bytes <= limits.max_text_bytes
        && constant.extent.integer_digits <= limits.max_integer_digits
}

#[inline]
pub fn new_value_allocation(value: &Value) -> usize {
    match value {
        // Integer size and growth are bounded separately by max_integer_digits.
        // Counting transient scalar values here made VM and JIT budgets differ.
        Value::Int(_) => 0,
        Value::Text(text) => size_of::<String>().saturating_add(text.len()),
        Value::Bytes(bytes) => size_of::<Vec<u8>>().saturating_add(bytes.capacity()),
        Value::Float64List(items) => size_of::<Vec<Float64>>()
            .saturating_add(items.len().saturating_mul(size_of::<Float64>())),
        Value::Array(array) => array_allocation(array),
        // Records own a fresh field-vector, but nested Lists, Maps, and JSON
        // remain shared. Their payloads were charged when first created.
        Value::Record(name, fields) => size_of::<Vec<Value>>()
            .saturating_add(fields.len().saturating_mul(size_of::<Value>()))
            .saturating_add(name.len()),
        // JSON nodes are immutable and shared by reference; cloning a value allocates no subtree.
        Value::Json(_) => 0,
        Value::TaskError(error) => size_of::<TaskErrorValue>()
            .saturating_add(error.code.capacity())
            .saturating_add(error.message.capacity())
            .saturating_add(error.trace.capacity().saturating_mul(size_of::<Span>())),
        Value::JsonError(error) => size_of::<JsonErrorValue>()
            .saturating_add(error.code.capacity())
            .saturating_add(error.message.capacity()),
        Value::FileError(error) => size_of::<FileErrorValue>()
            .saturating_add(error.code.capacity())
            .saturating_add(error.message.capacity())
            .saturating_add(error.trace.capacity().saturating_mul(size_of::<Span>())),
        Value::HttpError(error) => size_of::<HttpErrorValue>()
            .saturating_add(error.code.capacity())
            .saturating_add(error.message.capacity())
            .saturating_add(error.trace.capacity().saturating_mul(size_of::<Span>())),
        Value::OptionSome(value) | Value::ResultOk(value) | Value::ResultErr(value) => {
            size_of::<Value>().saturating_add(new_value_allocation(value))
        }
        _ => 0,
    }
}

/// Bytes charged for an array: its header, shape and element storage.
pub fn array_allocation(array: &guion_model::ArrayValue) -> usize {
    size_of::<guion_model::ArrayValue>()
        .saturating_add(array.shape.len().saturating_mul(size_of::<usize>()))
        .saturating_add(array.data.byte_len())
}

#[inline]
pub fn cloned_value_allocation(value: &Value) -> usize {
    // Each Option or Result wrapper clones one boxed value around its payload.
    let mut wrappers = 0usize;
    let mut value = value;
    while let Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) = value {
        wrappers += 1;
        value = inner;
    }
    wrappers
        .saturating_mul(size_of::<Value>())
        .saturating_add(cloned_payload_allocation(value))
}

/// What a copy of a resource handle is charged beside its kind's name. The charge is part of
/// what a program can observe at an allocation limit, so it is a number of its own and not the
/// size of the handle's layout.
const NATIVE_RESOURCE_BYTES: usize = 40;

#[inline]
fn cloned_payload_allocation(value: &Value) -> usize {
    match value {
        // A text clone shares its immutable backing storage, as Lists, Maps and JSON do,
        // so it allocates nothing. The text was charged once when it was created.
        Value::Int(_) | Value::Text(_) => 0,
        Value::Record(name, _) => size_of::<String>().saturating_add(name.len()),
        Value::OptionSome(_) | Value::ResultOk(_) | Value::ResultErr(_) => {
            unreachable!("wrappers are unwrapped by cloned_value_allocation")
        }
        Value::TaskError(error) => size_of::<TaskErrorValue>()
            .saturating_add(error.code.len())
            .saturating_add(error.message.len())
            .saturating_add(error.trace.len().saturating_mul(size_of::<Span>())),
        Value::JsonError(error) => size_of::<JsonErrorValue>()
            .saturating_add(error.code.len())
            .saturating_add(error.message.len()),
        Value::FileError(error) => size_of::<FileErrorValue>()
            .saturating_add(error.code.len())
            .saturating_add(error.message.len())
            .saturating_add(error.trace.len().saturating_mul(size_of::<Span>())),
        Value::HttpError(error) => size_of::<HttpErrorValue>()
            .saturating_add(error.code.len())
            .saturating_add(error.message.len())
            .saturating_add(error.trace.len().saturating_mul(size_of::<Span>())),
        Value::NativeResource(resource) => {
            NATIVE_RESOURCE_BYTES.saturating_add(resource.kind().len())
        }
        // Lists, maps, and JSON trees use shared immutable storage.
        Value::List(_) | Value::Float64List(_) | Value::Map(_) | Value::Json(_) => 0,
        _ => 0,
    }
}

#[inline]
fn replace_map_value(values: &mut TextMap, key: &SharedText, value: Value) {
    if let Some(existing_value) = values.get_text_mut(key) {
        *existing_value = value;
    } else {
        values.insert(SharedText::clone(key), value);
    }
}

#[inline]
pub fn map_clone_allocation(values: &TextMap, new_key: Option<&str>, new_value: &Value) -> usize {
    let mut total = TextMap::ACCOUNTED_HEADER_BYTES;
    for (key, value) in values.iter_unordered() {
        total = total
            .saturating_add(size_of::<String>() + key.len())
            .saturating_add(size_of::<Value>() * 3)
            .saturating_add(cloned_value_allocation(value));
    }
    if let Some(key) = new_key {
        if !values.contains_key(key) {
            total = total
                .saturating_add(size_of::<String>() + key.len())
                .saturating_add(size_of::<Value>() * 3)
                .saturating_add(cloned_value_allocation(new_value));
        } else {
            total = total.saturating_add(cloned_value_allocation(new_value));
        }
    }
    total
}

pub struct JsonMetrics {
    pub depth: usize,
    pub item_count: usize,
    pub oversized_integer: bool,
    pub allocation_bytes: usize,
    pub encoded_len: usize,
}

pub fn encoded_json_string_len(value: &str) -> usize {
    value.bytes().fold(2usize, |size, byte| {
        size.saturating_add(match byte {
            b'"' | b'\\' | b'\x08' | b'\t' | b'\n' | b'\x0c' | b'\r' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
    })
}

pub fn json_metrics(value: &guion_json::Value, max_integer_digits: usize) -> JsonMetrics {
    use guion_json::Value as JsonValue;
    match value {
        JsonValue::Null | JsonValue::Bool(_) => JsonMetrics {
            depth: 0,
            item_count: 0,
            oversized_integer: false,
            allocation_bytes: size_of::<JsonValue>(),
            encoded_len: match value {
                JsonValue::Null | JsonValue::Bool(true) => 4,
                JsonValue::Bool(false) => 5,
                _ => unreachable!(),
            },
        },
        JsonValue::Number(number) => {
            let text = number.to_string();
            let digits = text.strip_prefix('-').unwrap_or(&text);
            let is_integer = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
            JsonMetrics {
                depth: 0,
                item_count: 0,
                oversized_integer: is_integer && digits.len() > max_integer_digits,
                allocation_bytes: size_of::<JsonValue>().saturating_add(text.len()),
                encoded_len: text.len(),
            }
        }
        JsonValue::String(text) => JsonMetrics {
            depth: 0,
            item_count: 0,
            oversized_integer: false,
            allocation_bytes: size_of::<JsonValue>()
                .saturating_add(size_of::<String>())
                .saturating_add(text.len()),
            encoded_len: encoded_json_string_len(text),
        },
        JsonValue::Array(items) => {
            let mut metrics = JsonMetrics {
                depth: 1,
                item_count: items.len(),
                oversized_integer: false,
                allocation_bytes: size_of::<JsonValue>()
                    .saturating_add(size_of::<Vec<JsonValue>>())
                    .saturating_add(items.capacity().saturating_mul(size_of::<JsonValue>())),
                encoded_len: 2usize.saturating_add(items.len().saturating_sub(1)),
            };
            for item in items {
                let child = json_metrics(item, max_integer_digits);
                metrics.depth = metrics.depth.max(child.depth.saturating_add(1));
                metrics.item_count = metrics.item_count.saturating_add(child.item_count);
                metrics.oversized_integer |= child.oversized_integer;
                metrics.allocation_bytes = metrics
                    .allocation_bytes
                    .saturating_add(child.allocation_bytes);
                metrics.encoded_len = metrics.encoded_len.saturating_add(child.encoded_len);
            }
            metrics
        }
        JsonValue::Object(items) => {
            let mut metrics = JsonMetrics {
                depth: 1,
                item_count: items.len(),
                oversized_integer: false,
                allocation_bytes: size_of::<JsonValue>()
                    .saturating_add(size_of::<guion_json::Map<String, JsonValue>>()),
                encoded_len: 2usize.saturating_add(items.len().saturating_sub(1)),
            };
            for (key, child_value) in items {
                let child = json_metrics(child_value, max_integer_digits);
                metrics.depth = metrics.depth.max(child.depth.saturating_add(1));
                metrics.item_count = metrics.item_count.saturating_add(child.item_count);
                metrics.oversized_integer |= child.oversized_integer;
                metrics.allocation_bytes = metrics
                    .allocation_bytes
                    .saturating_add(size_of::<String>())
                    .saturating_add(key.len())
                    .saturating_add(size_of::<JsonValue>() * 3)
                    .saturating_add(child.allocation_bytes);
                metrics.encoded_len = metrics
                    .encoded_len
                    .saturating_add(encoded_json_string_len(key))
                    .saturating_add(1)
                    .saturating_add(child.encoded_len);
            }
            metrics
        }
    }
}

#[inline]
pub fn json_exact_integer(value: &SharedJson) -> Option<BigInt> {
    let number = value.as_number()?;
    if let Some(value) = number.as_i64() {
        return Some(BigInt::from_i64(value));
    }
    if let Some(value) = number.as_u64() {
        return Some(BigInt::from_u64(value));
    }
    BigInt::parse(&number.to_string()).ok()
}

pub fn finish_json_value(
    value: guion_json::Value,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let metrics = json_metrics(&value, limits.max_integer_digits);
    validate_json_metrics(&metrics, limits, span)?;
    charge_allocation(budget, metrics.allocation_bytes, span)?;
    Ok(Value::Json(SharedJson::from_value(value)))
}

pub fn shared_json_metrics(value: &SharedJson, max_integer_digits: usize) -> JsonMetrics {
    match value {
        SharedJson::Null | SharedJson::Bool(_) => JsonMetrics {
            depth: 0,
            item_count: 0,
            oversized_integer: false,
            allocation_bytes: size_of::<SharedJson>(),
            encoded_len: match value {
                SharedJson::Null | SharedJson::Bool(true) => 4,
                SharedJson::Bool(false) => 5,
                _ => unreachable!(),
            },
        },
        SharedJson::Number(number) => {
            // Numbers keep their source text, so measuring one needs no formatting.
            let text = number.as_str();
            let digits = text.strip_prefix('-').unwrap_or(text);
            let is_integer = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
            let (len, digits) = (text.len(), is_integer.then_some(digits.len()));
            JsonMetrics {
                depth: 0,
                item_count: 0,
                oversized_integer: digits.is_some_and(|digits| digits > max_integer_digits),
                allocation_bytes: size_of::<SharedJson>().saturating_add(len),
                encoded_len: len,
            }
        }
        SharedJson::String(text) => JsonMetrics {
            depth: 0,
            item_count: 0,
            oversized_integer: false,
            allocation_bytes: size_of::<SharedJson>().saturating_add(text.len()),
            encoded_len: encoded_json_string_len(text),
        },
        SharedJson::Array(items) => {
            let mut metrics = JsonMetrics {
                depth: 1,
                item_count: items.len(),
                oversized_integer: false,
                allocation_bytes: size_of::<SharedJson>()
                    .saturating_add(json_array_bytes(items.capacity())),
                encoded_len: 2usize.saturating_add(items.len().saturating_sub(1)),
            };
            for item in items.iter() {
                let child = shared_json_metrics(item, max_integer_digits);
                metrics.depth = metrics.depth.max(child.depth.saturating_add(1));
                metrics.item_count = metrics.item_count.saturating_add(child.item_count);
                metrics.oversized_integer |= child.oversized_integer;
                metrics.encoded_len = metrics.encoded_len.saturating_add(child.encoded_len);
            }
            metrics
        }
        SharedJson::Object(items) => {
            let mut metrics = JsonMetrics {
                depth: 1,
                item_count: items.len(),
                oversized_integer: false,
                allocation_bytes: size_of::<SharedJson>().saturating_add(json_object_bytes()),
                encoded_len: 2usize.saturating_add(items.len().saturating_sub(1)),
            };
            for (key, child_value) in items.iter() {
                let child = shared_json_metrics(child_value, max_integer_digits);
                metrics.depth = metrics.depth.max(child.depth.saturating_add(1));
                metrics.item_count = metrics.item_count.saturating_add(child.item_count);
                metrics.oversized_integer |= child.oversized_integer;
                metrics.allocation_bytes = metrics
                    .allocation_bytes
                    .saturating_add(json_member_bytes(key));
                metrics.encoded_len = metrics
                    .encoded_len
                    .saturating_add(encoded_json_string_len(key))
                    .saturating_add(1)
                    .saturating_add(child.encoded_len);
            }
            metrics
        }
    }
}

/// What a shared JSON array is charged beyond its node: the list and its slots. These charges are
/// the language's accounting and stay as they are whatever the value's layout.
#[inline]
pub(crate) fn json_array_bytes(capacity: usize) -> usize {
    size_of::<Vec<Shared<SharedJson>>>()
        .saturating_add(capacity.saturating_mul(size_of::<Shared<SharedJson>>()))
}

/// What a shared JSON object is charged beyond its node, without its members.
#[inline]
pub(crate) fn json_object_bytes() -> usize {
    JSON_OBJECT_BYTES
}

/// What an object is charged for itself. The charge is part of what a program can observe at an
/// allocation limit, so it is a number of its own and not the size of the object's layout.
const JSON_OBJECT_BYTES: usize = 24;

/// What one member of a shared JSON object is charged beyond its value.
#[inline]
pub(crate) fn json_member_bytes(key: &str) -> usize {
    (size_of::<String>() + key.len()).saturating_add(size_of::<Shared<SharedJson>>() * 3)
}

/// [`finish_shared_json`] for a value measured while it was built.
pub fn finish_measured_json(
    value: SharedJson,
    metrics: &JsonMetrics,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    validate_json_metrics(metrics, limits, span)?;
    charge_allocation(budget, metrics.allocation_bytes, span)?;
    Ok(Value::Json(Shared::new(value)))
}

pub fn finish_shared_json(
    value: SharedJson,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let metrics_started = budget.runtime_profile.as_ref().map(|_| Instant::now());
    let metrics = shared_json_metrics(&value, limits.max_integer_digits);
    if let (Some(profile), Some(started)) = (&budget.runtime_profile, metrics_started) {
        profile.record_json_metrics(started.elapsed().as_nanos().min(u64::MAX as u128) as u64);
    }
    validate_json_metrics(&metrics, limits, span)?;
    charge_allocation(budget, metrics.allocation_bytes, span)?;
    Ok(Value::Json(Shared::new(value)))
}

pub fn validate_json_metrics(
    metrics: &JsonMetrics,
    limits: &VmLimits,
    span: Span,
) -> Result<(), RuntimeError> {
    if metrics.depth > 64 {
        return Err(RuntimeError::new(
            "R_JSON_DEPTH",
            "JSON nesting exceeds 64 levels",
            span,
        ));
    }
    if metrics.encoded_len > limits.max_text_bytes {
        return Err(RuntimeError::new(
            "R_TEXT_LIMIT",
            "JSON value exceeds the configured byte limit",
            span,
        ));
    }
    if metrics.oversized_integer {
        return Err(RuntimeError::new(
            "R_INTEGER_LIMIT",
            "JSON integer exceeds the configured digit limit",
            span,
        ));
    }
    if metrics.item_count > limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "JSON collection exceeds the configured item limit",
            span,
        ));
    }
    Ok(())
}

pub fn shared_json_push_local_allocation(value: &Shared<SharedJson>) -> usize {
    let SharedJson::Array(items) = value.as_ref() else {
        return 0;
    };
    let len = items.len();
    let mut allocation = if Shared::strong_count(value) > 1 {
        size_of::<SharedJson>()
    } else {
        0
    };
    if Shared::strong_count(items) > 1 {
        allocation = allocation.saturating_add(
            size_of::<Vec<Shared<SharedJson>>>()
                .saturating_add(len.saturating_mul(size_of::<Shared<SharedJson>>())),
        );
    } else if items.capacity() == len {
        allocation = allocation.saturating_add(
            size_of::<Vec<Shared<SharedJson>>>().saturating_add(
                items
                    .capacity()
                    .saturating_mul(2)
                    .max(len.saturating_add(1))
                    .max(4)
                    .saturating_mul(size_of::<Shared<SharedJson>>()),
            ),
        );
    }
    allocation
}

pub fn shared_json_set_local_allocation(value: &Shared<SharedJson>, key: &str) -> usize {
    let SharedJson::Object(fields) = value.as_ref() else {
        return 0;
    };
    let outer_shared = Shared::strong_count(value) > 1;
    let mut allocation = if outer_shared {
        size_of::<SharedJson>()
    } else {
        0
    };
    if outer_shared || Shared::strong_count(fields) > 1 {
        allocation = allocation.saturating_add(JSON_OBJECT_BYTES);
        for existing_key in fields.keys() {
            allocation = allocation
                .saturating_add(size_of::<String>() + existing_key.len())
                .saturating_add(size_of::<Shared<SharedJson>>() * 3);
        }
    }
    allocation
        .saturating_add(size_of::<String>() + key.len())
        .saturating_add(size_of::<Shared<SharedJson>>() * 3)
}

#[inline]
/// What [`value_matches`] answers, from the value's own shape: a list or a map by its kind, a
/// record by its name and field count, an option or a result by its variant and its payload's
/// shape, anything else as `value_matches` does (those checks do not walk). Inside a verified
/// program every value already has its static type: the verifier types each operation, and a
/// value from outside (an argument to `invoke`, a host function's result) is checked in full where
/// it comes in. So a field read, a record-field update and a record return check the shape only;
/// walking the value made each of them cost as much as the value is large.
pub fn value_matches_shallow(
    value: &Value,
    ty: &Type,
    records: &[guion_model::RecordDefinition],
) -> bool {
    match (value, ty) {
        (Value::List(_), Type::List(_)) => true,
        (Value::Map(_), Type::Map(_) | Type::IntMap(_)) => true,
        (Value::OptionSome(inner), Type::Option(item)) => {
            value_matches_shallow(inner, item, records)
        }
        (Value::ResultOk(inner), Type::Result(ok, _)) => value_matches_shallow(inner, ok, records),
        (Value::ResultErr(inner), Type::Result(_, err)) => {
            value_matches_shallow(inner, err, records)
        }
        (Value::Record(name, fields), Type::Record(expected))
            if name.as_str() == expected.as_str() =>
        {
            find_record(records, name).is_some_and(|record| fields.len() == record.fields.len())
        }
        (Value::Record(..), _) => false,
        _ => value_matches(value, ty, records),
    }
}

/// The definition of the record named `name`. A record value made by the program shares its
/// name with its definition, so the pointer scan finds it without reading names; record names are
/// unique in a verified artifact, so the first match either way is the same definition.
#[inline]
fn find_record<'a>(
    records: &'a [guion_model::RecordDefinition],
    name: &guion_model::RecordName,
) -> Option<&'a guion_model::RecordDefinition> {
    records
        .iter()
        .find(|record| guion_model::RecordName::ptr_eq(&record.name, name))
        .or_else(|| find_record_by_text(records, name.as_str()))
}

thread_local! {
    /// The records [`find_record_by_text`] searched last, by address, and where it found the
    /// name.
    static LAST_RECORD_FOUND: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

/// The definition named `name`, for a record the runtime made with a name of its own (an
/// error, an instant, a row). A loop makes the same kind of record again and again, so the
/// definition found last is tried before the definitions are searched.
#[inline(never)]
fn find_record_by_text<'a>(
    records: &'a [guion_model::RecordDefinition],
    name: &str,
) -> Option<&'a guion_model::RecordDefinition> {
    let address = records.as_ptr() as usize;
    let (last_address, last) = LAST_RECORD_FOUND.get();
    if last_address == address {
        // The name is compared, so an address that now holds other records only costs the
        // search below.
        if let Some(record) = records.get(last) {
            if record.name.as_str() == name {
                return Some(record);
            }
        }
    }
    let found = records
        .iter()
        .position(|record| record.name.as_str() == name)?;
    LAST_RECORD_FOUND.set((address, found));
    records.get(found)
}

pub use guion_model::adopt_record_names;

/// A record, or an option or result around one.
fn holds_record(value: &Value) -> bool {
    match value {
        Value::Record(..) => true,
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            holds_record(inner)
        }
        _ => false,
    }
}

pub fn value_matches(value: &Value, ty: &Type, records: &[guion_model::RecordDefinition]) -> bool {
    match (value, ty) {
        (Value::Int(_), Type::Int)
        | (Value::Float64(_), Type::Float64)
        | (Value::Bool(_), Type::Bool)
        | (Value::Text(_), Type::Text)
        | (Value::Bytes(_), Type::Bytes)
        | (Value::Unit, Type::Unit) => true,
        (Value::List(items), Type::List(item_ty)) => items
            .iter()
            .all(|item| value_matches(item, item_ty, records)),
        (Value::Float64List(_), Type::List(item_ty)) => **item_ty == Type::Float64,
        (Value::Map(items), Type::Map(item_ty) | Type::IntMap(item_ty)) => items
            .iter_unordered()
            .all(|(_, item)| value_matches(item, item_ty, records)),
        (Value::OptionNone, Type::Option(_)) => true,
        (Value::OptionSome(value), Type::Option(item)) => value_matches(value, item, records),
        (Value::ResultOk(value), Type::Result(ok, _)) => value_matches(value, ok, records),
        (Value::ResultErr(value), Type::Result(_, err)) => value_matches(value, err, records),
        (Value::Record(name, fields), Type::Record(expected))
            if name.as_str() == expected.as_str() =>
        {
            find_record(records, name).is_some_and(|record| {
                fields.len() == record.fields.len()
                    && fields
                        .iter()
                        .zip(&record.fields)
                        .all(|(value, field)| value_matches(value, &field.ty, records))
            })
        }
        (Value::Array(array), Type::Array(element)) => array.element() == *element,
        (Value::TaskError(_), Type::TaskError) => true,
        (Value::Json(_), Type::Json) => true,
        (Value::JsonError(_), Type::JsonError) => true,
        (Value::FileError(_), Type::FileError) => true,
        (Value::HttpError(_), Type::HttpError) => true,
        (Value::NativeResource(resource), Type::NativeResource(expected)) => {
            resource.kind() == expected
        }
        (Value::Function(_), Type::Fn(_, _)) => true,
        (Value::Closure(..), Type::Fn(_, _)) => true,
        _ => false,
    }
}

#[inline(always)]
pub fn value_limit_error(value: &Value, limits: &VmLimits, span: Span) -> Option<RuntimeError> {
    // Scalars within their limits are the common case on arithmetic and comparison
    // results; answer them without entering the recursive walk.
    match value {
        // This check leaves JSON payloads to the boundary check.
        Value::Json(_) => None,
        Value::ResultOk(inner) | Value::OptionSome(inner) => match inner.as_ref() {
            Value::Int(i) if !i.exceeds_digits(limits.max_integer_digits) => None,
            Value::Text(s) if s.len() <= limits.max_text_bytes => None,
            Value::Json(_) | Value::Bool(_) | Value::Float64(_) => None,
            _ => value_limit_error_with_json(value, limits, span, false),
        },
        Value::Int(i) if !i.exceeds_digits(limits.max_integer_digits) => None,
        Value::Text(s) if s.len() <= limits.max_text_bytes => None,
        Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => None,
        // Records of scalars, such as an aggregate row stored back into a map, are checked
        // field by field without entering the recursive walk.
        Value::Record(_, fields)
            if fields
                .iter()
                .all(|field| scalar_within_limits(field, limits)) =>
        {
            None
        }
        _ => value_limit_error_with_json(value, limits, span, false),
    }
}

/// The limit check for a value being stored into a list or map, or returned: what
/// [`value_limit_error`] answers for a value made inside the program. Every such value was checked
/// where it was made (an operation's result, a host function's result at the call, an `invoke`
/// argument at the boundary), so a list or map inside it is checked by its size here rather than
/// walked again; walking made each update of a collection that holds collections cost as much as
/// everything inside it.
#[inline(always)]
pub fn stored_limit_error(value: &Value, limits: &VmLimits, span: Span) -> Option<RuntimeError> {
    match value {
        Value::Json(_) | Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => {
            None
        }
        Value::Int(i) if !i.exceeds_digits(limits.max_integer_digits) => None,
        Value::Text(s) if s.len() <= limits.max_text_bytes => None,
        _ => stored_value_limit_error(value, limits, span),
    }
}

/// [`stored_limit_error`]'s walk: lists and maps by size, records, options and results through to
/// their fields and payloads.
fn stored_value_limit_error(value: &Value, limits: &VmLimits, span: Span) -> Option<RuntimeError> {
    match value {
        Value::List(_) | Value::Map(_) => collection_size_error(value, limits, span),
        // Through `stored_limit_error`, so scalar fields are answered inline.
        Value::Record(_, fields) => fields
            .iter()
            .find_map(|field| stored_limit_error(field, limits, span)),
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            stored_limit_error(inner, limits, span)
        }
        _ => value_limit_error_with_json(value, limits, span, false),
    }
}

/// Whether `value` is a scalar within its limits; JSON payloads are left to the boundary
/// check, as `value_limit_error` leaves them.
#[inline(always)]
fn scalar_within_limits(value: &Value, limits: &VmLimits) -> bool {
    match value {
        Value::Int(i) => !i.exceeds_digits(limits.max_integer_digits),
        Value::Text(s) => s.len() <= limits.max_text_bytes,
        Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone | Value::Json(_) => {
            true
        }
        _ => false,
    }
}

#[inline]
pub fn value_limit_error_at_boundary(
    value: &Value,
    limits: &VmLimits,
    span: Span,
) -> Option<RuntimeError> {
    match value {
        Value::Int(i) if !i.exceeds_digits(limits.max_integer_digits) => None,
        Value::Text(s) if s.len() <= limits.max_text_bytes => None,
        Value::Bool(_) | Value::Float64(_) | Value::Unit | Value::OptionNone => None,
        _ => value_limit_error_with_json(value, limits, span, true),
    }
}

/// The limit a list or map must satisfy on its own, without looking at its items.
fn collection_size_error(value: &Value, limits: &VmLimits, span: Span) -> Option<RuntimeError> {
    let (kind, length) = match value {
        Value::List(items) => ("list", items.len()),
        Value::Map(items) => ("map", items.len()),
        _ => return None,
    };
    (length > limits.max_collection_items).then(|| {
        RuntimeError::new(
            "R_COLLECTION_LIMIT",
            format!(
                "{kind} has {length} items; configured limit is {}",
                limits.max_collection_items
            ),
            span,
        )
    })
}

fn value_limit_error_with_json(
    value: &Value,
    limits: &VmLimits,
    span: Span,
    check_json: bool,
) -> Option<RuntimeError> {
    match value {
        Value::Record(_, fields) => fields
            .iter()
            .find_map(|field| value_limit_error_with_json(field, limits, span, check_json)),
        Value::Int(i) if i.exceeds_digits(limits.max_integer_digits) => Some(RuntimeError::new(
            "R_INTEGER_LIMIT",
            format!(
                "integer has {} digits; configured limit is {}",
                i.digit_count(),
                limits.max_integer_digits
            ),
            span,
        )),
        Value::Text(s) if s.len() > limits.max_text_bytes => Some(RuntimeError::new(
            "R_TEXT_LIMIT",
            format!(
                "text has {} bytes; configured limit is {}",
                s.len(),
                limits.max_text_bytes
            ),
            span,
        )),
        Value::Bytes(bytes) if bytes.len() > limits.max_file_bytes => Some(RuntimeError::new(
            "R_FILE_LIMIT",
            format!(
                "byte value has {} bytes; configured file limit is {}",
                bytes.len(),
                limits.max_file_bytes
            ),
            span,
        )),
        Value::List(items) if items.len() > limits.max_collection_items => Some(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            format!(
                "list has {} items; configured limit is {}",
                items.len(),
                limits.max_collection_items
            ),
            span,
        )),
        Value::List(items) => items
            .iter()
            .find_map(|item| value_limit_error_with_json(item, limits, span, check_json)),
        Value::Float64List(items) if items.len() > limits.max_collection_items => {
            Some(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                format!(
                    "list has {} items; configured limit is {}",
                    items.len(),
                    limits.max_collection_items
                ),
                span,
            ))
        }
        Value::Float64List(_) => None,
        Value::Map(items) if items.len() > limits.max_collection_items => Some(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            format!(
                "map has {} items; configured limit is {}",
                items.len(),
                limits.max_collection_items
            ),
            span,
        )),
        // Which violation is reported depends on key order, so only a violation pays for it.
        Value::Map(items)
            if items.iter_unordered().all(|(key, value)| {
                key.len() <= limits.max_text_bytes
                    && value_limit_error_with_json(value, limits, span, check_json).is_none()
            }) =>
        {
            None
        }
        Value::Map(items) => items.iter().find_map(|(key, value)| {
            if key.len() > limits.max_text_bytes {
                Some(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "map key exceeds configured text limit",
                    span,
                ))
            } else {
                value_limit_error_with_json(value, limits, span, check_json)
            }
        }),
        Value::OptionSome(value) => value_limit_error_with_json(value, limits, span, check_json),
        Value::ResultOk(value) | Value::ResultErr(value) => {
            value_limit_error_with_json(value, limits, span, check_json)
        }
        Value::Json(value) if check_json => {
            let metrics = shared_json_metrics(value, limits.max_integer_digits);
            validate_json_metrics(&metrics, limits, span).err()
        }
        Value::Json(_) => None,
        Value::TaskError(error)
            if error.message.len() > limits.max_text_bytes
                || error.code.len() > limits.max_text_bytes =>
        {
            Some(RuntimeError::new(
                "R_TEXT_LIMIT",
                "task error text exceeds the configured byte limit",
                span,
            ))
        }
        _ => None,
    }
}

/// Result of a successful [`PortableHost::invoke`].
#[derive(Clone, Debug, PartialEq)]
pub struct PortableRun {
    pub return_value: Value,
    /// Instructions executed, as charged against the caller's budget.
    pub steps: u64,
}

/// A [`VmHost`] with no filesystem, network, database, clock, or process access.
///
/// It runs the same instruction loop as the native runtime. Pure computation, calls, and
/// standard-output printing work; every other host operation fails with `R_HOST_UNSUPPORTED`.
#[derive(Debug)]
pub struct PortableHost {
    artifact: Arc<Artifact>,
    limits: VmLimits,
    output: String,
    steps_used: u64,
    verified: Option<Result<(), RuntimeError>>,
    toml: services::TomlRegistry,
    xml: xml_host::XmlRegistry,
    /// The `namespace:function` names the embedder has granted; a host call to any other
    /// name is refused. Empty by default.
    host_grants: std::collections::BTreeSet<String>,
    /// The step ceiling of the run in progress, so a resumed run can report steps used.
    run_max_steps: u64,
    /// Tasks, channels and the virtual clock of the run in progress.
    coop: coop::Coop,
    #[cfg(test)]
    test_hooks: TestHostHooks,
}

/// What the unit tests script on a [`PortableHost`]: its answers to host calls and a register
/// form to run with.
#[cfg(test)]
#[derive(Debug, Default)]
struct TestHostHooks {
    /// When set, host calls are answered from `answers` instead of the grant set.
    scripted: bool,
    answers: std::collections::VecDeque<Result<Option<Value>, RuntimeError>>,
    calls: Vec<(String, Vec<Value>)>,
    registers: Option<Arc<RegisterPrograms>>,
}

impl PortableHost {
    pub fn new(artifact: Arc<Artifact>, limits: VmLimits) -> Self {
        Self {
            artifact,
            limits,
            output: String::new(),
            steps_used: 0,
            verified: None,
            toml: services::TomlRegistry::new(limits.max_text_bytes),
            xml: xml_host::XmlRegistry::new(),
            host_grants: std::collections::BTreeSet::new(),
            run_max_steps: 0,
            coop: coop::Coop::default(),
            #[cfg(test)]
            test_hooks: TestHostHooks::default(),
        }
    }

    /// Grant the named host functions (`namespace:function`). A granted call pauses the run
    /// for the embedder to answer; any other host call is `R_HOST_CALL_DENIED`.
    pub fn with_host_grants<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.host_grants = names.into_iter().map(Into::into).collect();
        self
    }

    /// Instructions consumed by the latest invocation, including one that failed.
    pub fn steps_used(&self) -> u64 {
        self.steps_used
    }

    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }

    /// The output printed so far by the run in progress, without taking it.
    pub fn output(&self) -> &str {
        &self.output
    }

    /// Run an exported function with at most `max_steps` instructions.
    pub fn invoke(
        &mut self,
        export: &str,
        args: Vec<Value>,
        max_steps: u64,
    ) -> Result<PortableRun, RuntimeError> {
        let (index, args, budget) = self.begin_invocation(export, args, max_steps)?;
        let result = match self.start_frame(index, args, 0, &budget, None) {
            Ok(FrameStart::Returned(value)) => Ok(value),
            Ok(FrameStart::Vm(frame)) => run_frames(self, frame, Arc::clone(&budget)),
            Ok(FrameStart::VmFrames(frames)) => {
                run_frames_with_stack(self, frames, Arc::clone(&budget))
            }
            Err(error) => Err(error),
        };
        self.steps_used = max_steps.saturating_sub(budget.remaining.load(Ordering::Relaxed));
        result.map(|return_value| PortableRun {
            return_value,
            steps: self.steps_used,
        })
    }

    /// Like [`PortableHost::invoke`], but a call to a granted host function pauses the run:
    /// the outcome is then a [`Suspension`] to resume with [`PortableHost::resume`]. Output
    /// and steps accumulate across pauses; `steps_used` is current after every call.
    pub fn invoke_resumable(
        &mut self,
        export: &str,
        args: Vec<Value>,
        max_steps: u64,
    ) -> Result<RunOutcome, RuntimeError> {
        let (index, args, budget) = self.begin_invocation(export, args, max_steps)?;
        self.run_max_steps = max_steps;
        let result = match self.start_frame(index, args, 0, &budget, None) {
            Ok(FrameStart::Returned(value)) => Ok(RunOutcome::Finished(value)),
            Ok(FrameStart::Vm(frame)) => {
                run_frames_resumable(self, vec![frame], Arc::clone(&budget))
            }
            Ok(FrameStart::VmFrames(frames)) => {
                run_frames_resumable(self, frames, Arc::clone(&budget))
            }
            Err(error) => Err(error),
        };
        self.steps_used = max_steps.saturating_sub(budget.remaining.load(Ordering::Relaxed));
        result
    }

    /// Continue a run paused by [`PortableHost::invoke_resumable`] with the embedder's answer.
    pub fn resume(
        &mut self,
        suspension: Suspension,
        answer: Result<Value, RuntimeError>,
    ) -> Result<RunOutcome, RuntimeError> {
        let budget = Arc::clone(suspension.budget());
        let result = suspension.resume(self, answer);
        self.steps_used = self
            .run_max_steps
            .saturating_sub(budget.remaining.load(Ordering::Relaxed));
        result
    }

    /// The entry checks shared by every invocation: verification, export lookup, arity,
    /// argument types and limits. Returns the function index, the arguments and the budget.
    fn begin_invocation(
        &mut self,
        export: &str,
        args: Vec<Value>,
        max_steps: u64,
    ) -> Result<(usize, Vec<Value>, Arc<Budget>), RuntimeError> {
        self.output.clear();
        let offload = self.coop.offload_enabled();
        self.coop = coop::Coop::default();
        if offload {
            self.coop.offload = true;
        }
        self.steps_used = 0;
        let artifact = Arc::clone(&self.artifact);
        self.verified
            .get_or_insert_with(|| verify(&artifact))
            .clone()?;
        let Some(index) = artifact.functions.iter().position(|f| f.name == export) else {
            return Err(RuntimeError::new(
                "R_EXPORT_UNKNOWN",
                format!("unknown function `{export}`"),
                Span::default(),
            ));
        };
        let function = &artifact.functions[index];
        if args.len() != function.parameters.len() {
            return Err(RuntimeError::new(
                "R_CALL_ARITY",
                format!(
                    "function `{export}` expects {} arguments, got {}",
                    function.parameters.len(),
                    args.len()
                ),
                Span::default(),
            ));
        }
        let budget = Arc::new(Budget::new(
            max_steps,
            self.limits.allocation_limit_bytes,
            CancellationToken::new(),
            None,
        ));
        for (value, ty) in args.iter().zip(&function.parameters) {
            if !value_matches(value, ty, &artifact.records) {
                return Err(RuntimeError::new(
                    "R_CALL_TYPE",
                    format!("argument type mismatch: expected {ty:?}"),
                    Span::default(),
                ));
            }
            if let Some(error) = value_limit_error_at_boundary(value, &self.limits, Span::default())
            {
                return Err(error);
            }
        }
        let mut args = args;
        for value in &mut args {
            adopt_record_names(value, &artifact.records);
        }
        Ok((index, args, budget))
    }
}

impl VmHost for PortableHost {
    fn artifact(&self) -> &Arc<Artifact> {
        &self.artifact
    }

    #[cfg(test)]
    fn register_programs(&self) -> Option<Arc<RegisterPrograms>> {
        self.test_hooks.registers.clone()
    }

    fn host_call(
        &mut self,
        external: &ExternalFunction,
        args: &[Value],
        span: Span,
    ) -> Result<HostCallAnswer, RuntimeError> {
        #[cfg(test)]
        if self.test_hooks.scripted {
            self.test_hooks
                .calls
                .push((host_function_name(external), args.to_vec()));
            return match self.test_hooks.answers.pop_front() {
                Some(Ok(Some(value))) => Ok(HostCallAnswer::Value(value)),
                Some(Ok(None)) => Ok(HostCallAnswer::Pending),
                Some(Err(error)) => Err(error),
                None => Err(host_call_unavailable_error(external, span)),
            };
        }
        let _ = args;
        let name = host_function_name(external);
        if self.host_grants.contains(&name) {
            Ok(HostCallAnswer::Pending)
        } else {
            Err(RuntimeError::new(
                "R_HOST_CALL_DENIED",
                format!(
                    "host function `{name}` is not granted; the page must list it in `capabilities`"
                ),
                span,
            ))
        }
    }

    fn limits(&self) -> VmLimits {
        self.limits
    }

    fn program_output_bytes(&self) -> usize {
        self.coop_program_bytes()
    }

    fn take_block_request(&mut self) -> Option<usize> {
        self.coop_take_block()
    }

    fn on_blocked(&mut self, suspendable: bool, span: Span) -> Result<BlockAction, RuntimeError> {
        self.coop_on_blocked(suspendable, span)
    }

    fn write_program_output(
        &mut self,
        stream: OutputStream,
        text: &str,
        span: Span,
    ) -> Result<(), RuntimeError> {
        match stream {
            OutputStream::Stdout => self.coop_write(text, span),
            OutputStream::Stderr => Err(RuntimeError::new(
                "R_HOST_UNSUPPORTED",
                "standard error output is not available in this environment",
                span,
            )),
        }
    }

    fn start_frame(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        _budget: &Arc<Budget>,
        call_site: Option<Span>,
    ) -> Result<FrameStart, RuntimeError> {
        check_call_depth(&self.artifact, &self.limits, index, depth)?;
        Ok(FrameStart::Vm(new_vm_frame(
            &self.artifact,
            index,
            args,
            depth,
            call_site,
        )))
    }

    fn host_op(&mut self, mut context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        use guion_model::HigherOrderKind as Kind;
        if self.portable_json(&mut context)? {
            return Ok(());
        }
        let limits = self.limits;
        if run_text_case_instruction(&mut context, &limits)? {
            return Ok(());
        }
        if run_list_instruction(&mut context, &limits)? {
            return Ok(());
        }
        if run_collection_instruction(&mut context, &limits)? {
            return Ok(());
        }
        if run_radix_instruction(&mut context, &limits)? {
            return Ok(());
        }
        // A browser has no more than one core to use.
        if matches!(
            context.instruction.op,
            Op::Process(guion_model::ProcessFunction::CoreCount)
        ) {
            context.stack.push(Value::Int(BigInt::from_i64(1)));
            return Ok(());
        }
        if run_pure_instruction(
            &mut context,
            &limits,
            PureServices {
                artifact: &self.artifact,
                toml: &mut self.toml,
                xml: &mut self.xml,
                decompress_ceiling: limits.allocation_limit_bytes as u64,
                max_workers: None,
            },
        )? {
            return Ok(());
        }
        let op = context.instruction.op.clone();
        let span = context.instruction.span;
        // The browser has no signals, so no stop is ever requested.
        if matches!(op, Op::Process(guion_model::ProcessFunction::StopRequested)) {
            context.stack.push(Value::Bool(false));
            return Ok(());
        }
        if self.coop_op(&mut context)? {
            return Ok(());
        }
        match op {
            Op::HigherOrder(Kind::ParallelMap | Kind::TryParallelMap | Kind::StartTask)
            | Op::ParallelMap(_) => {}
            Op::HigherOrder(kind) => return self.portable_higher_order(kind, context),
            Op::SortNatural => return self.portable_sort_natural(context),
            Op::SortByKey(target) => {
                return self.portable_sort_keyed(target, None, false, context);
            }
            Op::SortByIntKey(target) => {
                return self.portable_sort_keyed(target, None, true, context);
            }
            Op::SortBy(target) => return self.portable_sort_by(target, None, context),
            Op::MergeSortedByIntKey(target) => {
                return self.portable_merge_sorted(target, None, context);
            }
            _ => {}
        }
        if matches!(
            op,
            Op::TogetherEnter
                | Op::TogetherExit
                | Op::TaskWait
                | Op::TaskWaitWithin
                | Op::ChannelNew(_)
                | Op::ChannelSend
                | Op::ChannelReceive
                | Op::ChannelClose
                | Op::FirstReady(_)
                | Op::FirstValue(_)
                | Op::HigherOrder(Kind::StartTask | Kind::TryParallelMap)
        ) {
            return Err(RuntimeError::new(
                "R_HOST_UNSUPPORTED",
                "together: blocks and try_parallel_map need threads, which the browser playground does not have",
                span,
            ));
        }
        let debug = format!("{op:?}");
        let name = debug.split(['(', ' ']).next().unwrap_or(&debug);
        Err(RuntimeError::new(
            "R_HOST_UNSUPPORTED",
            format!("host operation `{name}` is not available in this environment"),
            span,
        ))
    }
}

/// The values a closure captured, or none for a named function.
type Captured = Option<Shared<Vec<Value>>>;

fn list_items(value: Value, what: &str, span: Span) -> Result<Vec<Value>, RuntimeError> {
    match value {
        Value::List(values) => Ok(values.as_ref().clone()),
        Value::Float64List(values) => Ok(values.iter().copied().map(Value::Float64).collect()),
        _ => Err(RuntimeError::new(
            "R_TYPE_INVALID",
            format!("{what} requires a List"),
            span,
        )),
    }
}

impl PortableHost {
    /// Runs one function of the program to completion inside a host operation.
    fn invoke_inner(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        budget: Arc<Budget>,
    ) -> Result<Value, RuntimeError> {
        self.coop.nest += 1;
        let outcome = match self.start_frame(index, args, depth, &budget, None) {
            Ok(FrameStart::Returned(value)) => Ok(value),
            Ok(FrameStart::Vm(frame)) => run_frames(self, frame, budget),
            Ok(FrameStart::VmFrames(frames)) => run_frames_with_stack(self, frames, budget),
            Err(error) => Err(error),
        };
        self.coop.nest -= 1;
        outcome
    }

    fn pop_value(context: &mut HostOpContext<'_>) -> Result<Value, RuntimeError> {
        context.stack.pop().ok_or_else(|| {
            RuntimeError::new(
                "R_STACK_UNDERFLOW",
                "operand stack is empty",
                context.instruction.span,
            )
        })
    }

    /// A named function or a closure of `arity` parameters besides its captured values.
    fn pop_function(
        &self,
        context: &mut HostOpContext<'_>,
        arity: usize,
    ) -> Result<(usize, Captured), RuntimeError> {
        let span = context.instruction.span;
        let invalid = || {
            RuntimeError::new(
                "R_FN_INVALID",
                "function value does not name a function of this program",
                span,
            )
        };
        let (index, captured) = match Self::pop_value(context)? {
            Value::Function(index) => (index, None),
            Value::Closure(index, values) => (index, Some(values)),
            _ => return Err(invalid()),
        };
        let held = captured.as_ref().map_or(0, |values| values.len());
        if self
            .artifact
            .functions
            .get(index)
            .is_none_or(|callee| callee.parameters.len() != arity + held)
        {
            return Err(invalid());
        }
        Ok((index, captured))
    }

    fn call_with(
        &mut self,
        target: usize,
        captured: &Captured,
        args: Vec<Value>,
        context: &HostOpContext<'_>,
    ) -> Result<Value, RuntimeError> {
        let args = match captured {
            Some(values) => {
                let mut with_captured = values.as_ref().clone();
                with_captured.extend(args);
                with_captured
            }
            None => args,
        };
        self.invoke_inner(target, args, context.depth + 1, Arc::clone(context.budget))
            .map_err(|mut error| {
                error.trace.push(context.instruction.span);
                error
            })
    }

    fn portable_higher_order(
        &mut self,
        kind: guion_model::HigherOrderKind,
        mut context: HostOpContext<'_>,
    ) -> Result<(), RuntimeError> {
        use guion_model::HigherOrderKind as Kind;
        let span = context.instruction.span;
        match kind {
            Kind::SortBy => {
                let (target, captured) = self.pop_function(&mut context, 2)?;
                return self.portable_sort_by(target, captured, context);
            }
            Kind::SortByKey | Kind::SortByIntKey => {
                let (target, captured) = self.pop_function(&mut context, 1)?;
                return self.portable_sort_keyed(
                    target,
                    captured,
                    kind == Kind::SortByIntKey,
                    context,
                );
            }
            Kind::MergeSortedByIntKey => {
                let (target, captured) = self.pop_function(&mut context, 1)?;
                return self.portable_merge_sorted(target, captured, context);
            }
            _ => {}
        }
        let wanted = if kind == Kind::FoldList { 2 } else { 1 };
        let (target, captured) = self.pop_function(&mut context, wanted)?;
        let initial = if kind == Kind::FoldList {
            Some(Self::pop_value(&mut context)?)
        } else {
            None
        };
        let items = list_items(Self::pop_value(&mut context)?, kind.name(), span)?;
        ordering::charge_list_copy(context.budget, &items, span)?;
        let wrong_type =
            |message: &str| RuntimeError::new("R_TYPE_INVALID", message.to_owned(), span);
        let result = match kind {
            Kind::MapList => {
                let mut mapped = Vec::with_capacity(items.len());
                for item in items {
                    mapped.push(self.call_with(target, &captured, vec![item], &context)?);
                }
                Value::from_list_items(mapped)
            }
            Kind::TryMapList => {
                let mut outcomes = Vec::with_capacity(items.len());
                for (index, item) in items.into_iter().enumerate() {
                    match self.call_with(target, &captured, vec![item], &context) {
                        Ok(value) => outcomes.push(Value::ResultOk(Box::new(value))),
                        Err(error) if error.code == "R_CANCELLED" => return Err(error),
                        Err(error) => {
                            let mut trace = error.trace;
                            trace.push(span);
                            outcomes.push(Value::ResultErr(Box::new(Value::TaskError(Box::new(
                                TaskErrorValue {
                                    index: BigInt::from_usize(index),
                                    code: error.code,
                                    message: error.message,
                                    trace,
                                },
                            )))));
                        }
                    }
                }
                Value::List(Shared::new(outcomes))
            }
            Kind::FilterList => {
                let mut kept = Vec::new();
                for item in items {
                    match self.call_with(target, &captured, vec![item.clone()], &context)? {
                        Value::Bool(true) => kept.push(item),
                        Value::Bool(false) => {}
                        _ => return Err(wrong_type("filter_list function must return Bool")),
                    }
                }
                Value::from_list_items(kept)
            }
            Kind::AnyList | Kind::AllList => {
                let any = kind == Kind::AnyList;
                let mut answer = !any;
                for item in items {
                    match self.call_with(target, &captured, vec![item], &context)? {
                        Value::Bool(flag) => {
                            if flag == any {
                                answer = any;
                                break;
                            }
                        }
                        _ => return Err(wrong_type("the function must return Bool")),
                    }
                }
                Value::Bool(answer)
            }
            _ => {
                let mut accumulator = initial.expect("fold_list has an initial value");
                for item in items {
                    accumulator =
                        self.call_with(target, &captured, vec![accumulator, item], &context)?;
                }
                accumulator
            }
        };
        if let Some(error) = value_limit_error(&result, &self.limits, span) {
            return Err(error);
        }
        context.stack.push(result);
        Ok(())
    }

    fn portable_sort_natural(
        &mut self,
        mut context: HostOpContext<'_>,
    ) -> Result<(), RuntimeError> {
        use std::cmp::Ordering as CmpOrdering;
        let span = context.instruction.span;
        let budget = Arc::clone(context.budget);
        match Self::pop_value(&mut context)? {
            Value::Float64List(floats) => {
                let length = floats.len();
                let mut sorted: Vec<Float64> = floats.as_ref().clone();
                charge_allocation(
                    &budget,
                    size_of::<Vec<Float64>>()
                        .saturating_add(
                            length.saturating_mul(
                                size_of::<Float64>()
                                    .saturating_add(size_of::<usize>().saturating_mul(2))
                                    .saturating_add(size_of::<bool>()),
                            ),
                        )
                        .saturating_add(size_of::<Vec<usize>>().saturating_mul(2))
                        .saturating_add(size_of::<Vec<bool>>()),
                    span,
                )?;
                let order = ordering::stable_sort_order(
                    length,
                    |left, right| {
                        guion_model::sort_order_f64(floats[left].get(), floats[right].get())
                    },
                    &budget,
                    span,
                )?;
                ordering::apply_sort_order(&mut sorted, &order);
                context.stack.push(Value::Float64List(Shared::new(sorted)));
            }
            Value::List(items) => {
                let length = items.len();
                if length < 2 {
                    context.stack.push(Value::List(items));
                } else {
                    let mut values = items.as_ref().clone();
                    charge_allocation(&budget, ordering::sort_allocation(&values, 0), span)?;
                    let first = std::mem::discriminant(&values[0]);
                    if !values.iter().all(|value| {
                        matches!(value, Value::Int(_) | Value::Float64(_) | Value::Text(_))
                            && std::mem::discriminant(value) == first
                    }) {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort requires a List of Text, Int or Float64",
                            span,
                        ));
                    }
                    let order = ordering::stable_sort_order(
                        length,
                        |left, right| match (&values[left], &values[right]) {
                            (Value::Int(a), Value::Int(b)) => a.cmp(b),
                            (Value::Float64(a), Value::Float64(b)) => {
                                guion_model::sort_order_f64(a.get(), b.get())
                            }
                            (Value::Text(a), Value::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
                            _ => CmpOrdering::Equal,
                        },
                        &budget,
                        span,
                    )?;
                    ordering::apply_sort_order(&mut values, &order);
                    context.stack.push(Value::from_list_items(values));
                }
            }
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "sort requires a List",
                    span,
                ));
            }
        }
        Ok(())
    }

    /// `sort_by` with a key function (`int_only` false) or `sort_by_int_key` (true).
    fn portable_sort_keyed(
        &mut self,
        target: usize,
        captured: Captured,
        int_only: bool,
        mut context: HostOpContext<'_>,
    ) -> Result<(), RuntimeError> {
        let span = context.instruction.span;
        let budget = Arc::clone(context.budget);
        let name = if int_only {
            "sort_by_int_key"
        } else {
            "sort_by"
        };
        let mut values = list_items(Self::pop_value(&mut context)?, name, span)?;
        let length = values.len();
        let key_bytes = if int_only {
            size_of::<BigInt>()
        } else {
            size_of::<ordering::SortKey>()
        };
        charge_allocation(&budget, ordering::sort_allocation(&values, key_bytes), span)?;
        let mut keys: Vec<ordering::SortKey> = Vec::with_capacity(length);
        for value in &values {
            let key = self.call_with(target, &captured, vec![value.clone()], &context)?;
            let key = if int_only {
                match key {
                    Value::Int(key) => ordering::SortKey::Int(key),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by_int_key key function must return Int",
                            span,
                        ));
                    }
                }
            } else {
                let Some(key) = ordering::SortKey::from_value(&key) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sort_by key function must return Text, Int or Float64",
                        span,
                    ));
                };
                if keys.first().is_some_and(|first| {
                    std::mem::discriminant(first) != std::mem::discriminant(&key)
                }) {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sort_by key function must return one key type",
                        span,
                    ));
                }
                key
            };
            keys.push(key);
        }
        let order = ordering::stable_sort_order(
            length,
            |left, right| keys[left].compare(&keys[right]),
            &budget,
            span,
        )?;
        ordering::apply_sort_order(&mut values, &order);
        context.stack.push(Value::from_list_items(values));
        Ok(())
    }

    /// `sort_by` with a two-argument comparator returning a negative Int for "comes first".
    fn portable_sort_by(
        &mut self,
        target: usize,
        captured: Captured,
        mut context: HostOpContext<'_>,
    ) -> Result<(), RuntimeError> {
        let span = context.instruction.span;
        let budget = Arc::clone(context.budget);
        let mut values = list_items(Self::pop_value(&mut context)?, "sort_by", span)?;
        let allocation = size_of::<Vec<Value>>()
            .saturating_add(values.len().saturating_mul(size_of::<Value>()))
            .saturating_add(
                values
                    .iter()
                    .map(cloned_value_allocation)
                    .fold(0usize, usize::saturating_add),
            );
        charge_allocation(&budget, allocation, span)?;
        let compare =
            |this: &mut Self, left: &Value, right: &Value| -> Result<BigInt, RuntimeError> {
                match this.call_with(
                    target,
                    &captured,
                    vec![left.clone(), right.clone()],
                    &context,
                )? {
                    Value::Int(ordering) => Ok(ordering),
                    _ => Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sort comparator must return Int",
                        span,
                    )),
                }
            };
        if values.len() <= 32 {
            for index in 1..values.len() {
                let value = values[index].clone();
                let mut position = index;
                while position > 0 {
                    let ordering = compare(self, &value, &values[position - 1])?;
                    if ordering.is_negative() {
                        values[position] = values[position - 1].clone();
                        position -= 1;
                    } else {
                        break;
                    }
                }
                values[position] = value;
            }
        } else {
            let length = values.len();
            let index_storage = size_of::<Vec<usize>>()
                .saturating_mul(2)
                .saturating_add(size_of::<Vec<bool>>())
                .saturating_add(length.saturating_mul(size_of::<usize>()).saturating_mul(2))
                .saturating_add(length);
            charge_allocation(&budget, index_storage, span)?;
            let mut order: Vec<usize> = (0..length).collect();
            let mut merged = Vec::with_capacity(length);
            let mut width = 1usize;
            while width < length {
                merged.clear();
                let mut run_start = 0usize;
                while run_start < length {
                    let middle = run_start.saturating_add(width).min(length);
                    let run_end = middle.saturating_add(width).min(length);
                    let (mut left, mut right) = (run_start, middle);
                    while left < middle && right < run_end {
                        let ordering = compare(self, &values[order[left]], &values[order[right]])?;
                        if ordering.is_negative() || ordering.is_zero() {
                            merged.push(order[left]);
                            left += 1;
                        } else {
                            merged.push(order[right]);
                            right += 1;
                        }
                    }
                    merged.extend_from_slice(&order[left..middle]);
                    merged.extend_from_slice(&order[right..run_end]);
                    run_start = run_end;
                }
                std::mem::swap(&mut order, &mut merged);
                width = width.saturating_mul(2);
            }
            ordering::apply_sort_order(&mut values, &order);
        }
        context.stack.push(Value::from_list_items(values));
        Ok(())
    }

    fn portable_merge_sorted(
        &mut self,
        target: usize,
        captured: Captured,
        mut context: HostOpContext<'_>,
    ) -> Result<(), RuntimeError> {
        let span = context.instruction.span;
        let budget = Arc::clone(context.budget);
        let input_feeds = match Self::pop_value(&mut context)? {
            Value::List(feeds) => feeds.as_ref().clone(),
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "merge_sorted_by_int_key requires a List of Lists",
                    span,
                ));
            }
        };
        let mut feeds: Vec<Vec<Value>> = Vec::with_capacity(input_feeds.len());
        let mut total = 0usize;
        for feed in input_feeds {
            let values = list_items(feed, "merge_sorted_by_int_key each feed", span)?;
            total = total.saturating_add(values.len());
            feeds.push(values);
        }
        if total > self.limits.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "merged list exceeds the configured collection limit",
                span,
            ));
        }
        let value_allocation = size_of::<Vec<Value>>()
            .saturating_add(total.saturating_mul(size_of::<Value>()))
            .saturating_add(
                feeds
                    .iter()
                    .flat_map(|feed| feed.iter())
                    .map(cloned_value_allocation)
                    .fold(0usize, usize::saturating_add),
            );
        let key_storage = size_of::<Vec<Vec<Value>>>()
            .saturating_add(feeds.len().saturating_mul(size_of::<Vec<Value>>()))
            .saturating_add(size_of::<Vec<Vec<BigInt>>>())
            .saturating_add(feeds.len().saturating_mul(size_of::<Vec<BigInt>>()))
            .saturating_add(total.saturating_mul(size_of::<BigInt>()))
            .saturating_add(size_of::<Vec<usize>>())
            .saturating_add(feeds.len().saturating_mul(size_of::<usize>()));
        charge_allocation(&budget, value_allocation.saturating_add(key_storage), span)?;
        let mut keys: Vec<Vec<BigInt>> = Vec::with_capacity(feeds.len());
        for feed in &feeds {
            let mut feed_keys = Vec::with_capacity(feed.len());
            for value in feed {
                match self.call_with(target, &captured, vec![value.clone()], &context)? {
                    Value::Int(key) => feed_keys.push(key),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "merge_sorted_by_int_key key function must return Int",
                            span,
                        ));
                    }
                }
            }
            for index in 1..feed_keys.len() {
                ordering::consume_sort_step(&budget, span)?;
                if feed_keys[index] < feed_keys[index - 1] {
                    return Err(RuntimeError::new(
                        "R_SORT_ORDER",
                        "merge_sorted_by_int_key feeds must already be sorted by key",
                        span,
                    ));
                }
            }
            keys.push(feed_keys);
        }
        let mut positions = vec![0usize; feeds.len()];
        let mut output = Vec::with_capacity(total);
        while output.len() < total {
            let mut selected: Option<usize> = None;
            for feed_index in 0..feeds.len() {
                let position = positions[feed_index];
                if position >= feeds[feed_index].len() {
                    continue;
                }
                if let Some(best) = selected {
                    ordering::consume_sort_step(&budget, span)?;
                    if keys[feed_index][position] < keys[best][positions[best]] {
                        selected = Some(feed_index);
                    }
                } else {
                    selected = Some(feed_index);
                }
            }
            let feed_index = selected.expect("remaining merge item must have a feed");
            let position = positions[feed_index];
            output.push(feeds[feed_index][position].clone());
            positions[feed_index] = position + 1;
        }
        context.stack.push(Value::from_list_items(output));
        Ok(())
    }
}

/// Applies a pure math function. Domain errors and non-finite results are reported, never returned
/// as NaN or infinity, matching `sqrt`.
fn apply_math(
    function: MathFunction,
    a: f64,
    b: f64,
) -> Result<Float64, (&'static str, &'static str)> {
    const DOMAIN: &str = "R_MATH_DOMAIN";
    let value = match function {
        MathFunction::Sin => a.sin(),
        MathFunction::Cos => a.cos(),
        MathFunction::Tan => a.tan(),
        MathFunction::Asin if (-1.0..=1.0).contains(&a) => a.asin(),
        MathFunction::Acos if (-1.0..=1.0).contains(&a) => a.acos(),
        MathFunction::Asin | MathFunction::Acos => {
            return Err((DOMAIN, "asin and acos require a value between -1 and 1"));
        }
        MathFunction::Atan => a.atan(),
        MathFunction::Sinh => a.sinh(),
        MathFunction::Cosh => a.cosh(),
        MathFunction::Tanh => a.tanh(),
        MathFunction::Exp => a.exp(),
        MathFunction::Ln | MathFunction::Log10 | MathFunction::Log2 if a <= 0.0 => {
            return Err((DOMAIN, "logarithms require a positive value"));
        }
        MathFunction::Ln => a.ln(),
        MathFunction::Log10 => a.log10(),
        MathFunction::Log2 => a.log2(),
        MathFunction::Floor => a.floor(),
        MathFunction::Ceil => a.ceil(),
        MathFunction::Round => a.round(),
        MathFunction::Abs => a.abs(),
        MathFunction::Pow => {
            if a == 0.0 && b < 0.0 {
                return Err(("R_DIV_ZERO", "pow of zero to a negative power"));
            }
            if a < 0.0 && b.fract() != 0.0 {
                return Err((
                    DOMAIN,
                    "pow of a negative base requires an integer exponent",
                ));
            }
            a.powf(b)
        }
        MathFunction::Atan2 => a.atan2(b),
        MathFunction::Hypot => a.hypot(b),
    };
    Float64::new(value).ok_or((
        "R_FLOAT_NONFINITE",
        "math function produced a non-finite Float64 value",
    ))
}

/// Applies a math function for native code. A domain error or non-finite result comes back as
/// NaN, which a valid result never is, and the caller replays the call in the VM to raise the
/// exact error.
pub fn math_or_nan(function: MathFunction, a: f64, b: f64) -> f64 {
    apply_math(function, a, b).map_or(f64::NAN, Float64::get)
}

/// Truncates toward zero. `Float64` values are always finite, so the result is exact.
fn float_to_bigint(value: f64) -> BigInt {
    let truncated = value.trunc();
    if truncated.abs() < 9.0e18 {
        BigInt::from_i64(truncated as i64)
    } else {
        BigInt::parse(&format!("{truncated:.0}")).unwrap_or_else(|_| BigInt::zero())
    }
}

/// The same shortest round-trip text that `print` shows for a `Float64`.
pub fn float_to_text(value: f64) -> String {
    format!("{value}")
}

/// The low 64 bits of an `Int`, in two's complement for negative values.
fn bigint_low_u64(value: &BigInt) -> u64 {
    if let Some(small) = value.small() {
        return small as u64;
    }
    let modulus = BigInt::parse("18446744073709551616").expect("2^64 parses");
    match value.floor_div_rem(&modulus) {
        Some((_, remainder)) => remainder.to_string().parse::<u64>().unwrap_or(0),
        None => 0,
    }
}

/// The SplitMix64 state increment (the golden-ratio constant).
const SPLITMIX64_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// A draw from `[0, 1)` built from the top 53 bits of the SplitMix64 output for `state`.
pub fn random_unit_float(state: u64) -> Float64 {
    let fraction = (splitmix64_mix(state) >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0);
    Float64::new(fraction).expect("a fraction in [0, 1) is finite")
}

/// A range size as a 64-bit count, where 0 stands for 2^64; `None` outside `1..=2^64`.
fn random_span(span: &BigInt) -> Option<u64> {
    if let Some(small) = span.small() {
        return (small > 0).then_some(small as u64);
    }
    let modulus = BigInt::parse("18446744073709551616").expect("2^64 parses");
    if *span == modulus {
        return Some(0);
    }
    None
}

/// The SplitMix64 output for `state` reduced into `0..span` by rejection sampling, or `None`
/// when the output falls in the biased tail and the caller must draw again. A `span` of 0
/// stands for 2^64 and accepts every output.
pub fn random_below(state: u64, span: u64) -> Option<u64> {
    let bits = splitmix64_mix(state);
    if span == 0 {
        return Some(bits);
    }
    // 2^64 mod span, so that outputs at or above 2^64 - tail are rejected.
    let tail = (u64::MAX % span + 1) % span;
    (bits <= u64::MAX - tail).then_some(bits % span)
}

/// The SplitMix64 output function.
pub fn splitmix64_mix(state: u64) -> u64 {
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The `Result[T, FileError]` type a filesystem function pushes.
#[doc(hidden)]
pub fn fs_result_type(function: FsFunction) -> Type {
    let ok = match function {
        FsFunction::Exists | FsFunction::IsLink => Type::Bool,
        FsFunction::Kind | FsFunction::TempDir | FsFunction::TempFile => Type::Text,
        FsFunction::Size
        | FsFunction::ModifiedMs
        | FsFunction::Copy
        | FsFunction::Mode
        | FsFunction::DiskUsage
        | FsFunction::FreeSpace => Type::Int,
        FsFunction::Sha256 | FsFunction::ReadRange | FsFunction::ZipReadEntry => Type::Bytes,
        FsFunction::ConfinedPath => Type::Text,
        FsFunction::GzipCompressFile
        | FsFunction::GzipDecompressFile
        | FsFunction::ZstdCompressFile
        | FsFunction::ZstdDecompressFile
        | FsFunction::BrotliCompressFile
        | FsFunction::BrotliDecompressFile
        | FsFunction::GzipCompressFileLevel
        | FsFunction::TarWrite
        | FsFunction::TarWriteCompressed
        | FsFunction::TarReadCompressed
        | FsFunction::ZipExtract
        | FsFunction::ZipWrite
        | FsFunction::ZipWriteMethod
        | FsFunction::Bzip2CompressFile
        | FsFunction::Bzip2DecompressFile
        | FsFunction::XzCompressFile
        | FsFunction::XzDecompressFile
        | FsFunction::LzmaAloneCompressFile
        | FsFunction::LzmaAloneDecompressFile
        | FsFunction::LzmaRawCompressFile
        | FsFunction::LzmaRawDecompressFile
        | FsFunction::TarRead => Type::Int,
        FsFunction::TarList | FsFunction::TarListCompressed | FsFunction::ZipList => {
            Type::List(Box::new(Type::Text))
        }
        FsFunction::ListDir => Type::List(Box::new(Type::Text)),
        FsFunction::MakeDir
        | FsFunction::Remove
        | FsFunction::RemoveAll
        | FsFunction::Rename
        | FsFunction::SetMode
        | FsFunction::MakeLink => Type::Unit,
    };
    Type::Result(Box::new(ok), Box::new(Type::FileError))
}

/// Operand types (push order) and success type of a socket function; failures are `[code, message]`.
fn net_signature(function: guion_model::NetFunction) -> (Vec<Type>, Type) {
    use guion_model::NetFunction as N;
    match function {
        N::TcpConnect => (vec![Type::Text, Type::Int, Type::Int], Type::Int),
        N::TcpListen | N::UdpBind => (vec![Type::Text, Type::Int], Type::Int),
        N::TcpAccept => (vec![Type::Int, Type::Int], Type::Int),
        N::LocalPort => (vec![Type::Int], Type::Int),
        N::Send => (vec![Type::Int, Type::Bytes], Type::Int),
        N::Recv => (vec![Type::Int, Type::Int, Type::Int], Type::Bytes),
        N::Close => (vec![Type::Int], Type::Unit),
        N::UdpSendTo => (
            vec![Type::Int, Type::Text, Type::Int, Type::Bytes],
            Type::Int,
        ),
        N::PeerAddress => (vec![Type::Int], Type::Text),
        N::UdpRecvFrom => (
            vec![Type::Int, Type::Int, Type::Int],
            Type::List(Box::new(Type::Bytes)),
        ),
    }
}

/// The type a regex function pushes: `Result[T, Text]` for the original functions (the error is the
/// pattern's compile message) and `Result[T, StdError]` for the format 104 ones; `escape` cannot
/// fail.
#[doc(hidden)]
pub fn regex_result_type(function: RegexFunction) -> Type {
    let list = |t: Type| Type::List(Box::new(t));
    let (ok, error) = match function {
        RegexFunction::IsMatch => (Type::Bool, Type::Text),
        RegexFunction::Find => (Type::Option(Box::new(list(Type::Text))), Type::Text),
        RegexFunction::FindAll | RegexFunction::Split => (list(Type::Text), Type::Text),
        RegexFunction::Replace | RegexFunction::ReplaceFirst => (Type::Text, Type::Text),
        RegexFunction::Escape => return Type::Text,
        RegexFunction::Compile => (Type::Bool, Type::Record("StdError".into())),
        RegexFunction::SearchSpans => (
            Type::Option(Box::new(list(Type::Int))),
            Type::Record("StdError".into()),
        ),
        RegexFunction::AllSpans | RegexFunction::AllSpansBytes => {
            (list(list(Type::Int)), Type::Record("StdError".into()))
        }
        RegexFunction::GroupNames | RegexFunction::SplitLimit => {
            (list(Type::Text), Type::Record("StdError".into()))
        }
        RegexFunction::Sub | RegexFunction::ReplaceCount => {
            (Type::Text, Type::Record("StdError".into()))
        }
    };
    Type::Result(Box::new(ok), Box::new(error))
}

const REGEX_MAX_PATTERN_BYTES: usize = 4096;
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const REGEX_CACHE_ENTRIES: usize = 64;

/// Python's flag values, as `regex_compile` takes them.
const REGEX_IGNORECASE: i64 = 2;
const REGEX_MULTILINE: i64 = 8;
const REGEX_DOTALL: i64 = 16;
const REGEX_VERBOSE: i64 = 64;
const REGEX_ASCII: i64 = 256;
const REGEX_ALL_FLAGS: i64 =
    REGEX_IGNORECASE | REGEX_MULTILINE | REGEX_DOTALL | REGEX_VERBOSE | REGEX_ASCII;

thread_local! {
    static REGEX_CACHE: std::cell::RefCell<std::collections::HashMap<(String, i64, bool), std::rc::Rc<guion_regex::Regex>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A failed regex call: the code and message of the error, and the position of a syntax error.
struct RegexFailure {
    code: &'static str,
    message: String,
    position: usize,
}

impl RegexFailure {
    fn from_engine(error: &guion_regex::Error, pattern: &str) -> Self {
        let (code, position) = match error.kind {
            guion_regex::ErrorKind::Syntax => (
                "E_REGEX_SYNTAX",
                error.span.map_or(0, |(start, _)| {
                    pattern[..start.min(pattern.len())].chars().count() + 1
                }),
            ),
            guion_regex::ErrorKind::Size => ("E_REGEX_SIZE", 0),
            guion_regex::ErrorKind::Limit => ("E_REGEX_LIMIT", 0),
        };
        RegexFailure {
            code,
            message: error.message.clone(),
            position,
        }
    }
}

/// Compiles `pattern` with bounded program size, reusing a small per-thread cache. The cached
/// `Regex` is shared rather than cloned: a clone starts with empty matcher caches.
fn rust_mode() -> guion_regex::Iteration {
    guion_regex::Iteration::Rust
}

fn python_mode() -> guion_regex::Iteration {
    guion_regex::Iteration::Python
}

fn compile_regex(
    pattern: &str,
    flag_bits: i64,
    bytes: bool,
) -> Result<std::rc::Rc<guion_regex::Regex>, RegexFailure> {
    if flag_bits & !REGEX_ALL_FLAGS != 0 {
        return Err(RegexFailure {
            code: "E_REGEX_FLAGS",
            message: format!("unknown regex flag bits {flag_bits}"),
            position: 0,
        });
    }
    if pattern.len() > REGEX_MAX_PATTERN_BYTES {
        return Err(RegexFailure {
            code: "E_REGEX_SIZE",
            message: format!("pattern is longer than {REGEX_MAX_PATTERN_BYTES} bytes"),
            position: 0,
        });
    }
    REGEX_CACHE.with(|cache| {
        if let Some(found) = cache.borrow().get(&(pattern.to_string(), flag_bits, bytes)) {
            return Ok(std::rc::Rc::clone(found));
        }
        let flags = guion_regex::Flags {
            i: flag_bits & REGEX_IGNORECASE != 0,
            m: flag_bits & REGEX_MULTILINE != 0,
            s: flag_bits & REGEX_DOTALL != 0,
            x: flag_bits & REGEX_VERBOSE != 0,
            ascii: flag_bits & REGEX_ASCII != 0,
            bytes,
            ..guion_regex::Flags::default()
        };
        let compiled = std::rc::Rc::new(
            guion_regex::Regex::with_limit(pattern, flags, REGEX_SIZE_LIMIT)
                .map_err(|error| RegexFailure::from_engine(&error, pattern))?,
        );
        let mut cache = cache.borrow_mut();
        if cache.len() >= REGEX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(
            (pattern.to_string(), flag_bits, bytes),
            std::rc::Rc::clone(&compiled),
        );
        Ok(compiled)
    })
}

fn regex_std_error(failure: &RegexFailure) -> Value {
    Value::Record(
        "StdError".into(),
        Shared::new(vec![
            Value::Text(SharedText::from(failure.code)),
            Value::Text(SharedText::from(failure.message.as_str())),
            Value::Text(SharedText::from("")),
            Value::Int(BigInt::from_i64(i64::from(failure.position > 0))),
            Value::Int(BigInt::from_i64(failure.position as i64)),
        ]),
    )
}

/// Converts the byte offsets of one text, asked for in increasing order, to scalar indexes.
struct ScalarIndex<'a> {
    text: &'a str,
    byte: usize,
    scalar: usize,
}

impl<'a> ScalarIndex<'a> {
    fn new(text: &'a str) -> Self {
        ScalarIndex {
            text,
            byte: 0,
            scalar: 0,
        }
    }

    fn at(&mut self, byte: usize) -> usize {
        if byte < self.byte {
            self.byte = 0;
            self.scalar = 0;
        }
        self.scalar += self.text[self.byte..byte].chars().count();
        self.byte = byte;
        self.scalar
    }
}

fn int_value(n: usize) -> Value {
    Value::Int(BigInt::from_i64(n as i64))
}

fn spans_value(caps: &guion_regex::Captures, text: &str, index: &mut ScalarIndex<'_>) -> Value {
    let _ = text;
    let mut items = Vec::with_capacity(caps.len() * 2);
    for group in 0..caps.len() {
        match caps.get(group) {
            Some((s, e)) => {
                items.push(int_value(index.at(s)));
                items.push(int_value(index.at(e)));
            }
            None => {
                items.push(Value::Int(BigInt::from_i64(-1)));
                items.push(Value::Int(BigInt::from_i64(-1)));
            }
        }
    }
    Value::List(Shared::new(items))
}

fn apply_regex(
    function: RegexFunction,
    mut operands: Vec<Value>,
) -> Result<Value, (&'static str, &'static str)> {
    const TYPE: (&str, &str) = (
        "R_TYPE_INVALID",
        "regex function received an invalid operand",
    );
    let text_value = |text: &str| Value::Text(SharedText::from(text));
    let mut texts: Vec<String> = Vec::new();
    let mut ints: Vec<i64> = Vec::new();
    let mut byte_subject: Option<Shared<Vec<u8>>> = None;
    for operand in operands.drain(..) {
        match operand {
            Value::Bytes(bytes) => byte_subject = Some(bytes),
            Value::Text(text) => texts.push(text.to_string()),
            Value::Int(n) => ints.push(n.small().ok_or(TYPE)?),
            _ => return Err(TYPE),
        }
    }
    if function == RegexFunction::Escape {
        return Ok(text_value(&guion_regex::escape(&texts[0])));
    }
    let new_style = function.code() >= RegexFunction::FIRST_GROUP5_CODE;
    let flag_bits = if new_style { ints[0] } else { 0 };
    let bytes_mode = function == RegexFunction::AllSpansBytes;
    let compiled = match compile_regex(&texts[0], flag_bits, bytes_mode) {
        Ok(compiled) => compiled,
        Err(failure) => {
            return Ok(Value::ResultErr(Box::new(if new_style {
                regex_std_error(&failure)
            } else {
                text_value(&failure.message)
            })));
        }
    };
    let fail = |error: guion_regex::Error| {
        let failure = RegexFailure::from_engine(&error, &texts[0]);
        Value::ResultErr(Box::new(if new_style {
            regex_std_error(&failure)
        } else {
            text_value(&failure.message)
        }))
    };
    if bytes_mode {
        let data = byte_subject.ok_or(TYPE)?;
        let mode = if ints[1] == 0 {
            rust_mode()
        } else {
            python_mode()
        };
        let mut matches = compiled.captures_iter_bytes(&data, mode);
        let mut found = Vec::new();
        loop {
            match matches.next_match() {
                Ok(Some(m)) => {
                    let mut items = Vec::with_capacity(m.len() * 2);
                    for group in 0..m.len() {
                        let (s, e) = m.get(group).map_or((-1, -1), |(s, e)| (s as i64, e as i64));
                        items.push(Value::Int(BigInt::from_i64(s)));
                        items.push(Value::Int(BigInt::from_i64(e)));
                    }
                    found.push(Value::List(Shared::new(items)));
                }
                Ok(None) => break,
                Err(error) => return Ok(fail(error)),
            }
        }
        return Ok(Value::ResultOk(Box::new(Value::List(Shared::new(found)))));
    }
    let subject = if function == RegexFunction::GroupNames || function == RegexFunction::Compile {
        ""
    } else {
        texts[1].as_str()
    };
    let text_list = |items: Vec<&str>| {
        Value::List(Shared::new(
            items.into_iter().map(text_value).collect::<Vec<_>>(),
        ))
    };
    let rust = guion_regex::Iteration::Rust;
    let python = guion_regex::Iteration::Python;
    // Every match of the subject, in the order the chosen rules list them.
    let all = |mode, captures: bool| -> Result<Vec<guion_regex::Captures>, guion_regex::Error> {
        let mut found = Vec::new();
        let mut matches = if captures {
            compiled.captures_iter(subject, mode)
        } else {
            compiled.find_iter(subject, mode)
        };
        while let Some(m) = matches.next_match()? {
            found.push(m);
        }
        Ok(found)
    };
    let ok = match function {
        RegexFunction::IsMatch => match compiled.is_match_at(subject, 0) {
            Ok(found) => Value::Bool(found),
            Err(error) => return Ok(fail(error)),
        },
        RegexFunction::Find => match compiled.captures_at(subject, 0) {
            Ok(Some(captures)) => Value::OptionSome(Box::new(text_list(
                (0..captures.len())
                    .map(|group| captures.get(group).map_or("", |(s, e)| &subject[s..e]))
                    .collect(),
            ))),
            Ok(None) => Value::OptionNone,
            Err(error) => return Ok(fail(error)),
        },
        RegexFunction::FindAll => match all(rust, false) {
            Ok(found) => text_list(
                found
                    .iter()
                    .map(|m| {
                        let (s, e) = m.get(0).expect("a match has a span");
                        &subject[s..e]
                    })
                    .collect(),
            ),
            Err(error) => return Ok(fail(error)),
        },
        RegexFunction::Replace | RegexFunction::ReplaceFirst | RegexFunction::ReplaceCount => {
            let limit = match function {
                RegexFunction::ReplaceFirst => 1,
                RegexFunction::ReplaceCount => {
                    if ints[1] <= 0 {
                        usize::MAX
                    } else {
                        ints[1] as usize
                    }
                }
                _ => usize::MAX,
            };
            let template = &texts[2];
            let mut out = String::with_capacity(subject.len());
            let mut last = 0;
            let mut matches = compiled.captures_iter(subject, rust);
            let mut count = 0;
            loop {
                if count == limit {
                    break;
                }
                let m = match matches.next_match() {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(error) => return Ok(fail(error)),
                };
                let (s, e) = m.get(0).expect("a match has a span");
                out.push_str(&subject[last..s]);
                guion_regex::expand_rust(template, &m, compiled.capture_names(), subject, &mut out);
                last = e;
                count += 1;
            }
            out.push_str(&subject[last..]);
            text_value(&out)
        }
        RegexFunction::Split => match all(rust, false) {
            Ok(found) => {
                let mut pieces = Vec::new();
                let mut last = 0;
                for m in &found {
                    let (s, e) = m.get(0).expect("a match has a span");
                    pieces.push(&subject[last..s]);
                    last = e;
                }
                pieces.push(&subject[last..]);
                text_list(pieces)
            }
            Err(error) => return Ok(fail(error)),
        },
        RegexFunction::Escape | RegexFunction::AllSpansBytes => unreachable!("handled above"),
        RegexFunction::Compile => Value::Bool(true),
        RegexFunction::GroupNames => text_list(
            compiled
                .capture_names()
                .iter()
                .skip(1)
                .map(|name| name.as_deref().unwrap_or(""))
                .collect(),
        ),
        RegexFunction::SearchSpans => {
            let (start_scalar, mode) = (ints[1], ints[2]);
            let start_scalar = start_scalar.max(0) as usize;
            let at = match subject.char_indices().nth(start_scalar) {
                Some((byte, _)) => byte,
                None if start_scalar == subject.chars().count() => subject.len(),
                None => return Ok(Value::ResultOk(Box::new(Value::OptionNone))),
            };
            let found = match mode {
                0 => compiled.captures_at(subject, at),
                1 => compiled.match_at_start(subject, at),
                _ => compiled.full_match_at(subject, at),
            };
            match found {
                Ok(Some(captures)) => {
                    let mut index = ScalarIndex::new(subject);
                    Value::OptionSome(Box::new(spans_value(&captures, subject, &mut index)))
                }
                Ok(None) => Value::OptionNone,
                Err(error) => return Ok(fail(error)),
            }
        }
        RegexFunction::AllSpans => match all(if ints[1] == 0 { rust } else { python }, true) {
            Ok(found) => {
                let mut index = ScalarIndex::new(subject);
                Value::List(Shared::new(
                    found
                        .iter()
                        .map(|m| spans_value(m, subject, &mut index))
                        .collect(),
                ))
            }
            Err(error) => return Ok(fail(error)),
        },
        RegexFunction::Sub => {
            let limit = if ints[1] <= 0 {
                usize::MAX
            } else {
                ints[1] as usize
            };
            let mut out = String::with_capacity(subject.len());
            let mut last = 0;
            let mut matches = compiled.captures_iter(subject, python);
            let mut count = 0;
            while count < limit {
                let m = match matches.next_match() {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(error) => return Ok(fail(error)),
                };
                let (s, e) = m.get(0).expect("a match has a span");
                out.push_str(&subject[last..s]);
                if let Err(error) = guion_regex::expand_python(
                    &texts[2],
                    &m,
                    compiled.capture_names(),
                    subject,
                    &mut out,
                ) {
                    return Ok(Value::ResultErr(Box::new(regex_std_error(&RegexFailure {
                        code: "E_REGEX_TEMPLATE",
                        message: error.0,
                        position: 0,
                    }))));
                }
                last = e;
                count += 1;
            }
            out.push_str(&subject[last..]);
            text_value(&out)
        }
        RegexFunction::SplitLimit => {
            let limit = if ints[1] <= 0 {
                usize::MAX
            } else {
                ints[1] as usize
            };
            let mut pieces: Vec<&str> = Vec::new();
            let mut last = 0;
            let mut matches = compiled.captures_iter(subject, python);
            let mut count = 0;
            while count < limit {
                let m = match matches.next_match() {
                    Ok(Some(m)) => m,
                    Ok(None) => break,
                    Err(error) => return Ok(fail(error)),
                };
                let (s, e) = m.get(0).expect("a match has a span");
                pieces.push(&subject[last..s]);
                for group in 1..m.len() {
                    pieces.push(m.get(group).map_or("", |(a, b)| &subject[a..b]));
                }
                last = e;
                count += 1;
            }
            pieces.push(&subject[last..]);
            text_list(pieces)
        }
    };
    Ok(Value::ResultOk(Box::new(ok)))
}

/// Operand and result types of a crypto function; operands are listed in push order. A function
/// that can fail returns `Result[T, StdError]`, built by [`crypto_result`].
fn crypto_signature(function: CryptoFunction) -> (Vec<Type>, Type) {
    match function {
        CryptoFunction::Sha512 | CryptoFunction::Sha3_512 => (vec![Type::Bytes], Type::Bytes),
        CryptoFunction::RsaVerify => (
            vec![
                Type::Bytes,
                Type::Bytes,
                Type::Bytes,
                Type::Bytes,
                Type::Text,
            ],
            crypto_result_type(Type::Bool),
        ),
        CryptoFunction::EcdsaP256Verify => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bool),
        ),
        CryptoFunction::RsaSign => (
            vec![Type::Bytes, Type::Bytes, Type::Text],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::EcdsaP256Sign => (
            vec![Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::EcdsaP256PublicKey => (vec![Type::Bytes], crypto_result_type(Type::Bytes)),
        CryptoFunction::X509RsaPublicKey | CryptoFunction::RsaPublicKey => (
            vec![Type::Bytes],
            crypto_result_type(Type::List(Box::new(Type::Bytes))),
        ),
        CryptoFunction::Bls12381VerifyG1 => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bool),
        ),
        CryptoFunction::TlockEncrypt => (
            vec![
                Type::Int,
                Type::Bytes,
                Type::Bytes,
                Type::Bytes,
                Type::Bytes,
            ],
            crypto_result_type(Type::Text),
        ),
        CryptoFunction::TlockDecrypt => (
            vec![Type::Text, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::TlockRound => (vec![Type::Text], crypto_result_type(Type::Int)),
        CryptoFunction::DagCborEncode => (vec![Type::Json], crypto_result_type(Type::Bytes)),
        CryptoFunction::Seal => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::Open => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::DagCborDecode => (vec![Type::Bytes], crypto_result_type(Type::Json)),
        CryptoFunction::X25519PublicKey => (vec![Type::Bytes], crypto_result_type(Type::Bytes)),
        CryptoFunction::X25519 => (
            vec![Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::HkdfSha256 => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes, Type::Int],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::Argon2id => (
            vec![
                Type::Bytes,
                Type::Bytes,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
            ],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::TlockChainHash => (vec![Type::Text], crypto_result_type(Type::Bytes)),
        CryptoFunction::X509VerifyIssuedBy => (
            vec![Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bool),
        ),
        CryptoFunction::X509DnsNames => (
            vec![Type::Bytes],
            crypto_result_type(Type::List(Box::new(Type::Text))),
        ),
        CryptoFunction::X509Validity => (
            vec![Type::Bytes],
            crypto_result_type(Type::List(Box::new(Type::Int))),
        ),
        CryptoFunction::Ed25519PublicKey => (vec![Type::Bytes], crypto_result_type(Type::Bytes)),
        CryptoFunction::Ed25519Sign => (
            vec![Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::Ed25519Verify => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bool),
        ),
        CryptoFunction::TsaRequest => (
            vec![Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Bytes),
        ),
        CryptoFunction::TsaResponseToken => (vec![Type::Bytes], crypto_result_type(Type::Bytes)),
        CryptoFunction::TsaVerify => (
            vec![Type::Bytes, Type::Bytes, Type::Bytes, Type::Bytes],
            crypto_result_type(Type::Json),
        ),
        CryptoFunction::TsaCertificates => (
            vec![Type::Bytes],
            crypto_result_type(Type::List(Box::new(Type::Bytes))),
        ),
    }
}

/// `Result[ok, StdError]`, the result type of a fallible crypto function.
fn crypto_result_type(ok: Type) -> Type {
    Type::Result(Box::new(ok), Box::new(Type::Record("StdError".into())))
}

/// The Guion `StdError` value for a failed crypto function: the crate's `code` and `message`,
/// with no path, line or column.
fn crypto_error_value(error: guion_crypto::CryptoError) -> Value {
    Value::Record(
        "StdError".into(),
        Shared::new(vec![
            Value::Text(SharedText::from(error.code)),
            Value::Text(SharedText::from(error.message.as_str())),
            Value::Text(SharedText::from("")),
            Value::Int(BigInt::from_i64(0)),
            Value::Int(BigInt::from_i64(0)),
        ]),
    )
}

/// Wraps what a fallible crypto function returned as the Guion `Result` value.
fn crypto_result(outcome: Result<Value, guion_crypto::CryptoError>) -> Value {
    match outcome {
        Ok(value) => Value::ResultOk(Box::new(value)),
        Err(error) => Value::ResultErr(Box::new(crypto_error_value(error))),
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Runs a crypto function over its operands (in push order). A wrong operand type is a runtime
/// error; a failure of the function itself is a `Result` value, never a panic.
fn apply_crypto(
    function: CryptoFunction,
    mut operands: Vec<Value>,
) -> Result<Value, (&'static str, &'static str)> {
    const TYPE: (&str, &str) = (
        "R_TYPE_INVALID",
        "crypto function received an invalid operand",
    );
    match function {
        CryptoFunction::Sha512 | CryptoFunction::Sha3_512 => {
            let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let digest = match function {
                CryptoFunction::Sha512 => guion_crypto::sha512(&data),
                _ => guion_crypto::sha3_512(&data),
            };
            Ok(Value::Bytes(Shared::new(digest.to_vec())))
        }
        CryptoFunction::RsaSign
        | CryptoFunction::EcdsaP256Sign
        | CryptoFunction::RsaPublicKey
        | CryptoFunction::EcdsaP256PublicKey => Err((
            "R_HOST_UNSUPPORTED",
            "RSA and P-256 private keys are used by the host",
        )),
        CryptoFunction::RsaVerify => {
            let Value::Text(scheme) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(4);
            for _ in 0..4 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            // Popped in reverse: signature, message, exponent, modulus.
            let outcome = guion_crypto::RsaScheme::from_name(&scheme).and_then(|scheme| {
                guion_crypto::rsa_verify(&parts[3], &parts[2], &parts[1], &parts[0], scheme)
            });
            Ok(crypto_result(outcome.map(Value::Bool)))
        }
        CryptoFunction::EcdsaP256Verify => {
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(3);
            for _ in 0..3 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            Ok(crypto_result(
                guion_crypto::ecdsa_p256_verify(&parts[2], &parts[1], &parts[0]).map(Value::Bool),
            ))
        }
        CryptoFunction::Bls12381VerifyG1 => {
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(4);
            for _ in 0..4 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            Ok(crypto_result(
                guion_crypto::bls12381_verify_g1(&parts[3], &parts[2], &parts[1], &parts[0])
                    .map(Value::Bool),
            ))
        }
        CryptoFunction::TlockEncrypt => {
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(4);
            for _ in 0..4 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            let Value::Int(round) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            // Popped in reverse: randomness, plaintext, public key, chain hash.
            let outcome = u64::try_from(round.to_i64().unwrap_or(-1))
                .map_err(|_| {
                    guion_crypto::CryptoError::new(
                        "E_CRYPTO_INPUT",
                        "a round is a non-negative integer that fits 63 bits",
                    )
                })
                .and_then(|round| {
                    let randomness: [u8; 48] = parts[0].as_slice().try_into().map_err(|_| {
                        guion_crypto::CryptoError::new(
                            "E_CRYPTO_INPUT",
                            "timelock randomness is 48 bytes",
                        )
                    })?;
                    guion_crypto::tlock_encrypt(round, &parts[3], &parts[2], &parts[1], &randomness)
                });
            Ok(crypto_result(outcome.map(|armored| {
                Value::Text(SharedText::from(armored.as_str()))
            })))
        }
        CryptoFunction::TlockDecrypt => {
            let Value::Bytes(signature) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Text(armored) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::tlock_decrypt(&armored, &signature)
                    .map(|plain| Value::Bytes(Shared::new(plain))),
            ))
        }
        CryptoFunction::DagCborEncode => {
            let Value::Json(json) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::dagcbor_encode(&json.to_value())
                    .map(|bytes| Value::Bytes(Shared::new(bytes))),
            ))
        }
        CryptoFunction::Seal => {
            // Popped in reverse: associated data, plaintext, nonce, key.
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(4);
            for _ in 0..4 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            Ok(crypto_result(
                guion_crypto::seal(&parts[3], &parts[2], &parts[1], &parts[0])
                    .map(|sealed| Value::Bytes(Shared::new(sealed))),
            ))
        }
        CryptoFunction::Open => {
            // Popped in reverse: associated data, sealed value, key.
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(3);
            for _ in 0..3 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            Ok(crypto_result(
                guion_crypto::seal_open(&parts[2], &parts[1], &parts[0])
                    .map(|plain| Value::Bytes(Shared::new(plain))),
            ))
        }
        CryptoFunction::X25519PublicKey => {
            let Value::Bytes(seed) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::x25519_public_key(&seed)
                    .map(|key| Value::Bytes(Shared::new(key.to_vec()))),
            ))
        }
        CryptoFunction::X25519 => {
            // Popped in reverse: public key, seed.
            let Value::Bytes(public_key) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(seed) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::x25519(&seed, &public_key)
                    .map(|shared| Value::Bytes(Shared::new(shared.to_vec()))),
            ))
        }
        CryptoFunction::HkdfSha256 => {
            // Popped in reverse: length, info, salt, key material.
            let Value::Int(length) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(3);
            for _ in 0..3 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            // An Int beyond 64 bits is out of range; -1 is refused the same way.
            let length = length.to_i64().unwrap_or(-1);
            Ok(crypto_result(
                guion_crypto::hkdf_sha256(&parts[2], &parts[1], &parts[0], length)
                    .map(|okm| Value::Bytes(Shared::new(okm))),
            ))
        }
        CryptoFunction::Argon2id => {
            // Popped in reverse: length, lanes, passes, memory, salt, passphrase.
            let mut numbers = [0i64; 4];
            for slot in numbers.iter_mut() {
                let Value::Int(number) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                *slot = number.to_i64().unwrap_or(-1);
            }
            let [length, lanes, passes, memory] = numbers;
            let Value::Bytes(salt) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(passphrase) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::argon2id(&passphrase, &salt, memory, passes, lanes, length)
                    .map(|tag| Value::Bytes(Shared::new(tag))),
            ))
        }
        CryptoFunction::DagCborDecode => {
            let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::dagcbor_decode(&data)
                    .map(|value| Value::Json(SharedJson::from_value(value))),
            ))
        }
        CryptoFunction::TlockChainHash => {
            let Value::Text(armored) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::tlock_chain_hash(&armored)
                    .map(|hash| Value::Bytes(Shared::new(hash))),
            ))
        }
        CryptoFunction::X509VerifyIssuedBy => {
            // Popped in reverse: issuer, then certificate.
            let Value::Bytes(issuer) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(certificate) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::x509_verify_issued_by(&certificate, &issuer).map(Value::Bool),
            ))
        }
        CryptoFunction::X509DnsNames => {
            let Value::Bytes(der) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(guion_crypto::x509_dns_names(&der).map(
                |names| {
                    Value::List(Shared::new(
                        names
                            .iter()
                            .map(|name| Value::Text(SharedText::from(name.as_str())))
                            .collect(),
                    ))
                },
            )))
        }
        CryptoFunction::X509Validity => {
            let Value::Bytes(der) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(guion_crypto::x509_validity(&der).map(
                |[not_before, not_after]| {
                    Value::List(Shared::new(vec![
                        Value::Int(BigInt::from_i64(not_before)),
                        Value::Int(BigInt::from_i64(not_after)),
                    ]))
                },
            )))
        }
        CryptoFunction::Ed25519PublicKey => {
            let Value::Bytes(seed) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::ed25519_public_key(&seed)
                    .map(|key| Value::Bytes(key.to_vec().into())),
            ))
        }
        CryptoFunction::Ed25519Sign => {
            let Value::Bytes(message) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(seed) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::ed25519_sign(&seed, &message)
                    .map(|signature| Value::Bytes(signature.to_vec().into())),
            ))
        }
        CryptoFunction::Ed25519Verify => {
            let Value::Bytes(signature) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(message) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(public_key) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::ed25519_verify(&public_key, &message, &signature).map(Value::Bool),
            ))
        }
        CryptoFunction::TsaRequest => {
            let Value::Bytes(nonce) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            let Value::Bytes(digest) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::tsa_request(&digest, &nonce)
                    .map(|request| Value::Bytes(Shared::new(request))),
            ))
        }
        CryptoFunction::TsaResponseToken => {
            let Value::Bytes(response) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::tsa_response_token(&response)
                    .map(|token| Value::Bytes(Shared::new(token))),
            ))
        }
        CryptoFunction::TsaVerify => {
            // Popped in reverse: issuer, TSA certificate, digest, token.
            let mut parts: Vec<Shared<Vec<u8>>> = Vec::with_capacity(4);
            for _ in 0..4 {
                let Value::Bytes(data) = operands.pop().ok_or(TYPE)? else {
                    return Err(TYPE);
                };
                parts.push(data);
            }
            Ok(crypto_result(
                guion_crypto::tsa_verify(&parts[3], &parts[2], &parts[1], &parts[0]).map(
                    |verified| {
                        let json = match verified {
                            None => guion_json::Value::Null,
                            Some(token) => guion_json::json!({
                                "gen_time_ms": token.gen_time_ms,
                                "accuracy_ms": token.accuracy_ms,
                                "serial_hex": hex_lower(&token.serial),
                                "policy": token.policy,
                                "nonce_hex": hex_lower(&token.nonce),
                            }),
                        };
                        Value::Json(SharedJson::from_value(json))
                    },
                ),
            ))
        }
        CryptoFunction::TsaCertificates => {
            let Value::Bytes(token) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(guion_crypto::tsa_certificates(&token).map(
                |certificates| {
                    Value::List(Shared::new(
                        certificates
                            .into_iter()
                            .map(|der| Value::Bytes(Shared::new(der)))
                            .collect(),
                    ))
                },
            )))
        }
        CryptoFunction::TlockRound => {
            let Value::Text(armored) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(
                guion_crypto::tlock_round(&armored)
                    .map(|(round, _)| Value::Int(BigInt::from_u64(round))),
            ))
        }
        CryptoFunction::X509RsaPublicKey => {
            let Value::Bytes(der) = operands.pop().ok_or(TYPE)? else {
                return Err(TYPE);
            };
            Ok(crypto_result(guion_crypto::x509_rsa_public_key(&der).map(
                |(modulus, exponent)| {
                    Value::List(Shared::new(vec![
                        Value::Bytes(Shared::new(modulus)),
                        Value::Bytes(Shared::new(exponent)),
                    ]))
                },
            )))
        }
    }
}

/// Operand and result types of a codec function; operands are listed in push order.
#[doc(hidden)]
pub fn codec_signature(function: CodecFunction) -> (Vec<Type>, Type) {
    let option = |inner: Type| Type::Option(Box::new(inner));
    match function {
        CodecFunction::Base64Encode
        | CodecFunction::Base64UrlEncode
        | CodecFunction::HexEncode
        | CodecFunction::TextFromBytesLossy => (vec![Type::Bytes], Type::Text),
        CodecFunction::Base64Decode | CodecFunction::Base64UrlDecode | CodecFunction::HexDecode => {
            (vec![Type::Text], option(Type::Bytes))
        }
        CodecFunction::BytesToInts => (vec![Type::Bytes], Type::List(Box::new(Type::Int))),
        CodecFunction::BytesSlice => (vec![Type::Bytes, Type::Int, Type::Int], Type::Bytes),
        CodecFunction::TextFromBytes => (vec![Type::Bytes], option(Type::Text)),
        CodecFunction::PercentEncode => (vec![Type::Text], Type::Text),
        CodecFunction::PercentDecode => (vec![Type::Text], option(Type::Text)),
        CodecFunction::Sha1 | CodecFunction::Sha256 => (vec![Type::Bytes], Type::Bytes),
        CodecFunction::BytesXor => (vec![Type::Bytes, Type::Bytes], Type::Bytes),
        CodecFunction::IntAnd
        | CodecFunction::IntOr
        | CodecFunction::IntXor
        | CodecFunction::IntShiftLeft
        | CodecFunction::IntShiftRight
        | CodecFunction::IntToUnsigned
        | CodecFunction::IntToSigned => (vec![Type::Int, Type::Int], Type::Int),
        CodecFunction::IntNot | CodecFunction::IntBitLength | CodecFunction::IntBitCount => {
            (vec![Type::Int], Type::Int)
        }
        CodecFunction::IntShiftRightLogical
        | CodecFunction::IntRotateLeft
        | CodecFunction::IntRotateRight => (vec![Type::Int, Type::Int, Type::Int], Type::Int),
        CodecFunction::BytesAt => (vec![Type::Bytes, Type::Int], Type::Int),
        CodecFunction::BytesFind | CodecFunction::BytesFindLast | CodecFunction::BytesFindAny => {
            (vec![Type::Bytes, Type::Bytes, Type::Int], Type::Int)
        }
        CodecFunction::BytesCount => (vec![Type::Bytes, Type::Bytes], Type::Int),
    }
}

const BASE64_STANDARD: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64_encode(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let block = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(alphabet[(block >> 18) as usize & 63] as char);
        out.push(alphabet[(block >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            alphabet[(block >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            alphabet[block as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Strict decoding: the alphabet must match, the length must be a multiple of four, and padding
/// is required. Trailing bits of the final group are ignored, as in Python's `b64decode`.
fn base64_decode(text: &str, alphabet: &[u8; 64]) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut lookup = [255u8; 256];
    for (index, symbol) in alphabet.iter().enumerate() {
        lookup[usize::from(*symbol)] = index as u8;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let groups = bytes.len() / 4;
    for (group, chunk) in bytes.chunks(4).enumerate() {
        let last = group + 1 == groups;
        let padding = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && !last) {
            return None;
        }
        let mut block = 0u32;
        for byte in &chunk[..4 - padding] {
            let value = lookup[usize::from(*byte)];
            if value == 255 {
                return None;
            }
            block = (block << 6) | u32::from(value);
        }
        block <<= 6 * padding as u32;
        out.push((block >> 16) as u8);
        if padding < 2 {
            out.push((block >> 8) as u8);
        }
        if padding < 1 {
            out.push(block as u8);
        }
    }
    Some(out)
}

/// Standard base64 (RFC 4648, `+` and `/`, padded) of `bytes`.
pub fn base64_standard_encode(bytes: &[u8]) -> String {
    base64_encode(bytes, BASE64_STANDARD)
}

/// Standard base64 decoding with nothing forgiven: the text must be exactly what `base64_standard_encode`
/// writes for the bytes (the alphabet, the padding, and zero bits after the last byte). The browser VM's wire
/// format and the Python bridge use this; `std:encoding` keeps the more forgiving `base64_decode` above.
pub fn base64_standard_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = base64_decode(text, BASE64_STANDARD)?;
    (base64_encode(&bytes, BASE64_STANDARD) == text).then_some(bytes)
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    bytes
        .chunks(2)
        .map(|pair| Some(nibble(pair[0])? << 4 | nibble(pair[1])?))
        .collect()
}

/// RFC 3986 component encoding: everything except unreserved characters is percent-encoded.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 15)]));
        }
    }
    out
}

/// SHA-1 (RFC 3174). Offered for the WebSocket handshake and legacy interchange only.
const SHA256_ROUND_CONSTANTS: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 (FIPS 180-4) of a whole message held in memory.
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut words = [0u32; 64];
        for (index, chunk) in block.chunks(4).enumerate() {
            words[index] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let first = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(SHA256_ROUND_CONSTANTS[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut digest = [0u8; 32];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut words = [0u32; 80];
        for (index, chunk) in block.chunks(4).enumerate() {
            words[index] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (mix, constant) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut digest = [0u8; 20];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = bytes.get(index + 1..index + 3)?;
            let digits = std::str::from_utf8(pair).ok()?;
            out.push(
                u8::from_str_radix(digits, 16)
                    .ok()
                    .filter(|_| pair.iter().all(u8::is_ascii_hexdigit))?,
            );
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The byte searches `bytes_find`, `bytes_find_last`, `bytes_find_any` and `bytes_count`.
///
/// The rules, which follow `text_find` where it applies and Python's `bytes` methods otherwise:
/// * Positions are byte offsets. A miss is -1 (never an error).
/// * The position argument (`start` or `end`) must be 0 to `len(data)`, both ends allowed: a
///   negative or machine-oversized one is `R_INDEX_INVALID`, one past `len(data)` is
///   `R_INDEX_BOUNDS`. It is checked before anything else, so an empty needle or set does not
///   excuse a bad position.
/// * `bytes_find(data, needle, start)` is the first `i >= start` with `needle` at `data[i..]`. An
///   empty needle matches at `start` (so `start == len(data)` gives `len(data)`).
/// * `bytes_find_last(data, needle, end)` is the last `i` with `i + len(needle) <= end` and
///   `needle` at `data[i..]`: a match lies wholly before `end`. An empty needle matches at `end`.
/// * `bytes_find_any(data, set, start)` is the first `i >= start` whose byte occurs in `set`
///   (the bytes of `set` as a set; repeats do not matter). An empty `set` never matches: -1.
/// * `bytes_count(data, needle)` counts matches that do not overlap, scanning left to right. An
///   empty needle matches before every byte and at the end: `len(data) + 1`, as Python counts.
///
/// Each is one instruction: one unit of fuel, and no allocation (the result is an `Int`).
fn apply_bytes_search(
    function: CodecFunction,
    operands: &mut Vec<Value>,
) -> Result<Value, (&'static str, &'static str)> {
    const TYPE: (&str, &str) = (
        "R_TYPE_INVALID",
        "codec function received an invalid operand",
    );
    let position = |value: Value, data: &[u8]| -> Result<usize, (&'static str, &'static str)> {
        let Value::Int(at) = value else {
            return Err(TYPE);
        };
        let Some(at) = at.to_usize() else {
            return Err((
                "R_INDEX_INVALID",
                "a bytes search position must be a non-negative machine-sized integer",
            ));
        };
        if at > data.len() {
            return Err((
                "R_INDEX_BOUNDS",
                "a bytes search position is past the end of the bytes",
            ));
        }
        Ok(at)
    };
    let found = |at: Option<usize>| match at {
        Some(index) => Value::Int(BigInt::from_usize(index)),
        None => Value::Int(BigInt::from_i64(-1)),
    };
    if function == CodecFunction::BytesCount {
        let (Value::Bytes(needle), Value::Bytes(data)) =
            (operands.pop().ok_or(TYPE)?, operands.pop().ok_or(TYPE)?)
        else {
            return Err(TYPE);
        };
        return Ok(Value::Int(BigInt::from_usize(bytes_count(&data, &needle))));
    }
    let (at, Value::Bytes(needle), Value::Bytes(data)) = (
        operands.pop().ok_or(TYPE)?,
        operands.pop().ok_or(TYPE)?,
        operands.pop().ok_or(TYPE)?,
    ) else {
        return Err(TYPE);
    };
    let at = position(at, &data)?;
    Ok(found(match function {
        CodecFunction::BytesFind => {
            if needle.is_empty() {
                Some(at)
            } else {
                guion_bytes_search::Finder::new(&needle[..]).find_from(&data, at)
            }
        }
        CodecFunction::BytesFindLast => bytes_find_last(&data[..at], &needle),
        _ => bytes_find_any(&data[at..], &needle).map(|index| index + at),
    }))
}

/// The start of the last match of `needle` in `window`, found from the end by the rarest byte of
/// the needle; an empty needle matches at the end of the window.
fn bytes_find_last(window: &[u8], needle: &[u8]) -> Option<usize> {
    let size = needle.len();
    if size == 0 {
        return Some(window.len());
    }
    if size > window.len() {
        return None;
    }
    let (anchor, byte) = needle
        .iter()
        .copied()
        .enumerate()
        .min_by_key(|(_, byte)| guion_bytes_search::byte_rank(*byte))?;
    // A match starting at `start` has `byte` at `start + anchor`; it ends at or before the
    // window's end, so `start + anchor` is below `window.len() - (size - anchor) + 1`.
    let mut limit = window.len() - (size - anchor) + 1;
    // What the comparisons may cost in all before the linear search takes over, so that a needle
    // and data made to almost match everywhere cannot make one instruction quadratic.
    let mut budget = window.len().saturating_mul(2).saturating_add(256);
    loop {
        let start = guion_bytes_search::rfind_byte(byte, &window[anchor..limit])?;
        if &window[start..start + size] == needle {
            return Some(start);
        }
        limit = start + anchor;
        if limit <= anchor {
            return None;
        }
        match budget.checked_sub(size) {
            Some(left) => budget = left,
            // Every later start was looked at: a match left to find ends before `start + size`.
            None => return bytes_find_last_linear(&window[..start + size - 1], needle),
        }
    }
}

/// `bytes_find_last` in time linear in the window whatever the bytes are: Knuth, Morris and Pratt's
/// search, run from the end over the needle read backwards.
fn bytes_find_last_linear(window: &[u8], needle: &[u8]) -> Option<usize> {
    let size = needle.len();
    let back = |index: usize| needle[size - 1 - index];
    // borders[i]: the longest proper prefix of the reversed needle's first i + 1 bytes that also
    // ends them.
    let mut borders = vec![0usize; size];
    let mut matched = 0;
    for index in 1..size {
        while matched > 0 && back(index) != back(matched) {
            matched = borders[matched - 1];
        }
        if back(index) == back(matched) {
            matched += 1;
        }
        borders[index] = matched;
    }
    matched = 0;
    for (at, &byte) in window.iter().enumerate().rev() {
        while matched > 0 && byte != back(matched) {
            matched = borders[matched - 1];
        }
        if byte == back(matched) {
            matched += 1;
        }
        if matched == size {
            return Some(at);
        }
    }
    None
}

/// The first position in `window` of a byte that is in `set`.
fn bytes_find_any(window: &[u8], set: &[u8]) -> Option<usize> {
    match set {
        [] => None,
        [a] => guion_bytes_search::find_byte(*a, window),
        [a, b] => guion_bytes_search::find_byte2(*a, *b, window),
        [a, b, c] => guion_bytes_search::find_byte3(*a, *b, *c, window),
        _ => {
            let mut table = [false; 256];
            for byte in set {
                table[usize::from(*byte)] = true;
            }
            window.iter().position(|byte| table[usize::from(*byte)])
        }
    }
}

/// Matches of `needle` in `data` that do not overlap, from the left.
fn bytes_count(data: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return data.len() + 1;
    }
    if let [byte] = needle {
        return guion_bytes_search::count_byte(*byte, data);
    }
    let finder = guion_bytes_search::Finder::new(needle);
    let mut count = 0;
    let mut from = 0;
    while let Some(at) = finder.find_from(data, from) {
        count += 1;
        from = at + needle.len();
    }
    count
}

/// A `Codec` instruction over its operands (in push order), with its errors and charges. The
/// interpreter and machine code both run it.
#[doc(hidden)]
pub fn run_codec(
    function: CodecFunction,
    operands: Vec<Value>,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    if let (CodecFunction::BytesAt, [Value::Bytes(bytes), Value::Int(index)]) =
        (function, operands.as_slice())
    {
        if let Some(index) = index.to_usize().filter(|index| *index >= bytes.len()) {
            return Err(RuntimeError::new(
                "R_INDEX_BOUNDS",
                format!(
                    "bytes index {index} is out of range for length {}",
                    bytes.len()
                ),
                span,
            ));
        }
    }
    let value = apply_codec(function, operands)
        .map_err(|(code, message)| RuntimeError::new(code, message, span))?;
    if matches!(value, Value::Int(_)) {
        if let Some(error) = value_limit_error(&value, limits, span) {
            return Err(error);
        }
    }
    charge_allocation(budget, new_value_allocation(&value), span)?;
    Ok(value)
}

/// A regex operation, with its errors and charges, for both tiers.
#[doc(hidden)]
pub fn run_regex(
    function: RegexFunction,
    operands: Vec<Value>,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let value = apply_regex(function, operands)
        .map_err(|(code, message)| RuntimeError::new(code, message, span))?;
    charge_allocation(budget, new_value_allocation(&value), span)?;
    Ok(value)
}

/// `bytes_from_ints`, with its errors and charges, for both tiers.
#[doc(hidden)]
pub fn run_bytes_from_ints(
    values: Value,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let invalid =
        || RuntimeError::new("R_TYPE_INVALID", "bytes_from_ints requires List[Int]", span);
    let Value::List(values) = values else {
        return Err(invalid());
    };
    if values.len() > limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "bytes_from_ints exceeds the configured item limit",
            span,
        ));
    }
    if values.len() > 64 * 1024 * 1024 {
        return Err(RuntimeError::new(
            "R_ALLOCATION_LIMIT",
            "byte value exceeds the 64 MiB limit",
            span,
        ));
    }
    let mut bytes = Vec::with_capacity(values.len());
    for value in values.iter() {
        let Value::Int(value) = value else {
            return Err(invalid());
        };
        let Some(byte) = value.to_usize().filter(|byte| *byte <= 255) else {
            return Err(RuntimeError::new(
                "R_BYTE_RANGE",
                "bytes_from_ints items must be between 0 and 255",
                span,
            ));
        };
        bytes.push(byte as u8);
    }
    charge_allocation(budget, bytes.capacity(), span)?;
    Ok(Value::Bytes(Shared::new(bytes)))
}

/// `bytes_join`, with its errors and charges, for both tiers.
#[doc(hidden)]
pub fn run_bytes_join(
    values: Value,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let invalid = || RuntimeError::new("R_TYPE_INVALID", "bytes_join requires List[Bytes]", span);
    let Value::List(values) = values else {
        return Err(invalid());
    };
    if values.len() > limits.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "bytes_join exceeds the configured item limit",
            span,
        ));
    }
    let mut total = 0usize;
    for value in values.iter() {
        let Value::Bytes(bytes) = value else {
            return Err(invalid());
        };
        total = total.checked_add(bytes.len()).ok_or_else(|| {
            RuntimeError::new(
                "R_ALLOCATION_LIMIT",
                "joined byte value length overflow",
                span,
            )
        })?;
        if total > 64 * 1024 * 1024 {
            return Err(RuntimeError::new(
                "R_ALLOCATION_LIMIT",
                "joined byte value exceeds the 64 MiB limit",
                span,
            ));
        }
    }
    charge_allocation(budget, total, span)?;
    let mut bytes = Vec::with_capacity(total);
    for value in values.iter() {
        if let Value::Bytes(part) = value {
            bytes.extend_from_slice(part);
        }
    }
    Ok(Value::Bytes(Shared::new(bytes)))
}

/// `bytes_from_text`, with its errors and charges, for both tiers.
#[doc(hidden)]
pub fn run_bytes_from_text(
    text: Value,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Text(text) = text else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "bytes_from_text requires Text",
            span,
        ));
    };
    if text.len() > 64 * 1024 * 1024 {
        return Err(RuntimeError::new(
            "R_ALLOCATION_LIMIT",
            "byte value exceeds the 64 MiB limit",
            span,
        ));
    }
    charge_allocation(budget, text.len(), span)?;
    Ok(Value::Bytes(Shared::new(text.as_bytes().to_vec())))
}

fn apply_codec(
    function: CodecFunction,
    mut operands: Vec<Value>,
) -> Result<Value, (&'static str, &'static str)> {
    const TYPE: (&str, &str) = (
        "R_TYPE_INVALID",
        "codec function received an invalid operand",
    );
    let text_value = |text: &str| Value::Text(SharedText::from(text));
    let option_of = |value: Option<Value>| match value {
        Some(value) => Value::OptionSome(Box::new(value)),
        None => Value::OptionNone,
    };
    if function == CodecFunction::BytesAt {
        let (Value::Int(index), Value::Bytes(bytes)) =
            (operands.pop().ok_or(TYPE)?, operands.pop().ok_or(TYPE)?)
        else {
            return Err(TYPE);
        };
        let Some(index) = index.to_usize() else {
            return Err((
                "R_INDEX_INVALID",
                "bytes index must be a non-negative machine-sized integer",
            ));
        };
        return match bytes.get(index) {
            Some(byte) => Ok(Value::Int(BigInt::from_i64(i64::from(*byte)))),
            None => Err((
                "R_INDEX_BOUNDS",
                "bytes index is out of range: it must be 0 to len(bytes) - 1",
            )),
        };
    }
    if matches!(
        function,
        CodecFunction::BytesFind
            | CodecFunction::BytesFindLast
            | CodecFunction::BytesFindAny
            | CodecFunction::BytesCount
    ) {
        return apply_bytes_search(function, &mut operands);
    }
    if function == CodecFunction::BytesSlice {
        let (Value::Int(end), Value::Int(start), Value::Bytes(bytes)) = (
            operands.pop().ok_or(TYPE)?,
            operands.pop().ok_or(TYPE)?,
            operands.pop().ok_or(TYPE)?,
        ) else {
            return Err(TYPE);
        };
        let bounds = (start.to_usize(), end.to_usize());
        return match bounds {
            (Some(start), Some(end)) if start <= end && end <= bytes.len() => {
                Ok(Value::Bytes(Shared::new(bytes[start..end].to_vec())))
            }
            _ => Err((
                "R_INDEX_BOUNDS",
                "bytes_slice requires 0 <= start <= end <= len(bytes)",
            )),
        };
    }
    if intbits::is_bit_function(function) {
        let mut values = Vec::with_capacity(function.arity());
        for _ in 0..function.arity() {
            match operands.pop().ok_or(TYPE)? {
                Value::Int(value) => values.push(value),
                _ => return Err(TYPE),
            }
        }
        values.reverse();
        let refs: Vec<&BigInt> = values.iter().collect();
        return intbits::apply(function, &refs).map(Value::Int);
    }
    if function == CodecFunction::BytesXor {
        let (Value::Bytes(key), Value::Bytes(data)) =
            (operands.pop().ok_or(TYPE)?, operands.pop().ok_or(TYPE)?)
        else {
            return Err(TYPE);
        };
        if key.is_empty() {
            return Err(("R_INDEX_BOUNDS", "bytes_xor requires a non-empty key"));
        }
        let mixed = data
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ key[index % key.len()])
            .collect();
        return Ok(Value::Bytes(Shared::new(mixed)));
    }
    let operand = operands.pop().ok_or(TYPE)?;
    match (function, operand) {
        (CodecFunction::Base64Encode, Value::Bytes(bytes)) => {
            Ok(text_value(&base64_encode(&bytes, BASE64_STANDARD)))
        }
        (CodecFunction::Base64UrlEncode, Value::Bytes(bytes)) => {
            Ok(text_value(&base64_encode(&bytes, BASE64_URL)))
        }
        (CodecFunction::HexEncode, Value::Bytes(bytes)) => {
            let mut out = String::with_capacity(bytes.len() * 2);
            for byte in bytes.iter() {
                out.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
                out.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
            }
            Ok(text_value(&out))
        }
        (CodecFunction::Base64Decode, Value::Text(text)) => Ok(option_of(
            base64_decode(&text, BASE64_STANDARD).map(|bytes| Value::Bytes(Shared::new(bytes))),
        )),
        (CodecFunction::Base64UrlDecode, Value::Text(text)) => Ok(option_of(
            base64_decode(&text, BASE64_URL).map(|bytes| Value::Bytes(Shared::new(bytes))),
        )),
        (CodecFunction::HexDecode, Value::Text(text)) => Ok(option_of(
            hex_decode(&text).map(|bytes| Value::Bytes(Shared::new(bytes))),
        )),
        (CodecFunction::BytesToInts, Value::Bytes(bytes)) => Ok(Value::List(Shared::new(
            bytes
                .iter()
                .map(|byte| Value::Int(BigInt::from_i64(i64::from(*byte))))
                .collect(),
        ))),
        (CodecFunction::TextFromBytes, Value::Bytes(bytes)) => {
            Ok(option_of(std::str::from_utf8(&bytes).ok().map(text_value)))
        }
        (CodecFunction::TextFromBytesLossy, Value::Bytes(bytes)) => {
            Ok(text_value(&String::from_utf8_lossy(&bytes)))
        }
        (CodecFunction::Sha1, Value::Bytes(bytes)) => {
            Ok(Value::Bytes(Shared::new(sha1(&bytes).to_vec())))
        }
        (CodecFunction::Sha256, Value::Bytes(bytes)) => {
            Ok(Value::Bytes(Shared::new(sha256(&bytes).to_vec())))
        }
        (CodecFunction::PercentEncode, Value::Text(text)) => Ok(text_value(&percent_encode(&text))),
        (CodecFunction::PercentDecode, Value::Text(text)) => Ok(option_of(
            percent_decode(&text).map(|decoded| text_value(&decoded)),
        )),
        _ => Err(TYPE),
    }
}

#[cfg(test)]
mod tests {
    fn naive_find(data: &[u8], needle: &[u8], start: usize) -> Option<usize> {
        (start..=data.len().saturating_sub(needle.len()))
            .find(|at| at + needle.len() <= data.len() && &data[*at..*at + needle.len()] == needle)
    }

    #[test]
    fn byte_searches_agree_with_the_obvious_ones() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |limit: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % limit
        };
        for _ in 0..20_000 {
            let alphabet = 1 + next(4);
            let data: Vec<u8> = (0..next(40)).map(|_| b'a' + next(alphabet) as u8).collect();
            let needle: Vec<u8> = (0..next(5)).map(|_| b'a' + next(alphabet) as u8).collect();
            let set: Vec<u8> = (0..next(7)).map(|_| b'a' + next(5) as u8).collect();
            let at = next(data.len() as u64 + 1) as usize;
            // find
            let expect = if needle.is_empty() {
                Some(at)
            } else {
                naive_find(&data, &needle, at)
            };
            let got = if needle.is_empty() {
                Some(at)
            } else {
                guion_bytes_search::Finder::new(&needle[..]).find_from(&data, at)
            };
            assert_eq!(got, expect, "find {data:?} {needle:?} {at}");
            // find_last: last i with i + n <= at
            let expect = if needle.is_empty() {
                Some(at)
            } else {
                (0..=at.saturating_sub(needle.len()))
                    .rev()
                    .find(|i| i + needle.len() <= at && data[*i..*i + needle.len()] == needle[..])
            };
            assert_eq!(
                bytes_find_last(&data[..at], &needle),
                expect,
                "find_last {data:?} {needle:?} {at}"
            );
            if !needle.is_empty() {
                assert_eq!(
                    bytes_find_last_linear(&data[..at], &needle),
                    expect,
                    "find_last_linear {data:?} {needle:?} {at}"
                );
            }
            // find_any
            let expect = (at..data.len()).find(|i| set.contains(&data[*i]));
            assert_eq!(
                bytes_find_any(&data[at..], &set).map(|index| index + at),
                expect,
                "find_any {data:?} {set:?} {at}"
            );
            // count
            let expect = if needle.is_empty() {
                data.len() + 1
            } else {
                let mut count = 0;
                let mut from = 0;
                while let Some(found) = naive_find(&data, &needle, from) {
                    count += 1;
                    from = found + needle.len();
                }
                count
            };
            assert_eq!(
                bytes_count(&data, &needle),
                expect,
                "count {data:?} {needle:?}"
            );
        }
    }

    #[test]
    fn the_last_match_is_found_in_linear_time_over_near_matches() {
        // Compared one by one these are up to 2^21 starts times 2^16 bytes, minutes of work; in
        // linear time they are milliseconds.
        let mut data = vec![b'a'; 1 << 20];
        for needle in [vec![b'a'; 1 << 19], {
            let mut other = vec![b'a'; 1 << 19];
            other[1 << 18] = b'b';
            other
        }] {
            data.fill(b'a');
            data[100..100 + needle.len()].copy_from_slice(&needle);
            data[100 + needle.len()..].fill(b'a');
            let expect = if needle.contains(&b'b') {
                100
            } else {
                data.len() - needle.len()
            };
            assert_eq!(bytes_find_last(&data, &needle), Some(expect));
        }
        // A long needle of one byte but its first, over data of that byte with a match at the start.
        let mut needle = vec![b'e'; 4096];
        needle[0] = b't';
        let mut data = vec![b'e'; 1 << 22];
        data[..4096].copy_from_slice(&needle);
        assert_eq!(bytes_find_last(&data, &needle), Some(0));
        // The anchor byte everywhere, the mismatch at the needle's far end.
        let needle: Vec<u8> = std::iter::once(b'b').chain(vec![b'a'; 65_535]).collect();
        let data = vec![b'a'; 1 << 22];
        assert_eq!(bytes_find_last(&data, &needle), None);
        let needle: Vec<u8> = std::iter::repeat_n(*b"zq", 32_768).flatten().collect();
        let mut data: Vec<u8> = std::iter::repeat_n(*b"zq", 1 << 21).flatten().collect();
        for at in (0..data.len()).step_by(65_536) {
            data[at] = b'x';
        }
        assert_eq!(bytes_find_last(&data, &needle), None);
    }

    #[test]
    fn byte_search_positions_are_checked_before_the_needle() {
        let data = || Value::Bytes(Shared::new(b"abc".to_vec()));
        let empty = || Value::Bytes(Shared::new(Vec::new()));
        let run = |function, needle: Value, at: i64| {
            apply_codec(
                function,
                vec![data(), needle, Value::Int(BigInt::from_i64(at))],
            )
        };
        for function in [
            CodecFunction::BytesFind,
            CodecFunction::BytesFindLast,
            CodecFunction::BytesFindAny,
        ] {
            assert_eq!(run(function, empty(), -1).unwrap_err().0, "R_INDEX_INVALID");
            assert_eq!(run(function, empty(), 4).unwrap_err().0, "R_INDEX_BOUNDS");
            assert!(run(function, empty(), 3).is_ok());
            assert!(run(function, empty(), 0).is_ok());
        }
        let value = |function, needle, at| match run(function, needle, at).unwrap() {
            Value::Int(found) => found.to_i64().unwrap(),
            _ => panic!("not an Int"),
        };
        let bytes = |text: &[u8]| Value::Bytes(Shared::new(text.to_vec()));
        assert_eq!(value(CodecFunction::BytesFind, empty(), 2), 2);
        assert_eq!(value(CodecFunction::BytesFind, empty(), 3), 3);
        assert_eq!(value(CodecFunction::BytesFindLast, empty(), 2), 2);
        assert_eq!(value(CodecFunction::BytesFindAny, empty(), 0), -1);
        assert_eq!(value(CodecFunction::BytesFind, bytes(b"c"), 3), -1);
        assert_eq!(value(CodecFunction::BytesFindLast, bytes(b"bc"), 2), -1);
        assert_eq!(value(CodecFunction::BytesFindLast, bytes(b"bc"), 3), 1);
    }

    use super::*;
    use guion_model::{Function, Instruction};

    #[test]
    fn text_search_helpers_match_the_standard_library() {
        let cases = [
            ("a,b,,c", ","),
            ("aaaa", "aa"),
            ("aaa", "aa"),
            ("α::🙂::", "::"),
            ("café|é|", "é"),
            ("no match", "xyz"),
            ("", ","),
            ("{{x}}{{x}}", "{{x}}"),
        ];
        for (text, needle) in cases {
            let offsets = text_match_offsets(text, needle, usize::MAX).unwrap();
            let fields: Vec<String> = text_split_at(text, &offsets, needle.len())
                .into_iter()
                .map(|value| match value {
                    Value::Text(field) => field.to_string(),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(fields, text.split(needle).collect::<Vec<_>>(), "{text:?}");
            let count = text_match_count(text, needle);
            assert_eq!(count, text.matches(needle).count(), "{text:?}");
            let total = text.len() - count * needle.len() + count * 2;
            assert_eq!(
                &*text_replace_all(text, needle, "§", total),
                text.replace(needle, "§"),
                "{text:?}"
            );
        }
        assert_eq!(text_match_offsets("a,b,c", ",", 1), None);
        assert_eq!(text_match_offsets("a,b,c", ",", 2), Some(vec![1, 3]));
        let long: SharedText = SharedText::from("é".repeat(5000) + "tea" + &"x".repeat(10) + "tea");
        assert_eq!(text_find_scalar(&long, "tea", 0), Some(Some(5000)));
        assert_eq!(text_find_scalar(&long, "tea", 5001), Some(Some(5013)));
        assert_eq!(text_find_scalar(&long, "x", 5001), Some(Some(5003)));
        assert_eq!(text_find_scalar(&long, "zz", 0), Some(None));
    }

    #[test]
    fn instruction_fuel_refunds_unused_reservation_and_keeps_exact_exhaustion() {
        let budget = Budget::new(5, usize::MAX, CancellationToken::new(), None);
        let mut fuel = InstructionFuel::new(&budget);

        assert!(fuel.consume());
        assert!(fuel.consume());
        assert_eq!(budget.remaining.load(Ordering::Relaxed), 0);
        fuel.flush();
        assert_eq!(budget.remaining.load(Ordering::Relaxed), 3);

        assert!(fuel.consume());
        assert!(fuel.consume());
        assert!(fuel.consume());
        assert!(!fuel.consume());
        drop(fuel);
        assert_eq!(budget.remaining.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn allocation_pool_charges_the_same_whether_or_not_it_is_shared() {
        let pool = Arc::new(AllocationPool::new(100));
        assert!(pool.take(60, 0));
        assert!(!pool.take(41, 0));
        assert!(!pool.take(31, 10));
        pool.give_back(20);
        assert_eq!(pool.remaining(), 60);

        pool.begin_sharing();
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let pool = Arc::clone(&pool);
                std::thread::spawn(move || (0..20).filter(|_| pool.take(1, 0)).count())
            })
            .collect();
        let taken: usize = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum();
        pool.end_sharing();
        assert_eq!(taken, 60);
        assert_eq!(pool.remaining(), 0);
        assert!(!pool.take(1, 0));
    }

    /// While machine code runs, part of the allowance is set aside. Every reading of the
    /// allowance counts it, a charge past what is left out takes from it, and leaving machine
    /// code puts it back.
    #[test]
    fn an_allowance_set_aside_is_still_the_pools() {
        let pool = AllocationPool::new(1_000);
        assert!(pool.take(100, 0));
        // As where a probe is registered: 50 bytes may be charged before a comparison.
        pool.unchecked.store(50, Ordering::Relaxed);
        assert!(!pool.measure(true));
        assert_eq!(pool.parked.load(Ordering::Relaxed), 850);
        assert_eq!(pool.remaining(), 900);
        assert_eq!(pool.low_water(), 900);
        assert!(pool.take(20, 0));
        assert_eq!(pool.remaining(), 880);
        pool.give_back(5);
        assert_eq!(pool.remaining(), 885);
        assert_eq!(pool.low_water(), 880);
        // Leaving machine code keeps what was left to charge before the comparison.
        assert!(pool.measure(false));
        assert_eq!(pool.parked.load(Ordering::Relaxed), 0);
        assert_eq!(pool.unchecked.load(Ordering::Relaxed), 35);
        assert_eq!(pool.remaining(), 885);
        assert!(pool.take(300, 0));
        assert_eq!(pool.low_water(), 585);
        // The interpreter's charges in between did not count toward it.
        pool.measure(true);
        assert_eq!(pool.parked.load(Ordering::Relaxed), 550);
        // A parallel call's charges come out of the part set aside too.
        pool.commit_parallel(585, 100, 150, false);
        assert_eq!(pool.remaining(), 485);
        assert_eq!(pool.low_water(), 435);
        // No probe is registered here, so the charge that runs the part out finds nothing to
        // compare with and takes from the whole allowance.
        assert!(pool.take(400, 0));
        assert_eq!(pool.remaining(), 85);
        assert_eq!(pool.parked.load(Ordering::Relaxed), 0);
        assert!(!pool.take(86, 0));
        assert!(pool.take(85, 0));
        assert_eq!(pool.low_water(), 0);
        pool.measure(false);
        // Nothing stays set aside while worker threads share the pool.
        pool.give_back(500);
        pool.unchecked.store(50, Ordering::Relaxed);
        pool.measure(true);
        assert_eq!(pool.parked.load(Ordering::Relaxed), 450);
        pool.begin_sharing();
        assert_eq!(pool.parked.load(Ordering::Relaxed), 0);
        assert!(pool.take(450, 0));
        pool.end_sharing();
        assert_eq!(pool.remaining(), 50);
        pool.measure(false);
        assert_eq!(pool.remaining(), 50);
    }

    #[test]
    fn a_charge_tally_counts_this_threads_charges_not_the_pools_difference() {
        let budget = Arc::new(Budget::new(10, 10_000, CancellationToken::new(), None));
        budget.allocation.begin_sharing();
        let tally = budget.begin_tally();
        assert!(budget.allocate(100));
        assert!(budget.allocate(50));
        budget.refund_allocation(30);
        // Another thread charging the same pool while the tally runs is not counted.
        let other = {
            let budget = Arc::clone(&budget);
            std::thread::spawn(move || {
                for _ in 0..200 {
                    assert!(budget.allocate(7));
                }
            })
        };
        other.join().unwrap();
        assert_eq!(tally.charged(), 120);
        assert_eq!(budget.allocation.remaining(), 10_000 - 120 - 1_400);
        // A tally started inside another counts its own span.
        let inner = budget.begin_tally();
        assert!(budget.allocate(9));
        assert_eq!(inner.charged(), 9);
        drop(inner);
        assert_eq!(tally.charged(), 129);
        drop(tally);
        budget.allocation.end_sharing();
        // With no tally running nothing is counted, and a new one starts from zero.
        assert!(budget.allocate(5));
        let fresh = budget.begin_tally();
        assert_eq!(fresh.charged(), 0);
    }

    #[test]
    fn parallel_worker_instruction_fuel_is_taken_in_blocks_and_handed_back() {
        let parent = Budget::new(10, usize::MAX, CancellationToken::new(), None);
        let worker = Budget {
            remaining: CachePadded::new(AtomicU64::new(3)),
            instruction_limit: parent.instruction_limit,
            allocation: parent.allocation.clone(),
            allocation_floor: 0,
            cancellation: parent.cancellation.clone(),
            local_cancellation: Some(Arc::new(AtomicBool::new(false))),
            runtime_profile: None,
        };
        {
            let mut fuel = InstructionFuel::new(&worker);

            // The worker takes what is there (up to a block) in one step and spends it locally.
            assert!(fuel.consume());
            assert_eq!(worker.remaining.load(Ordering::Relaxed), 0);
            assert!(fuel.consume());
            assert!(fuel.consume());
            assert!(!fuel.consume(), "the shared budget held three instructions");
        }
        // A worker that stops early gives back what it did not use.
        worker.remaining.store(10, Ordering::Relaxed);
        {
            let mut fuel = InstructionFuel::new(&worker);
            assert!(fuel.consume());
        }
        assert_eq!(worker.remaining.load(Ordering::Relaxed), 9);
    }

    #[test]
    fn vm_profile_sampling_is_deterministic_without_a_fixed_frame_stride() {
        let collect_samples = || {
            let profile = RuntimeProfileCounters::default();
            (0..65_536)
                .filter(|_| profile.should_sample_vm_frame())
                .collect::<Vec<_>>()
        };

        let first = collect_samples();
        let second = collect_samples();
        assert_eq!(first, second);
        assert_eq!(first.first(), Some(&0));
        assert!((40..=88).contains(&first.len()));
        assert!(
            first.iter().any(|frame| frame % 1024 != 0),
            "sampling should not lock onto the same fixed frame stride"
        );
    }

    #[test]
    fn vm_dispatch_profiles_exact_const_and_return_instructions() {
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "dispatch-clone-test.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Const(Value::Int(BigInt::one())),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        });
        let profile = Arc::new(RuntimeProfileCounters::default());
        let mut host = PortableHost::new(Arc::clone(&artifact), VmLimits::default());
        let budget = Arc::new(Budget::new(
            10,
            VmLimits::default().allocation_limit_bytes,
            CancellationToken::new(),
            Some(Arc::clone(&profile)),
        ));

        let value = run_frames(
            &mut host,
            new_vm_frame(&artifact, 0, vec![], 0, None),
            budget,
        )
        .expect("tiny verified program returns normally");

        assert_eq!(value, Value::Int(BigInt::one()));
        assert_eq!(
            profile.vm_interpreter_instructions.load(Ordering::Relaxed),
            2
        );
        let opcodes = profile
            .opcode_executions
            .lock()
            .expect("profile opcode lock is not poisoned");
        assert_eq!(opcodes.get("Const"), Some(&1));
        assert_eq!(opcodes.get("Return"), Some(&1));
    }

    #[test]
    fn vm_frame_reuses_the_call_argument_buffer_for_locals() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "frame-buffer-test.gu".into(),
            sources: vec![],
            entry: "callee".into(),
            functions: vec![Function {
                name: "callee".into(),
                parameters: vec![Type::Int, Type::Text],
                result: Type::Unit,
                local_count: 2,
                code: vec![],
            }],
            externals: vec![],
            records: vec![],
        };
        let mut args = Vec::with_capacity(8);
        args.push(Value::Int(BigInt::one()));
        args.push(Value::Text(SharedText::from("kept")));

        let frame = new_vm_frame(&artifact, 0, args, 1, None);

        assert_eq!(frame.locals[0], Value::Int(BigInt::one()));
        assert_eq!(frame.locals[1], Value::Text(SharedText::from("kept")));
        assert!(frame.locals.capacity() >= 8);
    }

    #[test]
    fn text_collapse_single_operation_wrapper_is_forwardable() {
        let function = Function {
            name: "unicode_collapse_whitespace".into(),
            parameters: vec![Type::Text],
            result: Type::Text,
            local_count: 1,
            code: vec![
                Instruction {
                    op: Op::Load(0),
                    span: Span::default(),
                },
                Instruction {
                    op: Op::TextCollapseWhitespace,
                    span: Span::default(),
                },
                Instruction {
                    op: Op::Return,
                    span: Span::default(),
                },
            ],
        };

        assert!(fast_host_forwarder(&function).is_some());
    }

    #[test]
    fn fast_host_forwarder_uses_caller_arguments_without_duplicate_stack_values() {
        let function = Function {
            name: "collapse".into(),
            parameters: vec![Type::Text],
            result: Type::Text,
            local_count: 1,
            code: vec![
                Instruction {
                    op: Op::Load(0),
                    span: Span::default(),
                },
                Instruction {
                    op: Op::TextCollapseWhitespace,
                    span: Span::default(),
                },
                Instruction {
                    op: Op::Return,
                    span: Span::default(),
                },
            ],
        };
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "forwarder-test.gu".into(),
            sources: vec![],
            entry: "collapse".into(),
            functions: vec![function],
            externals: vec![],
            records: vec![],
        });
        let function = &artifact.functions[0];
        let forwarder = fast_host_forwarder(function).expect("one-op wrapper is forwardable");
        let mut host = ForwarderTestHost {
            artifact: Arc::clone(&artifact),
            observed_stack_len: None,
        };
        let mut stack = vec![Value::Bool(true), Value::Text(SharedText::from("example"))];
        let mut locals = Vec::new();
        let budget = Arc::new(Budget::new(3, 1024, CancellationToken::new(), None));
        let mut instruction_fuel = InstructionFuel::new(&budget);

        let result = execute_fast_host_forwarder::<false, _>(FastHostForwarderExecution {
            host: &mut host,
            artifact: &artifact,
            target: 0,
            forwarder,
            stack: &mut stack,
            locals: &mut locals,
            budget: &budget,
            instruction_fuel: &mut instruction_fuel,
            depth: 1,
        })
        .expect("forwarder returns its host operation result");

        assert_eq!(host.observed_stack_len, Some(2));
        assert_eq!(stack, vec![Value::Bool(true)]);
        assert_eq!(result, Value::Text(SharedText::from("example")));
        drop(instruction_fuel);
        assert_eq!(budget.remaining.load(Ordering::Relaxed), 0);
    }

    struct ForwarderTestHost {
        artifact: Arc<Artifact>,
        observed_stack_len: Option<usize>,
    }

    impl VmHost for ForwarderTestHost {
        fn artifact(&self) -> &Arc<Artifact> {
            &self.artifact
        }

        fn limits(&self) -> VmLimits {
            VmLimits::default()
        }

        fn program_output_bytes(&self) -> usize {
            0
        }

        fn write_program_output(
            &mut self,
            _stream: OutputStream,
            _text: &str,
            _span: Span,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn start_frame(
            &mut self,
            _index: usize,
            _args: Vec<Value>,
            _depth: usize,
            _budget: &Arc<Budget>,
            _call_site: Option<Span>,
        ) -> Result<FrameStart, RuntimeError> {
            unreachable!("the forwarder test does not call another function")
        }

        fn host_op(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
            self.observed_stack_len = Some(context.stack.len());
            let value = context.stack.pop().expect("wrapper input is on the stack");
            context.stack.push(value);
            Ok(())
        }
    }

    struct RegisterTestHost {
        artifact: Arc<Artifact>,
        registers: Option<Arc<RegisterPrograms>>,
    }

    impl VmHost for RegisterTestHost {
        fn artifact(&self) -> &Arc<Artifact> {
            &self.artifact
        }

        fn register_programs(&self) -> Option<Arc<RegisterPrograms>> {
            self.registers.clone()
        }

        fn limits(&self) -> VmLimits {
            VmLimits::default()
        }

        fn program_output_bytes(&self) -> usize {
            0
        }

        fn write_program_output(
            &mut self,
            _stream: OutputStream,
            _text: &str,
            _span: Span,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn start_frame(
            &mut self,
            _index: usize,
            _args: Vec<Value>,
            _depth: usize,
            _budget: &Arc<Budget>,
            _call_site: Option<Span>,
        ) -> Result<FrameStart, RuntimeError> {
            unreachable!("the fusion test does not call another function")
        }

        fn host_op(&mut self, _context: HostOpContext<'_>) -> Result<(), RuntimeError> {
            unreachable!("the fusion test uses no host operations")
        }
    }

    fn register_test_artifact() -> Arc<Artifact> {
        let ops = vec![
            Op::Const(Value::Int(BigInt::from_i64(7))),
            Op::MakeOk,
            Op::Store(1),
            // probe branch with Not, taken: Ok -> IsOk true -> Not false -> jump
            Op::Load(1),
            Op::IsOk,
            Op::Not,
            Op::JumpIfFalse(9),
            Op::Const(Value::Int(BigInt::from_i64(-1))),
            Op::Store(2),
            // probe branch, not taken
            Op::Load(1),
            Op::IsOk,
            Op::JumpIfFalse(16),
            // unwrap-store
            Op::Load(1),
            Op::Unwrap,
            Op::Store(3),
            Op::Jump(16),
            // Not;JumpIfFalse with a Bool already on the stack
            Op::Const(Value::Bool(true)),
            Op::Not,
            Op::JumpIfFalse(21),
            Op::Const(Value::Int(BigInt::from_i64(-2))),
            Op::Store(2),
            Op::Load(3),
            Op::Return,
        ];
        let code = ops
            .into_iter()
            .enumerate()
            .map(|(index, op)| Instruction {
                op,
                span: Span {
                    source_id: 0,
                    start: index,
                    end: index + 1,
                    line: index + 1,
                    column: 1,
                },
            })
            .collect();
        Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "register-test.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![guion_model::Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 4,
                code,
            }],
            externals: vec![],
            records: vec![],
        })
    }

    /// A `Load` is left out of the charges only for a local whose every `Load` gives a value
    /// that is copied for nothing: the `Int` locals are, the `Option` local is not, and a local
    /// that is never loaded stays charged.
    #[test]
    fn only_locals_of_values_copied_for_nothing_are_left_uncharged() {
        let mut artifact = Artifact::clone(&register_test_artifact());
        let ops = vec![
            Op::Load(0),
            Op::Store(2),
            Op::Load(1),
            Op::IsSome,
            Op::JumpIfFalse(7),
            Op::Load(2),
            Op::Return,
            Op::Load(0),
            Op::Return,
        ];
        let function = &mut artifact.functions[0];
        function.parameters = vec![Type::Int, Type::Option(Box::new(Type::Int))];
        function.code = ops
            .into_iter()
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .collect();
        let free = verify::locals_copied_without_charge(&artifact.functions[0], &artifact);
        assert_eq!(free, [true, false, true, false]);
    }

    #[test]
    fn register_form_matches_plain_execution_at_every_instruction_limit() {
        let artifact = register_test_artifact();
        let tables = Arc::new(build_register_programs(&artifact));
        assert!(
            tables
                .get(0, &artifact)
                .unwrap()
                .covers_instruction_ranges(),
            "the test program must contain register instructions"
        );
        let run = |registers: Option<Arc<RegisterPrograms>>, limit: u64| {
            let mut host = RegisterTestHost {
                artifact: Arc::clone(&artifact),
                registers,
            };
            let budget = Arc::new(Budget::new(limit, 1 << 20, CancellationToken::new(), None));
            let frame = new_vm_frame(&artifact, 0, vec![], 1, None);
            let result = run_frames(&mut host, frame, Arc::clone(&budget));
            let outcome = match result {
                Ok(value) => Ok(value),
                Err(error) => Err((error.code, error.trace)),
            };
            (outcome, budget.remaining.load(Ordering::Relaxed))
        };
        let mut succeeded = false;
        for limit in 0..40 {
            let plain = run(None, limit);
            let registers = run(Some(Arc::clone(&tables)), limit);
            assert_eq!(plain, registers, "instruction limit {limit}");
            succeeded |= plain.0.is_ok();
        }
        assert!(succeeded, "a large enough limit completes the program");
        let (outcome, _) = run(Some(tables), 1000);
        assert_eq!(outcome, Ok(Value::Int(BigInt::from_i64(7))));
    }

    #[test]
    fn register_reads_and_constructor_calls_match_plain_execution_at_every_limit() {
        let span = |index: usize| Span {
            source_id: 0,
            start: index,
            end: index + 1,
            line: index + 1,
            column: 1,
        };
        let function =
            |name: &str, parameters, result, local_count, ops: Vec<Op>| guion_model::Function {
                name: name.into(),
                parameters,
                result,
                local_count,
                code: ops
                    .into_iter()
                    .enumerate()
                    .map(|(index, op)| Instruction {
                        op,
                        span: span(index),
                    })
                    .collect(),
            };
        let int = |value| Value::Int(BigInt::from_i64(value));
        let mut entries = TextMap::new();
        entries.insert("key".to_owned(), Value::Text("value".into()));
        let main = function(
            "main",
            vec![],
            Type::Int,
            4,
            vec![
                Op::Const(Value::Map(Shared::new(entries))),
                Op::Store(0),
                Op::Const(Value::Text("key".into())),
                Op::Store(1),
                Op::Const(Value::List(Shared::new(vec![int(5)]))),
                Op::Store(2),
                Op::Const(int(0)),
                Op::Store(3),
                Op::Load(0),
                Op::Load(1),
                Op::MapHas,
                Op::Pop,
                Op::Load(0),
                Op::Load(1),
                Op::Index,
                Op::Pop,
                Op::Load(2),
                Op::Load(3),
                Op::Index,
                Op::Pop,
                Op::Const(int(1)),
                Op::Call(1, 1),
                Op::Pop,
                Op::Call(2, 0),
                Op::Pop,
                Op::Const(int(7)),
                Op::Return,
            ],
        );
        let some = function(
            "some",
            vec![Type::Int],
            Type::Option(Box::new(Type::Int)),
            1,
            vec![Op::Load(0), Op::MakeSome, Op::Return],
        );
        let none = function(
            "none",
            vec![],
            Type::Option(Box::new(Type::Int)),
            0,
            vec![Op::MakeNone, Op::Return],
        );
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "register-reads-test.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![main, some, none],
            externals: vec![],
            records: vec![],
        });
        let tables = Arc::new(build_register_programs(&artifact));
        for kind in ["Index", "MapHas", "CallSome", "CallNone"] {
            assert!(
                tables.get(0, &artifact).unwrap().has_kind(kind),
                "the test program must reach {kind}"
            );
        }
        let run = |registers: Option<Arc<RegisterPrograms>>, instructions: u64, bytes: usize| {
            let mut host = RegisterTestHost {
                artifact: Arc::clone(&artifact),
                registers,
            };
            let budget = Arc::new(Budget::new(
                instructions,
                bytes,
                CancellationToken::new(),
                None,
            ));
            let frame = new_vm_frame(&artifact, 0, vec![], 1, None);
            let outcome = match run_frames(&mut host, frame, Arc::clone(&budget)) {
                Ok(value) => Ok(value),
                Err(error) => Err((error.code, error.trace)),
            };
            (
                outcome,
                budget.remaining.load(Ordering::Relaxed),
                budget.allocation.remaining(),
            )
        };
        for limit in 0..50 {
            let plain = run(None, limit, 1 << 20);
            let registers = run(Some(Arc::clone(&tables)), limit, 1 << 20);
            assert_eq!(plain, registers, "instruction limit {limit}");
        }
        let mut exhausted = false;
        for bytes in 0..200 {
            let plain = run(None, 1000, bytes);
            let registers = run(Some(Arc::clone(&tables)), 1000, bytes);
            // The failing program stops here, so the fuel left over is not observable.
            assert_eq!(
                (&plain.0, plain.2),
                (&registers.0, registers.2),
                "allocation limit {bytes}"
            );
            exhausted |= plain.0.is_err();
        }
        assert!(exhausted, "a small allocation budget must be exhausted");
        assert_eq!(run(Some(tables), 1000, 1 << 20).0, Ok(int(7)));
    }

    #[test]
    fn register_text_operations_match_plain_execution_at_every_limit() {
        let int = |value| Value::Int(BigInt::from_i64(value));
        let text = |value: &str| Value::Text(SharedText::from(value));
        let ops = vec![
            // lines = []; line = "  a" + "," + "b  "; push it twice, once from the local
            Op::Const(Value::List(Shared::new(vec![]))),
            Op::Store(0),
            Op::Const(text("  a")),
            Op::Const(text(",")),
            Op::Add,
            Op::Const(text("b  ")),
            Op::Add,
            Op::Store(1),
            Op::Load(1),
            Op::ListPushLocal(0),
            Op::Load(1),
            Op::Const(text("!")),
            Op::Add,
            Op::ListPushLocal(0),
            // fields = text_split(lines[1], ","); total = len(trim(fields[0])) + len(trim(fields[1]))
            Op::Load(0),
            Op::Const(int(1)),
            Op::Index,
            Op::Const(text(",")),
            Op::TextSplit,
            Op::Store(2),
            Op::Load(2),
            Op::Const(int(0)),
            Op::Index,
            Op::TextTrim,
            Op::Length,
            Op::Load(2),
            Op::Const(int(1)),
            Op::Index,
            Op::TextTrim,
            Op::Length,
            Op::Add,
            Op::Store(3),
            // set s = s + "x" keeps appending in place through the stack interpreter
            Op::Load(1),
            Op::Const(text("x")),
            Op::Add,
            Op::Store(1),
            // total = total + text_find(s, "b", 0) + text_find(s, "zz", 1) + len(lines)
            Op::Load(3),
            Op::Load(1),
            Op::Const(text("b")),
            Op::Const(int(0)),
            Op::TextFind,
            Op::Add,
            Op::Load(1),
            Op::Const(text("zz")),
            Op::Const(int(1)),
            Op::TextFind,
            Op::Add,
            Op::Load(0),
            Op::Length,
            Op::Add,
            // slices and scalars of ASCII and non-ASCII text, including a whole-text slice
            Op::Load(1),
            Op::Const(int(2)),
            Op::Const(int(5)),
            Op::TextSlice,
            Op::Length,
            Op::Add,
            Op::Const(text("héllo")),
            Op::Const(int(1)),
            Op::Const(int(3)),
            Op::TextSlice,
            Op::Length,
            Op::Add,
            Op::Const(text("héllo")),
            Op::Const(int(0)),
            Op::Const(int(5)),
            Op::TextSlice,
            Op::Length,
            Op::Add,
            Op::Const(text("héllo")),
            Op::Const(int(1)),
            Op::Index,
            Op::Length,
            Op::Add,
            Op::Load(1),
            Op::Const(int(2)),
            Op::Index,
            Op::Length,
            Op::Add,
            Op::Return,
        ];
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "register-text-test.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![guion_model::Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 4,
                code: ops
                    .into_iter()
                    .enumerate()
                    .map(|(index, op)| Instruction {
                        op,
                        span: Span {
                            source_id: 0,
                            start: index,
                            end: index + 1,
                            line: index + 1,
                            column: 1,
                        },
                    })
                    .collect(),
            }],
            externals: vec![],
            records: vec![],
        });
        let tables = Arc::new(build_register_programs(&artifact));
        for kind in [
            "Add",
            "Index",
            "TextSplit",
            "TextSlice",
            "TextTrim",
            "TextFind",
            "ListPush",
        ] {
            assert!(
                tables.get(0, &artifact).unwrap().has_kind(kind),
                "the test program must reach {kind}"
            );
        }
        let run = |registers: Option<Arc<RegisterPrograms>>, instructions: u64, bytes: usize| {
            let mut host = RegisterTestHost {
                artifact: Arc::clone(&artifact),
                registers,
            };
            let budget = Arc::new(Budget::new(
                instructions,
                bytes,
                CancellationToken::new(),
                None,
            ));
            let frame = new_vm_frame(&artifact, 0, vec![], 1, None);
            let outcome = match run_frames(&mut host, frame, Arc::clone(&budget)) {
                Ok(value) => Ok(value),
                Err(error) => Err((error.code, error.trace)),
            };
            (
                outcome,
                budget.remaining.load(Ordering::Relaxed),
                budget.allocation.remaining(),
            )
        };
        for limit in 0..110 {
            let plain = run(None, limit, 1 << 20);
            let registers = run(Some(Arc::clone(&tables)), limit, 1 << 20);
            assert_eq!(plain, registers, "instruction limit {limit}");
        }
        let mut exhausted = false;
        for bytes in 0..800 {
            let plain = run(None, 1000, bytes);
            let registers = run(Some(Arc::clone(&tables)), 1000, bytes);
            assert_eq!(
                (&plain.0, plain.2),
                (&registers.0, registers.2),
                "allocation limit {bytes}"
            );
            exhausted |= plain.0.is_err();
        }
        assert!(exhausted, "a small allocation budget must be exhausted");
        // "a" + "b  !" = 5, "  a,b  x" has "b" at 4, "zz" is absent, two lines; then the
        // slices "a,b", "él" and "héllo" and the scalars "é" and "a".
        assert_eq!(
            run(Some(tables), 1000, 1 << 20).0,
            Ok(int(5 + 4 - 1 + 2 + 3 + 2 + 5 + 1 + 1))
        );
    }

    #[test]
    fn register_map_updates_and_threaded_tests_match_plain_execution_at_every_limit() {
        let int = |value| Value::Int(BigInt::from_i64(value));
        let text = |value: &str| Value::Text(SharedText::from(value));
        enum Item {
            Op(Op),
            Jump(&'static str),
            JumpIfFalse(&'static str),
            Label(&'static str),
        }
        use Item::{Jump, JumpIfFalse, Label, Op as O};
        // set m = map_set(m, k, m[k] + addend), with `addend` already on the stack
        let update = |map: usize, key: usize, addend: Vec<Item>| {
            let mut items = vec![O(Op::Load(map)), O(Op::Load(key))];
            items.extend([O(Op::Load(map)), O(Op::Load(key)), O(Op::Index)]);
            items.extend(addend);
            items.extend([O(Op::Add), O(Op::MapSet), O(Op::Store(map))]);
            items
        };
        let add_to_total = |amount| {
            vec![
                O(Op::Load(3)),
                O(Op::Const(int(amount))),
                O(Op::Add),
                O(Op::Store(3)),
            ]
        };
        let compare = |op: Op, right| vec![O(Op::Load(3)), O(Op::Const(int(right))), O(op)];
        let mut items = vec![
            // m = {"a": 1, "s": "x"}, k = "a", r = Ok(5), s = "s"
            O(Op::MakeTypedMap(Type::Int)),
            O(Op::Store(0)),
            O(Op::Const(text("a"))),
            O(Op::Store(1)),
            O(Op::Const(int(5))),
            O(Op::MakeOk),
            O(Op::Store(2)),
            O(Op::Const(text("s"))),
            O(Op::Store(4)),
            O(Op::Load(0)),
            O(Op::Load(1)),
            O(Op::Const(int(1))),
            O(Op::MapSet),
            O(Op::Store(0)),
            O(Op::Load(0)),
            O(Op::Load(4)),
            O(Op::Const(text("x"))),
            O(Op::MapSet),
            O(Op::Store(0)),
        ];
        // in place; then shared with local 5, so copied; then by an unwrapped addend
        items.extend(update(0, 1, vec![O(Op::Const(int(1)))]));
        items.extend([O(Op::Load(0)), O(Op::Store(5))]);
        items.extend(update(0, 1, vec![O(Op::Const(int(1)))]));
        items.extend(update(0, 1, vec![O(Op::Load(2)), O(Op::Unwrap)]));
        // a text entry, which the fused form leaves to the stack interpreter
        items.extend(update(0, 4, vec![O(Op::Const(text("y")))]));
        items.extend([
            O(Op::Load(0)),
            O(Op::Const(text("a"))),
            O(Op::Index),
            O(Op::Store(3)),
        ]);
        // if total == 0 or total > 7, with the right side deciding
        items.extend(compare(Op::Equal, 0));
        items.extend([
            JumpIfFalse("or1-right"),
            O(Op::Const(Value::Bool(true))),
            Jump("or1-end"),
        ]);
        items.push(Label("or1-right"));
        items.extend(compare(Op::Greater, 7));
        items.extend([Label("or1-end"), JumpIfFalse("if1-end")]);
        items.extend(add_to_total(10));
        items.extend([Jump("if1-end"), Label("if1-end")]);
        // if total > 0 or total == 99, with the left side deciding
        items.extend(compare(Op::Greater, 0));
        items.extend([
            JumpIfFalse("or2-right"),
            O(Op::Const(Value::Bool(true))),
            Jump("or2-end"),
        ]);
        items.push(Label("or2-right"));
        items.extend(compare(Op::Equal, 99));
        items.extend([Label("or2-end"), JumpIfFalse("if2-end")]);
        items.extend(add_to_total(100));
        items.extend([Jump("if2-end"), Label("if2-end")]);
        // if total > 0 and total < 1000
        items.extend(compare(Op::Greater, 0));
        items.push(JumpIfFalse("and1-false"));
        items.extend(compare(Op::Less, 1000));
        items.extend([
            Jump("and1-end"),
            Label("and1-false"),
            O(Op::Const(Value::Bool(false))),
        ]);
        items.extend([Label("and1-end"), JumpIfFalse("if3-end")]);
        items.extend(add_to_total(20));
        items.extend([Jump("if3-end"), Label("if3-end")]);
        // if total < 0 and total > 0, false on the left
        items.extend(compare(Op::Less, 0));
        items.push(JumpIfFalse("and2-false"));
        items.extend(compare(Op::Greater, 0));
        items.extend([
            Jump("and2-end"),
            Label("and2-false"),
            O(Op::Const(Value::Bool(false))),
        ]);
        items.extend([Label("and2-end"), JumpIfFalse("if4-end")]);
        items.extend(add_to_total(10_000));
        items.extend([Jump("if4-end"), Label("if4-end")]);
        // if total > 0 and not total == 5
        items.extend(compare(Op::Greater, 0));
        items.push(JumpIfFalse("and3-false"));
        items.extend(compare(Op::Equal, 5));
        items.push(O(Op::Not));
        items.extend([
            Jump("and3-end"),
            Label("and3-false"),
            O(Op::Const(Value::Bool(false))),
        ]);
        items.extend([Label("and3-end"), JumpIfFalse("if5-end")]);
        items.extend(add_to_total(1000));
        items.extend([Jump("if5-end"), Label("if5-end")]);
        // total + len(m["s"]) + the copy's m["a"]
        items.extend([
            O(Op::Load(3)),
            O(Op::Load(0)),
            O(Op::Const(text("s"))),
            O(Op::Index),
        ]);
        items.extend([O(Op::Length), O(Op::Add)]);
        items.extend([
            O(Op::Load(5)),
            O(Op::Const(text("a"))),
            O(Op::Index),
            O(Op::Add),
        ]);
        items.push(O(Op::Return));

        let mut labels = std::collections::HashMap::new();
        let mut position = 0;
        for item in &items {
            match item {
                Label(name) => {
                    labels.insert(*name, position);
                }
                _ => position += 1,
            }
        }
        let ops: Vec<Op> = items
            .into_iter()
            .filter_map(|item| match item {
                O(op) => Some(op),
                Jump(name) => Some(Op::Jump(labels[name])),
                JumpIfFalse(name) => Some(Op::JumpIfFalse(labels[name])),
                Label(_) => None,
            })
            .collect();
        let artifact = Arc::new(Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "register-map-test.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![guion_model::Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 6,
                code: ops
                    .into_iter()
                    .enumerate()
                    .map(|(index, op)| Instruction {
                        op,
                        span: Span {
                            source_id: 0,
                            start: index,
                            end: index + 1,
                            line: index + 1,
                            column: 1,
                        },
                    })
                    .collect(),
            }],
            externals: vec![],
            records: vec![],
        });
        let tables = Arc::new(build_register_programs(&artifact));
        let program = tables.get(0, &artifact).unwrap();
        for kind in [
            "MapAddLocal { unwrap: false }",
            "MapAddLocal { unwrap: true }",
        ] {
            assert!(program.has_kind(kind), "the test program must reach {kind}");
        }
        // Every `or` and `and` test branches directly, so no `Truth` of a joined value is left.
        assert!(!program.has_kind("Truth"), "a test was not threaded");
        let run = |registers: Option<Arc<RegisterPrograms>>, instructions: u64, bytes: usize| {
            let mut host = RegisterTestHost {
                artifact: Arc::clone(&artifact),
                registers,
            };
            let budget = Arc::new(Budget::new(
                instructions,
                bytes,
                CancellationToken::new(),
                None,
            ));
            let frame = new_vm_frame(&artifact, 0, vec![], 1, None);
            let outcome = match run_frames(&mut host, frame, Arc::clone(&budget)) {
                Ok(value) => Ok(value),
                Err(error) => Err((error.code, error.trace)),
            };
            (
                outcome,
                budget.remaining.load(Ordering::Relaxed),
                budget.allocation.remaining(),
            )
        };
        for limit in 0..200 {
            let plain = run(None, limit, 1 << 20);
            let registers = run(Some(Arc::clone(&tables)), limit, 1 << 20);
            assert_eq!(plain, registers, "instruction limit {limit}");
        }
        assert!(
            run(None, 199, 1 << 20).0.is_ok(),
            "the sweep must reach the end"
        );
        let mut exhausted = false;
        for bytes in 0..1200 {
            let plain = run(None, 1000, bytes);
            let registers = run(Some(Arc::clone(&tables)), 1000, bytes);
            assert_eq!(
                (&plain.0, plain.2),
                (&registers.0, registers.2),
                "allocation limit {bytes}"
            );
            exhausted |= plain.0.is_err();
        }
        assert!(exhausted, "a small allocation budget must be exhausted");
        // m["a"] = 1 + 1 + 1 + 5 = 8, then 8 + 10 + 100 + 20 + 1000; "xy" has 2 scalars, and
        // the copy taken before the last two updates holds 2.
        assert_eq!(
            run(Some(tables), 1000, 1 << 20).0,
            Ok(int(8 + 10 + 100 + 20 + 1000 + 2 + 2))
        );
    }

    #[test]
    fn text_scalar_range_agrees_with_a_scalar_walk() {
        for sample in [
            "",
            "a",
            "plain ascii",
            "héllo wörld",
            "日本語テキスト",
            "a😀b",
        ] {
            let text = SharedText::from(sample);
            let scalars: Vec<usize> = sample
                .char_indices()
                .map(|(byte, _)| byte)
                .chain([sample.len()])
                .collect();
            let length = scalars.len() - 1;
            for start in 0..=length + 1 {
                for end in start..=length + 2 {
                    let expected = (end <= length).then(|| (scalars[start], scalars[end]));
                    assert_eq!(
                        text_scalar_range(&text, start, end),
                        expected,
                        "{sample:?} {start}..{end}"
                    );
                }
            }
            for index in 0..=length {
                assert_eq!(
                    text_scalar_at(&text, index).map(|scalar| scalar.to_string()),
                    sample.chars().nth(index).map(String::from),
                    "{sample:?} [{index}]"
                );
            }
        }
    }

    #[test]
    fn map_update_existing_key_preserves_owned_key_storage() {
        let mut values = TextMap::new();
        let key = SharedText::from("service");
        let original_key_ptr = key.as_ptr();
        values.insert(key, Value::Bool(false));

        replace_map_value(&mut values, &SharedText::from("service"), Value::Bool(true));

        let (stored_key, stored_value) = values
            .get_key_value("service")
            .expect("the existing map key remains present");
        assert_eq!(stored_key.as_ptr(), original_key_ptr);
        assert_eq!(stored_value, &Value::Bool(true));
    }

    #[test]
    fn record_limit_fast_path_agrees_with_the_full_walk() {
        let limits = VmLimits {
            max_integer_digits: 3,
            max_text_bytes: 4,
            max_collection_items: 2,
            ..VmLimits::default()
        };
        let record = |fields: Vec<Value>| Value::Record("Row".into(), Shared::new(fields));
        let text = |text: &str| Value::Text(SharedText::from(text));
        let int = |value: i64| Value::Int(BigInt::from_i64(value));
        let cases = [
            record(vec![]),
            record(vec![int(123), text("ok"), Value::Bool(true), Value::Unit]),
            record(vec![int(1234), text("ok")]),
            record(vec![int(1), text("too long")]),
            record(vec![
                Value::OptionNone,
                Value::Json(Shared::new(SharedJson::Null)),
            ]),
            record(vec![record(vec![text("too long")])]),
            record(vec![Value::OptionSome(Box::new(int(12345)))]),
            record(vec![Value::List(Shared::new(vec![int(1), int(2), int(3)]))]),
        ];
        for value in cases {
            let code = |error: Option<RuntimeError>| error.map(|error| error.code);
            assert_eq!(
                code(value_limit_error(&value, &limits, Span::default())),
                code(value_limit_error_with_json(
                    &value,
                    &limits,
                    Span::default(),
                    false
                )),
                "{value:?}"
            );
        }
    }

    #[test]
    fn cloned_allocation_counts_every_option_and_result_wrapper() {
        let text = Value::Text(SharedText::from("payload"));
        let wrapped = Value::OptionSome(Box::new(Value::ResultOk(Box::new(Value::ResultErr(
            Box::new(text.clone()),
        )))));
        assert_eq!(cloned_value_allocation(&text), 0);
        assert_eq!(cloned_value_allocation(&wrapped), 3 * size_of::<Value>());
        let record = Value::Record("Row".into(), Shared::new(vec![]));
        assert_eq!(
            cloned_value_allocation(&Value::ResultOk(Box::new(record.clone()))),
            size_of::<Value>() + cloned_value_allocation(&record)
        );
    }

    #[test]
    fn json_number_metrics_measure_the_number_as_written() {
        // The parser stores a number's text (normalising exponents), and both `as_str` and
        // `Display` return that stored text.
        for (source, digits_over_three) in [
            ("0", false),
            ("-123", false),
            ("1234", true),
            ("-12345678901234567890123", true),
            ("1.5", false),
            ("-2.50e10", false),
            ("1E400", false),
        ] {
            let number: guion_json::Number = guion_json::from_str(source).unwrap();
            let written = number.to_string();
            assert_eq!(number.as_str(), written);
            let metrics = shared_json_metrics(&SharedJson::Number(number), 3);
            assert_eq!(metrics.encoded_len, written.len(), "{source}");
            assert_eq!(metrics.oversized_integer, digits_over_three, "{source}");
            assert_eq!(
                metrics.allocation_bytes,
                size_of::<SharedJson>() + written.len(),
                "{source}"
            );
        }
    }

    mod host_calls {
        use super::*;

        const ASK: &str = "extern host \"app:ask\" fn ask(x: Int) -> Int\n\n";

        fn int(value: i64) -> Value {
            Value::Int(BigInt::from_i64(value))
        }

        fn host_for(source: &str) -> PortableHost {
            let artifact = guion_compiler::compile("host-call.gu", &format!("{ASK}{source}"))
                .expect("program compiles");
            PortableHost::new(Arc::new(artifact), VmLimits::default())
        }

        fn answers(host: &mut PortableHost, list: Vec<Result<Option<Value>, RuntimeError>>) {
            host.test_hooks.scripted = true;
            host.test_hooks.answers = list.into();
        }

        fn begin(host: &mut PortableHost, steps: u64) -> (Vec<VmFrame>, Arc<Budget>) {
            let artifact = Arc::clone(host.artifact());
            let index = artifact
                .functions
                .iter()
                .position(|f| f.name == "main")
                .unwrap();
            let budget = Arc::new(Budget::new(steps, 1 << 24, CancellationToken::new(), None));
            let frame = new_vm_frame(&artifact, index, vec![], 0, None);
            (vec![frame], budget)
        }

        fn used(budget: &Budget, steps: u64) -> u64 {
            steps - budget.remaining.load(Ordering::Relaxed)
        }

        fn finished(outcome: RunOutcome) -> Value {
            match outcome {
                RunOutcome::Finished(value) => value,
                RunOutcome::Suspended(_) => panic!("expected the run to finish"),
            }
        }

        fn suspended(outcome: RunOutcome) -> Suspension {
            match outcome {
                RunOutcome::Suspended(suspension) => suspension,
                RunOutcome::Finished(_) => panic!("expected the run to pause"),
            }
        }

        const SIMPLE: &str = "fn main() -> Int:\n    var a = ask(20)\n    return a + 2\n";

        #[test]
        fn answered_immediately() {
            let mut host = host_for(SIMPLE);
            answers(&mut host, vec![Ok(Some(int(100)))]);
            let (frames, budget) = begin(&mut host, 1000);
            let outcome = run_frames_resumable(&mut host, frames, budget).unwrap();
            assert_eq!(finished(outcome), int(102));
            assert_eq!(
                host.test_hooks.calls,
                vec![("app:ask".to_string(), vec![int(20)])]
            );
        }

        #[test]
        fn paused_and_resumed_with_a_value() {
            let mut host = host_for(SIMPLE);
            answers(&mut host, vec![Ok(None)]);
            let (frames, budget) = begin(&mut host, 1000);
            let outcome = run_frames_resumable(&mut host, frames, budget).unwrap();
            let suspension = suspended(outcome);
            let artifact = Arc::clone(host.artifact());
            assert_eq!(suspension.external(&artifact).callable, "ask");
            assert_eq!(suspension.arguments(), &[int(20)]);
            let outcome = suspension.resume(&mut host, Ok(int(5))).unwrap();
            assert_eq!(finished(outcome), int(7));
        }

        #[test]
        fn paused_and_resumed_with_an_error() {
            let mut host = host_for(SIMPLE);
            answers(&mut host, vec![Ok(None)]);
            let (frames, budget) = begin(&mut host, 1000);
            let suspension = suspended(run_frames_resumable(&mut host, frames, budget).unwrap());
            let call_span = suspension.span();
            let failure =
                RuntimeError::new("R_HOST_CALL_FAILED", "the store is gone", Span::default());
            let error = match suspension.resume(&mut host, Err(failure)) {
                Err(error) => error,
                Ok(_) => panic!("expected the error to be raised"),
            };
            assert_eq!(error.code, "R_HOST_CALL_FAILED");
            assert_eq!(error.message, "the store is gone");
            assert!(error.trace.contains(&call_span), "{:?}", error.trace);
            assert_ne!(call_span, Span::default());
        }

        #[test]
        fn two_pauses_in_one_run() {
            let mut host = host_for(
                "fn main() -> Int:\n    var a = ask(1)\n    var b = ask(2)\n    return a * 10 + b\n",
            );
            answers(&mut host, vec![Ok(None), Ok(None)]);
            let (frames, budget) = begin(&mut host, 1000);
            let first = suspended(run_frames_resumable(&mut host, frames, budget).unwrap());
            assert_eq!(first.arguments(), &[int(1)]);
            let second = suspended(first.resume(&mut host, Ok(int(7))).unwrap());
            assert_eq!(second.arguments(), &[int(2)]);
            assert_eq!(
                finished(second.resume(&mut host, Ok(int(3))).unwrap()),
                int(73)
            );
        }

        #[test]
        fn a_pause_three_frames_deep_keeps_every_frames_locals() {
            let mut host = host_for(
                "fn c(x: Int) -> Int:\n    var local_c = x * 3\n    var r = ask(local_c)\n    return r + local_c\n\nfn b(x: Int) -> Int:\n    var local_b = x + 1000\n    var inner = c(x)\n    return inner + local_b\n\nfn a(x: Int) -> Int:\n    var local_a = x * 100000\n    var inner = b(x)\n    return inner + local_a\n\nfn main() -> Int:\n    var base = 4\n    var total = a(2)\n    return total + base\n",
            );
            answers(&mut host, vec![Ok(None)]);
            let (frames, budget) = begin(&mut host, 10_000);
            let suspension = suspended(run_frames_resumable(&mut host, frames, budget).unwrap());
            assert_eq!(suspension.frames.len(), 4, "main, a, b and c");
            assert_eq!(suspension.arguments(), &[int(6)]);
            // c: 50 + 6; b: 56 + 1002; a: 1058 + 200000; main: 201058 + 4.
            let outcome = suspension.resume(&mut host, Ok(int(50))).unwrap();
            assert_eq!(finished(outcome), int(201_062));
        }

        #[test]
        fn a_pending_answer_in_a_callback_is_nested() {
            let mut host = host_for(
                "fn work(x: Int) -> Int:\n    return ask(x)\n\nfn main() -> Int:\n    return len(map_list([1, 2, 3], work))\n",
            );
            answers(&mut host, vec![Ok(None)]);
            let (frames, budget) = begin(&mut host, 10_000);
            let error = match run_frames_resumable(&mut host, frames, budget) {
                Err(error) => error,
                Ok(_) => panic!("expected R_HOST_CALL_NESTED"),
            };
            assert_eq!(error.code, "R_HOST_CALL_NESTED");
            assert!(error.message.contains("app:ask"), "{}", error.message);
        }

        #[test]
        fn a_nested_call_answered_at_once_works() {
            let mut host = host_for(
                "fn work(x: Int) -> Int:\n    return ask(x)\n\nfn main() -> Int:\n    return len(map_list([1, 2, 3], work))\n",
            );
            answers(
                &mut host,
                vec![Ok(Some(int(1))), Ok(Some(int(2))), Ok(Some(int(3)))],
            );
            let (frames, budget) = begin(&mut host, 10_000);
            let outcome = run_frames_resumable(&mut host, frames, budget).unwrap();
            assert_eq!(finished(outcome), int(3));
        }

        #[test]
        fn run_frames_reports_a_pause_as_nested() {
            let mut host = host_for(SIMPLE);
            answers(&mut host, vec![Ok(None)]);
            let (mut frames, budget) = begin(&mut host, 1000);
            let error = run_frames(&mut host, frames.pop().unwrap(), budget).unwrap_err();
            assert_eq!(error.code, "R_HOST_CALL_NESTED");
        }

        #[test]
        fn a_pause_costs_the_same_steps_as_an_immediate_answer() {
            let steps = 1000;
            let mut immediate = host_for(SIMPLE);
            answers(&mut immediate, vec![Ok(Some(int(5)))]);
            let (frames, budget) = begin(&mut immediate, steps);
            let outcome =
                run_frames_resumable(&mut immediate, frames, Arc::clone(&budget)).unwrap();
            assert_eq!(finished(outcome), int(7));
            let immediate_steps = used(&budget, steps);

            let mut paused = host_for(SIMPLE);
            answers(&mut paused, vec![Ok(None)]);
            let (frames, budget) = begin(&mut paused, steps);
            let suspension =
                suspended(run_frames_resumable(&mut paused, frames, Arc::clone(&budget)).unwrap());
            let at_pause = used(&budget, steps);
            assert!(at_pause > 0 && at_pause < immediate_steps);
            let outcome = suspension.resume(&mut paused, Ok(int(5))).unwrap();
            assert_eq!(finished(outcome), int(7));
            assert_eq!(used(&budget, steps), immediate_steps);
        }

        #[test]
        fn a_wrong_result_type_names_the_function() {
            for pending in [false, true] {
                let mut host = host_for(SIMPLE);
                let wrong = Value::Text("nope".into());
                if pending {
                    answers(&mut host, vec![Ok(None)]);
                } else {
                    answers(&mut host, vec![Ok(Some(wrong.clone()))]);
                }
                let (frames, budget) = begin(&mut host, 1000);
                let result = run_frames_resumable(&mut host, frames, budget);
                let error = if pending {
                    match suspended(result.unwrap()).resume(&mut host, Ok(wrong)) {
                        Err(error) => error,
                        Ok(_) => panic!("expected a type error"),
                    }
                } else {
                    match result {
                        Err(error) => error,
                        Ok(_) => panic!("expected a type error"),
                    }
                };
                assert_eq!(error.code, "R_CALL_TYPE");
                assert!(error.message.contains("app:ask"), "{}", error.message);
            }
        }

        #[test]
        fn the_default_host_names_the_missing_function() {
            let mut host = host_for(SIMPLE);
            host.test_hooks.scripted = true;
            let (frames, budget) = begin(&mut host, 1000);
            let error = match run_frames_resumable(&mut host, frames, budget) {
                Err(error) => error,
                Ok(_) => panic!("expected R_HOST_CALL_UNAVAILABLE"),
            };
            assert_eq!(error.code, "R_HOST_CALL_UNAVAILABLE");
            assert!(error.message.contains("`app:ask`"), "{}", error.message);
        }

        #[test]
        fn a_host_call_runs_with_register_programs_enabled() {
            let source = "fn work(x: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < 10:\n        set total = total + i * 2\n        set i = i + 1\n    return total + ask(x)\n\nfn main() -> Int:\n    return work(1) + work(2)\n";
            for pause in [false, true] {
                let mut host = host_for(source);
                let tables = Arc::new(build_register_programs(host.artifact()));
                let work = host
                    .artifact()
                    .functions
                    .iter()
                    .position(|f| f.name == "work")
                    .unwrap();
                assert!(
                    tables
                        .get(work, host.artifact())
                        .is_some_and(|program| program.covers_instruction_ranges()),
                    "the loop in `work` has a register program"
                );
                host.test_hooks.registers = Some(tables);
                if pause {
                    answers(&mut host, vec![Ok(None), Ok(None)]);
                } else {
                    answers(&mut host, vec![Ok(Some(int(100))), Ok(Some(int(200)))]);
                }
                let (frames, budget) = begin(&mut host, 100_000);
                let mut outcome = run_frames_resumable(&mut host, frames, budget).unwrap();
                let mut answers_left = vec![int(200), int(100)];
                while let RunOutcome::Suspended(suspension) = outcome {
                    outcome = suspension
                        .resume(&mut host, Ok(answers_left.pop().unwrap()))
                        .unwrap();
                }
                assert_eq!(finished(outcome), int(90 + 100 + 90 + 200));
            }
        }

        #[test]
        fn cancellation_while_suspended_stops_the_resume() {
            let mut host = host_for(SIMPLE);
            answers(&mut host, vec![Ok(None)]);
            let (frames, budget) = begin(&mut host, 1000);
            let suspension = suspended(run_frames_resumable(&mut host, frames, budget).unwrap());
            suspension.budget().cancellation.cancel();
            let error = match suspension.resume(&mut host, Ok(int(1))) {
                Err(error) => error,
                Ok(_) => panic!("expected R_CANCELLED"),
            };
            assert_eq!(error.code, "R_CANCELLED");
        }
    }
}
