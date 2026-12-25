//! WebAssembly adapter for Guion's production bytecode VM.
//!
//! The adapter decodes a `.gub` artifact with `Artifact::from_bytes` and runs it through the
//! same instruction loop as the native runtime (`guion-vm-core`). It has no filesystem,
//! network, database, clock, or process access: those operations fail with
//! `R_HOST_UNSUPPORTED` instead of being skipped.
//!
//! The exported ABI is the one the AllHereHTML loader already consumes.

use guion_json::de::{self, Deserializer, MapReader, Struct};
use guion_json::Value as JsonValue;
use guion_json::{Emitter, ToJson};
use guion_model::{
    Artifact, BigInt, Float64, RecordDefinition, RuntimeError, Shared, SharedJson, Span, TextMap,
    Value,
};
use guion_vm_core::{host_function_name, PortableHost, RunOutcome, Suspension, VmHost, VmLimits};
mod offload;
pub use offload::execute_item_request;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::{cell::UnsafeCell, sync::Arc};

pub const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const MAX_ERROR_BYTES: usize = 1024;
pub const MAX_BROWSER_STEPS: u32 = 10_000;
/// The hard ceiling on a run's steps when the request opts in with `limits.allowRaisedSteps`.
/// Without that flag the ceiling stays [`MAX_BROWSER_STEPS`].
pub const MAX_RAISED_BROWSER_STEPS: u32 = 50_000_000;
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_WIRE_DEPTH: usize = 64;
pub const MAX_WIRE_NODES: usize = 4_096;
pub const MAX_WIRE_COLLECTION_ITEMS: usize = 4_096;
pub const MAX_WIRE_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_WIRE_INTEGER_DIGITS: usize = 4_096;
/// The hard ceiling on a typed request's JSON when the request opts in with
/// `limits.allowRaisedSizes`. Without that flag the ceiling stays [`MAX_REQUEST_BYTES`].
pub const MAX_RAISED_REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// The hard ceiling on a typed response's JSON when the request opts in with
/// `limits.allowRaisedSizes`. Without that flag the ceiling stays [`MAX_RESPONSE_BYTES`].
pub const MAX_RAISED_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// The hard ceiling on wire nodes in one direction when the request opts in with
/// `limits.allowRaisedSizes`. Without that flag the ceiling stays [`MAX_WIRE_NODES`].
pub const MAX_RAISED_WIRE_NODES: usize = 1_000_000;
/// The hard ceiling on items in one wire collection when the request opts in with
/// `limits.allowRaisedSizes`; the native VM's own default. Without that flag the ceiling
/// stays [`MAX_WIRE_COLLECTION_ITEMS`].
pub const MAX_RAISED_WIRE_COLLECTION_ITEMS: usize = 100_000;
/// The hard ceiling on one text or bytes value when the request opts in with
/// `limits.allowRaisedSizes`; the native VM's own default. Without that flag the ceiling
/// stays [`MAX_WIRE_VALUE_BYTES`].
pub const MAX_RAISED_WIRE_VALUE_BYTES: usize = 1_000_000;
pub const MAX_LIVE_INPUTS: usize = 16;
/// The largest single input buffer a host may allocate: room for a raised-size request.
/// An artifact is still refused above [`MAX_ARTIFACT_BYTES`] when it is executed.
pub const MAX_INPUT_BUFFER_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_LIVE_INPUT_BYTES: usize = MAX_ARTIFACT_BYTES + MAX_INPUT_BUFFER_BYTES;
/// Cumulative guest allocation allowed in the browser, well below the native default.
pub const MAX_BROWSER_ALLOCATION_BYTES: usize = 16 * 1024 * 1024;
/// The hard ceiling on guest allocation when the request opts in with
/// `limits.allowRaisedSizes`; the native VM's own default. Without that flag the ceiling
/// stays [`MAX_BROWSER_ALLOCATION_BYTES`].
pub const MAX_RAISED_BROWSER_ALLOCATION_BYTES: usize = 256 * 1024 * 1024;

/// ABI version, packed as `(major << 16) | minor`. Version 1.0 added typed request/response
/// exports while preserving the legacy pointer/i64 exports; 1.1 adds host calls that pause
/// the run (`resume_artifact_v1`, `cancel_artifact_v1`).
pub const WASM_ABI_VERSION: u32 = 0x0001_0001;
/// The most host function names one ABI 1.1 request may list in `capabilities`.
pub const MAX_HOST_CAPABILITIES: usize = 64;
/// The longest host function name, in bytes.
pub const MAX_HOST_CAPABILITY_BYTES: usize = 128;

/// Return the packed WebAssembly ABI version implemented by this module.
///
/// A missing export means the module predates ABI version discovery. ABI 1.0 adds typed
/// calls and retains the legacy pointer-based functions for existing callers. ABI 1.1 is
/// additive: a request that carries `abi` 1.0 is answered exactly as by a 1.0 module.
#[no_mangle]
pub extern "C" fn guion_wasm_abi_version() -> u32 {
    WASM_ABI_VERSION
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunOutput {
    pub output: String,
    pub steps: u32,
    pub return_value: i64,
}

/// Decode and run `bytes`, returning printed output, step count, and the integer result of
/// the artifact's entry function.
pub fn run_artifact(bytes: &[u8], max_steps: u32) -> Result<RunOutput, String> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(format!(
            "artifact exceeds the {MAX_ARTIFACT_BYTES}-byte browser limit"
        ));
    }
    if max_steps > MAX_BROWSER_STEPS {
        return Err(format!(
            "max_steps exceeds the browser limit of {MAX_BROWSER_STEPS}"
        ));
    }
    let artifact = Artifact::from_bytes(bytes)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;

    let mut limits = VmLimits::default();
    let mut step_budget = u64::from(max_steps);
    if let Some(metadata) = &artifact.build_metadata {
        let embedded = &metadata.resource_limits;
        step_budget = step_budget.min(embedded.instruction_limit);
        limits.allocation_limit_bytes = embedded.allocation_limit_bytes;
        limits.call_depth_limit = embedded.call_depth_limit;
        limits.output_limit_bytes = embedded.output_limit_bytes;
        limits.max_integer_digits = embedded.max_integer_digits;
        limits.max_text_bytes = embedded.max_text_bytes;
        limits.max_collection_items = embedded.max_collection_items;
        limits.max_file_bytes = embedded.max_file_bytes;
    }
    limits.output_limit_bytes = limits.output_limit_bytes.min(MAX_OUTPUT_BYTES);
    limits.allocation_limit_bytes = limits
        .allocation_limit_bytes
        .min(MAX_BROWSER_ALLOCATION_BYTES);

    let entry = artifact.entry().to_owned();
    let mut host = PortableHost::new(Arc::new(artifact), limits);
    let run = host.invoke(&entry, Vec::new(), step_budget);
    let output = host.take_output();
    match run {
        Ok(run) => {
            let return_value = match &run.return_value {
                Value::Int(value) => value.to_i64().ok_or_else(|| {
                    format!("`{entry}` returned an integer outside the 64-bit range")
                })?,
                other => {
                    return Err(format!(
                        "`{entry}` must return Int to run in the browser, got {other:?}"
                    ))
                }
            };
            Ok(RunOutput {
                output,
                steps: u32::try_from(run.steps).unwrap_or(u32::MAX),
                return_value,
            })
        }
        Err(error) => Err(format!("{}: {}", error.code, error.message)),
    }
}

struct ResultSlot {
    output: [u8; MAX_OUTPUT_BYTES],
    error: [u8; MAX_ERROR_BYTES],
    /// The typed response envelope. A vector rather than a static array, so a raised-size
    /// response does not grow the module's initial memory.
    response: Vec<u8>,
    output_length: u32,
    error_length: u32,
    steps: u32,
    return_value: i64,
}

/// The module runs on a single thread, so plain interior mutability is sufficient.
struct SharedSlot(UnsafeCell<ResultSlot>);

// SAFETY: WebAssembly modules built from this crate are single-threaded.
unsafe impl Sync for SharedSlot {}

static RESULT: SharedSlot = SharedSlot(UnsafeCell::new(ResultSlot {
    output: [0; MAX_OUTPUT_BYTES],
    error: [0; MAX_ERROR_BYTES],
    response: Vec::new(),
    output_length: 0,
    error_length: 0,
    steps: 0,
    return_value: 0,
}));

fn slot() -> &'static mut ResultSlot {
    // SAFETY: single-threaded access; no reference is held across calls.
    unsafe { &mut *RESULT.0.get() }
}

fn reset_result() {
    let slot = slot();
    slot.output_length = 0;
    slot.error_length = 0;
    slot.response = Vec::new();
    slot.steps = 0;
    slot.return_value = 0;
}

fn set_error(message: &str) {
    let slot = slot();
    let mut end = message.len().min(MAX_ERROR_BYTES);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    slot.error[..end].copy_from_slice(&message.as_bytes()[..end]);
    slot.error_length = end as u32;
}

fn set_output(output: &str) -> Result<(), String> {
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(format!(
            "program output exceeds the {MAX_OUTPUT_BYTES}-byte browser limit"
        ));
    }
    let slot = slot();
    slot.output[..output.len()].copy_from_slice(output.as_bytes());
    slot.output_length = output.len() as u32;
    Ok(())
}

#[derive(Clone, Copy)]
struct InputAllocation {
    pointer: u32,
    length: u32,
}

const EMPTY_ALLOCATION: InputAllocation = InputAllocation {
    pointer: 0,
    length: 0,
};

struct InputAllocationState {
    entries: [InputAllocation; MAX_LIVE_INPUTS],
    total_bytes: usize,
}

struct SharedAllocations(UnsafeCell<InputAllocationState>);

// SAFETY: the Wasm adapter is single-threaded; its allocation registry is only used by ABI calls.
unsafe impl Sync for SharedAllocations {}

static INPUT_ALLOCATIONS: SharedAllocations =
    SharedAllocations(UnsafeCell::new(InputAllocationState {
        entries: [EMPTY_ALLOCATION; MAX_LIVE_INPUTS],
        total_bytes: 0,
    }));

fn input_allocations() -> &'static mut InputAllocationState {
    // SAFETY: Wasm ABI calls are single-threaded and no mutable reference crosses a call boundary.
    unsafe { &mut *INPUT_ALLOCATIONS.0.get() }
}

fn is_live_input(pointer: u32, length: u32) -> bool {
    input_allocations()
        .entries
        .iter()
        .any(|entry| entry.pointer == pointer && entry.length == length && pointer != 0)
}

#[no_mangle]
pub extern "C" fn allocate_input(length: u32) -> u32 {
    if length == 0 || length as usize > MAX_INPUT_BUFFER_BYTES {
        return 0;
    }
    let state = input_allocations();
    let Some(index) = state.entries.iter().position(|entry| entry.pointer == 0) else {
        return 0;
    };
    if state.total_bytes.saturating_add(length as usize) > MAX_LIVE_INPUT_BYTES {
        return 0;
    }
    let buffer = vec![0_u8; length as usize].into_boxed_slice();
    let pointer = Box::into_raw(buffer) as *mut u8 as usize as u32;
    if pointer == 0 {
        return 0;
    }
    state.entries[index] = InputAllocation { pointer, length };
    state.total_bytes += length as usize;
    pointer
}

#[no_mangle]
pub extern "C" fn release_input(pointer: u32, length: u32) {
    if pointer == 0 || length == 0 || length as usize > MAX_INPUT_BUFFER_BYTES {
        return;
    }
    let state = input_allocations();
    let Some(index) = state
        .entries
        .iter()
        .position(|entry| entry.pointer == pointer && entry.length == length)
    else {
        return;
    };
    state.entries[index] = EMPTY_ALLOCATION;
    state.total_bytes = state.total_bytes.saturating_sub(length as usize);
    // SAFETY: the caller returns a buffer obtained from `allocate_input` with its length.
    unsafe {
        let slice = std::ptr::slice_from_raw_parts_mut(pointer as *mut u8, length as usize);
        drop(Box::from_raw(slice));
    }
}

/// Returns 0 on success and 1 on failure; the details are in the `result_*` exports.
///
/// # Safety
/// `pointer` must be the live buffer returned by `allocate_input`, with its original length.
#[no_mangle]
pub unsafe extern "C" fn execute_artifact(pointer: u32, length: u32, max_steps: u32) -> u32 {
    if run_is_waiting() {
        // Leave the waiting run, and the response it left, as they are.
        set_error(WAITING_MESSAGE);
        return 1;
    }
    reset_result();
    if pointer == 0 || length == 0 {
        set_error("artifact input is empty");
        return 1;
    }
    if length as usize > MAX_ARTIFACT_BYTES {
        set_error("artifact exceeds the 1048576-byte browser limit");
        return 1;
    }
    if !is_live_input(pointer, length) {
        set_error("artifact pointer and length must match a live allocated input buffer");
        return 1;
    }
    let bytes = std::slice::from_raw_parts(pointer as *const u8, length as usize);
    match run_artifact(bytes, max_steps)
        .and_then(|result| set_output(&result.output).map(|_| result))
    {
        Ok(result) => {
            let slot = slot();
            slot.steps = result.steps;
            slot.return_value = result.return_value;
            0
        }
        Err(message) => {
            set_error(&message);
            1
        }
    }
}

#[no_mangle]
pub extern "C" fn result_output_ptr() -> u32 {
    slot().output.as_ptr() as usize as u32
}

#[no_mangle]
pub extern "C" fn result_output_len() -> u32 {
    slot().output_length
}

#[no_mangle]
pub extern "C" fn result_error_ptr() -> u32 {
    slot().error.as_ptr() as usize as u32
}

#[no_mangle]
pub extern "C" fn result_error_len() -> u32 {
    slot().error_length
}

#[no_mangle]
pub extern "C" fn result_step_count() -> u32 {
    slot().steps
}

#[no_mangle]
pub extern "C" fn result_return_value() -> i64 {
    slot().return_value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AbiVersion {
    major: u16,
    minor: u16,
}

#[derive(Debug)]
struct WireRequest {
    abi: AbiVersion,
    entry: String,
    arguments: Vec<WireValue>,
    capabilities: Vec<String>,
    limits: Option<WireLimits>,
}

#[derive(Debug)]
struct WireLimits {
    steps: Option<u32>,
    output_bytes: Option<u32>,
    /// Explicit opt-in that lets `steps` rise above `MAX_BROWSER_STEPS`, up to
    /// `MAX_RAISED_BROWSER_STEPS`. Absent or false keeps the default ceiling.
    allow_raised_steps: bool,
    /// Explicit opt-in that lifts the request, response, wire-node, collection, value and
    /// allocation ceilings to their `MAX_RAISED_*` hard ceilings. Absent or false keeps the
    /// default ceilings. It moves no step, output, depth, digit or artifact-size ceiling.
    allow_raised_sizes: bool,
}

/// The size ceilings in force for one typed run: the defaults, or the raised hard ceilings
/// when the request sets `limits.allowRaisedSizes`. Depth and integer digits never move.
#[derive(Clone, Copy, Debug)]
struct WireCeilings {
    response_bytes: usize,
    nodes: usize,
    collection_items: usize,
    value_bytes: usize,
}

impl WireCeilings {
    const DEFAULT: Self = Self {
        response_bytes: MAX_RESPONSE_BYTES,
        nodes: MAX_WIRE_NODES,
        collection_items: MAX_WIRE_COLLECTION_ITEMS,
        value_bytes: MAX_WIRE_VALUE_BYTES,
    };

    const RAISED: Self = Self {
        response_bytes: MAX_RAISED_RESPONSE_BYTES,
        nodes: MAX_RAISED_WIRE_NODES,
        collection_items: MAX_RAISED_WIRE_COLLECTION_ITEMS,
        value_bytes: MAX_RAISED_WIRE_VALUE_BYTES,
    };

    fn for_request(raised: bool) -> Self {
        if raised {
            Self::RAISED
        } else {
            Self::DEFAULT
        }
    }
}

fn requests_raised_sizes(request: &WireRequest) -> bool {
    request
        .limits
        .as_ref()
        .is_some_and(|limits| limits.allow_raised_sizes)
}

/// A typed value on the wire: `{"type": <variant>, "value": <content>}`.
#[derive(Clone, Debug)]
enum WireValue {
    Int(String),
    Float64(String),
    Bool(bool),
    Text(String),
    Bytes(String),
    Unit,
    List(Vec<WireValue>),
    Map(Vec<WireMapEntry>),
    Record(WireRecord),
    OptionNone,
    OptionSome(Box<WireValue>),
    ResultOk(Box<WireValue>),
    ResultErr(Box<WireValue>),
    Json(JsonValue),
}

#[derive(Clone, Debug)]
struct WireMapEntry {
    key: String,
    value: WireValue,
}

#[derive(Clone, Debug)]
struct WireRecord {
    name: String,
    fields: Vec<WireField>,
}

#[derive(Clone, Debug)]
struct WireField {
    name: String,
    value: WireValue,
}

struct WireResponse {
    abi: AbiVersion,
    ok: bool,
    value: Option<WireValue>,
    stdout: Option<String>,
    steps: Option<u32>,
    code: Option<String>,
    message: Option<String>,
}

/// Reads one document as the type `read` reads, then checks that nothing but whitespace follows.
fn read_request<T>(
    bytes: &[u8],
    read: impl FnOnce(&mut Deserializer<'_>) -> guion_json::Result<T>,
) -> guion_json::Result<T> {
    let mut de = Deserializer::from_slice(bytes);
    let value = read(&mut de)?;
    de.end()?;
    Ok(value)
}

static ABI_VERSION: Struct = Struct {
    name: "AbiVersion",
    expecting: "struct AbiVersion",
    fields: &["major", "minor"],
};

impl AbiVersion {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &ABI_VERSION,
            |de, map| {
                let (mut major, mut minor) = (None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => major = Some(de.u16()?),
                        _ => minor = Some(de.u16()?),
                    }
                }
                Ok(AbiVersion {
                    major: map.required(0, major)?,
                    minor: map.required(1, minor)?,
                })
            },
            |de, seq| {
                Ok(AbiVersion {
                    major: seq.required(de, Deserializer::u16)?,
                    minor: seq.required(de, Deserializer::u16)?,
                })
            },
        )
    }
}

impl ToJson for AbiVersion {
    fn to_json<E: Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_object();
        out.object_key("major");
        out.u64(u64::from(self.major));
        out.object_key("minor");
        out.u64(u64::from(self.minor));
        out.end_object();
        Ok(())
    }
}

static WIRE_REQUEST: Struct = Struct {
    name: "WireRequest",
    expecting: "struct WireRequest",
    fields: &["abi", "entry", "arguments", "capabilities", "limits"],
};

impl WireRequest {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_REQUEST,
            |de, map| {
                let (mut abi, mut entry, mut arguments, mut capabilities, mut limits) =
                    (None, None, None, None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => abi = Some(AbiVersion::read(de)?),
                        1 => entry = Some(de.string()?),
                        2 => arguments = Some(de.sequence(WireValue::read)?),
                        3 => capabilities = Some(de.sequence(Deserializer::string)?),
                        _ => limits = Some(de.option(WireLimits::read)?),
                    }
                }
                Ok(WireRequest {
                    abi: map.required(0, abi)?,
                    entry: map.required(1, entry)?,
                    arguments: map.required(2, arguments)?,
                    capabilities: map.required(3, capabilities)?,
                    limits: limits.flatten(),
                })
            },
            |de, seq| {
                Ok(WireRequest {
                    abi: seq.required(de, AbiVersion::read)?,
                    entry: seq.required(de, Deserializer::string)?,
                    arguments: seq.required(de, |de| de.sequence(WireValue::read))?,
                    capabilities: seq.required(de, |de| de.sequence(Deserializer::string))?,
                    limits: seq.defaulted(de, |de| de.option(WireLimits::read))?,
                })
            },
        )
    }
}

static WIRE_LIMITS: Struct = Struct {
    name: "WireLimits",
    expecting: "struct WireLimits",
    fields: &[
        "steps",
        "outputBytes",
        "allowRaisedSteps",
        "allowRaisedSizes",
    ],
};

impl WireLimits {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_LIMITS,
            |de, map| {
                let (mut steps, mut output_bytes, mut raised_steps, mut raised_sizes) =
                    (None, None, None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => steps = Some(de.option(Deserializer::u32)?),
                        1 => output_bytes = Some(de.option(Deserializer::u32)?),
                        2 => raised_steps = Some(de.boolean()?),
                        _ => raised_sizes = Some(de.boolean()?),
                    }
                }
                Ok(WireLimits {
                    steps: steps.flatten(),
                    output_bytes: output_bytes.flatten(),
                    allow_raised_steps: raised_steps.unwrap_or_default(),
                    allow_raised_sizes: raised_sizes.unwrap_or_default(),
                })
            },
            |de, seq| {
                Ok(WireLimits {
                    steps: seq.required(de, |de| de.option(Deserializer::u32))?,
                    output_bytes: seq.required(de, |de| de.option(Deserializer::u32))?,
                    allow_raised_steps: seq.defaulted(de, Deserializer::boolean)?,
                    allow_raised_sizes: seq.defaulted(de, Deserializer::boolean)?,
                })
            },
        )
    }
}

static WIRE_MAP_ENTRY: Struct = Struct {
    name: "WireMapEntry",
    expecting: "struct WireMapEntry",
    fields: &["key", "value"],
};

impl WireMapEntry {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_MAP_ENTRY,
            |de, map| {
                let (mut key, mut value) = (None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => key = Some(de.string()?),
                        _ => value = Some(WireValue::read(de)?),
                    }
                }
                Ok(WireMapEntry {
                    key: map.required(0, key)?,
                    value: map.required(1, value)?,
                })
            },
            |de, seq| {
                Ok(WireMapEntry {
                    key: seq.required(de, Deserializer::string)?,
                    value: seq.required(de, WireValue::read)?,
                })
            },
        )
    }
}

static WIRE_RECORD: Struct = Struct {
    name: "WireRecord",
    expecting: "struct WireRecord",
    fields: &["name", "fields"],
};

impl WireRecord {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_RECORD,
            |de, map| {
                let (mut name, mut fields) = (None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => name = Some(de.string()?),
                        _ => fields = Some(de.sequence(WireField::read)?),
                    }
                }
                Ok(WireRecord {
                    name: map.required(0, name)?,
                    fields: map.required(1, fields)?,
                })
            },
            |de, seq| {
                Ok(WireRecord {
                    name: seq.required(de, Deserializer::string)?,
                    fields: seq.required(de, |de| de.sequence(WireField::read))?,
                })
            },
        )
    }
}

static WIRE_FIELD: Struct = Struct {
    name: "WireField",
    expecting: "struct WireField",
    fields: &["name", "value"],
};

impl WireField {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_FIELD,
            |de, map| {
                let (mut name, mut value) = (None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => name = Some(de.string()?),
                        _ => value = Some(WireValue::read(de)?),
                    }
                }
                Ok(WireField {
                    name: map.required(0, name)?,
                    value: map.required(1, value)?,
                })
            },
            |de, seq| {
                Ok(WireField {
                    name: seq.required(de, Deserializer::string)?,
                    value: seq.required(de, WireValue::read)?,
                })
            },
        )
    }
}

static RESUME_REQUEST: Struct = Struct {
    name: "ResumeRequest",
    expecting: "struct ResumeRequest",
    fields: &["id", "result", "error"],
};

impl ResumeRequest {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &RESUME_REQUEST,
            |de, map| {
                let (mut id, mut result, mut error) = (None, None, None);
                while let Some(field) = map.next_field(de)? {
                    match field {
                        0 => id = Some(de.u64()?),
                        1 => result = Some(de.option(WireValue::read)?),
                        _ => error = Some(de.option(ResumeError::read)?),
                    }
                }
                Ok(ResumeRequest {
                    id: map.required(0, id)?,
                    result: result.flatten(),
                    error: error.flatten(),
                })
            },
            |de, seq| {
                Ok(ResumeRequest {
                    id: seq.required(de, Deserializer::u64)?,
                    result: seq.defaulted(de, |de| de.option(WireValue::read))?,
                    error: seq.defaulted(de, |de| de.option(ResumeError::read))?,
                })
            },
        )
    }
}

static RESUME_ERROR: Struct = Struct {
    name: "ResumeError",
    expecting: "struct ResumeError",
    fields: &["message"],
};

impl ResumeError {
    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &RESUME_ERROR,
            |de, map| {
                let mut message = None;
                while map.next_field(de)?.is_some() {
                    message = Some(de.string()?);
                }
                Ok(ResumeError {
                    message: map.required(0, message)?,
                })
            },
            |de, seq| {
                Ok(ResumeError {
                    message: seq.required(de, Deserializer::string)?,
                })
            },
        )
    }
}

const WIRE_VALUE_NAME: &str = "WireValue";

/// The variants of [`WireValue`] in the order they are declared.
static WIRE_VARIANTS: &[&str] = &[
    "Int",
    "Float64",
    "Bool",
    "Text",
    "Bytes",
    "Unit",
    "List",
    "Map",
    "Record",
    "OptionNone",
    "OptionSome",
    "ResultOk",
    "ResultErr",
    "Json",
];

static WIRE_VALUE: Struct = Struct {
    name: WIRE_VALUE_NAME,
    expecting: "adjacently tagged enum WireValue",
    fields: &["type", "value"],
};

impl WireValue {
    /// What the content of the variant at `variant` is read as.
    fn read_content(variant: usize, de: &mut Deserializer<'_>) -> guion_json::Result<WireValue> {
        Ok(match variant {
            0 => WireValue::Int(de.string()?),
            1 => WireValue::Float64(de.string()?),
            2 => WireValue::Bool(de.boolean()?),
            3 => WireValue::Text(de.string()?),
            4 => WireValue::Bytes(de.string()?),
            5 => {
                de.unit("unit variant WireValue::Unit")?;
                WireValue::Unit
            }
            6 => WireValue::List(de.sequence(WireValue::read)?),
            7 => WireValue::Map(de.sequence(WireMapEntry::read)?),
            8 => WireValue::Record(WireRecord::read(de)?),
            9 => {
                de.unit("unit variant WireValue::OptionNone")?;
                WireValue::OptionNone
            }
            10 => WireValue::OptionSome(Box::new(WireValue::read(de)?)),
            11 => WireValue::ResultOk(Box::new(WireValue::read(de)?)),
            12 => WireValue::ResultErr(Box::new(WireValue::read(de)?)),
            _ => WireValue::Json(de.value()?),
        })
    }

    /// What a variant is when its content is missing: only the ones without content may be.
    fn missing_content(variant: usize) -> guion_json::Result<WireValue> {
        match variant {
            5 => Ok(WireValue::Unit),
            9 => Ok(WireValue::OptionNone),
            _ => Err(de::missing_field("value")),
        }
    }

    fn read(de: &mut Deserializer<'_>) -> guion_json::Result<Self> {
        de.read_struct(
            &WIRE_VALUE,
            |de, map| {
                // The tag and the content are the only keys; either may come first.
                match Self::next_tag_or_content(map, de)? {
                    Some(TagOrContent::Tag) => {
                        de.colon()?;
                        let variant = de.unit_variant(WIRE_VARIANTS)?;
                        match Self::next_tag_or_content(map, de)? {
                            Some(TagOrContent::Tag) => Err(de::duplicate_field("type")),
                            Some(TagOrContent::Content) => {
                                de.colon()?;
                                let value = Self::read_content(variant, de)?;
                                Self::no_more_keys(map, de)?;
                                Ok(value)
                            }
                            None => Self::missing_content(variant),
                        }
                    }
                    Some(TagOrContent::Content) => {
                        de.colon()?;
                        let content = de.buffer_value()?;
                        match Self::next_tag_or_content(map, de)? {
                            Some(TagOrContent::Tag) => {
                                de.colon()?;
                                let variant = de.unit_variant(WIRE_VARIANTS)?;
                                let value = de.read_buffered(content, |inner| {
                                    Self::read_content(variant, inner)
                                })?;
                                Self::no_more_keys(map, de)?;
                                Ok(value)
                            }
                            Some(TagOrContent::Content) => Err(de::duplicate_field("value")),
                            None => Err(de::missing_field("type")),
                        }
                    }
                    None => Err(de::missing_field("type")),
                }
            },
            |de, seq| {
                let Some(variant) = seq.next(de, |de| de.variant_name(WIRE_VARIANTS))? else {
                    return Err(de::invalid_length(0, "adjacently tagged enum WireValue"));
                };
                match seq.next(de, |de| Self::read_content(variant, de))? {
                    Some(value) => Ok(value),
                    None => Err(de::invalid_length(1, "adjacently tagged enum WireValue")),
                }
            },
        )
    }

    fn next_tag_or_content(
        map: &mut MapReader,
        de: &mut Deserializer<'_>,
    ) -> guion_json::Result<Option<TagOrContent>> {
        match map.next_key(de)? {
            None => Ok(None),
            Some(key) if key == "type" => Ok(Some(TagOrContent::Tag)),
            Some(key) if key == "value" => Ok(Some(TagOrContent::Content)),
            Some(key) => Err(de::invalid_string_value(&key, "type", "value")),
        }
    }

    fn no_more_keys(map: &mut MapReader, de: &mut Deserializer<'_>) -> guion_json::Result<()> {
        match Self::next_tag_or_content(map, de)? {
            Some(TagOrContent::Tag) => Err(de::duplicate_field("type")),
            Some(TagOrContent::Content) => Err(de::duplicate_field("value")),
            None => Ok(()),
        }
    }
}

enum TagOrContent {
    Tag,
    Content,
}

impl ToJson for WireValue {
    fn to_json<E: Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_object();
        out.object_key("type");
        let tag = match self {
            WireValue::Int(_) => "Int",
            WireValue::Float64(_) => "Float64",
            WireValue::Bool(_) => "Bool",
            WireValue::Text(_) => "Text",
            WireValue::Bytes(_) => "Bytes",
            WireValue::Unit => "Unit",
            WireValue::List(_) => "List",
            WireValue::Map(_) => "Map",
            WireValue::Record(_) => "Record",
            WireValue::OptionNone => "OptionNone",
            WireValue::OptionSome(_) => "OptionSome",
            WireValue::ResultOk(_) => "ResultOk",
            WireValue::ResultErr(_) => "ResultErr",
            WireValue::Json(_) => "Json",
        };
        out.string(tag);
        match self {
            WireValue::Unit | WireValue::OptionNone => {}
            WireValue::Int(text)
            | WireValue::Float64(text)
            | WireValue::Text(text)
            | WireValue::Bytes(text) => {
                out.object_key("value");
                out.string(text);
            }
            WireValue::Bool(value) => {
                out.object_key("value");
                out.boolean(*value);
            }
            WireValue::List(items) => {
                out.object_key("value");
                out.begin_array();
                for item in items {
                    out.array_item();
                    item.to_json(out)?;
                }
                out.end_array();
            }
            WireValue::Map(entries) => {
                out.object_key("value");
                out.begin_array();
                for entry in entries {
                    out.array_item();
                    out.begin_object();
                    out.object_key("key");
                    out.string(&entry.key);
                    out.object_key("value");
                    entry.value.to_json(out)?;
                    out.end_object();
                }
                out.end_array();
            }
            WireValue::Record(record) => {
                out.object_key("value");
                out.begin_object();
                out.object_key("name");
                out.string(&record.name);
                out.object_key("fields");
                out.begin_array();
                for field in &record.fields {
                    out.array_item();
                    out.begin_object();
                    out.object_key("name");
                    out.string(&field.name);
                    out.object_key("value");
                    field.value.to_json(out)?;
                    out.end_object();
                }
                out.end_array();
                out.end_object();
            }
            WireValue::OptionSome(inner)
            | WireValue::ResultOk(inner)
            | WireValue::ResultErr(inner) => {
                out.object_key("value");
                inner.to_json(out)?;
            }
            WireValue::Json(value) => {
                out.object_key("value");
                value.to_json(out)?;
            }
        }
        out.end_object();
        Ok(())
    }
}

impl ToJson for WireResponse {
    fn to_json<E: Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_object();
        out.object_key("abi");
        self.abi.to_json(out)?;
        out.object_key("ok");
        out.boolean(self.ok);
        if let Some(value) = &self.value {
            out.object_key("value");
            value.to_json(out)?;
        }
        if let Some(stdout) = &self.stdout {
            out.object_key("stdout");
            out.string(stdout);
        }
        if let Some(steps) = self.steps {
            out.object_key("steps");
            out.u64(u64::from(steps));
        }
        if let Some(code) = &self.code {
            out.object_key("code");
            out.string(code);
        }
        if let Some(message) = &self.message {
            out.object_key("message");
            out.string(message);
        }
        out.end_object();
        Ok(())
    }
}

impl ToJson for WirePendingResponse {
    fn to_json<E: Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_object();
        out.object_key("abi");
        self.abi.to_json(out)?;
        out.object_key("pending");
        out.begin_object();
        out.object_key("id");
        out.u64(self.pending.id);
        out.object_key("call");
        out.string(&self.pending.call);
        out.object_key("arguments");
        out.begin_array();
        for argument in &self.pending.arguments {
            out.array_item();
            argument.to_json(out)?;
        }
        out.end_array();
        out.object_key("stdout");
        out.string(&self.pending.stdout);
        out.object_key("steps");
        out.u64(u64::from(self.pending.steps));
        out.end_object();
        out.end_object();
        Ok(())
    }
}

#[derive(Debug)]
struct AbiFailure {
    code: String,
    message: String,
}

impl AbiFailure {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

const ABI_V1: AbiVersion = AbiVersion { major: 1, minor: 0 };
const ABI_V1_1: AbiVersion = AbiVersion { major: 1, minor: 1 };

const WAITING_MESSAGE: &str =
    "a run is waiting on a host call; resume or cancel it before starting another";

/// Execute one typed ABI request and return its JSON response envelope.
///
/// This host-callable helper is also used by the Wasm exports, keeping native contract tests
/// and browser execution on the same request validation and VM path.
pub fn execute_artifact_request(artifact_bytes: &[u8], request_json: &[u8]) -> Vec<u8> {
    execute_artifact_request_with_status(artifact_bytes, request_json).0
}

/// Execute one typed ABI request and return its JSON response with the status the
/// `execute_artifact_v1` export returns: `0` for a response the run produced, `1` for an
/// ABI failure (and, for a 1.1 request, for any `ok: false` response), `2` when the run
/// is waiting on a host call.
pub fn execute_artifact_request_with_status(
    artifact_bytes: &[u8],
    request_json: &[u8],
) -> (Vec<u8>, u32) {
    if run_is_waiting() {
        return serialize_failure_for(ABI_V1_1, "E_ABI_STATE", WAITING_MESSAGE);
    }
    let mut ceilings = WireCeilings::DEFAULT;
    let mut echo = ABI_V1;
    let result = execute_typed(artifact_bytes, request_json, &mut ceilings, &mut echo);
    match result {
        Ok(Typed::Response(response)) => {
            // ABI 1.0 answers `0` even for a run that failed; a 1.1 request gets `1`.
            let status = if echo == ABI_V1 || response.ok { 0 } else { 1 };
            serialize_response_within(response, status, ceilings)
        }
        Ok(Typed::Pending(pending)) => serialize_pending(pending, ceilings),
        Err(failure) => serialize_response_within(
            WireResponse {
                abi: echo,
                ok: false,
                value: None,
                stdout: None,
                steps: None,
                code: Some(failure.code),
                message: Some(failure.message),
            },
            1,
            ceilings,
        ),
    }
}

fn serialize_response(response: WireResponse, success_status: u32) -> (Vec<u8>, u32) {
    serialize_response_within(response, success_status, WireCeilings::DEFAULT)
}

fn serialize_response_within(
    response: WireResponse,
    success_status: u32,
    ceilings: WireCeilings,
) -> (Vec<u8>, u32) {
    let abi = response.abi;
    match guion_json::to_vec(&response) {
        Ok(bytes) if bytes.len() <= ceilings.response_bytes => (bytes, success_status),
        Ok(_) => {
            serialize_limit_error_for(abi, "serialized response exceeds the browser ABI limit")
        }
        Err(_) => serialize_limit_error_for(abi, "could not serialize the browser ABI response"),
    }
}

fn serialize_limit_error_for(abi: AbiVersion, message: &str) -> (Vec<u8>, u32) {
    let response = WireResponse {
        abi,
        ok: false,
        value: None,
        stdout: None,
        steps: None,
        code: Some("E_ABI_LIMIT".into()),
        message: Some(message.into()),
    };
    // This fixed response is far below the response ceiling.
    (guion_json::to_vec(&response).unwrap_or_default(), 1)
}

/// What a typed request produced: a finished response, or a run waiting on a host call.
enum Typed {
    Response(WireResponse),
    Pending(WirePendingResponse),
}

fn execute_typed(
    artifact_bytes: &[u8],
    request_json: &[u8],
    ceilings: &mut WireCeilings,
    echo: &mut AbiVersion,
) -> Result<Typed, AbiFailure> {
    // The hard ceiling is checked on length alone, before anything is parsed.
    if request_json.len() > MAX_RAISED_REQUEST_BYTES {
        return Err(AbiFailure::new(
            "E_ABI_LIMIT",
            format!("request exceeds the {MAX_RAISED_REQUEST_BYTES}-byte browser ABI limit"),
        ));
    }
    // Above the default ceiling the request is admitted only when it opts in; otherwise the
    // caller sees exactly the default refusal.
    let mut parsed = None;
    if request_json.len() > MAX_REQUEST_BYTES {
        match read_request::<WireRequest>(request_json, WireRequest::read) {
            Ok(request) if requests_raised_sizes(&request) => parsed = Some(request),
            _ => {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    format!("request exceeds the {MAX_REQUEST_BYTES}-byte browser ABI limit"),
                ))
            }
        }
    }
    if artifact_bytes.is_empty() {
        return Err(AbiFailure::new("E_ABI_ARTIFACT", "artifact input is empty"));
    }
    if artifact_bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(AbiFailure::new(
            "E_ABI_LIMIT",
            format!("artifact exceeds the {MAX_ARTIFACT_BYTES}-byte browser limit"),
        ));
    }
    let request: WireRequest = match parsed {
        Some(request) => request,
        None => read_request(request_json, WireRequest::read)
            .map_err(|error| AbiFailure::new("E_ABI_REQUEST", error.to_string()))?,
    };
    if request.abi != ABI_V1 && request.abi != ABI_V1_1 {
        return Err(AbiFailure::new(
            "E_ABI_VERSION",
            format!(
                "unsupported ABI version {}.{}; this module implements 1.0 and 1.1",
                request.abi.major, request.abi.minor
            ),
        ));
    }
    // From here every response echoes the version the request spoke.
    *echo = request.abi;
    let host_calls = request.abi == ABI_V1_1;
    if request.entry.is_empty() || request.entry.len() > 128 {
        return Err(AbiFailure::new(
            "E_ABI_ENTRY",
            "entry must contain between 1 and 128 UTF-8 bytes",
        ));
    }
    if host_calls {
        check_host_capabilities(&request.capabilities)?;
    } else if !request.capabilities.is_empty() {
        return Err(AbiFailure::new(
            "E_CAPABILITY_UNSUPPORTED",
            "ABI 1.0 grants no host capabilities",
        ));
    }
    let requested_steps = request
        .limits
        .as_ref()
        .and_then(|limits| limits.steps)
        .unwrap_or(MAX_BROWSER_STEPS);
    let requested_output = request
        .limits
        .as_ref()
        .and_then(|limits| limits.output_bytes)
        .map(|bytes| bytes as usize)
        .unwrap_or(MAX_OUTPUT_BYTES);
    let step_ceiling = if request
        .limits
        .as_ref()
        .is_some_and(|limits| limits.allow_raised_steps)
    {
        MAX_RAISED_BROWSER_STEPS
    } else {
        MAX_BROWSER_STEPS
    };
    if requested_steps > step_ceiling || requested_output > MAX_OUTPUT_BYTES {
        return Err(AbiFailure::new(
            "E_ABI_LIMIT",
            format!(
                "requested limits exceed this module's browser ceilings ({step_ceiling} steps, {MAX_OUTPUT_BYTES} output bytes)"
            ),
        ));
    }

    let raised_sizes = requests_raised_sizes(&request);
    *ceilings = WireCeilings::for_request(raised_sizes);
    let wire_ceilings = *ceilings;

    let artifact = Artifact::from_bytes(artifact_bytes)
        .map_err(|error| AbiFailure::new(error.code, error.message))?;
    let mut nodes = 0;
    let mut args = Vec::with_capacity(request.arguments.len());
    for wire in request.arguments {
        args.push(decode_wire_value_within(
            wire,
            &artifact.records,
            0,
            &mut nodes,
            wire_ceilings,
        )?);
    }

    let mut limits = VmLimits::default();
    let mut step_budget = u64::from(requested_steps);
    if let Some(metadata) = &artifact.build_metadata {
        let embedded = &metadata.resource_limits;
        step_budget = step_budget.min(embedded.instruction_limit);
        limits.allocation_limit_bytes = embedded.allocation_limit_bytes;
        limits.call_depth_limit = embedded.call_depth_limit;
        limits.output_limit_bytes = embedded.output_limit_bytes;
        limits.max_integer_digits = embedded.max_integer_digits;
        limits.max_text_bytes = embedded.max_text_bytes;
        limits.max_collection_items = embedded.max_collection_items;
        limits.max_file_bytes = embedded.max_file_bytes;
    }
    limits.output_limit_bytes = limits
        .output_limit_bytes
        .min(MAX_OUTPUT_BYTES)
        .min(requested_output);
    // The VM's own text and collection limits, and any the artifact embeds, keep applying at
    // the boundary: the effective ceiling for a value is the lower of the two.
    limits.allocation_limit_bytes = limits.allocation_limit_bytes.min(if raised_sizes {
        MAX_RAISED_BROWSER_ALLOCATION_BYTES
    } else {
        MAX_BROWSER_ALLOCATION_BYTES
    });

    if host_calls {
        let mut host = PortableHost::new(Arc::new(artifact), limits)
            .with_host_grants(request.capabilities.iter().cloned());
        if request
            .capabilities
            .iter()
            .any(|name| name == offload::CALL)
        {
            host.enable_parallel_offload();
        }
        let outcome = host.invoke_resumable(&request.entry, args, step_budget);
        return conclude(host, wire_ceilings, 1, nodes, outcome);
    }

    let mut host = PortableHost::new(Arc::new(artifact.clone()), limits);
    let run = host.invoke(&request.entry, args, step_budget);
    let stdout = host.take_output();
    let steps = u32::try_from(host.steps_used()).unwrap_or(u32::MAX);
    match run {
        Ok(run) => {
            let value = encode_wire_value_within(
                &run.return_value,
                &artifact.records,
                0,
                &mut nodes,
                wire_ceilings,
            )?;
            Ok(Typed::Response(WireResponse {
                abi: ABI_V1,
                ok: true,
                value: Some(value),
                stdout: Some(stdout),
                steps: Some(u32::try_from(run.steps).unwrap_or(u32::MAX)),
                code: None,
                message: None,
            }))
        }
        Err(error) => Ok(Typed::Response(WireResponse {
            abi: ABI_V1,
            ok: false,
            value: None,
            stdout: Some(stdout),
            steps: Some(steps),
            code: Some(error.code),
            message: Some(error.message),
        })),
    }
}

/// `namespace:function`: parts of `[a-z][a-z0-9_]*`, the namespace's parts joined by `.`.
fn is_host_function_name(name: &str) -> bool {
    fn part(text: &str) -> bool {
        let mut bytes = text.bytes();
        bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
            && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    }
    name.split_once(':')
        .is_some_and(|(namespace, function)| namespace.split('.').all(part) && part(function))
}

/// Validate the names an ABI 1.1 page says it will answer.
fn check_host_capabilities(names: &[String]) -> Result<(), AbiFailure> {
    if names.len() > MAX_HOST_CAPABILITIES {
        return Err(AbiFailure::new(
            "E_ABI_REQUEST",
            format!("capabilities lists more than {MAX_HOST_CAPABILITIES} host functions"),
        ));
    }
    let mut seen = BTreeSet::new();
    for name in names {
        if name.len() > MAX_HOST_CAPABILITY_BYTES {
            return Err(AbiFailure::new(
                "E_ABI_REQUEST",
                format!("a capability name exceeds {MAX_HOST_CAPABILITY_BYTES} bytes"),
            ));
        }
        if !is_host_function_name(name) {
            return Err(AbiFailure::new(
                "E_ABI_REQUEST",
                format!("capability `{name}` must be a host function name, `namespace:function`"),
            ));
        }
        if !seen.insert(name.as_str()) {
            return Err(AbiFailure::new(
                "E_ABI_REQUEST",
                format!("capability `{name}` is listed twice"),
            ));
        }
    }
    Ok(())
}

struct WirePending {
    id: u64,
    call: String,
    arguments: Vec<WireValue>,
    stdout: String,
    steps: u32,
}

struct WirePendingResponse {
    abi: AbiVersion,
    pending: WirePending,
}

/// A run paused at a host call. The module keeps one; it owns the host, so output and the
/// step budget carry across the pause.
struct WaitingRun {
    host: PortableHost,
    suspension: Suspension,
    id: u64,
    ceilings: WireCeilings,
}

thread_local! {
    // The module is single-threaded; the thread-local keeps native tests, which run on
    // several threads, apart from one another.
    static WAITING: RefCell<Option<WaitingRun>> = const { RefCell::new(None) };
}

fn run_is_waiting() -> bool {
    WAITING.with(|waiting| waiting.borrow().is_some())
}

fn store_waiting(run: WaitingRun) {
    WAITING.with(|waiting| *waiting.borrow_mut() = Some(run));
}

fn take_waiting() -> Option<WaitingRun> {
    WAITING.with(|waiting| waiting.borrow_mut().take())
}

/// Turn what the resumable VM returned into a response, storing the run if it paused.
fn conclude(
    host: PortableHost,
    ceilings: WireCeilings,
    id: u64,
    mut nodes: usize,
    outcome: Result<RunOutcome, RuntimeError>,
) -> Result<Typed, AbiFailure> {
    let artifact = Arc::clone(host.artifact());
    let steps = u32::try_from(host.steps_used()).unwrap_or(u32::MAX);
    let stdout = host.output().to_owned();
    match outcome {
        Ok(RunOutcome::Finished(value)) => {
            let value =
                encode_wire_value_within(&value, &artifact.records, 0, &mut nodes, ceilings)?;
            Ok(Typed::Response(WireResponse {
                abi: ABI_V1_1,
                ok: true,
                value: Some(value),
                stdout: Some(stdout),
                steps: Some(steps),
                code: None,
                message: None,
            }))
        }
        Ok(RunOutcome::Suspended(mut suspension)) => {
            let mut host = host;
            // A pause for workers: send the items, or run them here if they cannot be sent.
            let mut offered = None;
            while suspension.is_offload() {
                let request = host.take_offload_request();
                match request.and_then(|request| {
                    offload::request_payload(&request, &artifact.records, ceilings)
                }) {
                    Some(text) => {
                        offered = Some(text);
                        break;
                    }
                    None => match host.resume_offload(suspension, None) {
                        Ok(RunOutcome::Suspended(next)) => suspension = next,
                        other => return conclude(host, ceilings, id, nodes, other),
                    },
                }
            }
            let stdout = host.output().to_owned();
            let steps = u32::try_from(host.steps_used()).unwrap_or(u32::MAX);
            if let Some(text) = offered {
                let pending = WirePendingResponse {
                    abi: ABI_V1_1,
                    pending: WirePending {
                        id,
                        call: offload::CALL.to_owned(),
                        arguments: vec![WireValue::Text(text)],
                        stdout,
                        steps,
                    },
                };
                store_waiting(WaitingRun {
                    host,
                    suspension,
                    id,
                    ceilings,
                });
                return Ok(Typed::Pending(pending));
            }
            let call = host_function_name(suspension.external(&artifact));
            let mut arguments = Vec::with_capacity(suspension.arguments().len());
            for argument in suspension.arguments() {
                arguments.push(encode_wire_value_within(
                    argument,
                    &artifact.records,
                    0,
                    &mut nodes,
                    ceilings,
                )?);
            }
            let pending = WirePendingResponse {
                abi: ABI_V1_1,
                pending: WirePending {
                    id,
                    call,
                    arguments,
                    stdout,
                    steps,
                },
            };
            store_waiting(WaitingRun {
                host,
                suspension,
                id,
                ceilings,
            });
            Ok(Typed::Pending(pending))
        }
        Err(error) => Ok(Typed::Response(WireResponse {
            abi: ABI_V1_1,
            ok: false,
            value: None,
            stdout: Some(stdout),
            steps: Some(steps),
            code: Some(error.code),
            message: Some(error.message),
        })),
    }
}

/// Serialize a pending response. If it cannot be sent the run is over: drop it.
fn serialize_pending(pending: WirePendingResponse, ceilings: WireCeilings) -> (Vec<u8>, u32) {
    match guion_json::to_vec(&pending) {
        Ok(bytes) if bytes.len() <= ceilings.response_bytes => (bytes, 2),
        outcome => {
            drop(take_waiting());
            let message = match outcome {
                Ok(_) => "serialized response exceeds the browser ABI limit",
                Err(_) => "could not serialize the browser ABI response",
            };
            serialize_limit_error_for(ABI_V1_1, message)
        }
    }
}

#[derive(Debug)]
struct ResumeRequest {
    id: u64,
    result: Option<WireValue>,
    error: Option<ResumeError>,
}

#[derive(Debug)]
struct ResumeError {
    message: String,
}

/// Answer the host call the module is waiting on, and return the next response with its
/// status (`0`, `1` or `2`), as `resume_artifact_v1` does.
pub fn resume_artifact_request(request_json: &[u8]) -> (Vec<u8>, u32) {
    // A request that cannot be used leaves the run waiting; one whose answer is unusable
    // ends it.
    let Some(waiting) = take_waiting() else {
        return serialize_failure_for(ABI_V1_1, "E_ABI_STATE", "no host call is waiting");
    };
    let refuse = |waiting: WaitingRun, failure: AbiFailure| {
        let response = serialize_failure_for(ABI_V1_1, &failure.code, &failure.message);
        store_waiting(waiting);
        response
    };
    let limit = if waiting.ceilings.nodes > MAX_WIRE_NODES {
        MAX_RAISED_REQUEST_BYTES
    } else {
        MAX_REQUEST_BYTES
    };
    if request_json.len() > limit {
        return refuse(
            waiting,
            AbiFailure::new(
                "E_ABI_LIMIT",
                format!("resume request exceeds the {limit}-byte browser ABI limit"),
            ),
        );
    }
    let request: ResumeRequest = match read_request(request_json, ResumeRequest::read) {
        Ok(request) => request,
        Err(error) => return refuse(waiting, AbiFailure::new("E_ABI_REQUEST", error.to_string())),
    };
    if request.result.is_some() == request.error.is_some() {
        return refuse(
            waiting,
            AbiFailure::new(
                "E_ABI_REQUEST",
                "a resume request carries exactly one of `result` and `error`",
            ),
        );
    }
    if request.id != waiting.id {
        let message = format!("host call {} is waiting, not {}", waiting.id, request.id);
        return refuse(waiting, AbiFailure::new("E_ABI_STATE", message));
    }
    let WaitingRun {
        mut host,
        suspension,
        id,
        ceilings,
    } = waiting;
    let artifact = Arc::clone(host.artifact());
    let mut nodes = 0;
    let (outcome, ceilings) = if suspension.is_offload() {
        // Workers' outcomes, or an error or anything else when the page could not run the items:
        // the VM runs what it was not given.
        let results = match request.result {
            Some(WireValue::Text(text)) if request.error.is_none() => {
                Some(offload::parse_results(&text, &artifact.records))
            }
            _ => None,
        };
        (host.resume_offload(suspension, results), ceilings)
    } else {
        let answer = match (request.result, request.error) {
            (Some(wire), _) => {
                match decode_wire_value_within(wire, &artifact.records, 0, &mut nodes, ceilings) {
                    Ok(value) => Ok(value),
                    // The answer is not a value the ABI can carry: the run is over.
                    Err(failure) => {
                        return serialize_failure_for(ABI_V1_1, &failure.code, &failure.message)
                    }
                }
            }
            (None, Some(error)) => {
                let name = host_function_name(suspension.external(&artifact));
                let mut message = error.message;
                let mut end = message.len().min(MAX_ERROR_BYTES);
                while !message.is_char_boundary(end) {
                    end -= 1;
                }
                message.truncate(end);
                Err(RuntimeError::new(
                    "R_HOST_CALL_FAILED",
                    format!("host function `{name}` failed: {message}"),
                    Span::default(),
                ))
            }
            (None, None) => unreachable!("exactly one answer was checked above"),
        };
        (host.resume(suspension, answer), ceilings)
    };
    match conclude(host, ceilings, id + 1, nodes, outcome) {
        Ok(Typed::Response(response)) => {
            let status = if response.ok { 0 } else { 1 };
            serialize_response_within(response, status, ceilings)
        }
        Ok(Typed::Pending(pending)) => serialize_pending(pending, ceilings),
        Err(failure) => serialize_failure_for(ABI_V1_1, &failure.code, &failure.message),
    }
}

/// Drop a waiting run, if there is one.
pub fn cancel_waiting_run() {
    drop(take_waiting());
}

#[cfg(test)]
fn decode_wire_value(
    wire: WireValue,
    records: &[RecordDefinition],
    depth: usize,
    nodes: &mut usize,
) -> Result<Value, AbiFailure> {
    decode_wire_value_within(wire, records, depth, nodes, WireCeilings::DEFAULT)
}

fn decode_wire_value_within(
    wire: WireValue,
    records: &[RecordDefinition],
    depth: usize,
    nodes: &mut usize,
    ceilings: WireCeilings,
) -> Result<Value, AbiFailure> {
    count_wire_node(depth, nodes, ceilings)?;
    match wire {
        WireValue::Int(decimal) => {
            let digits = decimal.strip_prefix('-').unwrap_or(&decimal);
            if digits.len() > MAX_WIRE_INTEGER_DIGITS {
                return Err(AbiFailure::new("E_ABI_LIMIT", "integer value is too large"));
            }
            let parsed =
                BigInt::parse(&decimal).map_err(|error| AbiFailure::new("E_ABI_VALUE", error))?;
            if parsed.to_string() != decimal {
                return Err(AbiFailure::new(
                    "E_ABI_VALUE",
                    "integer values must use canonical signed decimal notation",
                ));
            }
            Ok(Value::Int(parsed))
        }
        WireValue::Float64(bits) => {
            if bits.len() != 16 || !bits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(AbiFailure::new(
                    "E_ABI_VALUE",
                    "Float64 values must contain exactly 16 hexadecimal bit digits",
                ));
            }
            let raw = u64::from_str_radix(&bits, 16)
                .map_err(|_| AbiFailure::new("E_ABI_VALUE", "invalid Float64 bit pattern"))?;
            let value = Float64::new(f64::from_bits(raw))
                .ok_or_else(|| AbiFailure::new("E_ABI_VALUE", "Float64 must be finite"))?;
            Ok(Value::Float64(value))
        }
        WireValue::Bool(value) => Ok(Value::Bool(value)),
        WireValue::Text(value) => {
            check_string(&value, ceilings)?;
            Ok(Value::Text(value.into()))
        }
        WireValue::Bytes(value) => {
            if value.len() > ceilings.value_bytes.saturating_mul(4).div_ceil(3) + 4 {
                return Err(AbiFailure::new("E_ABI_LIMIT", "byte value is too large"));
            }
            let bytes = guion_vm_core::base64_standard_decode(&value).ok_or_else(|| {
                AbiFailure::new("E_ABI_VALUE", "Bytes value must be valid base64")
            })?;
            if bytes.len() > ceilings.value_bytes {
                return Err(AbiFailure::new("E_ABI_LIMIT", "byte value is too large"));
            }
            Ok(Value::Bytes(Shared::new(bytes)))
        }
        WireValue::Unit => Ok(Value::Unit),
        WireValue::List(items) => {
            if items.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "list contains too many values",
                ));
            }
            let values = items
                .into_iter()
                .map(|item| decode_wire_value_within(item, records, depth + 1, nodes, ceilings))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::from_list_items(values))
        }
        WireValue::Map(entries) => {
            if entries.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "map contains too many values",
                ));
            }
            let mut values = TextMap::new();
            let mut previous: Option<String> = None;
            for entry in entries {
                check_string(&entry.key, ceilings)?;
                if previous.as_ref().is_some_and(|key| key >= &entry.key) {
                    return Err(AbiFailure::new(
                        "E_ABI_VALUE",
                        "map entries must be uniquely sorted by key",
                    ));
                }
                previous = Some(entry.key.clone());
                let value =
                    decode_wire_value_within(entry.value, records, depth + 1, nodes, ceilings)?;
                values.insert(entry.key, value);
            }
            Ok(Value::Map(Shared::new(values)))
        }
        WireValue::Record(record) => {
            check_string(&record.name, ceilings)?;
            if record.fields.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "record contains too many fields",
                ));
            }
            let definition = records
                .iter()
                .find(|definition| definition.name == record.name)
                .ok_or_else(|| AbiFailure::new("E_ABI_VALUE", "unknown record type"))?;
            if record.fields.len() != definition.fields.len() {
                return Err(AbiFailure::new(
                    "E_ABI_VALUE",
                    "record fields do not match the declared record shape",
                ));
            }
            let mut seen = BTreeSet::new();
            let mut values = Vec::with_capacity(record.fields.len());
            for (field, declared) in record.fields.into_iter().zip(&definition.fields) {
                check_string(&field.name, ceilings)?;
                if !seen.insert(field.name.clone()) || field.name != declared.name {
                    return Err(AbiFailure::new(
                        "E_ABI_VALUE",
                        "record fields must match the declared order and names exactly",
                    ));
                }
                values.push(decode_wire_value_within(
                    field.value,
                    records,
                    depth + 1,
                    nodes,
                    ceilings,
                )?);
            }
            // The definition's name, which for an enum carries the variants `print` shows.
            Ok(Value::Record(definition.name.clone(), Shared::new(values)))
        }
        WireValue::OptionNone => Ok(Value::OptionNone),
        WireValue::OptionSome(value) => Ok(Value::OptionSome(Box::new(decode_wire_value_within(
            *value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        WireValue::ResultOk(value) => Ok(Value::ResultOk(Box::new(decode_wire_value_within(
            *value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        WireValue::ResultErr(value) => Ok(Value::ResultErr(Box::new(decode_wire_value_within(
            *value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        WireValue::Json(value) => {
            check_json_bounds(&value, 0, nodes, ceilings)?;
            Ok(Value::Json(SharedJson::from_value(value)))
        }
    }
}

#[cfg(test)]
fn encode_wire_value(
    value: &Value,
    records: &[RecordDefinition],
    depth: usize,
    nodes: &mut usize,
) -> Result<WireValue, AbiFailure> {
    encode_wire_value_within(value, records, depth, nodes, WireCeilings::DEFAULT)
}

fn encode_wire_value_within(
    value: &Value,
    records: &[RecordDefinition],
    depth: usize,
    nodes: &mut usize,
    ceilings: WireCeilings,
) -> Result<WireValue, AbiFailure> {
    count_wire_node(depth, nodes, ceilings)?;
    match value {
        Value::Int(value) => {
            let decimal = value.to_string();
            if decimal.strip_prefix('-').unwrap_or(&decimal).len() > MAX_WIRE_INTEGER_DIGITS {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "integer result is too large",
                ));
            }
            Ok(WireValue::Int(decimal))
        }
        Value::Float64(value) => Ok(WireValue::Float64(format!(
            "{:016x}",
            value.get().to_bits()
        ))),
        Value::Bool(value) => Ok(WireValue::Bool(*value)),
        Value::Text(value) => {
            check_string(value, ceilings)?;
            Ok(WireValue::Text(value.to_string()))
        }
        Value::Bytes(value) => {
            if value.len() > ceilings.value_bytes {
                return Err(AbiFailure::new("E_ABI_LIMIT", "byte result is too large"));
            }
            Ok(WireValue::Bytes(guion_vm_core::base64_standard_encode(
                value.as_slice(),
            )))
        }
        Value::Unit => Ok(WireValue::Unit),
        Value::List(values) => {
            if values.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "list result contains too many values",
                ));
            }
            Ok(WireValue::List(
                values
                    .iter()
                    .map(|value| {
                        encode_wire_value_within(value, records, depth + 1, nodes, ceilings)
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        Value::Float64List(values) => {
            if values.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "list result contains too many values",
                ));
            }
            Ok(WireValue::List(
                values
                    .iter()
                    .map(|value| {
                        encode_wire_value_within(
                            &Value::Float64(*value),
                            records,
                            depth + 1,
                            nodes,
                            ceilings,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        Value::Map(values) => {
            if values.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "map result contains too many values",
                ));
            }
            Ok(WireValue::Map(
                values
                    .iter()
                    .map(|(key, value)| {
                        check_string(key, ceilings)?;
                        Ok(WireMapEntry {
                            key: key.to_string(),
                            value: encode_wire_value_within(
                                value,
                                records,
                                depth + 1,
                                nodes,
                                ceilings,
                            )?,
                        })
                    })
                    .collect::<Result<Vec<_>, AbiFailure>>()?,
            ))
        }
        Value::Record(name, fields) => {
            let definition = records
                .iter()
                .find(|definition| definition.name == *name)
                .ok_or_else(|| AbiFailure::new("E_ABI_VALUE_UNSUPPORTED", "unknown record type"))?;
            if fields.len() != definition.fields.len() {
                return Err(AbiFailure::new(
                    "E_ABI_VALUE_UNSUPPORTED",
                    "record result does not match its declared shape",
                ));
            }
            let mut encoded = Vec::with_capacity(fields.len());
            for (value, field) in fields.iter().zip(&definition.fields) {
                encoded.push(WireField {
                    name: field.name.clone(),
                    value: encode_wire_value_within(value, records, depth + 1, nodes, ceilings)?,
                });
            }
            Ok(WireValue::Record(WireRecord {
                name: name.to_string(),
                fields: encoded,
            }))
        }
        Value::OptionNone => Ok(WireValue::OptionNone),
        Value::OptionSome(value) => Ok(WireValue::OptionSome(Box::new(encode_wire_value_within(
            value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        Value::ResultOk(value) => Ok(WireValue::ResultOk(Box::new(encode_wire_value_within(
            value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        Value::ResultErr(value) => Ok(WireValue::ResultErr(Box::new(encode_wire_value_within(
            value,
            records,
            depth + 1,
            nodes,
            ceilings,
        )?))),
        Value::Json(value) => {
            let json = value.to_value();
            check_json_bounds(&json, depth + 1, nodes, ceilings)?;
            Ok(WireValue::Json(json))
        }
        Value::TaskError(_)
        | Value::JsonError(_)
        | Value::FileError(_)
        | Value::HttpError(_)
        | Value::NativeResource(_)
        | Value::Function(_)
        | Value::Task(_)
        | Value::Channel(_)
        | Value::Closure(..)
        | Value::Array(_) => Err(AbiFailure::new(
            "E_ABI_VALUE_UNSUPPORTED",
            "this runtime value cannot cross the browser ABI",
        )),
    }
}

fn count_wire_node(
    depth: usize,
    nodes: &mut usize,
    ceilings: WireCeilings,
) -> Result<(), AbiFailure> {
    if depth > MAX_WIRE_DEPTH {
        return Err(AbiFailure::new(
            "E_ABI_LIMIT",
            "value nesting exceeds the browser ABI limit",
        ));
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > ceilings.nodes {
        return Err(AbiFailure::new(
            "E_ABI_LIMIT",
            "value contains too many nodes",
        ));
    }
    Ok(())
}

fn check_string(value: &str, ceilings: WireCeilings) -> Result<(), AbiFailure> {
    if value.len() > ceilings.value_bytes {
        return Err(AbiFailure::new("E_ABI_LIMIT", "string value is too large"));
    }
    Ok(())
}

fn check_json_bounds(
    value: &JsonValue,
    depth: usize,
    nodes: &mut usize,
    ceilings: WireCeilings,
) -> Result<(), AbiFailure> {
    count_wire_node(depth, nodes, ceilings)?;
    match value {
        JsonValue::String(value) => check_string(value, ceilings),
        JsonValue::Array(values) => {
            if values.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "JSON array contains too many values",
                ));
            }
            for value in values {
                check_json_bounds(value, depth + 1, nodes, ceilings)?;
            }
            Ok(())
        }
        JsonValue::Object(values) => {
            if values.len() > ceilings.collection_items {
                return Err(AbiFailure::new(
                    "E_ABI_LIMIT",
                    "JSON object contains too many values",
                ));
            }
            for (key, value) in values {
                check_string(key, ceilings)?;
                check_json_bounds(value, depth + 1, nodes, ceilings)?;
            }
            Ok(())
        }
        JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) => Ok(()),
    }
}

/// Execute the typed ABI using two caller-allocated buffers.
///
/// The returned JSON envelope is available through `result_response_ptr/len`, including
/// structured failures. Return 0 for `ok: true`, 1 for a failure envelope.
///
/// # Safety
/// Both pointers must refer to live buffers returned by `allocate_input` with their original
/// lengths, and those buffers must not be released until this function returns.
#[no_mangle]
pub unsafe extern "C" fn execute_artifact_v1(
    artifact_pointer: u32,
    artifact_length: u32,
    request_pointer: u32,
    request_length: u32,
) -> u32 {
    if run_is_waiting() {
        // Leave the waiting run alone; its own response is replaced by this refusal.
        reset_result();
        let (response, status) = serialize_failure_for(ABI_V1_1, "E_ABI_STATE", WAITING_MESSAGE);
        store_response(&response);
        return status;
    }
    reset_result();
    if artifact_pointer == 0 || artifact_length == 0 {
        let (response, status) = serialize_failure("E_ABI_ARTIFACT", "artifact input is empty");
        store_response(&response);
        return status;
    }
    if request_pointer == 0 || request_length == 0 {
        let (response, status) = serialize_failure("E_ABI_REQUEST", "request input is empty");
        store_response(&response);
        return status;
    }
    // The default request ceiling is enforced in `execute_typed`, once the request has said
    // whether it opts in to raised sizes.
    if artifact_length as usize > MAX_ARTIFACT_BYTES
        || request_length as usize > MAX_RAISED_REQUEST_BYTES
    {
        let (response, status) =
            serialize_failure("E_ABI_LIMIT", "input exceeds the browser ABI limit");
        store_response(&response);
        return status;
    }
    if !is_live_input(artifact_pointer, artifact_length)
        || !is_live_input(request_pointer, request_length)
    {
        let (response, status) = serialize_failure(
            "E_ABI_POINTER",
            "pointer and length must match a live allocated input buffer",
        );
        store_response(&response);
        return status;
    }
    let artifact =
        std::slice::from_raw_parts(artifact_pointer as *const u8, artifact_length as usize);
    let request = std::slice::from_raw_parts(request_pointer as *const u8, request_length as usize);
    let (response, status) = execute_artifact_request_with_status(artifact, request);
    store_response(&response);
    status
}

fn serialize_failure(code: &str, message: &str) -> (Vec<u8>, u32) {
    serialize_failure_for(ABI_V1, code, message)
}

fn serialize_failure_for(abi: AbiVersion, code: &str, message: &str) -> (Vec<u8>, u32) {
    serialize_response(
        WireResponse {
            abi,
            ok: false,
            value: None,
            stdout: None,
            steps: None,
            code: Some(code.into()),
            message: Some(message.into()),
        },
        1,
    )
}

fn store_response(response: &[u8]) {
    let slot = slot();
    let length = response.len().min(MAX_RAISED_RESPONSE_BYTES);
    slot.response.clear();
    slot.response.extend_from_slice(&response[..length]);
}

/// Answer the host call a run is waiting on. Returns 0 (finished, `ok: true`), 1 (a failure
/// envelope) or 2 (waiting on another host call); the JSON is at `result_response_ptr/len`.
///
/// # Safety
/// `pointer` must be the live buffer returned by `allocate_input` with its original length,
/// and must not be released until this function returns. The caller releases it afterwards.
#[no_mangle]
pub unsafe extern "C" fn resume_artifact_v1(pointer: u32, length: u32) -> u32 {
    reset_result();
    let (response, status) = if pointer == 0 || length == 0 {
        serialize_failure_for(ABI_V1_1, "E_ABI_REQUEST", "resume input is empty")
    } else if length as usize > MAX_RAISED_REQUEST_BYTES {
        serialize_failure_for(
            ABI_V1_1,
            "E_ABI_LIMIT",
            "input exceeds the browser ABI limit",
        )
    } else if !is_live_input(pointer, length) {
        serialize_failure_for(
            ABI_V1_1,
            "E_ABI_POINTER",
            "pointer and length must match a live allocated input buffer",
        )
    } else {
        let request = std::slice::from_raw_parts(pointer as *const u8, length as usize);
        resume_artifact_request(request)
    };
    store_response(&response);
    status
}

/// Drop a run that is waiting on a host call. Safe to call when none is waiting.
#[no_mangle]
pub extern "C" fn cancel_artifact_v1() {
    cancel_waiting_run();
}

#[no_mangle]
pub extern "C" fn result_response_ptr() -> u32 {
    slot().response.as_ptr() as usize as u32
}

#[no_mangle]
pub extern "C" fn result_response_len() -> u32 {
    slot().response.len() as u32
}

#[cfg(test)]
mod typed_abi_tests {
    use super::*;
    use guion_model::{RecordField, Type};

    fn records() -> Vec<RecordDefinition> {
        vec![RecordDefinition {
            name: "Card".into(),
            fields: vec![
                RecordField {
                    name: "title".into(),
                    ty: Type::Text,
                    labels: Vec::new(),
                },
                RecordField {
                    name: "count".into(),
                    ty: Type::Int,
                    labels: Vec::new(),
                },
            ],
        }]
    }

    #[test]
    fn wire_round_trips_every_supported_value_family() {
        let records = records();
        let mut map = TextMap::new();
        map.insert("alpha", Value::Bool(true));
        map.insert("omega", Value::Text("last".into()));
        let samples = vec![
            Value::Int(BigInt::parse("123456789012345678901234567890").unwrap()),
            Value::Float64(Float64::new(-123.5).unwrap()),
            Value::Bool(false),
            Value::Text("hello 🌱".into()),
            Value::Bytes(Shared::new(vec![0, 1, 127, 255])),
            Value::Unit,
            Value::from_list_items(vec![
                Value::Int(BigInt::from_i64(1)),
                Value::Int(BigInt::from_i64(2)),
            ]),
            Value::Map(Shared::new(map)),
            Value::Record(
                "Card".into(),
                Shared::new(vec![
                    Value::Text("A title".into()),
                    Value::Int(BigInt::from_i64(7)),
                ]),
            ),
            Value::OptionNone,
            Value::OptionSome(Box::new(Value::Text("present".into()))),
            Value::ResultOk(Box::new(Value::Int(BigInt::from_i64(3)))),
            Value::ResultErr(Box::new(Value::Text("problem".into()))),
            Value::Json(SharedJson::from_value(
                guion_json::from_str(r#"{"count":12345678901234567890,"ok":true}"#).unwrap(),
            )),
        ];

        for value in samples {
            let mut nodes = 0;
            let encoded = encode_wire_value(&value, &records, 0, &mut nodes).unwrap();
            let json = guion_json::to_vec(&encoded).unwrap();
            let parsed: WireValue = read_request(&json, WireValue::read).unwrap();
            let mut decoded_nodes = 0;
            let decoded = decode_wire_value(parsed, &records, 0, &mut decoded_nodes).unwrap();
            assert_eq!(decoded, value);
        }
    }

    #[test]
    fn wire_rejects_duplicate_record_fields_unsorted_maps_and_nonfinite_floats() {
        let records = records();
        let mut nodes = 0;
        let duplicate_record = WireValue::Record(WireRecord {
            name: "Card".into(),
            fields: vec![
                WireField {
                    name: "title".into(),
                    value: WireValue::Text("first".into()),
                },
                WireField {
                    name: "title".into(),
                    value: WireValue::Int("1".into()),
                },
            ],
        });
        assert_eq!(
            decode_wire_value(duplicate_record, &records, 0, &mut nodes)
                .unwrap_err()
                .code,
            "E_ABI_VALUE"
        );

        let mut nodes = 0;
        let unsorted_map = WireValue::Map(vec![
            WireMapEntry {
                key: "z".into(),
                value: WireValue::Unit,
            },
            WireMapEntry {
                key: "a".into(),
                value: WireValue::Unit,
            },
        ]);
        assert_eq!(
            decode_wire_value(unsorted_map, &records, 0, &mut nodes)
                .unwrap_err()
                .code,
            "E_ABI_VALUE"
        );

        let mut nodes = 0;
        assert_eq!(
            decode_wire_value(
                WireValue::Float64("7ff0000000000000".into()),
                &records,
                0,
                &mut nodes,
            )
            .unwrap_err()
            .code,
            "E_ABI_VALUE"
        );
    }

    #[test]
    fn float64_wire_keeps_signed_zero_and_finite_edge_bits_exact() {
        for bits in [0, 0x8000_0000_0000_0000, 1, 0x7fef_ffff_ffff_ffff] {
            let original = Value::Float64(Float64::new(f64::from_bits(bits)).unwrap());
            let mut nodes = 0;
            let encoded = encode_wire_value(&original, &[], 0, &mut nodes).unwrap();
            assert!(
                matches!(encoded, WireValue::Float64(ref hex) if hex == &format!("{bits:016x}"))
            );
            let json = guion_json::to_vec(&encoded).unwrap();
            let wire: WireValue = read_request(&json, WireValue::read).unwrap();
            let mut nodes = 0;
            let decoded = decode_wire_value(wire, &[], 0, &mut nodes).unwrap();
            let Value::Float64(decoded) = decoded else {
                panic!("Float64 wire value changed type");
            };
            assert_eq!(decoded.get().to_bits(), bits);
        }
    }

    #[test]
    fn runtime_resource_values_are_not_transferable() {
        let mut nodes = 0;
        let error = encode_wire_value(
            &Value::NativeResource(Shared::new(guion_model::NativeResourceValue::new(
                "test", 1, 1,
            ))),
            &[],
            0,
            &mut nodes,
        )
        .unwrap_err();
        assert_eq!(error.code, "E_ABI_VALUE_UNSUPPORTED");
    }
}
