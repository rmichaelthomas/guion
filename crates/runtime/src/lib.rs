use guion_model::{
    Artifact, BigInt, ExternalFunction, FileErrorValue, Float64, GrantHint, HigherOrderKind,
    HttpErrorValue, JsonErrorValue, NativeResourceValue, Op, RuntimeError, ShareAcrossThreads,
    Shared, SharedJson, SharedText, Span, TaskErrorValue, TextMap, Type, Value,
};
use guion_vm_core::ordering::{
    apply_sort_order, consume_sort_step, sort_allocation, sort_allocation_of, stable_sort_order,
    SortKey,
};
pub use guion_vm_core::CancellationToken;
use guion_vm_core::{
    build_register_programs, charge_allocation, check_call_depth, cloned_value_allocation,
    finish_json_value, finish_measured_json, host_function_name, map_clone_allocation,
    new_vm_frame, opcode_profile_name, shared_json_push_local_allocation,
    shared_json_set_local_allocation, value_matches, verify, Budget, FrameStart, HostCallAnswer,
    HostOpContext, OutputStream, RegisterPrograms, RuntimeProfileCounters, VmFrame, VmHost,
    VmLimits,
};
pub use guion_vm_core::{
    live_memory, set_freed_page_return, set_live_memory_probe, set_live_memory_shared,
    set_thread_memory_release,
};
use std::{
    cmp::Ordering as CmpOrdering,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Write as IoWrite,
    mem::size_of,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
mod compress;
mod entry_work;
mod frames_ops;
mod fs_ops;
mod grants;
mod label_run;
mod tar;
pub(crate) use guion_vm_core::zip;
mod zip_ops;
pub use grants::{
    DenialRecord, GrantAnswer, GrantAnswerRecord, GrantAsker, GrantBroker, GrantKind, GrantRequest,
};
use guion_vm_core::labels::{LabelCarrier, LabelPlan, LabelState};
pub use guion_vm_core::labels::{LabelRule, LabelRules};
mod native_arena;
mod native_constants;
#[cfg_attr(not(feature = "jit"), allow(dead_code))]
mod native_paths;
mod native_rows;
mod replay_skip;
pub use native_arena::native_safepoint_reclamations;
use native_arena::*;
#[cfg(feature = "jit")]
#[doc(hidden)]
pub use native_backend::live_native_modules;
#[cfg(feature = "jit")]
#[doc(hidden)]
pub use native_backend::COMPILE_VALUE_BOUND_LOOPS;
use native_constants::NativeConstants;
use native_paths::*;
use native_rows::*;
mod http_client;
mod http_stream;
mod json_decode;
use http_client::*;
use json_decode::*;

mod native_backend;
mod net_ops;
pub mod parquet;
mod platform;
mod process_ops;
#[cfg(feature = "python-interop")]
pub mod python_bridge;
pub mod stdlib_data;
pub mod stdlib_services;
mod write_turns;
use guion_vm_core::{
    entropy_error_value, file_error_result, http_error, runtime_service_resource,
    service_result_value,
};

mod background;
mod entropy;
mod signing;
mod stdin_ops;
mod tape;
mod tasks;
pub use entropy::{EntropySource, ENTROPY_MAX_BYTES};
use native_backend::{
    decode_inline_native_record, encode_inline_native_record, native_inline_record,
    native_record_has_native_layout, native_record_words, NativeArrayView, NativeBackend,
    NativeCode, NativeFloatList, NativeHandleList, NativeIntList, NativeOutcome, NativeRecord,
    NativeScratch, NativeSymbols, NativeTaggedValue, NATIVE_CONSTANT_HANDLE_BASE,
    NATIVE_INLINE_LIST_ITEMS, NATIVE_TAGGED_OPTION_NONE, NATIVE_TAGGED_OPTION_SOME,
    NATIVE_TAGGED_RESULT_ERR, NATIVE_TAGGED_RESULT_OK,
};
pub use tape::TapeMode;

#[cfg(test)]
mod native_inline_arena_tests {
    use super::{
        Budget, CancellationToken, NativeIntList, NativeListArena, NativeTaggedValue, Value,
        NATIVE_TAGGED_OPTION_SOME, NATIVE_TAGGED_RESULT_OK,
    };

    #[test]
    fn inline_list_addresses_and_values_survive_arena_growth() {
        let mut arena = NativeListArena::new(std::ptr::null(), 10000, 10000, 0, None);
        let first = arena
            .allocate_inline_int(&[10, 20, 30], 1, 99)
            .cast::<NativeIntList>();
        for value in 0..1000 {
            let current = arena
                .allocate_inline_int(&[value, value + 1], 0, value + 2)
                .cast::<NativeIntList>();
            let descriptor = unsafe { &*current };
            assert_eq!(unsafe { *descriptor.data }, value + 2);
        }
        let descriptor = unsafe { &*first };
        assert_eq!(
            unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) },
            &[10, 99, 30]
        );
    }

    fn tagged_value_template() -> NativeTaggedValue {
        NativeTaggedValue {
            kind: 1,
            payload_tag: 1,
            payload: 7,
            clone_charge_bytes: 0,
        }
    }

    #[test]
    fn earlier_handles_stay_usable_across_later_arena_calls() {
        // The pattern generated code follows: hold several raw handles, let the host call
        // `&mut self` arena methods, then read and write through the earlier handles.
        let budget = Budget::new(1_000_000, 1_000_000, CancellationToken::new(), None);
        let mut arena = NativeListArena::new(&budget, 10000, 10000, 0, None);
        let mut tagged = Vec::new();
        for index in 0..300 {
            tagged.push(
                arena
                    .store_native_tagged_value(NATIVE_TAGGED_RESULT_OK, 1, index)
                    .unwrap(),
            );
        }
        let mut ints = Vec::new();
        for index in 0..300_i64 {
            ints.push(
                arena
                    .allocate_inline_int(&[index, index + 1], 0, index + 2)
                    .cast::<NativeIntList>(),
            );
        }
        let boxed = arena
            .store_native_list_field(
                &Value::List(guion_model::Shared::new(vec![Value::Text("a".into())])),
                &guion_model::Type::Text,
            )
            .unwrap();
        // Several `&mut self` calls after the handles were issued.
        for index in 0..64 {
            arena.ensure_tagged_capacity_for(1).unwrap();
            arena
                .store_tagged_descriptor(tagged_value_template())
                .unwrap();
            arena.allocate_inline_int(&[index], 0, index);
            assert!(arena.native_value_handle_exists(tagged[(index as usize) % 300]));
        }
        assert!(arena.native_value_handle_exists(boxed));
        // Write through the earlier tagged handles (the clone-charge cache) and read them back.
        for (index, handle) in tagged.iter().enumerate() {
            let expected = std::mem::size_of::<Value>();
            assert_eq!(arena.tagged_clone_charge_bytes(*handle), Some(expected));
            let descriptor = arena.tagged_value(*handle).unwrap();
            assert_eq!(descriptor.payload, index as i64);
        }
        // Write through the earlier inline-int descriptors, as native code does.
        for (index, pointer) in ints.iter().enumerate() {
            let data = unsafe { (**pointer).data };
            unsafe { data.write(-(index as i64)) };
        }
        for (index, pointer) in ints.iter().enumerate() {
            let descriptor = unsafe { &**pointer };
            assert_eq!(unsafe { *descriptor.data }, -(index as i64));
            assert_eq!(unsafe { *descriptor.data.add(1) }, index as i64 + 1);
        }
    }

    #[test]
    fn list_fields_of_records_and_lists_keep_their_addresses() {
        let budget = Budget::new(1_000_000, 1_000_000, CancellationToken::new(), None);
        let mut arena = NativeListArena::new(&budget, 10000, 10000, 0, None);
        let ints = Value::List(guion_model::Shared::new(vec![
            Value::Int(guion_model::BigInt::from_i64(1)),
            Value::Int(guion_model::BigInt::from_i64(2)),
        ]));
        let floats = Value::Float64List(guion_model::Shared::new(vec![guion_model::Float64::new(
            1.5,
        )
        .unwrap()]));
        let mut handles = Vec::new();
        for _ in 0..50 {
            handles.push((
                arena
                    .store_native_list_field(&ints, &guion_model::Type::Int)
                    .unwrap(),
                arena
                    .store_native_list_field(&floats, &guion_model::Type::Float64)
                    .unwrap(),
            ));
        }
        for (int_handle, float_handle) in handles {
            let list = arena.int_list(int_handle).unwrap();
            assert_eq!(
                unsafe { std::slice::from_raw_parts(list.data, list.len) },
                &[1, 2]
            );
            let list = arena.float_list(float_handle).unwrap();
            assert_eq!(
                unsafe { std::slice::from_raw_parts(list.data, list.len) },
                &[1.5_f64.to_bits()]
            );
        }
    }

    #[test]
    fn native_records_read_back_through_their_handles() {
        let source = r#"
record Row:
    id: Int
    scores: List[Int]
    weights: List[Float64]

fn main() -> Int:
    return 0
"#;
        let artifact = guion_compiler::compile("record-arena.gu", source).expect("compiles");
        let budget = std::sync::Arc::new(Budget::new(
            1_000_000,
            1_000_000,
            CancellationToken::new(),
            None,
        ));
        let mut arena = NativeListArena::new(&*budget, 10000, 10000, 0, None);
        arena.attach_runtime_context(
            std::ptr::null_mut(),
            std::sync::Arc::new(artifact),
            std::sync::Arc::new(crate::NativeConstants::default()),
            budget.clone(),
            guion_vm_core::VmLimits::default(),
        );
        let mut handles = Vec::new();
        for id in 0..40_i64 {
            let fields = guion_model::Shared::new(vec![
                Value::Int(guion_model::BigInt::from_i64(id)),
                Value::List(guion_model::Shared::new(vec![Value::Int(
                    guion_model::BigInt::from_i64(id * 2),
                )])),
                Value::Float64List(guion_model::Shared::new(vec![guion_model::Float64::new(
                    id as f64,
                )
                .unwrap()])),
            ]);
            handles.push(
                arena
                    .store_native_record_value(0, "Row".into(), fields)
                    .expect("record is stored"),
            );
        }
        for (id, handle) in handles.iter().enumerate() {
            let (record, _) = arena.native_record(*handle).unwrap();
            let words = unsafe { std::slice::from_raw_parts(record.fields, record.len) };
            assert_eq!(words[0], id as i64);
            let scores = arena.int_list(words[1]).unwrap();
            assert_eq!(unsafe { *scores.data }, id as i64 * 2);
            let weights = arena.float_list(words[2]).unwrap();
            assert_eq!(unsafe { *weights.data }, (id as f64).to_bits());
        }
    }

    #[test]
    fn boxed_handle_list_reads_back_through_its_address() {
        let budget = Budget::new(100000, 100000, CancellationToken::new(), None);
        let mut arena = NativeListArena::new(&budget, 10000, 10000, 0, None);
        let small = arena
            .store_native_text_list(vec!["a".into(), "b".into()])
            .unwrap();
        let large = arena
            .store_native_text_list((0..40).map(|i| i.to_string().into()).collect())
            .unwrap();
        for handle in [small, large] {
            let list = arena.handle_list(handle).unwrap();
            let items = unsafe { std::slice::from_raw_parts(list.data, list.len) };
            assert!(items.iter().all(|item| *item > 0));
        }
    }

    #[test]
    fn tagged_value_arena_uses_inline_storage_and_stable_overflow_growth() {
        let mut arena = NativeListArena::new(std::ptr::null(), 10000, 10000, 0, None);
        let value = || NativeTaggedValue {
            kind: 1,
            payload_tag: 1,
            payload: 7,
            clone_charge_bytes: 0,
        };

        let first_handle = arena.store_tagged_descriptor(value()).unwrap();
        for _ in 1..8 {
            arena.store_tagged_descriptor(value()).unwrap();
        }
        assert!(arena.tagged_values.is_empty());
        let first_descriptor =
            arena.tagged_value(first_handle).unwrap() as *const NativeTaggedValue;
        arena.store_tagged_descriptor(value()).unwrap();
        assert_eq!(arena.tagged_values.len(), 1);
        assert_eq!(arena.tagged_values[0].capacity(), 256);
        assert_eq!(
            arena.tagged_value(first_handle).unwrap() as *const NativeTaggedValue,
            first_descriptor
        );
    }

    #[test]
    fn tagged_value_creation_defers_recursive_clone_charge_estimation() {
        let budget = Budget::new(1000, 10000, CancellationToken::new(), None);
        let mut arena = NativeListArena::new(&budget, 10000, 10000, 0, None);
        let payload = Value::Record(
            "EventLine".into(),
            guion_model::Shared::new(vec![Value::Text("record payload".into())]),
        );
        let payload_handle = arena.store_value(payload.clone()).unwrap();
        assert!(arena.native_value_handle_exists(payload_handle));
        let handle = arena
            .store_native_tagged_value(NATIVE_TAGGED_RESULT_OK, 4, payload_handle)
            .unwrap();

        let expected = std::mem::size_of::<Value>() + super::cloned_value_allocation(&payload);
        assert_eq!(arena.tagged_value(handle).unwrap().clone_charge_bytes, 0);
        assert_eq!(arena.tagged_clone_charge_bytes(handle), Some(expected));
        assert_eq!(
            arena.tagged_value(handle).unwrap().clone_charge_bytes,
            expected as u64
        );
    }

    #[test]
    fn native_scalar_tagged_values_cache_exact_clone_charge_at_creation() {
        let budget = Budget::new(1000, 10000, CancellationToken::new(), None);
        let mut arena = NativeListArena::new(&budget, 1000, 10000, 0, None);
        let expected = std::mem::size_of::<Value>() as u64;
        for (kind, payload_tag, payload) in [
            (NATIVE_TAGGED_RESULT_OK, 1, 42),
            (NATIVE_TAGGED_OPTION_SOME, 2, 1.5_f64.to_bits() as i64),
            (NATIVE_TAGGED_OPTION_SOME, 3, 1),
        ] {
            let handle = arena
                .store_native_tagged_value(kind, payload_tag, payload)
                .expect("native scalar tagged value is stored");
            assert_eq!(
                arena.tagged_value(handle).unwrap().clone_charge_bytes,
                expected
            );
            assert_eq!(
                arena.tagged_clone_charge_bytes(handle),
                Some(expected as usize)
            );
        }
    }
}

const MAX_EFFECT_REPORT_ENTRIES: usize = 1024;
const MAX_EFFECT_TARGET_CHARS: usize = 256;
const DEFAULT_ALLOCATION_LIMIT_BYTES: usize = 256 * 1024 * 1024;
/// How many `parallel_map` workers a project gets unless it raises the limit. Independent of the
/// core count: a worker waiting on the network does not use a core.
pub const DEFAULT_WORKER_CEILING: usize = 64;
/// The most `[runtime] max_parallelism` may ask for.
pub const MAX_WORKER_CEILING: usize = 1024;

/// Why a host function failed. The message reaches the program as `R_HOST_CALL_FAILED`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostFunctionError {
    message: String,
}

impl HostFunctionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for HostFunctionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for HostFunctionError {}

type HostFunctionBox = Box<dyn FnMut(&[Value]) -> Result<Value, HostFunctionError> + Send>;

struct HostFunctionSlot(HostFunctionBox);

impl std::fmt::Debug for HostFunctionSlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("HostFunction")
    }
}

type HostFunctionClosure = Arc<std::sync::Mutex<HostFunctionSlot>>;
pub(crate) type HostFunctionTable = Arc<std::sync::Mutex<HashMap<String, HostFunctionClosure>>>;

/// `namespace:function`: the namespace is parts of `[a-z][a-z0-9_]*` joined by `.`, the function
/// is one such part. The same rule the compiler applies to an `extern host` target.
fn host_function_name_is_valid(name: &str) -> bool {
    fn part(part: &str) -> bool {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }
    name.split_once(':')
        .is_some_and(|(namespace, function)| namespace.split('.').all(part) && part(function))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    ProgramOutput,
    ProgramErrorOutput,
    FileRead,
    FileWrite,
    HttpRequest,
    PythonCall,
    HostCall,
    EnvironmentRead,
    ClockRead,
    ClockSleep,
    ProcessSpawn,
    NetworkSocket,
    StdinRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOutcome {
    Started,
    Returned,
    ReturnedError,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectRecord {
    pub kind: EffectKind,
    pub target: String,
    pub target_truncated: bool,
    pub outcome: EffectOutcome,
}

#[derive(Clone, Debug)]
pub struct HostPolicy {
    pub instruction_limit: u64,
    /// Cumulative estimated guest-data allocations allowed during one invocation.
    /// Interpreter/JIT frames, operand stacks, and scalar arithmetic temporaries are excluded.
    pub allocation_limit_bytes: usize,
    pub call_depth_limit: usize,
    pub output_limit_bytes: usize,
    /// Write each `print` and `print_err` to the process's standard output or error as it
    /// happens, instead of keeping it for `take_output`. `output_limit_bytes` still counts every
    /// streamed byte. A closed pipe is `R_OUTPUT_CLOSED`. Off by default.
    pub streaming_output: bool,
    pub max_integer_digits: usize,
    pub max_text_bytes: usize,
    pub max_collection_items: usize,
    pub max_parallelism: usize,
    pub file_root: Option<PathBuf>,
    pub additional_file_roots: Vec<PathBuf>,
    /// Virtual path prefixes mapped to independently granted, root-confined file areas.
    pub file_root_aliases: HashMap<String, PathBuf>,
    pub allow_file_read: bool,
    pub allow_file_write: bool,
    pub max_file_bytes: usize,
    /// The longest line `stdin_read_line` returns, in bytes without the line ending. From
    /// `[runtime] stdin_line_limit_bytes`.
    pub stdin_line_limit_bytes: usize,
    /// Ceiling on the bytes any inflate path may produce: `gzip_decompress`, `zlib_decompress`,
    /// the streamed file variants and `tar_read`. From `[runtime] decompress_limit_bytes`.
    pub decompress_limit_bytes: usize,
    pub arguments: Vec<String>,
    pub allowed_environment_variables: HashSet<String>,
    /// Whether wall-clock reads are explicitly granted to the guest.
    pub allow_clock: bool,
    /// Host functions (`namespace:function`) the program may call. Registering a function with
    /// the instance never grants it; empty by default.
    pub allowed_host_functions: HashSet<String>,
    /// Optional fixed Unix-millisecond value for deterministic embedders and tests.
    pub clock_unix_time_ms_override: Option<i64>,
    /// Replacement for the OS entropy source behind `crypto_random_bytes`, for embedders and
    /// tests. Not reachable from guest code, `guion.toml` or the command line; `None` means the
    /// operating system's generator.
    pub entropy_source: Option<EntropySource>,
    /// Default level for `log_open(root, "")`, from `[log] level` in `guion.toml`; `None` means
    /// `info`.
    pub log_level: Option<String>,
    #[cfg(feature = "python-interop")]
    pub python_interpreter: Option<PathBuf>,
    #[cfg(feature = "python-interop")]
    pub python_timeout: Duration,
    pub allowed_http_hosts: HashSet<String>,
    pub http_timeout: Duration,
    pub max_http_request_bytes: usize,
    pub max_http_response_bytes: usize,
    /// The most a response read as it arrives may hold in all, as sent and as decoded.
    pub max_http_stream_bytes: usize,
    pub max_http_redirects: usize,
    /// Exact command names `process_run` may start; empty denies every command.
    pub allowed_commands: HashSet<String>,
    pub process_timeout: Duration,
    pub max_process_output_bytes: usize,
    /// Exact `host:port` (or `host:*`) entries sockets may connect or send to.
    pub allowed_connect: HashSet<String>,
    /// Exact `host:port` (or `host:*`) entries sockets may bind.
    pub allowed_bind: HashSet<String>,
    /// The longest a socket call waits; one that asks for longer waits this long. An hour by default, so that a server can wait for
    /// its next client as long as it likes to. A send waits at most 30 seconds, or this if less.
    pub max_socket_timeout: Duration,
    pub max_socket_read_bytes: usize,
    /// Optional route to put one plain question to a person when an effect lacks a grant.
    /// `None` for tests, replays and agents: a missing grant is then simply a denial.
    pub broker: Option<std::sync::Arc<GrantBroker>>,
    /// The moment a `try_parallel_map` item must stop by, if it has a deadline. Set only on the
    /// copy of the policy a worker uses; every blocking host call waits no longer than what is left.
    pub deadline: Option<std::time::Instant>,
    /// Denied effects, shared by every copy of this policy (including parallel workers).
    pub denials: std::sync::Arc<std::sync::Mutex<Vec<DenialRecord>>>,
    /// Grants a person gave at a question, kept so a recording can name where they came from.
    pub answers: std::sync::Arc<std::sync::Mutex<Vec<GrantAnswerRecord>>>,
    /// Data terms the run is held to: where labelled data may go. They come from whoever runs the
    /// program; nothing in the program or its `guion.toml` can supply or change them. A run with
    /// terms uses the interpreter only; `None` follows no labels and costs nothing.
    pub terms: Option<std::sync::Arc<LabelRules>>,
    /// Set by the runtime while an effect goes to a place worked out from data that the terms keep
    /// out of messages: nobody is asked about it, and records do not name it.
    #[doc(hidden)]
    pub quiet: bool,
}
impl Default for HostPolicy {
    fn default() -> Self {
        Self {
            instruction_limit: 2_000_000,
            allocation_limit_bytes: DEFAULT_ALLOCATION_LIMIT_BYTES,
            call_depth_limit: 128,
            output_limit_bytes: 1_000_000,
            streaming_output: false,
            max_integer_digits: 4096,
            max_text_bytes: 16 * 1024 * 1024,
            max_collection_items: 1_000_000,
            deadline: None,
            max_parallelism: DEFAULT_WORKER_CEILING,
            file_root: None,
            additional_file_roots: Vec::new(),
            file_root_aliases: HashMap::new(),
            allow_file_read: false,
            allow_file_write: false,
            max_file_bytes: 16 * 1024 * 1024,
            stdin_line_limit_bytes: 1024 * 1024,
            decompress_limit_bytes: 1024 * 1024 * 1024,
            arguments: Vec::new(),
            allowed_environment_variables: HashSet::new(),
            allow_clock: false,
            allowed_host_functions: HashSet::new(),
            clock_unix_time_ms_override: None,
            entropy_source: None,
            log_level: None,
            #[cfg(feature = "python-interop")]
            python_interpreter: None,
            #[cfg(feature = "python-interop")]
            python_timeout: Duration::from_secs(15),
            allowed_http_hosts: HashSet::new(),
            http_timeout: Duration::from_secs(15),
            max_http_request_bytes: 1024 * 1024,
            max_http_response_bytes: 16 * 1024 * 1024,
            max_http_stream_bytes: 64 * 1024 * 1024,
            max_http_redirects: 5,
            allowed_commands: HashSet::new(),
            process_timeout: Duration::from_secs(30),
            max_process_output_bytes: 16 * 1024 * 1024,
            allowed_connect: HashSet::new(),
            allowed_bind: HashSet::new(),
            max_socket_timeout: Duration::from_secs(60 * 60),
            max_socket_read_bytes: 1024 * 1024,
            broker: None,
            denials: Default::default(),
            answers: Default::default(),
            terms: None,
            quiet: false,
        }
    }
}
impl HostPolicy {
    /// Hold the run to these data terms (see [`HostPolicy::terms`]).
    pub fn with_terms(mut self, rules: LabelRules) -> Self {
        self.terms = Some(std::sync::Arc::new(rules));
        self
    }

    /// Turns write-through output on or off (see [`HostPolicy::streaming_output`]).
    pub fn with_streaming_output(mut self, streaming: bool) -> Self {
        self.streaming_output = streaming;
        self
    }

    pub fn with_file_access(mut self, root: impl Into<PathBuf>, read: bool, write: bool) -> Self {
        self.file_root = Some(root.into());
        self.allow_file_read = read;
        self.allow_file_write = write;
        self
    }
    /// Add a secondary relative-path root. Reads search the primary root first;
    /// writes and Python bridge relative paths use the last granted root.
    pub fn with_additional_file_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.additional_file_roots.push(root.into());
        self
    }
    /// Map a virtual relative-path prefix (for example `std` or `pkg:codec`)
    /// to its own granted root. Paths under that prefix never fall through to
    /// the project root or another additional root.
    pub fn with_file_root_alias(
        mut self,
        alias: impl Into<String>,
        root: impl Into<PathBuf>,
    ) -> Self {
        self.file_root_aliases.insert(alias.into(), root.into());
        self
    }
    pub fn with_arguments(mut self, arguments: Vec<String>) -> Self {
        self.arguments = arguments;
        self
    }
    /// Allow the program to call the host function `name` (`namespace:function`). Registering
    /// the function with the instance does not allow it; this does.
    pub fn with_host_function(mut self, name: impl Into<String>) -> Self {
        self.allowed_host_functions.insert(name.into());
        self
    }
    /// Allow the program to call each of these host functions (`namespace:function`).
    pub fn with_host_functions<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_host_functions
            .extend(names.into_iter().map(Into::into));
        self
    }
    pub fn with_clock_access(mut self) -> Self {
        self.allow_clock = true;
        self
    }
    /// Grant clock access and provide a fixed Unix-millisecond value.
    pub fn with_clock_unix_time_ms(mut self, unix_time_ms: i64) -> Self {
        self.allow_clock = true;
        self.clock_unix_time_ms_override = Some(unix_time_ms);
        self
    }
    /// Pin the entropy source, replacing the OS generator for this policy only.
    pub fn with_entropy_source(mut self, source: EntropySource) -> Self {
        self.entropy_source = Some(source);
        self
    }
    #[cfg(feature = "python-interop")]
    pub fn with_python(mut self, interpreter: impl Into<PathBuf>, timeout: Duration) -> Self {
        self.python_interpreter = Some(interpreter.into());
        self.python_timeout = timeout;
        self
    }
    pub fn with_network_hosts<I, S>(
        mut self,
        hosts: I,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.allowed_http_hosts = hosts
            .into_iter()
            .map(|host| host.as_ref().trim_end_matches('.').to_ascii_lowercase())
            .collect();
        self.http_timeout = timeout;
        self.max_http_response_bytes = max_response_bytes;
        self
    }
}

pub struct Runtime {
    tape: Option<TapeMode>,
    tape_redact: Vec<String>,
    native_enabled: bool,
    native_whole_program_entry: bool,
    runtime_profile_enabled: bool,
    runtime_profile_sampled: bool,
}

/// The longest `sleep_ms` accepts: one day.
const MAX_SLEEP_MS: i64 = 86_400_000;
/// The longest stretch `sleep_ms` waits before it looks at the stop flag and the signal state.
const SLEEP_SLICE_MS: u64 = 10;

/// Waits at least `milliseconds`, in slices of at most [`SLEEP_SLICE_MS`], and gives up early
/// when `stopped` says so or when a signal the program polls for arrives (the program reads it
/// with `signal_poll`). Each arrival ends at most one sleep early on each thread: every task that
/// is sleeping, or sleeps next, wakes once for it, but a signal that already woke a sleep on this
/// thread, or that `signal_poll` read, does not end the next one. Returns whether the full time
/// passed.
fn sleep_in_slices(milliseconds: u64, stopped: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(milliseconds);
    loop {
        if stopped() || process_ops::take_signal_wake() {
            return false;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return true;
        }
        thread::sleep((deadline - now).min(std::time::Duration::from_millis(SLEEP_SLICE_MS)));
    }
}

fn current_unix_time_ms() -> Result<i64, String> {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis())
            .map_err(|_| "system clock is outside the supported millisecond range".into()),
        Err(error) => {
            let milliseconds = i64::try_from(error.duration().as_millis()).map_err(|_| {
                "system clock is outside the supported millisecond range".to_string()
            })?;
            Ok(-milliseconds)
        }
    }
}

#[cfg(unix)]
fn local_date_from_unix_time_ms(unix_time_ms: i64) -> Result<(i32, i32, i32), String> {
    let seconds = unix_time_ms.div_euclid(1_000);
    let timestamp = libc::time_t::try_from(seconds)
        .map_err(|_| "timestamp is outside the host local-time range".to_string())?;
    // localtime_r writes to the supplied tm and does not expose shared static storage.
    let mut local = unsafe { std::mem::zeroed::<libc::tm>() };
    if unsafe { libc::localtime_r(&timestamp, &mut local) }.is_null() {
        return Err("host could not convert the timestamp to local time".into());
    }
    let year = local
        .tm_year
        .checked_add(1_900)
        .ok_or_else(|| "local year is outside the supported range".to_string())?;
    let month = local
        .tm_mon
        .checked_add(1)
        .ok_or_else(|| "local month is outside the supported range".to_string())?;
    Ok((year, month, local.tm_mday))
}

#[cfg(windows)]
fn local_date_from_unix_time_ms(unix_time_ms: i64) -> Result<(i32, i32, i32), String> {
    platform::windows_local_date(unix_time_ms)
}

#[cfg(not(any(unix, windows)))]
fn local_date_from_unix_time_ms(_unix_time_ms: i64) -> Result<(i32, i32, i32), String> {
    Err("local date lookup is not supported on this platform".into())
}

/// The text and byte constants native code addresses by handle. They depend only on the
/// artifact, so an instance builds the table once, not on every native entry.
fn native_constant_table(artifact: &Artifact) -> Arc<NativeConstants> {
    #[cfg(test)]
    ARTIFACT_SCAN_TALLY.with(|scans| scans.set(scans.get() + 1));
    Arc::new(NativeConstants::literals(artifact))
}

fn share_artifact(artifact: Artifact) -> Arc<Artifact> {
    Arc::new(artifact)
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}
impl Runtime {
    /// A runtime that compiles eligible functions to machine code. Built without the `jit`
    /// feature, it is the same as [`Runtime::vm_only`].
    pub fn new() -> Self {
        Self {
            tape: None,
            tape_redact: Vec::new(),
            native_enabled: cfg!(feature = "jit"),
            native_whole_program_entry: false,
            runtime_profile_enabled: false,
            runtime_profile_sampled: false,
        }
    }

    /// Create a runtime that always uses the verified bytecode VM.
    /// This is useful for reproducible backend comparisons and diagnosis.
    pub fn vm_only() -> Self {
        Self {
            tape: None,
            tape_redact: Vec::new(),
            native_enabled: false,
            native_whole_program_entry: false,
            runtime_profile_enabled: false,
            runtime_profile_sampled: false,
        }
    }

    /// Enable diagnostic execution counters for the latest guest invocation.
    /// This adds instrumentation and should be used only for untimed profiles.
    /// The first function invoked is the only one this runtime will invoke, as for a program
    /// run from its entry point, so nothing it cannot reach needs native code.
    /// Record every host operation to a tape, or replay a tape with no access to the outside
    /// world. Both run on the bytecode VM, so the host operations go through one place in a
    /// fixed order, and `parallel_map` is limited to one worker.
    pub fn with_tape(mut self, mode: TapeMode) -> Self {
        self.native_enabled = false;
        self.tape = Some(mode);
        self
    }

    /// Hosts and paths whose calls keep their place on a recorded tape but not their results.
    pub fn with_tape_redactions(mut self, patterns: Vec<String>) -> Self {
        self.tape_redact = patterns;
        self
    }

    pub fn with_whole_program_entry(mut self) -> Self {
        self.native_whole_program_entry = true;
        self
    }

    pub fn with_runtime_profile(mut self) -> Self {
        self.runtime_profile_enabled = true;
        self.runtime_profile_sampled = false;
        self
    }

    /// Enable sampled attribution with reduced per-instruction instrumentation.
    pub fn with_sampled_runtime_profile(mut self) -> Self {
        self.runtime_profile_enabled = true;
        self.runtime_profile_sampled = true;
        self
    }
    /// Make a fresh instance of the program `prototype` was loaded from, with its own state,
    /// limits and tape, that shares the prototype's verified and register-compiled artifact and
    /// its machine code. Loading verifies and compiles the whole program, which costs far more
    /// than running one small test, so a test runner loads once, calls
    /// [`Prototype::prepare`], and forks an instance per test. The policy must have the
    /// same limits as the prototype's (machine code is built for them).
    pub fn fork(
        &self,
        prototype: &Prototype,
        mut policy: HostPolicy,
    ) -> Result<Instance, RuntimeError> {
        let prototype = &prototype.0;
        let artifact = Arc::clone(&prototype.artifact);
        let tape = match &self.tape {
            Some(mode) => Some(Arc::new(tape::Tape::open(
                mode,
                prototype.program_hash.as_ref().clone(),
                &self.tape_redact,
            )?)),
            None => None,
        };
        apply_build_limits(&artifact, &mut policy);
        let labels =
            label_run::forked_label_state(&artifact, &policy, prototype.labels.as_deref())?;
        let mut database_roots = Vec::with_capacity(
            1 + policy.additional_file_roots.len() + policy.file_root_aliases.len(),
        );
        if let Some(root) = &policy.file_root {
            database_roots.push(root.clone());
        }
        database_roots.extend(policy.additional_file_roots.iter().cloned());
        database_roots.extend(policy.file_root_aliases.values().cloned());
        Ok(Instance {
            program_hash: Arc::clone(&prototype.program_hash),
            host_functions: HostFunctionTable::default(),
            tape,
            tape_lane: String::new(),
            parallel_calls: 0,
            parallel_effects: BTreeMap::new(),
            artifact,
            native_constants: Arc::clone(&prototype.native_constants),
            registers: Arc::clone(&prototype.registers),
            native: None,
            // Labels are followed by the interpreter alone.
            native_code: if labels.is_some() {
                None
            } else {
                prototype.native_code.clone()
            },
            native_enabled: self.native_enabled && labels.is_none(),
            native_whole_program_entry: self.native_whole_program_entry,
            native_compile_attempted: prototype.native_compile_attempted,
            runtime_profile_enabled: self.runtime_profile_enabled,
            runtime_profile_sampled: self.runtime_profile_sampled,
            runtime_profile_metrics: None,
            native_calls: Arc::new(AtomicUsize::new(0)),
            native_deoptimizations: Arc::new(AtomicUsize::new(0)),
            native_deoptimization_sites: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            native_compilations: Arc::new(AtomicUsize::new(0)),
            native_entry_copy_dominated: Vec::new(),
            entry_plans: Vec::new(),
            native_declined: Vec::new(),
            native_entry_work: Vec::new(),
            recent_results: Vec::new(),
            readers: stdlib_data::FileReaderRegistry::new(usize::MAX, policy.max_file_bytes),
            sockets: net_ops::SocketTable::default(),
            databases: stdlib_services::DatabaseRegistry::with_roots(
                database_roots,
                policy.max_file_bytes,
                policy.max_collection_items,
                stdlib_services::SQLITE_BUSY_DEADLINE_MS,
            ),
            http: None,
            toml_documents: stdlib_services::TomlRegistry::new(policy.max_text_bytes),
            xml_documents: guion_vm_core::xml_host::XmlRegistry::new(),
            policy,
            output: String::new(),
            program_stderr: String::new(),
            streamed_bytes: 0,
            replay_skip_stdout: replay_skip::ReplaySkip::default(),
            replay_skip_stderr: replay_skip::ReplaySkip::default(),
            closed: false,
            steps_used: 0,
            limit_refused: false,
            worker_threads: HashSet::new(),
            cancelled: None,
            #[cfg(feature = "python-interop")]
            python_bridge: None,
            host_stderr: String::new(),
            effect_report: Vec::new(),
            omitted_effects: 0,
            python_native_image_observation: "not_used".into(),
            python_native_images: Vec::new(),
            together: tasks::Together::default(),
            channels: Arc::new(tasks::ChannelTable::default()),
            processes: background::ProcessTable::default(),
            labels,
        })
    }

    pub fn load(&self, artifact: Artifact, policy: HostPolicy) -> Result<Instance, RuntimeError> {
        self.load_keeping_hash(artifact, policy, false)
    }

    /// Load a program to fork instances from (see [`Runtime::fork`]). The program is verified
    /// and prepared once here; each fork skips that work.
    pub fn load_prototype(
        &self,
        artifact: Artifact,
        policy: HostPolicy,
    ) -> Result<Prototype, RuntimeError> {
        self.load_keeping_hash(artifact, policy, true)
            .map(Prototype)
    }

    fn load_keeping_hash(
        &self,
        artifact: Artifact,
        mut policy: HostPolicy,
        keep_hash: bool,
    ) -> Result<Instance, RuntimeError> {
        verify(&artifact)?;
        let program_hash = if keep_hash || self.tape.is_some() {
            tape::program_hash(&artifact)
        } else {
            String::new()
        };
        let tape = match &self.tape {
            Some(mode) => Some(Arc::new(tape::Tape::open(
                mode,
                program_hash.clone(),
                &self.tape_redact,
            )?)),
            None => None,
        };
        apply_build_limits(&artifact, &mut policy);
        let mut database_roots = Vec::with_capacity(
            1 + policy.additional_file_roots.len() + policy.file_root_aliases.len(),
        );
        if let Some(root) = &policy.file_root {
            database_roots.push(root.clone());
        }
        database_roots.extend(policy.additional_file_roots.iter().cloned());
        database_roots.extend(policy.file_root_aliases.values().cloned());
        let mut artifact = artifact;
        inline_host_forwarders(&mut artifact);
        let registers = Arc::new(build_register_programs(&artifact));
        let native_constants = native_constant_table(&artifact);
        let labels = label_run::label_state(&artifact, &policy)?;
        let artifact = share_artifact(artifact);
        Ok(Instance {
            program_hash: Arc::new(program_hash),
            host_functions: HostFunctionTable::default(),
            tape,
            tape_lane: String::new(),
            parallel_calls: 0,
            parallel_effects: BTreeMap::new(),
            artifact,
            native_constants,
            registers,
            native: None,
            native_code: None,
            native_enabled: self.native_enabled && labels.is_none(),
            native_whole_program_entry: self.native_whole_program_entry,
            native_compile_attempted: false,
            runtime_profile_enabled: self.runtime_profile_enabled,
            runtime_profile_sampled: self.runtime_profile_sampled,
            runtime_profile_metrics: None,
            native_calls: Arc::new(AtomicUsize::new(0)),
            native_deoptimizations: Arc::new(AtomicUsize::new(0)),
            native_deoptimization_sites: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            native_compilations: Arc::new(AtomicUsize::new(0)),
            native_entry_copy_dominated: Vec::new(),
            entry_plans: Vec::new(),
            native_declined: Vec::new(),
            native_entry_work: Vec::new(),
            recent_results: Vec::new(),
            readers: stdlib_data::FileReaderRegistry::new(usize::MAX, policy.max_file_bytes),
            sockets: net_ops::SocketTable::default(),
            databases: stdlib_services::DatabaseRegistry::with_roots(
                database_roots,
                policy.max_file_bytes,
                policy.max_collection_items,
                stdlib_services::SQLITE_BUSY_DEADLINE_MS,
            ),
            http: None,
            toml_documents: stdlib_services::TomlRegistry::new(policy.max_text_bytes),
            xml_documents: guion_vm_core::xml_host::XmlRegistry::new(),
            policy,
            output: String::new(),
            program_stderr: String::new(),
            streamed_bytes: 0,
            replay_skip_stdout: replay_skip::ReplaySkip::default(),
            replay_skip_stderr: replay_skip::ReplaySkip::default(),
            closed: false,
            steps_used: 0,
            limit_refused: false,
            worker_threads: HashSet::new(),
            cancelled: None,
            #[cfg(feature = "python-interop")]
            python_bridge: None,
            host_stderr: String::new(),
            effect_report: Vec::new(),
            omitted_effects: 0,
            python_native_image_observation: "not_used".into(),
            python_native_images: Vec::new(),
            together: tasks::Together::default(),
            channels: Arc::new(tasks::ChannelTable::default()),
            processes: background::ProcessTable::default(),
            labels,
        })
    }
}

/// Lower a policy's limits to the ones the artifact was built with.
fn apply_build_limits(artifact: &Artifact, policy: &mut HostPolicy) {
    if let Some(metadata) = &artifact.build_metadata {
        let limits = &metadata.resource_limits;
        policy.instruction_limit = policy.instruction_limit.min(limits.instruction_limit);
        policy.allocation_limit_bytes = policy
            .allocation_limit_bytes
            .min(limits.allocation_limit_bytes);
        policy.call_depth_limit = policy.call_depth_limit.min(limits.call_depth_limit);
        policy.output_limit_bytes = policy.output_limit_bytes.min(limits.output_limit_bytes);
        policy.max_integer_digits = policy.max_integer_digits.min(limits.max_integer_digits);
        policy.max_text_bytes = policy.max_text_bytes.min(limits.max_text_bytes);
        policy.max_collection_items = policy.max_collection_items.min(limits.max_collection_items);
        policy.max_parallelism = policy.max_parallelism.min(limits.max_parallelism);
        policy.max_file_bytes = policy.max_file_bytes.min(limits.max_file_bytes);
    }
}

/// A program loaded once to make many instances from (see [`Runtime::fork`]). It is only read
/// after it is prepared, so it may be shared between threads: the pieces forks take from it are
/// the same shared, immutable program, register forms and machine code that `parallel_map`
/// workers already share across threads.
pub struct Prototype(Instance);

// SAFETY: a prototype is never run. Forking only clones its `Arc`s, which are what worker
// threads of one instance already share.
unsafe impl Send for Prototype {}
unsafe impl Sync for Prototype {}

impl Prototype {
    /// Get the program ready to share: compile it to machine code now (when machine code is
    /// on), and switch the reference counts of its constants to atomic ones, as `parallel_map`
    /// does before it starts workers. Call this before [`Runtime::fork`].
    pub fn prepare(&mut self) {
        self.prepare_roots(None);
    }

    /// [`Prototype::prepare`] for forks that are only entered at the functions named: what none
    /// of them reaches is left out of machine code, which a program with a large package is
    /// quicker to start for. Another function can be entered still, and runs in the interpreter.
    pub fn prepare_entries<'a>(&mut self, entries: impl IntoIterator<Item = &'a str>) {
        let roots: Vec<usize> = entries
            .into_iter()
            .filter_map(|name| {
                self.0
                    .artifact
                    .functions
                    .iter()
                    .position(|function| function.name == name)
            })
            .collect();
        self.prepare_roots(Some(&roots));
    }

    /// The functions that are machine code, once the prototype is prepared.
    pub fn native_function_names(&self) -> Vec<String> {
        self.0.native_function_names()
    }

    fn prepare_roots(&mut self, roots: Option<&[usize]>) {
        self.0.ensure_native(roots, false);
        self.0.artifact.share_across_threads();
        self.0.registers.share_across_threads();
    }
}

/// The list a higher-order operation walks, as the VM holds it.
enum HigherOrderList {
    Values(Shared<Vec<Value>>),
    Floats(Shared<Vec<Float64>>),
}

impl HigherOrderList {
    fn len(&self) -> usize {
        match self {
            Self::Values(values) => values.len(),
            Self::Floats(values) => values.len(),
        }
    }

    fn get(&self, index: usize) -> Value {
        match self {
            Self::Values(values) => values[index].clone(),
            Self::Floats(values) => Value::Float64(values[index]),
        }
    }

    fn into_values(self) -> Vec<Value> {
        match self {
            Self::Values(values) => values.as_ref().clone(),
            Self::Floats(values) => values.iter().copied().map(Value::Float64).collect(),
        }
    }
}

/// One higher-order operation with its operands popped.
struct HigherOrderRun {
    kind: HigherOrderKind,
    target: usize,
    captured: Option<Shared<Vec<Value>>>,
    initial: Option<Value>,
    list: HigherOrderList,
    depth: usize,
    span: Span,
}

/// One higher-order operation, for `higher_order_batch`.
struct HigherOrderBatch<'a> {
    kind: HigherOrderKind,
    target: usize,
    captured: Option<&'a [Value]>,
    initial: Option<&'a Value>,
    list: &'a HigherOrderList,
    depth: usize,
    budget: &'a Arc<Budget>,
    span: Span,
}

/// One higher-order operation over a list of raw words (see `run_higher_order_raw`).
struct RawRun<'a> {
    kind: HigherOrderKind,
    target: usize,
    captured: Option<Shared<Vec<Value>>>,
    initial: Option<Value>,
    items: &'a [i64],
    item_type: Type,
    depth: usize,
    span: Span,
}

/// What the helper holds after the operation ran.
enum Done {
    Word(i64),
    List(Vec<i64>, Type),
    Records(MadeRecords),
    Value(Value),
}

/// What a raw higher-order operation produced.
enum RawDone {
    Word(i64),
    /// A list of words of this element type, within the limits.
    List(Vec<i64>, Type),
    /// A list of records of scalars, within the limits: their words in order, how many, and the
    /// record (see `MadeRecords`).
    Records(MadeRecords),
    Value(Value),
}

/// Records of scalars a map made, as their words in order.
struct MadeRecords {
    fields: Vec<i64>,
    count: usize,
    words: usize,
    record_index: usize,
}

/// A result list of words, or the limit error the interpreter would raise for it.
fn raw_list_done(
    words: Vec<i64>,
    element: &Type,
    limits: &VmLimits,
    span: Span,
) -> Result<RawDone, RuntimeError> {
    let digits_matter = *element == Type::Int && limits.max_integer_digits < 19;
    if words.len() > limits.max_collection_items || digits_matter {
        let values: Vec<Value> = words
            .iter()
            .map(|word| scalar_value(*word, element))
            .collect();
        if let Some(error) =
            guion_vm_core::value_limit_error(&Value::from_list_items(values), limits, span)
        {
            return Err(error);
        }
    }
    Ok(RawDone::List(words, element.clone()))
}

/// What one raw element call produced: the result word, or a value that came back through the
/// interpreter.
enum Stepped {
    Word(i64),
    Value(Value),
}

/// An accumulator or a result in the raw loop: a machine word, or an Int that does not fit one.
enum Slot {
    Word(i64),
    Big(Value),
}

impl Slot {
    fn of(value: Value, ty: &Type) -> Self {
        match scalar_word(&value, ty) {
            Some(word) => Self::Word(word),
            None => Self::Big(value),
        }
    }
}

/// Fuel a batch of raw calls holds between elements: each call is handed what the one before
/// left, so the budget's counter is touched once per block rather than twice per element. It goes
/// back to the budget before anything else draws on the budget (an element the interpreter runs,
/// the end of the batch, a panic).
struct CarriedFuel {
    budget: Arc<Budget>,
    amount: std::cell::Cell<u64>,
}

impl CarriedFuel {
    fn new(budget: &Arc<Budget>) -> Self {
        Self {
            budget: Arc::clone(budget),
            amount: std::cell::Cell::new(0),
        }
    }

    fn take(&self) -> u64 {
        self.amount.replace(0)
    }

    fn give_back(&self) {
        let amount = self.amount.replace(0);
        if amount > 0 {
            self.budget.refund(amount);
        }
    }
}

impl Drop for CarriedFuel {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// What a batch holds fixed across its elements.
struct BatchTarget {
    fuel: CarriedFuel,
    /// The batch was opened by the interpreter: each element enters machine code from outside
    /// it (`NativeCode::invoke_raw`).
    outer: bool,
    /// Native calls made and not yet added to the instance's count.
    calls: std::cell::Cell<usize>,
    /// The target and everything it calls print and read nothing, so the output base the arena
    /// was bound with cannot go stale.
    effect_free: bool,
    native: Arc<NativeCode>,
    index: usize,
    call_depth: usize,
    /// The words the captured values are passed as, when they are all scalars.
    captured_words: Vec<i64>,
    /// The same when some are held in the arena (`staged_captures`): they are passed by handle, and
    /// a new arena (after a reset) holds them under new ones.
    staged_words: std::cell::RefCell<Vec<i64>>,
    captured_types: Vec<Type>,
    /// Some captured value is not a scalar: it is held in the arena for the batch.
    staged_captures: bool,
    /// The captured values could not be put back after a reset; the rest of the batch goes
    /// through the interpreter.
    degraded: std::cell::Cell<bool>,
    captured_values: Vec<Value>,
    accumulator: Option<Type>,
    /// The item type when each element is a list: it is staged in the arena for the call.
    element_list: Option<Type>,
    /// The index of the element's record when each element is a record of scalars, which is passed
    /// as the pointer to the record a list of records holds.
    element_record: Option<usize>,
    /// Each element is a record held as a value (one with a Text, list or Array field), passed
    /// as the handle of the record the batch reads in place from `view`.
    element_view: bool,
    /// The records `element_view` elements are read from: the items of a list that outlives the
    /// batch (see `NativeListArena::set_borrowed`).
    view: std::cell::Cell<(*const Value, usize)>,
    /// Each element is a row of Int, Float64 or Bool, passed as the descriptor pointer the
    /// caller's list holds; `row_arena` is the caller's arena, where a row is read as a value
    /// when an element goes the interpreter's way.
    element_rows: bool,
    row_arena: std::cell::Cell<*const NativeListArena>,
    /// The record and its word count when the target returns a record of scalars (a map's
    /// function). Each call's record is copied out of the arena into `made` before the arena
    /// takes the next call.
    result_record: Option<(usize, usize)>,
    made: std::cell::RefCell<Vec<i64>>,
    /// The accumulator's record when it is a record of scalars (a fold's accumulator, a
    /// comparator's first argument): it is passed as a pointer to a record of words.
    accumulator_record: Option<usize>,
    element: Type,
    result: Type,
}

/// The record of scalars a pointer to a native record stands for, as the interpreter's value.
fn record_pointer_value(
    pointer: i64,
    record_index: usize,
    records: &[guion_model::RecordDefinition],
) -> Option<Value> {
    let definition = records.get(record_index)?;
    let words = native_backend::native_record_words(definition, records)?;
    let address = usize::try_from(pointer)
        .ok()
        .filter(|address| *address != 0)?;
    // SAFETY: the pointer is one a list of records in a live arena holds, and the arena outlives
    // the batch that read it.
    let descriptor = unsafe { (address as *const NativeRecord).as_ref()? };
    if descriptor.len != words || (words > 0 && descriptor.fields.is_null()) {
        return None;
    }
    let encoded = if words == 0 {
        &[][..]
    } else {
        // SAFETY: the descriptor holds `len` words.
        unsafe { std::slice::from_raw_parts(descriptor.fields, words) }
    };
    native_backend::decode_inline_native_record(encoded, definition, records)
}

impl BatchTarget {
    /// The interpreter's value for an element word.
    fn item_value(&self, records: &[guion_model::RecordDefinition], item: i64) -> Value {
        if self.element_view {
            return self.viewed_value(item);
        }
        if self.element_rows {
            return self.row_value(item);
        }
        match self.element_record {
            Some(index) => record_pointer_value(item, index, records)
                .expect("a record in a list of records has its layout"),
            None => scalar_value(item, &self.element),
        }
    }

    /// The row a descriptor of the caller's list names, as the interpreter's value.
    fn row_value(&self, descriptor: i64) -> Value {
        let arena = self.row_arena.get();
        assert!(!arena.is_null(), "a batch over rows has the caller's arena");
        let Type::List(item) = &self.element else {
            unreachable!("a batch over rows has a list element");
        };
        // SAFETY: the caller's arena outlives the batch and does not change while it runs.
        let arena = unsafe { &*arena };
        let value = if **item == Type::Float64 {
            arena.decode_bridge_list(descriptor).map(|(value, _)| value)
        } else {
            arena.int_list(descriptor).map(|list| {
                // SAFETY: a descriptor's data holds `len` words while the arena lives.
                let words = unsafe { std::slice::from_raw_parts(list.data, list.len) };
                Value::List(Shared::new(
                    words
                        .iter()
                        .map(|word| {
                            if **item == Type::Bool {
                                Value::Bool(*word != 0)
                            } else {
                                Value::Int(BigInt::from_i64(*word))
                            }
                        })
                        .collect(),
                ))
            })
        };
        value.expect("a row of the caller's list")
    }

    /// The record a borrowed handle of this batch names, as the interpreter's value.
    fn viewed_value(&self, handle: i64) -> Value {
        let (items, len) = self.view.get();
        let index = NativeListArena::borrowed_parts(handle)
            .filter(|(index, field)| *field == 0 && *index < len && !items.is_null())
            .map(|(index, _)| index)
            .expect("a viewed element names a record of the view");
        // SAFETY: the view's items outlive the batch and do not change while it runs.
        unsafe { &*items.add(index) }.clone()
    }

    /// The value of a fold's accumulator or a comparator's first argument held as a word.
    fn carried_value(
        &self,
        records: &[guion_model::RecordDefinition],
        word: i64,
        ty: &Type,
    ) -> Value {
        if self.element_view && *ty == self.element {
            self.viewed_value(word)
        } else if self.element_rows && *ty == self.element {
            self.row_value(word)
        } else if let Some(index) = self.accumulator_record {
            record_pointer_value(word, index, records)
                .expect("an accumulator record points at its words")
        } else {
            scalar_value(word, ty)
        }
    }

    /// Adds the words the captured values are passed as.
    #[inline(always)]
    fn extend_captured(&self, words: &mut Vec<i64>) {
        if self.staged_captures {
            words.extend_from_slice(&self.staged_words.borrow());
        } else {
            words.extend_from_slice(&self.captured_words);
        }
    }
}

/// The values a closure captured, or none for a named function.
type CapturedValues = Option<Shared<Vec<Value>>>;

/// A function value called many times by one operation: a sort's key or comparator, or a
/// parallel worker. Each call goes through machine code with raw words when the target
/// qualifies, and otherwise through `invoke_inner` as a single call would. Results, errors and
/// traces are the same either way.
struct TargetCaller {
    target: usize,
    captured: Option<Shared<Vec<Value>>>,
    call_depth: usize,
    batch: Option<(BatchTarget, Box<NativeEntry>)>,
}

impl TargetCaller {
    /// `args` is how many arguments follow the captured values. `result_ok` says which result
    /// types the raw path may return.
    fn open(
        instance: &mut Instance,
        target: usize,
        captured: Option<Shared<Vec<Value>>>,
        args: usize,
        call_depth: usize,
        budget: &Arc<Budget>,
        result_ok: &dyn Fn(&Type, Option<&Type>) -> bool,
    ) -> Self {
        let batch = instance.open_batch(
            target,
            captured.as_ref().map_or(&[], |values| values.as_slice()),
            args,
            call_depth,
            budget,
            result_ok,
            false,
            false,
            BatchElement::Plain,
        );
        Self {
            target,
            captured,
            call_depth,
            batch,
        }
    }

    /// One call with `first` (when the target takes two arguments) and `item`.
    fn call(
        &mut self,
        instance: &mut Instance,
        budget: &Arc<Budget>,
        span: Span,
        first: Option<&Value>,
        item: &Value,
    ) -> Result<Value, RuntimeError> {
        let Self {
            target,
            captured,
            call_depth,
            batch,
        } = self;
        let general = |this: &mut Instance, args: Vec<Value>| -> Result<Value, RuntimeError> {
            let args = match captured.as_ref() {
                Some(values) => {
                    let mut with_captured = values.as_ref().clone();
                    with_captured.extend(args);
                    with_captured
                }
                None => args,
            };
            this.invoke_inner(*target, args, *call_depth, budget.clone())
                .map_err(|mut error| {
                    error.trace.push(span);
                    error
                })
        };
        match batch {
            Some((batch, entry)) => {
                instance.batch_step(batch, entry, budget, span, &general, first, item)
            }
            None => {
                let mut args = Vec::with_capacity(2);
                args.extend(first.cloned());
                args.push(item.clone());
                general(instance, args)
            }
        }
    }
}

impl Drop for TargetCaller {
    fn drop(&mut self) {
        if let Some((_, entry)) = self.batch.take() {
            release_native_entry(entry);
        }
    }
}

type HigherOrderCall<'a> = &'a dyn Fn(&mut Instance, Vec<Value>) -> Result<Value, RuntimeError>;

/// The item type of a list whose items native code reads through a list descriptor (an Int, Bool,
/// Float64 or Text list).
fn listed_item_type(ty: &Type) -> Option<&Type> {
    match ty {
        Type::List(item)
            if matches!(**item, Type::Int | Type::Float64 | Type::Bool | Type::Text) =>
        {
            Some(item)
        }
        _ => None,
    }
}

/// A type a batch of calls may hold in the arena as a captured value: a scalar, a list native
/// code reads through a descriptor, an array (read through its view) or a function value.
fn captured_type_ok(ty: &Type) -> bool {
    is_scalar_type(ty)
        || listed_item_type(ty).is_some()
        || matches!(ty, Type::Fn(_, _) | Type::Array(_))
}

fn is_scalar_type(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Float64 | Type::Bool)
}

/// The raw word native code reads for `value` as a parameter of type `ty`.
#[inline(always)]
fn scalar_word(value: &Value, ty: &Type) -> Option<i64> {
    match (value, ty) {
        (Value::Int(integer), Type::Int) => integer.to_i64(),
        (Value::Float64(float), Type::Float64) => Some(float.get().to_bits() as i64),
        (Value::Bool(flag), Type::Bool) => Some(i64::from(*flag)),
        _ => None,
    }
}

/// The value native code returned as a raw word of type `ty`.
#[inline(always)]
fn scalar_value(word: i64, ty: &Type) -> Value {
    match ty {
        Type::Int => Value::Int(BigInt::from_i64(word)),
        Type::Float64 => Value::Float64(Float64::new(f64::from_bits(word as u64)).unwrap()),
        _ => Value::Bool(word != 0),
    }
}

/// An arena and call buffers a thread keeps between calls from the interpreter into machine
/// code, so a call does not build and free them.
struct NativeEntry {
    arena: NativeListArena,
    scratch: NativeScratch,
    words: Vec<i64>,
    /// The words of the record arguments of one call, and the descriptors that point at them.
    /// Both are sized before they are filled, so the pointers stay valid for the call.
    record_words: Vec<i64>,
    descriptors: Vec<NativeRecord>,
}

const NATIVE_ENTRY_POOL_LIMIT: usize = 16;

thread_local! {
    #[allow(clippy::vec_box)]
    static NATIVE_ENTRIES: std::cell::RefCell<Vec<Box<NativeEntry>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn take_native_entry(
    budget: *const Budget,
    max_collection_items: usize,
    output_limit_bytes: usize,
    initial_output_bytes: usize,
    profile: Option<Arc<RuntimeProfileCounters>>,
) -> Box<NativeEntry> {
    let mut entry = NATIVE_ENTRIES
        .try_with(|pool| pool.borrow_mut().pop())
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            Box::new(NativeEntry {
                arena: NativeListArena::new(budget, 0, 0, 0, None),
                scratch: NativeScratch::default(),
                words: Vec::new(),
                record_words: Vec::new(),
                descriptors: Vec::new(),
            })
        });
    entry.arena.bind(
        budget,
        max_collection_items,
        output_limit_bytes,
        initial_output_bytes,
        profile,
    );
    entry
}

/// Clears everything the call stored and keeps the entry for the next call on this thread.
fn release_native_entry(mut entry: Box<NativeEntry>) {
    // The records a batch read in place belong to its caller.
    entry.arena.clear_borrowed();
    if entry.arena.is_oversized()
        || entry.scratch.is_oversized()
        || entry.words.capacity() > 1024
        || entry.record_words.capacity() > 1024
        || entry.descriptors.capacity() > 1024
    {
        return;
    }
    entry.arena.reset();
    entry.words.clear();
    entry.record_words.clear();
    entry.descriptors.clear();
    let _ = NATIVE_ENTRIES.try_with(|pool| {
        let mut pool = pool.borrow_mut();
        if pool.len() < NATIVE_ENTRY_POOL_LIMIT {
            pool.push(entry);
        }
    });
}

/// Encodes arguments that are all Int (fitting 64 bits), Float64 or Bool into raw words. False
/// when any argument needs the general encoding; `words` is then unspecified.
fn fill_scalar_arguments(args: &[Value], parameters: &[Type], words: &mut Vec<i64>) -> bool {
    words.clear();
    for (value, ty) in args.iter().zip(parameters) {
        match scalar_word(value, ty) {
            Some(word) => words.push(word),
            None => return false,
        }
    }
    args.len() == parameters.len()
}

/// How the parameters and the result of a function cross between the interpreter and machine
/// code, worked out once from its types.
#[derive(Debug)]
struct EntryPlan {
    /// True when every parameter is an Int, Float64, Bool or a record of scalars (nested
    /// records included), so the arguments are written as raw words.
    raw_arguments: bool,
    /// Per parameter: the record's index in the artifact and its word count, or None for a scalar.
    parameters: Vec<Option<(usize, usize)>>,
    /// Whether any parameter is a record.
    has_record_parameter: bool,
    /// The result's record index when it is a record of scalars, decoded straight from words.
    scalar_record_result: Option<usize>,
}

fn entry_plan(
    function: &guion_model::Function,
    records: &[guion_model::RecordDefinition],
) -> EntryPlan {
    let mut raw_arguments = true;
    let mut has_record_parameter = false;
    let parameters = function
        .parameters
        .iter()
        .map(|ty| match ty {
            Type::Int | Type::Float64 | Type::Bool => None,
            Type::Record(name) => {
                has_record_parameter = true;
                let found = records
                    .iter()
                    .position(|record| record.name == *name)
                    .filter(|_| native_inline_record(ty, records).is_some())
                    .and_then(|index| {
                        Some((index, native_record_words(&records[index], records)?))
                    });
                if found.is_none() {
                    raw_arguments = false;
                }
                found
            }
            _ => {
                raw_arguments = false;
                None
            }
        })
        .collect();
    let scalar_record_result = match &function.result {
        Type::Record(name) if native_inline_record(&function.result, records).is_some() => {
            records.iter().position(|record| record.name == *name)
        }
        _ => None,
    };
    EntryPlan {
        raw_arguments,
        parameters,
        has_record_parameter,
        scalar_record_result,
    }
}

/// Like `fill_scalar_arguments`, and a record argument whose fields are all scalars (nested
/// records included) is written as its words into `record_words`, with a descriptor for it in
/// `descriptors`, so the call builds no boxes. False when an Int does not fit 64 bits or an
/// argument does not match its type; `words` is then unspecified and the caller uses the general
/// encoding, which declines too.
fn fill_record_arguments(
    args: &[Value],
    plan: &EntryPlan,
    records: &[guion_model::RecordDefinition],
    words: &mut Vec<i64>,
    record_words: &mut Vec<i64>,
    descriptors: &mut Vec<NativeRecord>,
) -> bool {
    words.clear();
    record_words.clear();
    descriptors.clear();
    if args.len() != plan.parameters.len() {
        return false;
    }
    let needed_words: usize = plan
        .parameters
        .iter()
        .flatten()
        .map(|(_, count)| *count)
        .sum();
    let needed_records = plan.parameters.iter().flatten().count();
    // Reserving first means the pushes below never move the buffers the descriptors point into.
    record_words.reserve(needed_words);
    descriptors.reserve(needed_records);
    for (value, parameter) in args.iter().zip(&plan.parameters) {
        match (value, parameter) {
            (Value::Int(integer), None) => match integer.to_i64() {
                Some(word) => words.push(word),
                None => return false,
            },
            (Value::Float64(float), None) => words.push(float.get().to_bits() as i64),
            (Value::Bool(flag), None) => words.push(i64::from(*flag)),
            (value, Some((index, _))) => {
                let start = record_words.len();
                if encode_inline_native_record(value, &records[*index], records, record_words)
                    .is_none()
                {
                    return false;
                }
                // The offset (in bytes, from a null base) stands in for the address until the
                // buffers are complete.
                descriptors.push(NativeRecord {
                    fields: std::ptr::null::<i64>().wrapping_add(start),
                    len: record_words.len() - start,
                });
                words.push(i64::try_from(descriptors.len() - 1).unwrap_or(0));
            }
            _ => return false,
        }
    }
    let base = record_words.as_ptr();
    for descriptor in descriptors.iter_mut() {
        // `fields` holds the byte offset the loop above left in it.
        descriptor.fields = base.wrapping_byte_add(descriptor.fields as usize);
    }
    let table = descriptors.as_ptr();
    for (word, parameter) in words.iter_mut().zip(&plan.parameters) {
        if parameter.is_some() {
            *word = table.wrapping_add(*word as usize) as i64;
        }
    }
    true
}

#[derive(Debug)]
pub struct Instance {
    /// Functions the embedder registered; shared with `parallel_map` workers, where calls are
    /// serialized by the lock.
    /// The program's hash for tapes; empty unless a tape or a prototype needed it.
    program_hash: Arc<String>,
    host_functions: HostFunctionTable,
    tape: Option<Arc<tape::Tape>>,
    /// The `parallel_map` item this instance runs, as a tape lane name; empty for the program.
    tape_lane: String,
    /// How many `parallel_map` calls this instance has made, to name the next one's lanes.
    parallel_calls: u32,
    /// Which functions can reach an outside effect, as `parallel_map` asked for them.
    parallel_effects: BTreeMap<usize, bool>,
    artifact: Arc<Artifact>,
    native_constants: Arc<NativeConstants>,
    registers: Arc<RegisterPrograms>,
    native: Option<NativeBackend>,
    native_code: Option<Arc<NativeCode>>,
    native_enabled: bool,
    native_whole_program_entry: bool,
    native_compile_attempted: bool,
    runtime_profile_enabled: bool,
    runtime_profile_sampled: bool,
    runtime_profile_metrics: Option<Arc<RuntimeProfileCounters>>,
    native_calls: Arc<AtomicUsize>,
    native_deoptimizations: Arc<AtomicUsize>,
    native_deoptimization_sites: Arc<std::sync::Mutex<BTreeMap<(usize, usize), usize>>>,
    native_compilations: Arc<AtomicUsize>,
    /// Per function, how many native entries copied far more list items than they used.
    native_entry_copy_dominated: Vec<u8>,
    /// How each function's arguments and result cross into machine code, made on first use.
    entry_plans: Vec<Option<Arc<EntryPlan>>>,
    /// Functions kept out of machine code in this instance because a higher-order operation in
    /// them (or in what they call) will decline on every call; running them in the interpreter
    /// gives the same results without paying for the entry and the exit each time.
    native_declined: Vec<bool>,
    /// Per function, how much work its entries from the VM have been (see `note_native_entry`).
    native_entry_work: Vec<entry_work::EntryWork>,
    /// The last few values `invoke` returned, with the type each was returned as. An argument
    /// that is one of them (the same shared value, passed back as the same type) was checked
    /// when this instance made it, and the instance's reference keeps it from being changed in
    /// place, so `invoke` does not walk it again. An embedder that keeps state in the program
    /// (an editor's document, a game's world) and passes it back each call would otherwise pay
    /// for walking the whole state on every call.
    recent_results: Vec<(Value, Type)>,
    policy: HostPolicy,
    readers: stdlib_data::FileReaderRegistry,
    databases: stdlib_services::DatabaseRegistry,
    sockets: net_ops::SocketTable,
    http: Option<Arc<HostHttpClient>>,
    toml_documents: stdlib_services::TomlRegistry,
    xml_documents: guion_vm_core::xml_host::XmlRegistry,
    output: String,
    program_stderr: String,
    /// Bytes already written through to the process under `streaming_output`; they count
    /// against `output_limit_bytes` but are not kept.
    streamed_bytes: usize,
    /// Output a native function already wrote before it fell back to the VM. The VM replays that
    /// function from its start and prints the same lines again; the replay's standard output and
    /// standard error are compared with what was written and the matching part is not written a
    /// second time.
    replay_skip_stdout: replay_skip::ReplaySkip,
    replay_skip_stderr: replay_skip::ReplaySkip,
    closed: bool,
    worker_threads: HashSet<String>,
    cancelled: Option<Arc<AtomicBool>>,
    #[cfg(feature = "python-interop")]
    python_bridge: Option<python_bridge::PythonBridge>,
    host_stderr: String,
    effect_report: Vec<EffectRecord>,
    omitted_effects: usize,
    python_native_image_observation: String,
    python_native_images: Vec<String>,
    /// The `together:` blocks this instance is inside and the tasks they started.
    together: tasks::Together,
    /// The channels of the program and its tasks.
    channels: Arc<tasks::ChannelTable>,
    /// The commands this instance started in the background.
    processes: background::ProcessTable,
    /// Whether a limit of the run refused the latest invocation something.
    limit_refused: bool,
    /// Instructions the latest invocation consumed.
    steps_used: u64,
    /// What the run follows data labels with, when its policy has terms.
    labels: Option<Box<LabelState>>,
}

impl Instance {
    /// Compile the artifact to machine code once, when machine code is on: what `roots` reach, or
    /// all of it.
    fn ensure_native(&mut self, roots: Option<&[usize]>, profiled: bool) {
        if !(self.native_enabled && !self.native_compile_attempted) {
            return;
        }
        self.native_compile_attempted = true;
        self.native = NativeBackend::compile(
            &self.artifact,
            NativeSymbols {
                reserve_fuel: native_reserve_fuel as *const () as *const u8,
                release_fuel: native_release_fuel as *const () as *const u8,
                poll_cancellation: native_poll_cancellation as *const () as *const u8,
                make_list: native_make_list as *const () as *const u8,
                list_set_float_copy: native_list_set_float_copy as *const () as *const u8,
                list_set_int_copy: native_list_set_int_copy as *const () as *const u8,
                list_set_bool_copy: native_list_set_bool_copy as *const () as *const u8,
                list_set_float_local: native_list_set_float_local as *const () as *const u8,
                list_set_int_local: native_list_set_int_local as *const () as *const u8,
                list_set_bool_local: native_list_set_bool_local as *const () as *const u8,
                list_push: native_list_push as *const () as *const u8,
                list_push_value: native_list_push_value as *const () as *const u8,
                list_push_local_counted: native_list_push_local_counted as *const () as *const u8,
                collections: [
                    native_row_take as *const () as *const u8,
                    native_row_put as *const () as *const u8,
                    native_rows_enter as *const () as *const u8,
                    native_list_push_held as *const () as *const u8,
                    native_list_set_held as *const () as *const u8,
                    native_list_insert as *const () as *const u8,
                    native_list_remove as *const () as *const u8,
                    native_holds_value as *const () as *const u8,
                    native_row_alone as *const () as *const u8,
                    native_update_path as *const () as *const u8,
                    native_map_list as *const () as *const u8,
                    native_map_item as *const () as *const u8,
                    native_lists_equal as *const () as *const u8,
                    native_lend as *const () as *const u8,
                    native_unlend as *const () as *const u8,
                ],
                list_set_value: native_list_set_value as *const () as *const u8,
                array_f64_target: native_array_f64_target as *const () as *const u8,
                array_f64_raise: native_array_f64_raise as *const () as *const u8,
                array_release: native_array_release as *const () as *const u8,
                array_sum_f64: native_array_sum_f64 as *const () as *const u8,
                list_argsort: native_list_argsort as *const () as *const u8,
                charge_record: native_charge_record as *const () as *const u8,
                charge_copy: native_charge_copy as *const () as *const u8,
                make_function: native_make_function as *const () as *const u8,
                resolve_function: native_resolve_function as *const () as *const u8,
                higher_order: native_higher_order as *const () as *const u8,
                charge_value_clone: native_charge_value_clone as *const () as *const u8,
                make_tagged_value: native_make_tagged_value as *const () as *const u8,
                math: native_math as *const () as *const u8,
                print: native_print as *const () as *const u8,
                direct_operations: [
                    native_direct_json_parse as *const () as *const u8,
                    native_direct_json_try_text as *const () as *const u8,
                    native_direct_json_try_get as *const () as *const u8,
                    native_direct_json_try_int as *const () as *const u8,
                    native_direct_file_next_line as *const () as *const u8,
                    native_direct_get_field as *const () as *const u8,
                    native_direct_args as *const () as *const u8,
                    native_direct_text_equal as *const () as *const u8,
                    native_direct_print_err as *const () as *const u8,
                    native_direct_make_typed_map as *const () as *const u8,
                    native_direct_json_array as *const () as *const u8,
                    native_direct_map_keys as *const () as *const u8,
                    native_direct_json_index as *const () as *const u8,
                    native_direct_text_chars as *const () as *const u8,
                    native_direct_json_get as *const () as *const u8,
                    native_direct_json_stringify as *const () as *const u8,
                    native_direct_text_concat as *const () as *const u8,
                    native_direct_json_object as *const () as *const u8,
                    native_direct_map_index as *const () as *const u8,
                    native_direct_map_set as *const () as *const u8,
                    native_direct_json_int as *const () as *const u8,
                    native_direct_map_has as *const () as *const u8,
                    native_direct_json_text as *const () as *const u8,
                    native_direct_file_open_lines as *const () as *const u8,
                    native_direct_file_close as *const () as *const u8,
                    native_direct_text_collapse_whitespace as *const () as *const u8,
                    native_direct_time_parse_timestamp as *const () as *const u8,
                    native_direct_time_format_utc as *const () as *const u8,
                    native_direct_text_slice as *const () as *const u8,
                    native_direct_json_set_local as *const () as *const u8,
                    native_direct_json_push_local as *const () as *const u8,
                    native_direct_text_find as *const () as *const u8,
                    native_direct_text_split as *const () as *const u8,
                    native_direct_text_replace as *const () as *const u8,
                    native_direct_text_trim as *const () as *const u8,
                    native_direct_text_join as *const () as *const u8,
                    native_direct_text_length as *const () as *const u8,
                    native_direct_array_1 as *const () as *const u8,
                    native_direct_array_2 as *const () as *const u8,
                    native_direct_array_3 as *const () as *const u8,
                    native_direct_list_1 as *const () as *const u8,
                    native_direct_list_2 as *const () as *const u8,
                    native_direct_list_3 as *const () as *const u8,
                    native_direct_number_to_text as *const () as *const u8,
                    native_direct_text_lower as *const () as *const u8,
                    native_direct_text_upper as *const () as *const u8,
                    native_direct_frames_1 as *const () as *const u8,
                    native_direct_frames_2 as *const () as *const u8,
                    native_direct_frames_3 as *const () as *const u8,
                    native_direct_frames_4 as *const () as *const u8,
                    native_direct_frames_5 as *const () as *const u8,
                    native_direct_frames_6 as *const () as *const u8,
                    native_direct_frames_7 as *const () as *const u8,
                    native_direct_frames_8 as *const () as *const u8,
                    native_direct_show_1 as *const () as *const u8,
                    native_direct_show_2 as *const () as *const u8,
                    native_direct_collection_1 as *const () as *const u8,
                    native_direct_collection_2 as *const () as *const u8,
                    native_direct_collection_3 as *const () as *const u8,
                    native_direct_frames_0 as *const () as *const u8,
                ],
                make_record: native_direct_make_record as *const () as *const u8,
                capture_vm_continuation: native_capture_vm_continuation as *const () as *const u8,
                capture_vm_continuation_fixed: native_capture_vm_continuation_fixed as *const ()
                    as *const u8,
                capture_vm_continuation_int2: native_capture_vm_continuation_int2 as *const ()
                    as *const u8,
                count_guest_branch: native_count_guest_branch as *const () as *const u8,
                loop_safepoint: native_loop_safepoint as *const () as *const u8,
                frame_mark: native_frame_mark as *const () as *const u8,
                flush_tick: native_flush_tick as *const () as *const u8,
            },
            profiled,
            roots,
            &self.policy.vm_limits(),
        );
        if let Some(native) = self.native.as_mut() {
            let code = native.shared_code();
            self.native_constants = code.constants();
            self.native_code = Some(code);
            self.native_compilations.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether the last invocation was refused something by a limit of the run, even if the
    /// program carried on: an `Err` value such as `E_BYTES_LIMIT`, or a decompression cut at the
    /// memory the run had left.
    pub fn was_refused_by_a_limit(&self) -> bool {
        self.limit_refused
    }

    /// Instructions the latest invocation consumed, including one that failed. The browser
    /// module reports the same count for the same program.
    pub fn steps_used(&self) -> u64 {
        self.steps_used
    }

    /// Standard output so far: what is kept plus what was streamed.
    fn stdout_bytes(&self) -> usize {
        self.output.len().saturating_add(self.streamed_bytes)
    }

    /// Adds output a worker, task, native run or Python call produced to standard output,
    /// writing it through when streaming.
    fn append_stdout(&mut self, text: &str) -> Result<(), RuntimeError> {
        let text = self.without_replayed_output(OutputStream::Stdout, text);
        if text.is_empty() {
            return Ok(());
        }
        if self.policy.streaming_output {
            self.stream_text(OutputStream::Stdout, text)
        } else {
            self.output.push_str(text);
            Ok(())
        }
    }

    /// Adds standard-error output a worker or task produced, writing it through when streaming.
    /// Standard output and standard error share one output limit.
    fn append_stderr(&mut self, text: &str, span: Span) -> Result<(), RuntimeError> {
        let text = self.without_replayed_output(OutputStream::Stderr, text);
        if text.is_empty() {
            return Ok(());
        }
        if self.program_output_bytes().saturating_add(text.len()) > self.policy.output_limit_bytes {
            return Err(RuntimeError::new(
                "R_OUTPUT_LIMIT",
                "program output exceeds the configured limit",
                span,
            ));
        }
        if self.policy.streaming_output {
            self.stream_text(OutputStream::Stderr, text)
        } else {
            self.program_stderr.push_str(text);
            Ok(())
        }
    }

    /// Drops the front of `text` that a native function already wrote before it fell back to the VM
    /// (see `replay_skip_stdout`), comparing it with what was written; the first difference ends the
    /// skipping and the rest is written.
    fn without_replayed_output<'a>(&mut self, stream: OutputStream, text: &'a str) -> &'a str {
        let skip = match stream {
            OutputStream::Stdout => &mut self.replay_skip_stdout,
            OutputStream::Stderr => &mut self.replay_skip_stderr,
        };
        if skip.is_empty() {
            return text;
        }
        let (rest, mismatch) = skip.filter(text);
        // Native code and the VM must print the same bytes; a difference is a bug worth failing a
        // debug build for, and in release the replay is written from the difference on.
        debug_assert!(
            !mismatch,
            "the VM replay of a native function printed different output than native code wrote"
        );
        rest
    }

    fn stream_text(&mut self, stream: OutputStream, text: &str) -> Result<(), RuntimeError> {
        use std::io::Write;
        let written = match stream {
            OutputStream::Stdout => {
                let mut handle = std::io::stdout().lock();
                handle
                    .write_all(text.as_bytes())
                    .and_then(|()| handle.flush())
            }
            OutputStream::Stderr => {
                let mut handle = std::io::stderr().lock();
                handle
                    .write_all(text.as_bytes())
                    .and_then(|()| handle.flush())
            }
        };
        self.streamed_bytes = self.streamed_bytes.saturating_add(text.len());
        written.map_err(|error| {
            RuntimeError::new(
                "R_OUTPUT_CLOSED",
                format!("the program's output could not be written: {error}"),
                Span::default(),
            )
        })
    }
}

impl HostPolicy {
    fn vm_limits(&self) -> VmLimits {
        VmLimits {
            allocation_limit_bytes: self.allocation_limit_bytes,
            call_depth_limit: self.call_depth_limit,
            output_limit_bytes: self.output_limit_bytes,
            max_integer_digits: self.max_integer_digits,
            max_text_bytes: self.max_text_bytes,
            max_collection_items: self.max_collection_items,
            max_file_bytes: self.max_file_bytes,
        }
    }
}

/// Readers build one of these records per row, so each name is allocated only once.
fn csv_column_record_name() -> guion_model::RecordName {
    static NAME: std::sync::OnceLock<guion_model::RecordName> = std::sync::OnceLock::new();
    NAME.get_or_init(|| guion_model::RecordName::immortal("CsvColumn"))
        .clone()
}

fn csv_column_value(column: stdlib_data::csv_columns::Column) -> Value {
    use guion_model::{ArrayData, ArrayValue};
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    Value::Record(
        csv_column_record_name(),
        Shared::new(vec![
            Value::Text(column.name.into()),
            Value::Text(column.kind.name().into()),
            array(ArrayData::I64(column.ints)),
            array(ArrayData::F64(column.floats)),
            array(ArrayData::Bool(column.flags)),
            array(ArrayData::I64(column.codes)),
            Value::from_list_items(
                column
                    .dictionary
                    .into_iter()
                    .map(|text| Value::Text(text.into()))
                    .collect(),
            ),
            array(ArrayData::Bool(column.valid)),
        ]),
    )
}

fn parquet_column_record_name() -> guion_model::RecordName {
    static NAME: std::sync::OnceLock<guion_model::RecordName> = std::sync::OnceLock::new();
    NAME.get_or_init(|| guion_model::RecordName::immortal("ParquetColumn"))
        .clone()
}

fn parquet_field_record_name() -> guion_model::RecordName {
    static NAME: std::sync::OnceLock<guion_model::RecordName> = std::sync::OnceLock::new();
    NAME.get_or_init(|| guion_model::RecordName::immortal("ParquetField"))
        .clone()
}

fn parquet_column_value(mut column: parquet::Column, keyed: bool) -> Value {
    use guion_model::{ArrayData, ArrayValue};
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    // Text read as offsets and bytes (which only `frames` asks for) is handed over in pieces,
    // as the CSV reader hands it: its bytes may be more than one value holds.
    if matches!(column.kind, parquet::Kind::Text) && !column.offsets.is_empty() {
        let data = std::mem::take(&mut column.data);
        column.dictionary = guion_vm_core::csv_table::text_pieces(&column.offsets, &data);
    }
    let mut fields = vec![
        Value::Text(column.name.into()),
        Value::Text(column.kind.name().into()),
        array(ArrayData::I64(column.ints)),
        array(ArrayData::F64(column.floats)),
        array(ArrayData::Bool(column.flags)),
        array(ArrayData::I64(column.codes)),
        Value::from_list_items(
            column
                .dictionary
                .into_iter()
                .map(|text| Value::Text(text.into()))
                .collect(),
        ),
        array(ArrayData::Bool(column.valid)),
    ];
    if keyed {
        fields.push(array(ArrayData::I64(column.offsets)));
        fields.push(Value::Bytes(Shared::new(column.data)));
        fields.push(Value::from_list_items(
            column
                .children
                .into_iter()
                .map(|child| parquet_column_value(child, true))
                .collect(),
        ));
    }
    Value::Record(parquet_column_record_name(), Shared::new(fields))
}

/// What a read through the older instructions, which know no nested or bytes column, refuses.
fn legacy_parquet_columns(columns: &[parquet::Column]) -> Result<(), parquet::Failure> {
    for column in columns {
        match column.kind {
            parquet::Kind::List | parquet::Kind::Struct | parquet::Kind::Map => {
                return Err(parquet::Failure::unsupported(format!(
                    "column `{}` is nested (a list, a map or a group); this artifact was built \
                     before frames had nested kinds, so rebuild it with a current Guion",
                    column.name
                )));
            }
            parquet::Kind::Bytes => {
                return Err(parquet::Failure::unsupported(format!(
                    "column `{}` has no STRING annotation and holds bytes that are not UTF-8, \
                     and this artifact was built before frames had a bytes kind",
                    column.name
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A key that is missing from a legacy read: those instructions take no keys, so an encrypted
/// file is unsupported there.
fn legacy_parquet_failure(failure: parquet::Failure) -> parquet::Failure {
    match failure {
        parquet::Failure::Code("E_PARQUET_KEY", message) => parquet::Failure::unsupported(message),
        other => other,
    }
}

/// The caller's keys, from a `ParquetKeys` record: footer key, footer key metadata, the names,
/// keys and key metadata of the columns with a key of their own, the AAD prefix, the algorithm
/// (`"gcm"` or `"gcm_ctr"`), whether the footer stays plaintext, and whether the prefix is stored.
fn parquet_keys(
    value: &Value,
    span: Span,
) -> Result<(parquet::Keys, parquet::write::Encryption), RuntimeError> {
    let invalid = || {
        RuntimeError::new(
            "R_TYPE_INVALID",
            "the Parquet keys must be a ParquetKeys record",
            span,
        )
    };
    let Value::Record(_, fields) = value else {
        return Err(invalid());
    };
    let [Value::Bytes(footer), Value::Bytes(footer_metadata), Value::List(names), Value::List(keys), Value::List(metadata), Value::Bytes(aad), Value::Text(algorithm), Value::Bool(plaintext_footer), Value::Bool(store_aad_prefix)] =
        fields.as_slice()
    else {
        return Err(invalid());
    };
    if names.len() != keys.len() || names.len() != metadata.len() {
        return Err(RuntimeError::new(
            "E_PARQUET_ARGUMENT",
            "the Parquet keys have column names, keys and key metadata of different counts",
            span,
        ));
    }
    let mut columns = Vec::with_capacity(names.len());
    let mut encrypt_columns = Vec::with_capacity(names.len());
    for ((name, key), meta) in names.iter().zip(keys.iter()).zip(metadata.iter()) {
        let (Value::Text(name), Value::Bytes(key), Value::Bytes(meta)) = (name, key, meta) else {
            return Err(invalid());
        };
        columns.push((name.to_string(), key.to_vec()));
        encrypt_columns.push((name.to_string(), key.to_vec(), meta.to_vec()));
    }
    // `frames` asks for packed text after the algorithm (`gcm+frames.pack_text=rule:N`): a
    // reading ignores the algorithm, so nothing else is changed by it.
    let (algorithm, pack_text) = match algorithm.split_once("+frames.pack_text=") {
        Some((algorithm, asked)) => {
            let pack = asked
                .split_once(':')
                .and_then(|(mode, max)| Some((mode == "always", max.parse().ok()?)));
            (algorithm, pack)
        }
        None => (algorithm.as_ref(), None),
    };
    let ctr = match algorithm {
        "gcm" => false,
        "gcm_ctr" => true,
        other => {
            return Err(RuntimeError::new(
                "E_PARQUET_ARGUMENT",
                format!("unknown encryption algorithm `{other}`: use \"gcm\" or \"gcm_ctr\""),
                span,
            ));
        }
    };
    let read = parquet::Keys {
        pack_text,
        footer: footer.to_vec(),
        columns,
        aad_prefix: aad.to_vec(),
    };
    let write = parquet::write::Encryption {
        ctr,
        plaintext_footer: *plaintext_footer,
        store_aad_prefix: *store_aad_prefix,
        footer_key: footer.to_vec(),
        footer_key_metadata: footer_metadata.to_vec(),
        columns: encrypt_columns,
        aad_prefix: aad.to_vec(),
    };
    Ok((read, write))
}

fn parquet_field_value(field: parquet::Field) -> Value {
    Value::Record(
        parquet_field_record_name(),
        Shared::new(vec![
            Value::Text(field.name.into()),
            Value::Text(field.physical.into()),
            Value::Text(field.logical.into()),
            Value::Text(field.kind.into()),
            Value::Bool(field.optional),
            Value::Bool(field.nested),
        ]),
    )
}

/// What a failed Parquet call becomes: an `Err` value for the program, a fault that stops it,
/// or an interrupted call.
enum ParquetOutcome {
    Returned(Value),
    Fault(RuntimeError),
    Cancelled,
}

/// A file read that needs more memory than the run's allocation limit allows is a typed `Err` the program
/// can handle (`reading`), like a Feather file of the same size: the file asked for it, not the program.
/// A write that runs out stays the limit's fault.
fn parquet_outcome(
    failure: parquet::Failure,
    label: &str,
    budget: &Budget,
    span: Span,
    reading: bool,
) -> ParquetOutcome {
    match failure.labelled(label) {
        parquet::Failure::Code(code, message) => {
            ParquetOutcome::Returned(file_error_result(RuntimeError::new(code, message, span)))
        }
        parquet::Failure::Io(error, what) => {
            let fallback = if what == "write" || what == "create" {
                "R_FILE_WRITE"
            } else {
                "R_FILE_READ"
            };
            ParquetOutcome::Returned(file_error_result(fs_ops::file_error(
                &error, fallback, what, label, span,
            )))
        }
        parquet::Failure::Allocation(bytes) if reading => {
            ParquetOutcome::Returned(file_error_result(RuntimeError::new(
                "E_PARQUET_LIMIT",
                format!(
                    "`{label}` needs {bytes} more bytes than the run's allocation limit of {} allows (raise `allocation_limit_bytes` under `[runtime]` in guion.toml)",
                    budget.allocation.limit()
                ),
                span,
            )))
        }
        parquet::Failure::Allocation(bytes) => {
            ParquetOutcome::Fault(guion_vm_core::allocation_limit_error(budget, bytes, span))
        }
        parquet::Failure::Cancelled => ParquetOutcome::Cancelled,
    }
}

/// One `ParquetColumn` argument, holding shared references to its arrays.
struct ParquetColumnArgs {
    name: SharedText,
    kind: SharedText,
    ints: Shared<guion_model::ArrayValue>,
    floats: Shared<guion_model::ArrayValue>,
    flags: Shared<guion_model::ArrayValue>,
    codes: Shared<guion_model::ArrayValue>,
    dictionary: Vec<SharedText>,
    valid: Shared<guion_model::ArrayValue>,
    offsets: Option<Shared<guion_model::ArrayValue>>,
    data: Option<Shared<Vec<u8>>>,
    children: Vec<ParquetColumnArgs>,
}

/// The columns of a `List[ParquetColumn]` argument.
fn parquet_write_arguments(
    value: &Value,
    span: Span,
) -> Result<Vec<ParquetColumnArgs>, RuntimeError> {
    let invalid = || {
        RuntimeError::new(
            "R_TYPE_INVALID",
            "parquet_write_columns requires a List[ParquetColumn]",
            span,
        )
    };
    let Value::List(items) = value else {
        return Err(invalid());
    };
    let mut columns = Vec::with_capacity(items.len());
    for item in items.iter() {
        columns.push(parquet_column_args(item, 0).ok_or_else(invalid)?);
    }
    Ok(columns)
}

/// One `ParquetColumn` record: the eight fields of a legacy column, or the eleven of a current
/// one with its offsets, bytes and child columns.
fn parquet_column_args(item: &Value, depth: usize) -> Option<ParquetColumnArgs> {
    if depth > 64 {
        return None;
    }
    let Value::Record(_, fields) = item else {
        return None;
    };
    let (head, tail) = match fields.as_slice() {
        [head @ .., a, b, c] if fields.len() == 11 => (head, Some((a, b, c))),
        head if fields.len() == 8 => (head, None),
        _ => return None,
    };
    let [Value::Text(name), Value::Text(kind), Value::Array(ints), Value::Array(floats), Value::Array(flags), Value::Array(codes), Value::List(entries), Value::Array(valid)] =
        head
    else {
        return None;
    };
    let mut texts = Vec::with_capacity(entries.len());
    for entry in entries.iter() {
        let Value::Text(text) = entry else {
            return None;
        };
        texts.push(text.clone());
    }
    let (offsets, data, children) = match tail {
        None => (None, None, Vec::new()),
        Some((Value::Array(offsets), Value::Bytes(data), Value::List(children))) => {
            let mut kids = Vec::with_capacity(children.len());
            for child in children.iter() {
                kids.push(parquet_column_args(child, depth + 1)?);
            }
            (Some(offsets.clone()), Some(data.clone()), kids)
        }
        Some(_) => return None,
    };
    // Offsets and bytes whose bytes are given as pieces of text.
    let data = match data {
        Some(data)
            if &**kind == "text"
                && data.is_empty()
                && codes.data.is_empty()
                && offsets.as_ref().is_some_and(|held| !held.data.is_empty())
                && !texts.is_empty() =>
        {
            let mut joined = Vec::with_capacity(texts.iter().map(|text| text.len()).sum());
            for text in texts.drain(..) {
                joined.extend_from_slice(text.as_bytes());
            }
            Some(Shared::new(joined))
        }
        data => data,
    };
    Some(ParquetColumnArgs {
        name: name.clone(),
        kind: kind.clone(),
        ints: ints.clone(),
        floats: floats.clone(),
        flags: flags.clone(),
        codes: codes.clone(),
        dictionary: texts,
        valid: valid.clone(),
        offsets,
        data,
        children,
    })
}

/// A write argument as the writer's borrowed view, or `None` for an unknown kind or arrays of
/// the wrong type.
fn parquet_view(column: &ParquetColumnArgs) -> Option<parquet::ColumnView<'_>> {
    use guion_model::ArrayData;
    let kind = parquet::Kind::from_name(&column.kind)?;
    let ArrayData::I64(ints) = &column.ints.data else {
        return None;
    };
    let ArrayData::F64(floats) = &column.floats.data else {
        return None;
    };
    let ArrayData::Bool(flags) = &column.flags.data else {
        return None;
    };
    let ArrayData::I64(codes) = &column.codes.data else {
        return None;
    };
    let ArrayData::Bool(valid) = &column.valid.data else {
        return None;
    };
    let offsets: &[i64] = match &column.offsets {
        Some(offsets) => match &offsets.data {
            ArrayData::I64(offsets) => offsets,
            _ => return None,
        },
        None => &[],
    };
    let data: &[u8] = match &column.data {
        Some(data) => data.as_slice(),
        None => &[],
    };
    let children: Option<Vec<_>> = column.children.iter().map(parquet_view).collect();
    Some(parquet::ColumnView {
        name: column.name.as_ref(),
        kind,
        ints,
        floats,
        flags,
        codes,
        dictionary: column.dictionary.iter().map(|text| text.as_ref()).collect(),
        valid,
        offsets,
        data,
        children: children?,
    })
}

fn inline_host_forwarders(artifact: &mut Artifact) {
    let operations: Vec<Option<Op>> = artifact
        .functions
        .iter()
        .map(|function| {
            guion_vm_core::forwarded_host_operation(function)
                .filter(|operation| !matches!(operation, Op::MakeSome | Op::MakeNone))
                .or_else(|| forwarded_text_operation(function))
        })
        .collect();
    if operations.iter().all(Option::is_none) {
        return;
    }
    for function in &mut artifact.functions {
        for instruction in &mut function.code {
            if let Op::Call(target, _) = &instruction.op {
                if let Some(Some(operation)) = operations.get(*target) {
                    instruction.op = operation.clone();
                }
            }
        }
    }
}

/// The text operation a `std:text` wrapper such as `text_split` applies to its own
/// parameters, when the function is exactly `Load 0..n; <operation>; Return`. Inlining it
/// lets native callers use the operation directly instead of calling into the VM.
fn forwarded_text_operation(function: &guion_model::Function) -> Option<Op> {
    let arity = function.parameters.len();
    let operation = &function.code.get(arity)?.op;
    let expected = match operation {
        Op::TextFind | Op::TextReplace => 3,
        Op::TextSplit | Op::TextJoin => 2,
        Op::TextTrim => 1,
        _ => return None,
    };
    let loads_parameters = function.code[..arity]
        .iter()
        .enumerate()
        .all(|(slot, instruction)| matches!(instruction.op, Op::Load(loaded) if loaded == slot));
    (arity == expected
        && function.local_count == arity
        && function.code.len() == arity + 2
        && loads_parameters
        && matches!(function.code[arity + 1].op, Op::Return))
    .then(|| operation.clone())
}

fn value_limit_error(value: &Value, policy: &HostPolicy, span: Span) -> Option<RuntimeError> {
    guion_vm_core::value_limit_error(value, &policy.vm_limits(), span)
}

fn value_limit_error_at_boundary(
    value: &Value,
    policy: &HostPolicy,
    span: Span,
) -> Option<RuntimeError> {
    guion_vm_core::value_limit_error_at_boundary(value, &policy.vm_limits(), span)
}

struct HostOperationProfileTimer {
    profile: Arc<RuntimeProfileCounters>,
    operation: &'static str,
    started: Instant,
}

impl Drop for HostOperationProfileTimer {
    fn drop(&mut self) {
        self.profile.record_host_operation(
            self.operation,
            self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        );
    }
}

fn record_native_host_operation(
    profile: Option<&Arc<RuntimeProfileCounters>>,
    started: Option<Instant>,
    operation: &'static str,
) {
    if let (Some(profile), Some(started)) = (profile, started) {
        if profile.should_sample_host_operation() {
            profile.record_host_operation(
                operation,
                started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            );
        }
    }
}

impl VmHost for Instance {
    const LABELS: bool = true;

    #[inline]
    fn labels(&mut self) -> Option<&mut LabelState> {
        self.labels.as_deref_mut()
    }

    fn check_label_effect(
        &mut self,
        frame: &guion_vm_core::labels::FrameLabels,
        instruction: &guion_model::Instruction,
        stack: &[Value],
    ) -> Result<(), RuntimeError> {
        self.check_labels(frame, instruction, stack)
    }

    fn artifact(&self) -> &Arc<Artifact> {
        &self.artifact
    }

    fn register_programs(&self) -> Option<Arc<RegisterPrograms>> {
        Some(Arc::clone(&self.registers))
    }

    fn limits(&self) -> VmLimits {
        self.policy.vm_limits()
    }

    fn externally_cancelled(&self) -> bool {
        self.cancelled
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
            || self.policy.deadline_passed()
            || self
                .labels
                .as_ref()
                .is_some_and(|labels| labels.plan().is_refused())
    }

    fn program_output_bytes(&self) -> usize {
        self.stdout_bytes()
            .saturating_add(self.program_stderr.len())
    }

    fn write_program_output(
        &mut self,
        stream: OutputStream,
        text: &str,
        span: Span,
    ) -> Result<(), RuntimeError> {
        let kind = match stream {
            OutputStream::Stdout => EffectKind::ProgramOutput,
            OutputStream::Stderr => EffectKind::ProgramErrorOutput,
        };
        let written = self.without_replayed_output(stream, text);
        if written.is_empty() && !text.is_empty() {
            return Ok(());
        }
        let text = written;
        if self.policy.streaming_output {
            if self.program_output_bytes().saturating_add(text.len())
                > self.policy.output_limit_bytes
            {
                return Err(RuntimeError::new(
                    "R_OUTPUT_LIMIT",
                    "program output exceeds the configured limit",
                    span,
                ));
            }
            self.stream_text(stream, text).map_err(|mut error| {
                error.trace = vec![span];
                error
            })?;
        } else {
            match stream {
                OutputStream::Stdout => self.output.push_str(text),
                OutputStream::Stderr => self.program_stderr.push_str(text),
            }
        }
        let effect = self.begin_effect(kind, format!("{} bytes", text.len()));
        self.finish_effect(effect, EffectOutcome::Returned);
        Ok(())
    }

    fn starts_vm_frame_directly(&self, index: usize) -> bool {
        // `start_guest_frame` without native code: the depth check, then `new_vm_frame`.
        !self.native_call_allowed(index)
    }

    fn start_frame(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        budget: &Arc<Budget>,
        call_site: Option<Span>,
    ) -> Result<FrameStart, RuntimeError> {
        let allow_native = self.native_call_allowed(index);
        self.start_guest_frame(index, args, depth, budget.clone(), call_site, allow_native)
    }

    fn host_call(
        &mut self,
        external: &ExternalFunction,
        args: &[Value],
        span: Span,
    ) -> Result<HostCallAnswer, RuntimeError> {
        let name = host_function_name(external);
        let Some(tape) = self.tape.clone() else {
            return self
                .host_call_live(external, &name, args, span)
                .map(HostCallAnswer::Value);
        };
        let mut before = Vec::with_capacity(args.len() + 1);
        before.push(Value::Text(name.as_str().into()));
        before.extend_from_slice(args);
        if tape.is_replay() {
            // A replay never reaches the registered function: the tape supplies the answer.
            let (_, values) = tape.replay(&self.tape_lane, "host_call", &name, span, &before)??;
            return match values.into_iter().next() {
                Some(Value::List(answer)) if answer.len() == 1 => {
                    Ok(HostCallAnswer::Value(answer[0].clone()))
                }
                _ => Err(RuntimeError::new(
                    "R_TAPE",
                    format!("the tape holds no result for host function `{name}`"),
                    span,
                )),
            };
        }
        let result = self.host_call_live(external, &name, args, span);
        let after = result.as_ref().map(|value| {
            // The answer goes on the tape inside a list: a bare value equal to the name or an
            // argument would be taken for part of the call itself.
            vec![Value::List(Shared::new(vec![value.clone()]))]
        });
        tape.record(
            &self.tape_lane,
            "host_call",
            &name,
            span,
            &before,
            &match (&after, &result) {
                (Ok(after), _) => Ok(after.as_slice()),
                (Err(_), Err(error)) => Err(error),
                (Err(_), Ok(_)) => unreachable!(),
            },
        )?;
        result.map(HostCallAnswer::Value)
    }

    fn host_op(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        if self.labels.is_some() {
            let HostOpContext {
                instruction,
                function,
                stack,
                locals,
                budget,
                depth,
            } = context;
            self.host_op_on_tape(HostOpContext {
                instruction,
                function,
                stack: &mut *stack,
                locals,
                budget,
                depth,
            })?;
            self.note_label_opened(&instruction.op, stack);
            return Ok(());
        }
        self.host_op_on_tape(context)
    }
}

impl Instance {
    /// Run one host instruction, recording it to a tape or answering it from one.
    #[inline(always)]
    fn host_op_on_tape(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        let Some(tape) = self.tape.clone() else {
            return self.host_op_inner(context);
        };
        if !tape::is_world_operation(&context.instruction.op) {
            return self.host_op_inner(context);
        }
        let HostOpContext {
            instruction,
            function,
            stack,
            locals,
            budget,
            depth,
        } = context;
        let operation = opcode_profile_name(&instruction.op);
        if tape.is_replay() {
            // A replayed wait_within makes the live task match what the recording saw.
            let waited_task = matches!(instruction.op, Op::TaskWaitWithin)
                .then(|| stack.len().checked_sub(2).map(|at| stack[at].clone()))
                .flatten();
            // A replayed first_ready settles the task it named, as `wait` would have.
            let raced_tasks = matches!(instruction.op, Op::FirstReady(_))
                .then(|| stack.len().checked_sub(2).map(|at| stack[at].clone()))
                .flatten();
            return match tape.replay(
                &self.tape_lane,
                operation,
                &function.name,
                instruction.span,
                stack.as_slice(),
            )? {
                Ok((kept, values)) => {
                    if let Some(task) = waited_task {
                        let timed_out = matches!(
                            values.first(),
                            Some(Value::ResultErr(error))
                                if matches!(error.as_ref(), Value::TaskError(fault) if fault.code == "R_DEADLINE")
                        );
                        self.task_settle_replayed_wait(&task, timed_out, budget, instruction.span)?;
                    }
                    if let Some(Value::List(tasks)) = raced_tasks {
                        let winner = match values.first() {
                            Some(Value::OptionSome(ready)) => match ready.as_ref() {
                                Value::Record(_, fields) => match fields.first() {
                                    Some(Value::Int(position)) => position.to_usize(),
                                    _ => None,
                                },
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(task) = winner.and_then(|position| tasks.get(position)) {
                            self.task_settle_replayed_wait(task, false, budget, instruction.span)?;
                        }
                    }
                    stack.truncate(kept);
                    stack.extend(values);
                    Ok(())
                }
                Err(error) => Err(error),
            };
        }
        let before = stack.clone();
        let result = self.host_op_inner(HostOpContext {
            instruction,
            function,
            stack: &mut *stack,
            locals,
            budget,
            depth,
        });
        let after = match &result {
            Ok(()) => Ok(stack.as_slice()),
            Err(error) => Err(error),
        };
        tape.record(
            &self.tape_lane,
            operation,
            &function.name,
            instruction.span,
            &before,
            &after,
        )?;
        result
    }
}

impl Instance {
    /// Run one host instruction. The instructions that call guest functions (`map_list` and the
    /// other higher-order builtins, the sorts that take a function, `merge_sorted_by_int_key`) run
    /// in their own small function: each of them re-enters the VM, so a guest recursion through
    /// them nests this frame once per level, and it must not carry the stack of every other host
    /// instruction. In a release build `host_op_body` reserves about 9 KiB, which put a program
    /// that recurses through `map_list` past a 2 MiB thread stack before `R_CALL_DEPTH`.
    #[inline(always)]
    fn host_op_inner(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        if reenters_vm(&context.instruction.op) {
            self.host_reentrant_op(context)
        } else {
            self.host_op_body(context)
        }
    }

    #[inline(never)]
    fn host_reentrant_op(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        let HostOpContext {
            instruction,
            function,
            stack,
            locals,
            budget,
            depth,
        } = context;
        let _profile_timer = budget
            .runtime_profile
            .as_ref()
            .filter(|profile| profile.should_sample_host_operation())
            .cloned()
            .map(|profile| HostOperationProfileTimer {
                profile,
                operation: opcode_profile_name(&instruction.op),
                started: Instant::now(),
            });
        let _ = (function, &locals);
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
                        instruction.span,
                    )
                })?
            };
        }
        // The sorts and `parallel_map` that take a function value on the stack run as the
        // operations that carry a function index; the other higher-order builtins have their
        // own arms below.
        let (static_form, static_captured) = match &instruction.op {
            Op::HigherOrder(kind) => {
                match self.static_higher_order(*kind, stack, instruction.span)? {
                    Some((op, captured)) => (Some(op), captured),
                    None => (None, None),
                }
            }
            _ => (None, None),
        };
        match *static_form.as_ref().unwrap_or(&instruction.op) {
            Op::HigherOrder(kind) => {
                let (target, captured) = match pop!() {
                    Value::Function(index) => (index, None),
                    Value::Closure(index, values) => (index, Some(values)),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_FN_INVALID",
                            "function value does not name a function of this program",
                            instruction.span,
                        ));
                    }
                };
                let wanted = if kind == HigherOrderKind::FoldList {
                    2
                } else {
                    1
                };
                if self.artifact.functions.get(target).is_none_or(|callee| {
                    callee.parameters.len()
                        != wanted + captured.as_ref().map_or(0, |values| values.len())
                }) {
                    return Err(RuntimeError::new(
                        "R_FN_INVALID",
                        "function value does not name a function of this program",
                        instruction.span,
                    ));
                }
                let initial = if kind == HigherOrderKind::FoldList {
                    Some(pop!())
                } else {
                    None
                };
                let list = match pop!() {
                    Value::List(values) => HigherOrderList::Values(values),
                    Value::Float64List(values) => HigherOrderList::Floats(values),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            format!("{} requires a List", kind.name()),
                            instruction.span,
                        ));
                    }
                };
                let result = self.run_higher_order(
                    HigherOrderRun {
                        kind,
                        target,
                        captured,
                        initial,
                        list,
                        depth,
                        span: instruction.span,
                    },
                    budget,
                )?;
                push_stack!(result);
            }
            Op::SortBy(target) => {
                let mut values = match pop!() {
                    Value::List(values) => values.as_ref().clone(),
                    Value::Float64List(values) => {
                        values.iter().copied().map(Value::Float64).collect()
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by requires a List",
                            instruction.span,
                        ));
                    }
                };
                let allocation = size_of::<Vec<Value>>()
                    .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                    .saturating_add(
                        values
                            .iter()
                            .map(cloned_value_allocation)
                            .fold(0usize, usize::saturating_add),
                    );
                charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                let mut caller = TargetCaller::open(
                    self,
                    target,
                    static_captured,
                    2,
                    depth + 1,
                    budget,
                    &|result, _| *result == Type::Int,
                );
                if values.len() <= 32 {
                    for index in 1..values.len() {
                        let value = values[index].clone();
                        let mut position = index;
                        while position > 0 {
                            let ordering = match caller.call(
                                self,
                                budget,
                                instruction.span,
                                Some(&value),
                                &values[position - 1],
                            )? {
                                Value::Int(ordering) => ordering,
                                _ => {
                                    return Err(RuntimeError::new(
                                        "R_TYPE_INVALID",
                                        "sort comparator must return Int",
                                        instruction.span,
                                    ));
                                }
                            };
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
                    charge_allocation(budget.as_ref(), index_storage, instruction.span)?;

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
                                let take_left = self.sort_by_left_before_or_equal(
                                    &mut caller,
                                    &values[order[left]],
                                    &values[order[right]],
                                    budget,
                                    instruction.span,
                                )?;
                                if take_left {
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

                    let mut visited = vec![false; length];
                    for start in 0..length {
                        if visited[start] {
                            continue;
                        }
                        let mut current = start;
                        loop {
                            visited[current] = true;
                            let next = order[current];
                            if next == start {
                                break;
                            }
                            values.swap(current, next);
                            current = next;
                        }
                    }
                }
                push_stack!(Value::from_list_items(values));
            }
            Op::SortByIntKey(target) => {
                let mut values = match pop!() {
                    Value::List(values) => values.as_ref().clone(),
                    Value::Float64List(values) => {
                        values.iter().copied().map(Value::Float64).collect()
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by_int_key requires a List",
                            instruction.span,
                        ));
                    }
                };
                let length = values.len();
                charge_allocation(
                    budget.as_ref(),
                    sort_allocation(&values, size_of::<BigInt>()),
                    instruction.span,
                )?;

                let mut keys = Vec::with_capacity(length);
                let mut caller = TargetCaller::open(
                    self,
                    target,
                    static_captured,
                    1,
                    depth + 1,
                    budget,
                    &|result, _| *result == Type::Int,
                );
                for value in &values {
                    match caller.call(self, budget, instruction.span, None, value)? {
                        Value::Int(key) => keys.push(key),
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "sort_by_int_key key function must return Int",
                                instruction.span,
                            ));
                        }
                    }
                }
                drop(caller);

                let order = stable_sort_order(
                    length,
                    |left, right| keys[left].cmp(&keys[right]),
                    budget.as_ref(),
                    instruction.span,
                )?;
                apply_sort_order(&mut values, &order);
                push_stack!(Value::from_list_items(values));
            }
            Op::SortByKey(target) => {
                let mut values = match pop!() {
                    Value::List(values) => values.as_ref().clone(),
                    Value::Float64List(values) => {
                        values.iter().copied().map(Value::Float64).collect()
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by requires a List",
                            instruction.span,
                        ));
                    }
                };
                let length = values.len();
                charge_allocation(
                    budget.as_ref(),
                    sort_allocation(&values, size_of::<SortKey>()),
                    instruction.span,
                )?;

                // The key function runs once per item, in input order; the comparisons below
                // read the saved keys and never call it again.
                let mut keys: Vec<SortKey> = Vec::with_capacity(length);
                let mut caller = TargetCaller::open(
                    self,
                    target,
                    static_captured,
                    1,
                    depth + 1,
                    budget,
                    &|result, _| matches!(result, Type::Int | Type::Float64),
                );
                for value in &values {
                    let key = caller.call(self, budget, instruction.span, None, value)?;
                    let Some(key) = SortKey::from_value(&key) else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by key function must return Text, Int or Float64",
                            instruction.span,
                        ));
                    };
                    if keys.first().is_some_and(|first| {
                        std::mem::discriminant(first) != std::mem::discriminant(&key)
                    }) {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort_by key function must return one key type",
                            instruction.span,
                        ));
                    }
                    keys.push(key);
                }
                drop(caller);

                let order = stable_sort_order(
                    length,
                    |left, right| keys[left].compare(&keys[right]),
                    budget.as_ref(),
                    instruction.span,
                )?;
                apply_sort_order(&mut values, &order);
                push_stack!(Value::from_list_items(values));
            }
            Op::MergeSortedByIntKey(target) => {
                let input_feeds = match pop!() {
                    Value::List(feeds) => feeds.as_ref().clone(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "merge_sorted_by_int_key requires a List of Lists",
                            instruction.span,
                        ));
                    }
                };
                let mut feeds = Vec::with_capacity(input_feeds.len());
                let mut total = 0usize;
                for feed in input_feeds {
                    let values: Shared<Vec<Value>> = match feed {
                        Value::List(values) => values,
                        Value::Float64List(values) => {
                            Shared::new(values.iter().copied().map(Value::Float64).collect())
                        }
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "merge_sorted_by_int_key requires each feed to be a List",
                                instruction.span,
                            ));
                        }
                    };
                    total = total.saturating_add(values.len());
                    feeds.push(values);
                }
                if total > self.policy.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "merged list exceeds the configured collection limit",
                        instruction.span,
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
                let key_storage = size_of::<Vec<Shared<Vec<Value>>>>()
                    .saturating_add(feeds.len().saturating_mul(size_of::<Shared<Vec<Value>>>()))
                    .saturating_add(size_of::<Vec<Vec<BigInt>>>())
                    .saturating_add(feeds.len().saturating_mul(size_of::<Vec<BigInt>>()))
                    .saturating_add(total.saturating_mul(size_of::<BigInt>()))
                    .saturating_add(size_of::<Vec<usize>>())
                    .saturating_add(feeds.len().saturating_mul(size_of::<usize>()));
                charge_allocation(
                    budget.as_ref(),
                    value_allocation.saturating_add(key_storage),
                    instruction.span,
                )?;

                let mut keys = Vec::with_capacity(feeds.len());
                let mut caller = TargetCaller::open(
                    self,
                    target,
                    static_captured,
                    1,
                    depth + 1,
                    budget,
                    &|result, _| *result == Type::Int,
                );
                for feed in &feeds {
                    let mut feed_keys = Vec::with_capacity(feed.len());
                    for value in feed.iter() {
                        match caller.call(self, budget, instruction.span, None, value)? {
                            Value::Int(key) => feed_keys.push(key),
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "merge_sorted_by_int_key key function must return Int",
                                    instruction.span,
                                ));
                            }
                        }
                    }
                    for index in 1..feed_keys.len() {
                        consume_sort_step(budget.as_ref(), instruction.span)?;
                        if feed_keys[index] < feed_keys[index - 1] {
                            return Err(RuntimeError::new(
                                "R_SORT_ORDER",
                                "merge_sorted_by_int_key feeds must already be sorted by key",
                                instruction.span,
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
                            consume_sort_step(budget.as_ref(), instruction.span)?;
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
                push_stack!(Value::from_list_items(output));
            }
            ref other => {
                return Err(RuntimeError::new(
                    "R_HOST_UNSUPPORTED",
                    format!("instruction {other:?} does not call a guest function"),
                    instruction.span,
                ));
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn host_op_body(&mut self, context: HostOpContext<'_>) -> Result<(), RuntimeError> {
        let HostOpContext {
            instruction,
            function,
            stack,
            locals,
            budget,
            depth,
        } = context;
        let _profile_timer = budget
            .runtime_profile
            .as_ref()
            .filter(|profile| profile.should_sample_host_operation())
            .cloned()
            .map(|profile| HostOperationProfileTimer {
                profile,
                operation: opcode_profile_name(&instruction.op),
                started: Instant::now(),
            });
        // The `Json` instructions have one implementation, shared with the browser VM's host
        // (`guion_vm_core::run_json_instruction`), so the two behave the same by construction.
        // The data-library projections below (`JsonIntColumn` and the like) stay here.
        let mut json_context = HostOpContext {
            instruction,
            function,
            stack: &mut *stack,
            locals: &mut *locals,
            budget,
            depth,
        };
        if guion_vm_core::run_json_instruction(&mut json_context, &self.policy.vm_limits())? {
            return Ok(());
        }
        if guion_vm_core::run_text_case_instruction(&mut json_context, &self.policy.vm_limits())? {
            return Ok(());
        }
        if guion_vm_core::run_list_instruction(&mut json_context, &self.policy.vm_limits())? {
            return Ok(());
        }
        if guion_vm_core::run_collection_instruction(&mut json_context, &self.policy.vm_limits())? {
            return Ok(());
        }
        if guion_vm_core::run_radix_instruction(&mut json_context, &self.policy.vm_limits())? {
            return Ok(());
        }
        if guion_vm_core::run_pure_instruction(
            &mut json_context,
            &self.policy.vm_limits(),
            guion_vm_core::PureServices {
                artifact: &self.artifact,
                toml: &mut self.toml_documents,
                xml: &mut self.xml_documents,
                decompress_ceiling: budget
                    .decompress_ceiling(self.policy.decompress_limit_bytes as u64),
                max_workers: Some(self.policy.max_parallelism),
            },
        )? {
            return Ok(());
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
                        instruction.span,
                    )
                })?
            };
        }
        // The sorts and `parallel_map` that take a function value on the stack run as the
        // operations that carry a function index; the other higher-order builtins have their
        // own arms below.
        let (static_form, static_captured) = match &instruction.op {
            Op::HigherOrder(kind) => {
                match self.static_higher_order(*kind, stack, instruction.span)? {
                    Some((op, captured)) => (Some(op), captured),
                    None => (None, None),
                }
            }
            _ => (None, None),
        };
        match *static_form.as_ref().unwrap_or(&instruction.op) {
            Op::HigherOrder(HigherOrderKind::StartTask) => {
                let (function, captured) = match pop!() {
                    Value::Function(index) => (index, Vec::new()),
                    Value::Closure(index, values) => {
                        if values.iter().any(value_cannot_cross_threads) {
                            return Err(RuntimeError::new(
                                "R_FN_CLOSURE",
                                "a task cannot capture a native resource, task or channel; it cannot be sent to another thread",
                                instruction.span,
                            ));
                        }
                        (index, values.as_ref().clone())
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_FN_INVALID",
                            "function value does not name a function of this program",
                            instruction.span,
                        ));
                    }
                };
                let argument = pop!();
                let task =
                    self.task_start(function, captured, argument, depth + 1, instruction.span)?;
                push_stack!(task);
            }
            Op::TogetherEnter => self.together_enter(budget),
            Op::ChannelNew(_) => {
                let capacity = pop!();
                let channel = self.channel_new(&capacity, instruction.span)?;
                push_stack!(channel);
            }
            Op::ChannelSend => {
                let value = pop!();
                let channel = pop!();
                let result = self.channel_send(&channel, value, budget, instruction.span)?;
                push_stack!(result);
            }
            Op::ChannelReceive => {
                let channel = pop!();
                let result = self.channel_receive(&channel, budget, instruction.span)?;
                push_stack!(result);
            }
            Op::ChannelClose => {
                let channel = pop!();
                self.channel_close(&channel, instruction.span)?;
                push_stack!(Value::Unit);
            }
            Op::FirstReady(record) | Op::FirstValue(record) => {
                let milliseconds = match pop!() {
                    Value::Int(value) => value.to_i64().filter(|value| *value >= 0),
                    _ => None,
                };
                let items = pop!();
                let name = self
                    .artifact
                    .records
                    .get(record)
                    .map(|record| record.name.clone())
                    .ok_or_else(|| {
                        RuntimeError::new(
                            "R_ARTIFACT_INVALID",
                            "first_ready references a missing record definition",
                            instruction.span,
                        )
                    })?;
                let result = self.first_of(
                    &items,
                    matches!(instruction.op, Op::FirstReady(_)),
                    name,
                    milliseconds.map(|value| Duration::from_millis(value as u64)),
                    budget,
                    instruction.span,
                )?;
                push_stack!(result);
            }
            Op::TogetherExit => self.together_exit(instruction.span)?,
            Op::TaskWait => {
                let task = pop!();
                let result = self.task_wait(&task, None, budget, instruction.span)?;
                push_stack!(result);
            }
            Op::TaskWaitWithin => {
                let milliseconds = match pop!() {
                    Value::Int(value) => value.to_i64().unwrap_or(0).max(0) as u64,
                    _ => 0,
                };
                let task = pop!();
                let result = self.task_wait(
                    &task,
                    Some(Duration::from_millis(milliseconds)),
                    budget,
                    instruction.span,
                )?;
                push_stack!(result);
            }
            Op::HigherOrder(HigherOrderKind::TryParallelMap) => {
                let span = instruction.span;
                let limits = match pop!() {
                    Value::Record(name, fields) if name == "Workers" && fields.len() == 3 => {
                        let mut numbers = [0i64; 3];
                        for (slot, field) in numbers.iter_mut().zip(fields.iter()) {
                            *slot = match field {
                                Value::Int(value) => value.to_i64().unwrap_or(-1),
                                _ => -1,
                            };
                        }
                        numbers
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "try_parallel_map limits must be Workers",
                            span,
                        ));
                    }
                };
                let [at_once, each_ms, all_ms] = limits;
                if at_once < 1 || each_ms < 0 || all_ms < 0 {
                    return Err(RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        "Workers needs at_once of at least 1, and each_ms and all_ms of 0 (no limit) or more",
                        span,
                    ));
                }
                let limit = at_once as usize;
                if limit > self.policy.max_parallelism {
                    return Err(RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        format!(
                            "worker limit {limit} is above this project's limit of {}\n  raise it in guion.toml:   [runtime] max_parallelism = {limit}",
                            self.policy.max_parallelism
                        ),
                        span,
                    ));
                }
                let (target, captured) = match pop!() {
                    Value::Function(index) => (index, None),
                    Value::Closure(index, values) => (index, Some(values)),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_FN_INVALID",
                            "function value does not name a function of this program",
                            span,
                        ));
                    }
                };
                let values = match pop!() {
                    Value::List(values) => values.as_ref().clone(),
                    Value::Float64List(values) => {
                        values.iter().copied().map(Value::Float64).collect()
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "try_parallel_map requires a List",
                            span,
                        ));
                    }
                };
                let input_copy_bytes = size_of::<Vec<Value>>()
                    .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                    .saturating_add(
                        values
                            .iter()
                            .map(cloned_value_allocation)
                            .fold(0usize, usize::saturating_add),
                    );
                charge_allocation(budget.as_ref(), input_copy_bytes, span)?;
                let deadlines = TryLimits {
                    each_ms: each_ms as u64,
                    all_ms: all_ms as u64,
                };
                match self.parallel_map(
                    target,
                    values,
                    ParallelRun {
                        limit,
                        try_limits: Some(deadlines),
                        captured,
                    },
                    depth + 1,
                    budget.clone(),
                    span,
                ) {
                    Ok(ParallelOutcome::Items(items)) => {
                        let outcomes = items
                            .into_iter()
                            .map(|item| match item {
                                Ok(value) => Value::ResultOk(Box::new(value)),
                                Err(error) => {
                                    Value::ResultErr(Box::new(Value::TaskError(Box::new(error))))
                                }
                            })
                            .collect::<Vec<_>>();
                        push_stack!(Value::List(Shared::new(outcomes)));
                    }
                    Ok(ParallelOutcome::Whole(_)) => {
                        return Err(RuntimeError::new(
                            "R_WORKER_CANCELLED",
                            "try_parallel_map returned one combined result",
                            span,
                        ));
                    }
                    Err(mut error) => {
                        error.trace.push(span);
                        return Err(error);
                    }
                }
            }
            Op::ParallelMap(target) => {
                let limit = match pop!() {
                    Value::Int(n) => n.to_usize(),
                    _ => None,
                }
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        "parallel_map worker limit must be a positive machine-sized integer",
                        instruction.span,
                    )
                })?;
                if limit > self.policy.max_parallelism {
                    return Err(RuntimeError::new(
                        "R_PARALLEL_LIMIT",
                        format!(
                            "worker limit {limit} is above this project's limit of {}\n  raise it in guion.toml:   [runtime] max_parallelism = {limit}",
                            self.policy.max_parallelism
                        ),
                        instruction.span,
                    ));
                }
                let values = match pop!() {
                    Value::List(values) => values.as_ref().clone(),
                    Value::Float64List(values) => {
                        values.iter().copied().map(Value::Float64).collect()
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "parallel_map requires a List",
                            instruction.span,
                        ));
                    }
                };
                let input_copy_bytes = size_of::<Vec<Value>>()
                    .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                    .saturating_add(
                        values
                            .iter()
                            .map(cloned_value_allocation)
                            .fold(0usize, usize::saturating_add),
                    );
                charge_allocation(budget.as_ref(), input_copy_bytes, instruction.span)?;
                match self.parallel_map(
                    target,
                    values,
                    ParallelRun {
                        limit,
                        try_limits: None,
                        captured: static_captured,
                    },
                    depth + 1,
                    budget.clone(),
                    instruction.span,
                ) {
                    Ok(ParallelOutcome::Whole(Ok(results))) => {
                        push_stack!(Value::ResultOk(Box::new(Value::from_list_items(results))))
                    }
                    Ok(ParallelOutcome::Whole(Err(error))) => {
                        push_stack!(Value::ResultErr(Box::new(Value::TaskError(Box::new(
                            error
                        )))))
                    }
                    Ok(ParallelOutcome::Items(_)) => {
                        return Err(RuntimeError::new(
                            "R_WORKER_CANCELLED",
                            "parallel_map returned per-item results",
                            instruction.span,
                        ));
                    }
                    Err(mut error) => {
                        error.trace.push(instruction.span);
                        return Err(error);
                    }
                }
            }
            Op::SortNatural => {
                let list = pop!();
                match list {
                    Value::Float64List(floats) => {
                        let length = floats.len();
                        let mut sorted: Vec<guion_model::Float64> = floats.as_ref().clone();
                        charge_allocation(
                            budget.as_ref(),
                            size_of::<Vec<guion_model::Float64>>()
                                .saturating_add(
                                    length.saturating_mul(
                                        size_of::<guion_model::Float64>()
                                            .saturating_add(size_of::<usize>().saturating_mul(2))
                                            .saturating_add(size_of::<bool>()),
                                    ),
                                )
                                .saturating_add(size_of::<Vec<usize>>().saturating_mul(2))
                                .saturating_add(size_of::<Vec<bool>>()),
                            instruction.span,
                        )?;
                        let order = stable_sort_order(
                            length,
                            |left, right| {
                                guion_model::sort_order_f64(floats[left].get(), floats[right].get())
                            },
                            budget.as_ref(),
                            instruction.span,
                        )?;
                        apply_sort_order(&mut sorted, &order);
                        push_stack!(Value::Float64List(guion_model::Shared::new(sorted)));
                    }
                    Value::List(items) => {
                        let length = items.len();
                        if length < 2 {
                            push_stack!(Value::List(items));
                        } else {
                            let mut values = items.as_ref().clone();
                            charge_allocation(
                                budget.as_ref(),
                                sort_allocation(&values, 0),
                                instruction.span,
                            )?;
                            let first = std::mem::discriminant(&values[0]);
                            if !values.iter().all(|value| {
                                matches!(value, Value::Int(_) | Value::Float64(_) | Value::Text(_))
                                    && std::mem::discriminant(value) == first
                            }) {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "sort requires a List of Text, Int or Float64",
                                    instruction.span,
                                ));
                            }
                            let order = stable_sort_order(
                                length,
                                |left, right| match (&values[left], &values[right]) {
                                    (Value::Int(a), Value::Int(b)) => a.cmp(b),
                                    (Value::Float64(a), Value::Float64(b)) => {
                                        guion_model::sort_order_f64(a.get(), b.get())
                                    }
                                    (Value::Text(a), Value::Text(b)) => {
                                        a.as_bytes().cmp(b.as_bytes())
                                    }
                                    _ => CmpOrdering::Equal,
                                },
                                budget.as_ref(),
                                instruction.span,
                            )?;
                            apply_sort_order(&mut values, &order);
                            push_stack!(Value::from_list_items(values));
                        }
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sort requires a List",
                            instruction.span,
                        ));
                    }
                }
            }
            Op::HttpGet => {
                let url = match pop!() {
                    Value::Text(url) => url,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "http_get URL must be Text",
                            instruction.span,
                        ));
                    }
                };
                let http = self.shared_http_client(instruction.span)?;
                let effect =
                    self.begin_effect(EffectKind::HttpRequest, http_effect_target("GET", &url));
                match perform_http_get(&http, &self.policy, &url, budget.as_ref()) {
                    Ok(text) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        charge_allocation(
                            budget.as_ref(),
                            size_of::<String>().saturating_add(text.len()),
                            instruction.span,
                        )?;
                        push_stack!(Value::ResultOk(Box::new(Value::Text(text.into()))));
                    }
                    Err(mut error) => {
                        if budget.is_cancelled() {
                            self.finish_effect(effect, EffectOutcome::Interrupted);
                            return Ok(());
                        }
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        error.trace.push(instruction.span);
                        push_stack!(Value::ResultErr(Box::new(Value::HttpError(Box::new(
                            error
                        )))));
                    }
                }
            }
            Op::HttpRequest | Op::HttpRequestWithTimeout | Op::HttpRequestBytes => {
                let byte_response = matches!(&instruction.op, Op::HttpRequestBytes);
                let has_timeout = matches!(
                    &instruction.op,
                    Op::HttpRequestWithTimeout | Op::HttpRequestBytes
                );
                let request_timeout = if has_timeout {
                    match pop!() {
                        Value::Int(milliseconds) => match milliseconds
                            .to_usize()
                            .and_then(|value| u64::try_from(value).ok())
                        {
                            Some(value) if value > 0 => self
                                .policy
                                .cap(self.policy.http_timeout.min(Duration::from_millis(value))),
                            _ => {
                                let mut error = http_error(
                                    "R_HTTP_TIMEOUT",
                                    "per-request timeout_ms must be a positive 64-bit integer",
                                );
                                error.trace.push(instruction.span);
                                push_stack!(Value::ResultErr(Box::new(Value::HttpError(
                                    Box::new(error)
                                ))));
                                return Ok(());
                            }
                        },
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "HTTP timeout_ms must be Int",
                                instruction.span,
                            ));
                        }
                    }
                } else {
                    self.policy.cap(self.policy.http_timeout)
                };
                let body = match pop!() {
                    Value::Text(body) if !byte_response => body.as_bytes().to_vec(),
                    Value::Bytes(body) if byte_response => body.as_ref().clone(),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            if byte_response {
                                "http_request_bytes body must be Bytes"
                            } else {
                                "http_request body must be Text"
                            },
                            instruction.span,
                        ));
                    }
                };
                let headers = match pop!() {
                    Value::Map(headers) => {
                        let mut decoded = BTreeMap::new();
                        for (name, value) in headers.iter() {
                            let Value::Text(value) = value else {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "http_request headers must contain Text values",
                                    instruction.span,
                                ));
                            };
                            decoded.insert(name.to_string(), value.to_string());
                        }
                        decoded
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "http_request headers must be Map[Text]",
                            instruction.span,
                        ));
                    }
                };
                let url = match pop!() {
                    Value::Text(url) => url,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "http_request URL must be Text",
                            instruction.span,
                        ));
                    }
                };
                let method = match pop!() {
                    Value::Text(method) => method,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "http_request method must be Text",
                            instruction.span,
                        ));
                    }
                };
                let http = self.shared_http_client(instruction.span)?;
                let effect =
                    self.begin_effect(EffectKind::HttpRequest, http_effect_target(&method, &url));
                match perform_http_request_bytes(
                    &http,
                    &self.policy,
                    HttpRequestBytes {
                        method: &method,
                        input: &url,
                        headers: &headers,
                        body: &body,
                        timeout: request_timeout,
                    },
                    budget.as_ref(),
                ) {
                    Ok(response) => {
                        if byte_response {
                            self.finish_effect(effect, EffectOutcome::Returned);
                            let size = response.body.len().saturating_add(
                                response
                                    .headers
                                    .iter()
                                    .map(|(k, v)| k.len() + v.len())
                                    .sum::<usize>(),
                            );
                            charge_allocation(budget.as_ref(), size, instruction.span)?;
                            let response_headers = response
                                .headers
                                .into_iter()
                                .map(|(key, value)| (key, Value::Text(value.into())))
                                .collect();
                            push_stack!(Value::ResultOk(Box::new(Value::Record(
                                "HttpResponse".into(),
                                Shared::new(vec![
                                    Value::Int(BigInt::from_i64(response.status as i64)),
                                    Value::Map(Shared::new(response_headers)),
                                    Value::Bytes(Shared::new(response.body)),
                                ]),
                            ))));
                        } else {
                            match response.into_text_json(self.policy.max_text_bytes) {
                                Ok(response) => {
                                    self.finish_effect(effect, EffectOutcome::Returned);
                                    let value = finish_json_value(
                                        response,
                                        &self.policy.vm_limits(),
                                        budget.as_ref(),
                                        instruction.span,
                                    )?;
                                    push_stack!(Value::ResultOk(Box::new(value)));
                                }
                                Err(mut error) => {
                                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                                    error.trace.push(instruction.span);
                                    push_stack!(Value::ResultErr(Box::new(Value::HttpError(
                                        Box::new(error)
                                    ))));
                                }
                            }
                        }
                    }
                    Err(mut error) => {
                        if budget.is_cancelled() {
                            self.finish_effect(effect, EffectOutcome::Interrupted);
                            return Ok(());
                        }
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        error.trace.push(instruction.span);
                        push_stack!(Value::ResultErr(Box::new(Value::HttpError(Box::new(
                            error
                        )))));
                    }
                }
            }
            Op::FileOpenLines | Op::CsvOpen => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "file reader path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path(&self.policy, &path, false, instruction.span) {
                    Ok(path) => path,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
                let opened = if instruction.op == Op::FileOpenLines {
                    self.readers.open_lines(resolved)
                } else {
                    self.readers.open_csv(resolved)
                };
                match opened {
                    Ok(handle) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        let (owner, id) = handle.parts();
                        push_stack!(Value::ResultOk(Box::new(Value::NativeResource(
                            Shared::new(NativeResourceValue::new("FileReader", owner, id),)
                        ))));
                    }
                    Err(error) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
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
                        push_stack!(file_error_result(RuntimeError::new(
                            code,
                            error.message,
                            instruction.span
                        )));
                    }
                }
            }
            Op::FileNextLine | Op::CsvNext | Op::FileClose => {
                let value = pop!();
                let handle = runtime_reader_handle(&value, instruction.span)?;
                if instruction.op == Op::FileClose {
                    match self.readers.close(handle) {
                        Ok(()) => push_stack!(Value::ResultOk(Box::new(Value::Unit))),
                        Err(error) => {
                            let error = reader_runtime_error(
                                error.kind,
                                error.message,
                                error.line,
                                error.column,
                                instruction.span,
                            );
                            if error.code == "R_FILE_LIMIT" {
                                return Err(error);
                            }
                            push_stack!(file_error_result(error));
                        }
                    }
                } else if instruction.op == Op::FileNextLine {
                    match self.readers.next_line(handle) {
                        Ok(Some(line)) => push_stack!(Value::ResultOk(Box::new(
                            Value::OptionSome(Box::new(Value::Record(
                                self.readers.line_record_name(&self.artifact.records),
                                Shared::new(vec![
                                    Value::Int(BigInt::from_usize(line.number)),
                                    Value::Text(line.text)
                                ]),
                            )))
                        ))),
                        Ok(None) => push_stack!(Value::ResultOk(Box::new(Value::OptionNone))),
                        Err(error) => push_stack!(file_error_result(reader_runtime_error(
                            error.kind,
                            error.message,
                            error.line,
                            error.column,
                            instruction.span
                        ))),
                    }
                } else {
                    match self.readers.next_csv(handle) {
                        Ok(Some(row)) => {
                            let within_limits = self.policy.max_integer_digits >= 19
                                && row.fields.len() <= self.policy.max_collection_items
                                && row
                                    .fields
                                    .iter()
                                    .all(|field| field.len() <= self.policy.max_text_bytes);
                            let result = Value::ResultOk(Box::new(Value::OptionSome(Box::new(
                                Value::Record(
                                    self.readers.row_record_name(&self.artifact.records),
                                    Shared::new(vec![
                                        Value::Int(BigInt::from_usize(row.start_line)),
                                        Value::from_list_items(
                                            row.fields.into_iter().map(Value::Text).collect(),
                                        ),
                                    ]),
                                ),
                            ))));
                            if !within_limits {
                                if let Some(error) =
                                    value_limit_error(&result, &self.policy, instruction.span)
                                {
                                    return Err(error);
                                }
                            }
                            push_stack!(result);
                        }
                        Ok(None) => push_stack!(Value::ResultOk(Box::new(Value::OptionNone))),
                        Err(error) => {
                            let (code, line, column, message) = match error {
                                stdlib_data::CsvError::Reader(error) => {
                                    let error = reader_runtime_error(
                                        error.kind,
                                        error.message,
                                        error.line,
                                        error.column,
                                        instruction.span,
                                    );
                                    if error.code == "R_FILE_LIMIT" {
                                        return Err(error);
                                    }
                                    push_stack!(file_error_result(error));
                                    return Ok(());
                                }
                                stdlib_data::CsvError::Mode => (
                                    "R_RESOURCE_MODE",
                                    0,
                                    0,
                                    "CSV operation requires a CSV reader".into(),
                                ),
                                stdlib_data::CsvError::Malformed {
                                    line,
                                    column,
                                    message,
                                } => ("R_CSV_MALFORMED", line, column, message),
                            };
                            let mut error = RuntimeError::new(code, message, instruction.span);
                            if line > 0 {
                                error.trace.push(Span {
                                    line,
                                    column,
                                    ..instruction.span
                                });
                            }
                            push_stack!(file_error_result(error));
                        }
                    }
                }
            }
            Op::CsvReadColumns => {
                let kinds = pop!();
                let path = pop!();
                let (Value::Text(path), Value::Map(kinds)) = (path, kinds) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "csv_read_columns requires a Text path and Map[Text, Text] kinds",
                        instruction.span,
                    ));
                };
                let mut fixed = std::collections::BTreeMap::new();
                for (name, kind) in kinds.iter() {
                    let Value::Text(kind) = kind else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "csv_read_columns kinds must be Map[Text, Text]",
                            instruction.span,
                        ));
                    };
                    fixed.insert(name.to_string(), kind.to_string());
                }
                let resolved = match host_file_path(&self.policy, &path, false, instruction.span) {
                    Ok(path) => path,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
                let read = {
                    let budget = budget.as_ref();
                    let mut charge = |bytes: usize| budget.allocate(bytes);
                    let mut release = |bytes: usize| budget.refund_allocation(bytes);
                    let cancelled = || budget.is_cancelled();
                    let mut meter = stdlib_data::csv_columns::Meter {
                        charge: &mut charge,
                        release: &mut release,
                        cancelled: &cancelled,
                    };
                    stdlib_data::csv_columns::read_csv_columns(
                        &resolved,
                        &fixed,
                        self.policy.max_file_bytes,
                        &mut meter,
                    )
                };
                use stdlib_data::csv_columns::ColumnsError;
                match read {
                    Ok(columns) => {
                        // The names and records the result holds, beyond the arrays and
                        // dictionary text that were charged as they grew.
                        let produced = stdlib_data::csv_columns::result_overhead(&columns);
                        if let Err(error) =
                            charge_allocation(budget.as_ref(), produced, instruction.span)
                        {
                            self.finish_effect(effect, EffectOutcome::ReturnedError);
                            return Err(error);
                        }
                        let result = Value::ResultOk(Box::new(Value::from_list_items(
                            columns.into_iter().map(csv_column_value).collect(),
                        )));
                        if let Some(error) =
                            value_limit_error(&result, &self.policy, instruction.span)
                        {
                            self.finish_effect(effect, EffectOutcome::ReturnedError);
                            return Err(error);
                        }
                        self.finish_effect(effect, EffectOutcome::Returned);
                        push_stack!(result);
                    }
                    Err(ColumnsError::Allocation(bytes)) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        return Err(guion_vm_core::allocation_limit_error(
                            budget.as_ref(),
                            bytes,
                            instruction.span,
                        ));
                    }
                    Err(ColumnsError::Cancelled) => {
                        self.finish_effect(effect, EffectOutcome::Interrupted);
                        return Ok(());
                    }
                    Err(error) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        let (code, line, column, message) = match error {
                            ColumnsError::Reader(error) => {
                                let error = reader_runtime_error(
                                    error.kind,
                                    error.message,
                                    error.line,
                                    error.column,
                                    instruction.span,
                                );
                                if error.code == "R_FILE_LIMIT" {
                                    return Err(error);
                                }
                                push_stack!(file_error_result(error));
                                return Ok(());
                            }
                            ColumnsError::Malformed {
                                line,
                                column,
                                message,
                            } => ("R_CSV_MALFORMED", line, column, message),
                            ColumnsError::Value {
                                line,
                                column,
                                message,
                            } => ("E_CSV_VALUE", line, column, message),
                            ColumnsError::Allocation(_) | ColumnsError::Cancelled => {
                                unreachable!("handled above")
                            }
                        };
                        // The error's first position is the place in the file, which is what
                        // `file_error_line` and `file_error_column` report.
                        let mut error = RuntimeError::new(code, message, instruction.span);
                        if line > 0 {
                            error.trace = vec![Span {
                                line,
                                column,
                                ..instruction.span
                            }];
                        }
                        push_stack!(file_error_result(error));
                    }
                }
            }
            Op::Frames(function) if function.needs_host() => {
                self.frames_host_op(function, instruction, stack, budget)?;
            }
            Op::ParquetSchema
            | Op::ParquetRows
            | Op::Parquet(
                guion_model::ParquetFunction::Schema | guion_model::ParquetFunction::Rows,
            ) => {
                let keyed = matches!(instruction.op, Op::Parquet(_));
                let is_schema = matches!(
                    instruction.op,
                    Op::ParquetSchema | Op::Parquet(guion_model::ParquetFunction::Schema)
                );
                let keys = if keyed {
                    parquet_keys(&pop!(), instruction.span)?.0
                } else {
                    parquet::Keys::default()
                };
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "the Parquet path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path(&self.policy, &path, false, instruction.span) {
                    Ok(path) => path,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
                let limit = self.policy.decompress_limit_bytes as u64;
                let result = {
                    let budget = budget.as_ref();
                    let mut charge = |bytes: usize| budget.allocate(bytes);
                    let mut release = |bytes: usize| budget.refund_allocation(bytes);
                    let mut try_charge = |bytes: usize| budget.try_allocate(bytes);
                    let cancelled = || budget.is_cancelled();
                    let mut meter = parquet::Meter {
                        charge: &mut charge,
                        release: &mut release,
                        try_charge: &mut try_charge,
                        workers: self.policy.max_parallelism,
                        cancelled: &cancelled,
                        decompress_limit: limit,
                    };
                    parquet::read::Source::open(&resolved)
                        .and_then(|mut source| {
                            if is_schema {
                                parquet::read::schema(&mut source, &mut meter, &keys).map(
                                    |fields| {
                                        Value::from_list_items(
                                            fields
                                                .into_iter()
                                                .map(|mut field| {
                                                    if !keyed && field.nested {
                                                        // The older instructions name no kind for a nested field.
                                                        field.kind = String::new();
                                                    }
                                                    parquet_field_value(field)
                                                })
                                                .collect(),
                                        )
                                    },
                                )
                            } else {
                                parquet::read::rows(&mut source, &mut meter, &keys)
                                    .map(|rows| Value::Int(BigInt::from_i64(rows)))
                            }
                        })
                        .map_err(|failure| {
                            if keyed {
                                failure
                            } else {
                                legacy_parquet_failure(failure)
                            }
                        })
                };
                match result {
                    Ok(value) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        push_stack!(Value::ResultOk(Box::new(value)));
                    }
                    Err(failure) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        match parquet_outcome(
                            failure,
                            &path,
                            budget.as_ref(),
                            instruction.span,
                            true,
                        ) {
                            ParquetOutcome::Returned(value) => push_stack!(value),
                            ParquetOutcome::Fault(error) => return Err(error),
                            ParquetOutcome::Cancelled => return Ok(()),
                        }
                    }
                }
            }
            Op::ParquetReadColumns
            | Op::ParquetReadColumnsBytes
            | Op::Parquet(
                guion_model::ParquetFunction::ReadColumns
                | guion_model::ParquetFunction::ReadColumnsBytes,
            ) => {
                let keyed = matches!(instruction.op, Op::Parquet(_));
                let keys = if keyed {
                    parquet_keys(&pop!(), instruction.span)?.0
                } else {
                    parquet::Keys::default()
                };
                let names = pop!();
                let source_value = pop!();
                let Value::List(names) = names else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "the Parquet column names must be a List[Text]",
                        instruction.span,
                    ));
                };
                let mut wanted = Vec::with_capacity(names.len());
                for name in names.iter() {
                    let Value::Text(name) = name else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "the Parquet column names must be a List[Text]",
                            instruction.span,
                        ));
                    };
                    wanted.push(name.to_string());
                }
                let from_file = matches!(
                    instruction.op,
                    Op::ParquetReadColumns | Op::Parquet(guion_model::ParquetFunction::ReadColumns)
                );
                let (label, resolved, bytes) = match source_value {
                    Value::Text(path) if from_file => {
                        match host_file_path(&self.policy, &path, false, instruction.span) {
                            Ok(resolved) => (path.to_string(), Some(resolved), None),
                            Err(error) => {
                                push_stack!(file_error_result(error));
                                return Ok(());
                            }
                        }
                    }
                    Value::Bytes(bytes) if !from_file => (String::new(), None, Some(bytes)),
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "the Parquet source must be a Text path or Bytes",
                            instruction.span,
                        ));
                    }
                };
                let effect =
                    from_file.then(|| self.begin_effect(EffectKind::FileRead, label.as_str()));
                let limit = self.policy.decompress_limit_bytes as u64;
                let read = {
                    let budget = budget.as_ref();
                    let mut charge = |bytes: usize| budget.allocate(bytes);
                    let mut release = |bytes: usize| budget.refund_allocation(bytes);
                    let mut try_charge = |bytes: usize| budget.try_allocate(bytes);
                    let cancelled = || budget.is_cancelled();
                    let mut meter = parquet::Meter {
                        charge: &mut charge,
                        release: &mut release,
                        try_charge: &mut try_charge,
                        workers: self.policy.max_parallelism,
                        cancelled: &cancelled,
                        decompress_limit: limit,
                    };
                    let source = match (&resolved, &bytes) {
                        (Some(path), _) => parquet::read::Source::open(path),
                        (None, Some(bytes)) => Ok(parquet::read::Source::Bytes(bytes.as_slice())),
                        (None, None) => unreachable!("one source was chosen above"),
                    };
                    source
                        .and_then(|mut source| {
                            parquet::read::read_columns(&mut source, &wanted, &mut meter, &keys)
                        })
                        .and_then(|columns| {
                            if keyed {
                                Ok(columns)
                            } else {
                                legacy_parquet_columns(&columns).map(|()| columns)
                            }
                        })
                        .map_err(|failure| {
                            if keyed {
                                failure
                            } else {
                                legacy_parquet_failure(failure)
                            }
                        })
                };
                match read {
                    Ok(columns) => {
                        let produced = parquet::result_overhead(&columns);
                        if let Err(error) =
                            charge_allocation(budget.as_ref(), produced, instruction.span)
                        {
                            if let Some(effect) = effect {
                                self.finish_effect(effect, EffectOutcome::ReturnedError);
                            }
                            return Err(error);
                        }
                        let result = Value::ResultOk(Box::new(Value::from_list_items(
                            columns
                                .into_iter()
                                .map(|column| parquet_column_value(column, keyed))
                                .collect(),
                        )));
                        if let Some(error) =
                            value_limit_error(&result, &self.policy, instruction.span)
                        {
                            if let Some(effect) = effect {
                                self.finish_effect(effect, EffectOutcome::ReturnedError);
                            }
                            return Err(error);
                        }
                        if let Some(effect) = effect {
                            self.finish_effect(effect, EffectOutcome::Returned);
                        }
                        push_stack!(result);
                    }
                    Err(failure) => {
                        match parquet_outcome(
                            failure,
                            &label,
                            budget.as_ref(),
                            instruction.span,
                            true,
                        ) {
                            ParquetOutcome::Returned(value) => {
                                if let Some(effect) = effect {
                                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                                }
                                push_stack!(value);
                            }
                            ParquetOutcome::Fault(error) => {
                                if let Some(effect) = effect {
                                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                                }
                                return Err(error);
                            }
                            ParquetOutcome::Cancelled => {
                                if let Some(effect) = effect {
                                    self.finish_effect(effect, EffectOutcome::Interrupted);
                                }
                                return Ok(());
                            }
                        }
                    }
                }
            }
            Op::ParquetWriteColumns | Op::Parquet(guion_model::ParquetFunction::WriteColumns) => {
                let keyed = matches!(instruction.op, Op::Parquet(_));
                let encryption = if keyed {
                    let (_, write) = parquet_keys(&pop!(), instruction.span)?;
                    (!write.footer_key.is_empty()).then_some(write)
                } else {
                    None
                };
                let codec = pop!();
                let columns_value = pop!();
                let path = pop!();
                let (Value::Text(codec), Value::Text(path)) = (codec, path) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "parquet_write_columns requires a Text path and a Text codec",
                        instruction.span,
                    ));
                };
                let args = parquet_write_arguments(&columns_value, instruction.span)?;
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(path) => path,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                let limit = self.policy.decompress_limit_bytes as u64;
                let result = {
                    let budget = budget.as_ref();
                    let mut charge = |bytes: usize| budget.allocate(bytes);
                    let mut release = |bytes: usize| budget.refund_allocation(bytes);
                    let mut try_charge = |bytes: usize| budget.try_allocate(bytes);
                    let cancelled = || budget.is_cancelled();
                    let mut meter = parquet::Meter {
                        charge: &mut charge,
                        release: &mut release,
                        try_charge: &mut try_charge,
                        workers: self.policy.max_parallelism,
                        cancelled: &cancelled,
                        decompress_limit: limit,
                    };
                    let views: Option<Vec<parquet::ColumnView<'_>>> =
                        args.iter().map(parquet_view).collect();
                    match views {
                        None => Err(parquet::Failure::Code(
                            "E_PARQUET_SHAPE",
                            "a ParquetColumn holds an unknown kind or arrays of the wrong type"
                                .into(),
                        )),
                        Some(views) => parquet::write::write_columns(
                            &resolved,
                            &views,
                            &codec,
                            concat!("guion version ", env!("CARGO_PKG_VERSION")),
                            &mut meter,
                            encryption.as_ref(),
                            &mut |bytes: &mut [u8]| match &self.policy.entropy_source {
                                Some(source) => source.fill(bytes),
                                None => entropy::fill_from_os(bytes),
                            },
                        ),
                    }
                };
                match result {
                    Ok(rows) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        push_stack!(Value::ResultOk(Box::new(Value::Int(BigInt::from_i64(
                            rows as i64
                        )))));
                    }
                    Err(failure) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        match parquet_outcome(
                            failure,
                            &path,
                            budget.as_ref(),
                            instruction.span,
                            false,
                        ) {
                            ParquetOutcome::Returned(value) => push_stack!(value),
                            ParquetOutcome::Fault(error) => return Err(error),
                            ParquetOutcome::Cancelled => return Ok(()),
                        }
                    }
                }
            }
            Op::Sleep => {
                let requested = match pop!() {
                    Value::Int(ms) => ms,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sleep_ms requires an Int",
                            instruction.span,
                        ));
                    }
                };
                let milliseconds = match requested.to_i64() {
                    Some(ms) if (0..=MAX_SLEEP_MS).contains(&ms) => ms as u64,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_SLEEP_RANGE",
                            format!("sleep_ms takes 0 to {MAX_SLEEP_MS} milliseconds"),
                            instruction.span,
                        ));
                    }
                };
                // A replay never waits: the recording is what it is replaying, and the sleep
                // is not on the tape.
                let replaying = self.tape.as_ref().is_some_and(|tape| tape.is_replay());
                let effect = self.begin_effect(EffectKind::ClockSleep, "sleep");
                if !replaying {
                    let stopped = || budget.is_cancelled() || self.externally_cancelled();
                    if !sleep_in_slices(milliseconds, stopped) && stopped() {
                        self.finish_effect(effect, EffectOutcome::Interrupted);
                        return Ok(());
                    }
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::Unit);
            }
            Op::UnixTimeMs | Op::TimeTodayLocal => {
                if !self.policy.allow_clock {
                    let hint = GrantHint::clock();
                    if !self
                        .policy
                        .authorize(GrantKind::Clock, "clock", false, &hint)
                    {
                        let message = "wall-clock access is not granted";
                        self.policy
                            .record_denial("R_CLOCK_DENIED", message, Some(&hint));
                        return Err(
                            RuntimeError::new("R_CLOCK_DENIED", message, instruction.span)
                                .with_grant(hint),
                        );
                    }
                }
                let effect = self.begin_effect(EffectKind::ClockRead, "system-clock");
                let unix_time_ms = match self.policy.clock_unix_time_ms_override {
                    Some(value) => value,
                    None => match current_unix_time_ms() {
                        Ok(value) => value,
                        Err(message) => {
                            self.finish_effect(effect, EffectOutcome::ReturnedError);
                            return Err(RuntimeError::new(
                                "R_CLOCK_UNAVAILABLE",
                                message,
                                instruction.span,
                            ));
                        }
                    },
                };
                if matches!(instruction.op, Op::UnixTimeMs) {
                    self.finish_effect(effect, EffectOutcome::Returned);
                    push_stack!(Value::Int(BigInt::from_i64(unix_time_ms)));
                } else {
                    match local_date_from_unix_time_ms(unix_time_ms) {
                        Ok((year, month, day)) => {
                            self.finish_effect(effect, EffectOutcome::Returned);
                            push_stack!(Value::Record(
                                "Date".into(),
                                Shared::new(vec![
                                    Value::Int(BigInt::from_i64(year as i64)),
                                    Value::Int(BigInt::from_i64(month as i64)),
                                    Value::Int(BigInt::from_i64(day as i64)),
                                ]),
                            ));
                        }
                        Err(message) => {
                            self.finish_effect(effect, EffectOutcome::ReturnedError);
                            return Err(RuntimeError::new(
                                "R_CLOCK_RANGE",
                                message,
                                instruction.span,
                            ));
                        }
                    }
                }
            }
            Op::Fs(function) => {
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    match pop!() {
                        Value::Text(text) => operands.push(text.as_ref().to_owned()),
                        _ => {
                            return Err(RuntimeError::new(
                                "R_TYPE_INVALID",
                                "filesystem paths must be Text",
                                instruction.span,
                            ));
                        }
                    }
                }
                operands.reverse();
                let effect = self.begin_effect(
                    if function.writes() {
                        EffectKind::FileWrite
                    } else {
                        EffectKind::FileRead
                    },
                    operands[0].as_str(),
                );
                let outcome = if matches!(function, guion_model::FsFunction::ZipReadEntry) {
                    // The entry is read into memory: it stops where the run's allowance would.
                    let mut policy = self.policy.clone();
                    policy.decompress_limit_bytes = budget
                        .decompress_ceiling(self.policy.decompress_limit_bytes as u64)
                        as usize;
                    fs_ops::run(&policy, function, &operands, instruction.span)
                } else {
                    fs_ops::run(&self.policy, function, &operands, instruction.span)
                };
                self.finish_effect(
                    effect,
                    match &outcome {
                        Ok(Value::ResultErr(_)) => EffectOutcome::ReturnedError,
                        _ => EffectOutcome::Returned,
                    },
                );
                let value = outcome?;
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Tls(function) => {
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                let target = match (function, operands.first()) {
                    (
                        guion_model::TlsFunction::Connect
                        | guion_model::TlsFunction::ConnectIdentity,
                        Some(Value::Text(host)),
                    ) => host.as_ref().to_owned(),
                    _ => function.op_name().to_owned(),
                };
                let effect = self.begin_effect(EffectKind::NetworkSocket, target.as_str());
                let outcome = net_ops::run_tls(
                    &self.policy,
                    &mut self.sockets,
                    function,
                    operands,
                    instruction.span,
                );
                self.finish_effect(
                    effect,
                    match &outcome {
                        Ok(Value::ResultErr(_)) => EffectOutcome::ReturnedError,
                        _ => EffectOutcome::Returned,
                    },
                );
                let value = outcome?;
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::HttpStream(function) => {
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                let target = match (operands.first(), operands.get(1)) {
                    (Some(Value::Text(method)), Some(Value::Text(url))) => {
                        http_effect_target(method, url)
                    }
                    _ => function.op_name().to_owned(),
                };
                let shared = self.shared_http_client(instruction.span)?;
                let effect = self.begin_effect(EffectKind::HttpRequest, target);
                let outcome = http_stream::run(
                    &self.policy,
                    &self.sockets.streams,
                    &shared,
                    function,
                    &operands,
                    budget.as_ref(),
                    instruction.span,
                );
                if budget.is_cancelled() && matches!(outcome, Ok(Value::ResultErr(_))) {
                    self.finish_effect(effect, EffectOutcome::Interrupted);
                    return Ok(());
                }
                self.finish_effect(
                    effect,
                    match &outcome {
                        Ok(Value::ResultErr(_)) => EffectOutcome::ReturnedError,
                        _ => EffectOutcome::Returned,
                    },
                );
                let value = outcome?;
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Net(function) => {
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                let target = match operands.first() {
                    Some(Value::Text(host)) => host.as_ref().to_owned(),
                    _ => function.op_name().to_owned(),
                };
                let effect = self.begin_effect(EffectKind::NetworkSocket, target.as_str());
                let outcome = net_ops::run(
                    &self.policy,
                    &mut self.sockets,
                    function,
                    operands,
                    instruction.span,
                );
                self.finish_effect(
                    effect,
                    match &outcome {
                        Ok(Value::ResultErr(_)) => EffectOutcome::ReturnedError,
                        _ => EffectOutcome::Returned,
                    },
                );
                let value = outcome?;
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::Process(function) => {
                let value = match function {
                    guion_model::ProcessFunction::Run => {
                        let stdin = match pop!() {
                            Value::Text(text) => text.as_ref().to_owned(),
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "process_run standard input must be Text",
                                    instruction.span,
                                ))
                            }
                        };
                        let arguments = match pop!() {
                            Value::List(items) => {
                                let mut arguments = Vec::with_capacity(items.len());
                                for item in items.iter() {
                                    let Value::Text(text) = item else {
                                        return Err(RuntimeError::new(
                                            "R_TYPE_INVALID",
                                            "process_run arguments must be Text",
                                            instruction.span,
                                        ));
                                    };
                                    arguments.push(text.as_ref().to_owned());
                                }
                                arguments
                            }
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "process_run arguments must be a list",
                                    instruction.span,
                                ))
                            }
                        };
                        let command = match pop!() {
                            Value::Text(text) => text.as_ref().to_owned(),
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "process_run command must be Text",
                                    instruction.span,
                                ))
                            }
                        };
                        let effect = self.begin_effect(EffectKind::ProcessSpawn, command.as_str());
                        let outcome = process_ops::run(&self.policy, &command, &arguments, &stdin);
                        self.finish_effect(
                            effect,
                            match &outcome {
                                Value::ResultErr(_) => EffectOutcome::ReturnedError,
                                _ => EffectOutcome::Returned,
                            },
                        );
                        outcome
                    }
                    guion_model::ProcessFunction::Start => {
                        let arguments = match pop!() {
                            Value::List(items) => {
                                let mut arguments = Vec::with_capacity(items.len());
                                for item in items.iter() {
                                    let Value::Text(text) = item else {
                                        return Err(RuntimeError::new(
                                            "R_TYPE_INVALID",
                                            "start_process arguments must be Text",
                                            instruction.span,
                                        ));
                                    };
                                    arguments.push(text.as_ref().to_owned());
                                }
                                arguments
                            }
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "start_process arguments must be a list",
                                    instruction.span,
                                ))
                            }
                        };
                        let command = match pop!() {
                            Value::Text(text) => text.as_ref().to_owned(),
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "start_process command must be Text",
                                    instruction.span,
                                ))
                            }
                        };
                        let effect = self.begin_effect(EffectKind::ProcessSpawn, command.as_str());
                        let outcome = self.process_start(&command, &arguments);
                        self.finish_effect(
                            effect,
                            match &outcome {
                                Value::ResultErr(_) => EffectOutcome::ReturnedError,
                                _ => EffectOutcome::Returned,
                            },
                        );
                        outcome
                    }
                    guion_model::ProcessFunction::Line => {
                        let handle = pop!();
                        self.process_line(&handle, budget, instruction.span)?
                    }
                    guion_model::ProcessFunction::Write => {
                        let input = match pop!() {
                            Value::Text(text) => text.as_ref().to_owned(),
                            _ => {
                                return Err(RuntimeError::new(
                                    "R_TYPE_INVALID",
                                    "process_write needs Text",
                                    instruction.span,
                                ))
                            }
                        };
                        let handle = pop!();
                        self.process_write(&handle, &input, instruction.span)?
                    }
                    guion_model::ProcessFunction::CloseInput => {
                        let handle = pop!();
                        self.process_close_input(&handle, instruction.span)?
                    }
                    guion_model::ProcessFunction::Wait => {
                        let handle = pop!();
                        self.process_wait(&handle, budget, instruction.span)?
                    }
                    guion_model::ProcessFunction::Pid => {
                        Value::Int(BigInt::from_i64(i64::from(std::process::id())))
                    }
                    guion_model::ProcessFunction::SignalPoll => {
                        Value::Text(SharedText::from(process_ops::signal_poll()))
                    }
                    guion_model::ProcessFunction::StopRequested => {
                        Value::Bool(process_ops::stop_requested())
                    }
                    guion_model::ProcessFunction::CoreCount => {
                        let cores = thread::available_parallelism().map_or(1, |count| count.get());
                        Value::Int(BigInt::from_i64(cores as i64))
                    }
                };
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::FsWalk => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "fs_walk path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path_no_follow(&self.policy, &path, instruction.span)
                {
                    Ok(path) => path,
                    Err(mut error) => {
                        // `fs_walk` keeps reporting a non-directory leading component as a
                        // read failure.
                        if error.code == "R_FILE_NOT_DIRECTORY" {
                            error.code = "R_FILE_READ".into();
                        }
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                match stdlib_data::fs_walk(&resolved, self.policy.max_collection_items) {
                    Ok(entries) => {
                        let allocated = entries
                            .iter()
                            .map(|entry| {
                                std::mem::size_of::<stdlib_data::DirectoryEntry>()
                                    .saturating_add(entry.relative_path.len())
                                    .saturating_add(entry.kind.len())
                            })
                            .sum::<usize>();
                        charge_allocation(budget.as_ref(), allocated, instruction.span)?;
                        let values = entries
                            .into_iter()
                            .map(|entry| {
                                Value::Record(
                                    "DirectoryEntry".into(),
                                    Shared::new(vec![
                                        Value::Text(entry.relative_path.into()),
                                        Value::Text(entry.kind.into()),
                                    ]),
                                )
                            })
                            .collect();
                        push_stack!(Value::ResultOk(Box::new(Value::from_list_items(values))));
                    }
                    Err(error) if error.code == "E_FS_WALK_LIMIT" => {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            error.message,
                            instruction.span,
                        ));
                    }
                    Err(error) => push_stack!(file_error_result(RuntimeError::new(
                        error.code,
                        error.message,
                        instruction.span
                    ))),
                }
            }
            Op::Crypto(function) if function.needs_host() => {
                let mut operands = Vec::with_capacity(function.arity());
                for _ in 0..function.arity() {
                    operands.push(pop!());
                }
                operands.reverse();
                let value = match signing::run(function, &operands) {
                    Some(Ok(value)) => Value::ResultOk(Box::new(value)),
                    Some(Err(error)) => {
                        Value::ResultErr(Box::new(entropy_error_value(error.code, error.message)))
                    }
                    None => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "crypto operand has the wrong type",
                            instruction.span,
                        ));
                    }
                };
                charge_allocation(
                    budget.as_ref(),
                    guion_vm_core::cloned_value_allocation(&value),
                    instruction.span,
                )?;
                push_stack!(value);
            }
            Op::RandomBytes => {
                let count = match pop!() {
                    Value::Int(value) => value,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "random byte count must be Int",
                            instruction.span,
                        ));
                    }
                };
                let outcome = match count.to_usize() {
                    Some(wanted) if wanted <= ENTROPY_MAX_BYTES => {
                        charge_allocation(budget.as_ref(), wanted, instruction.span)?;
                        let mut bytes = vec![0u8; wanted];
                        let filled = if wanted == 0 {
                            Ok(())
                        } else {
                            match &self.policy.entropy_source {
                                Some(source) => source.fill(&mut bytes),
                                None => entropy::fill_from_os(&mut bytes),
                            }
                        };
                        match filled {
                            Ok(()) => Value::ResultOk(Box::new(Value::Bytes(Shared::new(bytes)))),
                            Err(message) => Value::ResultErr(Box::new(entropy_error_value(
                                "E_ENTROPY_UNAVAILABLE",
                                message,
                            ))),
                        }
                    }
                    _ => Value::ResultErr(Box::new(entropy_error_value(
                        "E_RANDOM_COUNT",
                        format!("random byte count must be between 0 and {ENTROPY_MAX_BYTES}"),
                    ))),
                };
                push_stack!(outcome);
            }
            Op::StdinReadLine => {
                let effect = self.begin_effect(EffectKind::StdinRead, "stdin");
                let outcome = stdin_ops::read_line(
                    &mut std::io::stdin().lock(),
                    self.policy.stdin_line_limit_bytes,
                );
                let value = match outcome {
                    Ok(Some(line)) => {
                        charge_allocation(budget.as_ref(), line.len(), instruction.span)?;
                        Value::ResultOk(Box::new(Value::OptionSome(Box::new(Value::Text(
                            line.into(),
                        )))))
                    }
                    Ok(None) => Value::ResultOk(Box::new(Value::OptionNone)),
                    Err(error) => {
                        Value::ResultErr(Box::new(entropy_error_value(error.code, error.message)))
                    }
                };
                self.finish_effect(
                    effect,
                    if matches!(value, Value::ResultErr(_)) {
                        EffectOutcome::ReturnedError
                    } else {
                        EffectOutcome::Returned
                    },
                );
                if let Some(error) = value_limit_error(&value, &self.policy, instruction.span) {
                    return Err(error);
                }
                push_stack!(value);
            }
            Op::StdinReadAll => {
                let effect = self.begin_effect(EffectKind::StdinRead, "stdin");
                let outcome =
                    stdin_ops::read_all(&mut std::io::stdin().lock(), self.policy.max_file_bytes);
                let value = match outcome {
                    Ok(bytes) => {
                        charge_allocation(budget.as_ref(), bytes.len(), instruction.span)?;
                        Value::ResultOk(Box::new(Value::Bytes(Shared::new(bytes))))
                    }
                    Err(error) => {
                        Value::ResultErr(Box::new(entropy_error_value(error.code, error.message)))
                    }
                };
                self.finish_effect(
                    effect,
                    if matches!(value, Value::ResultErr(_)) {
                        EffectOutcome::ReturnedError
                    } else {
                        EffectOutcome::Returned
                    },
                );
                push_stack!(value);
            }
            Op::SqliteOpen => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "sqlite_open path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let result = if !self.policy.allow_file_read || !self.policy.allow_file_write {
                    Err(stdlib_services::ServiceError::new(
                        "E_SQLITE_CAPABILITY",
                        "SQLite requires both file read and file write grants",
                    ))
                } else {
                    match host_file_path(&self.policy, &path, true, instruction.span) {
                        Ok(path) => self.databases.open(path).map(|handle| {
                            let (owner, id) = handle.parts();
                            Value::NativeResource(Shared::new(NativeResourceValue::new(
                                "Db", owner, id,
                            )))
                        }),
                        Err(error) => Err(stdlib_services::ServiceError::new(
                            "E_SQLITE_PATH",
                            error.message,
                        )
                        .at_path(path.to_string())),
                    }
                };
                push_stack!(service_result_value(result));
            }
            Op::LogDefaultLevel => {
                let level = self
                    .policy
                    .log_level
                    .clone()
                    .unwrap_or_else(|| "info".to_owned());
                push_stack!(Value::Text(level.into()));
            }
            Op::LogAppend => {
                use std::io::Write as _;
                let line = match pop!() {
                    Value::Text(line) => line,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "log line must be Text",
                            instruction.span,
                        ));
                    }
                };
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "log path must be Text",
                            instruction.span,
                        ));
                    }
                };
                if line.len() > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        "log record exceeds the configured byte limit",
                        instruction.span,
                    ));
                }
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                // One write call per record: with O_APPEND each record lands whole.
                let written = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&resolved)
                    .and_then(|mut file| file.write_all(line.as_bytes()));
                if let Err(error) = written {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    push_stack!(file_error_result(RuntimeError::new(
                        "R_FILE_WRITE",
                        format!("cannot append to `{path}`: {error}"),
                        instruction.span,
                    )));
                    return Ok(());
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Unit)));
            }
            Op::SqliteBegin | Op::SqliteBeginRead => {
                let (owner, id) = runtime_service_resource(&pop!(), "Db", instruction.span)?;
                let database = stdlib_services::DbHandle::from_parts(owner, id);
                let result = if matches!(instruction.op, Op::SqliteBeginRead) {
                    self.databases.begin_read(database)
                } else {
                    self.databases.begin(database)
                }
                .and_then(|handle| {
                    let cancellation = budget.cancellation.cancelled.clone();
                    self.databases.set_cancelled(handle, cancellation)?;
                    let (owner, id) = handle.parts();
                    Ok(Value::NativeResource(Shared::new(
                        NativeResourceValue::new("Transaction", owner, id),
                    )))
                });
                push_stack!(service_result_value(result));
            }
            Op::SqliteExecute | Op::SqliteQuery => {
                let values = runtime_sql_values(&pop!(), instruction.span)?;
                let sql = match pop!() {
                    Value::Text(sql) => sql,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "SQLite query must be Text",
                            instruction.span,
                        ));
                    }
                };
                let (owner, id) =
                    runtime_service_resource(&pop!(), "Transaction", instruction.span)?;
                let transaction = stdlib_services::TransactionHandle::from_parts(owner, id);
                if instruction.op == Op::SqliteExecute {
                    let result = self
                        .databases
                        .execute(transaction, &sql, &values)
                        .map(|affected| Value::Int(BigInt::from_i64(affected)));
                    push_stack!(service_result_value(result));
                } else {
                    let result =
                        self.databases
                            .query(transaction, &sql, &values)
                            .and_then(|rows| {
                                if rows.len() > self.policy.max_collection_items {
                                    return Err(stdlib_services::ServiceError::new(
                                        "E_SQLITE_RESULT_LIMIT",
                                        "SQLite query exceeded the configured collection limit",
                                    ));
                                }
                                let values = rows
                                    .into_iter()
                                    .map(|row| {
                                        Value::Record(
                                            "SqlRow".into(),
                                            Shared::new(vec![
                                                Value::from_list_items(
                                                    row.columns
                                                        .into_iter()
                                                        .map(|text| Value::Text(text.into()))
                                                        .collect(),
                                                ),
                                                Value::from_list_items(
                                                    row.values
                                                        .into_iter()
                                                        .map(service_sql_value)
                                                        .collect(),
                                                ),
                                            ]),
                                        )
                                    })
                                    .collect::<Vec<_>>();
                                let bytes = values
                                    .iter()
                                    .map(cloned_value_allocation)
                                    .fold(0usize, usize::saturating_add);
                                charge_allocation(budget.as_ref(), bytes, instruction.span)
                                    .map_err(|error| {
                                        stdlib_services::ServiceError::new(
                                            error.code.as_str(),
                                            error.message,
                                        )
                                    })?;
                                Ok(Value::from_list_items(values))
                            });
                    push_stack!(service_result_value(result));
                }
            }
            Op::SqliteCommit | Op::SqliteRollback => {
                let (owner, id) =
                    runtime_service_resource(&pop!(), "Transaction", instruction.span)?;
                let transaction = stdlib_services::TransactionHandle::from_parts(owner, id);
                let result = if instruction.op == Op::SqliteCommit {
                    self.databases.commit(transaction)
                } else {
                    self.databases.rollback(transaction)
                }
                .map(|()| Value::Unit);
                push_stack!(service_result_value(result));
            }
            Op::SqliteClose => {
                let (owner, id) = runtime_service_resource(&pop!(), "Db", instruction.span)?;
                let result = self
                    .databases
                    .close(stdlib_services::DbHandle::from_parts(owner, id))
                    .map(|()| Value::Unit);
                push_stack!(service_result_value(result));
            }
            Op::ReadText => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "read_text path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path(&self.policy, &path, false, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let metadata = match fs::metadata(&resolved) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        push_stack!(file_error_result(RuntimeError::new(
                            file_io_error_code(&error, "R_FILE_READ"),
                            format!("cannot inspect `{path}`: {error}"),
                            instruction.span,
                        )));
                        return Ok(());
                    }
                };
                if metadata.len() as usize > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        format!("file `{path}` exceeds the configured byte limit"),
                        instruction.span,
                    ));
                }
                let text = match fs::read_to_string(&resolved) {
                    Ok(text) => text,
                    Err(error) => {
                        push_stack!(file_error_result(RuntimeError::new(
                            file_io_error_code(&error, "R_FILE_READ"),
                            format!("cannot read `{path}` as UTF-8 text: {error}"),
                            instruction.span,
                        )));
                        return Ok(());
                    }
                };
                if text.len() > self.policy.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "file content exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    size_of::<String>().saturating_add(text.len()),
                    instruction.span,
                )?;
                let effect = self.begin_effect(EffectKind::FileRead, path);
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Text(text.into()))));
            }
            Op::FileOpenWriter => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "file writer path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(path) => path,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                charge_allocation(
                    budget.as_ref(),
                    stdlib_data::FILE_WRITER_BUFFER_BYTES,
                    instruction.span,
                )?;
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                match self.readers.open_writer(resolved) {
                    Ok(handle) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        let (owner, id) = handle.parts();
                        push_stack!(Value::ResultOk(Box::new(Value::NativeResource(
                            Shared::new(NativeResourceValue::new("FileWriter", owner, id),)
                        ))));
                    }
                    Err(error) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        push_stack!(file_error_result(RuntimeError::new(
                            writer_error_code(error.kind),
                            format!("cannot write `{path}`: {}", error.message),
                            instruction.span
                        )));
                    }
                }
            }
            Op::FileWrite => {
                let content = match pop!() {
                    Value::Text(content) => content,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "file_write content must be Text",
                            instruction.span,
                        ));
                    }
                };
                let value = pop!();
                let handle = runtime_writer_handle(&value, instruction.span)?;
                match self
                    .readers
                    .write(handle, &content, self.policy.max_file_bytes)
                {
                    Ok(()) => push_stack!(Value::ResultOk(Box::new(Value::Unit))),
                    Err(error) => {
                        let error = RuntimeError::new(
                            writer_error_code(error.kind),
                            error.message,
                            instruction.span,
                        );
                        if error.code == "R_FILE_LIMIT" {
                            return Err(error);
                        }
                        push_stack!(file_error_result(error));
                    }
                }
            }
            Op::FileCloseWriter => {
                let value = pop!();
                let handle = runtime_writer_handle(&value, instruction.span)?;
                match self.readers.close_writer(handle) {
                    Ok(()) => push_stack!(Value::ResultOk(Box::new(Value::Unit))),
                    Err(error) => push_stack!(file_error_result(RuntimeError::new(
                        writer_error_code(error.kind),
                        error.message,
                        instruction.span,
                    ))),
                }
            }
            Op::WriteText => {
                let content = match pop!() {
                    Value::Text(content) => content,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_text content must be Text",
                            instruction.span,
                        ));
                    }
                };
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_text path must be Text",
                            instruction.span,
                        ));
                    }
                };
                if content.len() > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        "file content exceeds the configured byte limit",
                        instruction.span,
                    ));
                }
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                if let Err(error) = fs::write(&resolved, content.as_bytes()) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    push_stack!(file_error_result(RuntimeError::new(
                        "R_FILE_WRITE",
                        format!("cannot write `{path}`: {error}"),
                        instruction.span,
                    )));
                    return Ok(());
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Unit)));
            }
            Op::WriteTextAtomic => {
                let content = match pop!() {
                    Value::Text(content) => content,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_text_atomic content must be Text",
                            instruction.span,
                        ));
                    }
                };
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_text_atomic path must be Text",
                            instruction.span,
                        ));
                    }
                };
                if content.len() > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        "file content exceeds the configured byte limit",
                        instruction.span,
                    ));
                }
                if content.len() > self.policy.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "file content exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                if let Err(error) = atomic_replace_text(&resolved, &content) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    push_stack!(file_error_result(RuntimeError::new(
                        file_io_error_code(&error, "R_FILE_WRITE"),
                        format!("cannot atomically replace `{path}`: {error}"),
                        instruction.span,
                    )));
                    return Ok(());
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Unit)));
            }
            Op::ReadBytes => {
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "read_bytes path must be Text",
                            instruction.span,
                        ));
                    }
                };
                let resolved = match host_file_path(&self.policy, &path, false, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let metadata = match fs::metadata(&resolved) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        push_stack!(file_error_result(RuntimeError::new(
                            file_io_error_code(&error, "R_FILE_READ"),
                            format!("cannot inspect `{path}`: {error}"),
                            instruction.span
                        )));
                        return Ok(());
                    }
                };
                if metadata.len() > self.policy.max_file_bytes as u64 {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        format!("file `{path}` exceeds the configured byte limit"),
                        instruction.span,
                    ));
                }
                let bytes = match fs::read(&resolved) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        push_stack!(file_error_result(RuntimeError::new(
                            file_io_error_code(&error, "R_FILE_READ"),
                            format!("cannot read `{path}`: {error}"),
                            instruction.span
                        )));
                        return Ok(());
                    }
                };
                if bytes.len() > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        "file content exceeds the configured byte limit",
                        instruction.span,
                    ));
                }
                charge_allocation(
                    budget.as_ref(),
                    bytes.capacity().saturating_add(size_of::<Vec<u8>>()),
                    instruction.span,
                )?;
                let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(bytes)))));
            }
            Op::WriteBytes => {
                let content = match pop!() {
                    Value::Bytes(content) => content,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_bytes content must be Bytes",
                            instruction.span,
                        ));
                    }
                };
                let path = match pop!() {
                    Value::Text(path) => path,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "write_bytes path must be Text",
                            instruction.span,
                        ));
                    }
                };
                if content.len() > self.policy.max_file_bytes {
                    return Err(RuntimeError::new(
                        "R_FILE_LIMIT",
                        "file content exceeds the configured byte limit",
                        instruction.span,
                    ));
                }
                let resolved = match host_file_path(&self.policy, &path, true, instruction.span) {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        push_stack!(file_error_result(error));
                        return Ok(());
                    }
                };
                let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                if let Err(error) = atomic_replace_bytes(&resolved, content.as_slice()) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    push_stack!(file_error_result(RuntimeError::new(
                        "R_FILE_WRITE",
                        format!("cannot write `{path}`: {error}"),
                        instruction.span
                    )));
                    return Ok(());
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                push_stack!(Value::ResultOk(Box::new(Value::Unit)));
            }
            Op::Args => {
                let allocation = self.policy.arguments.iter().fold(
                    size_of::<Vec<Value>>().saturating_add(
                        self.policy
                            .arguments
                            .len()
                            .saturating_mul(size_of::<Value>()),
                    ),
                    |total, value| total.saturating_add(size_of::<String>() + value.len()),
                );
                charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                let values = self
                    .policy
                    .arguments
                    .iter()
                    .cloned()
                    .map(|value| Value::Text(value.into()))
                    .collect::<Vec<_>>();
                if values.len() > self.policy.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "process arguments exceed the configured item limit",
                        instruction.span,
                    ));
                }
                if let Some(error) = values
                    .iter()
                    .find_map(|value| value_limit_error(value, &self.policy, instruction.span))
                {
                    return Err(error);
                }
                push_stack!(Value::List(Shared::new(values)));
            }
            Op::ArgsFrom => {
                let start = match pop!() {
                    Value::Int(index) => index
                        .to_usize()
                        .filter(|index| *index <= self.policy.arguments.len())
                        .ok_or_else(|| {
                            RuntimeError::new(
                                "R_ARGUMENT_INDEX",
                                "args_from index must be between zero and the argument count",
                                instruction.span,
                            )
                        })?,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "args_from requires an Int index",
                            instruction.span,
                        ));
                    }
                };
                let values = self
                    .policy
                    .arguments
                    .iter()
                    .skip(start)
                    .cloned()
                    .map(|value| Value::Text(value.into()))
                    .collect::<Vec<_>>();
                let allocation = values.iter().fold(
                    size_of::<Vec<Value>>()
                        .saturating_add(values.len().saturating_mul(size_of::<Value>())),
                    |total, value| match value {
                        Value::Text(text) => total.saturating_add(size_of::<String>() + text.len()),
                        _ => total,
                    },
                );
                charge_allocation(budget.as_ref(), allocation, instruction.span)?;
                if values.len() > self.policy.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "process arguments exceed the configured item limit",
                        instruction.span,
                    ));
                }
                if let Some(error) = values
                    .iter()
                    .find_map(|value| value_limit_error(value, &self.policy, instruction.span))
                {
                    return Err(error);
                }
                push_stack!(Value::List(Shared::new(values)));
            }
            Op::Environment => {
                let name = match pop!() {
                    Value::Text(name) => name,
                    _ => {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "env name must be Text",
                            instruction.span,
                        ));
                    }
                };
                let hint = GrantHint::environment_variable(name.as_ref());
                if !self.policy.authorize(
                    GrantKind::Environment,
                    name.as_ref(),
                    self.policy
                        .allowed_environment_variables
                        .contains(name.as_ref()),
                    &hint,
                ) {
                    let message = format!("environment variable `{name}` is not granted");
                    self.policy
                        .record_denial("R_ENV_DENIED", &message, Some(&hint));
                    return Err(RuntimeError::new("R_ENV_DENIED", message, instruction.span)
                        .with_grant(hint));
                }
                let effect = self.begin_effect(EffectKind::EnvironmentRead, name.as_ref());
                match std::env::var(name.as_ref()) {
                    Ok(value) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        push_stack!(Value::OptionSome(Box::new(Value::Text(value.into()))))
                    }
                    Err(std::env::VarError::NotPresent) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        push_stack!(Value::OptionNone)
                    }
                    Err(std::env::VarError::NotUnicode(_)) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        return Err(RuntimeError::new(
                            "R_ENV_ENCODING",
                            "environment value is not valid Unicode",
                            instruction.span,
                        ));
                    }
                }
            }
            Op::PythonCall(target, argc) => {
                let mut call_args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    call_args.push(pop!());
                }
                call_args.reverse();
                let result =
                    self.call_python(target, &call_args, &[], budget.as_ref(), instruction.span)?;
                push_stack!(result);
            }
            Op::PythonCallKw(target, positional_count, ref keyword_names) => {
                let mut supplied = Vec::with_capacity(positional_count + keyword_names.len());
                for _ in 0..positional_count + keyword_names.len() {
                    supplied.push(pop!());
                }
                supplied.reverse();
                let keyword_values = supplied.split_off(positional_count);
                let call_kwargs = keyword_names
                    .iter()
                    .cloned()
                    .zip(keyword_values)
                    .collect::<Vec<_>>();
                let result = self.call_python(
                    target,
                    &supplied,
                    &call_kwargs,
                    budget.as_ref(),
                    instruction.span,
                )?;
                push_stack!(result);
            }
            ref other => {
                return Err(RuntimeError::new(
                    "R_HOST_UNSUPPORTED",
                    format!("instruction {other:?} is not implemented by the runtime host"),
                    instruction.span,
                ));
            }
        }
        Ok(())
    }
}

impl Instance {
    /// Return diagnostic counters for the latest invocation when profiling is enabled.
    pub fn runtime_profile(&self) -> Option<guion_json::Value> {
        self.runtime_profile_metrics
            .as_ref()
            .map(|profile| profile.to_json())
    }

    pub fn native_function_count(&self) -> usize {
        self.native
            .as_ref()
            .map(NativeBackend::function_count)
            .unwrap_or(0)
    }

    pub fn native_function_names(&self) -> Vec<String> {
        self.native
            .as_ref()
            .map(|native| native.compiled_function_names(&self.artifact))
            .unwrap_or_default()
    }

    pub fn native_calls(&self) -> usize {
        self.native_calls.load(Ordering::Relaxed)
    }

    pub fn native_deoptimizations(&self) -> usize {
        self.native_deoptimizations.load(Ordering::Relaxed)
    }

    /// Native-to-VM side exits grouped by function and bytecode instruction.
    pub fn native_deoptimization_sites(&self) -> guion_json::Value {
        let sites = self
            .native_deoptimization_sites
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guion_json::Value::Array(
            sites
                .iter()
                .filter_map(|((function_index, instruction_index), count)| {
                    let function = self.artifact.functions.get(*function_index)?;
                    let (operation, line, column) = function
                        .code
                        .get(*instruction_index)
                        .map(|instruction| {
                            (
                                format!("{:?}", instruction.op),
                                instruction.span.line,
                                instruction.span.column,
                            )
                        })
                        .unwrap_or_else(|| ("Unknown".into(), 0, 0));
                    Some(guion_json::json!({
                        "function": function.name,
                        "instruction": instruction_index,
                        "operation": operation,
                        "line": line,
                        "column": column,
                        "count": count,
                    }))
                })
                .collect(),
        )
    }

    pub fn native_compilations(&self) -> usize {
        self.native_compilations.load(Ordering::Relaxed)
    }

    /// Number of native file readers still owned by this instance.
    pub fn open_file_reader_count(&self) -> usize {
        self.readers.open_count()
    }

    /// Number of native filesystem, database, and TOML handles owned by this instance.
    pub fn open_native_resource_count(&self) -> usize {
        self.readers.open_count()
            + self.databases.open_count()
            + self.sockets.open_count()
            + self.toml_documents.open_count()
            + self.xml_documents.open_count()
    }

    fn shared_http_client(&mut self, span: Span) -> Result<Arc<HostHttpClient>, RuntimeError> {
        if self.http.is_none() {
            let client = HostHttpClient::new()
                .map_err(|error| RuntimeError::new("R_HTTP_CLIENT", error, span))?;
            self.http = Some(Arc::new(client));
        }
        self.http
            .as_ref()
            .cloned()
            .ok_or_else(|| RuntimeError::new("R_HTTP_CLIENT", "HTTP client is unavailable", span))
    }

    pub fn native_bytecode_instructions(&self) -> usize {
        self.native
            .as_ref()
            .map_or(0, NativeBackend::bytecode_instruction_count)
    }

    pub fn native_bytecode_blocks(&self) -> usize {
        self.native
            .as_ref()
            .map_or(0, NativeBackend::bytecode_block_count)
    }

    pub fn native_cranelift_ir_blocks(&self) -> usize {
        self.native
            .as_ref()
            .map_or(0, NativeBackend::cranelift_ir_block_count)
    }

    pub fn native_cranelift_ir_instructions(&self) -> usize {
        self.native
            .as_ref()
            .map_or(0, NativeBackend::cranelift_ir_instruction_count)
    }

    pub fn native_compile_profile(&self) -> guion_json::Value {
        self.native.as_ref().map_or_else(
            || NativeBackend::eligibility_profile_json(&self.artifact, &self.policy.vm_limits()),
            NativeBackend::compile_profile_json,
        )
    }

    pub fn invoke(&mut self, export: &str, args: Vec<Value>) -> Result<Value, RuntimeError> {
        self.invoke_with_cancellation(export, args, CancellationToken::new())
    }

    /// Invoke an export with a cancellation token that may be cloned and cancelled by the host.
    /// The token belongs to this invocation and should not be reused after cancellation.
    pub fn invoke_with_cancellation(
        &mut self,
        export: &str,
        args: Vec<Value>,
        cancellation: CancellationToken,
    ) -> Result<Value, RuntimeError> {
        self.invoke_with_label_sets(export, args, Vec::new(), cancellation)
    }

    /// Invoke an export with labels on its arguments, and get the labels of the result: those of
    /// everything it was made from, and those its type declares. The instance must have been made
    /// with [`HostPolicy::terms`] (an empty [`LabelRules`] permits no labelled data anywhere).
    pub fn invoke_labelled(
        &mut self,
        export: &str,
        args: Vec<(Value, Vec<String>)>,
    ) -> Result<(Value, std::collections::BTreeSet<String>), RuntimeError> {
        let Some(state) = self.labels.as_deref() else {
            return Err(RuntimeError::new(
                "R_LABEL_TERMS",
                "labels are followed only in an instance whose policy has data terms",
                Span::default(),
            ));
        };
        let plan = Arc::clone(state.plan());
        let mut values = Vec::with_capacity(args.len());
        let mut sets = Vec::with_capacity(args.len());
        for (position, (value, labels)) in args.into_iter().enumerate() {
            let origin: Arc<str> = format!("argument {} of {export}", position + 1).into();
            sets.push(
                plan.set_of(
                    labels
                        .into_iter()
                        .map(|label| (Arc::from(label), Arc::clone(&origin))),
                ),
            );
            values.push(value);
        }
        let value = self.invoke_with_label_sets(export, values, sets, CancellationToken::new())?;
        let result = self
            .artifact
            .functions
            .iter()
            .position(|function| function.name == export)
            .map_or(guion_vm_core::labels::NO_LABELS, |index| {
                plan.result_holds(index)
            });
        let carried = self
            .labels
            .as_deref()
            .map_or(guion_vm_core::labels::NO_LABELS, LabelState::gathered);
        let labels = [result, carried]
            .into_iter()
            .flat_map(|set| plan.labels(set).into_keys())
            .map(|label| label.to_string())
            .collect();
        Ok((value, labels))
    }

    fn invoke_with_label_sets(
        &mut self,
        export: &str,
        args: Vec<Value>,
        argument_labels: Vec<guion_vm_core::labels::LabelSet>,
        cancellation: CancellationToken,
    ) -> Result<Value, RuntimeError> {
        if self.closed {
            return Err(RuntimeError::new(
                "R_INSTANCE_CLOSED",
                "runtime instance is closed",
                Span::default(),
            ));
        }
        let Some(index) = self
            .artifact
            .functions
            .iter()
            .position(|f| f.name == export)
        else {
            return Err(RuntimeError::new(
                "R_EXPORT_UNKNOWN",
                format!("unknown function `{export}`"),
                Span::default(),
            ));
        };
        self.output.clear();
        self.program_stderr.clear();
        self.streamed_bytes = 0;
        self.replay_skip_stdout.clear();
        self.replay_skip_stderr.clear();
        self.host_stderr.clear();
        self.effect_report.clear();
        self.omitted_effects = 0;
        self.worker_threads.clear();
        self.readers.close_all();
        self.databases.close_all();
        self.sockets.close_all();
        self.toml_documents.close_all();
        self.xml_documents.close_all();
        if args.len() != self.artifact.functions[index].parameters.len() {
            return Err(RuntimeError::new(
                "R_CALL_ARITY",
                format!(
                    "function `{export}` expects {} arguments, got {}",
                    self.artifact.functions[index].parameters.len(),
                    args.len()
                ),
                Span::default(),
            ));
        }
        let runtime_profile = self.runtime_profile_enabled.then(|| {
            let profile = Arc::new(RuntimeProfileCounters::default());
            profile.initialize_function_profiles(
                self.artifact
                    .functions
                    .iter()
                    .map(|function| function.name.clone())
                    .collect(),
            );
            profile.set_sampled_mode(self.runtime_profile_sampled);
            profile
        });
        self.runtime_profile_metrics = runtime_profile.clone();
        let budget = Arc::new(Budget::new(
            self.policy.instruction_limit,
            self.policy.allocation_limit_bytes,
            cancellation,
            runtime_profile.clone(),
        ));
        self.ensure_native(
            self.native_whole_program_entry.then_some(&[index][..]),
            runtime_profile.is_some(),
        );
        for (value, ty) in args.iter().zip(&self.artifact.functions[index].parameters) {
            if let Some(at) = self
                .recent_results
                .iter()
                .position(|(returned, returned_ty)| {
                    returned_ty == ty && same_shared(returned, value)
                })
            {
                // Kept as the most recent, so state passed back on every call stays known.
                let entry = self.recent_results.remove(at);
                self.recent_results.push(entry);
                continue;
            }
            if !value_matches(value, ty, &self.artifact.records) {
                return Err(RuntimeError::new(
                    "R_CALL_TYPE",
                    format!("argument type mismatch: expected {ty:?}"),
                    Span::default(),
                ));
            }
            if let Some(error) = value_limit_error_at_boundary(value, &self.policy, Span::default())
            {
                return Err(error);
            }
            charge_allocation(
                budget.as_ref(),
                input_value_allocation(value),
                Span::default(),
            )?;
        }
        let mut args = args;
        for value in &mut args {
            guion_vm_core::adopt_record_names(value, &self.artifact.records);
        }
        guion_vm_core::compress::take_ceiling_reached();
        if let Some(labels) = self.labels.as_deref_mut() {
            labels.begin(argument_labels);
        }
        let result = self.invoke_inner(index, args, 0, Arc::clone(&budget));
        let result = self.label_outcome(result);
        self.steps_used = budget.steps_used();
        self.limit_refused =
            budget.allocation.was_refused() | guion_vm_core::compress::take_ceiling_reached();
        if let Ok(value) = &result {
            if matches!(value, Value::Record(..) | Value::List(_) | Value::Map(_)) {
                if self.recent_results.len() == RECENT_RESULTS_KEPT {
                    self.recent_results.remove(0);
                }
                self.recent_results
                    .push((value.clone(), self.artifact.functions[index].result.clone()));
            }
        }
        // A replay that stopped early (an error before it printed everything native code had
        // written) must not swallow output written afterwards.
        self.replay_skip_stdout.clear();
        self.replay_skip_stderr.clear();
        self.readers.close_all();
        self.databases.close_all();
        self.sockets.close_all();
        self.toml_documents.close_all();
        self.xml_documents.close_all();
        result
    }
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }
    pub fn take_program_stderr(&mut self) -> String {
        std::mem::take(&mut self.program_stderr)
    }
    /// A note about the tape in use, for the person running it: set when a replay accepted a
    /// program that differs from the recorded one and is matching calls instead.
    pub fn tape_notice(&self) -> Option<String> {
        self.tape
            .as_ref()
            .and_then(|tape| tape.notice().map(str::to_owned))
    }

    /// Ends a recorded or replayed run: a recording writes its tape file, a replay checks that
    /// the program made every call on the tape. Does nothing when no tape is in use.
    pub fn finish_tape(&mut self) -> Result<(), RuntimeError> {
        let Some(tape) = self.tape.clone() else {
            return Ok(());
        };
        if tape.is_replay() {
            tape.finish_replay()
        } else {
            tape.finish_record(&self.policy.answered_grants())
                .map_err(|message| RuntimeError::new("R_TAPE", message, Span::default()))
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Relaxed);
        }
        self.readers.close_all();
        self.databases.close_all();
        self.sockets.close_all();
        self.toml_documents.close_all();
        self.xml_documents.close_all();
        self.http = None;
        self.output.clear();
        self.program_stderr.clear();
        self.streamed_bytes = 0;
        self.replay_skip_stdout.clear();
        self.replay_skip_stderr.clear();
        self.host_stderr.clear();
        #[cfg(feature = "python-interop")]
        if let Some(bridge) = &mut self.python_bridge {
            bridge.close();
        }
    }
    pub fn take_host_stderr(&mut self) -> String {
        std::mem::take(&mut self.host_stderr)
    }
    pub fn python_native_image_observation(&self) -> &str {
        &self.python_native_image_observation
    }
    pub fn python_native_images(&self) -> &[String] {
        &self.python_native_images
    }
    pub fn parallel_threads_used(&self) -> usize {
        self.worker_threads.len()
    }

    /// Effect attempts from the most recent invocation and their last observed state.
    /// Every effect this instance refused for lack of a grant, in order.
    pub fn denials(&self) -> Vec<DenialRecord> {
        self.policy.denials()
    }

    /// The grants a person gave at a question while this instance ran.
    pub fn answered_grants(&self) -> Vec<GrantAnswerRecord> {
        self.policy.answered_grants()
    }

    pub fn effect_report(&self) -> &[EffectRecord] {
        &self.effect_report
    }

    /// Number of additional effect attempts omitted after the report reached its cap.
    pub fn omitted_effects(&self) -> usize {
        self.omitted_effects
    }

    /// Register `function` as the host function `name` (`namespace:function`), replacing any
    /// earlier one of that name. Registering does not allow the program to call it: the policy
    /// must name it (`HostPolicy::with_host_function`). A `name` that is not
    /// `namespace:function` is refused.
    pub fn register_host_function<F>(
        &mut self,
        name: &str,
        function: F,
    ) -> Result<(), HostFunctionError>
    where
        F: FnMut(&[Value]) -> Result<Value, HostFunctionError> + Send + 'static,
    {
        if !host_function_name_is_valid(name) {
            return Err(HostFunctionError::new(format!(
                "`{name}` is not a host function name: use `namespace:function`, each part of lowercase letters, digits and `_` starting with a letter (a namespace may join parts with `.`)"
            )));
        }
        let closure: HostFunctionClosure =
            Arc::new(std::sync::Mutex::new(HostFunctionSlot(Box::new(function))));
        self.host_functions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(name.to_owned(), closure);
        Ok(())
    }

    /// The live answer to a host call: unavailable, denied, failed, or the closure's value.
    fn host_call_live(
        &mut self,
        external: &ExternalFunction,
        name: &str,
        args: &[Value],
        span: Span,
    ) -> Result<Value, RuntimeError> {
        let registered = self
            .host_functions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .cloned();
        let Some(closure) = registered else {
            return Err(guion_vm_core::host_call_unavailable_error(external, span));
        };
        if !self.policy.allowed_host_functions.contains(name) {
            let hint = GrantHint::host_function(name);
            let message = format!(
                "host function `{name}` is not granted; allow it with HostPolicy::with_host_function(\"{name}\") or the manifest entry `[capabilities] host = [\"{name}\"]`"
            );
            self.policy
                .record_denial("R_HOST_CALL_DENIED", &message, Some(&hint));
            return Err(RuntimeError::new("R_HOST_CALL_DENIED", message, span).with_grant(hint));
        }
        let effect = self.begin_effect(EffectKind::HostCall, name);
        let answer = {
            let mut function = closure
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (function.0)(args)
        };
        match answer {
            Ok(value) => {
                self.finish_effect(effect, EffectOutcome::Returned);
                Ok(value)
            }
            Err(error) => {
                self.finish_effect(
                    effect,
                    if self.externally_cancelled() {
                        EffectOutcome::Interrupted
                    } else {
                        EffectOutcome::ReturnedError
                    },
                );
                Err(RuntimeError::new(
                    "R_HOST_CALL_FAILED",
                    format!("host function `{name}` failed: {}", error.message),
                    span,
                ))
            }
        }
    }

    fn begin_effect(&mut self, kind: EffectKind, target: impl AsRef<str>) -> usize {
        if self.effect_report.len() >= MAX_EFFECT_REPORT_ENTRIES {
            self.omitted_effects = self.omitted_effects.saturating_add(1);
            return usize::MAX;
        }
        let source = if self.policy.quiet {
            "(withheld)"
        } else {
            target.as_ref()
        };
        let mut target = source
            .chars()
            .take(MAX_EFFECT_TARGET_CHARS)
            .collect::<String>();
        let target_truncated = source.chars().nth(MAX_EFFECT_TARGET_CHARS).is_some();
        if target_truncated {
            target.push('…');
        }
        let index = self.effect_report.len();
        self.effect_report.push(EffectRecord {
            kind,
            target,
            target_truncated,
            outcome: EffectOutcome::Started,
        });
        index
    }

    fn finish_effect(&mut self, index: usize, outcome: EffectOutcome) {
        if index == usize::MAX {
            return;
        }
        if let Some(effect) = self.effect_report.get_mut(index) {
            effect.outcome = outcome;
        }
    }

    #[cfg(feature = "python-interop")]
    fn record_python_native_images(&mut self, observation: &str, images: &[String]) {
        self.python_native_image_observation = observation.to_owned();
        for image in images {
            if !self.python_native_images.contains(image) {
                self.python_native_images.push(image.clone());
            }
        }
    }

    /// Resolve a sort or `parallel_map` whose function is a value on the stack into the
    /// operation that carries the function's index, popping the value. The other higher-order
    /// builtins return `None` and keep their arm. A value that names no function of this
    /// artifact, or one of the wrong arity, is `R_FN_INVALID`. A closure's captured values come
    /// back beside the operation and go before the arguments of every call.
    fn static_higher_order(
        &self,
        kind: HigherOrderKind,
        stack: &mut Vec<Value>,
        span: Span,
    ) -> Result<Option<(Op, CapturedValues)>, RuntimeError> {
        let invalid = || {
            RuntimeError::new(
                "R_FN_INVALID",
                "function value does not name a function of this program",
                span,
            )
        };
        let (build, arity): (fn(usize) -> Op, usize) = match kind {
            HigherOrderKind::SortBy => (Op::SortBy, 2),
            HigherOrderKind::SortByKey => (Op::SortByKey, 1),
            HigherOrderKind::SortByIntKey => (Op::SortByIntKey, 1),
            HigherOrderKind::MergeSortedByIntKey => (Op::MergeSortedByIntKey, 1),
            HigherOrderKind::ParallelMap => (Op::ParallelMap, 1),
            _ => return Ok(None),
        };
        let limit = if kind == HigherOrderKind::ParallelMap {
            Some(stack.pop().ok_or_else(invalid)?)
        } else {
            None
        };
        let (index, captured) = match stack.pop() {
            Some(Value::Function(index)) => (index, None),
            Some(Value::Closure(index, values)) => (index, Some(values)),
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
        if let Some(limit) = limit {
            stack.push(limit);
        }
        Ok(Some((build(index), captured)))
    }

    fn invoke_inner(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        budget: Arc<Budget>,
    ) -> Result<Value, RuntimeError> {
        let allow_native = self
            .native_code
            .as_ref()
            .is_some_and(|native| native.has_function(index));
        match self.start_guest_frame(index, args, depth, budget.clone(), None, allow_native)? {
            FrameStart::Returned(value) => Ok(value),
            FrameStart::Vm(frame) => self.run_guest_frames(frame, budget),
            FrameStart::VmFrames(frames) => self.run_guest_frame_stack(frames, budget),
        }
    }

    /// Writes what native code printed, in order, once the native function has completed or
    /// resumes in the VM. Standard error lines go out between the standard output they followed.
    fn commit_native_output(&mut self, arena: &mut NativeListArena) -> Result<(), RuntimeError> {
        let output = std::mem::take(&mut arena.pending_output);
        let errors = std::mem::take(&mut arena.pending_stderr);
        arena.pending_stderr_bytes = 0;
        // Bytes of each stream written before this flush: kept text is only extended while it holds
        // every one of them, so it is always a prefix of what was written.
        let stdout_before = arena.flushed_stdout;
        let mut stderr_before = arena.flushed_stderr;
        arena.flushed_stdout = arena.flushed_stdout.saturating_add(output.len());
        arena.flushed_stderr = arena.flushed_stderr.saturating_add(
            errors
                .iter()
                .map(|(_, text, _)| text.len())
                .fold(0usize, usize::saturating_add),
        );
        if self.policy.streaming_output {
            // Kept so a later VM replay of this function can be compared with it.
            let keep = |kept: &mut Vec<u8>, before: usize, text: &str| {
                replay_skip::keep_written(kept, before, text, replay_skip::VERIFIED_BYTES_PER_RUN);
            };
            keep(&mut arena.flushed_stdout_text, stdout_before, &output);
            for (_, text, _) in &errors {
                keep(&mut arena.flushed_stderr_text, stderr_before, text);
                stderr_before = stderr_before.saturating_add(text.len());
            }
        }
        arena.committed_output_bytes = arena.committed_output_bytes.saturating_add(output.len());
        let mut prints = std::mem::take(&mut arena.pending_print_bytes)
            .into_iter()
            .peekable();
        let mut written = Ok(());
        let mut done = 0;
        for (offset, text, span) in errors {
            let offset = offset.min(output.len());
            if written.is_ok() {
                written = self.append_stdout(&output[done..offset]);
            }
            done = offset;
            // The effects of the prints that came before this line, then the line's own.
            while let Some(&(end, bytes)) = prints.peek() {
                if end > offset {
                    break;
                }
                prints.next();
                let effect = self.begin_effect(EffectKind::ProgramOutput, format!("{bytes} bytes"));
                self.finish_effect(effect, EffectOutcome::Returned);
            }
            if written.is_ok() {
                written = self.write_program_output(OutputStream::Stderr, &text, span);
            }
            arena.committed_output_bytes = arena.committed_output_bytes.saturating_add(text.len());
        }
        if written.is_ok() {
            written = self.append_stdout(&output[done..]);
        }
        for (_, bytes) in prints {
            let effect = self.begin_effect(EffectKind::ProgramOutput, format!("{bytes} bytes"));
            self.finish_effect(effect, EffectOutcome::Returned);
        }
        written
    }

    fn sort_by_left_before_or_equal(
        &mut self,
        caller: &mut TargetCaller,
        left: &Value,
        right: &Value,
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<bool, RuntimeError> {
        let ordering = match caller.call(self, budget, span, Some(left), right)? {
            Value::Int(ordering) => ordering,
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "sort comparator must return Int",
                    span,
                ));
            }
        };
        Ok(ordering.is_negative() || ordering.is_zero())
    }

    /// Whether a VM call of `index` may enter machine code (see `start_guest_frame`).
    #[inline]
    fn native_call_allowed(&self, index: usize) -> bool {
        self.native_code.as_ref().is_some_and(|native| {
            native.has_function(index)
                && !native.vm_call_stays_in_vm(index)
                && self
                    .native_entry_work
                    .get(index)
                    .is_none_or(entry_work::EntryWork::allows_native)
        })
    }

    /// Counts one entry from the VM into machine code: the time it took and the fuel it used
    /// (see `entry_work`).
    fn note_native_entry(&mut self, index: usize, nanos: u64, fuel_used: u64) {
        self.native_entry_work_of(index).record(nanos, fuel_used);
    }

    fn native_entry_work_of(&mut self, index: usize) -> &mut entry_work::EntryWork {
        if self.native_entry_work.len() <= index {
            self.native_entry_work.resize_with(
                self.artifact.functions.len().max(index + 1),
                entry_work::EntryWork::default,
            );
        }
        &mut self.native_entry_work[index]
    }

    /// Whether entries of `index` are being timed (`note_native_entry`).
    #[inline]
    fn native_entry_sampling(&self, index: usize) -> bool {
        self.native_entry_work
            .get(index)
            .is_none_or(entry_work::EntryWork::sampling)
    }

    fn start_guest_frame(
        &mut self,
        index: usize,
        args: Vec<Value>,
        depth: usize,
        budget: Arc<Budget>,
        call_site: Option<Span>,
        allow_native: bool,
    ) -> Result<FrameStart, RuntimeError> {
        let artifact = Arc::clone(&self.artifact);
        check_call_depth(&artifact, &self.policy.vm_limits(), index, depth)?;
        // Entering native code copies every list argument into a fresh arena. A small
        // function called from a VM loop with the same large list would pay that copy on
        // every call, so once its entries are shown to be dominated by the copy, keep it in
        // the VM. Results are identical in both tiers; only the cost changes.
        let entry_list_items = args
            .iter()
            .map(|value| match value {
                // Machine code reads a constant where it is.
                Value::List(_) | Value::Float64List(_)
                    if self.native_constants.holds_list(value) =>
                {
                    0
                }
                Value::List(items) => items.len(),
                Value::Float64List(items) => items.len(),
                _ => 0,
            })
            .sum::<usize>();
        let large_entry = entry_list_items >= LIST_ITEMS_TRACKED_AT_ENTRY;
        if !allow_native
            || self.native_declined.get(index).copied().unwrap_or(false)
            || (large_entry
                && self
                    .native_entry_copy_dominated
                    .get(index)
                    .copied()
                    .unwrap_or(0)
                    >= COPY_DOMINATED_ENTRY_LIMIT)
            // Machine code would hold the lists a second time, in its own form: where the
            // memory limit has no room for that, the interpreter runs the call on the lists
            // as they are.
            || (entry_list_items.saturating_mul(size_of::<i64>())
                >= guion_vm_core::LIST_GROWTH_CHECK_BYTES
                && budget
                    .live_room()
                    .is_some_and(|room| room < entry_list_items.saturating_mul(size_of::<i64>())))
        {
            return Ok(FrameStart::Vm(new_vm_frame(
                &artifact, index, args, depth, call_site,
            )));
        }
        let mut entry = take_native_entry(
            Arc::as_ptr(&budget),
            self.policy.max_collection_items,
            self.policy.output_limit_bytes,
            self.program_output_bytes(),
            budget.runtime_profile.clone(),
        );
        entry.arena.attach_runtime_context(
            self as *mut Instance,
            Arc::clone(&artifact),
            Arc::clone(&self.native_constants),
            budget.clone(),
            self.policy.vm_limits(),
        );
        let fuel_before = budget.remaining.load(Ordering::Relaxed);
        let timed_from = self
            .native_entry_sampling(index)
            .then(std::time::Instant::now);
        let entered = self.enter_native_code(
            index,
            &args,
            depth,
            &budget,
            call_site,
            large_entry,
            entry_list_items,
            &mut entry,
        );
        let field_items = entry.arena.field_items_made;
        if field_items >= entry_work::FIELD_ITEMS_TRACKED {
            let fuel_used = fuel_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
            self.native_entry_work_of(index)
                .record_field_copies(field_items, fuel_used);
        }
        if matches!(entered, Ok(None)) {
            // The call gave up and the interpreter runs it again: what it held in machine
            // code's form leaves the process before the interpreter makes its own.
            guion_vm_core::returning_freed_pages(|| release_native_entry(entry));
        } else {
            release_native_entry(entry);
        }
        if let Some(frame) = entered? {
            if let Some(started) = timed_from {
                self.note_native_entry(
                    index,
                    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
                    fuel_before.saturating_sub(budget.remaining.load(Ordering::Relaxed)),
                );
            }
            return Ok(frame);
        }
        Ok(FrameStart::Vm(new_vm_frame(
            &artifact, index, args, depth, call_site,
        )))
    }

    /// Tries to run `index` in machine code. `Ok(None)` means it did not run there (or it
    /// deoptimized with nothing to resume) and the caller starts a VM frame from the beginning.
    #[allow(clippy::too_many_arguments)]
    fn enter_native_code(
        &mut self,
        index: usize,
        args: &[Value],
        depth: usize,
        budget: &Arc<Budget>,
        call_site: Option<Span>,
        large_entry: bool,
        entry_list_items: usize,
        entry: &mut NativeEntry,
    ) -> Result<Option<FrameStart>, RuntimeError> {
        let artifact = Arc::clone(&self.artifact);
        let f = &artifact.functions[index];
        let NativeEntry {
            arena: native_arena,
            scratch,
            words,
            record_words,
            descriptors,
        } = entry;
        let mut native_record_fields: Vec<Box<[i64]>> = Vec::new();
        let mut native_records: Vec<Box<NativeRecord>> = Vec::new();
        if self.entry_plans.len() <= index {
            self.entry_plans.resize(artifact.functions.len(), None);
        }
        let plan = match &self.entry_plans[index] {
            Some(plan) => Arc::clone(plan),
            None => {
                let plan = Arc::new(entry_plan(f, &artifact.records));
                self.entry_plans[index] = Some(Arc::clone(&plan));
                plan
            }
        };
        let scalar_arguments = if plan.has_record_parameter {
            plan.raw_arguments
                && fill_record_arguments(
                    args,
                    &plan,
                    &artifact.records,
                    words,
                    record_words,
                    descriptors,
                )
        } else {
            fill_scalar_arguments(args, &f.parameters, words)
        };
        // A function that decides between updating a list it was handed in place and copying it
        // by who holds the list gets each list argument with the room the interpreter's list has
        // and marked as owned when nothing but the argument holds it, as the interpreter would
        // find it in the function's locals. Other functions never update a list they were handed.
        let owner_sensitive = self
            .native_code
            .as_ref()
            .is_some_and(|code| code.owner_sensitive(index));
        let map_releasing = self
            .native_code
            .as_ref()
            .is_some_and(|code| code.map_releasing(index));
        // A function that updates rows of a list of rows finds who else holds one from the rows
        // it was handed (see `native_rows`).
        let updates_rows = self
            .native_code
            .as_ref()
            .is_some_and(|code| code.updates_rows(index));
        native_arena.entry_lists_changed = false;
        let encoded_arguments = if scalar_arguments {
            Some(Vec::new())
        } else {
            args.iter()
                .zip(&f.parameters)
                .enumerate()
                .map(|(position, (value, ty))| match (value, ty) {
                    (list, Type::List(item))
                        if native_arena.constant_list_handle(list, item).is_some() =>
                    {
                        native_arena.constant_list_handle(list, item)
                    }
                    (Value::Int(integer), Type::Int) => integer.to_i64(),
                    (Value::Float64(float), Type::Float64) => Some(float.get().to_bits() as i64),
                    // Native code reads a Bool parameter as a raw 0 or 1. Without this arm the
                    // value fell through to the handle table below, and a handle is never 0, so a
                    // `false` entering from a VM caller arrived as true.
                    (Value::Bool(flag), Type::Bool) => Some(i64::from(*flag)),
                    (Value::Float64List(items), Type::List(item)) if **item == Type::Float64 => {
                        let storage_id = native_arena.float_storage.len();
                        if owner_sensitive {
                            let mut copied = Vec::with_capacity(items.capacity());
                            copied.extend_from_slice(items);
                            native_arena.float_storage.push(copied);
                        } else {
                            native_arena.float_storage.push(items.as_ref().clone());
                        }
                        native_arena.float_lists.push(Box::new(NativeFloatList {
                            data: native_arena
                                .float_storage
                                .last_mut()?
                                .as_mut_ptr()
                                .cast::<u64>(),
                            len: items.len(),
                            storage_id,
                            owned: owner_sensitive && Shared::strong_count(items) == 1,
                            copy_on_write: false,
                            inline_storage: false,
                            row: ROW_FREE,
                            inline: [0; NATIVE_INLINE_LIST_ITEMS],
                        }));
                        Some((&**native_arena.float_lists.last()? as *const NativeFloatList) as i64)
                    }
                    (Value::List(items), Type::List(item)) if **item == Type::Float64 => {
                        let values: Vec<f64> = items
                            .iter()
                            .map(|value| match value {
                                Value::Float64(value) => Some(value.get()),
                                _ => None,
                            })
                            .collect::<Option<_>>()?;
                        let storage_id = native_arena.float_storage.len();
                        let mut packed = Vec::with_capacity(if owner_sensitive {
                            items.capacity()
                        } else {
                            values.len()
                        });
                        for value in values {
                            packed.push(Float64::new(value)?);
                        }
                        native_arena.float_storage.push(packed);

                        native_arena.float_lists.push(Box::new(NativeFloatList {
                            data: native_arena
                                .float_storage
                                .last_mut()?
                                .as_mut_ptr()
                                .cast::<u64>(),
                            len: items.len(),
                            storage_id,
                            owned: owner_sensitive && Shared::strong_count(items) == 1,
                            copy_on_write: false,
                            inline_storage: false,
                            row: ROW_FREE,
                            inline: [0; NATIVE_INLINE_LIST_ITEMS],
                        }));
                        let address =
                            (&**native_arena.float_lists.last()? as *const NativeFloatList) as usize;
                        if owner_sensitive {
                            // The interpreter holds these as boxed values: an update charges
                            // and copies them as such.
                            native_arena.boxed_float_lists.insert(address);
                        }
                        Some(address as i64)
                    }
                    (Value::List(items), Type::List(item)) if **item == Type::Int => {
                        let values: Vec<i64> = items
                            .iter()
                            .map(|value| match value {
                                Value::Int(value) => value.to_i64(),
                                _ => None,
                            })
                            .collect::<Option<_>>()?;
                        let storage_id = native_arena.int_storage.len();
                        let mut values = values;
                        if owner_sensitive {
                            // The room the interpreter's list has, no more and no less: an
                            // update that copies the list is charged by it.
                            values.shrink_to(items.capacity());
                            values.reserve_exact(items.capacity().saturating_sub(values.len()));
                        }
                        native_arena.int_storage.push(values);
                        native_arena.int_lists.push(Box::new(NativeIntList {
                            data: native_arena.int_storage.last_mut()?.as_mut_ptr(),
                            len: items.len(),
                            storage_id,
                            owned: owner_sensitive && Shared::strong_count(items) == 1,
                            copy_on_write: false,
                            inline_storage: false,
                            row: ROW_FREE,
                            inline: [0; NATIVE_INLINE_LIST_ITEMS],
                        }));
                        Some((&**native_arena.int_lists.last()? as *const NativeIntList) as i64)
                    }
                    (Value::List(items), Type::List(item)) if **item == Type::Bool => {
                        let values: Vec<i64> = items
                            .iter()
                            .map(|value| match value {
                                Value::Bool(value) => Some(i64::from(*value)),
                                _ => None,
                            })
                            .collect::<Option<_>>()?;
                        let storage_id = native_arena.int_storage.len();
                        let mut values = values;
                        if owner_sensitive {
                            // The room the interpreter's list has, no more and no less: an
                            // update that copies the list is charged by it.
                            values.shrink_to(items.capacity());
                            values.reserve_exact(items.capacity().saturating_sub(values.len()));
                        }
                        native_arena.int_storage.push(values);
                        native_arena.int_lists.push(Box::new(NativeIntList {
                            data: native_arena.int_storage.last_mut()?.as_mut_ptr(),
                            len: items.len(),
                            storage_id,
                            owned: owner_sensitive && Shared::strong_count(items) == 1,
                            copy_on_write: false,
                            inline_storage: false,
                            row: ROW_FREE,
                            inline: [0; NATIVE_INLINE_LIST_ITEMS],
                        }));
                        Some((&**native_arena.int_lists.last()? as *const NativeIntList) as i64)
                    }
                    (Value::Record(name, fields), Type::Record(expected)) if name == expected => {
                        let definition = self
                            .artifact
                            .records
                            .iter()
                            .find(|record| record.name == *name)?;
                        if fields.len() != definition.fields.len() {
                            return None;
                        }
                        let Some(words) = native_record_words(definition, &self.artifact.records)
                        else {
                            return native_arena.store_value(value.clone());
                        };
                        let mut encoded_fields = Vec::with_capacity(words);
                        for (value, field) in fields.iter().zip(&definition.fields) {
                            if let Some(nested) =
                                native_inline_record(&field.ty, &self.artifact.records)
                            {
                                encode_inline_native_record(
                                    value,
                                    nested,
                                    &self.artifact.records,
                                    &mut encoded_fields,
                                )?;
                                continue;
                            }
                            let encoded = match (value, &field.ty) {
                                (Value::Int(integer), Type::Int) => integer.to_i64()?,
                                (Value::Float64(float), Type::Float64) => {
                                    float.get().to_bits() as i64
                                }
                                (Value::Bool(value), Type::Bool) => i64::from(*value),
                                (Value::Float64List(items), Type::List(item))
                                    if **item == Type::Float64 =>
                                {
                                    let storage_id = native_arena.float_storage.len();
                                    native_arena.float_storage.push(items.as_ref().clone());
                                    native_arena.float_lists.push(Box::new(NativeFloatList {
                                        data: native_arena
                                            .float_storage
                                            .last_mut()?
                                            .as_mut_ptr()
                                            .cast::<u64>(),
                                        len: items.len(),
                                        storage_id,
                                        owned: false,
                                        copy_on_write: false,
                                        inline_storage: false,
                                        row: ROW_FREE,
                                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                                    }));
                                    (&**native_arena.float_lists.last()? as *const NativeFloatList)
                                        as i64
                                }
                                (Value::List(items), Type::List(item))
                                    if **item == Type::Float64 =>
                                {
                                    let values: Vec<f64> = items
                                        .iter()
                                        .map(|value| match value {
                                            Value::Float64(value) => Some(value.get()),
                                            _ => None,
                                        })
                                        .collect::<Option<_>>()?;
                                    let storage_id = native_arena.float_storage.len();
                                    native_arena.float_storage.push(
                                        values
                                            .into_iter()
                                            .map(Float64::new)
                                            .collect::<Option<Vec<_>>>()?,
                                    );
                                    native_arena.float_lists.push(Box::new(NativeFloatList {
                                        data: native_arena
                                            .float_storage
                                            .last_mut()?
                                            .as_mut_ptr()
                                            .cast::<u64>(),
                                        len: items.len(),
                                        storage_id,
                                        owned: false,
                                        copy_on_write: false,
                                        inline_storage: false,
                                        row: ROW_FREE,
                                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                                    }));
                                    (&**native_arena.float_lists.last()? as *const NativeFloatList)
                                        as i64
                                }
                                (Value::List(items), Type::List(item)) if **item == Type::Int => {
                                    let values: Vec<i64> = items
                                        .iter()
                                        .map(|value| match value {
                                            Value::Int(value) => value.to_i64(),
                                            _ => None,
                                        })
                                        .collect::<Option<_>>()?;
                                    let storage_id = native_arena.int_storage.len();
                                    native_arena.int_storage.push(values);
                                    native_arena.int_lists.push(Box::new(NativeIntList {
                                        data: native_arena.int_storage.last_mut()?.as_mut_ptr(),
                                        len: items.len(),
                                        storage_id,
                                        owned: false,
                                        copy_on_write: false,
                                        inline_storage: false,
                                        row: ROW_FREE,
                                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                                    }));
                                    (&**native_arena.int_lists.last()? as *const NativeIntList)
                                        as i64
                                }
                                (Value::List(items), Type::List(item)) if **item == Type::Bool => {
                                    let values: Vec<i64> = items
                                        .iter()
                                        .map(|value| match value {
                                            Value::Bool(value) => Some(i64::from(*value)),
                                            _ => None,
                                        })
                                        .collect::<Option<_>>()?;
                                    let storage_id = native_arena.int_storage.len();
                                    native_arena.int_storage.push(values);
                                    native_arena.int_lists.push(Box::new(NativeIntList {
                                        data: native_arena.int_storage.last_mut()?.as_mut_ptr(),
                                        len: items.len(),
                                        storage_id,
                                        owned: false,
                                        copy_on_write: false,
                                        inline_storage: false,
                                        row: ROW_FREE,
                                        inline: [0; NATIVE_INLINE_LIST_ITEMS],
                                    }));
                                    (&**native_arena.int_lists.last()? as *const NativeIntList)
                                        as i64
                                }
                                _ => return None,
                            };
                            encoded_fields.push(encoded);
                        }
                        let fields = encoded_fields.into_boxed_slice();
                        let field_count = fields.len();
                        // Take the pointer after the Box has moved into its owner; one taken
                        // before would be invalidated by the move's retag.
                        native_record_fields.push(fields);
                        let descriptor = Box::new(NativeRecord {
                            fields: native_record_fields.last()?.as_ptr(),
                            len: field_count,
                        });
                        native_records.push(descriptor);
                        Some((&**native_records.last()? as *const NativeRecord) as i64)
                    }
                    (Value::OptionSome(_) | Value::OptionNone, Type::Option(_))
                    | (Value::ResultOk(_) | Value::ResultErr(_), Type::Result(_, _)) => {
                        native_arena.encode_native_value(value.clone())
                    }
                    // Native list indexing dereferences a list descriptor, so a plain
                    // `values` index here would be read as an address. Text lists get a
                    // real handle list (the caller already owns and paid for the value);
                    // other list shapes have no entry encoding and stay in the VM.
                    (Value::List(items), Type::List(item)) if **item == Type::Text => {
                        let texts = items
                            .iter()
                            .map(|value| match value {
                                Value::Text(text) => Some(SharedText::clone(text)),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>()?;
                        if !owner_sensitive {
                            return native_arena.store_native_text_list_charged(texts, false);
                        }
                        let handle =
                            native_arena.store_native_text_list_sized(texts, false, items.capacity())?;
                        // SAFETY: the handle names the descriptor just stored.
                        unsafe {
                            (*(handle as usize as *mut NativeHandleList)).owned =
                                Shared::strong_count(items) == 1;
                        }
                        Some(handle)
                    }
                    // A list of rows (of Int, Float64, Bool or Text) enters as the handle lists
                    // machine code holds it.
                    (Value::List(_), Type::List(item))
                        if matches!(&**item, Type::List(row) if matches!(**row, Type::Int | Type::Float64 | Type::Bool | Type::Text)) =>
                    {
                        match &**item {
                            Type::List(row) => {
                                let handle = native_arena.store_native_rows(value, row)?;
                                if updates_rows {
                                    native_arena.note_entry_rows(handle, position);
                                }
                                Some(handle)
                            }
                            _ => None,
                        }
                    }
                    // A list of records enters as machine code's list of records: records of
                    // words registered in the arena, any other record held as its value.
                    (Value::List(_), Type::List(item)) if matches!(**item, Type::Record(_)) => {
                        let Type::Record(name) = &**item else {
                            return None;
                        };
                        let record_index = self
                            .artifact
                            .records
                            .iter()
                            .position(|record| record.name == *name)?;
                        native_arena.store_native_record_list(value, record_index)
                    }
                    (Value::List(_), Type::List(item)) if matches!(**item, Type::Map(_)) => {
                        native_arena.store_native_value_list(value)
                    }
                    (_, Type::List(_)) => None,
                    // An array held by nothing but the argument is the function's own, as the
                    // interpreter's frame would hold it once (`ARRAY_PLAN_AT_RUN_TIME`).
                    (Value::Array(array), Type::Array(_)) if owner_sensitive => {
                        let sole = Shared::strong_count(array) == 1;
                        let handle = native_arena.store_value(value.clone())?;
                        native_arena.mark_array_view_owned(handle, sole);
                        Some(handle)
                    }
                    // A function that lets go of its names for a map before it updates it
                    // is told that something outside the argument holds this one.
                    (Value::Map(map), Type::Map(_))
                        if map_releasing && Shared::strong_count(map) > 1 =>
                    {
                        let handle = native_arena.store_value(value.clone())?;
                        native_arena.lent.try_reserve(1).ok()?;
                        native_arena.lent.push(handle);
                        Some(handle)
                    }
                    _ => native_arena.store_value(value.clone()),
                })
                .collect::<Option<Vec<_>>>()
        };
        if let Some(encoded_arguments) = encoded_arguments {
            if !scalar_arguments {
                *words = encoded_arguments;
            }
            let native_args: &[i64] = words;
            let native_code = self.native_code.clone();
            let call_depth_limit = self.policy.call_depth_limit;
            let fuel_before = budget.remaining.load(Ordering::Relaxed);
            let outer = !budget.charges_measured();
            if let Some(outcome) = native_code.as_ref().and_then(|native| {
                let entered_before = native_arena.enter_rerun_entry(index);
                let raw = native.invoke_raw(
                    outer,
                    index,
                    native_args,
                    Arc::as_ptr(budget) as *const std::ffi::c_void,
                    depth,
                    call_depth_limit,
                    native_arena,
                    scratch,
                    native_backend::RawFuel {
                        handed: 0,
                        keep_unused: false,
                    },
                );
                native_arena.leave_rerun_entry(entered_before);
                let raw = raw?;
                Self::note_refused_growth(&raw, native_arena, budget, outer);
                native.outcome(raw, depth, native_arena, scratch)
            }) {
                self.native_calls
                    .fetch_add(outcome.calls, Ordering::Relaxed);
                if large_entry {
                    let fuel_used =
                        fuel_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
                    if usize::try_from(fuel_used)
                        .is_ok_and(|used| used.saturating_mul(4) < entry_list_items)
                    {
                        if self.native_entry_copy_dominated.len() <= index {
                            self.native_entry_copy_dominated
                                .resize(artifact.functions.len(), 0);
                        }
                        let count = &mut self.native_entry_copy_dominated[index];
                        *count = count.saturating_add(1);
                    }
                }
                Self::forget_refusals(native_arena);
                // A native failure ends the program, so what it printed first must still reach
                // the output, as it does in the VM. A plain deoptimization replays instead.
                if outcome.status >= 2 || native_arena.host_error.is_some() {
                    self.commit_native_output(native_arena)?;
                }
                match outcome.status {
                    0 => {
                        // The value is made the interpreter's while the call is still the one
                        // the interpreter may run again (`handover_fits`).
                        let entered_before = native_arena.enter_rerun_entry(index);
                        let made = (|| -> Result<Value, RuntimeError> {
                            Ok(match &f.result {
                                Type::Int => Value::Int(BigInt::from_i64(outcome.value)),
                                Type::Float64 => Value::Float64(
                                    Float64::new(f64::from_bits(outcome.value as u64)).unwrap(),
                                ),
                                Type::Bool => Value::Bool(outcome.value != 0),
                                Type::Unit => Value::Unit,
                                // A record of scalars and records of scalars is decoded straight
                                // from the words native code left: nothing is charged here (the
                                // constructor charged it) and no field goes through text.
                                Type::Record(_) if plan.scalar_record_result.is_some() => {
                                    let records = &self.artifact.records;
                                    let definition =
                                        &records[plan.scalar_record_result.unwrap_or(0)];
                                    native_code
                                        .as_ref()
                                        .and_then(|native| native.result_words(index, scratch))
                                        .and_then(|words| {
                                            decode_inline_native_record(words, definition, records)
                                        })
                                        .ok_or_else(|| {
                                            RuntimeError::new(
                                                "R_NATIVE_RESULT",
                                                "native record returned an invalid result",
                                                f.code
                                                    .last()
                                                    .map(|instruction| instruction.span)
                                                    .unwrap_or_default(),
                                            )
                                        })?
                                }
                                Type::Record(name)
                                    if self
                                        .artifact
                                        .records
                                        .iter()
                                        .find(|record| record.name == *name)
                                        .is_some_and(|record| {
                                            native_record_has_native_layout(
                                                record,
                                                &self.artifact.records,
                                            )
                                        }) =>
                                {
                                    let result_values = native_code
                                        .as_ref()
                                        .and_then(|native| native.result_words(index, scratch))
                                        .unwrap_or(&[]);
                                    let definition = self
                                        .artifact
                                        .records
                                        .iter()
                                        .find(|record| record.name == *name)
                                        .expect("native record result has a verified definition");
                                    let mut fields = Vec::with_capacity(definition.fields.len());
                                    let mut decoded_float_lists = std::collections::HashMap::<
                                        usize,
                                        Shared<Vec<Float64>>,
                                    >::new(
                                    );
                                    let mut decoded_int_lists = std::collections::HashMap::<
                                        usize,
                                        Shared<Vec<Value>>,
                                    >::new(
                                    );
                                    let mut decoded_bool_lists = std::collections::HashMap::<
                                        usize,
                                        Shared<Vec<Value>>,
                                    >::new(
                                    );
                                    let records = &self.artifact.records;
                                    let mut word = 0_usize;
                                    for field_type in
                                        definition.fields.iter().map(|field| &field.ty)
                                    {
                                        if let Some(nested) =
                                            native_inline_record(field_type, records)
                                        {
                                            let words = native_record_words(nested, records)
                                                .unwrap_or(usize::MAX);
                                            let value = result_values
                                            .get(word..word.saturating_add(words))
                                            .and_then(|encoded| {
                                                decode_inline_native_record(encoded, nested, records)
                                            })
                                            .ok_or_else(|| {
                                                RuntimeError::new(
                                                    "R_NATIVE_RESULT",
                                                    "native record returned an invalid nested record",
                                                    f.code
                                                        .last()
                                                        .map(|instruction| instruction.span)
                                                        .unwrap_or_default(),
                                                )
                                            })?;
                                            word = word.saturating_add(words);
                                            fields.push(value);
                                            continue;
                                        }
                                        let Some(encoded) = result_values.get(word) else {
                                            unreachable!(
                                                "native result words are sized at compile time"
                                            )
                                        };
                                        word += 1;
                                        let field = match field_type {
                                            Type::List(_)
                                                if native_arena
                                                    .constant_origin(*encoded)
                                                    .is_some() =>
                                            {
                                                native_arena
                                                    .constant_origin(*encoded)
                                                    .cloned()
                                                    .unwrap_or(Value::Unit)
                                            }
                                            Type::Int => Value::Int(BigInt::from_i64(*encoded)),
                                            Type::Float64 => Value::Float64(
                                                Float64::new(f64::from_bits(*encoded as u64))
                                                    .unwrap(),
                                            ),
                                            Type::Bool => Value::Bool(*encoded != 0),
                                            Type::List(item) if **item == Type::Float64 => {
                                                let descriptor =
                                                    *encoded as usize as *const NativeFloatList;
                                                if descriptor.is_null() {
                                                    return Err(RuntimeError::new(
                                                    "R_NATIVE_RESULT",
                                                    "native record returned a null list descriptor",
                                                    f.code
                                                        .last()
                                                        .map(|instruction| instruction.span)
                                                        .unwrap_or_default(),
                                                ));
                                                }
                                                let list_key = descriptor as usize;
                                                let values: Shared<Vec<Float64>> = if let Some(
                                                    values,
                                                ) =
                                                    decoded_float_lists.get(&list_key)
                                                {
                                                    values.clone()
                                                } else {
                                                    let descriptor = unsafe { &*descriptor };
                                                    let values: Shared<Vec<Float64>> = if descriptor
                                                        .inline_storage
                                                    {
                                                        let encoded = unsafe {
                                                            std::slice::from_raw_parts(
                                                                descriptor.data,
                                                                descriptor.len,
                                                            )
                                                        };
                                                        Shared::new(
                                                            encoded
                                                                .iter()
                                                                .map(|bits| {
                                                                    Float64::new(f64::from_bits(
                                                                        *bits,
                                                                    ))
                                                                    .unwrap()
                                                                })
                                                                .collect(),
                                                        )
                                                    } else {
                                                        let Some(storage) = native_arena
                                                            .float_storage
                                                            .get_mut(descriptor.storage_id)
                                                        else {
                                                            return Err(RuntimeError::new(
                                                            "R_NATIVE_RESULT",
                                                            "native record returned an invalid list storage handle",
                                                            f.code
                                                                .last()
                                                                .map(|instruction| instruction.span)
                                                                .unwrap_or_default(),
                                                        ));
                                                        };
                                                        Shared::new(std::mem::take(storage))
                                                    };
                                                    decoded_float_lists
                                                        .insert(list_key, values.clone());
                                                    values
                                                };
                                                Value::Float64List(values)
                                            }
                                            Type::List(item) if **item == Type::Int => {
                                                let descriptor =
                                                    *encoded as usize as *const NativeIntList;
                                                if descriptor.is_null() {
                                                    return Err(RuntimeError::new(
                                                    "R_NATIVE_RESULT",
                                                    "native record returned a null integer-list descriptor",
                                                    f.code
                                                        .last()
                                                        .map(|instruction| instruction.span)
                                                        .unwrap_or_default(),
                                                ));
                                                }
                                                let list_key = descriptor as usize;
                                                let values: Shared<Vec<Value>> = if let Some(
                                                    values,
                                                ) =
                                                    decoded_int_lists.get(&list_key)
                                                {
                                                    values.clone()
                                                } else {
                                                    let descriptor = unsafe { &*descriptor };
                                                    let values: Shared<Vec<Value>> = if descriptor
                                                        .inline_storage
                                                    {
                                                        let encoded = unsafe {
                                                            std::slice::from_raw_parts(
                                                                descriptor.data,
                                                                descriptor.len,
                                                            )
                                                        };
                                                        Shared::new(
                                                            encoded
                                                                .iter()
                                                                .map(|value| {
                                                                    Value::Int(BigInt::from_i64(
                                                                        *value,
                                                                    ))
                                                                })
                                                                .collect(),
                                                        )
                                                    } else {
                                                        let Some(storage) = native_arena
                                                            .int_storage
                                                            .get_mut(descriptor.storage_id)
                                                        else {
                                                            return Err(RuntimeError::new(
                                                            "R_NATIVE_RESULT",
                                                            "native record returned an invalid integer-list storage handle",
                                                            f.code
                                                                .last()
                                                                .map(|instruction| instruction.span)
                                                                .unwrap_or_default(),
                                                        ));
                                                        };
                                                        Shared::new(
                                                            std::mem::take(storage)
                                                                .into_iter()
                                                                .map(|value| {
                                                                    Value::Int(BigInt::from_i64(
                                                                        value,
                                                                    ))
                                                                })
                                                                .collect(),
                                                        )
                                                    };
                                                    decoded_int_lists
                                                        .insert(list_key, values.clone());
                                                    values
                                                };
                                                Value::List(values)
                                            }
                                            Type::List(item) if **item == Type::Bool => {
                                                let descriptor =
                                                    *encoded as usize as *const NativeIntList;
                                                if descriptor.is_null() {
                                                    return Err(RuntimeError::new(
                                                    "R_NATIVE_RESULT",
                                                    "native record returned a null boolean-list descriptor",
                                                    f.code
                                                        .last()
                                                        .map(|instruction| instruction.span)
                                                        .unwrap_or_default(),
                                                ));
                                                }
                                                let list_key = descriptor as usize;
                                                let values: Shared<Vec<Value>> = if let Some(
                                                    values,
                                                ) =
                                                    decoded_bool_lists.get(&list_key)
                                                {
                                                    values.clone()
                                                } else {
                                                    let descriptor = unsafe { &*descriptor };
                                                    let values: Shared<Vec<Value>> = if descriptor
                                                        .inline_storage
                                                    {
                                                        let encoded = unsafe {
                                                            std::slice::from_raw_parts(
                                                                descriptor.data,
                                                                descriptor.len,
                                                            )
                                                        };
                                                        Shared::new(
                                                            encoded
                                                                .iter()
                                                                .map(|value| {
                                                                    Value::Bool(*value != 0)
                                                                })
                                                                .collect(),
                                                        )
                                                    } else {
                                                        let Some(storage) = native_arena
                                                            .int_storage
                                                            .get_mut(descriptor.storage_id)
                                                        else {
                                                            return Err(RuntimeError::new(
                                                            "R_NATIVE_RESULT",
                                                            "native record returned an invalid boolean-list storage handle",
                                                            f.code
                                                                .last()
                                                                .map(|instruction| instruction.span)
                                                                .unwrap_or_default(),
                                                        ));
                                                        };
                                                        Shared::new(
                                                            std::mem::take(storage)
                                                                .into_iter()
                                                                .map(|value| {
                                                                    Value::Bool(value != 0)
                                                                })
                                                                .collect(),
                                                        )
                                                    };
                                                    decoded_bool_lists
                                                        .insert(list_key, values.clone());
                                                    values
                                                };
                                                Value::List(values)
                                            }
                                            _ => unreachable!(
                                                "native result fields are checked at compile time"
                                            ),
                                        };
                                        fields.push(field);
                                    }
                                    Value::Record(name.as_str().into(), Shared::new(fields))
                                }
                                // A list the function was handed and returned as it was: the
                                // caller's own value, so its holders are counted as the
                                // interpreter's are.
                                Type::List(_)
                                    if native_args.len() == f.parameters.len()
                                        && !plan.has_record_parameter
                                        && !native_arena.entry_lists_changed
                                        && f.parameters.iter().zip(native_args).any(
                                            |(parameter, word)| {
                                                *parameter == f.result && *word == outcome.value
                                            },
                                        ) =>
                                {
                                    let position = f
                                        .parameters
                                        .iter()
                                        .zip(native_args)
                                        .position(|(parameter, word)| {
                                            *parameter == f.result && *word == outcome.value
                                        })
                                        .unwrap_or(0);
                                    args[position].clone()
                                }
                                Type::List(item)
                                    if matches!(
                                        **item,
                                        Type::Int
                                            | Type::Float64
                                            | Type::Bool
                                            | Type::Text
                                            | Type::Record(_)
                                    ) =>
                                {
                                    native_arena
                                        .take_list_result(outcome.value, item)
                                        .ok_or_else(|| {
                                            Self::native_result_error(
                                                "native function returned an invalid list handle",
                                                f.code
                                                    .last()
                                                    .map(|instruction| instruction.span)
                                                    .unwrap_or_default(),
                                            )
                                        })?
                                }
                                Type::List(item)
                                    if matches!(&**item, Type::List(row)
                                    if matches!(**row, Type::Int | Type::Float64 | Type::Bool | Type::Text))
                                        && native_arena.handle_list(outcome.value).is_some() =>
                                {
                                    let Type::List(row) = &**item else {
                                        unreachable!("the guard found a list of rows")
                                    };
                                    native_arena
                                        .rows_result(outcome.value, row, args)
                                        .ok_or_else(|| {
                                            Self::native_result_error(
                                                "native function returned an invalid list handle",
                                                f.code
                                                    .last()
                                                    .map(|instruction| instruction.span)
                                                    .unwrap_or_default(),
                                            )
                                        })?
                                }
                                _ => native_arena
                                    .materialize_native_typed(outcome.value, &f.result)
                                    .ok_or_else(|| {
                                        Self::native_result_error(
                                            "native function returned an invalid value handle",
                                            f.code
                                                .last()
                                                .map(|instruction| instruction.span)
                                                .unwrap_or_default(),
                                        )
                                    })?,
                            })
                        })();
                        native_arena.leave_rerun_entry(entered_before);
                        let value = match made {
                            Ok(value) => value,
                            // The limit has no room for the result beside machine code's
                            // form of it: the call is given up, and the interpreter runs it
                            // again from its start.
                            Err(_) if native_arena.handover_refused.take() != 0 => {
                                let mut outcome = outcome;
                                outcome.status = 1;
                                outcome.continuations.clear();
                                outcome.fault_function = index;
                                outcome.fault_ip = f.code.len().saturating_sub(1);
                                return self.native_failure(
                                    index,
                                    outcome,
                                    native_arena,
                                    call_site,
                                    budget,
                                );
                            }
                            Err(error) => return Err(error),
                        };
                        self.commit_native_output(native_arena)?;
                        return Ok(Some(FrameStart::Returned(value)));
                    }
                    _ => {
                        return self.native_failure(
                            index,
                            outcome,
                            native_arena,
                            call_site,
                            budget,
                        );
                    }
                }
            }
        }
        Ok(None)
    }

    /// One higher-order operation over a list: the allocation charge, the elements (batched
    /// through machine code when the target has it), and the result limits. The interpreter's
    /// instruction and machine code's `HigherOrder` helper both run exactly this.
    fn run_higher_order(
        &mut self,
        run: HigherOrderRun,
        budget: &Arc<Budget>,
    ) -> Result<Value, RuntimeError> {
        let HigherOrderRun {
            kind,
            target,
            captured,
            initial,
            list,
            depth,
            span,
        } = run;
        charge_allocation(
            budget.as_ref(),
            size_of::<Vec<Value>>().saturating_add(list.len().saturating_mul(size_of::<Value>())),
            span,
        )?;
        let call = |this: &mut Self, args: Vec<Value>| -> Result<Value, RuntimeError> {
            let args = match &captured {
                Some(values) => {
                    let mut with_captured = values.as_ref().clone();
                    with_captured.extend(args);
                    with_captured
                }
                None => args,
            };
            this.invoke_inner(target, args, depth + 1, budget.clone())
                .map_err(|mut error| {
                    error.trace.push(span);
                    error
                })
        };
        let wrong_type =
            |message: &str| RuntimeError::new("R_TYPE_INVALID", message.to_owned(), span);
        let batched = self.higher_order_batch(
            HigherOrderBatch {
                kind,
                target,
                captured: captured.as_ref().map(|values| values.as_ref().as_slice()),
                initial: initial.as_ref(),
                list: &list,
                depth,
                budget,
                span,
            },
            &call,
        )?;
        let result = if let Some(done) = batched {
            done
        } else {
            let items = list.into_values();
            match kind {
                HigherOrderKind::MapList => {
                    let mut mapped = Vec::with_capacity(items.len());
                    for item in items {
                        mapped.push(call(self, vec![item])?);
                    }
                    Value::from_list_items(mapped)
                }
                HigherOrderKind::TryMapList => {
                    // Each call is its own boundary: a fault in one item becomes that
                    // item's `Err(TaskError)` and the rest still run. Cancellation is not a
                    // fault and still stops the whole call.
                    let mut outcomes = Vec::with_capacity(items.len());
                    for (index, item) in items.into_iter().enumerate() {
                        match call(self, vec![item]) {
                            Ok(value) => outcomes.push(Value::ResultOk(Box::new(value))),
                            // Nor does a refusal of the data terms become a value.
                            Err(error)
                                if error.code == "R_CANCELLED"
                                    || error.code == "R_LABEL_DENIED" =>
                            {
                                return Err(error)
                            }
                            Err(mut error) => {
                                if let Some(labels) = self.labels.as_deref_mut() {
                                    labels.error_becomes_a_value(&mut error);
                                }
                                let mut trace = error.trace;
                                trace.push(span);
                                outcomes.push(Value::ResultErr(Box::new(Value::TaskError(
                                    Box::new(TaskErrorValue {
                                        index: BigInt::from_usize(index),
                                        code: error.code,
                                        message: error.message,
                                        trace,
                                    }),
                                ))));
                            }
                        }
                    }
                    Value::List(Shared::new(outcomes))
                }
                HigherOrderKind::FilterList => {
                    let mut kept = Vec::new();
                    for item in items {
                        match call(self, vec![item.clone()])? {
                            Value::Bool(true) => kept.push(item),
                            Value::Bool(false) => {}
                            _ => return Err(wrong_type("filter_list function must return Bool")),
                        }
                    }
                    Value::from_list_items(kept)
                }
                HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                    let any = kind == HigherOrderKind::AnyList;
                    let mut answer = !any;
                    for item in items {
                        match call(self, vec![item])? {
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
                        accumulator = call(self, vec![accumulator, item])?;
                    }
                    accumulator
                }
            }
        };

        if let Some(error) = value_limit_error(&result, &self.policy, span) {
            return Err(error);
        }
        Ok(result)
    }

    /// Runs a higher-order operation over a whole list by entering machine code once per
    /// element with raw words, reusing one arena and one set of buffers. `Ok(None)` means the
    /// operation does not qualify (no machine code for the target, or a type that is not a
    /// scalar) and nothing has run. Any element the fast call cannot finish (an argument that
    /// does not fit a word, a deoptimization, a fault) goes through the same code the per-element
    /// path uses, so its value, error and trace are the ones the VM gives.
    fn higher_order_batch(
        &mut self,
        op: HigherOrderBatch<'_>,
        call: HigherOrderCall<'_>,
    ) -> Result<Option<Value>, RuntimeError> {
        let HigherOrderBatch {
            kind,
            target,
            captured,
            initial,
            list,
            depth,
            budget,
            span,
        } = op;
        if list.len() == 0 {
            return Ok(None);
        }
        let captured = captured.unwrap_or(&[]);
        let fold = kind == HigherOrderKind::FoldList;
        if (matches!(list, HigherOrderList::Floats(_))
            && !self.is_float_element_target(target, captured.len() + usize::from(fold)))
            || (fold && initial.is_none())
        {
            return Ok(None);
        }
        let result_ok = |result: &Type, accumulator: Option<&Type>| match kind {
            HigherOrderKind::FilterList | HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                *result == Type::Bool
            }
            HigherOrderKind::FoldList => accumulator == Some(result),
            _ => is_scalar_type(result),
        };
        let Some((batch, mut entry)) = self.open_batch(
            target,
            captured,
            if fold { 2 } else { 1 },
            depth + 1,
            budget,
            &result_ok,
            true,
            false,
            BatchElement::Plain,
        ) else {
            return Ok(None);
        };
        let outcome = self.batch_loop(kind, &batch, initial, list, &mut entry, budget, span, call);
        release_native_entry(entry);
        outcome.map(Some)
    }

    /// The batch a higher-order operation over raw words runs in, or `None` when it does not
    /// qualify (a try_map, an empty list, no machine code for the target, a type that is not a
    /// scalar): nothing has run, and the operation goes the long way through values.
    fn open_raw_batch(
        &mut self,
        run: &RawRun<'_>,
        budget: &Arc<Budget>,
    ) -> Option<(BatchTarget, Box<NativeEntry>)> {
        let kind = run.kind;
        let fold = kind == HigherOrderKind::FoldList;
        if run.items.is_empty()
            // A try_map runs raw only over records read in place, where it is measured.
            || (kind == HigherOrderKind::TryMapList
                && !native_backend::native_value_record(&run.item_type, &self.artifact.records))
            || (fold && run.initial.is_none())
            // A result limit on integers could fail a record the elements keep: that is checked
            // on the values.
            || (matches!(run.item_type, Type::Record(_))
                && self.policy.vm_limits().max_integer_digits < 19)
        {
            return None;
        }
        let artifact = Arc::clone(&self.artifact);
        let result_ok = |result: &Type, accumulator: Option<&Type>| match kind {
            HigherOrderKind::FilterList | HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                *result == Type::Bool
            }
            HigherOrderKind::FoldList => accumulator == Some(result),
            // A map's function may make a record of scalars: its words are copied out after
            // each call (see `BatchTarget::result_record`).
            HigherOrderKind::MapList => {
                is_scalar_type(result)
                    || native_backend::native_scalar_record_index(result, &artifact.records)
                        .is_some()
            }
            _ => is_scalar_type(result),
        };
        self.open_batch(
            run.target,
            run.captured
                .as_ref()
                .map_or(&[], |values| values.as_slice()),
            if fold { 2 } else { 1 },
            run.depth + 1,
            budget,
            &result_ok,
            false,
            true,
            BatchElement::Plain,
        )
    }

    /// A higher-order operation over a list of words, in a batch from `open_raw_batch`: the
    /// allocation charge, the element calls with raw words, and the result limits, as
    /// `run_higher_order` does them, without making a value for any element. An element that
    /// leaves machine code, or a result past 64 bits, goes through the same code as
    /// `batch_step`, and the values so far carry on as values.
    fn run_higher_order_raw(
        &mut self,
        run: RawRun<'_>,
        batch: BatchTarget,
        mut entry: Box<NativeEntry>,
        budget: &Arc<Budget>,
    ) -> Result<RawDone, RuntimeError> {
        let outcome = self.raw_loop(&run, &batch, &mut entry, budget);
        batch.fuel.give_back();
        self.flush_batch_calls(&batch);
        release_native_entry(entry);
        outcome
    }

    /// The keys a key sort asks for, one call of `batch`'s target per record pointer in
    /// `run.items`, in order: the loop of `sort_by_int_key` and `sort_by` with a key function, with
    /// raw words in place of values. The sort's allocation has been charged by the caller.
    fn run_sort_keys_raw(
        &mut self,
        run: &RawRun<'_>,
        batch: BatchTarget,
        mut entry: Box<NativeEntry>,
        budget: &Arc<Budget>,
        int_key: bool,
    ) -> Result<Vec<SortKey>, RuntimeError> {
        let outcome = self.raw_sort_keys(run, &batch, &mut entry, budget, int_key);
        batch.fuel.give_back();
        self.flush_batch_calls(&batch);
        release_native_entry(entry);
        outcome
    }

    /// The order a comparator sort gives the records of `run.items` (borrowed handles), one call
    /// of `batch`'s target per comparison, made in the interpreter's order (`Op::SortBy`):
    /// insertion up to 32 items, a bottom-up merge beyond, with its bookkeeping charged first. The
    /// list's own allocation has been charged by the caller.
    fn run_comparator_sort_raw(
        &mut self,
        run: &RawRun<'_>,
        batch: BatchTarget,
        mut entry: Box<NativeEntry>,
        budget: &Arc<Budget>,
    ) -> Result<Vec<usize>, RuntimeError> {
        let outcome = self.raw_comparator_order(run, &batch, &mut entry, budget);
        batch.fuel.give_back();
        self.flush_batch_calls(&batch);
        release_native_entry(entry);
        outcome
    }

    fn raw_comparator_order(
        &mut self,
        run: &RawRun<'_>,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
    ) -> Result<Vec<usize>, RuntimeError> {
        let (target, depth, span) = (run.target, run.depth, run.span);
        let call = |this: &mut Self, args: Vec<Value>| -> Result<Value, RuntimeError> {
            let args = match &run.captured {
                Some(values) => {
                    let mut with_captured = values.as_ref().clone();
                    with_captured.extend(args);
                    with_captured
                }
                None => args,
            };
            this.invoke_inner(target, args, depth + 1, budget.clone())
                .map_err(|mut error| {
                    error.trace.push(span);
                    error
                })
        };
        Self::prepare_raw_words(batch, entry);
        let items = run.items;
        // Whether the comparator puts `left` before `right` (a negative answer), and with
        // `or_equal` also when it says they are equal.
        let mut answer = |this: &mut Self,
                          left: usize,
                          right: usize,
                          or_equal: bool|
         -> Result<bool, RuntimeError> {
            let slot = this.batch_step_words(
                batch,
                entry,
                budget,
                span,
                &call,
                Some(&Slot::Word(items[left])),
                items[right],
            )?;
            let (negative, zero) = match slot {
                Slot::Word(word) => (word < 0, word == 0),
                Slot::Big(Value::Int(ordering)) => (ordering.is_negative(), ordering.is_zero()),
                Slot::Big(_) => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "sort comparator must return Int",
                        span,
                    ));
                }
            };
            Ok(negative || (or_equal && zero))
        };
        let length = items.len();
        let mut order: Vec<usize> = (0..length).collect();
        if length <= 32 {
            for index in 1..length {
                let value = order[index];
                let mut position = index;
                while position > 0 {
                    if answer(self, value, order[position - 1], false)? {
                        order[position] = order[position - 1];
                        position -= 1;
                    } else {
                        break;
                    }
                }
                order[position] = value;
            }
            return Ok(order);
        }
        let index_storage = size_of::<Vec<usize>>()
            .saturating_mul(2)
            .saturating_add(size_of::<Vec<bool>>())
            .saturating_add(length.saturating_mul(size_of::<usize>()).saturating_mul(2))
            .saturating_add(length);
        charge_allocation(budget.as_ref(), index_storage, span)?;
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
                    if answer(self, order[left], order[right], true)? {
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
        Ok(order)
    }

    fn raw_sort_keys(
        &mut self,
        run: &RawRun<'_>,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        int_key: bool,
    ) -> Result<Vec<SortKey>, RuntimeError> {
        let (target, depth, span) = (run.target, run.depth, run.span);
        let call = |this: &mut Self, args: Vec<Value>| -> Result<Value, RuntimeError> {
            let args = match &run.captured {
                Some(values) => {
                    let mut with_captured = values.as_ref().clone();
                    with_captured.extend(args);
                    with_captured
                }
                None => args,
            };
            this.invoke_inner(target, args, depth + 1, budget.clone())
                .map_err(|mut error| {
                    error.trace.push(span);
                    error
                })
        };
        Self::prepare_raw_words(batch, entry);
        let mut keys = Vec::with_capacity(run.items.len());
        for item in run.items.iter() {
            keys.push(
                match self.batch_step_words(batch, entry, budget, span, &call, None, *item)? {
                    Slot::Word(word) if batch.result == Type::Float64 => {
                        SortKey::Float(f64::from_bits(word as u64))
                    }
                    Slot::Word(word) => SortKey::Int(BigInt::from_i64(word)),
                    Slot::Big(value) => SortKey::from_value(&value).ok_or_else(|| {
                        RuntimeError::new(
                            "R_TYPE_INVALID",
                            if int_key {
                                "sort_by_int_key key function must return Int"
                            } else {
                                "sort_by key function must return Text, Int or Float64"
                            },
                            span,
                        )
                    })?,
                },
            );
        }
        Ok(keys)
    }

    /// The error a single call raises when machine code leaves a record it cannot have made.
    #[cold]
    fn native_record_result_error(span: Span) -> RuntimeError {
        RuntimeError::new(
            "R_NATIVE_RESULT",
            "native record returned an invalid result",
            span,
        )
    }

    /// `raw_loop`'s fold whose accumulator is a record of scalars: the accumulator is kept as
    /// its words and passed as a pointer to them, and each call's record replaces them.
    #[allow(clippy::too_many_arguments)]
    fn raw_fold_record(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        items: &[i64],
        initial: &Value,
    ) -> Result<RawDone, RuntimeError> {
        let (record_index, words) = batch.result_record.expect("a fold that makes records");
        let artifact = Arc::clone(&self.artifact);
        let records = &artifact.records;
        let definition = &records[record_index];
        // The accumulator's words, or its value while it does not fit words (an Int past 64
        // bits came back through the interpreter).
        let mut held: Vec<i64> = Vec::with_capacity(words);
        let mut big: Option<Value> = None;
        if native_backend::encode_inline_native_record(initial, definition, records, &mut held)
            .is_none()
        {
            held.clear();
            big = Some(initial.clone());
        }
        // What machine code reads the accumulator through; `held` never grows past `words`, so
        // its words stay where the descriptor points.
        let mut descriptor = Box::new(NativeRecord {
            fields: held.as_ptr(),
            len: words,
        });
        for item in items.iter() {
            let accumulator = match &big {
                None => {
                    descriptor.fields = held.as_ptr();
                    Slot::Word(&*descriptor as *const NativeRecord as i64)
                }
                Some(value) => Slot::Big(value.clone()),
            };
            batch.made.borrow_mut().clear();
            match self.batch_step_words(
                batch,
                entry,
                budget,
                span,
                call,
                Some(&accumulator),
                *item,
            )? {
                Slot::Word(_) => {
                    held.clear();
                    held.extend_from_slice(&batch.made.borrow());
                    big = None;
                }
                Slot::Big(value) => {
                    held.clear();
                    if native_backend::encode_inline_native_record(
                        &value, definition, records, &mut held,
                    )
                    .is_some()
                    {
                        big = None;
                    } else {
                        held.clear();
                        big = Some(value);
                    }
                }
            }
        }
        batch.made.borrow_mut().clear();
        let value = match big {
            Some(value) => value,
            None => native_backend::decode_inline_native_record(&held, definition, records)
                .expect("a record's words decode as the record"),
        };
        match value_limit_error(&value, &self.policy, span) {
            Some(error) => Err(error),
            None => Ok(RawDone::Value(value)),
        }
    }

    /// `raw_loop`'s map whose function makes a record of scalars: each record's words are kept
    /// as they come out of its call, and the list is made of them at the end.
    fn raw_map_records(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        items: &[i64],
    ) -> Result<RawDone, RuntimeError> {
        let (record_index, words) = batch.result_record.expect("a map that makes records");
        let artifact = Arc::clone(&self.artifact);
        let records = &artifact.records;
        let definition = &records[record_index];
        let decode = |fields: &[i64]| {
            native_backend::decode_inline_native_record(fields, definition, records)
                .expect("a record's words decode as the record")
        };
        {
            let mut made = batch.made.borrow_mut();
            made.clear();
            made.reserve(items.len().saturating_mul(words));
        }
        // Set once a record does not fit words (an Int past 64 bits came back through the
        // interpreter): every record is a value from then on.
        let mut values: Option<Vec<Value>> = None;
        for item in items.iter() {
            let slot = self.batch_step_words(batch, entry, budget, span, call, None, *item)?;
            let mut made = batch.made.borrow_mut();
            match (slot, values.as_mut()) {
                (Slot::Word(_), None) => {}
                (Slot::Word(_), Some(values)) => {
                    let start = made.len() - words;
                    values.push(decode(&made[start..]));
                    made.truncate(start);
                }
                (Slot::Big(value), Some(values)) => values.push(value),
                (Slot::Big(value), None) => {
                    let before = made.len();
                    if native_backend::encode_inline_native_record(
                        &value, definition, records, &mut made,
                    )
                    .is_none()
                    {
                        made.truncate(before);
                        let mut all: Vec<Value> = if words == 0 {
                            (0..before).map(|_| decode(&[])).collect()
                        } else {
                            made.chunks(words).map(decode).collect()
                        };
                        made.clear();
                        all.push(value);
                        values = Some(all);
                    }
                }
            }
        }
        let fields = std::mem::take(&mut *batch.made.borrow_mut());
        let limits = self.policy.vm_limits();
        let values = match values {
            Some(values) => Some(values),
            None if items.len() > limits.max_collection_items => Some(if words == 0 {
                (0..items.len()).map(|_| decode(&[])).collect()
            } else {
                fields.chunks(words).map(decode).collect()
            }),
            None => None,
        };
        if let Some(values) = values {
            let result = Value::from_list_items(values);
            return match value_limit_error(&result, &self.policy, span) {
                Some(error) => Err(error),
                None => Ok(RawDone::Value(result)),
            };
        }
        Ok(RawDone::Records(MadeRecords {
            fields,
            count: items.len(),
            words,
            record_index,
        }))
    }

    fn raw_loop(
        &mut self,
        run: &RawRun<'_>,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
    ) -> Result<RawDone, RuntimeError> {
        let RawRun {
            kind,
            target,
            captured,
            initial,
            items,
            item_type,
            depth,
            span,
        } = run;
        let (kind, target, depth, span) = (*kind, *target, *depth, *span);
        charge_allocation(
            budget.as_ref(),
            size_of::<Vec<Value>>().saturating_add(items.len().saturating_mul(size_of::<Value>())),
            span,
        )?;
        let call = |this: &mut Self, args: Vec<Value>| -> Result<Value, RuntimeError> {
            let args = match captured {
                Some(values) => {
                    let mut with_captured = values.as_ref().clone();
                    with_captured.extend(args);
                    with_captured
                }
                None => args,
            };
            this.invoke_inner(target, args, depth + 1, budget.clone())
                .map_err(|mut error| {
                    error.trace.push(span);
                    error
                })
        };
        let wrong_type =
            |message: &str| RuntimeError::new("R_TYPE_INVALID", message.to_owned(), span);
        let as_bool = |slot: Slot, message: &str| match slot {
            Slot::Word(word) => Ok(word != 0),
            Slot::Big(_) => Err(wrong_type(message)),
        };
        let limits = self.policy.vm_limits();
        Self::prepare_raw_words(batch, entry);
        match kind {
            HigherOrderKind::MapList if batch.result_record.is_some() => {
                self.raw_map_records(batch, entry, budget, span, &call, items)
            }
            HigherOrderKind::MapList => {
                let mut words: Vec<i64> = Vec::with_capacity(items.len());
                let mut values: Option<Vec<Value>> = None;
                for item in items.iter() {
                    match self.batch_step_words(batch, entry, budget, span, &call, None, *item)? {
                        Slot::Word(word) => match values.as_mut() {
                            Some(values) => values.push(scalar_value(word, &batch.result)),
                            None => words.push(word),
                        },
                        Slot::Big(value) => values
                            .get_or_insert_with(|| {
                                words
                                    .drain(..)
                                    .map(|word| scalar_value(word, &batch.result))
                                    .collect()
                            })
                            .push(value),
                    }
                }
                match values {
                    Some(values) => {
                        let result = Value::from_list_items(values);
                        match value_limit_error(&result, &self.policy, span) {
                            Some(error) => Err(error),
                            None => Ok(RawDone::Value(result)),
                        }
                    }
                    None => raw_list_done(words, &batch.result, &limits, span),
                }
            }
            HigherOrderKind::TryMapList => {
                // Each call is its own boundary, as in `run_higher_order`: a fault in one item
                // becomes that item's `Err(TaskError)` and the rest still run. Cancellation is
                // not a fault and still stops the whole call.
                let mut outcomes = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    match self.batch_step_words(batch, entry, budget, span, &call, None, *item) {
                        Ok(Slot::Word(word)) => outcomes
                            .push(Value::ResultOk(Box::new(scalar_value(word, &batch.result)))),
                        Ok(Slot::Big(value)) => outcomes.push(Value::ResultOk(Box::new(value))),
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
                let result = Value::List(Shared::new(outcomes));
                match value_limit_error(&result, &self.policy, span) {
                    Some(error) => Err(error),
                    None => Ok(RawDone::Value(result)),
                }
            }
            HigherOrderKind::FilterList => {
                let mut kept: Vec<i64> = Vec::new();
                for item in items.iter() {
                    let keep =
                        self.batch_step_words(batch, entry, budget, span, &call, None, *item)?;
                    if as_bool(keep, "filter_list function must return Bool")? {
                        kept.push(*item);
                    }
                }
                raw_list_done(kept, item_type, &limits, span)
            }
            HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                let any = kind == HigherOrderKind::AnyList;
                let mut answer = !any;
                for item in items.iter() {
                    let flag =
                        self.batch_step_words(batch, entry, budget, span, &call, None, *item)?;
                    if as_bool(flag, "the function must return Bool")? == any {
                        answer = any;
                        break;
                    }
                }
                Ok(RawDone::Word(i64::from(answer)))
            }
            _ if batch.accumulator_record.is_some() && batch.result_record.is_some() => {
                let initial = initial.as_ref().expect("fold_list has an initial value");
                self.raw_fold_record(batch, entry, budget, span, &call, items, initial)
            }
            _ => {
                let initial = initial.as_ref().expect("fold_list has an initial value");
                let mut accumulator = Slot::of(initial.clone(), &batch.result);
                for item in items.iter() {
                    accumulator = self.batch_step_words(
                        batch,
                        entry,
                        budget,
                        span,
                        &call,
                        Some(&accumulator),
                        *item,
                    )?;
                }
                match accumulator {
                    Slot::Word(word) => {
                        match value_limit_error(
                            &scalar_value(word, &batch.result),
                            &self.policy,
                            span,
                        ) {
                            Some(error) => Err(error),
                            None => Ok(RawDone::Word(word)),
                        }
                    }
                    Slot::Big(value) => match value_limit_error(&value, &self.policy, span) {
                        Some(error) => Err(error),
                        None => Ok(RawDone::Value(value)),
                    },
                }
            }
        }
    }

    /// Whether the last parameter of `target` (after `before` others) is a Float64, which a
    /// packed Float64 list requires.
    fn is_float_element_target(&self, target: usize, before: usize) -> bool {
        self.artifact
            .functions
            .get(target)
            .and_then(|function| function.parameters.get(before))
            .is_some_and(|ty| *ty == Type::Float64)
    }

    /// The fixed part of a batch of calls to `target` (its captured values first, then `args`
    /// arguments) through machine code, and a pooled entry to run it in. `None` means the call
    /// does not qualify (no machine code for the target, a type that is not a scalar, a call
    /// depth the machine code would refuse), and nothing has run.
    #[allow(clippy::too_many_arguments)]
    fn open_batch(
        &mut self,
        target: usize,
        captured: &[Value],
        args: usize,
        call_depth: usize,
        budget: &Arc<Budget>,
        result_ok: &dyn Fn(&Type, Option<&Type>) -> bool,
        element_lists: bool,
        element_records: bool,
        extra: BatchElement,
    ) -> Option<(BatchTarget, Box<NativeEntry>)> {
        let native = self.native_code.clone()?;
        if !native.has_function(target) {
            return None;
        }
        let artifact = Arc::clone(&self.artifact);
        let function = artifact.functions.get(target)?;
        if function.parameters.len() != captured.len() + args {
            return None;
        }
        // A function that decides by who holds a list or array it was handed reads its `owned`
        // mark. Its captured lists and arrays are staged as not owned (the closure holds them,
        // as the interpreter finds); an element or accumulator list or array would carry a mark
        // the batch does not set per element, so such a function is called the way a single
        // call is.
        if native.owner_sensitive(target)
            && function.parameters[captured.len()..]
                .iter()
                .any(|ty| matches!(ty, Type::List(_) | Type::Array(_)))
        {
            return None;
        }
        let (captured_types, rest) = function.parameters.split_at(captured.len());
        let (accumulator, element) = if args == 2 {
            (Some(rest[0].clone()), rest[1].clone())
        } else {
            (None, rest[0].clone())
        };
        let element_list = element_lists
            .then(|| listed_item_type(&element))
            .flatten()
            .cloned();
        let element_record = if element_records {
            native_backend::native_scalar_record_index(&element, &artifact.records)
        } else {
            None
        };
        // A record held as a value is read in place from the list the caller holds; a
        // comparator's first argument is another such record.
        let element_view = element_records
            && (native_backend::native_value_record(&element, &artifact.records)
                || (extra == BatchElement::Text && element == Type::Text));
        // A row of Int, Float64 or Bool is passed as the descriptor the caller's list holds.
        let element_rows = extra == BatchElement::Rows
            && matches!(&element, Type::List(item) if matches!(**item, Type::Int | Type::Float64 | Type::Bool));
        // A record of scalars as the accumulator is passed as a pointer to its words.
        let accumulator_record = accumulator
            .as_ref()
            .filter(|_| element_records)
            .and_then(|ty| native_backend::native_scalar_record_index(ty, &artifact.records));
        if !result_ok(&function.result, accumulator.as_ref())
            || !(is_scalar_type(&element)
                || element_list.is_some()
                || element_record.is_some()
                || element_view
                || element_rows)
            || !accumulator.as_ref().is_none_or(|ty| {
                is_scalar_type(ty)
                    || ((element_view || element_rows) && *ty == element)
                    || accumulator_record.is_some()
            })
            || !captured_types.iter().all(captured_type_ok)
        {
            return None;
        }
        // A scalar is a word; a list, an array or a function value is held in the arena (see
        // `stage_captures`), and its word is made once the entry exists.
        let staged_captures = !captured_types.iter().all(is_scalar_type);
        let captured_words = if staged_captures {
            Vec::new()
        } else {
            captured
                .iter()
                .zip(captured_types)
                .map(|(value, ty)| scalar_word(value, ty))
                .collect::<Option<Vec<_>>>()?
        };
        if check_call_depth(&artifact, &self.policy.vm_limits(), target, call_depth).is_err() {
            return None;
        }
        let batch = BatchTarget {
            fuel: CarriedFuel::new(budget),
            outer: !budget.charges_measured(),
            calls: std::cell::Cell::new(0),
            effect_free: native.effect_free(target),
            native,
            index: target,
            call_depth,
            captured_words,
            staged_words: std::cell::RefCell::new(Vec::new()),
            captured_types: captured_types.to_vec(),
            staged_captures,
            degraded: std::cell::Cell::new(false),
            captured_values: captured.to_vec(),
            accumulator,
            element_list,
            element_record,
            element_view,
            view: std::cell::Cell::new((std::ptr::null(), 0)),
            element_rows,
            row_arena: std::cell::Cell::new(std::ptr::null()),
            result_record: native_backend::native_scalar_record_index(
                &function.result,
                &artifact.records,
            )
            .and_then(|index| {
                let words = native_backend::native_record_words(
                    artifact.records.get(index)?,
                    &artifact.records,
                )?;
                Some((index, words))
            }),
            made: std::cell::RefCell::new(Vec::new()),
            accumulator_record,
            element,
            result: function.result.clone(),
        };
        let mut entry = take_native_entry(
            Arc::as_ptr(budget),
            self.policy.max_collection_items,
            self.policy.output_limit_bytes,
            self.program_output_bytes(),
            budget.runtime_profile.clone(),
        );
        self.attach_entry(&mut entry, budget);
        if batch.staged_captures && !Self::stage_captures(&batch, &mut entry) {
            release_native_entry(entry);
            return None;
        }
        Some((batch, entry))
    }

    fn attach_entry(&mut self, entry: &mut NativeEntry, budget: &Arc<Budget>) {
        entry.arena.attach_runtime_context(
            self as *mut Instance,
            Arc::clone(&self.artifact),
            Arc::clone(&self.native_constants),
            budget.clone(),
            self.policy.vm_limits(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn batch_loop(
        &mut self,
        kind: HigherOrderKind,
        batch: &BatchTarget,
        initial: Option<&Value>,
        list: &HigherOrderList,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
    ) -> Result<Value, RuntimeError> {
        let count = list.len();
        let wrong_type =
            |message: &str| RuntimeError::new("R_TYPE_INVALID", message.to_owned(), span);
        match kind {
            HigherOrderKind::MapList => {
                let mut mapped = Vec::with_capacity(count);
                for index in 0..count {
                    let item = list.get(index);
                    mapped.push(self.batch_step(batch, entry, budget, span, call, None, &item)?);
                }
                Ok(Value::from_list_items(mapped))
            }
            HigherOrderKind::TryMapList => {
                let mut outcomes = Vec::with_capacity(count);
                for index in 0..count {
                    let item = list.get(index);
                    match self.batch_step(batch, entry, budget, span, call, None, &item) {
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
                Ok(Value::List(Shared::new(outcomes)))
            }
            HigherOrderKind::FilterList => {
                let mut kept = Vec::new();
                for index in 0..count {
                    let item = list.get(index);
                    match self.batch_step(batch, entry, budget, span, call, None, &item)? {
                        Value::Bool(true) => kept.push(item),
                        Value::Bool(false) => {}
                        _ => return Err(wrong_type("filter_list function must return Bool")),
                    }
                }
                Ok(Value::from_list_items(kept))
            }
            HigherOrderKind::AnyList | HigherOrderKind::AllList => {
                let any = kind == HigherOrderKind::AnyList;
                let mut answer = !any;
                for index in 0..count {
                    let item = list.get(index);
                    match self.batch_step(batch, entry, budget, span, call, None, &item)? {
                        Value::Bool(flag) => {
                            if flag == any {
                                answer = any;
                                break;
                            }
                        }
                        _ => return Err(wrong_type("the function must return Bool")),
                    }
                }
                Ok(Value::Bool(answer))
            }
            _ => {
                let mut accumulator = initial.expect("fold_list has an initial value").clone();
                for index in 0..count {
                    let item = list.get(index);
                    accumulator = self.batch_step(
                        batch,
                        entry,
                        budget,
                        span,
                        call,
                        Some(&accumulator),
                        &item,
                    )?;
                }
                Ok(accumulator)
            }
        }
    }

    /// One element: the compiled function called with raw words. The result and every error
    /// match what `invoke_inner` followed by the operation's span would give.
    #[allow(clippy::too_many_arguments)]
    fn batch_step(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Value>,
        item: &Value,
    ) -> Result<Value, RuntimeError> {
        if batch.staged_captures || batch.element_list.is_some() {
            return self.batch_step_held(batch, entry, budget, span, call, accumulator, item);
        }
        let general = |this: &mut Self| {
            let mut args = Vec::with_capacity(1 + usize::from(accumulator.is_some()));
            args.extend(accumulator.cloned());
            args.push(item.clone());
            call(this, args)
        };
        entry.words.clear();
        entry.words.extend_from_slice(&batch.captured_words);
        if let (Some(value), Some(ty)) = (accumulator, &batch.accumulator) {
            match scalar_word(value, ty) {
                Some(word) => entry.words.push(word),
                None => return general(self),
            }
        }
        match scalar_word(item, &batch.element) {
            Some(word) => entry.words.push(word),
            None => return general(self),
        }
        let vm_args = || {
            let mut args = batch.captured_values.clone();
            args.extend(accumulator.cloned());
            args.push(item.clone());
            args
        };
        let stepped =
            self.batch_invoke(batch, entry, budget, span, &general, &vm_args, false, None);
        self.flush_batch_calls(batch);
        match stepped? {
            Stepped::Word(word) => Ok(scalar_value(word, &batch.result)),
            Stepped::Value(value) => Ok(value),
        }
    }

    /// `batch_step` for a batch whose elements are lists, or whose target takes captured values held
    /// in the arena.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn batch_step_held(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Value>,
        item: &Value,
    ) -> Result<Value, RuntimeError> {
        let general = |this: &mut Self| {
            let mut args = Vec::with_capacity(1 + usize::from(accumulator.is_some()));
            args.extend(accumulator.cloned());
            args.push(item.clone());
            call(this, args)
        };
        if batch.staged_captures && !self.ensure_captures(batch, entry, budget, span)? {
            return general(self);
        }
        entry.words.clear();
        batch.extend_captured(&mut entry.words);
        if let (Some(value), Some(ty)) = (accumulator, &batch.accumulator) {
            match scalar_word(value, ty) {
                Some(word) => entry.words.push(word),
                None => return general(self),
            }
        }
        let mut staged = None;
        match &batch.element_list {
            Some(inner) => match entry.arena.stage_list_argument(item, inner) {
                Some((handle, list)) => {
                    entry.words.push(handle);
                    staged = Some(list);
                }
                None => return general(self),
            },
            None => match scalar_word(item, &batch.element) {
                Some(word) => entry.words.push(word),
                None => return general(self),
            },
        }
        let vm_args = || {
            let mut args = batch.captured_values.clone();
            args.extend(accumulator.cloned());
            args.push(item.clone());
            args
        };
        let stepped = self.batch_invoke(
            batch,
            entry,
            budget,
            span,
            &general,
            &vm_args,
            false,
            staged.as_ref(),
        );
        self.flush_batch_calls(batch);
        match stepped? {
            Stepped::Word(word) => Ok(scalar_value(word, &batch.result)),
            Stepped::Value(value) => Ok(value),
        }
    }

    fn flush_batch_calls(&self, batch: &BatchTarget) {
        let calls = batch.calls.replace(0);
        if calls > 0 {
            self.native_calls.fetch_add(calls, Ordering::Relaxed);
        }
    }

    /// Holds the captured values that are not scalars in the entry's arena, for every call of the
    /// batch, and makes their words. False when one has no encoding (nothing is left staged).
    fn stage_captures(batch: &BatchTarget, entry: &mut NativeEntry) -> bool {
        let mut words = Vec::with_capacity(batch.captured_values.len());
        for (value, ty) in batch.captured_values.iter().zip(&batch.captured_types) {
            let word = match scalar_word(value, ty) {
                Some(word) => word,
                None => match entry.arena.stage_capture(value, ty) {
                    Some(word) => word,
                    None => return false,
                },
            };
            words.push(word);
        }
        entry.arena.set_baseline();
        for (slot, word) in entry.words.iter_mut().zip(&words) {
            *slot = *word;
        }
        *batch.staged_words.borrow_mut() = words;
        true
    }

    /// Before a call: the captured values are in the arena as the call expects. A reset (a call
    /// that left something behind) or a reclamation of handles ends that, and they are put back
    /// here; false means they cannot be, and the call goes through the interpreter.
    fn ensure_captures(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<bool, RuntimeError> {
        if !batch.staged_captures {
            return Ok(true);
        }
        if batch.degraded.get() {
            return Ok(false);
        }
        if entry.arena.baseline_valid {
            return Ok(true);
        }
        let committed = self.commit_native_output(&mut entry.arena);
        entry.arena.reset();
        entry.arena.bind(
            Arc::as_ptr(budget),
            self.policy.max_collection_items,
            self.policy.output_limit_bytes,
            self.program_output_bytes(),
            budget.runtime_profile.clone(),
        );
        self.attach_entry(entry, budget);
        committed.map_err(|mut error| {
            error.trace.push(span);
            error
        })?;
        if Self::stage_captures(batch, entry) {
            Ok(true)
        } else {
            batch.degraded.set(true);
            Ok(false)
        }
    }

    /// The words a batch's calls start with: the captured values, then the accumulator (a fold's,
    /// filled in per call) and the item (the same).
    fn prepare_raw_words(batch: &BatchTarget, entry: &mut NativeEntry) {
        entry.words.clear();
        batch.extend_captured(&mut entry.words);
        if batch.accumulator.is_some() {
            entry.words.push(0);
        }
        entry.words.push(0);
    }

    /// One element whose argument words are raw: the accumulator (a fold's) and the item. An
    /// accumulator that is not a word (an Int past 64 bits) goes through the interpreter's call.
    /// The words were laid out by `prepare_raw_words`.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn batch_step_words(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Slot>,
        item: i64,
    ) -> Result<Slot, RuntimeError> {
        if batch.staged_captures {
            return self.batch_step_words_captured(
                batch,
                entry,
                budget,
                span,
                call,
                accumulator,
                item,
            );
        }
        self.batch_step_words_held(batch, entry, budget, span, call, accumulator, item)
    }

    /// `batch_step_words` for a batch whose target takes captured values that are held in the arena:
    /// they are put back first if a reset or a reclamation took them.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn batch_step_words_captured(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Slot>,
        item: i64,
    ) -> Result<Slot, RuntimeError> {
        if !self.ensure_captures(batch, entry, budget, span)? {
            let handed = batch.fuel.take();
            return self.batch_step_words_slow(
                batch,
                entry,
                budget,
                span,
                call,
                accumulator,
                item,
                handed,
                None,
            );
        }
        self.batch_step_words_held(batch, entry, budget, span, call, accumulator, item)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn batch_step_words_held(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Slot>,
        item: i64,
    ) -> Result<Slot, RuntimeError> {
        let length = entry.words.len();
        match accumulator {
            Some(Slot::Word(word)) => entry.words[length - 2] = *word,
            Some(Slot::Big(_)) => {
                return self.batch_step_big(batch, budget, call, accumulator, item);
            }
            None => {}
        }
        entry.words[length - 1] = item;
        if !batch.effect_free {
            entry.arena.initial_output_bytes = self.program_output_bytes();
        }
        let handed = batch.fuel.take();
        let NativeEntry {
            arena,
            scratch,
            words,
            ..
        } = &mut *entry;
        let raw = batch.native.invoke_raw(
            batch.outer,
            batch.index,
            words,
            Arc::as_ptr(budget) as *const std::ffi::c_void,
            batch.call_depth,
            self.policy.call_depth_limit,
            arena,
            scratch,
            native_backend::RawFuel {
                handed,
                keep_unused: true,
            },
        );
        if let Some(raw) = raw {
            if raw.status == 0
                && match (batch.effect_free, batch.staged_captures) {
                    (true, false) => {
                        arena.is_pristine_after_effect_free_call()
                            || arena.settle_effect_free_charges(false)
                    }
                    (true, true) => {
                        arena.is_pristine_over_baseline_after_effect_free_call()
                            || arena.settle_effect_free_charges(true)
                    }
                    (false, false) => arena.is_pristine(),
                    (false, true) => arena.is_pristine_over_baseline(),
                }
            {
                batch.fuel.amount.set(raw.unused_fuel);
                batch.calls.set(batch.calls.get() + raw.calls);
                // A record of scalars comes back as its words, which the next call overwrites:
                // they are kept now (see `BatchTarget::result_record`).
                if let Some((_, record_words)) = batch.result_record {
                    let kept = batch
                        .native
                        .result_words(batch.index, scratch)
                        .filter(|words| words.len() == record_words)
                        .map(|words| batch.made.borrow_mut().extend_from_slice(words));
                    if kept.is_none() {
                        return Err(Self::native_record_result_error(span));
                    }
                }
                return Ok(Slot::Word(raw.value));
            }
        }
        self.batch_step_words_slow(
            batch,
            entry,
            budget,
            span,
            call,
            accumulator,
            item,
            handed,
            raw,
        )
    }

    /// A fold step whose accumulator does not fit a word.
    #[cold]
    fn batch_step_big(
        &mut self,
        batch: &BatchTarget,
        budget: &Arc<Budget>,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Slot>,
        item: i64,
    ) -> Result<Slot, RuntimeError> {
        let _ = budget;
        batch.fuel.give_back();
        let artifact = Arc::clone(&self.artifact);
        let mut args = Vec::with_capacity(2);
        args.extend(Self::slot_value(&artifact.records, batch, accumulator));
        args.push(batch.item_value(&artifact.records, item));
        call(self, args).map(|value| Slot::of(value, &batch.result))
    }

    fn slot_value(
        records: &[guion_model::RecordDefinition],
        batch: &BatchTarget,
        slot: Option<&Slot>,
    ) -> Option<Value> {
        slot.map(|slot| match (slot, &batch.accumulator) {
            (Slot::Word(word), Some(ty)) => batch.carried_value(records, *word, ty),
            (Slot::Word(word), None) => scalar_value(*word, &batch.result),
            (Slot::Big(value), _) => value.clone(),
        })
    }

    /// An element whose call did not simply return a word: it left machine code, faulted, or
    /// left something in the arena. `raw` is what the call returned, if it ran.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn batch_step_words_slow(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        call: HigherOrderCall<'_>,
        accumulator: Option<&Slot>,
        item: i64,
        handed: u64,
        raw: Option<native_backend::RawOutcome>,
    ) -> Result<Slot, RuntimeError> {
        let artifact = Arc::clone(&self.artifact);
        let general = |this: &mut Self| {
            let mut args = Vec::with_capacity(2);
            args.extend(Self::slot_value(&artifact.records, batch, accumulator));
            args.push(batch.item_value(&artifact.records, item));
            call(this, args)
        };
        let vm_args = || {
            let mut args = batch.captured_values.clone();
            args.extend(Self::slot_value(&artifact.records, batch, accumulator));
            args.push(batch.item_value(&artifact.records, item));
            args
        };
        let stepped = match raw {
            None => {
                if handed > 0 {
                    budget.refund(handed);
                }
                general(self).map(Stepped::Value)
            }
            Some(raw) => {
                self.batch_settle(batch, entry, budget, span, &general, &vm_args, true, raw)
            }
        }?;
        Ok(match stepped {
            Stepped::Word(word) => Slot::Word(word),
            Stepped::Value(value) => Slot::of(value, &batch.result),
        })
    }

    /// The call itself, with the argument words already in `entry.words`. `general` is the
    /// interpreter's call for the same arguments; `vm_args` the full argument list (captured
    /// values first) for resuming the function in the interpreter.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn batch_invoke(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        general: &dyn Fn(&mut Self) -> Result<Value, RuntimeError>,
        vm_args: &dyn Fn() -> Vec<Value>,
        carry_fuel: bool,
        staged: Option<&native_arena::StagedList>,
    ) -> Result<Stepped, RuntimeError> {
        // An earlier element that fell back to the interpreter may have printed since the arena
        // was bound; native `print` checks the output limit against this base.
        if !batch.effect_free {
            entry.arena.initial_output_bytes = self.program_output_bytes();
        }
        let NativeEntry {
            arena,
            scratch,
            words,
            ..
        } = &mut *entry;
        let depth_limit = self.policy.call_depth_limit;
        let handed = batch.fuel.take();
        let Some(raw) = batch.native.invoke_raw(
            batch.outer,
            batch.index,
            words,
            Arc::as_ptr(budget) as *const std::ffi::c_void,
            batch.call_depth,
            depth_limit,
            arena,
            scratch,
            native_backend::RawFuel {
                handed,
                keep_unused: carry_fuel,
            },
        ) else {
            if handed > 0 {
                budget.refund(handed);
            }
            if let Some(list) = staged {
                arena.unstage_list_argument(list);
            }
            return general(self).map(Stepped::Value);
        };
        // A call that finished left the list it was given in the arena; one that did not keeps it
        // for the outcome, and the arena's reset takes it.
        if raw.status == 0 {
            if let Some(list) = staged {
                arena.unstage_list_argument(list);
            }
        }
        self.batch_settle(
            batch, entry, budget, span, general, vm_args, carry_fuel, raw,
        )
    }

    /// What follows a raw call that has returned: its result, or the outcome of a call that did
    /// not finish in machine code.
    #[allow(clippy::too_many_arguments)]
    fn batch_settle(
        &mut self,
        batch: &BatchTarget,
        entry: &mut NativeEntry,
        budget: &Arc<Budget>,
        span: Span,
        general: &dyn Fn(&mut Self) -> Result<Value, RuntimeError>,
        vm_args: &dyn Fn() -> Vec<Value>,
        carry_fuel: bool,
        raw: native_backend::RawOutcome,
    ) -> Result<Stepped, RuntimeError> {
        let NativeEntry { arena, scratch, .. } = &mut *entry;
        batch.calls.set(batch.calls.get() + raw.calls);
        let push_span = |mut error: RuntimeError| {
            error.trace.push(span);
            error
        };
        if raw.status == 0 {
            if carry_fuel {
                batch.fuel.amount.set(raw.unused_fuel);
            }
            // A record the call returned is read before the arena that holds it is reset.
            let record = match batch.result_record {
                Some((index, _)) => {
                    let records = &self.artifact.records;
                    Some(
                        batch
                            .native
                            .result_words(batch.index, scratch)
                            .and_then(|words| {
                                native_backend::decode_inline_native_record(
                                    words,
                                    &records[index],
                                    records,
                                )
                            })
                            .ok_or_else(|| Self::native_record_result_error(span))?,
                    )
                }
                None => None,
            };
            if !(if batch.staged_captures {
                arena.is_pristine_over_baseline()
            } else {
                arena.is_pristine()
            }) {
                let committed = self.commit_native_output(arena);
                arena.reset();
                arena.bind(
                    Arc::as_ptr(budget),
                    self.policy.max_collection_items,
                    self.policy.output_limit_bytes,
                    self.program_output_bytes(),
                    budget.runtime_profile.clone(),
                );
                self.attach_entry(entry, budget);
                committed.map_err(push_span)?;
            }
            return Ok(match record {
                Some(record) => Stepped::Value(record),
                None => Stepped::Word(raw.value),
            });
        }
        // Whatever was left goes back before the budget is drawn on again.
        if carry_fuel && raw.unused_fuel > 0 {
            budget.refund(raw.unused_fuel);
        }
        Self::note_refused_growth(&raw, arena, budget, batch.outer);
        let Some(outcome) = batch.native.outcome(raw, batch.call_depth, arena, scratch) else {
            return general(self).map(Stepped::Value);
        };
        Self::forget_refusals(arena);
        if outcome.status >= 2 || arena.host_error.is_some() {
            if let Err(error) = self.commit_native_output(arena) {
                return Err(push_span(error));
            }
        }
        let failure = self.native_failure(batch.index, outcome, arena, None, budget);
        arena.reset();
        arena.bind(
            Arc::as_ptr(budget),
            self.policy.max_collection_items,
            self.policy.output_limit_bytes,
            self.program_output_bytes(),
            budget.runtime_profile.clone(),
        );
        self.attach_entry(entry, budget);
        let frame = match failure {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                let artifact = Arc::clone(&self.artifact);
                FrameStart::Vm(new_vm_frame(
                    &artifact,
                    batch.index,
                    vm_args(),
                    batch.call_depth,
                    None,
                ))
            }
            Err(error) => return Err(push_span(error)),
        };
        match frame {
            FrameStart::Returned(value) => Ok(Stepped::Value(value)),
            FrameStart::Vm(frame) => self
                .run_guest_frames(frame, budget.clone())
                .map(Stepped::Value)
                .map_err(push_span),
            FrameStart::VmFrames(frames) => self
                .run_guest_frame_stack(frames, budget.clone())
                .map(Stepped::Value)
                .map_err(push_span),
        }
    }

    /// After a raw call that gave up: a charge the limit refused is why (see
    /// `forget_refusals`), and its bytes are kept for that. One refused inside a call
    /// made from machine code is forgotten: the interpreter runs that call again and meets
    /// the limit. Nothing is charged between the call's return and this.
    fn note_refused_growth(
        raw: &native_backend::RawOutcome,
        native_arena: &mut NativeListArena,
        budget: &Budget,
        outer: bool,
    ) {
        if raw.status == 1 {
            let refused = budget.take_refused_bytes();
            native_arena.refused_growth = if outer { refused } else { 0 };
        }
    }

    /// The error for a result of machine code that could not be made the interpreter's value.
    /// Where the limit had no room for it (`handover_fits`) the caller gives the call up
    /// instead.
    fn native_result_error(message: &str, span: Span) -> RuntimeError {
        RuntimeError::new("R_NATIVE_RESULT", message, span)
    }

    /// A charge or a handover that the memory limit refused machine code is no error of the
    /// program's: machine code gave the call up, what it held is freed, and the interpreter
    /// runs the call (again from its start, or on from the frames machine code handed it) and
    /// meets the limit itself where the program does not fit. Machine code holds values in
    /// its own form too, so what it is refused the interpreter may still finish.
    fn forget_refusals(native_arena: &mut NativeListArena) {
        native_arena.refused_growth = 0;
        native_arena.handover_refused.set(0);
    }

    /// What follows a native call that did not return a value: a deoptimization (the VM resumes
    /// from the captured frames or runs the function again from its start) or a fault. `Ok(None)`
    /// means the caller runs the function in the VM from its first instruction.
    fn native_failure(
        &mut self,
        index: usize,
        mut outcome: NativeOutcome,
        native_arena: &mut NativeListArena,
        call_site: Option<Span>,
        budget: &Arc<Budget>,
    ) -> Result<Option<FrameStart>, RuntimeError> {
        let artifact = Arc::clone(&self.artifact);
        let f = &artifact.functions[index];
        let fault_frame = artifact.functions.get(outcome.fault_function).unwrap_or(f);
        match outcome.status {
            1 => {
                if let Some(mut error) = native_arena.host_error.take() {
                    // The error holds the trace up to the instruction that raised it; the
                    // machine-code functions above that one are in the call trace,
                    // innermost last.
                    for (function_index, instruction_index) in outcome.trace.iter().rev() {
                        if let Some(span) = self
                            .artifact
                            .functions
                            .get(*function_index)
                            .and_then(|function| function.code.get(*instruction_index))
                            .map(|instruction| instruction.span)
                        {
                            error.trace.push(span);
                        }
                    }
                    return Err(error);
                }
                if std::mem::take(&mut native_arena.decline_persists) {
                    // A helper declined for a reason that holds on every call. Later calls into
                    // this function and the one holding the instruction start in the VM.
                    let wanted = artifact.functions.len();
                    self.native_declined.resize(wanted, false);
                    for declined in [index, outcome.fault_function] {
                        if let Some(slot) = self.native_declined.get_mut(declined) {
                            *slot = true;
                        }
                    }
                }
                self.native_deoptimizations.fetch_add(1, Ordering::Relaxed);
                *self
                    .native_deoptimization_sites
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .entry((outcome.fault_function, outcome.fault_ip))
                    .or_default() += 1;
                if !outcome.continuations.is_empty() {
                    self.commit_native_output(native_arena)?;
                    if let Some(deepest) = outcome.continuations.last_mut() {
                        deepest.call_site = call_site;
                    }
                    let frames = outcome
                        .continuations
                        .into_iter()
                        .rev()
                        .map(|frame| VmFrame {
                            function_index: frame.function_index,
                            depth: frame.depth,
                            call_site: frame.call_site,
                            locals: frame.locals,
                            stack: frame.stack,
                            ip: frame.ip,
                            labels: None,
                        })
                        .collect();
                    return Ok(Some(FrameStart::VmFrames(frames)));
                }
                // The VM runs the function again from its start. Whatever native code
                // already wrote while it ran (see `NativeListArena::flush_if_due`) is not
                // written a second time.
                self.replay_skip_stdout.expect(
                    &native_arena.flushed_stdout_text,
                    native_arena.flushed_stdout,
                );
                self.replay_skip_stderr.expect(
                    &native_arena.flushed_stderr_text,
                    native_arena.flushed_stderr,
                );
                budget.refund(outcome.steps);
                budget.refund_allocation(outcome.allocations);
            }
            2 => {
                let span = fault_frame
                    .code
                    .get(outcome.fault_ip)
                    .map(|i| i.span)
                    .unwrap_or_default();
                return Err(native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    "R_DIV_ZERO",
                    // The interpreter words a Float64 division differently from an Int one.
                    if matches!(
                        fault_frame.code.get(outcome.fault_ip).map(|i| &i.op),
                        Some(Op::Divide)
                    ) {
                        "division by zero"
                    } else {
                        "integer division by zero"
                    },
                    span,
                ));
            }
            3 => {
                let span = fault_frame
                    .code
                    .get(outcome.fault_ip)
                    .map(|i| i.span)
                    .unwrap_or_default();
                let step_error = guion_vm_core::step_limit_error(budget, span);
                let mut error = native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    step_error.code,
                    step_error.message,
                    span,
                );
                error.step_usage = step_error.step_usage;
                return Err(error);
            }
            4 => {
                let span = fault_frame
                    .code
                    .get(outcome.fault_ip)
                    .map(|i| i.span)
                    .unwrap_or_default();
                return Err(native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    "R_FLOAT_NONFINITE",
                    "Float64 operation produced a non-finite value",
                    span,
                ));
            }
            5 => {
                let span = fault_frame.code.first().map(|i| i.span).unwrap_or_default();
                return Err(native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    "R_CALL_DEPTH",
                    format!("call depth exceeds {}", self.policy.call_depth_limit),
                    span,
                ));
            }
            6 => {
                let span = fault_frame
                    .code
                    .get(outcome.fault_ip)
                    .map(|i| i.span)
                    .unwrap_or_default();
                return Err(native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    "R_CANCELLED",
                    "invocation was cancelled",
                    span,
                ));
            }
            7 => {
                let span = fault_frame
                    .code
                    .get(outcome.fault_ip)
                    .map(|i| i.span)
                    .unwrap_or_default();
                return Err(native_runtime_error(
                    &self.artifact,
                    &outcome.trace,
                    "R_MATH_DOMAIN",
                    "sqrt requires a non-negative value",
                    span,
                ));
            }
            _ => {
                return Err(RuntimeError::new(
                    "R_NATIVE_INVALID",
                    "native function returned an invalid status",
                    f.code.first().map(|i| i.span).unwrap_or_default(),
                ));
            }
        }
        Ok(None)
    }

    fn run_guest_frames(
        &mut self,
        initial: VmFrame,
        budget: Arc<Budget>,
    ) -> Result<Value, RuntimeError> {
        guion_vm_core::run_frames(self, initial, budget)
    }

    fn run_guest_frame_stack(
        &mut self,
        frames: Vec<VmFrame>,
        budget: Arc<Budget>,
    ) -> Result<Value, RuntimeError> {
        guion_vm_core::run_frames_with_stack(self, frames, budget)
    }

    fn call_python(
        &mut self,
        target: usize,
        args: &[Value],
        kwargs: &[(String, Value)],
        budget: &Budget,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        #[cfg(not(feature = "python-interop"))]
        {
            let _ = (target, args, kwargs, budget);
            Err(RuntimeError::new(
                "R_PYTHON_UNAVAILABLE",
                "this external call requires the optional `python-interop` feature",
                span,
            ))
        }
        #[cfg(feature = "python-interop")]
        {
            let external = self
                .artifact
                .externals
                .get(target)
                .cloned()
                .ok_or_else(|| {
                    RuntimeError::new(
                        "R_ARTIFACT_INVALID",
                        "Python call references a missing declaration",
                        span,
                    )
                })?;
            let interpreter = self.policy.python_interpreter.clone().ok_or_else(|| {
            RuntimeError::new(
                "R_PYTHON_UNCONFIGURED",
                "this project declares a Python call; configure an explicit interpreter or install the managed bridge",
                span,
            )
        })?;
            if self.python_bridge.is_none() {
                let project_root = self
                    .policy
                    .file_root
                    .as_deref()
                    .unwrap_or_else(|| std::path::Path::new("."));
                let working_directory = self
                    .policy
                    .additional_file_roots
                    .last()
                    .map(std::path::PathBuf::as_path)
                    .unwrap_or(project_root);
                self.python_bridge = Some(
                    python_bridge::PythonBridge::launch_with_project_root(
                        &interpreter,
                        project_root,
                        working_directory,
                        self.policy.python_timeout,
                    )
                    .map_err(|error| RuntimeError::new(error.code, error.message, span))?,
                );
            }
            let effect = self.begin_effect(
                EffectKind::PythonCall,
                format!("{}:{}", external.module, external.callable),
            );
            let call = self.python_bridge.as_mut().unwrap().call_until(
                &external.module,
                &external.callable,
                args,
                kwargs,
                &external.result,
                &budget.cancellation,
                self.policy.deadline,
            );
            self.finish_effect(
                effect,
                match &call {
                    Ok(_) => EffectOutcome::Returned,
                    Err(error) if error.code == "R_CANCELLED" => EffectOutcome::Interrupted,
                    Err(_) => EffectOutcome::ReturnedError,
                },
            );
            if let Some(bridge) = &self.python_bridge {
                let observation = bridge.native_image_observation().to_owned();
                let images = bridge.native_images().to_vec();
                self.record_python_native_images(&observation, &images);
            }
            match call {
                Ok(result) => {
                    charge_allocation(
                        budget,
                        input_value_allocation(&result.value)
                            .saturating_add(result.stdout.len())
                            .saturating_add(result.stderr.len()),
                        span,
                    )?;
                    if self.stdout_bytes().saturating_add(result.stdout.len())
                        > self.policy.output_limit_bytes
                    {
                        return Err(RuntimeError::new(
                            "R_OUTPUT_LIMIT",
                            "Python output exceeds the configured limit",
                            span,
                        ));
                    }
                    self.append_stdout(&result.stdout)?;
                    if self.host_stderr.len().saturating_add(result.stderr.len())
                        > self.policy.output_limit_bytes
                    {
                        return Err(RuntimeError::new(
                            "R_OUTPUT_LIMIT",
                            "Python stderr exceeds the configured limit",
                            span,
                        ));
                    }
                    self.host_stderr.push_str(&result.stderr);
                    if let Some(error) =
                        value_limit_error_at_boundary(&result.value, &self.policy, span)
                    {
                        return Err(error);
                    }
                    Ok(result.value)
                }
                Err(error) => {
                    if self.stdout_bytes().saturating_add(error.stdout.len())
                        <= self.policy.output_limit_bytes
                    {
                        let _ = self.append_stdout(&error.stdout);
                    }
                    if self.host_stderr.len().saturating_add(error.stderr.len())
                        <= self.policy.output_limit_bytes
                    {
                        self.host_stderr.push_str(&error.stderr);
                    }
                    let detail = error
                        .python_type
                        .map(|kind| format!("Python {kind}: "))
                        .unwrap_or_default();
                    let trace = error
                        .traceback
                        .map(|trace| format!("\n{trace}"))
                        .unwrap_or_default();
                    Err(RuntimeError::new(
                        error.code,
                        format!("{detail}{}{trace}", error.message),
                        span,
                    ))
                }
            }
        }
    }

    /// Whether the worker of a parallel call (or anything it can call) can do something outside
    /// the program. Such an item cannot be run again, so it is never given less than the call may
    /// use and is judged against what the items before it left when it is done.
    fn parallel_effectful(
        &mut self,
        function: usize,
        captured: Option<&Shared<Vec<Value>>>,
        values: &[Value],
    ) -> bool {
        let mut roots = vec![function];
        if let Some(captured) = captured {
            captured
                .iter()
                .for_each(|value| collect_function_values(value, &mut roots));
        }
        for value in values {
            collect_function_values(value, &mut roots);
        }
        if roots.len() == 1 {
            if let Some(known) = self.parallel_effects.get(&function) {
                return *known;
            }
        }
        let effectful = reaches_outside_effect(&self.artifact, &roots);
        if roots.len() == 1 {
            self.parallel_effects.insert(function, effectful);
        }
        effectful
    }

    fn parallel_map(
        &mut self,
        function: usize,
        values: Vec<Value>,
        run: ParallelRun,
        depth: usize,
        budget: Arc<Budget>,
        span: Span,
    ) -> Result<ParallelOutcome, RuntimeError> {
        let ParallelRun {
            limit,
            try_limits,
            captured,
        } = run;
        let held = captured.as_ref().map_or(0, |values| values.len());
        let try_mode = try_limits.is_some();
        if captured
            .as_ref()
            .is_some_and(|values| values.iter().any(value_cannot_cross_threads))
        {
            return Err(RuntimeError::new(
                "R_FN_CLOSURE",
                "a parallel worker cannot capture a native resource, task or channel; it cannot be sent to a worker thread",
                span,
            ));
        }
        if values.len() > self.policy.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "parallel input exceeds the configured item limit",
                span,
            ));
        }
        if values.is_empty() {
            return Ok(if try_mode {
                ParallelOutcome::Items(Vec::new())
            } else {
                ParallelOutcome::Whole(Ok(Vec::new()))
            });
        }
        if function >= self.artifact.functions.len() {
            return Err(RuntimeError::new(
                "R_ARTIFACT_INVALID",
                "parallel_map references a missing function",
                span,
            ));
        }
        let expected = self.artifact.functions[function]
            .parameters
            .get(held)
            .ok_or_else(|| {
                RuntimeError::new(
                    "R_ARTIFACT_INVALID",
                    "parallel worker must accept one argument",
                    span,
                )
            })?;
        if self.artifact.functions[function].parameters.len() != 1 + held
            || values
                .iter()
                .any(|value| !value_matches(value, expected, &self.artifact.records))
        {
            return Err(RuntimeError::new(
                "R_CALL_TYPE",
                "parallel_map input does not match worker parameter type",
                span,
            ));
        }
        let worker_count = limit.min(values.len());
        let worker_input_copies = values
            .iter()
            .map(cloned_value_allocation)
            .fold(0usize, usize::saturating_add);
        charge_allocation(budget.as_ref(), worker_input_copies, span)?;
        charge_allocation(
            budget.as_ref(),
            size_of::<Vec<Value>>()
                .saturating_add(values.len().saturating_mul(size_of::<Value>()))
                .saturating_add(
                    values
                        .len()
                        .saturating_mul(size_of::<Option<(Result<Value, RuntimeError>, String)>>()),
                ),
            span,
        )?;
        // Workers read the inputs and the artifact's constants, so their reference counts
        // must be atomic before any worker starts.
        values.share_across_threads();
        if let Some(captured) = &captured {
            captured.share_across_threads();
        }
        self.artifact.share_across_threads();
        self.registers.share_across_threads();
        budget.allocation.drop_kept();
        let started_alloc = budget.allocation.remaining();
        // Inside another parallel item (or a task) the call may use everything that is left; at
        // the top it leaves a quarter for the caller to handle what comes back.
        let nested = budget.local_cancellation.is_some();
        let (floor, step_allowance) = if nested {
            budget.allocation.note_nested();
            (budget.allocation_floor, budget.reserve(u64::MAX))
        } else {
            (
                budget.parallel_allocation_floor(),
                budget.reserve_parallel(),
            )
        };
        // One worker runs the items in order against exactly what is left, which is the
        // sequential run itself. With more, each item runs against everything the call may use,
        // and the parent commits them in index order afterwards (see `Admission`).
        let exact = worker_count == 1 || self.tape.is_some();
        let worker_count = if exact { 1 } else { worker_count };
        let next = Arc::new(AtomicUsize::new(worker_count));
        // The lowest item index known to have failed. Items above it are discarded, so they
        // stop; an item below it never does, whatever its siblings are doing.
        let failed_at = Arc::new(AtomicUsize::new(usize::MAX));
        let running: Arc<Vec<AtomicUsize>> = Arc::new(
            (0..worker_count)
                .map(|_| AtomicUsize::new(usize::MAX))
                .collect(),
        );
        let flags: Arc<Vec<Arc<AtomicBool>>> = Arc::new(
            (0..worker_count)
                .map(|_| Arc::new(AtomicBool::new(false)))
                .collect(),
        );
        // Deadlines run on a monotonic clock the program cannot read, so they need no clock grant.
        let started_at = std::time::Instant::now();
        let each_limit = try_limits
            .filter(|limits| limits.each_ms > 0)
            .map(|limits| Duration::from_millis(limits.each_ms));
        let all_deadline = try_limits
            .filter(|limits| limits.all_ms > 0)
            .map(|limits| started_at + Duration::from_millis(limits.all_ms));
        // Workers keep their output for the parent to merge, in order.
        let mut policy = self.policy.clone();
        policy.streaming_output = false;
        let call_number = self.parallel_calls;
        self.parallel_calls += 1;
        let tape = self.tape.clone();
        let parent_lane = self.tape_lane.clone();
        let effectful = self.parallel_effectful(function, captured.as_ref(), &values);
        let entry = self.artifact.functions[function]
            .code
            .first()
            .map(|instruction| instruction.span)
            .unwrap_or(span);
        let items = ParallelItems {
            function,
            depth,
            span,
            try_mode,
            captured,
            values: Arc::new(values),
            artifact: Arc::clone(&self.artifact),
            native_constants: Arc::clone(&self.native_constants),
            registers: Arc::clone(&self.registers),
            policy,
            native_enabled: self.native_enabled,
            native_code: self.native_code.clone(),
            tape: tape.clone(),
            parent_lane: parent_lane.clone(),
            call_number,
            native_calls: self.native_calls.clone(),
            native_deoptimizations: self.native_deoptimizations.clone(),
            native_deoptimization_sites: self.native_deoptimization_sites.clone(),
            native_compilations: self.native_compilations.clone(),
            http: self.http.clone(),
            host_functions: Arc::clone(&self.host_functions),
            channels: Arc::clone(&self.channels),
            labels: self.labels.as_deref().map(LabelState::carried),
            sockets: self.sockets.share(),
            each_limit,
            all_deadline,
            cancellation: budget.cancellation.clone(),
            runtime_profile: budget.runtime_profile.clone(),
            instruction_limit: budget.instruction_limit,
            allocation_limit: budget.allocation.limit(),
            floor,
            effectful,
            // Items that can reach an outside effect cannot be run again, so they cannot be given a
            // share and judged afterwards: they draw on one counted pool, as `start` tasks do.
            shared_pool: (effectful && !exact).then(|| {
                let pool = guion_vm_core::AllocationPool::with_remaining(
                    budget.allocation.limit(),
                    started_alloc,
                );
                pool.begin_sharing();
                Arc::new(pool)
            }),
            entry,
        };
        let len = items.values.len();
        let (sender, receiver) = mpsc::channel();
        // What the results waiting to be counted have been charged. They are held beside what the
        // items still running hold, so past half of what the call may use a result is dropped
        // and no further item is started: those run again in order, if the call gets that far.
        let waiting = Arc::new(AtomicUsize::new(0));
        let usable = started_alloc.saturating_sub(floor) / 2;
        let mut handles = Vec::new();
        for worker_id in 0..worker_count {
            let waiting = waiting.clone();
            let items = items.duplicate();
            let next = next.clone();
            let failed_at = failed_at.clone();
            let running = running.clone();
            let flags = flags.clone();
            let sender = sender.clone();
            handles.push(thread::spawn(move || {
                let flag = flags[worker_id].clone();
                let mut assigned_index = Some(worker_id);
                // What the lower items of this worker's run have left charged; only the one
                // worker of an exact run keeps it.
                let mut used_alloc = 0usize;
                let mut used_steps = 0u64;
                loop {
                    if !exact && !items.effectful && waiting.load(Ordering::SeqCst) > usable {
                        break;
                    }
                    let index = assigned_index
                        .take()
                        .unwrap_or_else(|| next.fetch_add(1, Ordering::Relaxed));
                    if index >= len || index > failed_at.load(Ordering::SeqCst) {
                        break;
                    }
                    running[worker_id].store(index, Ordering::SeqCst);
                    flag.store(false, Ordering::SeqCst);
                    if failed_at.load(Ordering::SeqCst) < index {
                        running[worker_id].store(usize::MAX, Ordering::SeqCst);
                        break;
                    }
                    // What the items before it left; an item that can reach an outside effect is
                    // given everything and judged afterwards, as it cannot be run again.
                    let owed_alloc = started_alloc.saturating_sub(used_alloc);
                    let owed_steps = step_allowance.saturating_sub(used_steps);
                    let (alloc, steps) = if exact && !items.effectful {
                        (owed_alloc, owed_steps)
                    } else {
                        (started_alloc, step_allowance)
                    };
                    // Workers that run at once share one allowance: each gets its share, so together they stay
                    // inside the limit. An item refused on its share runs again, in order, against what is
                    // left (see `capped_out`), as a sequential run would have given it.
                    // The share is of what lies above the floor the caller keeps, which every
                    // charge of an item stops at: a share of the whole would be under the floor
                    // with four workers or more, and every item that allocates would be refused.
                    let cap = if exact || items.effectful {
                        usize::MAX
                    } else {
                        let usable = started_alloc.saturating_sub(items.floor);
                        items.floor + (usable / worker_count.max(1)).max(1)
                    };
                    let mut run = items.run(index, alloc, steps, cap, &flag, None);
                    running[worker_id].store(usize::MAX, Ordering::SeqCst);
                    if exact {
                        items.settle(&mut run, index, owed_alloc, owed_steps);
                        used_alloc = used_alloc.saturating_add(run.net());
                        used_steps = used_steps.saturating_add(run.steps_used);
                    }
                    // A fault stops the items above it; with per-item results nothing does.
                    let fails = !try_mode
                        && !run.capped_out
                        && matches!(&run.result, Err(error) if error.code != "R_CANCELLED");
                    if fails {
                        failed_at.fetch_min(index, Ordering::SeqCst);
                        for (other, current) in running.iter().enumerate() {
                            // A worker between items holds `usize::MAX`: nothing to stop.
                            let running_now = current.load(Ordering::SeqCst);
                            if running_now != usize::MAX && running_now > index {
                                flags[other].store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    if !exact && !items.effectful {
                        let before = waiting.fetch_add(run.net(), Ordering::SeqCst);
                        if before.saturating_add(run.net()) > usable {
                            run.result = Ok(Value::Unit);
                            run.output.clear();
                            run.errors.clear();
                            run.capped_out = true;
                        }
                    }
                    let _ = sender.send((index, run));
                }
            }));
        }
        drop(sender);
        let mut completed: Vec<Option<ItemRun>> = (0..len).map(|_| None).collect();
        for (index, run) in receiver {
            self.worker_threads.insert(run.thread_id.clone());
            completed[index] = Some(run);
        }
        let mut worker_panicked = false;
        for handle in handles {
            worker_panicked |= handle.join().is_err();
        }
        if budget.cancellation.is_cancelled() {
            budget.refund(step_allowance);
            return Err(RuntimeError::new(
                "R_CANCELLED",
                "invocation was cancelled while parallel workers were running",
                span,
            ));
        }
        // The items count against the budget in index order, as if they had run one after the
        // other: each against what the lower ones left. An item that ran against more than that
        // counts as it ran when it did not need the difference; otherwise it runs again against
        // exactly what is left, which is what a sequential run would have given it.
        let mut committed = Committed::default();
        let mut ordered: Vec<ItemRun> = Vec::with_capacity(len);
        for (index, item) in completed.iter_mut().enumerate() {
            let alloc = started_alloc.saturating_sub(committed.alloc);
            let steps = step_allowance.saturating_sub(committed.steps);
            let (mut run, started_before) = match item.take() {
                Some(run) => (run, true),
                None => {
                    // No worker started this item: a failure that stopped the items above it
                    // may not stand once the items below it are counted in order. It has run
                    // nowhere, so it runs here, against what is left (or against everything the
                    // call may use when it can reach an outside effect, and is judged below).
                    let (alloc, steps) = if items.effectful {
                        (started_alloc, step_allowance)
                    } else {
                        (alloc, steps)
                    };
                    let again = items.duplicate();
                    let run = thread::spawn(move || {
                        again.run(
                            index,
                            alloc,
                            steps,
                            usize::MAX,
                            &Arc::new(AtomicBool::new(false)),
                            None,
                        )
                    })
                    .join()
                    .unwrap_or_else(|_| ItemRun::lost(span, alloc, steps));
                    self.worker_threads.insert(run.thread_id.clone());
                    (run, false)
                }
            };
            // An item stopped by a sibling is one above a failure; that failure may not stand
            // (see above), so the item is run again rather than trusted.
            let stopped = started_before
                && !try_mode
                && matches!(&run.result, Err(error) if error.code == "R_CANCELLED");
            items.settle(&mut run, index, alloc, steps);
            // An item that can reach an outside effect is never run again.
            if !run.effectful && (stopped || !run.admitted(alloc, steps, floor)) {
                let again = items.duplicate();
                // It gets the time it had the first time, counted from now, so a re-run that
                // happens to come after the deadline of the call gives what one before it would.
                let all_left = items
                    .all_deadline
                    .map(|deadline| deadline.saturating_duration_since(run.started));
                run = thread::spawn(move || {
                    again.run(
                        index,
                        alloc,
                        steps,
                        usize::MAX,
                        &Arc::new(AtomicBool::new(false)),
                        Some(all_left),
                    )
                })
                .join()
                .unwrap_or_else(|_| ItemRun::lost(span, alloc, steps));
                self.worker_threads.insert(run.thread_id.clone());
            }
            committed.add(&run);
            let stops =
                !try_mode && matches!(&run.result, Err(error) if error.code != "R_CANCELLED");
            ordered.push(run);
            if stops {
                break;
            }
        }
        if let Some(shared) = &items.shared_pool {
            committed.alloc = started_alloc.saturating_sub(shared.remaining());
            committed.peak = started_alloc.saturating_sub(shared.low_water());
            committed.refused |= shared.was_refused();
        }
        if let Some(labels) = self.labels.as_deref_mut() {
            for run in &ordered {
                labels.gather(run.labels);
            }
        }
        // What the call used goes to the budget it ran under, all at once.
        budget.allocation.commit_parallel(
            started_alloc,
            committed.alloc,
            committed.peak,
            committed.refused,
        );
        budget.refund(step_allowance.saturating_sub(committed.steps));
        if let Some(tape) = &tape {
            // An item that never started, or that a failing sibling stopped, has a shorter
            // lane than a full run; a replay of it stops at the same place.
            for index in 0..len {
                let cut_short = match ordered.get(index) {
                    None => true,
                    Some(ItemRun {
                        result: Err(error), ..
                    }) => error.code == "R_CANCELLED" || error.code == "R_DEADLINE",
                    Some(_) => false,
                };
                if cut_short {
                    let lane = if parent_lane.is_empty() {
                        format!("{call_number}.{index}")
                    } else {
                        format!("{parent_lane}/{call_number}.{index}")
                    };
                    tape.mark_lane_incomplete(&lane);
                }
            }
        }
        if try_mode {
            let mut outcomes = Vec::with_capacity(len);
            let mut ordered = ordered.into_iter();
            for index in 0..len {
                let (result, output, errors) = match ordered.next() {
                    Some(run) => (run.result, run.output, run.errors),
                    None => (
                        Err(RuntimeError::new(
                            "R_CANCELLED",
                            "the item did not run because a sibling used up the instruction budget",
                            span,
                        )),
                        String::new(),
                        String::new(),
                    ),
                };
                if self.stdout_bytes().saturating_add(output.len()) > self.policy.output_limit_bytes
                {
                    return Err(RuntimeError::new(
                        "R_OUTPUT_LIMIT",
                        "parallel worker output exceeds the configured limit",
                        span,
                    ));
                }
                self.append_stdout(&output)?;
                self.append_stderr(&errors, span)?;
                outcomes.push(result.map_err(|error| {
                    let mut trace = error.trace;
                    trace.push(span);
                    TaskErrorValue {
                        index: BigInt::from_usize(index),
                        code: error.code,
                        message: error.message,
                        trace,
                    }
                }));
            }
            if worker_panicked {
                return Err(RuntimeError::new(
                    "R_WORKER_PANIC",
                    "a parallel worker terminated unexpectedly",
                    span,
                ));
            }
            return Ok(ParallelOutcome::Items(outcomes));
        }
        let mut results = Vec::with_capacity(len);
        let mut first_error = None;
        for (index, run) in ordered.into_iter().enumerate() {
            if self.stdout_bytes().saturating_add(run.output.len()) > self.policy.output_limit_bytes
            {
                return Err(RuntimeError::new(
                    "R_OUTPUT_LIMIT",
                    "parallel worker output exceeds the configured limit",
                    span,
                ));
            }
            self.append_stdout(&run.output)?;
            self.append_stderr(&run.errors, span)?;
            match run.result {
                Ok(value) => results.push(value),
                Err(error) => {
                    if error.code != "R_CANCELLED" && first_error.is_none() {
                        if let Some(labels) = self.labels.as_deref_mut() {
                            labels.raise_again(run.showing);
                        }
                        first_error = Some((index, error));
                    }
                }
            }
        }
        if let Some((index, error)) = first_error {
            let mut trace = error.trace;
            trace.push(span);
            return Ok(ParallelOutcome::Whole(Err(TaskErrorValue {
                index: BigInt::from_usize(index),
                code: error.code,
                message: error.message,
                trace,
            })));
        }
        if worker_panicked {
            return Err(RuntimeError::new(
                "R_WORKER_PANIC",
                "a parallel worker terminated unexpectedly",
                span,
            ));
        }
        if results.len() != len {
            return Err(RuntimeError::new(
                "R_WORKER_CANCELLED",
                "parallel work ended before every input completed",
                span,
            ));
        }
        Ok(ParallelOutcome::Whole(Ok(results)))
    }
}

/// What one item of a parallel call did, against the allowance it was given.
struct ItemRun {
    result: Result<Value, RuntimeError>,
    output: String,
    errors: String,
    thread_id: String,
    /// The allowance it started with, in allocation bytes and instructions.
    start_alloc: usize,
    start_steps: u64,
    /// The least its allocation allowance was, counting what a parallel call inside it needed.
    low: usize,
    /// What its allocation allowance was when it finished.
    end_alloc: usize,
    steps_used: u64,
    /// Whether a limit refused something while it ran (so its outcome depends on the allowance).
    refused: bool,
    /// Whether it made a parallel call itself.
    nested: bool,
    /// Whether its function can reach an outside effect, so it is judged when it is done.
    effectful: bool,
    /// When it began.
    started: std::time::Instant,
    /// Whether it was refused while running on a share of the allowance smaller than it is owed: the
    /// refusal says nothing about the run, so the item runs again against what the lower items left.
    capped_out: bool,
    /// The labels of its result.
    labels: guion_vm_core::labels::LabelSet,
    /// What the text of its error may show.
    showing: Option<guion_vm_core::labels::Showing>,
}

impl ItemRun {
    /// An item that was lost with its thread.
    fn lost(span: Span, alloc: usize, steps: u64) -> Self {
        Self {
            result: Err(RuntimeError::new(
                "R_WORKER_PANIC",
                "a parallel worker terminated unexpectedly",
                span,
            )),
            output: String::new(),
            errors: String::new(),
            thread_id: String::new(),
            start_alloc: alloc,
            start_steps: steps,
            low: alloc,
            end_alloc: alloc,
            steps_used: 0,
            refused: false,
            nested: false,
            effectful: false,
            started: std::time::Instant::now(),
            capped_out: false,
            labels: guion_vm_core::labels::NO_LABELS,
            showing: None,
        }
    }

    /// What it left charged to the allowance it was given.
    fn net(&self) -> usize {
        self.start_alloc.saturating_sub(self.end_alloc)
    }

    /// Whether this run is what a run against `alloc` bytes and `steps` instructions (with the
    /// call's `floor` kept back) would have been. It is when it ran against exactly those; when it
    /// ran against more, it is when nothing it did depended on the difference: no limit refused
    /// it, it never went below the floor by more than the difference, and it used no more than
    /// `steps`. An item that made a parallel call of its own needs a block of instructions to
    /// spare as well, as the fuel its inner call sees is held in blocks.
    fn admitted(&self, alloc: usize, steps: u64, floor: usize) -> bool {
        if self.capped_out {
            return false;
        }
        // An item that can reach an outside effect is never run again (its effects would happen
        // twice); `settle` judges it by what it used instead.
        if self.effectful || (self.start_alloc == alloc && self.start_steps == steps) {
            return true;
        }
        if self.refused {
            return false;
        }
        let allocation_fits = self.low >= self.start_alloc
            || self
                .low
                .checked_sub(self.start_alloc - alloc)
                .is_some_and(|low| low >= floor);
        let spare = if self.nested {
            INSTRUCTION_FUEL_BLOCK
        } else {
            0
        };
        allocation_fits && self.steps_used.saturating_add(spare) <= steps
    }
}

/// What the items committed so far hold of the call's allowance.
#[derive(Default)]
struct Committed {
    alloc: usize,
    steps: u64,
    /// The most the committed items needed at once beyond what the call began with.
    peak: usize,
    refused: bool,
}

impl Committed {
    fn add(&mut self, run: &ItemRun) {
        let need = run.start_alloc.saturating_sub(run.low);
        self.peak = self.peak.max(self.alloc.saturating_add(need));
        self.alloc = self.alloc.saturating_add(run.net());
        self.steps = self.steps.saturating_add(run.steps_used);
        self.refused |= run.refused;
    }
}

/// How many instructions a worker takes from the budget at a time.
const INSTRUCTION_FUEL_BLOCK: u64 = 4096;

/// Everything one worker needs to run the items of a parallel call.
struct ParallelItems {
    function: usize,
    depth: usize,
    span: Span,
    try_mode: bool,
    captured: Option<Shared<Vec<Value>>>,
    values: Arc<Vec<Value>>,
    artifact: Arc<Artifact>,
    native_constants: Arc<NativeConstants>,
    registers: Arc<RegisterPrograms>,
    policy: HostPolicy,
    native_enabled: bool,
    native_code: Option<Arc<NativeCode>>,
    tape: Option<Arc<tape::Tape>>,
    parent_lane: String,
    call_number: u32,
    native_calls: Arc<AtomicUsize>,
    native_deoptimizations: Arc<AtomicUsize>,
    native_deoptimization_sites: Arc<std::sync::Mutex<BTreeMap<(usize, usize), usize>>>,
    native_compilations: Arc<AtomicUsize>,
    http: Option<Arc<HostHttpClient>>,
    host_functions: HostFunctionTable,
    channels: Arc<tasks::ChannelTable>,
    /// The labels of what the call was given, for each worker.
    labels: Option<LabelCarrier>,
    sockets: net_ops::SocketTable,
    each_limit: Option<Duration>,
    all_deadline: Option<std::time::Instant>,
    cancellation: CancellationToken,
    runtime_profile: Option<Arc<RuntimeProfileCounters>>,
    instruction_limit: u64,
    allocation_limit: usize,
    /// What the items leave of the allocation allowance to the caller.
    floor: usize,
    /// Whether the item function can reach an outside effect.
    effectful: bool,
    /// The one counted pool that items which can reach an outside effect draw on together.
    shared_pool: Option<Arc<guion_vm_core::AllocationPool>>,
    /// Where the item function begins, for the trace of an item-level failure.
    entry: Span,
}

use guion_model::reaches_outside_effect;

/// The functions a value names, when it holds function values.
fn collect_function_values(value: &Value, found: &mut Vec<usize>) {
    match value {
        Value::Function(index) => found.push(*index),
        Value::Closure(index, fields) => {
            found.push(*index);
            fields
                .iter()
                .for_each(|field| collect_function_values(field, found));
        }
        Value::Record(_, fields) => fields
            .iter()
            .for_each(|field| collect_function_values(field, found)),
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            collect_function_values(inner, found)
        }
        // Every value is looked at. (A call through a function value of unknown origin is
        // covered again by `reaches_outside_effect`.)
        Value::Map(map) => map
            .iter_unordered()
            .for_each(|(_, item)| collect_function_values(item, found)),
        Value::List(items) => {
            // A list holds one type: its first element says whether it can hold functions.
            let mut first = Vec::new();
            if let Some(item) = items.first() {
                collect_function_values(item, &mut first);
            }
            let holds = items.first().is_some_and(|item| {
                matches!(
                    item,
                    Value::Function(_)
                        | Value::Closure(..)
                        | Value::Record(..)
                        | Value::OptionSome(_)
                        | Value::ResultOk(_)
                        | Value::ResultErr(_)
                        | Value::List(_)
                        | Value::Map(_)
                )
            });
            if holds {
                items
                    .iter()
                    .for_each(|item| collect_function_values(item, found));
            }
        }
        _ => {}
    }
}

impl ParallelItems {
    fn duplicate(&self) -> Self {
        Self {
            function: self.function,
            depth: self.depth,
            span: self.span,
            try_mode: self.try_mode,
            captured: self.captured.clone(),
            values: self.values.clone(),
            artifact: self.artifact.clone(),
            native_constants: self.native_constants.clone(),
            registers: self.registers.clone(),
            policy: self.policy.clone(),
            host_functions: Arc::clone(&self.host_functions),
            native_enabled: self.native_enabled,
            native_code: self.native_code.clone(),
            tape: self.tape.clone(),
            parent_lane: self.parent_lane.clone(),
            call_number: self.call_number,
            native_calls: self.native_calls.clone(),
            native_deoptimizations: self.native_deoptimizations.clone(),
            native_deoptimization_sites: self.native_deoptimization_sites.clone(),
            native_compilations: self.native_compilations.clone(),
            http: self.http.clone(),
            channels: self.channels.clone(),
            labels: self.labels.clone(),
            sockets: self.sockets.share(),
            each_limit: self.each_limit,
            all_deadline: self.all_deadline,
            cancellation: self.cancellation.clone(),
            runtime_profile: self.runtime_profile.clone(),
            instruction_limit: self.instruction_limit,
            allocation_limit: self.allocation_limit,
            floor: self.floor,
            effectful: self.effectful,
            shared_pool: self.shared_pool.clone(),
            entry: self.entry,
        }
    }

    /// Judges an item that can reach an outside effect against what the items before it left
    /// (`alloc` bytes, `steps` instructions). It ran against everything the call may use, as it
    /// cannot be run again; when it used more than it was owed it fails here, at item level, with
    /// the code of the limit it passed and a message from the ordered commit. Every worker count
    /// gives the item the same allowance, so the same numbers come out.
    fn settle(&self, run: &mut ItemRun, index: usize, alloc: usize, steps: u64) {
        if !run.effectful {
            return;
        }
        let delta = run.start_alloc.saturating_sub(alloc);
        let steps_over = run.steps_used > steps;
        let allocation_over = run.low < run.start_alloc
            && run
                .low
                .checked_sub(delta)
                .is_none_or(|low| low < self.floor);
        if !steps_over && !allocation_over {
            return;
        }
        let error = if steps_over {
            RuntimeError::new(
                "R_STEP_LIMIT",
                format!(
                    "instruction budget exhausted in item {index}: it used {} instructions of the {steps} left for it{}",
                    run.steps_used,
                    guion_vm_core::STEP_LIMIT_HINT
                ),
                self.span,
            )
        } else {
            RuntimeError::new(
                "R_ALLOCATION_LIMIT",
                format!(
                    "cumulative allocation budget exhausted during this invocation (item {index} needed {} bytes; {} remain for it){}",
                    run.start_alloc.saturating_sub(run.low),
                    alloc.saturating_sub(self.floor),
                    guion_vm_core::ALLOCATION_LIMIT_HINT
                ),
                self.span,
            )
        };
        let mut error = error;
        error.trace = vec![self.entry];
        run.result = Err(error);
        run.output.clear();
        run.errors.clear();
        run.refused = true;
        // What the sequential run would have charged it before it stopped: everything left.
        let net = alloc.saturating_sub(self.floor).min(run.net());
        run.end_alloc = run.start_alloc.saturating_sub(net);
        run.low = run.end_alloc;
        if steps_over {
            run.steps_used = steps;
        }
    }

    /// Runs item `index` against its own allowance of `alloc` bytes and `steps` instructions.
    /// What the item does depends only on its own work and on that allowance; `cancel` is the
    /// flag that stops it early.
    ///
    /// `redo` is set for a run that stands in for an earlier one that did not count: it holds the
    /// time the earlier one had before `all_ms`, which starts again from now, and it is not
    /// refused for beginning after `all_ms` has passed.
    fn run(
        &self,
        index: usize,
        alloc: usize,
        steps: u64,
        cap: usize,
        cancel: &Arc<AtomicBool>,
        redo: Option<Option<Duration>>,
    ) -> ItemRun {
        let span = self.span;
        let started = std::time::Instant::now();
        let all_deadline = match redo {
            Some(left) => left.map(|left| started + left),
            None => self.all_deadline,
        };
        let thread_id = format!("{:?}", thread::current().id());
        let finish =
            |result: Result<Value, RuntimeError>, output: String, errors: String| ItemRun {
                result,
                output,
                errors,
                thread_id: thread_id.clone(),
                start_alloc: alloc,
                start_steps: steps,
                low: alloc,
                end_alloc: alloc,
                steps_used: 0,
                refused: false,
                nested: false,
                effectful: self.effectful,
                started,
                capped_out: false,
                labels: guion_vm_core::labels::NO_LABELS,
                showing: None,
            };
        if redo.is_none()
            && all_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            // Out of time before this item could start: it never runs.
            return finish(
                Err(RuntimeError::new(
                    "R_DEADLINE",
                    "the item did not start before all_ms passed",
                    span,
                )),
                String::new(),
                String::new(),
            );
        }
        let pool = match &self.shared_pool {
            Some(shared) => shared.clone(),
            None => {
                let pool = guion_vm_core::AllocationPool::with_remaining(
                    self.allocation_limit,
                    alloc.min(cap),
                );
                pool.hold_apart();
                if cap < alloc {
                    pool.limit_to_share();
                }
                Arc::new(pool)
            }
        };
        let budget = Arc::new(Budget {
            remaining: guion_vm_core::CachePadded::new(AtomicU64::new(steps)),
            instruction_limit: self.instruction_limit,
            allocation: pool,
            allocation_floor: self.floor,
            cancellation: self.cancellation.clone(),
            local_cancellation: Some(cancel.clone()),
            runtime_profile: self.runtime_profile.clone(),
        });
        let each_deadline = self.each_limit.map(|each| std::time::Instant::now() + each);
        let mut item_policy = self.policy.clone();
        item_policy.deadline = [item_policy.deadline, each_deadline, all_deadline]
            .into_iter()
            .flatten()
            .min();
        let item_deadline = item_policy.deadline;
        let mut database_roots = Vec::with_capacity(
            1 + self.policy.additional_file_roots.len() + self.policy.file_root_aliases.len(),
        );
        if let Some(root) = &self.policy.file_root {
            database_roots.push(root.clone());
        }
        database_roots.extend(self.policy.additional_file_roots.iter().cloned());
        database_roots.extend(self.policy.file_root_aliases.values().cloned());
        let lane = if self.parent_lane.is_empty() {
            format!("{}.{index}", self.call_number)
        } else {
            format!("{}/{}.{index}", self.parent_lane, self.call_number)
        };
        let lane_name = lane.clone();
        let mut worker = Instance {
            limit_refused: false,
            program_hash: Arc::new(String::new()),
            host_functions: Arc::clone(&self.host_functions),
            tape: self.tape.clone(),
            tape_lane: lane,
            parallel_calls: 0,
            parallel_effects: BTreeMap::new(),
            artifact: Arc::clone(&self.artifact),
            native_constants: Arc::clone(&self.native_constants),
            registers: Arc::clone(&self.registers),
            native: None,
            native_code: if item_deadline.is_none() {
                self.native_code.clone()
            } else {
                None
            },
            // Native code does not look at a deadline, so a timed item runs on the VM.
            native_enabled: self.native_enabled && item_deadline.is_none(),
            native_whole_program_entry: false,
            native_compile_attempted: false,
            runtime_profile_enabled: false,
            runtime_profile_sampled: false,
            runtime_profile_metrics: None,
            native_calls: self.native_calls.clone(),
            native_deoptimizations: self.native_deoptimizations.clone(),
            native_deoptimization_sites: self.native_deoptimization_sites.clone(),
            native_entry_copy_dominated: Vec::new(),
            entry_plans: Vec::new(),
            native_declined: Vec::new(),
            native_entry_work: Vec::new(),
            recent_results: Vec::new(),
            native_compilations: self.native_compilations.clone(),
            policy: item_policy,
            http: self.http.clone(),
            readers: stdlib_data::FileReaderRegistry::new(usize::MAX, self.policy.max_file_bytes),
            sockets: self.sockets.share(),
            databases: stdlib_services::DatabaseRegistry::with_roots(
                database_roots,
                self.policy.max_file_bytes,
                self.policy.max_collection_items,
                stdlib_services::SQLITE_BUSY_DEADLINE_MS,
            ),
            toml_documents: stdlib_services::TomlRegistry::new(self.policy.max_text_bytes),
            xml_documents: guion_vm_core::xml_host::XmlRegistry::new(),
            output: String::new(),
            program_stderr: String::new(),
            streamed_bytes: 0,
            replay_skip_stdout: replay_skip::ReplaySkip::default(),
            replay_skip_stderr: replay_skip::ReplaySkip::default(),
            closed: false,
            steps_used: 0,
            worker_threads: HashSet::new(),
            cancelled: Some(cancel.clone()),
            #[cfg(feature = "python-interop")]
            python_bridge: None,
            host_stderr: String::new(),
            effect_report: Vec::new(),
            omitted_effects: 0,
            python_native_image_observation: "not_used".into(),
            python_native_images: Vec::new(),
            together: tasks::Together::default(),
            channels: Arc::clone(&self.channels),
            processes: background::ProcessTable::default(),
            labels: self.labels.as_ref().map(LabelCarrier::state),
        };
        // Through machine code with raw words when the worker qualifies. The call adds
        // the operation's span to a fault; the caller adds it once, so it comes off.
        let mut caller = TargetCaller::open(
            &mut worker,
            self.function,
            self.captured.clone(),
            1,
            self.depth,
            &budget,
            &|result, _| is_scalar_type(result),
        );
        let mut result = caller
            .call(&mut worker, &budget, span, None, &self.values[index])
            .map_err(|mut error| {
                error.trace.pop();
                error
            });
        drop(caller);
        let (gathered, showing) = match worker.labels.as_deref_mut() {
            Some(labels) => {
                if let (true, Err(error)) = (self.try_mode, &mut result) {
                    labels.error_becomes_a_value(error);
                }
                (labels.gathered(), labels.take_showing())
            }
            None => (guion_vm_core::labels::NO_LABELS, None),
        };
        let mut output = worker.output;
        let mut errors = worker.program_stderr;
        if self.try_mode {
            // A deadline stops the item through the same cancellation check a failing
            // sibling does, so the code says why: time ran out, or the recording
            // being replayed had stopped this item.
            let replay_cut = self
                .tape
                .as_ref()
                .is_some_and(|tape| tape.lane_cut_short(&lane_name));
            let timed_out = match &result {
                Err(error) if error.code == "R_CANCELLED" => {
                    replay_cut || item_deadline.is_some_and(|d| std::time::Instant::now() >= d)
                }
                Ok(_) => replay_cut,
                _ => false,
            };
            if timed_out && !budget.cancellation.is_cancelled() {
                output.clear();
                errors.clear();
                let limit_name = match (each_deadline, all_deadline) {
                    (Some(each), Some(all)) if each < all => "each_ms",
                    (Some(_), None) => "each_ms",
                    _ => "all_ms",
                };
                result = Err(RuntimeError::new(
                    "R_DEADLINE",
                    format!("the item ran out of time ({limit_name})"),
                    span,
                ));
            }
        }
        if let Ok(value) = &result {
            // The result may share parts with values this worker still holds.
            value.share_across_threads();
        }
        let pool = &budget.allocation;
        let limit_fault = matches!(
            &result,
            Err(error) if error.code == "R_STEP_LIMIT" || error.code == "R_ALLOCATION_LIMIT"
        );
        // An item that ran on a smaller share than it is owed reports as if it had run on all of it.
        let shrunk = alloc.saturating_sub(alloc.min(cap));
        if self.shared_pool.is_some() {
            // What the items hold is counted in the shared pool, not per item; the call charges it
            // once, when they have all finished.
            return ItemRun {
                result,
                output,
                errors,
                thread_id: thread_id.clone(),
                start_alloc: alloc,
                start_steps: steps,
                low: alloc,
                end_alloc: alloc,
                steps_used: steps.saturating_sub(budget.remaining.load(Ordering::Relaxed)),
                refused: limit_fault,
                nested: false,
                effectful: self.effectful,
                started,
                capped_out: false,
                labels: gathered,
                showing,
            };
        }
        let refused = pool.was_refused() || limit_fault;
        ItemRun {
            result,
            output,
            errors,
            thread_id: thread_id.clone(),
            start_alloc: alloc,
            start_steps: steps,
            low: pool.low_water().saturating_add(shrunk),
            end_alloc: pool.remaining().saturating_add(shrunk),
            steps_used: steps.saturating_sub(budget.remaining.load(Ordering::Relaxed)),
            refused,
            nested: pool.had_nested(),
            effectful: self.effectful,
            started,
            capped_out: refused && shrunk > 0,
            labels: gathered,
            showing,
        }
    }
}

/// Whether a value holds a native resource, task or channel, which a worker thread cannot be
/// given. Lists and maps hold one type, so their first element stands for the rest.
fn value_cannot_cross_threads(value: &Value) -> bool {
    match value {
        Value::NativeResource(_) | Value::Task(_) | Value::Channel(_) => true,
        Value::Record(_, fields) | Value::Closure(_, fields) => {
            fields.iter().any(value_cannot_cross_threads)
        }
        Value::List(items) => items.first().is_some_and(value_cannot_cross_threads),
        Value::Map(map) => map
            .iter_unordered()
            .next()
            .is_some_and(|(_, value)| value_cannot_cross_threads(value)),
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            value_cannot_cross_threads(inner)
        }
        _ => false,
    }
}

/// What a `parallel_map` family call produced: one combined result (`parallel_map`) or one result
/// per item (`try_parallel_map`).
enum ParallelOutcome {
    Whole(Result<Vec<Value>, TaskErrorValue>),
    Items(Vec<Result<Value, TaskErrorValue>>),
}

/// How a `parallel_map` family call runs: the worker count, and the time limits when each item
/// gets its own result.
struct ParallelRun {
    limit: usize,
    try_limits: Option<TryLimits>,
    /// The values a closure worker captured, passed before the item.
    captured: Option<Shared<Vec<Value>>>,
}

/// Time limits of `try_parallel_map`, in milliseconds; 0 means none.
#[derive(Clone, Copy)]
struct TryLimits {
    each_ms: u64,
    all_ms: u64,
}

unsafe extern "C" fn native_capture_vm_continuation(
    arena: *mut NativeListArena,
    function_index: i64,
    resume_ip: i64,
    depth: i64,
    local_pairs: *const i64,
    local_count: i64,
    stack_pairs: *const i64,
    stack_count: i64,
    caller_ip: i64,
) -> i32 {
    let Some(function_index) = usize::try_from(function_index).ok() else {
        return 0;
    };
    let Some(resume_ip) = usize::try_from(resume_ip).ok() else {
        return 0;
    };
    let Some(depth) = usize::try_from(depth).ok() else {
        return 0;
    };
    let Some(local_count) = usize::try_from(local_count).ok() else {
        return 0;
    };
    let Some(stack_count) = usize::try_from(stack_count).ok() else {
        return 0;
    };
    if arena.is_null()
        || local_count > 16_384
        || stack_count > 16_384
        || (local_count > 0 && local_pairs.is_null())
        || (stack_count > 0 && stack_pairs.is_null())
    {
        return 0;
    }
    // SAFETY: generated code allocates triples (slot, tag, value) per live
    // local and invokes this helper while the slots are live.
    let local_triples = if local_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(local_pairs, local_count.saturating_mul(3)) }
    };
    // SAFETY: same layout and lifetime guarantee as the local pair array above.
    let stack_pairs = if stack_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(stack_pairs, stack_count.saturating_mul(2)) }
    };
    // SAFETY: the arena pointer belongs to this active NativeCode::invoke call.
    let arena = unsafe { &mut *arena };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(local_total) = arena
            .runtime_context
            .as_ref()
            .and_then(|context| context.artifact.functions.get(function_index))
            .map(|function| function.local_count)
        else {
            arena.native_vm_continuations.clear();
            return false;
        };
        if local_count > local_total {
            arena.native_vm_continuations.clear();
            return false;
        }
        let mut locals = vec![Value::Unit; local_total];
        let mut initialized = vec![false; local_total];
        for triple in local_triples.chunks_exact(3) {
            let Ok(slot) = usize::try_from(triple[0]) else {
                arena.native_vm_continuations.clear();
                return false;
            };
            if slot >= local_total || initialized[slot] {
                arena.native_vm_continuations.clear();
                return false;
            }
            let Some(value) = arena.decode_continuation_value(triple[2], triple[1]) else {
                arena.native_vm_continuations.clear();
                return false;
            };
            locals[slot] = value;
            initialized[slot] = true;
        }
        let decode_pairs = |pairs: &[i64]| -> Option<Vec<Value>> {
            pairs
                .chunks_exact(2)
                .map(|pair| arena.decode_continuation_value(pair[1], pair[0]))
                .collect()
        };
        let Some(stack) = decode_pairs(stack_pairs) else {
            arena.native_vm_continuations.clear();
            return false;
        };
        let caller_ip = if caller_ip < 0 {
            None
        } else {
            let Ok(caller_ip) = usize::try_from(caller_ip) else {
                arena.native_vm_continuations.clear();
                return false;
            };
            Some(caller_ip)
        };
        arena.append_native_continuation(
            NativeVmContinuationFrame {
                function_index,
                ip: resume_ip,
                depth,
                call_site: None,
                locals,
                stack,
            },
            caller_ip,
        )
    }));
    match result {
        Ok(true) => 1,
        Ok(false) | Err(_) => 0,
    }
}

unsafe extern "C" fn native_capture_vm_continuation_fixed(
    arena: *mut NativeListArena,
    function_index: i64,
    resume_ip: i64,
    depth: i64,
    stack_count: i64,
    first: i64,
    first_tag: i64,
    second: i64,
    second_tag: i64,
    caller_ip: i64,
) -> i32 {
    let Ok(stack_count) = usize::try_from(stack_count) else {
        return 0;
    };
    if stack_count > 2 {
        return 0;
    }
    let stack_pairs = [first_tag, first, second_tag, second];
    // SAFETY: the local array remains live through the synchronous capture call.
    unsafe {
        native_capture_vm_continuation(
            arena,
            function_index,
            resume_ip,
            depth,
            std::ptr::null(),
            0,
            stack_pairs.as_ptr(),
            stack_count as i64,
            caller_ip,
        )
    }
}

unsafe extern "C" fn native_capture_vm_continuation_int2(
    arena: *mut NativeListArena,
    function_index: i64,
    resume_ip: i64,
    depth: i64,
    first: i64,
    second: i64,
    caller_ip: i64,
) -> i32 {
    let stack_pairs = [1_i64, first, 1_i64, second];
    // SAFETY: the local array remains live through the synchronous capture call.
    unsafe {
        native_capture_vm_continuation(
            arena,
            function_index,
            resume_ip,
            depth,
            std::ptr::null(),
            0,
            stack_pairs.as_ptr(),
            2,
            caller_ip,
        )
    }
}

/// The fewest instructions of fuel native code takes from the shared budget at a time.
const NATIVE_FUEL_BLOCK: u64 = 4096;

unsafe extern "C" fn native_reserve_fuel(budget: *const Budget, requested: u64) -> u64 {
    if budget.is_null() {
        return 0;
    }
    // The pointer is created from a live Arc<Budget> for the full JIT call. Grabbing a larger
    // block than asked for keeps workers off the shared counter: it is touched once per block,
    // and the part a function does not use is handed back when it returns.
    unsafe { (*budget).reserve(requested.max(NATIVE_FUEL_BLOCK)) }
}

unsafe extern "C" fn native_release_fuel(budget: *const Budget, count: u64) {
    if !budget.is_null() {
        // The pointer is created from a live Arc<Budget> for the full JIT call.
        unsafe { (*budget).refund(count) };
    }
}

unsafe extern "C" fn native_poll_cancellation(budget: *const Budget) -> i32 {
    if budget.is_null() {
        return 1;
    }
    // The pointer is created from a live Arc<Budget> for the full JIT call.
    i32::from(unsafe { (*budget).is_cancelled() })
}

const NATIVE_LIST_FLOAT_KIND: i64 = 1;
const NATIVE_LIST_INT_KIND: i64 = 2;
const NATIVE_LIST_BOOL_KIND: i64 = 3;
const NATIVE_LIST_HANDLE_KIND: i64 = 4;
/// In `native_list_push`, a kind from here up says the item is a record of scalars, of the record
/// type numbered `kind - NATIVE_LIST_RECORD_KIND`.
const NATIVE_LIST_RECORD_KIND: i64 = 5;

unsafe extern "C" fn native_make_list(
    arena: *mut NativeListArena,
    values: *const i64,
    count: i64,
    item_kind: i64,
    typed_empty: i64,
) -> *mut std::ffi::c_void {
    if arena.is_null() || count < 0 || !(1..=4).contains(&item_kind) {
        return std::ptr::null_mut();
    }
    let arena = unsafe { &mut *arena };
    let Ok(count) = usize::try_from(count) else {
        return std::ptr::null_mut();
    };
    if count > arena.max_collection_items || (count > 0 && values.is_null()) {
        return std::ptr::null_mut();
    }
    let encoded = if count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(values, count) }
    };
    // `typed_empty` of 2 or more says the items are descriptors of records of scalars, of the
    // record type numbered `typed_empty - 2`. The descriptors point at words in generated code's
    // frame, which the next run of the same code overwrites, so the list keeps the arena's own
    // copy of each (nothing is charged: the records were charged when they were made).
    let record_items;
    let (encoded, typed_empty) = if typed_empty >= 2 {
        if item_kind != NATIVE_LIST_HANDLE_KIND || count == 0 {
            return std::ptr::null_mut();
        }
        let Ok(record_index) = usize::try_from(typed_empty - 2) else {
            return std::ptr::null_mut();
        };
        let mut copies = Vec::new();
        if copies.try_reserve_exact(count).is_err() {
            return std::ptr::null_mut();
        }
        for pointer in encoded {
            match arena.store_native_record_copy(*pointer, record_index) {
                Some(handle) => copies.push(handle),
                None => return std::ptr::null_mut(),
            }
        }
        record_items = copies;
        (&record_items[..], 0)
    } else {
        (encoded, typed_empty)
    };
    if item_kind == NATIVE_LIST_FLOAT_KIND {
        if encoded
            .iter()
            .any(|value| Float64::new(f64::from_bits(*value as u64)).is_none())
        {
            return std::ptr::null_mut();
        }
        let bytes = if typed_empty != 0 {
            size_of::<Vec<Float64>>()
        } else {
            size_of::<Vec<Value>>().saturating_add(count.saturating_mul(size_of::<Value>()))
        };
        if !arena.charge(bytes) {
            return std::ptr::null_mut();
        }
        // The interpreter packs a literal's boxed items into floats in the buffer they were in,
        // so the packed list has room for as many floats as that buffer had bytes for (three per
        // item); an empty literal that is not typed stays a `List`.
        let capacity = count.saturating_mul(size_of::<Value>() / size_of::<Float64>());
        if count == 0 && typed_empty == 0 {
            if arena.boxed_float_lists.try_reserve(1).is_err() {
                return std::ptr::null_mut();
            }
            let mut descriptor = Box::new(NativeFloatList {
                data: std::ptr::null_mut(),
                len: 0,
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            descriptor.data = descriptor.inline.as_mut_ptr();
            let address = (&*descriptor as *const NativeFloatList) as usize;
            arena.float_lists.push(descriptor);
            arena.boxed_float_lists.insert(address);
            return address as *mut std::ffi::c_void;
        }
        if count == 0 {
            let mut descriptor = Box::new(NativeFloatList {
                data: std::ptr::null_mut(),
                len: 0,
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            descriptor.data = descriptor.inline.as_mut_ptr();
            arena.float_lists.push(descriptor);
            return (&mut **arena.float_lists.last_mut().unwrap() as *mut NativeFloatList).cast();
        }
        let mut decoded = Vec::new();
        if decoded.try_reserve_exact(capacity).is_err() {
            return std::ptr::null_mut();
        }
        decoded.extend(
            encoded
                .iter()
                .map(|value| Float64::new(f64::from_bits(*value as u64)).unwrap()),
        );
        let storage_id = arena.float_storage.len();
        arena.float_storage.push(decoded);
        arena.float_lists.push(Box::new(NativeFloatList {
            data: arena
                .float_storage
                .last_mut()
                .unwrap()
                .as_mut_ptr()
                .cast::<u64>(),
            len: count,
            storage_id,
            owned: true,
            copy_on_write: false,
            inline_storage: false,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        }));
        (&mut **arena.float_lists.last_mut().unwrap() as *mut NativeFloatList).cast()
    } else if item_kind == NATIVE_LIST_INT_KIND || item_kind == NATIVE_LIST_BOOL_KIND {
        if item_kind == NATIVE_LIST_BOOL_KIND
            && encoded.iter().any(|value| *value != 0 && *value != 1)
        {
            return std::ptr::null_mut();
        }
        let bytes =
            size_of::<Vec<Value>>().saturating_add(count.saturating_mul(size_of::<Value>()));
        if !arena.charge(bytes) {
            return std::ptr::null_mut();
        }
        if count <= NATIVE_INLINE_LIST_ITEMS {
            let mut descriptor = Box::new(NativeIntList {
                data: std::ptr::null_mut(),
                len: count,
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            descriptor.inline[..count].copy_from_slice(encoded);
            descriptor.data = descriptor.inline.as_mut_ptr();
            arena.int_lists.push(descriptor);
            return (&mut **arena.int_lists.last_mut().unwrap() as *mut NativeIntList).cast();
        }
        let storage_id = arena.int_storage.len();
        arena.int_storage.push(encoded.to_vec());
        arena.int_lists.push(Box::new(NativeIntList {
            data: arena.int_storage.last_mut().unwrap().as_mut_ptr(),
            len: count,
            storage_id,
            owned: true,
            copy_on_write: false,
            inline_storage: false,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        }));
        (&mut **arena.int_lists.last_mut().unwrap() as *mut NativeIntList).cast()
    } else if item_kind == NATIVE_LIST_HANDLE_KIND {
        let bytes = if typed_empty != 0 {
            size_of::<Vec<Value>>()
        } else {
            size_of::<Vec<Value>>().saturating_add(count.saturating_mul(size_of::<Value>()))
        };
        if !arena.charge(bytes) {
            return std::ptr::null_mut();
        }
        if count <= NATIVE_INLINE_LIST_ITEMS {
            let mut descriptor = Box::new(NativeHandleList {
                data: std::ptr::null_mut(),
                len: count,
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            descriptor.inline[..count].copy_from_slice(encoded);
            descriptor.data = descriptor.inline.as_mut_ptr();
            arena.handle_lists.push(descriptor);
            (&mut **arena.handle_lists.last_mut().unwrap() as *mut NativeHandleList).cast()
        } else {
            let storage_id = arena.handle_storage.len();
            arena.handle_storage.push(encoded.to_vec());
            arena.handle_lists.push(Box::new(NativeHandleList {
                data: arena.handle_storage.last_mut().unwrap().as_mut_ptr(),
                len: count,
                storage_id,
                owned: true,
                copy_on_write: false,
                inline_storage: false,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            }));
            (&mut **arena.handle_lists.last_mut().unwrap() as *mut NativeHandleList).cast()
        }
    } else {
        std::ptr::null_mut()
    }
}

#[inline(always)]
unsafe fn native_list_set_impl<const ITEM_KIND: i64, const ALWAYS_COPY: bool>(
    arena: *mut NativeListArena,
    list: *mut std::ffi::c_void,
    index: i64,
    value: i64,
) -> *mut std::ffi::c_void {
    if arena.is_null() || list.is_null() || index < 0 {
        return std::ptr::null_mut();
    }
    let arena = unsafe { &mut *arena };
    let Ok(index) = usize::try_from(index) else {
        return std::ptr::null_mut();
    };
    if ITEM_KIND == NATIVE_LIST_FLOAT_KIND {
        let descriptor = unsafe { &mut *(list.cast::<NativeFloatList>()) };
        if index >= descriptor.len {
            return std::ptr::null_mut();
        }
        arena.record_list_set_operation();
        let Some(value) = Float64::new(f64::from_bits(value as u64)) else {
            return std::ptr::null_mut();
        };
        if !ALWAYS_COPY && descriptor.owned && !descriptor.copy_on_write {
            if descriptor.inline_storage {
                descriptor.inline[index] = value.get().to_bits();
            } else {
                let Some(storage) = arena.float_storage.get_mut(descriptor.storage_id) else {
                    return std::ptr::null_mut();
                };
                storage[index] = value;
            }
            arena.record_list_set_in_place_update();
            return list;
        }
        let list_len = descriptor.len;
        // A copy of a list the interpreter holds as boxed values is one of boxed values.
        let boxed = arena.float_list_is_boxed(list as i64);
        let bytes = if boxed {
            size_of::<Vec<Value>>().saturating_add(list_len.saturating_mul(size_of::<Value>()))
        } else {
            size_of::<Vec<Float64>>().saturating_add(list_len.saturating_mul(size_of::<Float64>()))
        };
        if ALWAYS_COPY && boxed {
            // `list_set` that hands back a list: the interpreter packs its copy of boxed floats
            // into a list of floats (`Value::from_list_items`) in the buffer the copy had.
            let source = unsafe { std::slice::from_raw_parts(descriptor.data, list_len) };
            let mut words = Vec::new();
            if words.try_reserve_exact(list_len).is_err() || !arena.charge(bytes) {
                return std::ptr::null_mut();
            }
            words.extend(source.iter().map(|bits| *bits as i64));
            words[index] = value.get().to_bits() as i64;
            arena.record_list_set_copy(list_len, bytes);
            return match arena.store_owned_list_words(words, &Type::Float64) {
                Ok(address) => address as usize as *mut std::ffi::c_void,
                Err(_) => std::ptr::null_mut(),
            };
        }
        if !arena.charge(bytes) {
            return std::ptr::null_mut();
        }
        if boxed && arena.boxed_float_lists.try_reserve(1).is_err() {
            return std::ptr::null_mut();
        }
        if list_len <= NATIVE_INLINE_LIST_ITEMS {
            let source = unsafe { std::slice::from_raw_parts(descriptor.data, list_len) };
            let mut copied = Box::new(NativeFloatList {
                data: std::ptr::null_mut(),
                len: list_len,
                storage_id: usize::MAX,
                owned: true,
                copy_on_write: false,
                inline_storage: true,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            });
            copied.inline[..list_len].copy_from_slice(source);
            copied.inline[index] = value.get().to_bits();
            copied.data = copied.inline.as_mut_ptr();
            arena.record_list_set_copy(list_len, bytes);
            arena.float_lists.push(copied);
            let address = &mut **arena.float_lists.last_mut().unwrap() as *mut NativeFloatList;
            if boxed {
                arena.boxed_float_lists.insert(address as usize);
            }
            return address.cast();
        }
        // SAFETY: a descriptor's data holds `len` floats while the arena lives.
        let mut copied =
            unsafe { std::slice::from_raw_parts(descriptor.data.cast::<Float64>(), list_len) }
                .to_vec();
        copied[index] = value;
        arena.record_list_set_copy(list_len, bytes);
        let storage_id = arena.float_storage.len();
        arena.float_storage.push(copied);
        arena.float_lists.push(Box::new(NativeFloatList {
            data: arena
                .float_storage
                .last_mut()
                .unwrap()
                .as_mut_ptr()
                .cast::<u64>(),
            len: list_len,
            storage_id,
            owned: true,
            copy_on_write: false,
            inline_storage: false,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        }));
        let address = &mut **arena.float_lists.last_mut().unwrap() as *mut NativeFloatList;
        if boxed {
            arena.boxed_float_lists.insert(address as usize);
        }
        address.cast()
    } else {
        let descriptor = unsafe { &mut *(list.cast::<NativeIntList>()) };
        if index >= descriptor.len {
            return std::ptr::null_mut();
        }
        arena.record_list_set_operation();
        if ITEM_KIND == NATIVE_LIST_BOOL_KIND && value != 0 && value != 1 {
            return std::ptr::null_mut();
        }
        if !ALWAYS_COPY && descriptor.owned && !descriptor.copy_on_write {
            if descriptor.inline_storage {
                descriptor.inline[index] = value;
            } else {
                let Some(storage) = arena.int_storage.get_mut(descriptor.storage_id) else {
                    return std::ptr::null_mut();
                };
                storage[index] = value;
            }
            arena.record_list_set_in_place_update();
            return list;
        }
        let list_len = descriptor.len;
        let bytes =
            size_of::<Vec<Value>>().saturating_add(list_len.saturating_mul(size_of::<Value>()));
        if !arena.charge(bytes) {
            return std::ptr::null_mut();
        }
        if list_len <= NATIVE_INLINE_LIST_ITEMS {
            let source = unsafe { std::slice::from_raw_parts(descriptor.data, list_len) };
            arena.record_list_set_copy(list_len, bytes);
            return arena.allocate_inline_int(source, index, value);
        }
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        let mut copied = unsafe { std::slice::from_raw_parts(descriptor.data, list_len) }.to_vec();
        copied[index] = value;
        arena.record_list_set_copy(list_len, bytes);
        let storage_id = arena.int_storage.len();
        arena.int_storage.push(copied);
        arena.int_lists.push(Box::new(NativeIntList {
            data: arena.int_storage.last_mut().unwrap().as_mut_ptr(),
            len: list_len,
            storage_id,
            owned: true,
            copy_on_write: false,
            inline_storage: false,
            row: ROW_FREE,
            inline: [0; NATIVE_INLINE_LIST_ITEMS],
        }));
        (&mut **arena.int_lists.last_mut().unwrap() as *mut NativeIntList).cast()
    }
}

#[cfg(test)]
unsafe extern "C" fn native_list_set(
    arena: *mut NativeListArena,
    list: *mut std::ffi::c_void,
    index: i64,
    value: i64,
    item_kind: i64,
    always_copy: i64,
) -> *mut std::ffi::c_void {
    match (item_kind, always_copy == 0) {
        (NATIVE_LIST_FLOAT_KIND, true) => unsafe {
            native_list_set_impl::<NATIVE_LIST_FLOAT_KIND, false>(arena, list, index, value)
        },
        (NATIVE_LIST_INT_KIND, true) => unsafe {
            native_list_set_impl::<NATIVE_LIST_INT_KIND, false>(arena, list, index, value)
        },
        (NATIVE_LIST_BOOL_KIND, true) => unsafe {
            native_list_set_impl::<NATIVE_LIST_BOOL_KIND, false>(arena, list, index, value)
        },
        (NATIVE_LIST_FLOAT_KIND, false) => unsafe {
            native_list_set_impl::<NATIVE_LIST_FLOAT_KIND, true>(arena, list, index, value)
        },
        (NATIVE_LIST_INT_KIND, false) => unsafe {
            native_list_set_impl::<NATIVE_LIST_INT_KIND, true>(arena, list, index, value)
        },
        (NATIVE_LIST_BOOL_KIND, false) => unsafe {
            native_list_set_impl::<NATIVE_LIST_BOOL_KIND, true>(arena, list, index, value)
        },
        _ => std::ptr::null_mut(),
    }
}

macro_rules! native_list_set_entry {
    ($name:ident, $item_kind:ident, $always_copy:literal) => {
        unsafe extern "C" fn $name(
            arena: *mut NativeListArena,
            list: *mut std::ffi::c_void,
            index: i64,
            value: i64,
        ) -> *mut std::ffi::c_void {
            unsafe { native_list_set_impl::<$item_kind, $always_copy>(arena, list, index, value) }
        }
    };
}

native_list_set_entry!(native_list_set_float_copy, NATIVE_LIST_FLOAT_KIND, true);
native_list_set_entry!(native_list_set_int_copy, NATIVE_LIST_INT_KIND, true);
native_list_set_entry!(native_list_set_bool_copy, NATIVE_LIST_BOOL_KIND, true);
native_list_set_entry!(native_list_set_float_local, NATIVE_LIST_FLOAT_KIND, false);
native_list_set_entry!(native_list_set_int_local, NATIVE_LIST_INT_KIND, false);
native_list_set_entry!(native_list_set_bool_local, NATIVE_LIST_BOOL_KIND, false);

/// `set xs = list_push(xs, value)` on a list local machine code owns: appends in place and
/// charges what the interpreter charges (`Op::ListPushLocal`): nothing while the list's buffer has
/// room, and a fresh buffer of twice the capacity (at least four) when it is full. The buffer here
/// is a `Vec` grown by the same rule as the interpreter's, so a list that was built the same way
/// has the same capacity in both tiers.
///
/// A list that is not marked owned is a constant or part of one, which the interpreter finds held
/// twice: the push makes the local a copy, charged as one.
///
/// Returns the list the local holds after the push. Returns 0 when nothing was changed, and the
/// function runs again in the interpreter, which raises whatever error applies: a full list, a
/// value outside the limits, or an allocation the budget refuses.
/// Room for `spare` more items in a list that grows by less than doubling near the memory
/// limit. A failure leaves the list to grow as it does.
#[cold]
#[inline(never)]
fn reserve_spare<T>(storage: &mut Vec<T>, spare: usize) {
    let _ = storage.try_reserve_exact(spare);
}

unsafe extern "C" fn native_list_push(
    arena: *mut NativeListArena,
    list: *mut std::ffi::c_void,
    value: i64,
    kind: i64,
) -> i64 {
    if arena.is_null() || list.is_null() {
        return 0;
    }
    let arena = unsafe { &mut *arena };
    // SAFETY: every kind of list descriptor has the mark at the same place.
    let list = if unsafe { (*list.cast::<NativeIntList>()).owned } {
        list
    } else {
        let rows = kind == NATIVE_LIST_HANDLE_KIND && is_native_list(arena, value);
        // SAFETY: the list is one the arena or the program holds.
        match unsafe { native_list_shared_copy(arena, list as i64, kind, rows) } {
            Some(copy) => copy as usize as *mut std::ffi::c_void,
            None => return 0,
        }
    };
    let handle = list as i64;
    let Some(limits) = arena.runtime_context.as_ref().map(|context| {
        (
            context.limits.max_integer_digits,
            context.limits.max_text_bytes,
        )
    }) else {
        return 0;
    };
    let max_items = arena.max_collection_items;
    // The bytes the interpreter charges for this push: a new buffer when the list is full, none
    // otherwise. `element` is the size of an item in the interpreter's representation.
    // A list a closure also holds is copied first, as the interpreter copies a list with two
    // holders: a fresh buffer of twice the old capacity is charged whether or not it was full.
    let growth = |len: usize, capacity: usize, vec_bytes: usize, element: usize, shared: bool| {
        if shared || capacity == len {
            let grown = capacity.saturating_mul(2).max(len.saturating_add(1)).max(4);
            vec_bytes.saturating_add(grown.saturating_mul(element))
        } else {
            0
        }
    };
    match kind {
        NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
            if kind == NATIVE_LIST_BOOL_KIND && value != 0 && value != 1 {
                return 0;
            }
            if kind == NATIVE_LIST_INT_KIND
                && limits.0 < 19
                && BigInt::from_i64(value).exceeds_digits(limits.0)
            {
                return 0;
            }
            let descriptor = unsafe { &mut *(list.cast::<NativeIntList>()) };
            if !descriptor.owned || descriptor.len >= max_items {
                return 0;
            }
            let len = descriptor.len;
            let capacity = if descriptor.inline_storage {
                len
            } else {
                match arena.int_storage.get(descriptor.storage_id) {
                    Some(storage) if storage.len() == len => storage.capacity(),
                    _ => return 0,
                }
            };
            let bytes = growth(
                len,
                capacity,
                size_of::<Vec<Value>>(),
                size_of::<Value>(),
                descriptor.copy_on_write,
            );
            if bytes != 0 && !arena.charge(bytes) {
                // Near the limit a large list grows by less than doubling. Such a list has
                // storage of its own, which takes the smaller step and the item here, so the
                // push that needs no charge goes straight on below.
                if descriptor.copy_on_write || descriptor.inline_storage {
                    return 0;
                }
                let Some(more) = arena.charge_reduced_growth(capacity, size_of::<Value>()) else {
                    return 0;
                };
                let storage = &mut arena.int_storage[descriptor.storage_id];
                reserve_spare(storage, more);
                storage.push(value);
                descriptor.data = storage.as_mut_ptr();
                descriptor.len = storage.len();
                return handle;
            }
            if descriptor.copy_on_write {
                // The copy the interpreter makes holds exactly the items, and the push grows it.
                if !descriptor.inline_storage {
                    let storage = &mut arena.int_storage[descriptor.storage_id];
                    *storage = storage.clone();
                }
                descriptor.copy_on_write = false;
            }
            if descriptor.inline_storage {
                if arena.int_storage.try_reserve(1).is_err() {
                    return 0;
                }
                let mut moved = Vec::with_capacity(len);
                moved.extend_from_slice(&descriptor.inline[..len]);
                descriptor.storage_id = arena.int_storage.len();
                descriptor.inline_storage = false;
                arena.int_storage.push(moved);
            }
            let storage = &mut arena.int_storage[descriptor.storage_id];
            storage.push(value);
            descriptor.data = storage.as_mut_ptr();
            descriptor.len = storage.len();
            handle
        }
        NATIVE_LIST_FLOAT_KIND => {
            let Some(item) = Float64::new(f64::from_bits(value as u64)) else {
                return 0;
            };
            let descriptor = unsafe { &mut *(list.cast::<NativeFloatList>()) };
            if !descriptor.owned || descriptor.len >= max_items {
                return 0;
            }
            let len = descriptor.len;
            let capacity = if descriptor.inline_storage {
                len
            } else {
                match arena.float_storage.get(descriptor.storage_id) {
                    Some(storage) if storage.len() == len => storage.capacity(),
                    _ => return 0,
                }
            };
            // A list the interpreter holds as boxed values is charged for boxed values.
            let boxed = arena
                .boxed_float_lists
                .contains(&(list as *const NativeFloatList as usize));
            let float_item = if boxed {
                size_of::<Value>()
            } else {
                size_of::<Float64>()
            };
            let bytes = if boxed {
                growth(
                    len,
                    capacity,
                    size_of::<Vec<Value>>(),
                    size_of::<Value>(),
                    descriptor.copy_on_write,
                )
            } else {
                growth(
                    len,
                    capacity,
                    size_of::<Vec<Float64>>(),
                    size_of::<Float64>(),
                    descriptor.copy_on_write,
                )
            };
            if bytes != 0 && !arena.charge(bytes) {
                // Near the limit a large list grows by less than doubling. Such a list has
                // storage of its own, which takes the smaller step and the item here, so the
                // push that needs no charge goes straight on below.
                if descriptor.copy_on_write || descriptor.inline_storage {
                    return 0;
                }
                let Some(more) = arena.charge_reduced_growth(capacity, float_item) else {
                    return 0;
                };
                let storage = &mut arena.float_storage[descriptor.storage_id];
                reserve_spare(storage, more);
                storage.push(item);
                descriptor.data = storage.as_mut_ptr().cast::<u64>();
                descriptor.len = storage.len();
                return handle;
            }
            if descriptor.copy_on_write {
                // The copy the interpreter makes holds exactly the items, and the push grows it.
                if !descriptor.inline_storage {
                    let storage = &mut arena.float_storage[descriptor.storage_id];
                    *storage = storage.clone();
                }
                descriptor.copy_on_write = false;
            }
            if descriptor.inline_storage {
                if arena.float_storage.try_reserve(1).is_err() {
                    return 0;
                }
                let mut moved = Vec::with_capacity(len);
                moved.extend(descriptor.inline[..len].iter().map(|bits| {
                    Float64::new(f64::from_bits(*bits)).expect("a stored Float64 is finite")
                }));
                descriptor.storage_id = arena.float_storage.len();
                descriptor.inline_storage = false;
                arena.float_storage.push(moved);
            }
            let storage = &mut arena.float_storage[descriptor.storage_id];
            storage.push(item);
            descriptor.data = storage.as_mut_ptr().cast::<u64>();
            descriptor.len = storage.len();
            handle
        }
        NATIVE_LIST_HANDLE_KIND | NATIVE_LIST_RECORD_KIND.. => {
            // A record of scalars: the list keeps the arena's copy of its words as the item.
            // (The copy is made once the push is known to succeed, so a refused push leaves
            // nothing behind in the arena.)
            let record_index = if kind >= NATIVE_LIST_RECORD_KIND {
                let Ok(record_index) = usize::try_from(kind - NATIVE_LIST_RECORD_KIND) else {
                    return 0;
                };
                Some(record_index)
            } else {
                None
            };
            let mut pushed_row = false;
            if record_index.is_none() {
                match handle_item(arena, value) {
                    Some(list) => pushed_row = list,
                    None => return 0,
                }
            }
            let descriptor = unsafe { &mut *(list.cast::<NativeHandleList>()) };
            if !descriptor.owned || descriptor.len >= max_items {
                return 0;
            }
            let len = descriptor.len;
            let capacity = if descriptor.inline_storage {
                len
            } else {
                match arena.handle_storage.get(descriptor.storage_id) {
                    Some(storage) if storage.len() == len => storage.capacity(),
                    _ => return 0,
                }
            };
            let bytes = growth(
                len,
                capacity,
                size_of::<Vec<Value>>(),
                size_of::<Value>(),
                descriptor.copy_on_write,
            );
            if bytes != 0 && !arena.charge(bytes) {
                // Near the limit a large list grows by less than doubling. Such a list has
                // storage of its own, which takes the smaller step and the item here, so the
                // push that needs no charge goes straight on below.
                if descriptor.copy_on_write || descriptor.inline_storage {
                    return 0;
                }
                let Some(more) = arena.charge_reduced_growth(capacity, size_of::<Value>()) else {
                    return 0;
                };
                reserve_spare(&mut arena.handle_storage[descriptor.storage_id], more);
                let value = match record_index {
                    Some(record_index) => {
                        match arena.store_native_record_copy(value, record_index) {
                            Some(handle) => handle,
                            None => return 0,
                        }
                    }
                    None => value,
                };
                let storage = &mut arena.handle_storage[descriptor.storage_id];
                storage.push(value);
                descriptor.data = storage.as_mut_ptr();
                descriptor.len = storage.len();
                if pushed_row {
                    arena.row_enters(value);
                }
                return handle;
            }
            let value = match record_index {
                Some(record_index) => match arena.store_native_record_copy(value, record_index) {
                    Some(handle) => handle,
                    None => return 0,
                },
                None => value,
            };
            if descriptor.copy_on_write {
                // The copy the interpreter makes holds exactly the items, and the push grows it.
                if !descriptor.inline_storage {
                    let storage = &mut arena.handle_storage[descriptor.storage_id];
                    *storage = storage.clone();
                }
                descriptor.copy_on_write = false;
            }
            if descriptor.inline_storage {
                if arena.handle_storage.try_reserve(1).is_err() {
                    return 0;
                }
                let mut moved = Vec::with_capacity(len);
                moved.extend_from_slice(&descriptor.inline[..len]);
                descriptor.storage_id = arena.handle_storage.len();
                descriptor.inline_storage = false;
                arena.handle_storage.push(moved);
            }
            let storage = &mut arena.handle_storage[descriptor.storage_id];
            storage.push(value);
            descriptor.data = storage.as_mut_ptr();
            descriptor.len = storage.len();
            // A row pushed into the list is held by it too: the interpreter finds two holders
            // from now on, so nothing updates the row in place.
            if pushed_row {
                arena.row_enters(value);
            }
            handle
        }
        _ => 0,
    }
}

/// Whether `value` is a list machine code made.
fn is_native_list(arena: &NativeListArena, value: i64) -> bool {
    arena.int_list(value).is_some()
        || arena.float_list(value).is_some()
        || arena.handle_list(value).is_some()
}

/// Whether what the handle `value` names is a list machine code made, where a list may hold it:
/// such a list, whose items were checked when they were made, a text within the limit, an array
/// the arena holds, or a record the arena holds as a value (one with a Text, Array or other field
/// that is not a block of words) or a map the interpreter would store. `None` for anything else.
fn handle_item(arena: &NativeListArena, value: i64) -> Option<bool> {
    let Some(item) = arena.constant_value(value).or_else(|| arena.value(value)) else {
        return is_native_list(arena, value).then_some(true);
    };
    let limits = &arena.runtime_context.as_ref()?.limits;
    let fits = match item {
        Value::Text(text) => text.len() <= limits.max_text_bytes,
        Value::Array(_) => true,
        Value::Record(_, _) | Value::Map(_) | Value::Bytes(_) => {
            guion_vm_core::stored_limit_error(item, limits, Span::default()).is_none()
        }
        _ => false,
    };
    fits.then_some(false)
}

/// `set xs[index] = value` on a list of texts or records: in place when the list is marked owned,
/// and otherwise on a copy, charged as the interpreter charges it. Returns the list the local
/// holds after it, or 0 when the interpreter must run the function.
///
/// SAFETY: `list` is a list of handles the arena or the program holds.
unsafe fn native_list_set_handle(
    arena: &mut NativeListArena,
    list: i64,
    index: i64,
    value: i64,
    kind: i64,
) -> Option<i64> {
    // SAFETY: as above.
    let header = unsafe { native_list_header(arena, list, NATIVE_LIST_HANDLE_KIND) }?;
    let index = usize::try_from(index)
        .ok()
        .filter(|index| *index < header.len)?;
    let record = (kind >= NATIVE_LIST_RECORD_KIND)
        .then(|| usize::try_from(kind - NATIVE_LIST_RECORD_KIND).ok())
        .flatten();
    if record.is_none() {
        handle_item(arena, value)?;
    }
    let sole = header.owned && !header.copy_on_write;
    let bytes =
        size_of::<Vec<Value>>().saturating_add(header.len.saturating_mul(size_of::<Value>()));
    if !sole && !arena.charge(bytes) {
        return None;
    }
    arena.record_list_set_operation();
    let value = match record {
        // The list keeps the arena's copy of the record's words.
        // The one it replaces stays in the arena until a safepoint, so it counts towards one.
        Some(record) => {
            let kept = arena.store_native_record_copy(value, record)?;
            // SAFETY: the arena's own copy, just made.
            let words = unsafe { (*(kept as usize as *const NativeRecord)).len };
            arena.count_row_copy(words.saturating_add(2));
            kept
        }
        None => value,
    };
    if sole {
        // SAFETY: `index` is below the descriptor's length, and the list is the arena's own.
        unsafe { row_header(list).data.add(index).write(value) };
        return Some(list);
    }
    arena.record_list_set_copy(header.len, bytes);
    // SAFETY: nothing has changed the list since its header was read.
    let mut words = unsafe { header.words() };
    words[index] = value;
    native_store_updated_list(arena, NATIVE_LIST_HANDLE_KIND, false, words)
}

/// A list of the arena's own with the items of `list` and the room the interpreter's has, marked
/// as held by something else too, so that the push that follows charges what the interpreter
/// charges for a list with two holders. Nothing is charged here. `rows` says that its items are
/// rows of numbers, which a second list holds from then on.
///
/// SAFETY: `list` is a descriptor of `kind` the arena or the program holds.
unsafe fn native_list_shared_copy(
    arena: &mut NativeListArena,
    list: i64,
    kind: i64,
    rows: bool,
) -> Option<i64> {
    let kind = kind.min(NATIVE_LIST_HANDLE_KIND);
    let header = unsafe { native_list_header(arena, list, kind) }?;
    // SAFETY: nothing has changed the list since its header was read.
    let words = unsafe { header.words() };
    let boxed = kind == NATIVE_LIST_FLOAT_KIND && header.value_list;
    macro_rules! copy {
        ($lists:ident, $storage:ident, $descriptor:ident, $item:expr) => {{
            let mut items = Vec::new();
            items
                .try_reserve_exact(header.capacity.max(header.len))
                .ok()?;
            for word in &words {
                items.push($item(*word)?);
            }
            arena.$storage.try_reserve(1).ok()?;
            arena.$lists.try_reserve(1).ok()?;
            let storage_id = arena.$storage.len();
            arena.$storage.push(items);
            let data = arena.$storage.last_mut()?.as_mut_ptr().cast();
            arena.$lists.push(Box::new($descriptor {
                data,
                len: header.len,
                storage_id,
                owned: true,
                copy_on_write: true,
                inline_storage: false,
                row: ROW_FREE,
                inline: [0; NATIVE_INLINE_LIST_ITEMS],
            }));
            let stored = arena.$lists.last_mut()?;
            (&mut **stored as *mut $descriptor) as usize
        }};
    }
    let address = match kind {
        NATIVE_LIST_FLOAT_KIND => copy!(float_lists, float_storage, NativeFloatList, |word| {
            Float64::new(f64::from_bits(word as u64))
        }),
        NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
            copy!(int_lists, int_storage, NativeIntList, Some)
        }
        _ => {
            if rows {
                arena.share_rows(&words);
            }
            copy!(handle_lists, handle_storage, NativeHandleList, Some)
        }
    };
    if boxed {
        arena.boxed_float_lists.insert(address);
    }
    i64::try_from(address).ok()
}

/// `NativeListArena::array_f64_target` for machine code.
unsafe extern "C" fn native_array_f64_target(
    arena: *mut NativeListArena,
    view: i64,
    flags: i64,
    site: i64,
) -> i64 {
    // SAFETY: machine code passes the arena of the running invocation.
    let Some(arena) = (unsafe { arena.as_mut() }) else {
        return 0;
    };
    arena.array_f64_target(view, flags, site)
}

/// `NativeListArena::array_f64_raise` for machine code.
unsafe extern "C" fn native_array_f64_raise(
    arena: *mut NativeListArena,
    view: i64,
    function: i64,
    site: i64,
) -> i64 {
    // SAFETY: as above.
    let Some(arena) = (unsafe { arena.as_mut() }) else {
        return 0;
    };
    arena.array_f64_raise(view, function, site)
}

/// `NativeListArena::array_release` (`held` < 0) or `array_release_replaced` for machine code.
unsafe extern "C" fn native_array_release(
    arena: *mut NativeListArena,
    view: i64,
    held: i64,
) -> i64 {
    // SAFETY: as above.
    if let Some(arena) = unsafe { arena.as_mut() } {
        if held < 0 {
            arena.array_release(view);
        } else {
            arena.array_release_replaced(view, held);
        }
    }
    0
}

/// `array_sum` of `len` `f64` elements at `data`, for an array too long for machine code's own
/// loop: the kernel's order of additions.
unsafe extern "C" fn native_array_sum_f64(data: *const f64, len: i64) -> f64 {
    let Ok(len) = usize::try_from(len) else {
        return f64::NAN;
    };
    if data.is_null() {
        return 0.0;
    }
    // SAFETY: machine code passes a live array view's buffer and its element count.
    let items = unsafe { std::slice::from_raw_parts(data, len) };
    guion_vm_core::array::native_kernels::sum_f64(items)
}

/// What `native_list_push_value` and `native_list_set_value` read of a list descriptor: its
/// items as words, the room its buffer has, and the marks that say who holds it. All three
/// descriptor layouts agree up to `inline`.
struct NativeListHeader {
    len: usize,
    capacity: usize,
    owned: bool,
    copy_on_write: bool,
    /// The interpreter holds this list as boxed values (`Value::List`), not as packed floats.
    value_list: bool,
    data: *const i64,
}

impl NativeListHeader {
    /// A copy of the items, with room for exactly them.
    ///
    /// SAFETY: the arena still holds the list as it was when this was read.
    unsafe fn words(&self) -> Vec<i64> {
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        unsafe { std::slice::from_raw_parts(self.data, self.len) }.to_vec()
    }
}

/// Reads the list `list` of `kind` (see `NATIVE_LIST_*_KIND`) for an update that hands back a
/// list. `None` for a handle this cannot read.
///
/// SAFETY: `list` is a descriptor of that kind the arena holds.
unsafe fn native_list_header(
    arena: &NativeListArena,
    list: i64,
    kind: i64,
) -> Option<NativeListHeader> {
    if list == 0 {
        return None;
    }
    let (len, storage_id, owned, copy_on_write, inline_storage, data) = match kind {
        NATIVE_LIST_FLOAT_KIND => {
            let descriptor = unsafe { &*(list as usize as *const NativeFloatList) };
            (
                descriptor.len,
                descriptor.storage_id,
                descriptor.owned,
                descriptor.copy_on_write,
                descriptor.inline_storage,
                descriptor.data.cast::<i64>().cast_const(),
            )
        }
        NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
            let descriptor = unsafe { &*(list as usize as *const NativeIntList) };
            (
                descriptor.len,
                descriptor.storage_id,
                descriptor.owned,
                descriptor.copy_on_write,
                descriptor.inline_storage,
                descriptor.data.cast_const(),
            )
        }
        NATIVE_LIST_HANDLE_KIND => {
            let descriptor = unsafe { &*(list as usize as *const NativeHandleList) };
            (
                descriptor.len,
                descriptor.storage_id,
                descriptor.owned,
                descriptor.copy_on_write,
                descriptor.inline_storage,
                descriptor.data.cast_const(),
            )
        }
        _ => return None,
    };
    let capacity = if inline_storage {
        arena.unstored_list_capacity(list, len)
    } else {
        match kind {
            NATIVE_LIST_FLOAT_KIND => {
                let storage = arena.float_storage.get(storage_id)?;
                (storage.len() == len).then(|| storage.capacity())?
            }
            NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
                let storage = arena.int_storage.get(storage_id)?;
                (storage.len() == len).then(|| storage.capacity())?
            }
            _ => {
                let storage = arena.handle_storage.get(storage_id)?;
                (storage.len() == len).then(|| storage.capacity())?
            }
        }
    };
    Some(NativeListHeader {
        len,
        capacity,
        owned,
        copy_on_write,
        value_list: kind != NATIVE_LIST_FLOAT_KIND || arena.float_list_is_boxed(list),
        data,
    })
}

/// Whether `value` may be stored as an item of a list of `kind`, as the interpreter checks a
/// stored value (`stored_limit_error`): a Bool is 0 or 1, an Int within the digit limit, a
/// Float64 finite, a Text within the text limit.
fn native_list_item_fits(arena: &NativeListArena, kind: i64, value: i64) -> bool {
    let Some(limits) = arena
        .runtime_context
        .as_ref()
        .map(|context| &context.limits)
    else {
        return false;
    };
    match kind {
        NATIVE_LIST_BOOL_KIND => value == 0 || value == 1,
        NATIVE_LIST_INT_KIND => {
            limits.max_integer_digits >= 19
                || !BigInt::from_i64(value).exceeds_digits(limits.max_integer_digits)
        }
        NATIVE_LIST_FLOAT_KIND => Float64::new(f64::from_bits(value as u64)).is_some(),
        NATIVE_LIST_HANDLE_KIND => arena
            .constant_value(value)
            .or_else(|| arena.value(value))
            .is_some_and(
                |item| matches!(item, Value::Text(text) if text.len() <= limits.max_text_bytes),
            ),
        _ => false,
    }
}

/// Stores `words` (the items of a list of `kind` the interpreter would hold as `value_list` or
/// packed floats) as a new list the arena owns, with the room the `Vec` of words has.
fn native_store_updated_list(
    arena: &mut NativeListArena,
    kind: i64,
    value_list: bool,
    words: Vec<i64>,
) -> Option<i64> {
    match kind {
        // The interpreter packs a list of boxed floats it copied (`Value::from_list_items`).
        NATIVE_LIST_FLOAT_KIND if value_list => {
            arena.store_owned_list_words(words, &Type::Float64).ok()
        }
        NATIVE_LIST_FLOAT_KIND => {
            let mut floats = Vec::new();
            floats.try_reserve_exact(words.capacity()).ok()?;
            for word in &words {
                floats.push(Float64::new(f64::from_bits(*word as u64))?);
            }
            arena.float_storage.try_reserve(1).ok()?;
            arena.float_lists.try_reserve(1).ok()?;
            let storage_id = arena.float_storage.len();
            arena.float_storage.push(floats);
            let storage = arena.float_storage.last_mut()?;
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
            let address = (&*descriptor as *const NativeFloatList) as i64;
            arena.float_lists.push(descriptor);
            Some(address)
        }
        NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => {
            if arena.int_lists.try_reserve(1).is_err() || arena.int_storage.try_reserve(1).is_err()
            {
                return None;
            }
            arena.store_owned_int_words(words)
        }
        NATIVE_LIST_HANDLE_KIND => {
            let capacity = words.capacity();
            arena.store_owned_handle_words(words, capacity).ok()
        }
        _ => None,
    }
}

/// Appends `word` in place to the list `list` of `kind`, moving inline items to a buffer first.
/// The buffer grows by `Vec`'s rule, as the interpreter's does.
///
/// SAFETY: `list` is a descriptor of that kind the arena holds.
unsafe fn native_list_append_in_place(
    arena: &mut NativeListArena,
    list: i64,
    kind: i64,
    word: i64,
) -> Option<()> {
    macro_rules! append {
        ($descriptor:ty, $storage:ident, $item:expr, $cast:expr) => {{
            let descriptor = unsafe { &mut *(list as usize as *mut $descriptor) };
            if descriptor.inline_storage {
                arena.$storage.try_reserve(1).ok()?;
                let len = descriptor.len;
                let mut moved = Vec::new();
                moved.try_reserve_exact(len).ok()?;
                for bits in &descriptor.inline[..len] {
                    moved.push($item(*bits as i64)?);
                }
                descriptor.storage_id = arena.$storage.len();
                descriptor.inline_storage = false;
                arena.$storage.push(moved);
            }
            let storage = arena.$storage.get_mut(descriptor.storage_id)?;
            storage.try_reserve(1).ok()?;
            storage.push($item(word)?);
            descriptor.data = $cast(storage.as_mut_ptr());
            descriptor.len = storage.len();
            Some(())
        }};
    }
    match kind {
        NATIVE_LIST_FLOAT_KIND => append!(
            NativeFloatList,
            float_storage,
            |bits: i64| Float64::new(f64::from_bits(bits as u64)),
            |pointer: *mut Float64| pointer.cast::<u64>()
        ),
        NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => append!(
            NativeIntList,
            int_storage,
            |bits: i64| Some(bits),
            |pointer: *mut i64| pointer
        ),
        NATIVE_LIST_HANDLE_KIND => append!(
            NativeHandleList,
            handle_storage,
            |bits: i64| Some(bits),
            |pointer: *mut i64| pointer
        ),
        _ => None,
    }
}

/// `list_push(xs, value)` that hands back a list (`Op::ListPush`), decided as the interpreter
/// decides it: a non-empty list (or a list of packed floats) nothing else holds is extended in
/// place and the item is charged; any other is copied with room for the item, the copy charged,
/// and the copy has the room the interpreter's copy has. `held` is nonzero when this function
/// holds the list elsewhere (a local, or a value on its stack) or its holders cannot be followed;
/// the list's `owned` mark says nothing outside the function holds it.
///
/// Returns the list, or 0 when nothing was changed and the interpreter runs the function again
/// and raises whatever error applies (a full list, a value outside the limits, an allocation the
/// budget refuses).
unsafe extern "C" fn native_list_push_value(
    arena: *mut NativeListArena,
    list: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    if arena.is_null() {
        return 0;
    }
    let arena = unsafe { &mut *arena };
    if kind == native_backend::NATIVE_LIST_COPIED_HANDLE_KIND {
        return arena.push_copied_handle_list(list, value).unwrap_or(0);
    }
    if !native_list_item_fits(arena, kind, value) {
        return 0;
    }
    let Some(header) = (unsafe { native_list_header(arena, list, kind) }) else {
        return 0;
    };
    let max_items = arena.max_collection_items;
    if header.len >= max_items {
        return 0;
    }
    let sole = held == 0 && header.owned && !header.copy_on_write;
    if sole && (!header.value_list || header.len > 0) {
        let item = if header.value_list {
            size_of::<Value>()
        } else {
            size_of::<Float64>()
        };
        if !arena.charge(item) {
            return 0;
        }
        if unsafe { native_list_append_in_place(arena, list, kind, value) }.is_none() {
            return 0;
        }
        arena.entry_lists_changed = true;
        return list;
    }
    let (vec_bytes, item) = if header.value_list {
        (size_of::<Vec<Value>>(), size_of::<Value>())
    } else {
        (size_of::<Vec<Float64>>(), size_of::<Float64>())
    };
    let bytes = vec_bytes.saturating_add(header.len.saturating_add(1).saturating_mul(item));
    // The copy holds exactly the items, and the push grows it.
    // SAFETY: nothing has changed the list since its header was read.
    let mut words = unsafe { header.words() };
    debug_assert_eq!(words.capacity(), header.len);
    let _ = header.capacity;
    if words.try_reserve(1).is_err() || !arena.charge(bytes) {
        return 0;
    }
    words.push(value);
    native_store_updated_list(arena, kind, header.value_list, words).unwrap_or(0)
}

/// `set xs = list_push(xs, v)` on a list local of `Int`, `Bool`, `Float64` or `Text`
/// (`Op::ListPushLocal`) whose
/// holders machine code counts at run time (`native_backend::counted_list_push_local`): the
/// interpreter's push on its local, decided as the interpreter decides it. A list nothing else
/// holds (`held` is 0 and the list is marked owned) is appended to in place, charged as
/// `native_list_push` charges; any other is copied first, as `Shared::make_mut` copies a list
/// with a second holder, charged as the interpreter charges a push to a shared list (a buffer of
/// twice the old capacity), and the copy is a new list the local then holds. Returns the list
/// the local holds after the push, or 0 when nothing was changed and the interpreter runs the
/// function again.
unsafe extern "C" fn native_list_push_local_counted(
    arena: *mut NativeListArena,
    list: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    if arena.is_null()
        || list == 0
        || !matches!(
            kind,
            NATIVE_LIST_INT_KIND
                | NATIVE_LIST_BOOL_KIND
                | NATIVE_LIST_FLOAT_KIND
                | NATIVE_LIST_HANDLE_KIND
        )
    {
        return 0;
    }
    // SAFETY: a list local holds a live descriptor of its kind.
    let owned = match kind {
        NATIVE_LIST_FLOAT_KIND => unsafe { (*(list as usize as *const NativeFloatList)).owned },
        NATIVE_LIST_HANDLE_KIND => unsafe { (*(list as usize as *const NativeHandleList)).owned },
        _ => unsafe { (*(list as usize as *const NativeIntList)).owned },
    };
    if held == 0 && owned {
        // SAFETY: as above; `native_list_push` handles a list a closure also holds.
        return unsafe {
            native_list_push(arena, list as usize as *mut std::ffi::c_void, value, kind)
        };
    }
    let arena = unsafe { &mut *arena };
    if !native_list_item_fits(arena, kind, value) {
        return 0;
    }
    let Some(header) = (unsafe { native_list_header(arena, list, kind) }) else {
        return 0;
    };
    if header.len >= arena.max_collection_items {
        return 0;
    }
    let grown = header
        .capacity
        .saturating_mul(2)
        .max(header.len.saturating_add(1))
        .max(4);
    // A list of `Float64` the interpreter holds as boxed values stays boxed when it is copied
    // for a push, which no list of the arena's is: the interpreter makes that copy.
    if kind == NATIVE_LIST_FLOAT_KIND && header.value_list {
        return 0;
    }
    let bytes = if header.value_list {
        size_of::<Vec<Value>>().saturating_add(grown.saturating_mul(size_of::<Value>()))
    } else {
        size_of::<Vec<Float64>>().saturating_add(grown.saturating_mul(size_of::<Float64>()))
    };
    // The copy holds exactly the items, and the push grows it as the interpreter's copy grows.
    // SAFETY: nothing has changed the list since its header was read.
    let mut words = unsafe { header.words() };
    if words.try_reserve(1).is_err() || !arena.charge(bytes) {
        return 0;
    }
    words.push(value);
    native_store_updated_list(arena, kind, header.value_list, words).unwrap_or(0)
}

/// `list_set(xs, index, value)` that hands back a list (`Op::ListSet`), decided as the
/// interpreter decides it: a list nothing else holds is updated in place, any other copied and
/// the copy charged. `held` is as for `native_list_push_value`. Returns the list, or 0 when
/// nothing was changed and the interpreter runs the function again.
unsafe extern "C" fn native_list_set_value(
    arena: *mut NativeListArena,
    list: i64,
    index: i64,
    value: i64,
    kind: i64,
    held: i64,
) -> i64 {
    if arena.is_null() || index < 0 {
        return 0;
    }
    let arena = unsafe { &mut *arena };
    let Some(header) = (unsafe { native_list_header(arena, list, kind) }) else {
        return 0;
    };
    let Ok(index) = usize::try_from(index) else {
        return 0;
    };
    if index >= header.len {
        return 0;
    }
    arena.record_list_set_operation();
    if !native_list_item_fits(arena, kind, value) {
        return 0;
    }
    if held == 0 && header.owned && !header.copy_on_write {
        let data = match kind {
            NATIVE_LIST_FLOAT_KIND => unsafe {
                (*(list as usize as *mut NativeFloatList))
                    .data
                    .cast::<i64>()
            },
            NATIVE_LIST_INT_KIND | NATIVE_LIST_BOOL_KIND => unsafe {
                (*(list as usize as *mut NativeIntList)).data
            },
            _ => return 0,
        };
        // SAFETY: `index` is below the descriptor's length.
        unsafe { *data.add(index) = value };
        arena.entry_lists_changed = true;
        return list;
    }
    let item = if header.value_list {
        size_of::<Value>()
    } else {
        size_of::<Float64>()
    };
    let vec_bytes = if header.value_list {
        size_of::<Vec<Value>>()
    } else {
        size_of::<Vec<Float64>>()
    };
    let bytes = vec_bytes.saturating_add(header.len.saturating_mul(item));
    if !arena.charge(bytes) {
        return 0;
    }
    arena.record_list_set_copy(header.len, bytes);
    // SAFETY: nothing has changed the list since its header was read.
    let mut words = unsafe { header.words() };
    words[index] = value;
    native_store_updated_list(arena, kind, header.value_list, words).unwrap_or(0)
}

/// Runs a higher-order operation over a list for machine code: the same code the interpreter
/// runs, with the list and the function value read from the arena. `site` names the
/// instruction (function index in the high half, instruction index in the low half) and `types`
/// the element type in its low byte and, in the next, the type the result carries (the
/// accumulator, what a map produces); both are scalar bridge tags.
///
/// Returns 0 with the result word and the steps the elements used in `out`. Returns 1 when
/// nothing ran, and the interpreter then runs the whole instruction. Returns 2 when the
/// operation failed: the error is in the arena. Returns 3
/// when the elements ran and the result is not a machine word (an Int past 64 bits): `out`
/// holds a handle to the result in the arena and the steps the elements used, and the
/// interpreter carries on after the instruction with that result, so nothing is run twice and
/// nothing is handed back.
///
/// The elements run only when the target and everything it calls is effect free (see
/// `native_backend::effect_free_functions`). A decline for a reason that holds on every later
/// call (effects in the target, a list that is not an int or float list, a worker budget) also
/// sets `decline_persists` on the arena, and the instance then starts the function in the
/// interpreter.
unsafe extern "C" fn native_higher_order(
    arena: *mut NativeListArena,
    kind: i64,
    list: i64,
    initial: i64,
    function: i64,
    depth: i64,
    types: i64,
    site: i64,
    released: i64,
    out: *mut i64,
) -> i64 {
    if arena.is_null() || out.is_null() {
        return 1;
    }
    // SAFETY: the arena belongs to the native invocation making this call, and `out` has room
    // for two words.
    let arena = unsafe { &mut *arena };
    let out = unsafe { std::slice::from_raw_parts_mut(out, 2) };
    let progress = std::cell::Cell::new(HigherOrderProgress::default());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        native_higher_order_run(
            arena, kind, list, initial, function, depth, types, site, released, out, &progress,
        )
    }));
    match result {
        Ok(status) => status,
        Err(_) => {
            let progress = progress.get();
            if !progress.committed {
                // Nothing was taken from the budget yet: the interpreter runs the instruction.
                return 1;
            }
            // The fuel the function reserved has already gone back to the budget, and the
            // elements may have used some of it. Declining now would hand the same fuel back a
            // second time and run the elements again, so a panic after that point is raised as
            // an error, and the steps the elements used so far are counted for the function.
            let span = native_higher_order_span(arena, site).unwrap_or_default();
            arena.host_error = Some(RuntimeError::new(
                "R_NATIVE_BRIDGE",
                "native value bridge failed while executing a verified operation",
                span,
            ));
            let left = arena
                .runtime_context
                .as_ref()
                .map_or(progress.steps_before, |context| {
                    context.budget.remaining.load(Ordering::Relaxed)
                });
            out[1] = i64::try_from(progress.steps_before.saturating_sub(left)).unwrap_or(i64::MAX);
            2
        }
    }
}

/// What `native_higher_order_run` has done to the budget, kept outside it so a panic can be
/// told from before and after the point of no return.
#[derive(Clone, Copy, Default)]
struct HigherOrderProgress {
    /// The fuel the function reserved has been handed back to the budget.
    committed: bool,
    /// The budget's instruction count when the elements started.
    steps_before: u64,
}

/// The span of the instruction `site` names (function index in the high half, instruction index
/// in the low half).
fn native_higher_order_span(arena: &NativeListArena, site: i64) -> Option<Span> {
    let context = arena.runtime_context.as_ref()?;
    let function = usize::try_from(site >> 32).ok()?;
    let instruction = usize::try_from(site & 0xFFFF_FFFF).ok()?;
    Some(
        context
            .artifact
            .functions
            .get(function)?
            .code
            .get(instruction)?
            .span,
    )
}

/// A list of records held as values (records with a Text, list or Array field), read in place
/// by a raw batch: each element is passed as a borrowed handle (`NATIVE_BORROWED_HANDLE_BASE`)
/// naming an item of `items`, so no record is copied, dropped or stored for a call.
struct RecordView {
    /// The borrowed handle of each element, in list order.
    words: Vec<i64>,
    items: *const Value,
    len: usize,
    /// The handle of the first of `items` where machine code holds the list: a handle list of
    /// records among the arena's values, or among the program's constants. `None` where `items`
    /// are the interpreter's list.
    first_handle: Option<i64>,
}

impl RecordView {
    /// The element a borrowed handle names, as the caller held it: its handle, or a copy of the
    /// interpreter's value.
    fn position(&self, word: i64) -> Option<usize> {
        let (index, field) = NativeListArena::borrowed_parts(word)?;
        (field == 0 && index < self.len).then_some(index)
    }

    fn value_at(&self, index: usize) -> &Value {
        // SAFETY: `index < len`, and the items outlive the view without changing.
        unsafe { &*self.items.add(index) }
    }
}

/// The records of `list` read in place: the interpreter's list in the arena, or a handle list of
/// the arena's record values. `None` when the list is empty or held any other way.
fn value_record_view(arena: &NativeListArena, list: i64) -> Option<RecordView> {
    if let Some(Value::List(items)) = arena.value(list) {
        if items.is_empty() || !items.iter().all(|item| matches!(item, Value::Record(_, _))) {
            return None;
        }
        let words = (0..items.len())
            .map(NativeListArena::borrowed_handle)
            .collect::<Option<Vec<_>>>()?;
        return Some(RecordView {
            words,
            items: items.as_ptr(),
            len: items.len(),
            first_handle: None,
        });
    }
    let descriptor = arena.handle_list(list)?;
    if descriptor.len == 0 {
        return None;
    }
    // SAFETY: a descriptor's data holds `len` words while the arena lives, and nothing changes
    // the list while the batch runs.
    let handles: &[i64] =
        unsafe { std::slice::from_raw_parts(descriptor.data as *const i64, descriptor.len) };
    let (values, first_handle) = if handles[0] >= NATIVE_CONSTANT_HANDLE_BASE {
        (arena.constant_values(), NATIVE_CONSTANT_HANDLE_BASE)
    } else {
        (arena.values.as_slice(), 1)
    };
    let mut words = Vec::with_capacity(handles.len());
    for handle in handles {
        let index = usize::try_from(handle.checked_sub(first_handle)?).ok()?;
        if !matches!(values.get(index), Some(Value::Record(_, _))) {
            return None;
        }
        words.push(NativeListArena::borrowed_handle(index)?);
    }
    Some(RecordView {
        words,
        items: values.as_ptr(),
        len: values.len(),
        first_handle: Some(first_handle),
    })
}

/// The records a raw batch over `view` kept or ordered (`words`, borrowed handles), stored in
/// the caller's arena in the form the list came in: the caller's own handles for machine code's
/// list, copies of the values (as the interpreter makes) for the interpreter's. `capacity` is the
/// room the result has. `None` when the arena cannot hold it.
fn store_viewed_records(
    arena: &mut NativeListArena,
    view: &RecordView,
    words: &[i64],
    capacity: usize,
    record_index: usize,
) -> Option<i64> {
    let positions = words
        .iter()
        .map(|word| view.position(*word))
        .collect::<Option<Vec<_>>>()?;
    if let Some(first_handle) = view.first_handle {
        let mut kept = Vec::new();
        kept.try_reserve_exact(capacity.max(positions.len())).ok()?;
        for index in positions {
            kept.push(i64::try_from(index).ok()?.checked_add(first_handle)?);
        }
        arena.store_owned_handle_words(kept, capacity).ok()
    } else {
        let mut kept = Vec::with_capacity(capacity.max(positions.len()));
        kept.extend(positions.iter().map(|index| view.value_at(*index).clone()));
        arena.store_native_record_list(&Value::from_list_items(kept), record_index)
    }
}

#[allow(clippy::too_many_arguments)]
fn native_higher_order_run(
    arena: &mut NativeListArena,
    kind: i64,
    list: i64,
    initial: i64,
    function: i64,
    depth: i64,
    types: i64,
    site: i64,
    released: i64,
    out: &mut [i64],
    progress: &std::cell::Cell<HigherOrderProgress>,
) -> i64 {
    const DECLINED: i64 = 1;
    const RAISED: i64 = 2;
    const OVERFLOWED: i64 = 3;
    if kind >= native_backend::NATIVE_LIST_OP_SORT_BY {
        return native_list_op_run(
            arena, kind, list, initial, function, depth, types, site, released, out, progress,
        );
    }
    let (Some(kind), Ok(depth)) = (
        native_backend::native_higher_order_kind(kind),
        usize::try_from(depth),
    ) else {
        return DECLINED;
    };
    let Some(context) = arena.runtime_context.as_ref() else {
        return DECLINED;
    };
    let budget = Arc::clone(&context.budget);
    let artifact = Arc::clone(&context.artifact);
    // The item is a scalar, a record of scalars or a row (a list of Int, Float64, Bool or Text);
    // what a fold carries is a scalar, a map produces a scalar or a record, and what a filter
    // keeps is the item.
    let (Some(item_type), Some(carried_type)) = (
        native_backend::native_higher_order_tag_type(
            types & native_backend::NATIVE_HIGHER_ORDER_TAG_MASK,
            &artifact.records,
        ),
        native_backend::native_higher_order_tag_type(
            (types >> native_backend::NATIVE_HIGHER_ORDER_TAG_BITS)
                & native_backend::NATIVE_HIGHER_ORDER_TAG_MASK,
            &artifact.records,
        ),
    ) else {
        return DECLINED;
    };
    let rows = matches!(item_type, Type::List(_));
    // A record of scalars is a pointer to words machine code holds; any other record is an
    // arena value the host walks as the interpreter's own.
    let scalar_item_record =
        native_backend::native_scalar_record_index(&item_type, &artifact.records).is_some();
    let record_items = matches!(item_type, Type::Record(_)) && scalar_item_record;
    let value_items = matches!(item_type, Type::Record(_)) && !scalar_item_record;
    let record_carried = matches!(carried_type, Type::Record(_));
    if !rows && !is_scalar_type(&carried_type) && !record_carried {
        return DECLINED;
    }
    let instance_pointer = context.instance;
    // A worker shares its budget with its siblings, so what the elements used cannot be told
    // from what they used; its operations run in the interpreter, and so will the next ones.
    if instance_pointer.is_null() {
        return DECLINED;
    }
    if budget.local_cancellation.is_some() {
        arena.decline_persists = true;
        return DECLINED;
    }
    let function_index = usize::try_from(site >> 32).ok();
    let instruction_index = usize::try_from(site & 0xFFFF_FFFF).ok();
    let Some(span) = function_index
        .zip(instruction_index)
        .and_then(|(function, instruction)| artifact.functions.get(function)?.code.get(instruction))
        .filter(|instruction| matches!(instruction.op, Op::HigherOrder(op) if op == kind))
        .map(|instruction| instruction.span)
    else {
        return DECLINED;
    };
    let (target, captured): (usize, Option<Shared<Vec<Value>>>) =
        match native_backend::native_fn_immediate_index(function) {
            Some(index) => (index, None),
            None => match arena.value(function) {
                Some(Value::Function(index)) => (*index, None),
                Some(Value::Closure(index, values)) => (*index, Some(values.clone())),
                _ => return DECLINED,
            },
        };
    let fold = kind == HigherOrderKind::FoldList;
    let held = captured.as_ref().map_or(0, |values| values.len());
    let Some(callee) = artifact.functions.get(target) else {
        return DECLINED;
    };
    let wanted = held + if fold { 2 } else { 1 };
    let boolean = matches!(
        kind,
        HigherOrderKind::FilterList | HigherOrderKind::AnyList | HigherOrderKind::AllList
    );
    let shape_ok = callee.parameters.len() == wanted
        && if fold {
            callee.parameters[held] == carried_type
                && callee.parameters[held + 1] == item_type
                && callee.result == carried_type
        } else {
            callee.parameters[held] == item_type
                && callee.result
                    == if boolean {
                        Type::Bool
                    } else {
                        carried_type.clone()
                    }
        };
    if !shape_ok {
        return DECLINED;
    }
    // SAFETY: the instance outlives the arena attached to it.
    let instance = unsafe { &mut *instance_pointer };
    if !instance
        .native_code
        .as_ref()
        .is_some_and(|code| code.effect_free(target))
    {
        // What a target does does not change from call to call.
        arena.decline_persists = true;
        return DECLINED;
    }
    // A list of rows is the interpreter's own value in the arena, and its rows are handed to the
    // function one at a time (see `HigherOrderList`); a list held any other way arrives the same
    // way on every call.
    let native_rows = rows && arena.value(list).is_none() && arena.handle_list(list).is_some();
    let row_values: Option<Shared<Vec<Value>>> = if rows {
        match arena.value(list) {
            Some(Value::List(items)) => Some(items.clone()),
            // A list of rows built in machine code is a handle list of row descriptors; the
            // function gets the same values the interpreter would hold, made here at the call.
            _ => match (&item_type, arena.handle_list(list)) {
                (Type::List(row), Some(_)) => match arena.materialize_native_rows(list, row) {
                    Some(Value::List(items)) => Some(items),
                    _ => {
                        arena.decline_persists = true;
                        return DECLINED;
                    }
                },
                _ => {
                    arena.decline_persists = true;
                    return DECLINED;
                }
            },
        }
    } else {
        None
    };
    // The list as the words machine code holds it. A descriptor that is not the expected kind
    // arrives the same way on every call.
    let words: &[i64] = match item_type {
        Type::List(_) => &[],
        // A list of records machine code made is a handle list of record pointers; the
        // interpreter's own list of records is walked as values.
        Type::Record(_) if value_items => &[],
        Type::Record(_) => match arena.handle_list(list) {
            // SAFETY: a descriptor's data holds `len` words while the arena lives, and nothing
            // changes the list while the elements run.
            Some(descriptor) if arena.value(list).is_none() => unsafe {
                std::slice::from_raw_parts(descriptor.data as *const i64, descriptor.len)
            },
            _ => &[],
        },
        Type::Float64 => {
            let Some(descriptor) = arena.float_list(list) else {
                arena.decline_persists = true;
                return DECLINED;
            };
            // SAFETY: a descriptor's data holds `len` words while the arena lives, and nothing
            // changes the list while the elements run.
            unsafe { std::slice::from_raw_parts(descriptor.data as *const i64, descriptor.len) }
        }
        _ => {
            let Some(descriptor) = arena.int_list(list) else {
                arena.decline_persists = true;
                return DECLINED;
            };
            // SAFETY: as above.
            unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) }
        }
    };
    let initial = if fold {
        match arena.materialize_native_carried(initial, &carried_type) {
            Some(value) => Some(value),
            None => return DECLINED,
        }
    } else {
        None
    };
    // Records held as values are read in place, from the list the caller holds.
    let view = if value_items {
        value_record_view(arena, list)
    } else {
        None
    };
    let raw_run = RawRun {
        kind,
        target,
        captured: captured.clone(),
        initial: initial.clone(),
        items: view.as_ref().map_or(words, |view| view.words.as_slice()),
        item_type: item_type.clone(),
        depth,
        span,
    };
    let native_records = record_items && arena.value(list).is_none();
    let raw_batch = if rows || (value_items && view.is_none()) || (record_items && !native_records)
    {
        None
    } else {
        instance
            .open_raw_batch(&raw_run, &budget)
            .map(|(batch, mut entry)| {
                if let Some(view) = &view {
                    entry.arena.set_borrowed(view.items, view.len);
                    batch.view.set((view.items, view.len));
                }
                (batch, entry)
            })
    };
    let items = if raw_batch.is_some() {
        None
    } else {
        // The long way, through a value for every element (a row's own batch stages it).
        Some(match item_type {
            Type::List(_) => HigherOrderList::Values(
                row_values.clone().expect("a list of rows holds its values"),
            ),
            Type::Record(_) if value_items => match arena.materialize_native_value(list) {
                Some(Value::List(items)) if arena.handle_list(list).is_some() => {
                    HigherOrderList::Values(items)
                }
                Some(Value::List(items)) => HigherOrderList::Values(items),
                _ => {
                    arena.decline_persists = true;
                    return DECLINED;
                }
            },
            Type::Record(_) => match arena.value(list) {
                Some(Value::List(items)) => HigherOrderList::Values(items.clone()),
                // Machine code's list of records, made into the interpreter's values at the
                // call: the same items, in a list with the room the native list has.
                _ => match arena.materialize_native_value(list) {
                    Some(Value::List(items)) => HigherOrderList::Values(items),
                    _ => {
                        arena.decline_persists = true;
                        return DECLINED;
                    }
                },
            },
            Type::Float64 => {
                let Some(values) = words
                    .iter()
                    .map(|bits| Float64::new(f64::from_bits(*bits as u64)))
                    .collect::<Option<Vec<_>>>()
                else {
                    return DECLINED;
                };
                if values.is_empty() {
                    HigherOrderList::Values(Shared::new(Vec::new()))
                } else {
                    HigherOrderList::Floats(Shared::new(values))
                }
            }
            _ => HigherOrderList::Values(Shared::new(
                words
                    .iter()
                    .map(|word| {
                        if item_type == Type::Bool {
                            Value::Bool(*word != 0)
                        } else {
                            Value::Int(BigInt::from_i64(*word))
                        }
                    })
                    .collect(),
            )),
        })
    };
    // Committed to running the elements: the fuel the function reserved goes back to the budget
    // they draw from.
    let released = u64::try_from(released).unwrap_or(0);
    budget.refund(released);
    let steps_before = budget.remaining.load(Ordering::Relaxed);
    // From here a panic cannot be a decline: the fuel is no longer the function's to give back.
    progress.set(HigherOrderProgress {
        committed: true,
        steps_before,
    });
    // Counts what this thread charges while the elements run. The difference of the pool before
    // and after would include what other threads charge to a pool shared inside `together:`,
    // and what a refill from live memory adds back.
    let tally = budget.begin_tally();
    let outcome = match (raw_batch, items) {
        (Some((batch, entry)), _) => instance
            .run_higher_order_raw(raw_run, batch, entry, &budget)
            .map(|done| match done {
                RawDone::Value(value) => Done::Value(value),
                RawDone::Word(word) => Done::Word(word),
                RawDone::List(words, element) => Done::List(words, element),
                RawDone::Records(made) => Done::Records(made),
            }),
        (None, Some(items)) => instance
            .run_higher_order(
                HigherOrderRun {
                    kind,
                    target,
                    captured,
                    initial,
                    list: items,
                    depth,
                    span,
                },
                &budget,
            )
            .map(Done::Value),
        (None, None) => unreachable!("an operation runs either raw or through values"),
    };
    let steps = steps_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
    let done = match outcome {
        Ok(done) => done,
        Err(error) => {
            arena.host_error = Some(error);
            out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
            return RAISED;
        }
    };
    let mut value = None;
    let record_index_of = |ty: &Type| match ty {
        Type::Record(name) => artifact
            .records
            .iter()
            .position(|record| record.name == *name),
        _ => None,
    };
    let word = match done {
        Done::Word(word) => Some(word),
        // The records a map made, as one block of records.
        Done::Records(made) => {
            let MadeRecords {
                fields,
                count,
                words,
                record_index,
            } = made;
            match arena.store_record_words_list(fields, count, words, record_index, count) {
                Ok(handle) => Some(handle),
                Err(fields) => {
                    let items = artifact.records.get(record_index).and_then(|definition| {
                        (0..count)
                            .map(|index| {
                                native_backend::decode_inline_native_record(
                                    fields.get(index * words..(index + 1) * words)?,
                                    definition,
                                    &artifact.records,
                                )
                            })
                            .collect::<Option<Vec<_>>>()
                    });
                    match items {
                        Some(items) => {
                            value = Some(Value::from_list_items(items));
                            None
                        }
                        None => {
                            // Nothing can be made of the records: hand everything back, as a
                            // run that never was.
                            budget.refund(steps);
                            budget.refund_allocation(tally.charged());
                            budget.reserve(released);
                            return DECLINED;
                        }
                    }
                }
            }
        }
        // The records a filter kept, as pointers to the records the list already holds.
        // The records a filter kept from a list read in place, in the form the list came in.
        Done::List(words, element) if matches!(element, Type::Record(_)) && view.is_some() => {
            let view = view.as_ref().expect("checked above");
            let stored = record_index_of(&element).and_then(|index| {
                store_viewed_records(arena, view, &words, words.capacity(), index)
            });
            if stored.is_none() {
                let items = words
                    .iter()
                    .filter_map(|word| view.position(*word))
                    .map(|index| view.value_at(index).clone())
                    .collect();
                value = Some(Value::from_list_items(items));
            }
            stored
        }
        Done::List(words, element) if matches!(element, Type::Record(_)) => {
            let capacity = words.capacity();
            match arena.store_owned_handle_words(words, capacity) {
                Ok(handle) => Some(handle),
                Err(words) => {
                    let index = record_index_of(&element);
                    let items = words
                        .iter()
                        .map(|word| {
                            index.and_then(|index| {
                                arena.materialize_native_record_pointer(*word, index)
                            })
                        })
                        .collect::<Option<Vec<_>>>();
                    match items {
                        Some(items) => {
                            value = Some(Value::from_list_items(items));
                            None
                        }
                        None => {
                            // Nothing can be made of the kept records: hand everything back, as
                            // a run that never was.
                            budget.refund(steps);
                            budget.refund_allocation(tally.charged());
                            budget.reserve(released);
                            return DECLINED;
                        }
                    }
                }
            }
        }
        Done::List(words, element) => match arena.store_owned_list_words(words, &element) {
            Ok(handle) => Some(handle),
            Err(words) => {
                value = Some(Value::from_list_items(
                    words
                        .iter()
                        .map(|word| scalar_value(*word, &element))
                        .collect(),
                ));
                None
            }
        },
        Done::Value(result) => {
            let word = match (&result, kind) {
                (Value::Bool(flag), HigherOrderKind::AnyList | HigherOrderKind::AllList) => {
                    Some(i64::from(*flag))
                }
                (_, HigherOrderKind::FoldList) if record_carried => {
                    arena.encode_native_value(result.clone())
                }
                (_, HigherOrderKind::FoldList) => scalar_word(&result, &carried_type),
                // The rows kept stay in the form the list came in: handle lists when machine
                // code made it, the interpreter's value when the interpreter did.
                (_, HigherOrderKind::FilterList) if rows && native_rows => match &item_type {
                    Type::List(row) => arena.store_native_rows(&result, row),
                    _ => None,
                },
                (_, HigherOrderKind::FilterList) if rows => arena.store_value(result.clone()),
                (_, HigherOrderKind::FilterList) if value_items => record_index_of(&item_type)
                    .and_then(|index| arena.store_native_record_list(&result, index)),
                (_, HigherOrderKind::FilterList) if record_items => {
                    if native_records {
                        record_index_of(&item_type)
                            .and_then(|index| arena.store_native_record_list(&result, index))
                    } else {
                        arena.store_value(result.clone())
                    }
                }
                (_, HigherOrderKind::MapList) if record_carried => record_index_of(&carried_type)
                    .and_then(|index| arena.store_native_record_list(&result, index)),
                (_, HigherOrderKind::FilterList) => {
                    arena.store_native_list_owned(&result, &item_type)
                }
                (_, HigherOrderKind::MapList) => {
                    arena.store_native_list_owned(&result, &carried_type)
                }
                (_, HigherOrderKind::TryMapList) => arena.store_native_list_field(
                    &result,
                    &Type::Result(Box::new(carried_type.clone()), Box::new(Type::TaskError)),
                ),
                _ => None,
            };
            value = Some(result);
            word
        }
    };
    let allocated = tally.charged();
    // What the elements charged is counted for the function, so an abandoned run gives it back.
    arena.charged_bytes = arena.charged_bytes.saturating_add(allocated);
    out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
    let Some(word) = word else {
        // A result machine code cannot hold (an Int past 64 bits): the elements have run and
        // been charged exactly as in the interpreter, so it carries on after the instruction
        // with the result held in the arena. Steps and charges stay as they are.
        let value = value.expect("a result that is not a word is held as a value");
        return match arena.store_value(value) {
            Some(handle) => {
                out[0] = handle;
                OVERFLOWED
            }
            None => {
                // The handle table is full: hand everything back, as a run that never was.
                budget.refund(steps);
                budget.refund_allocation(allocated);
                arena.charged_bytes = arena.charged_bytes.saturating_sub(allocated);
                budget.reserve(released);
                DECLINED
            }
        };
    };
    out[0] = word;
    0
}

/// A sort for machine code: the interpreter's own instruction, run on the operands read from the
/// arena, with the result stored back as a native list. `code` says which (see
/// `native_backend::native_host_list_op`). Statuses and accounting are those of
/// `native_higher_order`.
///
/// Nothing runs unless the target is effect free (it and what it calls print and read nothing, so
/// the interpreter can run the whole instruction again after a decline), the budget is the
/// program's own and not a worker's (a worker's operations of this kind run in the interpreter,
/// and so do the next ones) and no tape is recording.
#[allow(clippy::too_many_arguments)]
fn native_list_op_run(
    arena: &mut NativeListArena,
    code: i64,
    list: i64,
    limit: i64,
    function: i64,
    depth: i64,
    types: i64,
    site: i64,
    released: i64,
    out: &mut [i64],
    progress: &std::cell::Cell<HigherOrderProgress>,
) -> i64 {
    const DECLINED: i64 = 1;
    const RAISED: i64 = 2;
    const OVERFLOWED: i64 = 3;
    let Ok(depth) = usize::try_from(depth) else {
        return DECLINED;
    };
    let Some(context) = arena.runtime_context.as_ref() else {
        return DECLINED;
    };
    let budget = Arc::clone(&context.budget);
    let artifact = Arc::clone(&context.artifact);
    // The items are scalars, text, records or rows.
    let tag = types & native_backend::NATIVE_HIGHER_ORDER_TAG_MASK;
    let Some(item_type) = (if tag == 4 {
        Some(Type::Text)
    } else {
        native_backend::native_higher_order_tag_type(tag, &artifact.records)
    })
    .filter(|ty| is_scalar_type(ty) || matches!(ty, Type::Record(_) | Type::List(_) | Type::Text)) else {
        return DECLINED;
    };
    let natural = code == native_backend::NATIVE_LIST_OP_SORT_NATURAL;
    // `merge_sorted_by_int_key` over rows: the interpreter's instruction on the rows as values,
    // whose result is a list of the rows' items.
    let merge = code == native_backend::NATIVE_LIST_OP_MERGE_SORTED_BY_INT_KEY;
    // `parallel_map` and `try_parallel_map`: the interpreter's instruction, whose workers run
    // the function (in machine code where it has it) and commit what they used to the budget
    // on this thread. `limit` is the worker count or the `Workers` record.
    let parallel = native_backend::native_parallel_list_op(code);
    let sorting = !merge && !parallel;
    // A list of rows is the interpreter's own value in the arena, or a handle list of row
    // descriptors machine code made.
    let native_rows = matches!(item_type, Type::List(_))
        && arena.value(list).is_none()
        && arena.handle_list(list).is_some();
    let record_index = match &item_type {
        Type::Record(name) => artifact
            .records
            .iter()
            .position(|record| record.name == *name),
        _ => None,
    };
    let instance_pointer = context.instance;
    if instance_pointer.is_null() {
        return DECLINED;
    }
    if budget.local_cancellation.is_some() {
        arena.decline_persists = true;
        return DECLINED;
    }
    let function_index = usize::try_from(site >> 32).ok();
    let instruction_index = usize::try_from(site & 0xFFFF_FFFF).ok();
    let Some((host_function, instruction)) = function_index
        .zip(instruction_index)
        .and_then(|(function, instruction)| {
            let host_function = artifact.functions.get(function)?;
            Some((host_function, host_function.code.get(instruction)?))
        })
        .filter(|(_, instruction)| {
            native_backend::native_host_op_code(&instruction.op) == Some(code)
        })
    else {
        return DECLINED;
    };
    let Some(host) = native_backend::native_host_list_op(&instruction.op) else {
        return DECLINED;
    };
    let (target, captured): (usize, Option<Shared<Vec<Value>>>) = match host.static_target {
        Some(index) => (index, None),
        // `sort` calls nothing.
        None if natural => (usize::MAX, None),
        None => match native_backend::native_fn_immediate_index(function) {
            Some(index) => (index, None),
            None => match arena.value(function) {
                Some(Value::Function(index)) => (*index, None),
                Some(Value::Closure(index, values)) => (*index, Some(values.clone())),
                _ => return DECLINED,
            },
        },
    };
    let held = captured.as_ref().map_or(0, |values| values.len());
    let arity = if code == native_backend::NATIVE_LIST_OP_SORT_BY {
        2
    } else {
        1
    };
    if !natural
        && artifact
            .functions
            .get(target)
            .is_none_or(|callee| callee.parameters.len() != arity + held)
    {
        return DECLINED;
    }
    // SAFETY: the instance outlives the arena attached to it.
    let instance = unsafe { &mut *instance_pointer };
    if instance.tape.is_some()
        || (!natural
            && !instance
                .native_code
                .as_ref()
                .is_some_and(|code| code.effect_free(target)))
    {
        // Neither changes from call to call.
        arena.decline_persists = true;
        return DECLINED;
    }
    // A sort over records held as values (a Text, list or Array field), read in place: the
    // keys, or the comparator's answers, come from raw calls on borrowed handles, and only the
    // order is applied to the list as the caller holds it.
    let value_records = native_backend::native_value_record(&item_type, &artifact.records);
    if let (Some(record_index), true, true) = (record_index, value_records, sorting) {
        if let Some(view) = value_record_view(arena, list) {
            let length = view.words.len();
            let sort = ViewedSort {
                code,
                target,
                captured: captured.clone(),
                arity,
                depth,
                budget: &budget,
                item_type: item_type.clone(),
                instruction,
                released,
                text: false,
            };
            let store = |arena: &mut NativeListArena, sorted: &[i64]| {
                store_viewed_records(arena, &view, sorted, length, record_index)
            };
            if let Some(status) =
                native_sort_viewed(arena, instance, sort, &view, out, progress, &store)
            {
                return status;
            }
        }
    }
    // A sort over text, read in place the same way from the texts as values: the sorted list
    // shares the texts, as the interpreter's does.
    if item_type == Type::Text && !natural && sorting {
        let texts = match arena.value(list) {
            Some(Value::List(items)) => Some(items.as_ref().clone()),
            _ => match arena.materialize_native_value(list) {
                Some(Value::List(items)) if arena.handle_list(list).is_some() => {
                    Some(items.as_ref().clone())
                }
                _ => None,
            },
        };
        let texts = texts.filter(|texts| {
            !texts.is_empty() && texts.iter().all(|text| matches!(text, Value::Text(_)))
        });
        let words = texts.as_ref().and_then(|texts| {
            (0..texts.len())
                .map(NativeListArena::borrowed_handle)
                .collect::<Option<Vec<_>>>()
        });
        if let (Some(texts), Some(words)) = (texts.as_ref(), words) {
            let length = texts.len();
            let view = RecordView {
                words,
                items: texts.as_ptr(),
                len: length,
                first_handle: None,
            };
            let sort = ViewedSort {
                code,
                target,
                captured: captured.clone(),
                arity,
                depth,
                budget: &budget,
                item_type: item_type.clone(),
                instruction,
                released,
                text: true,
            };
            let store = |arena: &mut NativeListArena, sorted: &[i64]| {
                let items = sorted
                    .iter()
                    .map(|word| match view.value_at(view.position(*word)?) {
                        Value::Text(text) => Some(SharedText::clone(text)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                arena.store_native_text_list_sized(items, false, length)
            };
            if let Some(status) =
                native_sort_viewed(arena, instance, sort, &view, out, progress, &store)
            {
                return status;
            }
        }
    }
    // A sort over rows of Int, Float64 or Bool that machine code holds (a handle list of row
    // descriptors): each row is handed to the function as its descriptor, as a list of records
    // of scalars hands each record's pointer, and only the order is applied to the descriptors.
    // The charges are the interpreter's: the rows are shared, so only the list and the sort's
    // own storage are charged, then the calls, then one instruction for each comparison.
    let word_rows = native_rows
        && matches!(&item_type, Type::List(row) if matches!(**row, Type::Int | Type::Float64 | Type::Bool));
    if word_rows && !natural && sorting {
        let held = arena
            .handle_list(list)
            .filter(|descriptor| descriptor.len > 0)
            .map(|descriptor| (descriptor.data as *const i64, descriptor.len));
        if let Some((data, length)) = held {
            // SAFETY: a descriptor's data holds `len` words while the arena lives, and nothing
            // changes the list while the sort runs.
            let words: &[i64] = unsafe { std::slice::from_raw_parts(data, length) };
            let comparator = code == native_backend::NATIVE_LIST_OP_SORT_BY;
            let int_key = code == native_backend::NATIVE_LIST_OP_SORT_BY_INT_KEY;
            let result_ok = |result: &Type, _: Option<&Type>| {
                if int_key || comparator {
                    *result == Type::Int
                } else {
                    matches!(result, Type::Int | Type::Float64)
                }
            };
            let run = RawRun {
                kind: HigherOrderKind::MapList,
                target,
                captured: captured.clone(),
                initial: None,
                items: words,
                item_type: item_type.clone(),
                depth,
                span: instruction.span,
            };
            if let Some((batch, entry)) = instance.open_batch(
                target,
                captured.as_ref().map_or(&[], |values| values.as_slice()),
                arity,
                depth + 1,
                &budget,
                &result_ok,
                false,
                false,
                BatchElement::Rows,
            ) {
                batch.row_arena.set(arena as *const NativeListArena);
                let released = u64::try_from(released).unwrap_or(0);
                budget.refund(released);
                let steps_before = budget.remaining.load(Ordering::Relaxed);
                progress.set(HigherOrderProgress {
                    committed: true,
                    steps_before,
                });
                let tally = budget.begin_tally();
                let span = instruction.span;
                let allocation = if comparator {
                    size_of::<Vec<Value>>()
                        .saturating_add(length.saturating_mul(size_of::<Value>()))
                } else {
                    sort_allocation_of(
                        length,
                        0,
                        if int_key {
                            size_of::<BigInt>()
                        } else {
                            size_of::<SortKey>()
                        },
                    )
                };
                let sorted = match charge_allocation(budget.as_ref(), allocation, span) {
                    Err(error) => {
                        release_native_entry(entry);
                        Err(error)
                    }
                    Ok(()) if comparator => instance
                        .run_comparator_sort_raw(&run, batch, entry, &budget)
                        .map(|order| order.iter().map(|index| words[*index]).collect::<Vec<_>>()),
                    Ok(()) => instance
                        .run_sort_keys_raw(&run, batch, entry, &budget, int_key)
                        .and_then(|keys| {
                            stable_sort_order(
                                length,
                                |left, right| keys[left].compare(&keys[right]),
                                budget.as_ref(),
                                span,
                            )
                        })
                        .map(|order| order.iter().map(|index| words[*index]).collect::<Vec<_>>()),
                };
                let steps = steps_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
                out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
                let sorted = match sorted {
                    Ok(sorted) => sorted,
                    Err(error) => {
                        arena.host_error = Some(error);
                        return RAISED;
                    }
                };
                let allocated = tally.charged();
                arena.charged_bytes = arena.charged_bytes.saturating_add(allocated);
                match arena.store_owned_handle_words(sorted, length) {
                    Ok(handle) => {
                        out[0] = handle;
                        return 0;
                    }
                    Err(sorted) => {
                        // The handle table is full: the interpreter carries on with the rows as
                        // values.
                        let rows = sorted
                            .iter()
                            .map(|word| match &item_type {
                                Type::List(row) if **row == Type::Float64 => {
                                    arena.decode_bridge_list(*word).map(|(value, _)| value)
                                }
                                Type::List(row) => arena.int_list(*word).map(|descriptor| {
                                    // SAFETY: a descriptor's data holds `len` words.
                                    let items = unsafe {
                                        std::slice::from_raw_parts(descriptor.data, descriptor.len)
                                    };
                                    Value::List(Shared::new(
                                        items
                                            .iter()
                                            .map(|item| {
                                                if **row == Type::Bool {
                                                    Value::Bool(*item != 0)
                                                } else {
                                                    Value::Int(BigInt::from_i64(*item))
                                                }
                                            })
                                            .collect(),
                                    ))
                                }),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>();
                        if let Some(handle) =
                            rows.and_then(|rows| arena.store_value(Value::from_list_items(rows)))
                        {
                            out[0] = handle;
                            return OVERFLOWED;
                        }
                        budget.refund(steps);
                        budget.refund_allocation(allocated);
                        arena.charged_bytes = arena.charged_bytes.saturating_sub(allocated);
                        budget.reserve(released);
                        return DECLINED;
                    }
                }
            }
        }
    }
    // A key sort over records machine code holds: the keys come from calls on the record
    // pointers with raw words, and only the order is applied to the pointers. The charges are the
    // interpreter's: the allocation first, then the key calls, then one instruction for each
    // comparison.
    let key_sort = code == native_backend::NATIVE_LIST_OP_SORT_BY_KEY
        || code == native_backend::NATIVE_LIST_OP_SORT_BY_INT_KEY;
    // A comparator sort the same way: the comparator's answers come from calls on two record
    // pointers.
    let comparator = code == native_backend::NATIVE_LIST_OP_SORT_BY;
    if let (Some(record_index), true) = (record_index, key_sort || comparator) {
        let held = arena
            .handle_list(list)
            .filter(|descriptor| descriptor.len > 0 && arena.value(list).is_none())
            .map(|descriptor| (descriptor.data as *const i64, descriptor.len));
        if let Some((data, length)) = held {
            // SAFETY: a descriptor's data holds `len` words while the arena lives, and nothing
            // changes the list while the sort runs.
            let words: &[i64] = unsafe { std::slice::from_raw_parts(data, length) };
            let int_key = code == native_backend::NATIVE_LIST_OP_SORT_BY_INT_KEY;
            let result_ok = |result: &Type, _: Option<&Type>| {
                if int_key || comparator {
                    *result == Type::Int
                } else {
                    matches!(result, Type::Int | Type::Float64)
                }
            };
            let run = RawRun {
                kind: HigherOrderKind::MapList,
                target,
                captured: captured.clone(),
                initial: None,
                items: words,
                item_type: item_type.clone(),
                depth,
                span: instruction.span,
            };
            if let Some((batch, entry)) = instance.open_batch(
                target,
                captured.as_ref().map_or(&[], |values| values.as_slice()),
                arity,
                depth + 1,
                &budget,
                &result_ok,
                false,
                true,
                BatchElement::Plain,
            ) {
                let released = u64::try_from(released).unwrap_or(0);
                budget.refund(released);
                let steps_before = budget.remaining.load(Ordering::Relaxed);
                progress.set(HigherOrderProgress {
                    committed: true,
                    steps_before,
                });
                let tally = budget.begin_tally();
                let span = instruction.span;
                let name_bytes = artifact
                    .records
                    .get(record_index)
                    .map_or(0, |record| record.name.len());
                let payload = length.saturating_mul(size_of::<String>().saturating_add(name_bytes));
                let allocation = if comparator {
                    size_of::<Vec<Value>>()
                        .saturating_add(length.saturating_mul(size_of::<Value>()))
                        .saturating_add(payload)
                } else {
                    sort_allocation_of(
                        length,
                        payload,
                        if int_key {
                            size_of::<BigInt>()
                        } else {
                            size_of::<SortKey>()
                        },
                    )
                };
                let sorted = match charge_allocation(budget.as_ref(), allocation, span) {
                    Err(error) => {
                        release_native_entry(entry);
                        Err(error)
                    }
                    Ok(()) if comparator => instance
                        .run_comparator_sort_raw(&run, batch, entry, &budget)
                        .map(|order| order.iter().map(|index| words[*index]).collect::<Vec<_>>()),
                    Ok(()) => instance
                        .run_sort_keys_raw(&run, batch, entry, &budget, int_key)
                        .and_then(|keys| {
                            stable_sort_order(
                                length,
                                |left, right| keys[left].compare(&keys[right]),
                                budget.as_ref(),
                                span,
                            )
                        })
                        .map(|order| order.iter().map(|index| words[*index]).collect::<Vec<_>>()),
                };
                let steps = steps_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
                out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
                let sorted = match sorted {
                    Ok(sorted) => sorted,
                    Err(error) => {
                        arena.host_error = Some(error);
                        return RAISED;
                    }
                };
                let capacity = sorted.len();
                let allocated = tally.charged();
                arena.charged_bytes = arena.charged_bytes.saturating_add(allocated);
                match arena.store_owned_handle_words(sorted, capacity) {
                    Ok(handle) => {
                        out[0] = handle;
                        return 0;
                    }
                    Err(sorted) => {
                        // The handle table is full: the interpreter carries on with the list as
                        // values.
                        let items = sorted
                            .iter()
                            .map(|word| {
                                arena.materialize_native_record_pointer(*word, record_index)
                            })
                            .collect::<Option<Vec<_>>>();
                        if let Some(handle) =
                            items.and_then(|items| arena.store_value(Value::from_list_items(items)))
                        {
                            out[0] = handle;
                            return OVERFLOWED;
                        }
                        budget.refund(steps);
                        budget.refund_allocation(allocated);
                        arena.charged_bytes = arena.charged_bytes.saturating_sub(allocated);
                        budget.reserve(released);
                        return DECLINED;
                    }
                }
            }
        }
    }
    let list_value = match &item_type {
        Type::List(row) => match arena.value(list) {
            Some(value @ Value::List(_)) => value.clone(),
            _ => match arena.materialize_native_rows(list, row) {
                Some(value @ Value::List(_)) if native_rows => value,
                _ => {
                    arena.decline_persists = true;
                    return DECLINED;
                }
            },
        },
        // Text: the interpreter's list, or machine code's list of text handles as values.
        Type::Text => match arena.value(list) {
            Some(value @ Value::List(_)) => value.clone(),
            _ => match arena.materialize_native_value(list) {
                Some(value @ Value::List(_)) if arena.handle_list(list).is_some() => value,
                _ => {
                    arena.decline_persists = true;
                    return DECLINED;
                }
            },
        },
        // A list of records machine code made, as the interpreter's values (the same items, in
        // a list with the room the native list has).
        Type::Record(_) => match arena.materialize_native_value(list) {
            Some(value @ Value::List(_)) if arena.handle_list(list).is_some() => value,
            _ => {
                arena.decline_persists = true;
                return DECLINED;
            }
        },
        Type::Float64 => {
            let Some(descriptor) = arena.float_list(list) else {
                arena.decline_persists = true;
                return DECLINED;
            };
            // SAFETY: a descriptor's data holds `len` words while the arena lives.
            let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
            let Some(values) = words
                .iter()
                .map(|bits| Float64::new(f64::from_bits(*bits)))
                .collect::<Option<Vec<_>>>()
            else {
                return DECLINED;
            };
            // A list the interpreter holds as boxed values (see `boxed_float_lists`) is sorted
            // as one, with what that costs.
            let boxed = arena
                .boxed_float_lists
                .contains(&(descriptor as *const NativeFloatList as usize));
            if values.is_empty() || boxed {
                Value::List(Shared::new(
                    values.into_iter().map(Value::Float64).collect(),
                ))
            } else {
                Value::Float64List(Shared::new(values))
            }
        }
        _ => {
            let Some(descriptor) = arena.int_list(list) else {
                arena.decline_persists = true;
                return DECLINED;
            };
            // SAFETY: as above.
            let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
            Value::List(Shared::new(
                words
                    .iter()
                    .map(|word| {
                        if item_type == Type::Bool {
                            Value::Bool(*word != 0)
                        } else {
                            Value::Int(BigInt::from_i64(*word))
                        }
                    })
                    .collect(),
            ))
        }
    };
    // The operands as the interpreter holds them on its stack: the list, the function value if
    // the instruction takes one, the worker record.
    let mut stack = vec![list_value];
    if host.static_target.is_none() && host.takes_function {
        stack.push(match &captured {
            Some(values) => Value::Closure(target, values.clone()),
            None => Value::Function(target),
        });
    }
    if parallel {
        let limit = if code == native_backend::NATIVE_LIST_OP_PARALLEL_MAP {
            Some(Value::Int(BigInt::from_i64(limit)))
        } else {
            artifact
                .records
                .iter()
                .position(|record| record.name == "Workers")
                .and_then(|index| arena.materialize_native_record_pointer(limit, index))
        };
        // The result is stored as one value (and a `Result` around it) once the workers have
        // run: the room is taken first, so the operation never has to be given back after its
        // workers charged.
        let room = arena
            .reserve_value_slot()
            .and_then(|()| arena.ensure_tagged_capacity());
        let (Some(limit), Some(())) = (limit, room) else {
            arena.decline_persists = true;
            return DECLINED;
        };
        stack.push(limit);
    }
    // Committed to running: the fuel the function reserved goes back to the budget the
    // operation draws from. From here a panic cannot be a decline.
    let released = u64::try_from(released).unwrap_or(0);
    budget.refund(released);
    let steps_before = budget.remaining.load(Ordering::Relaxed);
    progress.set(HigherOrderProgress {
        committed: true,
        steps_before,
    });
    let tally = budget.begin_tally();
    let mut locals = Vec::new();
    let outcome = instance.host_op_inner(HostOpContext {
        instruction,
        function: host_function,
        stack: &mut stack,
        locals: &mut locals,
        budget: &budget,
        depth,
    });
    let steps = steps_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
    out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
    let span = instruction.span;
    let result = match outcome {
        Ok(()) => stack.pop().ok_or_else(|| {
            // A cancelled operation leaves no result behind.
            RuntimeError::new("R_CANCELLED", "invocation was cancelled", span)
        }),
        Err(error) => Err(error),
    };
    let value = match result {
        Ok(value) => value,
        Err(error) => {
            arena.host_error = Some(error);
            return RAISED;
        }
    };
    let word = match (record_index, &item_type) {
        // `parallel_map`'s `Result` holding the list, encoded as a `Result` argument enters
        // machine code (the list stays the interpreter's, adopted when it is unwrapped).
        _ if code == native_backend::NATIVE_LIST_OP_PARALLEL_MAP => {
            arena.encode_native_value(value.clone())
        }
        // `try_parallel_map`'s list of `Result`s, as `try_map_list` leaves it.
        _ if parallel => {
            let carried_tag = (types >> native_backend::NATIVE_HIGHER_ORDER_TAG_BITS)
                & native_backend::NATIVE_HIGHER_ORDER_TAG_MASK;
            let carried = if carried_tag == 4 {
                Some(Type::Text)
            } else {
                native_backend::native_higher_order_tag_type(carried_tag, &artifact.records)
            };
            carried.and_then(|carried| {
                arena.store_native_list_field(
                    &value,
                    &Type::Result(Box::new(carried), Box::new(Type::TaskError)),
                )
            })
        }
        (Some(index), _) => arena.store_native_record_list(&value, index),
        // The merged items of rows of Int, Float64, Bool or Text.
        (None, Type::List(row)) if merge => arena.store_native_list_owned(&value, row),
        // The rows stay in the form the list came in.
        (None, Type::List(row)) if native_rows => arena.store_native_rows(&value, row),
        (None, Type::List(_)) => arena.store_value(value.clone()),
        (None, _) => arena.store_native_list_owned(&value, &item_type),
    };
    arena.charged_bytes = arena.charged_bytes.saturating_add(tally.charged());
    let Some(word) = word else {
        // A result machine code cannot hold: the operation has run and been charged as the
        // interpreter charges it, so the interpreter carries on after the instruction with it.
        return match arena.store_value(value) {
            Some(handle) => {
                out[0] = handle;
                OVERFLOWED
            }
            None => {
                let allocated = tally.charged();
                budget.refund(steps);
                budget.refund_allocation(allocated);
                arena.charged_bytes = arena.charged_bytes.saturating_sub(allocated);
                budget.reserve(released);
                DECLINED
            }
        };
    };
    out[0] = word;
    0
}

/// What a batch's elements are beyond scalars, records and staged lists: text read in place, or
/// rows passed as their descriptors.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BatchElement {
    Plain,
    Text,
    Rows,
}

/// What `native_sort_viewed` sorts with: the instruction and the function it calls.
struct ViewedSort<'a> {
    code: i64,
    target: usize,
    captured: Option<Shared<Vec<Value>>>,
    arity: usize,
    depth: usize,
    budget: &'a Arc<Budget>,
    item_type: Type,
    instruction: &'a guion_model::Instruction,
    released: i64,
    /// Each element is read in place as text rather than as a record.
    text: bool,
}

/// A sort over elements read in place (records held as values, or text): the keys, or the
/// comparator's answers, come from raw calls on borrowed handles, and only the order is applied
/// to the list. `store` puts the sorted elements (borrowed handles) in the arena as the caller
/// holds such a list. `None` when no batch could be opened and nothing ran; otherwise the
/// status `native_list_op_run` returns.
fn native_sort_viewed(
    arena: &mut NativeListArena,
    instance: &mut Instance,
    sort: ViewedSort<'_>,
    view: &RecordView,
    out: &mut [i64],
    progress: &std::cell::Cell<HigherOrderProgress>,
    store: &dyn Fn(&mut NativeListArena, &[i64]) -> Option<i64>,
) -> Option<i64> {
    const DECLINED: i64 = 1;
    const RAISED: i64 = 2;
    const OVERFLOWED: i64 = 3;
    let ViewedSort {
        code,
        target,
        captured,
        arity,
        depth,
        budget,
        item_type,
        instruction,
        released,
        text,
    } = sort;
    let comparator = code == native_backend::NATIVE_LIST_OP_SORT_BY;
    let int_key = code == native_backend::NATIVE_LIST_OP_SORT_BY_INT_KEY;
    let result_ok = |result: &Type, _: Option<&Type>| {
        if comparator || int_key {
            *result == Type::Int
        } else {
            matches!(result, Type::Int | Type::Float64)
        }
    };
    if let Some((batch, mut entry)) = instance.open_batch(
        target,
        captured.as_ref().map_or(&[], |values| values.as_slice()),
        arity,
        depth + 1,
        budget,
        &result_ok,
        false,
        true,
        if text {
            BatchElement::Text
        } else {
            BatchElement::Plain
        },
    ) {
        entry.arena.set_borrowed(view.items, view.len);
        batch.view.set((view.items, view.len));
        let released = u64::try_from(released).unwrap_or(0);
        budget.refund(released);
        let steps_before = budget.remaining.load(Ordering::Relaxed);
        progress.set(HigherOrderProgress {
            committed: true,
            steps_before,
        });
        let tally = budget.begin_tally();
        let span = instruction.span;
        let length = view.words.len();
        // What copying the records costs the interpreter, read from the records.
        let payload = view
            .words
            .iter()
            .filter_map(|word| view.position(*word))
            .map(|index| cloned_value_allocation(view.value_at(index)))
            .fold(0usize, usize::saturating_add);
        let run = RawRun {
            kind: HigherOrderKind::MapList,
            target,
            captured: captured.clone(),
            initial: None,
            items: &view.words,
            item_type: item_type.clone(),
            depth,
            span,
        };
        let allocation = if comparator {
            size_of::<Vec<Value>>()
                .saturating_add(length.saturating_mul(size_of::<Value>()))
                .saturating_add(payload)
        } else {
            sort_allocation_of(
                length,
                payload,
                if int_key {
                    size_of::<BigInt>()
                } else {
                    size_of::<SortKey>()
                },
            )
        };
        let order = match charge_allocation(budget.as_ref(), allocation, span) {
            Err(error) => {
                release_native_entry(entry);
                Err(error)
            }
            Ok(()) if comparator => instance.run_comparator_sort_raw(&run, batch, entry, budget),
            Ok(()) => instance
                .run_sort_keys_raw(&run, batch, entry, budget, int_key)
                .and_then(|keys| {
                    stable_sort_order(
                        length,
                        |left, right| keys[left].compare(&keys[right]),
                        budget.as_ref(),
                        span,
                    )
                }),
        };
        let steps = steps_before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
        out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
        let order = match order {
            Ok(order) => order,
            Err(error) => {
                arena.host_error = Some(error);
                return Some(RAISED);
            }
        };
        let sorted: Vec<i64> = order.iter().map(|index| view.words[*index]).collect();
        let allocated = tally.charged();
        arena.charged_bytes = arena.charged_bytes.saturating_add(allocated);
        if let Some(handle) = store(arena, &sorted) {
            out[0] = handle;
            return Some(0);
        }
        // The handle table is full: the interpreter carries on with the list as values.
        let items = sorted
            .iter()
            .filter_map(|word| view.position(*word))
            .map(|index| view.value_at(index).clone())
            .collect();
        if let Some(handle) = arena.store_value(Value::from_list_items(items)) {
            out[0] = handle;
            return Some(OVERFLOWED);
        }
        budget.refund(steps);
        budget.refund_allocation(allocated);
        arena.charged_bytes = arena.charged_bytes.saturating_sub(allocated);
        budget.reserve(released);
        return Some(DECLINED);
    }
    None
}

/// `list_argsort` for machine code: the order a stable sort gives a `List[Int]` or `List[Float64]`,
/// as a list of positions. Its comparisons cost steps from the budget one by one, as the
/// interpreter's do, so the fuel the function reserved is handed back first (`released`) and the
/// steps the sort used are returned for the function to count.
///
/// Returns 0 with the new list's handle and the steps used in `out`. Returns 1 when nothing ran
/// (the interpreter then runs the instruction and raises whatever error applies). Returns 2 when
/// the sort failed (the step limit, a cancellation): the error is in the arena and `out` holds the
/// steps used.
unsafe extern "C" fn native_list_argsort(
    arena: *mut NativeListArena,
    list: i64,
    item_kind: i64,
    site: i64,
    released: i64,
    out: *mut i64,
) -> i64 {
    const DECLINED: i64 = 1;
    const RAISED: i64 = 2;
    if arena.is_null() || out.is_null() {
        return DECLINED;
    }
    // SAFETY: the arena belongs to the native invocation making this call, and `out` has room
    // for two words.
    let arena = unsafe { &mut *arena };
    let out = unsafe { std::slice::from_raw_parts_mut(out, 2) };
    let committed = std::cell::Cell::new(false);
    let steps_before = std::cell::Cell::new(0_u64);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        native_list_argsort_run(
            arena,
            list,
            item_kind,
            site,
            released,
            out,
            &committed,
            &steps_before,
        )
    }));
    match result {
        Ok(status) => status,
        Err(_) => {
            if !committed.get() {
                return DECLINED;
            }
            // The fuel is back in the budget and the sort may have used some: raise an error
            // rather than hand the same fuel back twice.
            let span = native_higher_order_span(arena, site).unwrap_or_default();
            arena.host_error = Some(RuntimeError::new(
                "R_NATIVE_BRIDGE",
                "native value bridge failed while executing a verified operation",
                span,
            ));
            let left = arena
                .runtime_context
                .as_ref()
                .map_or(steps_before.get(), |context| {
                    context.budget.remaining.load(Ordering::Relaxed)
                });
            out[1] = i64::try_from(steps_before.get().saturating_sub(left)).unwrap_or(i64::MAX);
            RAISED
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn native_list_argsort_run(
    arena: &mut NativeListArena,
    list: i64,
    item_kind: i64,
    site: i64,
    released: i64,
    out: &mut [i64],
    committed: &std::cell::Cell<bool>,
    steps_before: &std::cell::Cell<u64>,
) -> i64 {
    const DECLINED: i64 = 1;
    const RAISED: i64 = 2;
    let Some(context) = arena.runtime_context.as_ref() else {
        return DECLINED;
    };
    let budget = Arc::clone(&context.budget);
    let artifact = Arc::clone(&context.artifact);
    let max_items = context.limits.max_collection_items;
    // Workers share a budget with their siblings, so what the sort used cannot be told from what
    // they used; the sort runs in the interpreter there, and so will the next ones.
    if context.instance.is_null() {
        return DECLINED;
    }
    if budget.local_cancellation.is_some() {
        arena.decline_persists = true;
        return DECLINED;
    }
    let function_index = usize::try_from(site >> 32).ok();
    let instruction_index = usize::try_from(site & 0xFFFF_FFFF).ok();
    let Some(span) = function_index
        .zip(instruction_index)
        .and_then(|(function, instruction)| artifact.functions.get(function)?.code.get(instruction))
        .filter(|instruction| {
            matches!(instruction.op, Op::List(guion_model::ListFunction::Argsort))
        })
        .map(|instruction| instruction.span)
    else {
        return DECLINED;
    };
    let ints: Option<Vec<i64>>;
    let floats: Option<Vec<Float64>>;
    if item_kind == NATIVE_LIST_FLOAT_KIND {
        let Some(descriptor) = arena.float_list(list) else {
            arena.decline_persists = true;
            return DECLINED;
        };
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
        let Some(values) = words
            .iter()
            .map(|bits| Float64::new(f64::from_bits(*bits)))
            .collect::<Option<Vec<_>>>()
        else {
            return DECLINED;
        };
        floats = Some(values);
        ints = None;
    } else {
        let Some(descriptor) = arena.int_list(list) else {
            arena.decline_persists = true;
            return DECLINED;
        };
        // SAFETY: a descriptor's data holds `len` words while the arena lives.
        let words = unsafe { std::slice::from_raw_parts(descriptor.data, descriptor.len) };
        ints = Some(words.to_vec());
        floats = None;
    }
    let length = ints
        .as_ref()
        .map(Vec::len)
        .or_else(|| floats.as_ref().map(Vec::len))
        .unwrap_or(0);
    if length > max_items {
        return DECLINED;
    }
    // The order, its merge scratch and the visited marks, and the result list, as the
    // interpreter charges them before it sorts.
    let bytes = size_of::<Vec<usize>>()
        .saturating_mul(2)
        .saturating_add(length.saturating_mul(size_of::<usize>().saturating_mul(2)))
        .saturating_add(size_of::<Vec<Value>>())
        .saturating_add(length.saturating_mul(size_of::<Value>()));
    if !arena.charge(bytes) {
        return DECLINED;
    }
    // Committed to sorting: the fuel the function reserved goes back to the budget the
    // comparisons draw from.
    let released = u64::try_from(released).unwrap_or(0);
    budget.refund(released);
    let before = budget.remaining.load(Ordering::Relaxed);
    steps_before.set(before);
    committed.set(true);
    let order = match (&ints, &floats) {
        (Some(items), _) => guion_vm_core::ordering::stable_sort_order(
            length,
            |left, right| items[left].cmp(&items[right]),
            &budget,
            span,
        ),
        (_, Some(items)) => guion_vm_core::ordering::stable_sort_order(
            length,
            |left, right| guion_model::sort_order_f64(items[left].get(), items[right].get()),
            &budget,
            span,
        ),
        _ => return DECLINED,
    };
    let steps = before.saturating_sub(budget.remaining.load(Ordering::Relaxed));
    out[1] = i64::try_from(steps).unwrap_or(i64::MAX);
    let order = match order {
        Ok(order) => order,
        Err(error) => {
            arena.host_error = Some(error);
            return RAISED;
        }
    };
    let words: Vec<i64> = order.into_iter().map(|index| index as i64).collect();
    match arena.store_owned_int_words(words) {
        Some(handle) => {
            out[0] = handle;
            0
        }
        None => {
            // The handle table is full: hand everything back, as a run that never was.
            budget.refund(steps);
            arena.charged_bytes = arena.charged_bytes.saturating_sub(bytes);
            budget.refund_allocation(bytes);
            budget.reserve(released);
            DECLINED
        }
    }
}

/// Makes the function value `MakeFn` or `MakeClosure` makes, as a handle in the arena. The
/// captured values are `count` words with `tags` saying whether each is an Int, a Float64 or a
/// Bool. Returns 0 when the value cannot be made here, and the VM then makes it.
unsafe extern "C" fn native_make_function(
    arena: *mut NativeListArena,
    target: i64,
    count: i64,
    words: *const i64,
    tags: *const i64,
) -> i64 {
    let (Ok(target), Ok(count)) = (usize::try_from(target), usize::try_from(count)) else {
        return 0;
    };
    if arena.is_null() {
        return 0;
    }
    // SAFETY: generated code passes `count` words and tags it has just written.
    let (words, tags) = unsafe {
        if count == 0 {
            (&[][..], &[][..])
        } else {
            (
                std::slice::from_raw_parts(words, count),
                std::slice::from_raw_parts(tags, count),
            )
        }
    };
    // SAFETY: the arena belongs to the native invocation making this call.
    let arena_ref = unsafe { &mut *arena };
    let Some(context) = arena_ref.runtime_context.as_ref() else {
        return 0;
    };
    let Some(callee) = context.artifact.functions.get(target) else {
        return 0;
    };
    if callee.parameters.len() < count {
        return 0;
    }
    let mut captured = Vec::with_capacity(count);
    for ((word, tag), ty) in words.iter().zip(tags).zip(&callee.parameters) {
        captured.push(
            match arena_ref.materialize_native_capture(*word, *tag, ty) {
                Some(value) => value,
                None => return 0,
            },
        );
    }
    let value = if count == 0 {
        Value::Function(target)
    } else {
        Value::Closure(target, Shared::new(captured))
    };
    // The closure holds its own copy of each list it captured, and the interpreter finds it as
    // one more holder of the list: the next update in place copies the list first.
    let lists: Vec<i64> = words
        .iter()
        .zip(tags)
        .zip(&callee.parameters)
        .filter(|((_, tag), ty)| **tag == 4 && matches!(ty, Type::List(_)))
        .map(|((word, _), _)| *word)
        .collect();
    let handle = arena_ref.store_value(value).unwrap_or(0);
    if handle != 0 {
        for word in lists {
            arena_ref.mark_copy_on_write(word);
        }
    }
    handle
}

/// Whether the types of `callee` after its `held` captured parameters are those a wide signature
/// word names (see `native_backend::native_fn_wide_signature_word`).
#[cold]
#[inline(never)]
fn wide_signature_matches(
    callee: &guion_model::Function,
    held: usize,
    signature: i64,
    records: &[guion_model::RecordDefinition],
) -> bool {
    let mask = (1_i64 << native_backend::NATIVE_WIDE_CODE_BITS) - 1;
    let code = |ty: &Type| native_backend::native_fn_wide_code(ty, records).unwrap_or(0);
    let shift = |position: usize| position as u32 * native_backend::NATIVE_WIDE_CODE_BITS;
    callee.parameters[held..]
        .iter()
        .enumerate()
        .all(|(position, ty)| code(ty) == (signature >> shift(position)) & mask)
        && code(&callee.result) == (signature >> shift(8)) & mask
}

/// Looks up the function value behind `handle` for a call with `argc` arguments whose types are
/// `signature` (see `native_fn_signature_word`). On success it writes the captured values to the
/// front of `args`, the number of them and the function index to `meta`, and returns the address
/// of the function's machine code. It returns 0 for anything the VM must handle: a value that is
/// not a function of this program, a wrong arity or type, a captured value that is not a machine
/// word, a target without machine code.
unsafe extern "C" fn native_resolve_function(
    arena: *mut NativeListArena,
    handle: i64,
    argc: i64,
    signature: i64,
    args: *mut i64,
    meta: *mut i64,
) -> i64 {
    let Ok(argc) = usize::try_from(argc) else {
        return 0;
    };
    if arena.is_null() || args.is_null() || meta.is_null() {
        return 0;
    }
    // SAFETY: the arena belongs to the native invocation making this call.
    let arena_ref = unsafe { &*arena };
    let Some(context) = arena_ref.runtime_context.as_ref() else {
        return 0;
    };
    let (index, captured): (usize, &[Value]) =
        match native_backend::native_fn_immediate_index(handle) {
            Some(index) => (index, &[]),
            None => match arena_ref.value(handle) {
                Some(Value::Function(index)) => (*index, &[]),
                Some(Value::Closure(index, values)) => (*index, values.as_slice()),
                _ => return 0,
            },
        };
    let Some(callee) = context.artifact.functions.get(index) else {
        return 0;
    };
    let held = captured.len();
    // SAFETY: the instance outlives the arena attached to it.
    let room = unsafe { context.instance.as_ref() }
        .and_then(|instance| instance.native_code.as_ref())
        .map_or(0, |code| code.max_captured());
    if held > room || callee.parameters.len() != held + argc {
        return 0;
    }
    let code = |ty: &Type| native_backend::native_fn_type_code(ty).unwrap_or(0);
    let types_match = if signature >= 0 {
        callee.parameters[held..]
            .iter()
            .enumerate()
            .all(|(position, ty)| code(ty) == (signature >> (position * 4)) & 0xF)
            && code(&callee.result) == (signature >> 48) & 0xF
    } else {
        wide_signature_matches(callee, held, signature, &context.artifact.records)
    };
    if !types_match {
        return 0;
    }
    for (position, (value, ty)) in captured.iter().zip(&callee.parameters).enumerate() {
        let word = match (value, ty) {
            (Value::Int(value), Type::Int) => match value.to_i64() {
                Some(word) => word,
                None => return 0,
            },
            (Value::Float64(value), Type::Float64) => value.get().to_bits() as i64,
            (Value::Bool(value), Type::Bool) => i64::from(*value),
            // A list, text or function value is held in the arena for the closure.
            _ => return native_resolve_held_captures(arena, handle, signature, args, meta),
        };
        // SAFETY: the array has room for the program's most captured values (`max_captured`).
        unsafe { *args.add(position) = word };
    }
    // SAFETY: the instance outlives the arena attached to it.
    let entry = unsafe { context.instance.as_ref() }
        .and_then(|instance| instance.native_code.as_ref())
        .and_then(|code| code.indirect_entry(index));
    let Some(entry) = entry else {
        return 0;
    };
    // SAFETY: `meta` points at two words.
    unsafe {
        *meta = held as i64;
        *meta.add(1) = index as i64;
    }
    entry as i64
}

/// `native_resolve_function` for a closure over a list, text or function value: the held words
/// of its captured values (made the first time, see `NativeListArena::captured_words`) go first
/// in `args`. The target is looked up before anything is held, so a call that goes to the
/// interpreter leaves the arena as it was.
#[cold]
#[inline(never)]
fn native_resolve_held_captures(
    arena: *mut NativeListArena,
    handle: i64,
    signature: i64,
    args: *mut i64,
    meta: *mut i64,
) -> i64 {
    // SAFETY: the arena belongs to the native invocation making this call.
    let arena = unsafe { &mut *arena };
    let Some(context) = arena.runtime_context.as_ref() else {
        return 0;
    };
    let Some(Value::Closure(index, captured)) = arena.value(handle) else {
        return 0;
    };
    let index = *index;
    let held = captured.len();
    // SAFETY: the instance outlives the arena attached to it.
    let entry = unsafe { context.instance.as_ref() }
        .and_then(|instance| instance.native_code.as_ref())
        .and_then(|code| code.indirect_entry(index));
    let Some(entry) = entry else {
        return 0;
    };
    let _ = signature;
    if let Some(words) = arena.cached_captured_words(captured) {
        for (position, word) in words.iter().enumerate() {
            // SAFETY: the array has room for the program's most captured values (`max_captured`).
            unsafe { *args.add(position) = *word };
        }
        // SAFETY: `meta` points at two words.
        unsafe {
            *meta = held as i64;
            *meta.add(1) = index as i64;
        }
        return entry as i64;
    }
    let captured = captured.clone();
    let Some(callee) = context.artifact.functions.get(index) else {
        return 0;
    };
    let types = callee.parameters[..held].to_vec();
    let Some(words) = arena.captured_words(&captured, &types) else {
        return 0;
    };
    for (position, word) in words.into_iter().enumerate() {
        // SAFETY: the array has room for the program's most captured values (`max_captured`).
        unsafe { *args.add(position) = word };
    }
    // SAFETY: `meta` points at two words.
    unsafe {
        *meta = held as i64;
        *meta.add(1) = index as i64;
    }
    entry as i64
}

unsafe extern "C" fn native_charge_record(arena: *mut NativeListArena, bytes: i64) -> i32 {
    if arena.is_null() || bytes < 0 {
        return 0;
    }
    let Ok(bytes) = usize::try_from(bytes) else {
        return 0;
    };
    let arena = unsafe { &mut *arena };
    let ok = arena.charge(bytes);
    if ok {
        arena.record_record_charge(bytes);
    }
    i32::from(ok)
}

/// Charges what reading a value copies. The runtime profile counts new records, which this is not.
unsafe extern "C" fn native_charge_copy(arena: *mut NativeListArena, bytes: i64) -> i32 {
    match (arena.is_null(), usize::try_from(bytes)) {
        // SAFETY: the arena is the one of the running call.
        (false, Ok(bytes)) => i32::from(unsafe { &mut *arena }.charge(bytes)),
        _ => 0,
    }
}

extern "C" fn native_math(code: i64, a: f64, b: f64) -> f64 {
    u8::try_from(code)
        .ok()
        .and_then(guion_model::MathFunction::from_code)
        .map_or(f64::NAN, |function| {
            guion_vm_core::math_or_nan(function, a, b)
        })
}

unsafe extern "C" fn native_make_tagged_value(
    arena: *mut NativeListArena,
    kind: i64,
    payload_tag: i64,
    payload: i64,
) -> i64 {
    if arena.is_null() {
        return 0;
    }
    if kind == NATIVE_ADOPT_LIST {
        // Not a new tagged value: the list the one named holds, as machine code reads it
        // (`payload_tag` is the list's interned type).
        return match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            (&mut *arena).adopt_list_payload(payload, payload_tag)
        })) {
            Ok(Some(handle)) => handle,
            Ok(None) | Err(_) => 0,
        };
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        (&mut *arena).store_native_tagged_value(kind, payload_tag, payload)
    })) {
        Ok(Some(handle)) => handle,
        Ok(None) | Err(_) => 0,
    }
}

unsafe extern "C" fn native_charge_value_clone(arena: *mut NativeListArena, handle: i64) -> i32 {
    if arena.is_null() {
        return 0;
    }
    let arena = unsafe { &mut *arena };
    if let Some(value) = arena.constant_value(handle) {
        return i32::from(arena.charge(cloned_value_allocation(value)));
    }
    if handle < 0 {
        let Some(bytes) = arena.tagged_clone_charge_bytes(handle) else {
            return 0;
        };
        return i32::from(arena.charge(bytes));
    }
    // A record a batch reads in place, or one of the arena's values.
    let held = if NativeListArena::borrowed_parts(handle).is_some() {
        arena.value(handle)
    } else {
        usize::try_from(handle.checked_sub(1).unwrap_or(-1))
            .ok()
            .and_then(|index| arena.values.get(index))
    };
    let Some(bytes) = held.map(cloned_value_allocation) else {
        return 0;
    };
    i32::from(arena.charge(bytes))
}

// This is the fixed callback ABI emitted by Cranelift; its arguments cannot be bundled.
#[allow(clippy::too_many_arguments)]
unsafe fn native_direct_operation_impl(
    operation: i64,
    argument_count: usize,
    arena: *mut NativeListArena,
    function_index: i64,
    instruction_index: i64,
    depth: i64,
    first: i64,
    first_tag: i64,
    second: i64,
    second_tag: i64,
    third: i64,
    third_tag: i64,
    fourth: i64,
    fourth_tag: i64,
    fifth: i64,
    fifth_tag: i64,
    sixth: i64,
    sixth_tag: i64,
    seventh: i64,
    seventh_tag: i64,
    eighth: i64,
    eighth_tag: i64,
    result_tag: i64,
    output: *mut i64,
) -> i32 {
    if arena.is_null() || output.is_null() || argument_count > 8 {
        return 0;
    }
    let values = [first, second, third, fourth, fifth, sixth, seventh, eighth];
    let tags = [
        first_tag,
        second_tag,
        third_tag,
        fourth_tag,
        fifth_tag,
        sixth_tag,
        seventh_tag,
        eighth_tag,
    ];
    // SAFETY: these pointers are supplied by the active JIT invocation.
    let arena = unsafe { &mut *arena };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        arena.execute_native_operation(NativeOperationRequest {
            operation,
            function_index,
            instruction_index,
            depth,
            arguments: &values[..argument_count],
            argument_tags: &tags[..argument_count],
            result_tag,
        })
    })) {
        Ok(Some(value)) => {
            // SAFETY: the generated caller provides one writable i64 result slot.
            unsafe { output.write(value) };
            1
        }
        Ok(None) => 0,
        Err(_) => {
            arena.record_bridge_panic(function_index, instruction_index);
            0
        }
    }
}

macro_rules! native_direct_operation_entry {
    ($name:ident, $operation:expr, $argument_count:expr) => {
        unsafe extern "C" fn $name(
            arena: *mut NativeListArena,
            function_index: i64,
            instruction_index: i64,
            depth: i64,
            first: i64,
            first_tag: i64,
            second: i64,
            second_tag: i64,
            third: i64,
            third_tag: i64,
            fourth: i64,
            fourth_tag: i64,
            fifth: i64,
            fifth_tag: i64,
            sixth: i64,
            sixth_tag: i64,
            seventh: i64,
            seventh_tag: i64,
            eighth: i64,
            eighth_tag: i64,
            result_tag: i64,
            output: *mut i64,
        ) -> i32 {
            unsafe {
                native_direct_operation_impl(
                    $operation,
                    $argument_count,
                    arena,
                    function_index,
                    instruction_index,
                    depth,
                    first,
                    first_tag,
                    second,
                    second_tag,
                    third,
                    third_tag,
                    fourth,
                    fourth_tag,
                    fifth,
                    fifth_tag,
                    sixth,
                    sixth_tag,
                    seventh,
                    seventh_tag,
                    eighth,
                    eighth_tag,
                    result_tag,
                    output,
                )
            }
        }
    };
}

native_direct_operation_entry!(
    native_direct_frames_0,
    native_backend::NATIVE_BRIDGE_FRAMES,
    0
);
native_direct_operation_entry!(
    native_direct_json_parse,
    native_backend::NATIVE_BRIDGE_JSON_PARSE,
    1
);
native_direct_operation_entry!(
    native_direct_json_try_text,
    native_backend::NATIVE_BRIDGE_JSON_TRY_TEXT,
    1
);
native_direct_operation_entry!(
    native_direct_json_try_get,
    native_backend::NATIVE_BRIDGE_JSON_TRY_GET,
    2
);
native_direct_operation_entry!(
    native_direct_json_try_int,
    native_backend::NATIVE_BRIDGE_JSON_TRY_INT,
    1
);
native_direct_operation_entry!(
    native_direct_file_next_line,
    native_backend::NATIVE_BRIDGE_FILE_NEXT_LINE,
    1
);
native_direct_operation_entry!(
    native_direct_get_field,
    native_backend::NATIVE_BRIDGE_GET_FIELD,
    1
);
native_direct_operation_entry!(native_direct_args, native_backend::NATIVE_BRIDGE_ARGS, 0);
native_direct_operation_entry!(
    native_direct_text_equal,
    native_backend::NATIVE_BRIDGE_TEXT_EQUAL,
    2
);
native_direct_operation_entry!(
    native_direct_print_err,
    native_backend::NATIVE_BRIDGE_PRINT_ERR,
    1
);
native_direct_operation_entry!(
    native_direct_make_typed_map,
    native_backend::NATIVE_BRIDGE_MAKE_TYPED_MAP,
    0
);
native_direct_operation_entry!(
    native_direct_json_array,
    native_backend::NATIVE_BRIDGE_JSON_ARRAY,
    0
);
native_direct_operation_entry!(
    native_direct_map_keys,
    native_backend::NATIVE_BRIDGE_MAP_KEYS,
    1
);
native_direct_operation_entry!(
    native_direct_json_index,
    native_backend::NATIVE_BRIDGE_JSON_INDEX,
    2
);
native_direct_operation_entry!(
    native_direct_text_chars,
    native_backend::NATIVE_BRIDGE_TEXT_CHARS,
    1
);
native_direct_operation_entry!(
    native_direct_json_get,
    native_backend::NATIVE_BRIDGE_JSON_GET,
    2
);
native_direct_operation_entry!(
    native_direct_json_stringify,
    native_backend::NATIVE_BRIDGE_JSON_STRINGIFY,
    1
);
native_direct_operation_entry!(
    native_direct_text_concat,
    native_backend::NATIVE_BRIDGE_TEXT_CONCAT,
    2
);
native_direct_operation_entry!(
    native_direct_json_object,
    native_backend::NATIVE_BRIDGE_JSON_OBJECT,
    0
);
native_direct_operation_entry!(
    native_direct_map_index,
    native_backend::NATIVE_BRIDGE_MAP_INDEX,
    2
);
native_direct_operation_entry!(
    native_direct_map_set,
    native_backend::NATIVE_BRIDGE_MAP_SET,
    native_backend::MAP_SET_ARGUMENTS
);
native_direct_operation_entry!(
    native_direct_json_int,
    native_backend::NATIVE_BRIDGE_JSON_INT,
    1
);
native_direct_operation_entry!(
    native_direct_map_has,
    native_backend::NATIVE_BRIDGE_MAP_HAS,
    2
);
native_direct_operation_entry!(
    native_direct_json_text,
    native_backend::NATIVE_BRIDGE_JSON_TEXT,
    1
);
native_direct_operation_entry!(
    native_direct_file_open_lines,
    native_backend::NATIVE_BRIDGE_FILE_OPEN_LINES,
    1
);
native_direct_operation_entry!(
    native_direct_file_close,
    native_backend::NATIVE_BRIDGE_FILE_CLOSE,
    1
);
native_direct_operation_entry!(
    native_direct_text_collapse_whitespace,
    native_backend::NATIVE_BRIDGE_TEXT_COLLAPSE_WHITESPACE,
    1
);
native_direct_operation_entry!(
    native_direct_time_parse_timestamp,
    native_backend::NATIVE_BRIDGE_TIME_PARSE_TIMESTAMP,
    1
);
native_direct_operation_entry!(
    native_direct_time_format_utc,
    native_backend::NATIVE_BRIDGE_TIME_FORMAT_UTC,
    1
);
native_direct_operation_entry!(
    native_direct_text_slice,
    native_backend::NATIVE_BRIDGE_TEXT_SLICE,
    3
);
native_direct_operation_entry!(
    native_direct_json_set_local,
    native_backend::NATIVE_BRIDGE_JSON_SET_LOCAL,
    4
);
native_direct_operation_entry!(
    native_direct_json_push_local,
    native_backend::NATIVE_BRIDGE_JSON_PUSH_LOCAL,
    3
);
native_direct_operation_entry!(
    native_direct_text_find,
    native_backend::NATIVE_BRIDGE_TEXT_FIND,
    3
);
native_direct_operation_entry!(
    native_direct_text_split,
    native_backend::NATIVE_BRIDGE_TEXT_SPLIT,
    2
);
native_direct_operation_entry!(
    native_direct_text_replace,
    native_backend::NATIVE_BRIDGE_TEXT_REPLACE,
    3
);
native_direct_operation_entry!(
    native_direct_text_trim,
    native_backend::NATIVE_BRIDGE_TEXT_TRIM,
    1
);
native_direct_operation_entry!(
    native_direct_text_join,
    native_backend::NATIVE_BRIDGE_TEXT_JOIN,
    2
);
native_direct_operation_entry!(
    native_direct_array_1,
    native_backend::NATIVE_BRIDGE_ARRAY,
    1
);
native_direct_operation_entry!(
    native_direct_array_2,
    native_backend::NATIVE_BRIDGE_ARRAY,
    2
);
native_direct_operation_entry!(
    native_direct_array_3,
    native_backend::NATIVE_BRIDGE_ARRAY,
    3
);
native_direct_operation_entry!(
    native_direct_frames_1,
    native_backend::NATIVE_BRIDGE_FRAMES,
    1
);
native_direct_operation_entry!(
    native_direct_frames_2,
    native_backend::NATIVE_BRIDGE_FRAMES,
    2
);
native_direct_operation_entry!(
    native_direct_frames_3,
    native_backend::NATIVE_BRIDGE_FRAMES,
    3
);
native_direct_operation_entry!(
    native_direct_frames_4,
    native_backend::NATIVE_BRIDGE_FRAMES,
    4
);
native_direct_operation_entry!(
    native_direct_frames_5,
    native_backend::NATIVE_BRIDGE_FRAMES,
    5
);
native_direct_operation_entry!(
    native_direct_frames_6,
    native_backend::NATIVE_BRIDGE_FRAMES,
    6
);
native_direct_operation_entry!(
    native_direct_frames_7,
    native_backend::NATIVE_BRIDGE_FRAMES,
    7
);
native_direct_operation_entry!(
    native_direct_frames_8,
    native_backend::NATIVE_BRIDGE_FRAMES,
    8
);
native_direct_operation_entry!(native_direct_show_1, native_backend::NATIVE_BRIDGE_SHOW, 1);
native_direct_operation_entry!(native_direct_show_2, native_backend::NATIVE_BRIDGE_SHOW, 2);
native_direct_operation_entry!(
    native_direct_collection_1,
    native_backend::NATIVE_BRIDGE_COLLECTION,
    1
);
native_direct_operation_entry!(
    native_direct_collection_2,
    native_backend::NATIVE_BRIDGE_COLLECTION,
    2
);
native_direct_operation_entry!(
    native_direct_collection_3,
    native_backend::NATIVE_BRIDGE_COLLECTION,
    3
);
native_direct_operation_entry!(native_direct_list_1, native_backend::NATIVE_BRIDGE_LIST, 1);
native_direct_operation_entry!(native_direct_list_2, native_backend::NATIVE_BRIDGE_LIST, 2);
native_direct_operation_entry!(native_direct_list_3, native_backend::NATIVE_BRIDGE_LIST, 3);
native_direct_operation_entry!(
    native_direct_text_length,
    native_backend::NATIVE_BRIDGE_TEXT_LENGTH,
    1
);
native_direct_operation_entry!(
    native_direct_number_to_text,
    native_backend::NATIVE_BRIDGE_NUMBER_TO_TEXT,
    1
);
native_direct_operation_entry!(
    native_direct_text_lower,
    native_backend::NATIVE_BRIDGE_TEXT_LOWER,
    1
);
native_direct_operation_entry!(
    native_direct_text_upper,
    native_backend::NATIVE_BRIDGE_TEXT_UPPER,
    1
);
unsafe extern "C" fn native_direct_make_record(
    arena: *mut NativeListArena,
    function_index: i64,
    instruction_index: i64,
    depth: i64,
    values: *const i64,
    tags: *const i64,
    argument_count: i64,
    result_tag: i64,
    output: *mut i64,
) -> i32 {
    let Ok(argument_count) = usize::try_from(argument_count) else {
        return 0;
    };
    if arena.is_null()
        || output.is_null()
        || (argument_count > 0 && (values.is_null() || tags.is_null()))
        || argument_count > 16_384
    {
        return 0;
    }
    let values = if argument_count == 0 {
        &[]
    } else {
        // SAFETY: generated code allocates both arrays for this exact count.
        unsafe { std::slice::from_raw_parts(values, argument_count) }
    };
    let tags = if argument_count == 0 {
        &[]
    } else {
        // SAFETY: generated code allocates both arrays for this exact count.
        unsafe { std::slice::from_raw_parts(tags, argument_count) }
    };
    // SAFETY: the arena belongs to the synchronous native invocation.
    let arena = unsafe { &mut *arena };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        arena.execute_native_operation(NativeOperationRequest {
            operation: native_backend::NATIVE_BRIDGE_MAKE_RECORD,
            function_index,
            instruction_index,
            depth,
            arguments: values,
            argument_tags: tags,
            result_tag,
        })
    })) {
        Ok(Some(value)) => {
            // SAFETY: the generated caller provides one writable i64 result slot.
            unsafe { output.write(value) };
            1
        }
        Ok(None) => 0,
        Err(_) => {
            arena.record_bridge_panic(function_index, instruction_index);
            0
        }
    }
}

/// Start of a function that has callers and loop safepoints: notes where the arena stands, in the
/// function's frame, so its safepoints retire only what the function made.
unsafe extern "C" fn native_frame_mark(arena: *mut NativeListArena, mark: *mut ArenaMark) {
    if arena.is_null() || mark.is_null() {
        return;
    }
    // SAFETY: the arena belongs to the synchronous native invocation, and `mark` points at room
    // for one mark in the caller's frame.
    unsafe { mark.write((*arena).frame_mark()) };
}

/// Loop-backedge safepoint. `triples` points at `count` `(slot, tag, handle)` words.
/// `mark` is the frame's mark when the function has callers, and null when nothing calls it.
/// Returns non-zero only when the arena failed after being emptied.
unsafe extern "C" fn native_loop_safepoint(
    arena: *mut NativeListArena,
    triples: *mut [i64; 3],
    count: i64,
    depth: i64,
    mark: *mut ArenaMark,
) -> i32 {
    if arena.is_null() {
        return 0;
    }
    let arena = unsafe { &mut *arena };
    arena.row_copy_bytes = 0;
    let roots: &mut [[i64; 3]] = if triples.is_null() || count <= 0 {
        &mut []
    } else {
        unsafe { std::slice::from_raw_parts_mut(triples, count as usize) }
    };
    if !mark.is_null() {
        // The frames above this one hold handles this safepoint does not know, so it retires
        // only the handles made since the frame started; the roots are all this frame holds.
        if arena.reclaim_dead_handles_since(unsafe { &mut *mark }, roots) {
            return i32::from(arena.host_error.is_some());
        }
        return 0;
    }
    // Below the frame that entered machine code, the arena holds handles of frames whose roots
    // this safepoint does not know, so nothing may be retired.
    if usize::try_from(depth).ok() != Some(arena.entry_depth) || !arena.reclaim_due() {
        return 0;
    }
    arena.reclaim_dead_handles(roots);
    i32::from(arena.host_error.is_some())
}

/// Loop-backedge check in functions that print: every `FLUSH_TICK_BACKEDGES` backedges, writes out
/// held output that is older than the flush interval. Non-zero means carry on; zero means writing
/// failed (the error is kept for the host).
unsafe extern "C" fn native_flush_tick(arena: *mut NativeListArena) -> i32 {
    if arena.is_null() {
        return 1;
    }
    i32::from(unsafe { &mut *arena }.flush_tick())
}

unsafe extern "C" fn native_count_guest_branch(arena: *mut NativeListArena) {
    if !arena.is_null() {
        unsafe { &*arena }.record_guest_conditional_branch();
    }
}

unsafe extern "C" fn native_print(arena: *mut NativeListArena, value: i64, kind: i64) -> i32 {
    if arena.is_null() {
        return 0;
    }
    i32::from(unsafe { &mut *arena }.print(value, kind))
}

fn http_effect_target(method: &str, url: &str) -> String {
    let host = guion_http::Url::parse(url)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        })
        .unwrap_or_else(|| "invalid-url".into());
    format!("{method} {host}")
}

fn native_runtime_error(
    artifact: &Artifact,
    native_trace: &[(usize, usize)],
    code: impl Into<String>,
    message: impl Into<String>,
    fault_span: Span,
) -> RuntimeError {
    let mut error = RuntimeError::new(code, message, fault_span);
    for (function_index, instruction_index) in native_trace.iter().rev() {
        if let Some(span) = artifact
            .functions
            .get(*function_index)
            .and_then(|function| function.code.get(*instruction_index))
            .map(|instruction| instruction.span)
        {
            error.trace.push(span);
        }
    }
    error
}

/// How many of `invoke`'s latest results an instance keeps, to pass back without a walk.
const RECENT_RESULTS_KEPT: usize = 4;

/// Whether two values are the same shared record, list or map (not merely equal).
fn same_shared(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Record(left_name, left), Value::Record(right_name, right)) => {
            left_name == right_name && Shared::ptr_eq(left, right)
        }
        (Value::List(left), Value::List(right)) => Shared::ptr_eq(left, right),
        (Value::Map(left), Value::Map(right)) => Shared::ptr_eq(left, right),
        _ => false,
    }
}

fn input_value_allocation(value: &Value) -> usize {
    match value {
        Value::Closure(_, captured) => size_of::<Value>()
            .saturating_add(size_of::<Vec<Value>>())
            .saturating_add(captured.len().saturating_mul(size_of::<Value>()))
            .saturating_add(
                captured
                    .iter()
                    .map(input_value_allocation)
                    .fold(0usize, usize::saturating_add),
            ),
        Value::Record(name, fields) => size_of::<Value>()
            .saturating_add(size_of::<String>() + name.len())
            .saturating_add(size_of::<Vec<Value>>())
            .saturating_add(fields.len().saturating_mul(size_of::<Value>()))
            .saturating_add(
                fields
                    .iter()
                    .map(input_value_allocation)
                    .fold(0usize, usize::saturating_add),
            ),
        Value::List(items) => size_of::<Value>()
            .saturating_add(size_of::<Vec<Value>>())
            .saturating_add(items.len().saturating_mul(size_of::<Value>()))
            .saturating_add(
                items
                    .iter()
                    .map(input_value_allocation)
                    .fold(0usize, usize::saturating_add),
            ),
        Value::Float64List(items) => size_of::<Value>()
            .saturating_add(size_of::<Vec<Float64>>())
            .saturating_add(items.len().saturating_mul(size_of::<Float64>())),
        Value::Array(array) => {
            size_of::<Value>().saturating_add(guion_vm_core::array_allocation(array))
        }
        Value::Map(items) => size_of::<Value>().saturating_add(
            items
                .iter()
                .map(|(key, value)| {
                    size_of::<String>()
                        .saturating_add(key.len())
                        .saturating_add(size_of::<Value>() * 3)
                        .saturating_add(input_value_allocation(value))
                })
                .fold(0usize, usize::saturating_add),
        ),
        Value::Json(_) => 0,
        Value::Task(_) | Value::Channel(_) => size_of::<Value>(),
        Value::OptionSome(value) | Value::ResultOk(value) | Value::ResultErr(value) => {
            size_of::<Value>().saturating_add(input_value_allocation(value))
        }
        Value::Int(value) => size_of::<Value>() + size_of::<BigInt>() + value.digit_count(),
        Value::Text(value) => size_of::<Value>() + size_of::<String>() + value.len(),
        Value::Bytes(value) => size_of::<Value>() + size_of::<Vec<u8>>() + value.len(),
        Value::TaskError(error) => {
            size_of::<Value>()
                + size_of::<TaskErrorValue>()
                + error.code.len()
                + error.message.len()
                + error.trace.len().saturating_mul(size_of::<Span>())
        }
        Value::JsonError(error) => {
            size_of::<Value>()
                + size_of::<JsonErrorValue>()
                + error.code.len()
                + error.message.len()
        }
        Value::FileError(error) => {
            size_of::<Value>()
                + size_of::<FileErrorValue>()
                + error.code.len()
                + error.message.len()
                + error.trace.len().saturating_mul(size_of::<Span>())
        }
        Value::HttpError(error) => {
            size_of::<Value>()
                + size_of::<HttpErrorValue>()
                + error.code.len()
                + error.message.len()
                + error.trace.len().saturating_mul(size_of::<Span>())
        }
        Value::NativeResource(resource) => size_of::<Value>() + resource.kind().len(),
        Value::Float64(_)
        | Value::Bool(_)
        | Value::OptionNone
        | Value::Function(_)
        | Value::Unit => size_of::<Value>(),
    }
}

fn runtime_reader_handle(
    value: &Value,
    span: Span,
) -> Result<stdlib_data::FileReaderHandle, RuntimeError> {
    let Value::NativeResource(resource) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "file reader operation requires FileReader",
            span,
        ));
    };
    let (kind, owner, id) = resource.parts();
    if kind != "FileReader" {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "resource is not a FileReader",
            span,
        ));
    }
    Ok(stdlib_data::FileReaderHandle::from_parts(owner, id))
}

fn runtime_writer_handle(
    value: &Value,
    span: Span,
) -> Result<stdlib_data::FileReaderHandle, RuntimeError> {
    let Value::NativeResource(resource) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "file writer operation requires FileWriter",
            span,
        ));
    };
    let (kind, owner, id) = resource.parts();
    if kind != "FileWriter" {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "resource is not a FileWriter",
            span,
        ));
    }
    Ok(stdlib_data::FileReaderHandle::from_parts(owner, id))
}

fn writer_error_code(kind: stdlib_data::ReaderErrorKind) -> &'static str {
    match kind {
        stdlib_data::ReaderErrorKind::Limit => "R_FILE_LIMIT",
        stdlib_data::ReaderErrorKind::ForeignOwner => "R_RESOURCE_OWNER",
        stdlib_data::ReaderErrorKind::Closed => "R_RESOURCE_CLOSED",
        stdlib_data::ReaderErrorKind::Stale => "R_RESOURCE_STALE",
        stdlib_data::ReaderErrorKind::Mode => "R_RESOURCE_MODE",
        stdlib_data::ReaderErrorKind::Exists => "R_FILE_EXISTS",
        stdlib_data::ReaderErrorKind::InvalidUtf8 | stdlib_data::ReaderErrorKind::Io => {
            "R_FILE_WRITE"
        }
    }
}

fn runtime_sql_values(
    value: &Value,
    span: Span,
) -> Result<Vec<stdlib_services::SqlValue>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "SQLite parameters must be List[SqlValue]",
            span,
        ));
    };
    items
        .iter()
        .map(|item| {
            let Value::Record(name, fields) = item else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "SQLite parameter must be SqlValue",
                    span,
                ));
            };
            if name != "SqlValue" || fields.len() != 5 {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid SqlValue record",
                    span,
                ));
            }
            let (
                Value::Text(kind),
                Value::Int(integer),
                Value::Float64(real),
                Value::Text(text),
                Value::Bytes(blob),
            ) = (&fields[0], &fields[1], &fields[2], &fields[3], &fields[4])
            else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid SqlValue payload",
                    span,
                ));
            };
            let integer_i64 = integer.to_i64();
            let zero_integer = integer == &BigInt::zero();
            let zero_real = real.get() == 0.0;
            let empty_text = text.is_empty();
            let empty_blob = blob.is_empty();
            let decoded = match kind.as_ref() {
                "null" if zero_integer && zero_real && empty_text && empty_blob => {
                    stdlib_services::SqlValue::Null
                }
                "integer" if integer_i64.is_some() && zero_real && empty_text && empty_blob => {
                    stdlib_services::SqlValue::Integer(integer_i64.unwrap())
                }
                "real" if zero_integer && real.get().is_finite() && empty_text && empty_blob => {
                    stdlib_services::SqlValue::Real(real.get())
                }
                "text" if zero_integer && zero_real && empty_blob => {
                    stdlib_services::SqlValue::Text(text.to_string())
                }
                "blob" if zero_integer && zero_real && empty_text => {
                    stdlib_services::SqlValue::Blob(blob.as_ref().clone())
                }
                _ => return Err(RuntimeError::new(
                    "R_SQLITE_VALUE",
                    "SqlValue kind and payload fields are inconsistent or outside SQLite's range",
                    span,
                )),
            };
            Ok(decoded)
        })
        .collect()
}

fn service_sql_value(value: stdlib_services::SqlValue) -> Value {
    let (kind, integer, real, text, blob) = match value {
        stdlib_services::SqlValue::Null => ("null", 0, 0.0, String::new(), Vec::new()),
        stdlib_services::SqlValue::Integer(value) => {
            ("integer", value, 0.0, String::new(), Vec::new())
        }
        stdlib_services::SqlValue::Real(value) => ("real", 0, value, String::new(), Vec::new()),
        stdlib_services::SqlValue::Text(value) => ("text", 0, 0.0, value, Vec::new()),
        stdlib_services::SqlValue::Blob(value) => ("blob", 0, 0.0, String::new(), value),
    };
    Value::Record(
        "SqlValue".into(),
        Shared::new(vec![
            Value::Text(kind.into()),
            Value::Int(BigInt::from_i64(integer)),
            Value::Float64(Float64::new(real).expect("SQLite service returns finite reals")),
            Value::Text(text.into()),
            Value::Bytes(Shared::new(blob)),
        ]),
    )
}

fn reader_runtime_error(
    kind: stdlib_data::ReaderErrorKind,
    message: String,
    line: usize,
    column: usize,
    span: Span,
) -> RuntimeError {
    let code = match kind {
        stdlib_data::ReaderErrorKind::Closed => "R_RESOURCE_CLOSED",
        stdlib_data::ReaderErrorKind::Stale => "R_RESOURCE_STALE",
        stdlib_data::ReaderErrorKind::ForeignOwner => "R_RESOURCE_OWNER",
        stdlib_data::ReaderErrorKind::Mode => "R_RESOURCE_MODE",
        stdlib_data::ReaderErrorKind::InvalidUtf8 => "R_FILE_UTF8",
        stdlib_data::ReaderErrorKind::Limit => "R_FILE_LIMIT",
        stdlib_data::ReaderErrorKind::Io => "R_FILE_READ",
        stdlib_data::ReaderErrorKind::Exists => "R_FILE_EXISTS",
    };
    let mut error = RuntimeError::new(code, message, span);
    if line > 0 {
        error.trace.push(Span {
            line,
            column,
            ..span
        });
    }
    error
}

#[cfg(test)]
mod unique_json_parser_tests {
    use super::{parse_unique_json, parse_unique_shared_json, JsonDecodeError};

    #[test]
    fn rejects_escaped_duplicate_keys_with_the_duplicate_location() {
        let source = "{\n \"rows\": [{\"name\": \"first\", \"\\u006eame\": \"second\"}]\n}";
        match parse_unique_json(source) {
            Err(JsonDecodeError::DuplicateKey { key, line, column }) => {
                assert_eq!(key, "name");
                assert_eq!((line, column), (2, 29));
            }
            other => panic!("expected duplicate-key error, got {other:?}"),
        }
    }

    #[test]
    fn retains_arbitrary_precision_numbers_and_nested_objects() {
        let source = r#"{"rows":[{"value":123456789012345678901234567890,"label":"東京"}]}"#;
        let value = parse_unique_json(source).expect("valid JSON should parse");
        assert_eq!(
            value["rows"][0]["value"].to_string(),
            "123456789012345678901234567890"
        );
        assert_eq!(value["rows"][0]["label"], "東京");
    }

    #[test]
    fn accepts_user_objects_with_a_key_spelled_like_a_number_token() {
        let source = r#"{"rows":[{"value":{"$serde_json::private::Number":{"nested":1}}}]}"#;
        let value = parse_unique_json(source).expect("reserved-looking object keys are valid JSON");
        assert_eq!(
            value["rows"][0]["value"]["$serde_json::private::Number"]["nested"],
            1
        );

        let numeric_text = r#"{"value":{"\u0024serde_json::private::Number":"123"}}"#;
        let value = parse_unique_json(numeric_text).expect("numeric strings remain strings");
        assert_eq!(value["value"]["$serde_json::private::Number"], "123");
    }

    #[test]
    fn reports_malformed_json_as_a_parser_error() {
        assert!(matches!(
            parse_unique_json("{\"value\": [}"),
            Err(JsonDecodeError::Parse(_))
        ));
    }

    #[test]
    fn shared_parser_matches_generic_parser_for_supported_json_values() {
        for source in [
            "null",
            "true",
            "-17",
            "1.25e3",
            r#"{"rows":[{"value":42,"label":"東京"}]}"#,
            r#"{"rows":[{"value":123456789012345678901234567890,"label":"東京"}]}"#,
            r#"{"value":{"$serde_json::private::Number":{"nested":1}}}"#,
            r#"{"value":{"\u0024serde_json::private::Number":"123"}}"#,
        ] {
            let generic = parse_unique_json(source).expect("generic JSON parser accepts fixture");
            let shared =
                parse_unique_shared_json(source).expect("shared JSON parser accepts fixture");

            assert_eq!(shared.to_value(), generic, "source: {source}");
        }
    }

    #[test]
    fn shared_parser_rejects_escaped_duplicate_keys_at_the_same_location() {
        let source = "{\n \"rows\": [{\"name\": \"first\", \"\\u006eame\": \"second\"}]\n}";

        match parse_unique_shared_json(source) {
            Err(JsonDecodeError::DuplicateKey { key, line, column }) => {
                assert_eq!(key, "name");
                assert_eq!((line, column), (2, 29));
            }
            other => panic!("expected duplicate-key error, got {other:?}"),
        }
    }

    #[test]
    fn shared_parser_reports_malformed_json_as_a_parser_error() {
        assert!(matches!(
            parse_unique_shared_json("{\"value\": [}"),
            Err(JsonDecodeError::Parse(_))
        ));
    }
}

#[cfg(test)]
mod function_cache_tests {
    use super::share_artifact;
    use guion_model::{Artifact, Function, Type};
    use std::sync::Arc;

    #[test]
    fn frame_and_worker_owners_share_immutable_artifact_storage() {
        let function = Function {
            name: "work".into(),
            parameters: vec![],
            result: Type::Int,
            local_count: 0,
            code: vec![],
        };
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "cache-test".into(),
            sources: vec![],
            entry: "work".into(),
            functions: vec![function],
            externals: vec![],
            records: vec![],
        };
        let shared = share_artifact(artifact);

        let first_frame = Arc::clone(&shared);
        let second_worker = Arc::clone(&shared);

        assert!(Arc::ptr_eq(&first_frame, &second_worker));
        assert_eq!(Arc::strong_count(&shared), 3);
    }
}

fn atomic_replace_text(path: &Path, content: &str) -> std::io::Result<()> {
    atomic_replace_bytes(path, content.as_bytes())
}

/// Writes `content` to a temporary file next to `path` and renames it over `path`, so a full disk
/// or a crash leaves the old file whole. The file keeps its permissions; a symbolic link is
/// followed, so the link stays a link and its target is the file replaced.
fn atomic_replace_bytes(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let followed;
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            followed = match fs::canonicalize(path) {
                Ok(target) => target,
                Err(_) => {
                    let link = fs::read_link(path)?;
                    match path.parent() {
                        Some(parent) => parent.join(link),
                        None => link,
                    }
                }
            };
            followed.as_path()
        }
        _ => path,
    };
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| "state".into());
    let permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());

    for _ in 0..32 {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".{name}.guion-tmp-{}-{id}", std::process::id()));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };

        let replacement = (|| {
            file.write_all(content)?;
            if let Some(permissions) = &permissions {
                fs::set_permissions(&temporary, permissions.clone())?;
            }
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, path)
        })();
        if replacement.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return replacement;
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not reserve a unique temporary file name",
    ))
}

fn file_io_error_code(error: &std::io::Error, fallback: &'static str) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "R_FILE_NOT_FOUND",
        std::io::ErrorKind::PermissionDenied => "R_FILE_PERMISSION",
        _ => fallback,
    }
}

fn host_file_path(
    policy: &HostPolicy,
    requested: &str,
    write: bool,
    span: Span,
) -> Result<PathBuf, RuntimeError> {
    host_file_path_with_walk_root(policy, requested, write, span, false)
}

/// The directory entry `requested` names, for operations that act on the entry itself rather
/// than on what a symlink points to (`remove`, `rename`). The parent directory is resolved and
/// confined like a write; the final component is not followed.
fn host_file_entry_path(
    policy: &HostPolicy,
    requested: &str,
    span: Span,
) -> Result<PathBuf, RuntimeError> {
    let requested = &*with_alias_separator(policy, requested);
    if policy
        .file_root_aliases
        .keys()
        .any(|alias| alias.ends_with(':') && requested.trim_end_matches('/') == alias)
    {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "a granted file area itself cannot be removed, renamed or replaced",
            span,
        ));
    }
    let path = Path::new(requested);
    let Some(std::path::Component::Normal(name)) = path.components().next_back() else {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "file path must name an entry inside the granted project root",
            span,
        ));
    };
    let parent = path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = if parent.is_empty() {
        ".".to_owned()
    } else {
        format!("{parent}/.")
    };
    Ok(host_file_path(policy, &parent, true, span)?.join(name))
}

/// The file a piece-file write replaces: the entry `requested` names, with every symbolic link on
/// it followed (a chain of links, relative targets, a link whose target is not there yet: that
/// target is made, as `open(path, "w")` makes it; a loop is an error). The parent of every link's
/// target must exist and, like the parent of the path itself, must lie inside the granted root: a
/// link out of it is refused as a write through it always was.
fn host_piece_destination(
    policy: &HostPolicy,
    requested: &str,
    span: Span,
) -> Result<PathBuf, RuntimeError> {
    let mut entry = host_file_entry_path(policy, requested, span)?;
    // The root the parent of a write is checked against (the same one `host_file_path` uses).
    let spelled = &*with_alias_separator(policy, requested);
    let alias_root = policy
        .file_root_aliases
        .iter()
        .filter(|(alias, _)| {
            spelled
                .strip_prefix(alias.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|(alias, _)| alias.len())
        .map(|(_, root)| root);
    let root = alias_root
        .or(policy.additional_file_roots.last())
        .or(policy.file_root.as_ref())
        .ok_or_else(|| {
            RuntimeError::new(
                "R_HOST_DENIED",
                "file access has no configured project root",
                span,
            )
        })?
        .canonicalize()
        .map_err(|error| {
            RuntimeError::new(
                "R_HOST_DENIED",
                format!("cannot resolve file capability root: {error}"),
                span,
            )
        })?;
    let mut hops = 0;
    loop {
        match fs::symlink_metadata(&entry) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                hops += 1;
                if hops > 40 {
                    return Err(RuntimeError::new(
                        "R_FILE_WRITE",
                        format!("`{requested}` is a loop of symbolic links"),
                        span,
                    ));
                }
                let target = fs::read_link(&entry).map_err(|error| {
                    RuntimeError::new(
                        "R_FILE_WRITE",
                        format!("cannot read the link `{requested}`: {error}"),
                        span,
                    )
                })?;
                let folder = entry.parent().map(Path::to_path_buf).unwrap_or_default();
                let joined = if target.is_absolute() {
                    target
                } else {
                    folder.join(target)
                };
                let Some(name) = joined.file_name().map(|name| name.to_owned()) else {
                    return Err(RuntimeError::new(
                        "R_HOST_DENIED",
                        "a symbolic link names no file",
                        span,
                    ));
                };
                let parent = joined
                    .parent()
                    .unwrap_or_else(|| Path::new("/"))
                    .canonicalize()
                    .map_err(|error| {
                        RuntimeError::new(
                            "R_FILE_WRITE",
                            format!("cannot resolve the folder of the link target: {error}"),
                            span,
                        )
                    })?;
                if !parent.starts_with(&root) {
                    return Err(RuntimeError::new(
                        "R_HOST_DENIED",
                        "file path escapes the granted project root",
                        span,
                    ));
                }
                entry = parent.join(name);
            }
            Ok(_) => return Ok(entry),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(entry),
            Err(error) => {
                return Err(RuntimeError::new(
                    file_io_error_code(&error, "R_FILE_WRITE"),
                    format!("cannot inspect `{requested}`: {error}"),
                    span,
                ));
            }
        }
    }
}

/// A prefix such as `temp:` is written `temp:name.txt` or `temp:/name.txt`; this returns the
/// second spelling so every later step sees one form. Other paths are returned unchanged.
fn with_alias_separator<'a>(policy: &HostPolicy, requested: &'a str) -> std::borrow::Cow<'a, str> {
    for alias in policy.file_root_aliases.keys() {
        if alias.ends_with(':') {
            if let Some(rest) = requested.strip_prefix(alias.as_str()) {
                if !rest.starts_with('/') {
                    return std::borrow::Cow::Owned(format!("{alias}/{rest}"));
                }
            }
        }
    }
    std::borrow::Cow::Borrowed(requested)
}

fn host_file_path_no_follow(
    policy: &HostPolicy,
    requested: &str,
    span: Span,
) -> Result<PathBuf, RuntimeError> {
    host_file_path_with_walk_root(policy, requested, false, span, true)
}

fn host_file_path_with_walk_root(
    policy: &HostPolicy,
    requested: &str,
    write: bool,
    span: Span,
    preserve_walk_root: bool,
) -> Result<PathBuf, RuntimeError> {
    let allowed = if write {
        policy.allow_file_write
    } else {
        policy.allow_file_read
    };
    if !allowed {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            if write {
                "file writing is not granted by the host policy"
            } else {
                "file reading is not granted by the host policy"
            },
            span,
        ));
    }
    let requested = &*with_alias_separator(policy, requested);
    let alias = policy
        .file_root_aliases
        .iter()
        .filter_map(|(alias, root)| {
            requested
                .strip_prefix(alias)
                .and_then(|suffix| suffix.strip_prefix('/'))
                .map(|relative| (alias, root, relative))
        })
        .max_by_key(|(alias, _, _)| alias.len());
    let (requested_path, roots) = if let Some((_, root, relative)) = alias {
        (Path::new(relative), vec![root])
    } else {
        let mut roots = Vec::with_capacity(1 + policy.additional_file_roots.len());
        if let Some(root) = &policy.file_root {
            roots.push(root);
        }
        roots.extend(policy.additional_file_roots.iter());
        (Path::new(requested), roots)
    };
    if roots.is_empty() {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "file access has no configured project root",
            span,
        ));
    }
    let roots = roots
        .into_iter()
        .map(|root| {
            root.canonicalize().map_err(|error| {
                RuntimeError::new(
                    "R_HOST_DENIED",
                    format!("cannot resolve file capability root: {error}"),
                    span,
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if requested_path.is_absolute() {
        // Name the folder that would have to be granted, so the denial says how to fix itself.
        let folder = if requested_path.is_dir() {
            Some(requested_path)
        } else {
            requested_path.parent()
        }
        .map(|folder| folder.to_string_lossy().into_owned())
        .filter(|folder| !folder.is_empty());
        let mut error = RuntimeError::new(
            "R_HOST_DENIED",
            "file paths must be relative to the granted project root",
            span,
        );
        if let Some(folder) = folder {
            let hint = GrantHint::file_root(&folder);
            policy.record_denial("R_HOST_DENIED", &error.message, Some(&hint));
            error = error.with_grant(hint);
        }
        return Err(error);
    }
    if requested_path.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "file path escapes or is absolute relative to the granted project root",
            span,
        ));
    }

    if !write {
        let mut missing_error = None;
        for root in &roots {
            if preserve_walk_root {
                let candidate = root.join(requested_path);
                let components = requested_path
                    .components()
                    .filter(|component| matches!(component, std::path::Component::Normal(_)))
                    .collect::<Vec<_>>();
                let mut current = root.clone();
                let mut failure = None;
                let mut candidate_missing = false;
                for (index, component) in components.iter().enumerate() {
                    current.push(component);
                    match fs::symlink_metadata(&current) {
                        Ok(metadata)
                            if metadata.file_type().is_symlink()
                                && index + 1 < components.len() =>
                        {
                            failure = Some(RuntimeError::new(
                                "R_HOST_DENIED",
                                "file path cannot pass through a symlink directory",
                                span,
                            ));
                            break;
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            missing_error = Some(error);
                            candidate_missing = true;
                            break;
                        }
                        Err(error) => {
                            // A leading component that is not a directory is told apart so
                            // `fs_is_link` can answer false without reading the message.
                            let code = if error.kind() == std::io::ErrorKind::NotADirectory {
                                "R_FILE_NOT_DIRECTORY"
                            } else {
                                file_io_error_code(&error, "R_FILE_READ")
                            };
                            failure = Some(RuntimeError::new(
                                code,
                                format!("cannot inspect `{requested}`: {error}"),
                                span,
                            ));
                            break;
                        }
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                if candidate_missing {
                    continue;
                }
                return Ok(candidate);
            }
            match root.join(requested_path).canonicalize() {
                Ok(resolved) if resolved.starts_with(root) => return Ok(resolved),
                Ok(_) => {
                    return Err(RuntimeError::new(
                        "R_HOST_DENIED",
                        "file path escapes the granted project root",
                        span,
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing_error = Some(error);
                }
                Err(error) => {
                    return Err(RuntimeError::new(
                        file_io_error_code(&error, "R_FILE_READ"),
                        format!("cannot resolve `{requested:?}`: {error}"),
                        span,
                    ));
                }
            }
        }
        let error = missing_error.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no granted root contains this path",
            )
        });
        return Err(RuntimeError::new(
            file_io_error_code(&error, "R_FILE_READ"),
            format!("cannot resolve `{requested:?}`: {error}"),
            span,
        ));
    }

    let root = roots.last().expect("at least one file root was checked");
    let candidate = root.join(requested_path);
    // A dangling symlink does not "exist", but writing through it would create its target,
    // which may lie outside the root.
    if !candidate.exists()
        && fs::symlink_metadata(&candidate).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "cannot write through a symlink whose target does not exist",
            span,
        ));
    }
    let resolved = if !candidate.exists() {
        let name = candidate.file_name().ok_or_else(|| {
            RuntimeError::new("R_HOST_DENIED", "file path must name a file", span)
        })?;
        let parent = candidate
            .parent()
            .unwrap_or(root)
            .canonicalize()
            .map_err(|error| {
                RuntimeError::new(
                    "R_FILE_WRITE",
                    format!("cannot resolve parent directory: {error}"),
                    span,
                )
            })?;
        if !parent.starts_with(root) {
            return Err(RuntimeError::new(
                "R_HOST_DENIED",
                "file path escapes the granted project root",
                span,
            ));
        }
        parent.join(name)
    } else {
        candidate.canonicalize().map_err(|error| {
            RuntimeError::new(
                file_io_error_code(&error, "R_FILE_WRITE"),
                format!("cannot resolve `{requested:?}`: {error}"),
                span,
            )
        })?
    };
    if !resolved.starts_with(root) {
        return Err(RuntimeError::new(
            "R_HOST_DENIED",
            "file path escapes the granted project root",
            span,
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod native_small_list_tests {
    use super::{
        native_list_set, native_make_list, Budget, CancellationToken, NativeFloatList,
        NativeIntList, NativeListArena, RuntimeProfileCounters, NATIVE_LIST_FLOAT_KIND,
        NATIVE_LIST_INT_KIND,
    };
    use std::{slice, sync::Arc};

    fn arena() -> (Arc<Budget>, NativeListArena) {
        let budget = Arc::new(Budget::new(
            1_000_000,
            1_000_000,
            CancellationToken::new(),
            None,
        ));
        let arena = NativeListArena::new(Arc::as_ptr(&budget), 10_000, 10_000, 0, None);
        (budget, arena)
    }

    #[test]
    fn small_integer_list_copy_uses_inline_data_and_preserves_the_original() {
        let (_budget, mut arena) = arena();
        let values = [1_i64, 2, 3, 4, 5, 6, 7, 8];
        let original = unsafe {
            native_make_list(
                &mut arena,
                values.as_ptr(),
                values.len() as i64,
                NATIVE_LIST_INT_KIND,
                0,
            )
        };
        assert!(!original.is_null());
        assert!(
            arena.int_storage.is_empty(),
            "small list should use inline data"
        );
        let updated =
            unsafe { native_list_set(&mut arena, original, 0, 9, NATIVE_LIST_INT_KIND, 1) };
        assert!(!updated.is_null());
        let original = unsafe { &*original.cast::<NativeIntList>() };
        let updated = unsafe { &*updated.cast::<NativeIntList>() };
        assert_eq!(
            unsafe { slice::from_raw_parts(original.data, original.len) },
            &values
        );
        assert_eq!(
            unsafe { slice::from_raw_parts(updated.data, updated.len) },
            &[9, 2, 3, 4, 5, 6, 7, 8]
        );
        assert!(
            arena.int_storage.is_empty(),
            "small copies should stay inline"
        );
    }

    #[test]
    fn small_float_list_copy_uses_inline_data_and_preserves_the_original() {
        let (_budget, mut arena) = arena();
        let values = [1.5_f64.to_bits() as i64, 2.5_f64.to_bits() as i64];
        let original = unsafe {
            native_make_list(
                &mut arena,
                values.as_ptr(),
                values.len() as i64,
                NATIVE_LIST_FLOAT_KIND,
                0,
            )
        };
        assert!(!original.is_null());
        // A float literal keeps the room the interpreter's packed list has (three slots per item),
        // which inline storage cannot hold.
        assert_eq!(arena.float_storage.len(), 1);
        assert_eq!(arena.float_storage[0].capacity(), 6);
        let replacement = 9.5_f64.to_bits() as i64;
        let updated = unsafe {
            native_list_set(
                &mut arena,
                original,
                1,
                replacement,
                NATIVE_LIST_FLOAT_KIND,
                1,
            )
        };
        assert!(!updated.is_null());
        let original = unsafe { &*original.cast::<NativeFloatList>() };
        let updated = unsafe { &*updated.cast::<NativeFloatList>() };
        assert_eq!(
            unsafe { slice::from_raw_parts(original.data, original.len) },
            &[values[0] as u64, values[1] as u64]
        );
        assert_eq!(
            unsafe { slice::from_raw_parts(updated.data, updated.len) },
            &[values[0] as u64, replacement as u64]
        );
        assert_eq!(
            arena.float_storage.len(),
            1,
            "the copy stays inline, so no second buffer"
        );
    }

    #[test]
    fn large_native_lists_keep_external_storage() {
        let (_budget, mut arena) = arena();
        let values = [1_i64, 2, 3, 4, 5, 6, 7, 8, 9];
        let list = unsafe {
            native_make_list(
                &mut arena,
                values.as_ptr(),
                values.len() as i64,
                NATIVE_LIST_INT_KIND,
                0,
            )
        };
        assert!(!list.is_null());
        assert_eq!(arena.int_storage.len(), 1);
    }

    #[test]
    fn invalid_native_list_set_attempts_do_not_increment_the_operation_counter() {
        let budget = Arc::new(Budget::new(
            1_000_000,
            1_000_000,
            CancellationToken::new(),
            None,
        ));
        let profile = Arc::new(RuntimeProfileCounters::default());
        let mut arena = NativeListArena::new(
            Arc::as_ptr(&budget),
            10_000,
            10_000,
            0,
            Some(profile.clone()),
        );
        let values = [1_i64, 2];
        let list = unsafe {
            native_make_list(
                &mut arena,
                values.as_ptr(),
                values.len() as i64,
                NATIVE_LIST_INT_KIND,
                0,
            )
        };

        let invalid = unsafe { native_list_set(&mut arena, list, 2, 9, NATIVE_LIST_INT_KIND, 1) };

        assert!(invalid.is_null());
        assert_eq!(profile.to_json()["list_set"]["operations"], 0);
    }
}

#[cfg(test)]
thread_local! {
    static ARTIFACT_SCAN_TALLY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod native_entry_cost_tests {
    use super::*;

    /// A small native-eligible helper called from an interpreted loop must not rescan the whole
    /// artifact for text constants on every entry.
    #[test]
    fn native_entry_does_not_rescan_the_artifact_per_call() {
        let source = r#"fn chunk_rows() -> Int:
    return 65536

record Row:
    fields: List[Text]
    line: Int

fn main() -> Int:
    var rows: List[Row] = []
    var seen = 0
    while len(rows) < chunk_rows() and seen < 3000:
        set rows = list_push(rows, Row(["a", "b"], seen))
        set seen = seen + 1
    return len(rows)
"#;
        let artifact = guion_compiler::compile("entry-cost.gu", source).expect("compiles");
        let mut instance = Runtime::new()
            .load(artifact, HostPolicy::default())
            .expect("loads");
        ARTIFACT_SCAN_TALLY.with(|scans| scans.set(0));
        instance.invoke("main", vec![]).expect("runs");
        let scans = ARTIFACT_SCAN_TALLY.with(|scans| scans.get());
        assert!(
            scans <= 2,
            "artifact scanned {scans} times for 3000 helper calls"
        );
    }
}

#[cfg(test)]
mod runtime_profile_histogram_tests {
    use super::RuntimeProfileCounters;

    #[test]
    fn copy_size_histogram_tracks_bucket_boundaries_and_sums_to_total() {
        let profile = RuntimeProfileCounters::default();
        for (elements, bytes) in [(0, 1), (8, 2), (9, 3), (32, 4), (33, 5), (128, 6), (129, 7)] {
            profile.record_list_set_copy(elements, bytes);
        }

        let list_set = profile.to_json()["list_set"].clone();
        let histogram = &list_set["copy_size_histogram"]["buckets"];
        assert_eq!(histogram["0-8"]["copies"], 2);
        assert_eq!(histogram["0-8"]["estimated_copy_bytes"], 3);
        assert_eq!(histogram["9-32"]["copies"], 2);
        assert_eq!(histogram["9-32"]["estimated_copy_bytes"], 7);
        assert_eq!(histogram["33-128"]["copies"], 2);
        assert_eq!(histogram["33-128"]["estimated_copy_bytes"], 11);
        assert_eq!(histogram["129+"]["copies"], 1);
        assert_eq!(histogram["129+"]["estimated_copy_bytes"], 7);

        let total: u64 = ["0-8", "9-32", "33-128", "129+"]
            .into_iter()
            .map(|bucket| histogram[bucket]["copies"].as_u64().unwrap())
            .sum();
        assert_eq!(total, list_set["copy_on_write_copies"].as_u64().unwrap());
    }
}

/// The host instructions that call a guest function and so re-enter the VM.
fn reenters_vm(op: &Op) -> bool {
    matches!(
        op,
        Op::HigherOrder(
            HigherOrderKind::MapList
                | HigherOrderKind::FilterList
                | HigherOrderKind::FoldList
                | HigherOrderKind::AnyList
                | HigherOrderKind::AllList
                | HigherOrderKind::TryMapList
                | HigherOrderKind::SortBy
                | HigherOrderKind::SortByKey
                | HigherOrderKind::SortByIntKey
                | HigherOrderKind::MergeSortedByIntKey
        ) | Op::SortBy(_)
            | Op::SortByKey(_)
            | Op::SortByIntKey(_)
            | Op::MergeSortedByIntKey(_)
    )
}

#[cfg(test)]
mod atomic_replace_bytes_tests {
    use super::atomic_replace_bytes;
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("guion-atomic-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replaces_whole_and_leaves_no_temporary_file() {
        let dir = scratch("whole");
        let path = dir.join("book.bin");
        fs::write(&path, b"old old old").unwrap();
        atomic_replace_bytes(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_permissions_and_follows_a_symbolic_link() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = scratch("link");
        let target = dir.join("real.bin");
        fs::write(&target, b"old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("link.bin");
        symlink(&target, &link).unwrap();
        atomic_replace_bytes(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_leaves_the_old_file() {
        let dir = scratch("fail");
        let path = dir.join("book.bin");
        fs::write(&path, b"old").unwrap();
        // The destination is a directory, so the rename fails after the temporary file was written.
        let blocked = dir.join("blocked");
        fs::create_dir(&blocked).unwrap();
        assert!(atomic_replace_bytes(&blocked, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let leftovers = fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
